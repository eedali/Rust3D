//! Actions, strips and drivers.
mod common;
use common::*;
use r3d_core::*;
use serde_json::json;

const X: &str = "objects/Cube/location/0";
/// A cube with an action that goes in a straight line from 0 at frame 1 to 10 at frame 11.
fn ramp() -> Session {
	let mut s = session();
	run(&mut s, "object.add_empty", json!({ "name": "Cube" }));
	for (f, v) in [(1, 0), (11, 10)] {
		run(&mut s, "anim.insert_key", json!({ "paths": [X], "frame": f, "value": v, "interp": "linear" }));
	}
	s
}
#[test]
fn strips_play_blend_and_cross() {
	let mut s = ramp();
	run(&mut s, "action.push_down", json!({ "track": "Base" }));
	near(num(&mut s, X, 6.0), 5.0, 1e-6);
	// again, later, half as fast, twice
	run(&mut s, "nla.add_strip", json!({ "action": "CubeAction", "start": 21, "scale": 2, "repeat": 2, "track": "Base" }));
	near(num(&mut s, X, 31.0), 5.0, 1e-6);
	near(num(&mut s, X, 51.0), 5.0, 1e-6);
	// between the strips the first one holds, until a transition fills the gap
	near(num(&mut s, X, 16.0), 10.0, 1e-6);
	run(&mut s, "nla.add_transition", json!({ "strips": ["*"] }));
	near(num(&mut s, X, 16.0), 5.0, 1e-6);
	// a second layer adds half of itself
	run(&mut s, "nla.add_strip", json!({ "action": "CubeAction", "start": 1, "name": "extra", "track": "Top", "blend": "add" }));
	run(&mut s, "nla.set_strip", json!({ "strips": ["extra"], "influence": 0.5 }));
	near(num(&mut s, X, 6.0), 7.5, 1e-6);
	assert!(fails(&mut s, "nla.add_strip", json!({ "action": "CubeAction", "start": 5, "track": "Base" })).contains("no room"));
	assert!(fails(&mut s, "nla.set_strip", json!({ "strips": ["extr"] })).contains("CubeAction"));
	// baking gives the same motion without tracks
	let want: Vec<f64> = (1..=60).map(|f| num(&mut s, X, f as f64)).collect();
	run(&mut s, "nla.bake", json!({ "from": 1, "to": 60, "clear": true }));
	for (i, w) in want.iter().enumerate() {
		near(num(&mut s, X, i as f64 + 1.0), *w, 1e-5);
	}
	sound(&s);
}
#[test]
fn moving_and_cutting_keeps_the_motion() {
	let mut s = ramp();
	run(&mut s, "action.push_down", json!({}));
	run(&mut s, "nla.set_strip", json!({ "strips": ["CubeAction"], "repeat": 3 }));
	let want: Vec<f64> = (1..=30).map(|f| num(&mut s, X, f as f64)).collect();
	let same = |s: &mut Session, d: f64, w: &[f64]| for (i, w) in w.iter().enumerate() { near(num(s, X, i as f64 + 1.0 + d), *w, 1e-3) };
	// in the middle of the second repetition
	run(&mut s, "nla.split_strips", json!({ "strips": ["CubeAction"], "frame": 15 }));
	same(&mut s, 0.0, &want);
	run(&mut s, "nla.make_meta", json!({ "strips": ["*"] }));
	same(&mut s, 0.0, &want);
	run(&mut s, "nla.move_strips", json!({ "strips": ["Meta"], "frames": 100 }));
	same(&mut s, 100.0, &want);
	run(&mut s, "nla.clear_meta", json!({ "strips": ["Meta"] }));
	same(&mut s, 100.0, &want);
	run(&mut s, "nla.scale_strips", json!({ "strips": ["*"], "factor": 2, "pivot": 101 }));
	near(num(&mut s, X, 101.0 + 2.0 * 4.0), want[4], 1e-3);
	let l = run(&mut s, "nla.list", json!({}));
	assert_eq!(l["tracks"][0]["strips"].as_array().unwrap().len(), 2);
	run(&mut s, "nla.swap_strips", json!({ "strips": ["*"] }));
	near(num(&mut s, X, 101.0), want[14], 0.6);
}
#[test]
fn keys_in_tweak_mode_land_where_they_are_seen() {
	let mut s = ramp();
	run(&mut s, "action.push_down", json!({ "track": "Base" }));
	run(&mut s, "action.new", json!({ "name": "Layer" }));
	run(&mut s, "anim.insert_key", json!({ "paths": [X], "frame": 0, "value": 1 }));
	run(&mut s, "anim.insert_key", json!({ "paths": [X], "frame": 10, "value": 1 }));
	run(&mut s, "action.push_down", json!({ "track": "Top" }));
	run(&mut s, "nla.set_strip", json!({ "strips": ["Layer"], "blend": "add", "influence": 0.5, "scale": 2, "start": 1 }));
	near(num(&mut s, X, 6.0), 5.5, 1e-6);
	run(&mut s, "nla.tweak", json!({ "strip": "Layer" }));
	run(&mut s, "scene.set_frame", json!({ "frame": 5 }));
	run(&mut s, "anim.insert_key", json!({ "paths": [X], "value": 9 }));
	// at timeline frame 5 one sees 9, although the strip is slow, faded and added
	near(num(&mut s, X, 5.0), 9.0, 1e-5);
	let a = s.doc.actions.get(s.doc.actions.find("Layer").unwrap()).unwrap();
	assert!(a.curves[0].keys.iter().any(|k| (k.frame - 2.0).abs() < 1e-6 && (k.value - 10.0).abs() < 1e-5), "{:?}", a.curves[0].keys);
	assert!(fails(&mut s, "nla.move_strips", json!({ "strips": ["Layer"], "frames": 1 })).contains("tweak"));
	run(&mut s, "nla.tweak", json!({}));
	near(num(&mut s, X, 5.0), 9.0, 1e-5);
	assert_eq!(s.doc.objects.get(s.doc.find("Cube").unwrap()).unwrap().anim.action, Id::NONE);
}
#[test]
fn actions_split_crop_and_merge() {
	let mut s = ramp();
	run(&mut s, "action.duplicate", json!({ "name": "Copy", "action": "CubeAction", "path": "objects/Cube" }));
	let r = run(&mut s, "action.split", json!({ "action": "Copy", "frame": 5 }));
	let second = r["action"].as_str().unwrap().to_string();
	for (n, l) in [("Copy", (1.0, 5.0)), (second.as_str(), (5.0, 11.0))] {
		assert_eq!(s.doc.actions.get(s.doc.actions.find(n).unwrap()).unwrap().range(), Some(l), "{n}");
	}
	near(num(&mut s, X, 5.0), 4.0, 1e-6);
	near(num(&mut s, X, 9.0), 4.0, 1e-6);
	run(&mut s, "action.assign", json!({ "action": second }));
	near(num(&mut s, X, 9.0), 8.0, 1e-6);
	near(num(&mut s, X, 1.0), 4.0, 1e-6);
	run(&mut s, "action.crop", json!({ "action": second, "from": 6, "to": 8, "start": 1 }));
	near(num(&mut s, X, 2.0), 6.0, 1e-6);
	run(&mut s, "action.merge", json!({ "into": second, "from": ["CubeAction"] }));
	near(num(&mut s, X, 11.0), 10.0, 1e-6);
	let l = run(&mut s, "action.list", json!({}));
	assert_eq!(l.as_array().unwrap().len(), 3);
	assert!(fails(&mut s, "action.assign", json!({ "action": "Nope" })).contains("CubeAction"));
	run(&mut s, "action.assign", json!({ "action": "-" }));
	sound(&s);
}
#[test]
fn drivers_follow_in_order_and_explain_themselves() {
	let mut s = session();
	for n in ["A", "B", "C"] {
		run(&mut s, "object.add_empty", json!({ "name": n }));
	}
	// C reads B reads A, added in the wrong order
	run(&mut s, "driver.add", json!({ "path": "objects/C/location/0", "from": "objects/B/location/0", "expression": "var + 1" }));
	run(&mut s, "driver.add", json!({ "path": "objects/B/location/0", "from": "objects/A/location/0", "expression": "var * 2 if var > 1 else 0" }));
	run(&mut s, "anim.insert_key", json!({ "paths": ["objects/A/location/0"], "frame": 1, "value": 0, "interp": "linear" }));
	run(&mut s, "anim.insert_key", json!({ "paths": ["objects/A/location/0"], "frame": 11, "value": 10 }));
	near(num(&mut s, "objects/C/location/0", 6.0), 11.0, 1e-6);
	near(num(&mut s, "objects/C/location/0", 1.5), 1.0, 1e-6);
	// distance in the world, and a transform channel
	run(&mut s, "driver.add", json!({ "path": "objects/A/scale", "expression": "d + r", "vars": [{ "name": "d", "kind": "distance", "path": "objects/B", "other": "objects/C" }, { "name": "r", "kind": "transform", "path": "C", "channel": "loc_x" }] }));
	near(num(&mut s, "objects/A/scale/1", 6.0), 1.0 + 11.0, 1e-5);
	assert_eq!(run(&mut s, "driver.list", json!({})).as_array().unwrap().len(), 5);
	// mistakes
	let e = fails(&mut s, "driver.add", json!({ "path": "objects/A/location/1", "expression": "sin(foo)" }));
	assert!(e.contains("foo"), "{e}");
	assert!(fails(&mut s, "driver.add", json!({ "path": "objects/A/location/1", "from": "objects/Z/location/1" })).contains("objects/Z"));
	run(&mut s, "driver.set", json!({ "path": "objects/C/location/0", "expression": "var * k", "vars": [{ "name": "k", "path": "objects/A/location/0" }] }));
	near(num(&mut s, "objects/C/location/0", 6.0), 50.0, 1e-5);
	// a circle is cut and named
	run(&mut s, "driver.add", json!({ "path": "objects/A/location/1", "from": "objects/B/location/1" }));
	run(&mut s, "driver.add", json!({ "path": "objects/B/location/1", "from": "objects/A/location/1" }));
	assert!(run(&mut s, "driver.list", json!({})).as_array().unwrap().iter().any(|d| d["error"].as_str().is_some_and(|e| e.contains("circle"))));
	run(&mut s, "driver.copy", json!({ "path": "objects/C/location/0", "to": ["objects/C/location/2"] }));
	run(&mut s, "driver.remove", json!({ "paths": ["objects/*/location/1", "objects/A/scale"] }));
	assert!(fails(&mut s, "driver.remove", json!({ "paths": ["objects/A/scale"] })).contains("no driver"));
}

