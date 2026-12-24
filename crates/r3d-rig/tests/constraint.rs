//! Setting constraints up by command.
mod common;
use common::*;
use glam::{Mat4, Vec3};
use r3d_core::*;
use r3d_eval::{Evaluator, World};
use serde_json::json;

fn seen(s: &Session, n: &str) -> Mat4 {
	World::new(&s.doc).matrix(s.doc.find(n).unwrap())
}
fn at_frame(s: &Session, n: &str, f: f64) -> Mat4 {
	World::new(&Evaluator::new().at(&s.doc, f)).matrix(s.doc.find(n).unwrap())
}
fn hand(s: &Session) -> Mat4 {
	let w = World::new(&s.doc);
	let o = s.doc.find::<Object>("Rig").unwrap();
	w.matrix(o) * *w.poses[&o].get("hand.L").unwrap()
}
fn same(a: Mat4, b: Mat4) {
	assert!(a.abs_diff_eq(b, 1e-3), "{a}\n{b}");
}
#[test]
fn a_sword_changes_hands_without_a_jump() {
	let mut s = session();
	body(&mut s);
	run(&mut s, "object.add_empty", json!({ "name": "Sword", "location": [1, 0.3, 1], "rotation": [20, 30, 40] }));
	let rest = seen(&s, "Sword");
	// the hand moves all the time
	for (f, a) in [(1, 0), (40, 80)] {
		run(&mut s, "scene.set_frame", json!({ "frame": f }));
		run(&mut s, "pose.set", json!({ "armature": "Rig", "bones": ["arm.L"], "rotation": [a, a / 2, 0] }));
		run(&mut s, "anim.insert_key", json!({ "set": "rotation", "objects": ["Rig"], "bones": ["arm.L"] }));
	}
	run(&mut s, "constraint.switch_parent", json!({ "object": "Sword", "target": "Rig", "subtarget": "hand.L", "frame": 10 }));
	run(&mut s, "constraint.switch_parent", json!({ "object": "Sword", "frame": 30 }));
	same(at_frame(&s, "Sword", 9.0), rest);
	same(at_frame(&s, "Sword", 10.0), rest);
	let rel = |s: &mut Session, f: f64| {
		run(s, "scene.set_frame", json!({ "frame": f }));
		hand(s).inverse() * seen(s, "Sword")
	};
	let held = rel(&mut s, 10.0);
	same(rel(&mut s, 20.0), held);
	same(rel(&mut s, 29.0), held);
	assert!(seen(&s, "Sword").w_axis.distance(rest.w_axis) > 0.1);
	// let go: it stays where it was let go
	let end = at_frame(&s, "Sword", 30.0);
	same(hand_at(&s, 30.0).inverse() * end, held);
	same(at_frame(&s, "Sword", 40.0), end);
	sound(&s);
}
fn hand_at(s: &Session, f: f64) -> Mat4 {
	let d = Evaluator::new().at(&s.doc, f);
	let w = World::new(&d);
	let o = d.find::<Object>("Rig").unwrap();
	w.matrix(o) * *w.poses[&o].get("hand.L").unwrap()
}
#[test]
fn set_inverse_and_apply() {
	let mut s = session();
	body(&mut s);
	run(&mut s, "object.transform", json!({ "translate": [1, 2, 0], "rotate": [0, 0, 50] }));
	run(&mut s, "object.add_empty", json!({ "name": "Ball", "location": [1, 0.3, 1] }));
	let rest = seen(&s, "Ball");
	run(&mut s, "constraint.add", json!({ "object": "Ball", "kind": "child_of", "target": "Rig", "subtarget": "hand.L" }));
	assert!(!seen(&s, "Ball").abs_diff_eq(rest, 0.1));
	run(&mut s, "constraint.set_inverse", json!({ "object": "Ball" }));
	same(seen(&s, "Ball"), rest);
	run(&mut s, "pose.set", json!({ "armature": "Rig", "bones": ["arm.L"], "rotation": [30, 20, 0] }));
	let moved = seen(&s, "Ball");
	assert!(!moved.abs_diff_eq(rest, 0.05));
	run(&mut s, "constraint.apply", json!({ "object": "Ball" }));
	same(seen(&s, "Ball"), moved);
	assert!(fails(&mut s, "constraint.apply", json!({ "object": "Ball" })).contains("no constraint"));
	// bones
	run(&mut s, "object.set_active", json!({ "objects": ["Rig"] }));
	run(&mut s, "constraint.add", json!({ "object": "Rig", "bone": "hand.L", "kind": "copy_rotation", "target": "Ball" }));
	let m = hand(&s);
	run(&mut s, "constraint.apply", json!({ "object": "Rig", "bone": "hand.L" }));
	same(hand(&s), m);
	// parenting to a bone keeps the place
	run(&mut s, "object.parent_to_bone", json!({ "objects": ["Ball"], "armature": "Rig", "bone": "fore.L" }));
	same(seen(&s, "Ball"), moved);
	run(&mut s, "pose.clear", json!({ "armature": "Rig", "bones": ["*"] }));
	assert!(!seen(&s, "Ball").abs_diff_eq(moved, 0.05));
}
#[test]
fn paths_and_looks() {
	let mut s = session();
	let c = s.doc.curves.add(Curve { splines: vec![Spline { kind: SplineKind::Poly, points: [[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]].iter().map(|p| CurvePoint { co: (*p).into(), ..Default::default() }).collect(), ..Default::default() }], ..Default::default() });
	s.doc.spawn(Object::new("Track", Some(c.into())), None);
	run(&mut s, "object.add_empty", json!({ "name": "Car", "location": [5, 5, 5] }));
	run(&mut s, "object.add_camera", json!({ "name": "Cam", "location": [0, -10, 0] }));
	run(&mut s, "object.follow_path", json!({ "objects": ["Car"], "curve": "Track", "frames": 100, "start": 1 }));
	close(at_frame(&s, "Car", 51.0).w_axis.truncate(), [5.0, 0.0, 0.0], 1e-3);
	close(at_frame(&s, "Car", 51.0).y_axis.truncate(), [1.0, 0.0, 0.0], 1e-3);
	run(&mut s, "object.track_to", json!({ "objects": ["Cam"], "target": "Car" }));
	let m = at_frame(&s, "Cam", 101.0);
	close(-m.z_axis.truncate(), Vec3::new(1.0, 1.0, 0.0).normalize().to_array(), 1e-3);
	assert!(m.y_axis.z > 0.99);
	assert!(fails(&mut s, "object.follow_path", json!({ "objects": ["Cam"], "curve": "Car" })).contains("not a curve"));
}
