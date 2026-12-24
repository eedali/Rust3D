//! The output transforms of the Academy Color Encoding System. Version 1 is the reference rendering transform with the
//! 100 nit video output (S-2014-004, TB-2014-010); version 2 follows the published transform of the ACES project
//! (Apache-2.0): lightness, colourfulness and hue of a colour appearance model (Hellwig and Fairchild 2022), a tone
//! curve on the lightness, then the colours are pressed into what the screen can show.
use super::{Gamut, matrix, to_xyz};
use glam::{DMat3, DVec2, DVec3, Vec3};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

use std::sync::{Arc, LazyLock};

// ---- version 1
const AP1_Y: DVec3 = DVec3::new(0.2722287168, 0.6740817658, 0.0536895174);
fn saturate(c: DVec3, k: f64) -> DVec3 {
	DVec3::splat(c.dot(AP1_Y)).lerp(c, k)
}
/// Quadratic spline through points on a log scale.
struct Spline {
	low: &'static [f64],
	high: &'static [f64],
	min: DVec2,
	mid: DVec2,
	max: DVec2,
	slope: f64,
}
impl Spline {
	fn at(&self, x: f64) -> f64 {
		let x = x.max(5.96e-8).log10();
		let (a, m, b) = (self.min.x.log10(), self.mid.x.log10(), self.max.x.log10());
		let piece = |c: &[f64], t: f64| {
			let k = t * (c.len() - 3) as f64;
			let j = (k as usize).min(c.len() - 4);
			let t = k - j as f64;
			let (p, q, r) = (c[j], c[j + 1], c[j + 2]);
			t * t * (0.5 * p - q + 0.5 * r) + t * (q - p) + 0.5 * (p + q)
		};
		10f64.powf(if x <= a {
			self.min.y.log10()
		} else if x < m {
			piece(self.low, (x - a) / (m - a))
		} else if x < b {
			piece(self.high, (x - m) / (b - m))
		} else {
			x * self.slope + (self.max.y.log10() - self.slope * b)
		})
	}
}
static FILM: LazyLock<Spline> = LazyLock::new(|| Spline {
	low: &[-4.0, -4.0, -3.1573765773, -0.4852499958, 1.8477324706, 1.8477324706],
	high: &[-0.7185482425, 2.0810307172, 3.6681241237, 4.0, 4.0, 4.0],
	min: DVec2::new(0.18 * 2f64.powi(-15), 0.0001),
	mid: DVec2::new(0.18, 4.8),
	max: DVec2::new(0.18 * 2f64.powi(18), 10000.0),
	slope: 0.0,
});
static CINEMA: LazyLock<Spline> = LazyLock::new(|| Spline {
	low: &[-1.6989700043, -1.6989700043, -1.4779, -1.2291, -0.8648, -0.4480, 0.0051800, 0.4511080334, 0.9113744414, 0.9113744414],
	high: &[0.5154386965, 0.8470437783, 1.1358, 1.3802, 1.5197, 1.5985, 1.6467, 1.6746091357, 1.6878733390, 1.6878733390],
	min: DVec2::new(FILM.at(0.18 * 2f64.powf(-6.5)), 0.02),
	mid: DVec2::new(FILM.at(0.18), 4.8),
	max: DVec2::new(FILM.at(0.18 * 2f64.powf(6.5)), 48.0),
	slope: 0.04,
});
/// Scene light (AP0) to what the reference projector would show (AP0).
fn rrt(mut c: DVec3) -> DVec3 {
	let sat = (c.max_element().max(1e-10) - c.min_element().max(1e-10)) / c.max_element().max(1e-2);
	// glow of dark saturated colours
	let chroma = (c.z * (c.z - c.y) + c.y * (c.y - c.x) + c.x * (c.x - c.z)).max(0.0).sqrt();
	let yc = (c.element_sum() + 1.75 * chroma) / 3.0;
	let x = (sat - 0.4) / 0.2;
	let t = (1.0 - (x / 2.0).abs()).max(0.0);
	let gain = 0.05 * (1.0 + x.signum() * (1.0 - t * t)) / 2.0;
	c *= 1.0 + if yc <= 2.0 / 3.0 * 0.08 { gain } else if yc >= 0.16 { 0.0 } else { gain * (0.08 / yc - 0.5) };
	// reds are kept from turning neon
	let hue = if c.x == c.y && c.y == c.z { 0.0 } else { (3f64.sqrt() * (c.y - c.z)).atan2(2.0 * c.x - c.y - c.z).to_degrees() };
	let k = (hue + 67.5) * 4.0 / 135.0;
	if k > 0.0 && k < 4.0 {
		let t = k.fract();
		let w = match k as i32 {
			0 => t * t * t / 6.0,
			1 => (-3.0 * t * t * t + 3.0 * t * t + 3.0 * t + 1.0) / 6.0,
			2 => (3.0 * t * t * t - 6.0 * t * t + 4.0) / 6.0,
			_ => (1.0 - t).powi(3) / 6.0,
		} * 1.5;
		c.x += w * sat * (0.03 - c.x) * (1.0 - 0.82);
	}
	let to = matrix(Gamut::Ap0, Gamut::Ap1);
	let v = saturate((to * c.max(DVec3::ZERO)).clamp(DVec3::ZERO, DVec3::splat(65504.0)), 0.96);
	to.inverse() * DVec3::new(FILM.at(v.x), FILM.at(v.y), FILM.at(v.z))
}
struct One {
	from: DMat3,
	ap0_ap1: DMat3,
	ap1_xyz: DMat3,
	out: DMat3,
}
static ONE: LazyLock<One> = LazyLock::new(|| One { from: matrix(Gamut::Rec709, Gamut::Ap0), ap0_ap1: matrix(Gamut::Ap0, Gamut::Ap1), ap1_xyz: to_xyz(Gamut::Ap1.primaries()), out: matrix(Gamut::Ap1, Gamut::Rec709) });
/// ACES 1.3 for a 100 nit screen in a dim room: Rec.709 light in, screen light out, 1 = white.
pub fn version1(c: Vec3) -> Vec3 {
	let m = &*ONE;
	let v = m.ap0_ap1 * rrt(m.from * c.as_dvec3());
	let y = DVec3::new(CINEMA.at(v.x), CINEMA.at(v.y), CINEMA.at(v.z));
	let v = (y - 0.02) / (48.0 - 0.02);
	// dark to dim surround: gamma on the luminance alone
	let xyz = m.ap1_xyz * v;
	let k = if xyz.y > 0.0 { xyz.y.powf(0.9811 - 1.0) } else { 0.0 };
	(m.out * saturate(v * k, 0.93)).as_vec3()
}

