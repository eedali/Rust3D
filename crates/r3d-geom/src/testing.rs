//! Meshes of every kind and the numbers they are checked by.
use glam::Vec3;

/// Small repeatable random numbers.
pub struct Rng(pub u64);
impl Rng {
	pub fn bits(&mut self) -> u64 {
		self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
		let mut x = self.0;
		x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
		x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
		x ^ (x >> 31)
	}
	/// 0..1
	pub fn f(&mut self) -> f32 {
		(self.bits() >> 40) as f32 / (1u64 << 24) as f32
	}
	pub fn below(&mut self, n: usize) -> usize {
		(self.bits() % n.max(1) as u64) as usize
	}
	pub fn v3(&mut self) -> Vec3 {
		Vec3::new(self.f(), self.f(), self.f()) * 2.0 - 1.0
	}
}

#[cfg(test)]
pub use checks::*;
#[cfg(test)]
mod checks {
	use super::*;
	use crate::prim;
	use glam::Vec2;
	use r3d_core::{AttrData, Domain, Mesh, Mode, Object, Registry, Session, ShapeKey, attr};
	use serde_json::Value as Json;
	use std::sync::Arc;

	/// A session in edit mode with this mesh, everything selected.
	pub fn session(m: &Mesh) -> Session {
		static REG: std::sync::LazyLock<Arc<Registry>> = std::sync::LazyLock::new(|| {
			let mut r = Registry::default();
			r3d_core::commands::register(&mut r);
			crate::register(&mut r);
			Arc::new(r)
		});
		let mut s = Session::new(REG.clone());
		let id = s.doc.add(m.clone());
		r3d_core::commands::add_object(&mut s, Object::new("Thing", Some(id.into()))).unwrap();
		s.mode = Mode::Edit;
		s.run("mesh.select_all", Json::Null).unwrap();
		s
	}
	/// Run a command, then look whether the mesh is still a mesh.
	pub fn run(s: &mut Session, id: &str, p: Json) -> Json {
		let r = s.run(id, p.clone()).unwrap_or_else(|e| panic!("{id} {p}: {e:#}"));
		check(s, id, &p);
		r
	}
	fn check(s: &Session, id: &str, p: &Json) {
		for (_, m) in s.doc.meshes.iter() {
			m.check().unwrap_or_else(|e| panic!("{id} {p}: {e}"));
			let mut seen = std::collections::HashSet::new();
			assert!(m.edges.iter().all(|e| e[0] != e[1] && seen.insert([e[0].min(e[1]), e[0].max(e[1])])), "{id} {p}: double edges");
			for f in 0..m.faces() {
				let (r, v) = (m.face_range(f), m.face_verts(f));
				for (i, c) in r.enumerate() {
					assert!(!v[..i].contains(&v[i]), "{id} {p}: face {f} meets a vertex twice");
					let e = m.edges[m.corner_edges[c] as usize];
					let (a, b) = (v[i], v[(i + 1) % v.len()]);
					assert!(e == [a, b] || e == [b, a], "{id} {p}: corner {c} names the wrong edge");
				}
			}
		}
	}
	/// Like `run`, but an error is fine as long as it is a sentence and leaves the mesh alone.
	pub fn try_run(s: &mut Session, id: &str, p: Json) -> bool {
		let r = s.run(id, p.clone());
		check(s, id, &p);
		match r {
			Ok(_) => true,
			Err(e) => {
				let t = format!("{e:#}");
				assert!(!t.contains("internal error") && !t.contains("parameters of"), "{id} {p}: {t}");
				false
			}
		}
	}
	pub fn mesh(s: &Session) -> Mesh {
		s.doc.meshes.get(s.active_mesh().unwrap().1).unwrap().clone()
	}
	/// Volume by the divergence theorem: right only when the shape is closed and all faces look outwards.
	pub fn volume(m: &Mesh) -> f64 {
		let mut v = 0.0;
		m.triangulate(|_, t| {
			let [a, b, c] = t.map(|c| m.positions[m.corner_verts[c as usize] as usize].as_dvec3());
			v += a.dot(b.cross(c)) / 6.0;
		});
		v
	}
	pub fn area(m: &Mesh) -> f64 {
		let mut v = 0.0;
		m.triangulate(|_, t| {
			let [a, b, c] = t.map(|c| m.positions[m.corner_verts[c as usize] as usize].as_dvec3());
			v += (b - a).cross(c - a).length() * 0.5;
		});
		v
	}
	pub fn euler(m: &Mesh) -> i64 {
		m.verts() as i64 - m.edges.len() as i64 + m.faces() as i64
	}
	/// Every edge has two faces that run along it in opposite directions.
	pub fn closed(m: &Mesh) -> bool {
		let mut n = vec![[0u32; 2]; m.edges.len()];
		for f in 0..m.faces() {
			for c in m.face_range(f) {
				let e = m.corner_edges[c] as usize;
				n[e][(m.edges[e][0] != m.corner_verts[c]) as usize] += 1;
			}
		}
		n.iter().all(|x| *x == [1, 1])
	}
	pub fn decorate(mut m: Mesh, seed: u64) -> Mesh {
		let mut r = Rng(seed);
		let (v, e, f, c) = (m.verts(), m.edges.len(), m.faces(), m.corners());
		if m.uvs().is_none() {
			let uv = m.corner_verts.iter().map(|&v| m.positions[v as usize].truncate() * 0.5 + 0.5).collect::<Vec<Vec2>>();
			m.set_attr(attr::UV, Domain::Corner, AttrData::Vec2(uv.into()));
		}
		m.set_attr("group:G", Domain::Vertex, AttrData::F32((0..v).map(|_| r.f()).collect()));
		m.set_attr(attr::CREASE, Domain::Edge, AttrData::F32((0..e).map(|_| if r.f() > 0.8 { r.f() } else { 0.0 }).collect()));
		m.set_attr(attr::SEAM, Domain::Edge, AttrData::Bool((0..e).map(|_| (r.f() > 0.8) as u8).collect()));
		m.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32((0..f).map(|_| r.below(3) as i32).collect()));
		m.set_attr(attr::COLOR, Domain::Corner, AttrData::Vec4((0..c).map(|_| r.v3().extend(1.0)).collect()));
		m.shape_keys = vec![ShapeKey { name: "Basis".into(), positions: m.positions.clone(), ..Default::default() }, ShapeKey { name: "Up".into(), positions: m.positions.iter().map(|p| *p + Vec3::Z).collect(), ..Default::default() }];
		m
	}
	pub fn noisy(mut m: Mesh, amount: f32, seed: u64) -> Mesh {
		let mut r = Rng(seed);
		m.positions.make_mut().iter_mut().for_each(|p| *p += r.v3() * amount);
		m
	}
	/// Quads, triangles, polygons with many corners, open sheets, loose pieces and edges with three faces.
	pub fn zoo() -> Vec<Mesh> {
		let mut fan = Mesh::from_faces("Fan", vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z, -Vec3::X, Vec3::new(3.0, 0.0, 0.0), Vec3::new(4.0, 0.0, 0.0)], &[[0u32, 3, 1], [0, 3, 2], [3, 0, 4]]);
		fan.rebuild_edges(&[[5, 6]]);
		fan.name = "Three faces on an edge".into();
		let mut skull = crate::subdiv::catmull_clark(&noisy(prim::cube(2.0), 0.4, 5), 2, &Default::default());
		skull = noisy(skull, 0.03, 6);
		skull.name = "Skull".into();
		let mut l = vec![prim::cube(2.0), prim::grid(2.0, 6, 5), prim::torus(1.0, 0.3, 16, 8), prim::cone(1.0, 1.0, 2.0, 12, true), prim::cone(1.0, 0.0, 2.0, 7, true), prim::uv_sphere(1.0, 12, 8), prim::ico_sphere(1.0, 2), prim::circle(1.0, 9, true), prim::circle(1.0, 9, false), skull, fan];
		for (i, m) in l.iter_mut().enumerate() {
			*m = decorate(std::mem::take(m), i as u64 + 1);
		}
		l
	}
}
