//! Curves as paths: places along them by arc length, with a frame that does not spin.
use glam::{Mat3, Mat4, Quat, Vec3};
use parking_lot::Mutex;
use r3d_core::{Curve, Document, Id, Spline, SplineKind};
use r3d_geom::curve::Knots;
use rustc_hash::FxHashMap;
use std::sync::{Arc, LazyLock};

pub struct Path {
	pts: Vec<Vec3>,
	tan: Vec<Vec3>,
	/// unit vector across the curve, turned by the tilt
	up: Vec<Vec3>,
	/// length up to every point
	len: Vec<f32>,
	radius: Vec<f32>,
	tilt: Vec<f32>,
	pub cyclic: bool,
	pub bounds: (Vec3, Vec3),
}
#[derive(Clone, Copy, Debug)]
pub struct Place {
	pub p: Vec3,
	pub tangent: Vec3,
	pub up: Vec3,
	pub radius: f32,
	pub tilt: f32,
}
impl Place {
	/// Position and turn with `forward` along the curve and `up` away from it: 0 to 2 are x, y, z.
	pub fn frame(&self, forward: usize, back: bool, up: usize) -> Mat4 {
		let f = if back { -self.tangent } else { self.tangent };
		let u = (self.up - f * f.dot(self.up)).normalize_or(f.any_orthonormal_vector());
		let up = if up == forward { (forward + 1) % 3 } else { up };
		let mut c = [Vec3::ZERO; 3];
		c[forward] = f;
		c[up] = u;
		let k = 3 - forward - up;
		c[k] = c[(k + 1) % 3].cross(c[(k + 2) % 3]);
		Mat4::from_translation(self.p) * Mat4::from_mat3(Mat3::from_cols(c[0], c[1], c[2]))
	}
}

struct P {
	p: Vec3,
	/// which way the curve leaves or arrives, where that is known (zero if not)
	dir: Vec3,
	tilt: f32,
	radius: f32,
}
fn bezier(s: &Spline, out: &mut Vec<P>) {
	let n = s.points.len();
	// worked out here, so that a curve made by hand does not need them
	let mut s = s.clone();
	s.fix_handles();
	let co = |i: usize| s.points[i].co;
	let segs = if s.cyclic { n } else { n - 1 };
	let r = s.resolution.clamp(1, 256) as usize;
	for i in 0..segs {
		let j = (i + 1) % n;
		let (a, b, c, d) = (co(i), s.points[i].right, s.points[j].left, co(j));
		for k in 0..r {
			let u = k as f32 / r as f32;
			let v = 1.0 - u;
			let (x, y) = (&s.points[i], &s.points[j]);
			out.push(P { dir: if i == 0 && k == 0 { b - a } else { Vec3::ZERO }, p: a * (v * v * v) + b * (3.0 * v * v * u) + c * (3.0 * v * u * u) + d * (u * u * u), tilt: x.tilt + (y.tilt - x.tilt) * u, radius: x.radius + (y.radius - x.radius) * u });
		}
	}
	let l = &s.points[if s.cyclic { 0 } else { n - 1 }];
	out.push(P { dir: l.co - l.left, p: l.co, tilt: l.tilt, radius: l.radius });
}
fn catmull(s: &Spline, out: &mut Vec<P>) {
	let n = s.points.len();
	let at = |i: isize| &s.points[if s.cyclic { i.rem_euclid(n as isize) as usize } else { i.clamp(0, n as isize - 1) as usize }];
	let segs = if s.cyclic { n } else { n - 1 };
	let r = s.resolution.clamp(1, 256) as usize;
	for i in 0..segs as isize {
		let k = [at(i - 1), at(i), at(i + 1), at(i + 2)];
		for q in 0..r {
			let u = q as f32 / r as f32;
			let w = [-0.5 * u + u * u - 0.5 * u * u * u, 1.0 - 2.5 * u * u + 1.5 * u * u * u, 0.5 * u + 2.0 * u * u - 1.5 * u * u * u, -0.5 * u * u + 0.5 * u * u * u];
			out.push(P { dir: Vec3::ZERO, p: (0..4).map(|j| k[j].co * w[j]).sum(), tilt: k[1].tilt + (k[2].tilt - k[1].tilt) * u, radius: k[1].radius + (k[2].radius - k[1].radius) * u });
		}
	}
	let l = at(segs as isize);
	out.push(P { dir: Vec3::ZERO, p: l.co, tilt: l.tilt, radius: l.radius });
}
fn nurbs(s: &Spline, out: &mut Vec<P>) {
	let n = s.points.len();
	let Some(k) = Knots::new(n, s.order.max(2) as usize, s.cyclic, s.endpoint, s.bezier) else {
		return (0..n + s.cyclic as usize).for_each(|i| out.push(P { dir: Vec3::ZERO, p: s.points[i % n].co, tilt: s.points[i % n].tilt, radius: s.points[i % n].radius }));
	};
	let steps = k.parts * s.resolution.clamp(1, 256) as usize;
	let mut w = vec![0f32; k.k];
	for q in 0..=steps {
		let first = k.weights(q as f32 / steps as f32, &mut w);
		let (mut p, mut t, mut r, mut sum) = (Vec3::ZERO, 0.0, 0.0, 0.0);
		for (i, w) in w.iter().enumerate() {
			let c = &s.points[(first + i) % n];
			let w = w * c.weight;
			p += c.co * w;
			t += c.tilt * w;
			r += c.radius * w;
			sum += w;
		}
		if sum > 0.0 {
			out.push(P { dir: Vec3::ZERO, p: p / sum, tilt: t / sum, radius: r / sum });
		}
	}
}

