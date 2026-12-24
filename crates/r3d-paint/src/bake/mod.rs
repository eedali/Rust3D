//! Baking: what a surface is, written into its texture or its vertices. Every pixel of the texture is a place on the
//! low mesh; a ray from there finds the place on the detailed meshes whose normal, colour or surroundings are kept.
mod light;
mod queue;
mod rays;
#[cfg(test)]
mod tests;

use crate::paint::pixels::{AREA, pack, update};
use crate::paint::texels::{self, NONE, SIDE, Texels};
use crate::paint::{evaluated, slots};
use crate::skin::{self, Bend, Skin, Spot};
use crate::stroke::{encode, random};
use anyhow::{Context, Result, anyhow, bail};
pub use queue::Bakes;
use glam::{Mat3, Mat4, Vec2, Vec3, Vec4, Vec4Swizzles};
use r3d_core::*;
use r3d_eval::World;
use r3d_geom::bvh::Tris;
use r3d_nodes::field::Field;
use r3d_nodes::graph::{self, BuildOptions};
use r3d_nodes::tex::image::{Edge, Filter, Picture};
use rays::{Place, Rays};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

macro_rules! kinds {
	($($k:ident $id:literal $label:literal $doc:literal;)*) => {
		#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
		#[serde(rename_all = "snake_case")]
		pub enum What { #[default] $(#[doc = $doc] $k),* }
		pub const KINDS: &[(&str, &str, &str)] = &[$(($id, $label, $doc)),*];
		impl What {
			pub fn id(self) -> &'static str {
				match self { $(What::$k => $id),* }
			}
			pub fn label(self) -> &'static str {
				match self { $(What::$k => $label),* }
			}
		}
	};
}
kinds! {
	Normal "normal" "Normal" "Which way the surface looks, with the normal maps and bumps of its materials";
	Ao "ao" "Ambient Occlusion" "How much of the sky every place sees";
	Curvature "curvature" "Curvature" "Bright on edges, dark in grooves, 0.5 on flat ground";
	Cavity "cavity" "Cavity" "Dark in grooves, bright everywhere else";
	Thickness "thickness" "Thickness" "How far it is through the body, 1 = `distance` or more";
	Position "position" "Position" "Place in the bounds of the object, as red, green and blue";
	Height "height" "Height" "How far the detailed surface lies above (more than 0.5) or below the low one";
	Id "id" "ID" "One plain colour per object, material, face set or part, see `ids`";
	BaseColor "base_color" "Base Color" "Colour of the materials, without light";
	Metallic "metallic" "Metallic" "Metallic of the materials";
	Roughness "roughness" "Roughness" "Roughness of the materials";
	Emission "emission" "Emission" "Light the materials send out";
	Alpha "alpha" "Alpha" "Opacity of the materials";
	Transmission "transmission" "Transmission" "Transmission of the materials";
	Attribute "attribute" "Attribute" "Vertex colours, or another attribute named in `attribute`";
	Image "image" "Image" "Another image, seen through another UV map or from another mesh, see `source` and `source_uv`";
	Combined "combined" "Combined" "All light, as in a picture";
	Diffuse "diffuse" "Diffuse Light" "Light on matt surfaces; see `direct`, `indirect` and `color`";
	Glossy "glossy" "Glossy Light" "Reflections; see `direct`, `indirect` and `color`";
	Transmitted "transmitted" "Transmitted Light" "Light through glass; see `direct`, `indirect` and `color`";
	Emitted "emitted" "Emitted Light" "Light the surface sends out, with everything its material does";
	Shadow "shadow" "Shadow" "White where lamps reach, black in their shadow";
}
impl What {
	/// The path tracer has to work it out.
	pub fn is_light(self) -> bool {
		matches!(self, What::Combined | What::Diffuse | What::Glossy | What::Transmitted | What::Emitted | What::Shadow)
	}
}
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Space {
	#[default]
	Tangent,
	Object,
	World,
}
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Ids {
	#[default]
	Object,
	Material,
	FaceSet,
	/// Every piece that hangs together
	Part,
}
params! {
	pub struct Bake {
		what: What,
		/// Meshes that get the texture; several share it. Empty = the active one
		objects: Vec<String>,
		/// Detailed meshes to take it from; empty = the objects themselves
		from: Vec<String>,
		/// How far above the low mesh rays begin, in units; 0 = a fiftieth of its size
		extrusion: f32,
		/// How far below the low mesh they still find something; 0 = as far as above it
		depth: f32,
		/// A larger copy of the low mesh (with the same faces): rays go from there to the low mesh. For one object only
		cage: String,
		/// Name of the image; a new one when there is none
		image: String,
		width: u32 = 1024,
		/// 0 = as the width
		height: u32,
		/// UV map of the objects; empty = the active one. Tiles beside the first get images of their own (UDIM)
		uv: String,
		/// Pixels that go on beyond the islands
		margin: u32 = 16,
		/// Places per pixel, 1 to 8 along each side
		antialias: u32 = 1,
		/// Rays per place for ao, thickness, curvature and cavity; paths per pixel for light
		samples: u32 = 64,
		/// ao, thickness: how far rays look; curvature, cavity: size of what is found; height: what 1 stands for. 0 = by the size of the object
		distance: f32,
		/// Contrast of curvature and cavity
		contrast: f32 = 1.0,
		/// Light: what comes straight from lamps, the world and glowing things
		direct: bool = true,
		/// Light: what was thrown back by other surfaces first
		indirect: bool = true,
		/// Diffuse, glossy and transmitted light: times the colour of the surface. Without it a light map remains
		color: bool,
		/// Light: seen from the camera of the scene instead of straight from above; matters where surfaces shine
		from_camera: bool,
		/// Light: take the noise out
		denoise: bool = true,
		/// Normals: the frame they are given in
		space: Space,
		/// Normals: green points down, as DirectX wants it
		directx: bool,
		/// Normals: take normal maps and bumps of the materials along
		bump: bool = true,
		ids: Ids,
		attribute: String,
		/// Image to take pixels from
		source: String,
		/// UV map of the mesh they are taken from; empty = its active one
		source_uv: String,
		/// Further objects that throw occlusion
		occluders: Vec<String>,
		/// Keep 32 bits per channel
		float: bool,
		/// Leave what is in the image where nothing is baked
		keep: bool,
		/// Show the result in the material of the objects
		connect: bool,
		/// Write the image to this file too
		path: String,
		/// Many rays (ao, thickness, curvature, cavity) go to the graphics card
		gpu: bool = true,
		/// true: come back when it is done. false: work in the background; `render.status` and `render.stop` take the number of the job, `bake.finish` puts the result into the scene. Default: wait, but not in the window
		wait: Option<bool>,
	}
	pub struct ToVertices {
		what: What,
		/// Object that gets the colours; empty = the active one
		object: String,
		from: Vec<String>,
		extrusion: f32,
		depth: f32,
		samples: u32 = 64,
		distance: f32,
		contrast: f32 = 1.0,
		direct: bool = true,
		indirect: bool = true,
		color: bool,
		from_camera: bool,
		ids: Ids,
		attribute: String,
		source: String,
		source_uv: String,
		occluders: Vec<String>,
		/// Name of the vertex colours
		name: String,
		/// Every corner of a face gets its own colour
		corners: bool,
		/// Many rays go to the graphics card
		gpu: bool = true,
	}
}

