//! The compositor in the window: over the rendered view, as the Viewer, and bakes that run beside it.
use r3d_core::Registry;
use r3d_ui::headless::Headless;
use serde_json::{Value as Json, json};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn window() -> Headless {
	r3d_nodes::init();
	r3d_geom::init();
	r3d_rig::init();
	r3d_paint::init();
	r3d_comp::comp::init();
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_render::register(&mut r);
	r3d_geom::register(&mut r);
	r3d_nodes::register(&mut r);
	r3d_rig::register(&mut r);
	r3d_paint::register(&mut r);
	r3d_comp::comp::register(&mut r);
	let mut h = Headless::new(Arc::new(r), None, [1400.0, 900.0], 1.0).unwrap();
	h.start_scene();
	h
}
fn run(h: &mut Headless, id: &str, p: Json) -> Json {
	h.session().run(id, p).unwrap_or_else(|e| panic!("{id}: {e:#}"))
}
fn at(h: &mut Headless, x: f32, y: f32) -> [u8; 3] {
	let (w, _, p) = h.picture().unwrap();
	let i = (y as usize * w + x as usize) * 3;
	[p[i], p[i + 1], p[i + 2]]
}
/// Wait until the middle of the view looks like this.
fn until(h: &mut Headless, x: f32, y: f32, f: impl Fn([u8; 3]) -> bool) -> [u8; 3] {
	let t = Instant::now();
	loop {
		h.frames(4);
		let c = at(h, x, y);
		if f(c) || t.elapsed() > Duration::from_secs(20) {
			return c;
		}
		std::thread::sleep(Duration::from_millis(30));
	}
}

