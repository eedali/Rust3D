//! The window driven like a person would, without opening one.
use egui::{Modifiers, PointerButton, Pos2};
use glam::Vec3;
use r3d_core::Registry;
use r3d_ui::headless::Headless;
use serde_json::json;
use std::sync::Arc;

fn window() -> Headless {
	r3d_nodes::init();
	r3d_geom::init();
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_geom::register(&mut r);
	r3d_render::register(&mut r);
	Headless::new(Arc::new(r), None, [1400.0, 900.0], 1.0).unwrap()
}
fn place(h: &mut Headless, name: &str) -> Vec3 {
	let d = &h.session().doc;
	let id = d.find::<r3d_core::Object>(name).expect("the object is there");
	d.objects.get(id).unwrap().location
}
fn over_view(h: &mut Headless) {
	let p = h.view().expect("a 3D view");
	h.point(p.x, p.y);
}

#[test]
fn every_workspace_draws() {
	let mut h = window();
	for w in h.workspaces() {
		assert!(h.workspace(&w));
		h.frames(2);
		assert_eq!(h.errors(), Vec::<String>::new(), "in {w}");
	}
	let (w, _, p) = h.picture().unwrap();
	assert_eq!(w, 1400);
	assert!(p.iter().any(|c| *c > 150), "text is drawn");
}
/// Whatever an editor shows, there is something to take it by, or it could never be moved from where it is.
#[test]
fn every_editor_can_be_taken_hold_of() {
	let mut h = window();
	for e in r3d_ui::editors::LIST {
		h.only(e.id, json!(null));
		h.frames(2);
		assert!(h.handle(e.id).is_some(), "{}", e.id);
	}
}
#[test]
fn an_editor_is_taken_out_and_put_back() {
	let mut h = window();
	let left = PointerButton::Primary;
	let was = h.places();
	assert!(was.contains("outliner+assets"), "{was}");
	let view = h.view_rect().unwrap();
	let float = |h: &mut Headless, to: Pos2| {
		h.hold(Modifiers::SHIFT);
		h.drag(h.handle("assets").unwrap(), to, left);
		h.hold(Modifiers::NONE);
		h.frames(3);
		assert!(h.places().ends_with("| assets"), "{}", h.places());
	};
	float(&mut h, view.center());
	let p = h.handle("assets").unwrap();
	assert!((p - view.center()).length() < 40.0, "its name stays under the mouse: {p}");
	// by its name onto the name of the place it came from
	h.drag(p, h.handle("outliner").unwrap(), left);
	assert_eq!(h.places().replace("assets+outliner", "outliner+assets"), was);
	// by the button in its strip, and by the menu of its name
	float(&mut h, view.center());
	assert!(h.click_text(egui_phosphor::regular::ARROW_SQUARE_IN));
	assert_eq!(h.places().replace("assets+outliner", "outliner+assets"), was);
	float(&mut h, view.center());
	let p = h.handle("assets").unwrap();
	h.point(p.x, p.y);
	h.button(PointerButton::Secondary, true);
	h.button(PointerButton::Secondary, false);
	h.frames(2);
	assert!(h.click_text("Put Back"));
	assert_eq!(h.places().replace("assets+outliner", "outliner+assets"), was);
	assert_eq!(h.errors(), Vec::<String>::new());
}
#[test]
fn a_place_with_one_editor_is_moved_by_its_name() {
	let mut h = window();
	let left = PointerButton::Primary;
	let view = h.view_rect().unwrap();
	let was = h.places();
	// Esc leaves everything as it was, and the scene hears nothing of it
	let p = h.handle("timeline").unwrap();
	h.point(p.x, p.y);
	h.button(left, true);
	(1..=5).for_each(|i| h.point(p.x, p.y - 60.0 * i as f32));
	assert!(h.text("Timeline").is_some() && h.text("On the Left").is_some(), "it is told what will happen: {:?}", h.written());
	h.key("Esc");
	h.button(left, false);
	h.frames(2);
	assert_eq!(h.places(), was);
	h.drag(p, view.left_center() + egui::vec2(30.0, 0.0), left);
	assert_ne!(h.places(), was);
	let (t, v) = (h.handle("timeline").unwrap(), h.view_rect().unwrap());
	assert!(t.x < v.left() && v.contains(view.right_center() - egui::vec2(20.0, 0.0)), "{t} {v}");
	// and once more from there
	h.drag(t, h.view_rect().unwrap().center(), left);
	assert!(h.places().contains("view3d+timeline"), "{}", h.places());
	// a click still opens the menu of the name
	let p = h.handle("properties").unwrap();
	h.click(p.x, p.y);
	h.frames(2);
	assert!(h.text("Show Here").is_some());
	assert_eq!(h.errors(), Vec::<String>::new());
}
/// Windows of two workspaces do not take each other's place.
#[test]
fn windows_stay_where_they_were_put() {
	let mut h = window();
	let left = PointerButton::Primary;
	let l = h.workspaces();
	let v = h.view_rect().unwrap();
	let spots = [v.min + egui::vec2(120.0, 120.0), v.center() + egui::vec2(60.0, 40.0)];
	let mut at = Vec::new();
	for (w, p) in l.iter().zip(spots) {
		h.workspace(w);
		h.hold(Modifiers::SHIFT);
		h.drag(h.handle("assets").unwrap(), p, left);
		h.hold(Modifiers::NONE);
		h.frames(3);
		at.push(h.handle("assets").unwrap());
	}
	let corner = |h: &Headless| h.text(egui_phosphor::regular::ARROW_SQUARE_IN).unwrap();
	let end = corner(&h);
	assert!((at[0] - at[1]).length() > 60.0, "{at:?}");
	for (w, p) in l.iter().zip(&at) {
		h.workspace(w);
		h.frames(3);
		assert!((h.handle("assets").unwrap() - *p).length() < 2.0, "{w}: {:?} {p}", h.handle("assets"));
	}
	assert!((corner(&h) - end).length() < 2.0, "as wide as before: {} {end}", corner(&h));
	// by its strip it moves and stays a window, over the view at least
	let (p, d) = (at[1] + egui::vec2(80.0, 0.0), egui::vec2(-90.0, -50.0));
	h.workspace(&l[1]);
	h.frames(2);
	h.drag(p, p + d, left);
	assert!(h.places().ends_with("| assets"));
	assert!((h.handle("assets").unwrap() - at[1] - d).length() < 3.0, "{:?} {:?}", h.handle("assets"), at[1] + d);
	// and over the name of another editor it goes in there
	let p = h.handle("assets").unwrap() + egui::vec2(80.0, 0.0);
	h.drag(p, h.handle("outliner").unwrap(), left);
	assert!(h.places().contains("outliner+assets"), "{}", h.places());
}
/// The page a window begins with goes away with the first thing one does, and leaves nothing to be saved.
#[test]
fn the_start_page() {
	let mut h = window();
	let there = |h: &Headless| h.text("Begin With").is_some();
	h.greet();
	assert!(there(&h) && h.text("Sculpture").is_some());
	h.key("Esc");
	assert!(!there(&h));
	h.greet();
	h.click(300.0, 850.0);
	h.frames(1);
	assert!(!there(&h), "a click beside it");
	h.greet();
	h.session().run("object.add_empty", json!({ "name": "P" })).unwrap();
	h.frames(1);
	assert!(!there(&h), "somebody has begun");
	h.session().run("file.new", json!({ "empty": true })).unwrap();
	h.greet();
	assert!(h.click_text("Sculpture"));
	h.frames(3);
	assert_eq!(h.errors(), Vec::<String>::new());
	assert!(!there(&h));
	assert_eq!(h.session().mode, r3d_core::Mode::Sculpt);
	place(&mut h, "Clay");
	assert!(!h.session().dirty(), "nothing is lost when it is closed now");
	h.greet();
	assert!(h.click_text("Empty File"));
	h.frames(2);
	assert_eq!((h.session().doc.objects.len(), h.session().mode), (0, r3d_core::Mode::Object));
}
/// The question about unsaved work is in the window. Nothing is lost before there is an answer.
#[test]
fn unsaved_work_is_asked_about() {
	let begin = || {
		let mut h = window();
		h.careful();
		h.session().run("object.add_empty", json!({ "name": "P" })).unwrap();
		h.frames(1);
		h
	};
	let asks = |h: &Headless| h.text("Save the changes first?").is_some();
	let kept = |h: &mut Headless| h.session().dirty() && h.session().doc.find::<r3d_core::Object>("P").is_some();
	let mut h = begin();
	for k in ["Ctrl+Q", "Ctrl+N"] {
		h.key(k);
		h.frames(3);
		assert!(asks(&h) && !h.gone() && kept(&mut h), "{k}");
		// keys are for the question now
		h.keys(&["A", "Delete"]);
		h.key("Esc");
		h.frames(1);
		assert!(!asks(&h) && !h.gone() && kept(&mut h), "{k}");
	}
	h.close();
	assert!(asks(&h) && !h.gone());
	h.close();
	assert!(asks(&h) && !h.gone(), "asking to close twice is no answer");
	assert!(h.click_text("Cancel"));
	assert!(!asks(&h) && !h.gone() && kept(&mut h));
	// no place for the file was chosen
	h.close();
	h.key("Enter");
	h.frames(3);
	assert!(!asks(&h) && !h.gone() && kept(&mut h));

	let dir = std::env::temp_dir().join(format!("r3d-unsaved-{}", std::process::id()));
	std::fs::create_dir_all(&dir).unwrap();
	let p = dir.join("kept.r3d");
	h.close();
	h.answer(std::slice::from_ref(&p));
	h.key("Enter");
	h.frames(3);
	assert!(h.gone() && !h.session().dirty());
	assert!(r3d_core::file::load(&p).unwrap().find::<r3d_core::Object>("P").is_some());

	// another file takes its place
	let mut h = begin();
	let none = |h: &mut Headless| h.session().doc.find::<r3d_core::Object>("P").is_none();
	h.session().run("object.add_empty", json!({ "name": "Q" })).unwrap();
	h.drop_files(std::slice::from_ref(&p), Pos2::new(700.0, 400.0));
	assert!(asks(&h) && kept(&mut h));
	assert!(h.click_text("Don't Save"));
	h.frames(2);
	assert!(!asks(&h) && !h.session().dirty() && h.session().path.as_ref() == Some(&p));
	h.session().run("object.add_empty", json!({ "name": "R" })).unwrap();
	h.key("Ctrl+N");
	h.frames(2);
	assert!(asks(&h));
	assert!(h.click_text("Don't Save"));
	h.frames(2);
	assert!(none(&mut h) && h.session().path.is_none());
	// nothing to lose, nothing to ask
	h.close();
	assert!(h.gone());
	std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn moves_with_keys() {
	let mut h = window();
	h.session().run("object.add_empty", json!({ "name": "P" })).unwrap();
	over_view(&mut h);
	h.keys(&["G", "X", "2", "Enter"]);
	assert_eq!(h.errors(), Vec::<String>::new());
	let p = place(&mut h, "P");
	assert!((p - Vec3::new(2.0, 0.0, 0.0)).length() < 1e-5, "{p}");
	h.keys(&["G", "Z", "Minus", "1", "Period", "5", "Enter"]);
	let p = place(&mut h, "P");
	assert!((p - Vec3::new(2.0, 0.0, -1.5)).length() < 1e-5, "{p}");
	h.key("Ctrl+Z");
	let p = place(&mut h, "P");
	assert!((p - Vec3::new(2.0, 0.0, 0.0)).length() < 1e-5, "one undo step for one move: {p}");
	h.keys(&["G", "Y", "5", "Esc"]);
	let p = place(&mut h, "P");
	assert!((p - Vec3::new(2.0, 0.0, 0.0)).length() < 1e-5, "Esc puts it back: {p}");
	h.key("Shift+Ctrl+Z");
	assert!((place(&mut h, "P").z + 1.5).abs() < 1e-5, "redo");
}
#[test]
fn turns_and_scales() {
	let mut h = window();
	h.session().run("object.add_empty", json!({ "name": "P" })).unwrap();
	over_view(&mut h);
	h.keys(&["R", "Z", "9", "0", "Enter"]);
	h.keys(&["S", "3", "Enter"]);
	let d = &h.session().doc;
	let o = d.objects.get(d.find::<r3d_core::Object>("P").unwrap()).unwrap();
	let m = o.basis();
	assert!((m.transform_vector3(Vec3::X) - Vec3::Y * 3.0).length() < 1e-4, "{m}");
}
#[test]
fn delete_and_select_all() {
	let mut h = window();
	for n in ["A", "B", "C"] {
		h.session().run("object.add_empty", json!({ "name": n })).unwrap();
	}
	over_view(&mut h);
	h.key("Alt+A");
	assert_eq!(h.session().doc.selected().len(), 0);
	h.key("A");
	assert_eq!(h.session().doc.selected().len(), 3);
	h.key("Delete");
	assert_eq!(h.session().doc.objects.len(), 0, "{:?}", h.errors());
}
#[test]
fn clicking_selects() {
	let mut h = window();
	h.session().run("object.add_empty", json!({ "name": "P" })).unwrap();
	over_view(&mut h);
	h.key("Alt+A");
	assert_eq!(h.session().doc.selected().len(), 0);
	let p = h.view().unwrap();
	h.key("Home");
	h.frames(30);
	h.click(p.x, p.y);
	h.frames(2);
	assert_eq!(h.session().doc.selected().len(), 1, "{:?}", h.errors());
}
#[test]
fn agents_work_in_the_window() {
	let mut h = window();
	let port = h.agents().expect("the bridge is open");
	let t = std::thread::spawn(move || {
		let mut c = r3d_mcp::client(Some(port)).unwrap();
		let mut ask = |m: &str, p| c.ask(&json!({ "jsonrpc": "2.0", "id": 1, "method": m, "params": p })).unwrap().unwrap();
		let i = ask("initialize", json!({ "protocolVersion": "2025-06-18" }));
		assert_eq!(i["result"]["serverInfo"]["name"], "rust3d");
		let r = ask("tools/call", json!({ "name": "command_run", "arguments": { "id": "object.add_empty", "params": { "name": "Agent", "location": [1, 2, 3] } } }));
		assert_eq!(r["result"]["isError"], false, "{r}");
		let r = ask("tools/call", json!({ "name": "property_get", "arguments": { "path": "objects/Agent/location" } }));
		assert!(r.to_string().contains("3"), "{r}");
	});
	let begin = std::time::Instant::now();
	while !t.is_finished() && begin.elapsed().as_secs() < 20 {
		h.frame(Vec::new());
		std::thread::sleep(std::time::Duration::from_millis(2));
	}
	t.join().unwrap();
	assert_eq!(place(&mut h, "Agent"), Vec3::new(1.0, 2.0, 3.0));
	over_view(&mut h);
	h.key("Ctrl+Z");
	assert_eq!(h.session().doc.objects.len(), 0, "what an agent did can be undone in the window");
}
#[test]
fn shift_d_copies_and_moves() {
	let mut h = window();
	h.session().run("object.add_empty", json!({ "name": "P" })).unwrap();
	over_view(&mut h);
	h.keys(&["Shift+D", "Y", "3", "Enter"]);
	assert_eq!(h.session().doc.objects.len(), 2, "{:?}", h.errors());
	let l: Vec<Vec3> = h.session().doc.objects.iter().map(|o| o.1.location).collect();
	assert!(l.contains(&Vec3::ZERO) && l.iter().any(|p| (*p - Vec3::Y * 3.0).length() < 1e-5), "{l:?}");
}
#[test]
fn search_runs_a_command() {
	let mut h = window();
	over_view(&mut h);
	h.key("F3");
	h.type_text("add empty");
	h.frames(3);
	h.key("Enter");
	h.frames(3);
	assert_eq!(h.session().doc.objects.len(), 1, "{:?}", h.errors());
}
#[test]
fn a_box_sets_the_render_region() {
	let mut h = window();
	h.session().run("object.add_camera", json!({ "name": "C" })).unwrap();
	h.session().run("prop.set", json!({ "path": "scene/camera", "value": "C" })).unwrap();
	over_view(&mut h);
	h.key("Ctrl+B");
	h.frames(2);
	let p = h.view().unwrap();
	h.point(p.x - 60.0, p.y - 40.0);
	h.button(egui::PointerButton::Primary, true);
	for i in 1..=4 {
		h.point(p.x - 60.0 + 30.0 * i as f32, p.y - 40.0 + 20.0 * i as f32);
	}
	h.button(egui::PointerButton::Primary, false);
	h.frames(2);
	let r = h.session().doc.active_scene().render.clone();
	assert!(r.use_region, "{:?}", h.errors());
	assert!((r.region.x + r.region.z * 0.5 - 0.5).abs() < 0.01 && (r.region.y + r.region.w * 0.5 - 0.5).abs() < 0.01, "round the middle: {}", r.region);
	assert!(r.region.z > 0.05 && r.region.z < 0.5);
	over_view(&mut h);
	h.key("Ctrl+Alt+B");
	assert!(!h.session().doc.active_scene().render.use_region);
}
/// One sample per pixel is all grain; what the view shows while it turns is not.
#[test]
fn a_rendered_view_is_quiet_while_it_turns() {
	let mut h = window();
	for (id, p) in [
		("object.add_mesh", json!({ "kind": "plane", "size": 12 })),
		("object.add_mesh", json!({ "kind": "uv_sphere", "size": 2, "location": [-1.2, 0, 1], "shade": "smooth" })),
		("object.add_mesh", json!({ "kind": "cube", "size": 1.4, "location": [1.4, 0.8, 0.7], "rotation": [0, 0, 30] })),
		("object.add_light", json!({ "kind": "area", "location": [3, -3, 5], "look_at": [0, 0, 0], "power": 500, "size": [1.5, 1.5] })),
		("object.select", json!({ "action": "none" })),
	] {
		h.session().run(id, p).unwrap();
	}
	h.shading("Rendered");
	let c = h.view().unwrap();
	let grain = |h: &mut Headless, name: &str| {
		let (w, _, p) = h.picture().unwrap();
		if let Ok(d) = std::env::var("R3D_PICTURES") {
			std::fs::write(std::path::Path::new(&d).join(name), [format!("P7\nWIDTH {w}\nHEIGHT {}\nDEPTH 3\nMAXVAL 255\nTUPLTYPE RGB\nENDHDR\n", p.len() / 3 / w).as_bytes(), &p].concat()).unwrap();
		}
		let at = |x: usize, y: usize| p[(y * w + x) * 3 + 1] as i32;
		let mut l: Vec<i32> = (c.y as usize - 90..c.y as usize + 90).flat_map(|y| (c.x as usize - 90..c.x as usize + 90).map(move |x| (x, y))).map(|(x, y)| (2 * at(x, y) - at(x - 1, y) - at(x + 1, y)).abs()).collect();
		l.sort();
		// edges are few, grain is everywhere
		l[..l.len() * 9 / 10].iter().sum::<i32>() as f32 / (l.len() * 9 / 10) as f32
	};
	let still = grain(&mut h, "view_still.pam");
	h.point(c.x, c.y);
	h.button(egui::PointerButton::Middle, true);
	for i in 1..=30 {
		h.point(c.x + i as f32 * 3.0, c.y);
	}
	let turning = grain(&mut h, "view_turning.pam");
	h.button(egui::PointerButton::Middle, false);
	assert_eq!(h.errors(), Vec::<String>::new());
	eprintln!("grain: still {still:.2}, turning {turning:.2}");
	assert!(turning < still * 1.5 + 0.5, "still {still:.2}, turning {turning:.2}");
}
/// With the option on, Alt and the right button show what the middle button shows, in every kind of view; without it they
/// leave the view alone.
#[test]
fn alt_and_the_right_button_move_views() {
	use egui::{Modifiers, PointerButton};
	for kind in ["view3d", "uv"] {
		for with in [Modifiers::NONE, Modifiers::SHIFT] {
			let picture = |b: Option<(PointerButton, Modifiers, bool)>| {
				let mut h = window();
				h.start_scene();
				h.only(kind, json!(null));
				if let Some((b, m, on)) = b {
					h.alt_right(on);
					h.hold(m);
					h.point(700.0, 450.0);
					h.button(b, true);
					(1..=10).for_each(|i| h.point(700.0 + 9.0 * i as f32, 450.0 + 5.0 * i as f32));
					h.button(b, false);
					h.hold(Modifiers::NONE);
				}
				// away from everything that lights up
				h.point(2.0, 898.0);
				h.frames(30);
				assert_eq!(h.errors(), Vec::<String>::new());
				h.picture().unwrap().2
			};
			let still = picture(None);
			let middle = picture(Some((PointerButton::Middle, with, false)));
			let moved = still.iter().zip(&middle).filter(|p| p.0 != p.1).count();
			assert!(moved > 1000, "{kind}: the middle button moves nothing, {moved}");
			assert!(middle == picture(Some((PointerButton::Secondary, with | Modifiers::ALT, true))), "{kind}, {with:?}: not the same as the middle button");
			if with == Modifiers::NONE {
				assert!(middle != picture(Some((PointerButton::Secondary, Modifiers::ALT, false))), "{kind}: moves although it is switched off");
			}
		}
	}
}