/// Something rays can hit: a mesh in the world.
struct Body {
	name: String,
	skin: Skin,
	m: Mat4,
	/// for normals
	nm: Mat3,
	tris: Vec<[u32; 3]>,
	faces: Vec<u32>,
	mats: Vec<Option<Id<Material>>>,
}
impl Body {
	/// `mesh`: after its modifiers.
	fn new(s: &Session, w: &World, o: Id<Object>, uv: &str, mesh: Mesh) -> Result<Body> {
		let m = w.matrix(o);
		let (tris, faces) = mesh.tris();
		let uv = if uv.is_empty() || mesh.vec2s(uv).is_some() { texels::uv_map(&mesh, uv).cloned() } else { bail!("'{}' has no UV map '{uv}'", s.doc.objects.get(o).unwrap().name) };
		let mats = slots(&s.doc, o, &mesh);
		Ok(Body { name: s.doc.objects.get(o).unwrap().name.clone(), nm: Mat3::from_mat4(m).inverse().transpose(), skin: Skin::new(mesh, uv), m, tris, faces, mats })
	}
	fn place(&self, s: &Spot) -> Vec3 {
		self.m.transform_point3(self.skin.position(s))
	}
	fn normal(&self, s: &Spot) -> Vec3 {
		(self.nm * self.skin.normal(s)).normalize_or(Vec3::Z)
	}
	fn triangles(&self) -> Vec<[Vec3; 3]> {
		let p: Vec<Vec3> = self.skin.mesh.positions.iter().map(|p| self.m.transform_point3(*p)).collect();
		self.tris.iter().map(|t| t.map(|c| p[self.skin.mesh.corner_verts[c as usize] as usize])).collect()
	}
}
/// Several bodies as one search tree.
struct Bodies {
	list: Vec<Body>,
	tree: Tris,
	/// first triangle of every body
	first: Vec<u32>,
}
impl Bodies {
	fn new(list: Vec<Body>) -> Bodies {
		let mut all = Vec::new();
		let mut first = Vec::new();
		for b in &list {
			first.push(all.len() as u32);
			all.extend(b.triangles());
		}
		Bodies { list, tree: Tris::new(&all), first }
	}
	fn body(&self, tri: u32) -> usize {
		self.first.partition_point(|f| *f <= tri) - 1
	}
}
/// A place on the low mesh and what lies there on the detailed one.
#[derive(Clone, Copy)]
struct Found {
	/// number in the list of results
	k: u32,
	low: Spot,
	lp: Vec3,
	ln: Vec3,
	body: u32,
	high: Spot,
	hp: Vec3,
}

/// What rays meet that look around.
enum Round {
	Card(Rays),
	/// None: the same tree the places were found with
	Tree(Option<Tris>),
}
/// Fewer rays than this are done before the card has begun.
const MANY: u64 = 20_000_000;

