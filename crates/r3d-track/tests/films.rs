//! From a film to a camera in the scene, by commands only. The films are made here: a floor, a wall and boxes with
//! spots on them, seen by a camera whose way is known.
use glam::{DMat3, DVec2, DVec3, Vec3};
use r3d_core::{Camera, Registry, Session};
use r3d_track::solve::{Eye, Glass};
use r3d_video::{Options, Writer};
use rayon::prelude::*;
use serde_json::{Value as Json, json};
use std::path::PathBuf;
use std::sync::Arc;

const W: usize = 960;
const H: usize = 540;

fn session() -> Session {
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_nodes::register(&mut r);
	r3d_paint::register(&mut r);
	r3d_comp::register(&mut r);
	r3d_track::register(&mut r);
	let mut s = Session::new(Arc::new(r));
	s.run("file.new", json!({ "empty": true })).ok();
	s
}
fn folder(n: &str) -> PathBuf {
	let d = std::env::temp_dir().join(format!("r3d-track-{n}-{}", std::process::id()));
	std::fs::create_dir_all(&d).unwrap();
	d
}
/// Spots of different sizes and brightness, soft at their edges.
fn spots(x: f64, y: f64, seed: f64) -> f64 {
	let mut v = 0.45;
	for (i, size) in [0.9, 0.33].into_iter().enumerate() {
		let (cx, cy) = ((x / size).floor(), (y / size).floor());
		for a in -1..=1 {
			for b in -1..=1 {
				let (gx, gy) = (cx + a as f64, cy + b as f64);
				let h = |k: f64| ((gx * 127.1 + gy * 311.7 + k + i as f64 * 53.0 + seed).sin() * 43758.5453).rem_euclid(1.0);
				let d = DVec2::new(x / size - gx - h(0.0), y / size - gy - h(17.3)).length();
				let r = 0.15 + 0.3 * h(9.0);
				v += (h(5.1) - 0.5) * 0.8 * ((r - d) / 0.06).clamp(0.0, 1.0);
			}
		}
	}
	v
}
/// Eight by eight units of them, as a picture: working them out for every ray takes too long.
const N: usize = 1536;
static SHEET: std::sync::LazyLock<Vec<f32>> = std::sync::LazyLock::new(|| {
	let mut v = vec![0.0; N * N];
	v.par_chunks_mut(N).enumerate().for_each(|(y, r)| r.iter_mut().enumerate().for_each(|(x, o)| *o = spots(x as f64 * 8.0 / N as f64, y as f64 * 8.0 / N as f64, 0.0) as f32));
	v
});
fn sheet(x: f64, y: f64) -> f64 {
	let (x, y) = ((x / 8.0).rem_euclid(1.0) * N as f64, (y / 8.0).rem_euclid(1.0) * N as f64);
	let (i, j) = (x as usize % N, y as usize % N);
	let (u, w) = ((x - i as f64) as f32, (y - j as f64) as f32);
	let at = |i: usize, j: usize| SHEET[(j % N) * N + i % N];
	((at(i, j) * (1.0 - u) + at(i + 1, j) * u) * (1.0 - w) + (at(i, j + 1) * (1.0 - u) + at(i + 1, j + 1) * u) * w) as f64
}
fn color(from: DVec3, d: DVec3) -> f64 {
	// distance, place on the sheet, darkest, difference
	let mut best = (1e9, 0.0, 0.0, 0.5, 0.0);
	let mut hit = |t: f64, f: &dyn Fn(DVec3) -> Option<(f64, f64, f64, f64)>| {
		if t > 1e-3 && t < best.0 && let Some(v) = f(from + d * t) {
			best = (t, v.0, v.1, v.2, v.3);
		}
	};
	hit(-from.z / d.z, &|p| Some((p.x, p.y, 0.0, 1.0)));
	hit((5.0 - from.y) / d.y, &|p| (p.z < 4.0).then_some((p.x + 3.0, p.z + 5.0, 0.0, 0.8)));
	for (i, c) in [DVec3::new(-1.8, 2.0, 0.6), DVec3::new(1.2, 1.0, 0.45), DVec3::new(2.8, 3.0, 1.0)].into_iter().enumerate() {
		let h = c.z;
		for axis in 0..3 {
			let (b, e) = ((axis + 1) % 3, (axis + 2) % 3);
			// only the side that is turned to the ray
			let s = -d[axis].signum();
			hit((c[axis] + s * h - from[axis]) / d[axis], &|p| ((p[b] - c[b]).abs() <= h && (p[e] - c[e]).abs() <= h).then(|| (p[b] * 1.7 + i as f64 * 2.3, p[e] * 1.7 + axis as f64 * 1.9, 0.15, 0.7)));
		}
	}
	(best.3 + best.4 * if best.4 > 0.0 { sheet(best.1, best.2) } else { 0.0 }).clamp(0.0, 1.0)
}
fn look(from: DVec3, to: DVec3) -> Eye {
	let z = (to - from).normalize();
	let x = z.cross(DVec3::Z).normalize();
	let r = DMat3::from_cols(x, z.cross(x), z).transpose();
	Eye { r, t: -(r * from) }
}
/// `grain`: noise of the film.
fn shoot(path: &std::path::Path, g: &Glass, eyes: &[Eye], grain: f64) {
	// before any thread of the pool needs it, or they wait for each other
	std::sync::LazyLock::force(&SHEET);
	let mut w = Writer::create(path, W, H, 25.0, &Options { quality: 95, ..Default::default() }).unwrap();
	for (f, e) in eyes.iter().enumerate() {
		let mut px = vec![0u8; W * H * 3];
		px.par_chunks_mut(W * 3).enumerate().for_each(|(y, r)| {
			let mut n = (y * 7919 + f * 104729 + 1) as u64;
			for (x, o) in r.as_chunks_mut::<3>().0.iter_mut().enumerate() {
				// two rays for a pixel
				let v: f64 = [(0.25, 0.3), (0.75, 0.7)].iter().map(|(a, b)| color(e.place(), e.r.transpose() * g.direction(DVec2::new(x as f64 + a, y as f64 + b)).extend(1.0))).sum::<f64>() / 2.0;
				n = n.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
				let v = v + ((n >> 40) as f64 / (1u64 << 24) as f64 - 0.5) * grain;
				*o = [v * 0.95, v, v * 0.9].map(|v| (v * 235.0 + 10.0).clamp(0.0, 255.0) as u8);
			}
		});
		w.frame(&px).unwrap();
	}
	w.finish().unwrap();
}
fn walk(n: usize) -> Vec<Eye> {
	(0..n).map(|i| { let t = i as f64 / (n - 1) as f64; look(DVec3::new(-1.5 + 3.0 * t, -4.5 + 0.8 * t, 1.6 + 0.12 * (t * 7.0).sin()), DVec3::new(0.2, 2.5, 0.9 - 0.2 * t)) }).collect()
}
/// From the world to the picture at a time, and the document as it is then.
fn view(ev: &r3d_eval::Evaluator, s: &Session, t: f64) -> (glam::Mat4, r3d_core::Document) {
	let d = ev.at(&s.doc, t);
	let c = d.active_scene().camera;
	let l = d.get(d.objects.get(c).unwrap().data_id::<Camera>().unwrap()).unwrap().lens_at(d.world_matrix(c), 16.0 / 9.0, None);
	(l.projection(16.0 / 9.0) * l.view(), d)
}
fn run(s: &mut Session, id: &str, p: Json) -> Json {
	let t = std::time::Instant::now();
	let r = s.run(id, p).unwrap_or_else(|e| panic!("{id}: {e:#}"));
	let j = r.to_string();
	println!("{id}: {:.0} ms {}", t.elapsed().as_secs_f64() * 1e3, &j[..j.len().min(500)]);
	r
}