// ---- version 2
const REF: f64 = 100.0;
const SURROUND: DVec3 = DVec3::new(0.9, 0.59, 0.9);
const OFFSET: f64 = 0.2713 * REF;
const N: usize = 360;
fn cone(v: f64) -> f64 {
	let f = v.abs().powf(0.42);
	(f / (OFFSET + f)).copysign(v)
}
fn uncone(v: f64) -> f64 {
	let r = v.abs().min(0.99);
	(OFFSET * r / (1.0 - r)).powf(1.0 / 0.42).copysign(v)
}
fn lerp(a: f64, b: f64, t: f64) -> f64 {
	a + (b - a) * t
}
/// The appearance model for one set of primaries: lightness J, colourfulness M, hue h.
#[derive(Clone, Debug)]
struct Model {
	cam: DMat3,
	cam_back: DMat3,
	aab: DMat3,
	aab_back: DMat3,
	fl: f64,
	cz: f64,
	white: f64,
}
impl Model {
	fn new(g: Gamut) -> Model {
		let m16 = to_xyz(super::Primaries([[0.8336, 0.1735], [2.3854, -1.4659], [0.087, -0.125], [0.333, 0.333]])).inverse();
		let rgb = to_xyz(g.primaries());
		let w = rgb * DVec3::splat(REF);
		let rw = m16 * w;
		let k = 1.0f64 / (5.0 * 100.0 + 1.0);
		let k4 = k.powi(4);
		let fl = 0.2 * k4 * 500.0 + 0.1 * (1.0 - k4) * (1.0 - k4) * 500f64.powf(1.0 / 3.0);
		let d = DVec3::splat(fl / REF * w.y) / rw;
		// rows: lightness, red-green, yellow-blue
		let b = DMat3::from_cols(DVec3::new(2.0, 1.0, 1.0 / 9.0), DVec3::new(1.0, -12.0 / 11.0, 1.0 / 9.0), DVec3::new(0.05, 1.0 / 11.0, -2.0 / 9.0)) * (4.0 * REF);
		let a = (d * rw).map(cone);
		let aw = b.row(0).dot(a);
		let m = 43.0 * SURROUND.z;
		let aab = DMat3::from_diagonal(DVec3::new(1.0 / aw, m, m)) * b;
		let cam = DMat3::from_diagonal(d) * m16 * rgb * REF;
		Model { cam, cam_back: cam.inverse(), aab, aab_back: aab.inverse(), fl: fl / REF, cz: SURROUND.y * (1.48 + 0.2f64.sqrt()), white: cone(fl) }
	}
	fn aab(&self, c: DVec3) -> DVec3 {
		self.aab * (self.cam * c).map(cone)
	}
	fn jmh(&self, c: DVec3) -> DVec3 {
		let v = self.aab(c);
		if v.x <= 0.0 {
			return DVec3::ZERO;
		}
		DVec3::new(100.0 * v.x.powf(self.cz), v.y.hypot(v.z), v.z.atan2(v.y).to_degrees().rem_euclid(360.0))
	}
	fn rgb(&self, v: DVec3) -> DVec3 {
		let (s, c) = v.z.to_radians().sin_cos();
		self.cam_back * (self.aab_back * DVec3::new((v.x / 100.0).powf(1.0 / self.cz), v.y * c, v.y * s)).map(uncone)
	}
	fn luminance(&self, j: f64) -> f64 {
		uncone(self.white * (j.abs() / 100.0).powf(1.0 / self.cz)) / self.fl
	}
	fn lightness(&self, y: f64) -> f64 {
		(100.0 * (cone(y.abs() * self.fl) / self.white).powf(self.cz)).copysign(y)
	}
}
#[derive(Clone, Copy, Debug)]
struct Curve {
	g: f64,
	t1: f64,
	ct: f64,
	s2: f64,
	m2: f64,
	limit: f64,
	/// log10 of the peak over 100 nits
	log: f64,
}
impl Curve {
	fn new(peak: f64) -> Curve {
		let (g, t1) = (1.15, 0.04);
		let m0 = peak / 100.0;
		let hit = 128.0 + (896.0 - 128.0) * m0.ln() / 100f64.ln();
		let m1 = 0.5 * (m0 + (m0 * (m0 + 4.0 * t1)).sqrt());
		let u = (hit / m1 / (hit / m1 + 1.0)).powf(g);
		let m = m1 / u;
		let ct = 10.013 / 100.0 * (1.0 + m0.log2() * 0.14);
		let ip = 0.5 * (ct + (ct * (ct + 4.0 * t1)).sqrt());
		let q = (ip / m).powf(1.0 / g);
		let w2 = 0.18 / (-(m1 * q) / (q - 1.0));
		Curve { g, t1, ct, s2: w2 * m1, m2: m1 / (hit / m1 / (hit / m1 + w2)).powf(g), limit: 8.0 * hit, log: m0.log10() }
	}
	fn at(&self, x: f64) -> f64 {
		let f = self.m2 * (x.max(0.0) / (x + self.s2)).powf(self.g);
		(f * f / (f + self.t1)).max(0.0) * 100.0
	}
}
/// Everything that depends on the screen alone.
pub struct Screen {
	peak: f64,
	input: Model,
	limit: Model,
	curve: Curve,
	jmax: f64,
	/// 1 / gamma of the model
	inv: f64,
	reach: Vec<f64>,
	sat: f64,
	sat_thr: f64,
	compress: f64,
	scale: f64,
	mid: f64,
	focus: f64,
	low: f64,
	/// J, M, hue of the most colourful colours the screen has, and the bend of its upper hull there
	cusps: Vec<DVec3>,
	upper: Vec<f64>,
	from: DMat3,
	ap1: DMat3,
}
const SMOOTH_CUSP: f64 = 0.12;
fn toe(x: f64, limit: f64, k1: f64, k2: f64) -> f64 {
	if x > limit {
		return x;
	}
	let k2 = k2.max(0.001);
	let k1 = (k1 * k1 + k2 * k2).sqrt();
	let k3 = (limit + k1) / (limit + k2);
	let b = k3 * x - k1;
	0.5 * (b + (b * b + 4.0 * k2 * k3 * x).sqrt())
}
fn slope(j: f64, focus: f64, max: f64, gain: f64) -> f64 {
	(if j < focus { j } else { max - j }) * (j - focus) / (focus * gain)
}
fn meet_axis(j: f64, m: f64, focus: f64, max: f64, gain: f64) -> f64 {
	let m = m / gain;
	let a = m / focus;
	if j < focus {
		let b = 1.0 - m;
		2.0 * j / (b + (b * b + 4.0 * a * j).sqrt())
	} else {
		let b = -(1.0 + m + max * a);
		let c = max * m + j;
		-2.0 * c / (b - (b * b - 4.0 * a * c).sqrt())
	}
}
fn edge(j: f64, slope: f64, inv: f64, jmax: f64, mmax: f64, at: f64) -> f64 {
	at * (j / at).powf(inv) * mmax / (jmax - slope * mmax)
}
fn hull(cusp: DVec2, jmax: f64, top: f64, low: f64, j: f64, slope: f64, jc: f64) -> f64 {
	let a = edge(j, slope, low, cusp.x, cusp.y, jc);
	let b = edge(jmax - j, -slope, top, jmax - cusp.x, cusp.y, jmax - jc);
	let s = SMOOTH_CUSP * cusp.y;
	let h = (s - (a - b).abs()).max(0.0) / s;
	a.min(b) - h * h * h * s / 6.0
}
fn corner(i: usize) -> DVec3 {
	let on = |k: usize| ((i + k) % 6 < 3) as u32 as f64;
	DVec3::new(on(1), on(5), on(3))
}
/// Six corners turned so that the smallest hue comes first, with one more at either end.
fn ring<T: Copy>(v: &[(T, DVec3)]) -> Vec<(T, DVec3)> {
	let k = (0..6).min_by(|a, b| v[*a].1.z.total_cmp(&v[*b].1.z)).unwrap();
	let turn = |mut x: (T, DVec3), d: f64| {
		x.1.z += d;
		x
	};
	let mut out = vec![turn(v[(k + 5) % 6], -360.0)];
	out.extend((0..6).map(|i| v[(i + k) % 6]));
	out.push(turn(v[k], 360.0));
	out
}
impl Screen {
	/// A screen of `peak` nits that shows the colours of `g`.
	pub fn new(peak: f64, g: Gamut) -> Screen {
		let (input, reach_m, limit) = (Model::new(Gamut::Ap0), Model::new(Gamut::Ap1), Model::new(g));
		let curve = Curve::new(peak);
		let jmax = input.lightness(peak);
		// how colourful AP1 gets at the brightest, per degree of hue
		let reach: Vec<f64> = (0..N).into_par_iter().map(|h| {
			let out = |m: f64| reach_m.rgb(DVec3::new(jmax, m, h as f64)).min_element() < 0.0;
			let (mut lo, mut hi) = (0.0, 50.0);
			while !out(hi) && hi < 1300.0 {
				lo = hi;
				hi += 50.0;
			}
			while hi - lo > 1e-2 {
				let m = (hi + lo) / 2.0;
				if out(m) { hi = m } else { lo = m }
			}
			hi
		}).collect();
		// ---- corners of both gamuts give the hues to look at
		let far: Vec<_> = (0..6).map(|i| {
			let c = corner(i);
			let want = (jmax / 100.0).powf(1.0 / reach_m.cz);
			let (mut lo, mut hi) = (0.0, curve.limit);
			while hi - lo > 1e-3 {
				let t = (lo + hi) / 2.0;
				if reach_m.aab(c * t).x < want { lo = t } else { hi = t }
			}
			((), reach_m.jmh(c * hi))
		}).collect();
		let far = ring(&far);
		let near: Vec<_> = (0..6).map(|i| { let c = corner(i) * (peak / REF); (c, limit.jmh(c)) }).collect();
		let near = ring(&near);
		let mut hues: Vec<f64> = far[1..7].iter().map(|c| c.1.z).chain(near[1..7].iter().map(|c| c.1.z)).collect();
		hues.sort_by(f64::total_cmp);
		let hues = spread(&hues);
		let cusps: Vec<DVec3> = hues.par_iter().map(|&h| {
			let i = (1..8).find(|i| near[*i].1.z > h).unwrap_or(7);
			let (a, b) = (near[i - 1], near[i]);
			let v = if a.1.z == h { a.1 } else {
				let (mut lo, mut hi) = (0.0, 1.0);
				while hi - lo > 1e-7 {
					let t = (lo + hi) / 2.0;
					let q = limit.jmh(a.0.lerp(b.0, t)).z;
					if q < a.1.z { hi = t } else if q >= b.1.z { lo = t } else if q > h { hi = t } else { lo = t }
				}
				limit.jmh(a.0.lerp(b.0, (lo + hi) / 2.0))
			};
			DVec3::new(v.x, v.y * (1.0 + 0.27 * SMOOTH_CUSP), h)
		}).collect();
		let log = curve.log;
		let mut s = Screen {
			peak, jmax, reach, cusps, upper: Vec::new(),
			inv: 1.0 / input.cz,
			sat: (1.3 - 1.3 * 0.69 * log).max(0.2),
			sat_thr: 0.5 / peak,
			compress: 2.4 + 2.4 * 3.3 * log,
			scale: (0.03379 * peak).powf(0.30596) - 0.45135,
			mid: input.lightness(curve.ct * REF),
			focus: 1.35 + 1.35 * 1.75 * log,
			low: 1.0 / (1.14 + 0.07 * log),
			from: matrix(Gamut::Rec709, Gamut::Ap0),
			ap1: matrix(Gamut::Ap0, Gamut::Ap1),
			input, limit, curve,
		};
		s.upper = s.cusps.par_iter().map(|c| s.bend(*c)).collect();
		s
	}
	fn gain(&self, j: f64, thr: f64) -> f64 {
		let g = self.jmax * self.focus;
		if j <= thr {
			return g;
		}
		let a = ((self.jmax - thr) / (self.jmax - j).max(0.0001)).log10();
		g * (a * a + 1.0)
	}
	fn focus_j(&self, cusp: f64) -> f64 {
		lerp(cusp, self.mid, (1.3 - cusp / self.jmax).min(1.0))
	}
	/// Bend of the hull between cusp and white: the smallest that lies outside of what the screen has.
	fn bend(&self, c: DVec3) -> f64 {
		let cusp = c.truncate();
		let (thr, focus) = (lerp(cusp.x, self.jmax, 0.3), self.focus_j(cusp.x));
		let tests = [0.01, 0.1, 0.5, 0.8, 0.99].map(|t| {
			let j = lerp(cusp.x, self.jmax, t);
			let g = self.gain(j, thr);
			let x = meet_axis(j, cusp.y, focus, self.jmax, g);
			(x, slope(x, focus, self.jmax, g), meet_axis(cusp.x, cusp.y, focus, self.jmax, g))
		});
		let fits = |gamma: f64| {
			tests.iter().all(|(j, s, jc)| {
				let m = hull(cusp, self.jmax, 1.0 / gamma, self.low, *j, *s, *jc);
				self.limit.rgb(DVec3::new(j + s * m, m, c.z)).max_element() > self.peak / REF
			})
		};
		let (mut lo, mut hi) = (0.0, 0.4);
		while hi < 5.0 && !fits(hi) {
			lo = hi;
			hi += 0.4;
		}
		while hi - lo > 1e-5 {
			let m = (hi + lo) / 2.0;
			if fits(m) { hi = m } else { lo = m }
		}
		1.0 / hi
	}
	fn reach_at(&self, h: f64) -> f64 {
		let i = (h as usize).min(N - 1);
		lerp(self.reach[i], self.reach[(i + 1) % N], h - i as f64)
	}
	fn cusp_at(&self, h: f64) -> (DVec2, f64) {
		let i = self.cusps.partition_point(|c| c.z < h);
		let (a, b) = ((i + N - 1) % N, i % N);
		let (mut p, mut q) = (self.cusps[a], self.cusps[b]);
		if i == 0 {
			p.z -= 360.0;
		}
		if i == N {
			q.z += 360.0;
		}
		let t = ((h - p.z) / (q.z - p.z).max(1e-9)).clamp(0.0, 1.0);
		// the published transform takes the plain distance in degrees for the bend
		(p.truncate().lerp(q.truncate(), t), lerp(self.upper[a], self.upper[b], (h - p.z).clamp(0.0, 1.0)))
	}
	/// Rec.709 light to linear light of the screen in its own primaries, 1 = 100 nits.
	pub fn run(&self, c: Vec3) -> Vec3 {
		let a = self.from * c.as_dvec3();
		let a = self.ap1.inverse() * (self.ap1 * a).clamp(DVec3::ZERO, DVec3::splat(self.curve.limit));
		let v = self.input.jmh(a);
		let (j, mut m, h) = (v.x, v.y, v.z);
		if j <= 0.0 {
			return Vec3::ZERO;
		}
		// ---- tone curve, colourfulness follows
		let jt = self.input.lightness(self.curve.at(self.input.luminance(j) / REF));
		if jt <= 0.0 {
			return Vec3::ZERO;
		}
		let reach = self.reach_at(h);
		if m != 0.0 {
			let n = jt / self.jmax;
			let s = (1.0 - n).max(0.0);
			let (b, a) = h.to_radians().sin_cos();
			let norm = (11.34072 * a + 16.46899 * (a * a - b * b) + 7.88380 * (4.0 * a * a * a - 3.0 * a) + 14.66441 * b - 6.37224 * 2.0 * a * b + 9.19364 * (3.0 * b - 4.0 * b * b * b) + 77.12896) * self.scale;
			let limit = n.powf(self.inv) * reach / norm;
			m *= (jt / j).powf(self.inv) / norm;
			m = limit - toe(limit - m, limit - 0.001, s * self.sat, (n * n + self.sat_thr).sqrt());
			m = toe(m, limit, n * self.compress, s) * norm;
		}
		// ---- into the gamut of the screen
		let out = if m < 0.0 || jt > self.jmax { DVec3::new(jt, 0.0, h) } else { self.press(jt, m, h, reach) };
		self.limit.rgb(out).as_vec3()
	}
	fn press(&self, j: f64, m: f64, h: f64, reach: f64) -> DVec3 {
		let (cusp, top) = self.cusp_at(h);
		let focus = self.focus_j(cusp.x);
		let g = self.gain(j, lerp(cusp.x, self.jmax, 0.3));
		let x = meet_axis(j, m, focus, self.jmax, g);
		let s = slope(x, focus, self.jmax, g);
		let jc = meet_axis(cusp.x, cusp.y, focus, self.jmax, g);
		let bound = hull(cusp, self.jmax, top, self.low, x, s, jc);
		if bound <= 0.0 {
			return DVec3::new(j, 0.0, h);
		}
		let far = edge(x, s, self.inv, self.jmax, reach, self.jmax);
		let k = (bound / far).max(0.75);
		let thr = k * bound;
		let m = if m <= thr || k >= 1.0 { m } else {
			let (a, b) = (bound - thr, far - thr);
			let scale = b / (b / a - 1.0);
			let nd = (m - thr) / scale;
			thr + scale * nd / (1.0 + nd)
		};
		DVec3::new(x + m * s, m, h)
	}
}
/// 360 hues as even as possible that still hit every corner.
fn spread(corners: &[f64]) -> Vec<f64> {
	let mut at: Vec<usize> = Vec::new();
	let mut least = (corners[0] != 0.0) as usize;
	let mut last = usize::MAX;
	for (i, h) in corners.iter().enumerate() {
		let mut n = (h.round() as usize).max(least).min(N - 1);
		if last == n {
			if i > 1 && at[i - 2] != at[i - 1] - 1 { at[i - 1] -= 1 } else { n += 1 }
		}
		at.push(n.min(N - 1));
		least = n;
		last = n;
	}
	let mut out = Vec::with_capacity(N);
	let mut from = (0usize, 0.0);
	for (n, h) in at.iter().copied().zip(corners.iter().copied()).chain([(N, 360.0)]) {
		let k = n - from.0;
		out.extend((0..k).map(|i| from.1 + (h - from.1) * i as f64 / k as f64));
		from = (n, h);
	}
	out
}
/// Screens made so far: the tables take a few milliseconds.
pub fn screen(peak: f32, g: Gamut) -> Arc<Screen> {
	type Made = parking_lot::Mutex<FxHashMap<(u32, Gamut), Arc<Screen>>>;
	static MADE: LazyLock<Made> = LazyLock::new(Default::default);
	let k = (peak.to_bits(), g);
	if let Some(s) = MADE.lock().get(&k) {
		return s.clone();
	}
	let s = Arc::new(Screen::new(peak as f64, g));
	MADE.lock().insert(k, s.clone());
	s
}