#[test]
fn over_the_rendered_view() {
	if !r3d_gpu::Gpu::shared().is_ok_and(|g| g.ray) {
		return;
	}
	let mut h = window();
	run(&mut h, "prop.set", json!({"path": "scene/grade/view", "value": "standard"}));
	run(&mut h, "comp.setup", json!({}));
	// everything the camera sees in pure green
	run(&mut h, "node.build", json!({"tree": "scene", "nodes": {"paint": ["mix", {"blend": "mix", "Fac": 1.0, "A": "@Render Layers.Image", "B": [0.0, 1.0, 0.0]}]}}));
	run(&mut h, "node.link", json!({"tree": "scene", "from": "paint.Result", "to": "Composite.Image"}));
	let p = h.view().unwrap();
	h.point(p.x, p.y);
	h.shading("Rendered");
	let green = |c: [u8; 3]| c[1] > 240 && c[0] < 15 && c[2] < 15;
	// not through the camera: the picture stays as it is
	let c = until(&mut h, p.x, p.y, |c| c != [0; 3]);
	assert!(!green(c), "{c:?}");
	h.key("Numpad0");
	// beside the axes of the cube
	let p = p + egui::vec2(40.0, 25.0);
	let c = until(&mut h, p.x, p.y, green);
	assert!(green(c), "through the camera: {c:?} {:?}", h.errors());
	// a pass that the graph asks for: how far away things are, 1/1000 of it
	run(&mut h, "node.build", json!({"tree": "scene", "nodes": {"far": ["math", {"operation": "multiply", "A": "@Render Layers.Depth", "B": 0.02}]}}));
	run(&mut h, "node.link", json!({"tree": "scene", "from": "far.Value", "to": "Composite.Image"}));
	let grey = |c: [u8; 3]| c[0] > 60 && c[0] < 240 && c[0].abs_diff(c[1]) < 6 && c[1].abs_diff(c[2]) < 6;
	let c = until(&mut h, p.x, p.y, grey);
	assert!(grey(c), "depth: {c:?}");
	assert_eq!(h.errors(), Vec::<String>::new());
}
#[test]
fn the_viewer_in_the_image_editor() {
	let mut h = window();
	run(&mut h, "prop.set", json!({"path": "scene/grade/view", "value": "standard"}));
	run(&mut h, "node.build", json!({"tree": "scene", "clear": true, "nodes": {
		"red": ["mix", {"Fac": 0.0, "A": [1.0, 0.0, 0.0], "B": [0.0, 0.0, 1.0]}],
		"look": ["image_viewer", {"Image": "@red.Result"}],
	}}));
	let r = h.image("@viewer").expect("the picture is shown");
	h.frames(3);
	let c = at(&mut h, r.center().x, r.center().y);
	assert!(c[0] > 240 && c[2] < 15, "{c:?}");
	run(&mut h, "node.set", json!({"tree": "scene", "node": "red", "set": {"Fac": 1.0}}));
	h.frames(3);
	let c = at(&mut h, r.center().x, r.center().y);
	assert!(c[2] > 240 && c[0] < 15, "it follows the graph: {c:?}");
	assert_eq!(h.errors(), Vec::<String>::new());
}
/// The window goes on while light is baked, and one step undoes it all.
#[test]
fn bakes_beside_the_window() {
	if !r3d_gpu::Gpu::shared().is_ok_and(|g| g.ray) {
		return;
	}
	let mut h = window();
	run(&mut h, "object.select", json!({"objects": ["Cube"]}));
	let images = h.session().doc.images.len();
	let r = run(&mut h, "bake.run", json!({"what": "combined", "samples": 16, "width": 64}));
	assert!(r["job"].is_number(), "{r}");
	assert_eq!(h.session().doc.images.len(), images, "nothing in the scene yet");
	let t = Instant::now();
	while h.session().doc.images.len() == images {
		assert!(t.elapsed() < Duration::from_secs(60), "{:?}", h.errors());
		h.frames(2);
		std::thread::sleep(Duration::from_millis(20));
	}
	assert_eq!(h.errors(), Vec::<String>::new());
	h.key("Ctrl+Z");
	assert_eq!(h.session().doc.images.len(), images, "one step back");
	// stopped before it is done
	let r = run(&mut h, "bake.run", json!({"what": "combined", "samples": 4096, "width": 1024}));
	run(&mut h, "render.stop", json!({"job": r["job"]}));
	let t = Instant::now();
	while h.session().ext::<r3d_render::Studio>().running().next().is_some() {
		assert!(t.elapsed() < Duration::from_secs(60));
		std::thread::sleep(Duration::from_millis(20));
	}
	h.frames(4);
	assert_eq!(h.session().doc.images.len(), images);
}
/// Small pictures over the nodes, warnings at them, and the Viewer behind the canvas that zooms and moves.
#[test]
fn seen_in_the_node_editor() {
	let mut h = window();
	run(&mut h, "prop.set", json!({"path": "scene/grade/view", "value": "standard"}));
	run(&mut h, "node.build", json!({"tree": "scene", "clear": true, "nodes": {
		"red": ["mix", {"Fac": 0.0, "A": [1.0, 0.0, 0.0], "B": [0.0, 0.0, 1.0]}],
		"file": ["image", {"file": "//nobody.png"}],
		"both": ["mix", {"Fac": 0.0, "A": "@red.Result", "B": "@file.Image"}],
		"look": ["image_viewer", {"Image": "@red.Result"}],
	}}));
	h.only("compositor", json!({"back": true, "small": true}));
	h.frames(6);
	let p = h.place("red").unwrap();
	let c = until(&mut h, p.x, p.y - 22.0, |c| c[0] > 240 && c[2] < 15);
	assert!(c[0] > 240 && c[2] < 15, "over the node: {c:?}");
	let edge = |h: &mut Headless| at(h, 700.0, 140.0);
	assert!(edge(&mut h)[0] > 240, "behind the canvas: {:?}", edge(&mut h));
	run(&mut h, "node.set", json!({"tree": "scene", "node": "red", "set": {"Fac": 1.0}}));
	h.frames(4);
	let c = until(&mut h, p.x, p.y - 22.0, |c| c[2] > 240 && c[0] < 15);
	assert!(c[2] > 240 && c[0] < 15, "it follows the graph: {c:?}");
	assert!(edge(&mut h)[2] > 240);
	assert!(!h.texts("Not loaded").is_empty() || h.errors().is_empty());
	// smaller, then away
	h.point(700.0, 140.0);
	(0..8).for_each(|_| h.key("V"));
	h.frames(2);
	assert!(edge(&mut h)[2] < 60, "{:?}", edge(&mut h));
	h.key("Alt+Home");
	h.frames(2);
	assert!(edge(&mut h)[2] > 240);
	// what is looked at with Ctrl+Shift goes to the Viewer, also from inside a group
	run(&mut h, "node.group", json!({"tree": "scene", "nodes": ["red"], "name": "Inner"}));
	let r = run(&mut h, "node.preview", json!({"tree": "scene", "node": "Inner/red"}));
	assert!(r["viewer"].is_string(), "{r}");
}
