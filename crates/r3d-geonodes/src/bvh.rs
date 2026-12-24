//! A tree of boxes over triangles or points, for nearest things and rays on the processor.
use glam::{Vec3, Vec3A};
use r3d_core::Buf;
use rayon::prelude::*;

enum Prims {
	Tris(Vec<[Vec3; 3]>),
	Points(Buf<Vec3>),
}
#[derive(Clone, Copy, Default)]
struct Node {
	min: Vec3,
	/// first entry of a leaf, or the right child (the left one follows its parent)
	at: u32,
	max: Vec3,
	count: u32,
}
pub struct Bvh {
	prims: Prims,
	nodes: Vec<Node>,
	order: Vec<u32>,
}
#[derive(Clone, Copy, Debug)]
pub struct Near {
	pub prim: u32,
	pub dist2: f32,
	pub point: Vec3,
	/// weights of the corners
	pub bary: Vec3,
}
#[derive(Clone, Copy, Debug)]
pub struct Hit {
	pub prim: u32,
	pub t: f32,
	pub bary: Vec3,
}
const LEAF: usize = 4;
fn node_count(n: usize) -> usize {
	// halves differ by one at most, so two sizes per level are enough
	fn go(n: usize) -> (usize, usize) {
		// nodes for n and for n + 1
		if n < LEAF {
			return (1, 1);
		}
		if n == LEAF {
			return (1, 1 + go(LEAF / 2).0 + go(LEAF / 2).1);
		}
		let (a, b) = go(n / 2);
		if n.is_multiple_of(2) { (1 + 2 * a, 1 + a + b) } else { (1 + a + b, 1 + 2 * b) }
	}
	go(n).0
}

