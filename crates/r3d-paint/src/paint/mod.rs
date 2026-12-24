//! Painting colours and textures: on the surface of a mesh, across the edges of its UV islands, or flat on an image.
pub mod canvas;
pub mod cmd;
pub mod compose;
pub mod layers;
pub mod pixels;
#[cfg(test)]
mod tests;
pub mod texels;
pub mod vertex;

use crate::aim::{Aim, Axes, Dab, Usual};
use crate::sculpt::{brush as clay, masks};
use crate::shape::{self, Shape};
use crate::stroke::{Falloff, Method, Place, Rgba, Texture, Tip, Way, encode, random};
use anyhow::{Context, Result, anyhow, bail};
use canvas::{Canvas, Channel, Copy3, Ground};
use glam::{Mat3, Quat, Vec2, Vec3, Vec4};
use pixels::{Format, Source};
use r3d_core::*;
use r3d_eval::{Evaluator, Options, World};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use vertex::Verts;

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "snake_case")]
pub enum What {
	/// Puts colour on
	#[default]
	Draw,
	/// Blurs what is there
	Soften,
	/// Drags what is there along
	Smear,
	/// Copies from another place, see `source`
	Clone,
	/// Makes transparent; on a mask, dark
	Erase,
}
pub const BRUSHES: [(What, &str, &str, &str); 5] = [
	(What::Draw, "draw", "Draw", "Puts colour on"),
	(What::Soften, "soften", "Soften", "Blurs what is there"),
	(What::Smear, "smear", "Smear", "Drags what is there along"),
	(What::Clone, "clone", "Clone", "Copies from another place"),
	(What::Erase, "erase", "Erase", "Makes transparent"),
];
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum On {
	/// Vertex colours in vertex paint mode; else the layers of the material, else its image, else vertex colours
	#[default]
	Auto,
	Vertex,
	/// The image named in `image`, else the one the material shows as its colour
	Image,
	/// The active layer of the material, see paint.setup
	Layers,
}

params! {
	/// A paint brush.
	#[derive(serde::Serialize, PartialEq)]
	pub struct Settings {
		brush: What,
		/// #rrggbb, a name, or linear red, green, blue and alpha. Without any colour or number the brush paints white
		color: Option<Rgba>,
		/// These paint further maps of a layer in the same stroke
		metallic: Option<f32>,
		roughness: Option<f32>,
		/// 0.5 is level ground
		height: Option<f32>,
		emission: Option<Rgba>,
		alpha: Option<f32>,
		/// What a brush puts on a mask: 1 shows, 0 hides
		value: f32 = 1.0,
		blend: BlendMode,
		/// Passes of one stroke add up
		accumulate: bool,
		/// Go through to the far side of thin parts too. Else only what looks the way of the brush, or of the viewer, gets paint
		through: bool,
		/// Colour changes, transparency stays
		lock_alpha: bool,
		/// Soften: how far a dab looks, in pixels
		blur: f32 = 2.0,
		/// Paint the colours of this picture instead of one colour
		picture: Texture,
		/// Every dab gets another colour, by up to this much (0 to 1)
		vary: f32,
		/// Clone: the place that comes to lie under the first point
		source: Option<[f32; 3]>,
		/// What is masked in sculpt mode stays
		use_mask: bool = true,
		/// Only the selected faces
		selected: bool,
		/// Only the face set of the first point
		auto_face_sets: bool,
		/// Only the part of the mesh that hangs together with the first point
		auto_topology: bool,
		/// Only valleys (up to 1) or only ridges (down to -1)
		auto_cavity: f32,
	}
	#[derive(serde::Serialize, PartialEq)]
	pub struct Target {
		/// Name of the object; empty = the active one
		object: String,
		on: On,
		/// Name of an image; its place on the surface is that of the UV map
		image: String,
		/// Name of one of the materials of the object; empty = all of them
		material: String,
		/// Name of a layer; empty = the active one
		layer: String,
		/// Work on the mask of the layer. Without it, the setting of the material counts
		mask: Option<bool>,
		/// Points and the radius are pixels of the picture, counted from its upper left corner
		flat: bool,
		/// Flat: what goes over one edge comes in at the other
		wrap: bool,
	}
	#[derive(serde::Serialize, PartialEq)]
	pub struct Stroke {
		#[serde(flatten)]
		target: Target,
		#[serde(flatten)]
		tip: Settings,
		#[serde(flatten)]
		way: Way,
	}
}

