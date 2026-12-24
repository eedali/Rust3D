//! Effects on a painted layer: blur, glow, shadow, outline, distortion, colour. Lengths are in units of the drawing.
use super::blend::{blend, over};
use super::ink::{Tone, linear, map3, srgb};
use super::list::{Pix, Rect};
use r3d_core::defs::{self, Def, DefKind, PropDef};
use r3d_core::glam::{Mat2, Vec2, Vec3, Vec4, Vec4Swizzles};
use r3d_core::{BlendMode, Modifier, Value};
use rayon::prelude::*;
use std::f64::consts::{PI, TAU};
use std::sync::Arc;

/// How the drawing lies on the screen.
#[derive(Clone, Copy, Debug)]
pub struct Place {
	/// pixels per unit
	pub scale: f32,
	/// origin of the layer in pixels
	pub origin: Vec2,
	/// directions of the drawing's axes on the screen, unit length
	pub axes: Mat2,
	pub encoded: bool,
	/// no effect reaches farther, in pixels
	pub limit: f32,
	/// what lies outside is dropped between effects
	pub keep: Rect,
}
impl Default for Place {
	fn default() -> Self {
		Place { scale: 1.0, origin: Vec2::ZERO, axes: Mat2::from_cols(Vec2::X, Vec2::NEG_Y), encoded: false, limit: 8192.0, keep: Rect::new(-8192, -8192, 16384, 16384) }
	}
}
struct P<'a> {
	m: &'a Modifier,
	d: Arc<Def>,
	k: &'a Place,
}
impl P<'_> {
	fn v(&self, n: &str) -> Value {
		self.d.get(&self.m.params, n)
	}
	fn f(&self, n: &str) -> f32 {
		self.v(n).f32()
	}
	/// a length in pixels
	fn px(&self, n: &str) -> f32 {
		let v = self.f(n) * self.k.scale;
		if v.is_nan() { 0.0 } else { v.clamp(-2.0 * self.k.limit, 2.0 * self.k.limit) }
	}
	/// width of a blur in pixels
	fn soft(&self, n: &str) -> f32 {
		self.px(n).clamp(0.0, self.k.limit)
	}
	fn b(&self, n: &str) -> bool {
		self.v(n).as_bool().unwrap_or(false)
	}
	fn s(&self, n: &str) -> String {
		self.v(n).as_str().unwrap_or_default().to_string()
	}
	/// a vector in the drawing plane, in pixels on the screen
	fn way(&self, x: &str, y: &str) -> Vec2 {
		self.k.axes * Vec2::new(self.px(x), self.px(y))
	}
	fn at(&self, x: &str, y: &str) -> Vec2 {
		self.k.origin + self.way(x, y)
	}
	/// a colour as it is mixed in the picture, premultiplied
	fn ink(&self, n: &str) -> Vec4 {
		Tone { encoded: self.k.encoded, ..Default::default() }.apply(self.v(n).vec4())
	}
	fn mode(&self, n: &str) -> BlendMode {
		BlendMode::from_name(&self.s(n)).unwrap_or_default()
	}
}
const MODES: &[&str] = &["normal", "multiply", "screen", "overlay", "add", "subtract", "darken", "lighten", "color_dodge", "color_burn", "hard_light", "soft_light", "difference", "exclusion", "hue", "saturation", "color", "luminosity"];
fn modes(first: &str) -> PropDef {
	let mut l = vec![first];
	l.extend(MODES.iter().filter(|m| **m != first));
	PropDef::choice("blend", &l)
}

