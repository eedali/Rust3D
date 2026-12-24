//! Sparse symmetric positive definite systems, solved directly: nested dissection (George 1973) splits the unknowns
//! into a tree, the multifrontal method (Duff & Reid 1983; Liu 1992) turns every node of the tree into one small dense
//! factorisation. Branches of the tree know nothing of each other, so they run at the same time.
//! The pattern is analysed once, values may change between solves.
use crate::topo::NIL;
use faer::dyn_stack::{MemBuffer, MemStack};
use faer::linalg::cholesky::llt::factor::{cholesky_in_place, cholesky_in_place_scratch};
use faer::linalg::matmul::triangular::{BlockStructure, matmul};
use faer::linalg::triangular_solve::solve_lower_triangular_in_place;
use faer::reborrow::{Reborrow, ReborrowMut};
use faer::{Accum, MatMut, Par};
use rayon::prelude::*;

/// Unknowns that are eliminated together.
struct Front {
	/// first of them in the order of elimination
	start: u32,
	cols: u32,
	/// later unknowns they are tied to, a range of `Spd::border`
	border: [u32; 2],
	kids: [u32; 2],
	/// entries of the matrix, a range of `Spd::list`
	entries: [u32; 2],
	/// nodes and numbers of the whole branch
	nodes: u32,
	mem: usize,
}
impl Front {
	fn wide(&self) -> usize {
		(self.border[1] - self.border[0]) as usize
	}
}
pub struct Spd {
	n: usize,
	k: usize,
	/// place of every node in the order of elimination
	place: Vec<u32>,
	/// children before parents
	fronts: Vec<Front>,
	border: Vec<u32>,
	/// row of the parent every border entry falls on
	up: Vec<u32>,
	/// entry and where it goes in its front
	list: Vec<[u32; 2]>,
}
pub struct Factor<'a> {
	s: &'a Spd,
	l: Vec<f64>,
}

struct Graph {
	ids: Vec<u32>,
	off: Vec<u32>,
	adj: Vec<u32>,
}
struct Tree {
	cols: Vec<u32>,
	kids: Vec<Tree>,
}
impl Graph {
	fn near(&self, v: u32) -> &[u32] {
		&self.adj[self.off[v as usize] as usize..self.off[v as usize + 1] as usize]
	}
	/// Vertices by distance from `from`; starts of the levels, and which of them start another component.
	fn levels(&self, from: u32) -> (Vec<u32>, Vec<u32>, Vec<u32>) {
		let n = self.ids.len();
		let mut seen = vec![false; n];
		let mut q = Vec::with_capacity(n);
		let (mut starts, mut gaps) = (vec![0], Vec::new());
		let mut next = 0;
		let mut root = from;
		loop {
			seen[root as usize] = true;
			let mut a = q.len();
			q.push(root);
			while a < q.len() {
				let b = q.len();
				for i in a..b {
					for &w in self.near(q[i]) {
						if !std::mem::replace(&mut seen[w as usize], true) {
							q.push(w);
						}
					}
				}
				starts.push(b as u32);
				a = b;
			}
			while next < n && seen[next] {
				next += 1;
			}
			if next == n {
				return (q, starts, gaps);
			}
			root = next as u32;
			gaps.push(q.len() as u32);
		}
	}
	fn part(&self, side: &[u8], s: u8, local: &[u32]) -> Graph {
		let mut g = Graph { ids: Vec::new(), off: vec![0], adj: Vec::new() };
		for v in 0..self.ids.len() {
			if side[v] == s {
				g.ids.push(self.ids[v]);
				g.adj.extend(self.near(v as u32).iter().filter(|w| side[**w as usize] == s).map(|w| local[*w as usize]));
				g.off.push(g.adj.len() as u32);
			}
		}
		g
	}
	/// Split by a small set of vertices that parts the rest in two, again and again.
	fn dissect(self, leaf: usize) -> Tree {
		let n = self.ids.len();
		if n <= leaf {
			return Tree { cols: self.ids, kids: Vec::new() };
		}
		let far = *self.levels(0).0.last().unwrap();
		let (q, starts, gaps) = self.levels(far);
		let mut side = vec![0u8; n];
		if let Some(&g) = gaps.iter().min_by_key(|g| (**g as i64 * 2 - n as i64).abs()) {
			q[g as usize..].iter().for_each(|&v| side[v as usize] = 1);
		} else {
			// few vertices, both sides large
			let cost = |l: usize| {
				let (a, b) = (starts[l] as f64, n as f64 - starts[l + 1] as f64);
				if a * b > 0.0 { (starts[l + 1] - starts[l]) as f64 / (a * b) } else { f64::INFINITY }
			};
			let l = (0..starts.len() - 1).min_by(|&a, &b| cost(a).total_cmp(&cost(b))).unwrap();
			if cost(l) == f64::INFINITY {
				return Tree { cols: self.ids, kids: Vec::new() };
			}
			q[starts[l + 1] as usize..].iter().for_each(|&v| side[v as usize] = 1);
			for &v in &q[starts[l] as usize..starts[l + 1] as usize] {
				if self.near(v).iter().any(|w| side[*w as usize] == 1) {
					side[v as usize] = 2;
				}
			}
		}
		let mut count = [0; 3];
		let local: Vec<u32> = side
			.iter()
			.map(|s| {
				let c = &mut count[*s as usize];
				*c += 1;
				*c - 1
			})
			.collect();
		let cols = (0..n).filter(|v| side[*v] == 2).map(|v| self.ids[v]).collect();
		let run = |s: u8| self.part(&side, s, &local).dissect(leaf);
		let (a, b) = if n > 2000 { rayon::join(|| run(0), || run(1)) } else { (run(0), run(1)) };
		Tree { cols, kids: vec![a, b] }
	}
}

