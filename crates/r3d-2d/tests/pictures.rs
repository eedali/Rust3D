//! Pictures against known areas, against kept pictures, and with input nobody should send.
//! Renew the kept ones with `UPDATE_GOLDEN=1 cargo test -p r3d-2d --test pictures`.
use r3d_2d::{Canvas, Depth, DepthKind, Picture, View, paint, paint_drawing};
use r3d_core::glam::{Mat4, Vec2, Vec3, Vec4};
use r3d_core::*;

fn doc(layers: Vec<DrawingLayer>) -> (Document, Id<Drawing>) {
	r3d_2d::init();
	let mut d = Document::new();
	let id = d.add(Drawing { layers, ..Default::default() });
	(d, id)
}
fn layer(name: &str, s: Vec<Stroke>) -> DrawingLayer {
	DrawingLayer { name: name.into(), frames: vec![DrawingFrame { strokes: s.into(), ..Default::default() }], ..Default::default() }
}
fn set(l: &[(&str, Value)]) -> PropMap {
	l.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}
fn shape(kind: &str, at: (f32, f32), color: Vec4, p: &[(&str, Value)]) -> Stroke {
	Stroke { kind: kind.into(), location: Vec3::new(at.0, at.1, 0.0), fill: true, stroke: false, fill_color: color, params: set(p), ..Default::default() }
}
fn modifier(kind: &str, p: &[(&str, Value)]) -> Modifier {
	Modifier { name: kind.into(), kind: kind.into(), params: set(p), ..Default::default() }
}
fn flat(d: &Document, id: Id<Drawing>, w: usize, h: usize, scale: f32) -> Picture {
	paint_drawing(d, id, Id::NONE, 1.0, &Canvas::new(w, h, Vec2::ZERO, scale))
}
fn cover(p: &Picture) -> f32 {
	p.px.iter().map(|c| c.w).sum()
}
const RED: Vec4 = Vec4::new(0.8, 0.05, 0.02, 1.0);
const BLUE: Vec4 = Vec4::new(0.02, 0.1, 0.8, 1.0);

/// The same picture as before, up to a little rounding on other machines.
fn golden(name: &str, p: &Picture) {
	let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(format!("{name}.png"));
	let new = p.rgba8();
	if std::env::var_os("UPDATE_GOLDEN").is_some() {
		::image::save_buffer(&path, &new, p.width as u32, p.height as u32, ::image::ExtendedColorType::Rgba8).unwrap();
		return;
	}
	let old = ::image::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())).into_rgba8();
	assert_eq!(old.dimensions(), (p.width as u32, p.height as u32));
	// the colour of what cannot be seen does not count
	let seen = |v: &[u8]| -> Vec<i32> { v.as_chunks::<4>().0.iter().flat_map(|c| [c[0], c[1], c[2], 255].map(|x| x as i32 * c[3] as i32 / 255)).collect() };
	let off: Vec<i32> = seen(old.as_raw()).iter().zip(seen(&new)).map(|(a, b)| (a - b).abs()).collect();
	let (worst, sum) = (*off.iter().max().unwrap(), off.iter().map(|v| *v as u64).sum::<u64>());
	assert!(worst <= 6 && sum < new.len() as u64 / 20, "{name} differs: worst {worst}, sum {sum}");
}