impl Path {
	/// Path of the first spline that has a length.
	pub fn new(c: &Curve) -> Option<Path> {
		c.splines.iter().find_map(|s| Path::of(s, &c.twist_mode))
	}
	pub fn of(s: &Spline, twist: &str) -> Option<Path> {
		if s.points.len() < 2 {
			return None;
		}
		let mut raw = Vec::new();
		match s.kind {
			SplineKind::Bezier => bezier(s, &mut raw),
			SplineKind::CatmullRom => catmull(s, &mut raw),
			SplineKind::Nurbs => nurbs(s, &mut raw),
			SplineKind::Poly => {
				raw.extend(s.points.iter().map(|p| P { dir: Vec3::ZERO, p: p.co, tilt: p.tilt, radius: p.radius }));
				if s.cyclic {
					raw.push(P { dir: Vec3::ZERO, p: s.points[0].co, tilt: s.points[0].tilt, radius: s.points[0].radius });
				}
			}
		}
		raw.dedup_by(|a, b| a.p.distance_squared(b.p) < 1e-14);
		Self::build(raw, s.cyclic, twist == "z_up")
	}
	/// Straight lines from point to point.
	pub fn poly(p: &[Vec3]) -> Option<Path> {
		Self::build(p.iter().map(|p| P { dir: Vec3::ZERO, p: *p, tilt: 0.0, radius: 1.0 }).collect(), false, false)
	}
	fn build(raw: Vec<P>, cyclic: bool, z_up: bool) -> Option<Path> {
		let n = raw.len();
		if n < 2 {
			return None;
		}
		let pts: Vec<Vec3> = raw.iter().map(|p| p.p).collect();
		let mut len = vec![0.0; n];
		for i in 1..n {
			len[i] = len[i - 1] + pts[i].distance(pts[i - 1]);
		}
		if len[n - 1] <= 1e-9 {
			return None;
		}
		let tan: Vec<Vec3> = (0..n)
			.map(|i| {
				// halfway between the pieces before and after; an end goes where its handle points
				let one = |k: usize| (pts[k + 1] - pts[k]).normalize_or_zero();
				let (a, b) = match i {
					0 if cyclic => (one(n - 2), one(0)),
					0 => (raw[0].dir.normalize_or_zero(), Vec3::ZERO),
					_ if i < n - 1 => (one(i - 1), one(i)),
					_ if cyclic => (one(n - 2), one(0)),
					_ => (raw[n - 1].dir.normalize_or_zero(), Vec3::ZERO),
				};
				(a + b).try_normalize().or_else(|| one(i.min(n - 2)).try_normalize()).unwrap_or(Vec3::Y)
			})
			.collect();
		let side = |t: Vec3| (Vec3::Z - t * t.z).try_normalize().unwrap_or(Vec3::Y);
		let mut up = Vec::with_capacity(n);
		up.push(side(tan[0]));
		for i in 1..n {
			up.push(if z_up && tan[i].z.abs() < 0.9999 {
				side(tan[i])
			} else {
				// double reflection (Wang, Juettler, Zheng, Liu 2008)
				let v = pts[i] - pts[i - 1];
				let c = v.length_squared().max(1e-20);
				let (r, t) = (up[i - 1] - v * (2.0 / c * v.dot(up[i - 1])), tan[i - 1] - v * (2.0 / c * v.dot(tan[i - 1])));
				let w = tan[i] - t;
				let d = w.length_squared();
				let r = if d > 1e-20 { r - w * (2.0 / d * w.dot(r)) } else { r };
				(r - tan[i] * tan[i].dot(r)).normalize_or(side(tan[i]))
			});
		}
		if cyclic && !z_up {
			// spread the turn that is left at the seam
			let a = up[n - 1].cross(up[0]).dot(tan[0]).atan2(up[n - 1].dot(up[0]));
			for i in 0..n {
				up[i] = Quat::from_axis_angle(tan[i], a * len[i] / len[n - 1]) * up[i];
			}
		}
		for i in 0..n {
			if raw[i].tilt != 0.0 {
				up[i] = Quat::from_axis_angle(tan[i], raw[i].tilt) * up[i];
			}
		}
		let bounds = pts.iter().fold((pts[0], pts[0]), |b, p| (b.0.min(*p), b.1.max(*p)));
		Some(Path { up, tan, len, radius: raw.iter().map(|p| p.radius).collect(), tilt: raw.iter().map(|p| p.tilt).collect(), pts, cyclic, bounds })
	}
	/// The same path in another space.
	pub fn moved(&self, m: Mat4) -> Option<Path> {
		Self::build((0..self.pts.len()).map(|i| P { dir: if i == 0 || i == self.pts.len() - 1 { m.transform_vector3(self.tan[i]) } else { Vec3::ZERO }, p: m.transform_point3(self.pts[i]), tilt: self.tilt[i], radius: self.radius[i] }).collect(), self.cyclic, false)
	}
	pub fn length(&self) -> f32 {
		self.len[self.len.len() - 1]
	}
	/// Place at a distance from the start; goes on straight beyond the ends of an open curve.
	pub fn at_length(&self, d: f32) -> Place {
		let n = self.pts.len();
		let total = self.length();
		let d = if self.cyclic { d.rem_euclid(total) } else { d };
		let i = self.len.partition_point(|l| *l <= d).clamp(1, n - 1);
		let (a, b) = (i - 1, i);
		let h = (self.len[b] - self.len[a]).max(1e-12);
		let u = (d - self.len[a]) / h;
		let v = u.clamp(0.0, 1.0);
		let t = self.tan[a].lerp(self.tan[b], v).normalize_or(self.tan[a]);
		let up = self.up[a].lerp(self.up[b], v);
		Place { p: self.pts[a] + (self.pts[b] - self.pts[a]) * u, tangent: t, up: (up - t * t.dot(up)).normalize_or(t.any_orthonormal_vector()), radius: self.radius[a] + (self.radius[b] - self.radius[a]) * v, tilt: self.tilt[a] + (self.tilt[b] - self.tilt[a]) * v }
	}
	/// 0 is the start, 1 the end.
	pub fn at(&self, u: f32) -> Place {
		self.at_length(u * self.length())
	}
	/// Distance along the curve of the point nearest to `p`.
	pub fn nearest(&self, p: Vec3) -> f32 {
		let mut best = (f32::MAX, 0.0);
		for i in 1..self.pts.len() {
			let (a, d) = (self.pts[i - 1], self.pts[i] - self.pts[i - 1]);
			let u = ((p - a).dot(d) / d.length_squared().max(1e-20)).clamp(0.0, 1.0);
			let q = (a + d * u).distance_squared(p);
			if q < best.0 {
				best = (q, self.len[i - 1] + (self.len[i] - self.len[i - 1]) * u);
			}
		}
		best.1
	}
}
type Kept = FxHashMap<(u32, u64), Option<Arc<Path>>>;
static KEPT: LazyLock<Mutex<Kept>> = LazyLock::new(Default::default);
/// Path of a curve datablock, made once per version of it.
pub fn path_of(doc: &Document, id: Id<Curve>) -> Option<Arc<Path>> {
	let s = doc.curves.slot(id)?;
	let k = (id.idx, s.stamp);
	if let Some(p) = KEPT.lock().get(&k) {
		return p.clone();
	}
	let p = Path::new(&s.item).map(Arc::new);
	let mut c = KEPT.lock();
	if c.len() > 512 {
		c.clear();
	}
	c.insert(k, p.clone());
	p
}

