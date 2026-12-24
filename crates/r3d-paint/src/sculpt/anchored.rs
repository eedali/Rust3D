//! Brushes that take hold of a whole part: a limb that bends at its joint, the open edge of a mesh.
use super::brush::{BoundaryHow, PoseHow, Settings, mean};
use crate::aim::Dab;
use crate::shape::{NIL, Shape};
use crate::stroke::Profile;
use glam::{Quat, Vec3};
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// A limb: a chain of joints from the place that was touched back to the body.
pub struct Pose {
	/// place of every vertex along the chain: 0 = first bone, the number of bones = the body, which stays
	along: Vec<f32>,
	joints: Vec<Vec3>,
}
/// How the bones lie now.
pub struct Ready(Vec<(Quat, f32, Vec3, Vec3)>);

impl Pose {
	pub fn new(s: &Shape, d: &Dab, set: &Settings) -> Pose {
		let n = set.segments.clamp(1, 16);
		let mut part = vec![NIL; s.verts()];
		let mut joints = vec![d.c];
		let seed = s.nearest(d.c, true).map_or(0, |h| h.vert);
		// a ball grows along the surface; where it ends, the limb is cut in two
		let mut front = vec![seed];
		let mut rims: Vec<(Vec3, f32)> = Vec::new();
		for k in 0..n {
			let c = joints[k as usize];
			let mut stack = std::mem::take(&mut front);
			stack.iter().for_each(|v| part[*v as usize] = k);
			let mut list = stack.clone();
			while let Some(v) = stack.pop() {
				s.around(v, |u| {
					if part[u as usize] == NIL && s.old(u).distance(c) < d.r {
						part[u as usize] = k;
						stack.push(u);
						list.push(u);
					}
				});
			}
			// what the ball cut off: the largest piece is the body, the rest belongs to the limb
			let mut seen: Vec<u32> = vec![NIL; s.verts()];
			let mut sizes: Vec<(usize, Vec<u32>)> = Vec::new();
			for v in &list {
				s.around(*v, |u| {
					if part[u as usize] != NIL || seen[u as usize] != NIL {
						return;
					}
					let id = sizes.len() as u32;
					let mut all = vec![u];
					seen[u as usize] = id;
					let mut at = 0;
					while at < all.len() {
						s.around(all[at], |w| {
							if part[w as usize] == NIL && seen[w as usize] == NIL {
								seen[w as usize] = id;
								all.push(w);
							}
						});
						at += 1;
					}
					sizes.push((all.len(), all));
				});
			}
			let body = (0..sizes.len()).max_by_key(|i| sizes[*i].0);
			for (i, (_, l)) in sizes.iter().enumerate() {
				if Some(i) != body {
					l.iter().for_each(|v| part[*v as usize] = k);
				}
			}
			let mut rim = Vec::new();
			let mut had = rustc_hash::FxHashSet::default();
			for v in &list {
				let mut out = false;
				s.around(*v, |u| {
					if part[u as usize] == NIL {
						out = true;
						if had.insert(u) {
							front.push(u);
						}
					}
				});
				if out {
					rim.push(s.old(*v));
				}
			}
			if rim.is_empty() {
				// nothing is left to hold on to: turn round the middle
				let b = s.bounds();
				joints.push((b.0 + b.1) * 0.5);
				rims.push(((b.0 + b.1) * 0.5, 0.0));
				break;
			}
			let mid = rim.iter().sum::<Vec3>() / rim.len() as f32;
			joints.push(mid);
			rims.push((mid, rim.iter().map(|p| p.distance(mid)).fold(0.0, f32::max)));
		}
		let bones = joints.len() - 1;
		let soft = set.pose_smooth as f32 * 0.06 * d.r;
		let along = (0..s.verts())
			.map(|v| {
				let k = if part[v] == NIL { bones } else { part[v] as usize };
				let p = s.old(v as u32);
				let mut u = k as f32;
				// near a joint the two sides flow into each other
				for j in [k.wrapping_sub(1), k] {
					let Some((mid, wide)) = rims.get(j).filter(|_| soft > 0.0) else { continue };
					if *wide == 0.0 || p.distance(*mid) > wide + soft * 1.5 {
						continue;
					}
					let dir = (joints[j] - *mid).normalize_or_zero();
					let t = (0.5 - (p - *mid).dot(dir) / (2.0 * soft)).clamp(0.0, 1.0);
					let t = t * t * (3.0 - 2.0 * t);
					if (j == k && t > 0.0) || (j + 1 == k && t < 1.0) {
						u = j as f32 + t;
					}
				}
				u
			})
			.collect();
		Pose { along, joints }
	}
	fn bones(&self) -> usize {
		self.joints.len() - 1
	}
	/// 1 where the brush moves something.
	pub fn reach(&self, v: u32) -> f32 {
		if self.along.get(v as usize).is_some_and(|a| *a < self.bones() as f32) { 1.0 } else { 0.0 }
	}
	pub fn ready(&self, by: Vec3, turn: f32, set: &Settings) -> Ready {
		let n = self.bones();
		let j = &self.joints;
		let root = j[n];
		match set.pose {
			PoseHow::Rotate => {
				let to = reach_for(j, j[0] + by);
				Ready((0..n).map(|k| (Quat::from_rotation_arc((j[k] - j[k + 1]).normalize_or(Vec3::Z), (to[k] - to[k + 1]).normalize_or(Vec3::Z)), 1.0, j[k + 1], to[k + 1])).collect())
			}
			PoseHow::Twist => {
				let axis = (j[0] - root).normalize_or(Vec3::Z);
				// every bone a little more than the one before
				Ready((0..n).map(|k| (Quat::from_axis_angle(axis, turn * (n - k) as f32 / n as f32), 1.0, root, root)).collect())
			}
			PoseHow::Scale => {
				let d = j[0] - root;
				let k = 1.0 + by.dot(d) / d.length_squared().max(1e-12) * if set.invert { -1.0 } else { 1.0 };
				Ready((0..n).map(|_| (Quat::IDENTITY, k.max(0.01), root, root)).collect())
			}
		}
	}
	pub fn moved(&self, r: &Ready, v: u32, q: Vec3) -> Vec3 {
		let a = self.along[v as usize];
		let k = (a as usize).min(self.bones());
		let at = |k: usize| r.0.get(k).map_or(q, |t| t.0 * ((q - t.2) * t.1) + t.3);
		let f = a - k as f32;
		if f <= 0.0 { at(k) } else { at(k).lerp(at(k + 1), f) }
	}
}
/// A chain that reaches for a point, its last joint fixed (FABRIK, Aristidou & Lasenby 2011).
fn reach_for(j: &[Vec3], goal: Vec3) -> Vec<Vec3> {
	let n = j.len() - 1;
	let len: Vec<f32> = j.windows(2).map(|w| w[0].distance(w[1])).collect();
	let mut p = j.to_vec();
	if n == 1 {
		p[0] = p[1] + (goal - p[1]).normalize_or(Vec3::Z) * len[0];
		return p;
	}
	for _ in 0..24 {
		p[0] = goal;
		for k in 1..=n {
			p[k] = p[k - 1] + (p[k] - p[k - 1]).normalize_or(Vec3::Z) * len[k - 1];
		}
		p[n] = j[n];
		for k in (0..n).rev() {
			p[k] = p[k + 1] + (p[k] - p[k + 1]).normalize_or(Vec3::Z) * len[k];
		}
		if p[0].distance(goal) < len[0] * 1e-4 {
			break;
		}
	}
	p
}

