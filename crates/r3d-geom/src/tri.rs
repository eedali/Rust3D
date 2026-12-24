//! Triangles for rendering, made from a polygon mesh. Arrays are shared between the moments of a deforming mesh.
use crate::normals::{self, Joins};
use crate::skin::{Later, Skin};
use glam::{Vec2, Vec3, Vec4};
use r3d_core::{Buf, Domain, Mesh, attr};
use rayon::prelude::*;
use std::borrow::Cow;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

pub(crate) static NEXT: AtomicU64 = AtomicU64::new(1);

/// Unit normals, packed.
#[derive(Clone, Debug, PartialEq)]
pub enum Normals {
	/// one per triangle corner
	Corner(Vec<[u32; 3]>),
	/// one per vertex: the whole surface is smooth
	Vertex(Buf<u32>),
}

#[derive(Clone, Debug)]
pub struct TriMesh {
	/// different for every mesh ever made: what caches on the graphics card go by
	pub key: u64,
	/// the mesh this one was made from by moving vertices, or itself: most of their data is likely to be the same
	pub kin: u64,
	/// meshes with the same topology key differ in positions only
	pub topology: u64,
	/// known at once, or worked out when the first one asks: a graphics card moves a skinned mesh by itself
	pub positions: Later<Buf<Vec3>>,
	pub indices: Buf<[u32; 3]>,
	/// None = flat
	pub normals: Later<Option<Normals>>,
	/// how the vertices follow bones; `src` has them where they are at rest then
	pub skin: Option<Skin>,
	pub uvs: Option<Buf<[Vec2; 3]>>,
	/// material slot per triangle; empty = all slot 0
	pub slots: Buf<u32>,
	/// polygon every triangle came from
	pub faces: Buf<u32>,
	/// corners of the polygon mesh
	pub corners: Buf<[u32; 3]>,
	/// (a little too large for a skinned mesh)
	pub bounds: (Vec3, Vec3),
	/// the mesh itself, for attributes
	pub src: Mesh,
	/// made when the mesh moves for the first time
	pub(crate) joins: Arc<OnceLock<Option<Joins>>>,
	pub(crate) shade: Shading,
	/// the points whose bodies these are, and the vertices of one body; see `TriMesh::cloud`
	pub of: Option<(Arc<Mesh>, u32)>,
}
/// How the light runs over the surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shading {
	Flat,
	/// normals per triangle corner
	Corner,
	/// normals per vertex
	Vertex,
}
fn shading(n: &Option<Normals>) -> Shading {
	match n {
		None => Shading::Flat,
		Some(Normals::Corner(_)) => Shading::Corner,
		Some(Normals::Vertex(_)) => Shading::Vertex,
	}
}
pub(crate) const MANY: usize = 16384;

