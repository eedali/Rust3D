//! Live shapes: a stroke whose points come from settings. `Stroke::kind` names the definition, `Stroke::params` holds the
//! settings, and every one of them can be keyed. Everything is centred on the place of the stroke unless said otherwise.
use crate::eval::{Ctx, Piece};
use crate::geo::{self, Knot, Path};
use crate::modify::ops::rounded;
use crate::{callout, text};
use r3d_core::defs::{Def, PropDef};
use r3d_core::glam::{Mat4, Vec2, Vec3};
use r3d_core::{CapStyle, Document, Drawing, DrawingLayer, JoinStyle, PropMap, Stroke, Value};
use rustc_hash::FxHashMap;
use std::f32::consts::{FRAC_PI_2, PI, TAU};
use std::sync::{Arc, LazyLock};

type PathFn = fn(&Get) -> Vec<Path>;
type PieceFn = fn(&Ctx, &DrawingLayer, &Stroke, u32) -> Vec<Piece>;
#[derive(Clone, Copy)]
pub enum Make {
	/// one stroke; closed or not follows from its paths
	Path(PathFn),
	/// several, or something that has to look at the scene
	Pieces(PieceFn),
}
static TABLE: LazyLock<FxHashMap<String, (Arc<Def>, Make)>> = LazyLock::new(|| table().into_iter().map(|(d, m)| (d.id.clone(), (Arc::new(d), m))).collect());

pub fn definitions() -> Vec<Arc<Def>> {
	let mut v: Vec<_> = TABLE.values().map(|x| x.0.clone()).collect();
	v.sort_by(|a, b| a.id.cmp(&b.id));
	v
}
pub fn def(kind: &str) -> Option<Arc<Def>> {
	TABLE.get(kind).map(|x| x.0.clone())
}

/// Settings of a shape with defaults for what is missing.
pub struct Get<'a> {
	pub def: &'a Def,
	pub p: &'a PropMap,
}
impl Get<'_> {
	pub fn v(&self, n: &str) -> Value {
		self.def.get(self.p, n)
	}
	pub fn f(&self, n: &str) -> f32 {
		let v = self.v(n).f32();
		if v.is_finite() { v } else { 0.0 }
	}
	pub fn i(&self, n: &str) -> i64 {
		self.v(n).as_i64().unwrap_or(0)
	}
	pub fn b(&self, n: &str) -> bool {
		self.v(n).as_bool().unwrap_or(false)
	}
	pub fn s(&self, n: &str) -> String {
		self.v(n).as_str().unwrap_or_default().to_string()
	}
	pub fn v2(&self, n: &str) -> Vec2 {
		let v = self.v(n).vec2();
		if v.is_finite() { v } else { Vec2::ZERO }
	}
	pub fn v3(&self, n: &str) -> Vec3 {
		let v = self.v(n).vec3();
		if v.is_finite() { v } else { Vec3::ZERO }
	}
	pub fn points(&self, n: &str) -> Vec<Vec3> {
		match self.v(n) {
			Value::List(l) => l.iter().map(|p| p.vec3()).map(|p| if p.is_finite() { p } else { Vec3::ZERO }).collect(),
			_ => Vec::new(),
		}
	}
}

/// Live shape to pieces.
pub fn expand(c: &Ctx, l: &DrawingLayer, s: &Stroke, i: u32) -> Vec<Piece> {
	match TABLE.get(&s.kind) {
		Some((_, Make::Pieces(f))) => f(c, l, s, i),
		_ => vec![Piece::new(bake(s), i)],
	}
}
/// Live shape to a plain stroke. Shapes of several parts give those that belong together as one outline.
pub fn bake(s: &Stroke) -> Stroke {
	if s.kind.is_empty() {
		return s.clone();
	}
	let mut t = Stroke { kind: String::new(), params: PropMap::new(), ..s.clone() };
	match TABLE.get(&s.kind) {
		None => return t,
		Some((d, Make::Path(f))) => {
			(t.pressure, t.opacity, t.colors, t.handles, t.point_selected) = Default::default();
			t.groups.clear();
			t.points = Default::default();
			geo::set_paths(&mut t, &f(&Get { def: d, p: &s.params }));
		}
		Some((_, Make::Pieces(f))) => {
			static EMPTY: LazyLock<(Document, Drawing, DrawingLayer)> = LazyLock::new(|| (Document::new(), Drawing::default(), DrawingLayer::default()));
			let c = Ctx::new(&EMPTY.0, &EMPTY.1, 0.0);
			let still = Stroke { location: Vec3::ZERO, rotation: 0.0, scale: Vec2::ONE, pivot: Vec3::ZERO, ..s.clone() };
			let v = f(&c, &EMPTY.2, &still, 0);
			t = Stroke { points: Default::default(), ..t };
			merge(&mut t, v);
		}
	}
	t
}
/// Pieces as contours of one stroke, as long as they are all closed; else the first open one.
pub fn merge(t: &mut Stroke, v: Vec<Piece>) {
	let open = v.iter().find(|p| !p.s.cyclic).cloned();
	let list: Vec<Piece> = open.map_or(v, |p| vec![p]);
	let paths: Vec<Path> = list.into_iter().flat_map(|p| geo::paths(&crate::eval::plain(p))).collect();
	geo::set_paths(t, &paths);
}

