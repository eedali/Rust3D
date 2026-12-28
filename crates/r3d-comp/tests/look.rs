//! What an edit looks like: single pixels that can be worked out by hand, exact pictures of films, kept pictures.
//! Renew the kept ones with `UPDATE_GOLDEN=1 cargo test -p r3d-comp --test look`.
mod common;
use common::*;
use r3d_comp::seq::{self, Ctx, Picture, no_scenes};
use r3d_core::*;
use serde_json::{Value as Json, json};

struct Shown {
	w: usize,
	h: usize,
	px: std::sync::Arc<Vec<u8>>,
	problems: Vec<String>,
}
impl Shown {
	/// Pixel at a share of the picture from the upper left corner.
	fn at(&self, x: f64, y: f64) -> [u8; 4] {
		let i = ((y * self.h as f64) as usize * self.w + (x * self.w as f64) as usize) * 4;
		self.px[i..i + 4].try_into().unwrap()
	}
	fn rgb(&self) -> Vec<u8> {
		self.px.as_chunks::<4>().0.iter().flat_map(|c| [c[0], c[1], c[2]]).collect()
	}
}
fn see(s: &Session, t: f64, clear: bool) -> Shown {
	let mut f = no_scenes;
	let mut c = Ctx { transparent: clear, ..Ctx::new(None, &mut f) };
	let (w, h) = seq::size_of(s.doc.active_scene());
	let p = seq::frame(&s.doc, t, (w, h), &mut c);
	Shown { w, h, px: p.rgba8(), problems: c.problems }
}
#[track_caller]
fn near(a: [u8; 4], b: [u8; 4], tol: i32) {
	assert!(a.iter().zip(&b).all(|(a, b)| (*a as i32 - *b as i32).abs() <= tol), "{a:?} instead of {b:?}");
}
/// Colours are given as light; what is asked for here is what the screen gets.
fn shown(c: [f32; 4]) -> [f32; 4] {
	let f = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
	[f(c[0]), f(c[1]), f(c[2]), c[3]]
}
fn add(s: &mut Session, name: &str, ch: i32, from: i64, to: i64, c: [f32; 4]) {
	run(s, "strip.add", json!({ "kind": "color", "name": name, "channel": ch, "frame": from, "length": to - from, "params": { "color": shown(c) } }));
}
fn set(s: &mut Session, n: &str, v: Json) {
	run(s, "strip.set", json!({ "strips": [n], "values": v }));
}
#[test]
fn mixing() {
	let mut s = session();
	add(&mut s, "a", 1, 1, 100, [0.8, 0.4, 0.2, 1.0]);
	add(&mut s, "b", 2, 1, 100, [0.2, 0.6, 0.4, 1.0]);
	near(see(&s, 5.0, false).at(0.5, 0.5), [51, 153, 102, 255], 1);
	set(&mut s, "b", json!({ "opacity": 0.25 }));
	near(see(&s, 5.0, false).at(0.5, 0.5), [166, 115, 64, 255], 1);
	set(&mut s, "b", json!({ "opacity": 1.0, "blend": "multiply" }));
	near(see(&s, 5.0, false).at(0.5, 0.5), [41, 61, 20, 255], 1);
	set(&mut s, "b", json!({ "blend": "screen" }));
	near(see(&s, 5.0, false).at(0.5, 0.5), [214, 194, 133, 255], 1);
	set(&mut s, "b", json!({ "blend": "normal", "mute": true }));
	near(see(&s, 5.0, false).at(0.5, 0.5), [204, 102, 51, 255], 1);
	run(&mut s, "strip.channel", json!({ "channel": 1, "mute": true }));
	near(see(&s, 5.0, false).at(0.5, 0.5), [0, 0, 0, 255], 0);
	near(see(&s, 5.0, true).at(0.5, 0.5), [0, 0, 0, 0], 0);
	// outside of all strips
	near(see(&s, 100.0, false).at(0.5, 0.5), [0, 0, 0, 255], 0);
	// fades: halfway through ten frames
	run(&mut s, "strip.channel", json!({ "channel": 1, "mute": false }));
	run(&mut s, "strip.fade", json!({ "strips": ["a"], "fade_in": 10 }));
	near(see(&s, 5.0, false).at(0.5, 0.5), [92, 46, 23, 255], 1);
	// keys: from nothing to everything over ten frames
	run(&mut s, "strip.fade", json!({ "strips": ["a"], "fade_in": 0 }));
	key(&mut s, "strips/a/opacity", &[(1.0, 0.0, "linear"), (11.0, 1.0, "linear")]);
	near(see(&s, 6.0, false).at(0.5, 0.5), [102, 51, 26, 255], 1);
	near(see(&s, 11.0, false).at(0.5, 0.5), [204, 102, 51, 255], 1);
}
#[test]
fn places() {
	// a picture of 40 by 20: left half red, right half green, top row blue
	let p = dir().join("sides.png");
	let v: Vec<u8> = (0..20).flat_map(|y| (0..40).flat_map(move |x| if y < 5 { [0, 0, 255, 255] } else if x < 20 { [255, 0, 0, 255] } else { [0, 255, 0, 255] })).collect();
	::image::save_buffer(&p, &v, 40, 20, ::image::ExtendedColorType::Rgba8).unwrap();
	let mut s = session();
	run(&mut s, "strip.add_image", json!({ "path": text(&p), "frame": 1, "length": 50 }));
	let (red, green, blue, none) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [0, 0, 0, 0]);
	let v = |s: &Session| see(s, 1.0, true);
	// 320x180: it fills 320x160 in the middle
	let p = v(&s);
	near(p.at(0.25, 0.6), red, 1);
	near(p.at(0.75, 0.6), green, 1);
	near(p.at(0.5, 0.12), blue, 1);
	near(p.at(0.5, 0.02), none, 0);
	set(&mut s, "sides", json!({ "fit": "fill" }));
	near(v(&s).at(0.5, 0.02), blue, 1);
	set(&mut s, "sides", json!({ "fit": "original" }));
	near(v(&s).at(0.45, 0.52), red, 1);
	near(v(&s).at(0.4, 0.5), none, 0);
	// 60 pixels to the right and 30 up
	set(&mut s, "sides", json!({ "position": [60, 30] }));
	let p = v(&s);
	near(p.at((160.0 + 50.0) / 320.0, 60.0 / 180.0), red, 1);
	near(p.at((160.0 + 70.0) / 320.0, 60.0 / 180.0), green, 1);
	near(p.at(0.5, 0.5), none, 0);
	set(&mut s, "sides", json!({ "position": [0, 0], "mirror_x": true, "mirror_y": true }));
	let p = v(&s);
	near(p.at(0.47, 0.5), green, 1);
	near(p.at(0.5, 98.0 / 180.0), blue, 1);
	// a quarter turn to the left: what was right is on top
	set(&mut s, "sides", json!({ "mirror_x": false, "mirror_y": false, "scale": [4, 4], "rotation": std::f64::consts::FRAC_PI_2 }));
	let p = v(&s);
	near(p.at(0.52, 40.0 / 180.0), green, 1);
	near(p.at(0.52, 140.0 / 180.0), red, 1);
	near(p.at((160.0 - 35.0) / 320.0, 0.5), blue, 1);
	// without its top row
	set(&mut s, "sides", json!({ "rotation": 0, "scale": [1, 1], "crop": [0, 20, 0, 5], "fit": "stretch" }));
	let p = v(&s);
	for (x, y) in [(0.01, 0.01), (0.99, 0.99), (0.5, 0.5)] {
		near(p.at(x, y), red, 1);
	}
	run(&mut s, "strip.transform", json!({ "strips": ["sides"], "reset": true, "fit": "fit", "scale": [0.5, 0.5] }));
	near(v(&s).at(0.2, 0.5), none, 0);
	near(v(&s).at(0.3, 0.55), red, 1);
}
#[test]
fn transitions() {
	let mut s = session();
	add(&mut s, "a", 1, 1, 21, [1.0, 0.0, 0.0, 1.0]);
	add(&mut s, "b", 2, 11, 31, [0.0, 0.0, 1.0, 1.0]);
	run(&mut s, "strip.add", json!({ "kind": "cross", "strips": ["a", "b"], "name": "x" }));
	// frame 15 is 4.5 of 10
	let half = |s: &mut Session, kind: &str, p: Json, at: (f64, f64)| {
		run(s, "strip.delete", json!({ "strips": ["x"] }));
		run(s, "strip.add", json!({ "kind": kind, "strips": ["a", "b"], "name": "x", "params": p }));
		see(s, 15.0, false).at(at.0, at.1)
	};
	near(see(&s, 15.0, false).at(0.5, 0.5), [140, 0, 115, 255], 1);
	near(half(&mut s, "gamma_cross", json!({}), (0.5, 0.5)), [189, 0, 171, 255], 1);
	near(half(&mut s, "dip", json!({}), (0.5, 0.5)), [26, 0, 0, 255], 1);
	near(half(&mut s, "wipe", json!({ "blur": 0.0 }), (0.44, 0.5)), [0, 0, 255, 255], 1);
	near(half(&mut s, "wipe", json!({ "blur": 0.0 }), (0.46, 0.5)), [255, 0, 0, 255], 1);
	near(half(&mut s, "wipe", json!({ "blur": 0.0, "shape": "iris" }), (0.5, 0.5)), [0, 0, 255, 255], 1);
	near(half(&mut s, "wipe", json!({ "blur": 0.0, "shape": "iris", "direction": "out" }), (0.5, 0.5)), [255, 0, 0, 255], 1);
	near(half(&mut s, "wipe", json!({ "blur": 0.0, "shape": "clock" }), (0.6, 0.2)), [0, 0, 255, 255], 1);
	near(half(&mut s, "wipe", json!({ "blur": 0.0, "shape": "clock" }), (0.4, 0.2)), [255, 0, 0, 255], 1);
	near(half(&mut s, "push", json!({}), (0.5, 0.5)), [255, 0, 0, 255], 1);
	near(half(&mut s, "push", json!({}), (0.6, 0.5)), [0, 0, 255, 255], 1);
	near(half(&mut s, "add", json!({}), (0.5, 0.5)), [255, 0, 255, 255], 1);
	near(half(&mut s, "subtract", json!({}), (0.5, 0.5)), [255, 0, 0, 255], 1);
	near(half(&mut s, "alpha_over", json!({ "strength": 0.5 }), (0.5, 0.5)), [128, 0, 128, 255], 1);
	near(half(&mut s, "alpha_under", json!({}), (0.5, 0.5)), [255, 0, 0, 255], 1);
	near(half(&mut s, "zoom", json!({}), (0.5, 0.5)), [140, 0, 115, 255], 1);
	// the strips themselves do not show while an effect uses them, and do before and after
	near(see(&s, 5.0, false).at(0.5, 0.5), [255, 0, 0, 255], 1);
	near(see(&s, 25.0, false).at(0.5, 0.5), [0, 0, 255, 255], 1);
	// split in the middle it goes on where it was
	half(&mut s, "cross", json!({}), (0.5, 0.5));
	run(&mut s, "strip.split", json!({ "strips": ["a", "b"], "frame": 15 }));
	near(see(&s, 13.0, false).at(0.5, 0.5), [191, 0, 64, 255], 1);
	near(see(&s, 15.0, false).at(0.5, 0.5), [140, 0, 115, 255], 1);
	near(see(&s, 19.0, false).at(0.5, 0.5), [38, 0, 217, 255], 1);
}
#[test]
fn changes_below_and_inside() {
	let mut s = session();
	add(&mut s, "a", 1, 1, 50, [0.5, 0.25, 0.25, 1.0]);
	run(&mut s, "strip.add", json!({ "kind": "adjustment", "frame": 1, "length": 49, "name": "adj" }));
	run(&mut s, "strip.add_modifier", json!({ "strips": ["adj"], "kind": "levels", "params": { "white": 0.5 } }));
	near(see(&s, 1.0, false).at(0.5, 0.5), [255, 128, 128, 255], 1);
	// half of it
	set(&mut s, "adj", json!({ "opacity": 0.5 }));
	near(see(&s, 1.0, false).at(0.5, 0.5), [191, 96, 96, 255], 1);
	set(&mut s, "adj", json!({ "opacity": 1.0 }));
	// only where another strip is bright
	run(&mut s, "strip.add", json!({ "kind": "color", "name": "m", "frame": 1, "length": 49, "params": { "gradient": "linear", "angle": -std::f64::consts::FRAC_PI_2 } }));
	set(&mut s, "m", json!({ "mute": true }));
	set(&mut s, "adj", json!({ "modifiers/Levels/params/mask_strip": "m" }));
	let p = see(&s, 1.0, false);
	assert!(p.at(0.02, 0.5)[0] < 135 && p.at(0.98, 0.5)[0] > 245, "{:?} {:?}", p.at(0.02, 0.5), p.at(0.98, 0.5));
	// a mask on the strip itself
	let mut s = session();
	add(&mut s, "a", 1, 1, 50, [1.0, 1.0, 1.0, 1.0]);
	run(&mut s, "strip.add_modifier", json!({ "strips": ["a"], "kind": "mask", "params": { "shape": "box", "center": [0.25, 0.75], "size": [0.5, 0.5], "feather": 0.0 } }));
	let p = see(&s, 1.0, true);
	near(p.at(0.25, 0.25), [255; 4], 1);
	near(p.at(0.75, 0.25), [0; 4], 0);
	near(p.at(0.25, 0.75), [0; 4], 0);
	// metas: inside at double speed, faded as one
	let mut s = session();
	add(&mut s, "r", 1, 1, 11, [1.0, 0.0, 0.0, 1.0]);
	add(&mut s, "g", 1, 11, 21, [0.0, 1.0, 0.0, 1.0]);
	run(&mut s, "strip.meta_make", json!({ "strips": ["r", "g"] }));
	near(see(&s, 8.0, false).at(0.5, 0.5), [255, 0, 0, 255], 1);
	run(&mut s, "strip.speed", json!({ "strips": ["Meta"], "speed": 2 }));
	near(see(&s, 8.0, false).at(0.5, 0.5), [0, 255, 0, 255], 1);
	near(see(&s, 11.0, false).at(0.5, 0.5), [0, 0, 0, 255], 1);
	set(&mut s, "Meta", json!({ "opacity": 0.5 }));
	near(see(&s, 8.0, false).at(0.5, 0.5), [0, 128, 0, 255], 1);
	// cameras: one of the channels
	let mut s = session();
	add(&mut s, "one", 1, 1, 50, [1.0, 0.0, 0.0, 1.0]);
	add(&mut s, "two", 2, 1, 50, [0.0, 1.0, 0.0, 1.0]);
	run(&mut s, "strip.add", json!({ "kind": "multicam", "frame": 1, "length": 49 }));
	near(see(&s, 8.0, false).at(0.5, 0.5), [255, 0, 0, 255], 1);
	set(&mut s, "Multicam", json!({ "params/channel": 2 }));
	near(see(&s, 8.0, false).at(0.5, 0.5), [0, 255, 0, 255], 1);
}
#[test]
fn exact_pictures_of_films() {
	let (a, b) = (film("one", [180, 40, 40]), film("two", [40, 40, 180]));
	let mut s = session();
	run(&mut s, "strip.add_files", json!({ "paths": [text(&a), text(&b)], "frame": 1 }));
	let n = |s: &Session, t: f64| {
		let p = see(s, t, false);
		assert!(p.problems.is_empty(), "{:?}", p.problems);
		let c = p.at(0.5, 0.8);
		(if c[0] > c[2] { 'a' } else { 'b' }, number(&p.rgb(), p.w, p.h))
	};
	for t in [1.0, 2.0, 30.0, 60.0, 61.0, 62.0, 120.0, 45.0, 3.0] {
		let i = t as usize - 1;
		assert_eq!(n(&s, t), (if i < 60 { 'a' } else { 'b' }, i % 60), "frame {t}");
	}
	run(&mut s, "strip.trim", json!({ "strips": ["one*"], "edge": "left", "frames": 13 }));
	assert_eq!(n(&s, 14.0), ('a', 13));
	run(&mut s, "strip.slip", json!({ "strips": ["one"], "frames": -5 }));
	assert_eq!(n(&s, 14.0), ('a', 8));
	run(&mut s, "strip.speed", json!({ "strips": ["two"], "speed": 2 }));
	assert_eq!((n(&s, 61.0), n(&s, 62.0), n(&s, 90.0)), (('b', 0), ('b', 2), ('b', 58)));
	run(&mut s, "strip.reverse", json!({ "strips": ["two"] }));
	assert_eq!((n(&s, 61.0), n(&s, 90.0)), (('b', 59), ('b', 1)));
	run(&mut s, "strip.speed", json!({ "strips": ["two"], "speed": -1 }));
	assert_eq!((n(&s, 61.0), n(&s, 62.0), n(&s, 120.0)), (('b', 59), ('b', 58), ('b', 0)));
	set(&mut s, "two", json!({ "strobe": 5 }));
	assert_eq!((n(&s, 61.0), n(&s, 65.0), n(&s, 66.0)), (('b', 59), ('b', 59), ('b', 54)));
	// a film that is missing is told, and the rest still shows
	set(&mut s, "two", json!({ "path": "//gone.mp4" }));
	let p = see(&s, 70.0, false);
	assert!(p.problems.len() == 1 && p.problems[0].starts_with("two: ") && p.problems[0].contains("gone.mp4"), "{:?}", p.problems);
	// slower scenes show every other picture
	let mut s = session();
	run(&mut s, "strip.add_movie", json!({ "path": text(&a), "frame": 1 }));
	s.doc.active_scene_mut().fps = 12.0;
	assert_eq!((n(&s, 2.0), n(&s, 3.0)), (('a', 2), ('a', 4)));
}
#[test]
fn numbered_pictures() {
	let d = dir().join("row");
	std::fs::create_dir_all(&d).unwrap();
	for i in [5usize, 6, 7, 9] {
		::image::save_buffer(d.join(format!("p_{i:03}.png")), &stamp(i, 160, 90, [90, 90, 90]), 160, 90, ::image::ExtendedColorType::Rgb8).unwrap();
	}
	let mut s = session();
	run(&mut s, "strip.add_image", json!({ "path": text(&d.join("p_###.png")), "frame": 1 }));
	assert_eq!((strip(&s, "p").kind.as_str(), strip(&s, "p").length), ("images", 5.0));
	let n = |s: &Session, t| { let p = see(s, t, false); (number(&p.rgb(), p.w, p.h), p.problems.len()) };
	assert_eq!([n(&s, 1.0), n(&s, 3.0), n(&s, 4.0), n(&s, 5.0)], [(5, 0), (7, 0), (7, 1), (9, 0)]);
}
#[test]
fn scenes_come_from_outside() {
	let mut s = session();
	let other = s.doc.add(Scene { name: "Other".into(), frame_start: 10, frame_end: 57, fps: 48.0, ..Default::default() });
	s.doc.scenes.get_mut(other).unwrap().render.width = 160;
	s.doc.scenes.get_mut(other).unwrap().render.height = 90;
	run(&mut s, "strip.add", json!({ "kind": "scene", "source": "Other", "frame": 5 }));
	// 48 frames at 48 per second are 24 of ours
	assert_eq!(strip(&s, "Other").length, 24.0);
	let mut asked = Vec::new();
	let mut f = |x: &seq::Shot| {
		asked.push((x.time, x.width, x.height));
		Ok(Picture::rgb(x.width, x.height, &[200u8, 100, 50].repeat(x.width * x.height)))
	};
	let mut c = Ctx::new(None, &mut f);
	let p = seq::frame(&s.doc, 7.0, (320, 180), &mut c);
	assert_eq!(&p.rgba8()[..4], [200, 100, 50, 255]);
	// the same again is not rendered twice
	seq::frame(&s.doc, 7.0, (320, 180), &mut c);
	assert_eq!(asked, [(14.0, 160, 90)]);
	let mut dark = |_: &seq::Shot| anyhow::bail!("no light");
	let mut c = Ctx::new(None, &mut dark);
	seq::frame(&s.doc, 8.0, (320, 180), &mut c);
	assert_eq!(c.problems, ["Other: no light"]);
}
fn golden(name: &str, p: &Shown) {
	let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(format!("{name}.png"));
	if std::env::var_os("UPDATE_GOLDEN").is_some() {
		::image::save_buffer(&path, &p.px, p.w as u32, p.h as u32, ::image::ExtendedColorType::Rgba8).unwrap();
		return;
	}
	let old = ::image::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).into_rgba8();
	assert_eq!(old.dimensions(), (p.w as u32, p.h as u32));
	let off: Vec<i32> = old.as_raw().iter().zip(p.px.iter()).map(|(a, b)| (*a as i32 - *b as i32).abs()).collect();
	let (worst, sum) = (*off.iter().max().unwrap(), off.iter().map(|v| *v as u64).sum::<u64>());
	assert!(worst <= 6 && sum < p.px.len() as u64 / 20, "{name} differs: worst {worst}, sum {sum}");
}
/// A gradient with coloured discs, to see what grading does.
fn chart(s: &mut Session, name: &str, ch: i32) {
	let p = dir().join("chart.png");
	if !p.exists() {
		let v: Vec<u8> = (0..180)
			.flat_map(|y| {
				(0..320).flat_map(move |x| {
					let (dx, dy) = ((x % 80) as f32 - 40.0, (y % 60) as f32 - 30.0);
					let h = (x / 80 + y / 60 * 4) as f32 / 12.0 * std::f32::consts::TAU;
					if dx * dx + dy * dy < 500.0 { [0.0, 2.1, 4.2].map(|k| ((h + k).cos() * 100.0 + 140.0) as u8) } else { [(x * 255 / 320) as u8; 3] }
				})
			})
			.collect();
		::image::save_buffer(&p, &v, 320, 180, ::image::ExtendedColorType::Rgb8).unwrap();
	}
	run(s, "strip.add_image", json!({ "path": text(&p), "name": name, "channel": ch, "frame": 1, "length": 100 }));
}
#[test]
fn kept_pictures() {
	// titles
	let mut s = session();
	run(&mut s, "strip.add", json!({ "kind": "color", "frame": 1, "length": 100, "params": { "color": [0.02, 0.05, 0.2, 1.0], "color_to": [0.4, 0.1, 0.2, 1.0], "gradient": "linear", "angle": 0.6 } }));
	run(&mut s, "strip.add", json!({ "kind": "text", "text": "Title of a film", "frame": 1, "params": { "size": 34, "weight": 700, "location": [0.5, 0.66], "shadow": 4, "shadow_blur": 3 } }));
	run(&mut s, "strip.add", json!({ "kind": "text", "text": "with a line around", "frame": 1, "params": { "size": 22, "location": [0.5, 0.42], "outline": 2, "color": [1.0, 0.8, 0.1, 1.0] } }));
	run(&mut s, "strip.add", json!({ "kind": "text", "text": "Lower third", "frame": 1, "params": { "size": 16, "location": [0.05, 0.08], "align": "left", "anchor": "bottom", "background": "box", "background_color": [0.0, 0.3, 0.5, 0.8] } }));
	set(&mut s, "with*", json!({ "rotation": 0.12, "opacity": 0.8 }));
	let p = see(&s, 5.0, false);
	// (the letters are those of the system)
	if cfg!(windows) {
		golden("titles", &p);
	}
	// modifiers, nine beside each other
	let mut s = session();
	let l: [(&str, Json); 12] = [
		("color_balance", json!({ "lift": [0.8, 0.9, 1.3, 1.0], "gain": [1.2, 1.0, 0.8, 1.0] })),
		("curves", json!({ "curve": [0.0, 0.0, 0.3, 0.1, 0.7, 0.9, 1.0, 1.0] })),
		("hue_correct", json!({ "saturation_curve": [0.0, 0.0, 0.3, 0.5, 0.7, 1.0, 1.0, 0.0] })),
		("white_balance", json!({ "temperature": 0.6 })),
		("tone_map", json!({ "curve_kind": "aces", "exposure": 1.0 })),
		("hue_saturation", json!({ "hue": 1.5, "saturation": 1.4 })),
		("vignette", json!({ "amount": 0.9 })),
		("sharpen", json!({ "amount": 2.0, "size": 4.0 })),
		("chroma_key", json!({ "color": [0.1, 0.7, 0.2, 1.0] })),
		("blur", json!({ "size": 30.0 })),
		("pixelate", json!({ "size": 40.0 })),
		("glow", json!({})),
	];
	for (i, (k, p)) in l.into_iter().enumerate() {
		let n = format!("c{i}");
		chart(&mut s, &n, i as i32 + 1);
		let (x, y) = ((i % 4) as f64 * 80.0 - 120.0, 60.0 - (i / 4) as f64 * 60.0);
		set(&mut s, &n, json!({ "scale": [0.24, 0.24], "position": [x, y] }));
		run(&mut s, "strip.add_modifier", json!({ "strips": [n], "kind": k, "params": p }));
	}
	let p = see(&s, 1.0, false);
	assert!(p.problems.is_empty(), "{:?}", p.problems);
	golden("modifiers", &p);
}
#[test]
fn small_and_large_look_alike() {
	// the preview paints a quarter of the size: averages must agree
	let mut s = session();
	chart(&mut s, "c", 1);
	set(&mut s, "c", json!({ "scale": [0.7, 0.7], "rotation": 0.4, "position": [20, -10] }));
	run(&mut s, "strip.add", json!({ "kind": "text", "text": "Big", "frame": 1, "params": { "size": 90 } }));
	run(&mut s, "strip.add", json!({ "kind": "blur", "strips": ["c"], "params": { "size": [6, 6] } }));
	let mut f = no_scenes;
	let mut c = Ctx::new(None, &mut f);
	let (a, b) = (seq::frame(&s.doc, 5.0, (320, 180), &mut c).rgba8(), seq::frame(&s.doc, 5.0, (80, 45), &mut c).rgba8());
	let mut off = 0.0;
	for y in 0..45 {
		for x in 0..80 {
			for k in 0..3 {
				let m = (0..16).map(|i| a[((y * 4 + i / 4) * 320 + x * 4 + i % 4) * 4 + k] as f64).sum::<f64>() / 16.0;
				off += (m - b[(y * 80 + x) * 4 + k] as f64).abs();
			}
		}
	}
	let off = off / (80.0 * 45.0 * 3.0);
	assert!(off < 2.5, "{off}");
}