/// Settings all bakes share, with every number worked out.
struct Job {
	what: What,
	extrusion: f32,
	depth: f32,
	distance: f32,
	contrast: f32,
	samples: u32,
	space: Space,
	directx: bool,
	ids: Ids,
	attribute: String,
	source: Option<Picture>,
	/// the bodies are the low meshes themselves
	own: bool,
	cage: Option<(Vec<Vec3>, Buf<u32>)>,
	/// per body and slot
	fields: Vec<Vec<Option<Field>>>,
	bends: Vec<Vec<Option<Bend>>>,
	lo: Vec3,
	size: Vec3,
	/// colour per part, for ids
	parts: Vec<Vec<u32>>,
	/// width of a pixel, for bumps
	step: f32,
}
fn is_color(w: What) -> bool {
	matches!(w, What::BaseColor | What::Emission | What::Id | What::Attribute | What::Image) || w.is_light() && w != What::Shadow
}
fn color_of(n: u32) -> Vec4 {
	// hues that lie far from each other, by the golden ratio
	let h = (n as f32 * 0.618_034 + 0.03).fract() * 6.0;
	let (s, v) = ([0.85, 0.6, 1.0][n as usize % 3], [0.95, 0.75, 0.55][n as usize / 3 % 3]);
	let f = |k: f32| { let k = (k + h) % 6.0; v - v * s * k.min(4.0 - k).clamp(0.0, 1.0) };
	Vec4::new(f(5.0), f(3.0), f(1.0), 1.0)
}
/// Two numbers that fill a square evenly (Roberts' R2 sequence).
fn even(i: u32, turn: Vec2) -> Vec2 {
	(Vec2::new(0.754_877_7, 0.569_840_3) * (i + 1) as f32 + turn).fract()
}
impl Job {
	fn prepare(&mut self, doc: &Document, b: &Bodies) -> Result<()> {
		let map = match self.what {
			What::BaseColor | What::Metallic | What::Roughness | What::Emission | What::Alpha | What::Transmission => self.what.id(),
			_ => "",
		};
		for x in &b.list {
			if !map.is_empty() {
				let mut l = x.mats.iter().map(|m| m.map(|m| skin::channel(doc, m, map)).transpose()).collect::<Result<Vec<_>>>()?;
				if l.is_empty() {
					l.push(None);
				}
				self.fields.push(l);
			}
			if self.what == What::Normal {
				self.bends.push(x.mats.iter().map(|m| m.and_then(|m| skin::bend(doc, m))).collect());
			}
			if self.what == What::Id {
				let m = &x.skin.mesh;
				let base = self.parts.iter().flatten().max().map_or(0, |x| x + 1);
				self.parts.push(match self.ids {
					Ids::Object => vec![base; m.faces()],
					Ids::Material => (0..m.faces()).map(|f| x.mats.get(m.material_of(f)).copied().flatten().map_or(0, |i| i.idx + 1)).collect(),
					Ids::FaceSet => (0..m.faces()).map(|f| m.ints(attr::FACE_SET).map_or(1, |l| l[f].max(0) as u32)).collect(),
					Ids::Part => r3d_geom::flat::islands(m).0.into_iter().map(|i| i + base).collect(),
				});
			}
			if self.what == What::Image && x.skin.uv.is_none() {
				bail!("'{}' has no UV map to look the image up with", x.name);
			}
			if self.what == What::Attribute && !x.skin.mesh.attrs.contains_key(&self.attribute) {
				let l: Vec<&str> = x.skin.mesh.attrs.keys().filter(|k| !k.starts_with('.')).map(|k| k.as_str()).collect();
				bail!("'{}' has no attribute '{}'{}", x.name, self.attribute, if l.is_empty() { String::new() } else { format!("; there are {}", l.join(", ")) });
			}
		}
		Ok(())
	}
	/// Where a place of the low mesh meets the detailed one.
	fn find(&self, low: &Body, own: usize, s: Spot, b: &Bodies) -> Option<Found> {
		let (lp, ln) = (low.place(&s), low.normal(&s));
		if self.own {
			return Some(Found { k: s.k, low: s, lp, ln, body: own as u32, high: s, hp: lp });
		}
		let (o, d, max) = match &self.cage {
			Some((p, cv)) => {
				let q = p[cv[s.c[0] as usize] as usize] * s.w.x + p[cv[s.c[1] as usize] as usize] * s.w.y + p[cv[s.c[2] as usize] as usize] * s.w.z;
				let e = lp - q;
				if e.length_squared() > 1e-20 { (q, e.normalize(), e.length() * 2.0 + self.depth) } else { (lp + ln * self.extrusion, -ln, self.extrusion + self.depth) }
			}
			None => (lp + ln * self.extrusion, -ln, self.extrusion + self.depth),
		};
		// from outside: what looks away from the ray is the inside of something
		let h = b.tree.ray_where(o, d, max, |_, n| n.dot(d) < 0.0).or_else(|| b.tree.ray(o, d, max))?;
		let k = b.body(h.tri);
		let t = (h.tri - b.first[k]) as usize;
		let x = &b.list[k];
		Some(Found { k: s.k, low: s, lp, ln, body: k as u32, high: Spot { k: s.k, c: x.tris[t], face: x.faces[t], w: h.w }, hp: h.point })
	}
	/// Results for places, linear; `low` is the mesh they lie on.
	fn values(&self, low: &Body, l: &[Found], b: &Bodies, around: &Tris) -> Vec<Vec4> {
		let grey = |v: f32| Vec4::new(v, v, v, 1.0);
		let mut out = vec![Vec4::ZERO; l.len()];
		// places that share a mesh and a material go together
		let grouped = |f: &mut dyn FnMut(&Body, usize, usize, &[usize], &[Spot])| {
			let mut by: FxHashMap<(u32, usize), Vec<usize>> = FxHashMap::default();
			l.iter().enumerate().for_each(|(i, x)| by.entry((x.body, b.list[x.body as usize].skin.mesh.material_of(x.high.face as usize))).or_default().push(i));
			for ((body, slot), i) in by {
				let spots: Vec<Spot> = i.iter().map(|i| l[*i].high).collect();
				f(&b.list[body as usize], body as usize, slot, &i, &spots);
			}
		};
		match self.what {
			What::BaseColor | What::Metallic | What::Roughness | What::Emission | What::Alpha | What::Transmission => {
				let plain = match self.what { What::BaseColor => Vec4::new(0.8, 0.8, 0.8, 1.0), What::Emission => Vec4::W, What::Alpha => Vec4::ONE, What::Roughness => grey(0.5), _ => grey(0.0) };
				grouped(&mut |x, body, slot, i, spots| match self.fields[body].get(slot).and_then(|f| f.as_ref()) {
					Some(f) => i.iter().zip(&x.skin.evaluate(spots, &[f])[0]).for_each(|(i, v)| out[*i] = v.xyz().extend(1.0)),
					None => i.iter().for_each(|i| out[*i] = plain),
				});
			}
			What::Normal => {
				let mut n = vec![Vec3::Z; l.len()];
				grouped(&mut |x, body, slot, i, spots| match self.bends[body].get(slot).and_then(|f| f.as_ref()) {
					Some(f) => i.iter().zip(f.normals(&x.skin, spots, self.step)).for_each(|(i, v)| n[*i] = (x.nm * v).normalize_or(Vec3::Z)),
					None => i.iter().zip(spots).for_each(|(i, s)| n[*i] = x.normal(s)),
				});
				for (i, f) in l.iter().enumerate() {
					let v = match self.space {
						Space::World => n[i],
						Space::Object => (low.nm.transpose() * n[i]).normalize_or(Vec3::Z),
						Space::Tangent => {
							// the frame the renderer builds, turned round
							let turn = Mat3::from_mat4(low.m);
							let m = Skin::frame(f.ln, low.skin.tangents(&f.low).map(|(t, v)| (turn * t, turn * v)));
							if m.determinant().abs() < 1e-6 { Vec3::Z } else { (m.inverse() * n[i]).normalize_or(Vec3::Z) }
						}
					};
					out[i] = (v * Vec3::new(1.0, if self.directx { -1.0 } else { 1.0 }, 1.0) * 0.5 + 0.5).extend(1.0);
				}
			}
			What::Position => l.iter().zip(&mut out).for_each(|(f, o)| *o = ((f.hp - self.lo) / self.size).extend(1.0)),
			What::Height => l.iter().zip(&mut out).for_each(|(f, o)| *o = grey(0.5 + 0.5 * (f.hp - f.lp).dot(f.ln) / self.distance)),
			What::Id => l.iter().zip(&mut out).for_each(|(f, o)| *o = color_of(self.parts[f.body as usize][f.high.face as usize])),
			What::Attribute => l.iter().zip(&mut out).for_each(|(f, o)| {
				let x = &b.list[f.body as usize].skin;
				let v = x.attribute(&self.attribute, &f.high).unwrap_or_default();
				*o = match x.mesh.attrs[&self.attribute].data {
					AttrData::Vec4(_) => v,
					AttrData::Vec3(_) | AttrData::Vec2(_) => v.xyz().extend(1.0),
					_ => grey(v.x),
				};
			}),
			What::Image => {
				let p = self.source.as_ref().unwrap();
				l.iter().zip(&mut out).for_each(|(f, o)| *o = p.at(b.list[f.body as usize].skin.uv_at(&f.high), Filter::Linear, Edge::Repeat));
			}
			_ => l.iter().zip(&mut out).for_each(|(f, o)| {
				let n = b.list[f.body as usize].normal(&f.high);
				*o = grey(self.feel(f, n, around));
			}),
		}
		out
	}
	/// Results for lists of places.
	fn answers(&self, low: &Body, l: &[Vec<Found>], b: &Bodies, round: &Round) -> Result<Vec<Vec<Vec4>>> {
		Ok(match round {
			Round::Tree(t) => l.par_iter().map(|l| self.values(low, l, b, t.as_ref().unwrap_or(&b.tree))).collect(),
			Round::Card(r) => {
				let places: Vec<Vec<Place>> = l
					.par_iter()
					.map(|l| {
						l.iter()
							.map(|f| {
								let t = Self::turn(f);
								Place { p: f.hp.to_array(), turn_x: t.x, n: b.list[f.body as usize].normal(&f.high).to_array(), turn_y: t.y }
							})
							.collect()
					})
					.collect();
				let what = match self.what { What::Ao => 0, What::Thickness => 1, What::Cavity => 3, _ => 2 };
				let v = r.feel(what, &places.concat(), self.samples, self.distance, self.up()).context("with `gpu` = false it goes without the graphics card")?;
				let mut v = v.into_iter().map(|v| self.tone(v));
				l.iter().map(|l| v.by_ref().take(l.len()).map(|v| Vec4::new(v, v, v, 1.0)).collect()).collect()
			}
		})
	}
	/// Every place begins its even points elsewhere.
	fn turn(f: &Found) -> Vec2 {
		let seed = f.lp.x.to_bits() ^ f.lp.y.to_bits().rotate_left(11) ^ f.lp.z.to_bits().rotate_left(21);
		Vec2::new(random(seed, 1), random(seed, 2))
	}
	/// Rays start a little beside the surface.
	fn up(&self) -> f32 {
		let len = self.size.max_element();
		self.distance.min(len) * 1e-4 + len * 1e-5
	}
	/// Bakes that look around with rays; `rays.rs` does the same on the graphics card.
	fn feel(&self, f: &Found, n: Vec3, around: &Tris) -> f32 {
		let x = n.any_orthonormal_vector();
		let y = n.cross(x);
		let (turn, up) = (Self::turn(f), self.up());
		let mut sum = 0.0;
		for i in 0..self.samples {
			let u = even(i, turn);
			let (r, a) = (u.x.sqrt(), u.y * std::f32::consts::TAU);
			let side = x * (r * a.cos()) + y * (r * a.sin());
			sum += match self.what {
				// more rays where light counts more: cosine
				What::Ao => around.ray(f.hp + n * up, side + n * (1.0 - u.x).max(0.0).sqrt(), self.distance).is_none() as u32 as f32,
				What::Thickness => around.ray(f.hp - n * up, side - n * (1.0 - u.x).max(0.0).sqrt(), self.distance).map_or(1.0, |h| h.t / self.distance),
				_ => {
					// height of the surface round here above the plane it lies in
					let h = around.ray(f.hp + side * self.distance + n * self.distance, -n, self.distance * 2.0).map_or(-1.0, |h| 1.0 - h.t / self.distance);
					if self.what == What::Cavity { h.max(0.0) } else { h }
				}
			};
		}
		self.tone(sum / self.samples as f32)
	}
	fn tone(&self, v: f32) -> f32 {
		match self.what {
			What::Curvature => 0.5 - v * 2.0 * self.contrast,
			What::Cavity => 1.0 - v * 4.0 * self.contrast,
			_ => v,
		}
	}
}