// ---- outlines

fn knot(p: Vec2, l: Vec2, r: Vec2) -> Knot {
	Knot { l: l.extend(0.0), r: r.extend(0.0), ..Knot::new(p.extend(0.0)) }
}
/// Rectangle with corner radii in the order top left, top right, bottom right, bottom left. `smooth` stretches the
/// corners into the sides, as on icons of phones, without moving their middle.
pub fn round_rect(lo: Vec2, hi: Vec2, r: [f32; 4], smooth: f32) -> Path {
	let (lo, hi) = (lo.min(hi), lo.max(hi));
	let d = hi - lo;
	let most = d.min_element() * 0.5;
	let c = [(Vec2::new(lo.x, hi.y), Vec2::NEG_Y, Vec2::X), (hi, Vec2::NEG_X, Vec2::NEG_Y), (Vec2::new(hi.x, lo.y), Vec2::Y, Vec2::NEG_X), (lo, Vec2::X, Vec2::Y)];
	let mut k = Vec::with_capacity(8);
	for (i, (p, a, b)) in c.into_iter().enumerate() {
		let r0 = r[i].clamp(0.0, most);
		if r0 <= most * 1e-5 {
			k.push(knot(p, p, p));
			continue;
		}
		let cut = (r0 * (1.0 + smooth.clamp(0.0, 1.0))).min(most);
		let h = (4.0 - 8.0 * 0.292_893_2 * r0 / cut) / 3.0;
		let (x, y) = (p + a * cut, p + b * cut);
		k.push(knot(x, x, x.lerp(p, h)));
		k.push(knot(y, y.lerp(p, h), y));
	}
	// counter-clockwise, like all outlines here
	let mut p = Path { knots: k, closed: true };
	p.reverse();
	p
}
/// Arc of an ellipse from angle `a` over `sweep`.
pub fn arc(c: Vec2, r: Vec2, a: f32, sweep: f32) -> Vec<Knot> {
	let n = ((sweep.abs() / FRAC_PI_2).ceil() as usize).clamp(1, 256);
	let step = sweep / n as f32;
	let h = 4.0 / 3.0 * (step * 0.25).tan();
	(0..=n)
		.map(|i| {
			let t = a + step * i as f32;
			let (s, k) = t.sin_cos();
			let p = c + r * Vec2::new(k, s);
			let d = r * Vec2::new(-s, k) * h;
			knot(p, if i == 0 { p } else { p - d }, if i == n { p } else { p + d })
		})
		.collect()
}
pub fn ellipse(c: Vec2, r: Vec2) -> Path {
	let mut k = arc(c, r, 0.0, TAU);
	let last = k.pop().unwrap();
	k[0].l = last.l;
	Path { knots: k, closed: true }
}
fn anchored(g: &Get, size: Vec2) -> (Vec2, Vec2) {
	let lo = -size * g.v2("anchor");
	(lo, lo + size)
}
fn size(g: &Get) -> Vec2 {
	Vec2::new(g.f("width").max(0.0), g.f("height").max(0.0))
}

