//! The cloth brush: a patch of the surface as particles held together by its edges, position based dynamics (Mueller,
//! Heidelberger, Hennix & Ratcliff 2007). The rim of the patch is pinned.
use super::brush::{ClothHow, Settings};
use crate::aim::Dab;
use crate::shape::Shape;
use crate::stroke::Profile;
use glam::Vec3;

pub struct Cloth {
	verts: Vec<u32>,
	p: Vec<Vec3>,
	last: Vec<Vec3>,
	/// 0 = pinned
	free: Vec<f32>,
	/// ends, length at rest
	edges: Vec<(u32, u32, f32)>,
	/// distance from the middle of the nearest dab at the beginning
	hold: Vec<f32>,
	damping: f32,
}
impl Cloth {
	pub fn new(s: &Shape, at: &[(Vec3, f32)], free: &dyn Fn(u32) -> f32, set: &Settings) -> Cloth {
		let mut leaves = Vec::new();
		at.iter().for_each(|(c, r)| s.near(*c, r * 2.5, true, &mut leaves));
		leaves.sort_unstable();
		leaves.dedup();
		let mut c = Cloth { verts: Vec::new(), p: Vec::new(), last: Vec::new(), free: Vec::new(), edges: Vec::new(), hold: Vec::new(), damping: set.cloth_damping.clamp(0.0, 1.0) };
		let mut id = rustc_hash::FxHashMap::default();
		for l in &leaves {
			for &v in &s.leaves[*l as usize].verts {
				let p = s.pos[v as usize];
				let t = at.iter().map(|(c, r)| c.distance(p) / r).fold(f32::MAX, f32::min);
				if t < 2.5 {
					id.insert(v, c.verts.len() as u32);
					c.verts.push(v);
					c.p.push(p);
					// firm at the rim, loose from two radii inwards
					c.free.push(((2.5 - t) * 2.0).clamp(0.0, 1.0) * free(v));
					c.hold.push(t);
				}
			}
		}
		c.last = c.p.clone();
		for (i, &v) in c.verts.iter().enumerate() {
			let mut add = |u: u32| {
				if u > v && let Some(&j) = id.get(&u) {
					c.edges.push((i as u32, j, s.pos[v as usize].distance(s.pos[u as usize])));
				}
			};
			s.around(v, &mut add);
			// across the faces, or squares would fold up
			for k in s.rings.of(v) {
				let f = s.face(s.face_of(*k));
				if f.len() == 4 {
					let o = f.iter().position(|x| *x == v).unwrap();
					add(f[(o + 2) % 4]);
				}
			}
		}
		c
	}
	/// One dab: push, then let the cloth find its shape.
	pub fn step(&mut self, s: &Shape, dabs: &[Dab], profile: &Profile, set: &Settings) -> Vec<(u32, Vec3)> {
		let sign = if set.invert { -1.0 } else { 1.0 };
		let keep = 1.0 - self.damping.max(0.005) - 0.1;
		for i in 0..self.p.len() {
			let p = self.p[i];
			let mut force = Vec3::ZERO;
			let mut held = 0.0f32;
			for d in dabs {
				let t = if set.cloth == ClothHow::Grab { self.hold[i] } else { p.distance(d.c) / d.r };
				let w = profile.at(t) * d.s;
				if w <= 0.0 {
					continue;
				}
				let e = d.c - p;
				force += match set.cloth {
					ClothHow::Drag => d.step * w,
					ClothHow::Grab => {
						held = held.max(w);
						d.step * w
					}
					ClothHow::Push => -d.n * (d.r * 0.04 * w * sign),
					ClothHow::Pinch => e * (0.12 * w * sign),
					ClothHow::Inflate => s.nrm[self.verts[i] as usize] * (d.r * 0.04 * w * sign),
					ClothHow::Expand => Vec3::ZERO,
				};
			}
			let v = (p - self.last[i]) * keep * (1.0 - held);
			self.last[i] = p;
			self.p[i] = p + (v + force) * self.free[i];
		}
		if set.cloth == ClothHow::Expand {
			for e in &mut self.edges {
				let m = (self.p[e.0 as usize] + self.p[e.1 as usize]) * 0.5;
				let w = dabs.iter().map(|d| profile.at(m.distance(d.c) / d.r) * d.s).fold(0.0, f32::max);
				e.2 *= 1.0 + 0.04 * w * sign;
			}
		}
		self.relax(8);
		self.out()
	}
	fn relax(&mut self, rounds: u32) {
		for _ in 0..rounds {
			for &(a, b, l) in &self.edges {
				let (a, b) = (a as usize, b as usize);
				let w = self.free[a] + self.free[b];
				if w <= 0.0 {
					continue;
				}
				let d = self.p[b] - self.p[a];
				let n = d.length();
				if n > 1e-12 {
					let c = d * ((n - l) / (n * w) * 0.9);
					self.p[a] += c * self.free[a];
					self.p[b] -= c * self.free[b];
				}
			}
		}
	}
	fn out(&self) -> Vec<(u32, Vec3)> {
		self.verts.iter().zip(&self.p).zip(&self.free).filter(|x| *x.1 > 0.0).map(|((v, p), _)| (*v, *p)).collect()
	}
	/// The stroke is over: what still moves stops.
	pub fn settle(&mut self, _: &mut Shape) {
		self.last.clone_from(&self.p);
	}
}
