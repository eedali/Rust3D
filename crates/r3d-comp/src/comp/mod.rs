//! The compositor: a graph of picture nodes worked out on the graphics card.
//!
//! `flat` turns the tree into a list, `run` works it out: neighbours that go pixel by pixel become one kernel, nodes with
//! passes of their own get pictures, and nothing is made twice. `nodes` are the nodes that go pixel by pixel, `ops` those
//! with passes. Pictures are as large as the canvas, top row first, colours multiplied by their cover. Lengths are written
//! in pixels of a picture 1920 wide, so a look is the same at every size.
mod card;
mod commands;
mod finish;
mod flat;
mod kinds;
mod nodes;
mod ops;
mod run;
mod sight;
mod track;
#[cfg(test)]
mod tests;

pub use card::{Fmt, Tex};
pub use commands::{Desk, PRESETS, register};
pub use finish::{Last, Sheet, active, all_names, attach, last, needs, plates, save, used, words};
pub use flat::Note;
pub use sight::{Pane, Picture, Previews, Thumb, thumbs, viewed};

use anyhow::{Result, anyhow};
use card::Card;
use parking_lot::Mutex;
use r3d_core::defs::SocketKind;
use r3d_core::{Document, Id, Lens, Node, NodeTree, Scene};
use r3d_gpu::Gpu;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHasher};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Where the values of a given picture lie.
#[derive(Clone)]
pub enum Data {
	/// `channels` numbers per pixel, top row first
	Floats(Arc<Vec<f32>>),
	/// on the card: `channels` numbers per pixel, each to be multiplied by the number here
	Buffer(wgpu::Buffer, f32),
}
/// A picture the graph is given: the render, its passes, or anything by name.
#[derive(Clone)]
pub struct Plate {
	/// other pictures have other numbers
	pub key: u64,
	pub width: u32,
	pub height: u32,
	pub channels: u32,
	/// colours, not directions or numbers
	pub color: bool,
	/// numbers from one pixel to the next, and before the first one that counts
	pub stride: u32,
	pub first: u32,
	pub data: Data,
}
impl Plate {
	pub fn new(width: usize, height: usize, channels: usize, color: bool, v: impl Into<Arc<Vec<f32>>>) -> Plate {
		Plate { key: fresh(), width: width as u32, height: height as u32, channels: channels as u32, color, stride: channels as u32, first: 0, data: Data::Floats(v.into()) }
	}
	pub fn buffer(width: u32, height: u32, channels: u32, color: bool, b: wgpu::Buffer, scale: f32) -> Plate {
		Plate { key: fresh(), width, height, channels, color, stride: channels, first: 0, data: Data::Buffer(b, scale) }
	}
	pub(crate) fn kind(&self) -> SocketKind {
		match self.channels {
			1 => SocketKind::Float,
			_ if self.color => SocketKind::Color,
			_ => SocketKind::Vector,
		}
	}
}
/// A number no picture had before.
pub fn fresh() -> u64 {
	static N: AtomicU64 = AtomicU64::new(1);
	N.fetch_add(1, Ordering::Relaxed)
}

