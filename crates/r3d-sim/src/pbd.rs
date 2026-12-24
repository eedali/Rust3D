//! Particles held together by constraints: what cloth and soft bodies are made of.
//!
//! Extended position based dynamics (Macklin et al. 2016) with many small steps and one pass each (Macklin et al. 2019).
//! Constraints that share no particle are solved side by side, colour by colour, so threads never change the result.
//! One pass per step carries a pull only from neighbour to neighbour, and a long cloth would sag; `links` over 2, 4, 8 ...
//! edges that only resist being too long carry it across at once, which costs little and keeps the cloth as long as it is.
//! The same goes for bending: stiff cloth on a fine mesh bends too much in one pass, and arches over many edges take over
//! what the hinges between two triangles could not do.
use glam::{Mat3, Vec3};
use rayon::prelude::*;
use std::marker::PhantomData;

/// Shared writing to places that are known to differ.
pub struct Apart<'a, T>(*mut T, usize, PhantomData<&'a mut [T]>);
// SAFETY: handed out only through `at`, whose caller keeps the places apart
#[allow(unsafe_code)]
unsafe impl<T: Send> Sync for Apart<'_, T> {}
impl<'a, T> Apart<'a, T> {
	pub fn new(v: &'a mut [T]) -> Self {
		Apart(v.as_mut_ptr(), v.len(), PhantomData)
	}
	/// # Safety
	/// Nobody else may use place `i` at the same time.
	#[allow(unsafe_code, clippy::mut_from_ref)]
	#[inline(always)]
	pub unsafe fn at(&self, i: u32) -> &mut T {
		debug_assert!((i as usize) < self.1);
		// SAFETY: in bounds because every index was checked when the constraint was made; alone by contract
		unsafe { &mut *self.0.add(i as usize) }
	}
}

pub trait Touches {
	fn verts(&self) -> &[u32];
}
#[derive(Clone, Copy, Debug)]
pub struct Dist {
	pub v: [u32; 2],
	pub rest: f32,
	/// how much more it gives than a spring of the stiffness asked for
	pub give: f32,
	/// only pulls
	pub rope: bool,
}
impl Touches for Dist {
	fn verts(&self) -> &[u32] {
		&self.v
	}
}
/// The angle between two triangles over the edge v0-v1; v2 and v3 are the far corners.
#[derive(Clone, Copy, Debug)]
pub struct Bend {
	pub v: [u32; 4],
	pub rest: f32,
	pub give: f32,
}
impl Touches for Bend {
	fn verts(&self) -> &[u32] {
		&self.v
	}
}
#[derive(Clone, Copy, Debug)]
pub struct Tet {
	pub v: [u32; 4],
	pub inv: Mat3,
	pub volume: f32,
}
impl Touches for Tet {
	fn verts(&self) -> &[u32] {
		&self.v
	}
}

/// Constraints in groups that share no particle.
#[derive(Clone)]
pub struct Colors<T> {
	pub items: Vec<T>,
	at: Vec<u32>,
}
impl<T> Default for Colors<T> {
	fn default() -> Self {
		Colors { items: Vec::new(), at: vec![0] }
	}
}
impl<T: Touches + Copy + Send + Sync> Colors<T> {
	pub fn new(list: &[T], n: usize) -> Self {
		let mut used = vec![0u128; n];
		let mut color = Vec::with_capacity(list.len());
		let mut most = 0usize;
		for c in list {
			let busy = c.verts().iter().fold(0u128, |a, v| a | used[*v as usize]);
			let k = (!busy).trailing_zeros().min(127) as usize;
			color.push(k as u8);
			most = most.max(k + 1);
			c.verts().iter().for_each(|v| used[*v as usize] |= 1 << k);
		}
		let mut at = vec![0u32; most + 1];
		color.iter().for_each(|c| at[*c as usize + 1] += 1);
		(0..most).for_each(|i| at[i + 1] += at[i]);
		let mut next = at.clone();
		let mut items = vec![None; list.len()];
		for (c, k) in list.iter().zip(&color) {
			items[next[*k as usize] as usize] = Some(*c);
			next[*k as usize] += 1;
		}
		Colors { items: items.into_iter().flatten().collect(), at }
	}
	pub fn is_empty(&self) -> bool {
		self.items.is_empty()
	}
	/// Work through all of them, colour by colour. The last colour of a mesh with more than 128 constraints at one
	/// particle is not free of clashes and runs alone.
	fn each(&self, f: impl Fn(&T) + Sync) {
		const PART: usize = 768;
		for (k, w) in self.at.windows(2).enumerate() {
			let l = &self.items[w[0] as usize..w[1] as usize];
			if l.len() <= PART || k == 127 { l.iter().for_each(&f) } else { l.par_chunks(PART).for_each(|l| l.iter().for_each(&f)) }
		}
	}
	pub fn bytes(&self) -> usize {
		self.items.len() * size_of::<T>()
	}
}

