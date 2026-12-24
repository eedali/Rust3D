//! A mesh laid out for brushes: it is cut into leaves of about a thousand faces that lie together, and everything a dab
//! does (finding vertices, moving them, normals, boxes) touches only the leaves under it.
use glam::{Vec2, Vec3};
use r3d_core::{Mesh, attr};
use r3d_geom::bvh::{closest_on_triangle, ray_triangle};
use rayon::prelude::*;

pub const NIL: u32 = u32::MAX;
/// faces of a leaf
pub const LEAF: usize = 1024;

#[derive(Clone, Debug, Default)]
pub struct Leaf {
	pub lo: Vec3,
	pub hi: Vec3,
	/// the box before the stroke
	pub old: (Vec3, Vec3),
	pub faces: Vec<u32>,
	/// vertices that belong to this leaf and to no other
	pub verts: Vec<u32>,
	/// leaves that have a vertex or a face in common with this one
	pub near: Vec<u32>,
	/// the stroke in which the old places of the vertices were put aside
	pub(crate) kept: u32,
}
/// Corners round every vertex.
#[derive(Clone, Debug, Default)]
pub struct Rings {
	/// first, number, room
	pub at: Vec<[u32; 3]>,
	pub list: Vec<u32>,
	/// room given up when lists grew
	pub lost: usize,
}
impl Rings {
	#[inline]
	pub fn of(&self, v: u32) -> &[u32] {
		let [a, n, _] = self.at[v as usize];
		&self.list[a as usize..(a + n) as usize]
	}
	pub fn push(&mut self, v: u32, c: u32) {
		let [a, n, cap] = self.at[v as usize];
		if n == cap {
			let more = (cap * 2).max(8);
			let b = self.list.len() as u32;
			self.list.extend_from_within(a as usize..(a + n) as usize);
			self.list.resize((b + more) as usize, NIL);
			self.lost += cap as usize;
			self.at[v as usize] = [b, n, more];
		}
		let r = &mut self.at[v as usize];
		self.list[(r[0] + r[1]) as usize] = c;
		r[1] += 1;
	}
	pub fn remove(&mut self, v: u32, c: u32) {
		let r = &mut self.at[v as usize];
		let l = &mut self.list[r[0] as usize..(r[0] + r[1]) as usize];
		if let Some(i) = l.iter().position(|x| *x == c) {
			let n = l.len();
			l.swap(i, n - 1);
			r[1] -= 1;
		}
	}
	pub fn clear(&mut self, v: u32) {
		self.at[v as usize][1] = 0;
	}
	/// Close the gaps when there are many.
	pub fn pack(&mut self) {
		if self.lost * 2 < self.list.len() || self.lost < 100_000 {
			return;
		}
		let mut l = Vec::with_capacity(self.list.len() - self.lost + self.at.len());
		for r in &mut self.at {
			let a = r[0] as usize;
			r[0] = l.len() as u32;
			r[2] = r[1] + 1;
			l.extend_from_slice(&self.list[a..a + r[1] as usize]);
			l.push(NIL);
		}
		self.list = l;
		self.lost = 0;
	}
	pub fn swap(&mut self, v: u32, from: u32, to: u32) {
		let [a, n, _] = self.at[v as usize];
		if let Some(x) = self.list[a as usize..(a + n) as usize].iter_mut().find(|x| **x == from) {
			*x = to;
		}
	}
}
#[derive(Clone, Copy, Debug)]
pub struct Hit {
	pub p: Vec3,
	pub face: u32,
	/// corner of the face nearest to the place
	pub vert: u32,
	pub t: f32,
}

#[derive(Default)]
pub struct Shape {
	pub pos: Vec<Vec3>,
	pub nrm: Vec<Vec3>,
	/// per vertex, or empty
	pub mask: Vec<f32>,
	/// per face, or empty
	pub sets: Vec<i32>,
	/// per face, or empty
	pub hidden: Vec<u8>,
	/// Strength per vertex the brush finds by itself, or empty.
	pub auto: Vec<f32>,
	/// first corner of every face; empty when all faces are triangles
	pub off: Vec<u32>,
	pub cv: Vec<u32>,
	/// face of every corner; empty for triangles
	cf: Vec<u32>,
	pub rings: Rings,
	/// lies on an open edge, or where the faces do not close round the vertex
	pub border: Vec<bool>,
	pub leaves: Vec<Leaf>,
	pub vleaf: Vec<u32>,
	pub fleaf: Vec<u32>,
	opos: Vec<Vec3>,
	onrm: Vec<Vec3>,
	stroke: u32,
	moved: Vec<u32>,
	now: u32,
}

