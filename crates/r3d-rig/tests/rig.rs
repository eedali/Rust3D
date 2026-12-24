mod common;
use common::*;
use glam::{Mat4, Vec3};
use r3d_core::*;
use r3d_eval::World;
use serde_json::json;

/// Bones as they are posed, in world space.
fn at(s: &Session, object: &str, bone: &str) -> Mat4 {
	let w = World::new(&s.doc);
	let o = s.doc.find::<Object>(object).unwrap();
	w.matrix(o) * *w.poses[&o].get(bone).unwrap_or_else(|| panic!("no bone {bone}"))
}
fn head(s: &Session, bone: &str) -> Vec3 {
	at(s, "Rig", bone).w_axis.truncate()
}
fn tail(s: &Session, bone: &str) -> Vec3 {
	at(s, "Rig", bone).transform_point3(Vec3::Y * arm(s, "Rig").bone(bone).unwrap().length())
}
/// Largest distance of any bone from its rest position.
fn off_rest(s: &Session, object: &str) -> f32 {
	let w = World::new(&s.doc);
	let o = s.doc.find::<Object>(object).unwrap();
	arm(s, object).bones.iter().map(|b| {
		let (r, p) = (b.rest(), w.poses[&o].get(&b.name).copied().unwrap());
		let y = Vec3::Y * b.length();
		r.transform_point3(y).distance(p.transform_point3(y)).max(r.w_axis.distance(p.w_axis)).max((r.x_axis - p.x_axis).length() * b.length())
	}).fold(0.0, f32::max)
}

