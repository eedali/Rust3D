//! The motion tracking editor: points set, followed and moved with the mouse, and the film in other editors.
use egui::{Modifiers, PointerButton, Vec2};
use r3d_core::{Image, Registry, Track};
use r3d_ui::headless::Headless;
use r3d_video::{Options, Writer};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

const W: usize = 480;
const H: usize = 270;
/// Every picture shows the spots two pixels further to the right and one further down.
fn film() -> PathBuf {
	let d = std::env::temp_dir().join(format!("r3d-track-ui-{}-{:?}", std::process::id(), std::thread::current().id()));
	std::fs::create_dir_all(&d).unwrap();
	let p = d.join("spots.mp4");
	let mut w = Writer::create(&p, W, H, 24.0, &Options { quality: 95, ..Default::default() }).unwrap();
	let h = |x: i32, y: i32, k: i32| ((x * 7919 + y * 104_729 + k * 31) as f32 * 0.618_034).fract().abs();
	for f in 0..20 {
		let px: Vec<u8> = (0..W * H).flat_map(|i| {
			let (x, y) = ((i % W) as f32 - 2.0 * f as f32 + 400.0, (i / W) as f32 - f as f32 + 400.0);
			let (gx, gy) = ((x / 40.0) as i32, (y / 40.0) as i32);
			let c = Vec2::new((gx as f32 + 0.3 + 0.4 * h(gx, gy, 1)) * 40.0, (gy as f32 + 0.3 + 0.4 * h(gx, gy, 2)) * 40.0);
			let v = 90.0 + 130.0 * (5.0 + 5.0 * h(gx, gy, 3) - (Vec2::new(x, y) - c).length()).clamp(0.0, 1.0);
			[v as u8, v as u8, (v * 0.8) as u8]
		}).collect();
		w.frame(&px).unwrap();
	}
	w.finish().unwrap();
	p
}
fn window() -> (Headless, String) {
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_geom::register(&mut r);
	r3d_nodes::register(&mut r);
	r3d_geonodes::register(&mut r);
	r3d_paint::register(&mut r);
	r3d_comp::register(&mut r);
	r3d_render::register(&mut r);
	r3d_track::register(&mut r);
	let mut h = Headless::new(Arc::new(r), None, [1400.0, 900.0], 1.0).unwrap();
	let n = h.session().run("image.open", json!({ "path": film() })).unwrap()["image"].as_str().unwrap().to_string();
	h.session().run("scene.set_frame", json!({ "frame": 1 })).ok();
	assert!(h.workspace("Motion Tracking"));
	h.frames(3);
	(h, n)
}
fn tracks(h: &mut Headless, clip: &str) -> Vec<Track> {
	let d = &h.session().doc;
	d.get(d.find::<Image>(clip).unwrap()).unwrap().tracking.tracks.to_vec()
}
#[test]
fn points_are_set_followed_and_moved() {
	let (mut h, clip) = window();
	let pic = h.shown(&clip).expect("the film is on the screen");
	let k = pic.width() / W as f32;
	// ---- Ctrl and a click: the nearest corner is taken
	h.hold(Modifiers::COMMAND | Modifiers::CTRL);
	h.click(pic.left() + 150.0 * k, pic.top() + 120.0 * k);
	h.click(pic.left() + 300.0 * k, pic.top() + 90.0 * k);
	h.hold(Modifiers::NONE);
	assert_eq!(h.errors(), Vec::<String>::new());
	let l = tracks(&mut h, &clip);
	assert_eq!((l.len(), l[0].selected, l[1].selected), (2, false, true));
	// ---- both, to the end
	h.key("A");
	h.key("Ctrl+T");
	assert_eq!(h.errors(), Vec::<String>::new());
	let l = tracks(&mut h, &clip);
	for t in &l {
		assert_eq!(t.span().unwrap(), (1, 20, 20), "{}", t.name);
		let (a, b) = (t.at(1).unwrap().at, t.at(20).unwrap().at);
		let d = Vec2::new((b.x - a.x) * W as f32, (a.y - b.y) * H as f32);
		assert!((d - Vec2::new(38.0, 19.0)).length() < 0.5, "{d:?}");
	}
	assert_eq!(h.session().doc.active_scene().frame, 20.0);
	keep(&mut h, "clip");
	// ---- one of them is drawn somewhere else, and back
	let from = h.spot(&format!("track:{}", l[0].name)).unwrap();
	h.click(from.x, from.y);
	assert_eq!(tracks(&mut h, &clip).iter().filter(|t| t.selected).count(), 1);
	h.drag(from, from + Vec2::new(20.0, 10.0), PointerButton::Primary);
	let moved = tracks(&mut h, &clip);
	let d = (moved[0].at(20).unwrap().at - l[0].at(20).unwrap().at) * glam::Vec2::new(pic.width(), pic.height());
	assert!((d - glam::Vec2::new(20.0, -10.0)).length() < 2.5, "{d:?}");
	assert!(moved[0].at(20).unwrap().key && moved[1] == l[1].clone().tap(|t| t.selected = false));
	h.key("Ctrl+Z");
	assert_eq!(tracks(&mut h, &clip)[0].markers, l[0].markers);
	// ---- a box round everything, then away with it
	h.drag(pic.left_top() + Vec2::splat(3.0), pic.right_bottom() - Vec2::splat(3.0), PointerButton::Primary);
	assert_eq!(tracks(&mut h, &clip).iter().filter(|t| t.selected).count(), 2);
	h.key("H");
	assert!(tracks(&mut h, &clip).iter().all(|t| t.hide));
	h.key("Alt+H");
	h.key("X");
	assert_eq!(h.errors(), Vec::<String>::new());
	assert!(tracks(&mut h, &clip).is_empty());
}
/// For a person who wants to see it: a picture of the window, when R3D_SHOTS names a folder.
fn keep(h: &mut Headless, name: &str) {
	if let Ok(d) = std::env::var("R3D_SHOTS") {
		let (w, hh, px) = h.picture().unwrap();
		image::save_buffer(std::path::Path::new(&d).join(format!("{name}.png")), &px, w as u32, hh as u32, image::ColorType::Rgb8).unwrap();
	}
}
trait Tap: Sized {
	fn tap(mut self, f: impl FnOnce(&mut Self)) -> Self {
		f(&mut self);
		self
	}
}
impl Tap for Track {}
#[test]
fn a_long_command_leaves_the_window_alone() {
	let (mut h, clip) = window();
	let c = h.shown(&clip).unwrap().center();
	h.point(c.x, c.y);
	h.patient(false);
	h.session().run("track.detect", json!({ "count": 30 })).unwrap();
	h.key("Ctrl+T");
	// it runs beside the window, which goes on drawing, and its result is one step
	for _ in 0..600 {
		h.frames(1);
		if tracks(&mut h, &clip)[0].markers.len() > 1 {
			break;
		}
		std::thread::sleep(std::time::Duration::from_millis(20));
	}
	h.frames(2);
	assert_eq!(h.errors(), Vec::<String>::new());
	let n: Vec<usize> = tracks(&mut h, &clip).iter().map(|t| t.markers.len()).collect();
	assert!(n.iter().filter(|n| **n == 20).count() * 2 > n.len(), "{n:?}");
	h.key("Ctrl+Z");
	assert!(tracks(&mut h, &clip).iter().all(|t| t.markers.len() == 1));
}
#[test]
fn the_image_editor_shows_the_frame() {
	let (mut h, clip) = window();
	h.show("image");
	h.only("image", json!([clip, false]));
	h.frames(2);
	let look = |h: &mut Headless| {
		h.frames(2);
		let r = h.shown(&clip).unwrap();
		let (w, _, px) = h.picture().unwrap();
		let y = r.center().y as usize;
		(r.left() as usize + 4..r.right() as usize - 4).map(|x| px[(y * w + x) * 3]).collect::<Vec<u8>>()
	};
	let a = look(&mut h);
	h.session().run("scene.set_frame", json!({ "frame": 12 })).unwrap();
	assert_ne!(a, look(&mut h));
}
