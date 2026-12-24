//! The editors for animation, driven with mouse and keys.
use egui::{PointerButton, Pos2, Vec2};
use r3d_core::{Keyframe, Object, Registry};
use r3d_ui::editors::channels::ROW;
use r3d_ui::headless::Headless;
use serde_json::{Value as Json, json};
use std::sync::Arc;

pub fn window() -> Headless {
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
/// An object with three keys on two channels.
fn moving(h: &mut Headless) {
	run(h, "object.add_empty", json!({ "name": "P" }));
	for (f, x, z) in [(1, 0.0, 0.0), (21, 4.0, 1.0), (41, 2.0, 1.0)] {
		run(h, "anim.insert_key", json!({ "paths": ["objects/P/location/0"], "frame": f, "value": x }));
		run(h, "anim.insert_key", json!({ "paths": ["objects/P/location/2"], "frame": f, "value": z }));
	}
	run(h, "anim.select_keys", json!({ "mode": "none" }));
}
fn keys(h: &mut Headless, path: &str) -> Vec<Keyframe> {
	let d = &h.session().doc;
	let o = d.find::<Object>("P").unwrap();
	let a = d.objects.get(o).unwrap().anim.action;
	d.actions.get(a).unwrap().curve(path).unwrap().keys.to_vec()
}
fn frames(h: &mut Headless, path: &str) -> Vec<f64> {
	keys(h, path).iter().map(|k| k.frame).collect()
}
fn clean(h: &mut Headless) {
	assert_eq!(h.errors(), Vec::<String>::new());
}
/// Middle of a row at a frame.
fn cell(h: &Headless, kind: &str, row: usize, f: f64) -> Pos2 {
	let p = h.plane(kind).unwrap_or_else(|| panic!("{kind} is on the screen"));
	Pos2::new(p.x.x(p.body, f), p.body.top() + (row as f32 + 0.5) * p.row)
}
const LEFT: PointerButton = PointerButton::Primary;

#[test]
fn dope_sheet_drags_and_boxes() {
	let mut h = window();
	moving(&mut h);
	h.workspace("Animation");
	assert!((h.plane("dopesheet").unwrap().row - ROW).abs() < 1e-3);
	// rows: summary, object, group, X, Z
	let (a, b) = (cell(&h, "dopesheet", 3, 21.0), cell(&h, "dopesheet", 3, 26.0));
	h.drag(a, b, LEFT);
	clean(&mut h);
	assert_eq!(frames(&mut h, "location/0"), [1.0, 26.0, 41.0]);
	assert_eq!(frames(&mut h, "location/2"), [1.0, 21.0, 41.0]);
	h.key("Ctrl+Z");
	assert_eq!(frames(&mut h, "location/0"), [1.0, 21.0, 41.0], "one step back");
	// a box round the first two columns of both curves
	h.drag(cell(&h, "dopesheet", 3, -5.0) - Vec2::new(0.0, 8.0), cell(&h, "dopesheet", 4, 25.0) + Vec2::new(0.0, 8.0), LEFT);
	clean(&mut h);
	let sel = |h: &mut Headless, p: &str| keys(h, p).iter().map(|k| k.selected).collect::<Vec<_>>();
	assert_eq!(sel(&mut h, "location/0"), [true, true, false]);
	assert_eq!(sel(&mut h, "location/2"), [true, true, false]);
	// a lasso round the last key of the lower one
	let c = cell(&h, "dopesheet", 4, 41.0);
	h.lasso(&[(-9.0, -7.0), (9.0, -7.0), (9.0, 7.0), (-9.0, 7.0)].map(|(x, y)| c + Vec2::new(x, y)));
	clean(&mut h);
	assert_eq!((sel(&mut h, "location/0"), sel(&mut h, "location/2")), (vec![true, true, false], vec![true; 3]));
	h.key("Ctrl+Z");
	// move them with the keyboard
	h.keys(&["G", "5", "Enter"]);
	assert_eq!(frames(&mut h, "location/2"), [6.0, 26.0, 41.0]);
	// Esc puts them back
	h.keys(&["G", "9", "Esc"]);
	assert_eq!(frames(&mut h, "location/2"), [6.0, 26.0, 41.0]);
	// the summary moves a whole column
	h.drag(cell(&h, "dopesheet", 0, 41.0), cell(&h, "dopesheet", 0, 50.0), LEFT);
	assert_eq!((frames(&mut h, "location/0"), frames(&mut h, "location/2")), (vec![6.0, 26.0, 50.0], vec![6.0, 26.0, 50.0]));
	// copies, then a kind of interpolation from the list
	h.keys(&["Shift+D", "1", "0", "Enter"]);
	assert_eq!(frames(&mut h, "location/0"), [6.0, 26.0, 50.0, 60.0]);
	h.keys(&["T", "ArrowDown", "ArrowDown", "Enter"]);
	h.frames(2);
	assert_eq!(keys(&mut h, "location/0")[3].interp, r3d_core::Interp::Linear);
	h.key("X");
	assert_eq!(frames(&mut h, "location/0"), [6.0, 26.0, 50.0]);
	clean(&mut h);
}
#[test]
fn channels_can_be_muted_and_folded() {
	let mut h = window();
	moving(&mut h);
	h.workspace("Animation");
	let p = h.plane("dopesheet").unwrap().body;
	let row = |i: usize| p.top() + (i as f32 + 0.5) * ROW;
	h.click(p.left() - 26.0, row(3));
	let muted = |h: &mut Headless| h.session().doc.actions.iter().next().unwrap().1.curves[0].mute;
	assert!(muted(&mut h));
	h.click(p.left() - 26.0, row(3));
	assert!(!muted(&mut h));
	// the curve is selected by its name
	h.click(p.left() - 120.0, row(4));
	let c = h.session().doc.actions.iter().next().unwrap().1.curves.iter().map(|c| c.selected).collect::<Vec<_>>();
	assert_eq!(c, [false, true]);
	clean(&mut h);
}
#[test]
fn markers_and_preview_range() {
	let mut h = window();
	moving(&mut h);
	h.workspace("Animation");
	let p = cell(&h, "dopesheet", 6, 30.0);
	h.point(p.x, p.y);
	run(&mut h, "scene.set_frame", json!({ "frame": 30 }));
	h.key("M");
	let mark = |h: &mut Headless| h.session().doc.active_scene().markers.iter().map(|m| m.frame).collect::<Vec<_>>();
	assert_eq!(mark(&mut h), [30.0]);
	let b = h.plane("dopesheet").unwrap();
	let at = |f: f64| Pos2::new(b.x.x(b.body, f), b.body.bottom() - 9.0);
	h.drag(at(30.0), at(12.0), LEFT);
	assert_eq!(mark(&mut h), [12.0]);
	h.key("P");
	h.drag(cell(&h, "dopesheet", 7, 10.0), cell(&h, "dopesheet", 7, 20.0), LEFT);
	let s = h.session().doc.active_scene().clone();
	assert!(s.use_preview_range && s.preview_start == 10 && s.preview_end == 20, "{} {}", s.preview_start, s.preview_end);
	h.key("Alt+P");
	assert!(!h.session().doc.active_scene().use_preview_range);
	// the ruler moves the playhead
	let r = Pos2::new(b.x.x(b.body, 7.0), b.body.top() - 8.0);
	h.click(r.x, r.y);
	assert_eq!(h.session().doc.active_scene().frame, 7.0);
	clean(&mut h);
}
#[test]
fn graph_moves_keys_and_handles() {
	let mut h = window();
	moving(&mut h);
	h.workspace("Animation");
	h.show("graph");
	h.show("graph");
	let p = h.plane("graph").expect("the graph editor is there");
	let at = |f: f64, v: f64| p.at(f, v);
	h.drag(at(21.0, 4.0), at(25.0, 3.0), LEFT);
	clean(&mut h);
	let k = keys(&mut h, "location/0")[1].clone();
	assert!((k.frame - 25.0).abs() < 1e-6 && (k.value - 3.0).abs() < 0.05, "{} {}", k.frame, k.value);
	assert!(k.selected);
	// its right handle
	let from = at(k.frame + k.right_x, k.value + k.right_y);
	h.drag(from, from + Vec2::new(0.0, -40.0), LEFT);
	clean(&mut h);
	let n = keys(&mut h, "location/0")[1].clone();
	assert_eq!((n.frame, n.value), (k.frame, k.value), "the key stays");
	assert!((n.right_y - k.right_y - 40.0 / p.py).abs() < 0.02, "{} {}", n.right_y, k.right_y);
	assert!(n.left_y < k.left_y, "the other side goes along");
	// a box takes keys by value too
	h.drag(at(0.4, 1.4), at(41.8, 0.6), LEFT);
	let sel = |h: &mut Headless, p: &str| keys(h, p).iter().map(|k| k.selected).collect::<Vec<_>>();
	assert_eq!((sel(&mut h, "location/0"), sel(&mut h, "location/2")), (vec![false; 3], vec![false, true, true]));
	h.keys(&["G", "Y", "2", "Enter"]);
	assert_eq!(keys(&mut h, "location/2").iter().map(|k| k.value).collect::<Vec<_>>(), [0.0, 3.0, 3.0]);
	// scaling round the middle of the selection
	h.keys(&["A", "S", "X", "2", "Enter"]);
	assert_eq!(frames(&mut h, "location/2"), [-19.0, 21.0, 61.0]);
	clean(&mut h);
}
#[test]
fn strips_move_and_trim() {
	let mut h = window();
	moving(&mut h);
	run(&mut h, "action.push_down", json!({ "path": "objects/P" }));
	h.workspace("Animation");
	h.show("nla");
	h.show("nla");
	let strip = |h: &mut Headless| {
		let d = &h.session().doc;
		let o = d.find::<Object>("P").unwrap();
		let t = &d.objects.get(o).unwrap().anim.nla;
		let i = t.iter().position(|t| !t.strips.is_empty()).unwrap();
		(i, t[i].strips[0].clone())
	};
	let s = strip(&mut h).1;
	assert_eq!((s.start, s.end), (1.0, 41.0));
	// rows: object, action, track
	h.drag(cell(&h, "nla", 2, 20.0), cell(&h, "nla", 2, 30.0), LEFT);
	clean(&mut h);
	let s = strip(&mut h).1;
	assert_eq!((s.start, s.end, s.selected), (11.0, 51.0, true));
	h.key("Home");
	h.drag(cell(&h, "nla", 2, 51.0) - Vec2::new(2.0, 0.0), cell(&h, "nla", 2, 91.0) - Vec2::new(2.0, 0.0), LEFT);
	let s = strip(&mut h).1;
	assert_eq!((s.start, s.end, s.repeat), (11.0, 91.0, 2.0), "the right edge repeats");
	h.key("Ctrl+Z");
	h.drag(cell(&h, "nla", 2, 11.0) + Vec2::new(2.0, 0.0), cell(&h, "nla", 2, 21.0) + Vec2::new(2.0, 0.0), LEFT);
	let s = strip(&mut h).1;
	assert_eq!((s.start, s.end, s.action_start, s.repeat), (21.0, 51.0, 11.0, 1.0), "the left edge cuts");
	// into the action and out again
	let c = cell(&h, "nla", 2, 30.0);
	h.point(c.x, c.y);
	h.key("Tab");
	let tweak = |h: &mut Headless| { let d = &h.session().doc; d.objects.get(d.find::<Object>("P").unwrap()).unwrap().anim.tweak.is_some() };
	assert!(tweak(&mut h));
	h.key("Tab");
	assert!(!tweak(&mut h));
	clean(&mut h);
}
#[test]
fn drivers_are_listed_with_their_values() {
	let mut h = window();
	moving(&mut h);
	run(&mut h, "driver.add", json!({ "path": "objects/P/scale/0", "expression": "a * 2", "vars": [{ "name": "a", "path": "objects/P/location/0" }] }));
	h.workspace("Animation");
	h.show("drivers");
	h.show("drivers");
	h.frames(3);
	clean(&mut h);
}
#[test]
#[ignore = "speed"]
fn a_million_keys() {
	let mut h = window();
	let s = h.session();
	for i in 0..250 {
		let o = Object::new(&format!("O{i}"), None);
		let id = s.doc.spawn(o, None);
		let mut a = r3d_core::Action { name: format!("A{i}"), ..Default::default() };
		for c in 0..40 {
			let mut f = r3d_core::FCurve { path: format!("props/p{c}/{}", c % 3), group: format!("G{}", c / 8), ..Default::default() };
			f.keys = (0..100).map(|k| Keyframe::new(k as f64 * 2.5, ((k * 7 + c * 13 + i) % 29) as f64 * 0.1 + c as f64 * 0.2)).collect();
			r3d_anim::curve::update_handles(&mut f);
			a.curves.push(f);
		}
		let a = s.doc.actions.add(a);
		s.doc.objects.get_mut(id).unwrap().anim.action = a;
	}
	h.workspace("Animation");
	for kind in ["dopesheet", "graph"] {
		h.show(kind);
		h.show(kind);
		let time = |h: &mut Headless, what: &str, n: usize, f: &mut dyn FnMut(&mut Headless, usize)| {
			let mut best = f64::MAX;
			let begin = std::time::Instant::now();
			for i in 0..n {
				let b = std::time::Instant::now();
				f(h, i);
				best = best.min(b.elapsed().as_secs_f64());
			}
			println!("  {kind} {what}: {:.1} ms average, {:.1} best", begin.elapsed().as_secs_f64() * 1000.0 / n as f64, best * 1000.0);
		};
		time(&mut h, "standing still", 30, &mut |h, _| h.frames(1));
		let p = h.plane(kind).unwrap();
		let c = p.body.center();
		h.point(c.x, c.y);
		time(&mut h, "zooming", 20, &mut |h, _| h.frame(vec![egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: Vec2::new(0.0, 1.0), modifiers: Default::default(), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown }]));
		h.key("Home");
		h.key("A");
		h.key("G");
		time(&mut h, "moving everything", 20, &mut |h, i| h.point(c.x + 10.0 + i as f32 * 5.0, c.y));
		h.key("Esc");
		h.key("Alt+A");
		run(&mut h, "anim.select_keys", json!({ "paths": ["objects/O3/props/p5/2"] }));
		h.key("G");
		time(&mut h, "moving one curve", 20, &mut |h, i| h.point(c.x + 10.0 + i as f32 * 5.0, c.y));
		h.key("Esc");
		clean(&mut h);
	}
}