impl Spd {
	/// Entries of one triangle of the matrix, each pair once in either order; repeated ones are added up.
	/// Unknowns come in groups of `k` that belong together, such as the coordinates of a vertex.
	pub fn new(n: usize, k: usize, at: &[[u32; 2]]) -> Option<Spd> {
		let nodes = n / k;
		let pair = |p: &[u32; 2]| [p[0] / k as u32, p[1] / k as u32];
		let mut off = vec![0u32; nodes + 1];
		at.iter().map(pair).filter(|p| p[0] != p[1]).for_each(|p| p.iter().for_each(|&v| off[v as usize + 1] += 1));
		(0..nodes).for_each(|i| off[i + 1] += off[i]);
		let mut fill = off.clone();
		let mut adj = vec![0; off[nodes] as usize];
		for [a, b] in at.iter().map(pair).filter(|p| p[0] != p[1]) {
			adj[fill[a as usize] as usize] = b;
			adj[fill[b as usize] as usize] = a;
			fill[a as usize] += 1;
			fill[b as usize] += 1;
		}
		// every neighbour once
		let mut seen = vec![NIL; nodes];
		let mut w = 0;
		for v in 0..nodes {
			let (a, b) = (off[v] as usize, fill[v] as usize);
			off[v] = w as u32;
			for i in a..b {
				let u = adj[i];
				if std::mem::replace(&mut seen[u as usize], v as u32) != v as u32 {
					adj[w] = u;
					w += 1;
				}
			}
		}
		off[nodes] = w as u32;
		adj.truncate(w);
		let g = Graph { ids: (0..nodes as u32).collect(), off: off.clone(), adj: adj.clone() };
		let tree = g.dissect(if k == 1 { 24 } else { 12 });

		let mut s = Spd { n, k, place: vec![0; nodes], fronts: Vec::new(), border: Vec::new(), up: Vec::new(), list: Vec::new() };
		let mut order = Vec::with_capacity(nodes);
		s.plant(tree, &mut order);
		order.iter().enumerate().for_each(|(i, &v)| s.place[v as usize] = i as u32);
		let mut mark = vec![NIL; nodes];
		let mut row = vec![0u32; nodes];
		let mut front_of = vec![0u32; nodes];
		for f in 0..s.fronts.len() {
			let Front { start, cols, kids, .. } = s.fronts[f];
			let (end, a) = (start + cols, s.border.len());
			for p in start..end {
				(front_of[p as usize], row[p as usize]) = (f as u32, p - start);
				let v = order[p as usize] as usize;
				for &u in &adj[off[v] as usize..off[v + 1] as usize] {
					let q = s.place[u as usize];
					if q >= end && std::mem::replace(&mut mark[q as usize], f as u32) != f as u32 {
						s.border.push(q);
					}
				}
			}
			for kid in kids.into_iter().filter(|k| *k != NIL) {
				let r = s.fronts[kid as usize].border;
				for i in r[0]..r[1] {
					let q = s.border[i as usize];
					if q >= end && std::mem::replace(&mut mark[q as usize], f as u32) != f as u32 {
						s.border.push(q);
					}
				}
			}
			s.border[a..].sort_unstable();
			s.border[a..].iter().enumerate().for_each(|(i, &q)| row[q as usize] = cols + i as u32);
			s.up.resize(s.border.len(), 0);
			for kid in kids.into_iter().filter(|k| *k != NIL) {
				let r = s.fronts[kid as usize].border;
				(r[0]..r[1]).for_each(|i| s.up[i as usize] = row[s.border[i as usize] as usize]);
			}
			let mem = (cols as usize + s.border.len() - a) * cols as usize * k * k + kids.into_iter().filter(|k| *k != NIL).map(|k| s.fronts[k as usize].mem).sum::<usize>();
			let t = &mut s.fronts[f];
			(t.border, t.mem) = ([a as u32, s.border.len() as u32], mem);
		}
		// where every entry goes
		let to: Vec<[u32; 2]> = at
			.par_iter()
			.with_min_len(4096)
			.map(|&[a, b]| {
				let [p, q] = [a, b].map(|v| (s.place[v as usize / k], v % k as u32));
				let (p, q) = (p.min(q), p.max(q));
				let f = front_of[p.0 as usize];
				let t = &s.fronts[f as usize];
				let r = if q.0 < t.start + t.cols { q.0 - t.start } else { t.cols + s.border[t.border[0] as usize..t.border[1] as usize].binary_search(&q.0).unwrap() as u32 };
				let k = k as u32;
				[f, ((p.0 - t.start) * k + p.1) * (t.cols + t.wide() as u32) * k + r * k + q.1]
			})
			.collect();
		let mut at = vec![0u32; s.fronts.len() + 1];
		to.iter().for_each(|t| at[t[0] as usize + 1] += 1);
		(0..s.fronts.len()).for_each(|f| at[f + 1] += at[f]);
		s.fronts.iter_mut().enumerate().for_each(|(f, t)| t.entries = [at[f], at[f + 1]]);
		s.list = vec![[0; 2]; to.len()];
		for (e, t) in to.iter().enumerate() {
			s.list[at[t[0] as usize] as usize] = [e as u32, t[1]];
			at[t[0] as usize] += 1;
		}
		Some(s)
	}
	fn plant(&mut self, t: Tree, order: &mut Vec<u32>) -> u32 {
		let first = order.len();
		let mut kids = [NIL; 2];
		for (i, k) in t.kids.into_iter().enumerate() {
			kids[i] = self.plant(k, order);
		}
		self.fronts.push(Front { start: order.len() as u32, cols: t.cols.len() as u32, border: [0; 2], kids, entries: [0; 2], nodes: 0, mem: 0 });
		order.extend(t.cols);
		self.fronts.last_mut().unwrap().nodes = (order.len() - first) as u32;
		self.fronts.len() as u32 - 1
	}
	/// None when the matrix is not positive definite.
	pub fn factor(&self, values: &[f64]) -> Option<Factor<'_>> {
		debug_assert_eq!(values.len(), self.list.len());
		let Some(root) = self.fronts.last() else { return Some(Factor { s: self, l: Vec::new() }) };
		let mut l = vec![0.0; root.mem];
		self.eliminate(self.fronts.len() - 1, values, &mut l, &mut MemBuffer::new(cholesky_in_place_scratch::<f64>(1024, Par::Seq, Default::default())))?;
		Some(Factor { s: self, l })
	}
	/// Factor a branch. Returns what it leaves behind for the unknowns of its border.
	fn eliminate(&self, f: usize, v: &[f64], l: &mut [f64], buf: &mut MemBuffer) -> Option<Vec<f64>> {
		let (t, k) = (&self.fronts[f], self.k);
		let (c, b) = (t.cols as usize * k, t.wide() * k);
		let m = c + b;
		let kids: Vec<usize> = t.kids.iter().filter(|k| **k != NIL).map(|k| *k as usize).collect();
		let (below, l) = l.split_at_mut(t.mem - m * c);
		let left: Vec<Vec<f64>> = match kids[..] {
			[] => Vec::new(),
			[x] => vec![self.eliminate(x, v, below, buf)?],
			[x, y, ..] => {
				let (p, q) = below.split_at_mut(self.fronts[x].mem);
				if t.nodes > 400 {
					let mut other = MemBuffer::new(cholesky_in_place_scratch::<f64>(1024, Par::Seq, Default::default()));
					let (p, q) = rayon::join(|| self.eliminate(x, v, p, buf), || self.eliminate(y, v, q, &mut other));
					vec![p?, q?]
				} else {
					vec![self.eliminate(x, v, p, buf)?, self.eliminate(y, v, q, buf)?]
				}
			}
		};
		for &[e, to] in &self.list[t.entries[0] as usize..t.entries[1] as usize] {
			l[to as usize] += v[e as usize];
		}
		let mut s = vec![0.0; b * b];
		for (&x, u) in kids.iter().zip(&left) {
			let r = self.fronts[x].border;
			let up = &self.up[r[0] as usize..r[1] as usize];
			let h = up.len() * k;
			for (j, &col) in up.iter().enumerate() {
				for d in 0..k {
					let from = &u[(j * k + d) * h..][..h];
					let to = col as usize * k + d;
					// the parts above the diagonal are never read
					let (dst, sub) = if to < c { (&mut l[to * m..][..m], 0) } else { (&mut s[(to - c) * b..][..b], c) };
					for (i, &row) in up.iter().enumerate().skip(j) {
						for e in 0..k {
							dst[row as usize * k + e - sub] += from[i * k + e];
						}
					}
				}
			}
		}
		if c == 0 {
			return Some(s);
		}
		let par = if m > 256 { Par::rayon(0) } else { Par::Seq };
		let (mut a, mut w) = MatMut::from_column_major_slice_mut(l, m, c).split_at_row_mut(c);
		if c > 1024 {
			*buf = MemBuffer::new(cholesky_in_place_scratch::<f64>(c, par, Default::default()));
		}
		cholesky_in_place(a.rb_mut(), Default::default(), par, MemStack::new(buf), Default::default()).ok()?;
		if b > 0 {
			solve_lower_triangular_in_place(a.rb(), w.rb_mut().transpose_mut(), par);
			let full = BlockStructure::Rectangular;
			matmul(MatMut::from_column_major_slice_mut(&mut s, b, b), BlockStructure::TriangularLower, Accum::Add, w.rb(), full, w.rb().transpose(), full, -1.0, par);
		}
		Some(s)
	}
}
impl Factor<'_> {
	/// Right sides one after the other; replaced by the solutions.
	pub fn solve(&self, rhs: &mut [f64]) {
		let (s, k) = (self.s, self.s.k);
		if s.n == 0 {
			return;
		}
		rhs.par_chunks_mut(s.n).for_each(|b| {
			let mut y = vec![0.0; s.n];
			s.place.iter().enumerate().for_each(|(v, &p)| y[p as usize * k..][..k].copy_from_slice(&b[v * k..][..k]));
			let f = s.fronts.len() - 1;
			self.forth(f, &self.l, &mut y);
			self.back(f, &self.l, &mut y, &[]);
			s.place.iter().enumerate().for_each(|(v, &p)| b[v * k..][..k].copy_from_slice(&y[p as usize * k..][..k]));
		});
	}
	/// Kids with their part of the numbers and of the unknowns, and what belongs to the front itself.
	fn forth(&self, f: usize, l: &[f64], y: &mut [f64]) -> Vec<f64> {
		let (t, k) = (&self.s.fronts[f], self.s.k);
		let (c, b) = (t.cols as usize * k, t.wide() * k);
		let (below, l) = l.split_at(t.mem - (c + b) * c);
		let (rest, own) = y.split_at_mut(y.len() - c);
		let mut out = vec![0.0; b];
		let mut add = |x: usize, u: Vec<f64>| {
			let r = self.s.fronts[x].border;
			for (row, u) in self.s.up[r[0] as usize..r[1] as usize].iter().zip(u.chunks_exact(k)) {
				let i = *row as usize * k;
				if i < c { own[i..i + k].iter_mut().zip(u).for_each(|(a, b)| *a -= b) } else { out[i - c..i - c + k].iter_mut().zip(u).for_each(|(a, b)| *a += b) }
			}
		};
		if let [Some(x), z] = t.kids.map(|k| (k != NIL).then_some(k as usize)) {
			let kid = &self.s.fronts[x];
			let (l1, l2) = below.split_at(kid.mem);
			let (y1, y2) = rest.split_at_mut(kid.nodes as usize * k);
			let (p, q) = if t.nodes > 4000 { rayon::join(|| self.forth(x, l1, y1), || z.map(|z| self.forth(z, l2, y2))) } else { (self.forth(x, l1, y1), z.map(|z| self.forth(z, l2, y2))) };
			add(x, p);
			z.into_iter().zip(q).for_each(|(z, q)| add(z, q));
		}
		for (j, l) in l.chunks_exact((c + b).max(1)).enumerate() {
			let v = own[j] / l[j];
			own[j] = v;
			own[j + 1..].iter_mut().zip(&l[j + 1..c]).for_each(|(o, l)| *o -= l * v);
			out.iter_mut().zip(&l[c..]).for_each(|(o, l)| *o += l * v);
		}
		out
	}
	fn back(&self, f: usize, l: &[f64], y: &mut [f64], out: &[f64]) {
		let (t, k) = (&self.s.fronts[f], self.s.k);
		let (c, b) = (t.cols as usize * k, t.wide() * k);
		let (below, l) = l.split_at(t.mem - (c + b) * c);
		let (rest, own) = y.split_at_mut(y.len() - c);
		for (j, l) in l.chunks_exact((c + b).max(1)).enumerate().rev() {
			own[j] = (own[j] - dot(&l[j + 1..c], &own[j + 1..]) - dot(&l[c..], out)) / l[j];
		}
		let give = |x: usize| -> Vec<f64> {
			let r = self.s.fronts[x].border;
			let mut o = Vec::with_capacity((r[1] - r[0]) as usize * k);
			for row in &self.s.up[r[0] as usize..r[1] as usize] {
				let i = *row as usize * k;
				o.extend_from_slice(if i < c { &own[i..i + k] } else { &out[i - c..i - c + k] });
			}
			o
		};
		if let [Some(x), z] = t.kids.map(|k| (k != NIL).then_some(k as usize)) {
			let kid = &self.s.fronts[x];
			let (l1, l2) = below.split_at(kid.mem);
			let (y1, y2) = rest.split_at_mut(kid.nodes as usize * k);
			let (p, q) = (give(x), z.map(&give));
			let one = |y1: &mut [f64]| self.back(x, l1, y1, &p);
			let two = |y2: &mut [f64]| {
				if let (Some(z), Some(q)) = (z, &q) {
					self.back(z, l2, y2, q)
				}
			};
			if t.nodes > 4000 {
				rayon::join(|| one(y1), || two(y2));
			} else {
				one(y1);
				two(y2);
			}
		}
	}
}
fn dot(a: &[f64], b: &[f64]) -> f64 {
	let ((p, x), (q, y)) = (a.as_chunks::<4>(), b.as_chunks::<4>());
	let mut s: f64 = x.iter().zip(y).map(|(a, b)| a * b).sum();
	let mut t = [0.0; 4];
	p.iter().zip(q).for_each(|(a, b)| (0..4).for_each(|i| t[i] += a[i] * b[i]));
	s += t[0] + t[1] + t[2] + t[3];
	s
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn a_chain_of_springs() {
		let n = 1000;
		let mut at = Vec::new();
		let mut v = Vec::new();
		for i in 0..n as u32 {
			at.push([i, i]);
			v.push(2.0);
			if i > 0 {
				at.push([i - 1, i]);
				v.push(-1.0);
			}
		}
		let mut r = vec![0.0; 2 * n];
		(r[n - 1], r[n]) = (1.0, 1.0);
		Spd::new(n, 1, &at).unwrap().factor(&v).unwrap().solve(&mut r);
		assert!((r[499] - 500.0 / 1001.0).abs() < 1e-9 && (r[n + 499] - 501.0 / 1001.0).abs() < 1e-9);
		v[0] = -5.0;
		assert!(Spd::new(n, 1, &at).unwrap().factor(&v).is_none());
	}
	/// Meshes, loose parts, a hub everything hangs on, everything tied to everything.
	#[test]
	fn any_pattern() {
		let grid = |w: u32, h: u32| -> Vec<[u32; 2]> { (0..w * h).flat_map(|i| [(i % w + 1 < w).then_some([i, i + 1]), (i / w + 1 < h).then_some([i, i + w]), (i % w + 1 < w && i / w + 1 < h).then_some([i, i + w + 1])]).flatten().collect() };
		let mut two = grid(17, 23);
		two.extend(grid(9, 40).iter().map(|e| e.map(|v| v + 500)));
		let cases = [(3000, grid(50, 60)), (900, two), (700, (1..700).map(|i| [0, i]).collect()), (90, (0..90).flat_map(|i| (0..i).map(move |j| [i, j])).collect()), (1, Vec::new()), (500, Vec::new())];
		for (n, edges) in cases {
			for k in [1usize, 2, 3] {
				let mut rnd = crate::testing::Rng(n as u64 + k as u64);
				let size = n * k;
				let (mut at, mut v, mut diag) = (Vec::new(), Vec::new(), vec![1.0; size]);
				for e in &edges {
					for a in 0..k as u32 {
						for b in 0..k as u32 {
							let w = rnd.f() as f64 - 0.5;
							let [i, j] = [e[0] * k as u32 + a, e[1] * k as u32 + b];
							at.push([i, j]);
							v.push(w);
							diag[i as usize] += w.abs();
							diag[j as usize] += w.abs();
						}
					}
				}
				at.extend((0..size as u32).map(|i| [i, i]));
				v.extend(&diag);
				let want: Vec<f64> = (0..size * 2).map(|_| rnd.f() as f64).collect();
				let mut b = vec![0.0; size * 2];
				for (x, b) in want.chunks(size).zip(b.chunks_mut(size)) {
					for (e, v) in at.iter().zip(&v) {
						let [i, j] = e.map(|i| i as usize);
						b[i] += v * x[j];
						if i != j {
							b[j] += v * x[i];
						}
					}
				}
				Spd::new(size, k, &at).unwrap().factor(&v).unwrap().solve(&mut b);
				let off = b.iter().zip(&want).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
				assert!(off < 1e-9, "{n} x {k}: {off}");
			}
		}
	}
}
