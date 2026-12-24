//! How strongly bones pull on vertices: worked out automatically, and changed by hand.
use crate::bvh::{self, Bvh};
use crate::grid::Grid;
use glam::{Mat4, Vec3};
use r3d_core::Mesh;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// A bone as the segment that heats the mesh, in the space of the mesh.
#[derive(Clone, Copy, Debug)]
pub struct Rod {
	pub a: Vec3,
	pub b: Vec3,
}
impl Rod {
	pub fn near(&self, p: Vec3) -> Vec3 {
		let d = self.b - self.a;
		self.a + d * ((p - self.a).dot(d) / d.length_squared().max(1e-20)).clamp(0.0, 1.0)
	}
}

/// The nearest bone alone, weight one. One column per bone.
pub fn nearest(p: &[Vec3], rods: &[Rod]) -> Vec<Vec<f32>> {
	let near: Vec<usize> = p.par_iter().map(|p| (0..rods.len()).min_by(|a, b| rods[*a].near(*p).distance_squared(*p).total_cmp(&rods[*b].near(*p).distance_squared(*p))).unwrap_or(0)).collect();
	(0..rods.len()).into_par_iter().map(|k| near.iter().map(|n| (*n == k) as u32 as f32).collect()).collect()
}

/// Vertices at the same place are one: seams and pieces that touch do not stop the heat.
fn weld(p: &[Vec3]) -> (Vec<u32>, Vec<Vec3>) {
	let (a, b) = p.iter().fold((Vec3::MAX, Vec3::MIN), |b, p| (b.0.min(*p), b.1.max(*p)));
	let s = 1.0 / ((b - a).max_element() * 2e-6).max(1e-9);
	let mut seen: FxHashMap<[i32; 3], u32> = FxHashMap::with_capacity_and_hasher(p.len(), Default::default());
	let mut out = Vec::with_capacity(p.len());
	let map = p
		.iter()
		.map(|p| {
			*seen.entry(((*p - a) * s).round().as_ivec3().to_array()).or_insert_with(|| {
				out.push(*p);
				out.len() as u32 - 1
			})
		})
		.collect();
	(map, out)
}
/// Heat flowing out of the bones along the surface: Baran and Popovic, "Automatic Rigging and Animation of 3D Characters",
/// 2007. Solves (K + M H) w = M H p, with K the cotangent stiffness, M the area of a vertex and H one over the squared
/// distance to the nearest bone it can see. One column per bone.
pub fn heat(m: &Mesh, rods: &[Rod]) -> Vec<Vec<f32>> {
	let (map, p) = weld(&m.positions);
	let n = p.len();
	if n == 0 || rods.is_empty() {
		return vec![vec![0.0; m.verts()]; rods.len()];
	}
	let mut tris: Vec<[u32; 3]> = Vec::with_capacity(m.triangles());
	m.triangulate(|_, t| {
		let t = t.map(|c| map[m.corner_verts[c as usize] as usize]);
		if t[0] != t[1] && t[1] != t[2] && t[2] != t[0] {
			tris.push(t);
		}
	});
	// stiffness and area
	let mut area = vec![0f32; n];
	let mut links: Vec<(u32, u32, f32)> = Vec::with_capacity(tris.len() * 6);
	for t in &tris {
		let q = t.map(|i| p[i as usize]);
		let s = (q[1] - q[0]).cross(q[2] - q[0]).length();
		for k in 0..3 {
			let (a, b, c) = (k, (k + 1) % 3, (k + 2) % 3);
			area[t[a] as usize] += s / 6.0;
			// half the cotangent of the angle opposite to edge b-c
			let w = 0.5 * (q[b] - q[a]).dot(q[c] - q[a]) / s.max(1e-20);
			links.push((t[b], t[c], w));
			links.push((t[c], t[b], w));
		}
	}
	// loose edges carry heat too: wires, hair cards made of lines
	if tris.is_empty() {
		for e in m.edges.iter() {
			let [a, b] = e.map(|v| map[v as usize]);
			if a != b {
				let l = p[a as usize].distance(p[b as usize]).max(1e-9);
				links.push((a, b, 1.0 / l));
				links.push((b, a, 1.0 / l));
				area[a as usize] += 0.5 * l;
				area[b as usize] += 0.5 * l;
			}
		}
	}
	links.par_sort_unstable_by_key(|l| ((l.0 as u64) << 32) | l.1 as u64);
	let mut start = vec![0u32; n + 1];
	let (mut to, mut off): (Vec<u32>, Vec<f32>) = (Vec::with_capacity(links.len() / 2), Vec::with_capacity(links.len() / 2));
	let mut last = (u32::MAX, u32::MAX);
	for (a, b, w) in links {
		if (a, b) == last {
			*off.last_mut().unwrap() += w;
		} else {
			last = (a, b);
			to.push(b);
			off.push(w);
			start[a as usize + 1] += 1;
		}
	}
	(0..n).for_each(|i| start[i + 1] += start[i]);
	// very flat triangles give large or negative weights; bounded positive ones keep the result between 0 and 1
	off.iter_mut().for_each(|w| *w = w.clamp(1e-3, 1e3));
	let mean = area.iter().sum::<f32>() / n as f32;
	area.iter_mut().for_each(|a| *a = a.max(mean * 1e-3).max(1e-20));

	// connected pieces, so that none of them stays cold
	let mut piece = vec![u32::MAX; n];
	let mut pieces = 0;
	for i in 0..n {
		if piece[i] != u32::MAX {
			continue;
		}
		let mut stack = vec![i as u32];
		piece[i] = pieces;
		while let Some(v) = stack.pop() {
			for &w in &to[start[v as usize] as usize..start[v as usize + 1] as usize] {
				if piece[w as usize] == u32::MAX {
					piece[w as usize] = pieces;
					stack.push(w);
				}
			}
		}
		pieces += 1;
	}
	let tree = Bvh::from_tris(tris.iter().map(|t| t.map(|i| p[i as usize])).collect(), tris.iter().map(|t| (*t, 0)).collect());
	// nearest bones: the ones it sees, and whether it sees any
	let source: Vec<(f32, Vec<u32>, bool)> = p
		.par_iter()
		.with_min_len(256)
		.map(|v| {
			let mut d: Vec<(f32, u32)> = rods.iter().enumerate().map(|(i, r)| (r.near(*v).distance(*v), i as u32)).collect();
			let few = d.len().min(6);
			if few < d.len() {
				d.select_nth_unstable_by(few, |a, b| a.0.total_cmp(&b.0));
				d.truncate(few + 1);
			}
			d.sort_by(|a, b| a.0.total_cmp(&b.0));
			let seen = d.iter().find(|(l, i)| {
				let q = rods[*i as usize].near(*v);
				let way = q - *v;
				*l < 1e-6 || !tree.ray(*v + way * 1e-3, way, 0.998, true).is_some_and(|h| h.t < 0.998)
			});
			let (l, _) = *seen.unwrap_or(&d[0]);
			// bones that meet in a joint are equally near
			let same = d.iter().filter(|x| (x.0 - l).abs() <= 1e-3 * l + 1e-7).map(|x| x.1).collect();
			(l, same, seen.is_some())
		})
		.collect();
	let mut warm = vec![false; pieces as usize];
	source.iter().enumerate().for_each(|(i, s)| warm[piece[i] as usize] |= s.2);
	let heat: Vec<f32> = (0..n)
		.map(|i| {
			let (d, _, seen) = &source[i];
			if *seen || !warm[piece[i] as usize] { area[i] / (d * d).max(1e-12) } else { 0.0 }
		})
		.collect();
	let diag: Vec<f32> = (0..n).map(|i| heat[i] + off[start[i] as usize..start[i + 1] as usize].iter().sum::<f32>()).collect();
	let a = Sparse { start, to, off, diag };
	// one over the length over which heat dies away
	let decay: Vec<f32> = (0..n).map(|i| (heat[i] / area[i]).sqrt()).collect();
	let bones: Vec<usize> = (0..rods.len()).collect();
	// eight bones at a time
	bones
		.par_chunks(LANES)
		.flat_map_iter(|set| {
			let mine = |k: &u32| (*k as usize).checked_sub(set[0]).filter(|k| *k < set.len());
			// the part of the mesh they reach: beyond, their weight is less than a thousandth
			let mut cost = vec![f32::MAX; n];
			let mut heap: BinaryHeap<(Reverse<u32>, u32)> = BinaryHeap::new();
			for (i, s) in source.iter().enumerate() {
				if heat[i] > 0.0 && s.1.iter().any(|k| mine(k).is_some()) {
					cost[i] = 0.0;
					heap.push((Reverse(0), i as u32));
				}
			}
			while let Some((Reverse(c), v)) = heap.pop() {
				let c = f32::from_bits(c);
				let v = v as usize;
				if c > cost[v] {
					continue;
				}
				for k in a.start[v] as usize..a.start[v + 1] as usize {
					let w = a.to[k] as usize;
					let e = c + p[v].distance(p[w]) * 0.5 * (decay[v] + decay[w]);
					if e < cost[w] && e < 7.0 {
						cost[w] = e;
						// the bits of positive numbers are in the order of the numbers
						heap.push((Reverse(e.to_bits()), w as u32));
					}
				}
			}
			let here: Vec<u32> = (0..n as u32).filter(|i| cost[*i as usize] < f32::MAX).collect();
			let part = a.part(&here, n);
			let mut share = vec![[0f32; LANES]; here.len()];
			for (i, x) in here.iter().zip(&mut share) {
				if heat[*i as usize] > 0.0 {
					let s = &source[*i as usize].1;
					s.iter().filter_map(mine).for_each(|k| x[k] = 1.0 / s.len() as f32);
				}
			}
			let b: Vec<Lane> = here.iter().zip(&share).map(|(i, s)| s.map(|s| s * heat[*i as usize])).collect();
			let x = part.solve(&b, share);
			let mut place = vec![u32::MAX; n];
			here.iter().enumerate().for_each(|(k, i)| place[*i as usize] = k as u32);
			let map = &map;
			(0..set.len()).map(move |k| map.iter().map(|v| x.get(place[*v as usize] as usize).map_or(0.0, |x| x[k].clamp(0.0, 1.0))).collect::<Vec<f32>>()).collect::<Vec<_>>()
		})
		.collect()
}