pub(crate) fn register() {
	let len = |n: &str, v: f64| PropDef::new(n, v).unit("length");
	let add = |d: Def| defs::register(DefKind::Effect, d);
	add(Def::new("blur", "Blur", "blur").desc("Gaussian blur").props([len("size", 0.05).min(0.0).desc("Standard deviation"), len("size_y", -1.0).desc("Height of the blur; negative = the same as the width")]));
	add(Def::new("motion_blur", "Directional Blur", "blur").desc("Smears along a direction").props([len("length", 0.2).min(0.0), PropDef::new("angle", 0.0).unit("angle")]));
	add(Def::new("glow", "Glow", "light").desc("Light round bright parts").props([
		len("size", 0.1).min(0.0),
		PropDef::new("intensity", 1.0).min(0.0),
		PropDef::new("threshold", 0.0).min(0.0).desc("Only parts brighter than this glow"),
		PropDef::new("use_color", false).desc("Glow in one colour instead of that of the picture"),
		PropDef::color("color", [1.0, 0.8, 0.4, 1.0]).show_if("use_color=true"),
		PropDef::new("under", false).desc("Put the glow behind the picture"),
		modes("add"),
	]));
	add(Def::new("shadow", "Shadow", "light").desc("Drop shadow, or an inner one").props([
		len("x", 0.05),
		len("y", -0.05),
		len("size", 0.04).min(0.0).desc("Softness"),
		len("spread", 0.0).desc("Makes the shadow fatter"),
		PropDef::color("color", [0.0, 0.0, 0.0, 0.5]),
		PropDef::new("inner", false),
		PropDef::new("only", false).desc("Show the shadow without the picture"),
	]));
	add(Def::new("rim", "Rim Light", "light").desc("Bright edge on the side of a light").props([len("x", 0.03), len("y", 0.03), len("size", 0.02).min(0.0), PropDef::color("color", [1.0, 1.0, 1.0, 1.0]), modes("normal")]));
	add(Def::new("outline", "Outline", "light").desc("Line round everything in the layer").props([len("width", 0.03).min(0.0), len("gap", 0.0).min(0.0), PropDef::color("color", [1.0, 1.0, 1.0, 1.0]), len("size", 0.0).min(0.0).desc("Softness")]));
	add(Def::new("pixelate", "Pixelate", "distort").desc("Coarse squares").props([len("size", 0.05).min(0.0001)]));
	add(Def::new("wave", "Wave", "distort").desc("Sine distortion").props([
		len("amplitude", 0.05),
		len("period", 0.5).min(0.0001),
		PropDef::new("phase", 0.0).unit("angle"),
		PropDef::new("angle", 0.0).unit("angle").desc("Direction the wave runs in; it swings across"),
	]));
	add(Def::new("swirl", "Swirl", "distort").desc("Twists the picture round a point").props([len("x", 0.0), len("y", 0.0), len("radius", 1.0).min(0.0001), PropDef::new("angle", PI / 2.0).unit("angle")]));
	add(Def::new("ripple", "Ripple", "distort").desc("Rings that run out from a point").props([len("x", 0.0), len("y", 0.0), len("amplitude", 0.03), len("period", 0.3).min(0.0001), PropDef::new("phase", 0.0).unit("angle"), len("radius", 0.0).desc("Fades out at this distance; 0 = never")]));
	add(Def::new("turbulence", "Rough Edges", "distort").desc("Random displacement: rough print, heat, water").props([len("amplitude", 0.02), len("size", 0.1).min(0.0001), PropDef::new("seed", 0i64), PropDef::new("evolution", 0.0)]));
	add(Def::new("flip", "Flip", "distort").desc("Mirror about the origin of the layer").props([PropDef::new("horizontal", true), PropDef::new("vertical", false)]));
	add(Def::new("colorize", "Colorize", "color").desc("Grey, sepia, two colours or one").props([
		PropDef::choice("mode", &["gray", "sepia", "duotone", "tint"]),
		PropDef::new("factor", 1.0).range(0.0, 1.0),
		PropDef::color("low", [0.0, 0.0, 0.1, 1.0]).show_if("mode=duotone"),
		PropDef::color("high", [1.0, 0.9, 0.7, 1.0]).show_if("mode=duotone|tint"),
	]));
	add(Def::new("adjust", "Adjust Color", "color").desc("Brightness, contrast, hue and saturation").props([
		PropDef::new("brightness", 0.0).range(-1.0, 1.0),
		PropDef::new("contrast", 0.0).range(-1.0, 1.0),
		PropDef::new("hue", 0.0).unit("angle"),
		PropDef::new("saturation", 1.0).min(0.0),
		PropDef::new("opacity", 1.0).range(0.0, 1.0),
	]));
	add(Def::new("wipe", "Wipe", "transition").desc("Uncovers the layer: linear, circular or like a clock hand").props([
		PropDef::choice("kind", &["linear", "iris", "clock"]),
		PropDef::new("progress", 1.0).range(0.0, 1.0).desc("0 = hidden, 1 = shown"),
		PropDef::new("angle", 0.0).unit("angle"),
		PropDef::new("softness", 0.02).range(0.0, 1.0),
		PropDef::new("invert", false),
	]));
}