/// The evaluator writes frames over old ones. What has no value at a frame must be as in the document then.
#[test]
fn frames_do_not_remember_each_other() {
	let mut s = session();
	run(&mut s, "object.add_empty", json!({}));
	let name = s.doc.objects.get(s.active().unwrap()).unwrap().name.clone();
	let p = |x: &str| format!("objects/{name}/{x}");
	for (f, x) in [(1, 1.0), (10, 5.0)] {
		run(&mut s, "anim.insert_key", json!({ "paths": [p("location/0")], "frame": f, "value": x }));
	}
	run(&mut s, "action.push_down", json!({}));
	let strip = &mut s.doc.objects.get_mut(s.doc.find::<Object>(&name).unwrap()).unwrap().anim.nla[0].strips[0];
	(strip.extend, strip.start) = (NlaExtend::Nothing, 1.0);
	run(&mut s, "driver.add", json!({ "path": p("location/1"), "expression": "sqrt(frame) if frame < 20 else 0 * exp(9999)" }));
	let o = s.doc.find::<Object>(&name).unwrap();
	s.doc.objects.get_mut(o).unwrap().location = glam::Vec3::new(7.0, 8.0, 9.0);
	let e = r3d_eval::Evaluator::new();
	for f in [5.0, 30.0, 4.0, 15.0, 25.0, 9.0, 40.0] {
		let a = e.at(&s.doc, f).objects.get(o).unwrap().location;
		let b = r3d_eval::Evaluator::new().at(&s.doc, f).objects.get(o).unwrap().location;
		assert_eq!(a, b, "frame {f}");
		assert_eq!(a.z, 9.0);
		assert_eq!(a.x == 7.0, f > 10.0, "frame {f}: {a}");
	}
}