#[test]
fn areas() {
	let pi = std::f32::consts::PI;
	let line = |p: &[(f32, f32)], w: f32, cap: CapStyle| Stroke { points: p.iter().map(|p| Vec3::new(p.0, p.1, 0.0)).collect(), width: w, cap, ..Default::default() };
	for (s, want) in [
		(shape("rectangle", (0.013, 0.007), RED, &[("width", 1.0.into()), ("height", 0.5.into())]), 0.5),
		(shape("ellipse", (0.0, 0.0), RED, &[("width", 1.0.into()), ("height", 0.6.into())]), pi * 0.15),
		(shape("ring", (0.01, 0.0), RED, &[("radius", 0.6.into()), ("inner", 0.5.into())]), pi * 0.36 * 0.75),
		(line(&[(-0.5, -0.3), (0.5, 0.3)], 0.1, CapStyle::Round), 1.36f32.sqrt() * 0.1 + pi * 0.0025),
		(line(&[(-0.5, -0.3), (0.5, 0.3)], 0.1, CapStyle::Butt), 1.36f32.sqrt() * 0.1),
		(Stroke { dash: vec![0.1, 0.1], ..line(&[(-0.5, 0.0), (0.5, 0.0)], 0.1, CapStyle::Butt) }, 0.05),
		(Stroke { trim_start: 0.25, trim_end: 0.75, ..line(&[(-0.5, 0.0), (0.5, 0.0)], 0.1, CapStyle::Butt) }, 0.05),
		// thinner than a pixel: as much ink as it should have
		(line(&[(-0.6, 0.111), (0.6, 0.222)], 0.002, CapStyle::Butt), 0.002 * (1.44f32 + 0.111 * 0.111).sqrt()),
	] {
		let (d, id) = doc(vec![layer("a", vec![s])]);
		let a = cover(&flat(&d, id, 160, 160, 100.0)) / 10_000.0;
		assert!((a - want).abs() < 2e-3 * want.max(0.1), "{a} {want}");
	}
}
#[test]
fn overlapping_line_is_one_line() {
	// a see-through line that crosses itself must not get darker there
	let s = Stroke { points: vec![Vec3::new(-0.5, -0.5, 0.0), Vec3::new(0.5, 0.5, 0.0), Vec3::new(0.5, -0.5, 0.0), Vec3::new(-0.5, 0.5, 0.0)].into(), width: 0.2, alpha: 0.5, ..Default::default() };
	let (d, id) = doc(vec![layer("a", vec![s])]);
	let p = flat(&d, id, 120, 120, 100.0);
	assert!((p.get(60, 60).w - 0.5).abs() < 1e-4 && p.px.iter().all(|c| c.w <= 0.5001));
}
#[test]
fn size_does_not_change_the_picture() {
	let (d, id) = doc(vec![layer("a", vec![shape("star", (0.0, 0.0), RED, &[]), Stroke { width: 0.05, ..shape("gear", (0.1, 0.1), BLUE, &[]) }])]);
	let (a, b) = (cover(&flat(&d, id, 100, 100, 80.0)) / 6400.0, cover(&flat(&d, id, 1000, 1000, 800.0)) / 640_000.0);
	assert!((a - b).abs() < 1e-3, "{a} {b}");
}
#[test]
fn kept_pictures() {
	let stops = |c: &[Vec4]| c.iter().enumerate().map(|(i, x)| GradientStop { position: i as f32 / (c.len() - 1) as f32, color: *x }).collect::<Vec<_>>();
	let paint = |kind, c: &[Vec4]| Paint { kind, stops: stops(c), ..Default::default() };
	let wave = |y: f32, w: f32| Stroke { points: (0..40).map(|i| i as f32 / 39.0).map(|t| Vec3::new(t * 1.6 - 0.8, y + (t * 12.0).sin() * 0.15, 0.0)).collect(), pressure: (0..40).map(|i| 0.2 + (i as f32 / 39.0 * 3.1).sin()).collect(), width: w, ..Default::default() };
	let (d, id) = doc(vec![layer(
		"a",
		vec![
			Stroke { fill_paint: paint(PaintKind::Linear, &[RED, Vec4::ONE, BLUE]), ..shape("rectangle", (-0.5, 0.45), RED, &[("width", 0.8.into()), ("height", 0.4.into()), ("radius", 0.1.into())]) },
			Stroke { fill_paint: Paint { start: Vec2::splat(0.5), end: Vec2::new(1.0, 0.5), ..paint(PaintKind::Conic, &[RED, BLUE]) }, stroke: true, width: 0.03, ..shape("ellipse", (0.4, 0.45), RED, &[("width", 0.5.into()), ("height", 0.5.into())]) },
			wave(-0.1, 0.1),
			Stroke { hardness: 0.1, stroke_color: BLUE, ..wave(-0.45, 0.12) },
			Stroke { dash: vec![0.08, 0.05], cap: CapStyle::Butt, ..wave(-0.75, 0.03) },
		],
	)]);
	golden("strokes", &flat(&d, id, 128, 128, 64.0));

	let mut under = layer("under", vec![shape("rectangle", (0.0, 0.0), RED, &[("width", 1.6.into()), ("height", 0.7.into())])]);
	under.effects.push(modifier("shadow", &[("x", 0.06.into()), ("y", (-0.06).into()), ("size", 0.04.into())]));
	let over = DrawingLayer { blend: BlendMode::Screen, opacity: 0.8, ..layer("over", vec![shape("ellipse", (0.3, 0.1), BLUE, &[])]) };
	let mask = DrawingLayer { mask_only: true, ..layer("mask", vec![shape("star", (-0.4, 0.0), RED, &[("radius", 0.35.into())])]) };
	let masked = DrawingLayer { masks: vec!["mask".into()], ..layer("masked", vec![shape("rectangle", (-0.4, 0.0), Vec4::new(0.9, 0.7, 0.0, 1.0), &[("width", 1.0.into()), ("height", 0.5.into())])]) };
	let mut glow = layer("glow", vec![shape("heart", (0.3, 0.1), Vec4::ONE, &[("size", 0.3.into())])]);
	glow.effects.push(modifier("glow", &[]));
	let (d, id) = doc(vec![under, over, mask, masked, glow]);
	golden("layers", &flat(&d, id, 128, 128, 64.0));

	let mut l = Vec::new();
	for (i, (k, p)) in [("draw_repeat", vec![("mode", "circle".into()), ("count", 5.into()), ("radius", 0.2.into())]), ("draw_multiple", vec![]), ("draw_zigzag", vec![]), ("draw_twist", vec![]), ("draw_dash", vec![]), ("draw_noise", vec![])].into_iter().enumerate() {
		let mut x = layer(k, vec![Stroke { stroke: true, width: 0.015, fill: i % 2 == 0, ..shape("rectangle", (0.0, 0.0), RED, &[("width", 0.3.into()), ("height", 0.2.into())]) }]);
		x.location = Vec3::new((i % 3) as f32 * 0.65 - 0.65, 0.4 - (i / 3) as f32 * 0.8, 0.0);
		x.modifiers.push(modifier(k, &p));
		l.push(x);
	}
	let (d, id) = doc(l);
	golden("modifiers", &flat(&d, id, 128, 128, 64.0));
}

