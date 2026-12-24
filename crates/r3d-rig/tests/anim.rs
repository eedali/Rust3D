//! Keyframe commands, seen through the evaluator.
mod common;
use common::*;
use r3d_core::glam::Vec3;
use r3d_core::*;
use serde_json::json;

fn cube() -> Session {
	let mut s = session();
	run(&mut s, "object.add_empty", json!({ "name": "Cube" }));
	s
}
#[test]
fn keys_by_path_and_by_set() {
	let mut s = cube();
	run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Cube/location"], "value": [1, 2, 3] }));
	assert_eq!(s.doc.get_value("objects/Cube/location").unwrap().vec3(), Vec3::new(1.0, 2.0, 3.0));
	let r = run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Cube/location/x"], "frame": 11, "value": 5, "interp": "linear" }));
	assert_eq!(r["keys"], 1);
	// the first key eases, so give it a straight way
	run(&mut s, "anim.set_interpolation", json!({ "paths": ["objects/Cube"], "interp": "linear" }));
	near(num(&mut s, "objects/Cube/location/0", 6.0), 3.0, 1e-6);
	near(num(&mut s, "objects/Cube/location/1", 6.0), 2.0, 1e-6);
	// a set on the selection
	let r = run(&mut s, "anim.insert_key", json!({ "set": "rot_scale", "frame": 5 }));
	assert_eq!(r["keys"], 6);
	assert_eq!(r["paths"], json!(["objects/Cube/rotation_euler", "objects/Cube/scale"]));
	assert_eq!(run(&mut s, "anim.list", json!({})).as_array().unwrap().len(), 9);
	// scene settings, choices and switches
	run(&mut s, "anim.insert_key", json!({ "paths": ["scene/grade/exposure"], "value": 1.5 }));
	run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Cube/hide_render"], "value": true, "frame": 10 }));
	run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Cube/display_type"], "value": "wire", "frame": 10 }));
	let hide = s.doc.actions.iter().flat_map(|a| a.1.curves.clone()).find(|c| c.path == "hide_render").unwrap();
	assert_eq!(hide.keys[0].interp, Interp::Constant);
	// messages that help
	assert!(fails(&mut s, "anim.insert_key", json!({ "paths": ["objects/Cube"] })).contains("name one of its properties"));
	assert!(fails(&mut s, "anim.insert_key", json!({ "paths": ["objects/Cube/name"] })).contains("cannot be animated"));
	assert!(fails(&mut s, "anim.insert_key", json!({ "set": "everything" })).contains("whole_character"));
	sound(&s);
	// and back
	run(&mut s, "anim.delete_key", json!({ "paths": ["objects/Cube/location/0"], "frame": 11 }));
	near(num(&mut s, "objects/Cube/location/0", 11.0), 1.0, 1e-6);
	run(&mut s, "anim.clear", json!({ "objects": ["Cube"] }));
	assert_eq!(s.doc.objects.get(s.doc.find("Cube").unwrap()).unwrap().anim.action, Id::NONE);
	assert!(s.undo().is_some());
	assert!(!run(&mut s, "anim.list", json!({ "filter": "objects/*" })).as_array().unwrap().is_empty());
}
#[test]
fn modifier_constraint_and_material_parameters_can_be_keyed() {
	let mut s = cube();
	run(&mut s, "object.add_empty", json!({ "name": "Goal", "location": [4, 0, 0] }));
	run(&mut s, "constraint.add", json!({ "object": "Cube", "kind": "copy_location", "target": "Goal" }));
	let name = s.doc.objects.get(s.doc.find("Cube").unwrap()).unwrap().constraints[0].name.clone();
	let p = format!("objects/Cube/constraints/{name}/influence");
	run(&mut s, "anim.insert_key", json!({ "paths": [p], "value": 0, "frame": 1, "interp": "linear" }));
	run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Cube/constraints/0/influence"], "value": 1, "frame": 11 }));
	let r = run(&mut s, "anim.motion_path", json!({ "objects": ["Cube"], "from": 1, "to": 11, "step": 5 }));
	let x: Vec<f64> = r["points"]["Cube"].as_array().unwrap().iter().map(|p| p[0].as_f64().unwrap()).collect();
	near(x[0], 0.0, 1e-5);
	near(x[1], 2.0, 1e-5);
	near(x[2], 4.0, 1e-5);
	assert_eq!(s.doc.actions.iter().map(|a| a.1.curves.len()).sum::<usize>(), 1, "a number and a name lead to one curve");
	// a parameter that still has its default
	run(&mut s, "anim.insert_key", json!({ "paths": [format!("objects/Cube/constraints/{name}/params/use_offset")] }));
}
/// Any row of edits leaves sorted keys, one per frame.
#[test]
fn edits_keep_curves_sound() {
	let mut s = cube();
	let h = |i: i64| r3d_anim::curve::hash(i);
	for i in 0..20 {
		run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Cube/location"], "frame": (h(i) * 30.0).round(), "value": [h(i + 50), h(i + 90), 0.0] }));
	}
	sound(&s);
	for i in 0..400i64 {
		let a = (h(i * 7) * 40.0).round();
		let pick = json!({ "paths": ["objects/Cube/location"], "from": a, "to": a + 15.0 });
		let with = |more: serde_json::Value| { let mut p = pick.clone(); p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone()); p };
		let (id, p) = match i % 11 {
			0 => ("anim.move_keys", with(json!({ "frames": (h(i) * 9.0).round(), "value": 0.1 }))),
			1 => ("anim.scale_keys", with(json!({ "time": h(i) * 2.0, "pivot": a, "snap": i % 2 == 0 }))),
			2 => ("anim.duplicate_keys", with(json!({ "frames": h(i) * 9.0 }))),
			3 => ("anim.mirror_keys", with(json!({ "at": a }))),
			4 => ("anim.snap_keys", with(json!({}))),
			5 => ("anim.sample_keys", with(json!({ "step": 3 }))),
			6 => ("anim.decimate", with(json!({ "error": 0.05 }))),
			7 => ("anim.smooth", with(json!({ "factor": 0.5 }))),
			8 => ("anim.slide", with(json!({ "op": "push_pull", "factor": 0.8 }))),
			9 => ("anim.retime", with(json!({ "speed": 1.0 + h(i).abs() * 0.3, "scene": false }))),
			_ => ("anim.insert_key", json!({ "paths": ["objects/Cube/location"], "frame": a, "value": [h(i), 0, 0] })),
		};
		// an empty range is a fair answer
		if let Err(e) = s.run(id, p.clone()) {
			let e = format!("{e:#}");
			assert!(e.contains("there are no such keys"), "{id} {p}: {e}");
		}
		sound(&s);
	}
}
#[test]
fn copy_paste_mirror_and_select() {
	let mut s = cube();
	run(&mut s, "object.add_empty", json!({ "name": "Other" }));
	for (f, v) in [(1, 0), (5, 2), (9, 1)] {
		run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Cube/location/0"], "frame": f, "value": v, "interp": "linear" }));
	}
	run(&mut s, "anim.select_keys", json!({ "paths": ["objects/Cube"], "from": 4 }));
	assert!(fails(&mut s, "anim.copy_keys", json!({})).contains("no keys are selected"), "the other object is the selected one");
	run(&mut s, "anim.copy_keys", json!({ "paths": ["objects/Cube"], "selected": true }));
	// onto the selected object, at the present frame
	run(&mut s, "scene.set_frame", json!({ "frame": 20 }));
	run(&mut s, "anim.paste_keys", json!({}));
	near(num(&mut s, "objects/Other/location/0", 22.0), 1.5, 1e-6);
	run(&mut s, "anim.paste_keys", json!({ "paths": ["objects/Cube/location/1"], "frame": 1, "value": "none" }));
	near(num(&mut s, "objects/Cube/location/1", 3.0), 1.5, 1e-6);
	run(&mut s, "anim.mirror_keys", json!({ "paths": ["objects/Cube/location/0"], "at": 5 }));
	near(num(&mut s, "objects/Cube/location/0", 1.0), 1.0, 1e-6);
	run(&mut s, "anim.mirror_keys", json!({ "paths": ["objects/Cube/location/0"], "by": "value" }));
	near(num(&mut s, "objects/Cube/location/0", 5.0), -2.0, 1e-6);
	run(&mut s, "anim.set_key", json!({ "path": "objects/Cube/location/0", "frame": 5, "value": 7, "to": 6 }));
	near(num(&mut s, "objects/Cube/location/0", 6.0), 7.0, 1e-6);
	// what is on the screen follows the keys: the frame hook and the refresh after an edit
	run(&mut s, "scene.set_frame", json!({ "frame": 6 }));
	assert_eq!(s.doc.get_value("objects/Cube/location/0").unwrap().f32(), 7.0);
	run(&mut s, "anim.move_keys", json!({ "paths": ["objects/Cube/location/0"], "value": 1 }));
	assert_eq!(s.doc.get_value("objects/Cube/location/0").unwrap().f32(), 8.0);
}
#[test]
fn bake_equals_the_live_motion() {
	let mut s = cube();
	run(&mut s, "object.add_empty", json!({ "name": "Parent", "location": [1, 0, 0] }));
	run(&mut s, "object.add_empty", json!({ "name": "Goal", "location": [0, 5, 2] }));
	run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Parent/rotation_euler/2"], "frame": 1, "value": 0 }));
	run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Parent/rotation_euler/2"], "frame": 40, "value": 9 }));
	run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Goal/location/0"], "frame": 1, "value": -4 }));
	run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Goal/location/0"], "frame": 40, "value": 4 }));
	run(&mut s, "object.parent", json!({ "parent": "Parent", "objects": ["Cube"] }));
	run(&mut s, "constraint.add", json!({ "object": "Cube", "kind": "damped_track", "target": "Goal" }));
	let id = s.doc.find::<Object>("Cube").unwrap();
	let worlds = |s: &Session| -> Vec<glam::Mat4> {
		let p = r3d_anim::Plan::new(&s.doc);
		(1..=40).map(|t| r3d_eval::World::new(&r3d_rig::cmd::at_frame(&p, &s.doc, t as f64)).matrix(id)).collect()
	};
	let before = worlds(&s);
	run(&mut s, "anim.bake", json!({ "objects": ["Cube"], "from": 1, "to": 40, "clear_constraints": true, "clear_parents": true }));
	let o = s.doc.objects.get(id).unwrap();
	assert!(o.constraints.is_empty() && o.parent == Id::NONE);
	for (a, b) in before.iter().zip(worlds(&s)) {
		assert!(a.abs_diff_eq(b, 1e-4), "{a} {b}");
	}
	// Euler angles go on without jumps
	let c = &s.doc.actions.get(s.doc.objects.get(id).unwrap().anim.action).unwrap();
	assert!(c.curves.iter().filter(|c| c.path.starts_with("rotation")).all(|c| c.keys.windows(2).all(|w| (w[1].value - w[0].value).abs() < 2.0)));
	sound(&s);
}
#[test]
fn retime_moves_everything() {
	let mut s = cube();
	for f in [1, 21] {
		run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Cube/location/0"], "frame": f, "value": f }));
	}
	run(&mut s, "marker.add", json!({ "name": "hit", "frame": 11 }));
	run(&mut s, "anim.retime", json!({ "speed": 0.5, "pivot": 1 }));
	near(num(&mut s, "objects/Cube/location/0", 41.0), 21.0, 1e-6);
	assert_eq!(s.doc.active_scene().markers[0].frame, 21.0);
	let fps = s.doc.active_scene().fps;
	run(&mut s, "anim.retime", json!({ "to_fps": fps * 2.0, "pivot": 1 }));
	near(num(&mut s, "objects/Cube/location/0", 81.0), 21.0, 1e-6);
	// slow at first, then fast
	run(&mut s, "anim.retime", json!({ "map": [[1, 1], [81, 161], [90, 162]] }));
	near(num(&mut s, "objects/Cube/location/0", 161.0), 21.0, 1e-6);
}
#[test]
fn modifiers_and_extrapolation() {
	let mut s = cube();
	for (f, v) in [(0, 0), (10, 1), (20, 0)] {
		run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Cube/location/2"], "frame": f, "value": v, "interp": "linear" }));
	}
	run(&mut s, "anim.set_extrapolation", json!({ "extrapolation": "cyclic" }));
	near(num(&mut s, "objects/Cube/location/2", 110.0), 1.0, 1e-6);
	near(num(&mut s, "objects/Cube/location/2", -15.0), 0.5, 1e-6);
	run(&mut s, "anim.add_modifier", json!({ "paths": ["objects/Cube/location/2"], "kind": "limits", "params": { "use_max": true, "max": 0.25 } }));
	near(num(&mut s, "objects/Cube/location/2", 110.0), 0.25, 1e-6);
	assert!(fails(&mut s, "anim.add_modifier", json!({ "kind": "wiggle" })).contains("noise"));
	run(&mut s, "anim.bake_curves", json!({ "paths": ["objects/Cube/location/2"], "start": 0, "end": 40 }));
	near(num(&mut s, "objects/Cube/location/2", 30.0), 0.25, 1e-6);
	run(&mut s, "anim.jump_key", json!({ "to": "last" }));
	assert_eq!(s.doc.active_scene().frame, 40.0);
	run(&mut s, "anim.remove_modifier", json!({}));
}
#[test]
fn own_keying_sets_and_auto_keys() {
	let mut s = cube();
	run(&mut s, "anim.keying_set", json!({ "name": "mine", "paths": ["location/0", "scale"] }));
	assert_eq!(run(&mut s, "anim.insert_key", json!({}))["keys"], 4);
	assert_eq!(run(&mut s, "anim.auto_key", json!({ "set": "location" }))["keys"], 0, "off by default");
	s.doc.active_scene_mut().tools.auto_keyframe = true;
	run(&mut s, "scene.set_frame", json!({ "frame": 9 }));
	run(&mut s, "object.transform", json!({ "translate": [2, 0, 0] }));
	assert_eq!(run(&mut s, "anim.auto_key", json!({ "set": "location" }))["keys"], 3);
	near(num(&mut s, "objects/Cube/location/0", 9.0), 2.0, 1e-6);
	run(&mut s, "anim.keying_set", json!({ "name": "mine" }));
	assert_eq!(run(&mut s, "anim.keying_set", json!({}))["own"], json!([]));
}
#[test]
fn handles_can_be_pulled_alone() {
	let mut s = session();
	run(&mut s, "object.add_empty", json!({ "name": "E" }));
	for (f, v) in [(1, 0.0), (11, 4.0), (21, 2.0)] {
		run(&mut s, "anim.insert_key", json!({ "paths": ["objects/E/location/0"], "frame": f, "value": v }));
	}
	let p = json!({ "paths": ["objects/E/location/0"], "from": 11, "to": 11, "handles": "right" });
	run(&mut s, "anim.select_keys", p);
	let key = |s: &Session| s.doc.actions.iter().next().unwrap().1.curves[0].keys[1].clone();
	assert!(!key(&s).selected && key(&s).selected_right && !key(&s).selected_left);
	let old = key(&s);
	run(&mut s, "anim.move_keys", json!({ "frames": 1.0, "value": 2.0 }));
	let k = key(&s);
	assert_eq!((k.frame, k.value), (11.0, 4.0));
	near(k.right_x, old.right_x + 1.0, 1e-9);
	near(k.right_y, old.right_y + 2.0, 1e-9);
	assert_eq!((k.left_type, k.right_type), (HandleType::Aligned, HandleType::Aligned));
	near(k.left_y / k.left_x, k.right_y / k.right_x, 1e-9);
	run(&mut s, "anim.set_handles", json!({ "handles": "vector" }));
	assert_eq!((key(&s).left_type, key(&s).right_type), (HandleType::Aligned, HandleType::Vector));
	// in equal heights a move of 1 is half the height of the curve
	run(&mut s, "anim.select_keys", json!({ "paths": ["objects/E/location/0"], "from": 21 }));
	run(&mut s, "anim.move_keys", json!({ "value": 1.0, "normalized": true }));
	near(num(&mut s, "objects/E/location/0", 21.0), 4.0, 1e-6);
}