#[test]
fn a_person_with_controls() {
	let mut s = session();
	let j = run(&mut s, "rig.humanoid", json!({ "height": 1.8 }));
	assert_eq!(j["object"], "Rig");
	healthy(&s);
	assert!(off_rest(&s, "Rig") < 1e-4, "controls at rest leave the rig at rest: {}", off_rest(&s, "Rig"));
	assert!(r3d_anim::Plan::new(&s.doc).errors.is_empty(), "{:?}", r3d_anim::Plan::new(&s.doc).errors);
	// both sides alike
	for b in arm(&s, "Rig").bones.iter().filter(|b| b.name.ends_with(".L")) {
		let r = arm(&s, "Rig").bone(&b.name.replace(".L", ".R")).unwrap();
		close(r.tail * Vec3::new(-1.0, 1.0, 1.0), b.tail.to_array(), 1e-5);
	}
	// the hips go down, the feet stay, the knees go forwards
	let (foot, knee) = (at(&s, "Rig", "foot.L"), head(&s, "shin.L"));
	run(&mut s, "pose.transform", json!({ "bones": ["hips"], "translate": [0, 0, -0.2] }));
	close(head(&s, "foot.L"), foot.w_axis.truncate().to_array(), 1e-3);
	assert!(at(&s, "Rig", "foot.L").abs_diff_eq(foot, 2e-3));
	assert!(head(&s, "shin.L").y < knee.y - 0.1);
	// turning the foot turns the knee with it
	run(&mut s, "pose.transform", json!({ "bones": ["foot_ctrl.L"], "rotate": [0, 0, 40] }));
	assert!(head(&s, "shin.L").x > knee.x + 0.05);
	close(head(&s, "foot.L"), foot.w_axis.truncate().to_array(), 1e-3);
	run(&mut s, "pose.clear", json!({ "bones": ["*"] }));
	// rolling: on the ball, over the toes, on the heel
	let (ball, toe) = (head(&s, "toe.L"), tail(&s, "toe.L"));
	run(&mut s, "prop.set", json!({ "path": "objects/Rig/props/foot_roll.L", "value": 30 }));
	assert!(head(&s, "foot.L").z > foot.w_axis.z + 0.04);
	close(head(&s, "toe.L"), ball.to_array(), 2e-3);
	close(tail(&s, "toe.L"), toe.to_array(), 2e-3);
	run(&mut s, "prop.set", json!({ "path": "objects/Rig/props/foot_roll.L", "value": 70 }));
	assert!(head(&s, "toe.L").z > ball.z + 0.01);
	close(tail(&s, "toe.L"), toe.to_array(), 2e-3);
	run(&mut s, "prop.set", json!({ "path": "objects/Rig/props/foot_roll.L", "value": -30 }));
	assert!(tail(&s, "toe.L").z > toe.z + 0.03);
	run(&mut s, "prop.set", json!({ "path": "objects/Rig/props/foot_roll.L", "value": 0 }));
	// arms: FK until the switch is thrown
	let hand = head(&s, "hand.R");
	run(&mut s, "pose.transform", json!({ "bones": ["hand_ctrl.R"], "translate": [0.2, -0.25, 0.1] }));
	close(head(&s, "hand.R"), hand.to_array(), 1e-4);
	run(&mut s, "prop.set", json!({ "path": "objects/Rig/props/arm_ik.R", "value": 1 }));
	close(head(&s, "hand.R"), (hand + Vec3::new(0.2, -0.25, 0.1)).to_array(), 1e-3);
	let line = (head(&s, "upper_arm.R") + head(&s, "hand.R")) * 0.5;
	assert!(head(&s, "forearm.R").y > line.y + 0.05, "elbows point backwards");
	// a finger curls by its first bone
	let tip = tail(&s, "index.03.L");
	run(&mut s, "pose.transform", json!({ "bones": ["index.01.L"], "rotate": [50, 0, 0], "space": "local" }));
	assert!(tail(&s, "index.03.L").distance(tip) > 0.05 && tail(&s, "index.03.L").z < tip.z - 0.03);
	// copies and new names do not read the switches of the first rig
	run(&mut s, "data.rename", json!({ "target": "objects/Rig", "name": "Hero" }));
	let j = run(&mut s, "object.duplicate", json!({ "objects": ["Hero"] }));
	assert!(r3d_anim::Plan::new(&s.doc).errors.is_empty(), "{j}");
	let two: Vec<String> = s.doc.objects.iter().map(|o| o.1.name.clone()).filter(|n| n != "Hero").collect();
	run(&mut s, "prop.set", json!({ "path": format!("objects/{}/props/arm_ik.L", two[0]), "value": 1 }));
	let ik = |n: &str| s.doc.objects.get(s.doc.find::<Object>(n).unwrap()).unwrap().pose["forearm.L"].constraints[0].influence;
	assert_eq!((ik(&two[0]), ik("Hero")), (1.0, 0.0));
	// the copy reaches for its own controls
	let hand = |s: &Session, o: &str| at(s, o, "hand.L").w_axis.truncate();
	let (a, b) = (hand(&s, "Hero"), hand(&s, &two[0]));
	run(&mut s, "pose.transform", json!({ "armature": two[0], "bones": ["hand_ctrl.L"], "translate": [-0.1, -0.1, 0.2] }));
	close(hand(&s, "Hero"), a.to_array(), 1e-6);
	close(hand(&s, &two[0]), (b + Vec3::new(-0.1, -0.1, 0.2)).to_array(), 1e-3);
	assert!(fails(&mut s, "rig.humanoid", json!({ "points": { "kne": [0, 0, 0] } })).contains("there is no joint 'kne'"));
}

