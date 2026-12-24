//! Polygon meshes as flat arrays: any number of corners per face, any number of named attributes.
use crate::{AnimData, Buf, Id, Material, PropMap, datablock};
use glam::{Vec2, Vec3, Vec4};
use r3d_derive::{Reflect, ReflectEnum};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Domain {
	#[default]
	Vertex,
	Edge,
	Face,
	Corner,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttrData {
	Bool(Buf<u8>),
	I32(Buf<i32>),
	F32(Buf<f32>),
	Vec2(Buf<Vec2>),
	Vec3(Buf<Vec3>),
	Vec4(Buf<Vec4>),
}

macro_rules! each {
	($s:expr, $b:ident => $e:expr) => {
		match $s {
			AttrData::Bool($b) => $e,
			AttrData::I32($b) => $e,
			AttrData::F32($b) => $e,
			AttrData::Vec2($b) => $e,
			AttrData::Vec3($b) => $e,
			AttrData::Vec4($b) => $e,
		}
	};
}
macro_rules! same_kind {
	($s:expr, $b:ident => $e:expr) => {
		match $s {
			AttrData::Bool($b) => AttrData::Bool($e),
			AttrData::I32($b) => AttrData::I32($e),
			AttrData::F32($b) => AttrData::F32($e),
			AttrData::Vec2($b) => AttrData::Vec2($e),
			AttrData::Vec3($b) => AttrData::Vec3($e),
			AttrData::Vec4($b) => AttrData::Vec4($e),
		}
	};
}

impl AttrData {
	pub fn len(&self) -> usize {
		each!(self, b => b.len())
	}
	pub fn is_empty(&self) -> bool {
		self.len() == 0
	}
	pub fn key(&self) -> usize {
		each!(self, b => b.key())
	}
	/// New array with element i taken from `map[i]`; `u32::MAX` gives the default.
	pub fn gather(&self, map: &[u32]) -> AttrData {
		same_kind!(self, b => map.iter().map(|&i| b.get(i as usize).copied().unwrap_or_default()).collect())
	}
	pub fn resize(&mut self, n: usize) {
		each!(self, b => b.make_mut().resize(n, Default::default()))
	}
	pub fn zeros_like(&self, n: usize) -> AttrData {
		let mut a = self.gather(&[]);
		a.resize(n);
		a
	}
	pub fn append(&mut self, o: &AttrData) -> bool {
		match (self, o) {
			(AttrData::Bool(a), AttrData::Bool(b)) => a.make_mut().extend_from_slice(b),
			(AttrData::I32(a), AttrData::I32(b)) => a.make_mut().extend_from_slice(b),
			(AttrData::F32(a), AttrData::F32(b)) => a.make_mut().extend_from_slice(b),
			(AttrData::Vec2(a), AttrData::Vec2(b)) => a.make_mut().extend_from_slice(b),
			(AttrData::Vec3(a), AttrData::Vec3(b)) => a.make_mut().extend_from_slice(b),
			(AttrData::Vec4(a), AttrData::Vec4(b)) => a.make_mut().extend_from_slice(b),
			_ => return false,
		}
		true
	}
	/// Element i as up to four floats.
	pub fn get4(&self, i: usize) -> Vec4 {
		match self {
			AttrData::Bool(b) => Vec4::splat(b.get(i).copied().unwrap_or(0) as f32),
			AttrData::I32(b) => Vec4::splat(b.get(i).copied().unwrap_or(0) as f32),
			AttrData::F32(b) => Vec4::splat(b.get(i).copied().unwrap_or(0.0)),
			AttrData::Vec2(b) => b.get(i).copied().unwrap_or_default().extend(0.0).extend(1.0),
			AttrData::Vec3(b) => b.get(i).copied().unwrap_or_default().extend(1.0),
			AttrData::Vec4(b) => b.get(i).copied().unwrap_or_default(),
		}
	}
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Attribute {
	pub domain: Domain,
	pub data: AttrData,
}

/// Names with a meaning. Anything else is the user's own attribute.
pub mod attr {
	pub const UV: &str = "UVMap";
	pub const COLOR: &str = "Color";
	/// face, i32
	pub const MATERIAL: &str = "material_index";
	/// face, bool: flat shaded faces (absent = smooth)
	pub const SHARP_FACE: &str = "sharp_face";
	/// edge, bool
	pub const SHARP_EDGE: &str = "sharp_edge";
	pub const SEAM: &str = "seam";
	/// edge, f32 0..1
	pub const CREASE: &str = "crease_edge";
	pub const CREASE_VERT: &str = "crease_vert";
	pub const BEVEL_EDGE: &str = "bevel_weight_edge";
	pub const BEVEL_VERT: &str = "bevel_weight_vert";
	/// corner, vec3: normals kept from an import
	pub const NORMAL: &str = "custom_normal";
	pub const SEL_VERT: &str = ".select_vert";
	pub const SEL_EDGE: &str = ".select_edge";
	pub const SEL_FACE: &str = ".select_face";
	pub const HIDE_VERT: &str = ".hide_vert";
	pub const HIDE_EDGE: &str = ".hide_edge";
	pub const HIDE_FACE: &str = ".hide_face";
	pub const SEL_UV: &str = ".select_uv";
	pub const PIN_UV: &str = ".pin_uv";
	/// vertex, f32: sculpt mask
	pub const MASK: &str = ".sculpt_mask";
	/// face, i32
	pub const FACE_SET: &str = ".sculpt_face_set";
	/// vertex group weights are vertex f32 attributes with this prefix
	pub const GROUP: &str = "group:";
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect, Default)]
#[serde(default)]
pub struct ShapeKey {
	pub name: String,
	#[prop(min = 0.0, max = 1.0)]
	pub value: f32,
	pub mute: bool,
	#[prop(desc = "Name of the key this one is relative to; empty = the basis")]
	pub relative_to: String,
	#[prop(desc = "Vertex group that limits the key")]
	pub vertex_group: String,
	pub slider_min: f32,
	pub slider_max: f32,
	#[prop(desc = "Place of the key on the time line of absolute keys")]
	pub frame: f32,
	#[prop(skip)]
	pub positions: Buf<Vec3>,
}

/// Finer versions of a mesh for sculpting, each made by smooth subdivision of the one below.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Multires {
	/// How far the vertices of each level are from the smoothed level below, in the frame of its surface.
	pub levels: Vec<Buf<Vec3>>,
	/// Sculpt mask of the level that has as many vertices.
	pub mask: Buf<f32>,
}
#[derive(Clone, Debug, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Mesh {
	pub name: String,
	#[prop(skip)]
	pub positions: Buf<Vec3>,
	#[prop(skip)]
	pub edges: Buf<[u32; 2]>,
	/// `faces() + 1` entries; face f owns corners `face_offsets[f]..face_offsets[f + 1]`
	#[prop(skip)]
	pub face_offsets: Buf<u32>,
	#[prop(skip)]
	pub corner_verts: Buf<u32>,
	/// the edge from this corner's vertex to the next corner's vertex
	#[prop(skip)]
	pub corner_edges: Buf<u32>,
	#[prop(skip)]
	pub attrs: BTreeMap<String, Attribute>,
	pub materials: Vec<Id<Material>>,
	pub shape_keys: Vec<ShapeKey>,
	pub active_shape: String,
	#[prop(desc = "Go from key to key along `shape_time` instead of adding them up by value")]
	pub shape_absolute: bool,
	pub shape_time: f32,
	#[prop(desc = "Name of the UV map used by default")]
	pub active_uv: String,
	#[prop(desc = "Name of the colour attribute used by default")]
	pub active_color: String,
	pub active_group: String,
	#[prop(skip)]
	pub multires: Multires,
	#[prop(skip)]
	pub anim: AnimData,
	pub props: PropMap,
}
datablock!(Mesh, Mesh, meshes);