impl Bvh {
	pub fn new(tris: Vec<[Vec3; 3]>) -> Bvh {
		let n = tris.len();
		Self::build(Prims::Tris(tris), n)
	}
	pub fn points(p: &Buf<Vec3>) -> Bvh {
		Self::build(Prims::Points(p.clone()), p.len())
	}
	fn build(prims: Prims, n: usize) -> Bvh {
		let mid = |i: u32| match &prims {
			Prims::Tris(t) => (t[i as usize][0] + t[i as usize][1] + t[i as usize][2]) / 3.0,
			Prims::Points(p) => p[i as usize],
		};
		// the middle travels with the number, so that sorting does not jump around in memory
		let mut items: Vec<(Vec3, u32)> = crate::cols::par(n, |i| (mid(i as u32), i as u32));
		let mut nodes = vec![Node::default(); if n == 0 { 0 } else { node_count(n) }];
		if n > 0 {
			fill(&prims, &mut items, 0, &mut nodes, 0);
		}
		Bvh { prims, nodes, order: items.into_iter().map(|x| x.1).collect() }
	}
	pub fn is_empty(&self) -> bool {
		self.nodes.is_empty()
	}
	/// The nearest thing within `max` for which `ok` says yes.
	pub fn nearest(&self, p: Vec3, max: f32, ok: impl Fn(u32) -> bool) -> Option<Near> {
		let mut best = Near { prim: u32::MAX, dist2: if max.is_finite() { max * max } else { f32::MAX }, point: Vec3::ZERO, bary: Vec3::X };
		if self.nodes.is_empty() {
			return None;
		}
		let mut stack = [(0u32, 0.0f32); 64];
		let mut top = 1;
		while top > 0 {
			top -= 1;
			let (i, d) = stack[top];
			if d > best.dist2 {
				continue;
			}
			let n = &self.nodes[i as usize];
			if n.count > 0 {
				for &k in &self.order[n.at as usize..(n.at + n.count) as usize] {
					let (q, b) = match &self.prims {
						Prims::Tris(t) => closest(p, &t[k as usize]),
						Prims::Points(v) => (v[k as usize], Vec3::X),
					};
					let d = q.distance_squared(p);
					if (d < best.dist2 || (best.prim == u32::MAX && d <= best.dist2)) && ok(k) {
						best = Near { prim: k, dist2: d, point: q, bary: b };
					}
				}
				continue;
			}
			let (a, b) = (i + 1, n.at);
			let (da, db) = (self.box_dist(a, p), self.box_dist(b, p));
			let ((x, dx), (y, dy)) = if da < db { ((b, db), (a, da)) } else { ((a, da), (b, db)) };
			stack[top] = (x, dx);
			stack[top + 1] = (y, dy);
			top += 2;
		}
		(best.prim != u32::MAX).then_some(best)
	}
	fn box_dist(&self, i: u32, p: Vec3) -> f32 {
		let n = &self.nodes[i as usize];
		(n.min - p).max(p - n.max).max(Vec3::ZERO).length_squared()
	}
	/// Everything closer than `r`.
	pub fn within(&self, p: Vec3, r: f32, mut f: impl FnMut(u32, f32)) {
		if self.nodes.is_empty() {
			return;
		}
		let (mut stack, r2) = (vec![0u32], r * r);
		while let Some(i) = stack.pop() {
			if self.box_dist(i, p) > r2 {
				continue;
			}
			let n = &self.nodes[i as usize];
			if n.count > 0 {
				for &k in &self.order[n.at as usize..(n.at + n.count) as usize] {
					let q = match &self.prims {
						Prims::Tris(t) => closest(p, &t[k as usize]).0,
						Prims::Points(v) => v[k as usize],
					};
					let d = q.distance_squared(p);
					if d <= r2 {
						f(k, d);
					}
				}
			} else {
				stack.push(i + 1);
				stack.push(n.at);
			}
		}
	}
	/// First triangle along a ray.
	pub fn ray(&self, o: Vec3, d: Vec3, max: f32) -> Option<Hit> {
		self.cast(o, d, max, |_| true)
	}
	pub fn cast(&self, o: Vec3, d: Vec3, max: f32, mut ok: impl FnMut(&Hit) -> bool) -> Option<Hit> {
		let Prims::Tris(tris) = &self.prims else { return None };
		if self.nodes.is_empty() || d == Vec3::ZERO {
			return None;
		}
		let inv = Vec3A::ONE / Vec3A::from(d);
		let oo = Vec3A::from(o);
		let enter = |i: u32, max: f32| {
			let n = &self.nodes[i as usize];
			let (a, b) = ((Vec3A::from(n.min) - oo) * inv, (Vec3A::from(n.max) - oo) * inv);
			let near = a.min(b).max_element().max(0.0);
			let far = a.max(b).min_element().min(max);
			if near <= far * (1.0 + 4e-7) { near } else { f32::MAX }
		};
		let mut best: Option<Hit> = None;
		let mut far = max;
		let mut stack = [(0u32, 0.0f32); 64];
		let mut top = 1;
		while top > 0 {
			top -= 1;
			let (i, t) = stack[top];
			if t > far {
				continue;
			}
			let n = &self.nodes[i as usize];
			if n.count > 0 {
				for &k in &self.order[n.at as usize..(n.at + n.count) as usize] {
					if let Some((t, b)) = hit(o, d, &tris[k as usize]).filter(|h| h.0 >= 0.0 && h.0 <= far) {
						let h = Hit { prim: k, t, bary: b };
						if ok(&h) {
							far = t;
							best = Some(h);
						}
					}
				}
				continue;
			}
			let (a, b) = (i + 1, n.at);
			let (ta, tb) = (enter(a, far), enter(b, far));
			let ((x, tx), (y, ty)) = if ta < tb { ((b, tb), (a, ta)) } else { ((a, ta), (b, tb)) };
			if tx < f32::MAX {
				stack[top] = (x, tx);
				top += 1;
			}
			if ty < f32::MAX {
				stack[top] = (y, ty);
				top += 1;
			}
		}
		best
	}
}
fn fill(prims: &Prims, items: &mut [(Vec3, u32)], first: usize, nodes: &mut [Node], base: usize) -> (Vec3, Vec3) {
	let n = items.len();
	if n <= LEAF {
		let (mut a, mut b) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
		for (p, i) in items.iter() {
			match prims {
				Prims::Tris(t) => {
					for p in &t[*i as usize] {
						a = a.min(*p);
						b = b.max(*p);
					}
				}
				Prims::Points(_) => {
					a = a.min(*p);
					b = b.max(*p);
				}
			}
		}
		nodes[0] = Node { min: a, max: b, at: first as u32, count: n as u32 };
		return (a, b);
	}
	let (a, b) = if n > 1 << 15 {
		items.par_iter().with_min_len(1 << 13).fold(|| (Vec3::INFINITY, Vec3::NEG_INFINITY), |(a, b), x| (a.min(x.0), b.max(x.0))).reduce(|| (Vec3::INFINITY, Vec3::NEG_INFINITY), |x, y| (x.0.min(y.0), x.1.max(y.1)))
	} else {
		items.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(a, b), x| (a.min(x.0), b.max(x.0)))
	};
	let s = b - a;
	let axis = if s.x >= s.y && s.x >= s.z { 0 } else if s.y >= s.z { 1 } else { 2 };
	let half = n / 2;
	items.select_nth_unstable_by(half, |x, y| x.0[axis].total_cmp(&y.0[axis]));
	let left = node_count(half);
	let (me, rest) = nodes.split_first_mut().unwrap();
	let (ln, rn) = rest.split_at_mut(left);
	let (li, ri) = items.split_at_mut(half);
	let right = base + 1 + left;
	let (x, y) = if n > 1 << 12 {
		rayon::join(|| fill(prims, li, first, ln, base + 1), || fill(prims, ri, first + half, rn, right))
	} else {
		(fill(prims, li, first, ln, base + 1), fill(prims, ri, first + half, rn, right))
	};
	*me = Node { min: x.0.min(y.0), max: x.1.max(y.1), at: right as u32, count: 0 };
	(me.min, me.max)
}
/// Closest point of a triangle with its corner weights (Ericson, Real-Time Collision Detection, 5.1.5).
pub fn closest(p: Vec3, t: &[Vec3; 3]) -> (Vec3, Vec3) {
	let [a, b, c] = *t;
	let (ab, ac, ap) = (b - a, c - a, p - a);
	let (d1, d2) = (ab.dot(ap), ac.dot(ap));
	if d1 <= 0.0 && d2 <= 0.0 {
		return (a, Vec3::X);
	}
	let bp = p - b;
	let (d3, d4) = (ab.dot(bp), ac.dot(bp));
	if d3 >= 0.0 && d4 <= d3 {
		return (b, Vec3::Y);
	}
	let vc = d1 * d4 - d3 * d2;
	if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 && d1 - d3 > 0.0 {
		let v = d1 / (d1 - d3);
		return (a + ab * v, Vec3::new(1.0 - v, v, 0.0));
	}
	let cp = p - c;
	let (d5, d6) = (ab.dot(cp), ac.dot(cp));
	if d6 >= 0.0 && d5 <= d6 {
		return (c, Vec3::Z);
	}
	let vb = d5 * d2 - d1 * d6;
	if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 && d2 - d6 > 0.0 {
		let w = d2 / (d2 - d6);
		return (a + ac * w, Vec3::new(1.0 - w, 0.0, w));
	}
	let va = d3 * d6 - d5 * d4;
	if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 && (d4 - d3) + (d5 - d6) > 0.0 {
		let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
		return (b + (c - b) * w, Vec3::new(0.0, 1.0 - w, w));
	}
	let k = va + vb + vc;
	if k.abs() < 1e-30 {
		return (a, Vec3::X);
	}
	let (v, w) = (vb / k, vc / k);
	(a + ab * v + ac * w, Vec3::new(1.0 - v - w, v, w))
}
/// Ray and triangle (Möller and Trumbore 1997), from both sides.
fn hit(o: Vec3, d: Vec3, t: &[Vec3; 3]) -> Option<(f32, Vec3)> {
	let (e1, e2) = (t[1] - t[0], t[2] - t[0]);
	let p = d.cross(e2);
	let det = e1.dot(p);
	if det.abs() < 1e-20 {
		return None;
	}
	let inv = 1.0 / det;
	let s = o - t[0];
	let u = s.dot(p) * inv;
	let q = s.cross(e1);
	let v = d.dot(q) * inv;
	const E: f32 = -1e-6;
	(u >= E && v >= E && u + v <= 1.0 - E).then(|| (e2.dot(q) * inv, Vec3::new(1.0 - u - v, u, v)))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::cols::Rng;

	#[test]
	fn like_trying_everything() {
		let mut r = Rng::new(1, 2);
		for n in [1, 3, 4, 5, 9, 700] {
			let tris: Vec<[Vec3; 3]> = (0..n)
				.map(|_| {
					let c = r.f3() * 4.0;
					[c, c + r.f3() * 0.3, c + r.f3() * 0.3]
				})
				.collect();
			let b = Bvh::new(tris.clone());
			for _ in 0..200 {
				let p = r.f3() * 5.0 - 0.5;
				let want = tris.iter().map(|t| closest(p, t).0.distance_squared(p)).fold(f32::MAX, f32::min);
				let got = b.nearest(p, f32::INFINITY, |_| true).unwrap();
				assert!((got.dist2 - want).abs() <= 1e-6 * want.max(1.0), "{n}: {} {want}", got.dist2);
				let d = (r.f3() - 0.5).normalize();
				let want = tris.iter().filter_map(|t| hit(p, d, t)).filter(|h| h.0 >= 0.0).map(|h| h.0).fold(f32::MAX, f32::min);
				let got = b.ray(p, d, f32::MAX).map_or(f32::MAX, |h| h.t);
				assert_eq!(got, want);
			}
		}
	}
	#[test]
	fn closest_point_of_a_triangle() {
		let t = [Vec3::ZERO, Vec3::X, Vec3::Y];
		assert_eq!(closest(Vec3::new(0.25, 0.25, 3.0), &t).0, Vec3::new(0.25, 0.25, 0.0));
		assert_eq!(closest(Vec3::new(2.0, -1.0, 0.0), &t).0, Vec3::X);
		let (q, w) = closest(Vec3::new(1.0, 1.0, 0.0), &t);
		assert!(q.abs_diff_eq(Vec3::new(0.5, 0.5, 0.0), 1e-6) && (w.element_sum() - 1.0).abs() < 1e-6);
	}
}
