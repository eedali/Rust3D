//! The video editor, used the way a person does: strips, handles, the blade, keys, and pictures moved in the preview.
#[path = "../../r3d-comp/tests/common/mod.rs"]
mod common;
use common::{same, strip, table};
use egui::{Modifiers, Pos2};
use r3d_core::Registry;
use r3d_ui::headless::{Headless, LEFT};
use serde_json::{Value as Json, json};
use std::sync::Arc;

fn window() -> Headless {
	r3d_geom::init();
	r3d_rig::init();
	r3d_comp::init();
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_render::register(&mut r);
	r3d_rig::register(&mut r);
	r3d_2d::register(&mut r);
	r3d_comp::register(&mut r);
	let mut h = Headless::new(Arc::new(r), None, [1500.0, 950.0], 1.0).unwrap();
	let sc = h.session().doc.active_scene_mut();
	(sc.frame, sc.fps, sc.frame_start, sc.frame_end) = (1.0, 24.0, 1, 120);
	(sc.render.width, sc.render.height, sc.render.scale) = (640, 360, 100);
	assert!(h.workspace("Video Editing"));
	h
}
#[track_caller]
fn run(h: &mut Headless, id: &str, p: Json) -> Json {
	let r = h.session().run(id, p).unwrap_or_else(|e| panic!("{id}: {e:#}"));
	h.frames(2);
	r
}
fn color(h: &mut Headless, name: &str, channel: i32, from: i64, to: i64) {
	run(h, "strip.add", json!({ "kind": "color", "name": name, "channel": channel, "frame": from, "length": to - from, "params": { "color": [0.5, 0.2, 0.1, 1.0] } }));
}
/// Three on channel 1 that touch, a gap, one on channel 2.
fn edit() -> Headless {
	let mut h = window();
	color(&mut h, "A", 1, 1, 25);
	color(&mut h, "B", 1, 25, 49);
	color(&mut h, "C", 1, 61, 85);
	color(&mut h, "D", 2, 13, 37);
	run(&mut h, "strip.select_all", json!({ "action": "deselect" }));
	let p = h.plane("sequencer").unwrap().body.center();
	h.point(p.x, p.y);
	h.key("Home");
	h
}
/// Place of a frame on the line of a strip.
#[track_caller]
fn at(h: &Headless, name: &str, frame: f64) -> Pos2 {
	let p = h.plane("sequencer").expect("the timeline is there");
	Pos2::new(p.at(frame, 0.0).x, h.spot(&format!("strip {name}")).unwrap_or_else(|| panic!("{name} is not on the screen")).y)
}
#[track_caller]
fn pull(h: &mut Headless, name: &str, from: f64, to: f64) {
	let (a, b) = (at(h, name, from), at(h, name, to));
	h.drag(a, b, LEFT);
}
#[track_caller]
fn tap(h: &mut Headless, name: &str, f: f64) {
	let p = at(h, name, f);
	h.click(p.x, p.y);
}
fn chosen(h: &mut Headless) -> Vec<String> {
	let mut l: Vec<String> = h.session().doc.active_scene().strips.iter().filter(|s| s.selected).map(|s| s.name.clone()).collect();
	l.sort();
	l
}
#[track_caller]
fn fine(h: &mut Headless) {
	assert_eq!(h.errors(), Vec::<String>::new());
}
fn steps(h: &mut Headless) -> usize {
	h.session().history().0.len()
}
/// Pixels of the screen per frame.
fn px(h: &Headless) -> f64 {
	h.plane("sequencer").unwrap().x.px
}