fn rectangle(g: &Get) -> Vec<Path> {
	let (lo, hi) = anchored(g, size(g));
	let r = g.f("radius");
	let k = g.v("corners").vec4();
	vec![round_rect(lo, hi, [r * k.x, r * k.y, r * k.z, r * k.w], g.f("smooth"))]
}
fn oval(g: &Get) -> Vec<Path> {
	let (lo, hi) = anchored(g, size(g));
	vec![ellipse((lo + hi) * 0.5, (hi - lo) * 0.5)]
}
fn arc_shape(g: &Get) -> Vec<Path> {
	let s = g.f("sweep").clamp(-TAU * 64.0, TAU * 64.0);
	vec![Path { knots: arc(Vec2::ZERO, Vec2::splat(g.f("radius").max(0.0)), g.f("start"), s), closed: false }]
}
/// Slice of a disc or ring with rounded corners.
fn pie(g: &Get) -> Vec<Path> {
	let (r, a, s) = (g.f("radius").max(0.0), g.f("start"), g.f("sweep").clamp(-TAU, TAU));
	let inner = g.f("inner").clamp(0.0, 0.999) * r;
	if s.abs() >= TAU - 1e-4 {
		return ring_of(r, inner);
	}
	if s == 0.0 || r <= 0.0 {
		return Vec::new();
	}
	let mut k = arc(Vec2::ZERO, Vec2::splat(r), a, s);
	if inner > 0.0 {
		k.extend(arc(Vec2::ZERO, Vec2::splat(inner), a + s, -s));
	} else {
		k.push(Knot::new(Vec3::ZERO));
	}
	let mut p = Path { knots: k, closed: true };
	if s < 0.0 {
		p.reverse();
	}
	let c = g.f("corner");
	vec![if c > 0.0 { rounded(&p, c) } else { p }]
}
fn ring_of(r: f32, inner: f32) -> Vec<Path> {
	let mut v = vec![ellipse(Vec2::ZERO, Vec2::splat(r))];
	if inner > 0.0 {
		let mut h = ellipse(Vec2::ZERO, Vec2::splat(inner));
		h.reverse();
		v.push(h);
	}
	v
}
fn ring(g: &Get) -> Vec<Path> {
	let r = g.f("radius").max(0.0);
	ring_of(r, r * g.f("inner").clamp(0.0, 0.999))
}
fn around(n: usize, f: impl Fn(usize) -> f32) -> Path {
	Path::new((0..n).map(|i| (Vec2::from_angle(FRAC_PI_2 + TAU * i as f32 / n as f32) * f(i)).extend(0.0)), true)
}
fn polygon(g: &Get) -> Vec<Path> {
	let r = g.f("radius").max(0.0);
	vec![rounded(&around(g.i("sides").clamp(3, 1000) as usize, |_| r), g.f("corner"))]
}
fn star(g: &Get) -> Vec<Path> {
	let (r, k) = (g.f("radius").max(0.0), g.f("inner").clamp(0.0, 1.0));
	let p = around(g.i("points").clamp(2, 1000) as usize * 2, |i| if i % 2 == 0 { r } else { r * k });
	let (outer, inner) = (g.f("corner"), g.f("inner_corner"));
	if inner == outer || inner <= 0.0 {
		if outer <= 0.0 || inner == outer {
			return vec![rounded(&p, outer)];
		}
		// only the tips
		return vec![round_some(&p, outer, |i| i % 2 == 0)];
	}
	let tips = round_some(&p, outer, |i| i % 2 == 0);
	let step = tips.knots.len() * 2 / p.knots.len();
	vec![if step == 3 { round_some(&tips, inner, |i| i % 3 == 2) } else { round_some(&tips, inner, |i| i % 2 == 1) }]
}
/// Round chosen corners only.
fn round_some(p: &Path, r: f32, on: impl Fn(usize) -> bool) -> Path {
	if r <= 0.0 {
		return p.clone();
	}
	let n = p.knots.len();
	let mut out = Vec::new();
	for i in 0..n {
		if !on(i) {
			out.push(p.knots[i].clone());
			continue;
		}
		let (a, b, c) = (p.knots[(i + n - 1) % n].p, p.knots[i].p, p.knots[(i + 1) % n].p);
		let t = rounded(&Path::new([a.lerp(b, 0.5), b, b.lerp(c, 0.5)], false), r);
		out.extend(t.knots[1..t.knots.len() - 1].iter().cloned());
	}
	Path { knots: out, closed: true }
}
fn line(g: &Get) -> Vec<Path> {
	vec![Path::new([g.v3("from"), g.v3("to")], false)]
}
fn polyline(g: &Get) -> Vec<Path> {
	let mut p = Path::new(g.points("points"), g.b("closed"));
	if g.b("smooth") {
		p.auto_handles();
	} else {
		p = rounded(&p, g.f("corner"));
	}
	vec![p]
}
fn bracket(g: &Get) -> Vec<Path> {
	// opens to the right, tip to the left
	let (h, w) = (g.f("height") * 0.5, g.f("width"));
	let v = |x: f32, y: f32| Vec2::new(x, y);
	let k = match g.s("form").as_str() {
		"square" => vec![v(w, h), v(0.0, h), v(0.0, -h), v(w, -h)].into_iter().map(|p| knot(p, p, p)).collect(),
		"angle" => vec![v(w, h), v(0.0, 0.0), v(w, -h)].into_iter().map(|p| knot(p, p, p)).collect(),
		"round" => vec![knot(v(w, h), v(w, h), v(0.0, h * 0.55)), knot(v(w, -h), v(0.0, -h * 0.55), v(w, -h))],
		_ => {
			let (m, r) = (w * 0.5, (w * 0.5).min(h * 0.5));
			vec![
				knot(v(w, h), v(w, h), v(m + (w - m) * 0.4, h)),
				knot(v(m, h - r), v(m, h - r * 0.4), v(m, h - r)),
				knot(v(m, r), v(m, r), v(m, r * 0.4)),
				knot(v(0.0, 0.0), v(m * 0.6, 0.0), v(m * 0.6, 0.0)),
				knot(v(m, -r), v(m, -r * 0.4), v(m, -r)),
				knot(v(m, r - h), v(m, r - h), v(m, r * 0.4 - h)),
				knot(v(w, -h), v(m + (w - m) * 0.4, -h), v(w, -h)),
			]
		}
	};
	let mut p = Path { knots: k, closed: false };
	p.knots.iter_mut().for_each(|k| k.shift(Vec3::new(-w * 0.5, 0.0, 0.0)));
	vec![p]
}
fn wave(g: &Get) -> Vec<Path> {
	let (len, a, l) = (g.f("length").max(0.0), g.f("amplitude"), g.f("wavelength").max(1e-4));
	let phase = g.f("phase");
	let x0 = -len * 0.5;
	let form = g.s("form");
	let steps = match form.as_str() {
		"sine" | "" => 4.0,
		_ => 2.0,
	};
	if len <= 0.0 {
		return Vec::new();
	}
	// breaks at equal shares of the wave, wherever the phase puts them
	let mut u: Vec<f32> = vec![0.0];
	let n = ((len / l * steps) as usize).min(100_000) + 2;
	let first = (phase / TAU * steps).ceil();
	u.extend((0..n).map(|i| ((first + i as f32) / steps - phase / TAU) * l).filter(|x| *x > 1e-5 && *x < len - 1e-5));
	u.push(len);
	let at = |x: f32| x / l * TAU + phase;
	let saw = |t: f32| (t / TAU).rem_euclid(1.0);
	match form.as_str() {
		"triangle" => vec![Path::new(u.iter().map(|x| { let s = saw(at(*x) + FRAC_PI_2); Vec3::new(x0 + x, a * if s < 0.5 { 4.0 * s - 1.0 } else { 3.0 - 4.0 * s }, 0.0) }), false)],
		"square" => {
			let mut p = Vec::new();
			for w in u.windows(2) {
				let y = if saw(at((w[0] + w[1]) * 0.5)) < 0.5 { a } else { -a };
				p.extend([Vec3::new(x0 + w[0], y, 0.0), Vec3::new(x0 + w[1], y, 0.0)]);
			}
			vec![Path::new(p, false)]
		}
		"saw" => {
			let mut p = Vec::new();
			for w in u.windows(2) {
				let y = |x: f32, e: f32| a * (2.0 * saw(at(x) + e) - 1.0);
				p.extend([Vec3::new(x0 + w[0], y(w[0], 1e-3), 0.0), Vec3::new(x0 + w[1], y(w[1], -1e-3), 0.0)]);
			}
			vec![Path::new(p, false)]
		}
		_ => {
			let k: Vec<Knot> = u
				.iter()
				.enumerate()
				.map(|(i, &x)| {
					let (y, slope) = (a * at(x).sin(), a * at(x).cos() * TAU / l);
					let p = Vec2::new(x0 + x, y);
					let side = |d: f32| p + Vec2::new(d, d * slope) / 3.0;
					knot(p, if i > 0 { side(u[i - 1] - x) } else { p }, if i + 1 < u.len() { side(u[i + 1] - x) } else { p })
				})
				.collect();
			vec![Path { knots: k, closed: false }]
		}
	}
}
fn grid(g: &Get) -> Vec<Path> {
	let (lo, hi) = anchored(g, size(g));
	let (nx, ny) = (g.i("columns").clamp(1, 2000), g.i("rows").clamp(1, 2000));
	let e = !g.b("border") as i64;
	let mut v = Vec::new();
	for i in e..=nx - e {
		let x = lo.x + (hi.x - lo.x) * i as f32 / nx as f32;
		v.push(Path::new([Vec3::new(x, lo.y, 0.0), Vec3::new(x, hi.y, 0.0)], false));
	}
	for i in e..=ny - e {
		let y = lo.y + (hi.y - lo.y) * i as f32 / ny as f32;
		v.push(Path::new([Vec3::new(lo.x, y, 0.0), Vec3::new(hi.x, y, 0.0)], false));
	}
	v
}
fn bubble(g: &Get) -> Vec<Path> {
	let (lo, hi) = anchored(g, size(g));
	let (tip, w) = (g.v2("tip"), g.f("tail_width").max(0.0));
	let r = g.f("radius").clamp(0.0, (hi - lo).min_element() * 0.5);
	let mut p = round_rect(lo, hi, [r; 4], 0.0);
	let (c, half) = ((lo + hi) * 0.5, ((hi - lo) * 0.5).max(Vec2::splat(1e-6)));
	let d = (tip - c) / half;
	if d.abs().max_element() <= 1.0 {
		return vec![p];
	}
	// side the tail leaves from: middle and direction, counter-clockwise
	let (at, along, room) = if d.x.abs() > d.y.abs() {
		let s = d.x.signum();
		(Vec2::new(c.x + half.x * s, tip.y), Vec2::new(0.0, s), half.y - r)
	} else {
		let s = d.y.signum();
		(Vec2::new(tip.x, c.y + half.y * s), Vec2::new(-s, 0.0), half.x - r)
	};
	let w = w.min(room * 2.0) * 0.5;
	// the root stays near the middle of the box, the tip may lean out
	let off = ((at - c).dot(along) * 0.5).clamp(-(room - w).max(0.0), (room - w).max(0.0));
	let root = at - along * (at - c).dot(along) + along * off;
	let n = p.knots.len();
	let (a, b) = (root - along * w, root + along * w);
	// the straight piece that holds the root
	let i = (0..n)
		.min_by(|x, y| {
			let e = |i: usize| geo::seg_dist(root, p.knots[i].p.truncate(), p.knots[(i + 1) % n].p.truncate()).0;
			e(*x).total_cmp(&e(*y))
		})
		.unwrap_or(0);
	p.knots.splice(i + 1..i + 1, [a, tip, b].map(|q| Knot::new(q.extend(0.0))));
	vec![p]
}
fn cross(g: &Get) -> Vec<Path> {
	let (r, t) = (g.f("radius").max(0.0), g.f("thickness").clamp(0.0, 1.0));
	let a = r * t;
	let p = Path::new([(r, -a), (r, a), (a, a), (a, r), (-a, r), (-a, a), (-r, a), (-r, -a), (-a, -a), (-a, -r), (a, -r), (a, -a)].map(|p| Vec3::new(p.0, p.1, 0.0)), true);
	vec![round_some(&p, g.f("corner"), |i| i % 3 != 2)]
}
fn heart(g: &Get) -> Vec<Path> {
	let k = g.f("size") * 0.5;
	let v = |x: f32, y: f32| Vec2::new(x, y) * k;
	vec![Path { knots: vec![knot(v(0.0, 0.55), v(-0.18, 0.95), v(0.18, 0.95)), knot(v(1.0, 0.4), v(1.0, 0.95), v(1.0, -0.1)), knot(v(0.0, -0.95), v(0.35, -0.6), v(-0.35, -0.6)), knot(v(-1.0, 0.4), v(-1.0, -0.1), v(-1.0, 0.95))], closed: true }]
		.into_iter()
		.map(|mut p| {
			// drawn clockwise above
			p.reverse();
			p
		})
		.collect()
}
fn check(g: &Get) -> Vec<Path> {
	let k = g.f("size") * 0.5;
	vec![Path::new([(-0.8, 0.0), (-0.25, -0.6), (0.85, 0.65)].map(|p| Vec3::new(p.0, p.1, 0.0) * k), false)]
}
fn spiral(g: &Get) -> Vec<Path> {
	let (turns, r0, r1) = (g.f("turns").clamp(-200.0, 200.0), g.f("inner"), g.f("radius"));
	let n = ((turns.abs() * 8.0).ceil() as usize).max(1);
	let mut p = Path::new((0..=n).map(|i| { let u = i as f32 / n as f32; (Vec2::from_angle(turns * TAU * u) * (r0 + (r1 - r0) * u)).extend(0.0) }), false);
	// exact slopes instead of guesses from the neighbours
	let du = 1.0 / n as f32;
	for (i, k) in p.knots.iter_mut().enumerate() {
		let u = i as f32 / n as f32;
		let t = Vec2::from_angle(turns * TAU * u);
		let d = (t * (r1 - r0) + t.perp() * (turns * TAU * (r0 + (r1 - r0) * u))) * du / 3.0;
		(k.l, k.r) = (k.p - d.extend(0.0), k.p + d.extend(0.0));
	}
	(p.knots[0].l, p.knots[n].r) = (p.knots[0].p, p.knots[n].p);
	vec![p]
}
fn gear(g: &Get) -> Vec<Path> {
	let (n, r, d) = (g.i("teeth").clamp(3, 500) as usize, g.f("radius").max(0.0), g.f("depth").clamp(0.0, 0.9));
	let w = g.f("tooth").clamp(0.05, 0.95);
	let step = TAU / n as f32;
	let inner = r * (1.0 - d);
	let mut k = Vec::new();
	for i in 0..n {
		let a = step * i as f32;
		let (top, foot) = (step * w * 0.32, step * w * 0.5);
		let at = |a: f32, r: f32| (Vec2::from_angle(a + FRAC_PI_2) * r).extend(0.0);
		k.extend([at(a - foot, inner), at(a - top, r), at(a + top, r), at(a + foot, inner)]);
	}
	let mut v = vec![rounded(&Path::new(k, true), g.f("corner"))];
	let hole = g.f("hole").clamp(0.0, 0.95) * inner;
	if hole > 0.0 {
		v.extend(ring_of(r, hole).into_iter().skip(1));
	}
	v
}

