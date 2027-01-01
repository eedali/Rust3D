use super::*;
use r3d_ui::menus::{Entry, made_menus};

#[test]
fn a_new_file_has_something_in_it() {
	let mut h = window();
	h.start_scene();
	let names = |h: &mut Headless| { let mut l: Vec<String> = h.session().doc.objects.iter().map(|o| o.1.name.clone()).collect(); l.sort(); l };
	assert_eq!(names(&mut h), ["Camera", "Cube", "Light"]);
	let r = h.view().unwrap();
	for n in ["Cube", "Camera", "Light"] {
		let d = &h.session().doc;
		let p = d.objects.get(d.find::<Object>(n).unwrap()).unwrap().location;
		let q = h.see(p).unwrap_or_else(|| panic!("{n} is in sight"));
		assert!((q - r).abs().x < 700.0 && (q - r).abs().y < 420.0, "{n} is in the view: {q}");
	}
	assert!(!h.session().dirty());
	run(&mut h, "object.delete", json!({ "objects": ["Cube"] }));
	run(&mut h, "file.new", json!({}));
	assert_eq!(names(&mut h).len(), 3);
	run(&mut h, "file.new", json!({ "empty": true }));
	assert_eq!(names(&mut h).len(), 0);
	clean(&mut h);
}
#[test]
fn lengths_and_angles_are_measured() {
	let mut h = window();
	run(&mut h, "object.add_mesh", json!({ "kind": "cube", "size": 2.0 }));
	look(&mut h, "1");
	h.tool("measure");
	let (a, b) = (at(&h, -1.0, -1.0, 1.0), at(&h, 1.0, -1.0, 1.0));
	h.hold(Modifiers::COMMAND | Modifiers::CTRL);
	h.drag(a + vec2(4.0, 3.0), b + vec2(-3.0, 4.0), LEFT);
	h.hold(Modifiers::NONE);
	let l = h.rulers();
	assert_eq!(l.len(), 1);
	assert!((l[0][0].distance(l[0][1]) - 2.0).abs() < 1e-4, "snapped to the corners: {l:?}");
	// its middle makes an angle
	let (m, c) = (at(&h, 0.0, -1.0, 1.0), at(&h, 0.0, -1.0, 2.0));
	h.drag(m, c, LEFT);
	let l = h.rulers();
	assert_eq!((l.len(), l[0].len()), (1, 3));
	let t = (l[0][0] - l[0][1]).angle_between(l[0][2] - l[0][1]).to_degrees();
	assert!((t - 90.0).abs() < 1.0, "{t}");
	h.key("Ctrl+Z");
	assert_eq!(h.rulers()[0].len(), 2, "each is one undo step");
	let (a, b) = (at(&h, -1.5, 0.0, -1.5), at(&h, 1.5, 0.0, -1.5));
	h.drag(a, b, LEFT);
	assert_eq!(h.rulers().len(), 2);
	h.key("X");
	assert_eq!(h.rulers().len(), 1, "X takes the last one away");
	assert_eq!(h.session().doc.objects.iter().count(), 1, "and nothing else");
	clean(&mut h);
}
#[test]
fn walls_are_measured_and_coloured() {
	let mut h = window();
	run(&mut h, "object.add_mesh", json!({ "kind": "cube", "size": 2.0, "name": "Box" }));
	run(&mut h, "modifier.add", json!({ "object": "Box", "kind": "solidify", "params": { "thickness": 0.05, "use_even_offset": true } }));
	run(&mut h, "object.select", json!({ "objects": ["Box"] }));
	look(&mut h, "1");
	h.tool("measure");
	h.hold(Modifiers::SHIFT);
	let p = at(&h, 0.3, -1.0, 0.2);
	h.drag(p - vec2(30.0, 0.0), p, LEFT);
	h.hold(Modifiers::NONE);
	let l = h.rulers();
	assert!(l.len() == 1 && (l[0][0].distance(l[0][1]) - 0.05).abs() < 1e-3 && (l[0][1].x - 0.3).abs() < 0.02, "through the wall, not through the box: {l:?}");
	h.overlays(&json!({ "walls": true, "wall_limit": 0.06 }));
	h.frames(3);
	assert!(h.written().iter().any(|t| t.contains("5 cm")), "{:?}", h.written());
	let red = |h: &mut Headless| h.picture().unwrap().2.chunks(3).filter(|p| p[0] as i32 > p[2] as i32 + 90).count();
	assert!(red(&mut h) > 5000, "thin walls are coloured");
	h.overlays(&json!({ "walls": true, "wall_limit": 0.04 }));
	h.frames(3);
	assert!(red(&mut h) < 1000, "thick enough");
	clean(&mut h);
}
fn stack(h: &mut Headless) -> Vec<String> {
	h.session().doc.objects.iter().next().unwrap().1.modifiers.iter().map(|m| m.kind.clone()).collect()
}
#[test]
fn modifiers_are_stacked_with_the_mouse() {
	let mut h = window();
	run(&mut h, "object.add_mesh", json!({ "kind": "cube", "name": "A" }));
	h.properties("modifiers");
	for k in ["bevel", "array", "subd"] {
		let p = h.spot("add modifier").expect("the button");
		click(&mut h, p);
		h.frames(2);
		h.type_text(k);
		h.frames(2);
		h.key("Enter");
		h.frames(3);
	}
	assert_eq!(stack(&mut h), ["bevel", "array", "subdivision"]);
	let name = |h: &mut Headless, i: usize| h.session().doc.objects.iter().next().unwrap().1.modifiers[i].name.clone();
	// closed cards fit on the screen
	for i in 0..3 {
		run(&mut h, "prop.set", json!({ "path": format!("objects/A/modifiers/{i}/expanded"), "value": false }));
	}
	h.frames(3);
	let (a, c) = (name(&mut h, 0), name(&mut h, 2));
	let from = h.spot(&format!("modifier {c} grip")).unwrap();
	let to = h.spot(&format!("modifier {a} grip")).unwrap() - vec2(0.0, 12.0);
	h.drag(from, to, LEFT);
	assert_eq!(stack(&mut h), ["subdivision", "bevel", "array"], "dragged to the top");
	let p = h.spot(&format!("modifier {a} show_viewport")).unwrap();
	click(&mut h, p);
	assert!(!h.session().doc.objects.iter().next().unwrap().1.modifiers[1].show_viewport);
	// keys over a card
	let p = h.spot(&format!("modifier {a} grip")).unwrap() - vec2(120.0, 0.0);
	point(&mut h, p);
	h.key("Shift+D");
	assert_eq!(stack(&mut h), ["subdivision", "bevel", "bevel", "array"]);
	h.frames(2);
	let p = h.spot(&format!("modifier {c} grip")).unwrap() - vec2(120.0, 0.0);
	point(&mut h, p);
	h.key("Ctrl+A");
	assert_eq!(stack(&mut h), ["bevel", "bevel", "array"], "applied");
	assert!(h.session().doc.meshes.iter().any(|m| m.1.faces() > 6));
	let p = h.spot(&format!("modifier {a} remove")).unwrap();
	click(&mut h, p);
	assert_eq!(stack(&mut h), ["bevel", "array"]);
	clean(&mut h);
	// what goes wrong is told where it happens
	run(&mut h, "modifier.add", json!({ "kind": "boolean" }));
	h.frames(3);
	assert!(h.picture().is_ok());
}
#[test]
fn a_profile_is_drawn() {
	let mut h = window();
	run(&mut h, "object.add_mesh", json!({ "kind": "cube", "name": "A" }));
	run(&mut h, "modifier.add", json!({ "kind": "bevel", "params": { "profile_type": "custom", "segments": 6, "width": 0.3 } }));
	h.properties("modifiers");
	h.frames(4);
	let p = h.spot("custom_profile").expect("a picture of the profile");
	click(&mut h, p + vec2(-30.0, -40.0));
	h.frames(2);
	let v = h.session().doc.get_json("objects/A/modifiers/0/params/custom_profile").unwrap();
	assert_eq!(v.as_array().map(|a| a.len()), Some(6), "two numbers a point: {v}");
	clean(&mut h);
}

