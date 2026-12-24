//! Seams for pieces that cannot be laid flat as they are: closed ones and those with handles.
use super::chart::{Split, next};
use crate::topo::NIL;
use r3d_core::Mesh;
use std::cmp::Ordering;
use std::collections::BinaryHeap;

struct Way(f64, u32);
impl PartialEq for Way {
	fn eq(&self, o: &Self) -> bool {
		self.cmp(o) == Ordering::Equal
	}
}
impl Eq for Way {}
impl PartialOrd for Way {
	fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
		Some(self.cmp(o))
	}
}
impl Ord for Way {
	fn cmp(&self, o: &Self) -> Ordering {
		o.0.total_cmp(&self.0).then(self.1.cmp(&o.1))
	}
}

pub struct Shape {
	pub borders: usize,
	/// number of handles
	pub handles: i64,
	/// square of the length of the borders by the area: 12.6 for a flat disc, 6.3 for half a sphere, 0 when closed
	pub open: f64,
}
impl Shape {
	/// It cannot be laid flat without being torn or crushed.
	pub fn needs_cut(&self) -> bool {
		self.borders == 0 || self.handles > 0 || self.open < 1.5
	}
}
pub fn shape(m: &Mesh, s: &Split, k: usize) -> Shape {
	let mut to = vec![NIL; s.verts[k] as usize];
	let (mut sides, mut open) = (0i64, 0i64);
	let (mut rim, mut area) = (0.0, 0.0);
	for &f in &s.faces[k] {
		let at = |c: usize| m.positions[m.corner_verts[c] as usize];
		area += r3d_core::newell(m.face_range(f as usize).map(at)).length() as f64 * 0.5;
		for c in m.face_range(f as usize) {
			sides += 1;
			if s.open[c] {
				open += 1;
				rim += at(c).distance(at(next(m, f, c))) as f64;
				to[s.local[c] as usize] = s.local[next(m, f, c)];
			}
		}
	}
	let mut borders = 0;
	for v in 0..to.len() {
		let mut v = v;
		if to[v] != NIL {
			borders += 1;
		}
		while to[v] != NIL {
			v = std::mem::replace(&mut to[v], NIL) as usize;
		}
	}
	let euler = s.verts[k] as i64 - (sides + open) / 2 + s.faces[k].len() as i64;
	Shape { borders, handles: (2 - borders as i64 - euler) / 2, open: if open < 3 { 0.0 } else { rim * rim / area.max(1e-300) } }
}

