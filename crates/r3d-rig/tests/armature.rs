//! Bones at rest.
mod common;
use common::*;
use r3d_core::*;
use serde_json::json;

fn edit(s: &mut Session) {
	run(s, "mode.set", json!({ "mode": "edit" }));
}
fn names(s: &Session) -> Vec<String> {
	arm(s, "Rig").bones.iter().map(|b| b.name.clone()).collect()
}
#[test]
fn made_from_a_list() {
	let mut s = session();
	body(&mut s);
	healthy(&s);
	assert_eq!(names(&s), ["hips", "spine", "arm.L", "fore.L", "hand.L", "arm.R", "fore.R", "hand.R"]);
	let a = arm(&s, "Rig");
	let (l, r) = (a.bone("fore.L").unwrap(), a.bone("fore.R").unwrap());
	close(r.head, [-0.5, 0.02, 1.5], 1e-6);
	assert!(r.connected && r.parent == "arm.R" && !a.bone("arm.R").unwrap().connected);
	// mirrored axes: Y and Z are images of each other, X points the other way
	let flip = glam::Vec3::new(-1.0, 1.0, 1.0);
	close(r.rest().z_axis.truncate(), (l.rest().z_axis.truncate() * flip).to_array(), 1e-5);
	close(r.rest().x_axis.truncate(), (l.rest().x_axis.truncate() * -flip).to_array(), 1e-5);
	let e = fails(&mut s, "armature.create", json!({ "bones": [{ "name": "a", "parent": "b" }] }));
	assert!(e.contains("'b', which does not exist"), "{e}");
	let e = fails(&mut s, "armature.create", json!({ "bones": [{ "name": "a", "parent": "b" }, { "name": "b", "parent": "a" }] }));
	assert!(e.contains("each other"), "{e}");
	let l = run(&mut s, "bone.list", json!({ "armature": "Rig", "bones": ["*.L"], "posed": true }));
	assert_eq!(l.as_array().unwrap().len(), 3);
	near(l[2]["tail"][0].as_f64().unwrap(), 0.95, 1e-5);
}
#[test]
fn extrude_moves_and_mirrors() {
	let mut s = session();
	body(&mut s);
	edit(&mut s);
	run(&mut s, "bone.select", json!({ "bones": ["hand.L"], "part": "tail" }));
	run(&mut s, "bone.extrude", json!({ "offset": [0.1, 0, 0], "count": 2 }));
	assert!(names(&s).contains(&"hand.L.002".to_string()));
	// only the new tip is selected and goes on
	run(&mut s, "armature.transform", json!({ "translate": [0, 0, 0.1] }));
	let a = arm(&s, "Rig");
	close(a.bone("hand.L.002").unwrap().tail, [1.15, 0.0, 1.6], 1e-5);
	close(a.bone("hand.L.002").unwrap().head, [1.05, 0.0, 1.5], 1e-5);
	// a joint between two bones moves both, on the other side too
	run(&mut s, "bone.select", json!({ "bones": ["fore.L"], "part": "head" }));
	run(&mut s, "armature.transform", json!({ "translate": [0, 0.1, 0], "mirror": true }));
	let a = arm(&s, "Rig");
	for (n, x) in [("L", 0.5), ("R", -0.5)] {
		close(a.bone(&format!("arm.{n}")).unwrap().tail, [x, 0.12, 1.5], 1e-5);
		close(a.bone(&format!("fore.{n}")).unwrap().head, [x, 0.12, 1.5], 1e-5);
	}
	healthy(&s);
	// a pair out of the middle
	run(&mut s, "bone.extrude_mirrored", json!({ "bones": ["spine"], "offset": [0.1, 0, 0.1] }));
	let a = arm(&s, "Rig");
	close(a.bone("spine.R").unwrap().tail, [-0.1, 0.0, 1.7], 1e-5);
	close(a.bone("spine.L").unwrap().tail, [0.1, 0.0, 1.7], 1e-5);
	healthy(&s);
	// turning whole bones carries their axes along
	let before = arm(&s, "Rig").bone("arm.L").unwrap().rest();
	run(&mut s, "armature.transform", json!({ "bones": ["*"], "rotate": [0, 0, 90], "pivot": "cursor" }));
	let after = arm(&s, "Rig").bone("arm.L").unwrap().rest();
	assert!(after.abs_diff_eq(glam::Mat4::from_rotation_z(std::f32::consts::FRAC_PI_2) * before, 1e-4));
	healthy(&s);
}
#[test]
fn cutting_joining_and_removing() {
	let mut s = session();
	body(&mut s);
	edit(&mut s);
	run(&mut s, "bone.subdivide", json!({ "bones": ["arm.L"], "cuts": 2 }));
	let a = arm(&s, "Rig");
	assert_eq!(a.bone("fore.L").unwrap().parent, "arm.L.002");
	healthy(&s);
	run(&mut s, "bone.dissolve", json!({ "bones": ["arm.L.001", "arm.L.002"] }));
	let a = arm(&s, "Rig");
	close(a.bone("arm.L").unwrap().tail, [0.5, 0.02, 1.5], 1e-5);
	assert!(a.bone("fore.L").unwrap().connected);
	run(&mut s, "bone.delete", json!({ "bones": ["fore.R"] }));
	let b = arm(&s, "Rig").bone("hand.R").unwrap();
	assert!(b.parent == "arm.R" && !b.connected);
	healthy(&s);
	// and back between the two joints
	run(&mut s, "bone.select", json!({ "bones": ["arm.R"], "part": "tail" }));
	run(&mut s, "bone.select", json!({ "bones": ["hand.R"], "part": "head", "mode": "add" }));
	run(&mut s, "bone.unparent", json!({ "bones": ["hand.R"] }));
	run(&mut s, "bone.fill", json!({ "name": "fore.R" }));
	let a = arm(&s, "Rig");
	assert!(a.bone("fore.R").unwrap().parent == "arm.R" && a.bone("hand.R").unwrap().parent == "fore.R");
	healthy(&s);
	assert!(fails(&mut s, "bone.parent", json!({ "bones": ["arm.R"], "parent": "hand.R" })).contains("circle"));
	run(&mut s, "bone.switch_direction", json!({ "bones": ["*.R"] }));
	let a = arm(&s, "Rig");
	assert!(a.bone("arm.R").unwrap().parent == "fore.R" && a.bone("hand.R").unwrap().parent == "spine");
	healthy(&s);
	run(&mut s, "bone.duplicate", json!({ "bones": ["arm.L", "fore.L"], "offset": [0, 0, 1] }));
	assert_eq!(arm(&s, "Rig").bone("fore.L.001").unwrap().parent, "arm.L.001");
	run(&mut s, "armature.separate", json!({ "bones": ["arm.L.001", "fore.L.001"], "name": "Other" }));
	assert_eq!(arm(&s, "Other").bones.len(), 2);
	healthy(&s);
	run(&mut s, "object.transform", json!({ "objects": ["Other"], "translate": [1, 0, 0] }));
	run(&mut s, "object.set_active", json!({ "objects": ["Rig"] }));
	run(&mut s, "armature.join", json!({ "objects": ["Other"] }));
	close(arm(&s, "Rig").bone("fore.L.001").unwrap().tail, [1.8, 0.0, 2.5], 1e-5);
	assert!(s.doc.find::<Object>("Other").is_none());
	healthy(&s);
}
#[test]
fn names_are_followed_everywhere() {
	let mut s = session();
	body(&mut s);
	run(&mut s, "object.add_empty", json!({ "name": "Hat" }));
	run(&mut s, "constraint.add", json!({ "object": "Hat", "kind": "copy_location", "target": "Rig", "subtarget": "hand.L" }));
	run(&mut s, "constraint.add", json!({ "object": "Rig", "bone": "hand.R", "kind": "copy_rotation", "target": "Rig", "subtarget": "hand.L" }));
	run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Rig/pose/hand.L/location"] }));
	run(&mut s, "driver.add", json!({ "path": "objects/Hat/scale", "from": "objects/Rig/pose/hand.L/location/0" }));
	run(&mut s, "object.set_active", json!({ "objects": ["Rig"] }));
	// both hands swap: everything about the left one is now about the right one
	run(&mut s, "bone.flip_names", json!({ "bones": ["hand.L"] }));
	healthy(&s);
	let o = |n: &str| s.doc.objects.get(s.doc.find(n).unwrap()).unwrap();
	assert_eq!(o("Hat").constraints[0].subtarget, "hand.R");
	assert_eq!(o("Rig").pose["hand.L"].constraints[0].subtarget, "hand.R");
	assert_eq!(o("Hat").anim.drivers[0].vars[0].path, "objects/Rig/pose/hand.R/location/0");
	let act = s.doc.actions.get(o("Rig").anim.action).unwrap();
	assert!(act.curves.iter().all(|c| c.path.starts_with("pose/hand.R/")));
	run(&mut s, "bone.names", json!({ "bones": ["fore.*"], "find": "fore", "replace": "lower_arm" }));
	assert!(arm(&s, "Rig").bone("lower_arm.L").is_some());
	healthy(&s);
}
#[test]
fn selection_walks_the_tree() {
	let mut s = session();
	body(&mut s);
	for mode in ["edit", "pose"] {
		run(&mut s, "mode.set", json!({ "mode": mode }));
		run(&mut s, "bone.select", json!({ "bones": ["fore.L"] }));
		let sel = |s: &mut Session, id: &str, p: serde_json::Value| -> Vec<String> { serde_json::from_value(run(s, id, p)["selected"].clone()).unwrap() };
		assert_eq!(sel(&mut s, "bone.select_mirror", json!({})), ["fore.R"]);
		assert_eq!(sel(&mut s, "bone.select_parent", json!({})), ["arm.R"]);
		assert_eq!(sel(&mut s, "bone.select_child", json!({ "extend": true })), ["arm.R", "fore.R"]);
		assert_eq!(sel(&mut s, "bone.select_related", json!({ "to": "linked" })), ["arm.R", "fore.R", "hand.R"]);
		assert_eq!(sel(&mut s, "bone.select_similar", json!({ "by": "suffix" })).len(), 3);
		assert_eq!(sel(&mut s, "bone.select", json!({ "mode": "invert" })).len(), 5);
	}
	assert!(fails(&mut s, "bone.select", json!({ "bones": ["leg"] })).contains("arm.L"));
}
#[test]
fn rolls() {
	let mut s = session();
	body(&mut s);
	run(&mut s, "bone.recalc_roll", json!({ "bones": ["*"], "to": "-y" }));
	for b in &arm(&s, "Rig").bones {
		assert!(b.rest().z_axis.y < -0.99, "{}", b.name);
	}
	// the elbow points back (+Y): Z of the bones looks there
	run(&mut s, "bone.recalc_roll", json!({ "bones": ["arm.L", "fore.L"], "to": "tangent_z" }));
	assert!(arm(&s, "Rig").bone("arm.L").unwrap().rest().z_axis.y > 0.9);
	run(&mut s, "bone.clear_roll", json!({ "bones": ["arm.L"] }));
	run(&mut s, "bone.roll", json!({ "bones": ["arm.L"], "angle": 30, "relative": true }));
	near(arm(&s, "Rig").bone("arm.L").unwrap().roll as f64, 30f64.to_radians(), 1e-6);
}
#[test]
fn names_set_as_properties_are_followed_too() {
	let mut s = session();
	run(&mut s, "armature.create", json!({ "name": "Rig", "bones": [{ "name": "Bone", "head": [0, 0, 0], "tail": [0, 0, 1] }] }));
	let bone = s.doc.armatures.iter().next().unwrap().1.bones[0].name.clone();
	run(&mut s, "object.add_empty", json!({ "name": "E" }));
	run(&mut s, "constraint.add", json!({ "object": "E", "kind": "copy_location", "target": "Rig", "subtarget": bone }));
	run(&mut s, "driver.add", json!({ "path": "objects/E/scale/0", "expression": "v", "vars": [{ "name": "v", "kind": "transform", "path": format!("Rig/pose/{bone}") }] }));
	let data = s.doc.armatures.iter().next().unwrap().1.name.clone();
	run(&mut s, "prop.set", json!({ "path": format!("armatures/{data}/bones/{bone}/name"), "value": "Hip" }));
	run(&mut s, "data.rename", json!({ "target": "objects/Rig", "name": "Man" }));
	let e = s.doc.objects.get(s.doc.find::<Object>("E").unwrap()).unwrap();
	assert_eq!(e.constraints[0].subtarget, "Hip");
	assert_eq!(e.anim.drivers[0].vars[0].path, "Man/pose/Hip");
	assert_eq!(r3d_eval::Evaluator::new().plan(&s.doc).errors.len(), 0);
}