fn cut(items: &mut [(Vec3, u32)], out: &mut Vec<Vec<u32>>) {
	if items.len() <= LEAF {
		out.push(items.iter().map(|x| x.1).collect());
		return;
	}
	let (lo, hi) = items.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
	let d = hi - lo;
	let k = if d.x >= d.y && d.x >= d.z { 0 } else if d.y >= d.z { 1 } else { 2 };
	let m = items.len() / 2;
	items.select_nth_unstable_by(m, |a, b| a.0[k].total_cmp(&b.0[k]));
	let (a, b) = items.split_at_mut(m);
	let mut right = Vec::new();
	if a.len() > 16 * LEAF {
		rayon::join(|| cut(a, out), || cut(b, &mut right));
	} else {
		cut(a, out);
		cut(b, &mut right);
	}
	out.append(&mut right);
}

impl Shape {
	/// `pos` may differ from the positions of the mesh: a shape key, a level of a multiresolution mesh.
	pub fn new(m: &Mesh, pos: &[Vec3]) -> Shape {
		let tri = m.corners() == 3 * m.faces() && m.face_offsets.iter().enumerate().all(|(i, o)| *o as usize == 3 * i);
		let mut s = Shape { pos: pos.to_vec(), cv: m.corner_verts.to_vec(), ..Default::default() };
		if !tri {
			s.off = m.face_offsets.to_vec();
			s.cf = vec![0; m.corners()];
			for f in 0..m.faces() {
				s.cf[m.face_range(f)].fill(f as u32);
			}
		}
		s.mask = m.floats(attr::MASK).filter(|x| x.len() == pos.len()).map(|x| x.to_vec()).unwrap_or_default();
		s.sets = m.ints(attr::FACE_SET).filter(|x| x.len() == m.faces()).map(|x| x.to_vec()).unwrap_or_default();
		s.hidden = m.bools(attr::HIDE_FACE).filter(|x| x.len() == m.faces() && x.iter().any(|h| *h != 0)).map(|x| x.to_vec()).unwrap_or_default();
		// ---- corners round the vertices
		let mut at = vec![[0u32; 3]; pos.len()];
		s.cv.iter().for_each(|v| at[*v as usize][2] += 1);
		let mut n = 0;
		for a in &mut at {
			a[0] = n;
			n += a[2];
		}
		s.rings.list = vec![0; n as usize];
		for (c, v) in s.cv.iter().enumerate() {
			let a = &mut at[*v as usize];
			s.rings.list[(a[0] + a[1]) as usize] = c as u32;
			a[1] += 1;
		}
		s.rings.at = at;
		s.border = (0..pos.len() as u32).into_par_iter().with_min_len(4096).map(|v| s.is_open(v)).collect();
		// ---- leaves
		let mut items: Vec<(Vec3, u32)> = (0..s.faces()).into_par_iter().with_min_len(8192).map(|f| { let r = s.face(f as u32); (r.iter().map(|v| s.pos[*v as usize]).sum::<Vec3>() / r.len() as f32, f as u32) }).collect();
		let mut lists = Vec::new();
		if !items.is_empty() {
			cut(&mut items, &mut lists);
		}
		drop(items);
		s.fleaf = vec![0; s.faces()];
		s.vleaf = vec![NIL; pos.len()];
		for (i, faces) in lists.into_iter().enumerate() {
			let mut verts = Vec::with_capacity(faces.len());
			for f in &faces {
				s.fleaf[*f as usize] = i as u32;
				for c in s.range(*f) {
					let v = s.cv[c];
					if s.vleaf[v as usize] == NIL {
						s.vleaf[v as usize] = i as u32;
						verts.push(v);
					}
				}
			}
			s.leaves.push(Leaf { faces, verts, ..Default::default() });
		}
		s.link(&(0..s.leaves.len() as u32).collect::<Vec<_>>());
		let b: Vec<(Vec3, Vec3)> = (0..s.leaves.len()).into_par_iter().map(|i| s.bounds_of(i)).collect();
		s.leaves.iter_mut().zip(b).for_each(|(l, b)| (l.lo, l.hi) = b);
		s.nrm = (0..pos.len() as u32).into_par_iter().with_min_len(2048).map(|v| s.normal(v)).collect();
		s.moved = vec![0; pos.len()];
		s
	}
	/// Find the neighbours of some leaves anew.
	pub fn link(&mut self, which: &[u32]) {
		let pairs: Vec<Vec<(u32, u32)>> = which
			.par_iter()
			.map(|&i| {
				let mut l = Vec::new();
				for f in &self.leaves[i as usize].faces {
					let r = self.face(*f);
					if r.iter().all(|v| self.vleaf[*v as usize] == i) {
						continue;
					}
					for a in r.iter().map(|v| self.vleaf[*v as usize]).chain([i]) {
						for b in r.iter().map(|v| self.vleaf[*v as usize]).chain([i]) {
							if a != b {
								l.push((a, b));
							}
						}
					}
				}
				l.sort_unstable();
				l.dedup();
				l
			})
			.collect();
		for (a, b) in pairs.into_iter().flatten() {
			for (a, b) in [(a, b), (b, a)] {
				let n = &mut self.leaves[a as usize].near;
				if !n.contains(&b) {
					n.push(b);
				}
			}
		}
	}

