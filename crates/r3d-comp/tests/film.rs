//! From files to a finished film, as an agent does it; and how fast it goes.
mod common;
use common::*;
use r3d_comp::seq::{self, Ctx, no_scenes};
use r3d_core::*;
use serde_json::{Value as Json, json};
use std::time::Instant;

/// Four beats a bar at 120 per minute, eight seconds.
fn drum() -> std::path::PathBuf {
	let p = dir().join("drum.wav");
	let v: Vec<f32> = (0..48000 * 8)
		.map(|i| {
			let x = (i as f64 / 48000.0).rem_euclid(0.5);
			((-x * 30.0).exp() * (x * 100.0 * std::f64::consts::TAU).sin() * 0.7) as f32
		})
		.collect();
	r3d_video::write_wav(&p, 48000, 1, &v, 16).unwrap();
	p
}
#[test]
fn an_agent_cuts_a_film() {
	let (a, b, music) = (film("one", [180, 40, 40]), film("two", [40, 40, 180]), drum());
	let still = dir().join("still.png");
	::image::save_buffer(&still, &stamp(200, 320, 180, [40, 160, 40]), 320, 180, ::image::ExtendedColorType::Rgb8).unwrap();
	let out = dir().join(format!("cut-{}.mp4", std::process::id()));
	let mut s = session();
	let list: Vec<(&str, Json)> = vec![
		("strip.add_sound", json!({ "path": text(&music), "frame": 1, "name": "Music" })),
		// 24 frames per second, 12 per beat: a cut on every fourth
		("strip.mark_beats", json!({ "strip": "Music", "every": 4 })),
		("strip.add_files", json!({ "paths": [text(&a), text(&b), text(&still)], "frame": 1, "channel": 2, "sound": false })),
		("strip.to_markers", json!({ "strips": ["one", "two", "still"], "markers": "beat*" })),
		("strip.transition", json!({ "strips": ["one", "two"], "kind": "cross", "length": 8, "sound": false })),
		("strip.add", json!({ "kind": "text", "text": "Made by a script", "name": "Title", "frame": 1, "length": 36, "params": { "size": 28, "location": [0.5, 0.5], "outline": 2 } })),
		("strip.fade", json!({ "strips": ["Title"], "fade_out": 10 })),
		("strip.normalize", json!({ "strips": ["Music"], "target": -18 })),
		("strip.fade", json!({ "strips": ["Music"], "fade_out": 24 })),
		("scene.set_range", json!({ "start": 1, "end": 120 })),
		("strip.list", json!({})),
		("strip.export", json!({ "path": text(&out) })),
	];
	let list: Vec<(String, Json)> = list.into_iter().filter(|x| REG.get(x.0).is_some()).map(|(i, p)| (i.to_string(), p)).collect();
	let (from, to) = (1, 120);
	s.doc.active_scene_mut().frame_start = from;
	s.doc.active_scene_mut().frame_end = to;
	let r = s.batch("Cut a film", list).unwrap_or_else(|e| panic!("{e:#}"));
	let last = r.last().unwrap();
	assert_eq!(last["frames"], 120);
	assert_eq!(last["problems"], json!([]));
	let marks: Vec<f64> = s.doc.active_scene().markers.iter().map(|m| m.frame).collect();
	assert!(marks.len() == 4 && marks.windows(2).all(|w| (w[1] - w[0] - 48.0).abs() <= 1.0), "{marks:?}");
	let cut = strip(&s, "two").start;
	assert_eq!((cut, strip(&s, "one").start), (marks[1], marks[0]));
	// one step back and everything is gone
	s.undo();
	assert!(s.doc.active_scene().strips.is_empty());

	let mut r = r3d_video::Reader::open(&out).unwrap();
	assert_eq!((r.info.width, r.info.height, r.info.fps), (320, 180, 24.0));
	let mut n = 0;
	let first = marks[0] as i64 - 1;
	while let Some((_, p)) = r.next().unwrap() {
		let i = n - first;
		let c = &p[(150 * 320 + 160) * 3..][..3];
		if (0..40).contains(&i) {
			assert_eq!((number(&p, 320, 180), c[0] > 120), (i as usize, true), "picture {n}");
		} else if (56..90).contains(&i) {
			assert_eq!((number(&p, 320, 180), c[2] > 120), ((n + 1 - cut as i64) as usize, true), "picture {n}");
		}
		// the title in the middle
		let mid = &p[90 * 320 * 3..91 * 320 * 3];
		if !(24..36).contains(&n) {
			assert_eq!(mid.iter().filter(|v| **v > 230).count() > 20, n < 24, "title at {n}");
		}
		n += 1;
	}
	assert_eq!(n, 120);
	let (rate, ch, v) = r3d_video::Reader::sound(&out).unwrap().unwrap();
	assert_eq!((rate, ch), (48000, 2));
	// beats are where they were
	let loud = |t: f64| v[(t * 48000.0) as usize * 2..][..4800].iter().fold(0.0f32, |m, x| m.max(x.abs()));
	assert!(loud(1.0) > 0.1 && loud(1.4) < loud(1.0) * 0.1, "{} {}", loud(1.0), loud(1.4));
	drop(r);
	let _ = std::fs::remove_file(out);
}
#[test]
fn proxies_stand_in() {
	let a = film("one", [180, 40, 40]);
	seq::media::set_proxy_folder(Some(dir().join("proxies")));
	let mut s = session();
	run(&mut s, "strip.add_movie", json!({ "path": text(&a), "frame": 1 }));
	run(&mut s, "strip.make_proxies", json!({ "strips": ["one"], "height": 270, "wait": true }));
	let mut f = no_scenes;
	let mut c = Ctx { draft: true, ..Ctx::new(None, &mut f) };
	for t in [40.0, 41.0, 5.0] {
		let p = seq::frame(&s.doc, t, (320, 180), &mut c);
		assert_eq!(number(&p.rgb8(), 320, 180), t as usize - 1);
	}
	assert!(c.problems.is_empty());
	assert!(seq::media::proxy(&a).is_some());
}
/// Pictures as large as people work with, made once.
fn big(name: &str, k: usize) -> std::path::PathBuf {
	let p = dir().join(format!("{name}-1080.mp4"));
	if !p.exists() {
		let part = dir().join(format!("{name}.part.mp4"));
		let o = r3d_video::Options { quality: 80, ..Default::default() };
		let mut w = r3d_video::Writer::create(&part, 1920, 1080, 24.0, &o).unwrap();
		for n in 0..96 {
			let mut v = vec![0u8; 1920 * 1080 * 3];
			for (i, c) in v.as_chunks_mut::<3>().0.iter_mut().enumerate() {
				let (x, y) = (i % 1920, i / 1920);
				*c = [((x + n * 8) / 4 * k) as u8, (y / 3 + n * 2) as u8, ((x ^ y) >> 2) as u8];
			}
			w.frame(&v).unwrap();
		}
		w.finish().unwrap();
		std::fs::rename(&part, &p).unwrap();
	}
	p
}
#[test]
fn full_size_films_in_time() {
	let (a, b) = (big("a", 1), big("b", 2));
	let mut s = session();
	(s.doc.active_scene_mut().render.width, s.doc.active_scene_mut().render.height) = (1920, 1080);
	run(&mut s, "strip.add_movie", json!({ "path": text(&a), "frame": 1, "channel": 1 }));
	run(&mut s, "strip.add_movie", json!({ "path": text(&b), "frame": 1, "channel": 2 }));
	let t = Instant::now();
	let mut r = r3d_video::Reader::open(&a).unwrap();
	(0..90).for_each(|n| _ = r.to(n, n, &mut |_, f| _ = std::hint::black_box(f)).unwrap());
	println!("reading alone: {:.1} pictures per second", 90.0 / t.elapsed().as_secs_f64());
	drop(r);
	let play = |s: &Session, what: &str, size: (usize, usize)| {
		seq::close();
		let mut f = no_scenes;
		let mut c = Ctx::new(None, &mut f);
		let t = Instant::now();
		let mut worst = 0.0f64;
		for i in 0..90 {
			let t = Instant::now();
			seq::ahead(&s.doc, 2.0 + i as f64, 6, 1.0, size, None, false);
			let p = seq::frame(&s.doc, 1.0 + i as f64, size, &mut c);
			std::hint::black_box(&p);
			if i > 5 {
				worst = worst.max(t.elapsed().as_secs_f64() * 1000.0);
			}
		}
		assert!(c.problems.is_empty(), "{:?}", c.problems);
		println!("{what}: {:.1} pictures per second, the slowest {worst:.1} ms", 90.0 / t.elapsed().as_secs_f64());
	};
	play(&s, "one 1080p film", (1920, 1080));
	run(&mut s, "strip.add", json!({ "kind": "cross", "strips": ["a-1080", "b-1080"] }));
	play(&s, "two 1080p films, cross", (1920, 1080));
	play(&s, "the same in a preview of 960 x 540", (960, 540));
	run(&mut s, "strip.add", json!({ "kind": "text", "text": "A title over all of it", "frame": 1, "length": 96 }));
	run(&mut s, "strip.add", json!({ "kind": "adjustment", "frame": 1, "length": 96, "name": "look" }));
	run(&mut s, "strip.add_modifier", json!({ "strips": ["look"], "kind": "curves", "params": { "curve": [0.0, 0.0, 0.3, 0.2, 0.7, 0.8, 1.0, 1.0] } }));
	run(&mut s, "strip.add_modifier", json!({ "strips": ["look"], "kind": "color_balance", "params": { "gain": [1.1, 1.0, 0.9, 1.0] } }));
	play(&s, "with a title and two corrections", (1920, 1080));
	let (used, films) = seq::media::memory();
	println!("memory: {} MB, {films} readers", used >> 20);
}
#[test]
fn many_strips_show_quickly() {
	let mut s = session();
	let mut l = Vec::new();
	for i in 0..500 {
		l.push(Strip { name: format!("s{i}"), channel: 1 + i % 4, start: (1 + i / 4 * 20) as f64, length: 20.0, ..Default::default() });
	}
	s.doc.active_scene_mut().strips = l.into();
	let mut f = no_scenes;
	let mut c = Ctx::new(None, &mut f);
	let t = Instant::now();
	for i in 0..100 {
		seq::frame(&s.doc, 1.0 + i as f64 * 20.0, (320, 180), &mut c);
	}
	println!("500 strips: {:.2} ms a picture of 320 x 180", t.elapsed().as_secs_f64() * 10.0);
}
/// A white sheet under a sun, seen from above, in a scene of its own; the edit of the first scene shows it.
fn stage(s: &mut Session) {
	r3d_comp::seq::render::attach();
	run(s, "scene.new", json!({ "name": "Stage" }));
	run(s, "object.add_mesh", json!({ "kind": "plane", "size": 1.0, "name": "Sheet" }));
	run(s, "object.add_light", json!({ "kind": "sun", "power": 3.0, "location": [0, 0, 5] }));
	run(s, "object.add_camera", json!({ "name": "Above", "location": [0, 0, 3], "lens": 40.0 }));
	let sc = s.doc.active_scene_mut();
	(sc.render.width, sc.render.height, sc.render.samples, sc.fps) = (64, 36, 8, 24.0);
	run(s, "scene.switch", json!({ "name": "Edit" }));
	run(s, "strip.add", json!({ "kind": "scene", "source": "Stage", "frame": 1, "length": 6 }));
}
#[test]
fn a_scene_with_an_edit_is_rendered_as_the_edit() {
	let mut s = session();
	s.doc.active_scene_mut().name = "Edit".into();
	let sc = s.doc.active_scene_mut();
	(sc.render.width, sc.render.height, sc.fps, sc.frame_start, sc.frame_end) = (64, 36, 24.0, 1, 12);
	stage(&mut s);
	run(&mut s, "strip.add", json!({ "kind": "color", "name": "Red", "frame": 7, "length": 6, "params": { "color": [1, 0, 0] } }));
	run(&mut s, "strip.add_sound", json!({ "path": text(&drum()), "frame": 1, "length": 12 }));
	let p = dir().join(format!("edit-{}.png", std::process::id()));
	// the first scene has no camera and needs none
	let r = run(&mut s, "render.still", json!({ "path": text(&p), "frame": 2 }));
	assert_eq!(r["problems"], json!([]));
	let i = ::image::open(&p).unwrap().into_rgb8();
	assert_eq!(i.dimensions(), (64, 36));
	assert!(i.get_pixel(32, 18).0.iter().all(|c| *c > 120), "the sheet: {:?}", i.get_pixel(32, 18));
	run(&mut s, "render.still", json!({ "path": text(&p), "frame": 9 }));
	let i = ::image::open(&p).unwrap().into_rgb8();
	assert!(i.get_pixel(32, 18).0[0] > 200 && i.get_pixel(32, 18).0[1] < 40, "{:?}", i.get_pixel(32, 18));
	// the film in the background has the sound too
	{
		let f = dir().join(format!("edit-{}.mp4", std::process::id()));
		let r = run(&mut s, "render.animation", json!({ "output": text(&f), "wait": true }));
		assert_eq!((&r["done"], &r["error"]), (&json!(12), &Json::Null));
		let info = r3d_video::Reader::open(&f).unwrap().info;
		assert_eq!((info.width, info.height, info.sound), (64, 36, Some((48000, 2))));
		let _ = std::fs::remove_file(&f);
	}
	// switched off, the scene itself is meant
	s.doc.active_scene_mut().render.use_sequencer = false;
	let e = s.run("render.still", json!({ "path": text(&p) })).unwrap_err();
	assert!(format!("{e:#}").contains("no camera"), "{e:#}");
	let _ = std::fs::remove_file(&p);
}
#[test]
fn a_transparent_scene_lies_over_other_strips() {
	let mut s = session();
	s.doc.active_scene_mut().name = "Edit".into();
	let sc = s.doc.active_scene_mut();
	(sc.render.width, sc.render.height, sc.fps) = (64, 36, 24.0);
	stage(&mut s);
	run(&mut s, "strip.set", json!({ "strips": ["Stage"], "values": { "params/transparent": true } }));
	run(&mut s, "strip.move", json!({ "strips": ["Stage"], "channels": 1 }));
	run(&mut s, "strip.add", json!({ "kind": "color", "name": "Blue", "frame": 1, "length": 6, "channel": 1, "params": { "color": [0, 0, 1] } }));
	let make = seq::scenes();
	let mut f = |x: &seq::Shot| make(x);
	let mut c = Ctx::new(None, &mut f);
	let p = seq::frame(&s.doc, 2.0, (64, 36), &mut c).rgba8();
	assert_eq!(c.problems, Vec::<String>::new());
	let at = |x: usize, y: usize| &p[(y * 64 + x) * 4..][..3];
	assert!(at(32, 18).iter().all(|c| *c > 120), "the sheet {:?}", at(32, 18));
	assert!(at(1, 1)[2] > 200 && at(1, 1)[0] < 40, "beside it {:?}", at(1, 1));
}