/// Where the pixels of a channel go.
#[derive(Clone, Debug)]
enum Goes {
	Image(Id<Image>),
	Map(Id<Material>, String, String),
	Mask(Id<Material>, String),
}
/// What of a mesh may be painted: per vertex and per face; empty = everything.
#[derive(Default)]
struct Free {
	verts: Vec<f32>,
	faces: Vec<bool>,
}
/// Meshes as they are shown, and what brushes need to find their way on them.
#[derive(Default)]
struct Easel {
	eval: Option<Arc<Evaluator>>,
	shapes: Vec<(Buf<Vec3>, Buf<u32>, usize, Arc<Shape>)>,
}
fn easel(s: &mut Session) -> &mut Easel {
	s.ext::<Easel>()
}
/// The mesh of an object after its modifiers.
pub fn evaluated(s: &mut Session, o: Id<Object>) -> Result<Mesh> {
	let ev = easel(s).eval.get_or_insert_with(|| Arc::new(Evaluator::new())).clone();
	let t = s.doc.active_scene().frame;
	let doc = ev.at(&s.doc, t);
	let g = ev.geometry(&doc, &World::new(&doc), o, &Options { time: t, render: false, aspect: 1.0, camera: Id::NONE });
	g.and_then(|g| g.mesh.clone()).filter(|m| m.faces() > 0).ok_or_else(|| anyhow!("'{}' has no surface to paint", s.doc.objects.get(o).map_or("", |o| &o.name)))
}
/// The surface in the form brushes need, kept until it changes.
pub fn shape(s: &mut Session, m: &Mesh) -> Arc<Shape> {
	let hidden = m.attrs.get(attr::HIDE_FACE).map_or(0, |a| a.data.key());
	let l = &mut easel(s).shapes;
	if let Some(i) = l.iter().position(|x| x.0.same(&m.positions) && x.1.same(&m.corner_verts) && x.2 == hidden) {
		let x = l.remove(i);
		l.push(x);
	} else {
		l.push((m.positions.clone(), m.corner_verts.clone(), hidden, Arc::new(Shape::new(m, &m.positions))));
		if l.len() > 2 {
			l.remove(0);
		}
	}
	l.last().unwrap().3.clone()
}
/// Image a material shows as its colour.
pub fn color_image(doc: &Document, m: Id<Material>) -> Option<Id<Image>> {
	let t = &doc.materials.get(m)?.nodes;
	let look = |n: &Node| n.params.get("image").or_else(|| n.inputs.get("image")).and_then(|v| match v { Value::Ref(r) => r.id::<Image>(), _ => None }).filter(|i| doc.images.get(*i).is_some());
	// what is plugged into the colour of a surface, through any nodes between
	let mut stack: Vec<u32> = t.links.iter().filter(|l| matches!(l.to_socket.as_str(), "Base Color" | "Color" | "Emission Color") && t.node(l.to).is_some_and(|n| n.kind.starts_with("bsdf") || n.kind == "emission")).map(|l| l.from).collect();
	let mut seen = Vec::new();
	while let Some(k) = stack.pop() {
		if seen.contains(&k) {
			continue;
		}
		seen.push(k);
		if let Some(i) = t.node(k).filter(|n| n.kind == "tex_image").and_then(look) {
			return Some(i);
		}
		stack.extend(t.links.iter().filter(|l| l.to == k).map(|l| l.from));
	}
	t.nodes.iter().filter(|n| n.kind == "tex_image").find_map(look)
}
/// Materials of the faces of an object: slot by slot.
pub fn slots(doc: &Document, o: Id<Object>, m: &Mesh) -> Vec<Option<Id<Material>>> {
	let ob = doc.objects.get(o).unwrap();
	let mut used = vec![false; 1];
	(0..m.faces()).for_each(|f| {
		let k = m.material_of(f);
		if k >= used.len() {
			used.resize(k + 1, false);
		}
		used[k] = true;
	});
	(0..used.len()).map(|i| doc.material_in(ob, i).or_else(|| m.materials.get(i).copied()).filter(|_| used[i]).filter(|m| doc.materials.get(*m).is_some())).collect()
}
/// Room for the pixels of an image that has none yet.
fn filled(i: &Image) -> Image {
	let mut i = i.clone();
	if matches!(i.pixels, Pixels::None) && i.width > 0 && i.height > 0 {
		let c = if i.color_space == ColorSpace::Srgb { encode(i.generated_color) } else { i.generated_color };
		let px = (c.clamp(Vec4::ZERO, Vec4::ONE) * 255.0 + 0.5).to_array().map(|x| x as u8);
		i.pixels = Pixels::U8(px.repeat((i.width * i.height) as usize).into());
	}
	i
}

