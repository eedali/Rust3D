//! Bones, weights and shape keys in the 3D view, with mouse and keys.
use egui::{Modifiers, PointerButton, Pos2, Vec2};
use glam::Vec3;
use r3d_core::{Armature, Mesh, Object, Registry};
use r3d_ui::headless::Headless;
use serde_json::{Value as Json, json};
use std::sync::Arc;

const LEFT: PointerButton = PointerButton::Primary;
fn window() -> Headless {
	r3d_nodes::init();
	r3d_geom::init();
	r3d_rig::init();
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_render::register(&mut r);
	r3d_rig::register(&mut r);
	Headless::new(Arc::new(r), None, [1400.0, 900.0], 1.0).unwrap()
}
fn run(h: &mut Headless, id: &str, p: Json) -> Json {
	h.session().run(id, p).unwrap_or_else(|e| panic!("{id}: {e:#}"))
}
fn clean(h: &mut Headless) {
	assert_eq!(h.errors(), Vec::<String>::new());
}
/// Nothing but an arm of three bones, seen from the front.
fn arm(h: &mut Headless) {
	let all: Vec<String> = h.session().doc.objects.iter().map(|o| o.1.name.clone()).collect();
	if !all.is_empty() {
		run(h, "object.select", json!({ "objects": all }));
		run(h, "object.delete", json!({}));
	}
	run(h, "armature.create", json!({ "name": "Arm", "bones": [{ "name": "a", "head": [0, 0, 0], "tail": [0, 0, 1] }, { "name": "b", "parent": "a", "tail": [0, 0, 2] }, { "name": "c", "parent": "b", "tail": [1, 0, 2] }] }));
	front(h);
}
fn front(h: &mut Headless) {
	let p = h.view().unwrap();
	h.point(p.x, p.y);
	h.keys(&["Home", "Numpad1"]);
	std::thread::sleep(std::time::Duration::from_millis(200));
	h.frames(3);
}
fn skeleton(h: &mut Headless) -> Armature {
	let d = &h.session().doc;
	d.armatures.iter().next().unwrap().1.clone()
}
fn at(h: &Headless, x: f32, z: f32) -> Pos2 {
	h.see(Vec3::new(x, 0.0, z)).expect("in front of the viewer")
}
fn mode(h: &mut Headless, m: &str) {
	run(h, "mode.set", json!({ "mode": m }));
	h.frames(2);
}
fn posed(h: &mut Headless, bone: &str) -> r3d_core::PoseBone {
	let d = &h.session().doc;
	d.objects.get(d.find::<Object>("Arm").unwrap()).unwrap().pose.get(bone).cloned().unwrap_or_default()
}