// ---- arrows

pub const HEADS: &[&str] = &["triangle", "none", "open", "barbed", "circle", "ring", "square", "diamond", "bar"];
/// Outline of a head at the origin that points along +X, its length, and whether it is filled (else a line).
fn head(kind: &str, s: f32) -> Option<(Vec<Path>, f32, bool)> {
	let p = |l: &[(f32, f32)], closed| vec![Path::new(l.iter().map(|p| Vec3::new(p.0 * s, p.1 * s, 0.0)), closed)];
	Some(match kind {
		"triangle" => (p(&[(-1.0, -0.42), (0.0, 0.0), (-1.0, 0.42)], true), 0.9, true),
		"barbed" => (p(&[(-1.0, -0.45), (0.0, 0.0), (-1.0, 0.45), (-0.72, 0.0)], true), 0.7, true),
		"open" => (p(&[(-0.75, -0.55), (0.0, 0.0), (-0.75, 0.55)], false), 0.0, false),
		"circle" => (vec![ellipse(Vec2::ZERO, Vec2::splat(s * 0.35))], 0.0, true),
		"ring" => (vec![ellipse(Vec2::ZERO, Vec2::splat(s * 0.35))], 0.35, false),
		"square" => (p(&[(-0.35, -0.35), (0.35, -0.35), (0.35, 0.35), (-0.35, 0.35)], true), 0.0, true),
		"diamond" => (p(&[(-0.9, 0.0), (-0.45, -0.4), (0.0, 0.0), (-0.45, 0.4)], true), 0.8, true),
		"bar" => (p(&[(0.0, -0.5), (0.0, 0.5)], false), 0.0, false),
		_ => return None,
	})
}
/// Heads on the ends of an open line. They sit where the trimmed line ends, so they ride along while it is drawn.
pub fn with_heads(p: Piece, tail: &str, tip: &str, factor: f32) -> Vec<Piece> {
	if p.s.cyclic || !p.s.stroke || (tail == "none" && tip == "none") {
		return vec![p];
	}
	let tol = crate::boolean::extent(&p.s) * 2e-4;
	let Some(l) = geo::lines(&p.s, tol).into_iter().next() else { return vec![p] };
	let v = l.view();
	let d = v.distances();
	let total = d[d.len() - 1];
	let (a, b) = (p.s.trim_start.min(p.s.trim_end).clamp(0.0, 1.0) * total, p.s.trim_start.max(p.s.trim_end).clamp(0.0, 1.0) * total);
	if b - a <= total * 1e-6 || total <= 0.0 {
		return Vec::new();
	}
	// short lines get small heads
	let size = (p.s.width * factor.max(0.0)).min((b - a) * 0.6);
	let mut heads = Vec::new();
	let (mut from, mut to) = (a, b);
	for (kind, end) in [(tail, false), (tip, true)] {
		let Some((paths, len, fill)) = head(kind, size) else { continue };
		let (at, t) = v.at(&d, if end { b } else { a });
		// direction from a little way back: right for tight bends too
		let back = v.at(&d, if end { b - size * 0.6 } else { a + size * 0.6 }).0;
		let dir = (at - back).truncate().normalize_or(if end { t.truncate() } else { -t.truncate() });
		let m = Mat4::from_translation(at) * Mat4::from_rotation_z(dir.y.atan2(dir.x));
		if end { to -= len * size } else { from += len * size }
		let mut h = Stroke { fill, stroke: !fill, cyclic: paths[0].closed, dash: Vec::new(), trim_start: 0.0, trim_end: 1.0, trim_offset: 0.0, join: if fill { JoinStyle::Miter } else { p.s.join }, ..p.s.clone() };
		(h.pressure, h.opacity, h.colors, h.handles, h.contours, h.point_selected) = Default::default();
		h.groups.clear();
		(h.fill_color, h.fill_paint) = (p.s.stroke_color, p.s.stroke_paint.clone());
		geo::set_paths(&mut h, &paths);
		h.cyclic = paths[0].closed;
		heads.push(Piece { s: h, m: p.m * m, ..p.clone() });
	}
	let mut out = Vec::with_capacity(3);
	if to > from {
		let cut = v.cut(&d, from, to);
		let mut s = Stroke { trim_start: 0.0, trim_end: 1.0, ..p.s.clone() };
		(s.handles, s.contours, s.point_selected) = Default::default();
		s.groups.clear();
		(s.points, s.pressure, s.opacity, s.colors) = (cut.p.into(), cut.w.into(), cut.a.into(), cut.c.into());
		if s.cap == CapStyle::Round && heads.iter().any(|h| h.s.fill) && tail != "none" && tip != "none" {
			s.cap = CapStyle::Butt;
		}
		out.push(Piece { s, ..p });
	}
	out.extend(heads);
	out
}
/// A line from a to b that bows out by `bend` times its length.
pub fn bowed(a: Vec2, b: Vec2, bend: f32) -> Path {
	if bend.abs() < 1e-4 {
		return Path::new([a.extend(0.0), b.extend(0.0)], false);
	}
	// the arc of a circle through both ends
	let d = b - a;
	let t = 2.0 * (2.0 * bend).atan();
	let r = d.length() * 0.5 / t.sin();
	if !r.is_finite() || r.abs() < 1e-9 {
		return Path::new([a.extend(0.0), b.extend(0.0)], false);
	}
	let mid = (a + b) * 0.5;
	let n = d.normalize_or(Vec2::X).perp();
	let c = mid - n * (r * t.cos());
	let from = (a - c).to_angle();
	Path { knots: arc(c, Vec2::splat(r.abs()), from, -2.0 * t), closed: false }
}
fn arrow(_: &Ctx, _: &DrawingLayer, s: &Stroke, i: u32) -> Vec<Piece> {
	let d = &TABLE["arrow"].0;
	let g = Get { def: d, p: &s.params };
	let mut t = Stroke { kind: String::new(), params: PropMap::new(), ..s.clone() };
	geo::set_paths(&mut t, &[bowed(g.v2("from"), g.v2("to"), g.f("bend"))]);
	t.cyclic = false;
	with_heads(Piece::new(t, i), &g.s("tail"), &g.s("head"), g.f("head_size"))
}

