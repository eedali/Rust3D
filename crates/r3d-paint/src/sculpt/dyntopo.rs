//! Dynamic topology: triangles under the brush are cut and joined until their edges have the length that is asked for.
//! Long edges are split, short ones collapsed, and diagonals turned towards even triangles (after Botsch & Kobbelt 2004,
//! "A remeshing approach to multiresolution modeling"). All arrays stay without gaps the whole time: what goes is
//! replaced by the last element, so the mesh is whole after every dab.
use super::brush::Refine;
use crate::pool::Pool;
use crate::shape::{LEAF, Leaf, NIL, Shape};
use glam::{Vec2, Vec3, Vec4};
use r3d_core::{AttrData, Attribute, Buf, Domain, Mesh, attr};
use r3d_geom::bvh::closest_on_triangle;

/// An attribute that goes along.
enum Data {
	Bool(Vec<u8>, Pool<u8>),
	I32(Vec<i32>, Pool<i32>),
	F32(Vec<f32>, Pool<f32>),
	Vec2(Vec<Vec2>, Pool<Vec2>),
	Vec3(Vec<Vec3>, Pool<Vec3>),
	Vec4(Vec<Vec4>, Pool<Vec4>),
}
macro_rules! each {
	($s:expr, $v:ident, $p:ident => $e:expr) => {
		match $s {
			Data::Bool($v, $p) => $e,
			Data::I32($v, $p) => $e,
			Data::F32($v, $p) => $e,
			Data::Vec2($v, $p) => $e,
			Data::Vec3($v, $p) => $e,
			Data::Vec4($v, $p) => $e,
		}
	};
}
macro_rules! mixed {
	($s:expr, $a:expr, $b:expr, $t:expr, $v:ident, $p:ident, $x:ident => $e:expr) => {
		match $s {
			Data::Bool($v, $p) => { let $x = $v[if $t < 0.5 { $a } else { $b }]; $e }
			Data::I32($v, $p) => { let $x = $v[if $t < 0.5 { $a } else { $b }]; $e }
			Data::F32($v, $p) => { let $x = $v[$a] + ($v[$b] - $v[$a]) * $t; $e }
			Data::Vec2($v, $p) => { let $x = $v[$a].lerp($v[$b], $t); $e }
			Data::Vec3($v, $p) => { let $x = $v[$a].lerp($v[$b], $t); $e }
			Data::Vec4($v, $p) => { let $x = $v[$a].lerp($v[$b], $t); $e }
		}
	};
}
impl Data {
	fn new(a: &AttrData) -> Data {
		macro_rules! make {
			($k:ident, $b:ident) => {{
				let mut p = Pool::default();
				p.adopt($b);
				Data::$k($b.to_vec(), p)
			}};
		}
		match a {
			AttrData::Bool(b) => make!(Bool, b),
			AttrData::I32(b) => make!(I32, b),
			AttrData::F32(b) => make!(F32, b),
			AttrData::Vec2(b) => make!(Vec2, b),
			AttrData::Vec3(b) => make!(Vec3, b),
			AttrData::Vec4(b) => make!(Vec4, b),
		}
	}
	fn publish(&mut self) -> AttrData {
		macro_rules! make {
			($k:ident, $v:ident, $p:ident) => {
				AttrData::$k($p.publish($v.len(), |i| $v[i]))
			};
		}
		match self {
			Data::Bool(v, p) => make!(Bool, v, p),
			Data::I32(v, p) => make!(I32, v, p),
			Data::F32(v, p) => make!(F32, v, p),
			Data::Vec2(v, p) => make!(Vec2, v, p),
			Data::Vec3(v, p) => make!(Vec3, v, p),
			Data::Vec4(v, p) => make!(Vec4, v, p),
		}
	}
	fn push(&mut self, a: usize, b: usize, t: f32) {
		mixed!(self, a, b, t, v, p, x => { p.touch(v.len()); v.push(x); })
	}
	fn push_default(&mut self) {
		each!(self, v, p => { p.touch(v.len()); v.push(Default::default()); })
	}
	fn set(&mut self, k: usize, a: usize, b: usize, t: f32) {
		mixed!(self, a, b, t, v, p, x => { v[k] = x; p.touch(k); })
	}
	/// Element `i` goes, the last one takes its place.
	fn drop(&mut self, i: usize) {
		each!(self, v, p => { v.swap_remove(i); p.touch(i.min(v.len().saturating_sub(1))); })
	}
	fn swap(&mut self, i: usize, j: usize) {
		each!(self, v, p => { v.swap(i, j); p.touch(i); p.touch(j); })
	}
	fn same(&self, i: usize, j: usize) -> bool {
		each!(self, v, _p => v[i] == v[j])
	}
}
pub struct Topology {
	pub edges: Vec<[u32; 2]>,
	/// edge of every corner
	pub ce: Vec<u32>,
	/// edges without a face: no corner leads to them
	wires: Vec<u32>,
	/// vertices, corners, faces, edges
	rows: [Vec<(String, Data)>; 4],
	p_cv: Pool<u32>,
	p_ce: Pool<u32>,
	p_edges: Pool<[u32; 2]>,
	p_off: Pool<u32>,
	/// something is different from the mesh in the document
	pub changed: bool,
	/// attributes as they were taken: other ones mean somebody else changed them
	seen: Vec<(String, usize)>,
}
const LARGEST_RING: usize = 24;

