//! Rigid bodies against the formulas, and the promises of the frame store.
mod common;
use common::*;
use glam::{Mat4, Vec3};
use r3d_eval::Evaluator;
use r3d_sim::engine::Engine;
use serde_json::json;
use std::sync::Mutex;

/// Tests that change the number of threads or forget states must not meet.
static ALONE: Mutex<()> = Mutex::new(());

fn floor(s: &mut r3d_core::Session) {
	body(s, json!({ "kind": "cube", "name": "Floor", "dimensions": [20, 20, 1], "location": [0, 0, -0.5] }), "rigid_body", json!({ "type": "passive", "shape": "box" }));
}

#[test]
fn a_fall_follows_the_formula() {
	let mut s = session();
	body(&mut s, json!({ "kind": "ico_sphere", "name": "Ball", "radius": 0.5, "location": [1, 2, 30] }), "rigid_body", json!({ "shape": "sphere", "velocity": [2, 0, 3] }));
	let e = Evaluator::new();
	for f in [1.0, 2.0, 26.0, 51.0] {
		let t = ((f - 1.0) / 25.0) as f32;
		let want = Vec3::new(1.0 + 2.0 * t, 2.0, 30.0 + 3.0 * t - 0.5 * 9.81 * t * t);
		let p = place(&e, &s, "Ball", f);
		assert!(p.distance(want) < 0.003 + 0.002 * t, "frame {f}: {p} instead of {want}");
	}
	// before the first frame nothing has moved; between two frames it is on the way
	assert_eq!(place(&e, &s, "Ball", -5.0), Vec3::new(1.0, 2.0, 30.0));
	let (a, b, m) = (place(&e, &s, "Ball", 20.0), place(&e, &s, "Ball", 21.0), place(&e, &s, "Ball", 20.25));
	assert!(m.abs_diff_eq(a.lerp(b, 0.25), 1e-4));
}

#[test]
fn a_pendulum_keeps_its_time() {
	let mut s = session();
	// a small ball on a hinge 2 m above it, let go at 10 degrees
	let (l, a) = (2.0f32, 10f32.to_radians());
	let at = Vec3::new(l * a.sin(), 0.0, -l * a.cos());
	body(&mut s, json!({ "kind": "ico_sphere", "name": "Bob", "radius": 0.02, "location": at.to_array() }), "rigid_body", json!({ "shape": "sphere", "angular_damping": 0.0, "sleep": false }));
	empty(&mut s, "Pivot", [0.0; 3], [90.0, 0.0, 0.0]);
	run(&mut s, "physics.add", json!({ "objects": ["Pivot"], "kind": "joint", "params": { "type": "hinge", "object1": "Bob" } }));
	let e = Evaluator::new();
	// the period of small swings, and what an angle of 10 degrees adds to it
	let period = std::f32::consts::TAU * (l / 9.81).sqrt() * (1.0 + a * a / 16.0);
	let x: Vec<f32> = (0..=200).map(|i| place(&e, &s, "Bob", 1.0 + i as f64).x).collect();
	let cross: Vec<f32> = x.windows(2).enumerate().filter(|(_, w)| w[0] > 0.0 && w[1] <= 0.0).map(|(i, w)| (i as f32 + w[0] / (w[0] - w[1])) / 25.0).collect();
	assert!(cross.len() >= 2, "{cross:?}");
	let got = (cross[cross.len() - 1] - cross[0]) / (cross.len() - 1) as f32;
	assert!((got / period - 1.0).abs() < 0.01, "period {got} instead of {period}");
	let r: Vec<f32> = (0..200).step_by(20).map(|i| place(&e, &s, "Bob", 1.0 + i as f64).length()).collect();
	assert!(r.iter().all(|r| (r - l).abs() < 0.01), "the rod has a length of its own: {r:?}");
	assert!(x[150..].iter().fold(0.0f32, |a, b| a.max(b.abs())) > at.x * 0.9, "it goes on swinging");
}

#[test]
fn momentum_survives_a_collision() {
	let mut s = session();
	s.doc.active_scene_mut().gravity = Vec3::ZERO;
	for (n, x, m, v) in [("A", -2.0, 1.0, 3.0), ("B", 1.0, 2.0, -1.0)] {
		body(&mut s, json!({ "kind": "ico_sphere", "name": n, "radius": 0.5, "location": [x, 0, 0] }), "rigid_body", json!({ "shape": "sphere", "mass": m, "bounce": 1.0, "friction": 0.0, "velocity": [v, 0, 0] }));
	}
	let e = Evaluator::new();
	let v = |n: &str, f: f64| (place(&e, &s, n, f + 1.0) - place(&e, &s, n, f)).x * 25.0;
	let (a, b) = (v("A", 1.0), v("B", 1.0));
	let (c, d) = (v("A", 60.0), v("B", 60.0));
	assert!((a + 2.0 * b - (c + 2.0 * d)).abs() < 0.01, "momentum {} became {}", a + 2.0 * b, c + 2.0 * d);
	// fully elastic: they part as fast as they met
	assert!(((d - c) - (a - b)).abs() < 0.05, "{c} {d}");
}