/// Parameters a menu gives a command are ones it has.
fn fits(c: &r3d_core::Command, p: &str) -> Result<(), String> {
	let p: Json = serde_json::from_str(p).map_err(|e| e.to_string())?;
	for (k, v) in p.as_object().ok_or("no object")? {
		let mut s = c.schema["properties"].get(k).cloned().ok_or(format!("no parameter {k}"))?;
		for _ in 0..3 {
			let Some(r) = s["$ref"].as_str().or(s["allOf"][0]["$ref"].as_str()).or(s["anyOf"][0]["$ref"].as_str()).map(|r| r.trim_start_matches('#').to_string()) else { break };
			s = c.schema.pointer(&r).cloned().unwrap_or_default();
		}
		let words = |s: &Json| -> Vec<String> { s["enum"].as_array().into_iter().flatten().chain(s["oneOf"].as_array().into_iter().flatten().flat_map(|o| [&o["const"], &o["enum"][0]])).filter_map(|x| x.as_str().map(String::from)).collect() };
		let l = words(&s);
		if let Some(t) = v.as_str().filter(|_| !l.is_empty())
			&& !l.iter().any(|x| x == t)
		{
			return Err(format!("{k} cannot be {t}, only {}", l.join(", ")));
		}
	}
	Ok(())
}
/// What clicks, drags and fields of panels do, and what only programs want.
const MOUSE: [&str; 11] = ["curve.select", "curve.set_point", "lattice.select", "lattice.transform", "mesh.from_data", "mesh.select", "mesh.select_box", "uv.map_rename", "uv.map_set_active", "uv.select", "uv.select_loop"];
#[test]
fn menus_name_commands_that_exist() {
	let r = registry();
	let mut bad = Vec::new();
	let made = made_menus();
	let mut named = std::collections::HashSet::new();
	for (_, path, l) in &made {
		for e in *l {
			// what other crates bring is not here; apps/r3d has all commands and says which are missing
			if let Entry::Do(_, id, p) = e
				&& let Some(k) = r.get(id)
			{
				named.insert(*id);
				if !p.is_empty() && let Err(e) = fits(k, p) {
					bad.push(format!("{path}: {id} {p}: {e}"));
				}
			}
		}
	}
	assert!(bad.is_empty(), "{}", bad.join("\n"));
	// what is filed under a menu is in one, and the rest has a key
	let by_hand = |p: &str| made.iter().any(|m| m.1 == p);
	let rest: Vec<&str> = made.iter().flat_map(|m| m.2).filter_map(|e| match e {
		Entry::Rest(p) => Some(*p),
		Entry::Sub(p) if !by_hand(p) => Some(*p),
		_ => None,
	}).collect();
	let lost: Vec<&str> = r.iter().filter(|c| ["mesh.", "curve.", "lattice.", "text3d.", "uv.", "object.add_"].iter().any(|p| c.id.starts_with(p))).filter(|c| !named.contains(c.id) && c.keys.is_empty() && !rest.contains(&c.menu) && !c.menu.starts_with("Object") && !MOUSE.contains(&c.id)).map(|c| c.id).collect();
	assert!(lost.is_empty(), "nobody finds {}", lost.join(", "));
}
/// Modes without a menu of their own for the right button show their main one, and never an empty box.
#[test]
fn the_right_button_opens_a_menu_with_entries_in_every_mode() {
	let mut h = window();
	let bones = json!({ "bones": [{ "name": "a", "head": [0, 0, 0], "tail": [0, 0, 1] }] });
	for (add, how, mode, entry) in [
		("object.add_mesh", json!({ "kind": "cube" }), "object", "Duplicate Linked"),
		("object.add_mesh", json!({ "kind": "cube" }), "edit", "Delete Vertices"),
		("object.add_curve", json!({ "kind": "bezier" }), "edit", "Delete Segment"),
		("object.add_text", json!({ "text": "Hi" }), "edit", "Convert to Mesh"),
		("object.add_lattice", json!({}), "edit", "Make Regular"),
		("armature.create", bones.clone(), "edit", "Bone Roll"),
		("armature.create", bones, "pose", "Inverse Kinematics"),
	] {
		run(&mut h, "file.new", json!({ "empty": true }));
		run(&mut h, add, how);
		run(&mut h, "mode.set", json!({ "mode": mode }));
		h.frames(3);
		assert!(h.text(entry).is_none(), "{add}, {mode}: {entry} is there before");
		let p = h.view().unwrap();
		click_with(&mut h, p, Modifiers::NONE, RIGHT);
		h.frames(2);
		assert!(h.text(entry).is_some(), "{add}, {mode}: no {entry} in {:?}", h.written());
		h.key("Esc");
		h.frames(3);
		assert!(h.text(entry).is_none(), "{add}, {mode}: the menu is gone");
	}
	clean(&mut h);
}
/// A menu at the pointer stays while the mouse is pressed in a submenu beside it, and goes when it is pressed anywhere else.
#[test]
fn entries_of_submenus_can_be_clicked() {
	let mut h = window();
	run(&mut h, "file.new", json!({ "empty": true }));
	let count = |h: &mut Headless| h.session().doc.objects.iter().count();
	let p = h.view().unwrap();
	for (i, (sub, entry, beside)) in [("Empty", "Arrows", "Single Arrow"), ("Mesh", "Torus", "Cylinder"), ("Light", "Spot", "Soft Box")].into_iter().enumerate() {
		point(&mut h, p);
		h.key("Shift+A");
		h.frames(3);
		let q = h.text(sub).unwrap_or_else(|| panic!("no {sub} in {:?}", h.written()));
		point(&mut h, q);
		h.frames(3);
		assert!(h.click_text(entry), "no {entry} in {:?}", h.written());
		assert_eq!(count(&mut h), i + 1, "{sub} > {entry}");
		h.frames(3);
		assert!(h.text(beside).is_none(), "the menu of {sub} is gone");
	}
	point(&mut h, p);
	h.key("Shift+A");
	h.frames(3);
	let q = h.text("Empty").unwrap();
	point(&mut h, q);
	h.frames(3);
	assert!(h.text("Single Arrow").is_some());
	let r = h.view_rect().unwrap();
	h.click(r.right() - 60.0, r.bottom() - 60.0);
	h.frames(3);
	assert!(h.text("Single Arrow").is_none() && h.text("Metaball").is_none(), "a click beside it closes the menu");
	assert_eq!(count(&mut h), 3);
	clean(&mut h);
}
/// How far away somebody had been before says nothing about what the camera sees: the 3D cursor, lights and the grid stay as they are.
#[test]
fn the_view_of_the_camera_does_not_depend_on_the_free_one() {
	let seen = |n: f32| {
		let mut h = window();
		h.start_scene();
		let p = h.view().unwrap();
		point(&mut h, p);
		h.wheel(n);
		std::thread::sleep(std::time::Duration::from_millis(100));
		h.frames(5);
		h.key("Numpad0");
		std::thread::sleep(std::time::Duration::from_millis(300));
		h.frames(5);
		clean(&mut h);
		let r = h.view_rect().unwrap();
		let (w, _, rgb) = h.picture().unwrap();
		(r.top() as usize + 60..r.bottom() as usize - 60).flat_map(|y| rgb[(y * w + r.left() as usize + 60) * 3..(y * w + r.right() as usize - 60) * 3].to_vec()).collect::<Vec<u8>>()
	};
	let (a, b) = (seen(0.0), seen(-12.0));
	assert_eq!(a.len(), b.len());
	let other = a.iter().zip(&b).filter(|(a, b)| a.abs_diff(**b) > 24).count();
	assert!(other < a.len() / 2000, "{other} of {} are different", a.len());
}
