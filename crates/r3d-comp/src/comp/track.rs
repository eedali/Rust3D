//! Points followed through the frames of a film, and what their way says about the camera: a shift, a turn and a scale.
//! Lucas and Kanade, "An Iterative Image Registration Technique with an Application to Stereo Vision", 1981, from coarse
//! to fine as in Bouguet, "Pyramidal Implementation of the Lucas Kanade Feature Tracker", 2000; what is worth following
//! and whether it is still the same thing as in the beginning: Shi and Tomasi, "Good Features to Track", 1994.
use glam::{DMat3, DVec2, Vec2};
use rayon::prelude::*;

/// A grey picture, top row first.
#[derive(Clone)]
pub struct Grey {
	pub w: usize,
	pub h: usize,
	pub v: Vec<f32>,
}
impl Grey {
	/// Brightness on the curve of a screen: dark places count as much as light ones.
	pub fn of(px: &[[f32; 4]], w: usize, h: usize) -> Grey {
		Grey { w, h, v: px.par_iter().map(|p| (p[0] * 0.2126 + p[1] * 0.7152 + p[2] * 0.0722).clamp(0.0, 4.0).sqrt()).collect() }
	}
	fn px(&self, x: i32, y: i32) -> f32 {
		self.v[y.clamp(0, self.h as i32 - 1) as usize * self.w + x.clamp(0, self.w as i32 - 1) as usize]
	}
	/// Between the pixels; the middle of the first one is at 0.5.
	fn at(&self, p: Vec2) -> f32 {
		let p = p - 0.5;
		let (i, f) = (p.floor(), p - p.floor());
		let (x, y) = (i.x as i32, i.y as i32);
		let (a, b) = (self.px(x, y) * (1.0 - f.x) + self.px(x + 1, y) * f.x, self.px(x, y + 1) * (1.0 - f.x) + self.px(x + 1, y + 1) * f.x);
		a * (1.0 - f.y) + b * f.y
	}
	fn slope(&self, p: Vec2) -> Vec2 {
		Vec2::new(self.at(p + Vec2::X) - self.at(p - Vec2::X), self.at(p + Vec2::Y) - self.at(p - Vec2::Y)) * 0.5
	}
	fn half(&self) -> Grey {
		let (w, h) = (self.w.div_ceil(2), self.h.div_ceil(2));
		// 1 3 3 1 in both directions
		let k = [0.125, 0.375, 0.375, 0.125];
		let row: Vec<f32> = (0..self.h as i32).into_par_iter().flat_map_iter(|y| (0..w as i32).map(move |x| (0..4).map(|i| self.px(x * 2 - 1 + i, y) * k[i as usize]).sum::<f32>())).collect();
		let t = Grey { w, h: self.h, v: row };
		Grey { w, h, v: (0..h as i32).into_par_iter().flat_map_iter(|y| { let t = &t; (0..w as i32).map(move |x| (0..4).map(|i| t.px(x, y * 2 - 1 + i) * k[i as usize]).sum::<f32>()) }).collect() }
	}
}
/// A picture and its smaller versions.
pub struct Levels(Vec<Grey>);
impl Levels {
	pub fn new(g: Grey, reach: f32) -> Levels {
		let mut l = vec![g];
		// at the smallest one the way is a pixel or two
		while l.len() < 7 && reach / (1 << l.len()) as f32 > 1.0 && l.last().unwrap().w.min(l.last().unwrap().h) > 48 {
			l.push(l.last().unwrap().half());
		}
		Levels(l)
	}
	/// The picture itself.
	pub fn sharp(&self) -> &Grey {
		&self.0[0]
	}
}

