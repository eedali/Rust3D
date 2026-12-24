//! Curves: splines become lines of points with a frame, lines become surfaces.
use glam::{Mat4, Vec3};
use r3d_core::{Curve, CurveHandle, DataRef, Document, Id, Object, Spline, SplineKind};

pub mod edit;
pub mod fit;
pub mod solid;
pub mod surface;
pub mod text;

/// A spline cut into points.
#[derive(Clone, Debug, Default)]
pub struct Line {
	pub p: Vec<Vec3>,
	pub tilt: Vec<f32>,
	pub radius: Vec<f32>,
	/// place on the spline: control point and share of the way to the next
	pub at: Vec<f32>,
	pub cyclic: bool,
	pub smooth: bool,
	pub material: i32,
	/// made of straight pieces: corners stay corners
	pub straight: bool,
}
/// Directions along a line: forward, to the right (`n`) and up (`b`).
#[derive(Clone, Debug, Default)]
pub struct Frames {
	pub t: Vec<Vec3>,
	pub n: Vec<Vec3>,
	pub b: Vec<Vec3>,
	/// length up to every point
	pub len: Vec<f32>,
	pub total: f32,
}

/// Put automatic, vector and aligned handles where they belong.
pub fn fix_handles(s: &mut Spline) {
	s.fix_handles();
}

pub fn bezier(a: Vec3, b: Vec3, c: Vec3, d: Vec3, t: f32) -> Vec3 {
	let s = 1.0 - t;
	a * (s * s * s) + b * (3.0 * s * s * t) + c * (3.0 * s * t * t) + d * (t * t * t)
}

/// Knots of a spline. A closed one runs on over its first points.
pub struct Knots {
	pub at: Vec<f32>,
	/// points that pull at every place
	pub k: usize,
	/// control points with the repeated ones
	pub m: usize,
	/// pieces between different knots, each as long as 1
	pub parts: usize,
}
impl Knots {
	/// `ends`: the spline reaches its first and last point. `bezier`: pieces of `order` points that share their ends.
	/// None: closed, but not a whole number of such pieces; the points stay as they are then.
	pub fn new(n: usize, order: usize, cyclic: bool, ends: bool, bezier: bool) -> Option<Knots> {
		let k = order.max(2).min(n);
		if bezier && cyclic && !n.is_multiple_of(k - 1) {
			return None;
		}
		let m = match (cyclic, ends, bezier) { (false, ..) => n, (_, true, _) => n + 1, (.., true) => n + (k - 1).min(2), _ => n + k - 1 };
		let at: Vec<f32> = if bezier {
			let first = if ends { k } else { k.min(2) };
			(0..m + k).map(|i| if i < first { 0.0 } else { ((i - first) / (k - 1) + 1) as f32 }).collect()
		} else if ends {
			(0..m + k).map(|i| (i as f32 - k as f32 + 1.0).clamp(0.0, (m - k + 1) as f32)).collect()
		} else {
			(0..m + k).map(|i| i as f32).collect()
		};
		let parts = (at[m] - at[k - 1]) as usize;
		(parts > 0).then_some(Knots { at, k, m, parts })
	}
	/// The first point that counts at `share` of the way, and the weights of `k` points from there on.
	pub fn weights(&self, share: f32, out: &mut [f32]) -> usize {
		let (a, b) = (self.at[self.k - 1], self.at[self.m]);
		let u = a + (b - a) * share;
		let span = (self.k - 1..self.m).rev().find(|&j| self.at[j] <= u && self.at[j] < self.at[j + 1]).unwrap_or(self.k - 1);
		basis(&self.at, self.k, span, u, out);
		span + 1 - self.k
	}
}
/// The basis functions that are not zero at `u` (Cox, de Boor).
fn basis(knot: &[f32], k: usize, span: usize, u: f32, out: &mut [f32]) {
	out[0] = 1.0;
	for d in 1..k {
		let mut saved = 0.0;
		for r in 0..d {
			let (hi, lo) = (knot[span + r + 1], knot[span + 1 + r - d]);
			let w = if hi > lo { out[r] / (hi - lo) } else { 0.0 };
			out[r] = saved + (hi - u) * w;
			saved = (u - lo) * w;
		}
		out[d] = saved;
	}
}

