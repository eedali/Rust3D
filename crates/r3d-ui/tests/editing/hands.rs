//! What hands do without thinking: the shortcuts people know from other programs do the same here.
use super::*;

fn begin() -> Headless {
	let mut h = window();
	h.start_scene();
	let p = h.view().unwrap();
	h.point(p.x, p.y);
	h
}
fn cube(h: &mut Headless) -> Object {
	let id = h.session().doc.find::<Object>("Cube").unwrap();
	h.session().doc.objects.get(id).unwrap().clone()
}
fn names(h: &mut Headless) -> Vec<String> {
	let mut l: Vec<String> = h.session().doc.objects.iter().map(|o| o.1.name.clone()).collect();
	l.sort();
	l
}
/// The last commands and what was in the way.
fn said(h: &mut Headless) -> (Vec<String>, Vec<String>) {
	let l = h.session().log.iter().rev().take(4).map(|l| format!("{} {} {:?}", l.id, l.params, l.error)).collect();
	(l, h.errors())
}
/// A key, and an entry of the menu that comes.
fn pick(h: &mut Headless, k: &str, entry: &str) {
	h.key(k);
	h.frames(2);
	if let Ok(p) = std::env::var("PICTURES") {
		h.frames(10);
		let (w, y, rgb) = h.picture().unwrap();
		r3d_render::studio::save_rgb(&std::path::Path::new(&p).join(format!("{k}.png")), w, y, &rgb, r3d_core::FileFormat::Png).unwrap();
		h.frames(1);
		println!("{k}: {:?} {:?}", h.texts(entry), h.pointer());
	}
	assert!(h.click_text(entry), "{k}: no '{entry}' in the menu");
	clean(h);
}

#[test]
fn moving_turning_and_scaling() {
	let mut h = begin();
	h.keys(&["G", "X", "2", "Enter"]);
	assert_eq!(cube(&mut h).location, Vec3::new(2.0, 0.0, 0.0));
	h.keys(&["Alt+G"]);
	assert_eq!(cube(&mut h).location, Vec3::ZERO);
	h.keys(&["R", "Z", "4", "5", "Enter"]);
	assert!((cube(&mut h).rotation_euler.z.to_degrees() - 45.0).abs() < 1e-3);
	h.keys(&["Alt+R", "S", "Z", "2", "Enter"]);
	assert!(cube(&mut h).scale.abs_diff_eq(Vec3::new(1.0, 1.0, 2.0), 1e-5));
	pick(&mut h, "Ctrl+A", "Scale");
	assert_eq!(cube(&mut h).scale, Vec3::ONE);
	// two axes at once, and a way back
	h.keys(&["G", "Shift+Z", "1", "Esc"]);
	assert_eq!(cube(&mut h).location, Vec3::ZERO);
	h.keys(&["G", "Z", "3", "Enter", "Ctrl+Z"]);
	assert_eq!(cube(&mut h).location, Vec3::ZERO);
	h.keys(&["Ctrl+Shift+Z"]);
	assert_eq!(cube(&mut h).location.z, 3.0);
	h.keys(&["Shift+R"]);
	assert_eq!(cube(&mut h).location.z, 6.0);
	clean(&mut h);
}

#[test]
fn copies_parents_and_collections() {
	let mut h = begin();
	h.keys(&["Shift+D", "X", "4", "Enter"]);
	let l = names(&mut h);
	assert!(l.contains(&"Cube.001".to_string()), "{l:?}");
	h.keys(&["Alt+D", "Y", "4", "Enter"]);
	let data = |h: &mut Headless, n: &str| { let id = h.session().doc.find::<Object>(n).unwrap(); h.session().doc.objects.get(id).unwrap().data };
	assert_eq!(data(&mut h, "Cube.002"), data(&mut h, "Cube.001"));
	assert_ne!(data(&mut h, "Cube"), data(&mut h, "Cube.001"));
	pick(&mut h, "U", "Object & Data");
	assert_ne!(data(&mut h, "Cube.002"), data(&mut h, "Cube.001"));
	// the last one chosen is the parent
	run(&mut h, "object.select", json!({ "objects": ["Cube.001", "Cube"] }));
	run(&mut h, "object.set_active", json!({ "objects": ["Cube"] }));
	h.frames(2);
	pick(&mut h, "Ctrl+P", "Object");
	let kid = |h: &mut Headless| { let id = h.session().doc.find::<Object>("Cube.001").unwrap(); h.session().doc.objects.get(id).unwrap().parent };
	let own = h.session().doc.find::<Object>("Cube").unwrap();
	assert_eq!(kid(&mut h), own, "{:?}", said(&mut h));
	pick(&mut h, "Shift+G", "Immediate Children");
	assert_eq!(h.session().doc.selected().len(), 1);
	pick(&mut h, "Alt+P", "Clear and Keep Transformation");
	assert_ne!(kid(&mut h), own);
	pick(&mut h, "M", "New Collection");
	let one = h.session().doc.find::<Object>("Cube.001").unwrap();
	let homes: Vec<Vec<r3d_core::Id<Object>>> = h.session().doc.collections.iter().filter(|c| c.1.objects.contains(&one)).map(|c| c.1.objects.clone()).collect();
	assert_eq!(homes, [vec![one]], "{:?}", said(&mut h));
	// hide the others, and everything back
	h.keys(&["Shift+H"]);
	let hidden = |h: &mut Headless| h.session().doc.objects.iter().filter(|o| o.1.hide_viewport).count();
	assert!(hidden(&mut h) >= 2);
	h.keys(&["Alt+H", "A", "Ctrl+J"]);
	assert_eq!(hidden(&mut h), 0);
	h.keys(&["Ctrl+Z"]);
	run(&mut h, "object.select", json!({ "objects": ["Cube", "Cube.*"] }));
	run(&mut h, "object.set_active", json!({ "objects": ["Cube"] }));
	h.keys(&["Ctrl+J"]);
	assert_eq!(names(&mut h).iter().filter(|n| n.starts_with("Cube")).count(), 1);
	h.keys(&["Ctrl+2"]);
	assert_eq!(cube(&mut h).modifiers.last().unwrap().kind, "subdivision");
	h.keys(&["X"]);
	assert!(!names(&mut h).contains(&"Cube".to_string()));
	clean(&mut h);
}

