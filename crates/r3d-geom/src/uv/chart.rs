//! Pieces of a mesh that are joined across edges, ready to be laid flat.
use crate::flat::find_edges;
use crate::solve::Spd;
use crate::topo::NIL;
use glam::{DVec2, DVec3, Vec2};
use r3d_core::Mesh;
use rayon::prelude::*;

/// The two corners that start each edge, or why there are not two.
pub struct Sides(pub Vec<[u32; 2]>);
impl Sides {
	/// Only faces with `on`. Edges with three or more faces count as open.
	pub fn new(m: &Mesh, on: &dyn Fn(usize) -> bool) -> Sides {
		let mut s = vec![[NIL; 2]; m.edges.len()];
		let mut many = vec![false; m.edges.len()];
		for f in 0..m.faces() {
			if !on(f) {
				continue;
			}
			for c in m.face_range(f) {
				let e = m.corner_edges[c] as usize;
				if s[e][0] == NIL {
					s[e][0] = c as u32;
				} else if s[e][1] == NIL {
					s[e][1] = c as u32;
				} else {
					many[e] = true;
				}
			}
		}
		s.iter_mut().zip(&many).filter(|x| *x.1).for_each(|(s, _)| s[1] = NIL);
		Sides(s)
	}
	/// Both corners of an edge that lies between two faces which run along it in opposite directions.
	pub fn pair(&self, m: &Mesh, e: usize) -> Option<[usize; 2]> {
		let [a, b] = self.0[e];
		(b != NIL && m.corner_verts[a as usize] != m.corner_verts[b as usize]).then_some([a as usize, b as usize])
	}
}
/// Corner after c in its face.
pub fn next(m: &Mesh, f: u32, c: usize) -> usize {
	let r = m.face_range(f as usize);
	if c + 1 == r.end { r.start } else { c + 1 }
}

fn find(r: &mut [u32], mut i: u32) -> u32 {
	while r[i as usize] != i {
		r[i as usize] = r[r[i as usize] as usize];
		i = r[i as usize];
	}
	i
}
fn unite(r: &mut [u32], a: u32, b: u32) {
	let (a, b) = (find(r, a), find(r, b));
	r[a.max(b) as usize] = a.min(b);
}

/// Faces in groups; every corner names the vertex of the flat piece it belongs to.
pub struct Split {
	/// faces of every piece
	pub faces: Vec<Vec<u32>>,
	/// piece of every face, NIL = not taken part
	pub piece: Vec<u32>,
	/// number of the vertex in its piece, for every corner
	pub local: Vec<u32>,
	/// number of vertices of every piece
	pub verts: Vec<u32>,
	/// nothing is joined to the side that starts at this corner
	pub open: Vec<bool>,
}
impl Split {
	/// `joined`: the two sides of an edge (as corners) stay together.
	pub fn new(m: &Mesh, cf: &[u32], sides: &Sides, on: &dyn Fn(usize) -> bool, joined: &dyn Fn(usize, [usize; 2]) -> bool) -> Split {
		let mut root: Vec<u32> = (0..m.corners() as u32).collect();
		let mut fr: Vec<u32> = (0..m.faces() as u32).collect();
		let mut open = vec![true; m.corners()];
		for e in 0..m.edges.len() {
			let Some([a, b]) = sides.pair(m, e) else { continue };
			if !joined(e, [a, b]) {
				continue;
			}
			(open[a], open[b]) = (false, false);
			let (fa, fb) = (cf[a], cf[b]);
			unite(&mut fr, fa, fb);
			unite(&mut root, a as u32, next(m, fb, b) as u32);
			unite(&mut root, b as u32, next(m, fa, a) as u32);
		}
		let mut piece = vec![NIL; m.faces()];
		let mut faces: Vec<Vec<u32>> = Vec::new();
		let mut verts = Vec::new();
		let mut num = vec![NIL; m.corners()];
		let mut local = vec![NIL; m.corners()];
		for f in 0..m.faces() {
			if !on(f) || m.face_range(f).len() < 3 {
				continue;
			}
			let r = find(&mut fr, f as u32) as usize;
			if piece[r] == NIL {
				piece[r] = faces.len() as u32;
				faces.push(Vec::new());
				verts.push(0);
			}
			let k = piece[r];
			piece[f] = k;
			faces[k as usize].push(f as u32);
			for c in m.face_range(f) {
				let r = find(&mut root, c as u32) as usize;
				if num[r] == NIL {
					num[r] = verts[k as usize];
					verts[k as usize] += 1;
				}
				local[c] = num[r];
			}
		}
		Split { faces, piece, local, verts, open }
	}
	/// By the coordinates: sides stay together where both corners agree.
	pub fn by_uv(m: &Mesh, cf: &[u32], sides: &Sides, on: &dyn Fn(usize) -> bool, uv: &[Vec2]) -> Split {
		Split::new(m, cf, sides, on, &|_, [a, b]| meet(m, cf, uv, a, b))
	}
	/// One corner for every vertex of a piece.
	pub fn corners(&self, m: &Mesh, k: usize) -> Vec<u32> {
		let mut l = vec![NIL; self.verts[k] as usize];
		self.faces[k].iter().for_each(|&f| m.face_range(f as usize).for_each(|c| l[self.local[c] as usize] = c as u32));
		l
	}
}
pub fn meet(m: &Mesh, cf: &[u32], uv: &[Vec2], a: usize, b: usize) -> bool {
	let same = |p: Vec2, q: Vec2| (p - q).abs().max_element() <= 1e-6 * (1.0 + p.abs().max_element());
	same(uv[a], uv[next(m, cf[b], b)]) && same(uv[b], uv[next(m, cf[a], a)])
}