#[allow(unsafe_code)]
#[allow(clippy::too_many_arguments)]
pub fn dist(c: &Colors<Dist>, x: &mut [Vec3], old: &[Vec3], w: &[f32], h: f32, damp: f32, soft: f32, squeeze: f32) {
	let x = Apart::new(x);
	let ih2 = soft / (h * h);
	c.each(|c| {
		let (a, b) = (c.v[0], c.v[1]);
		let (wa, wb) = (w[a as usize], w[b as usize]);
		let sum = wa + wb;
		if sum == 0.0 {
			return;
		}
		// SAFETY: no two constraints of a colour share a particle
		let (pa, pb) = unsafe { (x.at(a), x.at(b)) };
		let d = *pa - *pb;
		let l = d.length();
		let e = l - c.rest;
		if l < 1e-12 || (c.rope && e <= 0.0) {
			return;
		}
		let n = d / l;
		let give = if e < 0.0 { c.give * ih2 * squeeze } else { c.give * ih2 };
		// damping works on what the constraint moves along itself (Macklin et al. 2016, eq. 26)
		let g = damp / h;
		let speed = if g > 0.0 { n.dot((*pa - old[a as usize]) - (*pb - old[b as usize])) } else { 0.0 };
		let k = (-e - g * speed) / ((1.0 + g) * sum + give);
		*pa += n * (k * wa);
		*pb -= n * (k * wb);
	});
}

/// Bending as an angle between triangles (Müller et al. 2007, appendix A).
#[allow(unsafe_code)]
pub fn bend(c: &Colors<Bend>, x: &mut [Vec3], old: &[Vec3], w: &[f32], h: f32, damp: f32, soft: f32) {
	let x = Apart::new(x);
	let ih2 = soft / (h * h);
	c.each(|c| {
		let wv = c.v.map(|v| w[v as usize]);
		// SAFETY: no two constraints of a colour share a particle
		let p = c.v.map(|v| unsafe { *x.at(v) });
		let e = p[1] - p[0];
		let el = e.length();
		if el < 1e-9 {
			return;
		}
		let (a, b) = ((p[2] - p[0]).cross(p[2] - p[1]), (p[3] - p[1]).cross(p[3] - p[0]));
		let (la, lb) = (a.length_squared(), b.length_squared());
		if la < 1e-24 || lb < 1e-24 {
			return;
		}
		// gradients of the angle (Bridson et al. 2003)
		let (na, nb) = (a / la, b / lb);
		let g2 = na * el;
		let g3 = nb * el;
		let g0 = na * ((p[2] - p[1]).dot(e) / el) + nb * ((p[3] - p[1]).dot(e) / el);
		let g1 = -(na * ((p[2] - p[0]).dot(e) / el) + nb * ((p[3] - p[0]).dot(e) / el));
		let (ua, ub) = (a / la.sqrt(), b / lb.sqrt());
		let angle = ub.cross(ua).dot(e / el).atan2(ua.dot(ub));
		let mut err = angle - c.rest;
		if err > std::f32::consts::PI {
			err -= std::f32::consts::TAU;
		} else if err < -std::f32::consts::PI {
			err += std::f32::consts::TAU;
		}
		let g = [g0, g1, g2, g3];
		let sum: f32 = (0..4).map(|i| wv[i] * g[i].length_squared()).sum();
		if sum < 1e-20 {
			return;
		}
		let gd = damp / h;
		let speed: f32 = if gd > 0.0 { (0..4).map(|i| g[i].dot(p[i] - old[c.v[i] as usize])).sum() } else { 0.0 };
		let k = (-err - gd * speed) / ((1.0 + gd) * sum + c.give * ih2);
		for i in 0..4 {
			// SAFETY: as above
			unsafe { *x.at(c.v[i]) += g[i] * (k * wv[i]) };
		}
	});
}
/// Angle over an edge, as `bend` measures it.
pub fn angle(p: [Vec3; 4]) -> f32 {
	let e = p[1] - p[0];
	let (a, b) = ((p[2] - p[0]).cross(p[2] - p[1]), (p[3] - p[1]).cross(p[3] - p[0]));
	let (a, b) = (a.normalize_or_zero(), b.normalize_or_zero());
	b.cross(a).dot(e.normalize_or_zero()).atan2(a.dot(b))
}