#[test]
fn an_animal_and_chains() {
	let mut s = session();
	run(&mut s, "rig.quadruped", json!({ "height": 0.6 }));
	healthy(&s);
	assert!(off_rest(&s, "Rig") < 1e-4, "{}", off_rest(&s, "Rig"));
	let paw = head(&s, "front_foot.L");
	run(&mut s, "pose.transform", json!({ "bones": ["hips"], "translate": [0, 0, -0.08] }));
	close(head(&s, "front_foot.L"), paw.to_array(), 1e-3);
	run(&mut s, "pose.transform", json!({ "bones": ["front_foot_ctrl.L"], "translate": [0, -0.08, 0.05] }));
	close(head(&s, "front_foot.L"), (paw + Vec3::new(0.0, -0.08, 0.05)).to_array(), 1e-3);
	for (kind, name) in [("fk", "a"), ("curl", "b"), ("ik", "c.L"), ("rope", "d")] {
		let j = run(&mut s, "rig.chain", json!({ "armature": "Rig", "parent": "chest", "name": name, "from": [0, 0, 0.6], "to": [0, 0.1, 1.6], "count": 5, "kind": kind }));
		assert_eq!(j["bones"].as_array().unwrap().len(), 5);
		healthy(&s);
	}
	run(&mut s, "pose.clear", json!({ "bones": ["*"] }));
	assert!(off_rest(&s, "Rig") < 2e-4, "{}", off_rest(&s, "Rig"));
	run(&mut s, "pose.transform", json!({ "bones": ["c_ctrl.01.L"], "translate": [0.3, 0, -0.4] }));
	close(tail(&s, "c.05.L"), head(&s, "c_ctrl.01.L").to_array(), 2e-3);
	run(&mut s, "pose.transform", json!({ "bones": ["d_ctrl.03"], "translate": [0.3, 0, 0] }));
	close(tail(&s, "d.02"), head(&s, "d_ctrl.03").to_array(), 1e-3);
	close(head(&s, "d.03"), head(&s, "d_ctrl.03").to_array(), 1e-3);
	run(&mut s, "pose.transform", json!({ "bones": ["b.01"], "rotate": [0, 20, 0] }));
	let d = tail(&s, "b.05") - head(&s, "b.05");
	assert!(d.normalize().dot(Vec3::new(0.0, 0.1, 1.0).normalize()) < 0.0, "five times twenty degrees: {d}");
	assert!(fails(&mut s, "rig.chain", json!({ "name": "a", "to": [0, 0, 1] })).contains("already"));
}

/// Closed tubes between points, as one mesh: a figure of sausages.
fn figure(s: &mut Session, name: &str, parts: &[(Vec3, Vec3, f32, f32)], m: Mat4) {
	let (mut p, mut f): (Vec<Vec3>, Vec<Vec<u32>>) = (Vec::new(), Vec::new());
	let n = 16u32;
	for (a, b, r0, r1) in parts {
		let d = (*b - *a).normalize();
		let (u, v) = d.any_orthonormal_pair();
		let o = p.len() as u32;
		let rows = [(0.0, 0.05), (0.0, 1.0), (0.5, 1.0), (1.0, 1.0), (1.0, 0.05)];
		for (t, k) in rows {
			for i in 0..n {
				let (x, y) = (std::f32::consts::TAU * i as f32 / n as f32).sin_cos();
				p.push(m.transform_point3(a.lerp(*b, t) + (u * x + v * y) * k * (r0 + (r1 - r0) * t)));
			}
		}
		for j in 0..rows.len() as u32 - 1 {
			f.extend((0..n).map(|i| vec![o + j * n + i, o + j * n + (i + 1) % n, o + (j + 1) * n + (i + 1) % n, o + (j + 1) * n + i]));
		}
		f.push((0..n).rev().map(|i| o + i).collect());
		f.push((0..n).map(|i| o + (rows.len() as u32 - 1) * n + i).collect());
	}
	let g = s.doc.meshes.add(Mesh::from_faces(name, p, &f));
	s.doc.spawn(Object::new(name, Some(g.into())), None);
}

