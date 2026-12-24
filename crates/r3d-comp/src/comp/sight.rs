//! The graph for the eye: over the picture of a view while it is being rendered, and small pictures for the node editor.
use super::card::Tex;
use super::ops::table;
use super::{Comp, Data, Inputs, Note, Plate, Want, finish, fresh};
use anyhow::{Result, bail};
use r3d_core::{Document, Grade, Lens, NodeTree};
use r3d_gpu::Gpu;
use r3d_render::Layers;
use rustc_hash::{FxHashMap, FxHasher};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use wgpu::Buffer;

/// Light on the card on its way to the screen.
pub struct Picture<'a> {
	/// colour times cover, and cover: four numbers per pixel
	pub buffer: &'a Buffer,
	/// numbers from one pixel to the next
	pub stride: u32,
	/// what the numbers are multiplied by
	pub scale: f32,
	pub size: (u32, u32),
	/// changes with the picture
	pub seen: u64,
	/// what the camera sees, in pixels: left, top, width, height
	pub rect: [f32; 4],
	pub lens: Option<Lens>,
	pub frame: f64,
	/// the passes, when they are there: they may be of an earlier picture
	pub layers: Option<&'a Arc<Layers>>,
}

/// The compositor of a view, with what it made last.
#[derive(Default)]
pub struct Pane {
	comp: Option<Arc<Comp>>,
	plates: FxHashMap<String, Plate>,
	image: u64,
	layers: Option<(Arc<Layers>, Vec<String>)>,
	out: Option<(u64, Option<Buffer>)>,
	pub notes: Vec<Note>,
}
impl Pane {
	/// The picture through the graph of the scene as four numbers per pixel, and a number that changes with it. None when the
	/// graph ends in nothing.
	pub fn show(&mut self, gpu: &Arc<Gpu>, doc: &Document, root: Option<PathBuf>, p: &Picture) -> Result<Option<(Buffer, u64)>> {
		let s = doc.active_scene();
		let mut h = FxHasher::default();
		(doc.scenes.stamp(), doc.node_groups.stamp(), doc.images.stamp(), p.frame.to_bits(), p.seen, p.size, p.rect.map(f32::to_bits), p.layers.map(Arc::as_ptr)).hash(&mut h);
		let key = h.finish();
		if let Some((k, b)) = &self.out
			&& *k == key
		{
			return Ok(b.clone().map(|b| (b, key)));
		}
		let comp = match &self.comp {
			Some(c) if Arc::ptr_eq(c.gpu(), gpu) => c.clone(),
			_ => self.comp.insert(Arc::new(Comp::new(gpu.clone()))).clone(),
		};
		// passes stay what they are while the light gets better
		let names = finish::used(doc, &s.compositor);
		let same = matches!((&self.layers, p.layers), (Some(a), Some(b)) if Arc::ptr_eq(&a.0, b) && a.1 == names);
		if let Some(l) = p.layers.filter(|_| !same) {
			self.plates = finish::plates(l, &l.color, Some(&names), !s.render.transparent);
			self.layers = Some((l.clone(), names));
			self.image = 0;
		}
		if self.image != p.seen || p.seen == 0 {
			// a background that belongs to the picture cannot be seen through
			let solid = !s.render.transparent;
			let data = || Data::Buffer(p.buffer.clone(), p.scale);
			let image = Plate { key: fresh(), width: p.size.0, height: p.size.1, channels: if solid { 3 } else { 4 }, color: true, stride: p.stride, first: 0, data: data() };
			let alpha = if solid { Plate::new(1, 1, 1, false, vec![1.0]) } else { Plate { key: fresh(), channels: 1, color: false, first: 3, data: data(), ..image.clone() } };
			self.plates.insert("Image".into(), image);
			self.plates.insert("Alpha".into(), alpha);
			self.image = p.seen;
		}
		let mut i = Inputs::new(doc, p.size, &self.plates);
		(i.frame, i.rect, i.root) = (p.frame, p.rect, root);
		i.lens = p.lens.or(i.lens);
		let o = comp.run(&s.compositor, &i, &Want::composite())?;
		self.notes = o.notes;
		let b = o.composite.map(|t| comp.lay(&t)).transpose()?;
		self.out = Some((key, b.clone()));
		Ok(b.map(|b| (b, key)))
	}
}