fn eye(from: Vec3, to: Vec3, w: usize, h: usize) -> View {
	// depth 1 near, 0 far away
	let f = 2.0;
	let p = Mat4::from_cols(Vec4::new(f * h as f32 / w as f32, 0.0, 0.0, 0.0), Vec4::new(0.0, f, 0.0, 0.0), Vec4::new(0.0, 0.0, 0.0, -1.0), Vec4::new(0.0, 0.0, 0.01, 0.0));
	View::new(p * r3d_core::commands::look_at(from, to).inverse(), w, h)
}
fn scene(s: Vec<Stroke>, f: impl FnOnce(&mut Drawing, &mut Object)) -> Document {
	r3d_2d::init();
	let mut d = Document::new();
	let mut x = Drawing { layers: vec![layer("a", s)], ..Default::default() };
	let mut o = Object::new("D", None);
	f(&mut x, &mut o);
	let id = d.add(x);
	o.data = Some(id.into());
	d.spawn(o, None);
	d
}
#[test]
fn widths_follow_the_perspective() {
	// two lines of the same width, one twice as far away
	let line = |x: f32, z: f32| Stroke { points: vec![Vec3::new(x, -40.0, z), Vec3::new(x, 40.0, z)].into(), width: 0.1, ..Default::default() };
	let d = scene(vec![line(-0.5, 0.0), line(1.0, -4.0)], |_, _| {});
	let v = eye(Vec3::new(0.0, 0.0, 4.0), Vec3::ZERO, 400, 400);
	let p = paint(&d, 1.0, &v, None);
	let row = |a: usize, b: usize| (a..b).map(|x| p.get(x, 200).w).sum::<f32>();
	// 400 px high, f = 2: 400 px per unit at distance 1
	assert!((row(0, 200) - 10.0).abs() < 0.05 && (row(200, 400) - 5.0).abs() < 0.05, "{} {}", row(0, 200), row(200, 400));
}
#[test]
fn lines_through_the_camera() {
	// from far ahead to far behind the eye, close by it
	for x in [0.3, 0.02, -1.0] {
		let s = Stroke { points: vec![Vec3::new(x, -0.2, -20.0), Vec3::new(x, -0.2, 20.0)].into(), width: 0.05, ..Default::default() };
		let fill = Stroke { fill: true, stroke: false, points: vec![Vec3::new(-1.0, -0.5, -10.0), Vec3::new(1.0, -0.5, -10.0), Vec3::new(1.0, -0.5, 10.0), Vec3::new(-1.0, -0.5, 10.0)].into(), cyclic: true, ..Default::default() };
		let d = scene(vec![fill, s], |_, _| {});
		let p = paint(&d, 1.0, &eye(Vec3::ZERO, Vec3::NEG_Z, 200, 200), None);
		assert!(p.px.iter().all(|c| c.is_finite() && c.w <= 1.0001));
		// below the horizon only
		assert!((0..99).all(|y| (0..200).all(|x| p.get(x, y).w == 0.0)), "{x}");
		assert!(p.get(100, 190).w > 0.99);
	}
}
#[test]
fn depth_hides_and_in_front_does_not() {
	let quad = || shape("rectangle", (0.0, 0.0), RED, &[("width", 2.0.into()), ("height", 2.0.into())]);
	let v = eye(Vec3::new(0.0, 0.0, 4.0), Vec3::ZERO, 80, 80);
	// something at distance 3 on the left, at 5 on the right
	let planar: Vec<f32> = (0..6400).map(|i| if i % 80 < 40 { 3.0 } else { 5.0 }).collect();
	let depth = Depth { values: &planar, kind: DepthKind::Planar };
	let p = paint(&scene(vec![quad()], |_, _| {}), 1.0, &v, Some(depth));
	assert!(p.get(30, 40).w == 0.0 && p.get(50, 40).w > 0.999);
	let p = paint(&scene(vec![quad()], |d, _| d.in_front = true), 1.0, &v, Some(depth));
	assert!(p.get(30, 40).w > 0.999);
	let p = paint(&scene(vec![quad()], |_, o| o.location.z = 1.5), 1.0, &v, Some(depth));
	assert!(p.get(30, 40).w > 0.999);
	// an effect makes a picture of the layer: it is tested as a plane
	let p = paint(&scene(vec![quad()], |d, _| d.layers[0].effects.push(modifier("blur", &[("size", 0.01.into())]))), 1.0, &v, Some(depth));
	assert!(p.get(30, 40).w == 0.0 && p.get(50, 40).w > 0.99);
	// drawings on the screen know no depth
	let p = paint(&scene(vec![shape("ellipse", (0.0, 0.0), RED, &[("width", 800.0.into()), ("height", 800.0.into())])], |d, _| d.screen_space = true), 1.0, &v, Some(depth));
	assert!(p.get(30, 40).w > 0.999);
}
#[test]
fn callouts_fade_behind_things() {
	let mut s = shape("callout", (0.0, 0.0), Vec4::ONE, &[("text", "A".into()), ("hidden", 0.25.into()), ("marker_size", 200.0.into())]);
	s.stroke = true;
	s.width = 4.0;
	let v = eye(Vec3::new(0.0, 0.0, 4.0), Vec3::ZERO, 80, 80);
	let at = |z: f32| {
		let planar = vec![z; 6400];
		paint(&scene(vec![s.clone()], |d, _| d.screen_space = true), 1.0, &v, Some(Depth { values: &planar, kind: DepthKind::Planar })).get(40, 40).w
	};
	assert!((at(5.0) - 1.0).abs() < 1e-3 && (at(3.0) - 0.25).abs() < 0.01, "{} {}", at(5.0), at(3.0));
	// the point on the surface itself is not hidden by it
	assert!((at(4.0) - 1.0).abs() < 1e-3);
}