#[test]
fn ten_boxes_stand_for_five_seconds() {
	let mut s = session();
	floor(&mut s);
	for i in 0..10 {
		body(&mut s, json!({ "kind": "cube", "name": format!("B{i}"), "size": 1, "location": [0, 0, 0.5 + i as f32] }), "rigid_body", json!({ "shape": "box" }));
	}
	let e = Evaluator::new();
	for i in 0..10 {
		let n = format!("B{i}");
		let (a, b) = (matrix(&e, &s, &n, 1.0), matrix(&e, &s, &n, 126.0));
		assert!(a.abs_diff_eq(b, 0.02), "box {i} moved from {a} to {b}");
	}
}

#[test]
fn led_by_hand_then_let_go() {
	let mut s = session();
	body(&mut s, json!({ "kind": "cube", "name": "Box", "size": 0.5 }), "rigid_body", json!({ "shape": "box", "animated": true, "angular_damping": 0.0 }));
	for (f, x) in [(1, 0.0), (11, 4.0)] {
		run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Box/location/0"], "frame": f, "value": x, "interp": "linear" }));
	}
	for (f, on) in [(1, true), (11, false)] {
		run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Box/physics/Rigid Body/params/animated"], "frame": f, "value": on }));
	}
	let e = Evaluator::new();
	assert!(place(&e, &s, "Box", 6.0).abs_diff_eq(Vec3::new(2.0, 0.0, 0.0), 1e-3), "{}", place(&e, &s, "Box", 6.0));
	// it keeps the speed of the hand, 10 m/s, and falls
	let (a, b) = (place(&e, &s, "Box", 12.0), place(&e, &s, "Box", 22.0));
	assert!(((b - a).x - 4.0).abs() < 0.05, "{a} {b}");
	assert!(b.z < -0.6, "{b}");
}

#[test]
fn joints_hold_drive_and_break() {
	let mut s = session();
	// a box hangs on a fixed joint that carries it, one on a joint that does not
	for (n, x, strength) in [("Held", 0.0, 100.0), ("Lost", 3.0, 5.0)] {
		body(&mut s, json!({ "kind": "cube", "name": n, "size": 0.5, "location": [x, 0, 5] }), "rigid_body", json!({ "mass": 1.0 }));
		let j = format!("J{n}");
		run(&mut s, "object.add_empty", json!({ "name": j, "location": [x, 0, 5.25] }));
		run(&mut s, "physics.add", json!({ "objects": [j], "kind": "joint", "params": { "type": "fixed", "object1": n, "breaks": true, "strength": strength } }));
	}
	// a wheel driven at one turn per second
	body(&mut s, json!({ "kind": "cylinder", "name": "Wheel", "radius": 0.5, "depth": 0.2, "location": [-3, 0, 5] }), "rigid_body", json!({ "shape": "cylinder" }));
	run(&mut s, "object.add_empty", json!({ "name": "Axle", "location": [-3, 0, 5] }));
	run(&mut s, "physics.add", json!({ "objects": ["Axle"], "kind": "joint", "params": { "type": "hinge", "object2": "Wheel", "motor": true, "motor_spin": std::f32::consts::TAU } }));
	let e = Evaluator::new();
	assert!(place(&e, &s, "Held", 60.0).distance(Vec3::new(0.0, 0.0, 5.0)) < 0.02);
	assert!(place(&e, &s, "Lost", 60.0).z < 0.0);
	let turn = |f: f64| { let m = matrix(&e, &s, "Wheel", f); m.x_axis.y.atan2(m.x_axis.x) };
	let d = (turn(51.0) - turn(46.0)).rem_euclid(std::f32::consts::TAU);
	assert!((d - std::f32::consts::TAU / 5.0).abs() < 0.05, "a fifth of a turn in 5 frames, not {d}");
	assert!(place(&e, &s, "Wheel", 60.0).distance(Vec3::new(-3.0, 0.0, 5.0)) < 0.01);
}

