//! Ocean and dynamic paint.
mod common;
use common::*;
use glam::Vec3;
use r3d_core::{AttrData, Mesh, Session};
use r3d_eval::{Evaluator, World};
use serde_json::json;

fn mesh(s: &Session, n: &str, f: f64) -> Mesh {
	let e = Evaluator::new();
	let d = e.at(&s.doc, f);
	let w = World::new(&d);
	let sc = e.evaluate(d.clone(), &options(f));
	assert!(sc.errors.is_empty(), "{:?}", sc.errors);
	e.geometry(&d, &w, id(s, n), &options(f)).unwrap().mesh.clone().unwrap()
}
fn number(m: &Mesh, n: &str) -> Vec<f32> {
	match &m.attrs[n].data {
		AttrData::F32(v) => v.to_vec(),
		_ => panic!("numbers"),
	}
}

#[test]
fn an_ocean_moves_and_fits_together() {
	let mut s = session();
	body(&mut s, json!({ "kind": "plane", "name": "Sea", "size": 2.0 }), "ocean", json!({ "detail": 6, "repeat_x": 2, "wind": 12 }));
	let (a, b) = (mesh(&s, "Sea", 1.0), mesh(&s, "Sea", 10.0));
	assert_eq!(a.verts(), 129 * 65);
	assert!(a.positions.iter().zip(b.positions.iter()).any(|(a, b)| a.distance(*b) > 0.2), "it moves with time alone");
	// the second piece is the first one moved
	for y in 0..65 {
		assert!((a.positions[y * 129] + Vec3::X * 50.0).distance(a.positions[y * 129 + 64]) < 1e-3);
	}
	let foam = number(&a, "foam");
	assert!(foam.iter().all(|f| (0.0..=1.0).contains(f)));
	// a mesh of its own is moved the same way
	run(&mut s, "prop.set", json!({ "path": "objects/Sea/modifiers/Ocean/params/mode", "value": "displace" }));
	assert_eq!(mesh(&s, "Sea", 1.0).verts(), 4);
}

#[test]
fn a_brush_paints_dents_and_makes_waves() {
	let mut s = session();
	body(&mut s, json!({ "kind": "grid", "name": "Ground", "size": 2.0, "segments": 60, "rings": 60 }), "dynamic_paint", json!({ "dry": 0.4 }));
	body(&mut s, json!({ "kind": "uv_sphere", "name": "Ball", "radius": 0.2, "location": [-0.7, 0, 0.1] }), "brush", json!({ "color": [0, 1, 0] }));
	for (f, x) in [(1, -0.7), (21, 0.7)] {
		run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Ball/location/0"], "frame": f, "value": x, "interp": "linear" }));
	}
	let m = mesh(&s, "Ground", 21.0);
	let AttrData::Vec4(c) = &m.attrs["paint"].data else { panic!("a colour") };
	for (p, c) in m.positions.iter().zip(c.iter()) {
		// the ball leaves a stripe as wide as where it cuts the ground
		let on = p.y.abs() < 0.16 && p.x.abs() < 0.7;
		let off = p.y.abs() > 0.2;
		assert!(!on || (c.w > 0.99 && c.y > 0.99), "{p}: {c}");
		assert!(!off || c.w == 0.0, "{p}: {c}");
	}
	// what was painted first is dry by now
	let wet = number(&m, "wet");
	let at = |x: f32| m.positions.iter().position(|p| (p.x - x).abs() < 0.02 && p.y.abs() < 0.02).unwrap();
	assert!(wet[at(-0.7)] < 0.01 && wet[at(0.6)] > 0.8, "{} {}", wet[at(-0.7)], wet[at(0.6)]);
	// dents are as deep as the ball stands in the ground
	run(&mut s, "prop.set", json!({ "path": "objects/Ground/modifiers/Dynamic Paint/params/surface", "value": "dents" }));
	let m = mesh(&s, "Ground", 21.0);
	assert!((m.positions[at(0.0)].z + 0.1).abs() < 0.01, "{}", m.positions[at(0.0)].z);
	assert!(m.positions.iter().any(|p| p.z > 0.005), "a rim");
	// waves run out from where it was
	run(&mut s, "prop.set", json!({ "path": "objects/Ground/modifiers/Dynamic Paint/params/surface", "value": "waves" }));
	let m = mesh(&s, "Ground", 30.0);
	let far: Vec<f32> = m.positions.iter().filter(|p| p.y.abs() > 0.5 && p.y.abs() < 0.9).map(|p| p.z.abs()).collect();
	assert!(far.iter().fold(0.0f32, |a, b| a.max(*b)) > 0.002, "waves arrive at the side");
	assert!(m.positions.iter().all(|p| p.z.abs() < 0.3));
}