	// ---- faces and their surroundings
	pub fn verts(&self) -> usize {
		self.pos.len()
	}
	pub fn faces(&self) -> usize {
		if self.off.is_empty() { self.cv.len() / 3 } else { self.off.len() - 1 }
	}
	#[inline]
	pub fn range(&self, f: u32) -> std::ops::Range<usize> {
		if self.off.is_empty() { 3 * f as usize..3 * f as usize + 3 } else { self.off[f as usize] as usize..self.off[f as usize + 1] as usize }
	}
	#[inline]
	pub fn face(&self, f: u32) -> &[u32] {
		&self.cv[self.range(f)]
	}
	#[inline]
	pub fn face_of(&self, c: u32) -> u32 {
		if self.cf.is_empty() { c / 3 } else { self.cf[c as usize] }
	}
	/// The vertices before and after a corner.
	#[inline]
	pub fn beside(&self, c: u32) -> (u32, u32) {
		let r = self.range(self.face_of(c));
		let c = c as usize;
		(self.cv[if c == r.start { r.end - 1 } else { c - 1 }], self.cv[if c + 1 == r.end { r.start } else { c + 1 }])
	}
	/// Vertices joined to `v` by an edge, each once.
	#[inline]
	pub fn around(&self, v: u32, mut f: impl FnMut(u32)) {
		let ring = self.rings.of(v);
		if !self.border[v as usize] {
			ring.iter().for_each(|c| f(self.beside(*c).1));
			return;
		}
		for (i, c) in ring.iter().enumerate() {
			let (p, n) = self.beside(*c);
			if !ring[..i].iter().any(|d| { let b = self.beside(*d); b.0 == n || b.1 == n }) {
				f(n);
			}
			if p != n && !ring[..i].iter().any(|d| { let b = self.beside(*d); b.0 == p || b.1 == p }) {
				f(p);
			}
		}
	}
	/// Neighbours along open edges.
	pub fn along_border(&self, v: u32, mut f: impl FnMut(u32)) {
		let ring = self.rings.of(v);
		let count = |w: u32| ring.iter().map(|d| { let b = self.beside(*d); (b.0 == w) as u32 + (b.1 == w) as u32 }).sum::<u32>();
		for c in ring {
			let (p, n) = self.beside(*c);
			for w in [p, n] {
				if count(w) == 1 {
					f(w);
				}
			}
		}
	}
	/// The faces do not form one closed ring.
	pub fn is_open(&self, v: u32) -> bool {
		let ring = self.rings.of(v);
		ring.iter().any(|c| {
			let n = self.beside(*c).1;
			let (mut before, mut after) = (0, 0);
			for d in ring {
				let b = self.beside(*d);
				before += (b.0 == n) as u32;
				after += (b.1 == n) as u32;
			}
			before != 1 || after != 1
		})
	}
	/// Normal times twice the area.
	#[inline]
	pub fn face_cross(&self, f: u32) -> Vec3 {
		let r = self.face(f);
		let p = |i: usize| self.pos[r[i] as usize];
		if r.len() == 3 { (p(1) - p(0)).cross(p(2) - p(0)) } else if r.len() == 4 { (p(2) - p(0)).cross(p(3) - p(1)) } else { (1..r.len() - 1).map(|i| (p(i) - p(0)).cross(p(i + 1) - p(0))).sum() }
	}
	pub fn center(&self, f: u32) -> Vec3 {
		let r = self.face(f);
		r.iter().map(|v| self.pos[*v as usize]).sum::<Vec3>() / r.len() as f32
	}
	/// Weighted by the angles of the faces, as the renderer does it.
	pub fn normal(&self, v: u32) -> Vec3 {
		let o = self.pos[v as usize];
		let mut s = Vec3::ZERO;
		for c in self.rings.of(v) {
			let (p, n) = self.beside(*c);
			let (a, b) = (self.pos[p as usize] - o, self.pos[n as usize] - o);
			let w = a.angle_between(b);
			if w.is_finite() {
				s += self.face_cross(self.face_of(*c)).normalize_or_zero() * w;
			}
		}
		s.normalize_or(Vec3::Z)
	}
	pub fn bounds_of(&self, leaf: usize) -> (Vec3, Vec3) {
		let mut b = (Vec3::MAX, Vec3::MIN);
		for f in &self.leaves[leaf].faces {
			for c in self.range(*f) {
				let p = self.pos[self.cv[c] as usize];
				b = (b.0.min(p), b.1.max(p));
			}
		}
		for v in &self.leaves[leaf].verts {
			b = (b.0.min(self.pos[*v as usize]), b.1.max(self.pos[*v as usize]));
		}
		b
	}
	pub fn bounds(&self) -> (Vec3, Vec3) {
		self.leaves.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), l| (a.min(l.lo), b.max(l.hi)))
	}
	pub fn size(&self) -> f32 {
		if self.leaves.is_empty() { 0.0 } else { let b = self.bounds(); (b.1 - b.0).length() }
	}
	#[inline]
	pub fn mask_at(&self, v: u32) -> f32 {
		if self.mask.is_empty() { 0.0 } else { self.mask[v as usize] }
	}
	#[inline]
	pub fn set_of(&self, f: u32) -> i32 {
		if self.sets.is_empty() { 1 } else { self.sets[f as usize] }
	}
	pub fn is_hidden(&self, f: u32) -> bool {
		!self.hidden.is_empty() && self.hidden[f as usize] != 0
	}
	/// Nothing of what lies round the vertex can be seen.
	pub fn vert_hidden(&self, v: u32) -> bool {
		!self.hidden.is_empty() && self.rings.of(v).iter().all(|c| self.is_hidden(self.face_of(*c)))
	}

	// ---- the state before the stroke
	pub fn begin(&mut self) {
		self.stroke += 1;
	}
	#[inline]
	pub fn is_kept(&self, leaf: u32) -> bool {
		self.leaves[leaf as usize].kept == self.stroke
	}
	/// Put the places and normals of these leaves aside, unless this stroke has done so.
	pub fn keep(&mut self, leaves: &[u32]) {
		if self.opos.len() < self.pos.len() {
			self.opos.resize(self.pos.len(), Vec3::ZERO);
			self.onrm.resize(self.pos.len(), Vec3::ZERO);
		}
		for i in leaves {
			let l = &mut self.leaves[*i as usize];
			if l.kept == self.stroke {
				continue;
			}
			l.kept = self.stroke;
			l.old = (l.lo, l.hi);
			for v in &l.verts {
				self.opos[*v as usize] = self.pos[*v as usize];
				self.onrm[*v as usize] = self.nrm[*v as usize];
			}
		}
	}
	/// Where a vertex was when the stroke began.
	#[inline]
	pub fn old(&self, v: u32) -> Vec3 {
		let l = self.vleaf[v as usize];
		if l != NIL && self.is_kept(l) { self.opos[v as usize] } else { self.pos[v as usize] }
	}
	#[inline]
	pub fn old_normal(&self, v: u32) -> Vec3 {
		let l = self.vleaf[v as usize];
		if l != NIL && self.is_kept(l) { self.onrm[v as usize] } else { self.nrm[v as usize] }
	}
	/// For vertices made during the stroke.
	pub fn set_old(&mut self, v: u32, p: Vec3, n: Vec3) {
		if self.opos.len() <= v as usize {
			self.opos.resize(v as usize + 1, Vec3::ZERO);
			self.onrm.resize(v as usize + 1, Vec3::ZERO);
		}
		self.opos[v as usize] = p;
		self.onrm[v as usize] = n;
	}
	pub fn grow(&mut self, verts: usize) {
		self.moved.resize(verts, 0);
	}
	/// Vertex `v` goes, the last one takes its number.
	pub fn drop_vert(&mut self, v: usize) {
		let last = self.pos.len() - 1;
		// `set_old` may not have been called for all of them
		if self.opos.len() > last {
			self.opos.swap(v, last);
			self.onrm.swap(v, last);
			self.opos.truncate(last);
			self.onrm.truncate(last);
		}
		self.pos.swap_remove(v);
		self.nrm.swap_remove(v);
		self.border.swap_remove(v);
		self.vleaf.swap_remove(v);
		self.moved.swap_remove(v);
		let r = self.rings.at.swap_remove(v);
		self.rings.lost += r[2] as usize;
		if !self.mask.is_empty() {
			self.mask.swap_remove(v);
		}
		if !self.auto.is_empty() {
			self.auto.swap_remove(v);
		}
	}
	fn box_of(&self, leaf: u32, old: bool) -> (Vec3, Vec3) {
		let l = &self.leaves[leaf as usize];
		if old && self.is_kept(leaf) { l.old } else { (l.lo, l.hi) }
	}

	// ---- finding
	/// Leaves whose box comes nearer than `r` to `p`.
	pub fn near(&self, p: Vec3, r: f32, old: bool, out: &mut Vec<u32>) {
		for i in 0..self.leaves.len() as u32 {
			let (lo, hi) = self.box_of(i, old);
			let mut d = (lo - p).max(p - hi).max(Vec3::ZERO).length_squared();
			if old && d > r * r {
				let (lo, hi) = self.box_of(i, false);
				d = d.min((lo - p).max(p - hi).max(Vec3::ZERO).length_squared());
			}
			if d <= r * r {
				out.push(i);
			}
		}
	}
	/// First hit of a ray. `old`: on the surface as it was when the stroke began.
	pub fn ray(&self, o: Vec3, d: Vec3, old: bool) -> Option<Hit> {
		let inv = d.recip();
		let mut l: Vec<(f32, u32)> = Vec::new();
		for i in 0..self.leaves.len() as u32 {
			let (lo, hi) = self.box_of(i, old);
			let (a, b) = ((lo - o) * inv, (hi - o) * inv);
			let (near, far) = (a.min(b).max_element().max(0.0), a.max(b).min_element());
			if near <= far * 1.000_001 + 1e-9 {
				l.push((near, i));
			}
		}
		l.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
		let at = |v: u32| if old { self.old(v) } else { self.pos[v as usize] };
		let mut best: Option<Hit> = None;
		for (near, i) in l {
			if best.is_some_and(|b| b.t < near) {
				break;
			}
			for &f in &self.leaves[i as usize].faces {
				if self.is_hidden(f) {
					continue;
				}
				let r = self.face(f);
				for k in 1..r.len() - 1 {
					let v = [r[0], r[k], r[k + 1]];
					if let Some((t, w)) = ray_triangle(o, d, v.map(at)).filter(|h| h.0 >= 0.0 && best.is_none_or(|b| h.0 < b.t)) {
						let m = if w.x >= w.y && w.x >= w.z { 0 } else if w.y >= w.z { 1 } else { 2 };
						best = Some(Hit { p: o + d * t, face: f, vert: v[m], t });
					}
				}
			}
		}
		best
	}
	/// Nearest place on the surface.
	pub fn nearest(&self, p: Vec3, old: bool) -> Option<Hit> {
		let mut l: Vec<(f32, u32)> = (0..self.leaves.len() as u32).map(|i| { let (lo, hi) = self.box_of(i, old); ((lo - p).max(p - hi).max(Vec3::ZERO).length_squared(), i) }).collect();
		l.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
		let at = |v: u32| if old { self.old(v) } else { self.pos[v as usize] };
		let mut best: Option<Hit> = None;
		for (d, i) in l {
			if best.is_some_and(|b| b.t < d) {
				break;
			}
			for &f in &self.leaves[i as usize].faces {
				if self.is_hidden(f) {
					continue;
				}
				let r = self.face(f);
				for k in 1..r.len() - 1 {
					let v = [r[0], r[k], r[k + 1]];
					let (q, w) = closest_on_triangle(p, v.map(at));
					let t = q.distance_squared(p);
					if best.is_none_or(|b| t < b.t) {
						let m = if w.x >= w.y && w.x >= w.z { 0 } else if w.y >= w.z { 1 } else { 2 };
						best = Some(Hit { p: q, face: f, vert: v[m], t });
					}
				}
			}
		}
		best.map(|b| Hit { t: b.t.sqrt(), ..b })
	}

	// ---- moving
	/// Work something out for vertices of some leaves, on all cores.
	pub fn each<T: Send>(&self, leaves: &[u32], f: impl Fn(u32) -> Option<T> + Sync) -> Vec<(u32, T)> {
		let l: Vec<Vec<(u32, T)>> = leaves.par_iter().map(|i| self.leaves[*i as usize].verts.iter().filter_map(|v| f(*v).map(|x| (*v, x))).collect()).collect();
		let mut out = Vec::with_capacity(l.iter().map(Vec::len).sum());
		l.into_iter().for_each(|mut x| out.append(&mut x));
		out
	}
	/// Put vertices elsewhere; normals and boxes follow. Returns the vertices whose normal is new.
	pub fn put(&mut self, l: &[(u32, Vec3)]) -> Vec<u32> {
		if l.is_empty() {
			return Vec::new();
		}
		self.now += 1;
		let mut mark = vec![0u8; self.leaves.len()];
		for (v, p) in l {
			self.pos[*v as usize] = *p;
			self.moved[*v as usize] = self.now;
			let k = self.vleaf[*v as usize];
			if k != NIL {
				mark[k as usize] = 2;
			}
		}
		for i in 0..mark.len() {
			if mark[i] == 2 {
				for n in &self.leaves[i].near {
					mark[*n as usize] = mark[*n as usize].max(1);
				}
			}
		}
		let halo: Vec<u32> = (0..mark.len() as u32).filter(|i| mark[*i as usize] > 0).collect();
		self.refresh(&halo)
	}
	/// Normals beside moved vertices, and boxes, of some leaves.
	pub fn refresh(&mut self, halo: &[u32]) -> Vec<u32> {
		let (moved, now) = (&self.moved, self.now);
		let made: Vec<((Vec3, Vec3), Vec<(u32, Vec3)>)> = halo
			.par_iter()
			.map(|&i| {
				let near = |v: u32| moved[v as usize] == now || self.rings.of(v).iter().any(|c| self.face(self.face_of(*c)).iter().any(|w| moved[*w as usize] == now));
				(self.bounds_of(i as usize), self.leaves[i as usize].verts.iter().filter(|v| near(**v)).map(|v| (*v, self.normal(*v))).collect())
			})
			.collect();
		let mut out = Vec::with_capacity(made.iter().map(|m| m.1.len()).sum());
		for (i, (b, n)) in halo.iter().zip(made) {
			(self.leaves[*i as usize].lo, self.leaves[*i as usize].hi) = b;
			for (v, n) in n {
				self.nrm[v as usize] = n;
				out.push(v);
			}
		}
		out
	}
	/// For topology that changed: the vertex counts as moved.
	pub fn mark_moved(&mut self, v: u32) {
		self.moved[v as usize] = self.now;
	}
	pub fn next_move(&mut self) {
		self.now += 1;
	}
}