struct Setup {
	low: Vec<Body>,
	high: Bodies,
	round: Round,
	job: Job,
	/// for light
	sun: Option<light::Sun>,
}
/// `places`: how many there will be at most.
fn setup(s: &mut Session, a: &Bake, places: u64) -> Result<Setup> {
	let ev = r3d_eval::Evaluator::new();
	let now = ev.at(&s.doc, s.doc.active_scene().frame);
	let w = World::new(&now);
	let find = |s: &Session, n: &[String]| n.iter().map(|n| s.object(n)).collect::<Result<Vec<_>>>();
	let objects = if a.objects.is_empty() { vec![s.active()?] } else { find(s, &a.objects)? };
	let from = find(s, &a.from)?;
	if let Some(x) = from.iter().find(|x| objects.contains(x)) {
		bail!("'{}' cannot be both: a mesh to bake from and one to bake on", s.doc.objects.get(*x).unwrap().name);
	}
	// light falls on the surface a render shows, which may be finer than that of the window
	let final_mesh = |s: &mut Session, o: Id<Object>| {
		if !a.what.is_light() {
			return evaluated(s, o);
		}
		let g = ev.geometry(&now, &w, o, &r3d_eval::Options { time: now.active_scene().frame, render: true, aspect: 1.0, camera: Id::NONE });
		g.and_then(|g| g.mesh.clone()).filter(|m| m.faces() > 0).ok_or_else(|| anyhow!("'{}' has no surface", now.objects.get(o).map_or("", |o| &o.name)))
	};
	let bodies = |s: &mut Session, l: &[Id<Object>], uv: &str| l.iter().map(|o| { let m = final_mesh(s, *o)?; Body::new(s, &w, *o, uv, m) }).collect::<Result<Vec<_>>>();
	let low = bodies(s, &objects, &a.uv)?;
	let own = from.is_empty();
	// the path tracer finds the detailed meshes by itself
	let list = if a.what.is_light() { Vec::new() } else if own { bodies(s, &objects, &a.source_uv)? } else { bodies(s, &from, &a.source_uv)? };
	let bounds = |l: &[Body]| l.iter().flat_map(|b| b.skin.mesh.positions.iter().map(|p| b.m.transform_point3(*p))).fold((Vec3::MAX, Vec3::MIN), |x, p| (x.0.min(p), x.1.max(p)));
	let (lo, hi) = bounds(&low);
	let size = (hi - lo).max(Vec3::splat(1e-9));
	let len = size.length();
	let or = |v: f32, d: f32| if v > 0.0 { v } else { d };
	let extrusion = or(a.extrusion, len * 0.02);
	let distance = or(a.distance, match a.what { What::Curvature | What::Cavity => len * 0.02, What::Height => extrusion, What::Thickness => size.min_element().max(len * 0.05), _ => len });
	let source = if a.what == What::Image {
		let i = s.doc.find::<Image>(&a.source).ok_or_else(|| anyhow!("`source` names the image to take pixels from; there is no '{}'", a.source))?;
		Some(s.doc.images.get(i).and_then(Picture::new).ok_or_else(|| anyhow!("the image '{}' has no pixels", a.source))?)
	} else {
		None
	};
	let cage = if a.cage.is_empty() {
		None
	} else {
		if low.len() != 1 || own {
			bail!("a cage goes with one object and detailed meshes in `from`");
		}
		let o = s.object(&a.cage)?;
		let m = final_mesh(s, o)?;
		if m.corner_verts[..] != low[0].skin.mesh.corner_verts[..] {
			bail!("the cage '{}' must have the same faces as '{}'", a.cage, low[0].name);
		}
		let k = w.matrix(o);
		Some((m.positions.iter().map(|p| k.transform_point3(*p)).collect(), m.corner_verts.clone()))
	};
	let attribute = if a.attribute.is_empty() { list.first().map(|b| b.skin.mesh.active_color.clone()).filter(|n| !n.is_empty()).unwrap_or(attr::COLOR.into()) } else { a.attribute.clone() };
	let high = Bodies::new(list);
	let mut job = Job {
		what: a.what,
		extrusion,
		depth: or(a.depth, extrusion),
		distance,
		contrast: a.contrast,
		samples: a.samples.clamp(1, if a.what.is_light() { 1 << 16 } else { 4096 }),
		space: a.space,
		directx: a.directx,
		ids: a.ids,
		attribute,
		source,
		own,
		cage,
		fields: Vec::new(),
		bends: Vec::new(),
		lo,
		size,
		parts: Vec::new(),
		step: len / a.width.max(1) as f32,
	};
	job.prepare(&s.doc, &high)?;
	if !a.bump {
		job.bends.iter_mut().flatten().for_each(|b| *b = None);
	}
	// what else keeps the light away
	let more = find(s, &a.occluders)?;
	let more = bodies(s, &more, "")?;
	let all = || high.list.iter().chain(&more).flat_map(Body::triangles).collect::<Vec<_>>();
	let looks = matches!(a.what, What::Ao | What::Thickness | What::Curvature | What::Cavity);
	let card = if looks && a.gpu && places * job.samples as u64 > MANY { Rays::new(&all()) } else { None };
	let round = card.map_or_else(|| Round::Tree((!more.is_empty()).then(|| Tris::new(&all()))), Round::Card);
	let sun = if a.what.is_light() { Some(light::Sun::new(s, a, &objects, &from, &job, len)?) } else { None };
	Ok(Setup { low, high, round, job, sun })
}