#[test]
fn a_film_gives_back_its_camera() {
	let d = folder("walk");
	let g = Glass { f: 800.0, c: DVec2::new(480.0, 270.0), k: DVec3::ZERO };
	let eyes = walk(60);
	shoot(&d.join("walk.mp4"), &g, &eyes, 0.04);
	let mut s = session();
	s.doc.active_scene_mut().frame_start = 10;
	run(&mut s, "image.open", json!({ "path": d.join("walk.mp4") }));
	let r = run(&mut s, "track.auto", json!({}));
	let sol = &r["solution"];
	assert_eq!(sol["cameras"], 60);
	assert!(sol["error"].as_f64().unwrap() < 0.6 && sol["floor"] == true, "{sol}");
	// 800 pixels of 960 are 30 mm of 36
	assert!((sol["lens"].as_f64().unwrap() - 30.0).abs() < 0.6, "{sol}");
	run(&mut s, "track.to_scene", json!({ "empties": ["Auto.00?"] }));
	let sc = s.doc.active_scene().clone();
	assert_eq!((sc.frame_start, sc.frame_end, sc.fps, sc.render.width), (10, 69, 25.0, 960));
	let cam = s.doc.objects.get(sc.camera).unwrap();
	let c = s.doc.get(cam.data_id::<Camera>().unwrap()).unwrap();
	assert_eq!(c.background_image, s.doc.find::<r3d_core::Image>("walk.mp4").unwrap());
	// ---- what the scene shows lies on what the film shows, in every frame
	let ev = r3d_eval::Evaluator::default();
	let film = s.doc.find::<r3d_core::Image>("walk.mp4").unwrap();
	let (mut worst, mut sum, mut n) = (0.0f32, 0.0, 0);
	let tracks = s.doc.get(film).unwrap().tracking.tracks.clone();
	for k in [0, 17, 33, 59] {
		let m = view(&ev, &s, 10.0 + k as f64).0;
		for t in tracks.iter().filter(|t| t.solved) {
			let Some(q) = t.at(k + 1) else { continue };
			let p = m.project_point3(t.place).truncate() * 0.5 + 0.5;
			let off = ((p - q.at) * glam::Vec2::new(W as f32, H as f32)).length();
			(worst, sum, n) = (worst.max(off), sum + off, n + 1);
		}
	}
	println!("{n} points, mean {:.3} px, worst {worst:.2} px", sum / n as f32);
	assert!(n > 100 && sum / (n as f32) < 0.6);
	// ---- the size is right as well: the camera was held at 1.6 metres over the floor
	let way: Vec<Vec3> = (0..60).map(|k| ev.at(&s.doc, 10.0 + k as f64).objects.get(sc.camera).unwrap().location).collect();
	let real: Vec<DVec3> = eyes.iter().map(|e| e.place()).collect();
	let (a, b) = (way[0].distance(way[59]) as f64, real[0].distance(real[59]));
	assert!((a / b - 1.0).abs() < 0.05, "{a} m instead of {b} m");
	// ---- a hand on it
	let l: Vec<String> = tracks.iter().filter(|t| t.solved && t.place.z.abs() < 0.02).map(|t| t.name.clone()).collect();
	assert!(l.len() > 5, "{} on the floor", l.len());
	run(&mut s, "track.orient", json!({ "floor": [l[0], l[1], l[2], l[3]], "origin": l[0], "x_axis": l[1], "between": [l[0], l[1]], "distance": 2.0 }));
	let t = s.doc.get(film).unwrap().tracking.clone();
	let p = |n: &str| t.tracks[t.find(n).unwrap()].place;
	assert!(p(&l[0]).length() < 1e-3 && (p(&l[1]).length() - 2.0).abs() < 1e-3 && p(&l[1]).x > 1.99);
	run(&mut s, "track.to_scene", json!({ "object": "Thing", "compose": true }));
	assert!(s.doc.objects.find("Thing").is_some());
	let (m, doc) = view(&ev, &s, 43.0);
	let m = m * doc.world_matrix(s.doc.objects.find("Thing").unwrap());
	let q = t.tracks.iter().find(|t| t.solved && t.at(34).is_some()).unwrap();
	let off = (m.project_point3(q.place).truncate() * 0.5 + 0.5 - q.at(34).unwrap().at).length() * W as f32;
	assert!(off < 3.0, "the thing is {off} pixels off");
	run(&mut s, "track.info", json!({ "details": true }));
	run(&mut s, "track.clean", json!({ "error": 0.7 }));
	run(&mut s, "track.delete", json!({ "tracks": ["*"] }));
	std::fs::remove_dir_all(d).ok();
}
#[test]
fn points_by_hand_go_both_ways() {
	let d = folder("hand");
	let g = Glass { f: 800.0, c: DVec2::new(480.0, 270.0), k: DVec3::ZERO };
	let eyes = walk(30);
	shoot(&d.join("hand.mp4"), &g, &eyes, 0.03);
	let mut s = session();
	run(&mut s, "image.open", json!({ "path": d.join("hand.mp4") }));
	s.run("track.follow", json!({})).unwrap_err();
	s.go_to_frame(15.0);
	// something on the front of the first box
	let face = DVec3::new(-1.8, 1.4, 0.7);
	let at = |k: usize, p: DVec3| { let q = eyes[k].see(p); let p = g.pixel(q.truncate() / q.z); [(p.x / W as f64) as f32, (1.0 - p.y / H as f64) as f32] };
	let r = run(&mut s, "track.add", json!({ "at": at(14, face), "name": "Corner", "pattern": 31, "model": "affine", "snap": true }));
	let p: [f32; 2] = serde_json::from_value(r["at"].clone()).unwrap();
	let ray = eyes[14].r.transpose() * g.direction(DVec2::new(p[0] as f64 * W as f64, (1.0 - p[1] as f64) * H as f64)).extend(1.0);
	let eye = eyes[14].place();
	let corner = eye + ray * ((1.4 - eye.y) / ray.y);
	run(&mut s, "track.follow", json!({ "from": 15 }));
	let r = run(&mut s, "track.follow", json!({ "backwards": true, "go": true }));
	assert_eq!((r["to"].as_i64(), s.doc.active_scene().frame), (Some(1), 1.0));
	let film = r3d_track::commands::film(&s.doc, "").unwrap();
	let t = s.doc.get(film).unwrap().tracking.tracks[0].clone();
	assert_eq!(t.span(), Some((1, 30, 30)));
	let off: Vec<f32> = (0..30).map(|k| { let a = at(k, corner); let b = t.at(k as i32 + 1).unwrap().at; ((b - glam::Vec2::from(a)) * glam::Vec2::new(W as f32, H as f32)).length() }).collect();
	println!("{off:.2?}");
	assert!(off.iter().all(|o| *o < 1.2));
	// the compositor gets the same way, in frames of the scene
	s.doc.get_mut(film).unwrap().frame_start = 11;
	let r = run(&mut s, "track.to_compositor", json!({ "tracks": ["Corner"] }));
	assert_eq!((r["start"].as_i64(), r["frames"].as_i64()), (Some(11), Some(30)));
	let n = s.doc.active_scene().compositor.find(r["node"].as_str().unwrap()).unwrap().clone();
	let r3d_core::Value::List(l) = &n.params["marks"] else { panic!() };
	assert_eq!(l[9], r3d_core::Value::List(vec![r3d_core::Value::Int(20), r3d_core::Value::Vec2(t.at(10).unwrap().at)]));
	run(&mut s, "track.to_compositor", json!({ "node": r["node"] }));
	s.run("track.to_compositor", json!({ "node": "Composite" })).unwrap_err();
	s.doc.get_mut(film).unwrap().frame_start = 1;
	run(&mut s, "track.clear", json!({ "side": "after", "frame": 20 }));
	run(&mut s, "track.marker", json!({ "tracks": ["Corner"], "frame": 25, "off": true }));
	run(&mut s, "track.detect", json!({ "frame": 1, "count": 40, "area": [0.0, 0.0, 0.5, 1.0] }));
	let t = s.doc.get(film).unwrap().tracking.clone();
	assert_eq!(t.tracks[0].span(), Some((1, 20, 20)));
	assert!(t.tracks.len() > 8 && t.tracks[1..].iter().all(|t| t.markers[0].at.x <= 0.5));
	assert!(s.undo().is_some());
	// too few points for a camera say so
	let e = s.run("track.solve", json!({})).unwrap_err();
	assert!(format!("{e:#}").contains("too few"), "{e:#}");
	std::fs::remove_dir_all(d).ok();
}
#[test]
fn a_shaking_film_stands_still() {
	let d = folder("shake");
	let g = Glass { f: 800.0, c: DVec2::new(480.0, 270.0), k: DVec3::ZERO };
	let at = |i: usize, k: usize, a: f64| (((i * k) % 97) as f64 / 48.0 - 1.0) * a;
	// a slow pan with a trembling hand
	let eyes: Vec<Eye> = (0..75).map(|i| {
		let e = look(DVec3::new(0.0, -4.5, 1.6), DVec3::new(-0.4 + 0.8 * i as f64 / 74.0, 2.5, 1.0));
		let r = DMat3::from_euler(glam::EulerRot::XYZ, at(i, 7919, 0.012), at(i, 104729, 0.012), at(i, 1299709, 0.01)) * e.r;
		Eye { r, t: -(r * e.place()) }
	}).collect();
	let p = d.join("shake.mp4");
	shoot(&p, &g, &eyes, 0.02);
	let mut s = session();
	// ---- what is read from the picture is what the camera did: the middle of the first picture and where it is later
	let clip = r3d_track::clip::Clip::file(p.clone()).unwrap();
	let way = r3d_track::steady::path(&clip, &(1..=75).collect::<Vec<_>>(), &mut |_| true).unwrap();
	let mid = eyes[0].r.transpose() * DVec3::Z;
	let real: Vec<DVec2> = eyes.iter().map(|e| { let q = e.r * mid; q.truncate() / q.z * 800.0 }).collect();
	let off: Vec<f64> = way.iter().zip(&real).map(|(a, b)| (a.by - *b).length()).collect();
	println!("off {off:.1?}");
	assert!(off.iter().all(|o| *o < 6.0));
	{
		let sc = s.doc.active_scene_mut();
		(sc.render.width, sc.render.height, sc.fps) = (W as i32, H as i32, 25.0);
	}
	run(&mut s, "strip.add_movie", json!({ "path": p, "name": "Shake", "frame": 1, "sound": false }));
	// how far the picture jumps from one frame to the next, read from the edit itself
	let jumps = |s: &Session| {
		let mut no = r3d_comp::seq::no_scenes;
		let l: Vec<r3d_track::gray::Levels> = (1..=75).map(|f| {
			let mut c = r3d_comp::seq::Ctx::new(None, &mut no);
			let doc = r3d_eval::Evaluator::default().at(&s.doc, f as f64);
			let p = r3d_comp::seq::frame(&doc, f as f64, (W, H), &mut c);
			let b = p.rgba8();
			r3d_track::gray::Levels::new(r3d_track::gray::Gray::new(W, H, |x, y| b[(y * W + x) * 4 + 1] as f32 / 255.0), 4)
		}).collect();
		let mid: Vec<DVec2> = l.windows(2).map(|w| {
			let v: Vec<DVec2> = r3d_track::gray::corners(&w[0].0[0], 60, 70.0, 0.01, 30, &[]).into_iter().filter_map(|(p, _)| {
				let q = r3d_track::follow::Pose { at: p, shape: glam::Mat2::IDENTITY };
				let r = r3d_track::follow::Look::new(&w[0], &q, 12.0, r3d_core::TrackModel::Location)?.find(&w[1], &q, 30.0, 0.8)?;
				Some((r.0.at - p).as_dvec2())
			}).collect();
			// the middle one: some are found in the wrong place
			let m = |f: &dyn Fn(&DVec2) -> f64| { let mut l: Vec<f64> = v.iter().map(f).collect(); l.sort_by(f64::total_cmp); l.get(l.len() / 2).copied().unwrap_or(0.0) };
			DVec2::new(m(&|p| p.x), m(&|p| p.y))
		}).collect();
		mid.windows(2).map(|w| (w[0] - w[1]).length()).sum::<f64>() / mid.len() as f64
	};
	let before = jumps(&s);
	let r = run(&mut s, "strip.stabilize", json!({ "strips": ["Shake"], "smooth": 1.5 }));
	let after = jumps(&s);
	println!("shaking {before:.2} px -> {after:.2} px");
	assert!(after < before * 0.12 && r["strips"][0]["zoom"].as_f64().unwrap() < 1.15);
	// no edge is seen: the picture is solid to its corners
	let mut no = r3d_comp::seq::no_scenes;
	for f in [1, 20, 41, 75] {
		let mut c = r3d_comp::seq::Ctx::new(None, &mut no);
		let doc = r3d_eval::Evaluator::default().at(&s.doc, f as f64);
		let b = r3d_comp::seq::frame(&doc, f as f64, (W, H), &mut c).rgba8();
		for k in [0, W - 1, (H - 1) * W, H * W - 1] {
			assert!(b[k * 4 + 3] == 255 && b[k * 4 + 1] > 4, "frame {f}, corner {k}: {:?}", &b[k * 4..k * 4 + 4]);
		}
	}
	run(&mut s, "strip.stabilize", json!({ "strips": ["Shake"], "still": true, "max_zoom": 1.5 }));
	run(&mut s, "strip.stabilize", json!({ "strips": ["Shake"], "remove": true }));
	assert_eq!(s.doc.active_scene().strips[0].scale, glam::Vec2::ONE);
	assert!((jumps(&s) - before).abs() < 0.3);
	std::fs::remove_dir_all(d).ok();
}
