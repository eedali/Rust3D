//! What the tests of this crate share.
use r3d_core::*;
use r3d_geom::prim;
pub use r3d_geom::testing::Rng;
use serde_json::Value as Json;
use std::sync::{Arc, LazyLock, Once};

pub fn session(m: Mesh) -> Session {
	static ONCE: Once = Once::new();
	static REG: LazyLock<Arc<Registry>> = LazyLock::new(|| {
		let mut r = Registry::default();
		commands::register(&mut r);
		r3d_geom::register(&mut r);
		r3d_nodes::register(&mut r);
		crate::register(&mut r);
		r3d_render::register(&mut r);
		Arc::new(r)
	});
	ONCE.call_once(|| {
		r3d_nodes::init();
		r3d_geom::init();
		crate::init();
	});
	let mut s = Session::new(REG.clone());
	let id = s.doc.add(m);
	commands::add_object(&mut s, Object::new("Clay", Some(id.into()))).unwrap();
	s
}
pub fn mesh(s: &Session) -> &Mesh {
	s.doc.meshes.get(s.active_mesh().unwrap().1).unwrap()
}
pub fn run(s: &mut Session, id: &str, p: Json) -> Json {
	let r = s.run(id, p.clone()).unwrap_or_else(|e| panic!("{id} {p}: {e:#}"));
	mesh(s).check().unwrap_or_else(|e| panic!("{id} {p}: {e}"));
	r
}
pub fn volume(m: &Mesh) -> f32 {
	m.tris().0.iter().map(|t| { let [a, b, c] = t.map(|c| m.positions[m.corner_verts[c as usize] as usize].as_dvec3()); a.dot(b.cross(c)) / 6.0 }).sum::<f64>() as f32
}
/// Vertices that are used, less edges, and faces.
pub fn euler(m: &Mesh) -> i64 {
	let mut used = vec![0i64; m.verts()];
	m.corner_verts.iter().for_each(|v| used[*v as usize] = 1);
	used.iter().sum::<i64>() - m.edges.len() as i64 + m.faces() as i64
}
/// Every edge between two faces that run along it in opposite directions.
pub fn closed(m: &Mesh) -> bool {
	let mut n = vec![[0; 2]; m.edges.len()];
	for f in 0..m.faces() {
		for c in m.face_range(f) {
			let e = m.corner_edges[c] as usize;
			n[e][(m.edges[e][0] == m.corner_verts[c]) as usize] += 1;
		}
	}
	n.iter().all(|x| *x == [1, 1])
}
/// 2 x 2 units, 80 x 80 squares, flat at z = 0.
pub fn sheet() -> Mesh {
	prim::grid(2.0, 80, 80)
}
/// A ball of even squares, without poles.
pub fn ball(levels: u32) -> Mesh {
	let mut m = r3d_geom::subdiv::catmull_clark(&prim::cube(2.0), levels, &Default::default());
	m.positions.make_mut().iter_mut().for_each(|p| *p = p.normalize());
	m
}