/// What lies round a point, in a picture and at a level.
struct Patch {
	at: Vec<Vec2>,
	v: Vec<f32>,
	g: Vec<Vec2>,
}
impl Patch {
	fn new(g: &Grey, p: Vec2, r: i32) -> Patch {
		let at: Vec<Vec2> = (-r..=r).flat_map(|y| (-r..=r).map(move |x| Vec2::new(x as f32, y as f32))).collect();
		Patch { v: at.iter().map(|o| g.at(p + *o)).collect(), g: at.iter().map(|o| g.slope(p + *o)).collect(), at }
	}
}
/// How much two patches are alike whatever their brightness and contrast: 1 is the same.
fn alike(a: &[f32], b: &[f32]) -> f32 {
	let n = a.len() as f32;
	let (ma, mb) = (a.iter().sum::<f32>() / n, b.iter().sum::<f32>() / n);
	let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
	for (a, b) in a.iter().zip(b) {
		ab += (a - ma) * (b - mb);
		aa += (a - ma).powi(2);
		bb += (b - mb).powi(2);
	}
	if aa * bb > 0.0 { ab / (aa * bb).sqrt() } else { 0.0 }
}
/// Solve a small symmetric system; None when it says nothing.
fn solve<const N: usize>(mut a: [[f64; N]; N], mut b: [f64; N]) -> Option<[f64; N]> {
	for i in 0..N {
		let k = (i..N).max_by(|x, y| a[*x][i].abs().total_cmp(&a[*y][i].abs()))?;
		a.swap(i, k);
		b.swap(i, k);
		if a[i][i].abs() < 1e-12 {
			return None;
		}
		for j in i + 1..N {
			let f = a[j][i] / a[i][i];
			let row = a[i];
			(i..N).for_each(|c| a[j][c] -= f * row[c]);
			b[j] -= f * b[i];
		}
	}
	for i in (0..N).rev() {
		b[i] = (b[i] - (i + 1..N).map(|c| a[i][c] * b[c]).sum::<f64>()) / a[i][i];
	}
	Some(b)
}
/// The shift from one frame to the next, from the smallest picture to the largest. `guess` is where the point may be.
fn step(a: &Levels, b: &Levels, p: Vec2, guess: Vec2, r: i32) -> Vec2 {
	let mut d = (guess - p) / (1 << a.0.len()) as f32;
	for l in (0..a.0.len()).rev() {
		let k = (1 << l) as f32;
		d *= 2.0;
		let (ga, gb) = (&a.0[l], &b.0[l]);
		let c = Patch::new(ga, p / k, r);
		for _ in 0..12 {
			let (mut m, mut v) = ([[0.0f64; 3]; 3], [0.0f64; 3]);
			for i in 0..c.at.len() {
				// brightness may go up or down
				let j = [c.g[i].x as f64, c.g[i].y as f64, 1.0];
				let e = (gb.at(p / k + d + c.at[i]) - c.v[i]) as f64;
				for x in 0..3 {
					(0..3).for_each(|y| m[x][y] += j[x] * j[y]);
					v[x] += j[x] * e;
				}
			}
			let Some(s) = solve(m, v) else { break };
			let s = Vec2::new(s[0] as f32, s[1] as f32).clamp_length_max(r as f32);
			d -= s;
			if s.length_squared() < 1e-6 {
				break;
			}
		}
	}
	p + d
}

/// A point on its way.
pub struct Point {
	pub at: Vec2,
	/// how it looked when it was seen first, and what the surface round it has done since: a turned, stretched picture
	first: Patch,
	form: [f32; 4],
	speed: Vec2,
	r: i32,
}
/// Below this a point is not what it was.
const LOST: f32 = 0.75;
impl Point {
	pub fn new(g: &Levels, at: Vec2, r: i32) -> Point {
		Point { at, first: Patch::new(&g.0[0], at, r), form: [1.0, 0.0, 0.0, 1.0], speed: Vec2::ZERO, r }
	}
	/// Where it is in the next frame; None: it went out of the picture, behind something, or cannot be told from its surroundings.
	pub fn go(&mut self, a: &Levels, b: &Levels) -> Option<Vec2> {
		let g = &b.0[0];
		let near = step(a, b, self.at, self.at + self.speed, self.r);
		if !near.is_finite() || near.x < 0.0 || near.y < 0.0 || near.x > g.w as f32 || near.y > g.h as f32 {
			return None;
		}
		// errors of single steps add up, so it is put where it looks most like the first time
		let (mut f, mut q) = (self.form, near);
		let c = &self.first;
		let seen = |f: &[f32; 4], q: Vec2| -> Vec<f32> { c.at.iter().map(|o| g.at(q + Vec2::new(f[0] * o.x + f[1] * o.y, f[2] * o.x + f[3] * o.y))).collect() };
		for _ in 0..20 {
			let (mut m, mut v) = ([[0.0f64; 8]; 8], [0.0f64; 8]);
			for i in 0..c.at.len() {
				let o = c.at[i];
				let x = q + Vec2::new(f[0] * o.x + f[1] * o.y, f[2] * o.x + f[3] * o.y);
				let s = g.slope(x);
				let j = [s.x, s.y, s.x * o.x, s.x * o.y, s.y * o.x, s.y * o.y, -c.v[i], -1.0].map(|v| v as f64);
				let e = g.at(x) as f64;
				for a in 0..8 {
					(0..8).for_each(|b| m[a][b] += j[a] * j[b]);
					v[a] -= j[a] * e;
				}
			}
			// (what the surface does stays small where little is to be seen of it)
			(2..6).for_each(|i| m[i][i] += 1e-3 * m[i][i] + 1e-6);
			let Some(s) = solve(m, v) else { break };
			q += Vec2::new(s[0] as f32, s[1] as f32);
			(0..4).for_each(|i| f[i] += s[i + 2] as f32);
			if (s[0] * s[0] + s[1] * s[1]) < 1e-7 {
				break;
			}
		}
		let whole = f[0] * f[3] - f[1] * f[2];
		let next = if q.is_finite() && q.distance(near) < 2.5 && (0.2..5.0).contains(&whole) && alike(&c.v, &seen(&f, q)) > LOST {
			self.form = f;
			q
		} else {
			// it looks different by now: this is how it looks from here on, when at least the last step is sure
			let now = Patch::new(g, near, self.r);
			if alike(&Patch::new(&a.0[0], self.at, self.r).v, &now.v) < LOST {
				return None;
			}
			(self.first, self.form) = (now, [1.0, 0.0, 0.0, 1.0]);
			near
		};
		self.speed = next - self.at;
		self.at = next;
		Some(next)
	}
}
/// Places that can be told from their surroundings in every direction, the best ones first and not close to each other.
pub fn corners(g: &Grey, count: usize, r: i32) -> Vec<Vec2> {
	let (w, h) = (g.w as i32, g.h as i32);
	let edge = r + 2;
	if w <= edge * 2 || h <= edge * 2 {
		return Vec::new();
	}
	let jump = ((w * h) as f32 / 250_000.0).sqrt().ceil().max(1.0) as i32;
	let mut l: Vec<(f32, Vec2)> = (edge..h - edge)
		.into_par_iter()
		.step_by(jump as usize)
		.flat_map_iter(|y| {
			(edge..w - edge).step_by(jump as usize).map(move |x| {
				let (mut a, mut b, mut c) = (0.0, 0.0, 0.0);
				for j in (-r..=r).step_by(2) {
					for i in (-r..=r).step_by(2) {
						let (dx, dy) = (g.px(x + i + 1, y + j) - g.px(x + i - 1, y + j), g.px(x + i, y + j + 1) - g.px(x + i, y + j - 1));
						(a, b, c) = (a + dx * dx, b + dx * dy, c + dy * dy);
					}
				}
				// the smaller one of the two directions
				((a + c) * 0.5 - (((a - c) * 0.5).powi(2) + b * b).sqrt(), Vec2::new(x as f32 + 0.5, y as f32 + 0.5))
			})
		})
		.collect();
	l.par_sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
	let least = l.first().map_or(0.0, |b| b.0 * 0.01).max(1e-4);
	let apart = ((w * h) as f32 / count.max(1) as f32).sqrt() * 0.6;
	let mut out: Vec<Vec2> = Vec::new();
	for (s, p) in l {
		if s < least || out.len() >= count {
			break;
		}
		if out.iter().all(|q| q.distance(p) > apart) {
			out.push(p);
		}
	}
	out
}

