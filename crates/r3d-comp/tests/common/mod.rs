//! Small files to cut: films whose pictures carry their number, tones, stills.
#![allow(dead_code)]
use r3d_core::*;
use serde_json::{Value as Json, json};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

pub static REG: LazyLock<Arc<Registry>> = LazyLock::new(|| {
	let mut r = Registry::default();
	commands::register(&mut r);
	r3d_comp::register(&mut r);
	r3d_render::register(&mut r);
	r3d_geom::register(&mut r);
	Arc::new(r)
});
pub fn session() -> Session {
	let mut s = Session::new(REG.clone());
	let sc = s.doc.active_scene_mut();
	(sc.frame, sc.fps) = (1.0, 24.0);
	(sc.render.width, sc.render.height, sc.render.scale) = (320, 180, 100);
	s
}
#[track_caller]
pub fn run(s: &mut Session, id: &str, p: Json) -> Json {
	match s.run(id, p) {
		Ok(j) => j,
		Err(e) => panic!("{id}: {e:#}"),
	}
}
#[track_caller]
pub fn fails(s: &mut Session, id: &str, p: Json) -> String {
	format!("{:#}", s.run(id, p).expect_err(id))
}
#[track_caller]
pub fn strip<'a>(s: &'a Session, n: &str) -> &'a Strip {
	s.doc.active_scene().strips.iter().find(|x| x.name == n).unwrap_or_else(|| panic!("no strip {n}"))
}
/// name, channel, start, end of everything, in time
pub fn table(s: &Session) -> Vec<(String, i32, i64, i64)> {
	let mut l: Vec<_> = s.doc.active_scene().strips.iter().map(|x| (x.name.clone(), x.channel, x.start.round() as i64, x.end().round() as i64)).collect();
	l.sort_by_key(|x| (x.2, x.1, x.0.clone()));
	l
}
#[track_caller]
pub fn same(s: &Session, l: &[(&str, i32, i64, i64)]) {
	let t = table(s);
	let t: Vec<(&str, i32, i64, i64)> = t.iter().map(|x| (x.0.as_str(), x.1, x.2, x.3)).collect();
	assert_eq!(t, l);
}
pub fn color(s: &mut Session, name: &str, channel: i32, from: i64, to: i64) {
	run(s, "strip.add", json!({ "kind": "color", "name": name, "channel": channel, "frame": from, "length": to - from, "params": { "color": [0.5, 0.5, 0.5, 1.0] } }));
}
pub fn dir() -> PathBuf {
	static DIR: LazyLock<PathBuf> = LazyLock::new(|| {
		let d = std::env::temp_dir().join("r3d-comp-tests");
		std::fs::create_dir_all(&d).unwrap();
		d
	});
	DIR.clone()
}
/// Eight squares at the top tell the number, below is a colour.
pub fn stamp(n: usize, w: usize, h: usize, tint: [u8; 3]) -> Vec<u8> {
	let mut v = Vec::with_capacity(w * h * 3);
	for y in 0..h {
		for x in 0..w {
			let bit = x * 8 / w;
			v.extend(if y < h / 4 { [if n >> bit & 1 == 1 { 235 } else { 16 }; 3] } else { tint });
		}
	}
	v
}
/// The number in a picture of any size.
pub fn number(rgb: &[u8], w: usize, h: usize) -> usize {
	(0..8).filter(|b| rgb[((h / 8) * w + (b * 2 + 1) * w / 16) * 3] > 125).map(|b| 1 << b).sum()
}
/// 60 pictures at 24 per second with a tone of 440 Hz.
pub fn film(name: &str, tint: [u8; 3]) -> PathBuf {
	static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
	let _one = ONE.lock();
	let p = dir().join(format!("{name}.mp4"));
	if !p.exists() {
		let part = dir().join(format!("{name}.part.mp4"));
		let o = r3d_video::Options { quality: 90, hardware: false, sound: Some((48000, 2)), ..Default::default() };
		let mut w = r3d_video::Writer::create(&part, 320, 180, 24.0, &o).unwrap();
		for n in 0..60 {
			w.frame(&stamp(n, 320, 180, tint)).unwrap();
			let v: Vec<f32> = (n * 2000..(n + 1) * 2000).flat_map(|i| [(i as f32 / 48000.0 * 440.0 * std::f32::consts::TAU).sin() * 0.25; 2]).collect();
			w.sound(&v).unwrap();
		}
		w.finish().unwrap();
		std::fs::rename(&part, &p).unwrap();
	}
	p
}
/// A ramp that makes every sample known: 0 to 0.5 over its length.
pub fn ramp(name: &str, rate: u32, n: usize) -> PathBuf {
	let p = dir().join(format!("{name}.wav"));
	let v: Vec<f32> = (0..n).map(|i| i as f32 / n as f32 * 0.5).collect();
	r3d_video::write_wav(&p, rate, 1, &v, 32).unwrap();
	p
}
pub fn text(p: &std::path::Path) -> String {
	p.to_string_lossy().replace('\\', "/")
}
pub fn key(s: &mut Session, path: &str, k: &[(f64, f64, &str)]) {
	let id = s.doc.scene;
	r3d_2d::keys::set(&mut s.doc, id, path, k);
}