/// A small random number generator: the tests must do the same every time.
struct Dice(u64);
impl Dice {
	fn next(&mut self) -> f32 {
		self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
		((self.0 >> 40) as f32) / (1u64 << 24) as f32
	}
	fn pick(&mut self, n: usize) -> usize {
		((self.next() * n as f32) as usize).min(n - 1)
	}
	fn number(&mut self, wild: bool) -> f32 {
		match self.pick(if wild { 40 } else { 1000 }) {
			0 if wild => f32::NAN,
			1 if wild => f32::INFINITY,
			2 if wild => 1e30,
			3 if wild => -1e12,
			4 => 0.0,
			5 => 1e-30,
			_ => self.next() * 3.0 - 1.5,
		}
	}
	fn stroke(&mut self, wild: bool) -> Stroke {
		let n = [0, 1, 2, 3, 7, 40][self.pick(6)];
		let mut points: Vec<Vec3> = (0..n).map(|_| Vec3::new(self.number(wild), self.number(wild), if self.next() < 0.3 { self.number(wild) } else { 0.0 })).collect();
		if n > 2 && self.next() < 0.3 {
			points[1] = points[0];
		}
		let handles: Vec<[f32; 6]> = if self.next() < 0.4 { (0..n).map(|_| std::array::from_fn(|_| self.number(wild))).collect() } else { Vec::new() };
		let some = |d: &mut Dice, p: f32| if d.next() < p { (0..n).map(|_| d.next() * 1.5).collect::<Vec<f32>>() } else { Vec::new() };
		let (pressure, opacity) = (some(self, 0.5), some(self, 0.2));
		let colors: Vec<Vec4> = if self.next() < 0.2 { (0..n).map(|_| Vec4::new(self.next(), self.next(), self.next(), self.next())).collect() } else { Vec::new() };
		let contours: Vec<u32> = if self.next() < 0.2 { vec![self.pick(9) as u32, 2] } else { Vec::new() };
		Stroke {
			points: points.into(),
			handles: handles.into(),
			pressure: pressure.into(),
			opacity: opacity.into(),
			colors: colors.into(),
			contours: contours.into(),
			cyclic: self.next() < 0.5,
			width: self.next() * self.next() * 0.4,
			hardness: if self.next() < 0.3 { self.next() } else { 1.0 },
			cap: [CapStyle::Round, CapStyle::Butt, CapStyle::Square][self.pick(3)],
			join: [JoinStyle::Round, JoinStyle::Miter, JoinStyle::Bevel][self.pick(3)],
			fill: self.next() < 0.5,
			stroke: self.next() < 0.8,
			fill_rule: if self.next() < 0.5 { FillRule::EvenOdd } else { FillRule::NonZero },
			dash: if self.next() < 0.2 { vec![self.next() * 0.2, self.next() * 0.1] } else { Vec::new() },
			trim_start: if self.next() < 0.2 { self.next() } else { 0.0 },
			trim_end: if self.next() < 0.2 { self.next() } else { 1.0 },
			trim_offset: if self.next() < 0.2 { self.number(wild) } else { 0.0 },
			alpha: self.next(),
			..Default::default()
		}
	}
}
fn sound(p: &Picture) -> bool {
	p.px.iter().all(|c| c.is_finite() && c.w >= -1e-5 && c.w <= 1.001)
}
#[test]
fn any_stroke_can_be_painted() {
	let mut dice = Dice(7);
	for round in 0..300 {
		let wild = round % 2 == 1;
		let s: Vec<Stroke> = (0..3).map(|_| dice.stroke(wild)).collect();
		let d = scene(s.clone(), |_, _| {});
		let id = d.drawings.ids()[0];
		assert!(sound(&flat(&d, id, 48, 48, 20.0)), "round {round}: {s:?}");
		let v = eye(Vec3::new(dice.next(), dice.next(), dice.next() * 2.0), Vec3::new(0.1, 0.0, -1.0), 48, 48);
		assert!(sound(&paint(&d, 1.0, &v, None)), "round {round}: {s:?}");
	}
}
#[test]
fn any_stroke_can_be_worked_on() {
	use r3d_2d::{boolean, geo};
	let mut dice = Dice(99);
	for round in 0..120 {
		let (a, b) = (dice.stroke(round % 4 == 3), dice.stroke(false));
		let d = scene(vec![a.clone(), b.clone()], |_, _| {});
		let id = d.drawings.ids()[0];
		let m = r3d_2d::mesh::build(&r3d_2d::eval::Ctx::new(&d, d.drawings.get(id).unwrap(), 1.0), "m");
		assert!(m.positions.iter().all(|p| p.is_finite()), "round {round}: {a:?}");
		let (svg, _) = r3d_2d::svg::export(&d, id, &Default::default()).unwrap();
		// without the letters of packed pictures
		let svg: String = svg.split("base64,").map(|p| p.split_once('"').map_or(p, |x| x.1)).collect();
		assert!(!svg.contains("NaN") && !svg.contains("inf"), "round {round}");
		for op in [boolean::Op::Union, boolean::Op::Subtract, boolean::Op::Intersect, boolean::Op::Exclude] {
			assert!(boolean::total(&boolean::combine(&boolean::area_of(&a, 1e-3), &boolean::area_of(&b, 1e-3), op)).is_finite());
		}
		for t in [0.0, 0.3, 1.0] {
			let x = r3d_2d::tween::stroke(&b, &dice.stroke(false), t);
			assert!(x.points.iter().all(|p| p.is_finite()) && x.pressure.iter().all(|p| p.is_finite()));
		}
		let p = geo::paths(&b);
		let mut c = b.clone();
		geo::set_paths(&mut c, &p);
		assert_eq!(c.points.len(), b.points.len(), "round {round}: {b:?}");
	}
}
#[test]
fn every_modifier_takes_any_setting() {
	let mut dice = Dice(5);
	r3d_2d::init();
	for def in r3d_2d::modify::definitions() {
		for round in 0..12 {
			let mut p = def.defaults();
			if round > 0 {
				for x in &def.props {
					let v = match &x.default {
						Value::Float(_) => Value::Float(dice.number(round > 8) as f64),
						Value::Int(_) => Value::Int(dice.pick(9) as i64 - 2),
						Value::Bool(_) => Value::Bool(dice.next() < 0.5),
						Value::Vec2(_) => Value::Vec2(Vec2::new(dice.number(false), dice.number(false))),
						Value::Vec3(_) => Value::Vec3(Vec3::new(dice.number(false), dice.number(false), 0.0)),
						Value::Str(_) if !x.options.is_empty() => Value::Str(x.options[dice.pick(x.options.len())].0.clone()),
						_ => continue,
					};
					p.insert(x.name.clone(), v);
				}
			}
			let mut l = layer("a", vec![dice.stroke(false), shape("star", (0.0, 0.0), RED, &[]), shape("text", (0.0, 0.0), BLUE, &[("text", "ab c".into())])]);
			l.modifiers.push(Modifier { name: "m".into(), kind: def.id.clone(), params: p.clone(), ..Default::default() });
			let (d, id) = doc(vec![l]);
			assert!(sound(&flat(&d, id, 40, 40, 16.0)), "{} {p:?}", def.id);
		}
	}
}
#[test]
fn every_effect_takes_any_setting() {
	let mut dice = Dice(11);
	r3d_2d::init();
	for def in defs::list(DefKind::Effect) {
		for round in 0..6 {
			let mut p = def.defaults();
			if round > 0 {
				for x in &def.props {
					let v = match &x.default {
						Value::Float(_) => Value::Float(dice.number(false) as f64),
						Value::Bool(_) => Value::Bool(dice.next() < 0.5),
						Value::Str(_) if !x.options.is_empty() => Value::Str(x.options[dice.pick(x.options.len())].0.clone()),
						_ => continue,
					};
					p.insert(x.name.clone(), v);
				}
			}
			let mut l = layer("a", vec![shape("star", (0.0, 0.0), RED, &[])]);
			l.effects.push(Modifier { name: "m".into(), kind: def.id.clone(), params: p.clone(), ..Default::default() });
			let (d, id) = doc(vec![l]);
			let x = flat(&d, id, 40, 40, 16.0);
			assert!(x.px.iter().all(|c| c.is_finite() && c.w <= 1.001), "{} {p:?}", def.id);
		}
	}
}