/// Pixels beyond the picture's border that can come into view.
pub fn reach(list: &[Modifier], k: &Place) -> f32 {
	let k = &Place { limit: 1e9, ..*k };
	let mut r = 0.0f32;
	for m in list {
		let Some(d) = defs::def(DefKind::Effect, &m.kind) else { continue };
		let p = P { m, d, k };
		r += match m.kind.as_str() {
			"blur" => 3.0 * p.soft("size").max(p.soft("size_y")),
			"glow" => 3.0 * p.soft("size"),
			"motion_blur" => p.px("length") * 0.5,
			"shadow" => 3.0 * p.soft("size") + p.way("x", "y").length() + p.px("spread").abs(),
			"rim" => 3.0 * p.soft("size") + p.way("x", "y").length(),
			"outline" => p.px("width") + p.px("gap") + 3.0 * p.soft("size"),
			"wave" | "ripple" | "turbulence" => p.px("amplitude").abs(),
			"pixelate" => p.px("size"),
			"swirl" => 2.0 * p.px("radius"),
			_ => 0.0,
		};
	}
	r
}
/// Do some of them bring in things from anywhere?
pub fn jumps(list: &[Modifier]) -> bool {
	list.iter().any(|m| m.kind == "flip")
}

/// The same picture with an empty border.
fn grow(p: Pix, d: i32) -> Pix {
	if p.at.empty() || d <= 0 {
		return p;
	}
	let mut o = Pix::new(p.at.grow(d));
	let (w, ow) = (p.at.w(), o.at.w());
	let d = d as usize;
	o.px.par_chunks_mut(ow).skip(d).zip(p.px.par_chunks(w)).for_each(|(o, r)| o[d..d + w].copy_from_slice(r));
	o
}
/// Every pixel from the place `f` gives.
fn warp(p: &Pix, at: Rect, f: impl Fn(Vec2) -> Vec2 + Sync) -> Pix {
	let mut o = Pix::new(at);
	let w = at.w();
	if w > 0 {
		o.px.par_chunks_mut(w).enumerate().for_each(|(y, r)| {
			for (x, c) in r.iter_mut().enumerate() {
				*c = p.sample(f(Vec2::new(at.x0 as f32 + x as f32 + 0.5, at.y0 as f32 + y as f32 + 0.5)));
			}
		});
	}
	o
}
fn each(p: &mut Pix, f: impl Fn(Vec4) -> Vec4 + Sync) {
	p.px.par_iter_mut().for_each(|c| *c = f(*c));
}

