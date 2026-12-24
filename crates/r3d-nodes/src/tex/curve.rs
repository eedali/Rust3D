//! Drawn curves and colour ramps, as the nodes and brushes use them.
use super::color::{hsl_rgb, hsv_rgb, hue_mix, lerp4, ramp_cubic, rgb_hsl, rgb_hsv};
use super::smoothstep;
use glam::{Vec2, Vec3, Vec4};
use r3d_core::Value;

/// A curve through points, sampled at 257 places over its range.
#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
	pub lo: f32,
	pub hi: f32,
	pub table: [f32; 257],
}
impl Curve {
	/// `points`: `[[x, y], ...]`; a third number of 1 makes a corner, 2 and 3 ask for automatic handles (see `drawn`).
	/// Nothing usable = the straight diagonal.
	pub fn new(points: &Value, lo: f32, hi: f32) -> Self {
		if let Value::List(l) = points
			&& l.iter().any(|v| matches!(v, Value::List(x) if x.get(2).is_some_and(|k| k.f32() > 1.5)))
		{
			return Self::drawn(l, lo, hi);
		}
		let mut p: Vec<(f32, f32, bool)> = Vec::new();
		if let Value::List(l) = points {
			for v in l {
				let n = v.vec3();
				if n.is_finite() && !matches!(v, Value::Float(_) | Value::Int(_)) {
					p.push((n.x, n.y, matches!(v, Value::List(x) if x.len() > 2) && n.z > 0.5));
				}
			}
		}
		if p.is_empty() {
			p = vec![(lo, lo, false), (hi, hi, false)];
		}
		p.sort_by(|a, b| a.0.total_cmp(&b.0));
		p.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-6);
		let n = p.len();
		let slope = |i: usize| (p[i + 1].1 - p[i].1) / (p[i + 1].0 - p[i].0);
		// slopes that never overshoot (Fritsch and Butland 1984), one on each side of a corner
		let mut m = vec![(0.0f32, 0.0f32); n];
		for i in 0..n {
			let l = if i > 0 { Some((slope(i - 1), p[i].0 - p[i - 1].0)) } else { None };
			let r = if i + 1 < n { Some((slope(i), p[i + 1].0 - p[i].0)) } else { None };
			m[i] = match (l, r) {
				(Some(l), Some(r)) if p[i].2 => (l.0, r.0),
				(Some(l), Some(r)) => {
					let k = if l.0 * r.0 <= 0.0 { 0.0 } else { 3.0 * (l.1 + r.1) / ((2.0 * r.1 + l.1) / l.0 + (r.1 + 2.0 * l.1) / r.0) };
					(k, k)
				}
				(Some(x), None) | (None, Some(x)) => (x.0, x.0),
				_ => (0.0, 0.0),
			};
		}
		for i in 0..n {
			// the free ends bend like a parabola, so three points give a round arc
			if n > 2 && !p[i].2 && (i == 0 || i == n - 1) {
				let (s, o) = if i == 0 { (slope(0), m[1].0) } else { (slope(n - 2), m[n - 2].1) };
				let k = (3.0 * s - o) * 0.5;
				let k = if k * s <= 0.0 { 0.0 } else if k.abs() > 3.0 * s.abs() { 3.0 * s } else { k };
				m[i] = (k, k);
			}
		}
		let at = |x: f32| {
			if x <= p[0].0 {
				return p[0].1 + (x - p[0].0) * m[0].1;
			}
			if x >= p[n - 1].0 {
				return p[n - 1].1 + (x - p[n - 1].0) * m[n - 1].0;
			}
			let i = p.partition_point(|q| q.0 <= x) - 1;
			let h = p[i + 1].0 - p[i].0;
			let t = (x - p[i].0) / h;
			let (t2, t3) = (t * t, t * t * t);
			p[i].1 * (2.0 * t3 - 3.0 * t2 + 1.0) + m[i].1 * h * (t3 - 2.0 * t2 + t) + p[i + 1].1 * (3.0 * t2 - 2.0 * t3) + m[i + 1].0 * h * (t3 - t2)
		};
		Curve { lo, hi, table: std::array::from_fn(|i| at(lo + (hi - lo) * i as f32 / 256.0)) }
	}
	/// Bezier curves with automatic handles as other programs draw them: along the sum of both directions, .3904 of
	/// their side long. Kind 3 stays between its neighbours in height. Found by measuring drawn curves.
	fn drawn(l: &[Value], lo: f32, hi: f32) -> Self {
		let mut p: Vec<(Vec2, u8)> = l.iter().filter_map(|v| if let Value::List(x) = v { Some((Vec2::new(x.first()?.f32(), x.get(1)?.f32()), x.get(2).map_or(2, |k| if k.f32() < 0.5 { 2 } else { k.f32().round() as u8 }))) } else { None }).filter(|p| p.0.is_finite()).collect();
		p.sort_by(|a, b| a.0.x.total_cmp(&b.0.x));
		p.dedup_by(|a, b| (a.0.x - b.0.x).abs() < 1e-6);
		let n = p.len();
		if n < 2 {
			let y = p.first().map_or(0.0, |p| p.0.y);
			return Curve { lo, hi, table: [y; 257] };
		}
		const LONG: f32 = 0.390_411_53;
		let mut h: Vec<[Vec2; 2]> = (0..n)
			.map(|i| {
				let (q, kind) = p[i];
				// at the ends straight on
				let a = if i > 0 { p[i - 1].0 } else { q * 2.0 - p[1].0 };
				let b = if i + 1 < n { p[i + 1].0 } else { q * 2.0 - p[n - 2].0 };
				if kind == 1 {
					return [q + (a - q) / 3.0, q + (b - q) / 3.0];
				}
				let (la, lb) = (q.distance(a), q.distance(b));
				let d = ((q - a) / la + (b - q) / lb).normalize_or(Vec2::X);
				let (mut l, mut r) = (q - d * la * LONG, q + d * lb * LONG);
				if kind == 3 && i > 0 && i + 1 < n {
					if (a.y - q.y) * (b.y - q.y) >= 0.0 {
						(l.y, r.y) = (q.y, q.y);
					} else {
						l.y = l.y.clamp(a.y.min(q.y), a.y.max(q.y));
						r.y = r.y.clamp(b.y.min(q.y), b.y.max(q.y));
					}
				}
				[l, r]
			})
			.collect();
		// automatic ends look at the handle of the next point
		if n > 2 {
			for (e, to, side) in [(0, 1, 1), (n - 1, n - 2, 0)] {
				if p[e].1 == 2 {
					let q = p[e].0;
					let mut d = h[to][1 - side] - q;
					d.x = if e == 0 { d.x.max(0.0) } else { d.x.min(0.0) };
					h[e][side] = q + d.normalize_or_zero() * h[e][side].distance(q);
				}
			}
		}
		// each part as a line of 31 pieces
		let mut line: Vec<Vec2> = vec![p[0].0];
		for i in 0..n - 1 {
			let (a, b) = (p[i].0, p[i + 1].0);
			let (mut u, mut v) = (h[i][1] - a, h[i + 1][0] - b);
			// handles that overlap would turn the curve back
			let (w, both) = (b.x - a.x, u.x.abs() + v.x.abs());
			if both > w {
				(u, v) = (u * w / both, v * w / both);
			}
			for k in 1..=31 {
				let t = k as f32 / 31.0;
				let s = 1.0 - t;
				line.push(a * s * s * s + (a + u) * 3.0 * s * s * t + (b + v) * 3.0 * s * t * t + b * t * t * t);
			}
		}
		let steep = |d: Vec2| if d.x.abs() > 1e-6 { d.y / d.x } else { d.y.signum() * 1e4 };
		let (first, last) = (p[0].0, p[n - 1].0);
		let (s0, s1) = (steep(h[0][1] - first), steep(last - h[n - 1][0]));
		let at = |x: f32| {
			if x <= first.x {
				return first.y + (x - first.x) * s0;
			}
			if x >= last.x {
				return last.y + (x - last.x) * s1;
			}
			let i = line.partition_point(|q| q.x <= x).clamp(1, line.len() - 1);
			let (a, b) = (line[i - 1], line[i]);
			a.y + (b.y - a.y) * ((x - a.x) / (b.x - a.x).max(1e-9)).clamp(0.0, 1.0)
		};
		let mut table: [f32; 257] = std::array::from_fn(|i| at(lo + (hi - lo) * i as f32 / 256.0));
		// what lies beyond goes on along the handle, not along the last piece: a hair moved is enough
		let step = (hi - lo) / 256.0;
		for (i, y) in [(1, table[0] + s0 * step), (255, table[256] - s1 * step)] {
			if (table[i] - y).abs() < 0.004 {
				table[i] = y;
			}
		}
		Curve { lo, hi, table }
	}
	pub fn at(&self, x: f32, extend: bool) -> f32 {
		let t = (x - self.lo) / (self.hi - self.lo) * 256.0;
		let i = t.clamp(0.0, 255.999) as usize;
		let f = t - i as f32;
		super::mix(self.table[i], self.table[i + 1], if extend { f } else { f.clamp(0.0, 1.0) })
	}
}