/// Axes on a surface with the normal `n`, the second one along `d` as far as possible.
pub fn frame(n: Vec3, d: Vec3) -> (Vec3, Vec3) {
	let y = (d - n * n.dot(d)).normalize_or(n.any_orthonormal_vector());
	(y.cross(n), y)
}
pub fn local(q: Vec3, axes: (Vec3, Vec3), r: f32) -> Vec2 {
	Vec2::new(q.dot(axes.0), q.dot(axes.1)) / r
}

#[cfg(test)]
mod tests {
	use super::*;
	use r3d_geom::{normals, prim, testing::Rng};
	#[test]
	fn leaves_cover_the_mesh_and_find_what_a_search_of_everything_finds() {
		for m in [prim::uv_sphere(1.0, 64, 40), prim::grid(2.0, 60, 60), r3d_geom::subdiv::catmull_clark(&prim::cube(2.0), 5, &Default::default())] {
			let s = Shape::new(&m, &m.positions);
			assert_eq!(s.leaves.iter().map(|l| l.faces.len()).sum::<usize>(), m.faces());
			assert_eq!(s.leaves.iter().map(|l| l.verts.len()).sum::<usize>(), m.verts());
			let n = normals::vertex_normals(&m);
			assert!(s.nrm.iter().zip(&n).all(|(a, b)| a.distance(*b) < 1e-2));
			let (t, _, _) = r3d_geom::bvh::Tris::of(&m);
			let mut r = Rng(3);
			for _ in 0..60 {
				let (o, d) = (r.v3() * 3.0, r.v3().normalize());
				let (a, b) = (s.ray(o, d, false), t.ray(o, d, f32::MAX));
				assert_eq!(a.is_some(), b.is_some());
				assert!(a.is_none_or(|a| (a.t - b.unwrap().t).abs() < 1e-2));
				let (a, b) = (s.nearest(o, false).unwrap(), t.nearest(o, f32::MAX).unwrap());
				assert!((a.t - b.t).abs() < 1e-2);
			}
			// neighbours are the ends of the edges
			let mut deg = vec![0; m.verts()];
			m.edges.iter().flatten().for_each(|v| deg[*v as usize] += 1);
			for v in 0..m.verts() as u32 {
				let mut k = 0;
				s.around(v, |_| k += 1);
				assert_eq!(k, deg[v as usize], "vertex {v}");
			}
		}
	}
	#[test]
	fn moving_a_few_vertices_is_the_same_as_starting_anew() {
		let m = prim::uv_sphere(1.0, 96, 64);
		let mut s = Shape::new(&m, &m.positions);
		s.begin();
		let mut l = Vec::new();
		s.near(Vec3::X, 0.3, false, &mut l);
		assert!(!l.is_empty() && l.len() < s.leaves.len());
		s.keep(&l);
		let to = s.each(&l, |v| (s.pos[v as usize].distance(Vec3::X) < 0.3).then(|| s.pos[v as usize] * 1.2));
		s.put(&to);
		let mut b = m.clone();
		b.positions = s.pos.clone().into();
		let n = Shape::new(&b, &b.positions);
		assert!(s.nrm.iter().zip(&n.nrm).all(|(a, b)| a.distance(*b) < 1e-5));
		assert!(s.leaves.iter().zip(&n.leaves).count() > 1);
		for i in 0..s.leaves.len() {
			assert_eq!(s.bounds_of(i), (s.leaves[i].lo, s.leaves[i].hi));
		}
		let v = to[0].0;
		assert!(s.old(v) == m.positions[v as usize] && s.pos[v as usize] == to[0].1);
		assert!((s.ray(Vec3::X * 3.0, Vec3::NEG_X, true).unwrap().p.x - 1.0).abs() < 1e-3);
		assert!((s.ray(Vec3::X * 3.0, Vec3::NEG_X, false).unwrap().p.x - 1.2).abs() < 1e-3);
	}
}