fn uvs(m: &Mesh, corners: &[[u32; 3]]) -> Option<Buf<[Vec2; 3]>> {
	m.uvs().filter(|u| u.len() == m.corners()).map(|u| corners.par_iter().with_min_len(MANY).map(|t| t.map(|c| u[c as usize])).collect::<Vec<_>>().into())
}
fn slots(m: &Mesh, faces: &[u32]) -> Buf<u32> {
	match m.ints(attr::MATERIAL) {
		Some(s) if s.iter().any(|x| *x != 0) => faces.par_iter().with_min_len(MANY).map(|&f| s[f as usize].max(0) as u32).collect::<Vec<_>>().into(),
		_ => Default::default(),
	}
}
fn bounds(p: &[Vec3]) -> (Vec3, Vec3) {
	if p.is_empty() {
		return Default::default();
	}
	p.par_chunks(MANY).map(|c| c.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(*p), b.max(*p)))).reduce(|| (Vec3::MAX, Vec3::MIN), |x, y| (x.0.min(y.0), x.1.max(y.1)))
}
/// Packed normals per triangle corner, from normals every corner points into.
fn pack(corners: &[[u32; 3]], n: &[Vec3], of: impl Fn(u32) -> u32 + Sync) -> Vec<[u32; 3]> {
	let n: Vec<u32> = n.par_iter().with_min_len(MANY).map(|n| normals::oct(*n)).collect();
	corners.par_iter().with_min_len(MANY).map(|t| t.map(|c| n[of(c) as usize])).collect()
}
fn packed(m: &Mesh, corners: &[[u32; 3]], j: &OnceLock<Option<Joins>>, once: bool) -> Option<Normals> {
	if let Some(n) = normals::own(m) {
		return Some(Normals::Corner(pack(corners, n, |c| c)));
	}
	if let Some(n) = LENT.lock().iter().find(|l| l.0.same(&m.positions) && l.1.same(&m.corner_verts)) {
		return Some(Normals::Vertex(n.2.clone()));
	}
	if once && m.faces() > 0 && normals::all_smooth(m) {
		// which corners meet is worth writing down only when the mesh moves again
		let n = normals::summed(m);
		return Some(Normals::Vertex(n.par_iter().with_min_len(MANY).map(|n| normals::oct(n.normalize_or(Vec3::Z))).collect::<Vec<_>>().into()));
	}
	// not made inside the lock: a thread that waits for others there could be given a task that wants the same
	if j.get().is_none() {
		let _ = j.set(Joins::new(m));
	}
	let j = j.get().unwrap().as_ref()?;
	let n = j.normals(m);
	Some(if j.whole { Normals::Vertex(n.par_iter().with_min_len(MANY).map(|n| normals::oct(*n)).collect::<Vec<_>>().into()) } else { Normals::Corner(pack(corners, &n, |c| j.of[c as usize])) })
}
static LENT: parking_lot::Mutex<Vec<(Buf<Vec3>, Buf<u32>, Buf<u32>)>> = parking_lot::Mutex::new(Vec::new());
/// Whoever moves the vertices of a smooth mesh and keeps its normals up to date hands them over here: positions, corners,
/// and packed normals per vertex. They are not worked out again then.
pub fn lend(positions: Buf<Vec3>, corner_verts: Buf<u32>, normals: Buf<u32>) {
	let mut l = LENT.lock();
	l.insert(0, (positions, corner_verts, normals));
	l.truncate(1);
}

/// Triangles as corner indices, with the face of each.
fn tris(m: &Mesh) -> (Vec<[u32; 3]>, Vec<u32>) {
	if m.corners() == m.faces() * 3 && m.face_offsets.par_iter().with_min_len(MANY).enumerate().all(|(i, o)| *o as usize == i * 3) {
		// triangles already
		let n = m.faces() as u32;
		return ((0..n).into_par_iter().map(|i| [i * 3, i * 3 + 1, i * 3 + 2]).collect(), (0..n).into_par_iter().collect());
	}
	m.tris()
}

