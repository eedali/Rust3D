//! What a material shows, as numbers at places of a surface: base colour, roughness and so on, without any light.
use crate::paint::texels::{Texels, attribute};
use anyhow::{Result, anyhow};
use glam::{Mat3, Vec2, Vec3, Vec4};
use r3d_core::*;
use r3d_geom::normals;
use r3d_nodes::field::{self, Arr, Cell, Col, Field, Kind, Places};

/// Sockets of the Principled surface behind the maps one can paint and bake.
const SOCKETS: [(&str, &str, Kind); 8] = [
	("base_color", "Base Color", Kind::Color),
	("metallic", "Metallic", Kind::Float),
	("roughness", "Roughness", Kind::Float),
	("alpha", "Alpha", Kind::Float),
	("transmission", "Transmission Weight", Kind::Float),
	("subsurface", "Subsurface Weight", Kind::Float),
	("coat", "Coat Weight", Kind::Float),
	("ior", "IOR", Kind::Float),
];
pub fn kind(map: &str) -> Kind {
	if matches!(map, "base_color" | "emission") { Kind::Color } else { Kind::Float }
}
fn plain(map: &str) -> Field {
	match map {
		"base_color" => Field::one(Cell::Color(Vec4::new(0.8, 0.8, 0.8, 1.0))),
		"emission" => Field::one(Cell::Color(Vec4::W)),
		"alpha" => Field::one(Cell::Float(1.0)),
		"roughness" | "height" => Field::one(Cell::Float(0.5)),
		_ => Field::one(Cell::Float(0.0)),
	}
}
/// A map of a material. Mixed surfaces are mixed the same way.
pub fn channel(doc: &Document, mat: Id<Material>, map: &str) -> Result<Field> {
	let m = doc.materials.get(mat).ok_or_else(|| anyhow!("the material is gone"))?;
	let t = &m.nodes;
	let Some(out) = t.nodes.iter().find(|n| n.kind == "output_material") else {
		let c = m.viewport_color;
		return Ok(match map {
			"base_color" => Field::one(Cell::Color(c)),
			"metallic" => Field::one(Cell::Float(m.viewport_metallic)),
			"roughness" => Field::one(Cell::Float(m.viewport_roughness)),
			_ => plain(map),
		});
	};
	match t.input_link(out.id, "Surface") {
		Some(l) => of_node(doc, t, l.from, map, 0),
		None => Ok(plain(map)),
	}
}
fn of_node(doc: &Document, t: &NodeTree, id: u32, map: &str, depth: u32) -> Result<Field> {
	let n = t.node(id).ok_or_else(|| anyhow!("a node is missing"))?;
	let read = |s: &str, k| field::of_input(doc, t, id, s, k);
	let below = |s: &str| t.input_link(id, s).filter(|_| depth < 16).map(|l| of_node(doc, t, l.from, map, depth + 1)).transpose();
	Ok(match n.kind.as_str() {
		"bsdf_principled" if map == "emission" => read("Emission Color", Kind::Color)?.zip(&read("Emission Strength", Kind::Float)?, |c: Vec4, s: f32| (c.truncate() * s).extend(1.0)),
		"bsdf_principled" => match SOCKETS.iter().find(|s| s.0 == map) {
			Some((_, s, k)) => read(s, *k)?,
			None => plain(map),
		},
		"mix_shader" => match (below("Shader 1")?, below("Shader 2")?) {
			(Some(a), Some(b)) => {
				let f = read("Fac", Kind::Float)?;
				if kind(map) == Kind::Color {
					Field::zip3(&f, &a, &b, |f: f32, a: Vec4, b: Vec4| a.lerp(b, f.clamp(0.0, 1.0)))
				} else {
					Field::zip3(&f, &a, &b, |f: f32, a: f32, b: f32| a + (b - a) * f.clamp(0.0, 1.0))
				}
			}
			(a, b) => a.or(b).unwrap_or_else(|| plain(map)),
		},
		"add_shader" => match (below("Shader 1")?, below("Shader 2")?) {
			(Some(a), Some(b)) if map == "emission" => a.zip(&b, |a: Vec4, b: Vec4| (a.truncate() + b.truncate()).extend(1.0)),
			(a, b) => a.or(b).unwrap_or_else(|| plain(map)),
		},
		"emission" => match map {
			"emission" => read("Color", Kind::Color)?.zip(&read("Strength", Kind::Float)?, |c: Vec4, s: f32| (c.truncate() * s).extend(1.0)),
			"base_color" => Field::one(Cell::Color(Vec4::W)),
			_ => plain(map),
		},
		_ => match map {
			"base_color" => read("Color", Kind::Color).or_else(|_| read("Base Color", Kind::Color)).unwrap_or_else(|_| plain(map)),
			"roughness" => read("Roughness", Kind::Float).unwrap_or_else(|_| plain(map)),
			"metallic" if n.kind == "bsdf_metal" => Field::one(Cell::Float(1.0)),
			_ => plain(map),
		},
	})
}