fn pile() -> r3d_core::Session {
	let mut s = session();
	floor(&mut s);
	for i in 0..24 {
		let (kind, shape) = [("cube", "box"), ("ico_sphere", "sphere"), ("cone", "convex"), ("torus", "parts")][i % 4];
		body(&mut s, json!({ "kind": kind, "name": format!("P{i}"), "dimensions": [0.7, 0.6, 0.5], "location": [(i % 3) as f32 * 0.6, (i / 3 % 2) as f32 * 0.5, 1.0 + i as f32 * 0.4], "rotation": [i * 17, i * 31, 0] }), "rigid_body", json!({ "shape": shape, "max_parts": 6 }));
	}
	s
}
fn all(s: &r3d_core::Session, f: f64) -> Vec<Mat4> {
	let e = Evaluator::new();
	let w = r3d_eval::World::new(&e.at(&s.doc, f));
	(0..24).map(|i| w.matrix(id(s, &format!("P{i}")))).collect()
}

#[test]
fn a_frame_asked_for_alone_is_the_same_as_when_played() {
	let _a = ALONE.lock().unwrap_or_else(|e| e.into_inner());
	let mut s = pile();
	fresh(&mut s);
	let alone = all(&s, 80.0);
	fresh(&mut s);
	let played = (1..=80).map(|f| all(&s, f as f64)).next_back().unwrap();
	assert!(alone == played, "played to 80 and jumped to 80 differ");
	let early = all(&s, 20.0);
	// one thread or many, and going on from a state in the middle
	fresh(&mut s);
	Engine::get().threads(1);
	assert!(all(&s, 20.0) == early);
	assert!(all(&s, 80.0) == alone, "one thread and many differ");
	Engine::get().threads(0);
	// little memory: old frames go and come back the same
	run(&mut s, "sim.setup", json!({ "params": { "memory": 16 } }));
	assert!(all(&s, 80.0) == alone && all(&s, 20.0) == early && all(&s, 80.0) == alone);
	// what does not matter does not start it anew
	let st = run(&mut s, "sim.status", json!({}));
	s.doc.select_only(&[id(&s, "P3")]);
	s.go_to_frame(33.0);
	assert!(all(&s, 80.0) == alone);
	assert_eq!(run(&mut s, "sim.status", json!({})), st, "a selection and the playhead are no reason to simulate again");
	// what does, does
	run(&mut s, "prop.set", json!({ "path": "objects/P3/physics/Rigid Body/params/bounce", "value": 0.9 }));
	assert!(all(&s, 80.0) != alone);
}