/// Triangles of a piece with the shape they should have.
pub struct Chart {
	pub n: usize,
	pub tris: Vec<[u32; 3]>,
	pub p: Vec<DVec3>,
	/// the triangle laid flat: (0, 0), (x1, 0), (x2, y2)
	pub flat: Vec<[f64; 3]>,
	pub area: Vec<f64>,
	/// face every triangle belongs to
	pub face: Vec<u32>,
}
impl Chart {
	pub fn new(m: &Mesh, s: &Split, k: usize, ear: &mut r3d_core::EarClip) -> Chart {
		let n = s.verts[k] as usize;
		let mut p = vec![DVec3::ZERO; n];
		let mut tris = Vec::with_capacity(s.faces[k].len() * 2);
		let mut face = Vec::with_capacity(tris.capacity());
		for &f in &s.faces[k] {
			let r = m.face_range(f as usize);
			let q = |c: usize| m.positions[m.corner_verts[c] as usize];
			r.clone().for_each(|c| p[s.local[c] as usize] = q(c).as_dvec3());
			let at = |i: usize| s.local[r.start + i];
			match r.len() {
				3 => {
					tris.push([at(0), at(1), at(2)]);
					face.push(f);
				}
				4 => {
					// the diagonal that bends less, unless a corner points inwards
					let l = [0, 1, 2, 3].map(|i| q(r.start + i));
					let nrm = |a: usize, b: usize, c: usize| (l[b] - l[a]).cross(l[c] - l[a]);
					let (x, y) = (nrm(0, 1, 2).dot(nrm(0, 2, 3)) > 0.0, nrm(1, 2, 3).dot(nrm(1, 3, 0)) > 0.0);
					let short = l[0].distance_squared(l[2]) <= l[1].distance_squared(l[3]);
					if if x != y { x } else { short } { tris.extend([[at(0), at(1), at(2)], [at(0), at(2), at(3)]]) } else { tris.extend([[at(1), at(2), at(3)], [at(1), at(3), at(0)]]) }
					face.extend([f, f]);
				}
				_ => ear.run(r.clone().map(q), |t| {
					tris.push(t.map(|i| at(i as usize)));
					face.push(f);
				}),
			}
		}
		let mean = tris.iter().map(|t| area3(&p, t)).sum::<f64>() / tris.len().max(1) as f64;
		let tiny = (mean * 1e-6).max(1e-30);
		let flat: Vec<[f64; 3]> = tris
			.par_iter()
			.with_min_len(4096)
			.map(|t| {
				let [a, b, c] = t.map(|v| p[v as usize]);
				let (u, w) = (b - a, c - a);
				let len = u.length();
				if len < tiny.sqrt() {
					// nothing to go by: a small even triangle
					let l = tiny.sqrt().max(w.length() * 1e-3);
					return [l, l * 0.5, l * 0.866];
				}
				let x = w.dot(u) / len;
				let y = (w - u / len * x).length();
				[len, x, y.max(1e-3 * len.max(w.length()))]
			})
			.collect();
		let area = flat.iter().map(|f| f[0] * f[2] * 0.5).collect();
		Chart { n, tris, p, flat, area, face }
	}
	pub fn total(&self) -> f64 {
		self.area.iter().sum()
	}
	/// Vertices along open borders, one list per loop.
	pub fn borders(&self) -> Vec<Vec<u32>> {
		let (_, te) = self.edges();
		let mut n = vec![0u8; te.iter().flatten().max().map_or(0, |e| *e as usize + 1)];
		te.iter().flatten().for_each(|&e| n[e as usize] = n[e as usize].saturating_add(1));
		let mut to = vec![NIL; self.n];
		for (t, e) in self.tris.iter().zip(&te) {
			for i in 0..3 {
				if n[e[i] as usize] == 1 {
					to[t[i] as usize] = t[(i + 1) % 3];
				}
			}
		}
		let mut out = Vec::new();
		for s in 0..self.n {
			if to[s] == NIL {
				continue;
			}
			let mut l = Vec::new();
			let mut v = s as u32;
			while to[v as usize] != NIL {
				l.push(v);
				v = std::mem::replace(&mut to[v as usize], NIL);
			}
			out.push(l);
		}
		out
	}
	pub fn edges(&self) -> (Vec<[u32; 2]>, Vec<[u32; 3]>) {
		let off: Vec<u32> = (0..=self.tris.len() as u32).map(|i| i * 3).collect();
		let cv: Vec<u32> = self.tris.iter().flatten().copied().collect();
		let (e, ce) = find_edges(self.n, &off, &cv, &[]);
		(e, ce.as_chunks::<3>().0.to_vec())
	}
}
fn area3(p: &[DVec3], t: &[u32; 3]) -> f64 {
	let [a, b, c] = t.map(|v| p[v as usize]);
	(b - a).cross(c - a).length() * 0.5
}
pub fn area2(x: &[DVec2], t: &[u32; 3]) -> f64 {
	let [a, b, c] = t.map(|v| x[v as usize]);
	(b - a).perp_dot(c - a) * 0.5
}