const LANES: usize = 8;
type Lane = [f32; LANES];
/// Symmetric, positive: `diag[i] x[i] - sum off * x[to]`.
struct Sparse {
	start: Vec<u32>,
	to: Vec<u32>,
	off: Vec<f32>,
	diag: Vec<f32>,
}
impl Sparse {
	/// Some of the rows; what they are tied to outside is held at zero.
	fn part(&self, rows: &[u32], n: usize) -> Sparse {
		let mut place = vec![u32::MAX; n];
		rows.iter().enumerate().for_each(|(k, i)| place[*i as usize] = k as u32);
		let mut s = Sparse { start: vec![0], to: Vec::new(), off: Vec::new(), diag: Vec::with_capacity(rows.len()) };
		for i in rows {
			let i = *i as usize;
			for k in self.start[i] as usize..self.start[i + 1] as usize {
				if place[self.to[k] as usize] != u32::MAX {
					s.to.push(place[self.to[k] as usize]);
					s.off.push(self.off[k]);
				}
			}
			s.start.push(s.to.len() as u32);
			s.diag.push(self.diag[i]);
		}
		s
	}
	fn apply(&self, x: &[Lane], y: &mut [Lane]) {
		y.par_iter_mut().enumerate().with_min_len(8192).for_each(|(i, y)| {
			let mut s = [0f32; LANES];
			for k in self.start[i] as usize..self.start[i + 1] as usize {
				let (w, v) = (self.off[k], &x[self.to[k] as usize]);
				for l in 0..LANES {
					s[l] += w * v[l];
				}
			}
			for l in 0..LANES {
				y[l] = self.diag[i] * x[i][l] - s[l];
			}
		});
	}
	/// Conjugate gradients with the diagonal as preconditioner, for eight right sides at once, starting from `x`.
	fn solve(&self, b: &[Lane], mut x: Vec<Lane>) -> Vec<Lane> {
		let n = b.len();
		let mut r = vec![[0f32; LANES]; n];
		self.apply(&x, &mut r);
		r.iter_mut().zip(b).for_each(|(r, b)| (0..LANES).for_each(|l| r[l] = b[l] - r[l]));
		let mut p: Vec<Lane> = r.iter().zip(&self.diag).map(|(r, d)| r.map(|r| r / d)).collect();
		let mut ap = vec![[0f32; LANES]; n];
		// r . z with z = r / diag
		let dot = |r: &[Lane]| {
			let mut s = [0f64; LANES];
			for (r, d) in r.iter().zip(&self.diag) {
				let q = 1.0 / d;
				for l in 0..LANES {
					s[l] += (r[l] * r[l] * q) as f64;
				}
			}
			s
		};
		let mut rz = dot(&r);
		let goal = dot(b).map(|v| v * 1e-7);
		for _ in 0..2000 {
			if (0..LANES).all(|l| rz[l] <= goal[l]) {
				break;
			}
			self.apply(&p, &mut ap);
			let mut pap = [0f64; LANES];
			for (p, q) in p.iter().zip(&ap) {
				for l in 0..LANES {
					pap[l] += (p[l] * q[l]) as f64;
				}
			}
			let alpha: Lane = std::array::from_fn(|l| if rz[l] > goal[l] && pap[l] > 0.0 { (rz[l] / pap[l]) as f32 } else { 0.0 });
			for i in 0..n {
				for l in 0..LANES {
					x[i][l] += alpha[l] * p[i][l];
					r[i][l] -= alpha[l] * ap[i][l];
				}
			}
			let new = dot(&r);
			let beta: Lane = std::array::from_fn(|l| if rz[l] > 0.0 && alpha[l] != 0.0 { (new[l] / rz[l]) as f32 } else { 0.0 });
			for i in 0..n {
				let q = 1.0 / self.diag[i];
				for l in 0..LANES {
					p[i][l] = r[i][l] * q + beta[l] * p[i][l];
				}
			}
			rz = new;
		}
		x
	}
}