/// Gaussian blur: directly for small ones, by four extended box filters (P. Gwosdek et al., 2011) for the others, whose
/// time does not depend on the size.
pub fn gauss(p: Pix, sx: f32, sy: f32) -> Pix {
	let border = (3.0 * sx.max(sy)).ceil() as i32;
	// a wide blur has no fine detail: make it from fewer pixels
	let f = |s: f32| ((s / 3.0) as i32).max(1);
	let (kx, ky) = (f(sx), f(sy));
	if kx * ky > 1 && !p.at.empty() {
		let at = p.at.grow(border);
		// averaging and interpolating blur a little themselves
		let left = |s: f32, k: i32| ((s * s - (k * k - 1) as f32 * 0.25) / (k * k) as f32).max(0.0).sqrt();
		return magnify(&soften(reduce(&p, at, kx, ky), left(sx, kx), left(sy, ky)), at, kx, ky);
	}
	soften(grow(p, border), sx, sy)
}
/// Averages of `kx` by `ky` pixels. The grid stays in place when the picture moves, so that nothing flickers.
fn reduce(p: &Pix, at: Rect, kx: i32, ky: i32) -> Pix {
	let up = |v: i32, k: i32| (v + k - 1).div_euclid(k);
	let mut o = Pix::new(Rect::new(at.x0.div_euclid(kx), at.y0.div_euclid(ky), up(at.x1, kx) + 1, up(at.y1, ky) + 1));
	let (c, n) = (o.at, 1.0 / (kx * ky) as f32);
	o.px.par_chunks_mut(c.w()).enumerate().for_each(|(i, r)| {
		let y = (c.y0 + i as i32) * ky;
		for y in y.max(p.at.y0)..(y + ky).min(p.at.y1) {
			for (x, v) in (p.at.x0..).zip(p.row(y)) {
				r[(x.div_euclid(kx) - c.x0) as usize] += *v;
			}
		}
		r.iter_mut().for_each(|c| *c *= n);
	});
	o
}
fn magnify(p: &Pix, at: Rect, kx: i32, ky: i32) -> Pix {
	let mut o = Pix::new(at);
	let place = |v: i32, k: i32, from: i32, n: usize| {
		let q = (v as f32 + 0.5) / k as f32 - 0.5 - from as f32;
		let i = (q.floor().max(0.0) as usize).min(n.saturating_sub(2));
		(i, (q - i as f32).clamp(0.0, 1.0))
	};
	let w = p.at.w();
	let across: Vec<(usize, f32)> = (at.x0..at.x1).map(|x| place(x, kx, p.at.x0, w)).collect();
	o.px.par_chunks_mut(at.w()).enumerate().for_each_init(Vec::new, |t: &mut Vec<Vec4>, (y, r)| {
		let (i, f) = place(at.y0 + y as i32, ky, p.at.y0, p.at.h());
		t.clear();
		t.extend(p.px[i * w..(i + 1) * w].iter().zip(&p.px[(i + 1) * w..(i + 2) * w]).map(|(a, b)| *a + (*b - *a) * f));
		for (c, (i, f)) in r.iter_mut().zip(&across) {
			*c = t[*i] + (t[i + 1] - t[*i]) * *f;
		}
	});
	o
}
fn soften(mut p: Pix, sx: f32, sy: f32) -> Pix {
	let (w, h) = (p.at.w(), p.at.h());
	if w == 0 || h == 0 {
		return p;
	}
	if sx > 0.05 {
		p.px.par_chunks_mut(w).for_each_init(Vec::new, |t, r| boxes(r, sx, t));
	}
	if sy > 0.05 {
		let mut t = turned(&p.px, w, h);
		t.par_chunks_mut(h).for_each_init(Vec::new, |t, r| boxes(r, sy, t));
		p.px = turned(&t, h, w);
	}
	p
}
fn turned(p: &[Vec4], w: usize, h: usize) -> Vec<Vec4> {
	const B: usize = 16;
	let mut o = vec![Vec4::ZERO; w * h];
	o.par_chunks_mut(h * B).enumerate().for_each(|(b, o)| {
		let x0 = b * B;
		for y0 in (0..h).step_by(B) {
			for (i, r) in o.chunks_mut(h).enumerate() {
				for y in y0..(y0 + B).min(h) {
					r[y] = p[y * w + x0 + i];
				}
			}
		}
	});
	o
}
fn boxes(r: &mut [Vec4], sigma: f32, t: &mut Vec<Vec4>) {
	if sigma < 4.0 {
		let m = (sigma * 3.2).ceil() as usize;
		let mut k: Vec<f32> = (0..=m).map(|i| (-0.5 * (i as f32 / sigma).powi(2)).exp()).collect();
		let sum = k[0] + 2.0 * k[1..].iter().sum::<f32>();
		k.iter_mut().for_each(|k| *k /= sum);
		let n = r.len();
		// a clear margin on both sides saves asking for the ends
		t.clear();
		t.resize(m, Vec4::ZERO);
		t.extend_from_slice(r);
		t.resize(n + 2 * m, Vec4::ZERO);
		for (i, o) in r.iter_mut().enumerate() {
			let c = i + m;
			*o = (1..=m).fold(t[c] * k[0], |s, j| s + (t[c - j] + t[c + j]) * k[j]);
		}
		return;
	}
	let v = sigma * sigma / 4.0;
	let k = (0.5 * (12.0 * v + 1.0).sqrt() - 0.5).floor();
	let a = (2.0 * k + 1.0) * (k * (k + 1.0) - 3.0 * v) / (6.0 * (v - (k + 1.0) * (k + 1.0)));
	let w = 1.0 / (2.0 * (a + k) + 1.0);
	let (k, n) = (k as usize, r.len());
	for _ in 0..4 {
		t.clear();
		t.extend_from_slice(r);
		let g = |i: isize| if i >= 0 && (i as usize) < n { t[i as usize] } else { Vec4::ZERO };
		let mut sum = (0..=k.min(n - 1)).fold(Vec4::ZERO, |s, i| s + t[i]);
		for (i, o) in r.iter_mut().enumerate() {
			let i = i as isize;
			let k = k as isize;
			let (l, h) = (g(i - k - 1), g(i + k + 1));
			*o = ((sum + (l + h) * a) * w).max(Vec4::ZERO);
			sum += h - g(i - k);
		}
	}
}
/// Distance of every pixel to the picture, in pixels, exact for its solid parts (Felzenszwalb and Huttenlocher, 2012);
/// the coverage of the nearest border pixel gives the fraction.
fn distance(p: &Pix) -> Vec<f32> {
	let (w, h) = (p.at.w(), p.at.h());
	const FAR: f32 = 1e12;
	let line = |f: &[(f32, f32)]| -> Vec<(f32, f32)> {
		let n = f.len();
		let mut v = vec![0usize; n];
		let mut z = vec![0f32; n + 1];
		let mut k = 0;
		(z[0], z[1]) = (-FAR, FAR);
		for q in 1..n {
			loop {
				let i = v[k];
				let s = ((f[q].0 + (q * q) as f32) - (f[i].0 + (i * i) as f32)) / (2 * q - 2 * i) as f32;
				if s <= z[k] && k > 0 {
					k -= 1;
				} else {
					if s > z[k] {
						k += 1;
					}
					v[k] = q;
					z[k] = s;
					z[k + 1] = FAR;
					break;
				}
			}
		}
		k = 0;
		(0..n)
			.map(|q| {
				while z[k + 1] < q as f32 {
					k += 1;
				}
				let d = q as f32 - v[k] as f32;
				(d * d + f[v[k]].0, f[v[k]].1)
			})
			.collect()
	};
	let mut cols: Vec<Vec<(f32, f32)>> = (0..w).into_par_iter().map(|x| line(&(0..h).map(|y| { let a = p.px[y * w + x].w; if a >= 0.5 { (0.0, a) } else { (FAR, 0.0) } }).collect::<Vec<_>>())).collect();
	let out: Vec<Vec<f32>> = (0..h)
		.into_par_iter()
		.map(|y| line(&(0..w).map(|x| cols[x][y]).collect::<Vec<_>>()).into_iter().map(|(d, a)| if d > 0.0 { d.sqrt() + 0.5 - a } else { 0.5 - a }).collect())
		.collect();
	cols.clear();
	out.concat()
}