/// Edges to cut so that piece k becomes a disc. Handles are opened along the shortest and sharpest edges (tree of the
/// faces, what is left of the edges is the cut), then the cut is led to the points of a closed shape (after Sheffer & Hart 2002).
pub fn cut(m: &Mesh, s: &Split, k: usize) -> Vec<u32> {
	let n = s.verts[k] as usize;
	let sh = shape(m, s, k);
	// edges inside the piece, with their two local vertices and faces
	let mut at = rustc_hash::FxHashMap::default();
	let mut list: Vec<(u32, [u32; 2], [u32; 2], f64)> = Vec::new();
	let mut rim = vec![false; n];
	let mut turn = vec![0.0f64; n];
	for (i, &f) in s.faces[k].iter().enumerate() {
		let r = m.face_range(f as usize);
		let v = m.face_verts(f as usize);
		for c in r.clone() {
			let d = next(m, f, c);
			let (a, b) = (s.local[c], s.local[d]);
			let j = c - r.start;
			let p = |j: usize| m.positions[v[(j + v.len()) % v.len()] as usize];
			let ang = (p(j + 1) - p(j)).angle_between(p(j + v.len() - 1) - p(j)) as f64;
			turn[a as usize] += if ang.is_finite() { ang } else { 0.0 };
			if s.open[c] {
				(rim[a as usize], rim[b as usize]) = (true, true);
				continue;
			}
			let e = m.corner_edges[c];
			match at.get(&e) {
				None => {
					at.insert(e, list.len());
					list.push((e, [a, b], [i as u32, NIL], p(j).distance(p(j + 1)) as f64));
				}
				Some(&q) => {
					let q: &mut (u32, [u32; 2], [u32; 2], f64) = &mut list[q];
					q.2[1] = i as u32;
					let bend = m.face_normal(s.faces[k][q.2[0] as usize] as usize).dot(m.face_normal(f as usize)) as f64;
					// along a crease a cut costs little
					q.3 *= (0.55 + 0.45 * bend).clamp(0.1, 1.0);
				}
			}
		}
	}
	let mut picked = vec![false; list.len()];
	if sh.handles > 0 {
		let mut order: Vec<u32> = (0..list.len() as u32).collect();
		order.sort_by(|a, b| list[*b as usize].3.total_cmp(&list[*a as usize].3));
		let mut root: Vec<u32> = (0..s.faces[k].len() as u32).collect();
		fn find(r: &mut [u32], mut i: u32) -> u32 {
			while r[i as usize] != i {
				r[i as usize] = r[r[i as usize] as usize];
				i = r[i as usize];
			}
			i
		}
		for &e in &order {
			let [a, b] = list[e as usize].2.map(|f| find(&mut root, f));
			if a != b {
				root[a as usize] = b;
			} else {
				picked[e as usize] = true;
			}
		}
		// ends that lead nowhere are dropped
		let mut deg = vec![0u32; n];
		rim.iter().enumerate().filter(|x| *x.1).for_each(|(v, _)| deg[v] = 2);
		let mut by = vec![Vec::new(); n];
		for (i, l) in list.iter().enumerate().filter(|(i, _)| picked[*i]) {
			l.1.iter().for_each(|&v| {
				deg[v as usize] += 1;
				by[v as usize].push(i);
			});
		}
		let mut todo: Vec<usize> = (0..n).filter(|&v| deg[v] == 1).collect();
		while let Some(v) = todo.pop() {
			for &e in &by[v] {
				if picked[e] && deg[v] == 1 {
					picked[e] = false;
					deg[v] = 0;
					let o = if list[e].1[0] as usize == v { list[e].1[1] } else { list[e].1[0] } as usize;
					deg[o] -= 1;
					if deg[o] == 1 {
						todo.push(o);
					}
				}
			}
		}
	}
	let mut tree: Vec<bool> = rim.clone();
	list.iter().zip(&picked).filter(|x| *x.1).for_each(|(l, _)| l.1.iter().for_each(|&v| tree[v as usize] = true));
	let links = crate::relax::Links::new(n, &list.iter().map(|l| l.1).collect::<Vec<_>>());
	let search = |from: &[u32]| -> (Vec<f64>, Vec<u32>) {
		let (mut d, mut via) = (vec![f64::MAX; n], vec![NIL; n]);
		let mut h = BinaryHeap::new();
		for &v in from {
			d[v as usize] = 0.0;
			h.push(Way(0.0, v));
		}
		while let Some(Way(x, v)) = h.pop() {
			if x > d[v as usize] {
				continue;
			}
			for q in links.at[v as usize]..links.at[v as usize + 1] {
				let (o, e) = (links.to[q as usize], links.edge[q as usize]);
				let y = x + list[e as usize].3;
				if y < d[o as usize] {
					d[o as usize] = y;
					via[o as usize] = e;
					h.push(Way(y, o));
				}
			}
		}
		(d, via)
	};
	if sh.borders == 0 || sh.open < 1.5 {
		let gap = |v: usize| std::f64::consts::TAU - turn[v];
		let mut ends: Vec<u32> = (0..n as u32).filter(|&v| !tree[v as usize] && gap(v as usize).abs() > 0.7).collect();
		ends.sort_by(|a, b| gap(*b as usize).abs().total_cmp(&gap(*a as usize).abs()));
		ends.truncate(24);
		if ends.len() < 2 {
			let top = |d: &[f64]| (0..n as u32).filter(|v| d[*v as usize] < f64::MAX).max_by(|a, b| d[*a as usize].total_cmp(&d[*b as usize])).unwrap_or(0);
			if tree.contains(&true) {
				ends.push(top(&search(&(0..n as u32).filter(|&v| tree[v as usize]).collect::<Vec<_>>()).0));
			} else {
				let a = ends.first().copied().unwrap_or_else(|| top(&search(&[0]).0));
				ends = vec![a, top(&search(&[a]).0)];
			}
		}
		if !tree.contains(&true)
			&& let Some(v) = ends.pop()
		{
			tree[v as usize] = true;
		}
		while !ends.is_empty() {
			let from: Vec<u32> = (0..n as u32).filter(|&v| tree[v as usize]).collect();
			let (d, via) = search(&from);
			// the nearest one next
			let i = (0..ends.len()).min_by(|a, b| d[ends[*a] as usize].total_cmp(&d[ends[*b] as usize])).unwrap();
			let mut v = ends.swap_remove(i);
			while via[v as usize] != NIL {
				let e = via[v as usize] as usize;
				picked[e] = true;
				tree[v as usize] = true;
				v = if list[e].1[0] == v { list[e].1[1] } else { list[e].1[0] };
			}
		}
	}
	list.iter().zip(&picked).filter(|x| *x.1).map(|(l, _)| l.0).collect()
}

/// Edges between two halves of a piece that grow from faces a and b until they meet, rather at creases than across flat parts.
pub fn halve(m: &Mesh, s: &Split, sides: &super::chart::Sides, cf: &[u32], a: u32, b: u32) -> Vec<u32> {
	let k = s.piece[a as usize];
	let mid = |f: u32| { let v = m.face_verts(f as usize); v.iter().map(|&v| m.positions[v as usize]).sum::<glam::Vec3>() / v.len() as f32 };
	let mut at: rustc_hash::FxHashMap<u32, (f64, u32)> = Default::default();
	let mut h = BinaryHeap::from([Way(0.0, a), Way(0.0, b)]);
	at.insert(a, (0.0, a));
	at.insert(b, (0.0, b));
	while let Some(Way(d, f)) = h.pop() {
		let (best, own) = at[&f];
		if d > best {
			continue;
		}
		for c in m.face_range(f as usize) {
			if s.open[c] {
				continue;
			}
			let Some([x, y]) = sides.pair(m, m.corner_edges[c] as usize) else { continue };
			let g = cf[if x == c { y } else { x }];
			if s.piece[g as usize] != k {
				continue;
			}
			let bend = 1.0 - m.face_normal(f as usize).dot(m.face_normal(g as usize)) as f64;
			let d = d + mid(f).distance(mid(g)) as f64 * (1.0 + 8.0 * bend) + 1e-12;
			if at.get(&g).is_none_or(|o| d < o.0) {
				at.insert(g, (d, own));
				h.push(Way(d, g));
			}
		}
	}
	let side = |f: u32| at.get(&f).map_or(a, |x| x.1);
	let mut out = Vec::new();
	for &f in &s.faces[k as usize] {
		for c in m.face_range(f as usize) {
			if !s.open[c]
				&& let Some([x, y]) = sides.pair(m, m.corner_edges[c] as usize)
				&& x == c && side(f) != side(cf[y])
			{
				out.push(m.corner_edges[c]);
			}
		}
	}
	out
}