/// The shift, turn and scale that lead from some points to others, by least squares (Umeyama 1991). Points that go their own
/// way count less and less.
pub fn similarity(from: &[DVec2], to: &[DVec2]) -> DMat3 {
	let n = from.len().min(to.len());
	let mut w = vec![1.0; n];
	let mut m = DMat3::IDENTITY;
	for _ in 0..if n > 2 { 12 } else { 1 } {
		let all: f64 = w.iter().sum();
		if all <= 0.0 {
			break;
		}
		let mean = |l: &[DVec2]| l.iter().zip(&w).map(|(p, w)| *p * *w).sum::<DVec2>() / all;
		let (a, b) = (mean(from), mean(to));
		let (mut re, mut im, mut size) = (0.0, 0.0, 0.0);
		for i in 0..n {
			let (p, q) = (from[i] - a, to[i] - b);
			re += w[i] * p.dot(q);
			im += w[i] * p.perp_dot(q);
			size += w[i] * p.length_squared();
		}
		let k = if size > 1e-12 { DVec2::new(re, im) / size } else { DVec2::X };
		let turn = DMat3::from_cols(DVec2::new(k.x, k.y).extend(0.0), DVec2::new(-k.y, k.x).extend(0.0), glam::DVec3::Z);
		m = DMat3::from_translation(b) * turn * DMat3::from_translation(-a);
		// (Tukey's weights round the median)
		let off: Vec<f64> = (0..n).map(|i| m.transform_point2(from[i]).distance(to[i])).collect();
		let mut s = off.clone();
		s.sort_by(f64::total_cmp);
		let c = (s.get(n / 2).copied().unwrap_or(0.0) * 6.0).max(1e-6);
		w = off.iter().map(|e| (1.0 - (e / c).powi(2)).max(0.0).powi(2)).collect();
	}
	m
}