/// Run the effects of a layer from top to bottom.
pub fn run(list: &[Modifier], k: &Place, mut p: Pix, render: bool) -> Pix {
	for m in list.iter().filter(|m| if render { m.show_render } else { m.show_viewport }) {
		if p.at.empty() {
			return p;
		}
		if let Some(d) = defs::def(DefKind::Effect, &m.kind) {
			p = apply(&P { m, d, k }, p).crop(&k.keep);
		}
	}
	p
}
fn lum(c: Vec4) -> f32 {
	c.xyz().dot(Vec3::new(0.2126, 0.7152, 0.0722))
}
fn apply(q: &P, p: Pix) -> Pix {
	match q.m.kind.as_str() {
		"blur" => {
			let x = q.soft("size");
			gauss(p, x, if q.f("size_y") < 0.0 { x } else { q.soft("size_y") })
		}
		"motion_blur" => {
			let (l, a) = (q.px("length"), q.f("angle"));
			let d = q.k.axes * Vec2::from_angle(a) * l;
			let n = (l.ceil() as usize).clamp(1, 128);
			let at = p.at.grow((l * 0.5).ceil() as i32);
			let mut o = Pix::new(at);
			let w = at.w();
			o.px.par_chunks_mut(w).enumerate().for_each(|(y, r)| {
				for (x, c) in r.iter_mut().enumerate() {
					let v = Vec2::new(at.x0 as f32 + x as f32 + 0.5, at.y0 as f32 + y as f32 + 0.5);
					*c = (0..n).fold(Vec4::ZERO, |s, i| s + p.sample(v + d * ((i as f32 + 0.5) / n as f32 - 0.5))) / n as f32;
				}
			});
			o
		}
		"glow" => {
			let (t, s, own) = (q.f("threshold"), q.soft("size"), q.b("use_color"));
			let col = q.ink("color");
			let bright = |c: Vec4| {
				let k = if t > 0.0 { let l = lum(c); ((l - t) / l.max(1e-6)).clamp(0.0, 1.0) } else { 1.0 };
				if own { col * c.w * k } else { c * k }
			};
			let mut g = gauss(p.map(bright), s, s);
			let k = q.f("intensity");
			let mode = q.mode("blend");
			let under = q.b("under");
			g.px.par_chunks_mut(g.at.w().max(1)).enumerate().for_each(|(y, r)| {
				let y = g.at.y0 + y as i32;
				for (x, c) in r.iter_mut().enumerate() {
					let s = p.get(g.at.x0 + x as i32, y);
					let l = *c * k;
					let l = l.xyz().extend(l.w.min(1.0));
					*c = if under {
						over(l, s)
					} else if mode == BlendMode::Add {
						// light added to an empty background has to keep its strength
						(s.xyz() + l.xyz()).extend(s.w + l.w * (1.0 - s.w))
					} else {
						blend(mode, s, l)
					};
				}
			});
			g
		}
		"shadow" => {
			let (d, s, fat, col) = (q.way("x", "y"), q.soft("size"), q.px("spread"), q.ink("color"));
			let inner = q.b("inner");
			let pad = (3.0 * s + fat.abs() + 1.0).ceil() as i32;
			let mut g = grow(p.clone(), if inner { 1 } else { pad });
			if fat != 0.0 {
				let dist = distance(&g);
				g.px.par_iter_mut().zip(dist).for_each(|(c, d)| *c = Vec4::splat((fat - d + 0.5).clamp(0.0, 1.0)));
			}
			let g = gauss(g, s, s);
			let at = if inner { p.at } else { p.at.or(&Rect::of(Vec2::new(g.at.x0 as f32, g.at.y0 as f32) + d, Vec2::new(g.at.x1 as f32, g.at.y1 as f32) + d)) };
			let mut o = Pix::new(at);
			let only = q.b("only");
			o.px.par_chunks_mut(at.w().max(1)).enumerate().for_each(|(y, r)| {
				let y = at.y0 + y as i32;
				for (x, c) in r.iter_mut().enumerate() {
					let x = at.x0 + x as i32;
					let a = g.sample(Vec2::new(x as f32 + 0.5, y as f32 + 0.5) - d).w.min(1.0);
					let me = p.get(x, y);
					*c = if inner {
						let k = col * ((1.0 - a) * me.w);
						if only { k } else { over(me, k) }
					} else if only {
						col * a
					} else {
						over(col * a, me)
					};
				}
			});
			o
		}
		"rim" => {
			let (d, s, col, mode) = (q.way("x", "y"), q.soft("size"), q.ink("color"), q.mode("blend"));
			let g = gauss(p.clone(), s, s);
			let mut o = p;
			let at = o.at;
			o.px.par_chunks_mut(at.w().max(1)).enumerate().for_each(|(y, r)| {
				for (x, c) in r.iter_mut().enumerate() {
					if c.w > 0.0 {
						let a = g.sample(Vec2::new(at.x0 as f32 + x as f32 + 0.5, at.y0 as f32 + y as f32 + 0.5) + d).w.min(1.0);
						*c = blend(mode, *c, col * ((1.0 - a) * c.w));
					}
				}
			});
			o
		}
		"outline" => {
			let (w, gap, s, col) = (q.px("width"), q.px("gap"), q.soft("size"), q.ink("color"));
			let p = grow(p, (w + gap + 2.0).ceil() as i32);
			let dist = distance(&p);
			let mut o = Pix { at: p.at, px: dist.par_iter().map(|d| col * ((w + gap - d + 0.5).clamp(0.0, 1.0) * if gap > 0.0 { (d - gap + 0.5).clamp(0.0, 1.0) } else { 1.0 })).collect() };
			if s > 0.0 {
				o = gauss(o, s, s);
			}
			let r = o.at;
			o.px.par_chunks_mut(r.w().max(1)).enumerate().for_each(|(y, l)| l.iter_mut().enumerate().for_each(|(x, c)| *c = over(*c, p.get(r.x0 + x as i32, r.y0 + y as i32))));
			o
		}
		"pixelate" => {
			let s = q.px("size").max(1.0);
			let o = q.k.origin;
			let cell = |v: Vec2| ((v - o) / s).floor();
			let (a, b) = (cell(Vec2::new(p.at.x0 as f32, p.at.y0 as f32)), cell(Vec2::new(p.at.x1 as f32, p.at.y1 as f32)));
			let (nx, ny) = ((b.x - a.x) as usize + 1, (b.y - a.y) as usize + 1);
			let mean: Vec<Vec4> = (0..nx * ny)
				.into_par_iter()
				.map(|i| {
					let c = o + (a + Vec2::new((i % nx) as f32, (i / nx) as f32)) * s;
					let r = Rect::new(c.x.round() as i32, c.y.round() as i32, (c.x + s).round() as i32, (c.y + s).round() as i32);
					let mut m = Vec4::ZERO;
					for y in r.y0..r.y1 {
						for x in r.x0..r.x1 {
							m += p.get(x, y);
						}
					}
					m / (r.w() * r.h()).max(1) as f32
				})
				.collect();
			let at = Rect::of(o + a * s, o + (b + 1.0) * s);
			let mut out = Pix::new(at);
			out.px.par_chunks_mut(at.w().max(1)).enumerate().for_each(|(y, r)| {
				for (x, c) in r.iter_mut().enumerate() {
					let k = cell(Vec2::new(at.x0 as f32 + x as f32 + 0.5, at.y0 as f32 + y as f32 + 0.5)) - a;
					if k.x >= 0.0 && k.y >= 0.0 && (k.x as usize) < nx && (k.y as usize) < ny {
						*c = mean[k.y as usize * nx + k.x as usize];
					}
				}
			});
			out
		}
		"wave" => {
			let (a, l, f, w) = (q.px("amplitude"), q.px("period").max(0.01), q.f("phase"), q.f("angle"));
			let d = q.k.axes * Vec2::from_angle(w);
			let n = q.k.axes * Vec2::from_angle(w + PI as f32 * 0.5);
			let o = q.k.origin;
			warp(&p, p.at.grow(a.abs().ceil() as i32 + 1), |v| v - n * a * ((v - o).dot(d) / l * TAU as f32 + f).sin())
		}
		"swirl" => {
			let (c, r, a) = (q.at("x", "y"), q.px("radius"), q.f("angle"));
			let at = p.at.or(&p.at.and(&Rect::of(c - r, c + r)).or(&Rect::of(c - r, c + r)));
			// turning on the screen runs the other way when Y points up in the drawing
			let sign = q.k.axes.determinant().signum();
			warp(&p, at, |v| {
				let d = v - c;
				let t = 1.0 - (d.length() / r).min(1.0);
				c + Vec2::from_angle(-a * sign * t * t).rotate(d)
			})
		}
		"ripple" => {
			let (c, a, l, f, r) = (q.at("x", "y"), q.px("amplitude"), q.px("period").max(0.01), q.f("phase"), q.px("radius"));
			warp(&p, p.at.grow(a.abs().ceil() as i32 + 1), |v| {
				let d = v - c;
				let n = d.length();
				let fade = if r > 0.0 { (1.0 - n / r).max(0.0) } else { 1.0 };
				v - d.normalize_or_zero() * a * fade * (n / l * TAU as f32 - f).sin()
			})
		}
		"turbulence" => {
			let (a, s, seed, e) = (q.px("amplitude"), q.px("size").max(0.01), q.v("seed").as_i64().unwrap_or(0) as u32, q.f("evolution"));
			let o = q.k.origin;
			warp(&p, p.at.grow(a.abs().ceil() as i32 + 1), |v| {
				let u = (v - o) / s;
				v + Vec2::new(field(u, e, seed), field(u, e, seed ^ 0x51ed_270b)) * a
			})
		}
		"flip" => {
			let (h, v, o, ax) = (q.b("horizontal"), q.b("vertical"), q.k.origin, q.k.axes);
			let flip = Mat2::from_diagonal(Vec2::new(if h { -1.0 } else { 1.0 }, if v { -1.0 } else { 1.0 }));
			let m = ax * flip * ax.inverse();
			let c = [(p.at.x0, p.at.y0), (p.at.x1, p.at.y0), (p.at.x0, p.at.y1), (p.at.x1, p.at.y1)].map(|c| o + m * (Vec2::new(c.0 as f32, c.1 as f32) - o));
			let at = Rect::of(c.iter().fold(Vec2::MAX, |a, b| a.min(*b)), c.iter().fold(Vec2::MIN, |a, b| a.max(*b)));
			warp(&p, at, |v| o + m * (v - o))
		}
		"colorize" => {
			let (mode, f, lo, hi) = (q.s("mode"), q.f("factor"), q.v("low").vec4().xyz(), q.v("high").vec4().xyz());
			let mut p = p;
			let enc = q.k.encoded;
			each(&mut p, |c| {
				if c.w <= 0.0 {
					return c;
				}
				let v = c.xyz() / c.w;
				let v = if enc { map3(v, linear) } else { v };
				let l = v.dot(Vec3::new(0.2126, 0.7152, 0.0722));
				let n = match mode.as_str() {
					"sepia" => Vec3::new(1.2, 1.0, 0.72) * l,
					"duotone" => lo.lerp(hi, srgb(l.clamp(0.0, 1.0))),
					"tint" => hi * l.max(0.0).sqrt(),
					_ => Vec3::splat(l),
				};
				let v = v.lerp(n, f);
				((if enc { map3(v.max(Vec3::ZERO), srgb) } else { v }) * c.w).extend(c.w)
			});
			p
		}
		"adjust" => {
			let (b, k, h, s, o) = (q.f("brightness"), q.f("contrast"), q.f("hue"), q.f("saturation"), q.f("opacity"));
			let slope = if k >= 0.0 { 1.0 / (1.0 - k.min(0.99)) } else { 1.0 + k };
			let mut p = p;
			let enc = q.k.encoded;
			let hue = turn_hue(h);
			each(&mut p, |c| {
				if c.w <= 0.0 {
					return c;
				}
				let v = c.xyz() / c.w;
				let e = if enc { v } else { map3(v.max(Vec3::ZERO), srgb) };
				let e = hue * e;
				let l = Vec3::splat(e.dot(Vec3::new(0.2126, 0.7152, 0.0722)));
				let e = ((l + (e - l) * s) - 0.5) * slope + 0.5 + b;
				let e = e.max(Vec3::ZERO);
				let v = if enc { e } else { map3(e, linear) };
				((v * c.w).extend(c.w)) * o
			});
			p
		}
		"wipe" => {
			let (kind, t, soft, inv) = (q.s("kind"), q.f("progress"), q.f("softness").max(1e-4), q.b("invert"));
			let t = if inv { 1.0 - t } else { t };
			let a = q.f("angle");
			let mut p = p;
			let at = p.at;
			let (lo, hi) = (Vec2::new(at.x0 as f32, at.y0 as f32), Vec2::new(at.x1 as f32, at.y1 as f32));
			let mid = (lo + hi) * 0.5;
			let d = q.k.axes * Vec2::from_angle(a);
			let half = ((hi - lo) * 0.5 * d.abs()).element_sum().max(1.0);
			let far = (hi - lo).length() * 0.5;
			p.px.par_chunks_mut(at.w().max(1)).enumerate().for_each(|(y, r)| {
				for (x, c) in r.iter_mut().enumerate() {
					let v = Vec2::new(at.x0 as f32 + x as f32 + 0.5, at.y0 as f32 + y as f32 + 0.5) - mid;
					let u = match kind.as_str() {
						"iris" => v.length() / far.max(1.0),
						"clock" => {
							let w = q.k.axes.transpose() * v;
							((PI as f32 * 0.5 - w.y.atan2(w.x) + a) / TAU as f32).rem_euclid(1.0)
						}
						_ => v.dot(d) / half * 0.5 + 0.5,
					};
					let k = ((t * (1.0 + soft) - u) / soft).clamp(0.0, 1.0);
					*c *= if inv { 1.0 - k } else { k };
				}
			});
			p
		}
		_ => p,
	}
}
/// Turning colours round the grey axis.
fn turn_hue(a: f32) -> r3d_core::glam::Mat3 {
	r3d_core::glam::Mat3::from_axis_angle(Vec3::ONE.normalize(), a)
}
/// Smooth random field over the plane that also changes with `t`, two octaves.
fn field(v: Vec2, t: f32, seed: u32) -> f32 {
	let one = |v: Vec2, t: f32| {
		let (i, k) = (v.floor(), t.floor());
		let s = |x: f32| x * x * (3.0 - 2.0 * x);
		let f = v - i;
		let h = |dx: i32, dy: i32, dt: i32| crate::geo::rand((i.x as i32 + dx) as u32 ^ ((i.y as i32 + dy) as u32).wrapping_mul(0x0101_0193), seed.wrapping_add((k as i32 + dt) as u32 * 7919)) * 2.0 - 1.0;
		let plane = |dt| {
			let a = h(0, 0, dt) + (h(1, 0, dt) - h(0, 0, dt)) * s(f.x);
			let b = h(0, 1, dt) + (h(1, 1, dt) - h(0, 1, dt)) * s(f.x);
			a + (b - a) * s(f.y)
		};
		let (a, b) = (plane(0), plane(1));
		a + (b - a) * s(t - k)
	};
	(one(v, t) + one(v * 2.03 + 17.0, t * 1.7) * 0.5) / 1.5
}

