//! How long well known scenes take: `cargo test --profile fast -p r3d-sim --test speed -- --ignored --nocapture --test-threads 1`.
mod common;
use common::*;
use r3d_core::Session;
use r3d_eval::{Evaluator, World};
use serde_json::json;
use std::time::Instant;

fn play(s: &mut Session, what: &str, watch: &str, frames: i32) {
	s.doc.active_scene_mut().frame_end = frames;
	fresh(s);
	let o = id(s, watch);
	let e = Evaluator::new();
	let one = |f: i32| {
		let d = e.at(&s.doc, f as f64);
		let w = World::new(&d);
		let g = e.geometry(&d, &w, o, &options(f as f64));
		(w.matrix(o), g)
	};
	one(1);
	let t = Instant::now();
	for f in 2..frames {
		one(f);
	}
	let last = one(frames);
	let t = t.elapsed().as_secs_f64();
	let g = last.1;
	let count = g.as_ref().map(|g| (g.mesh.as_ref().map_or(0, |m| m.verts()), g.points.as_ref().map_or(0, |m| m.verts()), g.volume.as_ref().map_or(0, |v| v.grids.values().map(|g| g.data.len()).sum::<usize>())));
	println!("{what}: {t:.2} s, {:.1} ms per frame; mesh, points, cells at the end {count:?}; {}", t / (frames - 1) as f64 * 1000.0, run(s, "sim.status", json!({})));
}

#[test]
#[ignore = "a measurement"]
fn boxes() {
	let mut s = session();
	run(&mut s, "object.add_mesh", json!({ "kind": "plane", "name": "Floor", "size": 100.0 }));
	run(&mut s, "physics.add", json!({ "objects": ["Floor"], "kind": "rigid_body", "params": { "type": "passive" } }));
	run(&mut s, "object.add_mesh", json!({ "kind": "cube", "name": "Box", "size": 0.5 }));
	run(&mut s, "physics.add", json!({ "objects": ["Box"], "kind": "rigid_body", "params": { "shape": "box" } }));
	let first = s.doc.objects.get(id(&s, "Box")).unwrap().clone();
	for i in 0..1000 {
		let (x, y, z) = ((i % 10) as f32, (i / 10 % 10) as f32, (i / 100) as f32);
		let at = glam::Vec3::new((x - 5.0) * 0.55 + z * 0.02, (y - 5.0) * 0.55 + z * 0.013, 0.3 + z * 0.55);
		if i == 0 {
			let o = id(&s, "Box");
			s.doc.objects.get_mut(o).unwrap().location = at;
		} else {
			s.doc.spawn(r3d_core::Object { location: at, name: format!("Box {i}"), ..first.clone() }, None);
		}
	}
	play(&mut s, "1000 boxes", "Box", 250);
	let e = Evaluator::new();
	let w = World::new(&e.at(&s.doc, 250.0));
	let z: Vec<f32> = s.doc.scene_objects(s.doc.scene).into_iter().map(|o| w.matrix(o).w_axis.z).collect();
	println!("highest {:.3}", z.iter().fold(0.0f32, |a, b| a.max(*b)));
}
#[test]
#[ignore = "a measurement"]
fn cloth() {
	let mut s = session();
	body(&mut s, json!({ "kind": "uv_sphere", "name": "Ball", "radius": 0.5 }), "collision", json!({}));
	body(&mut s, json!({ "kind": "grid", "name": "Sheet", "size": 2.0, "segments": 100, "rings": 100, "location": [0, 0, 0.7] }), "cloth", json!({}));
	play(&mut s, "cloth 100 x 100", "Sheet", 100);
}
fn tank(s: &mut Session, p: serde_json::Value) {
	body(s, json!({ "kind": "cube", "name": "Tank", "size": 2.0, "location": [0, 0, 1] }), "fluid", p);
}
#[test]
#[ignore = "a measurement"]
fn smoke() {
	let mut s = session();
	tank(&mut s, json!({ "resolution": 128 }));
	body(&mut s, json!({ "kind": "uv_sphere", "name": "Feed", "radius": 0.2, "location": [0, 0, 0.4] }), "flow", json!({}));
	play(&mut s, "smoke 128", "Tank", 60);
}
#[test]
#[ignore = "a measurement"]
fn liquid() {
	let mut s = session();
	tank(&mut s, json!({ "type": "liquid", "resolution": 96 }));
	body(&mut s, json!({ "kind": "cube", "name": "Water", "dimensions": [0.7, 1.9, 1.3], "location": [-0.6, 0, 0.7] }), "flow", json!({ "type": "liquid", "when": "start" }));
	play(&mut s, "liquid 96", "Tank", 60);
}
#[test]
#[ignore = "a measurement"]
fn particles() {
	let mut s = session();
	body(&mut s, json!({ "kind": "plane", "name": "Floor", "size": 20.0 }), "collision", json!({}));
	body(&mut s, json!({ "kind": "plane", "name": "Sky", "size": 2.0, "location": [0, 0, 3] }), "particles", json!({ "count": 1_000_000, "emit_start": 1, "emit_end": 100, "life": 0, "normal_speed": 1.0, "speed_random": 0.5 }));
	play(&mut s, "a million particles", "Sky", 100);
}