impl TriMesh {
	pub fn new(m: &Mesh) -> TriMesh {
		Self::bent(m, m)
	}
	/// `m` is `rest` with its vertices elsewhere. Polygons are cut into triangles as they are at rest: a bent one could be
	/// cut another way, and a frame would depend on the frames before it.
	pub fn bent(m: &Mesh, rest: &Mesh) -> TriMesh {
		let (corners, faces) = tris(rest);
		let indices = corners.par_iter().with_min_len(MANY).map(|t| t.map(|c| m.corner_verts[c as usize])).collect::<Vec<_>>().into();
		let joins = Arc::new(OnceLock::new());
		let normals = packed(m, &corners, &joins, true);
		let key = NEXT.fetch_add(1, Ordering::Relaxed);
		TriMesh { key, kin: key, topology: key, positions: m.positions.clone().into(), indices, shade: shading(&normals), normals: normals.into(), skin: None, uvs: uvs(m, &corners), slots: slots(m, &faces), faces: faces.into(), corners: corners.into(), bounds: bounds(&m.positions), src: m.clone(), joins, of: None }
	}
	/// This mesh in a pose. It must stand as `skin` has it at rest.
	pub fn posed(&self, skin: Skin) -> TriMesh {
		let positions = { let s = skin.clone(); Later::new(move || Buf::from(s.positions())) };
		let normals = {
			let (src, corners, joins, p) = (self.src.clone(), self.corners.clone(), self.joins.clone(), positions.clone());
			let flat = self.shade == Shading::Flat;
			Later::new(move || if flat { None } else { packed(&Mesh { positions: (*p).clone(), ..src.clone() }, &corners, &joins, false) })
		};
		TriMesh { key: NEXT.fetch_add(1, Ordering::Relaxed), positions, normals, bounds: skin.bounds(), skin: Some(skin), ..self.clone() }
	}
	pub fn verts(&self) -> usize {
		self.src.verts()
	}
	/// The box round the mesh as it is; `bounds` may be larger.
	pub fn tight(&self) -> (Vec3, Vec3) {
		if self.skin.is_some() { bounds(&self.positions) } else { self.bounds }
	}
	pub fn shading(&self) -> Shading {
		self.shade
	}
	/// Which corners share a normal, for whoever works the normals out elsewhere. None: flat.
	pub fn joins(&self) -> Option<&Joins> {
		if self.joins.get().is_none() {
			let _ = self.joins.set(Joins::new(&self.src));
		}
		self.joins.get().unwrap().as_ref()
	}
	/// The same triangles with vertices elsewhere (a later moment of a deforming mesh); None = make a new one.
	pub fn moved(&self, m: &Mesh) -> Option<TriMesh> {
		if m.verts() != self.verts() || !m.corner_verts.same(&self.src.corner_verts) {
			return None;
		}
		let sharp = |m: &Mesh| [m.bools(attr::SHARP_FACE).cloned(), m.bools(attr::SHARP_EDGE).cloned()];
		let joins = if sharp(m) == sharp(&self.src) { self.joins.clone() } else { Default::default() };
		let normals = packed(m, &self.corners, &joins, false);
		if shading(&normals) != self.shade {
			return None;
		}
		let uvs = if m.uvs() == self.src.uvs() { self.uvs.clone() } else { uvs(m, &self.corners) };
		let slots = if m.ints(attr::MATERIAL) == self.src.ints(attr::MATERIAL) { self.slots.clone() } else { slots(m, &self.faces) };
		if uvs.is_some() != self.uvs.is_some() || slots.is_empty() != self.slots.is_empty() {
			return None;
		}
		Some(TriMesh {
			key: NEXT.fetch_add(1, Ordering::Relaxed),
			kin: self.kin,
			topology: self.topology,
			positions: m.positions.clone().into(),
			indices: self.indices.clone(),
			normals: normals.into(),
			shade: self.shade,
			skin: None,
			uvs,
			slots,
			faces: self.faces.clone(),
			corners: self.corners.clone(),
			bounds: bounds(&m.positions),
			src: m.clone(),
			joins,
			of: None,
		})
	}
	/// The same for a mesh somebody works on: it may end up quite different, so ray tracing starts anew.
	pub fn edited(&self, m: &Mesh) -> Option<TriMesh> {
		let t = self.moved(m)?;
		Some(TriMesh { topology: t.key, ..t })
	}
	/// Packed normal per triangle corner; None = flat.
	pub fn corner_normals(&self) -> Option<Cow<'_, [[u32; 3]]>> {
		Some(match self.normals.as_ref()? {
			Normals::Corner(n) => Cow::Borrowed(n),
			Normals::Vertex(n) => Cow::Owned(self.indices.par_iter().with_min_len(MANY).map(|t| t.map(|v| n[v as usize])).collect()),
		})
	}
	pub fn slot(&self, t: usize) -> u32 {
		self.slots.get(t).copied().unwrap_or(0)
	}
	/// Any attribute of the mesh as a colour per triangle corner.
	pub fn attribute(&self, name: &str) -> Option<Vec<[Vec4; 3]>> {
		self.attribute_as(name, |v| v)
	}
	/// The same, brought into another form on the way.
	pub fn attribute_as<T: Copy + Send + Sync>(&self, name: &str, f: impl Fn(Vec4) -> T + Sync) -> Option<Vec<[T; 3]>> {
		let (a, per) = self.attr(name)?;
		let last = a.data.len().max(1) - 1;
		let get = |i: u32| f(a.data.get4((i as usize / per).min(last)));
		let three = |l: &[[u32; 3]], of: &(dyn Fn(u32) -> u32 + Sync)| l.par_iter().with_min_len(MANY).map(|t| t.map(|c| get(of(c)))).collect();
		Some(match a.domain {
			Domain::Vertex => {
				// a point has several corners
				let l: Vec<T> = (0..self.verts() as u32).into_par_iter().with_min_len(MANY).map(get).collect();
				self.indices.par_iter().with_min_len(MANY).map(|t| t.map(|v| l[v as usize])).collect()
			}
			Domain::Corner => three(&self.corners, &|c| c),
			Domain::Face => self.faces.par_iter().with_min_len(MANY).map(|&f| [get(f); 3]).collect(),
			Domain::Edge => three(&self.corners, &|c| self.src.corner_edges[c as usize]),
		})
	}
	pub fn area(&self, t: usize) -> f32 {
		let [a, b, c] = self.indices[t].map(|v| self.positions[v as usize]);
		(b - a).cross(c - a).length() * 0.5
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use r3d_core::AttrData;
	use std::collections::BTreeMap;

	/// polygons may be cut into triangles another way, their corners stay
	fn by_corner(t: &TriMesh) -> BTreeMap<u32, u32> {
		t.corners.iter().zip(t.corner_normals().unwrap().iter()).flat_map(|(c, n)| (0..3).map(|i| (c[i], n[i]))).collect()
	}

	#[test]
	fn moved_is_the_same_as_new() {
		let mut m = crate::prim::torus(1.0, 0.3, 24, 12);
		crate::prim::shade(&mut m, true);
		let half = |n: usize| AttrData::Bool((0..n).map(|i| (i % 3 == 0) as u8).collect());
		for split in [false, true] {
			if split {
				let (e, f) = (m.edges.len(), m.faces());
				m.set_attr(attr::SHARP_EDGE, Domain::Edge, half(e));
				m.set_attr(attr::SHARP_FACE, Domain::Face, half(f));
			}
			let a = TriMesh::new(&m);
			let mut x = m.clone();
			x.positions.make_mut().iter_mut().for_each(|p| p.x += p.z * 0.4 * p.z);
			let (b, c) = (a.moved(&x).unwrap(), TriMesh::new(&x));
			assert!(b.normals.is_some());
			assert_eq!(by_corner(&b), by_corner(&c));
			assert_ne!(*b.normals, *a.normals);
			assert_eq!((b.bounds, b.topology), (c.bounds, a.topology));
			assert!(b.indices.same(&a.indices) && b.corners.same(&a.corners) && b.positions.same(&x.positions));
			// edges sharpened on the way count too; the first ones need a mesh with normals per corner
			x.set_attr(attr::SHARP_EDGE, Domain::Edge, AttrData::Bool(vec![1; x.edges.len()].into()));
			match a.moved(&x) {
				Some(d) => assert_eq!(by_corner(&d), by_corner(&TriMesh::new(&x))),
				None => assert!(!split && matches!(*a.normals, Some(Normals::Vertex(_)))),
			}
		}
	}
	#[test]
	#[ignore]
	fn speed() {
		let mut m = crate::prim::grid(2.0, 450, 450);
		crate::prim::shade(&mut m, true);
		let a = TriMesh::new(&m);
		let ms = |n: &str, f: &dyn Fn()| {
			f();
			let one = |_| { let t = std::time::Instant::now(); f(); t.elapsed().as_secs_f64() * 1e3 };
			println!("{n}: {:.2} ms", (0..60).map(one).fold(f64::MAX, f64::min));
		};
		ms("new", &|| drop(TriMesh::new(&m)));
		ms("moved", &|| drop(a.moved(&m)));
		ms("face normals", &|| drop(normals::face_normals(&m)));
		let j = Joins::new(&m).unwrap();
		ms("joined normals", &|| drop(j.normals(&m)));
		let n = j.normals(&m);
		ms("packing", &|| drop(pack(&a.corners, &n, |c| j.of[c as usize])));
		ms("bounds", &|| { bounds(&m.positions); });
	}
}
