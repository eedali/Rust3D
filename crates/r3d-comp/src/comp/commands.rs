//! `comp.*`: what goes beyond editing nodes. Everything else about a graph is done with `node.*` and the tree `scene`.
use super::{Comp, Inputs, Last, Plate, Sheet, Want, finish};
use anyhow::{Context, Result, anyhow, bail};
use r3d_core::defs::SocketKind;
use r3d_core::{Document, FileFormat, NodeTree, Pixels, Registry, Session, TreeKind, Value};
use r3d_nodes::commands::{edit, load_pixels};
use r3d_nodes::graph::{self, BuildOptions};
use r3d_render::Studio;
use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value as Json, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Instant;

/// Name, help, nodes (`@in` is the picture so far, `@layers` the render) and the output that goes on.
pub static PRESETS: LazyLock<Vec<(String, String, Json, String)>> = LazyLock::new(|| {
	let j: Map<String, Json> = serde_json::from_str(include_str!("presets.json")).expect("presets");
	j.into_iter().map(|(k, v)| (k, v[0].as_str().unwrap_or_default().to_string(), v[1].clone(), v[2].as_str().unwrap_or_default().to_string())).collect()
});

/// Kept in the session: a compositor with its pictures.
#[derive(Default)]
pub struct Desk(Option<Arc<Comp>>);
impl Desk {
	pub fn comp(s: &mut Session) -> Result<Arc<Comp>> {
		let gpu = s.ext::<Studio>().gpu()?;
		let d = s.ext::<Desk>();
		Ok(match &d.0 {
			Some(c) if Arc::ptr_eq(c.gpu(), &gpu) => c.clone(),
			_ => d.0.insert(Arc::new(Comp::new(gpu))).clone(),
		})
	}
}

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Setup {
	/// Throw the present graph away
	clear: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Preset {
	/// glow, vignette, film_look ... Empty: list them all
	preset: String,
	/// Settings and sockets to change, by node of the preset: `{"glow": {"Size": 0.8}}`
	set: Map<String, Json>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct See {
	/// Node to look at. Empty: the selected one
	node: String,
	/// Its output. Empty: the first; again on the same node: the next one
	socket: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Run {
	/// File to write (png, jpg, webp, exr). Empty: a file in the temp folder
	path: String,
	/// A picture that takes the place of the render
	image: String,
	/// More pictures by the names of passes: `{"Depth": "depth.exr"}`; EXR files with layers give all of them by `image`
	passes: FxHashMap<String, String>,
	/// Look at this node instead of the finished picture
	node: String,
	socket: String,
	/// Size of the canvas. Default: that of the pictures, or of the scene
	width: Option<u32>,
	height: Option<u32>,
	frame: Option<f64>,
	/// Write the numbers without view and look
	raw: bool,
	/// Write the files of the File Output nodes too
	files: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Apply {
	/// Picture to work on
	image: String,
	/// File to write (png, jpg, webp, exr)
	path: String,
	/// Presets, one after the other; see comp.preset
	presets: Vec<String>,
	/// Nodes as in node.build; `@in.Image` is the picture, a node named `out` with an input `Image` or the output named in `result` is what is written
	nodes: Json,
	/// `node.Socket` that is written
	result: String,
	/// Write the numbers without view and look
	raw: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Lut {
	/// A .cube file
	path: String,
	/// look: the film of the scene takes it; node: a node before the Composite node
	place: String,
	/// How the table wants its numbers: srgb, acescct, logc3 ... Default: those of the finished picture
	space: String,
	strength: Option<f64>,
}

fn temp() -> PathBuf {
	std::env::temp_dir().join("rust3d").join(format!("comp-{}.png", std::process::id()))
}
pub(super) fn format_of(p: &Path) -> Result<FileFormat> {
	Ok(match p.extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase()).as_deref() {
		Some("png") => FileFormat::Png,
		Some("jpg" | "jpeg") => FileFormat::Jpeg,
		Some("webp") => FileFormat::Webp,
		Some("exr") => FileFormat::Exr,
		_ => bail!("{}: png, jpg, webp or exr", p.display()),
	})
}

/// Make sure there is a way from the render to the finished picture. Returns the Composite node.
fn basics(d: &Document, t: &mut NodeTree) -> Result<u32> {
	if let Some(c) = t.by_kind("composite") {
		return Ok(c.id);
	}
	let at = t.nodes.iter().map(|n| n.location.x + n.width).fold(0.0, f32::max);
	let l = match t.by_kind("render_layers") {
		Some(l) => l.id,
		None => graph::add(d, t, "render_layers", "", glam::Vec2::ZERO)?,
	};
	let c = graph::add(d, t, "composite", "", glam::Vec2::new(at.max(200.0) + 240.0, 0.0))?;
	t.link(l, "Image", c, "Image", false);
	Ok(c)
}
/// Put a preset between the Composite node and what comes into it.
fn insert(d: &Document, t: &mut NodeTree, name: &str, set: &Map<String, Json>) -> Result<Vec<u32>> {
	let p = PRESETS.iter().find(|p| p.0 == name).ok_or_else(|| anyhow!("no preset '{name}'; there are {}", PRESETS.iter().map(|p| p.0.as_str()).collect::<Vec<_>>().join(", ")))?;
	let end = basics(d, t)?;
	let l = t.input_link(end, "Image").cloned();
	let from = match &l {
		Some(l) => format!("@{}.{}", t.node(l.from).context("a link starts nowhere")?.name, l.from_socket),
		None => bail!("nothing comes into the Composite node"),
	};
	let mut text = serde_json::to_string(&p.2)?.replace("\"@in\"", &serde_json::to_string(&from)?);
	if text.contains("@layers.") {
		let r = match t.by_kind("render_layers") {
			Some(n) => n.id,
			None => graph::add(d, t, "render_layers", "", glam::Vec2::new(-300.0, 0.0))?,
		};
		text = text.replace("@layers.", &format!("@{}.", t.node(r).unwrap().name));
	}
	let mut nodes: Json = serde_json::from_str(&text)?;
	for (k, v) in set {
		let n = nodes.get_mut(k).with_context(|| format!("the preset has no node '{k}'"))?;
		if let (Some(a), Some(v)) = (n[1].as_object_mut(), v.as_object()) {
			a.extend(v.clone());
		}
	}
	let spot = t.node(end).unwrap().location;
	let ids = graph::build(d, t, &json!({ "nodes": nodes }), BuildOptions { clear: false, layout: false })?;
	let (n, socket) = p.3.split_once('.').context("a preset without an end")?;
	t.link(ids[n], socket, end, "Image", false);
	// new nodes stand where the Composite node stood
	let list: Vec<u32> = nodes.as_object().unwrap().keys().filter_map(|k| ids.get(k).copied()).collect();
	for (i, id) in list.iter().enumerate() {
		t.node_mut(*id).unwrap().location = spot + glam::Vec2::new(i as f32 * 210.0, 0.0);
	}
	t.node_mut(end).unwrap().location.x += list.len() as f32 * 210.0;
	Ok(list)
}

/// Pictures of files as if they were a render.
fn files(s: &Session, image: &str, passes: &FxHashMap<String, String>, doc: &Document) -> Result<((u32, u32), FxHashMap<String, Plate>)> {
	let mut out = FxHashMap::default();
	let mut size = None;
	let load = |p: &Path| -> Result<Vec<(String, Plate)>> {
		if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exr")) {
			return Ok(super::ops::layers(p)?.iter().map(|l| (l.name.clone(), Plate { key: super::fresh(), width: l.width as u32, height: l.height as u32, channels: l.channels.len() as u32, color: l.color(), stride: l.channels.len() as u32, first: 0, data: super::Data::Floats(l.data.clone()) })).collect());
		}
		let (w, h, px) = load_pixels(p)?;
		let v: Vec<f32> = match &px {
			Pixels::F32(v) => v.to_vec(),
			Pixels::U8(v) => {
				let light: Vec<f32> = (0..256).map(|i| r3d_render::color::Curve::Srgb.decode(i as f32 / 255.0)).collect();
				v.as_chunks::<4>().0.iter()
					.flat_map(|c| {
						let a = c[3] as f32 / 255.0;
						[light[c[0] as usize] * a, light[c[1] as usize] * a, light[c[2] as usize] * a, a]
					})
					.collect()
			}
			Pixels::None => bail!("{} holds no picture", p.display()),
		};
		Ok(vec![(String::new(), Plate::new(w as usize, h as usize, 4, true, v))])
	};
	if !image.is_empty() {
		let l = load(&s.abs_path(image))?;
		let main = l.iter().position(|l| matches!(l.0.as_str(), "" | "Combined" | "Image" | "Composite")).unwrap_or(0);
		for (i, (n, p)) in l.into_iter().enumerate() {
			if i == main {
				size = Some((p.width, p.height));
				out.insert("Image".to_string(), p);
			} else {
				out.insert(n, p);
			}
		}
	}
	for (n, p) in passes {
		let mut l = load(&s.abs_path(p))?;
		let i = l.iter().position(|l| l.0 == *n).unwrap_or(0);
		let mut p = l.swap_remove(i).1;
		// a depth or a mask in a picture file is one number
		if let Some(k) = super::ops::PASSES.iter().find(|k| k.1 == n) {
			p.color = k.2 == SocketKind::Color;
			if k.2 == SocketKind::Float && p.channels > 1 {
				let super::Data::Floats(v) = &p.data else { continue };
				p = Plate::new(p.width as usize, p.height as usize, 1, false, v.chunks_exact(p.channels as usize).map(|c| c[0]).collect::<Vec<f32>>());
			}
		}
		size.get_or_insert((p.width, p.height));
		out.insert(n.clone(), p);
	}
	if let Some(p) = out.get("Image").filter(|p| p.channels == 4)
		&& let super::Data::Floats(v) = &p.data
	{
		let a = Plate::new(p.width as usize, p.height as usize, 1, false, v.as_chunks::<4>().0.iter().map(|c| c[3]).collect::<Vec<f32>>());
		out.insert("Alpha".into(), a);
	}
	let r = &doc.active_scene().render;
	Ok((size.unwrap_or(((r.width * r.scale / 100).max(1) as u32, (r.height * r.scale / 100).max(1) as u32)), out))
}

fn run(s: &mut Session, a: Run) -> Result<Json> {
	let doc = s.doc.clone();
	let sc = doc.active_scene();
	let tree = &sc.compositor;
	if tree.nodes.is_empty() {
		bail!("the scene has no compositor graph: comp.setup or comp.preset make one, node.build with tree 'scene' any other");
	}
	let given = !a.image.is_empty() || !a.passes.is_empty();
	let last = finish::last().filter(|_| !given);
	if last.is_none() && !given && !finish::used(&doc, tree).is_empty() {
		bail!("nothing has been rendered yet: render.still first, or give `image`");
	}
	let last = match last {
		Some(l) => l,
		None => {
			let (size, plates) = files(s, &a.image, &a.passes, &doc)?;
			Arc::new(Last { scene: doc.scene, frame: sc.frame, size, rect: [0.0, 0.0, size.0 as f32, size.1 as f32], full: size, lens: super::lens(&doc, size.0 as f32 / size.1.max(1) as f32), plates })
		}
	};
	let c = Desk::comp(s)?;
	let mut i = last.inputs(&doc, s.path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf));
	if let (Some(w), h) = (a.width, a.height) {
		let h = h.unwrap_or((w as f32 * i.size.1 as f32 / i.size.0 as f32).round() as u32);
		let k = [w as f32 / i.size.0 as f32, h as f32 / i.size.1 as f32];
		i.rect = [i.rect[0] * k[0], i.rect[1] * k[1], i.rect[2] * k[0], i.rect[3] * k[1]];
		i.size = (w.clamp(1, 16384), h.clamp(1, 16384));
	}
	i.frame = a.frame.unwrap_or(i.frame);
	i.precise = true;
	// any output is seen through a Viewer of its own
	let mut t = tree.clone();
	let mut want = Want { composite: true, files: a.files, ..Default::default() };
	let mut kind = SocketKind::Color;
	if !a.node.is_empty() {
		let n = t.find(&a.node).with_context(|| format!("no node '{}'", a.node))?.clone();
		let o = graph::sockets(&doc, &t, &n).outputs;
		let o = if a.socket.is_empty() { o.first() } else { o.iter().find(|o| o.name == a.socket) }.with_context(|| format!("'{}' has no output '{}'", a.node, a.socket))?.clone();
		kind = o.kind;
		t.nodes.retain(|n| n.kind != "image_viewer");
		let v = t.add(r3d_core::Node { kind: "image_viewer".into(), name: "comp.render".into(), ..Default::default() });
		t.link(n.id, &o.name, v, "Image", false);
		(want.composite, want.viewer) = (false, true);
	}
	let t0 = Instant::now();
	let o = c.run(&t, &i, &want)?;
	let (w, h) = (i.size.0 as usize, i.size.1 as usize);
	let notes: Vec<Json> = o.notes.iter().map(|n| json!({ "node": n.node, "text": n.text, "error": n.error })).collect();
	let Some(p) = o.composite.or(o.viewer) else {
		bail!("the graph gives no picture{}", o.notes.iter().map(|n| format!("; {}: {}", n.node, n.text)).collect::<String>());
	};
	let px = c.read(&p)?;
	let ms = t0.elapsed().as_secs_f64() * 1e3;
	let path = if a.path.is_empty() { temp() } else { s.abs_path(&a.path) };
	Sheet { kind, px: &px, size: (w, h), grade: (!a.raw).then_some(&sc.grade), full: false, quality: 92, frame: i.frame as i32 }.write(&path, format_of(&path)?)?;
	let mut files = Vec::new();
	for f in &o.files {
		files.extend(finish::save(&c, f, &i, i.frame as i32)?.into_iter().map(|p| p.display().to_string()));
	}
	Ok(json!({ "path": path.display().to_string(), "width": w, "height": h, "ms": ms, "kernels": o.kernels, "notes": notes, "files": files }))
}

fn apply(s: &mut Session, a: Apply) -> Result<Json> {
	if a.image.is_empty() || a.path.is_empty() {
		bail!("give `image` and `path`");
	}
	let doc = s.doc.clone();
	let mut t = NodeTree::new(TreeKind::Compositor);
	let l = graph::add(&doc, &mut t, "render_layers", "in", glam::Vec2::ZERO)?;
	let c = graph::add(&doc, &mut t, "composite", "result", glam::Vec2::ZERO)?;
	t.link(l, "Image", c, "Image", false);
	if !a.nodes.is_null() {
		let ids = graph::build(&doc, &mut t, &json!({ "nodes": a.nodes }), BuildOptions::default())?;
		let (n, o) = a.result.split_once('.').unwrap_or((a.result.as_str(), ""));
		let id = *ids.get(n).with_context(|| format!("`result`: no node '{n}'"))?;
		let o = match o {
			"" => graph::sockets(&doc, &t, t.node(id).unwrap()).outputs.first().map(|o| o.name.clone()).with_context(|| format!("'{n}' gives nothing"))?,
			o => o.to_string(),
		};
		t.link(id, &o, c, "Image", false);
	}
	for p in &a.presets {
		insert(&doc, &mut t, p, &Map::new())?;
	}
	let (size, plates) = files(s, &a.image, &FxHashMap::default(), &doc)?;
	let root = s.path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf);
	let comp = Desk::comp(s)?;
	let i = Inputs { precise: true, full: size, root, ..Inputs::new(&doc, size, &plates) };
	let t0 = Instant::now();
	let o = comp.run(&t, &i, &Want::composite())?;
	let p = o.composite.with_context(|| format!("no picture{}", o.notes.iter().map(|n| format!("; {}: {}", n.node, n.text)).collect::<String>()))?;
	let px = comp.read(&p)?;
	let ms = t0.elapsed().as_secs_f64() * 1e3;
	let path = s.abs_path(&a.path);
	// a photograph is already as it should look: only the curve of the screen
	let plain = r3d_core::Grade { view: r3d_core::ViewTransform::Standard, ..neutral() };
	Sheet { kind: SocketKind::Color, px: &px, size: (size.0 as usize, size.1 as usize), grade: (!a.raw).then_some(&plain), full: false, quality: 92, frame: i.frame as i32 }.write(&path, format_of(&path)?)?;
	let notes: Vec<Json> = o.notes.iter().map(|n| json!({ "node": n.node, "text": n.text, "error": n.error })).collect();
	Ok(json!({ "path": path.display().to_string(), "width": size.0, "height": size.1, "ms": ms, "notes": notes }))
}
/// A grade that changes nothing but the curve of the screen.
fn neutral() -> r3d_core::Grade {
	r3d_core::Grade { grain: 0.0, vignette: 0.0, tone: 0.0, glow: 0.0, exposure: 0.0, iris: 0.0, saturation: 1.0, dither: false, ..Default::default() }
}

pub fn register(r: &mut Registry) {
	super::ops::track_commands(r);
	r.add::<Setup, _, _>("comp.setup", "Use the Compositor", "Switch the compositor of the scene on: Render Layers into Composite, ready for more nodes.", |s, a| {
		let (_, l) = edit(s, "scene", |d, t| {
			if a.clear {
				*t = NodeTree::new(TreeKind::Compositor);
			}
			basics(d, t)?;
			Ok(t.nodes.iter().map(|n| n.name.clone()).collect::<Vec<_>>())
		})?;
		s.doc.active_scene_mut().render.use_compositor = true;
		Ok(json!({ "nodes": l }))
	})
	.menu("Render");
	r.add::<Preset, _, _>("comp.preset", "Add Effect", "Put a finished effect before the Composite node: glow, vignette, chromatic_aberration, film_look, depth_of_field and more. Without a name it lists them.", |s, a| {
		if a.preset.is_empty() {
			return Ok(json!({ "presets": PRESETS.iter().map(|p| (p.0.clone(), Json::from(p.1.clone()))).collect::<Map<_, _>>() }));
		}
		let (_, l) = edit(s, "scene", |d, t| {
			let ids = insert(d, t, &a.preset, &a.set)?;
			t.nodes.iter_mut().for_each(|n| n.selected = ids.contains(&n.id));
			Ok(ids.iter().map(|i| t.node(*i).unwrap().name.clone()).collect::<Vec<_>>())
		})?;
		s.doc.active_scene_mut().render.use_compositor = true;
		Ok(json!({ "nodes": l }))
	})
	.menu("Render");
	r.add::<See, _, _>("comp.viewer", "View Node", "Show an output of a node in the Viewer picture. Again on the same node shows its next output.", |s, a| {
		edit(s, "scene", |d, t| {
			let n = if a.node.is_empty() { t.nodes.iter().find(|n| n.selected && n.kind != "image_viewer").context("no node is selected")? } else { t.find(&a.node).with_context(|| format!("no node '{}'", a.node))? };
			let (id, at) = (n.id, n.location);
			let outs = graph::sockets(d, t, n).outputs;
			let v = match t.by_kind("image_viewer") {
				Some(v) => v.id,
				None => graph::add(d, t, "image_viewer", "", at + glam::Vec2::new(260.0, -180.0))?,
			};
			let now = t.input_link(v, "Image").filter(|l| l.from == id).and_then(|l| outs.iter().position(|o| o.name == l.from_socket));
			let o = if a.socket.is_empty() { outs.get(now.map_or(0, |i| (i + 1) % outs.len().max(1))) } else { outs.iter().find(|o| o.name == a.socket) }.context("that node has no such output")?;
			t.link(id, &o.name, v, "Image", false);
			Ok(json!({ "socket": o.name }))
		})
		.map(|x| x.1)
	});
	r.add::<Run, _, _>("comp.render", "Compose", "Work the graph of the scene out on the last render, or on picture files without any render, and write the result. `node` looks at any node inside.", run).no_undo().menu("Render");
	r.add::<Apply, _, _>("comp.apply", "Effect on a File", "Send a picture file through presets or nodes of your own and write the result. The project stays as it is.", apply).no_undo();
	r.add::<Lut, _, _>("comp.lut", "Load LUT", "Use a .cube table of colours, for the film of the scene or as a node.", |s, a| {
		let l = r3d_render::color::lut::load(&s.abs_path(&a.path))?;
		// the look of a scene takes a table without a space as one for the finished picture
		let space = if a.space.is_empty() { "srgb" } else { &a.space };
		if r3d_render::color::space(space).is_none() {
			bail!("no colour space '{space}'; there are {}", r3d_render::color::SPACES.iter().map(|s| s.id).collect::<Vec<_>>().join(", "));
		}
		let k = a.strength.unwrap_or(1.0);
		if a.place == "node" {
			edit(s, "scene", |d, t| {
				let end = basics(d, t)?;
				let from = t.input_link(end, "Image").cloned().context("nothing comes into the Composite node")?;
				let at = t.node(end).unwrap().location;
				let n = graph::add(d, t, "lut", "LUT", at)?;
				let m = t.node_mut(n).unwrap();
				for (k, v) in [("file", a.path.as_str()), ("from", space), ("to", space)] {
					m.params.insert(k.into(), v.into());
				}
				m.inputs.insert("Fac".into(), Value::Float(k));
				t.node_mut(end).unwrap().location.x += 210.0;
				t.link(from.from, &from.from_socket, n, "Image", false);
				t.link(n, "Image", end, "Image", false);
				Ok(())
			})?;
		} else {
			let g = &mut s.doc.active_scene_mut().grade;
			(g.lut, g.lut_space, g.lut_strength) = (a.path.clone(), a.space.clone(), k as f32);
		}
		Ok(json!({ "title": l.title, "size": l.size, "line": l.line.len() }))
	})
	.menu("Render");
}
