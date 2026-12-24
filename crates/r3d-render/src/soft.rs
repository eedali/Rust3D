//! Ray tracing for cards without the hardware for it: trees of boxes in the heap that the shader (soft.wgsl) walks itself.
//! A mesh gets a tree over its triangles, every moment of the shutter one over the groups that move.
//!
//! A tree in words: where its things begin, the first step, then nodes of 16 words (two boxes, a step to each), then the
//! things in the order of the leaves. A step with the highest bit set is a leaf: four bits for their number less one, and
//! the first thing.
use crate::heap::Block;
use glam::{Mat4, Vec3};
use rayon::prelude::*;

/// A tree in the heap, and the box round it.
#[derive(Clone, Copy, Debug)]
pub struct Soft {
	pub block: Block,
	pub lo: Vec3,
	pub hi: Vec3,
}
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
	pub lo: Vec3,
	pub hi: Vec3,
}
impl Bounds {
	const NONE: Bounds = Bounds { lo: Vec3::INFINITY, hi: Vec3::NEG_INFINITY };
	fn with(self, o: Bounds) -> Bounds {
		Bounds { lo: self.lo.min(o.lo), hi: self.hi.max(o.hi) }
	}
	fn area(self) -> f32 {
		let d = (self.hi - self.lo).max(Vec3::ZERO);
		d.x * d.y + d.y * d.z + d.z * d.x
	}
	pub fn of(p: impl IntoIterator<Item = Vec3>) -> Bounds {
		p.into_iter().fold(Bounds::NONE, |b, p| Bounds { lo: b.lo.min(p), hi: b.hi.max(p) })
	}
	/// The box round this one after it was moved.
	pub fn moved(self, m: Mat4) -> Bounds {
		Bounds::of((0..8).map(|i| m.transform_point3(Vec3::new(if i & 1 == 0 { self.lo.x } else { self.hi.x }, if i & 2 == 0 { self.lo.y } else { self.hi.y }, if i & 4 == 0 { self.lo.z } else { self.hi.z }))))
	}
}
const LEAF: u32 = 1 << 31;
const HEAD: usize = 2;
const NODE: usize = 16;
#[derive(Clone, Copy)]
struct Node {
	sides: [Bounds; 2],
	steps: [u32; 2],
}
/// The form of a tree, without what lies in its leaves.
pub struct Tree {
	nodes: Vec<Node>,
	order: Vec<u32>,
	first: u32,
	pub around: Bounds,
}

