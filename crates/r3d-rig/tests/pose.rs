//! Posing.
mod common;
use common::*;
use glam::{Mat4, Vec3};
use r3d_core::*;
use r3d_eval::World;
use serde_json::json;

fn bone(s: &Session, n: &str) -> Mat4 {
	let w = World::new(&s.doc);
	let o = s.doc.find::<Object>("Rig").unwrap();
	w.matrix(o) * *w.poses[&o].get(n).unwrap()
}
fn tail(s: &Session, n: &str) -> Vec3 {
	bone(s, n).transform_point3(Vec3::Y * arm(s, "Rig").bone(n).unwrap().length())
}
fn posing() -> Session {
	let mut s = session();
	body(&mut s);
	run(&mut s, "mode.set", json!({ "mode": "pose" }));
	s
}
#[test]
fn bones_go_where_they_are_sent() {
	let mut s = posing();
	// the object itself stands somewhere
	run(&mut s, "object.transform", json!({ "translate": [1, 2, 3], "rotate": [0, 0, 30] }));
	let (m, t) = (bone(&s, "arm.L"), tail(&s, "hand.L"));
	run(&mut s, "pose.transform", json!({ "bones": ["arm.L"], "translate": [0.1, 0.2, 0.3], "axis": [0, 0, 1], "angle": 40 }));
	let d = Delta { translate: Some([0.1, 0.2, 0.3]), axis: Some([0.0, 0.0, 1.0]), angle: 40.0, ..Default::default() }.matrix(m.w_axis.truncate());
	assert!(bone(&s, "arm.L").abs_diff_eq(d * m, 1e-4));
	close(tail(&s, "hand.L"), d.transform_point3(t).to_array(), 1e-4);
	// parent and child selected: the child is not turned twice
	run(&mut s, "pose.clear", json!({ "bones": ["*"] }));
	assert!(bone(&s, "arm.L").abs_diff_eq(m, 1e-4));
	run(&mut s, "pose.transform", json!({ "bones": ["arm.L", "fore.L"], "rotate": [0, 90, 0], "pivot": "cursor" }));
	run(&mut s, "pose.clear_rotation", json!({ "bones": ["*"] }));
	run(&mut s, "pose.clear", json!({ "bones": ["*"] }));
	run(&mut s, "pose.transform", json!({ "bones": ["arm.L", "fore.L"], "rotate": [0, 90, 0] }));
	let r = Mat4::from_rotation_y(90f32.to_radians());
	assert!((bone(&s, "fore.L").y_axis - r * s_rest(&s, "fore.L").y_axis).length() < 1e-4);
	// with individual centres the chain curls
	run(&mut s, "pose.clear", json!({ "bones": ["*"] }));
	run(&mut s, "pose.transform", json!({ "bones": ["arm.L", "fore.L"], "rotate": [0, 40, 0], "pivot": "individual" }));
	assert!((bone(&s, "fore.L").y_axis - Mat4::from_rotation_y(80f32.to_radians()) * s_rest(&s, "fore.L").y_axis).length() < 1e-4);
}
/// World matrix at rest.
fn s_rest(s: &Session, n: &str) -> Mat4 {
	s.doc.world_matrix(s.doc.find("Rig").unwrap()) * arm(s, "Rig").bone(n).unwrap().rest()
}
#[test]
fn connected_bones_turn_and_chains_bend() {
	let mut s = posing();
	run(&mut s, "pose.transform", json!({ "bones": ["fore.L"], "translate": [0, 0, 0.3] }));
	let h = Vec3::new(0.5, 0.02, 1.5);
	close(bone(&s, "fore.L").w_axis.truncate(), h.to_array(), 1e-5);
	let want = (Vec3::new(0.8, 0.0, 1.8) - h).normalize();
	assert!((bone(&s, "fore.L").y_axis.truncate() - want).length() < 1e-4);
	assert_eq!(s.doc.objects.get(s.doc.find("Rig").unwrap()).unwrap().pose["fore.L"].location, Vec3::ZERO);
	run(&mut s, "pose.clear", json!({ "bones": ["*"] }));
	// the hand is pulled, the arm follows
	let t = tail(&s, "fore.L");
	run(&mut s, "pose.transform", json!({ "bones": ["fore.L"], "translate": [-0.1, 0, 0.2], "auto_ik": true, "mirror": true }));
	close(tail(&s, "fore.L"), (t + Vec3::new(-0.1, 0.0, 0.2)).to_array(), 1e-3);
	close(bone(&s, "arm.L").w_axis.truncate(), [0.2, 0.0, 1.5], 1e-5);
	close(tail(&s, "fore.R"), (Vec3::new(-t.x, t.y, t.z) + Vec3::new(0.1, 0.0, 0.2)).to_array(), 1e-3);
	run(&mut s, "pose.set", json!({ "bones": ["hand.L"], "location": [0, 0, 0], "rotation": [0, 0, 45], "space": "local" }));
	run(&mut s, "pose.set", json!({ "bones": ["spine"], "rotation": [90, 0, 0], "space": "world" }));
	close(bone(&s, "spine").y_axis.truncate(), [0.0, 0.0, 1.0], 1e-4);
}
#[test]
fn copies_flips_and_remembers() {
	let mut s = posing();
	run(&mut s, "pose.transform", json!({ "bones": ["arm.L"], "rotate": [10, 50, 20] }));
	run(&mut s, "pose.transform", json!({ "bones": ["fore.L"], "rotate": [0, 20, 60] }));
	let left = tail(&s, "hand.L");
	let mirrored = [-left.x, left.y, left.z];
	run(&mut s, "pose.copy", json!({ "bones": ["*.L"] }));
	run(&mut s, "pose.paste_flipped", json!({}));
	close(tail(&s, "hand.R"), mirrored, 1e-4);
	run(&mut s, "pose.save", json!({ "bones": ["*"], "name": "Wave" }));
	run(&mut s, "data.purge", json!({}));
	run(&mut s, "pose.clear", json!({ "bones": ["*"] }));
	run(&mut s, "pose.apply", json!({ "name": "Wave", "bones": ["*.L"] }));
	close(tail(&s, "hand.L"), left.to_array(), 1e-4);
	close(tail(&s, "hand.R"), [-0.95, 0.0, 1.5], 1e-4);
	run(&mut s, "pose.flip", json!({}));
	close(tail(&s, "hand.R"), mirrored, 1e-4);
	close(tail(&s, "hand.L"), [0.95, 0.0, 1.5], 1e-4);
	run(&mut s, "pose.clear", json!({ "bones": ["*"] }));
	run(&mut s, "pose.apply", json!({ "name": "Wave", "factor": 0.5, "flipped": true }));
	let half = tail(&s, "hand.R");
	assert!(half.distance(mirrored.into()) > 0.05 && half.distance(Vec3::new(-0.95, 0.0, 1.5)) > 0.05);
	assert!(fails(&mut s, "pose.apply", json!({ "name": "Wav" })).contains("Wave"));
	assert_eq!(run(&mut s, "pose.list", json!({}))[0]["bones"].as_array().unwrap().len(), 8);
}
#[test]
fn rest_takes_over_the_pose() {
	let mut s = posing();
	run(&mut s, "pose.transform", json!({ "bones": ["arm.L"], "rotate": [10, 50, 20] }));
	run(&mut s, "pose.transform", json!({ "bones": ["fore.L"], "rotate": [0, 20, 60] }));
	let all = ["hips", "spine", "arm.L", "fore.L", "hand.L", "arm.R", "hand.R"];
	let before: Vec<Mat4> = all.iter().map(|b| bone(&s, b)).collect();
	let same = |s: &Session| all.iter().zip(&before).for_each(|(b, m)| assert!(bone(s, b).abs_diff_eq(*m, 1e-4), "{b}"));
	run(&mut s, "pose.apply_rest", json!({ "bones": ["arm.L"] }));
	same(&s);
	let p = |s: &Session, b: &str| s.doc.objects.get(s.doc.find("Rig").unwrap()).unwrap().pose[b].matrix();
	assert!(p(&s, "arm.L").abs_diff_eq(Mat4::IDENTITY, 1e-5) && !p(&s, "fore.L").abs_diff_eq(Mat4::IDENTITY, 1e-2));
	run(&mut s, "pose.apply_rest", json!({}));
	same(&s);
	assert!(p(&s, "fore.L").abs_diff_eq(Mat4::IDENTITY, 1e-5));
	healthy(&s);
}
#[test]
fn between_keys() {
	let mut s = posing();
	s.doc.active_scene_mut().tools.auto_keyframe = true;
	let z = "objects/Rig/pose/arm.L/location/0";
	for (f, x) in [(1, 0.0), (11, 1.0), (21, 3.0), (31, 4.0)] {
		run(&mut s, "scene.set_frame", json!({ "frame": f }));
		run(&mut s, "pose.set", json!({ "bones": ["arm.L"], "location": [x, 0, 0] }));
	}
	near(num(&mut s, z, 21.0), 3.0, 1e-6);
	run(&mut s, "scene.set_frame", json!({ "frame": 11 }));
	run(&mut s, "pose.breakdown", json!({ "bones": ["arm.L"], "factor": 0.25 }));
	near(num(&mut s, z, 11.0), 0.75, 1e-6);
	run(&mut s, "pose.push", json!({ "bones": ["arm.L"], "factor": 1 }));
	near(num(&mut s, z, 11.0), 0.0, 1e-6);
	run(&mut s, "pose.relax", json!({ "bones": ["arm.L"], "factor": 0.5 }));
	near(num(&mut s, z, 11.0), 0.75, 1e-6);
	run(&mut s, "pose.blend_to_neighbor", json!({ "bones": ["arm.L"], "factor": -0.5 }));
	near(num(&mut s, z, 11.0), 0.375, 1e-6);
	run(&mut s, "pose.propagate", json!({ "bones": ["arm.L"] }));
	near(num(&mut s, z, 21.0), 0.375, 1e-6);
	near(num(&mut s, z, 31.0), 4.0, 1e-6);
	run(&mut s, "pose.propagate", json!({ "bones": ["arm.L"], "to": "every_key" }));
	near(num(&mut s, z, 31.0), 0.375, 1e-6);
	run(&mut s, "pose.blend_to_rest", json!({ "bones": ["arm.L"], "factor": 1 }));
	near(num(&mut s, z, 11.0), 0.0, 1e-6);
	assert!(fails(&mut s, "pose.push", json!({ "bones": ["hand.R"] })).contains("no keys"));
	sound(&s);
}
#[test]
fn rotations_are_rewritten() {
	let mut s = posing();
	s.doc.active_scene_mut().tools.auto_keyframe = true;
	for (f, a) in [(1, [0, 0, 0]), (11, [30, 60, 10]), (21, [80, 100, 20])] {
		run(&mut s, "scene.set_frame", json!({ "frame": f }));
		run(&mut s, "pose.set", json!({ "bones": ["arm.L"], "rotation": a }));
	}
	let see = |s: &mut Session| -> Vec<Mat4> {
		[1, 11, 21].iter().map(|f| {
			run(s, "scene.set_frame", json!({ "frame": f }));
			bone(s, "hand.L")
		}).collect()
	};
	let before = see(&mut s);
	for m in ["xyz", "zyx", "axis_angle", "quaternion"] {
		run(&mut s, "pose.set_rotation_mode", json!({ "bones": ["arm.L"], "mode": m }));
		let now = see(&mut s);
		for (a, b) in now.iter().zip(&before) {
			assert!(a.abs_diff_eq(*b, 1e-4), "{m}\n{a}\n{b}");
		}
	}
	let a = s.doc.actions.iter().next().unwrap().1;
	assert_eq!(a.curves.iter().filter(|c| c.path.contains("rotation")).count(), 4);
	sound(&s);
}
#[test]
fn ik_is_added_mirrored_and_removed() {
	let mut s = posing();
	let e = tail(&s, "fore.L");
	let r = run(&mut s, "pose.add_ik", json!({ "bone": "fore.L", "pole": true }));
	assert_eq!(r["controls"], json!(["fore_ik.L", "fore_pole.L"]));
	close(tail(&s, "fore.L"), e.to_array(), 1e-4);
	let elbow = bone(&s, "fore.L").w_axis.truncate();
	close(elbow, [0.5, 0.02, 1.5], 2e-3);
	run(&mut s, "armature.symmetrize", json!({ "bones": ["fore.L", "fore_ik.L", "fore_pole.L"] }));
	run(&mut s, "pose.transform", json!({ "bones": ["fore_ik.L"], "translate": [-0.2, 0.05, 0.1], "mirror": true }));
	run(&mut s, "pose.transform", json!({ "bones": ["fore_pole.L"], "translate": [0, 0, -0.5], "mirror": true }));
	close(tail(&s, "fore.L"), [0.6, 0.05, 1.6], 1e-3);
	close(tail(&s, "fore.R"), [-0.6, 0.05, 1.6], 1e-3);
	let (l, r) = (bone(&s, "fore.L").w_axis, bone(&s, "fore.R").w_axis);
	close(r.truncate(), [-l.x, l.y, l.z], 1e-3);
	run(&mut s, "pose.remove_ik", json!({ "bones": ["fore.L"] }));
	close(tail(&s, "fore.L"), [0.6, 0.05, 1.6], 1e-3);
	assert!(s.doc.objects.get(s.doc.find("Rig").unwrap()).unwrap().pose["fore.L"].constraints.is_empty());
}