#[test]
fn a_rig_fits_a_mesh() {
	for (hang, turn, size) in [(0f32, 0f32, 1.0), (0.75, std::f32::consts::PI, 1.0), (0.6, std::f32::consts::FRAC_PI_2, 0.01)] {
		let mut s = session();
		let v = Vec3::new;
		let (sh, dir) = (v(0.19, 0.02, 1.43), v(hang.cos(), 0.0, -hang.sin()));
		let (el, wr, tip) = (sh + dir * 0.29, sh + dir * 0.55, sh + dir * 0.74);
		let (hip, kn, an) = (v(0.1, 0.01, 0.93), v(0.1, 0.0, 0.5), v(0.1, 0.03, 0.08));
		let mut parts = vec![(v(0.0, 0.01, 0.86), v(0.0, 0.01, 1.2), 0.17, 0.14), (v(0.0, 0.01, 1.2), v(0.0, 0.01, 1.46), 0.14, 0.17), (v(0.0, 0.02, 1.4), v(0.0, 0.02, 1.6), 0.055, 0.05), (v(0.0, 0.0, 1.56), v(0.0, 0.0, 1.8), 0.09, 0.08)];
		for x in [1.0, -1.0] {
			let f = |p: Vec3| v(p.x * x, p.y, p.z);
			parts.extend([(f(sh - dir * 0.03), f(el), 0.05, 0.042), (f(el), f(wr), 0.042, 0.028), (f(wr), f(tip), 0.032, 0.02), (f(hip), f(kn), 0.08, 0.055), (f(kn), f(an), 0.055, 0.035), (f(v(0.1, 0.07, 0.035)), f(v(0.1, -0.16, 0.03)), 0.035, 0.03)]);
		}
		let q = glam::Quat::from_rotation_z(turn);
		let m = Mat4::from_scale_rotation_translation(Vec3::splat(size), q, v(3.0, 1.0, 0.0) * size);
		figure(&mut s, "Body", &parts, m);
		let j = run(&mut s, "rig.humanoid", json!({ "meshes": ["Body"], "bind": true }));
		healthy(&s);
		let back = m.inverse();
		let mut worst = (0.0, "");
		for (b, p) in [("upper_arm.L", sh), ("forearm.L", el), ("hand.L", wr), ("thigh.L", hip), ("shin.L", kn), ("foot.L", an)] {
			let d = back.transform_point3(head(&s, b)).distance(p);
			assert!(d < 0.075, "{hang} {turn}: {b} at {}, not {p}", back.transform_point3(head(&s, b)));
			if d > worst.0 {
				worst = (d, b);
			}
		}
		assert!((back.transform_point3(head(&s, "neck")).z - 1.45).abs() < 0.06, "{}", back.transform_point3(head(&s, "neck")));
		println!("{hang}: worst {worst:?} {}", j["bind"]);
		// the weights follow the bones: a hand lifted by the arm, the feet stay
		let old = shown(&s, "Body");
		run(&mut s, "pose.transform", json!({ "bones": ["upper_arm.L"], "rotate": [0, 0, 50] }));
		let new = shown(&s, "Body");
		let (mut far, mut still) = (0f32, 0f32);
		for (a, b) in old.iter().zip(&new) {
			let p = back.transform_point3(*a);
			let d = a.distance(*b) / size;
			if p.distance(tip) < 0.1 {
				far = far.max(d);
			}
			if p.z < 0.9 && p.x < 0.25 {
				still = still.max(d);
			}
		}
		assert!(far > 0.3 && still < 0.01, "{far} {still}");
	}
}

#[test]
fn ears_do_not_push_the_rig_aside() {
	let mut s = session();
	let v = Vec3::new;
	let mut parts = vec![(v(0.0, 0.0, 0.55), v(0.0, 0.0, 1.35), 0.3, 0.2), (v(0.0, 0.0, 1.3), v(0.0, 0.0, 1.45), 0.1, 0.1), (v(0.0, 0.0, 1.4), v(0.0, 0.0, 1.85), 0.24, 0.2)];
	for x in [1.0, -1.0] {
		parts.extend([(v(0.13 * x, 0.0, 1.8), v(0.2 * x, 0.02, 2.06), 0.05, 0.04), (v(0.2 * x, 0.0, 1.2), v(0.9 * x, 0.0, 1.2), 0.07, 0.06), (v(0.16 * x, 0.0, 0.7), v(0.16 * x, 0.0, 0.1), 0.11, 0.1), (v(0.16 * x, 0.1, 0.05), v(0.16 * x, -0.25, 0.05), 0.05, 0.05)]);
	}
	// one ear a little thicker than the other
	parts[3].2 = 0.06;
	figure(&mut s, "Body", &parts, Mat4::IDENTITY);
	run(&mut s, "rig.humanoid", json!({ "meshes": ["Body"], "bind": true }));
	healthy(&s);
	let (l, r) = (head(&s, "thigh.L"), head(&s, "thigh.R"));
	assert!((l.x + r.x).abs() < 0.03 && head(&s, "hips").x.abs() < 0.015, "{l} {r}");
	// legs shorter than those of a person: they end where the belly begins, 0.55 above the ground
	assert!((0.5..0.75).contains(&l.z) && head(&s, "hips").z < 0.8, "{l} {}", head(&s, "hips"));
}