/// A stop of a colour ramp as a value.
pub fn stop(pos: f64, c: [f64; 4]) -> Value {
	Value::List([pos, c[0], c[1], c[2], c[3]].map(Value::Float).to_vec())
}
#[derive(Clone, Debug, PartialEq)]
pub struct Ramp {
	pub stops: Vec<(f32, Vec4)>,
	/// 0 linear, 1 ease, 2 constant, 3 cardinal, 4 B-spline
	pub interpolation: u32,
	/// 0 RGB, 1 HSV, 2 HSL
	pub mode: u32,
	/// way round the colour wheel, see `hue_mix`
	pub hue: u32,
}
impl Ramp {
	pub fn new(stops: &Value, interpolation: &str, mode: &str, hue: &str) -> Self {
		let mut s = Vec::new();
		if let Value::List(l) = stops {
			for v in l {
				if let Value::List(n) = v {
					let g = |i: usize| n.get(i).map(Value::f32);
					let r = g(1).unwrap_or(0.0);
					s.push((g(0).unwrap_or(0.0), Vec4::new(r, g(2).unwrap_or(r), g(3).unwrap_or(r), g(4).unwrap_or(1.0))));
				}
			}
		}
		s.sort_by(|a, b| a.0.total_cmp(&b.0));
		let find = |l: &[&str], x: &str| l.iter().position(|k| *k == x).unwrap_or(0) as u32;
		Ramp { stops: s, interpolation: find(&["linear", "ease", "constant", "cardinal", "b_spline"], interpolation), mode: find(&["rgb", "hsv", "hsl"], mode), hue: find(&["near", "far", "cw", "ccw"], hue) }
	}
	pub fn at(&self, x: f32) -> Vec4 {
		let s = &self.stops;
		let Some(first) = s.first() else { return Vec4::W };
		let mut v = first.1;
		let simple = self.mode == 0 && self.interpolation < 3;
		for i in 1..s.len() {
			let (a, b) = (s[i - 1], s[i]);
			let t = ((x - a.0) / (b.0 - a.0).max(1e-7)).clamp(0.0, 1.0);
			if self.interpolation == 2 {
				if x >= b.0 {
					v = b.1;
				}
			} else if simple {
				v = lerp4(v, b.1, if self.interpolation == 1 { smoothstep(0.0, 1.0, t) } else { t });
			} else if x > a.0 {
				v = if self.interpolation >= 3 {
					let g = |k: isize| s[k.clamp(0, s.len() as isize - 1) as usize].1;
					let i = i as isize;
					ramp_cubic(g(i - 2), g(i - 1), g(i), g(i + 1), t, self.interpolation == 4)
				} else {
					let (to, back): (fn(Vec3) -> Vec3, fn(Vec3) -> Vec3) = if self.mode == 1 { (rgb_hsv, hsv_rgb) } else { (rgb_hsl, hsl_rgb) };
					let (p, q) = (to(a.1.truncate()), to(b.1.truncate()));
					let h = Vec3::new(hue_mix(p.x, q.x, t, self.hue), super::mix(p.y, q.y, t), super::mix(p.z, q.z, t));
					back(h).extend(super::mix(a.1.w, b.1.w, t))
				};
			}
		}
		v
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Numbers read from curves drawn in the reference.
	#[test]
	fn automatic_handles_draw_the_same_curve() {
		type Case = (&'static [(f64, f64, i32)], [f32; 8]);
		let cases: [Case; 6] = [
			(&[(0.0, 0.0, 2), (0.4, 0.8, 2), (1.0, 1.0, 2)], [0.24632, 0.5507, 0.71601, 0.83074, 0.90882, 0.95481, 0.97961, 0.99412]),
			(&[(0.0, 0.0, 3), (0.4, 0.8, 3), (1.0, 1.0, 3)], [0.14394, 0.49588, 0.70999, 0.82992, 0.89787, 0.93246, 0.95474, 0.98144]),
			(&[(0.0, 0.0, 2), (0.2, 0.9, 2), (0.3, 0.1, 2), (1.0, 1.0, 2)], [0.72707, 0.89914, 0.097159, 0.086448, 0.1241, 0.2283, 0.43021, 0.77346]),
			(&[(0.0, 0.1451, 1), (0.5189, 0.6738, 3), (0.648, 0.06644, 2), (0.7009, 0.9135, 3), (1.0, 0.635, 1)], [0.2211, 0.424, 0.58848, 0.66238, 0.53972, 0.81358, 0.8704, 0.70991]),
			(&[(0.0, 0.5827, 3), (0.5462, 0.3214, 1), (0.6065, 0.03557, 2), (1.0, 0.8349, 1)], [0.55277, 0.49299, 0.43321, 0.37343, 0.14931, 0.04506, 0.18117, 0.63234]),
			(&[(0.0, 0.5653, 2), (0.05127, 0.9906, 1), (0.1417, 0.403, 1), (0.928, 0.901, 2), (1.0, 0.654, 1)], [0.91762, 0.4355, 0.55293, 0.69093, 0.81459, 0.89584, 0.92297, 0.89556]),
		];
		for (points, want) in cases {
			let v = Value::List(points.iter().map(|p| Value::List(vec![p.0.into(), p.1.into(), Value::Int(p.2 as i64)])).collect());
			let c = Curve::new(&v, 0.0, 1.0);
			for (i, w) in want.iter().enumerate() {
				let x = (8 + 16 * i) as f32 / 128.0;
				assert!((c.at(x, true) - w).abs() < 1e-3, "{points:?} at {x}: {} not {w}", c.at(x, true));
			}
		}
	}
}
