//! The procedural textures and colour maths of shader/lib.wgsl, shader/tex.wgsl and shader/libgen.rs for the processor:
//! geometry nodes, displacement, baking and brushes see the same picture as the renderer. Change both together.
pub mod air;
pub mod color;
mod curve;
pub mod hash;
pub mod image;
pub mod wide;

pub use color::*;
pub use curve::{Curve, Ramp, stop};
use hash::{NOISE_SPAN, cell_color, cell_point, near, white};

use glam::{Vec2, Vec3, Vec4};
use std::f32::consts::{PI, TAU};

/// `x - floor(x)`, as WGSL has it.
#[inline(always)]
pub fn fr(x: f32) -> f32 {
	x - x.floor()
}
#[inline(always)]
pub fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
	let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
	t * t * (3.0 - 2.0 * t)
}
#[inline(always)]
pub fn mix(a: f32, b: f32, t: f32) -> f32 {
	a * (1.0 - t) + b * t
}
#[inline(always)]
pub fn safe_div(a: f32, b: f32) -> f32 {
	if b == 0.0 { 0.0 } else { a / b }
}

/// Gradient noise in D dimensions, about -1 to 1.
#[inline(always)]
pub fn perlin<const D: usize>(p: [f32; D]) -> f32 {
	let mut cell = [0i32; D];
	let (mut f, mut u) = ([0.0f32; D], [0.0f32; D]);
	for a in 0..D {
		let x = near(p[a]);
		let i = x.floor();
		cell[a] = i as i32;
		f[a] = x - i;
		u[a] = f[a] * f[a] * f[a] * (f[a] * (f[a] * 6.0 - 15.0) + 10.0);
	}
	let mut v = [0.0f32; 16];
	for (k, v) in v[..1 << D].iter_mut().enumerate() {
		let at = |a: usize| (k >> a) & 1;
		let c: [u32; D] = std::array::from_fn(|a| cell[a].wrapping_add(at(a) as i32) as u32);
		*v = hash::grad::<D>(hash::jenkins(c), std::array::from_fn(|a| f[a] - at(a) as f32));
	}
	for (a, t) in u.iter().enumerate() {
		for k in 0..1 << (D - 1 - a) {
			v[k] = v[2 * k] + (v[2 * k + 1] - v[2 * k]) * t;
		}
	}
	v[0] * NOISE_SPAN[D - 1]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoiseKind {
	Fbm,
	/// fBm without bringing it to 0..1
	Raw,
	Multifractal,
	Ridged,
	Hybrid,
	Hetero,
}
impl NoiseKind {
	pub fn parse(s: &str, normalize: bool) -> Self {
		match s {
			"multifractal" => Self::Multifractal,
			"ridged" => Self::Ridged,
			"hybrid" => Self::Hybrid,
			"hetero" => Self::Hetero,
			_ if normalize => Self::Fbm,
			_ => Self::Raw,
		}
	}
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Octaves {
	pub detail: f32,
	pub rough: f32,
	pub lac: f32,
	pub offset: f32,
	pub gain: f32,
}

/// Fractal noise; the terrain functions are the classic ones of Musgrave (Ebert et al., Texturing and Modeling).
/// What a detail with a fraction adds comes in at the end, weaker.
#[inline]
pub fn fractal<const D: usize>(kind: NoiseKind, q: [f32; D], o: &Octaves) -> f32 {
	let n = o.detail.clamp(0.0, 15.0);
	let rough = o.rough.max(0.0);
	let (last, t) = (n as i32, n - n.floor());
	let mut p = q;
	let step = |p: &mut [f32; D]| {
		let v = perlin(*p);
		*p = p.map(|v| v * o.lac);
		v
	};
	match kind {
		NoiseKind::Fbm | NoiseKind::Raw => {
			let (mut f, mut a, mut sum, mut tot) = (1.0, 1.0, 0.0, 0.0);
			for _ in 0..=last {
				sum += perlin(q.map(|v| v * f)) * a;
				tot += a;
				a *= rough;
				f *= o.lac;
			}
			let more = if t == 0.0 { 0.0 } else { perlin(q.map(|v| v * f)) * a };
			if kind == NoiseKind::Raw {
				return sum + t * more;
			}
			let v = 0.5 * sum / tot + 0.5;
			if t == 0.0 { v } else { mix(v, 0.5 * (sum + more) / (tot + a) + 0.5, t) }
		}
		NoiseKind::Multifractal => {
			let (mut a, mut v) = (1.0, 1.0);
			for _ in 0..=last {
				v *= a * step(&mut p) + 1.0;
				a *= rough;
			}
			if t == 0.0 { v } else { v * (t * a * step(&mut p) + 1.0) }
		}
		NoiseKind::Hetero => {
			let (mut a, mut v) = (rough, o.offset + step(&mut p));
			for _ in 1..=last {
				v += (step(&mut p) + o.offset) * a * v;
				a *= rough;
			}
			if t == 0.0 { v } else { v + t * ((step(&mut p) + o.offset) * a * v) }
		}
		NoiseKind::Hybrid => {
			let (mut a, mut v, mut w, mut i) = (1.0, 0.0, 1.0f32, 0);
			while w > 0.001 && i <= last {
				w = w.min(1.0);
				let g = (step(&mut p) + o.offset) * a;
				a *= rough;
				v += w * g;
				w *= o.gain * g;
				i += 1;
			}
			if t == 0.0 || w <= 0.001 { v } else { v + w.min(1.0) * t * ((step(&mut p) + o.offset) * a) }
		}
		NoiseKind::Ridged => {
			let ridge = |v: f32| (o.offset - v.abs()) * (o.offset - v.abs());
			let mut s = ridge(step(&mut p));
			let (mut a, mut v) = (rough, s);
			for _ in 1..=last {
				let w = (s * o.gain).clamp(0.0, 1.0);
				s = ridge(step(&mut p)) * w;
				v += s * a;
				a *= rough;
			}
			v
		}
	}
}
/// Bend coordinates by noise, as the Distortion socket does.
#[inline]
pub fn distort<const D: usize>(p: [f32; D], k: f32) -> [f32; D] {
	if k == 0.0 {
		return p;
	}
	std::array::from_fn(|a| {
		let o = hash::shift::<D>(a);
		p[a] + k * perlin::<D>(std::array::from_fn(|i| p[i] + o[i]))
	})
}
/// Coordinates of channel `c` (0 = value and red, 1 = green, 2 = blue) of a noise texture.
#[inline]
pub fn channel<const D: usize>(p: [f32; D], c: usize) -> [f32; D] {
	if c == 0 {
		return p;
	}
	let o = hash::shift::<D>(D + c - 1);
	std::array::from_fn(|i| p[i] + o[i])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Metric {
	Euclidean,
	Manhattan,
	Chebychev,
	Minkowski,
}
impl Metric {
	pub fn parse(s: &str) -> Self {
		match s {
			"manhattan" => Self::Manhattan,
			"chebychev" => Self::Chebychev,
			"minkowski" => Self::Minkowski,
			_ => Self::Euclidean,
		}
	}
	#[inline]
	pub fn len(self, v: Vec4, e: f32) -> f32 {
		let a = v.abs();
		match self {
			Self::Euclidean => v.length(),
			Self::Manhattan => a.x + a.y + a.z + a.w,
			Self::Chebychev => a.max_element(),
			Self::Minkowski => (a.x.powf(e) + a.y.powf(e) + a.z.powf(e) + a.w.powf(e)).powf(1.0 / e),
		}
	}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
	F1,
	F2,
	Smooth,
	Edge,
	Radius,
}
impl Feature {
	pub fn parse(s: &str) -> Self {
		match s {
			"f2" => Self::F2,
			"smooth_f1" => Self::Smooth,
			"distance_to_edge" => Self::Edge,
			"n_sphere_radius" => Self::Radius,
			_ => Self::F1,
		}
	}
}
#[derive(Clone, Copy, Debug)]
pub struct Cells {
	pub feature: Feature,
	pub metric: Metric,
	pub random: f32,
	pub exponent: f32,
	/// blending radius of the smooth kind (half of the Smoothness socket)
	pub soft: f32,
	pub detail: f32,
	pub rough: f32,
	pub lac: f32,
}
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Voro {
	pub d: f32,
	pub c: Vec3,
	pub p: Vec4,
}

fn offsets<const D: usize>(r: i32, mut f: impl FnMut([i32; 4])) {
	let side = 2 * r + 1;
	for i in 0..side.pow(D as u32) {
		let (mut k, mut n) = ([0; 4], i);
		// x runs fastest, as in the loops of the shader
		for a in 0..D {
			k[a] = n % side - r;
			n /= side;
		}
		f(k);
	}
}
#[inline(always)]
fn add4(a: [i32; 4], b: [i32; 4]) -> [i32; 4] {
	std::array::from_fn(|i| a[i].wrapping_add(b[i]))
}
/// One layer of Voronoi cells. Unused coordinates must be 0.
pub fn cells<const D: usize>(p: Vec4, v: &Cells, feature: Feature) -> Voro {
	let split = |p: Vec4| {
		let b = p.floor();
		(b, p - b, b.to_array().map(|x| x as i32))
	};
	let at = |c: [i32; 4], k: [i32; 4]| Vec4::from(k.map(|x| x as f32)) + Vec4::from(cell_point::<D>(add4(c, k))) * v.random;
	let (b, f, c) = split(p);
	let mut o = Voro { d: 1e9, ..Default::default() };
	match feature {
		Feature::F1 => {
			let mut near = [0; 4];
			offsets::<D>(1, |k| {
				let q = at(c, k);
				let l = v.metric.len(q - f, v.exponent);
				if l < o.d {
					(o.d, o.p, near) = (l, q, k);
				}
			});
			o.p += b;
			o.c = cell_color::<D>(add4(c, near));
		}
		Feature::F2 => {
			let (mut near, mut first) = ([0; 4], (1e9, Vec4::ZERO, [0; 4]));
			offsets::<D>(1, |k| {
				let q = at(c, k);
				let l = v.metric.len(q - f, v.exponent);
				if l < first.0 {
					(o.d, o.p, near) = first;
					first = (l, q, k);
				} else if l < o.d {
					(o.d, o.p, near) = (l, q, k);
				}
			});
			o.p += b;
			o.c = cell_color::<D>(add4(c, near));
		}
		Feature::Smooth => {
			if v.soft <= 0.0 {
				return cells::<D>(p, v, Feature::F1);
			}
			let mut begun = false;
			offsets::<D>(2, |k| {
				let q = at(c, k);
				let l = v.metric.len(q - f, v.exponent);
				let h = if begun { smoothstep(0.0, 1.0, 0.5 + 0.5 * (o.d - l) / v.soft) } else { 1.0 };
				begun = true;
				let g = v.soft * h * (1.0 - h);
				o.d = mix(o.d, l, h) - g;
				let g = g / (1.0 + 3.0 * v.soft);
				o.c = o.c * (1.0 - h) + cell_color::<D>(add4(c, k)) * h - g;
				o.p = o.p * (1.0 - h) + q * h - Vec4::from(std::array::from_fn(|a| if a < D { g } else { 0.0 }));
			});
			o.p += b;
		}
		Feature::Edge => {
			let (mut near, mut to) = ([0; 4], Vec4::ZERO);
			offsets::<D>(1, |k| {
				let q = at(c, k) - f;
				let l = q.length_squared();
				if l < o.d {
					(o.d, to, near) = (l, q, k);
				}
			});
			o.d = 1e9;
			// from the middle outwards, so that most of the cells can be left out
			let far = to.length();
			offsets::<D>(2, |k| {
				let k = add4(near, std::array::from_fn(|a| if a < D { [0, -1, 1, -2, 2][(k[a] + 2) as usize] } else { 0 }));
				// the border is at least this far away, wherever the point sits in its cell
				let low = Vec4::from(std::array::from_fn(|a| if a < D { (k[a] as f32 - f[a]).max(f[a] - k[a] as f32 - 1.0).max(0.0) } else { 0.0 }));
				if (low.length() - far) * 0.5 > o.d {
					return;
				}
				let q = at(c, k) - f;
				let g = q - to;
				if g.length_squared() > 1e-4 {
					o.d = o.d.min(((to + q) * 0.5).dot(g.normalize()));
				}
			});
		}
		Feature::Radius => {
			let a = cells::<D>(p, &Cells { metric: Metric::Euclidean, ..*v }, Feature::F1);
			let (_, f, c) = split(a.p);
			offsets::<D>(1, |k| {
				let l = at(c, k).distance(f);
				if k != [0; 4] && l < o.d {
					o.d = l;
				}
			});
			o.d *= 0.5;
		}
	}
	o
}
/// Voronoi cells with octaves; `unit` brings distance and colour to 0..1.
pub fn voronoi<const D: usize>(p: Vec4, v: &Cells, unit: bool) -> Voro {
	let mut o = cells::<D>(p, v, v.feature);
	let n = if v.feature == Feature::Radius { 0.0 } else { v.detail.clamp(0.0, 15.0) };
	let (mut a, mut k, mut tot) = (v.rough, v.lac, 1.0);
	let (one, edge) = (voronoi_span(D, v), v.feature == Feature::Edge);
	let mut span = one;
	for i in 1..=n.ceil() as i32 {
		let part = (n - i as f32 + 1.0).min(1.0);
		let x = cells::<D>(p * k, v, v.feature);
		if edge {
			let w = a.min(1.0) * part;
			o.d = mix(o.d, o.d.min(x.d / k), w);
			span = mix(span, one / k, w);
		} else {
			let w = a * part;
			o.d += w * x.d;
			tot += w;
			o.c += x.c * w;
			o.p = o.p * (1.0 - w) + x.p / k * w;
		}
		a *= v.rough;
		k *= v.lac;
	}
	if unit {
		o.d /= tot * span;
		o.c /= tot;
	}
	o
}
pub fn voronoi_dim(d: usize, p: Vec4, v: &Cells, unit: bool) -> Voro {
	match d {
		1 => voronoi::<1>(p, v, unit),
		2 => voronoi::<2>(p, v, unit),
		3 => voronoi::<3>(p, v, unit),
		_ => voronoi::<4>(p, v, unit),
	}
}
/// Largest distance a feature can have, for the `normalize` option.
pub fn voronoi_span(d: usize, v: &Cells) -> f32 {
	let k = 0.5 + 0.5 * v.random;
	if v.feature == Feature::Edge {
		return k;
	}
	let mut m = Vec4::ZERO;
	for a in 0..d {
		m[a] = k;
	}
	v.metric.len(m, v.exponent) * if v.feature == Feature::F2 { 2.0 } else { 1.0 }
}

/// 0 sine, 1 saw, 2 triangle.
pub fn wave_shape(n: f32, profile: u32) -> f32 {
	if profile == 0 {
		return 0.5 + 0.5 * (n - PI * 0.5).sin();
	}
	let f = fr(n / TAU);
	if profile == 1 { f } else { 2.0 * (f - (f + 0.5).floor()).abs() }
}
/// Ten sines one after the other, `depth` of them (the "swirl" of the reference, found by measuring).
pub fn magic(v: Vec3, depth: i32, d: f32) -> Vec3 {
	if d == 0.0 {
		return Vec3::splat(0.5);
	}
	let p = v * 5.0;
	let (mut x, mut y, mut z) = ((p.x + p.y + p.z).sin(), (p.y - p.x - p.z).cos(), -(p.z - p.x - p.y).cos());
	if depth > 0 {
		(x, y, z) = (x * d, y * d, z * d);
	}
	for i in 1..=depth {
		match i {
			1 => y = -(x - y + z).cos() * d,
			2 => x = (x - y - z).cos() * d,
			3 => z = -(x + y + z).sin() * d,
			4 => x = -(x - y + z).cos() * d,
			5 => y = (x - y - z).sin() * d,
			6 => y = -(x - y - z).cos() * d,
			7 => x = (x + y + z).cos() * d,
			8 => z = (x + y - z).sin() * d,
			9 => x = -(x + y - z).cos() * d,
			_ => y = -(x - y + z).sin() * d,
		}
	}
	0.5 - Vec3::new(x, y, z) / (2.0 * d)
}
pub const GRADIENTS: [&str; 7] = ["linear", "quadratic", "easing", "diagonal", "spherical", "quadratic_sphere", "radial"];
pub fn gradient(p: Vec3, kind: u32) -> f32 {
	match kind {
		1 => p.x.clamp(0.0, 1.0).powi(2),
		2 => smoothstep(0.0, 1.0, p.x),
		3 => ((p.x + p.y) * 0.5).clamp(0.0, 1.0),
		4 => (1.0 - p.length()).max(0.0),
		5 => (1.0 - p.length()).max(0.0).powi(2),
		6 => p.y.atan2(p.x) / TAU + 0.5,
		_ => p.x.clamp(0.0, 1.0),
	}
}
pub fn checker(p: Vec3) -> bool {
	let q = (p + 1e-5).floor();
	((q.x as i32 ^ q.y as i32 ^ q.z as i32) & 1) == 0
}
#[derive(Clone, Copy, Debug)]
pub struct Wall {
	pub offset: f32,
	pub every: i32,
	pub squash: f32,
	pub squash_every: i32,
	pub mortar: f32,
	pub smooth: f32,
	pub bias: f32,
	pub width: f32,
	pub height: f32,
}
/// (how much of the second colour, how much mortar).
pub fn brick(p: Vec3, b: &Wall) -> (f32, f32) {
	let row = (p.y / b.height).floor() as i32;
	let (mut w, mut off) = (b.width, 0.0);
	if b.every > 0 && b.squash_every > 0 {
		if row.rem_euclid(b.squash_every) == 0 {
			w *= b.squash;
		}
		if row.rem_euclid(b.every) == 0 {
			off = w * b.offset;
		}
	}
	let col = ((p.x + off) / w).floor() as i32;
	let (x, y) = (p.x + off - w * col as f32, p.y - b.height * row as f32);
	let tint = (hash::whole((row << 16).wrapping_add(col & 0xffff)) + b.bias).clamp(0.0, 1.0);
	let near = x.min(y).min((w - x).min(b.height - y));
	let mortar = if near >= b.mortar {
		0.0
	} else if b.smooth <= 0.0 {
		1.0
	} else {
		smoothstep(0.0, 1.0, (1.0 - near / b.mortar) / b.smooth)
	};
	(tint, mortar)
}
/// Sum of Gabor kernels as a phasor (Lagae et al. 2009; Tavernier et al. 2019), eight in every cell.
pub fn gabor2(p: Vec2, freq: f32, iso: f32, angle: f32) -> Vec2 {
	let c = p.floor();
	let mut s = Vec2::ZERO;
	for j in -1..=1 {
		for i in -1..=1 {
			let q = c + Vec2::new(i as f32, j as f32);
			for k in 0..8 {
				let k = k as f32 * 3.0;
				let d = p - (q + Vec2::new(white([q.x, q.y, k + 1.0]), white([k + 1.0, q.x, q.y])));
				let r2 = d.length_squared();
				if r2 >= 1.0 {
					continue;
				}
				let a = angle + (white([q.x, q.y, k]) - 0.5) * PI * iso;
				s += pulse(d.x * a.cos() + d.y * a.sin(), r2, freq, white([q.x, q.y, k + 2.0]));
			}
		}
	}
	s / 6.0
}
/// One wave under a bell that ends softly at one cell, so nothing pops at the borders.
#[inline]
fn pulse(d: f32, r2: f32, freq: f32, sign: f32) -> Vec2 {
	let ph = TAU * freq.max(0.001) * d;
	Vec2::new(ph.cos(), ph.sin()) * ((-PI * r2).exp() * (0.5 + 0.5 * (PI * r2).cos()) * if sign < 0.5 { -1.0 } else { 1.0 })
}
pub fn gabor3(p: Vec3, freq: f32, iso: f32, dir: Vec3) -> Vec2 {
	let c = p.floor();
	let mut s = Vec2::ZERO;
	let l = dir.length();
	let v = if l > 0.0 { dir / l } else { Vec3::Z };
	let (up, round) = (v.z.clamp(-1.0, 1.0).acos(), if v.x == 0.0 && v.y == 0.0 { 0.0 } else { v.y.atan2(v.x) });
	for l in -1..=1 {
		for j in -1..=1 {
			for i in -1..=1 {
				let q = c + Vec3::new(i as f32, j as f32, l as f32);
				for k in 0..8 {
					let k = k as f32 * 3.0;
					let e = k + 1.0;
					let d = p - (q + Vec3::new(white([q.x, q.y, q.z, e]), white([q.z, q.x, e, q.y]), white([e, q.z, q.y, q.x])));
					let r2 = d.length_squared();
					if r2 >= 1.0 {
						continue;
					}
					let (a, b) = (up + white([q.x, q.y, q.z, k]) * PI * iso, round + white([q.z, q.x, k, q.y]) * PI * iso);
					s += pulse(d.dot(Vec3::new(a.sin() * b.cos(), a.sin() * b.sin(), a.cos())), r2, freq, white([q.x, q.y, q.z, k + 2.0]));
				}
			}
		}
	}
	s / GABOR3
}
/// Brings the sum in space to about -1..1: 6 / 2^(1/4).
pub const GABOR3: f32 = 5.045_378_5;
/// Daylight exactly as Preetham and others print it: no ground, no sun; the last numbers of the table are the scale.
pub fn sky_plain(v: Vec3, k: &[f32; 29]) -> Vec3 {
	let perez = |o: usize, th: f32, g: f32| (1.0 + k[o] * (k[o + 1] / th.cos()).exp()) * (1.0 + k[o + 2] * (k[o + 3] * g).exp() + k[o + 4] * g.cos().powi(2));
	let d = v / v.length().max(1e-9);
	let (th, g) = (d.z.clamp(-1.0, 1.0).acos().min(1.57), d.dot(Vec3::new(k[21], k[22], k[23])).clamp(-1.0, 1.0).acos());
	let y = k[15] * perez(0, th, g) * k[18];
	let (cx, cy) = (k[16] * perez(5, th, g) * k[19], k[17] * perez(10, th, g) * k[20]);
	let (x, z) = (cx / cy * y, (1.0 - cx - cy) / cy * y);
	Vec3::new(3.2405 * x - 1.5371 * y - 0.4985 * z, -0.9693 * x + 1.876 * y + 0.0416 * z, 0.0556 * x - 0.204 * y + 1.0572 * z).max(Vec3::ZERO) * Vec3::new(k[24], k[25], k[26])
}
/// Daylight; `k` comes from `shader::sky_table`.
pub fn sky(v: Vec3, k: &[f32; 29]) -> Vec3 {
	let perez = |o: usize, th: f32, g: f32| (1.0 + k[o] * (k[o + 1] / th.cos().max(0.01)).exp()) * (1.0 + k[o + 2] * (k[o + 3] * g).exp() + k[o + 4] * g.cos().powi(2));
	let d = v / v.length().max(1e-9);
	let s = Vec3::new(k[21], k[22], k[23]);
	let up = d.z.clamp(-1.0, 1.0).acos();
	let th = up.min(PI * 0.5 - 0.01);
	let flat = d.truncate() / d.truncate().length().max(1e-9) * th.sin();
	let g = flat.extend(th.cos()).dot(s).clamp(-1.0, 1.0).acos();
	let y = (k[15] * perez(0, th, g) * k[18]).max(0.0);
	let (cx, cy) = (k[16] * perez(5, th, g) * k[19], k[17] * perez(10, th, g) * k[20]);
	let (x, z) = (cx / cy * y, (1.0 - cx - cy) / cy * y);
	let c = Vec3::new(3.2405 * x - 1.5371 * y - 0.4985 * z, -0.9693 * x + 1.876 * y + 0.0416 * z, 0.0556 * x - 0.204 * y + 1.0572 * z).max(Vec3::ZERO);
	let ground = if up > PI * 0.5 { 0.3 * (1.0 - (up / PI - 0.5) * 1.2) } else { 1.0 };
	c * k[27] * ground + if d.dot(s) > k[28] && d.z > 0.0 { Vec3::new(k[24], k[25], k[26]) } else { Vec3::ZERO }
}