fn pose_now(s: &Session, object: &str) -> Vec<(String, Mat4)> {
	arm(s, object).bones.iter().filter(|b| !b.name.contains("mch_") && !b.name.contains("_ctrl") && !b.name.contains("pole")).map(|b| (b.name.clone(), at(s, object, &b.name))).collect()
}
/// Largest move of a joint or a tip between two poses.
fn apart(s: &Session, object: &str, a: &[(String, Mat4)], b: &[(String, Mat4)]) -> (f32, String) {
	a.iter().zip(b).map(|((n, x), (_, y))| {
		let l = Vec3::Y * arm(s, object).bone(n).unwrap().length();
		(x.w_axis.distance(y.w_axis).max(x.transform_point3(l).distance(y.transform_point3(l))).max((x.x_axis - y.x_axis).length() * l.y), n.clone())
	}).fold((0.0, String::new()), |a, b| if b.0 > a.0 { b } else { a })
}

#[test]
fn limbs_switch_without_a_jump() {
	let mut s = session();
	run(&mut s, "rig.humanoid", json!({}));
	// a leg on IK with a rolled and turned foot, an arm on FK
	for (b, t, r) in [("hips", [0.05, -0.1, -0.15], [0, 10, 20]), ("foot_ctrl.L", [0.1, -0.3, 0.2], [20, 0, 30]), ("pole_leg.L", [0.2, 0.0, 0.0], [0, 0, 0]), ("toe_ctrl.L", [0.0, 0.0, 0.0], [-20, 0, 0]), ("upper_arm.R", [0.0, 0.0, 0.0], [10, 40, -30]), ("forearm.R", [0.0, 0.0, 0.0], [0, 0, 50]), ("hand.R", [0.0, 0.0, 0.0], [20, 30, 0])] {
		run(&mut s, "pose.transform", json!({ "bones": [b], "translate": t, "rotate": r, "pivot": "individual" }));
	}
	run(&mut s, "prop.set", json!({ "path": "objects/Rig/props/foot_roll.L", "value": 35 }));
	let old = pose_now(&s, "Rig");
	let prop = |s: &Session, p: &str| s.doc.objects.get(s.doc.find::<Object>("Rig").unwrap()).unwrap().props[p].as_f64().unwrap();
	let j = run(&mut s, "rig.snap", json!({ "to": "fk", "bones": ["foot.L"] }));
	assert_eq!(j["limbs"], json!(["shin.L"]));
	assert_eq!((prop(&s, "leg_ik.L"), prop(&s, "leg_ik.R")), (0.0, 1.0));
	let d = apart(&s, "Rig", &old, &pose_now(&s, "Rig"));
	assert!(d.0 < 1e-3, "{d:?}");
	// controls far away find back to the leg
	run(&mut s, "pose.transform", json!({ "bones": ["foot_ctrl.L"], "translate": [1, 1, 1], "rotate": [70, 0, 0] }));
	run(&mut s, "rig.snap", json!({ "to": "ik" }));
	assert_eq!((prop(&s, "leg_ik.L"), prop(&s, "arm_ik.R"), prop(&s, "foot_roll.L")), (1.0, 1.0, 0.0));
	let d = apart(&s, "Rig", &old, &pose_now(&s, "Rig"));
	assert!(d.0 < 2e-3, "{d:?}");
	// a whole motion: keys on the arm, seen the same with keys on its control
	run(&mut s, "rig.snap", json!({ "to": "fk" }));
	run(&mut s, "anim.insert_key", json!({ "objects": ["Rig"], "bones": ["upper_arm.R", "forearm.R", "hand.R"], "set": "rotation" }));
	run(&mut s, "scene.set_frame", json!({ "frame": 21 }));
	run(&mut s, "pose.transform", json!({ "bones": ["upper_arm.R"], "rotate": [30, -60, 20], "pivot": "individual" }));
	run(&mut s, "pose.transform", json!({ "bones": ["forearm.R"], "rotate": [30, 0, -80], "pivot": "individual" }));
	run(&mut s, "anim.insert_key", json!({ "objects": ["Rig"], "bones": ["upper_arm.R", "forearm.R", "hand.R"], "set": "rotation" }));
	let mut seen = Vec::new();
	for f in [1, 7, 13, 21] {
		run(&mut s, "scene.set_frame", json!({ "frame": f }));
		seen.push((f, pose_now(&s, "Rig")));
	}
	run(&mut s, "rig.snap", json!({ "to": "ik", "bones": ["hand.R"], "from": 1, "until": 21 }));
	near(num(&mut s, "objects/Rig/props/arm_ik.R", 9.0), 1.0, 0.0);
	sound(&s);
	for (f, old) in &seen {
		run(&mut s, "scene.set_frame", json!({ "frame": f }));
		let d = apart(&s, "Rig", old, &pose_now(&s, "Rig"));
		assert!(d.0 < 4e-3, "frame {f}: {d:?}");
	}
}