#[test]
fn a_bake_is_read_back_and_freed() {
	let _a = ALONE.lock().unwrap_or_else(|e| e.into_inner());
	let mut s = pile();
	let dir = std::env::temp_dir().join(format!("r3d-sim-bake-{}", std::process::id()));
	let _ = std::fs::remove_dir_all(&dir);
	let file = dir.join("scene.r3d");
	assert!(s.run("sim.bake", json!({ "frames": "1-40" })).is_err(), "an unsaved project has no folder");
	s.save(&file).unwrap();
	let want = all(&s, 37.0);
	let r = run(&mut s, "sim.bake", json!({ "frames": "1-40" }));
	assert_eq!(r["frames"], 40);
	assert!(all(&s, 37.0) == want);
	s.save(&file).unwrap();
	// another program run: nothing in memory, only the file and the folder
	fresh(&mut s);
	let mut t = session();
	t.open(&file).unwrap();
	assert!(all(&t, 37.0) == want, "what was baked and what is read differ");
	assert!(all(&t, 60.0) == all(&t, 40.0), "the last frame holds");
	let st = run(&mut t, "sim.status", json!({}));
	assert_eq!(st["simulations"][0]["ms_per_frame"], 0.0, "nothing is worked out");
	assert_eq!(st["simulations"][0]["frames"], "1-40");
	run(&mut t, "sim.free", json!({}));
	assert!(!dir.join("sim").join("rigid bodies").exists());
	assert!(all(&t, 60.0) != all(&t, 40.0));
	std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn keys_take_over_from_the_simulation() {
	let mut s = session();
	floor(&mut s);
	body(&mut s, json!({ "kind": "cube", "name": "Box", "size": 1, "location": [0, 0, 3], "rotation": [20, 30, 0] }), "rigid_body", json!({ "shape": "box" }));
	empty(&mut s, "Parent", [5.0, 0.0, 0.0], [0.0, 0.0, 90.0]);
	let p = id(&s, "Parent");
	let b = id(&s, "Box");
	let o = s.doc.objects.get_mut(b).unwrap();
	o.parent = p;
	let e = Evaluator::new();
	let want: Vec<Mat4> = [1.0, 15.0, 30.0].iter().map(|f| matrix(&e, &s, "Box", *f)).collect();
	let r = run(&mut s, "sim.to_keyframes", json!({ "objects": ["Box"], "frames": "1-40" }));
	assert_eq!(r["keys"], 240);
	assert!(s.doc.objects.get(b).unwrap().physics.is_empty());
	for (f, w) in [1.0, 15.0, 30.0].iter().zip(want) {
		let m = matrix(&e, &s, "Box", *f);
		assert!(m.abs_diff_eq(w, 1e-4), "{f}: {m} {w}");
	}
}

#[test]
fn old_files_with_a_map_of_physics_open() {
	let j = json!({ "name": "Old", "physics": { "rigid_body": { "mass": serde_json::to_value(r3d_core::Value::Float(3.0)).unwrap() } } });
	let o: r3d_core::Object = serde_json::from_value(j).unwrap();
	assert_eq!((o.physics.len(), o.physics[0].kind.as_str()), (1, "rigid_body"));
}

#[test]
fn a_block_breaks_and_drops() {
	let mut s = session();
	floor(&mut s);
	body(&mut s, json!({ "kind": "cube", "name": "Block", "size": 2, "location": [0, 0, 3], "rotation": [0, 20, 10] }), "rigid_body", json!({ "mass": 80 }));
	s.doc.add(r3d_core::Material { name: "Raw".into(), ..Default::default() });
	let r = run(&mut s, "rigid.fracture", json!({ "objects": ["Block"], "pieces": 25, "inner_material": "Raw", "around": [0, 0, 2] }));
	let n = r[0]["pieces"].as_u64().unwrap() as usize;
	assert!((23..=27).contains(&n), "{r}");
	assert!((r[0]["volume"].as_f64().unwrap() - 8.0).abs() < 1e-3, "nothing is lost: {r}");
	let pieces = s.doc.collections.get(s.doc.find::<r3d_core::Collection>("Block pieces").unwrap()).unwrap().objects.clone();
	let x = s.doc.objects.get(pieces[0]).unwrap();
	let m = s.doc.meshes.get(x.data_id().unwrap()).unwrap();
	assert!(m.materials.contains(&s.doc.find("Raw").unwrap()));
	assert!((x.physics[0].params["density"].f32() - 10.0).abs() < 1e-3, "80 kg in 8 m³");
	let e = Evaluator::new();
	let z = |f: f64| { let w = r3d_eval::World::new(&e.at(&s.doc, f)); pieces.iter().map(|p| w.matrix(*p).w_axis.z).collect::<Vec<_>>() };
	assert!(z(1.0).iter().all(|z| *z > 1.5));
	let end = z(100.0);
	// (the middle of the box round a tilted flake may be a little under the flake)
	assert!(end.iter().all(|z| *z > -0.05 && *z < 2.0), "all lie on the floor: {end:?}");
	assert!(end.iter().sum::<f32>() / (n as f32) < 0.9, "it fell apart");
	// held together it stays in one piece until the blow is hard enough
	let names = json!({ "objects": pieces.iter().map(|p| s.doc.objects.get(*p).unwrap().name.clone()).collect::<Vec<_>>() });
	run(&mut s, "object.delete", names);
	run(&mut s, "physics.add", json!({ "objects": ["Block"], "params": { "mass": 80 } }));
	let r = run(&mut s, "rigid.fracture", json!({ "objects": ["Block"], "pieces": 10, "hold": 1e7 }));
	assert!(r[0]["joints"].as_u64().unwrap() >= 9, "{r}");
}

#[test]
fn a_chain_hangs_from_its_first_link() {
	let mut s = session();
	let mut names = Vec::new();
	for i in 0..8 {
		names.push(body(&mut s, json!({ "kind": "cube", "name": format!("L{i}"), "dimensions": [0.3, 0.08, 0.08], "location": [i as f32 * 0.32, 0, 0] }), "rigid_body", json!({ "type": if i == 0 { "passive" } else { "active" }, "shape": "box" })));
	}
	run(&mut s, "rigid.mass", json!({ "objects": names, "stuff": "steel" }));
	assert!((s.doc.get_value("objects/L3/physics/Rigid Body/params/mass").unwrap().f32() - 0.3 * 0.08 * 0.08 * 7800.0).abs() < 1e-3);
	let r = run(&mut s, "rigid.connect", json!({ "objects": names, "joint": "ball", "pattern": "chain" }));
	assert_eq!(r["joints"].as_array().unwrap().len(), 7);
	let e = Evaluator::new();
	let end = |f: f64| (matrix(&e, &s, "L7", f), matrix(&e, &s, "L6", f));
	for f in [10.0, 40.0, 100.0] {
		let (a, b) = end(f);
		let (p, q) = (a.transform_point3(Vec3::X * -0.16), b.transform_point3(Vec3::X * 0.16));
		assert!(p.distance(q) < 0.005, "frame {f}: the links are {} apart", p.distance(q));
	}
	assert!(end(20.0).0.w_axis.z < -0.8, "it swings down");
	// what is there now becomes the start
	run(&mut s, "sim.apply", json!({ "objects": ["L7"], "frame": 20 }));
	assert!(s.doc.objects.get(id(&s, "L7")).unwrap().location.z < -0.8);
}
