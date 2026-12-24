//! Every motion preset once: it shows, it moves, it goes away, and it is made of ordinary parts.
use r3d_2d::{Canvas, Picture, paint_drawing};
use r3d_core::*;
use serde_json::{Value as Json, json};
use std::sync::{Arc, LazyLock};

static REG: LazyLock<Arc<Registry>> = LazyLock::new(|| {
	let mut r = Registry::default();
	commands::register(&mut r);
	r3d_2d::register(&mut r);
	Arc::new(r)
});
const ALL: &[(&str, &str)] = &[
	("lower_third", r#"{"title": "Zoë Müller", "subtitle": "Director of photography", "style": "box"}"#),
	("lower_third", r#"{"title": "Sam Carter", "subtitle": "Director", "style": "bar", "accent": "orange"}"#),
	("title_card", r#"{"title": "The *Quiet* Engine", "subtitle": "A short film about noise"}"#),
	("title_card", r#"{"title": "Split Screen", "subtitle": "with a panel", "style": "split", "backdrop": true}"#),
	("list_reveal", r#"{"title": "Why it is fast", "items": ["Tiles", "Threads", "No waiting"], "marker": "check"}"#),
	("progress_ring", r#"{"value": 72, "label": "Finished"}"#),
	("progress_bar", r#"{"value": 0.4, "label": "Upload"}"#),
	("bar_chart", r#"{"title": "Sales", "values": [12, 30, 22, 41], "labels": ["Q1", "Q2", "Q3", "Q4"], "highlight": 3}"#),
	("bar_chart", r#"{"title": "Languages", "values": [1200, 800, 450], "labels": ["Rust", "C++", "Python"], "horizontal": true}"#),
	("line_chart", r#"{"title": "Visitors", "values": [3, 5, 4, 9, 12, 17], "labels": ["Jan", "Feb", "Mar", "Apr", "May", "Jun"], "dots": true}"#),
	("line_chart", r#"{"series": [{"name": "A", "values": [1, 4, 2, 6]}, {"name": "B", "values": [3, -1, 3, 2]}], "smooth": true}"#),
	("pie_chart", r#"{"title": "Time", "values": [50, 30, 20], "labels": ["Sleep", "Work", "Rest"]}"#),
	("timeline", r#"{"events": [{"date": "1994", "text": "First version"}, {"date": "2002", "text": "Open source"}, {"date": "2019", "text": "A new face"}, {"date": "2026", "text": "Now"}], "highlight": 3}"#),
	("stats", r#"{"stats": [{"value": 98, "label": "tests", "format": "{value:.0}"}, {"value": 0.42, "label": "less memory", "format": "{value:.0%}"}, {"value": 12.5, "label": "times faster", "format": "{value:.1}x"}]}"#),
	("counter", r#"{"to": 1250000, "label": "polygons"}"#),
	("countdown", r#"{"end_text": "Go!"}"#),
	("versus", r#"{"left": "Before", "right": "After", "left_value": 30, "right_value": 70}"#),
	("arrow", r#"{"label": "Look here"}"#),
	("circle", r#"{}"#),
	("underline", r#"{"style": "rough"}"#),
	("highlighter", r#"{}"#),
	("burst", r#"{}"#),
	("click", r#"{}"#),
	("key_press", r#"{"keys": ["Ctrl", "Shift", "S"], "label": "Save as"}"#),
	("speech", r#"{"text": "Hello! How are you today?"}"#),
	("kinetic_text", r#"{"text": "Make it *move*", "style": "slam"}"#),
	("kinetic_text", r#"{"text": "One word at a time", "style": "flash"}"#),
	("kinetic_text", r#"{"text": "Fit every line", "style": "stack"}"#),
	("kinetic_text", r#"{"text": "Wavy words", "style": "wave"}"#),
	("quote", r#"{"text": "Simple things should be simple, complex things should be possible.", "author": "Alan Kay"}"#),
	("transition", r#"{"style": "wipe"}"#),
	("transition", r#"{"style": "iris"}"#),
	("transition", r#"{"style": "clock"}"#),
	("transition", r#"{"style": "blinds"}"#),
	("transition", r#"{"style": "push", "direction": "up"}"#),
	("transition", r#"{"style": "fade"}"#),
];

fn session() -> Session {
	let mut s = Session::new(REG.clone());
	let c = s.doc.active_scene_mut();
	(c.frame, c.fps, c.render.width, c.render.height) = (10.0, 24.0, 1920, 1080);
	s
}
#[track_caller]
fn run(s: &mut Session, id: &str, p: Json) -> Json {
	match s.run(id, p) {
		Ok(j) => j,
		Err(e) => panic!("{id}: {e:#}"),
	}
}
fn show(s: &Session, t: f64, h: usize) -> Picture {
	let mut d = s.doc.clone();
	r3d_anim::Plan::new(&s.doc).apply(&mut d, t);
	let o = s.active().unwrap();
	let id = d.objects.get(o).unwrap().data_id::<Drawing>().unwrap();
	let k = Canvas::screen(d.drawings.get(id).unwrap(), h * 16 / 9, h);
	paint_drawing(&d, id, o, t, &k)
}
fn ink(p: &Picture) -> f32 {
	assert!(p.px.iter().all(|c| c.is_finite()));
	p.px.iter().map(|c| c.w).sum::<f32>() / p.px.len() as f32
}

#[test]
fn every_preset_comes_and_goes() {
	for (name, p) in ALL {
		let mut s = session();
		let mut p: Json = serde_json::from_str(p).unwrap();
		p["hold"] = json!(12);
		let j = run(&mut s, &format!("motion.{name}"), p.clone());
		let (a, b) = (j["start"].as_f64().unwrap(), j["shown"].as_f64().unwrap_or(0.0));
		assert_eq!(a, 10.0, "{name}");
		assert!(ink(&show(&s, a - 1.0, 90)) == 0.0, "{name} shows too early");
		let passing = matches!(*name, "transition" | "burst" | "click" | "countdown");
		let mid = ink(&show(&s, a + if passing { 8.0 } else { b - a + 1.0 }, 180));
		assert!(mid > 0.001, "{name} {p} shows nothing: {mid}");
		if *name == "transition" {
			let full = ink(&show(&s, j["cut"].as_f64().unwrap(), 90));
			assert!(full > 0.999, "{p} leaves holes: {full}");
		}
		let end = j["end"].as_f64().unwrap_or(b);
		assert!(ink(&show(&s, end + 3.0, 90)) < 1e-6, "{name} {p} stays: {}", ink(&show(&s, end + 3.0, 90)));
		// parts can be found and changed
		let path = j["path"].as_str().unwrap();
		assert!(s.doc.get_value(&format!("{path}/opacity")).is_ok(), "{path}");
		assert!(!j["strokes"].as_array().unwrap().is_empty());
	}
}
#[test]
fn numbers_reach_their_values() {
	let mut s = session();
	run(&mut s, "motion.bar_chart", json!({ "values": [10, 25], "labels": ["a", "b"], "duration": 20, "start": 1 }));
	let mut d = s.doc.clone();
	r3d_anim::Plan::new(&s.doc).apply(&mut d, 30.0);
	let id = d.drawings.ids()[0];
	let l = &d.drawings.get(id).unwrap().layers[0];
	let get = |n: &str, p: &str| l.frames[0].strokes.iter().find(|s| s.name == n).unwrap().params[p].f32();
	assert_eq!((get("Number 1", "value"), get("Number 2", "value")), (10.0, 25.0));
	assert!((get("Bar 2", "height") / get("Bar 1", "height") - 2.5).abs() < 1e-3);
	assert!(s.run("motion.bar_chart", json!({})).is_err() && s.run("motion.bar_chart", json!({ "values": [-1] })).is_err());
	assert!(format!("{:#}", s.run("motion.lower_third", json!({ "style": "round" })).unwrap_err()).contains("plain"));
}
#[test]
fn marks_find_their_target() {
	let mut s = session();
	run(&mut s, "motion.counter", json!({ "to": 5, "start": 1, "duration": 2 }));
	run(&mut s, "text.add", json!({ "text": "Target", "size": 100, "at": [400, 200], "name": "T", "align": "center" }));
	run(&mut s, "motion.highlighter", json!({ "target": "T", "start": 5, "duration": 5 }));
	let d = s.doc.drawings.get(s.doc.drawings.ids()[0]).unwrap();
	// behind the layer with the words
	let at = |n: &str| d.layers.iter().position(|l| l.name == n).unwrap();
	assert!(at("Highlighter") < at("Counter"));
	let m = &d.layers[at("Highlighter")].frames[0].strokes[0];
	let (a, b) = (m.params["from"].vec3(), m.params["to"].vec3());
	assert!(((a.x + b.x) * 0.5 - 400.0).abs() < 8.0 && a.y > 200.0 && a.y < 270.0, "{a} {b}");
	assert!(s.run("motion.circle", json!({ "target": "nobody" })).is_err());
	run(&mut s, "motion.transition", json!({ "from": "Counter", "to": "Highlighter", "style": "wipe", "start": 20, "duration": 10 }));
	run(&mut s, "motion.draw_on", json!({ "layer": "Highlighter", "strokes": ["*"], "start": 1, "duration": 10 }));
}
/// Pictures of all presets, two rows of three moments each: `target/look/motion_*.png`.
#[test]
#[ignore]
fn look() {
	let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/look");
	std::fs::create_dir_all(&dir).unwrap();
	let (w, h) = (480usize, 270usize);
	for (page, list) in ALL.chunks(9).enumerate() {
		let mut out = vec![0u8; w * 4 * h * list.len() * 4];
		for (row, (name, p)) in list.iter().enumerate() {
			let mut s = session();
			let j = run(&mut s, &format!("motion.{name}"), serde_json::from_str(p).unwrap());
			let (a, b) = (10.0, j["shown"].as_f64().unwrap_or(34.0));
			for (col, k) in [0.25, 0.5, 0.75, 1.05].into_iter().enumerate() {
				let mut p = show(&s, a + (b - a) * k, h);
				p.over(glam::Vec4::new(0.05, 0.07, 0.1, 1.0));
				let px = p.rgba8();
				for y in 0..h {
					let at = ((row * h + y) * w * 4 + col * w) * 4;
					out[at..at + w * 4].copy_from_slice(&px[y * w * 4..(y + 1) * w * 4]);
				}
			}
		}
		::image::save_buffer(dir.join(format!("motion_{page}.png")), &out, (w * 4) as u32, (h * list.len()) as u32, ::image::ExtendedColorType::Rgba8).unwrap();
	}
}
