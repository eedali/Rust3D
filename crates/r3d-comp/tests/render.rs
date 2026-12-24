//! Renders of scenes with strips: pictures and sound come from the edit, and scenes in it from the renderer.
use r3d_core::*;
use serde_json::{Value as Json, json};
use std::path::PathBuf;
use std::sync::Arc;

fn session() -> Session {
	r3d_nodes::init();
	r3d_geom::init();
	r3d_comp::init();
	r3d_comp::seq::render::attach();
	let mut r = Registry::default();
	commands::register(&mut r);
	r3d_render::register(&mut r);
	r3d_geom::register(&mut r);
	r3d_nodes::register(&mut r);
	r3d_comp::register(&mut r);
	let mut s = Session::new(Arc::new(r));
	run(&mut s, "object.add_mesh", json!({ "kind": "cube", "name": "Box" }));
	run(&mut s, "object.add_light", json!({ "kind": "sun", "location": [2, -3, 5], "look_at": [0, 0, 0], "power": 3 }));
	run(&mut s, "object.add_camera", json!({ "location": [4, -5, 3], "look_at": [0, 0, 0], "lens": 40 }));
	let sc = s.doc.active_scene_mut();
	(sc.fps, sc.frame_start, sc.frame_end, sc.frame) = (24.0, 1, 24, 1.0);
	(sc.render.width, sc.render.height, sc.render.scale, sc.render.samples) = (64, 48, 100, 8);
	s
}
#[track_caller]
fn run(s: &mut Session, id: &str, p: Json) -> Json {
	s.run(id, p).unwrap_or_else(|e| panic!("{id}: {e:#}"))
}
fn file(n: &str) -> PathBuf {
	let d = std::env::temp_dir().join(format!("r3d-edit-{}", std::process::id()));
	std::fs::create_dir_all(&d).unwrap();
	d.join(n)
}
fn still(s: &mut Session, n: &str) -> ::image::RgbaImage {
	let p = file(n);
	let r = run(s, "render.still", json!({ "path": p }));
	assert_eq!(r["problems"], json!([]));
	::image::open(p).unwrap().to_rgba8()
}
fn apart(a: &::image::RgbaImage, b: &::image::RgbaImage) -> f64 {
	assert_eq!(a.dimensions(), b.dimensions());
	a.as_raw().iter().zip(b.as_raw()).map(|(a, b)| a.abs_diff(*b) as f64).sum::<f64>() / a.as_raw().len() as f64
}

#[test]
fn an_edit_is_rendered_with_its_scenes() {
	let mut s = session();
	let plain = still(&mut s, "plain.png");
	// a scene of its own shows the first one in a strip
	let shot = s.doc.active_scene().name.clone();
	let mut edit = s.doc.active_scene().clone();
	(edit.name, edit.camera) = ("Edit".into(), Id::NONE);
	let id = s.doc.add(edit);
	s.doc.scene = id;
	run(&mut s, "strip.add", json!({ "kind": "scene", "name": "Shot", "source": shot, "frame": 1, "length": 24, "channel": 1 }));
	let cut = still(&mut s, "cut.png");
	assert!(apart(&plain, &cut) < 1.5, "{}", apart(&plain, &cut));
	// something over it from the twelfth frame on
	run(&mut s, "strip.add", json!({ "kind": "color", "name": "Red", "frame": 12, "length": 12, "channel": 2, "params": { "color": [1, 0, 0, 1] } }));
	assert!(apart(&cut, &still(&mut s, "same.png")) < 1.5);
	let p = file("red.png");
	run(&mut s, "render.still", json!({ "path": p, "frame": 14 }));
	let red = ::image::open(p).unwrap().to_rgba8();
	assert!(red.pixels().all(|p| p[0] > 250 && p[1] < 5), "{:?}", red.get_pixel(5, 5));
	// without the edit there is nothing to see in this scene
	run(&mut s, "prop.set", json!({ "path": "scene/render/use_sequencer", "value": false }));
	assert!(s.run("render.still", json!({ "path": file("none.png") })).is_err() || apart(&cut, &still(&mut s, "none.png")) > 5.0);
}

#[cfg(windows)]
#[test]
fn a_render_has_the_sound_of_the_edit() {
	let mut s = session();
	let wav = file("tone.wav");
	let v: Vec<f32> = (0..48000).map(|i| (i as f32 / 48000.0 * 440.0 * std::f32::consts::TAU).sin() * 0.5).collect();
	r3d_video::write_wav(&wav, 48000, 1, &v, 16).unwrap();
	// only heard: the pictures still come from the camera
	run(&mut s, "strip.add_sound", json!({ "path": wav, "frame": 13, "name": "Tone" }));
	let out = file("film.mp4");
	let r = run(&mut s, "render.animation", json!({ "output": out, "wait": true, "samples": 1 }));
	assert_eq!(r["problems"].as_array().map_or(0, |l| l.len()), 0, "{r}");
	let mut f = r3d_video::Reader::open(&out).unwrap();
	assert_eq!((f.info.width, f.info.height), (64, 48));
	let mut n = 0;
	while f.next().unwrap().is_some() {
		n += 1;
	}
	assert_eq!(n, 24);
	let mut a = r3d_video::SoundReader::open(&out).unwrap().expect("the film is silent");
	let (mut all, k) = (Vec::new(), a.channels as usize);
	while let Some(v) = a.next().unwrap() {
		all.extend(v);
	}
	let loud = |from: f64, to: f64| {
		let l = &all[(from * a.rate as f64) as usize * k..(to * a.rate as f64) as usize * k];
		(l.iter().map(|v| v * v).sum::<f32>() / l.len() as f32).sqrt()
	};
	assert!(loud(0.05, 0.4) < 0.01 && loud(0.6, 0.95) > 0.2, "{} {}", loud(0.05, 0.4), loud(0.6, 0.95));
}
