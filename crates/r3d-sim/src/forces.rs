//! Force fields. An object with a `force` entry pushes everything that simulates.
//!
//! Two kinds of push, both in units of the world: some fields say how fast the air moves (wind, vortex, turbulence,
//! guide) and each thing takes as much of that as its surface and mass allow; the others accelerate (point, line,
//! harmonic, drag). So a wind of 10 is 10 m/s, whatever stands in it.
use crate::engine::{Set, Step};
use crate::p;
use glam::{Mat4, Vec3};
use r3d_core::defs::{Def, PropDef};
use r3d_core::{Collection, DataKind, Document, Id, Object};
use r3d_geom::noise;

pub const KINDS: &[&str] = &["wind", "vortex", "turbulence", "point", "line", "harmonic", "drag", "guide"];

pub fn def() -> Def {
	Def::new("force", "Force Field", "force").desc("Pushes everything that simulates: wind, vortex, turbulence, attraction, drag. Works along the Z axis of the object").props([
		PropDef::choice("type", KINDS),
		p("strength", 5.0).desc("Speed of the air in m/s for wind, vortex, turbulence and guide; acceleration in m/s² for point and line, positive pushes away; pull per metre for harmonic; share of the speed lost per second for drag"),
		p("inflow", 0.0).desc("Speed towards the axis").show_if("type=vortex"),
		p("lift", 0.0).desc("Speed along the axis").show_if("type=vortex"),
		p("size", 1.0).min(0.001).unit("length").desc("Size of the swirls").show_if("type=turbulence"),
		p("change", 1.0).min(0.0).desc("How fast the swirls change").show_if("type=turbulence"),
		p("quadratic", 0.0).min(0.0).desc("Drag that grows with the square of the speed").show_if("type=drag"),
		p("rest_length", 0.0).min(0.0).unit("length").desc("Distance at which nothing is pulled").show_if("type=harmonic"),
		p("damping", 0.5).min(0.0).show_if("type=harmonic"),
		PropDef::reference("curve", DataKind::Object).desc("Curve to follow; empty: the object itself when it is a curve").show_if("type=guide|line"),
		p("pull", 2.0).min(0.0).desc("How firmly things are held at the curve").show_if("type=guide"),
		p("noise", 0.0).min(0.0).max(1.0).desc("Gusts: share of the strength that comes and goes"),
		p("seed", 0),
		PropDef::choice("falloff", &["none", "sphere", "tube", "cone"]).desc("Shape in which the strength fades: with the distance from the object, from its Z axis, or from a cone round it"),
		p("power", 1.0).min(0.0).desc("How fast it fades: 1 linear, 2 like gravity").show_if("falloff=sphere|tube|cone"),
		p("min_distance", 0.0).min(0.0).unit("length").desc("Full strength up to here").show_if("falloff=sphere|tube|cone"),
		p("max_distance", 0.0).min(0.0).unit("length").desc("Nothing beyond; 0 = no end").show_if("falloff=sphere|tube|cone"),
		p("height", 0.0).min(0.0).unit("length").desc("Reach along the axis; 0 = no end").show_if("falloff=tube"),
		p("angle", 0.5).range(0.0, std::f64::consts::PI).unit("angle").desc("Half opening of the cone").show_if("falloff=cone"),
		p("front_only", false).desc("Only on the +Z side"),
	])
}
trait Max {
	fn max(self, v: f64) -> Self;
}
impl Max for PropDef {
	fn max(mut self, v: f64) -> Self {
		self.max = Some(v);
		self
	}
}
/// How much of each kind a thing feels: settings every simulation has.
pub fn weights() -> Vec<PropDef> {
	let w = |n: &str| PropDef::new(&format!("weight_{n}"), 1.0).show_if("own_weights=true");
	let mut v = vec![
		PropDef::new("gravity", 1.0).desc("Share of the gravity of the scene"),
		PropDef::new("forces", 1.0).desc("Share of all force fields"),
		PropDef::reference("force_collection", DataKind::Collection).desc("Only force fields in here; empty: all"),
		PropDef::new("own_weights", false).label("Weights per Kind"),
	];
	v.extend(KINDS.iter().map(|k| w(k)));
	v
}

