//! A tree of boxes over the triangles of a mesh: nearest points and hidden lines.
use glam::Vec3;
use r3d_core::{Buf, Mesh};
use std::sync::{Arc, LazyLock};

#[derive(Clone, Copy)]
struct Node {
	lo: Vec3,
	hi: Vec3,
	/// leaf: first triangle; branch: right child (the left one follows)
	at: u32,
	/// triangles in a leaf, 0 = branch
	n: u32,
}
pub struct Bvh {
	nodes: Vec<Node>,
	tris: Vec<[Vec3; 3]>,
	/// corner numbers of the mesh, and its face
	pub corners: Vec<([u32; 3], u32)>,
}
#[derive(Clone, Copy, Debug)]
pub struct Near {
	pub p: Vec3,
	pub dist: f32,
	pub tri: usize,
	pub bary: Vec3,
}
#[derive(Clone, Copy, Debug)]
pub struct Hit {
	pub t: f32,
	pub tri: usize,
}

fn closest([a, b, c]: &[Vec3; 3], p: Vec3) -> (Vec3, Vec3) {
	// Ericson, Real-Time Collision Detection, 5.1.5
	let (ab, ac, ap) = (*b - *a, *c - *a, p - *a);
	let (d1, d2) = (ab.dot(ap), ac.dot(ap));
	if d1 <= 0.0 && d2 <= 0.0 {
		return (*a, Vec3::X);
	}
	let bp = p - *b;
	let (d3, d4) = (ab.dot(bp), ac.dot(bp));
	if d3 >= 0.0 && d4 <= d3 {
		return (*b, Vec3::Y);
	}
	let vc = d1 * d4 - d3 * d2;
	if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
		let v = d1 / (d1 - d3).max(1e-30);
		return (*a + ab * v, Vec3::new(1.0 - v, v, 0.0));
	}
	let cp = p - *c;
	let (d5, d6) = (ab.dot(cp), ac.dot(cp));
	if d6 >= 0.0 && d5 <= d6 {
		return (*c, Vec3::Z);
	}
	let vb = d5 * d2 - d1 * d6;
	if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
		let w = d2 / (d2 - d6).max(1e-30);
		return (*a + ac * w, Vec3::new(1.0 - w, 0.0, w));
	}
	let va = d3 * d6 - d5 * d4;
	if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
		let w = (d4 - d3) / ((d4 - d3) + (d5 - d6)).max(1e-30);
		return (*b + (*c - *b) * w, Vec3::new(0.0, 1.0 - w, w));
	}
	let d = 1.0 / (va + vb + vc);
	let (v, w) = (vb * d, vc * d);
	(*a + ab * v + ac * w, Vec3::new(1.0 - v - w, v, w))
}

