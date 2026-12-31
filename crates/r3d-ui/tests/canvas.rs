//! The tools for drawing, used the way a person does: mouse, pen, keys and typing on the canvas and in the 3D view.
use egui::{Event, Modifiers, Pos2, Vec2 as V2};
use glam::{Vec2, Vec3};
use r3d_core::{Drawing, DrawingLayer, Object, Registry, Stroke};
use r3d_ui::headless::{Headless, LEFT};
use serde_json::{Value as Json, json};
use std::sync::Arc;

fn window() -> Headless {
	r3d_nodes::init();
	r3d_geom::init();
	r3d_2d::init();
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_render::register(&mut r);
	r3d_rig::register(&mut r);
	r3d_geom::register(&mut r);
	r3d_2d::register(&mut r);
	Headless::new(Arc::new(r), None, [1400.0, 900.0], 1.0).unwrap()
}
/// A new drawing on the canvas.
fn canvas() -> Headless {
	let mut h = window();
	run(&mut h, "drawing.add", json!({ "name": "D" }));
	assert!(h.workspace("2D"));
	h.frames(3);
	// keys go to the editor under the pointer
	let p = at(&h, 0.0, 0.0);
	h.point(p.x, p.y);
	h
}
#[track_caller]
fn run(h: &mut Headless, id: &str, p: Json) -> Json {
	let r = h.session().run(id, p).unwrap_or_else(|e| panic!("{id}: {e:#}"));
	h.frames(2);
	r
}
fn drawing(h: &mut Headless) -> Drawing {
	let s = h.session();
	let o = s.active().unwrap();
	s.doc.drawings.get(s.doc.objects.get(o).unwrap().data_id().unwrap()).unwrap().clone()
}
fn layer(h: &mut Headless) -> DrawingLayer {
	let d = drawing(h);
	d.layer(&d.active_layer).unwrap().clone()
}
fn strokes(h: &mut Headless) -> Vec<Stroke> {
	let t = h.session().doc.active_scene().frame;
	layer(h).at(t).map_or(Vec::new(), |f| f.strokes.to_vec())
}
fn at(h: &Headless, x: f32, y: f32) -> Pos2 {
	h.paper(Vec2::new(x, y)).expect("the drawing is on the screen")
}
fn pull(h: &mut Headless, a: (f32, f32), b: (f32, f32)) {
	let (p, q) = (at(h, a.0, a.1), at(h, b.0, b.1));
	h.drag(p, q, LEFT);
}
fn tap(h: &mut Headless, x: f32, y: f32) {
	let p = at(h, x, y);
	h.click(p.x, p.y);
}
#[track_caller]
fn fine(h: &mut Headless) {
	assert_eq!(h.errors(), Vec::<String>::new());
}
#[track_caller]
fn near(a: Vec3, b: (f32, f32)) {
	assert!(a.truncate().distance(Vec2::new(b.0, b.1)) < 0.03, "{a} is not {b:?}");
}
fn steps(h: &mut Headless) -> usize {
	h.session().history().0.len()
}