fn keys(m: &Mesh) -> Vec<(String, usize)> {
	let own = |n: &str| matches!(n, attr::MASK | attr::FACE_SET | attr::HIDE_FACE);
	m.attrs.iter().filter(|a| !own(a.0)).map(|(n, a)| (n.clone(), a.data.key())).collect()
}
impl Topology {
	pub fn new(m: &Mesh) -> Topology {
		let mut rows: [Vec<(String, Data)>; 4] = Default::default();
		for (n, a) in &m.attrs {
			if matches!(n.as_str(), attr::MASK | attr::FACE_SET | attr::HIDE_FACE | attr::NORMAL) {
				continue;
			}
			let k = match a.domain {
				Domain::Vertex => 0,
				Domain::Corner => 1,
				Domain::Face => 2,
				Domain::Edge => 3,
			};
			rows[k].push((n.clone(), Data::new(&a.data)));
		}
		let mut used = vec![false; m.edges.len()];
		m.corner_edges.iter().for_each(|e| used[*e as usize] = true);
		let wires = (0..m.edges.len() as u32).filter(|e| !used[*e as usize]).collect();
		let mut t = Topology { edges: m.edges.to_vec(), ce: m.corner_edges.to_vec(), wires, rows, p_cv: Pool::default(), p_ce: Pool::default(), p_edges: Pool::default(), p_off: Pool::default(), changed: false, seen: keys(m) };
		t.p_cv.adopt(&m.corner_verts);
		t.p_ce.adopt(&m.corner_edges);
		t.p_edges.adopt(&m.edges);
		t.p_off.adopt(&m.face_offsets);
		t
	}
	pub fn fits(&self, m: &Mesh) -> bool {
		self.seen == keys(m)
	}
	/// Everything but positions and what the brushes paint themselves. Returns corners and offsets as they are in the mesh now.
	pub fn write(&mut self, s: &Shape, m: &mut Mesh) -> (Buf<u32>, Buf<u32>) {
		if self.changed {
			m.corner_verts = self.p_cv.publish(s.cv.len(), |i| s.cv[i]);
			m.corner_edges = self.p_ce.publish(self.ce.len(), |i| self.ce[i]);
			m.edges = self.p_edges.publish(self.edges.len(), |i| self.edges[i]);
			m.face_offsets = self.p_off.publish(s.faces() + 1, |i| 3 * i as u32);
			for (k, l) in self.rows.iter_mut().enumerate() {
				for (n, d) in l {
					m.attrs.insert(n.clone(), Attribute { domain: [Domain::Vertex, Domain::Corner, Domain::Face, Domain::Edge][k], data: d.publish() });
				}
			}
			m.multires = Default::default();
			self.changed = false;
		}
		self.seen = keys(m);
		(m.corner_verts.clone(), m.face_offsets.clone())
	}
}

