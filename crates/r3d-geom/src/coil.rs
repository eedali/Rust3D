//! A flat strip wound into a barrel: coils packed against the wall, a bridge, coils packed on the arbor.
use anyhow::{Result, anyhow};
use glam::Vec3;
use r3d_core::defs::{Def, PropDef};
use r3d_core::{AttrData, Buf, Domain, Mesh, attr};
use rayon::prelude::*;
use std::f64::consts::TAU;

/// Shape of the strip. Angles in radians along the strip, from its outer end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coil {
	/// inside radius of the barrel, radius of the arbor, thickness of the strip
	pub wall: f64,
	pub arbor: f64,
	pub thickness: f64,
	/// angle the bridge between the packs takes
	pub bridge: f64,
	/// direction of the outer end
	pub hook: f64,
	/// 1 = winds counter-clockwise from the outside in, -1 = clockwise
	pub sense: f64,
	/// whole length as an angle, turns packed outside, turns packed inside
	pub theta: f64,
	pub outer: f64,
	pub inner: f64,
}
#[derive(Clone, Copy)]
struct Frame {
	p: [f64; 2],
	t: [f64; 2],
}
impl Coil {
	/// radius and its slope at angle `a` along the strip
	fn radius(&self, a: f64) -> (f64, f64) {
		let h = self.thickness;
		let (a1, a2) = (TAU * self.outer, TAU * self.outer + self.bridge);
		let (r_out, r_in) = (self.wall - self.outer * h, self.arbor + self.inner * h);
		if a < a1 {
			(self.wall - h * a / TAU, -h / TAU)
		} else if a < a2 {
			let k = (r_in - r_out) / self.bridge;
			(r_out + k * (a - a1), k)
		} else {
			(r_in - h * (a - a2) / TAU, -h / TAU)
		}
	}
	fn frame(&self, a: f64) -> (Frame, f64) {
		let (r, dr) = self.radius(a);
		let (s, c) = (self.hook + self.sense * a).sin_cos();
		let t = [dr * c - r * self.sense * s, dr * s + r * self.sense * c];
		let l = t[0].hypot(t[1]);
		(Frame { p: [r * c, r * s], t: [t[0] / l, t[1] / l] }, l)
	}
	/// Where a vertex sits on the strip: share of the length, and distance from the centre line. `side` is a rough
	/// distance that tells touching coils apart.
	fn fit(&self, x: f64, y: f64, side: f64) -> (f64, f64) {
		let rho = x.hypot(y);
		let base = ((y.atan2(x) - self.hook) * self.sense).rem_euclid(TAU);
		let (mut best, mut a) = (f64::INFINITY, 0.0);
		let mut k = base;
		while k <= self.theta + 0.05 {
			let e = (rho + side - self.radius(k.min(self.theta)).0).abs();
			if e < best {
				(best, a) = (e, k);
			}
			k += TAU;
		}
		a = a.clamp(0.0, self.theta);
		for _ in 0..6 {
			let (f, speed) = self.frame(a);
			let step = ((x - f.p[0]) * f.t[0] + (y - f.p[1]) * f.t[1]) / speed;
			a = (a + step).clamp(0.0, self.theta);
			if step.abs() < 1e-10 {
				break;
			}
		}
		let (f, _) = self.frame(a);
		(a / self.theta, (x - f.p[0]) * f.t[1] - (y - f.p[1]) * f.t[0])
	}
}

/// Attributes the modifier reads: share along the strip, offset from the centre line, direction of the strip at rest.
const ALONG: &str = "coil_along";
const OFFSET: &str = "coil_offset";
const TURN: &str = "coil_direction";

/// Measure a mesh of a wound strip, so that the `coil` modifier can wind it differently. `side` = rough distance of
/// every vertex from the centre line. Returns the largest deviation of a vertex from the surface of the strip.
pub fn bind(m: &mut Mesh, rest: &Coil, side: &[f32]) -> f64 {
	let fit: Vec<(f64, f64, f64)> = m
		.positions
		.par_iter()
		.zip(side)
		.map(|(p, s)| {
			let (u, d) = rest.fit(p.x as f64, p.y as f64, *s as f64);
			let t = rest.frame(u * rest.theta).0.t;
			(u, d, t[1].atan2(t[0]))
		})
		.collect();
	let worst = fit.iter().map(|f| (f.1.abs() - rest.thickness * 0.5).abs()).fold(0.0, f64::max);
	let col = |k: fn(&(f64, f64, f64)) -> f64| -> AttrData { AttrData::F32(fit.iter().map(|f| k(f) as f32).collect::<Vec<_>>().into()) };
	m.set_attr(ALONG, Domain::Vertex, col(|f| f.0));
	m.set_attr(OFFSET, Domain::Vertex, col(|f| f.1));
	m.set_attr(TURN, Domain::Vertex, col(|f| f.2));
	worst
}