#[test]
fn motion_goes_to_another_figure() {
	let mut s = session();
	// a rig as a game library has it: other names, arms hanging, centimetres lying on their back, turned in the scene
	run(&mut s, "rig.humanoid", json!({ "name": "Src", "controls": false, "arm_angle": 50, "height": 1.5, "fingers": 2 }));
	let map = [("hips", "Hips"), ("spine", "Spine"), ("chest", "Spine1"), ("upper_chest", "Spine2"), ("neck", "Neck"), ("head", "Head"), ("shoulder", "Shoulder"), ("upper_arm", "Arm"), ("forearm", "ForeArm"), ("hand", "Hand"), ("thigh", "UpLeg"), ("shin", "Leg"), ("foot", "Foot"), ("toe", "ToeBase"), ("thumb.01", "HandThumb1"), ("thumb.02", "HandThumb2"), ("thumb.03", "HandThumb3"), ("index.01", "HandIndex1"), ("index.02", "HandIndex2"), ("index.03", "HandIndex3")];
	for (a, b) in map {
		if arm(&s, "Src").bone(a).is_some() {
			run(&mut s, "bone.rename", json!({ "armature": "Src", "bone": a, "name": format!("mixamorig:{b}") }));
		} else {
			run(&mut s, "bone.rename", json!({ "armature": "Src", "bone": format!("{a}.L"), "name": format!("mixamorig:Left{b}") }));
			run(&mut s, "bone.rename", json!({ "armature": "Src", "bone": format!("{a}.R"), "name": format!("mixamorig:Right{b}") }));
		}
	}
	let m = Mat4::from_scale_rotation_translation(Vec3::splat(0.01), glam::Quat::from_rotation_x(std::f32::consts::FRAC_PI_2), Vec3::ZERO);
	let o = s.doc.find::<Object>("Src").unwrap();
	let id = s.doc.objects.get(o).unwrap().data_id::<Armature>().unwrap();
	let a = s.doc.armatures.get_mut(id).unwrap();
	for b in &mut a.bones {
		r3d_rig::bone_edit::transform(b, m.inverse());
	}
	r3d_rig::bone_edit::settle(a);
	let turn = glam::Quat::from_rotation_z(0.7);
	s.doc.objects.get_mut(o).unwrap().set_basis(Mat4::from_rotation_translation(turn, Vec3::new(4.0, 0.0, 0.0)) * m);
	let key = |s: &mut Session| run(s, "anim.insert_key", json!({ "objects": ["Src"], "bones": ["*"], "set": "loc_rot" }));
	key(&mut s);
	run(&mut s, "scene.set_frame", json!({ "frame": 11 }));
	let walk = turn * Vec3::new(0.0, -1.0, 0.05);
	for (b, t, r) in [("mixamorig:Hips", walk.to_array(), [10, 5, 25]), ("mixamorig:Spine2", [0.0; 3], [10, 0, 10]), ("mixamorig:LeftArm", [0.0; 3], [50, 20, 10]), ("mixamorig:LeftForeArm", [0.0; 3], [0, 0, 60]), ("mixamorig:RightUpLeg", [0.0; 3], [-40, 0, 0]), ("mixamorig:RightLeg", [0.0; 3], [30, 0, 0]), ("mixamorig:RightFoot", [0.0; 3], [15, 0, 10]), ("mixamorig:LeftHandIndex2", [0.0; 3], [0, 30, 0])] {
		run(&mut s, "pose.transform", json!({ "armature": "Src", "bones": [b], "translate": t, "rotate": r, "pivot": "individual" }));
	}
	key(&mut s);
	run(&mut s, "rig.humanoid", json!({ "name": "Dst", "height": 1.8 }));
	let j = run(&mut s, "rig.guess_map", json!({ "source": "Src", "target": "Dst" }));
	for (a, b) in [("hips", "mixamorig:Hips"), ("spine", "mixamorig:Spine"), ("upper_chest", "mixamorig:Spine2"), ("upper_arm.R", "mixamorig:RightArm"), ("shin.L", "mixamorig:LeftLeg"), ("toe.L", "mixamorig:LeftToeBase"), ("index.03.L", "mixamorig:LeftHandIndex3")] {
		assert_eq!(j["map"][a], b, "{a}");
	}
	assert_eq!(j["source_left_over"], json!([]));
	let j = run(&mut s, "rig.retarget", json!({ "source": "Src", "target": "Dst" }));
	near(j["scale"].as_f64().unwrap(), 1.2, 0.01);
	assert_eq!((j["frames"].as_i64(), j["action"].as_str()), (Some(11), Some("SrcAction_Dst")));
	sound(&s);
	let alike = |s: &mut Session, f: i32| {
		run(s, "scene.set_frame", json!({ "frame": f }));
		for (a, b) in [("upper_arm.L", "LeftArm"), ("forearm.L", "LeftForeArm"), ("hand.L", "LeftHand"), ("index.02.L", "LeftHandIndex2"), ("upper_arm.R", "RightArm"), ("thigh.R", "RightUpLeg"), ("shin.R", "RightLeg"), ("shin.L", "LeftLeg"), ("foot.R", "RightFoot"), ("head", "Head")] {
			let d = turn.inverse() * at(s, "Src", &format!("mixamorig:{b}")).y_axis.truncate().normalize();
			let e = at(s, "Dst", a).y_axis.truncate().normalize();
			assert!(d.dot(e) > 0.9995, "frame {f}: {a} points along {e}, its model along {d}");
		}
	};
	alike(&mut s, 11);
	alike(&mut s, 4);
	run(&mut s, "scene.set_frame", json!({ "frame": 11 }));
	let hips = |s: &Session| at(s, "Dst", "hips").w_axis.truncate();
	let rest = arm(&s, "Dst").bone("hips").unwrap().head;
	close(hips(&s) - rest, [0.0, -1.2, 0.06], 2e-3);
	// the way on the root, and the limbs on IK
	run(&mut s, "rig.retarget", json!({ "source": "Src", "target": "Dst", "root_motion": "root", "ik": true, "name": "Walk", "from": 1, "to": 11 }));
	close(at(&s, "Dst", "root").w_axis.truncate(), [0.0, -1.2, 0.0], 2e-3);
	close(hips(&s) - rest, [0.0, -1.2, 0.06], 2e-3);
	near(num(&mut s, "objects/Dst/props/leg_ik.R", 5.0), 1.0, 0.0);
	alike(&mut s, 11);
	alike(&mut s, 6);
	assert!(fails(&mut s, "rig.retarget", json!({ "source": "Src", "target": "Dst", "map": { "hip": "x" } })).contains("no bone 'hip'"));
}