/// Split by the surface area of the boxes, 16 slots along each axis.
fn grow(b: &[Bounds], idx: &mut [u32], base: u32, most: usize, depth: u32, out: &mut Vec<Node>) -> (u32, Bounds) {
	let n = idx.len();
	let (all, mid) = idx.iter().fold((Bounds::NONE, Bounds::NONE), |(a, m), i| {
		let x = b[*i as usize];
		let c = (x.lo + x.hi) * 0.5;
		(a.with(x), m.with(Bounds { lo: c, hi: c }))
	});
	let leaf = (LEAF | (n as u32 - 1) << 27 | base, all);
	if n == 1 {
		return leaf;
	}
	const S: usize = 16;
	let span = mid.hi - mid.lo;
	let mut best = (f32::INFINITY, 0, 0);
	// very uneven shapes must not make the tree deeper than the shader can follow
	if depth < 28 {
		for a in (0..3).filter(|a| span[*a] > 0.0) {
			let k = S as f32 * 0.9999 / span[a];
			let mut slots = [(Bounds::NONE, 0u32); S];
			for i in idx.iter() {
				let x = b[*i as usize];
				let s = &mut slots[((((x.lo[a] + x.hi[a]) * 0.5 - mid.lo[a]) * k) as usize).min(S - 1)];
				*s = (s.0.with(x), s.1 + 1);
			}
			let mut right = [(0.0, 0u32); S];
			let mut r = (Bounds::NONE, 0);
			for s in (1..S).rev() {
				r = (r.0.with(slots[s].0), r.1 + slots[s].1);
				right[s] = (r.0.area(), r.1);
			}
			let mut l = (Bounds::NONE, 0);
			for s in 1..S {
				l = (l.0.with(slots[s - 1].0), l.1 + slots[s - 1].1);
				if l.1 > 0 && right[s].1 > 0 {
					let c = l.0.area() * l.1 as f32 + right[s].0 * right[s].1 as f32;
					if c < best.0 {
						best = (c, a, s);
					}
				}
			}
		}
	}
	// a step down costs about as much as one triangle
	if n <= most && best.0 + all.area() >= all.area() * n as f32 {
		return leaf;
	}
	let at = if best.0.is_finite() {
		let (_, a, s) = best;
		let k = S as f32 * 0.9999 / span[a];
		let mut l = 0;
		for i in 0..n {
			let x = b[idx[i] as usize];
			if ((((x.lo[a] + x.hi[a]) * 0.5 - mid.lo[a]) * k) as usize) < s {
				idx.swap(i, l);
				l += 1;
			}
		}
		l
	} else {
		let a = span.max_position();
		let c = |i: &u32| b[*i as usize].lo[a] + b[*i as usize].hi[a];
		idx.select_nth_unstable_by(n / 2, |x, y| c(x).total_cmp(&c(y)));
		n / 2
	};
	let me = out.len();
	out.push(Node { sides: [Bounds::NONE; 2], steps: [0; 2] });
	let (l, r) = idx.split_at_mut(at);
	let ends = if n > 8192 {
		let (mut x, mut y) = (Vec::new(), Vec::new());
		let (l, r) = rayon::join(|| grow(b, l, base, most, depth + 1, &mut x), || grow(b, r, base + at as u32, most, depth + 1, &mut y));
		let mut join = |v: Vec<Node>, (s, b): (u32, Bounds)| {
			let o = out.len() as u32;
			let by = |s: u32| if s & LEAF == 0 { s + o } else { s };
			out.extend(v.into_iter().map(|n| Node { steps: n.steps.map(by), ..n }));
			(by(s), b)
		};
		[join(x, l), join(y, r)]
	} else {
		[grow(b, l, base, most, depth + 1, out), grow(b, r, base + at as u32, most, depth + 1, out)]
	};
	out[me] = Node { sides: ends.map(|e| e.1), steps: ends.map(|e| e.0) };
	(me as u32, all)
}

impl Tree {
	/// `most` things in a leaf, at most 16.
	pub fn new(b: &[Bounds], most: usize) -> Tree {
		let mut order: Vec<u32> = (0..b.len() as u32).collect();
		let mut nodes = Vec::with_capacity(b.len());
		let (first, around) = if b.is_empty() { (LEAF, Bounds { lo: Vec3::ZERO, hi: Vec3::ZERO }) } else { grow(b, &mut order, 0, most, 0, &mut nodes) };
		Tree { nodes, order, first, around }
	}
	/// New boxes for things that moved a little: the form stays.
	pub fn fit(&self, b: &[Bounds]) -> Tree {
		let mut nodes = self.nodes.clone();
		let mut own = vec![Bounds::NONE; nodes.len()];
		// children always come after their parents
		for i in (0..nodes.len()).rev() {
			let n = &mut nodes[i];
			for k in 0..2 {
				let s = n.steps[k];
				n.sides[k] = if s & LEAF == 0 { own[s as usize] } else { self.leaf(s).iter().fold(Bounds::NONE, |a, i| a.with(b[*i as usize])) };
			}
			own[i] = n.sides[0].with(n.sides[1]);
		}
		let around = if self.first & LEAF == 0 { own[0] } else { self.leaf(self.first).iter().fold(Bounds::NONE, |a, i| a.with(b[*i as usize])) };
		Tree { nodes, order: self.order.clone(), first: self.first, around }
	}
	fn leaf(&self, s: u32) -> &[u32] {
		let at = (s & 0x07ff_ffff) as usize;
		&self.order[at..(at + (s >> 27 & 15) as usize + 1).min(self.order.len())]
	}
	/// Words of the tree with `N` words for every thing.
	pub fn words<const N: usize>(&self, thing: impl Fn(u32) -> [u32; N] + Sync) -> Vec<u32> {
		let start = HEAD + self.nodes.len() * NODE;
		let mut w = vec![0u32; start + self.order.len().max(1) * N];
		w[0] = start as u32;
		w[1] = self.first;
		let (nodes, things) = w[HEAD..].split_at_mut(self.nodes.len() * NODE);
		nodes.par_chunks_exact_mut(NODE).with_min_len(1024).zip(&self.nodes).for_each(|(w, n)| {
			let f = |v: Vec3| v.to_array().map(f32::to_bits);
			w[..3].copy_from_slice(&f(n.sides[0].lo));
			w[3..6].copy_from_slice(&f(n.sides[0].hi));
			w[6..9].copy_from_slice(&f(n.sides[1].lo));
			w[9..12].copy_from_slice(&f(n.sides[1].hi));
			w[12..14].copy_from_slice(&n.steps);
		});
		things.par_chunks_exact_mut(N).with_min_len(1024).zip(&self.order).for_each(|(w, i)| w.copy_from_slice(&thing(*i)));
		w
	}
}