/// Elastic solids (Macklin & Müller 2021): one constraint for the shape, one for the volume, solved together.
#[allow(unsafe_code, clippy::too_many_arguments)]
pub fn tets(c: &Colors<Tet>, x: &mut [Vec3], old: &[Vec3], w: &[f32], h: f32, mu: f32, lambda: f32, damp: f32) {
	let x = Apart::new(x);
	let ih2 = 1.0 / (h * h);
	// the shape term pulls the volume together a little; asking for a little more puts it right
	let rest = 1.0 + mu / lambda;
	c.each(|c| {
		let wv = c.v.map(|v| w[v as usize]);
		// SAFETY: no two constraints of a colour share a particle
		let p = c.v.map(|v| unsafe { *x.at(v) });
		let ds = Mat3::from_cols(p[1] - p[0], p[2] - p[0], p[3] - p[0]);
		let f = ds * c.inv;
		let r = c.inv.transpose();
		// shape: sqrt(tr F'F)
		let s = (f.x_axis.length_squared() + f.y_axis.length_squared() + f.z_axis.length_squared()).sqrt().max(1e-9);
		let gd = f * r * (1.0 / s);
		let gd = [-(gd.x_axis + gd.y_axis + gd.z_axis), gd.x_axis, gd.y_axis, gd.z_axis];
		// volume: det F
		let cof = Mat3::from_cols(f.y_axis.cross(f.z_axis), f.z_axis.cross(f.x_axis), f.x_axis.cross(f.y_axis)) * r;
		let gh = [-(cof.x_axis + cof.y_axis + cof.z_axis), cof.x_axis, cof.y_axis, cof.z_axis];
		let (cd, ch) = (s, f.determinant() - rest);
		let dot = |a: &[Vec3; 4], b: &[Vec3; 4]| (0..4).map(|i| wv[i] * a[i].dot(b[i])).sum::<f32>();
		let (ad, ah) = (ih2 / (mu * c.volume), ih2 / (lambda * c.volume));
		let (m00, m11, m01) = (dot(&gd, &gd) + ad, dot(&gh, &gh) + ah, dot(&gd, &gh));
		let det = m00 * m11 - m01 * m01;
		if det.abs() < 1e-30 {
			return;
		}
		let (ld, lh) = ((-cd * m11 + ch * m01) / det, (-ch * m00 + cd * m01) / det);
		for i in 0..4 {
			let mut d = (gd[i] * ld + gh[i] * lh) * wv[i];
			if damp > 0.0 && wv[i] > 0.0 {
				// what moves against the middle of the tetrahedron calms down
				let o = c.v.map(|v| old[v as usize]);
				let mid = ((p[0] - o[0]) + (p[1] - o[1]) + (p[2] - o[2]) + (p[3] - o[3])) * 0.25;
				d -= ((p[i] - o[i]) - mid) * (damp * h).min(0.5) * 0.25;
			}
			// SAFETY: as above
			unsafe { *x.at(c.v[i]) += d };
		}
	});
}

/// Lists of neighbours, packed: `l[at[i]..at[i + 1]]`.
#[derive(Clone, Default)]
pub struct Near<T> {
	pub at: Vec<u32>,
	pub l: Vec<T>,
}
impl<T: Copy + Default> Near<T> {
	pub fn new(n: usize, pairs: &[(u32, T)]) -> Self {
		let mut at = vec![0u32; n + 1];
		pairs.iter().for_each(|p| at[p.0 as usize + 1] += 1);
		(0..n).for_each(|i| at[i + 1] += at[i]);
		let mut next = at.clone();
		let mut l = vec![T::default(); pairs.len()];
		for (i, t) in pairs {
			l[next[*i as usize] as usize] = *t;
			next[*i as usize] += 1;
		}
		Near { at, l }
	}
	#[inline]
	pub fn of(&self, i: usize) -> &[T] {
		&self.l[self.at[i] as usize..self.at[i + 1] as usize]
	}
}

