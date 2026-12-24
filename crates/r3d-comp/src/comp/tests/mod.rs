//! Graphs against formulas and against pixels worked out here in the slowest way.
mod color;
mod files;
mod graph;
mod key;
mod light;
mod place;
mod speed;

use super::*;
use r3d_core::{TreeKind, Value};
use serde_json::{Value as Json, json};

pub type Px = [f32; 4];

/// A little graph and what it is worked out with.
pub struct G {
	pub doc: Document,
	pub t: NodeTree,
	pub plates: FxHashMap<String, Plate>,
	pub size: (u32, u32),
	pub rect: Option<[f32; 4]>,
	pub frame: f64,
	pub comp: Option<Comp>,
	pub root: Option<PathBuf>,
	/// whole floats
	pub precise: bool,
	pub kernels: usize,
	pub notes: Vec<Note>,
}
impl G {
	pub fn new(w: u32, h: u32) -> Option<G> {
		let gpu = Gpu::shared().ok()?;
		let mut doc = r3d_core::commands::start_scene();
		let r = &mut doc.scenes.get_mut(doc.scene).unwrap().render;
		(r.width, r.height, r.scale) = (w as i32, h as i32, 100);
		Some(G { doc, t: NodeTree::new(TreeKind::Compositor), plates: FxHashMap::default(), size: (w, h), rect: None, frame: 1.0, comp: Some(Comp::new(gpu)), root: None, precise: true, kernels: 0, notes: Vec::new() })
	}
	/// A picture by a formula of the pixel; `Image` and `Alpha` are the render.
	pub fn plate(&mut self, name: &str, f: impl Fn(f32, f32) -> Px) {
		let (w, h) = (self.size.0 as usize, self.size.1 as usize);
		let v: Vec<f32> = (0..w * h).flat_map(|i| f((i % w) as f32 + 0.5, (i / w) as f32 + 0.5)).collect();
		self.plates.insert(name.into(), Plate::new(w, h, 4, true, v));
	}
	pub fn numbers(&mut self, name: &str, f: impl Fn(f32, f32) -> f32) {
		let (w, h) = (self.size.0 as usize, self.size.1 as usize);
		let v: Vec<f32> = (0..w * h).map(|i| f((i % w) as f32 + 0.5, (i / w) as f32 + 0.5)).collect();
		self.plates.insert(name.into(), Plate::new(w, h, 1, false, v));
	}
	pub fn vectors(&mut self, name: &str, f: impl Fn(f32, f32) -> Px) {
		self.plate(name, f);
		self.plates.get_mut(name).unwrap().color = false;
	}
	/// Add a node: `params` settings, `inputs` values of sockets.
	pub fn node(&mut self, kind: &str, params: Json, inputs: Json) -> u32 {
		let map = |j: Json| j.as_object().unwrap().iter().map(|(k, v)| (k.clone(), Value::from_json(v))).collect();
		let n = Node { name: self.t.unique_name(kind), kind: kind.into(), params: map(params), inputs: map(inputs), ..Default::default() };
		self.t.add(n)
	}
	pub fn link(&mut self, a: u32, out: &str, b: u32, socket: &str) {
		self.t.link(a, out, b, socket, false);
	}
	/// A node with the render in one of its sockets.
	pub fn on_render(&mut self, kind: &str, params: Json, inputs: Json, socket: &str) -> u32 {
		let r = self.layers();
		let n = self.node(kind, params, inputs);
		self.link(r, "Image", n, socket);
		n
	}
	pub fn layers(&mut self) -> u32 {
		match self.t.by_kind("render_layers") {
			Some(n) => n.id,
			None => self.node("render_layers", json!({}), json!({})),
		}
	}
	pub fn set(&mut self, n: u32, param: &str, v: Json) {
		self.t.node_mut(n).unwrap().params.insert(param.into(), Value::from_json(&v));
	}
	pub fn put(&mut self, n: u32, socket: &str, v: Json) {
		self.t.node_mut(n).unwrap().inputs.insert(socket.into(), Value::from_json(&v));
	}
	pub fn inputs(&self) -> Inputs<'_> {
		let mut i = Inputs::new(&self.doc, self.size, &self.plates);
		(i.frame, i.precise, i.root) = (self.frame, self.precise, self.root.clone());
		if let Some(r) = self.rect {
			i.rect = r;
		}
		i
	}
	/// What an output looks like through a Viewer.
	pub fn try_see(&mut self, n: u32, out: &str) -> Result<Vec<Px>> {
		let v = match self.t.by_kind("image_viewer") {
			Some(v) => v.id,
			None => self.node("image_viewer", json!({}), json!({})),
		};
		self.link(n, out, v, "Image");
		let c = self.comp.take().unwrap();
		let r = c.run(&self.t, &self.inputs(), &Want { viewer: true, ..Default::default() });
		let r = r.and_then(|o| Ok((o.viewer.as_ref().map(|t| c.read(t)).transpose()?, o.kernels, o.notes)));
		self.comp = Some(c);
		let (p, kernels, notes) = r?;
		(self.kernels, self.notes) = (kernels, notes);
		if let Some(n) = self.notes.iter().find(|n| n.error) {
			return Err(anyhow!("{}: {}", n.node, n.text));
		}
		p.ok_or_else(|| anyhow!("nothing to see"))
	}
	#[track_caller]
	pub fn see(&mut self, n: u32, out: &str) -> Vec<Px> {
		self.try_see(n, out).unwrap_or_else(|e| panic!("{e:#}"))
	}
	pub fn at(&self, v: &[Px], x: u32, y: u32) -> Px {
		v[(y * self.size.0 + x) as usize]
	}
}
#[track_caller]
pub fn near(a: Px, b: Px, eps: f32) {
	assert!(a.iter().zip(&b).all(|(a, b)| (a - b).abs() <= eps), "{a:?} is not {b:?}");
}
pub fn total(v: &[Px]) -> [f64; 4] {
	v.iter().fold([0.0; 4], |s, p| std::array::from_fn(|i| s[i] + p[i] as f64))
}
/// Largest difference of two pictures.
pub fn apart(a: &[Px], b: &[Px]) -> f32 {
	a.iter().zip(b).flat_map(|(a, b)| (0..4).map(move |i| (a[i] - b[i]).abs())).fold(0.0, f32::max)
}
/// Something with edges, light above 1, cover and soft parts.
pub fn scenery(w: f32, h: f32) -> impl Fn(f32, f32) -> Px {
	move |x, y| {
		let (u, v) = (x / w, y / h);
		let c = ((u * 9.0).floor() + (v * 5.0).floor()) % 2.0;
		let sun = if (u - 0.7).hypot((v - 0.3) * h / w) < 0.04 { 12.0 } else { 0.0 };
		let a = (4.0 * u.min(1.0 - u) + 0.3).min(1.0);
		[(u * 0.8 + sun) * a, (c * 0.5 + 0.1 + sun * 0.8) * a, (v * 0.6 + sun * 0.4) * a, a]
	}
}
