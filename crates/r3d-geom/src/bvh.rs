//! Search structures: nearest points, nearest triangles and rays.
use glam::Vec3;
use r3d_core::Mesh;
use rayon::prelude::*;

/// A balanced k-d tree kept in one array.
pub struct Points {
	p: Vec<Vec3>,
	id: Vec<u32>,
	lo: Vec3,
	hi: Vec3,
}
const LEAF: usize = 8;

fn build(items: &mut [(Vec3, u32)]) {
	if items.len() <= LEAF {
		return;
	}
	let (lo, hi) = items.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
	let k = longest(hi - lo);
	let m = items.len() / 2;
	items.select_nth_unstable_by(m, |a, b| a.0[k].total_cmp(&b.0[k]));
	// the split axis travels in the low bits of the id
	items[m].1 = items[m].1 << 2 | k as u32;
	let (a, b) = items.split_at_mut(m);
	if a.len() > 4096 {
		rayon::join(|| build(a), || build(&mut b[1..]));
	} else {
		build(a);
		build(&mut b[1..]);
	}
}
fn longest(d: Vec3) -> usize {
	if d.x >= d.y && d.x >= d.z { 0 } else if d.y >= d.z { 1 } else { 2 }
}

impl Points {
	pub fn new(p: &[Vec3]) -> Points {
		let mut v: Vec<(Vec3, u32)> = p.iter().enumerate().map(|(i, p)| (*p, i as u32)).collect();
		build(&mut v);
		let (lo, hi) = p.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(*p), b.max(*p)));
		Points { p: v.iter().map(|x| x.0).collect(), id: v.iter().map(|x| x.1).collect(), lo, hi }
	}
	/// Length of the diagonal of the bounds.
	pub fn size(&self) -> f32 {
		if self.p.is_empty() { 0.0 } else { (self.hi - self.lo).length() }
	}
	/// Nearest point no farther than `max`: index and distance.
	pub fn nearest(&self, q: Vec3, max: f32) -> Option<(u32, f32)> {
		self.nearest_where(q, max, |_| true)
	}
	pub fn nearest_where(&self, q: Vec3, max: f32, ok: impl Fn(u32) -> bool) -> Option<(u32, f32)> {
		let mut best = (u32::MAX, max * max);
		self.walk(0, self.p.len(), q, &mut |i, d, lim| {
			if d <= *lim && ok(i) && (d < best.1 || best.0 == u32::MAX || (d == best.1 && i < best.0)) {
				best = (i, d);
				*lim = d;
			}
		}, &mut (max * max));
		(best.0 != u32::MAX).then(|| (best.0, best.1.sqrt()))
	}
	/// All points within `r`, in no order: index and squared distance.
	pub fn within(&self, q: Vec3, r: f32, mut out: impl FnMut(u32, f32)) {
		let r2 = r * r;
		self.walk(0, self.p.len(), q, &mut |i, d, _| {
			if d <= r2 {
				out(i, d);
			}
		}, &mut { r2 });
	}
	/// The `k` nearest points, nearest first.
	pub fn nearest_k(&self, q: Vec3, k: usize, max: f32) -> Vec<(u32, f32)> {
		let mut l: Vec<(u32, f32)> = Vec::with_capacity(k + 1);
		self.walk(0, self.p.len(), q, &mut |i, d, lim| {
			if d <= *lim {
				let at = l.partition_point(|x| x.1 <= d);
				l.insert(at, (i, d));
				if l.len() > k {
					l.pop();
				}
				if l.len() == k {
					*lim = l[k - 1].1;
				}
			}
		}, &mut (max * max));
		l.iter_mut().for_each(|x| x.1 = x.1.sqrt());
		l
	}
	fn walk(&self, a: usize, b: usize, q: Vec3, f: &mut impl FnMut(u32, f32, &mut f32), lim: &mut f32) {
		if b - a <= LEAF {
			for i in a..b {
				f(self.id[i], self.p[i].distance_squared(q), lim);
			}
			return;
		}
		let m = a + (b - a) / 2;
		let k = (self.id[m] & 3) as usize;
		let d = q[k] - self.p[m][k];
		let (near, far) = if d < 0.0 { ((a, m), (m + 1, b)) } else { ((m + 1, b), (a, m)) };
		self.walk(near.0, near.1, q, f, lim);
		f(self.id[m] >> 2, self.p[m].distance_squared(q), lim);
		if d * d <= *lim {
			self.walk(far.0, far.1, q, f, lim);
		}
	}
}