fn table() -> Vec<(Def, Make)> {
	let p = |n: &str, v: Value, d: &str| PropDef::new(n, v).desc(d);
	let len = |n: &str, v: f64, d: &str| p(n, v.into(), d).unit("length");
	let ang = |n: &str, v: f32, d: &str| p(n, (v as f64).into(), d).unit("angle");
	let anchor = || p("anchor", Vec2::splat(0.5).into(), "Point of the shape that lies at its place: 0, 0 lower left, 1, 1 upper right");
	let corner = || len("corner", 0.0, "Rounds the corners").min(0.0);
	let d = |id: &str, label: &str, desc: &str, props: Vec<PropDef>| Def::new(id, label, "shape").desc(desc).props(props);
	let pts = |l: &[(f32, f32)]| Value::List(l.iter().map(|p| Value::Vec2(Vec2::new(p.0, p.1))).collect());
	let mut v = vec![
		(
			d("rectangle", "Rectangle", "Rectangle with corner radii", vec![
				len("width", 2.0, "From left to right").min(0.0),
				len("height", 1.0, "From bottom to top").min(0.0),
				len("radius", 0.0, "Radius of the corners").min(0.0),
				p("corners", r3d_core::glam::Vec4::ONE.into(), "Share of the radius each corner gets: top left, top right, bottom right, bottom left"),
				p("smooth", 0.0.into(), "Corners flow into the sides").range(0.0, 1.0),
				anchor(),
			]),
			Make::Path(rectangle),
		),
		(d("ellipse", "Ellipse", "Circle or ellipse", vec![len("width", 1.0, "From left to right").min(0.0), len("height", 1.0, "From bottom to top").min(0.0), anchor()]), Make::Path(oval)),
		(d("arc", "Arc", "Part of a circle as a line", vec![len("radius", 0.5, "From the middle to the outside").min(0.0), ang("start", FRAC_PI_2, "Where it starts, 0 = right"), ang("sweep", -PI, "How far it goes, positive = counter-clockwise")]), Make::Path(arc_shape)),
		(
			d("pie", "Pie", "Slice of a disc or a ring", vec![
				len("radius", 0.5, "From the middle to the outside").min(0.0),
				p("inner", 0.0.into(), "Inner radius, as a share").range(0.0, 1.0),
				ang("start", FRAC_PI_2, "Where it starts, 0 = right"),
				ang("sweep", -FRAC_PI_2, "How far it goes, positive = counter-clockwise"),
				corner(),
			]),
			Make::Path(pie),
		),
		(d("ring", "Ring", "Disc with a hole", vec![len("radius", 0.5, "From the middle to the outside").min(0.0), p("inner", 0.6.into(), "Inner radius, as a share").range(0.0, 1.0)]), Make::Path(ring)),
		(d("polygon", "Polygon", "Regular polygon, one corner up", vec![p("sides", 6.into(), "Number of sides").range(3.0, 1000.0), len("radius", 0.5, "From the middle to the outside").min(0.0), corner()]), Make::Path(polygon)),
		(
			d("star", "Star", "Star, one tip up", vec![
				p("points", 5.into(), "Tips").range(2.0, 1000.0),
				len("radius", 0.5, "From the middle to the outside").min(0.0),
				p("inner", 0.45.into(), "Radius of the inner corners, as a share").range(0.0, 1.0),
				len("corner", 0.0, "Rounds the tips").min(0.0),
				len("inner_corner", 0.0, "Rounds the inner corners").min(0.0),
			]),
			Make::Path(star),
		),
		(d("line", "Line", "Straight line", vec![len("from", 0.0, "Where it starts"), len("to", 0.0, "Where it ends")]), Make::Path(line)),
		(
			d("arrow", "Arrow", "Line with heads, straight or bowed", vec![
				PropDef::new("from", Vec2::new(-1.0, 0.0)).unit("length").desc("Where it starts"),
				PropDef::new("to", Vec2::new(1.0, 0.0)).unit("length").desc("Where it points"),
				p("bend", 0.0.into(), "How far it bows out, as a share of its length").range(-2.0, 2.0),
				PropDef::choice("head", HEADS).desc("Form at the end"),
				PropDef::choice("tail", &["none", "triangle", "open", "barbed", "circle", "ring", "square", "diamond", "bar"]).desc("Form at the start"),
				p("head_size", 5.0.into(), "Size of the heads, in line widths").min(0.0),
			]),
			Make::Pieces(arrow),
		),
		(
			d("polyline", "Polyline", "Line through points", vec![p("points", pts(&[(-1.0, 0.0), (0.0, 0.5), (1.0, 0.0)]), "[[x, y], ...]"), p("closed", false.into(), "Join the last point to the first"), p("smooth", false.into(), "Curve through the points"), corner()]),
			Make::Path(polyline),
		),
		(d("bracket", "Bracket", "Bracket that opens to the right", vec![PropDef::choice("form", &["curly", "square", "round", "angle"]).desc("Kind of bracket"), len("width", 0.25, "From left to right"), len("height", 1.0, "From bottom to top")]), Make::Path(bracket)),
		(
			d("wave", "Wave", "Wavy line", vec![PropDef::choice("form", &["sine", "triangle", "square", "saw"]).desc("Kind of wave"), len("length", 3.0, "From end to end").min(0.0), len("amplitude", 0.2, "Height of the waves above the middle"), len("wavelength", 0.5, "From one crest to the next").min(1e-4), ang("phase", 0.0, "Moves the wave along")]),
			Make::Path(wave),
		),
		(
			d("grid", "Grid", "Grid of lines", vec![len("width", 4.0, "From left to right").min(0.0), len("height", 3.0, "From bottom to top").min(0.0), p("columns", 8.into(), "Cells from left to right").range(1.0, 2000.0), p("rows", 6.into(), "Cells from bottom to top").range(1.0, 2000.0), p("border", true.into(), "Outer lines"), anchor()]),
			Make::Path(grid),
		),
		(
			d("bubble", "Speech Bubble", "Rounded box with a tail", vec![
				len("width", 2.0, "From left to right").min(0.0),
				len("height", 1.0, "From bottom to top").min(0.0),
				len("radius", 0.2, "Radius of the corners").min(0.0),
				PropDef::new("tip", Vec2::new(-0.6, -0.9)).unit("length").desc("End of the tail"),
				len("tail_width", 0.3, "Width of the tail at the box").min(0.0),
				anchor(),
			]),
			Make::Path(bubble),
		),
		(d("cross", "Cross", "Plus sign; turn it for an x", vec![len("radius", 0.5, "From the middle to the outside").min(0.0), p("thickness", 0.3.into(), "Width of the arms, as a share").range(0.0, 1.0), corner()]), Make::Path(cross)),
		(d("heart", "Heart", "Heart", vec![len("size", 1.0, "Width and height").min(0.0)]), Make::Path(heart)),
		(d("check", "Check Mark", "Tick as a line", vec![len("size", 1.0, "Width and height").min(0.0)]), Make::Path(check)),
		(d("spiral", "Spiral", "Spiral line", vec![p("turns", 3.0.into(), "Negative = clockwise").range(-200.0, 200.0), len("inner", 0.0, "Radius where it starts"), len("radius", 0.5, "Radius where it ends")]), Make::Path(spiral)),
		(
			d("gear", "Gear", "Cog wheel", vec![
				p("teeth", 10.into(), "Number of teeth").range(3.0, 500.0),
				len("radius", 0.5, "From the middle to the outside").min(0.0),
				p("depth", 0.22.into(), "Height of the teeth, as a share").range(0.0, 0.9),
				p("tooth", 0.6.into(), "Width of the teeth, as a share of their distance").range(0.05, 0.95),
				p("hole", 0.4.into(), "Radius of the hole, as a share").range(0.0, 0.95),
				corner(),
			]),
			Make::Path(gear),
		),
		(text::def(), Make::Pieces(text::expand)),
	];
	// a line has two ends, not two numbers
	let l = v.iter_mut().find(|x| x.0.id == "line").unwrap();
	l.0.props[0].default = Vec3::new(-1.0, 0.0, 0.0).into();
	l.0.props[1].default = Vec3::new(1.0, 0.0, 0.0).into();
	v.extend(callout::table());
	v
}