/// Everything a graph is worked out with.
#[derive(Clone)]
pub struct Inputs<'a> {
	pub doc: &'a Document,
	pub scene: Id<Scene>,
	pub frame: f64,
	pub fps: f64,
	/// pixels of the canvas
	pub size: (u32, u32),
	/// what the camera sees, in pixels of the canvas: left, top, width, height
	pub rect: [f32; 4],
	/// pixels of the finished picture, for lengths that count in them
	pub full: (u32, u32),
	/// the lens the picture was made with
	pub lens: Option<Lens>,
	/// `Image`, `Alpha`, `Depth` ... by the names of the Render Layers node
	pub plates: &'a FxHashMap<String, Plate>,
	/// whole floats instead of half ones
	pub precise: bool,
	/// keep pictures on the card for the next run
	pub keep: bool,
	/// the folder that `//` stands for
	pub root: Option<PathBuf>,
}
impl<'a> Inputs<'a> {
	/// A canvas that is exactly the picture.
	pub fn new(doc: &'a Document, size: (u32, u32), plates: &'a FxHashMap<String, Plate>) -> Inputs<'a> {
		let s = doc.active_scene();
		let r = &s.render;
		let full = ((r.width * r.scale / 100).max(1) as u32, (r.height * r.scale / 100).max(1) as u32);
		Inputs { doc, scene: doc.scene, frame: s.frame, fps: s.fps, size, rect: [0.0, 0.0, size.0 as f32, size.1 as f32], full, lens: lens(doc, size.0 as f32 / size.1.max(1) as f32), plates, precise: false, keep: true, root: None }
	}
	/// A path as the user wrote it.
	pub fn path(&self, p: &str) -> PathBuf {
		match (p.strip_prefix("//"), &self.root) {
			(Some(p), Some(r)) => r.join(p),
			(Some(p), None) => p.into(),
			_ => p.into(),
		}
	}
}
/// The lens of the scene's camera, without what constraints do to it.
pub fn lens(doc: &Document, aspect: f32) -> Option<Lens> {
	let o = doc.active_scene().camera;
	let c = doc.objects.get(o)?.data_id::<r3d_core::Camera>().and_then(|c| doc.cameras.get(c))?;
	let w = doc.world_matrix(o);
	let focus = doc.objects.get(c.dof.object).map(|_| -w.inverse().transform_point3(doc.world_matrix(c.dof.object).w_axis.truncate()).z);
	Some(c.lens_at(w, aspect, focus))
}
/// What to work out.
#[derive(Clone, Debug, Default)]
pub struct Want {
	pub composite: bool,
	pub viewer: bool,
	/// pictures of the File Output nodes
	pub files: bool,
	/// these nodes, by the group nodes round them and their id
	pub nodes: Vec<(Vec<u32>, u32)>,
}
impl Want {
	pub fn composite() -> Want {
		Want { composite: true, ..Default::default() }
	}
}
/// A picture of a File Output node.
pub struct FileOut {
	pub node: Node,
	/// name of the socket and its picture
	pub layers: Vec<(String, SocketKind, Arc<Tex>)>,
}
#[derive(Default)]
pub struct Outputs {
	pub composite: Option<Arc<Tex>>,
	pub viewer: Option<Arc<Tex>>,
	pub files: Vec<FileOut>,
	pub nodes: Vec<((Vec<u32>, u32), Arc<Tex>)>,
	pub notes: Vec<Note>,
	/// kernels that had to run
	pub kernels: usize,
}