#[derive(Clone, Copy)]
struct Node {
	lo: Vec3,
	/// first child, or first triangle when `n` > 0
	at: u32,
	hi: Vec3,
	n: u32,
}
/// Bounding volume hierarchy over triangles.
pub struct Tris {
	nodes: Vec<Node>,
	/// corners of the triangles in tree order
	t: Vec<[Vec3; 3]>,
	id: Vec<u32>,
}
#[derive(Clone, Copy, Debug)]
pub struct Hit {
	pub tri: u32,
	pub t: f32,
	pub point: Vec3,
	/// weights of the three corners
	pub w: Vec3,
}

/// Nearest point of a triangle and its weights (Ericson, Real-Time Collision Detection, 5.1.5).
pub fn closest_on_triangle(p: Vec3, [a, b, c]: [Vec3; 3]) -> (Vec3, Vec3) {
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
	if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
		let v = if d1 - d3 != 0.0 { d1 / (d1 - d3) } else { 0.0 };
		return (a + ab * v, Vec3::new(1.0 - v, v, 0.0));
	}
	let cp = p - c;
	let (d5, d6) = (ab.dot(cp), ac.dot(cp));
	if d6 >= 0.0 && d5 <= d6 {
		return (c, Vec3::Z);
	}
	let vb = d5 * d2 - d1 * d6;
	if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
		let w = if d2 - d6 != 0.0 { d2 / (d2 - d6) } else { 0.0 };
		return (a + ac * w, Vec3::new(1.0 - w, 0.0, w));
	}
	let va = d3 * d6 - d5 * d4;
	if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
		let k = d4 - d3 + d5 - d6;
		let w = if k != 0.0 { (d4 - d3) / k } else { 0.0 };
		return (b + (c - b) * w, Vec3::new(0.0, 1.0 - w, w));
	}
	let k = 1.0 / (va + vb + vc);
	let (v, w) = (vb * k, vc * k);
	(a + ab * v + ac * w, Vec3::new(1.0 - v - w, v, w))
}