#[test]
fn a_walk_without_sliding_feet() {
	let mut s = session();
	run(&mut s, "rig.humanoid", json!({}));
	let j = run(&mut s, "rig.walk_cycle", json!({ "frames": 32, "travel": true }));
	let stride = j["stride"].as_f64().unwrap() as f32;
	sound(&s);
	let mut first = Vec::new();
	let mut flat: Vec<Vec3> = Vec::new();
	for f in 1..=33 {
		run(&mut s, "scene.set_frame", json!({ "frame": f }));
		for side in ["L", "R"] {
			// the leg is long enough all the time, the knee bends forwards, nothing is in the ground
			let (hip, knee, foot) = (head(&s, &format!("thigh.{side}")), head(&s, &format!("shin.{side}")), head(&s, &format!("foot.{side}")));
			close(foot, head(&s, &format!("mch_foot_ankle.{side}")).to_array(), 2e-3);
			assert!(knee.y < hip.y + (foot.y - hip.y) * 0.5 + 1e-3, "frame {f}");
			assert!(tail(&s, &format!("toe.{side}")).z > -0.01 && head(&s, &format!("toe.{side}")).z > -0.01, "frame {f}");
		}
		// left foot flat on the ground
		if (6..11).contains(&f) {
			flat.push(head(&s, "foot.L"));
		}
		if f == 1 || f == 33 {
			first.push(pose_now(&s, "Rig"));
		}
	}
	assert!(flat.iter().all(|p| p.distance(flat[0]) < 2e-3), "{flat:?}");
	let moved = Mat4::from_translation(Vec3::NEG_Y * stride);
	let next: Vec<_> = first[0].iter().map(|(n, m)| (n.clone(), moved * *m)).collect();
	let d = apart(&s, "Rig", &next, &first[1]);
	assert!(d.0 < 2e-3, "{d:?}");
	// arms swing against the legs
	assert!(first[0].iter().find(|b| b.0 == "hand.L").unwrap().1.w_axis.y > first[0].iter().find(|b| b.0 == "hand.R").unwrap().1.w_axis.y + 0.2);
	assert!(fails(&mut s, "rig.walk_cycle", json!({ "stride": 9 })).contains("too long"));
}