/// A small picture of what a node gives, as the screen shows it: red, green, blue and cover, top row first.
#[derive(Clone)]
pub struct Thumb {
	pub width: u32,
	pub height: u32,
	pub px: Vec<u8>,
}
/// Small pictures of many nodes at once, at most `most` pixels wide, by the group nodes round them and their id. `i` says what
/// the graph is worked out with; use a compositor of its own for these, so that large pictures stay on the shelf of the other.
#[allow(clippy::type_complexity)]
pub fn thumbs(c: &Comp, tree: &NodeTree, i: &Inputs, nodes: &[(Vec<u32>, u32)], grade: &Grade, most: u32) -> Result<(Vec<((Vec<u32>, u32), Thumb)>, Vec<Note>)> {
	let k = (most.max(8) as f32 / i.size.0.max(1) as f32).min(1.0);
	let (w, h) = (((i.size.0 as f32 * k) as u32).max(1), ((i.size.1 as f32 * k) as u32).max(1));
	let small = Inputs { size: (w, h), rect: i.rect.map(|v| v * k), precise: false, keep: true, ..i.clone() };
	let o = c.run(tree, &small, &Want { nodes: nodes.to_vec(), composite: true, viewer: true, ..Default::default() })?;
	if o.nodes.is_empty() {
		return Ok((Vec::new(), o.notes));
	}
	let across = (8192 / w).clamp(1, 16).min(o.nodes.len() as u32);
	let all = sheet(c, &small, &o.nodes.iter().map(|n| &*n.1).collect::<Vec<_>>(), (w, h), across, grade)?;
	let row = (w * across * 4) as usize;
	let out = o.nodes.into_iter().enumerate().map(|(n, (id, _))| {
		let at = ((n as u32 % across * w * 4) as usize, (n as u32 / across * h) as usize);
		(id, Thumb { width: w, height: h, px: (0..h as usize).flat_map(|y| &all[(at.1 + y) * row + at.0..][..w as usize * 4]).copied().collect() })
	});
	Ok((out.collect(), o.notes))
}
/// Pictures as the screen shows them, side by side: `across` of them in a row.
fn sheet(c: &Comp, i: &Inputs, list: &[&Tex], (w, h): (u32, u32), across: u32, grade: &Grade) -> Result<Vec<u8>> {
	let to = c.card.tex(w * across, h * (list.len() as u32).div_ceil(across), wgpu::TextureFormat::Rgba8Unorm)?;
	let mut shelf = c.shelf.lock();
	let mut x = super::run::Exec::new(i, &[], &c.card, &mut shelf, &[], false);
	// a hard edge at white is too much for the table
	let plain = r3d_render::view::view_kind(grade) == 5 && grade.gamma == 1.0;
	let look = x.kept(super::run::hash_all(&("screen", grade)), |x| table(x, 1024, &r3d_render::color::view::table(grade)))?;
	for (n, t) in list.iter().enumerate() {
		let kind = match t.format() {
			wgpu::TextureFormat::R32Float => 1.0,
			wgpu::TextureFormat::Rgba32Float if !i.precise => 2.0,
			_ => 0.0,
		};
		let at = (n as u32 % across * w, n as u32 / across * h);
		x.run_with("cw_thumb", &[kind, grade.exposure.exp2(), at.0 as f32, at.1 as f32, plain as u32 as f32], &[t, &look], &[], &[&to], Some([t.w.min(w).div_ceil(8), t.h.min(h).div_ceil(8)]))?;
	}
	x.finish()?;
	drop(shelf);
	c.card.gpu.read_texture(&to.tex)
}
/// What the Viewer node of the scene shows of the last render, or the finished picture where there is no Viewer: the size, red,
/// green and blue bytes, and what went wrong.
pub fn viewed(c: &Comp, doc: &Document, root: Option<PathBuf>, frame: f64) -> Result<(Thumb, Vec<Note>)> {
	let s = doc.active_scene();
	let last = finish::last();
	let none = FxHashMap::default();
	let i = latest(doc, root, frame, last.as_deref(), &none);
	let viewer = s.compositor.by_kind("image_viewer").is_some();
	let o = c.run(&s.compositor, &i, &Want { viewer, composite: !viewer, ..Default::default() })?;
	let Some(t) = o.viewer.or(o.composite) else { bail!("{}", o.notes.first().map_or("the graph ends in nothing".into(), |n| format!("{}: {}", n.node, n.text))) };
	Ok((Thumb { width: t.w, height: t.h, px: sheet(c, &i, &[&t], (t.w, t.h), 1, &s.grade)? }, o.notes))
}
/// The last render and its frame, or a canvas as large as the scene wants when nothing was rendered yet.
fn latest<'a>(doc: &'a Document, root: Option<PathBuf>, frame: f64, last: Option<&'a finish::Last>, none: &'a FxHashMap<String, Plate>) -> Inputs<'a> {
	if let Some(l) = last {
		return l.inputs(doc, root);
	}
	let r = &doc.active_scene().render;
	let size = ((r.width * r.scale / 100).clamp(1, 16384) as u32, (r.height * r.scale / 100).clamp(1, 16384) as u32);
	Inputs { root, frame, ..Inputs::new(doc, size, none) }
}

/// Small pictures for the node editor, made again only when the graph, the render or the frame is another one.
#[derive(Default)]
pub struct Previews {
	comp: Option<Comp>,
	seen: u64,
	list: FxHashMap<(Vec<u32>, u32), Thumb>,
	pub notes: Vec<Note>,
}
impl Previews {
	/// Bring the pictures of these nodes of the scene's graph (by the group nodes round them and their id) up to date. True when
	/// they are other ones than before.
	pub fn update(&mut self, gpu: &Arc<Gpu>, doc: &Document, root: Option<PathBuf>, frame: f64, nodes: &[(Vec<u32>, u32)], most: u32) -> Result<bool> {
		let last = finish::last();
		let mut h = FxHasher::default();
		(doc.scenes.stamp(), doc.node_groups.stamp(), doc.images.stamp(), last.as_ref().map(Arc::as_ptr), frame.to_bits(), nodes, most).hash(&mut h);
		let key = h.finish().max(1);
		if key == self.seen {
			return Ok(false);
		}
		self.seen = key;
		let none = FxHashMap::default();
		let i = latest(doc, root, frame, last.as_deref(), &none);
		let s = doc.active_scene();
		let c = self.comp.get_or_insert_with(|| Comp::new(gpu.clone()));
		let (l, notes) = thumbs(c, &s.compositor, &i, nodes, &s.grade, most)?;
		(self.list, self.notes) = (l.into_iter().collect(), notes);
		Ok(true)
	}
	pub fn get(&self, node: &(Vec<u32>, u32)) -> Option<&Thumb> {
		self.list.get(node)
	}
}