impl Tris {
	pub fn new(tris: &[[Vec3; 3]]) -> Tris {
		struct Item {
			c: Vec3,
			lo: Vec3,
			hi: Vec3,
			id: u32,
		}
		let mut items: Vec<Item> = tris.par_iter().enumerate().map(|(i, t)| {
			let (lo, hi) = (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
			Item { c: (lo + hi) * 0.5, lo, hi, id: i as u32 }
		}).collect();
		// every subtree makes its own node list; children are placed side by side when joining
		fn go(items: &mut [Item], first: u32) -> Vec<Node> {
			let (lo, hi) = items.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(p.lo), b.max(p.hi)));
			let n = items.len();
			if n <= 4 {
				return vec![Node { lo, hi, at: first, n: n as u32 }];
			}
			let (cl, ch) = items.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(p.c), b.max(p.c)));
			let k = longest(ch - cl);
			// middle of the space, unless that is lopsided
			let mid = (cl[k] + ch[k]) * 0.5;
			let mut m = front(items, |x| x.c[k] < mid);
			if m < (n / 8).max(1) || m > n - (n / 8).max(1) {
				m = n / 2;
				items.select_nth_unstable_by(m, |a, b| a.c[k].total_cmp(&b.c[k]));
			}
			let (a, b) = items.split_at_mut(m);
			let (l, r) = if n > 8192 { rayon::join(|| go(a, first), || go(b, first + m as u32)) } else { (go(a, first), go(b, first + m as u32)) };
			let mut out = Vec::with_capacity(l.len() + r.len() + 1);
			out.push(Node { lo, hi, at: 1 + l.len() as u32, n: 0 });
			out.extend(l);
			out.extend(r);
			out
		}
		let nodes = if items.is_empty() { Vec::new() } else { go(&mut items, 0) };
		Tris { nodes, t: items.iter().map(|i| tris[i.id as usize]).collect(), id: items.iter().map(|i| i.id).collect() }
	}
	/// All triangles of a mesh; ids are the order of `Mesh::tris`.
	pub fn of(m: &Mesh) -> (Tris, Vec<[u32; 3]>, Vec<u32>) {
		let (c, f) = m.tris();
		let t: Vec<[Vec3; 3]> = c.par_iter().map(|c| c.map(|c| m.positions[m.corner_verts[c as usize] as usize])).collect();
		(Tris::new(&t), c, f)
	}
	pub fn is_empty(&self) -> bool {
		self.nodes.is_empty()
	}
	/// Nearest point on any triangle within `max`.
	pub fn nearest(&self, p: Vec3, max: f32) -> Option<Hit> {
		let mut best: Option<Hit> = None;
		let mut lim = max * max;
		let far = |n: &Node| (n.lo - p).max(p - n.hi).max(Vec3::ZERO).length_squared();
		let mut stack = [(0u32, 0.0f32); 64];
		let mut sp = 0;
		if !self.nodes.is_empty() {
			stack[0] = (0, far(&self.nodes[0]));
			sp = 1;
		}
		while sp > 0 {
			sp -= 1;
			let (i, d) = stack[sp];
			if d > lim {
				continue;
			}
			let n = &self.nodes[i as usize];
			if n.n > 0 {
				for k in n.at..n.at + n.n {
					let (q, w) = closest_on_triangle(p, self.t[k as usize]);
					let d = q.distance_squared(p);
					if d < lim || (best.is_none() && d <= lim) {
						lim = d;
						best = Some(Hit { tri: self.id[k as usize], t: 0.0, point: q, w });
					}
				}
				continue;
			}
			let (a, b) = (i + 1, i + n.at);
			let (da, db) = (far(&self.nodes[a as usize]), far(&self.nodes[b as usize]));
			let l = if da < db { [(b, db), (a, da)] } else { [(a, da), (b, db)] };
			stack[sp..sp + 2].copy_from_slice(&l);
			sp += 2;
		}
		best.map(|h| Hit { t: lim.sqrt(), ..h })
	}
	/// Visit triangles whose bounds the ray enters before the limit `f` returns.
	fn along(&self, o: Vec3, d: Vec3, max: f32, mut f: impl FnMut(u32, &mut f32)) {
		if self.nodes.is_empty() {
			return;
		}
		let inv = d.recip();
		let mut lim = max;
		let mut stack = [0u32; 64];
		let mut sp = 1;
		while sp > 0 {
			sp -= 1;
			let i = stack[sp];
			let n = &self.nodes[i as usize];
			let (a, b) = ((n.lo - o) * inv, (n.hi - o) * inv);
			// 0 / 0 on a slab face counts as inside
			let fix = |v: Vec3, w: f32| Vec3::new(if v.x.is_nan() { w } else { v.x }, if v.y.is_nan() { w } else { v.y }, if v.z.is_nan() { w } else { v.z });
			let near = fix(a.min(b), f32::MIN).max_element().max(0.0);
			let far = fix(a.max(b), f32::MAX).min_element().min(lim);
			if near > far * 1.000001 + 1e-9 {
				continue;
			}
			if n.n > 0 {
				(n.at..n.at + n.n).for_each(|k| f(k, &mut lim));
				continue;
			}
			let first = d[longest((n.hi - n.lo).abs())] >= 0.0;
			let (a, b) = (i + 1, i + n.at);
			(stack[sp], stack[sp + 1]) = if first { (b, a) } else { (a, b) };
			sp += 2;
		}
	}
	/// First triangle hit by a ray.
	pub fn ray(&self, o: Vec3, d: Vec3, max: f32) -> Option<Hit> {
		self.ray_where(o, d, max, |_, _| true)
	}
	/// First hit that `ok(triangle, normal)` holds for.
	pub fn ray_where(&self, o: Vec3, d: Vec3, max: f32, ok: impl Fn(u32, Vec3) -> bool) -> Option<Hit> {
		let mut best = None;
		self.along(o, d, max, |k, lim| {
			let t = self.t[k as usize];
			if let Some((h, w)) = ray_triangle(o, d, t)
				&& h <= *lim
				&& h >= 0.0
				&& ok(self.id[k as usize], (t[1] - t[0]).cross(t[2] - t[0]))
			{
				*lim = h;
				best = Some(Hit { tri: self.id[k as usize], t: h, point: o + d * h, w });
			}
		});
		best
	}
	/// Every hit along a ray, unsorted.
	pub fn ray_all(&self, o: Vec3, d: Vec3, max: f32) -> Vec<Hit> {
		let mut out = Vec::new();
		self.along(o, d, max, |k, _| {
			if let Some((h, w)) = ray_triangle(o, d, self.t[k as usize]).filter(|h| h.0 >= 0.0 && h.0 <= max) {
				out.push(Hit { tri: self.id[k as usize], t: h, point: o + d * h, w });
			}
		});
		out
	}
	/// Inside a closed surface, decided by three rays that vote.
	pub fn inside(&self, p: Vec3) -> bool {
		let mut n = 0;
		for d in [Vec3::new(0.571_21, 0.313_37, 0.754_1), Vec3::new(-0.271_8, 0.912_3, -0.305_7), Vec3::new(0.141_59, -0.612_3, 0.777_7)] {
			let mut wind = 0i32;
			self.along(p, d, f32::MAX, |k, _| {
				let t = self.t[k as usize];
				if ray_triangle(p, d, t).is_some_and(|h| h.0 >= 0.0) {
					wind += if (t[1] - t[0]).cross(t[2] - t[0]).dot(d) > 0.0 { 1 } else { -1 };
				}
			});
			n += (wind != 0) as u32;
		}
		n >= 2
	}
	/// Ids of triangles whose bounds touch a box.
	pub fn in_box(&self, lo: Vec3, hi: Vec3, mut f: impl FnMut(u32)) {
		if self.nodes.is_empty() {
			return;
		}
		let mut stack = vec![0u32];
		while let Some(i) = stack.pop() {
			let n = &self.nodes[i as usize];
			if n.lo.cmpgt(hi).any() || n.hi.cmplt(lo).any() {
				continue;
			}
			if n.n > 0 {
				for k in n.at..n.at + n.n {
					let t = &self.t[k as usize];
					if !(t[0].min(t[1]).min(t[2]).cmpgt(hi).any() || t[0].max(t[1]).max(t[2]).cmplt(lo).any()) {
						f(self.id[k as usize]);
					}
				}
				continue;
			}
			stack.extend([i + n.at, i + 1]);
		}
	}
}

