use super::*;
use r3d_core::Lattice;

fn curve(h: &mut Headless) -> Curve {
	h.session().doc.curves.iter().next().unwrap().1.clone()
}
fn chosen(h: &mut Headless) -> usize {
	curve(h).splines.iter().flat_map(|s| &s.points).filter(|p| p.selected).count()
}
/// A Bezier curve through three points in the plane of the floor, seen from above.
fn bezier() -> Headless {
	let mut h = window();
	run(&mut h, "object.add_curve", json!({ "kind": "points", "points": [[-2, 0, 0], [0, 1, 0], [2, 0, 0]] }));
	run(&mut h, "mode.set", json!({ "mode": "edit" }));
	run(&mut h, "curve.select_none", json!({}));
	look(&mut h, "7");
	h
}

#[test]
fn points_and_handles_follow_the_mouse() {
	let mut h = bezier();
	let p = at(&h, 0.0, 1.0, 0.0);
	click(&mut h, p);
	assert_eq!(chosen(&mut h), 1);
	h.keys(&["G", "Y", "1", "Enter"]);
	assert!((curve(&mut h).splines[0].points[1].co - Vec3::new(0.0, 2.0, 0.0)).length() < 1e-4);
	// pressed and moved
	let (a, b) = (at(&h, 2.0, 0.0, 0.0), at(&h, 3.0, 1.0, 0.0));
	h.drag(a, b, LEFT);
	let c = curve(&mut h).splines[0].points[2].co;
	assert!((c - Vec3::new(3.0, 1.0, 0.0)).length() < 0.05, "{c}");
	// a handle
	let p = at(&h, 0.0, 2.0, 0.0);
	click(&mut h, p);
	let r = curve(&mut h).splines[0].points[1].right;
	let (a, b) = (h.see(r).unwrap(), h.see(r + Vec3::new(0.0, 0.8, 0.0)).unwrap());
	h.drag(a, b, LEFT);
	let q = curve(&mut h).splines[0].points[1].clone();
	assert!((q.right - r - Vec3::new(0.0, 0.8, 0.0)).length() < 0.05, "{:?}", q);
	assert!((q.co - Vec3::new(0.0, 2.0, 0.0)).length() < 1e-4, "the point stays");
	let p = h.view().unwrap();
	point(&mut h, p);
	h.key("Alt+A");
	assert_eq!(chosen(&mut h), 0);
	h.key("A");
	assert_eq!(chosen(&mut h), 3);
	clean(&mut h);
}
#[test]
fn curves_grow() {
	let mut h = bezier();
	let p = at(&h, 2.0, 0.0, 0.0);
	click(&mut h, p);
	h.keys(&["E", "X", "1", "Enter"]);
	let c = curve(&mut h);
	assert_eq!(c.splines[0].points.len(), 4);
	assert!((c.splines[0].points[3].co - Vec3::new(3.0, 0.0, 0.0)).length() < 1e-4, "{}", c.splines[0].points[3].co);
	let p = at(&h, 3.0, -1.5, 0.0);
	click_with(&mut h, p, Modifiers::COMMAND | Modifiers::CTRL, RIGHT);
	let c = curve(&mut h);
	assert_eq!(c.splines[0].points.len(), 5, "Ctrl + right click goes on to the mouse");
	assert!((c.splines[0].points[4].co - Vec3::new(3.0, -1.5, 0.0)).length() < 0.05);
	h.key("Alt+C");
	assert!(curve(&mut h).splines[0].cyclic);
	// thickness and tilt
	h.key("A");
	h.keys(&["Alt+S", "2", "Enter"]);
	let l: Vec<f32> = curve(&mut h).splines[0].points.iter().map(|p| p.radius).collect();
	assert!(l.iter().all(|r| (r - 2.0).abs() < 1e-4), "{l:?} {:?} {:?}", h.session().history().0, h.errors());
	h.keys(&["Ctrl+T", "9", "0", "Enter"]);
	assert!(curve(&mut h).splines[0].points.iter().all(|p| (p.tilt.abs() - std::f32::consts::FRAC_PI_2).abs() < 1e-3), "{:?}", curve(&mut h).splines[0].points[0].tilt);
	h.key("V");
	h.frames(2);
	h.key("V");
	h.frames(2);
	assert!(curve(&mut h).splines[0].points.iter().all(|p| p.right_type == r3d_core::CurveHandle::Vector));
	clean(&mut h);
}
#[test]
fn curves_are_drawn_by_hand() {
	let mut h = bezier();
	h.tool("curve.draw");
	let l: Vec<Pos2> = (0..=60).map(|i| { let x = i as f32 / 10.0 - 3.0; at(&h, x, x.sin() - 2.0, 0.0) }).collect();
	point(&mut h, l[0]);
	h.button(LEFT, true);
	l.iter().for_each(|p| point(&mut h, *p));
	h.button(LEFT, false);
	h.frames(3);
	let c = curve(&mut h);
	assert_eq!(c.splines.len(), 2, "a spline of its own in the same curve");
	let p = &c.splines[1].points;
	assert!((3..=14).contains(&p.len()), "few points are enough: {}", p.len());
	assert!((p[0].co - Vec3::new(-3.0, (-3.0f32).sin() - 2.0, 0.0)).length() < 0.05, "{}", p[0].co);
	for q in p {
		assert!((q.co.y - (q.co.x.sin() - 2.0)).abs() < 0.05, "on the line: {}", q.co);
	}
	clean(&mut h);
}
#[test]
fn lattices_have_points() {
	let mut h = window();
	run(&mut h, "object.add_lattice", json!({ "points": [2, 2, 2] }));
	run(&mut h, "mode.set", json!({ "mode": "edit" }));
	look(&mut h, "1");
	h.key("Alt+A");
	let of = |h: &mut Headless| h.session().doc.lattices.iter().next().unwrap().1.clone();
	let rest = of(&mut h).rest_point(1, 0, 1);
	let (a, b) = (h.see(rest + Vec3::new(-0.3, 0.0, 0.3)).unwrap(), h.see(rest + Vec3::new(0.3, 0.0, -0.3)).unwrap());
	h.key("B");
	h.drag(a, b, LEFT);
	let on = |l: &Lattice| l.selected.iter().filter(|x| **x != 0).count();
	assert_eq!(on(&of(&mut h)), 2, "the front one and the one behind");
	h.keys(&["G", "X", "1", "Enter"]);
	let l = of(&mut h);
	assert!((l.points[1 + 2 * 2] - rest - Vec3::X).length() < 1e-4, "{:?}", l.points);
	clean(&mut h);
}
#[test]
fn text_is_typed() {
	let mut h = window();
	run(&mut h, "object.add_text", json!({ "text": "Hi" }));
	look(&mut h, "7");
	run(&mut h, "mode.set", json!({ "mode": "edit" }));
	h.frames(1);
	let body = |h: &mut Headless| curve(h).text.body;
	h.type_text(" you");
	h.frames(1);
	assert_eq!(body(&mut h), "Hi you");
	// keys that are tools elsewhere are letters here
	h.keys(&["G", "X"]);
	assert_eq!(body(&mut h), "Hi yougx");
	h.keys(&["Backspace", "Backspace", "Enter"]);
	h.type_text("two");
	assert_eq!(body(&mut h), "Hi you\ntwo");
	h.keys(&["Shift+Left", "Shift+Left"]);
	h.type_text("en");
	h.frames(1);
	assert_eq!(body(&mut h), "Hi you\nten");
	h.keys(&["Home", "Up", "Delete"]);
	assert_eq!(body(&mut h), "i you\nten");
	h.key("Ctrl+A");
	h.type_text("new");
	h.frames(1);
	assert_eq!(body(&mut h), "new");
	h.key("Tab");
	h.frames(2);
	assert_eq!(h.session().mode, r3d_core::Mode::Object);
	clean(&mut h);
}