/// Cut a spline into points. `res`: steps from one control point to the next instead of its own.
pub fn line(s: &Spline, res: Option<i32>) -> Line {
	let n = s.points.len();
	let res = res.unwrap_or(s.resolution).clamp(1, 1024) as usize;
	let mut l = Line { cyclic: s.cyclic && n > 1, smooth: s.smooth, material: s.material, straight: s.kind == SplineKind::Poly, ..Default::default() };
	let q = &s.points;
	let mut put = |p: Vec3, tilt: f32, radius: f32, at: f32| {
		l.p.push(p);
		l.tilt.push(tilt);
		l.radius.push(radius);
		l.at.push(at);
	};
	match s.kind {
		SplineKind::Nurbs if n > 1 => {
			let Some(kn) = Knots::new(n, s.order.max(2) as usize, s.cyclic, s.endpoint, s.bezier) else {
				q.iter().enumerate().for_each(|(i, c)| put(c.co, c.tilt, c.radius, i as f32));
				return l;
			};
			let steps = res * kn.parts;
			let mut w = vec![0.0; kn.k];
			for i in 0..if s.cyclic { steps } else { steps + 1 } {
				let first = kn.weights(i as f32 / steps as f32, &mut w);
				let (mut p, mut tilt, mut r, mut sum) = (Vec3::ZERO, 0.0, 0.0, 0.0);
				for (j, w) in w.iter().enumerate() {
					let c = &q[(first + j) % n];
					let w = w * c.weight;
					p += c.co * w;
					tilt += c.tilt * w;
					r += c.radius * w;
					sum += w;
				}
				let d = if sum.abs() > 1e-20 { 1.0 / sum } else { 1.0 };
				put(p * d, tilt * d, r * d, i as f32 / steps as f32 * if s.cyclic { n } else { n - 1 } as f32);
			}
		}
		SplineKind::Bezier | SplineKind::CatmullRom if n > 1 => {
			let bez = s.kind == SplineKind::Bezier;
			let segs = if s.cyclic { n } else { n - 1 };
			for i in 0..segs {
				let (a, b) = (&q[i], &q[(i + 1) % n]);
				let (h1, h2) = if bez {
					(a.right, b.left)
				} else {
					let at = |i: isize| if s.cyclic { q[i.rem_euclid(n as isize) as usize].co } else { q[i.clamp(0, n as isize - 1) as usize].co };
					(a.co + (b.co - at(i as isize - 1)) / 6.0, b.co - (at(i as isize + 2) - a.co) / 6.0)
				};
				let flat = bez && a.right_type == CurveHandle::Vector && b.left_type == CurveHandle::Vector;
				let steps = if flat { 1 } else { res };
				for j in 0..steps {
					let t = j as f32 / steps as f32;
					// tilt and radius ease in and out, so that surfaces show no kinks
					let e = t * t * (3.0 - 2.0 * t);
					put(bezier(a.co, h1, h2, b.co, t), a.tilt + (b.tilt - a.tilt) * e, a.radius + (b.radius - a.radius) * e, i as f32 + t);
				}
			}
			if !s.cyclic {
				put(q[n - 1].co, q[n - 1].tilt, q[n - 1].radius, (n - 1) as f32);
			}
		}
		_ => q.iter().enumerate().for_each(|(i, c)| put(c.co, c.tilt, c.radius, i as f32)),
	}
	l
}
pub fn lines(c: &Curve, res: Option<i32>) -> Vec<Line> {
	c.splines.iter().map(|s| line(s, res)).filter(|l| !l.p.is_empty()).collect()
}