impl Default for Mesh {
	fn default() -> Self {
		Mesh {
			name: "Mesh".into(),
			positions: Buf::default(),
			edges: Buf::default(),
			face_offsets: vec![0].into(),
			corner_verts: Buf::default(),
			corner_edges: Buf::default(),
			attrs: BTreeMap::new(),
			materials: Vec::new(),
			shape_keys: Vec::new(),
			active_shape: String::new(),
			shape_absolute: false,
			shape_time: 0.0,
			active_uv: attr::UV.into(),
			active_color: attr::COLOR.into(),
			active_group: String::new(),
			multires: Multires::default(),
			anim: AnimData::default(),
			props: PropMap::new(),
		}
	}
}

impl Mesh {
	pub fn verts(&self) -> usize {
		self.positions.len()
	}
	pub fn faces(&self) -> usize {
		self.face_offsets.len().saturating_sub(1)
	}
	pub fn corners(&self) -> usize {
		self.corner_verts.len()
	}
	pub fn triangles(&self) -> usize {
		self.corners().saturating_sub(2 * self.faces())
	}
	pub fn face_range(&self, f: usize) -> std::ops::Range<usize> {
		self.face_offsets[f] as usize..self.face_offsets[f + 1] as usize
	}
	pub fn face_verts(&self, f: usize) -> &[u32] {
		&self.corner_verts[self.face_range(f)]
	}
	pub fn domain_len(&self, d: Domain) -> usize {
		match d {
			Domain::Vertex => self.verts(),
			Domain::Edge => self.edges.len(),
			Domain::Face => self.faces(),
			Domain::Corner => self.corners(),
		}
	}
	/// Build from faces given as vertex lists; edges are derived.
	pub fn from_faces<F: AsRef<[u32]>>(name: &str, positions: Vec<Vec3>, faces: &[F]) -> Mesh {
		let mut off = Vec::with_capacity(faces.len() + 1);
		off.push(0);
		let mut cv = Vec::new();
		for f in faces {
			cv.extend_from_slice(f.as_ref());
			off.push(cv.len() as u32);
		}
		let mut m = Mesh { name: name.into(), positions: positions.into(), face_offsets: off.into(), corner_verts: cv.into(), ..Default::default() };
		m.rebuild_edges(&[]);
		m
	}
	/// Derive `edges` and `corner_edges` from the faces; `loose` edges are kept as well. Edge attributes are dropped.
	pub fn rebuild_edges(&mut self, loose: &[[u32; 2]]) {
		let key = |a: u32, b: u32| if a < b { [a, b] } else { [b, a] };
		let n = self.corners();
		let mut keys = Vec::with_capacity(n);
		for f in 0..self.faces() {
			let l = self.face_verts(f);
			keys.extend((0..l.len()).map(|i| key(l[i], l[if i + 1 == l.len() { 0 } else { i + 1 }])));
		}
		// corners by the lower vertex of their edge, in order
		let mut start = vec![0u32; self.verts().max(keys.iter().map(|k| k[0] as usize + 1).max().unwrap_or(0)) + 1];
		keys.iter().for_each(|k| start[k[0] as usize + 1] += 1);
		for i in 1..start.len() {
			start[i] += start[i - 1];
		}
		let mut at = start.clone();
		let mut list = vec![0u32; n];
		for (c, k) in keys.iter().enumerate() {
			let a = &mut at[k[0] as usize];
			list[*a as usize] = c as u32;
			*a += 1;
		}
		// the first corner on the same edge
		let first: Vec<std::sync::atomic::AtomicU32> = (0..n as u32).into_par_iter().with_min_len(1 << 16).map(std::sync::atomic::AtomicU32::new).collect();
		let set = |c: u32, to: u32| first[c as usize].store(to, std::sync::atomic::Ordering::Relaxed);
		start.par_windows(2).with_min_len(4096).for_each(|w| {
			let l = &list[w[0] as usize..w[1] as usize];
			if l.len() <= 24 {
				for (i, c) in l.iter().enumerate() {
					if let Some(f) = l[..i].iter().find(|f| keys[**f as usize][1] == keys[*c as usize][1]) {
						set(*c, *f);
					}
				}
			} else {
				// the hub of a fan
				let mut l: Vec<(u32, u32)> = l.iter().map(|c| (keys[*c as usize][1], *c)).collect();
				l.sort_unstable();
				l.chunk_by(|a, b| a.0 == b.0).for_each(|g| g[1..].iter().for_each(|x| set(x.1, g[0].1)));
			}
		});
		let mut edges = Vec::with_capacity(n / 2 + loose.len());
		let mut ce = vec![0u32; n];
		for (c, f) in first.iter().enumerate() {
			let f = f.load(std::sync::atomic::Ordering::Relaxed) as usize;
			ce[c] = if f == c {
				edges.push(keys[c]);
				edges.len() as u32 - 1
			} else {
				ce[f]
			};
		}
		let mut seen = rustc_hash::FxHashSet::default();
		for e in loose {
			let k = key(e[0], e[1]);
			let of = start.get(k[0] as usize..k[0] as usize + 2).map_or(&[][..], |w| &list[w[0] as usize..w[1] as usize]);
			if of.iter().all(|c| keys[*c as usize] != k) && seen.insert(k) {
				edges.push(*e);
			}
		}
		self.edges = edges.into();
		self.corner_edges = ce.into();
		self.attrs.retain(|_, a| a.domain != Domain::Edge);
	}
	/// Every array has the size it should have and every index points somewhere.
	pub fn check(&self) -> Result<(), String> {
		let (v, e) = (self.verts() as u32, self.edges.len() as u32);
		if self.face_offsets.first() != Some(&0) || self.face_offsets.last().copied() != Some(self.corners() as u32) {
			return Err("face offsets do not cover the corners".into());
		}
		if let Some(f) = (0..self.faces()).find(|&f| self.face_offsets[f + 1] < self.face_offsets[f] + 3) {
			return Err(format!("face {f} has fewer than 3 corners"));
		}
		if self.corner_verts.iter().any(|&i| i >= v) || self.edges.iter().flatten().any(|&i| i >= v) {
			return Err("vertex index out of range".into());
		}
		if self.corner_edges.len() != self.corners() || self.corner_edges.iter().any(|&i| i >= e) {
			return Err("edge index out of range".into());
		}
		for (n, a) in &self.attrs {
			if a.data.len() != self.domain_len(a.domain) {
				return Err(format!("attribute {n} has {} values for {} elements", a.data.len(), self.domain_len(a.domain)));
			}
		}
		if let Some(k) = self.shape_keys.iter().find(|k| k.positions.len() != self.verts()) {
			return Err(format!("shape key {} has the wrong size", k.name));
		}
		if self.positions.iter().any(|p| !p.is_finite()) {
			return Err("a vertex position is not a number".into());
		}
		Ok(())
	}
	pub fn set_attr(&mut self, name: &str, domain: Domain, data: AttrData) {
		self.attrs.insert(name.into(), Attribute { domain, data });
	}
	pub fn bools(&self, name: &str) -> Option<&Buf<u8>> {
		match &self.attrs.get(name)?.data {
			AttrData::Bool(b) => Some(b),
			_ => None,
		}
	}
	pub fn ints(&self, name: &str) -> Option<&Buf<i32>> {
		match &self.attrs.get(name)?.data {
			AttrData::I32(b) => Some(b),
			_ => None,
		}
	}
	pub fn floats(&self, name: &str) -> Option<&Buf<f32>> {
		match &self.attrs.get(name)?.data {
			AttrData::F32(b) => Some(b),
			_ => None,
		}
	}
	pub fn vec2s(&self, name: &str) -> Option<&Buf<Vec2>> {
		match &self.attrs.get(name)?.data {
			AttrData::Vec2(b) => Some(b),
			_ => None,
		}
	}
	pub fn vec3s(&self, name: &str) -> Option<&Buf<Vec3>> {
		match &self.attrs.get(name)?.data {
			AttrData::Vec3(b) => Some(b),
			_ => None,
		}
	}
	pub fn vec4s(&self, name: &str) -> Option<&Buf<Vec4>> {
		match &self.attrs.get(name)?.data {
			AttrData::Vec4(b) => Some(b),
			_ => None,
		}
	}
	/// The active UV map, or the first corner Vec2 attribute.
	pub fn uvs(&self) -> Option<&Buf<Vec2>> {
		self.vec2s(&self.active_uv).or_else(|| {
			self.attrs.values().find_map(|a| match (&a.data, a.domain) {
				(AttrData::Vec2(b), Domain::Corner) => Some(b),
				_ => None,
			})
		})
	}
	pub fn uv_names(&self) -> Vec<String> {
		self.attrs.iter().filter(|(_, a)| a.domain == Domain::Corner && matches!(a.data, AttrData::Vec2(_))).map(|x| x.0.clone()).collect()
	}
	pub fn group_names(&self) -> Vec<String> {
		self.attrs.keys().filter_map(|k| k.strip_prefix(attr::GROUP).map(String::from)).collect()
	}
	pub fn group(&self, name: &str) -> Option<&Buf<f32>> {
		self.floats(&format!("{}{name}", attr::GROUP))
	}
	pub fn material_of(&self, f: usize) -> usize {
		self.ints(attr::MATERIAL).and_then(|m| m.get(f)).map(|i| (*i).max(0) as usize).unwrap_or(0)
	}
	pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
		let mut it = self.positions.iter();
		let f = *it.next()?;
		Some(it.fold((f, f), |(a, b), p| (a.min(*p), b.max(*p))))
	}
	/// Fan triangulation is wrong for concave faces; this clips ears. Calls `out(face, [corner; 3])`.
	pub fn triangulate(&self, out: impl FnMut(usize, [u32; 3])) {
		self.triangulate_some(0..self.faces(), out);
	}
	fn triangulate_some(&self, faces: std::ops::Range<usize>, mut out: impl FnMut(usize, [u32; 3])) {
		let mut ear = EarClip::default();
		for f in faces {
			let r = self.face_range(f);
			let s = r.start as u32;
			match r.len() {
				3 => out(f, [s, s + 1, s + 2]),
				4 => {
					let p = |i: usize| self.positions[self.corner_verts[r.start + i] as usize];
					// a quad is cut from its first corner, unless only the other way keeps both halves facing the same way.
					// The shorter diagonal would jump to and fro in a mesh that moves.
					let (a, b, c, d) = (p(0), p(1), p(2), p(3));
					let ac = (b - a).cross(c - a).dot((c - a).cross(d - a));
					let bd = (c - b).cross(d - b).dot((d - b).cross(a - b));
					let first = ac > 0.0 || bd <= 0.0;
					if first {
						out(f, [s, s + 1, s + 2]);
						out(f, [s, s + 2, s + 3]);
					} else {
						out(f, [s + 1, s + 2, s + 3]);
						out(f, [s + 1, s + 3, s]);
					}
				}
				_ => ear.run(self.face_verts(f).iter().map(|&v| self.positions[v as usize]), |t| out(f, t.map(|i| s + i))),
			}
		}
	}
	/// Triangles as corner indices, with the face of each.
	pub fn tris(&self) -> (Vec<[u32; 3]>, Vec<u32>) {
		const MANY: usize = 8192;
		let nf = self.faces();
		if nf < 2 * MANY {
			let (mut t, mut f) = (Vec::with_capacity(self.triangles()), Vec::with_capacity(self.triangles()));
			self.triangulate(|face, c| {
				t.push(c);
				f.push(face as u32);
			});
			return (t, f);
		}
		let part = |k: usize| k * MANY..((k + 1) * MANY).min(nf);
		let count: Vec<usize> = (0..nf.div_ceil(MANY)).into_par_iter().map(|k| part(k).map(|f| self.face_range(f).len().saturating_sub(2)).sum()).collect();
		let n = count.iter().sum();
		let (mut t, mut f) = (vec![[0u32; 3]; n], vec![0u32; n]);
		let mut parts = Vec::with_capacity(count.len());
		let (mut a, mut b) = (&mut t[..], &mut f[..]);
		for (k, n) in count.into_iter().enumerate() {
			let (x, y) = (a.split_at_mut(n), b.split_at_mut(n));
			parts.push((part(k), x.0, y.0));
			(a, b) = (x.1, y.1);
		}
		parts.into_par_iter().for_each(|(faces, t, f)| {
			let mut i = 0;
			self.triangulate_some(faces, |face, c| {
				(t[i], f[i]) = (c, face as u32);
				i += 1;
			});
		});
		(t, f)
	}
	pub fn face_normal(&self, f: usize) -> Vec3 {
		newell(self.face_verts(f).iter().map(|&v| self.positions[v as usize])).normalize_or_zero()
	}
}