/// A picture that is ready to be put into the document.
struct Plate {
	/// UDIM
	number: i32,
	px: Kept,
	/// where something was baked, or lies in the margin
	on: Vec<u8>,
	/// the largest value
	most: f32,
}
/// Pixels as the image will hold them: many tiles have to fit into memory.
enum Kept {
	Float(Vec<Vec4>),
	Bytes(Vec<[u8; 4]>),
}
impl Kept {
	fn at(&self, i: usize) -> Vec4 {
		match self {
			Kept::Float(v) => v[i],
			Kept::Bytes(v) => Vec4::from(v[i].map(|x| x as f32)) / 255.0,
		}
	}
}
impl Plate {
	fn new(number: i32, px: Vec<Vec4>, on: Vec<u8>, a: &Bake) -> Plate {
		let most = px.par_iter().map(|v| v.truncate().max_element()).reduce(|| 0.0, f32::max);
		let color = is_color(a.what);
		let byte = |v: &Vec4| (if color { encode(v.max(Vec4::ZERO)) } else { *v }.clamp(Vec4::ZERO, Vec4::ONE) * 255.0 + 0.5).to_array().map(|x| x as u8);
		Plate { number, px: if a.float { Kept::Float(px) } else { Kept::Bytes(px.par_iter().map(byte).collect()) }, on, most }
	}
}
/// Everything a bake worked out; the document is not touched before it is put in.
struct Made {
	plates: Vec<Plate>,
	width: usize,
	height: usize,
	title: String,
	low: String,
	report: Json,
}
/// Who listens: hears the share that is done, and says whether to go on.
type Ear<'a> = &'a (dyn Fn(f32) -> bool + Sync);