fn front<T>(v: &mut [T], f: impl Fn(&T) -> bool) -> usize {
	let mut m = 0;
	for i in 0..v.len() {
		if f(&v[i]) {
			v.swap(i, m);
			m += 1;
		}
	}
	m
}

/// Moeller & Trumbore 1997, both sides.
pub fn ray_triangle(o: Vec3, d: Vec3, [a, b, c]: [Vec3; 3]) -> Option<(f32, Vec3)> {
	let (e1, e2) = (b - a, c - a);
	let p = d.cross(e2);
	let det = e1.dot(p);
	if det == 0.0 {
		return None;
	}
	let inv = 1.0 / det;
	let s = o - a;
	let u = s.dot(p) * inv;
	let q = s.cross(e1);
	let v = d.dot(q) * inv;
	if u < -1e-7 || v < -1e-7 || u + v > 1.0 + 1e-7 {
		return None;
	}
	Some((e2.dot(q) * inv, Vec3::new(1.0 - u - v, u, v)))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{prim, testing::Rng};
	/// The crossed cards of a grass: every triangle has the same middle, so no plane parts them.
	#[test]
	fn triangles_round_one_middle_make_a_tree() {
		for n in 5..20 {
			let t = Tris::new(&vec![[Vec3::NEG_ONE, Vec3::X, Vec3::ONE]; n]);
			assert!(t.nearest(Vec3::Y, 10.0).is_some());
		}
	}
	#[test]
	fn searching_finds_what_looking_at_everything_finds() {
		let mut r = Rng(1);
		let p: Vec<Vec3> = (0..3000).map(|_| r.v3()).collect();
		let t = Points::new(&p);
		let m = crate::subdiv::catmull_clark(&prim::cube(1.5), 4, &Default::default());
		let (tri, c, _) = Tris::of(&m);
		for _ in 0..300 {
			let q = r.v3() * 1.3;
			let want = p.iter().map(|x| x.distance(q)).fold(f32::MAX, f32::min);
			assert!((t.nearest(q, 10.0).unwrap().1 - want).abs() < 1e-6);
			let k = t.nearest_k(q, 7, 10.0);
			let mut d: Vec<f32> = p.iter().map(|x| x.distance(q)).collect();
			d.sort_by(f32::total_cmp);
			assert!(k.len() == 7 && k.iter().zip(&d).all(|(a, b)| (a.1 - b).abs() < 1e-5));
			let mut n = 0;
			t.within(q, 0.3, |_, _| n += 1);
			assert_eq!(n, d.iter().filter(|x| **x <= 0.3).count());
			let want = c.iter().map(|c| closest_on_triangle(q, c.map(|c| m.positions[m.corner_verts[c as usize] as usize])).0.distance(q)).fold(f32::MAX, f32::min);
			assert!((tri.nearest(q, 10.0).unwrap().t - want).abs() < 1e-5);
			// the shape is close to a ball of radius 0.6
			let l = q.length();
			if !(0.5..0.75).contains(&l) {
				assert_eq!(tri.inside(q), l < 0.6, "{q}");
			}
			let h = tri.ray(q, -q.normalize(), 10.0).unwrap();
			assert!(l < 0.6 || (h.point.length() - 0.6).abs() < 0.12);
		}
	}
}