/// What a change of the topology touches.
pub struct Work<'a> {
	pub s: &'a mut Shape,
	pub t: &'a mut Topology,
	pub pos: &'a mut Pool<Vec3>,
	pub nrm: &'a mut Pool<u32>,
	pub mask: &'a mut Pool<f32>,
	pub sets: &'a mut Pool<i32>,
	/// leaves with new faces
	touched: Vec<bool>,
}
#[inline]
fn next(c: u32) -> u32 {
	if c % 3 == 2 { c - 2 } else { c + 1 }
}
#[inline]
fn prev(c: u32) -> u32 {
	if c.is_multiple_of(3) { c + 2 } else { c - 1 }
}
impl<'a> Work<'a> {
	pub fn new(s: &'a mut Shape, t: &'a mut Topology, pos: &'a mut Pool<Vec3>, nrm: &'a mut Pool<u32>, mask: &'a mut Pool<f32>, sets: &'a mut Pool<i32>) -> Self {
		let touched = vec![false; s.leaves.len()];
		Work { s, t, pos, nrm, mask, sets, touched }
	}
	/// Corners whose edge this is.
	fn corners_of(&self, e: u32) -> impl Iterator<Item = u32> + '_ {
		let [a, b] = self.t.edges[e as usize];
		let ring = |v: u32| self.s.rings.of(v).iter().copied().filter(move |c| self.t.ce[*c as usize] == e);
		ring(a).chain(ring(b))
	}
	fn len2(&self, e: u32) -> f32 {
		let [a, b] = self.t.edges[e as usize];
		self.s.pos[a as usize].distance_squared(self.s.pos[b as usize])
	}
	fn set_corner(&mut self, c: u32, v: u32) {
		self.s.cv[c as usize] = v;
		self.t.p_cv.touch(c as usize);
	}
	fn set_ce(&mut self, c: u32, e: u32) {
		self.t.ce[c as usize] = e;
		self.t.p_ce.touch(c as usize);
	}
	fn set_edge(&mut self, e: u32, v: [u32; 2]) {
		self.t.edges[e as usize] = v;
		self.t.p_edges.touch(e as usize);
	}
	fn add_edge(&mut self, v: [u32; 2], like: Option<u32>) -> u32 {
		let e = self.t.edges.len() as u32;
		self.t.edges.push(v);
		self.t.p_edges.touch(e as usize);
		for (_, d) in &mut self.t.rows[3] {
			match like {
				Some(k) => d.push(k as usize, k as usize, 0.0),
				None => d.push_default(),
			}
		}
		e
	}
	fn add_vert(&mut self, a: u32, b: u32, t: f32, leaf: u32) -> u32 {
		let s = &mut *self.s;
		let v = s.pos.len() as u32;
		let (i, j) = (a as usize, b as usize);
		let old = s.is_kept(leaf).then(|| (s.old(a).lerp(s.old(b), t), s.old_normal(a).lerp(s.old_normal(b), t)));
		s.pos.push(s.pos[i].lerp(s.pos[j], t));
		s.nrm.push(s.nrm[i].lerp(s.nrm[j], t).normalize_or(Vec3::Z));
		self.pos.touch(v as usize);
		self.nrm.touch(v as usize);
		if !s.mask.is_empty() {
			s.mask.push(s.mask[i] + (s.mask[j] - s.mask[i]) * t);
			self.mask.touch(v as usize);
		}
		if !s.auto.is_empty() {
			s.auto.push(s.auto[i] + (s.auto[j] - s.auto[i]) * t);
		}
		s.border.push(false);
		s.vleaf.push(leaf);
		s.leaves[leaf as usize].verts.push(v);
		s.rings.at.push([0, 0, 0]);
		s.grow(v as usize + 1);
		if let Some((p, n)) = old {
			s.set_old(v, p, n);
		}
		s.mark_moved(v);
		self.t.rows[0].iter_mut().for_each(|r| r.1.push(i, j, t));
		v
	}
	/// Cut an edge in two at its middle.
	fn split(&mut self, e: u32) {
		let cs: Vec<u32> = self.corners_of(e).collect();
		let Some(&first) = cs.first() else { return };
		let [a0, b0] = self.t.edges[e as usize];
		let m = self.add_vert(a0, b0, 0.5, self.s.fleaf[first as usize / 3]);
		// the half at the first vertex keeps the edge
		let e2 = self.add_edge([m, b0], Some(e));
		self.set_edge(e, [a0, m]);
		self.t.changed = true;
		for c in cs {
			let (n, p) = (next(c), prev(c));
			let (a, b, o) = (self.s.cv[c as usize], self.s.cv[n as usize], self.s.cv[p as usize]);
			let f = c / 3;
			let g = self.s.faces() as u32;
			let (near, far) = if a == a0 { (e, e2) } else { (e2, e) };
			let across = self.add_edge([m, o], None);
			let old = self.t.ce[n as usize];
			// the new face: m, b, o
			self.s.cv.extend([m, b, o]);
			self.t.ce.extend([far, old, across]);
			(0..3).for_each(|i| {
				self.t.p_cv.touch((3 * g + i) as usize);
				self.t.p_ce.touch((3 * g + i) as usize);
			});
			for (_, d) in &mut self.t.rows[1] {
				d.push(c as usize, n as usize, 0.5);
				d.push(n as usize, n as usize, 0.0);
				d.push(p as usize, p as usize, 0.0);
				d.set(n as usize, c as usize, n as usize, 0.5);
			}
			self.t.rows[2].iter_mut().for_each(|r| r.1.push(f as usize, f as usize, 0.0));
			let leaf = self.s.fleaf[f as usize];
			self.s.fleaf.push(leaf);
			self.s.leaves[leaf as usize].faces.push(g);
			self.touched[leaf as usize] = true;
			if !self.s.sets.is_empty() {
				let k = self.s.sets[f as usize];
				self.s.sets.push(k);
				self.sets.touch(g as usize);
			}
			if !self.s.hidden.is_empty() {
				let k = self.s.hidden[f as usize];
				self.s.hidden.push(k);
			}
			self.set_corner(n, m);
			self.set_ce(c, near);
			self.set_ce(n, across);
			let r = &mut self.s.rings;
			r.remove(b, n);
			r.push(m, n);
			r.push(m, 3 * g);
			r.push(b, 3 * g + 1);
			r.push(o, 3 * g + 2);
			self.s.mark_moved(o);
		}
		self.s.border[m as usize] = self.s.is_open(m);
		self.s.mark_moved(a0);
		self.s.mark_moved(b0);
	}
	/// Take out a face that no ring knows any more.
	fn drop_face(&mut self, f: u32) {
		let last = self.s.faces() as u32 - 1;
		let leaf = self.s.fleaf[f as usize];
		let l = &mut self.s.leaves[leaf as usize].faces;
		if let Some(i) = l.iter().position(|x| *x == f) {
			l.swap_remove(i);
		}
		self.touched[leaf as usize] = true;
		if f != last {
			for i in 0..3 {
				let (to, from) = (3 * f + i, 3 * last + i);
				let v = self.s.cv[from as usize];
				self.s.rings.swap(v, from, to);
				self.set_corner(to, v);
				self.set_ce(to, self.t.ce[from as usize]);
			}
			let k = self.s.fleaf[last as usize];
			if let Some(x) = self.s.leaves[k as usize].faces.iter_mut().find(|x| **x == last) {
				*x = f;
			}
		}
		let n = 3 * last as usize;
		self.s.cv.truncate(n);
		self.t.ce.truncate(n);
		for (_, d) in &mut self.t.rows[1] {
			for i in 0..3 {
				d.swap(3 * f as usize + i, n + i);
			}
			for i in (0..3).rev() {
				d.drop(n + i);
			}
		}
		self.t.rows[2].iter_mut().for_each(|r| r.1.drop(f as usize));
		self.s.fleaf.swap_remove(f as usize);
		if !self.s.sets.is_empty() {
			self.s.sets.swap_remove(f as usize);
			self.sets.touch(f.min(last.saturating_sub(1)) as usize);
		}
		if !self.s.hidden.is_empty() {
			self.s.hidden.swap_remove(f as usize);
		}
	}
	/// Take out an edge that no corner uses any more.
	fn drop_edge(&mut self, e: u32) {
		let last = self.t.edges.len() as u32 - 1;
		if e != last {
			let l: Vec<u32> = self.corners_of(last).collect();
			l.into_iter().for_each(|c| self.set_ce(c, e));
			self.set_edge(e, self.t.edges[last as usize]);
			if let Some(w) = self.t.wires.iter_mut().find(|w| **w == last) {
				*w = e;
			}
		}
		self.t.edges.pop();
		self.t.rows[3].iter_mut().for_each(|r| r.1.drop(e as usize));
	}
	/// Take out a vertex that no corner uses any more.
	fn drop_vert(&mut self, v: u32) {
		let s = &mut *self.s;
		let last = s.pos.len() as u32 - 1;
		let k = s.vleaf[v as usize];
		if k != NIL {
			let l = &mut s.leaves[k as usize].verts;
			if let Some(i) = l.iter().position(|x| *x == v) {
				l.swap_remove(i);
			}
		}
		if v != last {
			let ring: Vec<u32> = s.rings.of(last).to_vec();
			for c in ring {
				s.cv[c as usize] = v;
				self.t.p_cv.touch(c as usize);
				for e in [self.t.ce[c as usize], self.t.ce[prev(c) as usize]] {
					for x in &mut self.t.edges[e as usize] {
						if *x == last {
							*x = v;
						}
					}
					self.t.p_edges.touch(e as usize);
				}
			}
			for e in &self.t.wires {
				let mut x = self.t.edges[*e as usize];
				if x.contains(&last) {
					x.iter_mut().filter(|x| **x == last).for_each(|x| *x = v);
					self.t.edges[*e as usize] = x;
					self.t.p_edges.touch(*e as usize);
				}
			}
			let k = s.vleaf[last as usize];
			if k != NIL && let Some(x) = s.leaves[k as usize].verts.iter_mut().find(|x| **x == last) {
				*x = v;
			}
			self.pos.touch(v as usize);
			self.nrm.touch(v as usize);
			self.mask.touch(v as usize);
		}
		s.drop_vert(v as usize);
		self.t.rows[0].iter_mut().for_each(|r| r.1.drop(v as usize));
	}
	/// A vertex that gives the border its shape: a corner, or where borders meet.
	fn holds(&self, v: u32) -> bool {
		let s = &*self.s;
		if !s.border[v as usize] {
			return false;
		}
		let mut l = Vec::with_capacity(2);
		for c in s.rings.of(v) {
			for e in [self.t.ce[*c as usize], self.t.ce[prev(*c) as usize]] {
				if self.corners_of(e).count() == 1 {
					let [a, b] = self.t.edges[e as usize];
					l.push((s.pos[if a == v { b } else { a } as usize] - s.pos[v as usize]).normalize_or_zero());
				}
			}
		}
		l.len() != 2 || l[0].dot(l[1]) > -0.9
	}
	/// Draw an edge together to one point, if that does no harm.
	fn collapse(&mut self, e: u32, most: f32) -> bool {
		let [mut a, mut b] = self.t.edges[e as usize];
		let cs: Vec<u32> = self.corners_of(e).collect();
		if cs.is_empty() || cs.len() > 2 {
			return false;
		}
		// a loose edge that hangs on them keeps its place
		if self.t.wires.iter().any(|w| self.t.edges[*w as usize].iter().any(|v| *v == a || *v == b)) {
			return false;
		}
		let s = &*self.s;
		let open = cs.len() == 1;
		// two borders that only touch must not grow together
		if s.border[a as usize] && s.border[b as usize] && !open {
			return false;
		}
		let (mut ka, mut kb) = (self.holds(a), self.holds(b));
		if ka && kb {
			return false;
		}
		if s.border[b as usize] && !s.border[a as usize] || kb {
			(a, b, ka, kb) = (b, a, kb, ka);
		}
		debug_assert!(!kb);
		let (ra, rb) = (s.rings.of(a), s.rings.of(b));
		if ra.len() + rb.len() > LARGEST_RING || ra.len() + rb.len() < if open { 3 } else { 7 } {
			return false;
		}
		// common neighbours other than the tips of the two faces would fold the surface
		let mut na: Vec<u32> = Vec::with_capacity(16);
		s.around(a, |v| na.push(v));
		let mut common = 0;
		s.around(b, |v| common += na.contains(&v) as usize);
		if common != cs.len() {
			return false;
		}
		// a border keeps its place
		let t = if ka || s.border[a as usize] && !s.border[b as usize] { 0.0 } else { 0.5 };
		let to = s.pos[a as usize].lerp(s.pos[b as usize], t);
		for (v, other) in [(a, b), (b, a)] {
			for c in s.rings.of(v) {
				let (p, n) = s.beside(*c);
				if p == other || n == other {
					continue;
				}
				let (o, p, n) = (s.pos[v as usize], s.pos[p as usize], s.pos[n as usize]);
				let (x, y) = ((n - o).cross(p - o), (n - to).cross(p - to));
				if x.dot(y) <= 0.2 * x.length() * y.length() || to.distance_squared(p) > most * most || to.distance_squared(n) > most * most {
					return false;
				}
			}
		}
		self.t.changed = true;
		// ---- vertex a takes over
		if t > 0.0 {
			let (i, j) = (a as usize, b as usize);
			let old = (self.s.old(a).lerp(self.s.old(b), t), self.s.old_normal(a).lerp(self.s.old_normal(b), t));
			self.s.pos[i] = to;
			self.s.set_old(a, old.0, old.1);
			if !self.s.mask.is_empty() {
				self.s.mask[i] = self.s.mask[i].max(self.s.mask[j]);
				self.mask.touch(i);
			}
			self.t.rows[0].iter_mut().for_each(|r| r.1.set(i, i, j, t));
			self.pos.touch(i);
		}
		// corners of b that stay, and what the two faces leave behind
		let mut gone = Vec::with_capacity(2);
		let mut join: Vec<(u32, u32)> = Vec::with_capacity(2);
		let mut tips = Vec::with_capacity(2);
		for c in &cs {
			let (n, p) = (next(*c), prev(*c));
			// edges c: a-b or b-a, n: second - tip, p: tip - first
			let (x, y) = (self.t.ce[n as usize], self.t.ce[p as usize]);
			let (ea, eb) = if self.s.cv[*c as usize] == a { (y, x) } else { (x, y) };
			join.push((eb, ea));
			tips.push(self.s.cv[p as usize]);
			gone.push(c / 3);
		}
		for f in &gone {
			for i in 0..3 {
				let c = 3 * f + i;
				let v = self.s.cv[c as usize];
				self.s.rings.remove(v, c);
			}
		}
		for c in self.s.rings.of(b).to_vec() {
			for e in [self.t.ce[c as usize], self.t.ce[prev(c) as usize]] {
				let mut v = self.t.edges[e as usize];
				v.iter_mut().filter(|x| **x == b).for_each(|x| *x = a);
				self.set_edge(e, v);
			}
			self.set_corner(c, a);
			self.s.rings.push(a, c);
			self.touched[self.s.fleaf[c as usize / 3] as usize] = true;
		}
		self.s.rings.clear(b);
		for (from, to) in &join {
			// `from` has the ends of `to` now
			let l: Vec<u32> = self.corners_of(*from).collect();
			l.into_iter().for_each(|c| self.set_ce(c, *to));
		}
		// two triangles that lay on each other leave nothing on their third side
		let bare = join.iter().map(|x| x.1).filter(|e| self.corners_of(*e).next().is_none());
		let mut dead: Vec<u32> = join.iter().map(|x| x.0).chain(bare).chain([e]).collect();
		gone.sort_unstable_by(|a, b| b.cmp(a));
		gone.iter().for_each(|f| self.drop_face(*f));
		dead.sort_unstable_by(|a, b| b.cmp(a));
		dead.dedup();
		dead.iter().for_each(|e| self.drop_edge(*e));
		for v in tips.iter().chain([&a]) {
			self.s.border[*v as usize] = self.s.is_open(*v);
			self.s.mark_moved(*v);
		}
		self.drop_vert(b);
		true
	}
	/// Turn the diagonal of two triangles when that makes them more even (the angles across it add up to more than 180
	/// degrees) and the surface keeps its shape.
	fn flip(&mut self, e: u32) -> bool {
		let mut it = self.corners_of(e);
		let (Some(c), Some(d), None) = (it.next(), it.next(), it.next()) else { return false };
		drop(it);
		let s = &*self.s;
		let (n, p1, n2, p2) = (next(c), prev(c), next(d), prev(d));
		let (a, b, o, p) = (s.cv[c as usize], s.cv[n as usize], s.cv[p1 as usize], s.cv[p2 as usize]);
		if s.cv[d as usize] != b || o == p || s.sets.get(c as usize / 3) != s.sets.get(d as usize / 3) {
			return false;
		}
		let q = |v: u32| s.pos[v as usize];
		let cos = |at: u32| (q(a) - q(at)).normalize_or_zero().dot((q(b) - q(at)).normalize_or_zero());
		if cos(o).clamp(-1.0, 1.0).acos() + cos(p).clamp(-1.0, 1.0).acos() < std::f32::consts::PI * 1.02 {
			return false;
		}
		let cross = |x: u32, y: u32, z: u32| (q(y) - q(x)).cross(q(z) - q(x));
		let (f, g) = (cross(a, b, o).normalize_or_zero(), cross(b, a, p).normalize_or_zero());
		let (x, y) = (cross(a, p, o), cross(b, o, p));
		if f.dot(g) < 0.94 || x.dot(f) <= 0.9 * x.length() || y.dot(f) <= 0.9 * y.length() || x.length() <= 0.0 || y.length() <= 0.0 {
			return false;
		}
		if s.rings.of(o).len() >= LARGEST_RING || s.rings.of(p).len() >= LARGEST_RING || s.rings.of(a).len() <= 3 || s.rings.of(b).len() <= 3 {
			return false;
		}
		let mut has = false;
		s.around(o, |v| has |= v == p);
		has |= self.t.wires.iter().any(|w| self.t.edges[*w as usize] == [o, p] || self.t.edges[*w as usize] == [p, o]);
		// textures and marked edges are not cut up
		let joined = self.t.rows[1].iter().all(|r| r.1.same(c as usize, n2 as usize) && r.1.same(n as usize, d as usize)) && self.t.rows[2].iter().all(|r| r.1.same(c as usize / 3, d as usize / 3));
		if has || !joined {
			return false;
		}
		self.t.changed = true;
		let (ap, bo) = (self.t.ce[n2 as usize], self.t.ce[n as usize]);
		self.set_corner(n, p);
		self.set_corner(n2, o);
		self.set_ce(c, ap);
		self.set_ce(n, e);
		self.set_ce(d, bo);
		self.set_ce(n2, e);
		self.set_edge(e, [p, o]);
		for (_, r) in &mut self.t.rows[1] {
			r.set(n as usize, p2 as usize, p2 as usize, 0.0);
			r.set(n2 as usize, p1 as usize, p1 as usize, 0.0);
		}
		let r = &mut self.s.rings;
		r.remove(b, n);
		r.remove(a, n2);
		r.push(p, n);
		r.push(o, n2);
		for v in [a, b, o, p] {
			self.s.mark_moved(v);
		}
		for f in [c / 3, d / 3] {
			self.touched[self.s.fleaf[f as usize] as usize] = true;
		}
		true
	}

	/// Edges that come nearer than `r` to one of the places.
	fn edges_near(&self, at: &[Vec3], r: f32) -> Vec<u32> {
		let mut leaves = Vec::new();
		at.iter().for_each(|c| self.s.near(*c, r, false, &mut leaves));
		leaves.sort_unstable();
		leaves.dedup();
		let mut l: Vec<u32> = Vec::new();
		for i in leaves {
			for f in &self.s.leaves[i as usize].faces {
				let v = self.s.face(*f);
				let q = [0, 1, 2].map(|k| self.s.pos[v[k] as usize]);
				if at.iter().any(|c| closest_on_triangle(*c, q).0.distance_squared(*c) < r * r) {
					l.extend((0..3).map(|k| self.t.ce[(3 * f + k) as usize]));
				}
			}
		}
		l.sort_unstable();
		l.dedup();
		l
	}
	/// Bring the edges round some places to the length `detail`.
	pub fn refine(&mut self, at: &[Vec3], r: f32, detail: f32, how: Refine) {
		self.s.next_move();
		let (long, short) = ((detail * 1.35).powi(2), (detail * 0.6).powi(2));
		if how != Refine::Collapse {
			for _ in 0..60 {
				let mut l: Vec<(f32, u32)> = self.edges_near(at, r).into_iter().map(|e| (self.len2(e), e)).filter(|x| x.0 > long).collect();
				if l.is_empty() {
					break;
				}
				l.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
				for (_, e) in l {
					// a face that was cut on the longer side needs no second cut yet
					let longest = self.corners_of(e).all(|c| { let k = self.len2(e) * 1.0001; self.len2(self.t.ce[next(c) as usize]) <= k && self.len2(self.t.ce[prev(c) as usize]) <= k });
					if longest {
						self.split(e);
					}
				}
			}
		}
		if how != Refine::Subdivide {
			for _ in 0..4 {
				let mut l: Vec<(f32, u32)> = self.edges_near(at, r).into_iter().map(|e| (self.len2(e), e)).filter(|x| x.0 < short).collect();
				l.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
				let mut any = false;
				// edges change their numbers while others go: look again before touching one
				for (_, e) in l {
					if (e as usize) < self.t.edges.len() && self.len2(e) < short {
						any |= self.collapse(e, detail * 1.3);
					}
				}
				if !any {
					break;
				}
			}
		}
		for e in self.edges_near(at, r) {
			self.flip(e);
		}
		self.settle();
	}
	/// Leaves, normals and boxes after a change.
	fn settle(&mut self) {
		let mut which: Vec<u32> = (0..self.touched.len() as u32).filter(|i| self.touched[*i as usize]).collect();
		if which.is_empty() {
			return;
		}
		for i in which.clone() {
			if self.s.leaves[i as usize].faces.len() > 2 * LEAF {
				which.extend(cut(self.s, i));
			}
		}
		// vertices whose leaf has none of their faces any more
		for i in &which {
			let lost: Vec<u32> = self.s.leaves[*i as usize].verts.iter().copied().filter(|v| !self.s.rings.of(*v).iter().any(|c| self.s.fleaf[*c as usize / 3] == *i)).collect();
			for v in lost {
				let Some(c) = self.s.rings.of(v).first() else { continue };
				let to = self.s.fleaf[*c as usize / 3];
				// the old place is known in leaves that are kept only
				match (self.s.is_kept(*i), self.s.is_kept(to)) {
					(true, false) => self.s.keep(&[to]),
					(false, true) => self.s.set_old(v, self.s.pos[v as usize], self.s.nrm[v as usize]),
					_ => {}
				}
				let l = &mut self.s.leaves[*i as usize].verts;
				let k = l.iter().position(|x| *x == v).unwrap();
				l.swap_remove(k);
				self.s.vleaf[v as usize] = to;
				self.s.leaves[to as usize].verts.push(v);
			}
		}
		self.s.link(&which);
		let mut halo = which.clone();
		which.iter().for_each(|i| halo.extend_from_slice(&self.s.leaves[*i as usize].near));
		halo.sort_unstable();
		halo.dedup();
		for v in self.s.refresh(&halo) {
			self.nrm.touch(v as usize);
		}
		self.touched = vec![false; self.s.leaves.len()];
		self.s.rings.pack();
	}
}
/// Halve a leaf until its parts have the usual size. Returns the new ones.
fn cut(s: &mut Shape, i: u32) -> Vec<u32> {
	let mut l: Vec<(Vec3, u32)> = s.leaves[i as usize].faces.iter().map(|f| (s.center(*f), *f)).collect();
	let (lo, hi) = l.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
	let d = hi - lo;
	let k = if d.x >= d.y && d.x >= d.z { 0 } else if d.y >= d.z { 1 } else { 2 };
	let m = l.len() / 2;
	l.select_nth_unstable_by(m, |a, b| a.0[k].total_cmp(&b.0[k]));
	let new = s.leaves.len() as u32;
	let right: Vec<u32> = l[m..].iter().map(|x| x.1).collect();
	right.iter().for_each(|f| s.fleaf[*f as usize] = new);
	let old = &mut s.leaves[i as usize];
	old.faces = l[..m].iter().map(|x| x.1).collect();
	let mut leaf = Leaf { faces: right, near: old.near.clone(), ..old.clone() };
	leaf.near.push(i);
	let verts = std::mem::take(&mut old.verts);
	old.near.push(new);
	leaf.verts.clear();
	s.leaves.push(leaf);
	for v in verts {
		let to = if s.rings.of(v).iter().any(|c| s.fleaf[*c as usize / 3] == i) { i } else { new };
		s.vleaf[v as usize] = to;
		s.leaves[to as usize].verts.push(v);
	}
	for n in s.leaves[i as usize].near.clone() {
		if n != new && !s.leaves[n as usize].near.contains(&new) {
			s.leaves[n as usize].near.push(new);
		}
	}
	let b = s.bounds_of(i as usize);
	(s.leaves[i as usize].lo, s.leaves[i as usize].hi) = b;
	let b = s.bounds_of(new as usize);
	(s.leaves[new as usize].lo, s.leaves[new as usize].hi) = b;
	let mut out = vec![new];
	for k in [i, new] {
		if s.leaves[k as usize].faces.len() > 2 * LEAF {
			out.extend(cut(s, k));
		}
	}
	out
}