#[cfg(test)]
mod tests {
	use super::*;
	fn make(kind: &str, set: &[(&str, Value)]) -> Stroke {
		let mut p = def(kind).unwrap().defaults();
		p.extend(set.iter().map(|(k, v)| (k.to_string(), v.clone())));
		bake(&Stroke { kind: kind.into(), params: p, ..Default::default() })
	}
	fn area(s: &Stroke) -> f32 {
		geo::lines(s, 1e-4).iter().map(|l| geo::area(&l.p.iter().map(|p| p.truncate()).collect::<Vec<_>>())).sum()
	}
	#[test]
	fn areas_are_those_of_the_formulas() {
		let near = |a: f32, b: f32| assert!((a - b).abs() < 2e-3 * b.abs().max(1.0), "{a} {b}");
		near(area(&make("rectangle", &[])), 2.0);
		near(area(&make("rectangle", &[("radius", 0.25.into())])), 2.0 - (4.0 - PI) * 0.0625);
		near(area(&make("ellipse", &[("width", 2.0.into())])), PI * 0.5);
		near(area(&make("ring", &[])), PI * 0.25 * (1.0 - 0.36));
		near(area(&make("pie", &[])), PI / 16.0);
		near(area(&make("pie", &[("sweep", (PI as f64).into()), ("inner", 0.5.into())])), PI * 0.125 * 0.75);
		near(area(&make("polygon", &[("sides", 4.into())])), 0.5);
		near(area(&make("star", &[("points", 6.into())])), 6.0 * 0.5 * 0.225 * (PI / 6.0).sin());
		near(area(&make("cross", &[])), 4.0 * 0.5 * 0.3 - 0.09);
		assert!(area(&make("heart", &[])) > 0.4 && area(&make("gear", &[])) > 0.3);
		near(area(&make("bubble", &[("radius", 0.0.into())])), 2.0 + 0.3 * 0.4 * 0.5);
	}
	#[test]
	fn every_shape_makes_finite_points() {
		for d in definitions() {
			let s = make(&d.id, &[]);
			if d.category == "shape" {
				assert!(!s.points.is_empty(), "{} has no points", d.id);
			}
			assert!(s.points.iter().all(|p| p.is_finite()) && s.handles.iter().flatten().all(|v| v.is_finite()), "{}", d.id);
		}
	}
	#[test]
	fn bowed_arrows_reach_their_ends() {
		for b in [0.0, 0.2, -0.7, 1.0] {
			let p = bowed(Vec2::new(1.0, 1.0), Vec2::new(4.0, -2.0), b);
			assert!(p.knots[0].p.distance(Vec3::new(1.0, 1.0, 0.0)) < 1e-4 && p.knots.last().unwrap().p.distance(Vec3::new(4.0, -2.0, 0.0)) < 1e-4);
			let f = p.flat(1e-4);
			let far = f.knots.iter().map(|k| (k.p.truncate() - Vec2::new(1.0, 1.0)).perp_dot(Vec2::new(1.0, -1.0).normalize()).abs()).fold(0.0, f32::max);
			assert!((far - b.abs() * 18f32.sqrt()).abs() < 0.01, "{b} {far}");
		}
		let s = Stroke { kind: "arrow".into(), width: 0.05, trim_end: 0.5, ..Default::default() };
		let doc = Document::new();
		let (d, l) = (Drawing::default(), DrawingLayer::default());
		let v = expand(&Ctx::new(&doc, &d, 0.0), &l, &s, 0);
		assert_eq!(v.len(), 2);
		// the head stands at the middle, where the line has got to
		assert!(v[1].m.w_axis.truncate().length() < 1e-4);
	}
}
