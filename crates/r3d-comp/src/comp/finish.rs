//! The compositor behind the renderer: it takes the light of a frame with its passes, gives back the finished picture and
//! writes the files of the File Output nodes.
use super::ops::{PASSES, write_exr};
use super::{Comp, FileOut, Inputs, Plate, Want, own_passes};
use anyhow::{Context, Result};
use parking_lot::Mutex;
use r3d_core::defs::SocketKind as K;
use r3d_core::{Document, FileFormat, Grade, Id, Lens, NodeTree, Scene, Value};
use r3d_gpu::Gpu;
use r3d_render::finisher::{Finished, Finisher, Shot};
use r3d_render::{Layers, film, job, picture};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Every tree a graph is made of: itself and the groups in it.
fn trees<'a>(doc: &'a Document, t: &'a NodeTree) -> Vec<&'a NodeTree> {
	let mut out = vec![t];
	let mut seen = Vec::new();
	let mut i = 0;
	while i < out.len() {
		for g in out[i].nodes.iter().filter(|n| n.kind == "group").map(|n| n.group) {
			if !seen.contains(&g) {
				seen.push(g);
				out.extend(doc.node_groups.get(g).map(|g| &g.nodes));
			}
		}
		i += 1;
	}
	out
}
/// Names of the pictures of the render that a graph uses.
pub fn used(doc: &Document, tree: &NodeTree) -> Vec<String> {
	let mut l: Vec<String> = Vec::new();
	for t in trees(doc, tree) {
		for n in &t.nodes {
			match n.kind.as_str() {
				"render_layers" => l.extend(t.links.iter().filter(|k| k.from == n.id).map(|k| k.from_socket.clone())),
				"cryptomatte" => l.push("Cryptomatte".into()),
				_ => {}
			}
		}
	}
	l.sort();
	l.dedup();
	l
}
/// Words for `scene/render/passes` that make these pictures.
pub fn words(names: &[String]) -> Vec<String> {
	let mut l: Vec<String> = names
		.iter()
		.filter_map(|n| match n.as_str() {
			"Image" | "Alpha" | "Noisy Image" => None,
			"Cryptomatte" => Some("cryptomatte".into()),
			n => PASSES.iter().find(|p| p.1 == n).map(|p| p.0.to_string()),
		})
		.collect();
	l.sort();
	l.dedup();
	l
}

/// Everything a render has to make for the graph of the scene, as `scene/render/passes` writes it.
pub fn needs(doc: &Document) -> Vec<String> {
	let s = doc.active_scene();
	let names = used(doc, &s.compositor);
	words(&names).into_iter().chain(own_passes(s).into_iter().filter(|a| names.contains(&a.0)).map(|a| a.2.to_string())).collect()
}

/// The pictures of a traced frame by the names of the Render Layers node. `solid`: the background belongs to the picture, so
/// nothing of it can be seen through.
pub fn plates(l: &Layers, light: &[f32], names: Option<&[String]>, solid: bool) -> FxHashMap<String, Plate> {
	let (w, h) = (l.width, l.height);
	let mut out = FxHashMap::default();
	let four = |c: &[f32]| -> Vec<f32> {
		if solid {
			return c.par_chunks_exact(3).flat_map_iter(|c| [c[0], c[1], c[2], 1.0]).collect();
		}
		let mut v = vec![0.0; w * h * 4];
		v.par_chunks_exact_mut(4).zip(c.par_chunks_exact(3)).zip(&l.alpha).for_each(|((v, c), a)| v.copy_from_slice(&[c[0], c[1], c[2], *a]));
		v
	};
	let wants = |n: &str| names.is_none_or(|l| l.iter().any(|x| x == n));
	out.insert("Image".to_string(), Plate::new(w, h, 4, true, four(light)));
	out.insert("Alpha".to_string(), if solid { Plate::new(1, 1, 1, false, vec![1.0]) } else { Plate::new(w, h, 1, false, l.alpha.clone()) });
	if wants("Noisy Image") {
		out.insert("Noisy Image".into(), Plate::new(w, h, 4, true, four(&l.color)));
	}
	for p in &l.more {
		let color = PASSES.iter().find(|x| x.1 == p.name).map_or(p.names.is_none() && p.channels.first() == Some(&"R"), |x| x.2 == K::Color);
		out.insert(p.name.clone(), Plate::new(w, h, p.channels.len(), color, p.data.clone()));
	}
	if let Some(d) = l.depth.as_ref().filter(|_| !out.contains_key("Depth")) {
		out.insert("Depth".into(), Plate::new(w, h, 1, false, d.par_iter().map(|v| v.min(1e10)).collect::<Vec<f32>>()));
	}
	for (n, v, color) in [("Albedo", &l.albedo, true), ("Normal", &l.normal, false)] {
		if wants(n) && !out.contains_key(n) && v.len() == w * h * 3 {
			out.insert(n.into(), Plate::new(w, h, 3, color, v.clone()));
		}
	}
	out
}