#[derive(Clone, Copy, Debug)]
pub struct Weights {
	pub gravity: f32,
	kind: [f32; 8],
}
impl Weights {
	pub fn of(s: &Set) -> Weights {
		let all = s.f("forces");
		let own = s.b("own_weights");
		let mut kind = [all; 8];
		if own {
			for (k, n) in kind.iter_mut().zip(KINDS) {
				*k *= s.f(&format!("weight_{n}"));
			}
		}
		Weights { gravity: s.f("gravity"), kind }
	}
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Falloff {
	None,
	Sphere,
	Tube,
	Cone,
}
struct Field {
	kind: usize,
	m: Mat4,
	inv: Mat4,
	axis: Vec3,
	strength: f32,
	/// inflow and lift; quadratic; rest length and damping; pull; size and change
	a: f32,
	b: f32,
	noise: f32,
	seed: f32,
	falloff: Falloff,
	power: f32,
	near: f32,
	far: f32,
	height: f32,
	angle: f32,
	front: bool,
	path: Vec<Vec3>,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Push {
	/// acceleration
	pub acc: Vec3,
	/// velocity of the air, and whether there is any wind at all
	pub air: Vec3,
	pub windy: bool,
}
/// All fields that something may feel, at one frame.
#[derive(Default)]
pub struct Fields {
	list: Vec<Field>,
	/// simulated seconds at the start of the frame
	pub time: f32,
}

pub fn objects(doc: &Document, only: Option<Id<Collection>>) -> Vec<Id<Object>> {
	let has = |o: &Id<Object>| doc.objects.get(*o).is_some_and(|o| o.physics.iter().any(|p| p.kind == "force" && p.show_viewport));
	match only {
		Some(c) => crate::collide::members(doc, c).into_iter().filter(has).collect(),
		None => doc.scene_objects(doc.scene).into_iter().filter(has).collect(),
	}
}
fn curve_of(s: &Set, own: Id<Object>) -> Id<Object> {
	s.r::<Object>("curve").unwrap_or(own)
}

impl Fields {
	pub fn gather(step: &Step, set: &Set) -> Fields {
		Fields::new(step, set.r::<Collection>("force_collection"))
	}
	pub fn new(step: &Step, only: Option<Id<Collection>>) -> Fields {
		let doc = step.doc();
		let mut list = Vec::new();
		for id in objects(doc, only) {
			let o = doc.objects.get(id).unwrap();
			let m = step.matrix(id);
			for p in o.physics.iter().filter(|p| p.kind == "force" && p.show_viewport) {
				let Some(s) = Set::physics(p) else { continue };
				let kind = KINDS.iter().position(|k| *k == s.s("type")).unwrap_or(0);
				let (a, b) = match KINDS[kind] {
					"vortex" => (s.f("inflow"), s.f("lift")),
					"turbulence" => (s.f("size").max(1e-4), s.f("change")),
					"drag" => (s.f("quadratic"), 0.0),
					"harmonic" => (s.f("rest_length"), s.f("damping")),
					"guide" => (s.f("pull"), 0.0),
					_ => (0.0, 0.0),
				};
				let path = if matches!(KINDS[kind], "guide" | "line") { polyline(step, curve_of(&s, id)) } else { Vec::new() };
				let (_, r, t) = r3d_core::decompose(m);
				let m = Mat4::from_translation(t) * Mat4::from_mat3(r);
				list.push(Field {
					kind,
					m,
					inv: m.inverse(),
					axis: r.z_axis,
					strength: s.f("strength"),
					a,
					b,
					noise: s.f("noise"),
					seed: s.i("seed") as f32 * 17.137,
					falloff: match s.s("falloff").as_str() {
						"sphere" => Falloff::Sphere,
						"tube" => Falloff::Tube,
						"cone" => Falloff::Cone,
						_ => Falloff::None,
					},
					power: s.f("power"),
					near: s.f("min_distance"),
					far: s.f("max_distance"),
					height: s.f("height"),
					angle: s.f("angle").max(1e-3),
					front: s.b("front_only"),
					path,
				});
			}
		}
		Fields { list, time: (step.frame - step.start) as f32 * step.dt }
	}
	pub fn is_empty(&self) -> bool {
		self.list.is_empty()
	}
	/// What acts at a place on something that moves with `v`, gravity not counted.
	pub fn at(&self, p: Vec3, v: Vec3, t: f32, w: &Weights) -> Push {
		let mut out = Push::default();
		for f in &self.list {
			let k = w.kind[f.kind];
			if k == 0.0 {
				continue;
			}
			let q = f.inv.transform_point3(p);
			let mut s = f.strength * k * f.fade(q);
			if s == 0.0 {
				continue;
			}
			let t = self.time + t;
			if f.noise > 0.0 {
				s *= 1.0 - f.noise + f.noise * (noise::clouds(p * 0.35 + Vec3::new(f.seed, t * 0.9, f.seed * 0.3), 2) * 1.6 + 0.5).clamp(0.0, 1.0) * 2.0;
			}
			match KINDS[f.kind] {
				"wind" => {
					out.air += f.axis * s;
					out.windy = true;
				}
				"vortex" => {
					let r = Vec3::new(q.x, q.y, 0.0);
					let d = r.length();
					if d > 1e-6 {
						let r = r / d;
						let k = s / f.strength;
						// the middle turns like a solid thing
						let core = (d / 0.05).min(1.0);
						out.air += f.m.transform_vector3(Vec3::new(-r.y, r.x, 0.0) * s * core - r * f.a * k + Vec3::Z * f.b * k);
						out.windy = true;
					}
				}
				"turbulence" => {
					out.air += curl(p / f.a, t * f.b, f.seed) * s;
					out.windy = true;
				}
				"point" => out.acc += (p - f.m.w_axis.truncate()).normalize_or_zero() * s,
				"line" => {
					let c = if f.path.len() > 1 { nearest(&f.path, p).0 } else { f.m.transform_point3(Vec3::new(0.0, 0.0, q.z)) };
					out.acc += (p - c).normalize_or_zero() * s;
				}
				"harmonic" => {
					let d = p - f.m.w_axis.truncate();
					let l = d.length();
					let k = s / f.strength;
					out.acc -= d.normalize_or_zero() * (l - f.a) * s + v * f.b * k;
				}
				"drag" => out.acc -= v * (s + f.a * k * v.length()),
				_ => {
					if f.path.len() > 1 {
						let (c, along) = nearest(&f.path, p);
						out.air += along * s + (c - p) * f.a * k;
						out.windy = true;
					}
				}
			}
		}
		out
	}
}
impl Field {
	fn fade(&self, q: Vec3) -> f32 {
		if self.front && q.z < 0.0 {
			return 0.0;
		}
		let d = match self.falloff {
			Falloff::None => return 1.0,
			Falloff::Sphere => q.length(),
			Falloff::Tube => {
				if self.height > 0.0 && q.z.abs() > self.height {
					return 0.0;
				}
				Vec3::new(q.x, q.y, 0.0).length()
			}
			Falloff::Cone => {
				let a = Vec3::new(q.x, q.y, 0.0).length().atan2(q.z);
				if a > self.angle {
					return 0.0;
				}
				let edge = 1.0 - a / self.angle;
				return edge.min(0.25) * 4.0 * self.far_fade(q.length());
			}
		};
		self.far_fade(d)
	}
	fn far_fade(&self, d: f32) -> f32 {
		if self.far > 0.0 && d > self.far {
			return 0.0;
		}
		let d = (d - self.near).max(0.0);
		(1.0 + d).powf(-self.power)
	}
}
/// A flow without sources: the curl of three noises (Bridson et al. 2007).
pub fn curl(p: Vec3, t: f32, seed: f32) -> Vec3 {
	const E: f32 = 0.05;
	let a = |q: Vec3| {
		Vec3::new(
			noise::clouds(q + Vec3::new(seed, t * 0.7, 3.1), 1),
			noise::clouds(q + Vec3::new(31.4, seed + t * 0.6, 12.7), 1),
			noise::clouds(q + Vec3::new(5.3, 47.1 - t * 0.8, seed), 1),
		)
	};
	let d = |e: Vec3| (a(p + e) - a(p - e)) / (2.0 * E);
	let (x, y, z) = (d(Vec3::X * E), d(Vec3::Y * E), d(Vec3::Z * E));
	Vec3::new(y.z - z.y, z.x - x.z, x.y - y.x) * 0.5
}
fn polyline(step: &Step, o: Id<Object>) -> Vec<Vec3> {
	let Some(c) = r3d_geom::curve::of_object(step.doc(), o) else { return Vec::new() };
	let m = step.matrix(o);
	r3d_geom::curve::Path::new(&c).map(|p| p.line.p.iter().map(|p| m.transform_point3(*p)).collect()).unwrap_or_default()
}
/// Nearest place on a line of points, and its direction there.
pub fn nearest(l: &[Vec3], p: Vec3) -> (Vec3, Vec3) {
	let mut best = (f32::MAX, l[0], Vec3::Z);
	for w in l.windows(2) {
		let d = w[1] - w[0];
		let k = ((p - w[0]).dot(d) / d.length_squared().max(1e-20)).clamp(0.0, 1.0);
		let q = w[0] + d * k;
		let r = q.distance_squared(p);
		if r < best.0 {
			best = (r, q, d.normalize_or_zero());
		}
	}
	(best.1, best.2)
}

/// Lines that show a field in the viewport, in the space of the object: what it does near by.
pub fn lines(kind: &str, size: f32, reach: f32) -> Vec<Vec<Vec3>> {
	let ring = |r: f32, z: f32| (0..=32).map(|i| { let a = i as f32 / 32.0 * std::f32::consts::TAU; Vec3::new(a.cos() * r, a.sin() * r, z) }).collect::<Vec<_>>();
	let mut l = match kind {
		"wind" => (0..4).map(|i| ring(size * 0.5, size * 0.35 * i as f32)).chain([vec![Vec3::ZERO, Vec3::Z * size * 1.5], vec![Vec3::new(-0.12, 0.0, 1.25) * size, Vec3::Z * size * 1.5, Vec3::new(0.12, 0.0, 1.25) * size]]).collect(),
		"vortex" => (0..3).map(|k| (0..=40).map(|i| { let f = i as f32 / 40.0; let a = f * 5.0 + k as f32 * 2.094; Vec3::new(a.cos(), a.sin(), 0.0) * (0.15 + 0.85 * f) * size }).collect()).collect(),
		"turbulence" => (0..5).map(|k| (0..=24).map(|i| { let f = i as f32 / 24.0 - 0.5; Vec3::new(f * 1.6, (k as f32 - 2.0) * 0.25 + (f * 14.0 + k as f32).sin() * 0.1, (f * 9.0 + k as f32 * 2.0).cos() * 0.08) * size }).collect()).collect(),
		"line" => vec![vec![Vec3::Z * -size, Vec3::Z * size], ring(size * 0.25, -size * 0.5), ring(size * 0.25, 0.0), ring(size * 0.25, size * 0.5)],
		"guide" => Vec::new(),
		_ => {
			let r = ring(size * 0.6, 0.0);
			vec![r.clone(), r.iter().map(|p| Vec3::new(p.x, 0.0, p.y)).collect(), r.iter().map(|p| Vec3::new(0.0, p.x, p.y)).collect()]
		}
	};
	if reach > 0.0 {
		l.push(ring(reach, 0.0));
	}
	l
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn turbulence_has_no_sources() {
		// divergence is far smaller than the slopes of the flow
		let (mut div, mut size) = (0.0f32, 0.0f32);
		for i in 0..200 {
			let p = Vec3::new(i as f32 * 0.37, i as f32 * 0.21, i as f32 * -0.13);
			let d = |e: Vec3| (curl(p + e * 0.05, 1.0, 3.0) - curl(p - e * 0.05, 1.0, 3.0)) / 0.1;
			let (x, y, z) = (d(Vec3::X), d(Vec3::Y), d(Vec3::Z));
			div += (x.x + y.y + z.z).abs();
			size += x.length() + y.length() + z.length();
		}
		assert!(div < size * 0.01, "{div} of {size}");
	}
}