#[cfg(test)]
mod tests {
	use super::*;
	use r3d_core::CurvePoint;
	use std::f32::consts::{PI, TAU};
	fn circle(kind: SplineKind, n: usize) -> Spline {
		Spline { kind, cyclic: true, points: (0..n).map(|i| CurvePoint { co: Vec3::new((TAU * i as f32 / n as f32).cos(), (TAU * i as f32 / n as f32).sin(), 0.0), ..Default::default() }).collect(), ..Default::default() }
	}
	#[test]
	fn arc_length_and_frames() {
		for k in [SplineKind::Bezier, SplineKind::CatmullRom, SplineKind::Poly] {
			let p = Path::of(&circle(k, 48), "minimum").unwrap();
			assert!((p.length() - TAU).abs() < 0.02, "{k:?} {}", p.length());
			for i in 0..40 {
				let u = i as f32 / 40.0;
				let f = p.at(u);
				assert!(f.p.distance(Vec3::new((TAU * u).cos(), (TAU * u).sin(), 0.0)) < 0.01, "{k:?} {u} {}", f.p);
				assert!(f.up.dot(Vec3::Z) > 0.999 && f.tangent.dot(f.p).abs() < 0.03);
			}
			assert!((p.nearest(Vec3::new(0.0, 3.0, 0.0)) - PI / 2.0).abs() < 0.01);
		}
		// a clamped quadratic NURBS with the right weights is an exact quarter circle
		let w = [1.0, 0.5f32.sqrt(), 1.0];
		let s = Spline { kind: SplineKind::Nurbs, order: 3, points: [Vec3::X, Vec3::new(1.0, 1.0, 0.0), Vec3::Y].iter().zip(w).map(|(p, w)| CurvePoint { co: *p, weight: w, ..Default::default() }).collect(), ..Default::default() };
		let p = Path::of(&s, "minimum").unwrap();
		// a line of 12 pieces, as it is drawn
		assert!((p.length() - PI / 2.0).abs() < 2e-3 && (0..=10).all(|i| (p.at(i as f32 / 10.0).p.length() - 1.0).abs() < 3e-3));
		let f = p.at(0.3).frame(1, false, 2);
		assert!((f.determinant() - 1.0).abs() < 1e-5 && f.y_axis.truncate().dot(p.at(0.3).tangent) > 0.9999);
	}
}