/// A sum that does not depend on how many threads work on it: pieces of a fixed size, added in order.
pub fn sum(n: usize, f: impl Fn(usize) -> f64 + Sync) -> f64 {
	const PART: usize = 4096;
	let l: Vec<f64> = (0..n.div_ceil(PART)).into_par_iter().map(|k| (k * PART..((k + 1) * PART).min(n)).map(&f).sum()).collect();
	l.into_iter().sum()
}

/// Ways that go straight on: for every edge, in both directions, the points after 1, 2, 4, 8 ... steps and how far it was.
pub struct Runs {
	/// from, first step
	pub half: Vec<(u32, u32)>,
	pub ends: Vec<Vec<(u32, f32)>>,
	/// the half edge that goes the opposite way from the same point
	pub back: Vec<Option<u32>>,
}
pub fn runs(p: &[Vec3], edges: &[[u32; 2]], levels: u32) -> Runs {
	let mut half: Vec<(u32, u32)> = edges.iter().flat_map(|e| [(e[0], e[1]), (e[1], e[0])]).collect();
	half.sort_unstable();
	let near = Near::new(p.len(), &half);
	// the way on from edge a -> b
	let on = |a: u32, b: u32| -> Option<u32> {
		let d = (p[b as usize] - p[a as usize]).normalize_or_zero();
		let best = near.of(b as usize).iter().filter(|c| **c != a).map(|c| (d.dot((p[*c as usize] - p[b as usize]).normalize_or_zero()), *c)).max_by(|x, y| x.0.total_cmp(&y.0).then(y.1.cmp(&x.1)))?;
		(best.0 > 0.8).then_some(best.1)
	};
	let most = 1usize << levels;
	let ends = half
		.par_iter()
		.with_min_len(256)
		.map(|&(a, b)| {
			let mut len = p[a as usize].distance(p[b as usize]);
			let mut out = vec![(b, len)];
			let (mut u, mut v) = (a, b);
			for n in 2..=most {
				let Some(c) = on(u, v).filter(|c| *c != a) else { break };
				len += p[v as usize].distance(p[c as usize]);
				(u, v) = (v, c);
				if n.is_power_of_two() {
					out.push((v, len));
				}
			}
			out
		})
		.collect();
	let back = half.par_iter().with_min_len(256).map(|&(a, b)| on(b, a).and_then(|c| half.binary_search(&(a, c)).ok()).map(|i| i as u32)).collect();
	Runs { half, ends, back }
}
/// Links over 2, 4, 8 ... edges: start, end and the length on the way.
pub fn links(r: &Runs, levels: u32) -> Vec<Vec<(u32, u32, f32)>> {
	(1..=levels as usize)
		.map(|k| {
			let mut l: Vec<(u32, u32, f32)> = r.half.iter().zip(&r.ends).filter_map(|(h, e)| e.get(k).map(|e| (h.0.min(e.0), h.0.max(e.0), e.1))).collect();
			l.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then(a.2.total_cmp(&b.2)));
			l.dedup_by_key(|x| (x.0, x.1));
			l
		})
		.collect()
}
/// A point and two far ones on both sides of it: how far it stands out from the line between them is a curvature.
#[derive(Clone, Copy, Debug)]
pub struct Arch {
	/// middle, one end, other end
	pub v: [u32; 3],
	/// share of the first end
	pub s: f32,
	pub rest: f32,
	pub give: f32,
}
impl Touches for Arch {
	fn verts(&self) -> &[u32] {
		&self.v
	}
}
/// Arches over 2, 4, 8 ... edges to each side. `area` belongs to each point.
pub fn arches(p: &[Vec3], area: &[f32], r: &Runs, levels: u32) -> Vec<Vec<Arch>> {
	(1..=levels as usize)
		.map(|k| {
			let mut l: Vec<Arch> = Vec::new();
			for (i, h) in r.half.iter().enumerate() {
				let Some(j) = r.back[i].filter(|j| *j as usize > i) else { continue };
				let (Some(a), Some(b)) = (r.ends[i].get(k), r.ends[j as usize].get(k)) else { continue };
				if a.0 == b.0 {
					continue;
				}
				let (m, x, y) = (p[h.0 as usize], p[a.0 as usize], p[b.0 as usize]);
				let line = y - x;
				let s = 1.0 - ((m - x).dot(line) / line.length_squared().max(1e-20)).clamp(0.2, 0.8);
				let rest = (x * s + y * (1.0 - s) - m).length();
				// a crooked way measures its crookedness, not the curvature
				if rest < 0.25 * a.1.min(b.1) {
					l.push(Arch { v: [h.0, a.0, b.0], s, rest, give: (a.1 * b.1).powi(2) / 4.0 });
				}
			}
			let mut n = vec![0u32; p.len()];
			l.iter().for_each(|a| n[a.v[0] as usize] += 1);
			for a in &mut l {
				// two directions see all of a curvature; with more each counts less
				a.give *= n[a.v[0] as usize].max(2) as f32 * 0.5 / area[a.v[0] as usize].max(1e-14);
			}
			l
		})
		.collect()
}
#[allow(unsafe_code)]
pub fn arch(c: &Colors<Arch>, x: &mut [Vec3], w: &[f32], h: f32, soft: f32) {
	let x = Apart::new(x);
	let ih2 = soft / (h * h);
	c.each(|c| {
		let wv = c.v.map(|v| w[v as usize]);
		// SAFETY: no two constraints of a colour share a particle
		let [m, a, b] = c.v.map(|v| unsafe { x.at(v) });
		let t = 1.0 - c.s;
		let d = *a * c.s + *b * t - *m;
		let l = d.length();
		let sum = wv[0] + wv[1] * c.s * c.s + wv[2] * t * t;
		if l < 1e-12 || sum == 0.0 {
			return;
		}
		let d = d * ((c.rest - l) / l / (sum + c.give * ih2));
		*m -= d * wv[0];
		*a += d * (wv[1] * c.s);
		*b += d * (wv[2] * t);
	});
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn colours_keep_particles_apart() {
		let l: Vec<Dist> = (0..200u32).flat_map(|i| [1u32, 7, 20].map(|k| Dist { v: [i, (i + k) % 200], rest: 1.0, give: 0.0, rope: false })).collect();
		let c = Colors::new(&l, 200);
		assert_eq!(c.items.len(), 600);
		assert!(c.at.len() < 14);
		for w in c.at.windows(2) {
			let mut seen = [false; 200];
			for d in &c.items[w[0] as usize..w[1] as usize] {
				for v in d.v {
					assert!(!std::mem::replace(&mut seen[v as usize], true));
				}
			}
		}
	}
	#[test]
	fn the_angle_grows_against_its_gradient() {
		// bend pulls a folded pair back to flat
		let mut x = vec![Vec3::ZERO, Vec3::Y, Vec3::new(1.0, 0.5, 0.4), Vec3::new(-1.0, 0.5, 0.4)];
		let old = x.clone();
		let c = Colors::new(&[Bend { v: [0, 1, 2, 3], rest: 0.0, give: 0.0 }], 4);
		assert!(angle([x[0], x[1], x[2], x[3]]).abs() > 0.5);
		for _ in 0..30 {
			bend(&c, &mut x, &old, &[1.0; 4], 0.01, 0.0, 1.0);
		}
		assert!(angle([x[0], x[1], x[2], x[3]]).abs() < 1e-3);
		assert!((x.iter().sum::<Vec3>() - old.iter().sum::<Vec3>()).length() < 1e-4, "nothing pushes it as a whole");
	}
	#[test]
	fn links_run_straight() {
		// a strip of 9 points
		let p: Vec<Vec3> = (0..9).map(|i| Vec3::X * i as f32).collect();
		let e: Vec<[u32; 2]> = (0..8).map(|i| [i, i + 1]).collect();
		let l = links(&runs(&p, &e, 3), 3);
		assert_eq!((l[0].len(), l[1].len(), l[2].len()), (7, 5, 1));
		assert_eq!(l[2][0], (0, 8, 8.0));
	}
}