/// Triangles of a mesh, with its number inside of its group.
pub struct Part<'a> {
	pub positions: &'a [Vec3],
	pub indices: &'a [[u32; 3]],
	pub place: Mat4,
}
/// The words of a tree over the triangles of parts: a corner, two edges, the part and the triangle.
pub fn triangles(parts: &[Part], form: Option<&Tree>) -> (Vec<u32>, Tree) {
	let starts: Vec<usize> = parts.iter().scan(0, |n, p| { let s = *n; *n += p.indices.len(); Some(s) }).collect();
	let all: Vec<([Vec3; 3], u32, u32)> = parts
		.par_iter()
		.enumerate()
		.flat_map(|(k, p)| {
			let still = p.place == Mat4::IDENTITY;
			p.indices.par_iter().with_min_len(4096).enumerate().map(move |(t, i)| (i.map(|v| { let q = p.positions[v as usize]; if still { q } else { p.place.transform_point3(q) } }), k as u32, t as u32))
		})
		.collect();
	debug_assert_eq!(all.len(), starts.last().map_or(0, |s| s + parts.last().unwrap().indices.len()));
	let b: Vec<Bounds> = all.par_iter().with_min_len(4096).map(|t| Bounds::of(t.0)).collect();
	let tree = match form {
		Some(f) => f.fit(&b),
		None => Tree::new(&b, 4),
	};
	let w = tree.words(|i| {
		let ([a, b, c], part, t) = all.get(i as usize).copied().unwrap_or_default();
		let [a, u, v] = [a, b - a, c - a].map(|v| v.to_array().map(f32::to_bits));
		[a[0], a[1], a[2], u[0], u[1], u[2], v[0], v[1], v[2], part, t, 0]
	});
	(w, tree)
}