impl Settings {
	/// What the brush puts on every map, linear.
	pub fn values(&self) -> Vec<(&'static str, Vec4)> {
		let n = |v: f32| Vec4::new(v, v, v, 1.0);
		let mut l = Vec::new();
		l.extend(self.color.map(|c| ("base_color", Vec4::from(c))));
		l.extend(self.metallic.map(|v| ("metallic", n(v))));
		l.extend(self.roughness.map(|v| ("roughness", n(v))));
		l.extend(self.height.map(|v| ("height", n(v))));
		l.extend(self.emission.map(|c| ("emission", Vec4::from(c))));
		l.extend(self.alpha.map(|v| ("alpha", n(v))));
		if l.is_empty() && self.brush == What::Draw {
			l.push(("base_color", Vec4::ONE));
		}
		l
	}
	fn color(&self) -> Vec4 {
		self.color.map_or(Vec4::ONE, Vec4::from)
	}
}

/// What a stroke, a fill or a gradient works on.
pub struct Work {
	pub shape: Option<Arc<Shape>>,
	pub canvases: Vec<Canvas>,
	goes: Vec<Goes>,
	pub verts: Option<(Id<Mesh>, Verts)>,
	mesh: Option<Mesh>,
	pub size: f32,
	pub flat: bool,
}
impl Work {
	pub fn open(s: &mut Session, t: &Target, set: &Settings) -> Result<Work> {
		let mut w = Work { shape: None, canvases: Vec::new(), goes: Vec::new(), verts: None, mesh: None, size: 1.0, flat: t.flat };
		let named = |s: &Session| s.doc.find::<Image>(&t.image).ok_or_else(|| anyhow!("no image '{}'", t.image));
		if t.flat && !t.image.is_empty() && t.on != On::Layers {
			let i = named(s)?;
			return w.with_image(s, i, None, set);
		}
		let o = s.object(&t.object)?;
		let id = s.doc.objects.get(o).and_then(|o| o.data_id::<Mesh>());
		let vertex = t.on == On::Vertex || (t.on == On::Auto && s.mode == Mode::VertexPaint);
		if vertex {
			if t.flat {
				bail!("`flat` counts in pixels of a picture, and vertex colours are none");
			}
			return w.with_vertices(s, id.context("only a mesh has vertex colours")?, set);
		}
		let m = evaluated(s, o)?;
		let slot = slots(&s.doc, o, &m);
		if !t.image.is_empty() {
			let i = named(s)?;
			return w.with_image(s, i, Some((o, m, None)), set);
		}
		// materials may be in several slots
		let mut by: Vec<(Id<Material>, Vec<usize>)> = Vec::new();
		for (k, x) in slot.iter().enumerate() {
			if let Some(x) = x {
				match by.iter_mut().find(|b| b.0 == *x) {
					Some(b) => b.1.push(k),
					None => by.push((*x, vec![k])),
				}
			}
		}
		if !t.material.is_empty() {
			by.retain(|b| s.doc.materials.get(b.0).unwrap().name == t.material);
			if by.is_empty() {
				bail!("no face has the material '{}'", t.material);
			}
		}
		if t.flat {
			// one picture at a time
			by.sort_by_key(|b| s.doc.materials.get(b.0).unwrap().paint.is_empty());
			by.truncate(1);
		}
		let layered = |m: &Id<Material>| !s.doc.materials.get(*m).unwrap().paint.is_empty();
		let on = match t.on {
			On::Auto if by.iter().any(|b| layered(&b.0)) => On::Layers,
			On::Auto if by.iter().any(|b| color_image(&s.doc, b.0).is_some()) => On::Image,
			On::Auto if s.mode == Mode::TexturePaint || t.flat => bail!("'{}' has no texture to paint; run paint.setup first", s.doc.objects.get(o).unwrap().name),
			On::Auto => return w.with_vertices(s, id.context("only a mesh has vertex colours; run paint.setup for textures")?, set),
			x => x,
		};
		if on == On::Layers {
			by.retain(|b| layered(&b.0));
			if by.is_empty() {
				bail!("the material has no paint layers; run paint.setup first");
			}
			for (k, (mat, l)) in by.iter().enumerate() {
				match w.with_layer(s, *mat, l, t, set, &m) {
					Ok(()) => {}
					// other materials of the object need not have that layer
					Err(e) if by.len() == 1 || (k + 1 == by.len() && w.canvases.is_empty()) => return Err(e),
					Err(_) => {}
				}
			}
			if !t.flat {
				w = w.on_mesh(s, o, m);
			}
			return Ok(w);
		}
		for (mat, l) in &by {
			if let Some(i) = color_image(&s.doc, *mat) {
				w = w.with_image(s, i, Some((o, m.clone(), Some(l.clone()))), set)?;
			}
		}
		if w.canvases.is_empty() {
			bail!("the material shows no image; run paint.setup, or name an `image`");
		}
		Ok(w)
	}
	fn on_mesh(mut self, s: &mut Session, o: Id<Object>, m: Mesh) -> Work {
		let _ = o;
		if self.shape.is_none() {
			let sh = shape(s, &m);
			self.size = sh.size();
			self.shape = Some(sh);
			self.mesh = Some(m);
		}
		self
	}
	fn with_vertices(mut self, s: &mut Session, id: Id<Mesh>, set: &Settings) -> Result<Work> {
		let m = s.doc.meshes.get(id).context("the mesh is gone")?.clone();
		if m.faces() == 0 {
			bail!("the mesh has no faces to paint");
		}
		let sh = shape(s, &m);
		let free = Free::of(&m, set).verts_only(&m, &sh);
		let name = if m.active_color.is_empty() { attr::COLOR } else { &m.active_color };
		self.size = sh.size();
		self.verts = Some((id, Verts::new(&m, sh.clone(), name, set.color(), free)));
		(self.shape, self.mesh) = (Some(sh), Some(m));
		Ok(self)
	}
	/// `on`: a mesh and the slots whose faces show the image; without it the image lies flat.
	fn with_image(mut self, s: &mut Session, id: Id<Image>, on: Option<(Id<Object>, Mesh, Option<Vec<usize>>)>, set: &Settings) -> Result<Work> {
		let mut tiles = vec![(1001, id)];
		if on.is_some() && !self.flat {
			tiles.extend(r3d_nodes::shader::udim_tiles(&s.doc, id));
		}
		for (n, id) in tiles {
			let i = filled(s.doc.images.get(id).context("the image is gone")?);
			let (before, format) = Source::picture(&i).ok_or_else(|| anyhow!("the image '{}' has no pixels", i.name))?;
			let (w, h) = (i.width as usize, i.height as usize);
			let srgb = i.color_space == ColorSpace::Srgb && format == Format::Color;
			let c = set.color();
			let ch = Channel::new(self.goes.len(), format, before, if srgb { encode(c) } else { c }, srgb, true);
			let ground = match &on {
				Some((_, m, l)) if !self.flat => {
					let uv = texels::uv_map(m, "").context("the mesh has no UV map; unwrap it first")?;
					Ground::Surface(texels::of(m, uv, w, h, 8, ((n - 1001) % 10, (n - 1001) / 10), l.as_deref()))
				}
				_ => Ground::Flat(w, h),
			};
			self.goes.push(Goes::Image(id));
			let guard = on.as_ref().and_then(|x| Free::of(&x.1, set).guard(&x.1, &ground));
			self.size = self.size.max(if self.flat || on.is_none() { w.max(h) as f32 } else { 0.0 });
			self.canvases.push(Canvas::new(ground, vec![ch], guard));
		}
		Ok(match on {
			Some((o, m, _)) if !self.flat => self.on_mesh(s, o, m),
			_ => { self.flat = true; self }
		})
	}
	fn with_layer(&mut self, s: &Session, mat: Id<Material>, slots: &[usize], t: &Target, set: &Settings, m: &Mesh) -> Result<()> {
		let p = &s.doc.materials.get(mat).unwrap().paint;
		let name = if t.layer.is_empty() { &p.active } else { &t.layer };
		let Some(l) = p.layer(name) else {
			bail!(if p.layers.is_empty() { "there is no layer yet; add one with paint.layer_add".to_string() } else { format!("no layer '{name}'; there are {}", p.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>().join(", ")) });
		};
		let (w, h) = (p.width as usize, p.height as usize);
		let ground = if t.flat {
			Ground::Flat(w, h)
		} else {
			let uv = texels::uv_map(m, &p.uv).with_context(|| format!("the mesh has no UV map{}", if p.uv.is_empty() { "; unwrap it first".into() } else { format!(" '{}'", p.uv) }))?;
			Ground::Surface(texels::of(m, uv, w, h, p.margin.clamp(0, 64) as usize, (0, 0), Some(slots)))
		};
		let mut ch = Vec::new();
		if t.mask.unwrap_or(p.edit_mask) {
			let v = l.mask_value;
			ch.push(Channel::new(self.goes.len(), Format::Mask, Source::Tiles(l.mask.clone(), Vec4::new(v, v, v, 1.0)), Vec4::new(set.value, set.value, set.value, 1.0), false, false));
			self.goes.push(Goes::Mask(mat, l.name.clone()));
		} else {
			if l.kind != LayerKind::Paint {
				bail!("'{}' is a {} layer: paint its mask (mask = true), or choose a paint layer", l.name, l.kind.as_str());
			}
			let mut maps = set.values();
			if maps.is_empty() {
				maps = l.maps.iter().filter(|m| m.on).filter_map(|m| map_kind(&m.name)).map(|k| (k.id, k.empty)).collect();
			}
			maps.retain(|m| p.maps.iter().any(|x| x.name == m.0) && l.maps.iter().find(|x| x.name == m.0).is_none_or(|x| x.on));
			if maps.is_empty() {
				bail!("the brush and the layer '{}' have no map in common; the material has {}", l.name, p.maps.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(", "));
			}
			for (name, v) in maps {
				let hue = map_kind(name).unwrap().color;
				let tiles = l.maps.iter().find(|x| x.name == name).map(|x| x.tiles.clone()).unwrap_or_default();
				ch.push(Channel::new(self.goes.len(), if hue { Format::Color } else { Format::Number }, Source::Tiles(tiles, Vec4::ZERO), if hue { encode(v) } else { v }, hue, hue));
				self.goes.push(Goes::Map(mat, l.name.clone(), name.into()));
			}
		}
		let guard = if t.flat { None } else { Free::of(m, set).guard(m, &ground) };
		self.size = self.size.max(if t.flat { w.max(h) as f32 } else { 0.0 });
		self.canvases.push(Canvas::new(ground, ch, guard));
		Ok(())
	}
	/// Take the limits that depend on where the stroke begins.
	fn limit(&mut self, set: &Settings, seeds: &[u32], face: u32) {
		let (Some(m), Some(sh)) = (&self.mesh, &self.shape) else { return };
		if !(set.auto_face_sets || set.auto_topology || set.auto_cavity != 0.0) {
			return;
		}
		let k = clay::Settings { auto_topology: set.auto_topology, auto_cavity: set.auto_cavity, ..Default::default() };
		let auto = masks::auto(sh, &k, seeds, face);
		let mut f = Free::of(m, set);
		if !auto.is_empty() {
			if f.verts.is_empty() {
				f.verts = auto;
			} else {
				f.verts.iter_mut().zip(auto).for_each(|(a, b)| *a *= b);
			}
		}
		if set.auto_face_sets {
			let own = m.ints(attr::FACE_SET).filter(|l| l.len() == m.faces()).map(|l| (l[face as usize], l));
			if let Some((k, l)) = own {
				if f.faces.is_empty() {
					f.faces = vec![true; m.faces()];
				}
				f.faces.iter_mut().zip(l.iter()).for_each(|(a, b)| *a &= *b == k);
			}
		}
		for c in &mut self.canvases {
			c.guard = f.guard(m, &c.ground);
		}
		if let Some((_, v)) = &mut self.verts {
			v.set_free(f.verts_only(m, sh));
		}
	}
	/// Bring the document up to date. `done`: the stroke is over.
	pub fn write(&mut self, doc: &mut Document, set: &Settings, clone: Option<Copy3>, done: bool) {
		if let Some((id, v)) = &mut self.verts
			&& let Some(a) = v.emit(set, clone)
			&& let Some(m) = doc.meshes.get_mut(*id)
		{
			m.set_attr(&v.name, v.domain, a);
			if m.active_color.is_empty() {
				m.active_color = v.name.clone();
			}
		}
		let mut mats: Vec<Id<Material>> = Vec::new();
		for c in &mut self.canvases {
			if !c.is_dirty() {
				continue;
			}
			let cols = c.ground.cols();
			let out = c.emit(set, clone);
			for (ch, squares) in c.channels.iter().zip(out) {
				let key = |k: usize| Tiles::key((k % cols) as u32, (k / cols) as u32);
				match &self.goes[ch.at] {
					Goes::Image(id) => {
						let Some(i) = doc.images.get_mut(*id) else { continue };
						if matches!(i.pixels, Pixels::None) {
							*i = filled(i);
						}
						i.pixels = pixels::update(&i.pixels, i.width as usize, i.height as usize, &squares);
						i.dirty = true;
						if i.path.is_empty() {
							i.packed = true;
						}
					}
					Goes::Map(m, layer, map) => {
						let Some(l) = doc.materials.get_mut(*m).and_then(|m| m.paint.layers.iter_mut().find(|l| l.name == *layer)) else { continue };
						if !l.maps.iter().any(|x| x.name == *map) {
							l.maps.push(LayerMap { name: map.clone(), ..Default::default() });
						}
						let t = &mut l.maps.iter_mut().find(|x| x.name == *map).unwrap().tiles.0;
						squares.into_iter().for_each(|(k, b)| drop(t.insert(key(k), b.into())));
						mats.push(*m);
					}
					Goes::Mask(m, layer) => {
						let Some(l) = doc.materials.get_mut(*m).and_then(|m| m.paint.layers.iter_mut().find(|l| l.name == *layer)) else { continue };
						l.masked = true;
						squares.into_iter().for_each(|(k, b)| drop(l.mask.0.insert(key(k), b.into())));
						mats.push(*m);
					}
				}
			}
		}
		mats.dedup();
		mats.iter().for_each(|m| compose::refresh(doc, *m));
		if done {
			pixels::rest();
		}
	}
}
impl Free {
	fn of(m: &Mesh, set: &Settings) -> Free {
		let mut f = Free::default();
		if set.use_mask && let Some(k) = m.floats(attr::MASK).filter(|k| k.len() == m.verts() && k.iter().any(|x| *x > 0.0)) {
			f.verts = k.iter().map(|x| 1.0 - x).collect();
		}
		if set.selected && let Some(k) = m.bools(attr::SEL_FACE).filter(|k| k.len() == m.faces()) {
			f.faces = k.iter().map(|x| *x != 0).collect();
		}
		f
	}
	fn guard(&self, m: &Mesh, g: &Ground) -> canvas::Guard {
		let Ground::Surface(t) = g else { return None };
		if self.verts.is_empty() && self.faces.is_empty() {
			return None;
		}
		let v = |c: u32| if self.verts.is_empty() { 1.0 } else { self.verts[m.corner_verts[c as usize] as usize] };
		Some(t.corners.iter().zip(&t.faces).map(|(c, f)| if self.faces.is_empty() || self.faces[*f as usize] { Vec3::from(c.map(v)) } else { Vec3::ZERO }).collect())
	}
	/// Faces that may be painted open their vertices.
	fn verts_only(self, m: &Mesh, sh: &Shape) -> Vec<f32> {
		if self.faces.is_empty() {
			return self.verts;
		}
		(0..m.verts() as u32).map(|v| if sh.rings.of(v).iter().any(|c| self.faces[sh.face_of(*c) as usize]) { self.verts.get(v as usize).copied().unwrap_or(1.0) } else { 0.0 }).collect()
	}
}