/// Area-weighted normal of a polygon (twice the area long).
pub fn newell(pts: impl Iterator<Item = Vec3> + Clone) -> Vec3 {
	let Some(o) = pts.clone().next() else { return Vec3::ZERO };
	let mut n = Vec3::ZERO;
	let mut prev = None;
	for p in pts {
		let q = p - o;
		if let Some(a) = prev {
			n += Vec3::cross(a, q);
		}
		prev = Some(q);
	}
	n
}

#[derive(Default)]
pub struct EarClip {
	pts: Vec<Vec2>,
	idx: Vec<u32>,
}
impl EarClip {
	pub fn run(&mut self, p3: impl Iterator<Item = Vec3> + Clone, mut out: impl FnMut([u32; 3])) {
		let n = newell(p3.clone()).normalize_or(Vec3::Z);
		let (u, v) = n.any_orthonormal_pair();
		self.pts.clear();
		self.pts.extend(p3.map(|p| Vec2::new(p.dot(u), p.dot(v))));
		self.idx.clear();
		self.idx.extend(0..self.pts.len() as u32);
		let cross = |a: Vec2, b: Vec2, c: Vec2| (b - a).perp_dot(c - a);
		let mut miss = 0;
		let mut i = 0;
		while self.idx.len() > 3 {
			let l = self.idx.len();
			let (a, b, c) = (self.idx[(i + l - 1) % l], self.idx[i % l], self.idx[(i + 1) % l]);
			let (pa, pb, pc) = (self.pts[a as usize], self.pts[b as usize], self.pts[c as usize]);
			let good = cross(pa, pb, pc) > 0.0
				&& !self.idx.iter().any(|&k| {
					let p = self.pts[k as usize];
					k != a && k != b && k != c && p != pa && p != pb && p != pc && cross(pa, pb, p) >= 0.0 && cross(pb, pc, p) >= 0.0 && cross(pc, pa, p) >= 0.0
				});
			// a face that folds over itself has no ear left: cut anyway instead of hanging
			if good || miss > l {
				out([a, b, c]);
				self.idx.remove(i % l);
				miss = 0;
				i = if i % l == 0 { 0 } else { (i % l) - 1 };
			} else {
				i = (i + 1) % l;
				miss += 1;
			}
		}
		if let [a, b, c] = self.idx[..] {
			out([a, b, c]);
		}
	}
}