/// Symmetric system with a 2 x 2 block for every vertex and every edge. Some vertices may be held.
pub struct Blocks {
	idx: Vec<u32>,
	free: usize,
	pub edges: Vec<[u32; 2]>,
	pub te: Vec<[u32; 3]>,
	spd: Spd,
}
impl Blocks {
	pub fn new(c: &Chart, held: &dyn Fn(usize) -> bool) -> Option<Blocks> {
		let (edges, te) = c.edges();
		let mut free = 0;
		let idx: Vec<u32> = (0..c.n).map(|v| if held(v) { NIL } else { free += 1; free - 1 }).collect();
		let mut at = Vec::with_capacity(free as usize * 3 + edges.len() * 4);
		for i in 0..free {
			at.extend([[2 * i, 2 * i], [2 * i + 1, 2 * i], [2 * i + 1, 2 * i + 1]]);
		}
		for e in &edges {
			let [a, b] = e.map(|v| idx[v as usize]);
			if a != NIL && b != NIL {
				at.extend([[2 * a, 2 * b], [2 * a, 2 * b + 1], [2 * a + 1, 2 * b], [2 * a + 1, 2 * b + 1]]);
			}
		}
		let spd = Spd::new(free as usize * 2, 2, &at)?;
		Some(Blocks { idx, free: free as usize, edges, te, spd })
	}
	/// `diag`: xx, xy, yy of every vertex. `off`: rows of the block from the first to the second vertex of the edge.
	/// Held vertices keep their place in `x`, the others are replaced.
	pub fn solve(&self, diag: &[[f64; 3]], off: &[[f64; 4]], rhs: &[DVec2], x: &mut [DVec2]) -> bool {
		let mut v = Vec::with_capacity(self.free * 3 + off.len() * 4);
		let mut b = vec![0.0; self.free * 2];
		for (i, &k) in self.idx.iter().enumerate() {
			if k != NIL {
				v.extend(diag[i]);
				(b[2 * k as usize], b[2 * k as usize + 1]) = (rhs[i].x, rhs[i].y);
			}
		}
		for (e, o) in self.edges.iter().zip(off) {
			let [i, j] = e.map(|v| v as usize);
			let (a, c) = (self.idx[i], self.idx[j]);
			match (a != NIL, c != NIL) {
				(true, true) => v.extend(o),
				(true, false) => {
					b[2 * a as usize] -= o[0] * x[j].x + o[1] * x[j].y;
					b[2 * a as usize + 1] -= o[2] * x[j].x + o[3] * x[j].y;
				}
				(false, true) => {
					b[2 * c as usize] -= o[0] * x[i].x + o[2] * x[i].y;
					b[2 * c as usize + 1] -= o[1] * x[i].x + o[3] * x[i].y;
				}
				_ => {}
			}
		}
		let Some(f) = self.spd.factor(&v) else { return false };
		f.solve(&mut b);
		if b.iter().any(|v| !v.is_finite()) {
			return false;
		}
		for (i, &k) in self.idx.iter().enumerate() {
			if k != NIL {
				x[i] = DVec2::new(b[2 * k as usize], b[2 * k as usize + 1]);
			}
		}
		true
	}
	/// Add a block between two vertices of triangle t: side i runs from corner i to i + 1.
	pub fn add(&self, off: &mut [[f64; 4]], t: usize, side: usize, from: u32, m: [f64; 4]) {
		let e = self.te[t][side] as usize;
		let o = &mut off[e];
		let m = if self.edges[e][0] == from { m } else { [m[0], m[2], m[1], m[3]] };
		(0..4).for_each(|i| o[i] += m[i]);
	}
}