fn bake(s: &mut Session, a: Bake) -> Result<Json> {
	if !a.wait.unwrap_or(!s.ext::<queue::Bakes>().window) {
		return queue::start(s, a);
	}
	let m = work(s, &a, &|_| true)?;
	put_in(s, &a, m)
}
fn work(s: &mut Session, a: &Bake, ear: Ear) -> Result<Made> {
	let (w, h) = (a.width.clamp(4, 16384) as usize, if a.height == 0 { a.width } else { a.height }.clamp(4, 16384) as usize);
	let aa = a.antialias.clamp(1, 8) as usize;
	let mut set = setup(s, a, (w * h * aa * aa) as u64)?;
	// squares of the UV plane that are used
	let mut tiles: Vec<(i32, i32)> = Vec::new();
	for b in &set.low {
		let uv = b.skin.uv.as_ref().with_context(|| format!("'{}' has no UV map; unwrap it first", b.name))?;
		for t in &b.tris {
			let m = (t.iter().map(|c| uv[*c as usize]).sum::<Vec2>() / 3.0).floor();
			let k = (m.x as i32, m.y as i32);
			if !tiles.contains(&k) && (0..10).contains(&k.0) && (0..10).contains(&k.1) {
				tiles.push(k);
			}
		}
	}
	tiles.sort_by_key(|k| (k.1, k.0));
	if tiles.is_empty() {
		tiles.push((0, 0));
	}
	let title = if a.image.is_empty() { format!("{} {}", set.low[0].name, a.what.label()) } else { a.image.clone() };
	let (mut plates, mut covered, mut missed) = (Vec::new(), 0usize, 0usize);
	// share of the whole that one mesh on one tile is
	let part = 1.0 / (tiles.len() * set.low.len()) as f32;
	for (ti, (tx, ty)) in tiles.iter().enumerate() {
		let number = 1001 + tx + 10 * ty;
		let mut px = vec![Vec4::ZERO; w * h];
		let mut on = vec![0u8; w * h];
		if let Some(sun) = &mut set.sun {
			let c = sun.plate(s, &set.job, &set.low, (*tx, *ty), (w, h), &mut px, &mut on, a.margin, &|p| ear((ti as f32 + p) / tiles.len() as f32))?;
			(covered, missed) = (covered + c.0, missed + c.1);
			dilate(&mut px, &mut on, w, h, a.margin.min(256) as usize);
			plates.push(Plate::new(number, px, on, a));
			continue;
		}
		for (bi, b) in set.low.iter().enumerate() {
			let m = &b.skin.mesh;
			let t = Texels::new(m, &m.positions, b.skin.uv.as_ref().unwrap(), w, h, 0, (*tx, *ty), None);
			let mut made: Vec<(usize, Vec<(u32, Vec4)>, usize)> = Vec::new();
			let cells: Vec<usize> = (0..t.boxes.len()).collect();
			// not all at once: places take many times the memory of the picture
			let step = (256 / (aa * aa)).max(4);
			for (ci, cells) in cells.chunks(step).enumerate() {
				if !ear(((ti * set.low.len() + bi) as f32 + (ci * step) as f32 / t.boxes.len() as f32) * part) {
					bail!("stopped");
				}
				// places a little outside of all triangles do not matter here
				let (places, lost): (Vec<Vec<Found>>, Vec<usize>) = cells.par_iter().map(|&k| {
					let mut l = Vec::new();
					let mut lost = 0;
					t.each(k, |i, tri, x, y| {
						for j in 0..aa * aa {
							let q = Vec2::new(x as f32 + ((j % aa) as f32 + 0.5) / aa as f32, y as f32 + ((j / aa) as f32 + 0.5) / aa as f32);
							// beside the middle of the pixel another triangle may lie
							let (u, v) = (q.x as usize, q.y as usize);
							debug_assert!(u == x && v == y);
							let s = Spot { k: i as u32, c: t.corners[tri as usize], face: t.faces[tri as usize], w: texels::weights(&t.uv[tri as usize], q) };
							match set.job.find(b, bi, s, &set.high) {
								Some(f) => l.push(f),
								None => lost += 1,
							}
						}
					});
					(l, lost)
				}).unzip();
				let v = set.job.answers(b, &places, &set.high, &set.round)?;
				made.par_extend(cells.par_iter().zip(places).zip(lost).zip(v).map(|(((&k, l), lost), v)| {
					// the mean of the places in a pixel
					let mut out: Vec<(u32, Vec4)> = Vec::new();
					let mut n = 0.0;
					for (f, v) in l.iter().zip(v) {
						match out.last_mut().filter(|o| o.0 == f.k) {
							Some(o) => {
								o.1 = (o.1 * n + v) / (n + 1.0);
								n += 1.0;
							}
							None => {
								out.push((f.k, v));
								n = 1.0;
							}
						}
					}
					(k, out, lost)
				}));
			}
			let cols = t.cols();
			for (k, l, lost) in made {
				missed += lost;
				covered += l.len();
				for (i, v) in l {
					let at = k % cols * SIDE + i as usize % SIDE + (k / cols * SIDE + i as usize / SIDE) * w;
					(px[at], on[at]) = (v, 1);
				}
			}
			// rays that found nothing: the pixel belongs to the island all the same
			if a.what == What::Normal && missed > 0 && a.space == Space::Tangent {
				for i in 0..w * h {
					if on[i] == 0 && t.tri[i] != NONE {
						(px[i], on[i]) = (Vec4::new(0.5, 0.5, 1.0, 1.0), 1);
					}
				}
			}
		}
		dilate(&mut px, &mut on, w, h, a.margin.min(256) as usize);
		plates.push(Plate::new(number, px, on, a));
	}
	if covered == 0 {
		bail!(if missed > 0 { "no ray found the detailed mesh: raise `extrusion` and `depth`" } else { "no face lies in the texture: look at the UV map" });
	}
	let mut r = json!({ "images": [], "pixels": covered });
	if a.what.is_light() {
		let most = plates.iter().map(|p| p.most).fold(0.0, f32::max);
		if most > 1.0 && !a.float {
			r["brightest"] = json!(most);
			r["note"] = json!("light above 1 was cut off; `float` keeps it");
		}
		if let Some(n) = set.sun.as_mut().and_then(|s| s.note.take()) {
			r["problem"] = json!(n);
		}
	}
	if missed > 0 {
		r["rays_that_found_nothing"] = json!(missed);
	}
	match a.what {
		What::Height | What::Ao | What::Thickness | What::Curvature | What::Cavity => r["distance"] = json!(set.job.distance),
		What::Position => r["bounds"] = json!([set.job.lo.to_array(), (set.job.lo + set.job.size).to_array()]),
		_ => {}
	}
	Ok(Made { plates, width: w, height: h, title, low: set.low[0].name.clone(), report: r })
}
fn put_in(s: &mut Session, a: &Bake, m: Made) -> Result<Json> {
	let color = is_color(a.what);
	let many = m.plates.len() > 1;
	let (mut names, mut first) = (Vec::new(), None);
	for p in &m.plates {
		let name = if many { format!("{}.{}", m.title, p.number) } else { m.title.clone() };
		let id = target(s, &name, m.width, m.height, color, a.float, a.keep)?;
		if many && first.is_none() {
			let i = s.doc.get_mut(id).unwrap();
			i.source = ImageSource::Tiled;
			i.tiles = m.plates.iter().map(|p| p.number).collect();
		}
		first = first.or(Some(id));
		put(s, id, &p.px, &p.on);
		names.push(s.doc.get(id).unwrap().name.clone());
		if !a.path.is_empty() {
			let f = if many { let f = std::path::Path::new(&a.path); f.with_file_name(format!("{}.{}.{}", f.file_stem().unwrap_or_default().to_string_lossy(), p.number, f.extension().unwrap_or_default().to_string_lossy())).to_string_lossy().into_owned() } else { a.path.clone() };
			s.run("image.save", json!({ "image": names.last(), "path": f }))?;
		}
	}
	if a.connect {
		connect(s, a, first.unwrap())?;
	}
	let mut r = m.report;
	r["images"] = json!(names);
	Ok(r)
}
/// Spread colours over the edges of the islands.
fn dilate(px: &mut [Vec4], on: &mut [u8], w: usize, h: usize, margin: usize) {
	const NEAR: [(i64, i64, f32); 8] = [(-1, 0, 1.0), (1, 0, 1.0), (0, -1, 1.0), (0, 1, 1.0), (-1, -1, 0.5), (1, -1, 0.5), (-1, 1, 0.5), (1, 1, 0.5)];
	let beside = |i: usize| { let (x, y) = ((i % w) as i64, (i / w) as i64); NEAR.into_iter().filter_map(move |(a, b, k)| { let (x, y) = (x + a, y + b); (x >= 0 && y >= 0 && x < w as i64 && y < h as i64).then_some(((x + y * w as i64) as usize, k)) }) };
	let mut ring: Vec<usize> = (0..w * h).into_par_iter().with_min_len(1 << 14).filter(|i| on[*i] == 0 && beside(*i).any(|k| on[k.0] != 0)).collect();
	for _ in 0..margin {
		if ring.is_empty() {
			break;
		}
		let new: Vec<Vec4> = ring
			.par_iter()
			.with_min_len(1024)
			.map(|i| {
				let (s, n) = beside(*i).filter(|k| on[k.0] != 0).fold((Vec4::ZERO, 0.0), |a, k| (a.0 + px[k.0] * k.1, a.1 + k.1));
				s / n
			})
			.collect();
		ring.iter().zip(new).for_each(|(i, v)| (px[*i], on[*i]) = (v, 1));
		let mut next: Vec<usize> = ring.iter().flat_map(|i| beside(*i)).map(|k| k.0).filter(|k| on[*k] == 0).collect();
		next.par_sort_unstable();
		next.dedup();
		ring = next;
	}
}
fn target(s: &mut Session, name: &str, w: usize, h: usize, color: bool, float: bool, keep: bool) -> Result<Id<Image>> {
	let space = if color { if float { ColorSpace::Linear } else { ColorSpace::Srgb } } else { ColorSpace::Data };
	let fresh = || if float { Pixels::F32(vec![0.0; w * h * 4].into()) } else { Pixels::U8(vec![0; w * h * 4].into()) };
	let old = s.doc.find::<Image>(name);
	let id = old.unwrap_or_else(|| s.doc.add(Image { name: name.into(), source: ImageSource::Generated, packed: true, ..Default::default() }));
	let i = s.doc.get_mut(id).unwrap();
	let same = (i.width as usize, i.height as usize) == (w, h) && i.color_space == space && matches!((&i.pixels, float), (Pixels::U8(_), false) | (Pixels::F32(_), true));
	if keep && old.is_some() && !same {
		bail!("the image '{name}' has another size or format: without `keep` it is replaced");
	}
	if !same || !keep {
		(i.width, i.height, i.color_space) = (w as i32, h as i32, space);
		i.pixels = fresh();
	}
	i.dirty = true;
	Ok(id)
}
fn put(s: &mut Session, id: Id<Image>, px: &Kept, on: &[u8]) {
	let i = s.doc.get_mut(id).unwrap();
	let (w, h) = (i.width as usize, i.height as usize);
	let cols = w.div_ceil(SIDE);
	let (old, f) = crate::paint::pixels::Source::picture(i).unwrap();
	let l: Vec<(usize, Vec<u8>)> = (0..cols * h.div_ceil(SIDE))
		.into_par_iter()
		.filter_map(|k| {
			let mut v = vec![Vec4::ZERO; AREA];
			old.load(f, k % cols, k / cols, &mut v);
			let mut any = false;
			for (j, v) in v.iter_mut().enumerate() {
				let (x, y) = (k % cols * SIDE + j % SIDE, k / cols * SIDE + j / SIDE);
				if x < w && y < h && on[x + y * w] != 0 {
					*v = px.at(x + y * w);
					any = true;
				}
			}
			any.then(|| (k, pack(f, &v)))
		})
		.collect();
	i.pixels = update(&i.pixels, w, h, &l);
	crate::paint::pixels::rest();
}
/// Put the baked image into the material of the objects.
fn connect(s: &mut Session, a: &Bake, id: Id<Image>) -> Result<()> {
	let socket = match a.what {
		What::Normal => "Normal",
		What::BaseColor | What::Attribute | What::Image => "Base Color",
		What::Metallic => "Metallic",
		What::Roughness => "Roughness",
		What::Emission => "Emission Color",
		What::Alpha => "Alpha",
		What::Transmission => "Transmission Weight",
		_ => bail!("a map of {} has no place in a material of its own; use it as a mask or in the nodes", a.what.id()),
	};
	let objects = if a.objects.is_empty() { vec![s.active()?] } else { a.objects.iter().map(|n| s.object(n)).collect::<Result<_>>()? };
	let mut done: Vec<Id<Material>> = Vec::new();
	for o in objects {
		let mat = match s.doc.material_in(s.doc.objects.get(o).unwrap(), 0) {
			Some(m) => m,
			None => {
				let name = format!("{} Baked", s.doc.objects.get(o).unwrap().name);
				let m = match done.first() {
					Some(m) => *m,
					None => {
						let mut m = Material { name, ..Default::default() };
						graph::build(&s.doc, &mut m.nodes, &json!({ "nodes": { "Surface": "bsdf_principled", "Out": ["output_material", { "Surface": "@Surface" }] } }), BuildOptions { clear: true, layout: true })?;
						s.doc.add(m)
					}
				};
				let k = s.doc.objects.get(o).and_then(|o| o.data_id::<Mesh>()).context("only a mesh can show it")?;
				s.doc.meshes.get_mut(k).unwrap().materials = vec![m];
				m
			}
		};
		if done.contains(&mat) {
			continue;
		}
		done.push(mat);
		let mut m = s.doc.get(mat).unwrap().clone();
		let to = m.nodes.nodes.iter().find(|n| n.kind == "bsdf_principled").map(|n| n.name.clone()).with_context(|| format!("'{}' has no Principled surface to show the map", m.name))?;
		let name = format!("Baked {}", a.what.label());
		let mut p = json!({ "image": s.doc.path_of(id.into()) });
		let mut nodes = json!({});
		if !a.uv.is_empty() {
			nodes["Baked UV"] = json!(["uv_map", { "name": a.uv }]);
			p["Vector"] = json!("@Baked UV");
		}
		if m.nodes.find(&name).is_some() {
			nodes[&name] = json!({ "set": p });
		} else {
			nodes[&name] = json!(["tex_image", p]);
		}
		let mut from = format!("@{name}.Color");
		if a.what == What::Normal {
			let k = json!({ "Color": from, "flip_green": a.directx, "space": match a.space { Space::Tangent => "tangent", Space::Object => "object", Space::World => "world" } });
			nodes["Baked Bend"] = if m.nodes.find("Baked Bend").is_some() { json!({ "set": k }) } else { json!(["normal_map", k]) };
			from = "@Baked Bend".into();
		}
		graph::build(&s.doc, &mut m.nodes, &json!({ "nodes": nodes }), BuildOptions { clear: false, layout: true })?;
		let mut set = json!({ socket: from });
		if a.what == What::Emission {
			set["Emission Strength"] = json!(1.0);
		}
		graph::build(&s.doc, &mut m.nodes, &json!({ "nodes": { to: { "set": set } } }), BuildOptions { clear: false, layout: false })?;
		*s.doc.get_mut(mat).unwrap() = m;
	}
	Ok(())
}
fn to_vertices(s: &mut Session, a: ToVertices) -> Result<Json> {
	let k = Bake {
		what: a.what,
		objects: if a.object.is_empty() { Vec::new() } else { vec![a.object.clone()] },
		from: a.from.clone(),
		extrusion: a.extrusion,
		depth: a.depth,
		samples: a.samples,
		distance: a.distance,
		contrast: a.contrast,
		direct: a.direct,
		indirect: a.indirect,
		color: a.color,
		from_camera: a.from_camera,
		ids: a.ids,
		attribute: a.attribute.clone(),
		source: a.source.clone(),
		source_uv: a.source_uv.clone(),
		occluders: a.occluders.clone(),
		gpu: a.gpu,
		space: Space::Object,
		..Default::default()
	};
	let o = s.object(&a.object)?;
	let id = s.doc.objects.get(o).and_then(|o| o.data_id::<Mesh>()).context("only a mesh has vertex colours")?;
	let mut set = setup(s, &k, s.doc.meshes.get(id).unwrap().corners() as u64)?;
	let mut sun = set.sun.take();
	let b = &set.low[0];
	let m = &b.skin.mesh;
	let base = s.doc.meshes.get(id).unwrap();
	if (m.verts(), m.corners()) != (base.verts(), base.corners()) {
		bail!("the modifiers of '{}' change its faces: apply them first", b.name);
	}
	// one place per corner, a hair inside its face: what lies beyond an edge belongs to the neighbour
	let mut of = vec![None; m.corners()];
	for (t, f) in b.tris.iter().zip(&b.faces) {
		for i in 0..3 {
			let w = Vec3::splat(5e-4) + Vec3::AXES[i] * (1.0 - 1.5e-3);
			of[t[i] as usize].get_or_insert(Spot { k: t[i], c: *t, face: *f, w });
		}
	}
	let spots: Vec<Spot> = of.into_iter().flatten().collect();
	let mut corner = vec![None; m.corners()];
	if let Some(sun) = &mut sun {
		let v = sun.places(s, &set.job, b, &spots)?;
		spots.iter().zip(v).for_each(|(s, v)| corner[s.k as usize] = v);
	} else {
		let found: Vec<Found> = spots.par_iter().filter_map(|s| set.job.find(b, 0, *s, &set.high)).collect();
		let lists: Vec<Vec<Found>> = found.chunks(1024).map(|l| l.to_vec()).collect();
		let v = set.job.answers(b, &lists, &set.high, &set.round)?.concat();
		found.iter().zip(v).for_each(|(f, v)| corner[f.k as usize] = Some(v));
	}
	if corner.iter().all(|c| c.is_none()) {
		bail!("no ray found the detailed mesh: raise `extrusion` and `depth`");
	}
	let missed = corner.iter().filter(|c| c.is_none()).count();
	let (domain, data): (Domain, Vec<Vec4>) = if a.corners {
		(Domain::Corner, corner.iter().map(|c| c.unwrap_or(Vec4::W)).collect())
	} else {
		let mut sum = vec![Vec4::ZERO; m.verts()];
		let mut n = vec![0.0; m.verts()];
		for (c, v) in corner.iter().enumerate() {
			if let Some(v) = v {
				let k = m.corner_verts[c] as usize;
				sum[k] += *v;
				n[k] += 1.0;
			}
		}
		(Domain::Vertex, sum.into_iter().zip(n).map(|(s, n)| if n > 0.0 { s / n } else { Vec4::W }).collect())
	};
	let name = if a.name.is_empty() { attr::COLOR.to_string() } else { a.name.clone() };
	let m = s.doc.meshes.get_mut(id).unwrap();
	m.set_attr(&name, domain, AttrData::Vec4(data.into()));
	m.active_color = name.clone();
	let mut r = json!({ "colors": name });
	if missed > 0 {
		r["rays_that_found_nothing"] = json!(missed);
	}
	Ok(r)
}

pub fn register(r: &mut Registry) {
	r.add::<Bake, _, _>("bake.run", "Bake", "Write something about a surface into its texture: normals, occlusion, curvature, cavity, thickness, position, height, ids, the maps of its materials, vertex colours, light, or an image seen through another UV map; from itself or from detailed meshes.", bake).menu("Paint").poll(crate::sculpt::on_mesh);
	r.add::<ToVertices, _, _>("bake.to_vertices", "Bake to Vertex Colors", "The same as bake.run, but into the colours of the vertices; with what = image a texture becomes vertex colours.", to_vertices).menu("Paint").poll(crate::sculpt::on_mesh);
	queue::register(r);
}
