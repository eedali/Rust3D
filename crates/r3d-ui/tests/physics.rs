//! The Physics tab with the mouse, and a window that stays usable while frames are worked out.
use r3d_core::{Object, Registry};
use r3d_ui::headless::Headless;
use serde_json::{Value as Json, json};
use std::time::{Duration, Instant};

fn window() -> Headless {
	r3d_nodes::init();
	r3d_geom::init();
	r3d_sim::init();
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_render::register(&mut r);
	r3d_geom::register(&mut r);
	r3d_sim::register(&mut r);
	Headless::new(std::sync::Arc::new(r), None, [1500.0, 950.0], 1.0).unwrap()
}
fn run(h: &mut Headless, id: &str, p: Json) -> Json {
	h.session().run(id, p).unwrap_or_else(|e| panic!("{id}: {e:#}"))
}
#[track_caller]
fn hit(h: &mut Headless, name: &str) {
	let p = h.spot(name).unwrap_or_else(|| panic!("no {name} on the screen"));
	h.click(p.x, p.y);
	h.frames(3);
}
fn kinds(h: &mut Headless, name: &str) -> Vec<String> {
	let o = h.session().doc.find::<Object>(name).unwrap();
	let o = h.session().doc.objects.get(o).unwrap();
	o.physics.iter().chain(o.modifiers.iter()).map(|m| m.kind.clone()).collect()
}

#[test]
fn physics_come_and_go_with_a_click() {
	let mut h = window();
	run(&mut h, "object.add_mesh", json!({ "kind": "cube", "name": "A" }));
	h.properties("physics");
	for k in ["rigid_body", "collision", "force", "flow", "brush", "joint", "cloth", "fluid", "particles", "hair_growth", "ocean", "dynamic_paint", "soft_body"] {
		hit(&mut h, &format!("physics {k}"));
		assert_eq!(kinds(&mut h, "A"), [k], "{:?}", h.errors());
		// its settings and its marks are drawn
		h.frames(2);
		hit(&mut h, &format!("physics {k}"));
		assert!(kinds(&mut h, "A").is_empty(), "{k} is off again");
	}
	assert_eq!(h.errors(), Vec::<String>::new());
}

#[test]
fn the_window_does_not_wait_for_a_simulation() {
	let mut h = window();
	run(&mut h, "object.add_mesh", json!({ "kind": "uv_sphere", "name": "Ball", "radius": 0.5 }));
	run(&mut h, "physics.add", json!({ "objects": ["Ball"], "kind": "collision" }));
	run(&mut h, "object.add_mesh", json!({ "kind": "grid", "name": "Sheet", "size": 2.0, "segments": 60, "rings": 60, "location": [0, 0, 0.7] }));
	run(&mut h, "physics.add", json!({ "objects": ["Sheet"], "kind": "cloth" }));
	h.properties("physics");
	h.frames(5);
	h.patience(5);
	let t = Instant::now();
	run(&mut h, "prop.set", json!({ "path": "scene/frame", "value": 60 }));
	h.frame(Vec::new());
	let first = t.elapsed();
	assert!(h.late(), "60 frames of cloth are not there at once");
	// other work goes on meanwhile
	run(&mut h, "object.transform", json!({ "objects": ["Ball"], "translate": [0, 0, 0] }));
	let begin = Instant::now();
	while h.late() {
		h.frame(Vec::new());
		std::thread::sleep(Duration::from_millis(5));
		assert!(begin.elapsed() < Duration::from_secs(100), "never done");
	}
	println!("the first picture took {first:?}, the right one {:?}", begin.elapsed());
	// and now it is what a picture would show
	h.patience(0);
	let l = run(&mut h, "sim.status", json!({}));
	assert_eq!(l["simulations"][0]["frames"], "1-60", "{l}");
	assert_eq!(h.errors(), Vec::<String>::new());
}

#[test]
fn a_bake_runs_beside_the_window() {
	let mut h = window();
	run(&mut h, "object.add_mesh", json!({ "kind": "plane", "name": "Floor", "size": 10.0 }));
	run(&mut h, "physics.add", json!({ "objects": ["Floor"], "kind": "rigid_body", "params": { "type": "passive" } }));
	run(&mut h, "object.add_mesh", json!({ "kind": "cube", "name": "Box", "location": [0, 0, 3] }));
	run(&mut h, "physics.add", json!({ "objects": ["Box"], "kind": "rigid_body" }));
	h.properties("physics");
	let dir = std::env::temp_dir().join(format!("r3d-ui-bake-{}", std::process::id()));
	run(&mut h, "sim.bake", json!({ "frames": "1-40", "folder": dir, "wait": false }));
	let begin = Instant::now();
	loop {
		h.frames(2);
		let l = run(&mut h, "sim.status", json!({}));
		if l["simulations"][0]["baked"].as_str().is_some_and(|b| !b.is_empty()) {
			break;
		}
		assert!(begin.elapsed() < Duration::from_secs(60), "{l}");
		std::thread::sleep(Duration::from_millis(5));
	}
	h.frames(2);
	let _ = std::fs::remove_dir_all(dir);
	assert_eq!(h.errors(), Vec::<String>::new());
}