#[cfg(test)]
mod tests {
	use super::*;
	/// A surface with something everywhere, seen through a turn, a scale and a shift.
	fn scene(w: usize, h: usize, m: DMat3, light: f32) -> Grey {
		let b = m.inverse();
		let f = |x: f64, y: f64| {
			let q = b.transform_point2(DVec2::new(x, y)) - DVec2::new(w as f64, h as f64) * 0.5;
			let s = |a: f64, b: f64, c: f64| ((q.x * a + q.y * b + c).sin() * (q.y * a - q.x * b + c * 1.7).cos()) as f32;
			0.9 + 0.22 * s(0.21, 0.07, 0.4) + 0.2 * s(0.09, -0.13, 2.0) + 0.16 * s(0.33, 0.29, 5.0) + 0.2 * s(0.031, 0.043, 1.0)
		};
		Grey { w, h, v: (0..w * h).map(|i| f((i % w) as f64 + 0.5, (i / w) as f64 + 0.5) * light).collect() }
	}
	fn way(t: f64) -> DMat3 {
		let mid = DMat3::from_translation(DVec2::new(160.0, 90.0));
		mid * DMat3::from_translation(DVec2::new(t * 5.3, (t * 0.7).sin() * 9.0)) * DMat3::from_angle(t * 0.02) * DMat3::from_scale(DVec2::splat(1.0 + t * 0.012)) * mid.inverse()
	}
	#[test]
	fn follows_what_moves() {
		let first = scene(320, 180, way(0.0), 1.0);
		let start = corners(&first, 12, 10);
		assert!(start.len() >= 8, "{}", start.len());
		assert!(start.iter().enumerate().all(|(i, a)| start[..i].iter().all(|b| a.distance(*b) > 30.0)));
		let mut now = Levels::new(first, 24.0);
		let mut l: Vec<Option<Point>> = start.iter().map(|p| Some(Point::new(&now, *p, 10))).collect();
		let mut worst = 0.0f64;
		for t in 1..=12 {
			// the light goes down on the way
			let next = Levels::new(scene(320, 180, way(t as f64), 1.0 - t as f32 * 0.02), 24.0);
			for (p, s) in l.iter_mut().zip(&start) {
				let real = way(t as f64).transform_point2(s.as_dvec2());
				let inside = real.x > 0.0 && real.y > 0.0 && real.x < 320.0 && real.y < 180.0;
				let Some(q) = p else { continue };
				match q.go(&now, &next) {
					Some(v) => if real.cmpgt(DVec2::splat(8.0)).all() && real.cmplt(DVec2::new(312.0, 172.0)).all() { worst = worst.max(v.as_dvec2().distance(real)) },
					None => {
						assert!(!inside || real.x < 14.0 || real.y < 14.0 || real.x > 306.0 || real.y > 166.0, "{t}: lost at {real}");
						*p = None;
					}
				}
			}
			now = next;
		}
		println!("{worst} pixels off at most, {} of {} left", l.iter().flatten().count(), l.len());
		assert!(worst < 0.15, "{worst}");
		assert!(l.iter().flatten().count() >= 5);
		let (a, b): (Vec<DVec2>, Vec<DVec2>) = l.iter().zip(&start).filter_map(|(p, s)| Some((s.as_dvec2(), p.as_ref()?.at.as_dvec2()))).unzip();
		let m = similarity(&a, &b);
		assert!(m.abs_diff_eq(way(12.0), 0.25), "{m} {}", way(12.0));
	}
	#[test]
	fn a_new_picture_is_noticed() {
		let a = Levels::new(scene(320, 180, way(0.0), 1.0), 24.0);
		let b = Levels::new(scene(320, 180, DMat3::from_translation(DVec2::new(3000.0, 700.0)) * DMat3::from_angle(1.0), 1.0), 24.0);
		let l = corners(&a.0[0], 10, 10);
		let left = l.iter().filter(|p| Point::new(&a, **p, 10).go(&a, &b).is_some()).count();
		assert!(left * 4 <= l.len(), "{left} of {}", l.len());
	}
	#[test]
	fn some_go_their_own_way() {
		let from: Vec<DVec2> = (0..20).map(|i| DVec2::new((i * 37 % 100) as f64, (i * 61 % 90) as f64)).collect();
		let m = way(7.0);
		let to: Vec<DVec2> = from.iter().enumerate().map(|(i, p)| m.transform_point2(*p) + if i % 4 == 0 { DVec2::new(25.0, -13.0) } else { DVec2::new((i as f64).sin(), (i as f64 * 2.0).cos()) * 0.05 }).collect();
		assert!(similarity(&from, &to).abs_diff_eq(m, 0.1));
		// one point says where, two how large as well
		assert!(similarity(&from[..1], &to[1..2]).abs_diff_eq(DMat3::from_translation(to[1] - from[0]), 1e-9));
		let two = similarity(&[DVec2::ZERO, DVec2::X], &[DVec2::ONE, DVec2::new(1.0, 3.0)]);
		assert!(two.transform_point2(DVec2::new(2.0, 0.0)).abs_diff_eq(DVec2::new(1.0, 5.0), 1e-9));
	}
}