impl Bvh {
	pub fn new(m: &Mesh) -> Bvh {
		let (t, f) = m.tris();
		Self::from_tris(t.iter().map(|t| t.map(|c| m.positions[m.corner_verts[c as usize] as usize])).collect(), t.into_iter().zip(f).collect())
	}
	pub fn from_tris(tris: Vec<[Vec3; 3]>, corners: Vec<([u32; 3], u32)>) -> Bvh {
		let mut order: Vec<u32> = (0..tris.len() as u32).collect();
		let mid: Vec<Vec3> = tris.iter().map(|t| (t[0] + t[1] + t[2]) / 3.0).collect();
		let mut nodes = Vec::with_capacity(tris.len());
		if !tris.is_empty() {
			build(&tris, &mid, &mut order, 0, &mut nodes);
		}
		Bvh { nodes, tris: order.iter().map(|i| tris[*i as usize]).collect(), corners: order.iter().map(|i| corners[*i as usize]).collect() }
	}
	pub fn is_empty(&self) -> bool {
		self.tris.is_empty()
	}
	pub fn normal(&self, tri: usize) -> Vec3 {
		let [a, b, c] = self.tris[tri];
		(b - a).cross(c - a).normalize_or(Vec3::Z)
	}
	/// Nearest surface point within `max`.
	pub fn nearest(&self, p: Vec3, max: f32) -> Option<Near> {
		if self.nodes.is_empty() {
			return None;
		}
		let mut best = Near { p, dist: max * max, tri: usize::MAX, bary: Vec3::ZERO };
		let far = |n: &Node| (n.lo - p).max(p - n.hi).max(Vec3::ZERO).length_squared();
		let mut stack = [(0f32, 0u32); 64];
		stack[0] = (far(&self.nodes[0]), 0);
		let mut top = 1;
		while top > 0 {
			top -= 1;
			let (d, i) = stack[top];
			if d > best.dist {
				continue;
			}
			let n = &self.nodes[i as usize];
			if n.n > 0 {
				for t in n.at as usize..(n.at + n.n) as usize {
					let (q, b) = closest(&self.tris[t], p);
					let d = q.distance_squared(p);
					if d <= best.dist && (d < best.dist || best.tri == usize::MAX) {
						best = Near { p: q, dist: d, tri: t, bary: b };
					}
				}
				continue;
			}
			let (a, b) = (i + 1, n.at);
			let (da, db) = (far(&self.nodes[a as usize]), far(&self.nodes[b as usize]));
			let (l, r) = if da < db { ((db, b), (da, a)) } else { ((da, a), (db, b)) };
			stack[top] = l;
			stack[top + 1] = r;
			top += 2;
		}
		best.dist = best.dist.sqrt();
		(best.tri != usize::MAX).then_some(best)
	}
	/// First triangle on the way from `o` along `d`, up to `t_max` times `d`. With `any` the first one found.
	pub fn ray(&self, o: Vec3, d: Vec3, t_max: f32, any: bool) -> Option<Hit> {
		if self.nodes.is_empty() {
			return None;
		}
		let inv = d.recip();
		let mut best = Hit { t: t_max, tri: usize::MAX };
		let mut stack = [0u32; 64];
		let mut top = 1;
		while top > 0 {
			top -= 1;
			let i = stack[top];
			let n = &self.nodes[i as usize];
			let (a, b) = ((n.lo - o) * inv, (n.hi - o) * inv);
			let (near, far) = (a.min(b).max_element().max(0.0), a.max(b).min_element().min(best.t));
			if near > far * 1.0000004 {
				continue;
			}
			if n.n == 0 {
				stack[top] = n.at;
				stack[top + 1] = i + 1;
				top += 2;
				continue;
			}
			for t in n.at as usize..(n.at + n.n) as usize {
				// Moeller, Trumbore 1997
				let [a, b, c] = self.tris[t];
				let (e1, e2) = (b - a, c - a);
				let q = d.cross(e2);
				let det = e1.dot(q);
				if det.abs() < 1e-20 {
					continue;
				}
				let f = 1.0 / det;
				let s = o - a;
				let u = f * s.dot(q);
				let r = s.cross(e1);
				let v = f * d.dot(r);
				let x = f * e2.dot(r);
				if u >= -1e-6 && v >= -1e-6 && u + v <= 1.000001 && x > 0.0 && x < best.t {
					best = Hit { t: x, tri: t };
					if any {
						return Some(best);
					}
				}
			}
		}
		(best.tri != usize::MAX).then_some(best)
	}
}
fn build(tris: &[[Vec3; 3]], mid: &[Vec3], order: &mut [u32], base: u32, out: &mut Vec<Node>) {
	let (mut lo, mut hi, mut a, mut b) = (Vec3::MAX, Vec3::MIN, Vec3::MAX, Vec3::MIN);
	for i in order.iter() {
		let t = &tris[*i as usize];
		lo = lo.min(t[0]).min(t[1]).min(t[2]);
		hi = hi.max(t[0]).max(t[1]).max(t[2]);
		a = a.min(mid[*i as usize]);
		b = b.max(mid[*i as usize]);
	}
	let at = out.len();
	out.push(Node { lo, hi, at: base, n: order.len() as u32 });
	if order.len() <= 4 {
		return;
	}
	let e = b - a;
	let axis = if e.x >= e.y && e.x >= e.z { 0 } else if e.y >= e.z { 1 } else { 2 };
	let h = order.len() / 2;
	order.select_nth_unstable_by(h, |x, y| mid[*x as usize][axis].total_cmp(&mid[*y as usize][axis]));
	let (l, r) = order.split_at_mut(h);
	build(tris, mid, l, base, out);
	let right = out.len() as u32;
	build(tris, mid, r, base + h as u32, out);
	out[at].at = right;
	out[at].n = 0;
}

type Kept = Vec<(Buf<Vec3>, Buf<u32>, Arc<Bvh>)>;
static KEPT: LazyLock<parking_lot::Mutex<Kept>> = LazyLock::new(Default::default);
/// Tree of a mesh as it is stored; kept while its arrays stay the same.
pub fn bvh_of(m: &Mesh) -> Arc<Bvh> {
	if let Some(k) = KEPT.lock().iter().find(|k| k.0.same(&m.positions) && k.1.same(&m.corner_verts)) {
		return k.2.clone();
	}
	let b = Arc::new(Bvh::new(m));
	let mut c = KEPT.lock();
	if c.len() >= 8 {
		c.remove(0);
	}
	c.push((m.positions.clone(), m.corner_verts.clone(), b.clone()));
	b
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn agrees_with_looking_at_every_triangle() {
		let m = r3d_geom::prim::uv_sphere(1.0, 24, 16);
		let b = Bvh::new(&m);
		let r = |i: i64| r3d_anim::curve::hash(i) as f32;
		for i in 0..400 {
			let p = Vec3::new(r(i * 3), r(i * 3 + 1), r(i * 3 + 2)) * 2.0;
			let n = b.nearest(p, 100.0).unwrap();
			let want = b.tris.iter().map(|t| closest(t, p).0.distance(p)).fold(f32::MAX, f32::min);
			assert!((n.dist - want).abs() < 1e-5 && (n.p.distance(p) - n.dist).abs() < 1e-5);
			let [x, y, z] = b.tris[n.tri];
			assert!((x * n.bary.x + y * n.bary.y + z * n.bary.z).distance(n.p) < 1e-5);
			let d = Vec3::new(r(i * 7 + 1), r(i * 7 + 2), r(i * 7 + 3));
			let h = b.ray(p, d, 10.0, false);
			// the exact sphere, for rays that do not graze it
			let (o, u) = (p, d.normalize());
			let q = o.dot(u);
			let disc = q * q - o.length_squared() + 1.0;
			if disc > 0.05 && o.length() > 1.05 && q < 0.0 {
				let t = (-q - disc.sqrt()) / d.length();
				if t < 9.0 {
					assert!((h.unwrap().t - t).abs() * d.length() < 0.06);
				}
			} else if disc < 0.0 {
				assert!(h.is_none());
			}
			assert_eq!(b.ray(p, d, 10.0, true).is_some(), h.is_some());
		}
	}
}