/// Move a bound mesh to another winding.
pub fn wind(m: &mut Mesh, c: &Coil) -> Result<()> {
	let get = |n: &str| m.floats(n).cloned().ok_or_else(|| anyhow!("the mesh is not bound to a coil (attribute '{n}' is missing)"));
	let (u, d, a): (Buf<f32>, Buf<f32>, Buf<f32>) = (get(ALONG)?, get(OFFSET)?, get(TURN)?);
	let mut turn = vec![0f32; u.len()];
	m.positions.make_mut().par_iter_mut().zip(&mut turn).enumerate().for_each(|(i, (p, t))| {
		let (f, _) = c.frame(u[i] as f64 * c.theta);
		let d = d[i] as f64;
		*p = Vec3::new((f.p[0] + d * f.t[1]) as f32, (f.p[1] - d * f.t[0]) as f32, p.z);
		*t = (f.t[1].atan2(f.t[0]) - a[i] as f64) as f32;
	});
	let cv = m.corner_verts.clone();
	if let Some(n) = m.attrs.get_mut(attr::NORMAL)
		&& let AttrData::Vec3(n) = &mut n.data
	{
		n.make_mut().par_iter_mut().zip(cv.par_iter()).for_each(|(n, v)| {
			let (s, c) = turn[*v as usize].sin_cos();
			*n = Vec3::new(c * n.x - s * n.y, s * n.x + c * n.y, n.z);
		});
	}
	Ok(())
}

pub(crate) fn def() -> Def {
	let p = |n: &str, v: f64, d: &str| PropDef::new(n, v).desc(d);
	Def::new("coil", "Coil Spring", "deform").desc("Winds a flat strip between the wall of a barrel and its arbor: mainsprings, tapes, hoses").props([
		p("theta", 60.0, "Length of the strip as an angle").unit("angle"),
		p("outer_turns", 6.0, "Turns packed against the wall"),
		p("inner_turns", 3.0, "Turns packed on the arbor"),
		p("wall_radius", 1.0, "").unit("length"),
		p("arbor_radius", 0.3, "").unit("length"),
		p("thickness", 0.02, "").unit("length"),
		p("bridge", TAU, "Angle the free part takes").unit("angle"),
		p("hook", 0.0, "Direction of the outer end").unit("angle"),
		PropDef::new("clockwise", false),
	])
}
pub(crate) fn run(c: &crate::ModCtx, m: &mut Mesh) -> Result<()> {
	let f = |n: &str| c.value(n).as_f64().unwrap_or(0.0);
	let k = Coil { wall: f("wall_radius"), arbor: f("arbor_radius"), thickness: f("thickness"), bridge: f("bridge").max(1e-6), hook: f("hook"), sense: if c.b("clockwise") { -1.0 } else { 1.0 }, theta: f("theta").max(1e-6), outer: f("outer_turns"), inner: f("inner_turns") };
	wind(m, &k)
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn a_wound_strip_comes_back() {
		let rest = Coil { wall: 4.55, arbor: 1.6, thickness: 0.1, bridge: TAU, hook: 1.57, sense: -1.0, theta: 95.0, outer: 7.37, inner: 6.75 };
		let mut p = Vec::new();
		let mut side = Vec::new();
		for i in 0..=2000 {
			let (f, _) = rest.frame(rest.theta * i as f64 / 2000.0);
			for d in [-0.05, 0.05] {
				p.push(Vec3::new((f.p[0] + d * f.t[1]) as f32, (f.p[1] - d * f.t[0]) as f32, d as f32));
				// outward on a clockwise strip is -normal
				side.push(d as f32 * if (f.p[0] * f.t[1] - f.p[1] * f.t[0]) > 0.0 { -1.0 } else { 1.0 });
			}
		}
		let quads: Vec<[u32; 4]> = (0..2000).map(|i| [2 * i, 2 * i + 1, 2 * i + 3, 2 * i + 2]).collect();
		let mut m = Mesh::from_faces("strip", p.clone(), &quads);
		assert!(bind(&mut m, &rest, &side) < 1e-5);
		wind(&mut m, &Coil { theta: 100.0, outer: 5.0, inner: 9.0, ..rest }).unwrap();
		assert!(m.positions[1000].distance(p[1000]) > 0.05);
		wind(&mut m, &rest).unwrap();
		let worst = m.positions.iter().zip(&p).map(|(a, b)| a.distance(*b)).fold(0.0, f32::max);
		assert!(worst < 1e-4, "{worst}");
	}
}