#[test]
fn views_and_panels() {
	let mut h = begin();
	run(&mut h, "object.add_mesh", json!({ "kind": "cube", "name": "Far", "location": [9, 0, 0] }));
	// only the selected one, close up, and back
	let from = |h: &Headless| h.see(Vec3::ZERO);
	h.keys(&["Numpad/"]);
	std::thread::sleep(std::time::Duration::from_millis(250));
	h.frames(4);
	assert!(h.text("Local View  (Numpad /)").is_some());
	h.keys(&["A"]);
	h.keys(&["Numpad/"]);
	h.frames(3);
	assert!(h.text("Local View  (Numpad /)").is_none());
	let a = from(&h);
	h.keys(&["Numpad1"]);
	std::thread::sleep(std::time::Duration::from_millis(250));
	h.frames(4);
	assert_ne!(from(&h), a);
	// nearer and further from the number block
	let far = |h: &Headless| h.see(Vec3::X).unwrap().distance(h.see(Vec3::ZERO).unwrap());
	let b = far(&h);
	h.keys(&["NumpadAdd"]);
	std::thread::sleep(std::time::Duration::from_millis(250));
	h.frames(4);
	assert!(far(&h) > b * 1.1);
	// the settings of the last command
	h.keys(&["Shift+A"]);
	h.frames(2);
	assert!(h.words().iter().any(|w| w.0.starts_with("Mesh")));
	h.keys(&["Esc", "Esc"]);
	h.keys(&["G", "Z", "1", "Enter"]);
	assert!(h.field("translate").is_none());
	h.keys(&["F9"]);
	h.frames(20);
	assert!(h.field("translate").is_some());
	h.keys(&["F9"]);
	// one editor fills the window
	let small = h.view_rect().unwrap();
	h.keys(&["Ctrl+Space"]);
	h.frames(2);
	assert!(h.view_rect().unwrap().area() > small.area() * 1.2);
	h.keys(&["Ctrl+Space"]);
	h.frames(2);
	assert_eq!(h.view_rect(), Some(small));
	// panels at the sides
	for k in ["N", "T"] {
		let n = h.buttons().len();
		h.key(k);
		h.frames(20);
		assert_ne!(h.buttons().len(), n, "{k}");
		h.key(k);
	}
	h.session().doc.active_scene_mut().cursor.location = Vec3::ONE;
	h.keys(&["Shift+C"]);
	assert_eq!(h.session().doc.active_scene().cursor.location, Vec3::ZERO);
	clean(&mut h);
}

#[test]
fn faces_edges_and_corners() {
	let mut h = begin();
	h.keys(&["Tab", "3", "A", "Alt+A"]);
	let count = |h: &mut Headless| { let m = h.session().active_mesh().unwrap().1; let m = h.session().doc.meshes.get(m).unwrap(); (m.verts(), m.faces()) };
	run(&mut h, "mesh.select", json!({ "faces": [5] }));
	h.keys(&["E", "1", "Enter"]);
	assert_eq!(count(&mut h), (12, 10));
	h.keys(&["I", ".", "2", "Enter"]);
	assert_eq!(count(&mut h), (16, 14));
	pick(&mut h, "X", "Faces");
	assert_eq!(count(&mut h).1, 13);
	h.keys(&["Ctrl+Z", "2", "A", "Ctrl+B", ".", "1", "Enter"]);
	assert!(count(&mut h).1 > 20, "{:?} {:?}", count(&mut h), said(&mut h));
	h.keys(&["Ctrl+Z", "1", "A"]);
	pick(&mut h, "M", "At Center");
	assert_eq!(count(&mut h).0, 1);
	h.keys(&["Ctrl+Z", "Ctrl+Z", "Tab"]);
	assert_eq!(h.session().mode, r3d_core::Mode::Object);
	clean(&mut h);
}
#[test]
fn every_key_of_the_registry_is_understood() {
	for c in registry().iter() {
		for k in &c.keys {
			let k = k.split_once(':').filter(|(a, b)| !b.is_empty() && !a.contains('+')).map_or(*k, |x| x.1);
			assert!(r3d_ui::keys::parse(k).is_some() || r3d_ui::keys::mouse(k).is_some(), "{}: {k}", c.id);
		}
	}
}

