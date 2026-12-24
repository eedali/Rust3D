//! A brush over a surface: carries the points of a stroke to dabs, with all their mirrored copies, and knows how strong
//! a dab is at a place. Sculpting, painting and weights use the same one.
use crate::shape::{self, Hit, Shape};
use crate::stroke::{Falloff, Mapping, Method, Path, Place, Profile, Tip, Way, copies, random};
use anyhow::Result;
use glam::{Mat3, Vec2, Vec3};
use r3d_core::Document;

/// One mirrored copy of a dab.
#[derive(Clone, Copy, Debug)]
pub struct Dab {
	pub c: Vec3,
	/// where the surface under the brush looks
	pub n: Vec3,
	/// middle of the surface under the brush
	pub mid: Vec3,
	/// across and along the stroke
	pub axes: (Vec3, Vec3),
	pub step: Vec3,
	pub r: f32,
	pub s: f32,
	pub roll: Vec2,
}
/// Across and along the stroke for every copy of a dab: the first one as the stroke goes, the others as their mirror
/// or turn shows it, laid into the surface they are on. A picture on the tip is mirrored with them.
#[derive(Default)]
pub struct Axes(Option<(Vec3, Vec3)>);
impl Axes {
	pub fn of(&mut self, m: &Mat3, n: Vec3, step: Vec3) -> (Vec3, Vec3) {
		let Some(own) = self.0 else { return *self.0.insert(shape::frame(n, step)) };
		let y = shape::frame(n, *m * own.1).1;
		(y.cross(n) * m.determinant().signum(), y)
	}
}
/// What suits a brush when the stroke says nothing.
#[derive(Clone, Copy, Debug)]
pub struct Usual {
	pub strength: f32,
	pub spacing: f32,
	pub falloff: Falloff,
	/// 1 = round tip, 0 = square
	pub round: f32,
}
pub struct Aim {
	/// without its points
	pub way: Way,
	pub r: f32,
	pub strength: f32,
	pub spacing: f32,
	pub path: Path,
	pub copies: Vec<Mat3>,
	pub profile: Profile,
	pub tip: Tip,
	pub round: f32,
	/// a dab covers the whole way since the last one, so that a stroke has the same strength all along
	pub sweep: bool,
}
impl Aim {
	/// `size`: of the object.
	pub fn new(doc: &Document, way: &Way, size: f32, u: Usual) -> Result<Aim> {
		let r = if way.radius > 0.0 { way.radius } else { size * 0.1 };
		let mut way = way.clone();
		(way.points, way.pressure) = (Vec::new(), Vec::new());
		let spacing = way.spacing.unwrap_or(u.spacing);
		way.spacing = Some(spacing);
		Ok(Aim {
			r,
			strength: way.strength.unwrap_or(u.strength),
			spacing,
			path: Path::new(&way, r),
			copies: copies(way.mirror, way.radial),
			profile: Profile::new(way.falloff.unwrap_or(u.falloff), &way.curve),
			tip: Tip::new(&way.texture, doc)?,
			round: u.round,
			sweep: false,
			way,
		})
	}
	/// Leave no beads, where dabs are close and all the same.
	pub fn smooth_out(&mut self) {
		let still = self.tip.is_none() || matches!(self.tip.mapping, Mapping::Surface | Mapping::Stencil);
		self.sweep = still && self.way.jitter <= 0.0 && self.spacing <= 0.25 && self.round >= 0.999 && self.way.method != Method::Dots;
	}
	/// The point the brush is at, on the surface.
	pub fn snap(&self, s: &Shape, p: Vec3, old: bool) -> Option<Hit> {
		match (self.way.eye, self.way.sight) {
			(Some(e), _) => {
				let e = Vec3::from(e);
				s.ray(e, (p - e).normalize_or(Vec3::Z), old)
			}
			(None, Some(d)) => {
				let d = Vec3::from(d).normalize_or(Vec3::Z);
				s.ray(p - d * (s.size() * 2.0 + p.distance(s.leaves[0].lo)), d, old)
			}
			_ => s.nearest(p, old),
		}
	}
	/// Towards the eye.
	pub fn view(&self, p: Vec3) -> Option<Vec3> {
		match (self.way.eye, self.way.sight) {
			(Some(e), _) => Some((Vec3::from(e) - p).normalize_or(Vec3::Z)),
			(None, Some(d)) => Some(-Vec3::from(d).normalize_or(Vec3::Z)),
			_ => None,
		}
	}
	pub fn amount(&self, pressure: f32) -> f32 {
		self.strength * if self.way.pressure_strength { pressure } else { 1.0 }
	}
	pub fn radius(&self, pressure: f32) -> f32 {
		self.r * if self.way.pressure_radius { pressure.max(0.02) } else { 1.0 }
	}
	/// The place of a dab, moved about at random if that is wanted.
	pub fn scatter(&self, d: &Place, r: f32) -> Vec3 {
		if self.way.jitter <= 0.0 {
			return d.p;
		}
		let k = |i: u32| random(d.n * 3 + i, self.way.seed) * 2.0 - 1.0;
		d.p + Vec3::new(k(0), k(1), k(2)) * self.way.jitter * r
	}
	/// The turn of a dab's texture.
	pub fn roll(&self, n: u32) -> Vec2 {
		if self.way.texture.mapping == Mapping::Random { Vec2::from_angle(random(n, self.way.seed ^ 77) * std::f32::consts::TAU) } else { Vec2::X }
	}
	/// How strong a dab is at a place, without its own strength.
	#[inline]
	pub fn weight(&self, q: Vec3, n: impl Fn() -> Vec3, d: &Dab) -> f32 {
		let mut e = q - d.c;
		if self.sweep {
			let l = d.step.length_squared();
			if l > 0.0 && l < d.r * d.r {
				e += d.step * (-e.dot(d.step) / l).clamp(0.0, 1.0);
			}
		}
		let t = if self.round >= 0.999 {
			e.length() / d.r
		} else {
			let (l, z) = (shape::local(e, d.axes, d.r).abs(), e.dot(d.n).abs() / d.r);
			let k = 2.0 / self.round.clamp(0.2, 1.0);
			(l.x.powf(k) + l.y.powf(k)).powf(1.0 / k).max(z)
		};
		if t >= 1.0 {
			return 0.0;
		}
		let mut w = self.profile.at(t);
		if !self.tip.is_none() {
			w *= self.tip.at(shape::local(e, d.axes, d.r), q, d.roll);
		}
		if self.way.front {
			let k = n().dot(self.view(q).unwrap_or(d.n));
			w *= (k * 4.0).clamp(0.0, 1.0);
		}
		w
	}
}