/// A place on a mesh: number of the pixel, corners of the triangle, face, weights of the corners.
#[derive(Clone, Copy, Debug)]
pub struct Spot {
	pub k: u32,
	pub c: [u32; 3],
	pub face: u32,
	pub w: Vec3,
}
/// The pixels of a square that show something.
pub fn spots(t: &Texels, square: usize) -> Vec<Spot> {
	let mut l = Vec::new();
	t.each(square, |k, tri, x, y| l.push(Spot { k: k as u32, c: t.corners[tri as usize], face: t.faces[tri as usize], w: t.weights_at(tri, x, y) }));
	l
}
/// A mesh ready to be asked for the things materials look at.
pub struct Skin {
	pub mesh: Mesh,
	pub uv: Option<Buf<Vec2>>,
	/// per corner; None = flat faces
	nrm: Option<Vec<Vec3>>,
	lo: Vec3,
	size: Vec3,
}
impl Skin {
	pub fn new(mesh: Mesh, uv: Option<Buf<Vec2>>) -> Skin {
		let (lo, hi) = mesh.bounds().unwrap_or((Vec3::ZERO, Vec3::ONE));
		Skin { nrm: normals::corner_normals(&mesh), lo, size: (hi - lo).max(Vec3::splat(1e-9)), uv, mesh }
	}
	fn corner(&self, c: u32) -> Vec3 {
		self.mesh.positions[self.mesh.corner_verts[c as usize] as usize]
	}
	pub fn position(&self, s: &Spot) -> Vec3 {
		self.corner(s.c[0]) * s.w.x + self.corner(s.c[1]) * s.w.y + self.corner(s.c[2]) * s.w.z
	}
	pub fn true_normal(&self, s: &Spot) -> Vec3 {
		let [a, b, c] = s.c.map(|c| self.corner(c));
		(b - a).cross(c - a).normalize_or(Vec3::Z)
	}
	pub fn normal(&self, s: &Spot) -> Vec3 {
		match &self.nrm {
			Some(n) => (n[s.c[0] as usize] * s.w.x + n[s.c[1] as usize] * s.w.y + n[s.c[2] as usize] * s.w.z).normalize_or(Vec3::Z),
			None => self.true_normal(s),
		}
	}
	pub fn uv_at(&self, s: &Spot) -> Vec2 {
		self.uv.as_ref().map_or(Vec2::ZERO, |u| u[s.c[0] as usize] * s.w.x + u[s.c[1] as usize] * s.w.y + u[s.c[2] as usize] * s.w.z)
	}
	/// Directions on the surface in which u and v grow, as the renderer takes them: one pair per triangle, in the space of
	/// the object (not of length one, so that a matrix can still be applied).
	pub fn tangents(&self, s: &Spot) -> Option<(Vec3, Vec3)> {
		let u = self.uv.as_ref()?;
		let ([a, b, c], [x, y, z]) = (s.c.map(|c| self.corner(c)), s.c.map(|c| u[c as usize]));
		let (d1, d2) = (y - x, z - x);
		let det = d1.perp_dot(d2);
		(det.abs() >= 1e-20).then(|| (((b - a) * d2.y - (c - a) * d1.y) / det, ((c - a) * d1.x - (b - a) * d2.x) / det))
	}
	/// What the numbers of a normal map mean at a place: across, up and out, the same the renderer builds. Mirrored islands
	/// keep green pointing the way v grows, as game engines have it.
	pub fn frame(n: Vec3, tangents: Option<(Vec3, Vec3)>) -> Mat3 {
		let Some((t, v)) = tangents else {
			let t = n.cross(Vec3::Z);
			return Mat3::from_cols(t, n.cross(t), n);
		};
		let t = t.normalize_or(Vec3::X);
		let b = n.cross(t);
		Mat3::from_cols(t, if b.dot(v) < 0.0 { -b } else { b }, n)
	}
	pub fn attribute(&self, name: &str, s: &Spot) -> Option<Vec4> {
		attribute(&self.mesh, name, s.c, s.face, s.w)
	}
	/// What fields may ask for at some places.
	pub fn places(&self, l: &[Spot]) -> Places {
		let mut p = Places { n: l.len(), ..Default::default() };
		let pos: Vec<Vec3> = l.iter().map(|s| self.position(s)).collect();
		let vec = |v: Vec<Vec3>| Arr::Many(Col::Vec(v.into()));
		p.columns.insert("generated".into(), vec(pos.iter().map(|p| (*p - self.lo) / self.size).collect()));
		p.columns.insert("normal".into(), vec(l.iter().map(|s| self.normal(s)).collect()));
		p.columns.insert("position".into(), vec(pos));
		p.columns.insert("uv".into(), vec(l.iter().map(|s| self.uv_at(s).extend(0.0)).collect()));
		p.columns.insert("tangent".into(), vec(l.iter().map(|s| self.tangents(s).map_or(Vec3::X, |t| t.0.normalize_or(Vec3::X))).collect()));
		for (n, a) in self.mesh.attrs.iter().filter(|a| !a.0.starts_with('.') && a.1.domain != Domain::Edge) {
			let v: Vec<Vec4> = l.iter().map(|s| self.attribute(n, s).unwrap_or_default()).collect();
			let c = match a.data {
				AttrData::Vec4(_) => Col::Color(v.into()),
				AttrData::Vec2(_) | AttrData::Vec3(_) => Col::Vec(v.iter().map(|v| v.truncate()).collect()),
				_ => Col::Float(v.iter().map(|v| v.x).collect()),
			};
			p.columns.insert(n.clone(), Arr::Many(c));
		}
		p
	}
	/// Fields at some places, as four numbers each.
	pub fn evaluate(&self, l: &[Spot], fields: &[&Field]) -> Vec<Vec<Vec4>> {
		if l.is_empty() {
			return fields.iter().map(|_| Vec::new()).collect();
		}
		read(&self.places(l), fields)
	}
}
fn read(p: &Places, fields: &[&Field]) -> Vec<Vec<Vec4>> {
	field::evaluate(p, fields)
		.into_iter()
		.map(|a| {
			(0..p.n)
				.map(|i| match a.get(i) {
					Cell::Float(v) => Vec4::new(v, v, v, 1.0),
					Cell::Vec(v) => v.extend(1.0),
					Cell::Color(c) => c,
					_ => Vec4::ZERO,
				})
				.collect()
		})
		.collect()
}