#[test]
fn a_turned_paper_shows_the_same_picture() {
	let (doc, id) = scene_for_turning();
	let mut k = Canvas::new(201, 201, Vec2::ZERO, 50.0);
	let a = paint_drawing(&doc, id, Id::NONE, 1.0, &k);
	k.turn = std::f32::consts::FRAC_PI_2;
	let b = paint_drawing(&doc, id, Id::NONE, 1.0, &k);
	(k.turn, k.mirror) = (0.0, true);
	let c = paint_drawing(&doc, id, Id::NONE, 1.0, &k);
	let mut worst = (0.0f32, 0.0f32);
	for y in 0..201 {
		for x in 0..201 {
			worst.0 = worst.0.max((a.get(x, y) - b.get(y, 200 - x)).abs().max_element());
			worst.1 = worst.1.max((a.get(x, y) - c.get(200 - x, y)).abs().max_element());
		}
	}
	assert!(a.px.iter().any(|p| p.w > 0.9) && worst.0 < 0.08 && worst.1 < 0.08, "{worst:?}");
}
#[test]
fn the_pen_shows_what_it_will_leave() {
	let (mut doc, id) = scene_for_turning();
	let s = r3d_2d::pen::stroke(&r3d_2d::pen::definition("ink").unwrap(), &PropMap::new(), &[Vec3::new(-1.0, 1.0, 0.0), Vec3::new(0.0, 1.4, 0.0), Vec3::new(1.0, 1.0, 0.0)], &[], false);
	let k = Canvas::new(200, 200, Vec2::ZERO, 50.0);
	let d = doc.drawings.get(id).unwrap().clone();
	let alone = r3d_2d::paint_stroke(&doc, &d, Id::NONE, 0, s.clone(), 1.0, &k.view(), Mat4::IDENTITY);
	doc.drawings.get_mut(id).unwrap().layers[0].frames[0].strokes = vec![s].into();
	let all = paint_drawing(&doc, id, Id::NONE, 1.0, &k);
	assert!(alone.px.iter().any(|p| p.w > 0.9) && alone.px.iter().zip(&all.px).all(|(a, b)| a.abs_diff_eq(*b, 1e-5)));
}
fn scene_for_turning() -> (Document, Id<Drawing>) {
	let line = |p: &[(f32, f32)], c: Vec4, w: f32| Stroke { points: p.iter().map(|p| Vec3::new(p.0, p.1, 0.0)).collect(), width: w, stroke_color: c, ..Default::default() };
	let tri = Stroke { points: vec![Vec3::new(-1.0, -1.0, 0.0), Vec3::new(0.5, -0.8, 0.0), Vec3::new(0.0, 0.3, 0.0)].into(), cyclic: true, fill: true, stroke: false, fill_color: Vec4::new(0.9, 0.2, 0.1, 1.0), ..Default::default() };
	let mut doc = Document::new();
	let frame = DrawingFrame { frame: 0, strokes: vec![tri, line(&[(-1.5, 0.0), (0.2, 0.7), (1.5, 0.3)], Vec4::new(0.1, 0.3, 0.9, 1.0), 0.15)].into(), ..Default::default() };
	let id = doc.drawings.add(Drawing { layers: vec![DrawingLayer { name: "L".into(), location: Vec3::new(0.2, 0.1, 0.0), rotation: Vec3::new(0.0, 0.0, 0.3), frames: vec![frame], ..Default::default() }], active_layer: "L".into(), ..Default::default() });
	(doc, id)
}
#[test]
fn drawings_on_the_screen_by_themselves() {
	// a window onto the picture of the camera shows the same as the canvas there
	let mut d = scene(vec![shape("rectangle", (200.0, 100.0), RED, &[("width", 400.0.into()), ("height", 200.0.into())])], |d, _| (d.screen_space, d.canvas) = (true, Vec2::new(1920.0, 1080.0)));
	d.active_scene_mut().frame = 1.0;
	let world = r3d_eval::World::new(&d);
	assert!(r3d_2d::has_screen(&d, false));
	let k = Canvas::new(192, 108, Vec2::ZERO, 108.0);
	let p = r3d_2d::paint_screen(&d, &world, 1.0, &k, false);
	assert!((cover(&p) - 40.0 * 20.0).abs() < 1.0, "{}", cover(&p));
	assert!(p.get(96 + 20, 54 - 10).w > 0.99);
	// twice as near, moved to its middle
	let k = Canvas::new(192, 108, Vec2::new(200.0, 100.0) / 1080.0, 216.0);
	let p = r3d_2d::paint_screen(&d, &world, 1.0, &k, false);
	assert!((cover(&p) - 80.0 * 40.0).abs() < 1.0 && p.get(96, 54).w > 0.99);
}