#[test]
fn tails_trail_behind() {
	let mut s = session();
	run(&mut s, "armature.create", json!({ "name": "Rig", "bones": [{ "name": "body", "head": [0, 0, 1], "tail": [0, -0.5, 1] }] }));
	run(&mut s, "rig.chain", json!({ "parent": "body", "name": "tail", "from": [0, 0, 1], "to": [0, 1, 1], "count": 5 }));
	// a sudden move sideways, then stillness
	for (f, x) in [(1, 0.0), (10, 0.0), (14, 1.0), (120, 1.0)] {
		run(&mut s, "scene.set_frame", json!({ "frame": f }));
		run(&mut s, "prop.set", json!({ "path": "objects/Rig/location", "value": [x, 0, 0] }));
		run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Rig/location"] }));
	}
	let j = run(&mut s, "rig.follow_through", json!({ "bones": ["tail.*"], "from": 1, "to": 120 }));
	assert_eq!((j["bones"].as_i64(), j["frames"].as_i64()), (Some(5), Some(120)));
	sound(&s);
	let mut end = |f: i32| {
		run(&mut s, "scene.set_frame", json!({ "frame": f }));
		let x = s.doc.objects.get(s.doc.find::<Object>("Rig").unwrap()).unwrap().location.x;
		tail(&s, "tail.05") - Vec3::X * x
	};
	close(end(9), [0.0, 1.0, 1.0], 1e-4);
	assert!(end(13).x < -0.3, "stays behind: {}", end(13));
	let most = (15..60).map(|f| end(f).x).fold(0.0, f32::max);
	assert!(most > 0.05, "swings over: {most}");
	close(end(120), [0.0, 1.0, 1.0], 0.01);
	// again gives the same, and with weight it hangs lower
	let a = end(30);
	run(&mut s, "rig.follow_through", json!({ "bones": ["tail.*"], "from": 1, "to": 120 }));
	let mut end = |f: i32| {
		run(&mut s, "scene.set_frame", json!({ "frame": f }));
		let x = s.doc.objects.get(s.doc.find::<Object>("Rig").unwrap()).unwrap().location.x;
		tail(&s, "tail.05") - Vec3::X * x
	};
	close(end(30), a.to_array(), 1e-5);
	run(&mut s, "rig.follow_through", json!({ "bones": ["tail.*"], "from": 1, "to": 120, "gravity": 1, "stiffness": 1.5, "cyclic": true }));
	let mut end = |f: i32| {
		run(&mut s, "scene.set_frame", json!({ "frame": f }));
		tail(&s, "tail.05")
	};
	assert!(end(100).z < 0.8);
	assert!((end(120) - end(1)).distance(Vec3::X) < 1e-3);
}