/// How a material bends the normal: normal maps and bumps, the way the renderer reads them.
pub enum Bend {
	Map { color: Field, strength: Field, flip: bool, object: bool },
	Bump { height: Field, strength: Field, distance: Field, sign: f32, below: Option<Box<Bend>> },
}
/// What is plugged into the normal of a material; None when that is nothing, or something else.
pub fn bend(doc: &Document, mat: Id<Material>) -> Option<Bend> {
	let t = &doc.materials.get(mat)?.nodes;
	let out = t.nodes.iter().find(|n| n.kind == "output_material")?;
	let mut at = t.input_link(out.id, "Surface")?.from;
	for _ in 0..16 {
		if t.input_link(at, "Normal").is_some() {
			break;
		}
		// of mixed surfaces the first one
		at = t.input_link(at, "Shader 1").or_else(|| t.input_link(at, "Shader 2"))?.from;
	}
	bend_of(doc, t, t.input_link(at, "Normal")?.from, 0)
}
fn bend_of(doc: &Document, t: &NodeTree, id: u32, depth: u32) -> Option<Bend> {
	let n = t.node(id).filter(|_| depth < 8)?;
	let read = |s: &str, k| field::of_input(doc, t, id, s, k).ok();
	let on = |k: &str| n.params.get(k).is_some_and(|v| matches!(v, Value::Bool(true)));
	match n.kind.as_str() {
		"normal_map" => {
			let space = n.params.get("space").and_then(|v| if let Value::Str(s) = v { Some(s.as_str()) } else { None }).unwrap_or("tangent");
			(space != "world").then_some(())?;
			Some(Bend::Map { color: read("Color", Kind::Color)?, strength: read("Strength", Kind::Float)?, flip: on("flip_green"), object: space == "object" })
		}
		"bump" => {
			let below = t.input_link(id, "Normal").and_then(|l| bend_of(doc, t, l.from, depth + 1)).map(Box::new);
			if t.input_link(id, "Height").is_none() {
				return below.map(|b| *b);
			}
			Some(Bend::Bump { height: read("Height", Kind::Float)?, strength: read("Strength", Kind::Float)?, distance: read("Distance", Kind::Float)?, sign: if on("invert") { -1.0 } else { 1.0 }, below })
		}
		_ => None,
	}
}
impl Bend {
	/// Normals in the space of the object. `step`: how far apart heights are compared, about a pixel.
	pub fn normals(&self, k: &Skin, l: &[Spot], step: f32) -> Vec<Vec3> {
		match self {
			Bend::Map { color, strength, flip, object } => {
				let v = k.evaluate(l, &[color, strength]);
				l.iter()
					.enumerate()
					.map(|(i, s)| {
						let n = k.normal(s);
						let m = (v[0][i].truncate() * 2.0 - 1.0) * Vec3::new(1.0, if *flip { -1.0 } else { 1.0 }, 1.0);
						let e = if *object { m } else { Skin::frame(n, k.tangents(s)) * m };
						n.lerp(e.normalize_or(n), v[1][i].x).normalize_or(n)
					})
					.collect()
			}
			Bend::Bump { height, strength, distance, sign, below } => {
				let n: Vec<Vec3> = match below {
					Some(b) => b.normals(k, l, step),
					None => l.iter().map(|s| k.normal(s)).collect(),
				};
				let axes: Vec<(Vec3, Vec3)> = n.iter().map(|n| { let x = n.any_orthonormal_vector(); (x, n.cross(x)) }).collect();
				let here = k.places(l);
				let v = read(&here, &[height, strength, distance]);
				// the same material a step to the side: place, generated and UV coordinates move
				let there = |side: &dyn Fn(usize) -> Vec3| {
					let mut p = Places { n: l.len(), columns: here.columns.clone() };
					let get = |n: &str, i: usize| if let Some(Cell::Vec(v)) = here.columns.get(n).map(|a| a.get(i)) { v } else { Vec3::ZERO };
					let vec = |f: &dyn Fn(usize) -> Vec3| Arr::Many(Col::Vec((0..l.len()).map(f).collect()));
					p.columns.insert("position".into(), vec(&|i| get("position", i) + side(i)));
					p.columns.insert("generated".into(), vec(&|i| get("generated", i) + side(i) / k.size));
					p.columns.insert("uv".into(), vec(&|i| get("uv", i) + k.across(&l[i], side(i)).extend(0.0)));
					read(&p, &[height]).swap_remove(0)
				};
				let (a, b) = (there(&|i| axes[i].0 * step), there(&|i| axes[i].1 * step));
				(0..l.len())
					.map(|i| {
						let (x, y) = axes[i];
						let e = n[i] - (x * (a[i].x - v[0][i].x) + y * (b[i].x - v[0][i].x)) * (sign * v[2][i].x / step);
						n[i].lerp(e.normalize_or(n[i]), v[1][i].x).normalize_or(n[i])
					})
					.collect()
			}
		}
	}
}
impl Skin {
	/// How far a step on the surface goes on the UV map.
	fn across(&self, s: &Spot, d: Vec3) -> Vec2 {
		let Some(u) = &self.uv else { return Vec2::ZERO };
		let ([a, b, c], [x, y, z]) = (s.c.map(|c| self.corner(c)), s.c.map(|c| u[c as usize]));
		let (e, f) = (b - a, c - a);
		let (ee, ef, ff) = (e.dot(e), e.dot(f), f.dot(f));
		let det = ee * ff - ef * ef;
		if det.abs() < 1e-30 {
			return Vec2::ZERO;
		}
		let (p, q) = (d.dot(e), d.dot(f));
		(y - x) * ((p * ff - q * ef) / det) + (z - x) * ((q * ee - p * ef) / det)
	}
}
