use super::*;
use glam::Vec2 as V2;

fn sheet(h: &Headless, u: f32, v: f32) -> Pos2 {
	h.sheet(u, v).expect("the UV editor")
}
fn uvs(h: &mut Headless) -> Vec<V2> {
	h.session().doc.meshes.iter().next().unwrap().1.uvs().unwrap().to_vec()
}
/// Selected corners; without marks it is all of them.
fn on(h: &mut Headless) -> usize {
	let m = h.session().doc.meshes.iter().next().unwrap().1;
	m.bools(attr::SEL_UV).map_or(m.corners(), |b| b.iter().filter(|x| **x != 0).count())
}
/// A plane whose corners are the corners of the picture, in edit mode with everything selected.
fn plane(n: u32) -> Headless {
	let mut h = window();
	assert!(h.workspace("UV Editing"));
	run(&mut h, "object.add_mesh", json!({ "kind": "grid", "size": 2.0, "segments": n, "rings": n }));
	run(&mut h, "mode.set", json!({ "mode": "edit" }));
	run(&mut h, "mesh.select_all", json!({}));
	h.frames(3);
	let p = sheet(&h, 0.5, 0.5);
	point(&mut h, p);
	h.key("Alt+A");
	h
}

#[test]
fn points_are_picked_and_moved() {
	let mut h = plane(2);
	h.key("1");
	let p = sheet(&h, 1.0, 1.0);
	click(&mut h, p);
	assert_eq!(on(&mut h), 1, "one corner of one face lies there");
	h.keys(&["G", "Minus", "Period", "2", "5", "Enter"]);
	let l = uvs(&mut h);
	assert_eq!(l.iter().filter(|p| p.distance(V2::new(0.75, 1.0)) < 1e-4).count(), 1, "{l:?}");
	h.key("Ctrl+Z");
	// the middle is shared by four faces
	let p = sheet(&h, 0.5, 0.5);
	click(&mut h, p);
	assert_eq!(on(&mut h), 4);
	let to = sheet(&h, 0.7, 0.6);
	h.key("G");
	point(&mut h, to);
	click(&mut h, to);
	let l = uvs(&mut h);
	assert_eq!(l.iter().filter(|p| p.distance(V2::new(0.7, 0.6)) < 0.01).count(), 4, "{l:?}");
	h.key("Ctrl+Z");
	// a box, then smaller by half round the middle of it
	h.key("Alt+A");
	h.key("B");
	let (a, b) = (sheet(&h, 0.3, 1.1), sheet(&h, 1.1, 0.3));
	h.drag(a, b, LEFT);
	assert_eq!(on(&mut h), 9, "four points of the upper right");
	let p = sheet(&h, 0.5, 0.5);
	point(&mut h, p);
	h.keys(&["S", "Period", "5", "Enter"]);
	let l = uvs(&mut h);
	assert_eq!(l.iter().filter(|p| p.distance(V2::new(0.875, 0.875)) < 1e-4).count(), 1, "{l:?}");
	h.key("A");
	h.keys(&["R", "9", "0", "Enter"]);
	clean(&mut h);
}
#[test]
fn faces_islands_and_the_mesh() {
	let mut h = plane(2);
	h.key("3");
	let p = sheet(&h, 0.25, 0.25);
	click(&mut h, p);
	assert_eq!(on(&mut h), 9, "with the corners of its neighbours in the same places");
	h.key("4");
	click(&mut h, p);
	assert_eq!(on(&mut h), 16, "the whole island");
	// what is selected here is selected in the mesh
	run(&mut h, "prop.set", json!({ "path": "scene/tools/extra/uv_sync", "value": true }));
	h.frames(2);
	h.key("3");
	click(&mut h, p);
	let faces = |h: &mut Headless| h.session().doc.meshes.iter().next().unwrap().1.bools(attr::SEL_FACE).map_or(0, |b| b.iter().filter(|x| **x != 0).count());
	assert_eq!(faces(&mut h), 1);
	h.key("A");
	assert_eq!(faces(&mut h), 4);
	clean(&mut h);
}
#[test]
fn unwraps_from_the_menu() {
	let mut h = window();
	assert!(h.workspace("UV Editing"));
	run(&mut h, "object.add_mesh", json!({ "kind": "cube", "size": 2.0 }));
	run(&mut h, "mode.set", json!({ "mode": "edit" }));
	run(&mut h, "mesh.select_all", json!({}));
	h.frames(2);
	let p = h.view().unwrap();
	point(&mut h, p);
	h.key("U");
	h.frames(2);
	h.key("S");
	h.frames(3);
	let l = uvs(&mut h);
	assert!(l.iter().all(|p| p.x > -1e-4 && p.y > -1e-4 && p.x < 1.0001 && p.y < 1.0001));
	assert_eq!(h.session().history().0.last().map(|s| s.contains("Smart")), Some(true), "{:?}", h.session().history().0);
	clean(&mut h);
}
#[test]
fn pinned_islands_unwrap_while_moving() {
	let mut h = plane(6);
	h.key("1");
	for (u, v) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
		let p = sheet(&h, u, v);
		click_with(&mut h, p, Modifiers::SHIFT, LEFT);
	}
	h.key("P");
	run(&mut h, "prop.set", json!({ "path": "scene/tools/extra/uv_live", "value": true }));
	h.key("Alt+A");
	let p = sheet(&h, 1.0, 1.0);
	click(&mut h, p);
	h.keys(&["G", "Period", "5", "Enter"]);
	let l = uvs(&mut h);
	assert!(l.iter().any(|p| p.distance(V2::new(1.5, 1.0)) < 1e-3));
	assert!(!l.iter().any(|p| p.distance(V2::new(5.0 / 6.0, 5.0 / 6.0)) < 0.02), "the others followed");
	clean(&mut h);
}
#[test]
fn big_maps_stay_fluent() {
	let mut h = plane(450);
	h.key("4");
	let p = sheet(&h, 0.4, 0.4);
	click(&mut h, p);
	assert_eq!(on(&mut h), 450 * 450 * 4, "{:?} {:?}", h.session().history().0, h.errors());
	h.frames(3);
	let t = std::time::Instant::now();
	h.frames(10);
	let still = t.elapsed().as_secs_f32() / 10.0;
	h.key("G");
	// the first moves find out what the machine can take
	let mut moves = |n: usize, x: f32| {
		let t = std::time::Instant::now();
		(0..n).for_each(|i| point(&mut h, p + vec2(x + i as f32 * 3.0, 0.0)));
		t.elapsed().as_secs_f32() / n as f32
	};
	let (first, moving) = (moves(4, 0.0), moves(10, 12.0));
	h.key("Enter");
	eprintln!("202500 faces: {:.1} ms a frame, moving {:.1} ms, at first {:.1} ms", still * 1e3, moving * 1e3, first * 1e3);
	// 4 ms alone; other tests and programs take their share
	assert!(moving < 1.0, "{moving}");
	clean(&mut h);
}