/// An open edge and the strip of surface beside it.
pub struct Boundary {
	weight: Vec<f32>,
	/// vertex of the edge every vertex of the strip belongs to
	root: Vec<u32>,
	/// per vertex of the edge: away from the surface, normal, where the strip ends
	rim: rustc_hash::FxHashMap<u32, (Vec3, Vec3, Vec3)>,
	middle: Vec3,
	axis: Vec3,
	r: f32,
	verts: Vec<u32>,
}
impl Boundary {
	pub fn new(s: &Shape, d: &Dab, profile: &Profile) -> Option<Boundary> {
		let start = (0..s.verts() as u32).filter(|v| s.border[*v as usize]).map(|v| (s.old(v).distance_squared(d.c), v)).min_by(|a, b| a.0.total_cmp(&b.0)).filter(|x| x.0 < d.r * d.r * 1.0001)?.1;
		// the whole edge
		let mut edge = vec![start];
		let mut dist = vec![f32::MAX; s.verts()];
		let mut root = vec![NIL; s.verts()];
		dist[start as usize] = 0.0;
		let mut at = 0;
		while at < edge.len() {
			s.along_border(edge[at], |u| {
				if dist[u as usize] == f32::MAX {
					dist[u as usize] = 0.0;
					edge.push(u);
				}
			});
			at += 1;
		}
		edge.iter().for_each(|v| root[*v as usize] = *v);
		// how far everything else is from it, along the surface
		#[derive(PartialEq)]
		struct K(f32);
		impl Eq for K {}
		impl PartialOrd for K {
			fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
				Some(self.cmp(o))
			}
		}
		impl Ord for K {
			fn cmp(&self, o: &Self) -> std::cmp::Ordering {
				self.0.total_cmp(&o.0)
			}
		}
		let mut heap: BinaryHeap<(Reverse<K>, u32)> = edge.iter().map(|v| (Reverse(K(0.0)), *v)).collect();
		let mut far: rustc_hash::FxHashMap<u32, (f32, u32)> = Default::default();
		let mut verts = Vec::new();
		while let Some((Reverse(K(t)), v)) = heap.pop() {
			if t > dist[v as usize] {
				continue;
			}
			verts.push(v);
			let b = root[v as usize];
			let f = far.entry(b).or_insert((0.0, b));
			if t > f.0 {
				*f = (t, v);
			}
			s.around(v, |u| {
				let k = t + s.old(v).distance(s.old(u));
				if k < dist[u as usize] && k < d.r {
					dist[u as usize] = k;
					root[u as usize] = b;
					heap.push((Reverse(K(k)), u));
				}
			});
		}
		let middle = edge.iter().map(|v| s.old(*v)).sum::<Vec3>() / edge.len() as f32;
		let mut axis = Vec3::ZERO;
		let mut rim = rustc_hash::FxHashMap::default();
		for &v in &edge {
			let p = s.old(v);
			let n = s.old_normal(v);
			let mut along = Vec::new();
			s.along_border(v, |u| along.push(s.old(u)));
			let t = if along.len() > 1 { along[1] - along[0] } else { along.first().map_or(Vec3::X, |a| *a - p) }.normalize_or(Vec3::X);
			// away from the neighbours that are not on the edge
			let mut inside = Vec3::ZERO;
			s.around(v, |u| inside += s.old(u) - p);
			let mut out = t.cross(n).normalize_or(Vec3::X);
			if out.dot(inside) > 0.0 {
				out = -out;
			}
			axis += (p - middle).cross(t * if t.cross(n).dot(inside) > 0.0 { 1.0 } else { -1.0 });
			let end = far.get(&v).filter(|f| f.0 > d.r * 0.3).map_or(p - out * d.r, |f| s.old(f.1));
			rim.insert(v, (out, n, end));
		}
		let weight = (0..s.verts()).map(|v| if root[v] == NIL { 0.0 } else { profile.at(dist[v] / d.r) }).collect();
		Some(Boundary { weight, root, rim, middle, axis: axis.normalize_or(Vec3::Z), r: d.r, verts })
	}
	pub fn weight(&self, v: u32) -> f32 {
		self.weight.get(v as usize).copied().unwrap_or(0.0)
	}
	/// Where a vertex goes at full strength.
	pub fn moved(&self, s: &Shape, v: u32, q: Vec3, by: Vec3, turn: f32, how: BoundaryHow) -> Vec3 {
		let (out, n, end) = self.rim[&self.root[v as usize]];
		let w = self.weight(v);
		match how {
			BoundaryHow::Bend => {
				// the strip rolls up round the line where it ends
				let a = by.dot(n) / self.r * w;
				let p = end + Quat::from_axis_angle(out.cross(n).normalize_or(Vec3::X), a) * (q - end);
				q + (p - q) / w.max(1e-6)
			}
			BoundaryHow::Expand => q + out * by.dot(out),
			BoundaryHow::Inflate => q + s.old_normal(v) * by.dot(n),
			BoundaryHow::Grab => q + by,
			BoundaryHow::Twist => {
				let p = self.middle + Quat::from_axis_angle(self.axis, turn * w) * (q - self.middle);
				q + (p - q) / w.max(1e-6)
			}
			BoundaryHow::Smooth => q,
		}
	}
	/// Smooth the strip and its edge.
	pub fn even(&self, s: &Shape, rounds: f32, free: &(dyn Fn(u32) -> f32 + Sync)) -> Vec<(u32, Vec3)> {
		let mut p: rustc_hash::FxHashMap<u32, Vec3> = self.verts.iter().map(|v| (*v, s.old(*v))).collect();
		for i in 0..rounds.ceil() as u32 {
			let k = (rounds - i as f32).min(1.0);
			let at = |u: u32| p.get(&u).copied().unwrap_or_else(|| s.old(u));
			let next: Vec<(u32, Vec3)> = self.verts.iter().map(|v| (*v, at(*v).lerp(mean(s, *v, at), self.weight(*v) * free(*v) * k * 0.5))).collect();
			p.extend(next);
		}
		p.into_iter().collect()
	}
}