#[test]
fn pen_and_pressure() {
	let mut h = canvas();
	let n = steps(&mut h);
	h.key("3");
	pull(&mut h, (-1.0, 0.0), (1.0, 0.5));
	fine(&mut h);
	let s = strokes(&mut h);
	assert_eq!((s.len(), steps(&mut h)), (1, n + 1));
	near(s[0].points[0], (-1.0, 0.0));
	near(*s[0].points.last().unwrap(), (1.0, 0.5));
	// a pen tells how hard it presses
	let l: Vec<Pos2> = (0..=10).map(|i| at(&h, -1.0 + i as f32 * 0.2, -0.5)).collect();
	let touch = |phase, p: Pos2, f: f32| Event::Touch { device_id: egui::TouchDeviceId(1), id: egui::TouchId(1), phase, pos: p, force: Some(f) };
	h.point(l[0].x, l[0].y);
	h.frame(vec![touch(egui::TouchPhase::Start, l[0], 0.1), Event::PointerButton { pos: l[0], button: LEFT, pressed: true, modifiers: Modifiers::NONE }]);
	for (i, p) in l.iter().enumerate().skip(1) {
		h.frame(vec![touch(egui::TouchPhase::Move, *p, 0.1 + i as f32 * 0.09), Event::PointerMoved(*p)]);
	}
	h.frame(vec![touch(egui::TouchPhase::End, l[10], 0.0), Event::PointerButton { pos: l[10], button: LEFT, pressed: false, modifiers: Modifiers::NONE }]);
	h.frames(2);
	let s = strokes(&mut h);
	assert_eq!(s.len(), 2);
	let p = &s[1].pressure;
	assert!(!p.is_empty() && p[0] < 0.5 * p[p.len() - 2], "{p:?}");
	// one step back takes one line away
	h.key("Ctrl+Z");
	assert_eq!(strokes(&mut h).len(), 1);
	fine(&mut h);
}
#[test]
fn shapes_moving_and_the_frame() {
	let mut h = canvas();
	h.key("7");
	pull(&mut h, (-1.0, -0.5), (1.0, 0.5));
	fine(&mut h);
	let s = strokes(&mut h);
	assert_eq!((s.len(), s[0].kind.as_str()), (1, "rectangle"));
	assert!((s[0].params["width"].f32() - 2.0).abs() < 0.02 && (s[0].params["height"].f32() - 1.0).abs() < 0.02, "{:?}", s[0].params);
	near(s[0].location, (0.0, 0.0));
	// Shift: a square
	h.hold(Modifiers::SHIFT);
	pull(&mut h, (1.2, 0.0), (1.7, 0.2));
	h.hold(Modifiers::NONE);
	let s = strokes(&mut h);
	assert!((s[1].params["width"].f32() - s[1].params["height"].f32()).abs() < 1e-4);
	// select, move
	h.key("1");
	tap(&mut h, -0.4, 0.2);
	assert_eq!(strokes(&mut h).iter().map(|s| s.selected).collect::<Vec<_>>(), [true, false]);
	let n = steps(&mut h);
	pull(&mut h, (-0.4, 0.2), (-0.9, 0.4));
	assert_eq!(steps(&mut h), n + 1);
	near(strokes(&mut h)[0].location, (-0.5, 0.2));
	// exact numbers
	h.keys(&["G", "X", "1", "Enter"]);
	near(strokes(&mut h)[0].location, (0.5, 0.2));
	h.keys(&["G", "X", "5", "Esc"]);
	near(strokes(&mut h)[0].location, (0.5, 0.2));
	h.keys(&["G", "X", "Minus", "Period", "5", "Enter"]);
	near(strokes(&mut h)[0].location, (0.0, 0.2));
	// a corner of the frame scales about the other one
	let (a, b) = ((1.0, 0.7), (2.0, 1.2));
	pull(&mut h, a, b);
	let s = strokes(&mut h);
	let w = s[0].params["width"].f32() * s[0].scale.x;
	assert!((w - 3.0).abs() < 0.03, "{w} {:?}", s[0].location);
	fine(&mut h);
	h.keys(&["R", "9", "0", "Enter"]);
	assert!((strokes(&mut h)[0].rotation.abs() - std::f32::consts::FRAC_PI_2).abs() < 1e-3);
	h.key("Alt+A");
	assert!(strokes(&mut h).iter().all(|s| !s.selected));
	h.key("A");
	h.key("Delete");
	assert!(strokes(&mut h).is_empty());
	fine(&mut h);
}
#[test]
fn typing_in_place() {
	let mut h = canvas();
	let n = steps(&mut h);
	h.key("8");
	tap(&mut h, -1.0, 0.0);
	h.type_text("Welcome");
	h.frame(vec![Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
	h.type_text("wörl\u{64}");
	h.frame(vec![Event::Key { key: egui::Key::Backspace, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
	h.type_text("d 3");
	// digits are letters now, not tools
	h.key("7");
	h.key("Esc");
	fine(&mut h);
	let s = strokes(&mut h);
	assert_eq!((s.len(), s[0].kind.as_str(), s[0].params["text"].as_str()), (1, "text", Some("Welcome\nwörld 37")));
	assert_eq!(steps(&mut h), n + 1, "typing is one step");
	assert_eq!(h.draw().tool, "text");
	// a click into the words goes on with them
	let b = s[0].location;
	tap(&mut h, b.x + 0.02, b.y + 0.1);
	h.key("Home");
	h.type_text("*");
	h.key("Esc");
	assert_eq!(strokes(&mut h)[0].params["text"].as_str(), Some("*Welcome\nwörld 37"));
	// behind a space and in the second line the mark is where the click was
	tap(&mut h, b.x + 0.02, b.y + 0.1);
	h.keys(&["Ctrl+End", "Left", "Shift+Left"]);
	h.type_text("5");
	h.keys(&["Down", "Up", "End"]);
	h.type_text("!");
	h.key("Esc");
	assert_eq!(strokes(&mut h)[0].params["text"].as_str(), Some("*Welcome!\nwörld 57"));
	run(&mut h, "text.set", json!({ "text": "*Welcome\nwörld 37" }));
	// nothing typed leaves nothing behind
	let n = steps(&mut h);
	tap(&mut h, 1.0, -1.0);
	h.key("Esc");
	assert_eq!((strokes(&mut h).len(), steps(&mut h)), (1, n));
	fine(&mut h);
}
#[test]
fn vector_pen_and_points() {
	let mut h = canvas();
	h.key("4");
	for p in [(-1.0, 0.0), (0.0, 1.0), (1.0, 0.0)] {
		tap(&mut h, p.0, p.1);
	}
	h.key("Enter");
	fine(&mut h);
	let s = strokes(&mut h);
	assert_eq!((s.len(), s[0].points.len(), s[0].cyclic), (1, 3, false));
	near(s[0].points[1], (0.0, 1.0));
	// dragging makes curves, a click on the first point closes
	pull(&mut h, (-0.5, -1.0), (-0.5, -0.5));
	pull(&mut h, (0.5, -1.0), (0.5, -1.5));
	tap(&mut h, -0.5, -1.0);
	let s = strokes(&mut h);
	assert_eq!((s.len(), s[1].cyclic, s[1].handles.len()), (2, true, s[1].points.len()));
	// points: move one, add one, take one out
	h.key("2");
	tap(&mut h, 0.0, 1.0);
	pull(&mut h, (0.0, 1.0), (0.2, 0.8));
	near(strokes(&mut h)[0].points[1], (0.2, 0.8));
	h.hold(Modifiers::COMMAND | Modifiers::CTRL);
	tap(&mut h, -0.4, 0.4);
	h.hold(Modifiers::NONE);
	assert_eq!(strokes(&mut h)[0].points.len(), 4);
	h.hold(Modifiers::COMMAND | Modifiers::CTRL);
	tap(&mut h, 0.2, 0.8);
	h.hold(Modifiers::NONE);
	assert_eq!(strokes(&mut h)[0].points.len(), 3);
	fine(&mut h);
}
#[test]
fn erase_cut_trim_fill_and_pick() {
	let mut h = canvas();
	run(&mut h, "drawing.add_stroke", json!({ "points": [[-1, 0], [1, 0]], "width": 0.02 }));
	h.key("5");
	pull(&mut h, (0.0, 0.5), (0.0, -0.5));
	assert_eq!(strokes(&mut h).len(), 2, "rubbed through the middle");
	fine(&mut h);
	h.key("Ctrl+Z");
	h.draw().tool = "knife".into();
	pull(&mut h, (0.3, 0.5), (0.3, -0.5));
	let s = strokes(&mut h);
	assert_eq!(s.len(), 2);
	near(*s[0].points.last().unwrap(), (0.3, 0.0));
	fine(&mut h);
	// the piece between two crossings
	run(&mut h, "drawing.add_stroke", json!({ "points": [[-0.5, -1], [-0.5, 1]], "width": 0.02 }));
	run(&mut h, "drawing.add_stroke", json!({ "points": [[0, -1], [0, 1]], "width": 0.02 }));
	h.draw().tool = "trim".into();
	let p = at(&h, -0.25, 0.0);
	h.point(p.x, p.y);
	h.frames(2);
	h.click(p.x, p.y);
	fine(&mut h);
	let s = strokes(&mut h);
	assert!(s.iter().all(|s| !s.points.windows(2).any(|w| w[0].y.abs() < 1e-3 && w[1].y.abs() < 1e-3 && w[0].x.min(w[1].x) < -0.3 && w[0].x.max(w[1].x) > -0.2)), "the middle is gone");
	// the bucket fills a closed outline with the second colour
	run(&mut h, "stroke.select", json!({ "how": "all" }));
	run(&mut h, "stroke.delete", json!({}));
	run(&mut h, "shape.add", json!({ "kind": "rectangle", "corner_a": [-1, -0.5], "corner_b": [1, 0.5], "line_width": 0.02, "fill": "none" }));
	h.draw().fill = [0.0, 0.5, 0.1, 1.0];
	h.key("6");
	tap(&mut h, 0.3, 0.1);
	fine(&mut h);
	assert!(strokes(&mut h).iter().any(|s| s.fill && s.fill_color.y > 0.4), "{:?}", strokes(&mut h).len());
	// the eyedropper finds it again
	h.draw().line = [0.0, 0.0, 0.0, 1.0];
	h.key("9");
	tap(&mut h, 0.3, 0.1);
	let c = h.draw().line;
	assert!((c[1] - 0.5).abs() < 0.02 && c[0] < 0.01, "{c:?}");
	fine(&mut h);
}
#[test]
fn areas_of_selection() {
	let mut h = canvas();
	for x in [-1.0, 0.0, 1.0] {
		run(&mut h, "shape.add", json!({ "kind": "ellipse", "corner_a": [x - 0.2, -0.2], "corner_b": [x + 0.2, 0.2] }));
	}
	h.key("1");
	h.key("Alt+A");
	pull(&mut h, (-1.5, -0.6), (0.5, 0.6));
	let sel = |h: &mut Headless| strokes(h).iter().map(|s| s.selected).collect::<Vec<_>>();
	assert_eq!(sel(&mut h), [true, true, false]);
	h.key("Alt+A");
	h.draw().tool = "lasso".into();
	let l = [(0.6, -0.6), (1.6, -0.6), (1.6, 0.6), (0.6, 0.6)].map(|p| at(&h, p.0, p.1));
	h.point(l[0].x, l[0].y);
	h.button(LEFT, true);
	for p in &l[1..] {
		h.point(p.x, p.y);
	}
	h.button(LEFT, false);
	h.frames(2);
	assert_eq!(sel(&mut h), [false, false, true]);
	h.key("Ctrl+I");
	assert_eq!(sel(&mut h), [true, true, false]);
	// copies go where they are put
	h.key("1");
	h.key("Shift+D");
	let p = at(&h, 0.0, 1.0);
	h.point(p.x, p.y);
	h.click(p.x, p.y);
	assert_eq!(sel(&mut h).len(), 5);
	fine(&mut h);
}
#[test]
fn guides_and_snapping() {
	let mut h = canvas();
	run(&mut h, "drawing.guides", json!({ "x": [0.5], "y": [0.25] }));
	h.draw().snap = true;
	h.key("7");
	pull(&mut h, (-1.0, -0.5), (0.52, 0.27));
	let s = strokes(&mut h);
	let e = |s: &Stroke| (s.location.x + s.params["width"].f32() * 0.5, s.location.y + s.params["height"].f32() * 0.5);
	assert!((e(&s[0]).0 - 0.5).abs() < 1e-4 && (e(&s[0]).1 - 0.25).abs() < 1e-4, "{:?}", e(&s[0]));
	// one more guide out of the left ruler
	let p = at(&h, 0.0, 0.0);
	let left = h.page().unwrap();
	h.drag(Pos2::new(left.left() + 6.0, p.y), p, LEFT);
	fine(&mut h);
	let d = drawing(&mut h);
	assert_eq!(r3d_2d::commands::palette::guides(&d).0.len(), 2, "{:?}", r3d_2d::commands::palette::guides(&d));
}
#[test]
fn looking_around() {
	let mut h = canvas();
	let p = at(&h, 0.7, 0.3);
	let before = at(&h, 0.0, 0.0);
	h.point(p.x, p.y);
	h.frame(vec![Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: V2::new(0.0, 3.0), modifiers: Modifiers::NONE, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown }]);
	h.frames(2);
	assert!(at(&h, 0.7, 0.3).distance(p) < 0.5, "what is under the pointer stays there");
	assert!(at(&h, 0.0, 0.0).distance(p) > before.distance(p) * 1.5);
	// the page turned: drawing still ends up under the pointer
	h.hold(Modifiers::ALT);
	h.drag(p + V2::new(50.0, 0.0), p + V2::new(20.0, 80.0), egui::PointerButton::Middle);
	h.hold(Modifiers::NONE);
	h.key("3");
	pull(&mut h, (-0.3, 0.2), (0.4, 0.3));
	near(strokes(&mut h)[0].points[0], (-0.3, 0.2));
	h.key("Numpad5");
	h.key("Home");
	h.frames(2);
	let (a, b) = (at(&h, 0.0, 0.0), at(&h, 1.0, 0.0));
	assert!((a.y - b.y).abs() < 1e-3 && b.x > a.x);
	fine(&mut h);
}
#[test]
fn labels_from_things_in_the_scene() {
	let mut h = window();
	run(&mut h, "object.add_empty", json!({ "name": "Thing", "location": [0.5, 0, 0.3] }));
	run(&mut h, "object.add_camera", json!({ "location": [0, -8, 0], "look_at": [0, 0, 0] }));
	run(&mut h, "drawing.add", json!({ "name": "G", "screen": true, "canvas": [1920, 1080] }));
	assert!(h.workspace("2D"));
	h.frames(3);
	let p = at(&h, 0.0, 0.0);
	h.point(p.x, p.y);
	h.key("0");
	pull(&mut h, (167.0, 100.0), (400.0, 300.0));
	fine(&mut h);
	h.type_text("Gear");
	h.key("Enter");
	let s = strokes(&mut h);
	assert_eq!((s.len(), s[0].kind.as_str()), (1, "callout"), "{:?}", s.iter().map(|s| &s.kind).collect::<Vec<_>>());
	fine(&mut h);
}
#[test]
fn pins_bend() {
	let mut h = canvas();
	run(&mut h, "drawing.add_stroke", json!({ "points": (0..=20).map(|i| [i as f32 * 0.1 - 1.0, 0.0]).collect::<Vec<_>>(), "width": 0.05 }));
	h.draw().tool = "rig".into();
	for x in [-1.0, 0.0, 1.0] {
		tap(&mut h, x, 0.0);
	}
	fine(&mut h);
	assert_eq!(layer(&mut h).modifiers.iter().filter(|m| m.kind == "draw_pins").count(), 1);
	let n = steps(&mut h);
	pull(&mut h, (1.0, 0.0), (1.0, 0.8));
	assert_eq!(steps(&mut h), n + 1);
	fine(&mut h);
}
#[test]
fn drawing_in_the_scene() {
	let mut h = window();
	run(&mut h, "object.add_mesh", json!({ "kind": "cube", "size": 2 }));
	run(&mut h, "drawing.add", json!({ "name": "D", "location": [0, -3, 0] }));
	run(&mut h, "mode.set", json!({ "mode": "draw" }));
	h.key("Numpad1");
	h.frames(40);
	let p = h.view().unwrap();
	h.point(p.x, p.y);
	h.key("3");
	h.frames(2);
	pull(&mut h, (-0.8, 0.0), (0.8, 0.4));
	fine(&mut h);
	let s = strokes(&mut h);
	assert_eq!(s.len(), 1);
	near(s[0].points[0], (-0.8, 0.0));
	assert!(s[0].points.iter().all(|p| p.z.abs() < 1e-3), "in the plane of the drawing");
	// on the surface of the cube, whose front is two units behind the drawing
	h.draw().place = "surface".into();
	let (a, b) = (h.see(Vec3::new(-0.5, -1.0, -0.5)).unwrap(), h.see(Vec3::new(0.5, -1.0, -0.4)).unwrap());
	h.drag(a, b, LEFT);
	fine(&mut h);
	let s = strokes(&mut h);
	let o = h.session().active().unwrap();
	let m = h.session().doc.world_matrix(o);
	let q = m.transform_point3(s[1].points[0]);
	assert!((q.y + 1.0).abs() < 0.05 && (q.x + 0.5).abs() < 0.05, "{q}");
	// G moves what is selected
	h.key("1");
	h.key("A");
	h.keys(&["G", "X", "1", "Enter"]);
	near(strokes(&mut h)[0].points[0] + strokes(&mut h)[0].location, (0.2, 0.0));
	fine(&mut h);
}
#[test]
fn drawings_in_time() {
	let mut h = window();
	run(&mut h, "drawing.add", json!({ "name": "D" }));
	for f in [1, 5, 9] {
		run(&mut h, "frame.insert", json!({ "frame": f }));
		run(&mut h, "drawing.add_stroke", json!({ "points": [[0, 0], [f, 1]], "frame": f }));
	}
	h.only("dopesheet", Json::Null);
	let p = h.plane("dopesheet").expect("the dope sheet is there");
	let frames = |h: &mut Headless| layer(h).frames.iter().map(|f| (f.frame, f.selected)).collect::<Vec<_>>();
	// rows: summary, drawing, layer
	let y = |row: f32| p.body.top() + (row + 0.5) * p.row;
	let x = |p: &r3d_ui::flat::Plane, f: f64| p.x.x(p.body, f);
	h.click(x(&p, 5.0), y(2.0));
	fine(&mut h);
	assert_eq!(frames(&mut h), [(1, false), (5, true), (9, false)]);
	h.drag(Pos2::new(x(&p, 5.0), y(2.0)), Pos2::new(x(&p, 7.0), y(2.0)), LEFT);
	assert_eq!(frames(&mut h), [(1, false), (7, true), (9, false)]);
	h.key("Shift+D");
	let q = Pos2::new(x(&p, 20.0), y(2.0));
	h.point(q.x, q.y);
	h.click(q.x, q.y);
	assert_eq!(frames(&mut h).len(), 4, "{:?}", frames(&mut h));
	fine(&mut h);
	h.key("Ctrl+Z");
	// a box round two of them, then away with them
	h.drag(Pos2::new(x(&p, 16.0), y(1.6)), Pos2::new(x(&p, 5.0), y(2.4)), LEFT);
	assert_eq!(frames(&mut h), [(1, false), (7, true), (9, true)]);
	h.key("X");
	assert_eq!(frames(&mut h), [(1, false)]);
	fine(&mut h);
}
#[test]
fn every_tool_and_panel_shows() {
	let mut h = canvas();
	run(&mut h, "drawing.add_stroke", json!({ "points": [[-1, 0], [1, 0], [1, 1]], "width": 0.02 }));
	run(&mut h, "shape.add", json!({ "kind": "star", "corner_a": [-1, -1], "corner_b": [0, 0] }));
	run(&mut h, "text.add", json!({ "text": "Hi", "at": [0.5, -0.5] }));
	run(&mut h, "layer.add_effect", json!({ "kind": "blur" }));
	run(&mut h, "layer.add_modifier", json!({ "kind": "draw_noise" }));
	run(&mut h, "layer.add", json!({ "name": "Second" }));
	run(&mut h, "layer.activate", json!({ "layers": ["Second"] }));
	for t in ["select", "points", "lasso", "pen", "path", "erase", "fill", "shape", "text", "drop", "callout", "knife", "trim", "rig"] {
		h.draw().tool = t.into();
		let p = at(&h, 0.1, 0.1);
		h.point(p.x, p.y);
		h.frames(2);
		fine(&mut h);
	}
	// each page of the sidebar
	let r = h.page().unwrap();
	for i in 0..5 {
		h.click(r.right() + 25.0 + i as f32 * 45.0, r.top() + 17.0);
		h.frames(3);
		fine(&mut h);
	}
	let (n, bad) = r3d_ui::sketch::presets::tried();
	assert!(n > 10 && bad.is_empty(), "motion graphics without a picture: {bad:?} of {n}");
	// the same in the 3D view, with its panels
	let o = h.session().doc.find::<Object>("D").unwrap();
	assert!(h.session().doc.objects.get(o).is_some());
	assert!(h.workspace("Layout"));
	for m in ["draw", "edit"] {
		run(&mut h, "mode.set", json!({ "mode": m }));
		h.frames(3);
		fine(&mut h);
	}
}
#[test]
fn the_right_button_opens_the_menu_of_strokes_in_the_scene() {
	let mut h = window();
	run(&mut h, "drawing.add", json!({ "name": "D" }));
	run(&mut h, "mode.set", json!({ "mode": "draw" }));
	let p = h.view().unwrap();
	h.point(p.x, p.y);
	let before = h.written();
	for on in [true, false] {
		h.button(egui::PointerButton::Secondary, on);
	}
	h.frames(4);
	let new: Vec<String> = h.written().into_iter().filter(|t| !before.contains(t)).collect();
	assert!(new.len() > 3, "a menu with entries: {new:?}");
	fine(&mut h);
}
/// Two thousand hand-drawn lines of a hundred points: `cargo test -p r3d-ui --test canvas heavy -- --ignored --nocapture`.
#[test]
#[ignore = "speed"]
fn heavy() {
	let mut h = canvas();
	let l: Vec<Json> = (0..2000)
		.map(|i| {
			let (x, y) = ((i % 50) as f32 * 0.08 - 2.0, (i / 50) as f32 * 0.05 - 1.0);
			json!({ "points": (0..100).map(|k| { let a = k as f32 * 0.063; [x + a.cos() * 0.03 * (1.0 + 0.2 * (k as f32 * 0.7).sin()), y + a.sin() * 0.03] }).collect::<Vec<_>>(), "width": 0.004 })
		})
		.collect();
	run(&mut h, "drawing.add_strokes", json!({ "strokes": l }));
	h.frames(3);
	fine(&mut h);
	let time = |h: &mut Headless, what: &str, n: usize, f: &mut dyn FnMut(&mut Headless, usize)| {
		let t = std::time::Instant::now();
		(0..n).for_each(|i| f(h, i));
		println!("{what}: {:.2} ms", t.elapsed().as_secs_f64() * 1e3 / n as f64);
	};
	h.patient(false);
	time(&mut h, "a frame at rest", 60, &mut |h, _| h.frames(1));
	h.key("1");
	time(&mut h, "the pointer moves with the selection tool", 60, &mut |h, i| { h.point(400.0 + i as f32 * 3.0, 400.0); h.frames(1) });
	h.key("3");
	let p = at(&h, -1.0, 0.0);
	h.point(p.x, p.y);
	h.button(LEFT, true);
	time(&mut h, "a point of the pen", 60, &mut |h, i| { h.point(p.x + i as f32 * 4.0, p.y + (i as f32 * 0.3).sin() * 20.0); h.frames(1) });
	time(&mut h, "the end of the line", 1, &mut |h, _| { h.button(LEFT, false); h.frames(1) });
	h.key("1");
	h.key("A");
	h.keys(&["G"]);
	time(&mut h, "all strokes moved", 30, &mut |h, i| { h.point(500.0 + i as f32 * 3.0, 400.0); h.frames(1) });
	h.key("Esc");
	fine(&mut h);
}
/// The same drawing in the 3D view, while one of its lines is moved: `heavy_in_space -- --ignored --nocapture`.
#[test]
#[ignore = "speed"]
fn heavy_in_space() {
	let mut h = window();
	run(&mut h, "drawing.add", json!({ "name": "D" }));
	let l: Vec<Json> = (0..2000)
		.map(|i| {
			let (x, y) = ((i % 50) as f32 * 0.08 - 2.0, (i / 50) as f32 * 0.05 - 1.0);
			json!({ "name": format!("s{i}"), "points": (0..100).map(|k| { let a = k as f32 * 0.063; [x + a.cos() * 0.03 * (1.0 + 0.2 * (k as f32 * 0.7).sin()), y + a.sin() * 0.03] }).collect::<Vec<_>>(), "width": 0.004 })
		})
		.collect();
	run(&mut h, "drawing.add_strokes", json!({ "strokes": l }));
	assert!(h.workspace("Layout"));
	h.frames(5);
	let o = h.session().active().unwrap();
	let id = h.session().doc.objects.get(o).unwrap().data_id::<Drawing>().unwrap();
	let edit = |h: &mut Headless, i: usize| {
		let d = h.session().doc.drawings.get_mut(id).unwrap();
		let s = &mut d.layers[0].frames[0].strokes[1000];
		s.points.make_mut().iter_mut().for_each(|p| p.x += 0.0001 * (i + 1) as f32);
	};
	let mut best = f64::MAX;
	let mut sum = 0.0;
	for i in 0..20 {
		edit(&mut h, i);
		let t = std::time::Instant::now();
		h.frames(1);
		let t = t.elapsed().as_secs_f64() * 1e3;
		(best, sum) = (best.min(t), sum + t);
	}
	println!("a frame after an edit: {:.1} ms, the best {best:.1} ms", sum / 20.0);
	edit(&mut h, 30);
	let d = h.session().doc.clone();
	let time = |what: &str, f: &mut dyn FnMut()| {
		let t = std::time::Instant::now();
		f();
		println!("  {what}: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
	};
	let mut m = None;
	time("its mesh", &mut || m = r3d_2d::mesh::of_object(&d, o, 1.0));
	let m = m.unwrap();
	println!("  {} points, {} triangles", m.positions.len(), m.face_offsets.len() - 1);
	let mut t = None;
	time("triangles", &mut || t = Some(r3d_geom::tri::TriMesh::new(&m)));
	time("colours", &mut || drop(std::hint::black_box(t.as_ref().unwrap().attribute("Color"))));
	fine(&mut h);
}

/// Alt and the right button move the paper as the middle button does; Alt itself does not turn it.
#[test]
fn alt_and_the_right_button_move_the_paper() {
	use egui::PointerButton::{Middle, Secondary};
	let moved = |b, m, on| {
		let mut h = canvas();
		h.alt_right(on);
		let (p, x) = (at(&h, 0.0, 0.0), at(&h, 1.0, 0.0));
		h.hold(m);
		h.button(b, true);
		(1..=10).for_each(|i| h.point(p.x + 9.0 * i as f32, p.y + 5.0 * i as f32));
		h.button(b, false);
		h.hold(Modifiers::NONE);
		fine(&mut h);
		(at(&h, 0.0, 0.0) - p, at(&h, 1.0, 0.0) - x)
	};
	let middle = moved(Middle, Modifiers::NONE, false);
	assert!((middle.0 - V2::new(90.0, 50.0)).length() < 12.0, "{middle:?}");
	assert_eq!(moved(Secondary, Modifiers::ALT, true), middle);
	assert_eq!(moved(Secondary, Modifiers::ALT, false), (V2::ZERO, V2::ZERO));
}