#[test]
fn bones_are_picked_and_extruded() {
	let mut h = window();
	arm(&mut h);
	mode(&mut h, "edit");
	clean(&mut h);
	// a joint, a body, nothing
	let p = at(&h, 1.0, 2.0);
	h.click(p.x, p.y);
	let sel = |h: &mut Headless| skeleton(h).bones.iter().map(|b| (b.select_head, b.select_tail)).collect::<Vec<_>>();
	assert_eq!(sel(&mut h), [(false, false), (false, false), (false, true)]);
	let p = at(&h, 0.0, 0.5);
	h.click(p.x, p.y);
	assert_eq!(sel(&mut h)[0], (true, true));
	assert_eq!(skeleton(&mut h).active_bone, "a");
	h.click(p.x - 200.0, p.y);
	assert_eq!(sel(&mut h), [(false, false); 3]);
	// a new bone out of the tail of the last one
	let p = at(&h, 1.0, 2.0);
	h.click(p.x, p.y);
	h.key("E");
	let q = at(&h, 2.0, 2.0);
	h.point(q.x, q.y);
	h.click(q.x, q.y);
	clean(&mut h);
	let a = skeleton(&mut h);
	assert_eq!(a.bones.len(), 4);
	assert!((a.bones[3].tail - Vec3::new(2.0, 0.0, 2.0)).length() < 0.03, "{}", a.bones[3].tail);
	assert!(a.bones[3].connected && a.bones[3].parent == "c");
	h.key("Ctrl+Z");
	assert_eq!(skeleton(&mut h).bones.len(), 3, "one step back");
	// up to the pointer
	let q = at(&h, 1.0, 1.0);
	h.point(q.x, q.y);
	h.hold(Modifiers::COMMAND);
	h.click(q.x, q.y);
	h.hold(Modifiers::NONE);
	clean(&mut h);
	assert!((skeleton(&mut h).bones[3].tail - Vec3::new(1.0, 0.0, 1.0)).length() < 0.03);
	h.key("Ctrl+Z");
	// joints are moved with everything that hangs on them
	let p = at(&h, 0.0, 1.0);
	h.click(p.x, p.y);
	h.keys(&["G", "X", "1", "Enter"]);
	let a = skeleton(&mut h);
	assert!((a.bones[0].tail - Vec3::new(1.0, 0.0, 1.0)).length() < 1e-4 && (a.bones[1].head - a.bones[0].tail).length() < 1e-4);
	clean(&mut h);
}
#[test]
fn boxes_and_circles_take_bones() {
	let mut h = window();
	arm(&mut h);
	mode(&mut h, "pose");
	let on = |h: &mut Headless| ["a", "b", "c"].map(|b| posed(h, b).selected);
	let (p, q) = (at(&h, 0.4, 2.3), at(&h, 0.8, 1.7));
	h.drag(p, q, LEFT);
	clean(&mut h);
	assert_eq!(on(&mut h), [false, false, true], "a box over a part of the bone is enough");
	let (p, q) = (at(&h, -0.4, 0.2), at(&h, 0.4, 1.5));
	h.hold(Modifiers::SHIFT);
	h.drag(p, q, LEFT);
	h.hold(Modifiers::NONE);
	assert_eq!(on(&mut h), [true, true, true]);
	// the circle
	h.key("Alt+A");
	assert_eq!(on(&mut h), [false; 3]);
	let p = at(&h, 0.0, 1.5);
	h.point(p.x, p.y);
	h.key("C");
	h.click(p.x, p.y);
	h.key("Esc");
	assert_eq!(on(&mut h), [false, true, false]);
	// round the first bone, past the second
	let l = [(-0.3, 0.1), (0.3, 0.1), (0.3, 0.8), (-0.3, 0.8)].map(|(x, z)| at(&h, x, z));
	h.lasso(&l);
	clean(&mut h);
	assert_eq!(on(&mut h), [true, true, false]);
	// edit mode takes joints
	mode(&mut h, "edit");
	let (p, q) = (at(&h, -0.3, 1.8), at(&h, 1.3, 2.2));
	h.drag(p, q, LEFT);
	let a = skeleton(&mut h);
	assert_eq!(a.bones.iter().map(|b| (b.select_head, b.select_tail)).collect::<Vec<_>>()[1..], [(false, true), (false, true)]);
	clean(&mut h);
}
#[test]
fn bones_turn_and_record() {
	let mut h = window();
	arm(&mut h);
	mode(&mut h, "pose");
	let p = at(&h, 0.0, 1.5);
	h.click(p.x, p.y);
	assert!(posed(&mut h, "b").selected);
	h.keys(&["R", "9", "0", "Enter"]);
	clean(&mut h);
	// c hangs on it: its end goes round with it
	let end = |h: &mut Headless| run(h, "bone.list", json!({ "armature": "Arm", "bones": ["c"], "posed": true }))[0]["tail"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect::<Vec<_>>();
	let e = end(&mut h);
	assert!((Vec3::new(e[0], e[1], e[2]) - Vec3::new(-1.0, 0.0, 2.0)).length() < 1e-3, "counter-clockwise on the screen {e:?}");
	h.key("Ctrl+Z");
	assert!((end(&mut h)[0] - 1.0).abs() < 1e-4);
	// a bone with keys gets a new one, or its curve would put it back
	run(&mut h, "anim.insert_key", json!({ "paths": ["objects/Arm/pose/b/rotation_quaternion"], "frame": 1 }));
	run(&mut h, "scene.set_frame", json!({ "frame": 11 }));
	h.keys(&["R", "9", "0", "Enter"]);
	clean(&mut h);
	assert!((end(&mut h)[0] + 1.0).abs() < 1e-3);
	let d = &h.session().doc;
	assert!(d.actions.iter().next().unwrap().1.curves.iter().all(|c| c.keys.len() == 2));
	// the gizmo of the rotate tool, in the axes of the bone
	h.key("Ctrl+Z");
	run(&mut h, "prop.set", json!({ "path": "scene/tools/orientation", "value": "local" }));
	h.frames(2);
	clean(&mut h);
	// ways the bones go
	run(&mut h, "prop.set", json!({ "path": "scene/tools/extra/motion_paths", "value": true }));
	h.frames(4);
	std::thread::sleep(std::time::Duration::from_millis(300));
	h.frames(3);
	clean(&mut h);
}
#[test]
fn the_gizmo_moves_bones() {
	let mut h = window();
	arm(&mut h);
	mode(&mut h, "pose");
	let p = at(&h, 0.0, 0.5);
	h.click(p.x, p.y);
	assert!(posed(&mut h, "a").selected);
	// the move tool, then the red arrow
	h.tool("move");
	let p = at(&h, 0.0, 0.0);
	let k = at(&h, 1.0, 0.0).x - p.x;
	h.drag(p + Vec2::new(55.0, 0.0), p + Vec2::new(55.0 + k, 0.0), LEFT);
	clean(&mut h);
	let l = posed(&mut h, "a").location;
	// the bone points up: its own axes are turned, its length along x of the world is what counts
	assert!((l.length() - 1.0).abs() < 0.05 && l.y.abs() < 0.02, "{l}");
}
#[test]
fn armatures_are_found_by_their_bones() {
	let mut h = window();
	arm(&mut h);
	run(&mut h, "object.select", json!({ "action": "none" }));
	let p = at(&h, 0.5, 2.0);
	h.click(p.x, p.y);
	let d = &h.session().doc;
	assert!(d.objects.get(d.find::<Object>("Arm").unwrap()).unwrap().selected);
	clean(&mut h);
}
#[test]
fn every_way_to_draw_bones() {
	let mut h = window();
	arm(&mut h);
	run(&mut h, "pose.add_ik", json!({ "armature": "Arm", "bone": "b", "chain": 2 }));
	run(&mut h, "prop.set", json!({ "path": "armatures/Arm/show_names", "value": true }));
	run(&mut h, "prop.set", json!({ "path": "armatures/Arm/show_axes", "value": true }));
	run(&mut h, "prop.set", json!({ "path": "armatures/Arm/bones/a/segments", "value": 8 }));
	for m in ["object", "edit", "pose"] {
		mode(&mut h, m);
		for d in ["octahedral", "stick", "bbone", "envelope", "wire"] {
			run(&mut h, "prop.set", json!({ "path": "armatures/Arm/display", "value": d }));
			h.frames(2);
			clean(&mut h);
		}
	}
}

/// A plate that faces the viewer, with an arm in it.
fn plate(h: &mut Headless) {
	arm(h);
	let s = h.session();
	let mut m = r3d_geom::prim::grid(2.0, 20, 20);
	for p in m.positions.make_mut() {
		*p = Vec3::new(p.x, -0.2, p.y + 1.0);
	}
	m.name = "Plate".into();
	let m = s.doc.meshes.add(m);
	s.doc.spawn(Object::new("Plate", Some(m.into())), None);
	run(h, "object.select", json!({ "objects": ["Plate"] }));
	h.frames(2);
}
fn weights(h: &mut Headless, g: &str) -> Vec<f32> {
	let d = &h.session().doc;
	d.meshes.get(d.meshes.find("Plate").unwrap()).unwrap().group(g).map(|b| b.to_vec()).unwrap_or_default()
}
#[test]
fn a_brush_paints_weights() {
	let mut h = window();
	plate(&mut h);
	mode(&mut h, "weight_paint");
	h.frames(3);
	let p = at(&h, 0.0, 1.0);
	h.point(p.x, p.y);
	h.frames(2);
	h.drag(p, p + Vec2::new(60.0, 0.0), LEFT);
	clean(&mut h);
	let w = weights(&mut h, "Group");
	let n = w.iter().filter(|w| **w > 0.0).count();
	assert!(n > 4 && n < 200, "{n} vertices");
	let most = w.iter().copied().fold(0.0, f32::max);
	assert!(most > 0.9 && most <= 1.0);
	// one stroke is one step
	h.key("Ctrl+Z");
	assert!(weights(&mut h, "Group").iter().all(|w| *w == 0.0));
	h.key("Shift+Ctrl+Z");
	// Ctrl takes away
	h.hold(Modifiers::COMMAND);
	h.drag(p, p + Vec2::new(60.0, 0.0), LEFT);
	h.hold(Modifiers::NONE);
	assert!(weights(&mut h, "Group").iter().sum::<f32>() < w.iter().sum::<f32>() * 0.3);
	// F changes the size with the mouse
	h.key("F");
	h.point(p.x + 160.0, p.y);
	h.click(p.x + 160.0, p.y);
	h.frames(1);
	h.click(p.x, p.y);
	let big = weights(&mut h, "Group").iter().filter(|w| **w > 0.0).count();
	assert!(big > n, "{big} > {n}");
	// a stroke may begin beside the mesh
	run(&mut h, "weights.set", json!({ "object": "Plate", "group": "Group", "weight": 0 }));
	h.frames(2);
	let from = at(&h, 0.0, 2.1);
	h.drag(from, p, LEFT);
	clean(&mut h);
	assert!(weights(&mut h, "Group").iter().any(|w| *w > 0.5));
}
#[test]
fn shape_keys_have_sliders() {
	let mut h = window();
	plate(&mut h);
	run(&mut h, "shape_key.add", json!({ "object": "Plate", "name": "Smile" }));
	run(&mut h, "shape_key.add", json!({ "object": "Plate", "name": "Smile" }));
	h.key("N");
	h.frames(2);
	clean(&mut h);
	let d = &h.session().doc;
	let m: &Mesh = d.meshes.get(d.meshes.find("Plate").unwrap()).unwrap();
	assert_eq!(m.shape_keys.len(), 3);
}

/// A bone with limits shows how far it may turn, and only while it is selected.
#[test]
fn limits_of_ik_are_drawn() {
	let mut h = window();
	arm(&mut h);
	mode(&mut h, "pose");
	run(&mut h, "bone.select", json!({ "bones": ["b"] }));
	h.overlays(&json!({ "grid": false, "axes": false }));
	let p = h.view().unwrap();
	h.point(p.x - 300.0, p.y + 200.0);
	// from the front one of the two fans is seen from its edge
	h.keys(&["Numpad4", "Numpad4", "Numpad8"]);
	std::thread::sleep(std::time::Duration::from_millis(200));
	h.frames(3);
	let lines = |h: &mut Headless| {
		h.frames(2);
		let (_, _, px) = h.picture().unwrap();
		let near = |p: &[u8], c: [i32; 3]| p.iter().zip(c).all(|(a, b)| (*a as i32 - b).abs() < 50);
		[[255, 92, 105], [76, 148, 255]].map(|c| px.chunks(3).filter(|p| near(p, c)).count())
	};
	let before = lines(&mut h);
	let path = "objects/Arm/pose/b";
	run(&mut h, "prop.set", json!({ "path": format!("{path}/ik_limit"), "value": true }));
	run(&mut h, "prop.set", json!({ "path": format!("{path}/ik_min"), "value": [-1.0, 0.0, -0.8] }));
	run(&mut h, "prop.set", json!({ "path": format!("{path}/ik_max"), "value": [0.5, 0.0, 0.8] }));
	let with = lines(&mut h);
	assert!(with[1] > before[1] + 100 && with[0] > before[0] + 30, "{before:?} {with:?}");
	run(&mut h, "bone.select", json!({ "bones": ["a"] }));
	let other = lines(&mut h);
	assert!(other[1] < before[1] + 40, "{before:?} {other:?}");
	clean(&mut h);
}
