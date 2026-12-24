//! How long things take: `cargo test -p r3d-2d --profile fast --test speed -- --ignored --nocapture --test-threads 1`.
use r3d_2d::{Canvas, View, paint, paint_drawing};
use r3d_core::glam::{Mat4, Vec2, Vec3, Vec4};
use r3d_core::*;
use std::time::Instant;

/// Best of several runs, in milliseconds.
fn time<R>(what: &str, mut f: impl FnMut() -> R) -> R {
	let t = Instant::now();
	let mut r = f();
	let first = t.elapsed();
	let best = (0..5).map(|_| { let t = Instant::now(); r = f(); t.elapsed() }).min().unwrap();
	println!("{what}: {:.1} ms (first {:.1} ms)", best.as_secs_f64() * 1e3, first.as_secs_f64() * 1e3);
	r
}
fn doc(s: Vec<Stroke>) -> (Document, Id<Drawing>, Id<Object>) {
	r3d_2d::init();
	let mut d = Document::new();
	let id = d.add(Drawing { layers: vec![DrawingLayer { frames: vec![DrawingFrame { strokes: s.into(), ..Default::default() }], ..Default::default() }], ..Default::default() });
	let o = d.spawn(Object::new("D", Some(id.into())), None);
	(d, id, o)
}
fn hash(i: usize) -> f32 {
	r3d_2d::geo::rand(i as u32, 3)
}
/// 10 000 strokes of 100 points, as long as a hand's breadth on the screen.
fn hatching() -> Vec<Stroke> {
	(0..10_000)
		.map(|i| {
			let (x, y, a) = (hash(i * 4) * 16.0 - 8.0, hash(i * 4 + 1) * 9.0 - 4.5, hash(i * 4 + 2) * 6.3);
			Stroke {
				points: (0..100).map(|k| k as f32 * 0.02).map(|t| Vec3::new(x + (a + t).cos() * t, y + (a + t).sin() * t, 0.0)).collect(),
				pressure: (0..100).map(|k| (k as f32 / 99.0 * std::f32::consts::PI).sin()).collect(),
				stroke_color: Vec4::new(hash(i), hash(i + 7), hash(i + 9), 1.0),
				width: 0.03,
				..Default::default()
			}
		})
		.collect()
}

#[test]
#[ignore]
fn million_points() {
	let (d, id, _) = doc(hatching());
	let k = Canvas::new(1920, 1080, Vec2::ZERO, 120.0);
	time("10k strokes, 1M points, 1080p", || paint_drawing(&d, id, Id::NONE, 1.0, &k));
	let k = Canvas::new(3840, 2160, Vec2::ZERO, 240.0);
	time("10k strokes, 1M points, 2160p", || paint_drawing(&d, id, Id::NONE, 1.0, &k));
	let p = Mat4::from_cols(Vec4::X * 2.7 * 9.0 / 16.0, Vec4::Y * 2.7, Vec4::new(0.0, 0.0, 0.0, -1.0), Vec4::Z * 0.1) * r3d_core::commands::look_at(Vec3::new(4.0, 1.0, 12.0), Vec3::ZERO).inverse();
	let v = View::new(p, 1920, 1080);
	time("the same in perspective", || paint(&d, 1.0, &v, None));
	time("the same as a mesh", || r3d_2d::mesh::build(&r3d_2d::eval::Ctx::new(&d, d.drawings.get(id).unwrap(), 1.0), "m").positions.len());
}
#[test]
#[ignore]
fn letters() {
	let line = "The quick brown fox jumps over the lazy dog and walks away, déjà vu. ";
	let text: String = line.chars().cycle().take(5000).collect();
	let mut s = Stroke { kind: "text".into(), fill: true, stroke: false, fill_color: Vec4::new(0.0, 0.0, 0.0, 1.0), ..Default::default() };
	s.params = [("text", Value::Str(text)), ("size", 0.17.into()), ("box", Value::Vec2(Vec2::new(15.6, 0.0))), ("valign", "top".into())].map(|(k, v)| (k.to_string(), v)).into();
	s.location = Vec3::new(-7.8, 4.4, 0.0);
	let k = Canvas::new(1920, 1080, Vec2::ZERO, 120.0);
	let (d, id, _) = doc(vec![s.clone()]);
	time("5k letters, 1080p", || paint_drawing(&d, id, Id::NONE, 1.0, &k));
	s.modifiers.push(Modifier { name: "a".into(), kind: "draw_animator".into(), params: [("progress", Value::Float(0.5)), ("offset", Vec3::Y.into()), ("rotation", 1.0.into()), ("opacity", 0.0.into())].map(|(k, v)| (k.to_string(), v)).into(), ..Default::default() });
	let (d, id, _) = doc(vec![s]);
	time("5k letters, each animated", || paint_drawing(&d, id, Id::NONE, 1.0, &k));
}
#[test]
#[ignore]
fn svg() {
	use std::fmt::Write;
	let mut s = String::from("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1920 1080\" width=\"1920\" height=\"1080\">");
	for i in 0..5000 {
		let (x, y, r) = (hash(i * 3) * 1920.0, hash(i * 3 + 1) * 1080.0, 5.0 + hash(i * 3 + 2) * 30.0);
		let _ = write!(s, "<path d=\"M{x} {y}c{r} {r} {} {r} {} 0s-{r} -{r} -{} 0z\" fill=\"#{:06x}\" stroke=\"#222\" stroke-width=\"1.5\"/>", r * 2.0, r * 3.0, r * 3.0, (hash(i) * 16_000_000.0) as u32);
	}
	s.push_str("</svg>");
	r3d_2d::init();
	let i = time("reading an SVG with 5k paths", || r3d_2d::svg::import(&mut Document::new(), s.as_bytes(), &r3d_2d::svg::Import { scale: Some(1.0), ..Default::default() }).unwrap());
	let mut d = Document::new();
	let id = d.add(Drawing { layers: i.layers, screen_mixing: true, ..Default::default() });
	time("painting it, 1080p", || paint_drawing(&d, id, Id::NONE, 1.0, &Canvas::new(1920, 1080, Vec2::ZERO, 1.0)));
	time("writing it", || r3d_2d::svg::export(&d, id, &r3d_2d::svg::Export { scale: Some(1.0), ..Default::default() }).unwrap().0.len());
}
#[test]
#[ignore]
fn effects_and_tweens() {
	let mut s = hatching();
	s.truncate(1000);
	let (mut d, id, _) = doc(s.clone());
	let k = Canvas::new(1920, 1080, Vec2::ZERO, 120.0);
	time("1k strokes", || paint_drawing(&d, id, Id::NONE, 1.0, &k));
	let l = &mut d.drawings.get_mut(id).unwrap().layers[0];
	l.effects.push(Modifier { name: "g".into(), kind: "glow".into(), ..Default::default() });
	time("1k strokes with glow", || paint_drawing(&d, id, Id::NONE, 1.0, &k));
	let l = &mut d.drawings.get_mut(id).unwrap().layers[0];
	l.effects.clear();
	l.frames[0].tween = Interp::Linear;
	let mut b = s;
	b.iter_mut().for_each(|s| r3d_2d::geo::map_points(s, |p| p * 1.2));
	l.frames.push(DrawingFrame { frame: 10, strokes: b.into(), ..Default::default() });
	time("1k strokes, 100k points, between two drawings", || paint_drawing(&d, id, Id::NONE, 5.0, &k));
}