fn turn(v: Vec3, axis: Vec3, a: f32) -> Vec3 {
	glam::Quat::from_axis_angle(axis, a) * v
}
/// Frames along a line. `twist`: z_up, minimum or tangent.
pub fn frames(l: &Line, twist: &str, flat: bool) -> Frames {
	let n = l.p.len();
	let mut f = Frames { t: Vec::with_capacity(n), ..Default::default() };
	let dir = |i: usize, j: usize| (l.p[j] - l.p[i]).normalize_or_zero();
	for i in 0..n {
		let a = if i > 0 { dir(i - 1, i) } else if l.cyclic { dir(n - 1, 0) } else { Vec3::ZERO };
		let b = if i + 1 < n { dir(i, i + 1) } else if l.cyclic { dir(n - 1, 0) } else { Vec3::ZERO };
		let last = f.t.last().copied().unwrap_or(Vec3::X);
		f.t.push((a + b).normalize_or(if a != Vec3::ZERO { a } else { b }).normalize_or(last));
	}
	let mut sum = 0.0;
	for i in 0..n {
		f.len.push(sum);
		if i + 1 < n {
			sum += l.p[i].distance(l.p[i + 1]);
		} else if l.cyclic {
			sum += l.p[i].distance(l.p[0]);
		}
	}
	f.total = sum;
	let up = |t: Vec3| {
		let z = Vec3::Z - t * t.z;
		if z.length_squared() > 1e-6 { z.normalize() } else { (Vec3::Y - t * t.y).normalize_or(Vec3::X) }
	};
	if n == 0 {
		return f;
	}
	if flat || twist == "z_up" {
		f.b = f.t.iter().map(|&t| up(t)).collect();
	} else if twist == "tangent" {
		for i in 0..n {
			let (a, b) = (f.t[if i > 0 { i - 1 } else { 0 }], f.t[(i + 1).min(n - 1)]);
			let last = f.b.last().copied().unwrap_or_else(|| up(f.t[i]));
			let across = |v: Vec3| v - f.t[i] * f.t[i].dot(v);
			let b = across(a.cross(b).normalize_or(last)).normalize_or(across(last).normalize_or(up(f.t[i])));
			f.b.push(b);
		}
	} else {
		// as little rotation as possible: double reflection (Wang, Jüttler, Zheng, Liu 2008)
		let mut b = up(f.t[0]);
		let step = |b: Vec3, i: usize, j: usize| {
			let v = l.p[j] - l.p[i];
			let c = v.length_squared();
			if c < 1e-20 {
				return (b - f.t[j] * f.t[j].dot(b)).normalize_or(b);
			}
			let (r, t) = (b - v * (2.0 / c * v.dot(b)), f.t[i] - v * (2.0 / c * v.dot(f.t[i])));
			let w = f.t[j] - t;
			let c = w.length_squared();
			let r = if c < 1e-20 { r } else { r - w * (2.0 / c * w.dot(r)) };
			(r - f.t[j] * f.t[j].dot(r)).normalize_or(b)
		};
		f.b.push(b);
		for i in 1..n {
			b = step(b, i - 1, i);
			f.b.push(b);
		}
		if l.cyclic && sum > 0.0 {
			// what is missing after one round is spread over the way
			let end = step(b, n - 1, 0);
			let (b0, t0) = (f.b[0], f.t[0]);
			let a = end.cross(b0).dot(t0).atan2(end.dot(b0));
			for i in 0..n {
				f.b[i] = turn(f.b[i], f.t[i], a * f.len[i] / sum);
			}
		}
	}
	for i in 0..n {
		if l.tilt[i] != 0.0 {
			f.b[i] = turn(f.b[i], f.t[i], l.tilt[i]);
		}
		f.n.push(f.t[i].cross(f.b[i]));
	}
	f
}

impl Line {
	/// Place at a length along the line: index of the piece and share of it.
	pub fn find(&self, f: &Frames, len: f32) -> (usize, usize, f32) {
		let n = self.p.len();
		if n < 2 {
			return (0, 0, 0.0);
		}
		let i = f.len.partition_point(|x| *x <= len).saturating_sub(1).min(if self.cyclic { n - 1 } else { n - 2 });
		let j = (i + 1) % n;
		let end = if j == 0 { f.total } else { f.len[j] };
		(i, j, ((len - f.len[i]) / (end - f.len[i]).max(1e-20)).clamp(0.0, 1.0))
	}
}

/// Where a curve object leads: matrix (X right, Y forward, Z up) and radius at a length along its longest spline.
pub struct Path {
	pub line: Line,
	pub frames: Frames,
}
impl Path {
	pub fn new(c: &Curve) -> Option<Path> {
		let l = c.splines.iter().map(|s| line(s, None)).filter(|l| l.p.len() > 1).map(|l| { let f = frames(&l, &c.twist_mode, c.flat); (l, f) }).max_by(|a, b| a.1.total.total_cmp(&b.1.total))?;
		Some(Path { line: l.0, frames: l.1 })
	}
	/// Beyond the ends an open path goes straight on.
	pub fn at(&self, len: f32) -> (Mat4, f32) {
		let f = &self.frames;
		let mut len = len;
		if self.line.cyclic {
			len = len.rem_euclid(f.total.max(1e-20));
		}
		let (i, j, s) = self.line.find(f, len);
		let over = if self.line.cyclic { 0.0 } else if len < 0.0 { len } else { (len - f.total).max(0.0) };
		let mix = |v: &[Vec3]| v[i].lerp(v[j], s).normalize_or(v[i]);
		let t = mix(&f.t);
		let b = mix(&f.b);
		let n = t.cross(b).normalize_or(f.n[i]);
		let b = n.cross(t);
		let p = self.line.p[i].lerp(self.line.p[j], s) + t * over;
		(Mat4::from_cols(n.extend(0.0), t.extend(0.0), b.extend(0.0), p.extend(1.0)), self.line.radius[i] + (self.line.radius[j] - self.line.radius[i]) * s)
	}
}

/// The curve an object shows, with its text laid out.
pub fn of_object(doc: &Document, o: Id<Object>) -> Option<Curve> {
	let id = doc.objects.get(o)?.data_id::<Curve>()?;
	Some(ready(doc, doc.curves.get(id)?))
}
/// Text laid out as splines.
pub fn ready(doc: &Document, c: &Curve) -> Curve {
	if c.text.enabled { text::layout(doc, c) } else { c.clone() }
}