/// A group at one moment.
#[derive(Clone, Copy)]
pub struct Placed {
	pub tree: Soft,
	pub place: Mat4,
	pub first: u32,
	pub mask: u32,
}
/// The words of a tree over groups: the way in, the way out, the tree, the first instance and the mask.
pub fn moment(l: &[Placed]) -> Vec<u32> {
	let l: Vec<&Placed> = l.iter().filter(|p| p.place.determinant() != 0.0 && p.place.is_finite()).collect();
	let b: Vec<Bounds> = l.iter().map(|p| Bounds { lo: p.tree.lo, hi: p.tree.hi }.moved(p.place)).collect();
	Tree::new(&b, 1).words(|i| {
		let mut w = [0u32; 28];
		if let Some(p) = l.get(i as usize) {
			for (k, m) in [p.place.inverse(), p.place].iter().enumerate() {
				for (c, v) in [m.x_axis, m.y_axis, m.z_axis, m.w_axis].iter().enumerate() {
					w[k * 12 + c * 3..][..3].copy_from_slice(&v.truncate().to_array().map(f32::to_bits));
				}
			}
			w[24..27].copy_from_slice(&[p.tree.block.at, p.first, p.mask]);
		}
		w
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	/// Walk the words the way the shader does.
	fn nearest(w: &[u32], o: Vec3, d: Vec3) -> Option<(f32, u32)> {
		let v = |i: usize| Vec3::new(f32::from_bits(w[i]), f32::from_bits(w[i + 1]), f32::from_bits(w[i + 2]));
		let (mut best, mut todo) = (None, vec![w[1]]);
		while let Some(s) = todo.pop() {
			if s & LEAF != 0 {
				for k in 0..(s >> 27 & 15) + 1 {
					let i = w[0] as usize + ((s & 0x07ff_ffff) + k) as usize * 12;
					let (a, u, v) = (v(i), v(i + 3), v(i + 6));
					if let Some((t, _)) = r3d_geom::bvh::ray_triangle(o, d, [a, a + u, a + v]).filter(|h| h.0 > 0.0 && best.is_none_or(|b: (f32, u32)| h.0 < b.0)) {
						best = Some((t, w[i + 10]));
					}
				}
				continue;
			}
			let n = HEAD + s as usize * NODE;
			for k in 0..2 {
				let (a, b) = ((v(n + k * 6) - o) / d, (v(n + k * 6 + 3) - o) / d);
				if a.min(b).max_element().max(0.0) <= a.max(b).min_element() * 1.000001 {
					todo.push(w[n + 12 + k]);
				}
			}
		}
		best
	}
	#[test]
	fn a_tree_finds_what_looking_at_everything_finds() {
		let m = r3d_geom::prim::ico_sphere(1.0, 5);
		let p: Vec<Vec3> = m.positions.iter().map(|p| *p * (1.0 + 0.3 * (p.x * 7.0).sin())).collect();
		let t: Vec<[u32; 3]> = m.tris().0.iter().map(|t| t.map(|c| m.corner_verts[c as usize])).collect();
		let part = |p| [Part { positions: p, indices: &t, place: Mat4::IDENTITY }];
		let (w, tree) = triangles(&part(&p), None);
		assert_eq!(tree.order.len(), t.len());
		let moved: Vec<Vec3> = p.iter().map(|p| *p + Vec3::new(p.z * 0.2, 0.1, 0.0)).collect();
		let (w2, _) = triangles(&part(&moved), Some(&tree));
		for (w, p) in [(&w, &p), (&w2, &moved)] {
			let mut hits = 0;
			for i in 0..300 {
				let a = i as f32 * 0.7;
				let o = Vec3::new(a.cos() * 3.0, a.sin() * 3.0, (i as f32 * 0.37).sin() * 2.0);
				let d = (Vec3::new((i as f32).sin(), (i as f32 * 1.3).cos(), 0.1) * 0.8 - o).normalize();
				let all = t.iter().enumerate().filter_map(|(k, t)| r3d_geom::bvh::ray_triangle(o, d, t.map(|v| p[v as usize])).map(|h| (h.0, k as u32))).filter(|h| h.0 > 0.0).min_by(|a, b| a.0.total_cmp(&b.0));
				let near = nearest(w, o, d);
				assert_eq!(all.is_some(), near.is_some(), "ray {i}");
				if let (Some(a), Some(b)) = (all, near) {
					assert!((a.0 - b.0).abs() < 1e-5, "ray {i}: {a:?} {b:?}");
					hits += 1;
				}
			}
			assert!(hits > 200, "{hits}");
		}
	}
	#[test]
	fn things_in_one_place_do_not_make_it_deep() {
		let b = vec![Bounds { lo: Vec3::ZERO, hi: Vec3::ONE }; 5000];
		let t = Tree::new(&b, 4);
		fn depth(t: &Tree, s: u32) -> u32 {
			if s & LEAF != 0 { 0 } else { 1 + t.nodes[s as usize].steps.iter().map(|s| depth(t, *s)).max().unwrap() }
		}
		assert!(depth(&t, t.first) < 48);
		assert_eq!(t.words(|i| [i]).len(), HEAD + t.nodes.len() * NODE + 5000);
	}
}