#[test]
fn choose_and_move() {
	let mut h = edit();
	tap(&mut h, "B", 40.0);
	assert_eq!(chosen(&mut h), ["B"]);
	h.hold(Modifiers::SHIFT);
	tap(&mut h, "C", 70.0);
	h.hold(Modifiers::NONE);
	assert_eq!(chosen(&mut h), ["B", "C"]);
	// beside everything
	let p = at(&h, "C", 55.0);
	h.click(p.x, p.y);
	assert_eq!(chosen(&mut h), Vec::<String>::new());
	// pulled close to C it sticks to it, as one step
	let n = steps(&mut h);
	let near = 5.0 / px(&h);
	pull(&mut h, "B", 37.0, 49.0 - near);
	fine(&mut h);
	assert_eq!(chosen(&mut h), ["B"]);
	same(h.session(), &[("A", 1, 1, 25), ("D", 2, 13, 37), ("B", 1, 37, 61), ("C", 1, 61, 85)]);
	// selecting and moving
	assert_eq!(steps(&mut h) - n, 2);
	h.key("Ctrl+Z");
	assert_eq!(strip(h.session(), "B").start, 25.0);
	// two channels up, and free of magnets with Ctrl
	let row = h.plane("sequencer").unwrap().row;
	let a = at(&h, "C", 70.0);
	h.drag(a, a - egui::vec2(-(3.0 * px(&h)) as f32, 2.0 * row), LEFT);
	fine(&mut h);
	let c = strip(h.session(), "C").clone();
	assert_eq!((c.start, c.channel), (64.0, 3));
	// Escape while holding puts it back
	let (a, b) = (at(&h, "C", 70.0), at(&h, "C", 90.0));
	h.point(a.x, a.y);
	h.button(LEFT, true);
	h.point(b.x, b.y);
	h.point(b.x + 9.0, b.y);
	assert!(strip(h.session(), "C").start > 70.0);
	h.key("Esc");
	h.button(LEFT, false);
	assert_eq!(strip(h.session(), "C").start, 64.0);
	fine(&mut h);
}
#[test]
fn with_keys() {
	let mut h = edit();
	tap(&mut h, "C", 70.0);
	h.keys(&["G", "1", "0", "Enter"]);
	assert_eq!(strip(h.session(), "C").start, 71.0);
	let p = at(&h, "C", 55.0);
	h.point(p.x, p.y);
	h.keys(&["Shift+D", "3", "0", "Enter"]);
	fine(&mut h);
	assert_eq!(table(h.session()).len(), 5);
	assert_eq!(table(h.session())[4].2, 101);
	h.key("X");
	assert_eq!(table(h.session()).len(), 4);
	// everything from the playhead on
	h.session().doc.active_scene_mut().frame = 30.0;
	h.key("]");
	assert_eq!(chosen(&mut h), ["C"]);
	h.key("A");
	assert_eq!(chosen(&mut h).len(), 4);
	h.key("K");
	same(h.session(), &[("A", 1, 1, 25), ("D", 2, 13, 30), ("B", 1, 25, 30), ("B.001", 1, 30, 49), ("D.001", 2, 30, 37), ("C", 1, 71, 95)]);
	h.key("Alt+A");
	assert!(chosen(&mut h).is_empty());
	tap(&mut h, "B", 27.0);
	h.key("Shift+X");
	fine(&mut h);
	assert_eq!(strip(h.session(), "B.001").start, 25.0);
	// to the next cut
	let t = |h: &mut Headless| h.session().doc.active_scene().frame;
	let now = t(&mut h);
	h.key("ArrowUp");
	assert!(t(&mut h) > now);
	h.key("ArrowDown");
	h.key("M");
	assert_eq!(h.session().doc.active_scene().markers.len(), 1);
	h.keys(&["Ctrl+Z", "Ctrl+Z"]);
	assert_eq!(table(h.session()).len(), 6);
	fine(&mut h);
}
#[test]
fn edges() {
	let mut h = edit();
	let half = 4.0 / px(&h);
	// the right one, to the start of nothing in particular
	pull(&mut h, "C", 85.0 - half, 95.0 - half);
	fine(&mut h);
	assert_eq!(strip(h.session(), "C").end(), 95.0);
	pull(&mut h, "C", 61.0 + half, 66.0 + half);
	assert_eq!((strip(h.session(), "C").start, strip(h.session(), "C").end()), (66.0, 95.0));
	// what is selected is an edge now: G moves it
	assert!(strip(h.session(), "C").selected_left);
	h.keys(&["G", "-", "3", "Enter"]);
	assert_eq!((strip(h.session(), "C").start, strip(h.session(), "C").end()), (63.0, 95.0));
	// the cut between two of them
	pull(&mut h, "A", 25.0, 20.0);
	fine(&mut h);
	let s = h.session();
	assert_eq!((strip(s, "A").end(), strip(s, "B").start, strip(s, "B").end()), (20.0, 20.0, 49.0));
	// Alt: everything behind comes along
	h.hold(Modifiers::ALT);
	pull(&mut h, "B", 49.0 - half, 54.0 - half);
	h.hold(Modifiers::NONE);
	fine(&mut h);
	let s = h.session();
	assert_eq!((strip(s, "B").end(), strip(s, "C").start), (54.0, 68.0));
}
#[test]
fn fades_and_the_blade() {
	let mut h = edit();
	tap(&mut h, "C", 73.0);
	let up = |h: &Headless, f: f64| at(h, "C", f) - egui::vec2(0.0, h.plane("sequencer").unwrap().row * 0.5 - 6.0);
	let edge = 12.0 / px(&h);
	let (a, b) = (up(&h, 61.0 + edge), up(&h, 61.0 + edge + 6.0));
	h.drag(a, b, LEFT);
	fine(&mut h);
	assert_eq!(strip(h.session(), "C").fade_in, 6.0);
	let (a, b) = (up(&h, 85.0 - edge), up(&h, 85.0 - edge - 4.0));
	h.drag(a, b, LEFT);
	fine(&mut h);
	assert_eq!((strip(h.session(), "C").fade_out, strip(h.session(), "C").fade_in), (4.0, 6.0));
	// the blade is in the header; K cuts what is selected
	h.session().doc.active_scene_mut().frame = 71.0;
	h.key("K");
	fine(&mut h);
	assert_eq!(table(h.session()).len(), 5);
	assert_eq!((strip(h.session(), "C").end(), strip(h.session(), "C.001").start), (71.0, 71.0));
}
#[test]
fn regions_and_channels() {
	let mut h = edit();
	let (a, b) = (at(&h, "D", 45.0), at(&h, "A", 30.0));
	h.drag(a, b + egui::vec2(0.0, 5.0), LEFT);
	assert_eq!(chosen(&mut h), ["B", "D"]);
	let p = h.spot("channel 1 mute").unwrap();
	h.click(p.x, p.y);
	assert!(h.session().doc.active_scene().channels[0].mute);
	let p = h.spot("channel 2 lock").unwrap();
	h.click(p.x, p.y);
	assert!(h.session().doc.active_scene().channels[1].lock);
	fine(&mut h);
	// what is locked says so and stays
	let p = at(&h, "D", 50.0);
	h.point(p.x, p.y);
	pull(&mut h, "D", 25.0, 60.0);
	assert_eq!(strip(h.session(), "D").start, 13.0);
}
#[test]
fn inside_a_meta() {
	let mut h = edit();
	h.key("A");
	h.key("Ctrl+G");
	fine(&mut h);
	let m = h.session().doc.active_scene().active_strip.clone();
	assert_eq!(strip(h.session(), &m).kind, "meta");
	let p = at(&h, &m, 40.0);
	h.click(p.x, p.y);
	h.click(p.x, p.y);
	h.frames(2);
	assert_eq!(h.session().doc.active_scene().open_meta, m);
	assert!(h.spot("strip A").is_some() && h.spot(&format!("strip {m}")).is_none());
	h.key("Tab");
	assert_eq!(h.session().doc.active_scene().open_meta, "");
	fine(&mut h);
}
/// A picture of 640 x 360 moved, scaled, turned and cropped with the mouse.
#[test]
fn pictures_in_the_preview() {
	let mut h = window();
	run(&mut h, "strip.add", json!({ "kind": "color", "name": "P", "length": 100, "params": { "color": [0.9, 0.5, 0.1, 1.0] } }));
	run(&mut h, "strip.transform", json!({ "strips": ["P"], "scale": [0.5, 0.5] }));
	h.frames(2);
	let (tl, br) = (h.spot("preview corner 0").unwrap(), h.spot("preview corner 2").unwrap());
	let mid = tl + (br - tl) * 0.5;
	// how large a pixel of the film is on the screen
	let k = (br.x - tl.x) / 320.0;
	// ---- moving
	h.drag(mid + egui::vec2(20.0, 30.0), mid + egui::vec2(20.0 + 40.0 * k, 30.0 - 30.0 * k), LEFT);
	fine(&mut h);
	let p = strip(h.session(), "P").position;
	assert!((p.x - 40.0).abs() < 1.5 && (p.y - 30.0).abs() < 1.5, "{p}");
	assert_eq!(h.last().unwrap().0, "strip.transform");
	// close to the middle it sticks there
	let at = h.spot("preview corner 0").unwrap() + (br - tl) * 0.5;
	h.drag(at, at + egui::vec2(-38.0 * k, 28.5 * k), LEFT);
	assert_eq!(strip(h.session(), "P").position, glam::Vec2::ZERO);
	// ---- a corner twice as far away
	let c = h.spot("preview corner 2").unwrap();
	h.drag(c, c + (c - mid) * 0.5, LEFT);
	fine(&mut h);
	let s = strip(h.session(), "P").scale;
	assert!((s.x - 0.75).abs() < 0.02 && (s.x - s.y).abs() < 1e-4, "{s}");
	// one side
	let c = h.spot("preview right").unwrap();
	h.drag(c, c + (c - mid) / 3.0, LEFT);
	let s = strip(h.session(), "P").scale;
	assert!((s.x - 1.0).abs() < 0.02 && (s.y - 0.75).abs() < 0.01, "{s}");
	// ---- a quarter turn to the left
	h.point(mid.x, mid.y);
	h.keys(&["R", "9", "0", "Enter"]);
	fine(&mut h);
	assert!((strip(h.session(), "P").rotation - std::f32::consts::FRAC_PI_2).abs() < 1e-4);
	h.key("Alt+R");
	h.key("Alt+S");
	assert_eq!(strip(h.session(), "P").rotation, 0.0);
	// ---- the handles crop after C
	h.key("C");
	let c = h.spot("preview left").unwrap();
	h.drag(c, c + egui::vec2(64.0 * k, 0.0), LEFT);
	fine(&mut h);
	assert!((strip(h.session(), "P").crop[0] as f32 - 64.0).abs() < 2.0, "{:?}", strip(h.session(), "P").crop);
	h.key("C");
	// ---- with keys: another frame, another place, a second key
	h.key("I");
	fine(&mut h);
	h.session().doc.active_scene_mut().frame = 50.0;
	h.frames(2);
	h.keys(&["G", "X", "1", "0", "0", "Enter"]);
	fine(&mut h);
	let v = |h: &mut Headless, f: f64| {
		let s = h.session();
		let mut d = s.doc.clone();
		r3d_anim::Plan::new(&s.doc).apply(&mut d, f);
		r3d_comp::seq::outline(&d, "P", f, None).unwrap().pivot.x
	};
	let (a, b, c) = (v(&mut h, 1.0), v(&mut h, 25.5), v(&mut h, 50.0));
	assert!((c - a - 100.0).abs() < 0.01 && b > a + 20.0 && b < c - 20.0, "{a} {b} {c}");
	h.key("Ctrl+Z");
	assert!((v(&mut h, 50.0) - a).abs() < 0.01);
}
/// Files dropped on the timeline land where they were let go, with pictures and waveforms.
#[test]
fn files() {
	let mut h = window();
	let f = common::film("one", [180, 60, 40]);
	let p = h.plane("sequencer").unwrap();
	let to = p.at(25.0, 0.0);
	h.drop_files(&[f], Pos2::new(to.x, p.body.center().y));
	fine(&mut h);
	h.frames(3);
	let t = table(h.session());
	assert_eq!(t.len(), 2, "{t:?}");
	assert!((t[0].2 - 25).abs() <= 1 && t[0].3 - t[0].2 == 60, "{t:?}");
	let film = t.iter().find(|s| strip(h.session(), &s.0).kind == "movie").unwrap().0.clone();
	// its pictures are red
	let (w, _, rgb) = h.picture().unwrap();
	let q = h.spot(&format!("strip {film}")).unwrap();
	let row = h.plane("sequencer").unwrap().row;
	let y = (q.y + row * 0.5 - 6.0) as usize;
	let px = &rgb[(y * w + q.x as usize) * 3..][..3];
	assert!(px[0] > 150 && px[1] < 90, "{px:?}");
	// the preview shows it when the playhead stands on it
	h.session().doc.active_scene_mut().frame = 40.0;
	h.frames(3);
	fine(&mut h);
}
/// As in the window: pictures come from beside it, and playing keeps up with the clock.
#[test]
fn playing() {
	let mut h = window();
	let f = common::film("one", [180, 60, 40]);
	run(&mut h, "strip.add_movie", json!({ "path": common::text(&f), "frame": 1, "sound": false, "fit": "fill" }));
	h.frames(2);
	let (a, b) = (h.spot("preview corner 0").unwrap(), h.spot("preview corner 2").unwrap());
	// the number that is written into the picture on the screen
	let number = |h: &mut Headless| {
		let (w, _, rgb) = h.picture().unwrap();
		let at = |x: f32, y: f32| rgb[((a.y + (b.y - a.y) * y) as usize * w + (a.x + (b.x - a.x) * x) as usize) * 3];
		(0..8).filter(|k| at((k * 2 + 1) as f32 / 16.0, 0.125) > 125).map(|k| 1 << k).sum::<i64>()
	};
	assert_eq!(number(&mut h), 0);
	h.patient(false);
	h.silent();
	h.session().doc.active_scene_mut().frame = 31.0;
	let t = std::time::Instant::now();
	while number(&mut h) != 30 {
		assert!(t.elapsed().as_secs() < 10, "the picture never came");
		std::thread::sleep(std::time::Duration::from_millis(5));
	}
	h.session().doc.active_scene_mut().frame = 1.0;
	let p = h.plane("sequencer").unwrap().body.center();
	h.point(p.x, p.y);
	h.key("Space");
	let t = std::time::Instant::now();
	let (mut seen, mut late, mut last) = (Vec::new(), 0, (0.0, 0.0));
	while t.elapsed().as_secs_f64() < 2.0 {
		let begun = t.elapsed().as_secs_f64();
		let n = number(&mut h);
		let now = h.session().doc.active_scene().frame as i64 - 1;
		if seen.last() != Some(&n) && t.elapsed().as_secs_f64() > 0.4 {
			seen.push(n);
			last = (begun, t.elapsed().as_secs_f64());
			late = late.max(now - n);
		}
	}
	h.key("Space");
	fine(&mut h);
	assert!(seen.windows(2).all(|w| w[1] > w[0]), "{seen:?}");
	assert!(seen.len() > 12 && late <= 6, "{late} frames late: {seen:?}");
	// in real time: what is due when the last picture was begun, and not more than when it was done
	let (n, fps) = (*seen.last().unwrap() as f64, h.session().doc.active_scene().fps);
	assert!(n > last.0 * fps - 8.0 && n < last.1 * fps + 2.0, "between {last:?} seconds: {seen:?}");
}
/// Titles and scenes show along their strips what they are, and a changed one shows the change.
#[test]
fn pictures_on_strips() {
	r3d_comp::seq::render::attach();
	let mut h = window();
	h.start_scene();
	let doc = &mut h.session().doc;
	(doc.active_scene_mut().frame_start, doc.active_scene_mut().frame_end) = (1, 120);
	run(&mut h, "strip.add", json!({ "kind": "text", "name": "T", "text": "MMMMMMMM", "channel": 2, "frame": 1, "length": 120, "params": { "size": 200.0 } }));
	run(&mut h, "strip.add", json!({ "kind": "scene", "source": "Scene", "name": "S", "channel": 1, "frame": 1, "length": 120 }));
	h.point(5.0, 5.0);
	h.show("sequencer");
	let p = h.plane("sequencer").unwrap().body.center();
	h.point(p.x, p.y);
	h.key("Home");
	h.frames(3);
	// how bright the lower half of the strip is, from place to place
	let shades = |h: &mut Headless, name: &str| -> Vec<u8> {
		let q = at(h, name, 60.0);
		let (w, _, rgb) = h.picture().unwrap();
		(-60..60).flat_map(|x| (0..10).map(move |y| (x, y))).map(|(x, y)| rgb[((q.y as i32 + y) as usize * w + (q.x as i32 + x) as usize) * 3 + 1]).collect()
	};
	let t = shades(&mut h, "T");
	assert!(t.iter().filter(|c| **c > 150).count() > 40 && t.iter().filter(|c| **c < 20).count() > 200, "white letters on black: {t:?}");
	let s = shades(&mut h, "S");
	assert!(s.iter().max().unwrap() - s.iter().min().unwrap() > 60, "the cube with its shades: {s:?}");
	let name = "scene/strips/T/params/text";
	run(&mut h, "prop.set", json!({ "path": name, "value": "I" }));
	h.frames(3);
	let u = shades(&mut h, "T");
	assert!(u.iter().filter(|c| **c > 150).count() < t.iter().filter(|c| **c > 150).count(), "fewer letters");
	fine(&mut h);
}
#[test]
#[ignore = "timing"]
fn many_strips() {
	let mut h = window();
	let l: Vec<Json> = (0..500).map(|i| json!({ "id": "strip.add", "params": { "kind": if i % 3 == 0 { "text" } else { "color" }, "channel": 1 + i % 5, "frame": 1 + i / 5 * 20, "length": 20 } })).collect();
	for c in l {
		h.session().run(c["id"].as_str().unwrap(), c["params"].clone()).unwrap();
	}
	let p = h.plane("sequencer").unwrap().body.center();
	h.point(p.x, p.y);
	h.key("Home");
	h.frames(20);
	let t = std::time::Instant::now();
	h.frames(100);
	eprintln!("500 strips: {:.2} ms for a frame of the window", t.elapsed().as_secs_f64() * 10.0);
	h.key("A");
	h.key("G");
	let t = std::time::Instant::now();
	for i in 0..50 {
		h.point(p.x + i as f32 * 3.0, p.y);
	}
	eprintln!("moving all of them: {:.2} ms", t.elapsed().as_secs_f64() * 20.0);
	h.key("Esc");
	fine(&mut h);
}