/// A compositor with its memory: run it again after a change and only what changed is worked out.
pub struct Comp {
	card: Card,
	shelf: Mutex<run::Shelf>,
	/// bytes of pictures to keep between runs
	pub limit: u64,
}
impl Comp {
	pub fn new(gpu: Arc<Gpu>) -> Comp {
		init();
		Comp { card: Card::new(gpu), shelf: Mutex::default(), limit: 768 << 20 }
	}
	pub fn gpu(&self) -> &Arc<Gpu> {
		&self.card.gpu
	}
	/// Pictures that are kept.
	pub fn kept(&self) -> usize {
		self.shelf.lock().len()
	}
	pub fn clear(&self) {
		self.shelf.lock().clear();
	}
	pub fn run(&self, tree: &NodeTree, i: &Inputs, want: &Want) -> Result<Outputs> {
		let mut shelf = self.shelf.lock();
		self.card.tick();
		if i.root.is_some() && *r3d_nodes::graph::ROOT.read() != i.root {
			*r3d_nodes::graph::ROOT.write() = i.root.clone();
		}
		let mut flat = flat::Flat::new(i);
		let mut one = |on: bool, kind: &str| {
			if !on {
				return None;
			}
			let l = flat.sinks(tree, &|p, n| n.kind == kind && (p.is_empty() || kind == "image_viewer"));
			// the one the user marked, else the first
			let k = l.iter().position(|s| flat.ops[s.op].pb("active")).unwrap_or(0);
			l.into_iter().nth(k)
		};
		let composite = one(want.composite, "composite");
		let viewer = one(want.viewer, "image_viewer");
		let files = if want.files { flat.sinks(tree, &|p, n| n.kind == "file_output" && p.is_empty()) } else { Vec::new() };
		let nodes = if want.nodes.is_empty() { Vec::new() } else { flat.sinks(tree, &|p, n| want.nodes.iter().any(|w| w.0 == p && w.1 == n.id)) };
		let sinks: Vec<usize> = composite.iter().chain(&viewer).chain(&files).chain(&nodes).map(|s| s.op).collect();
		let mut out = Outputs { notes: std::mem::take(&mut flat.notes), ..Default::default() };
		if sinks.is_empty() {
			return Ok(out);
		}
		let ops = flat.ops;
		let mut x = run::Exec::new(i, &ops, &self.card, &mut shelf, &sinks, !want.nodes.is_empty());
		let mut fails: Vec<Note> = Vec::new();
		let mut fail = |op: usize, e: anyhow::Error| fails.push(Note { node: ops[op].name.clone(), id: (ops[op].path.to_vec(), ops[op].node.id), text: format!("{e:#}"), error: true });
		for (s, to) in [(&composite, &mut out.composite), (&viewer, &mut out.viewer)] {
			if let Some(s) = s {
				match x.whole(s.op, "Image") {
					Ok(t) => *to = Some(t),
					Err(e) => fail(s.op, e),
				}
			}
		}
		for s in &files {
			let o = &ops[s.op];
			let mut layers = Vec::new();
			for k in o.socks.inputs.iter().filter(|k| o.linked(&k.name)) {
				match x.whole(s.op, &k.name) {
					Ok(t) => layers.push((k.name.clone(), k.kind, t)),
					Err(e) => fail(s.op, e),
				}
			}
			out.files.push(FileOut { node: o.node.clone(), layers });
		}
		for s in &nodes {
			let o = &ops[s.op];
			// what a node gives, or what it is given when it gives nothing
			let r = match o.socks.outputs.first() {
				_ if !s.out.is_empty() => x.picture(s.op, &s.out),
				Some(k) => x.picture(s.op, &k.name),
				None if !o.socks.inputs.is_empty() => x.whole(s.op, &o.socks.inputs[0].name),
				None => continue,
			};
			match r {
				Ok(t) => out.nodes.push(((s.path.to_vec(), s.id), t)),
				Err(e) => fail(s.op, e),
			}
		}
		out.kernels = x.kernels;
		out.notes.extend(x.finish()?);
		out.notes.extend(fails);
		if i.keep {
			shelf.tidy(self.limit);
		} else {
			shelf.clear();
		}
		Ok(out)
	}
	/// A picture as four numbers per pixel in memory of the card. The next call writes to the same place.
	pub fn lay(&self, t: &Tex) -> Result<wgpu::Buffer> {
		self.card.lay(t)
	}
	/// Numbers of a picture, four per pixel; one-number pictures give (v, 0, 0, 1).
	pub fn read(&self, t: &Tex) -> Result<Vec<[f32; 4]>> {
		read(&self.card.gpu, t)
	}
}
fn read(gpu: &Gpu, t: &Tex) -> Result<Vec<[f32; 4]>> {
	let b = gpu.read_texture(&t.tex)?;
	Ok(match t.format() {
		wgpu::TextureFormat::Rgba16Float => b.par_chunks_exact(8).map(|p| std::array::from_fn(|i| half::f16::from_le_bytes([p[i * 2], p[i * 2 + 1]]).to_f32())).collect(),
		wgpu::TextureFormat::R32Float => b.par_chunks_exact(4).map(|p| [f32::from_le_bytes(p.try_into().unwrap()), 0.0, 0.0, 1.0]).collect(),
		wgpu::TextureFormat::Rgba32Float => bytemuck::allocation::pod_collect_to_vec(&b),
		f => return Err(anyhow!("cannot read {f:?}")),
	})
}

/// Pictures with names of their own beside the render: what materials give out (`aov:Name`, `aov:Name:float` in
/// `scene/render/passes`) and light by the group of its source (`group:Name`, a picture called `Combined_Name`).
pub fn own_passes(s: &Scene) -> Vec<(String, SocketKind, &str)> {
	s.render
		.passes
		.iter()
		.map(|p| p.trim())
		.filter_map(|w| match w.split_once(':')? {
			("aov", n) => Some(n.strip_suffix(":float").map_or((n.to_string(), SocketKind::Color, w), |n| (n.to_string(), SocketKind::Float, w))),
			("group", n) => Some((format!("Combined_{n}"), SocketKind::Color, w)),
			_ => None,
		})
		.collect()
}

/// Work a tree out once.
pub fn run(gpu: Arc<Gpu>, tree: &NodeTree, i: &Inputs, want: &Want) -> Result<(Comp, Outputs)> {
	let c = Comp::new(gpu);
	let o = c.run(tree, i, want)?;
	Ok((c, o))
}

/// Register the nodes. Safe to call more than once.
pub fn init() {
	static ONCE: std::sync::Once = std::sync::Once::new();
	ONCE.call_once(|| {
		r3d_nodes::init();
		run::register_slots();
		nodes::register_all();
		ops::register_all();
	});
}

pub(crate) fn hash_path(p: &std::path::Path, h: &mut FxHasher) {
	p.hash(h);
	if let Ok(m) = std::fs::metadata(p) {
		m.len().hash(h);
		if let Ok(t) = m.modified() {
			t.hash(h);
		}
	}
	h.write_u8(1);
}