/// What the evaluator shows for a curve datablock: register it with `r3d_eval::register_converter(DataKind::Curve, ..)`.
pub fn geometry(doc: &Document, r: DataRef) -> Option<crate::Geometry> {
	let c = ready(doc, doc.curves.get(r.id()?)?);
	let m = solid::mesh(doc, &c);
	Some(crate::Geometry { mesh: (m.faces() > 0).then_some(m), curves: Some(c), ..Default::default() })
}

#[cfg(test)]
mod tests {
	use super::*;
	use r3d_core::CurvePoint;
	fn pts(l: &[[f32; 3]]) -> Vec<CurvePoint> {
		l.iter().map(|&p| CurvePoint { co: p.into(), ..Default::default() }).collect()
	}
	#[test]
	fn four_points_make_a_circle() {
		let mut s = Spline { cyclic: true, points: pts(&[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, -1.0, 0.0]]), ..Default::default() };
		fix_handles(&mut s);
		let l = line(&s, Some(32));
		assert_eq!(l.p.len(), 128);
		assert!(l.p.iter().all(|p| (p.length() - 1.0).abs() < 4e-4), "{:?}", l.p.iter().map(|p| p.length()).fold(0.0, f32::max));
		// the same with rational splines is exact
		let h = std::f32::consts::FRAC_1_SQRT_2;
		let mut s = Spline { kind: SplineKind::Nurbs, order: 3, points: pts(&[[1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]]), ..Default::default() };
		s.points[1].weight = h;
		assert!(line(&s, None).p.iter().all(|p| (p.length() - 1.0).abs() < 1e-6));
		let l = line(&s, None);
		assert!(l.p[0].distance(Vec3::X) < 1e-6 && l.p.last().unwrap().distance(Vec3::Y) < 1e-6);
		// cyclic and unclamped ones hold together
		(s.cyclic, s.endpoint) = (true, false);
		s.points.extend(pts(&[[-1.0, 0.0, 0.0], [0.0, -1.0, 0.0]]));
		let l = line(&s, None);
		let gap = l.p.windows(2).map(|w| w[0].distance(w[1])).fold(0.0, f32::max);
		assert!(l.p[0].distance(*l.p.last().unwrap()) < gap * 1.5);
	}
	/// The pull of every point at every place, as measured in the reference with tools/blend_nurbs.py.
	#[test]
	fn nurbs_as_in_the_reference() {
		let want: std::collections::BTreeMap<String, Vec<Vec<f32>>> = serde_json::from_str(include_str!("../../tests/data/nurbs.json")).unwrap();
		assert!(want.len() > 60);
		for (key, want) in want {
			let f: Vec<&str> = key.split(' ').collect();
			let (n, on) = (f[0].parse::<usize>().unwrap(), |i: usize| &f[2][i..=i] == "1");
			for part in 0..n.div_ceil(3) {
				let points = (0..n).map(|i| CurvePoint { co: if i / 3 == part { Vec3::AXES[i % 3] } else { Vec3::ZERO }, ..Default::default() }).collect();
				let s = Spline { kind: SplineKind::Nurbs, points, order: f[1].parse().unwrap(), cyclic: on(0), endpoint: on(1), bezier: on(2), resolution: 4, ..Default::default() };
				let l = line(&s, None);
				assert_eq!(l.p.len(), want.len(), "{key}");
				for (p, w) in l.p.iter().zip(&want) {
					let w = Vec3::from_array([0, 1, 2].map(|i| w.get(3 * part + i).copied().unwrap_or(0.0)));
					assert!(p.distance(w) < 1e-4, "{key}: {p} instead of {w}");
				}
			}
		}
	}
	#[test]
	fn frames_stand_upright() {
		let mut s = Spline { points: pts(&[[0.0, 0.0, 0.0], [1.0, 2.0, 1.0], [3.0, 1.0, -1.0], [2.0, -2.0, 0.5]]), ..Default::default() };
		for cyclic in [false, true] {
			s.cyclic = cyclic;
			fix_handles(&mut s);
			let l = line(&s, None);
			for mode in ["minimum", "z_up", "tangent"] {
				let f = frames(&l, mode, false);
				for i in 0..l.p.len() {
					assert!(f.t[i].dot(f.b[i]).abs() < 1e-3 && (f.n[i].length() - 1.0).abs() < 1e-3 && f.t[i].cross(f.b[i]).distance(f.n[i]) < 1e-3);
				}
				if mode == "minimum" {
					let k = l.p.len();
					let far = (0..if cyclic { k } else { k - 1 }).map(|i| f.b[i].distance(f.b[(i + 1) % k])).fold(0.0, f32::max);
					assert!(far < 0.5, "{cyclic} {far}");
				}
			}
		}
	}
}