/// What a key brings: a menu or a tool that shows a text, or a command that has run (`!id`).
#[test]
fn keys_people_know() {
	let object = [
		("Shift+S", "Cursor to World Origin"), ("Z", "Wireframe"), (".", "Median Point"), (",", "Global"), ("Ctrl+Tab", "Weight Paint"), ("Ctrl+M", "X"), ("Ctrl+L", "Link Object Data"),
		("Shift+L", "Object Data"), ("K", "Location & Rotation"), ("Shift+A", "Armature"), ("F2", "Rename"), ("Shift+M", "New Collection"), ("Q", "Quick Favorites"), ("Shift+O", "Inverse Square"), ("`", "Selected"),
		("I", "!anim.insert_key"), ("H", "!object.hide"), ("Alt+H", "!object.show"), ("Ctrl+I", "!object.select"), ("Ctrl+C", "!object.copy"), ("Delete", "!object.delete"),
	];
	let edit = [
		("Ctrl+R", "Cuts"), ("K", "Knife"), ("Ctrl+E", "Bridge"), ("Ctrl+F", "Grid Fill"), ("Ctrl+V", "Extrude"), ("Alt+E", "Extrude Faces Along Normals"), ("Alt+N", "Flip"), ("U", "Smart UV Project"),
		("P", "By Loose Parts"), ("Alt+M", "Faces by Edges"), ("Shift+G", "Adjacent Faces"), ("M", "At Center"), ("X", "Limited Dissolve"), ("Ctrl+G", "Assign to New Group"),
		("F", "!mesh.make_face"), ("Ctrl+T", "!mesh.triangulate"), ("Alt+J", "!mesh.tris_to_quads"), ("Shift+N", "!mesh.recalc_normals"), ("Ctrl+NumpadAdd", "!mesh.select_more"), ("Ctrl+NumpadSubtract", "!mesh.select_less"),
		("H", "!mesh.hide"), ("Alt+H", "!mesh.reveal"), ("Shift+D", "!mesh.duplicate"), ("Alt+S", "!mesh.shrink_fatten"), ("Shift+E", "!mesh.crease"), ("Ctrl+B", "!mesh.bevel"), ("Ctrl+Shift+B", "!mesh.bevel"), ("Y", "!mesh.split"), ("V", "!mesh.rip"), ("J", "!mesh.connect"),
	];
	let mut bad = Vec::new();
	for (l, tab) in [(&object[..], false), (&edit[..], true)] {
		for (k, want) in l {
			let mut h = begin();
			if tab {
				h.keys(&["Tab", "1", "A"]);
				if let Some(v) = [("J", vec![0, 3]), ("V", vec![0]), ("F", vec![0, 3, 6])].into_iter().find(|v| v.0 == *k) {
					run(&mut h, "mesh.select", json!({ "verts": v.1 }));
				}
				if *k == "Ctrl+R" {
					let p = at(&h, 1.0, 0.0, 0.0);
					h.point(p.x, p.y);
				}
			}
			let before: Vec<String> = h.words().into_iter().map(|w| w.0).collect();
			let done = h.session().log.len();
			h.key(k);
			h.frames(4);
			match want.strip_prefix('!') {
				None => {
					let new: Vec<String> = h.words().into_iter().map(|w| w.0).filter(|w| !before.contains(w)).collect();
					if !new.iter().any(|w| w.contains(want)) {
						bad.push(format!("{k}: no '{want}' in {new:?}"));
					}
				}
				Some(id) => {
					h.point(700.0, 400.0);
					h.keys(&["Enter"]);
					let l: Vec<String> = h.session().log[done..].iter().map(|l| format!("{}{}", l.id, l.error.as_ref().map_or(String::new(), |e| format!(" ({e})")))).collect();
					if !l.iter().any(|x| x == id) {
						bad.push(format!("{k}: not {id} but {l:?} {:?}", h.errors()));
					}
				}
			}
		}
	}
	assert!(bad.is_empty(), "{}", bad.join("\n"));
}
