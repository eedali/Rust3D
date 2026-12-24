//! Times for large meshes: `cargo test -p r3d-geom --profile fast bench -- --ignored --nocapture --test-threads=1`
use crate::testing::*;
use crate::{lod, mods, normals, prim, subdiv, uv};
use glam::{Mat4, Vec3};
use r3d_core::{Mesh, Mode};
use serde_json::{Value as Json, json};
use std::time::Instant;

fn time<T>(what: &str, f: impl FnOnce() -> T) -> T {
	let t = Instant::now();
	let r = f();
	println!("{:<58}{:>9.1} ms", what, t.elapsed().as_secs_f64() * 1e3);
	r
}
fn command(m: &Mesh, id: &str, p: Json) {
	let mut s = session(m);
	time(&format!("{id} on {} faces", m.faces()), || s.run(id, p).unwrap_or_else(|e| panic!("{id}: {e:#}")));
	s.doc.meshes.iter().for_each(|m| m.1.check().unwrap());
}
fn modifier(m: &Mesh, kind: &str, p: Json) {
	let mut s = session(m);
	s.mode = Mode::Object;
	s.run("modifier.add", json!({ "object": "Thing", "kind": kind, "params": p })).unwrap();
	let o = s.active().unwrap();
	let r = time(&format!("modifier {kind} on {} faces", m.faces()), || mods::evaluate(&s.doc, o, 9).unwrap());
	r.mesh.unwrap().check().unwrap();
}

#[test]
#[ignore]
fn bench() {
	let suz = subdiv::catmull_clark(&noisy(prim::cube(2.0), 0.4, 5), 4, &Default::default());
	let big = time("subdivide 1536 faces 5 times to 1.5M", || subdiv::catmull_clark(&suz, 5, &Default::default()));
	assert_eq!(big.faces(), 1536 << 10);
	time("subdivide 393k faces once to 1.5M", || subdiv::catmull_clark(&subdiv::catmull_clark(&suz, 4, &Default::default()), 1, &Default::default()));
	time("normals of 1.5M faces", || normals::corner_normals(&big));
	time("triangles of 1.5M faces", || crate::TriMesh::new(&big));
	let mid = subdiv::catmull_clark(&suz, 3, &Default::default());
	let small = subdiv::catmull_clark(&suz, 2, &Default::default());
	let fine = prim::uv_sphere(1.0, 632, 316);
	command(&small, "mesh.bevel", json!({ "offset": 0.0005, "segments": 2 }));
	command(&mid, "mesh.bevel", json!({ "offset": 0.0003, "segments": 1 }));
	command(&mid, "mesh.extrude", json!({ "translate": [0, 0, 0.1] }));
	command(&mid, "mesh.subdivide", json!({}));
	command(&mid, "mesh.triangulate", json!({}));
	command(&mid, "mesh.merge_by_distance", json!({}));
	modifier(&mid, "bevel", json!({ "width": 0.0003 }));
	modifier(&mid, "solidify", json!({ "thickness": 0.01 }));
	modifier(&mid, "mirror", json!({}));
	modifier(&mid, "array", json!({ "count": 10 }));
	modifier(&mid, "decimate", json!({ "ratio": 0.1 }));
	modifier(&mid, "remesh", json!({ "voxel_size": 0.01 }));
	modifier(&mid, "smooth", json!({ "iterations": 20 }));
	modifier(&mid, "laplacian_smooth", json!({ "lambda_factor": 1.0 }));
	modifier(&mid, "displace", json!({ "texture": "clouds", "strength": 0.1 }));
	modifier(&mid, "wireframe", json!({ "thickness": 0.001 }));
	modifier(&mid, "weighted_normal", json!({}));
	let ball = mods::generate::triangulate(&fine, "beauty", "beauty", 4, false);
	let other = { let mut b = ball.clone(); crate::modifier::transform_mesh(&mut b, Mat4::from_translation(Vec3::new(0.6, 0.2, 0.1)) * Mat4::from_rotation_x(0.3)); b };
	println!("boolean of {} and {} triangles", ball.faces(), other.faces());
	for op in [mods::boolean::Op::Difference, mods::boolean::Op::Union, mods::boolean::Op::Intersect] {
		let r = time(&format!("boolean {op:?}"), || mods::boolean::boolean(&ball, std::slice::from_ref(&other), op, &mods::boolean::Options::default()).unwrap());
		assert!(closed(&r));
	}
	time("lod to 10 % of 400k triangles", || lod::reduce(&ball, &lod::Reduce { triangles: ball.faces() / 10, ..Default::default() }));
	time("optimise 400k triangles", || lod::optimize(&ball));
	let half = mods::generate::triangulate(&prim::uv_sphere(1.0, 448, 225), "beauty", "beauty", 4, false);
	let other = { let mut b = half.clone(); crate::modifier::transform_mesh(&mut b, Mat4::from_translation(Vec3::new(0.6, 0.2, 0.1)) * Mat4::from_rotation_x(0.3)); b };
	println!("boolean of {} and {} triangles", half.faces(), other.faces());
	time("boolean Difference", || mods::boolean::boolean(&half, std::slice::from_ref(&other), mods::boolean::Op::Difference, &mods::boolean::Options::default()).unwrap());
	time("hull of 200k points", || crate::hull::hull(&ball.positions));
	// 98k quads
	for (m, name) in [(&mid, "closed organic shape"), (&prim::grid(2.0, 316, 316), "sheet")] {
		for method in ["conformal", "angle_based", "minimum_stretch"] {
			println!("{name}");
			command(m, "uv.unwrap", json!({ "method": method, "pack": false }));
		}
	}
	command(&mid, "uv.unwrap", json!({}));
	command(&mid, "uv.smart_project", json!({}));
	command(&mid, "uv.lightmap_pack", json!({}));
	command(&mid, "uv.stats", json!({}));
	let _ = uv::Unwrap::default();
}

#[test]
#[ignore]
fn bench_parts() {
	let mid = subdiv::catmull_clark(&noisy(prim::cube(2.0), 0.4, 5), 7, &Default::default());
	for (m, name) in [(&mid, "organic shape"), (&subdiv::catmull_clark(&prim::torus(1.0, 0.25, 48, 16), 3, &Default::default()), "ring")] {
		let l = time(&format!("16 hulls for a {name} of {} faces", m.faces()), || crate::parts::split(&m.positions, &crate::voxel::vert_tris(m).0, &Default::default()).unwrap());
		println!("{} hulls", l.len());
	}
}