/// A stroke that goes on.
pub struct Painting {
	pub set: Settings,
	pub aim: Aim,
	pub work: Work,
	picture: Option<Tip>,
	clone: Option<Copy3>,
	wrap: bool,
	began: bool,
	pub dabs: u32,
}
impl Painting {
	pub fn new(s: &mut Session, t: &Target, set: &Settings, way: &Way) -> Result<Painting> {
		if set.brush == What::Clone && set.source.is_none() {
			bail!("the clone brush needs `source`: the place to copy from");
		}
		let work = Work::open(s, t, set)?;
		let mut way = way.clone();
		way.front = !set.through && !work.flat;
		let strength = if matches!(set.brush, What::Soften | What::Smear) { 0.8 } else { 1.0 };
		let mut aim = Aim::new(&s.doc, &way, work.size, Usual { strength, spacing: 0.1, falloff: Falloff::Smooth, round: 1.0 })?;
		if !set.accumulate {
			aim.smooth_out();
		}
		let picture = if set.picture.name.is_empty() { None } else { Some(Tip::colored(&set.picture, &s.doc)?) };
		Ok(Painting { set: set.clone(), aim, picture, clone: None, wrap: t.wrap && work.flat, began: false, dabs: 0, work })
	}
	/// Points of a flat picture count from its upper left corner; inside, its middle is the origin and up is up.
	fn inner(&self, p: Vec3) -> Vec3 {
		if self.work.flat { self.work.canvases[0].ground.flat(Vec2::new(p.x, p.y)) } else { p }
	}
	pub fn feed(&mut self, p: Vec3, pressure: f32) {
		let p = self.inner(p);
		let l = self.aim.path.feed(p, pressure);
		if self.aim.way.method == Method::Anchored {
			let (Some(a), Some(b)) = (self.aim.path.first, self.aim.path.end()) else { return };
			self.work.canvases.iter_mut().for_each(Canvas::clear);
			if let Some(v) = &mut self.work.verts {
				v.1.clear();
			}
			if a != b {
				self.aim.r = a.distance(b);
				self.place(Place { p: a, pressure: 1.0, step: b - a, n: 0 });
			}
			return;
		}
		l.into_iter().for_each(|d| self.place(d));
	}
	pub fn finish(&mut self) {
		self.aim.path.finish().into_iter().for_each(|d| self.place(d));
	}
	pub fn write(&mut self, doc: &mut Document, done: bool) {
		self.work.write(doc, &self.set, self.clone, done);
	}
	fn place(&mut self, d: Place) {
		let r = self.aim.radius(d.pressure);
		let p = self.aim.scatter(&d, r);
		let mut n = Vec3::Z;
		let mut at = p;
		if let Some(sh) = &self.work.shape {
			let Some(hit) = self.aim.snap(sh, p, false) else { return };
			at = hit.p;
			n = sh.face_cross(hit.face).normalize_or(Vec3::Z);
			if !std::mem::replace(&mut self.began, true) {
				let seeds: Vec<u32> = self.aim.copies.iter().map(|m| if m.abs_diff_eq(Mat3::IDENTITY, 1e-6) { hit.vert } else { sh.nearest(*m * hit.p, false).map_or(hit.vert, |h| h.vert) }).collect();
				if let (What::Clone, Some(f)) = (self.set.brush, self.set.source) {
					let from = sh.nearest(Vec3::from(f), false).unwrap_or(hit);
					let turn = Mat3::from_quat(Quat::from_rotation_arc(n, sh.face_cross(from.face).normalize_or(Vec3::Z)));
					self.clone = Some(Copy3 { from: from.p, to: at, turn });
				}
				self.work.limit(&self.set, &seeds, hit.face);
			}
		} else if !std::mem::replace(&mut self.began, true)
			&& let (What::Clone, Some(f)) = (self.set.brush, self.set.source)
		{
			self.clone = Some(Copy3 { from: self.inner(Vec3::from(f)), to: at, turn: Mat3::IDENTITY });
		}
		self.dabs += 1;
		let roll = self.aim.roll(d.n);
		let s = self.aim.amount(d.pressure);
		let mut axes = Axes::default();
		let mut dabs: Vec<Dab> = self
			.aim
			.copies
			.iter()
			.enumerate()
			.map(|(i, m)| {
				let (mut c, mut n, step) = (*m * at, *m * n, *m * d.step);
				// where the two sides differ a little, the copy goes to the surface on its own side
				if i > 0
					&& let Some(h) = self.work.shape.as_ref().and_then(|s| s.nearest(c, false)).filter(|h| (1e-4 * r..r).contains(&h.p.distance(c)))
				{
					n = self.work.shape.as_ref().map_or(n, |s| s.face_cross(h.face).normalize_or(n));
					c = h.p;
				}
				Dab { c, n, mid: c, axes: axes.of(m, n, step), step, r, s, roll }
			})
			.collect();
		if self.wrap {
			let (w, h) = self.work.canvases[0].ground.size();
			let (w, h) = (w as f32, h as f32);
			let own = dabs.clone();
			for (i, j) in (-1..=1).flat_map(|i| (-1..=1).map(move |j| (i, j))).filter(|k| *k != (0, 0)) {
				dabs.extend(own.iter().map(|d| Dab { c: d.c + Vec3::new(i as f32 * w, j as f32 * h, 0.0), ..*d }).filter(|d| d.c.x.abs() < w * 0.5 + d.r && d.c.y.abs() < h * 0.5 + d.r));
			}
		}
		let varied = (self.set.vary > 0.0).then(|| encode(varied(self.set.color(), self.set.vary, d.n, self.aim.way.seed)));
		let linear = self.work.verts.is_some();
		let picture = self.picture.as_ref();
		let color = |d: &Dab, p: Vec3| {
			let c = match (picture, varied) {
				(Some(t), v) => t.color(shape::local(p - d.c, d.axes, d.r), p, d.roll) * v.unwrap_or(Vec4::ONE),
				(None, v) => v.unwrap_or(Vec4::ONE),
			};
			if linear { crate::stroke::decode(c) } else { c }
		};
		let color: Option<&(dyn Fn(&Dab, Vec3) -> Vec4 + Sync)> = if picture.is_some() || varied.is_some() { Some(&color) } else { None };
		let (aim, set) = (&self.aim, &self.set);
		for c in &mut self.work.canvases {
			match set.brush {
				What::Soften => c.soften(aim, &dabs, set.blur.clamp(0.5, 16.0)),
				What::Smear => c.smear(aim, &dabs),
				_ => c.dab(aim, &dabs, set.accumulate, color),
			}
		}
		if let Some((_, v)) = &mut self.work.verts {
			match set.brush {
				What::Soften => v.soften(aim, &dabs),
				What::Smear => v.smear(aim, &dabs),
				_ => v.dab(aim, &dabs, set.accumulate, color),
			}
		}
	}
}
/// A colour a little beside another one.
fn varied(c: Vec4, k: f32, n: u32, seed: u32) -> Vec4 {
	let r = |i: u32| (random(n * 4 + i, seed ^ 0x51) * 2.0 - 1.0) * k;
	let v = Vec3::new(c.x, c.y, c.z) * (1.0 + r(0) * 0.6);
	// a turn round the grey axis changes the hue
	let v = Quat::from_axis_angle(Vec3::ONE.normalize(), r(1) * 0.8) * v;
	let v = Vec3::splat(v.element_sum() / 3.0).lerp(v, 1.0 + r(2) * 0.4).max(Vec3::ZERO);
	v.extend(c.w)
}