#[cfg(test)]
mod tests {
	use super::*;
	fn dot(at: Rect, x: i32, y: i32) -> Pix {
		let mut p = Pix::new(at);
		let w = at.w();
		p.px[(y - at.y0) as usize * w + (x - at.x0) as usize] = Vec4::ONE;
		p
	}
	#[test]
	fn blur_is_gaussian_and_keeps_light() {
		for s in [0.7f32, 2.0, 5.5, 13.0, 40.0] {
			let p = gauss(dot(Rect::new(0, 0, 1, 1), 0, 0), s, s);
			let sum: f32 = p.px.iter().map(|c| c.x).sum();
			assert!((sum - 1.0).abs() < 0.01, "{sum}");
			let var: f32 = p.px.iter().enumerate().map(|(i, c)| c.x * ((i % p.at.w()) as i32 + p.at.x0).pow(2) as f32).sum();
			assert!((var.sqrt() - s).abs() < 0.1 * s, "{} {s}", var.sqrt());
			let mid = p.get(0, 0).x;
			let want = 1.0 / (TAU as f32 * s * s);
			assert!(s < 1.0 || (mid - want).abs() < 0.08 * want, "{mid} {want}");
		}
	}
	#[test]
	fn distances_are_exact() {
		let p = dot(Rect::new(-10, -10, 11, 11), 0, 0);
		let d = distance(&p);
		assert!((d[(10 + 3) * 21 + 10 + 4] - 4.5).abs() < 1e-5, "3-4-5 minus the half pixel the dot fills");
	}
}