/// The last frame that was rendered, so that the graph can be worked on without rendering again.
pub struct Last {
	pub scene: Id<Scene>,
	pub frame: f64,
	pub size: (u32, u32),
	pub rect: [f32; 4],
	pub full: (u32, u32),
	pub lens: Option<Lens>,
	pub plates: FxHashMap<String, Plate>,
}
impl Last {
	pub fn inputs<'a>(&'a self, doc: &'a Document, root: Option<PathBuf>) -> Inputs<'a> {
		let mut i = Inputs::new(doc, self.size, &self.plates);
		(i.scene, i.frame, i.rect, i.full, i.lens, i.root) = (self.scene, self.frame, self.rect, self.full, self.lens, root);
		i
	}
}
static LAST: Mutex<Option<Arc<Last>>> = Mutex::new(None);
pub fn last() -> Option<Arc<Last>> {
	LAST.lock().clone()
}

/// Whether the settings of the scene ask for the graph, and the graph gives anything.
pub fn active(s: &Scene) -> bool {
	s.render.use_compositor && s.compositor.nodes.iter().any(|n| !n.mute && matches!(n.kind.as_str(), "composite" | "file_output"))
}

#[derive(Default)]
struct Darkroom(Mutex<Option<Arc<Comp>>>);
impl Darkroom {
	fn comp(&self, gpu: &Arc<Gpu>) -> Arc<Comp> {
		let mut c = self.0.lock();
		match &*c {
			Some(c) if Arc::ptr_eq(c.gpu(), gpu) => c.clone(),
			_ => c.insert(Arc::new(Comp::new(gpu.clone()))).clone(),
		}
	}
}
impl Finisher for Darkroom {
	fn passes(&self, doc: &Document) -> Option<Vec<String>> {
		let s = doc.active_scene();
		// what the user listed is kept too: it can be plugged in afterwards without rendering again
		active(s).then(|| words(&used(doc, &s.compositor)).into_iter().chain(s.render.passes.iter().cloned()).collect())
	}
	fn finish(&self, s: &Shot) -> Result<Finished> {
		let scene = s.doc.active_scene();
		let names = used(s.doc, &scene.compositor);
		let last = Last {
			scene: s.doc.scene,
			frame: s.frame as f64,
			size: (s.layers.width as u32, s.layers.height as u32),
			rect: [-(s.at.0 as f32), -(s.at.1 as f32), s.size.0 as f32, s.size.1 as f32],
			full: s.size,
			lens: s.lens,
			plates: plates(s.layers, s.light, Some(&names), !scene.render.transparent),
		};
		let mut i = last.inputs(s.doc, s.root.map(Path::to_path_buf));
		(i.precise, i.keep) = (true, false);
		let c = self.comp(s.gpu);
		let o = c.run(&scene.compositor, &i, &Want { composite: true, files: s.files, ..Default::default() })?;
		let mut out = Finished { problems: o.notes.iter().map(|n| format!("compositor, {}: {}", n.node, n.text)).collect(), ..Default::default() };
		if let Some(t) = &o.composite {
			let v = c.read(t)?;
			let mut light = vec![0.0; v.len() * 3];
			light.par_chunks_exact_mut(3).zip(&v).for_each(|(l, v)| l.copy_from_slice(&v[..3]));
			out.light = Some(light);
			if scene.render.transparent && scene.compositor.by_kind("composite").is_none_or(|n| n.params.get("use_alpha").and_then(Value::as_bool) != Some(false)) {
				out.alpha = Some(v.par_iter().map(|v| v[3].clamp(0.0, 1.0)).collect());
			}
		}
		for f in &o.files {
			out.files.extend(save(&c, f, &i, s.frame)?);
		}
		*LAST.lock() = Some(Arc::new(last));
		Ok(out)
	}
}