// ---- changing weights. `c` holds one column per group; `on` says which vertices may change

pub type On<'a> = &'a (dyn Fn(usize) -> bool + Sync);

/// Visit the weights of every vertex as a row, in parallel, and write them back.
pub fn rows(c: &mut [Vec<f32>], on: On, f: impl Fn(usize, &mut [f32]) + Sync) {
	const PART: usize = 2048;
	let n = c.first().map_or(0, |c| c.len());
	let k = c.len();
	// columns cut into the same parts, so that every thread has its own rows
	let mut parts: Vec<Vec<&mut [f32]>> = (0..n.div_ceil(PART)).map(|_| Vec::with_capacity(k)).collect();
	for col in c.iter_mut() {
		for (part, s) in parts.iter_mut().zip(col.chunks_mut(PART)) {
			part.push(s);
		}
	}
	parts.into_par_iter().enumerate().for_each(|(at, mut part)| {
		let mut row = vec![0f32; k];
		for i in 0..part.first().map_or(0, |p| p.len()) {
			let v = at * PART + i;
			if !on(v) {
				continue;
			}
			row.iter_mut().zip(&part).for_each(|(r, p)| *r = p[i]);
			f(v, &mut row);
			part.iter_mut().zip(&row).for_each(|(p, r)| p[i] = *r);
		}
	});
}
/// Make the weights of every vertex add up to one. Locked groups keep theirs.
pub fn normalize(c: &mut [Vec<f32>], locked: &[bool], on: On) {
	rows(c, on, |_, r| normalize_row(r, locked));
}
pub fn normalize_row(r: &mut [f32], locked: &[bool]) {
	let (mut fixed, mut free) = (0.0, 0.0);
	for (w, l) in r.iter().zip(locked) {
		*if *l { &mut fixed } else { &mut free } += w;
	}
	if free > 0.0 {
		let k = (1.0 - fixed).max(0.0) / free;
		r.iter_mut().zip(locked).filter(|x| !x.1).for_each(|(w, _)| *w *= k);
	}
}
/// Keep only the strongest groups of a vertex.
pub fn limit_row(r: &mut [f32], locked: &[bool], most: usize) -> usize {
	let used = r.iter().filter(|w| **w > 0.0).count();
	if used <= most {
		return 0;
	}
	let mut order: Vec<usize> = (0..r.len()).filter(|i| r[*i] > 0.0 && !locked[*i]).collect();
	order.sort_by(|a, b| r[*a].total_cmp(&r[*b]));
	let drop = (used - most).min(order.len());
	order[..drop].iter().for_each(|i| r[*i] = 0.0);
	drop
}
/// The same without a step from one vertex to the next where the order changes: what is hardly stronger than the strongest
/// one left out fades away. Weights below `least` go as well.
pub fn fade_row(r: &mut [f32], most: usize, least: f32) {
	let mut l: Vec<f32> = r.iter().copied().filter(|w| *w > 0.0).collect();
	l.sort_unstable_by(|a, b| b.total_cmp(a));
	let t = l.get(most).copied().unwrap_or(0.0).max(least);
	if t <= 0.0 || l.is_empty() {
		return;
	}
	if l[0] < 1.02 * t {
		// all alike
		limit_row(r, &vec![false; r.len()], most);
	} else {
		r.iter_mut().for_each(|w| *w *= ((*w - t) / t).clamp(0.0, 1.0));
	}
}
#[test]
fn no_step_where_the_order_changes() {
	let row = |e: f32| {
		let mut r = [0.35, 0.3, 0.17 + e, 0.17 - e, 0.004];
		fade_row(&mut r, 3, 0.005);
		normalize_row(&mut r, &[false; 5]);
		r
	};
	let (a, b) = (row(1e-4), row(-1e-4));
	assert!(a.iter().zip(&b).all(|(a, b)| (a - b).abs() < 1e-3) && a.iter().filter(|w| **w > 0.0).count() <= 3, "{a:?} {b:?}");
	assert!(a[0] > a[1] && (a.iter().sum::<f32>() - 1.0).abs() < 1e-6);
	let mut r = [0.25; 4];
	fade_row(&mut r, 2, 0.0);
	assert_eq!(r.iter().filter(|w| **w > 0.0).count(), 2);
}
/// Neighbours over edges: starts and lists.
pub fn neighbours(m: &Mesh) -> (Vec<u32>, Vec<u32>) {
	let n = m.verts();
	let mut start = vec![0u32; n + 1];
	for e in m.edges.iter() {
		e.iter().for_each(|v| start[*v as usize + 1] += 1);
	}
	(0..n).for_each(|i| start[i + 1] += start[i]);
	let mut at = start.clone();
	let mut to = vec![0u32; 2 * m.edges.len()];
	for [a, b] in m.edges.iter() {
		to[at[*a as usize] as usize] = *b;
		at[*a as usize] += 1;
		to[at[*b as usize] as usize] = *a;
		at[*b as usize] += 1;
	}
	(start, to)
}
/// Mean with the neighbours. `expand` above 0 prefers the larger weights, below the smaller ones.
pub fn smooth(m: &Mesh, c: &mut [Vec<f32>], on: On, factor: f32, repeat: usize, expand: f32) {
	let (start, to) = neighbours(m);
	c.par_iter_mut().for_each(|c| {
		if c.iter().all(|w| *w == 0.0) {
			return;
		}
		let mut old = c.clone();
		for _ in 0..repeat {
			c.par_iter_mut().enumerate().with_min_len(8192).for_each(|(i, w)| {
				let l = &to[start[i] as usize..start[i + 1] as usize];
				if l.is_empty() || !on(i) {
					return;
				}
				let (mut s, mut lo, mut hi) = (0.0, f32::MAX, f32::MIN);
				for k in l {
					let v = old[*k as usize];
					(s, lo, hi) = (s + v, lo.min(v), hi.max(v));
				}
				let mean = s / l.len() as f32;
				let goal = if expand > 0.0 { mean + (hi.max(mean) - mean) * expand } else { mean + (mean - lo.min(mean)) * expand };
				*w = old[i] + (goal - old[i]) * factor;
			});
			old.copy_from_slice(c);
		}
	});
}
/// Weights of a mesh at the places of another one. `to` takes points of the other mesh into the space of `from`.
pub fn transfer(from: &Mesh, c: &[&[f32]], points: &[Vec3], to: Mat4, vertex: bool, far: f32) -> Vec<Vec<f32>> {
	let picks: Vec<([u32; 3], [f32; 3])> = if vertex || from.faces() == 0 {
		let g = Grid::fitted(&from.positions);
		let size = from.bounds().map_or(1.0, |b| b.0.distance(b.1)).max(1e-9);
		points
			.par_iter()
			.map(|p| {
				let p = to.transform_point3(*p);
				let mut r = size * 0.01;
				loop {
					if let Some(i) = g.nearest(&from.positions, p, r.min(far)) {
						break ([i; 3], [1.0, 0.0, 0.0]);
					}
					if r >= far || r > size * 1e4 || from.verts() == 0 {
						break ([0; 3], [0.0; 3]);
					}
					r *= 3.0;
				}
			})
			.collect()
	} else {
		let tree = bvh::bvh_of(from);
		points
			.par_iter()
			.map(|p| match tree.nearest(to.transform_point3(*p), far) {
				Some(h) => (tree.corners[h.tri].0.map(|c| from.corner_verts[c as usize]), h.bary.to_array()),
				None => ([0; 3], [0.0; 3]),
			})
			.collect()
	};
	c.par_iter().map(|c| picks.iter().map(|(v, w)| (0..3).map(|k| c[v[k] as usize] * w[k]).sum()).collect()).collect()
}
/// For every vertex the one on the other side of the plane x = 0 (or y, z), if there is one.
pub fn mirror_map(p: &[Vec3], axis: usize, tolerance: f32) -> Vec<Option<u32>> {
	let g = Grid::fitted(p);
	p.par_iter()
		.map(|v| {
			let mut q = *v;
			q[axis] = -q[axis];
			g.nearest(p, q, tolerance)
		})
		.collect()
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Falloff {
	Smooth,
	Sphere,
	Root,
	Sharp,
	Linear,
	Constant,
}
impl Falloff {
	pub fn named(s: &str) -> Option<Self> {
		Some(match s {
			"smooth" | "" => Self::Smooth,
			"sphere" => Self::Sphere,
			"root" => Self::Root,
			"sharp" => Self::Sharp,
			"linear" => Self::Linear,
			"constant" => Self::Constant,
			_ => return None,
		})
	}
	/// `d` is 0 in the middle and 1 at the rim.
	pub fn at(self, d: f32) -> f32 {
		if d >= 1.0 {
			return 0.0;
		}
		let u = 1.0 - d;
		match self {
			Self::Smooth => u * u * (3.0 - 2.0 * u),
			Self::Sphere => (1.0 - d * d).sqrt(),
			Self::Root => u.sqrt(),
			Self::Sharp => u * u,
			Self::Linear => u,
			Self::Constant => 1.0,
		}
	}
}
#[cfg(test)]
pub(crate) mod tests {
	use super::*;
	/// A closed tube along Z.
	pub fn tube(n: usize, k: usize, r: f32, len: f32) -> Mesh {
		let mut p = Vec::new();
		let mut f: Vec<Vec<u32>> = Vec::new();
		for j in 0..=k {
			for i in 0..n {
				let a = std::f32::consts::TAU * i as f32 / n as f32;
				p.push(Vec3::new(r * a.cos(), r * a.sin(), len * j as f32 / k as f32));
			}
		}
		for j in 0..k {
			for i in 0..n {
				let (a, b) = (j * n + i, j * n + (i + 1) % n);
				f.push(vec![a as u32, b as u32, (b + n) as u32, (a + n) as u32]);
			}
		}
		f.push((0..n as u32).rev().collect());
		f.push(((k * n) as u32..((k + 1) * n) as u32).collect());
		Mesh::from_faces("tube", p, &f)
	}
	#[test]
	fn heat_adds_up_and_goes_over_at_the_joint() {
		let m = tube(24, 60, 0.3, 4.0);
		let rods = [Rod { a: Vec3::ZERO, b: Vec3::Z * 2.0 }, Rod { a: Vec3::Z * 2.0, b: Vec3::Z * 4.0 }];
		let w = heat(&m, &rods);
		let mut last = 2.0;
		for j in 0..=60 {
			let v = j * 24;
			assert!((w[0][v] + w[1][v] - 1.0).abs() < 1e-3, "{}", w[0][v] + w[1][v]);
			assert!(w[0][v] <= last + 1e-4, "falls along the tube");
			last = w[0][v];
			// the same all around
			assert!((0..24).all(|i| (w[0][v + i] - w[0][v]).abs() < 0.01));
		}
		assert!((w[0][30 * 24] - 0.5).abs() < 0.02 && w[0][0] > 0.98 && w[1][60 * 24] > 0.98);
		// the exact solution on an infinite tube: 1 - exp(-x / d) / 2 at x from the joint
		let x: f32 = 0.4;
		let row = 24 * 24;
		assert!((w[0][row] - (1.0 - 0.5 * (-x / 0.3).exp())).abs() < 0.03, "{}", w[0][row]);
	}
	#[test]
	fn heat_does_not_jump_through_the_air() {
		// two legs side by side; the bone of one is nearer to the inside of the other only through its own surface
		let a = tube(16, 20, 0.2, 2.0);
		let mut p = a.positions.to_vec();
		p.extend(a.positions.iter().map(|p| *p + Vec3::X * 0.45));
		let mut f: Vec<Vec<u32>> = (0..a.faces()).map(|f| a.face_verts(f).to_vec()).collect();
		f.extend((0..a.faces()).map(|f| a.face_verts(f).iter().map(|v| v + a.verts() as u32).collect()));
		let m = Mesh::from_faces("legs", p, &f);
		// the second bone does not lie in the middle of its leg
		let rods = [Rod { a: Vec3::new(0.15, 0.0, 0.1), b: Vec3::new(0.15, 0.0, 1.9) }, Rod { a: Vec3::new(0.6, 0.0, 0.1), b: Vec3::new(0.6, 0.0, 1.9) }];
		let w = heat(&m, &rods);
		let n = a.verts();
		assert!((0..n).all(|i| w[0][i] > 0.99) && (n..2 * n).all(|i| w[1][i] > 0.99));
	}
	#[test]
	fn rows_normalize_limit_smooth() {
		let mut c = vec![vec![0.5; 5000], vec![0.25; 5000], vec![0.1; 5000]];
		normalize(&mut c, &[false, false, true], &|i| i != 7);
		assert!((c[0][0] - 0.6).abs() < 1e-6 && (c[1][4999] - 0.3).abs() < 1e-6 && c[2][3] == 0.1 && c[0][7] == 0.5);
		let mut r = [0.5, 0.1, 0.3, 0.2];
		assert_eq!(limit_row(&mut r, &[false; 4], 2), 2);
		assert_eq!(r, [0.5, 0.0, 0.3, 0.0]);
		let m = tube(8, 20, 1.0, 1.0);
		let mut c = vec![(0..m.verts()).map(|i| (i < 80) as u32 as f32).collect::<Vec<f32>>()];
		smooth(&m, &mut c, &|_| true, 0.5, 10, 0.0);
		assert!(c[0].iter().all(|w| (0.0..=1.0).contains(w)) && c[0][76] < 0.9 && c[0][84] > 0.1);
	}
	#[test]
	#[ignore]
	fn bench_heat() {
		let m = tube(200, 250, 0.3, 30.0);
		let rods: Vec<Rod> = (0..60).map(|i| Rod { a: Vec3::Z * i as f32 * 0.5, b: Vec3::Z * (i + 1) as f32 * 0.5 }).collect();
		let t = std::time::Instant::now();
		let w = heat(&m, &rods);
		eprintln!("heat weights, {} vertices, 60 bones: {:.0} ms", m.verts(), t.elapsed().as_secs_f64() * 1000.0);
		assert!((w.iter().map(|w| w[777]).sum::<f32>() - 1.0).abs() < 1e-2);
	}
}