/// Write what a File Output node collected.
pub fn save(c: &Comp, f: &FileOut, i: &Inputs, frame: i32) -> Result<Vec<PathBuf>> {
	let d = r3d_nodes::graph::def_of("file_output")?;
	let get = |k: &str| d.get(&f.node.params, k);
	let (w, h) = (i.size.0 as usize, i.size.1 as usize);
	let path = i.path(get("path").as_str().unwrap_or_default()).to_string_lossy().replace('\\', "/");
	let format = get("format").as_str().unwrap_or("png").to_string();
	let mut out = Vec::new();
	if f.layers.is_empty() {
		return Ok(out);
	}
	let mut layers = Vec::new();
	for (n, k, t) in &f.layers {
		layers.push((n.clone(), *k, c.read(t)?));
	}
	let full = get("full_float").as_bool() == Some(true);
	if format == "exr_multilayer" {
		let p = job::frame_name(&path, frame, "exr");
		let l: Vec<_> = layers.iter().map(|(n, k, v)| (n.clone(), slice(*k, v))).map(|(n, (c, v))| (n, c, v)).collect();
		write_exr(&p, w, h, &l, full)?;
		return Ok(vec![p]);
	}
	let many = layers.len() > 1;
	let fmt = match format.as_str() {
		"exr" => FileFormat::Exr,
		"png16" => FileFormat::Png16,
		"jpeg" => FileFormat::Jpeg,
		"webp" => FileFormat::Webp,
		_ => FileFormat::Png,
	};
	let grade = i.doc.scenes.get(i.scene).map(|s| s.grade.clone()).unwrap_or_default();
	for (n, k, v) in layers {
		// several pictures go by their names
		let pattern = match (many, path.ends_with('/')) {
			(true, true) => format!("{path}{n}_"),
			(true, false) => format!("{path}_{n}_"),
			_ => path.clone(),
		};
		let p = job::frame_name(&pattern, frame, picture::extension(fmt));
		let s = Sheet { kind: k, px: &v, size: (w, h), grade: (get("as_shown").as_bool() != Some(false)).then_some(&grade), full, quality: get("quality").as_i64().unwrap_or(90) as i32, frame };
		s.write(&p, fmt).with_context(|| f.node.name.clone())?;
		out.push(p);
	}
	Ok(out)
}
fn slice(k: K, v: &[[f32; 4]]) -> (Vec<&'static str>, Vec<f32>) {
	match k {
		K::Color => (vec!["R", "G", "B", "A"], v.as_flattened().to_vec()),
		K::Vector => (vec!["X", "Y", "Z"], v.iter().flat_map(|v| [v[0], v[1], v[2]]).collect()),
		_ => (vec!["V"], v.iter().map(|v| v[0]).collect()),
	}
}
/// One picture on its way into a file.
pub struct Sheet<'a> {
	pub kind: K,
	pub px: &'a [[f32; 4]],
	pub size: (usize, usize),
	/// how light is shown; None writes the numbers
	pub grade: Option<&'a Grade>,
	pub full: bool,
	pub quality: i32,
	pub frame: i32,
}
impl Sheet<'_> {
	pub fn write(&self, p: &Path, f: FileFormat) -> Result<()> {
		let (w, h) = self.size;
		if matches!(f, FileFormat::Exr | FileFormat::ExrMultilayer) {
			let (c, v) = slice(self.kind, self.px);
			return write_exr(p, w, h, &[(String::new(), c, v)], self.full);
		}
		let v = self.px;
		let cut = |v: Vec<f32>| film::plain(v.into_iter().map(|v| v.clamp(0.0, 1.0)).collect(), w, h);
		let mut d = match (self.kind, self.grade) {
			(K::Color, Some(g)) => film::develop(&v.iter().flat_map(|v| [v[0], v[1], v[2]]).collect::<Vec<f32>>(), w, h, g, self.frame as i64),
			(K::Color | K::Vector, _) => cut(v.iter().flat_map(|v| [v[0], v[1], v[2]]).collect()),
			_ => cut(v.iter().flat_map(|v| [v[0]; 3]).collect()),
		};
		let alpha: Option<Vec<f32>> = (self.kind == K::Color && v.iter().any(|v| v[3] < 1.0)).then(|| v.iter().map(|v| v[3].clamp(0.0, 1.0)).collect());
		picture::save(p, &mut d, alpha.as_deref(), f, self.quality)
	}
}

/// The compositor takes its place behind the renderer.
pub fn attach() {
	super::init();
	r3d_render::register_finisher(Arc::new(Darkroom::default()));
}
/// Names of all pictures a scene's Render Layers node may show.
pub fn all_names(s: &Scene) -> Vec<String> {
	["Image", "Alpha", "Noisy Image"].into_iter().chain(PASSES.iter().map(|p| p.1)).map(String::from).chain(own_passes(s).into_iter().map(|a| a.0)).collect()
}
