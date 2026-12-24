//! Changing the topology of meshes, with every attribute following: cut out, weld, extrude, subdivide, split.
use super::*;
use glam::Vec3;
use r3d_core::{Domain, Mesh, attr};
use r3d_nodes::field::{Col, gather, picked};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

pub const NONE: u32 = u32::MAX;

/// A mesh put together from parts of an old one: for every new element, the old one it takes its attributes from.
#[derive(Default)]
pub struct Cut {
	pub verts: Vec<u32>,
	pub edges: Vec<[u32; 2]>,
	pub edge_src: Vec<u32>,
	/// starts with 0
	pub offsets: Vec<u32>,
	pub face_src: Vec<u32>,
	pub corner_verts: Vec<u32>,
	pub corner_src: Vec<u32>,
	/// may stay empty: edges are then found by their ends
	pub corner_edges: Vec<u32>,
}
impl Cut {
	pub fn new() -> Cut {
		Cut { offsets: vec![0], ..Default::default() }
	}
	pub fn face(&mut self, src: u32, corners: impl IntoIterator<Item = (u32, u32)>) {
		for (v, c) in corners {
			self.corner_verts.push(v);
			self.corner_src.push(c);
		}
		self.offsets.push(self.corner_verts.len() as u32);
		self.face_src.push(src);
	}
	/// A face whose edges are known: (vertex, old corner, edge to the next corner).
	pub fn face_on(&mut self, src: u32, corners: impl IntoIterator<Item = (u32, u32, u32)>) {
		for (v, c, e) in corners {
			self.corner_verts.push(v);
			self.corner_src.push(c);
			self.corner_edges.push(e);
		}
		self.offsets.push(self.corner_verts.len() as u32);
		self.face_src.push(src);
	}
	pub fn edge(&mut self, a: u32, b: u32, src: u32) -> u32 {
		self.edges.push([a, b]);
		self.edge_src.push(src);
		self.edges.len() as u32 - 1
	}
	/// Edges by their ends. Those that are there come first, new ones follow in the order of the corners.
	fn find_edges(&mut self) {
		let (ne, nc) = (self.edges.len(), self.corner_verts.len());
		let mut ends = vec![[0u32; 2]; nc];
		for f in self.offsets.windows(2) {
			let (a, b) = (f[0] as usize, f[1] as usize);
			for c in a..b {
				ends[c] = [self.corner_verts[c], self.corner_verts[if c + 1 == b { a } else { c + 1 }]];
			}
		}
		// all sides that start at a vertex lie together, so a side only has to look at its few neighbours
		let of = |i: u32| if (i as usize) < ne { self.edges[i as usize] } else { ends[i as usize - ne] };
		let rows = Csr::new(self.verts.len(), || (0..(ne + nc) as u32).map(|i| (of(i)[0].min(of(i)[1]), i)));
		let sizes: Vec<u32> = rows.start.windows(2).map(|s| s[1] - s[0]).collect();
		let firsts: Vec<u32> = pieces(&sizes, |v, o| {
			let l = rows.row(v);
			let far = |i: u32| of(i)[0].max(of(i)[1]);
			if l.len() > 48 {
				let mut map: FxHashMap<u32, u32> = FxHashMap::default();
				l.iter().zip(o).for_each(|(i, o)| *o = *map.entry(far(*i)).or_insert(*i));
			} else {
				let mut ends = [0u32; 48];
				for (k, i) in l.iter().enumerate() {
					ends[k] = far(*i);
					o[k] = l[ends[..k].iter().position(|e| *e == ends[k]).unwrap_or(k)];
				}
			}
		});
		let mut found = vec![0u32; nc];
		for (i, f) in rows.list.iter().zip(&firsts) {
			if *i as usize >= ne {
				found[*i as usize - ne] = *f;
			}
		}
		for c in 0..nc {
			let f = found[c] as usize;
			found[c] = if f < ne {
				f as u32
			} else if f - ne == c {
				let [a, b] = ends[c];
				self.edges.push([a.min(b), a.max(b)]);
				self.edge_src.push(NONE);
				self.edges.len() as u32 - 1
			} else {
				found[f - ne]
			};
		}
		self.corner_edges = found;
	}
	pub fn finish(mut self, m: &Mesh) -> Mesh {
		if self.corner_edges.len() != self.corner_verts.len() {
			self.find_edges();
		}
		let mut o = Mesh { name: m.name.clone(), materials: m.materials.clone(), active_uv: m.active_uv.clone(), active_color: m.active_color.clone(), active_group: m.active_group.clone(), ..Default::default() };
		o.positions = gather(&m.positions, &self.verts).into();
		for (n, a) in &m.attrs {
			if n == attr::NORMAL || n.starts_with(".") {
				continue;
			}
			let map = match a.domain {
				Domain::Vertex => &self.verts,
				Domain::Edge => &self.edge_src,
				Domain::Face => &self.face_src,
				Domain::Corner => &self.corner_src,
			};
			o.set_attr(n, a.domain, gather_data(&a.data, map));
		}
		o.edges = self.edges.into();
		o.face_offsets = self.offsets.into();
		o.corner_verts = self.corner_verts.into();
		o.corner_edges = self.corner_edges.into();
		o
	}
}

/// Keep some elements. An edge needs its ends, a face its edges.
pub fn filter(m: &Shape, v: &[bool], e: &[bool], f: &[bool]) -> Mesh {
	let map = |k: &[bool]| -> (Vec<u32>, Vec<u32>) {
		let mut to = vec![NONE; k.len()];
		let mut list = Vec::new();
		for (i, x) in k.iter().enumerate() {
			if *x {
				to[i] = list.len() as u32;
				list.push(i as u32);
			}
		}
		(to, list)
	};
	let (tv, verts) = map(v);
	let (te, edge_src) = map(e);
	let face_src = map(f).1;
	let sizes: Vec<u32> = face_src.iter().map(|f| m.face_range(*f as usize).len() as u32).collect();
	let corner_src = pieces(&sizes, |i, o: &mut [u32]| {
		let s = m.face_offsets[face_src[i] as usize];
		o.iter_mut().enumerate().for_each(|(k, o)| *o = s + k as u32);
	});
	Cut {
		edges: par(edge_src.len(), |i| m.edges[edge_src[i] as usize].map(|v| tv[v as usize])),
		corner_verts: par(corner_src.len(), |i| tv[m.corner_verts[corner_src[i] as usize] as usize]),
		corner_edges: par(corner_src.len(), |i| te[m.corner_edges[corner_src[i] as usize] as usize]),
		verts,
		edge_src,
		offsets: offsets(sizes),
		face_src,
		corner_src,
	}
	.finish(m)
}
/// Keep what is selected on a domain, with everything it needs; `mode` as in Delete Geometry.
pub fn keep(m: &Shape, on: Domain, sel: &[bool], mode: &str) -> Mesh {
	let (nv, ne, nf) = (m.verts(), m.edges.len(), m.faces());
	let edge_ok = |v: &[bool]| par(ne, |i| m.edges[i].iter().all(|x| v[*x as usize]));
	let face_ok = |e: &[bool]| par(nf, |i| m.face_range(i).all(|c| e[m.corner_edges[c] as usize]));
	let (mut v, mut e, f);
	match on {
		Domain::Vertex | Domain::Corner => {
			v = sel.to_vec();
			if on == Domain::Corner {
				v = vec![false; nv];
				(0..m.corners()).filter(|c| sel[*c]).for_each(|c| v[m.corner_verts[c] as usize] = true);
			}
			e = edge_ok(&v);
			f = face_ok(&e);
		}
		Domain::Edge => {
			e = sel.to_vec();
			f = face_ok(&e);
			v = vec![true; nv];
			m.edges.iter().enumerate().filter(|x| !e[x.0]).for_each(|(_, x)| x.iter().for_each(|x| v[*x as usize] = false));
			m.edges.iter().enumerate().filter(|x| e[x.0]).for_each(|(_, x)| x.iter().for_each(|x| v[*x as usize] = true));
		}
		Domain::Face => {
			f = sel.to_vec();
			(v, e) = (vec![true; nv], vec![true; ne]);
			for want in [false, true] {
				for i in (0..nf).filter(|i| f[*i] == want) {
					for c in m.face_range(i) {
						v[m.corner_verts[c] as usize] = want;
						e[m.corner_edges[c] as usize] = want;
					}
				}
			}
			// a loose edge keeps its ends
			m.edges.iter().enumerate().filter(|x| e[x.0]).for_each(|(_, x)| x.iter().for_each(|x| v[*x as usize] = true));
		}
	}
	match mode {
		"edge_face" => v = vec![true; nv],
		"only_face" => (v, e) = (vec![true; nv], vec![true; ne]),
		_ => {}
	}
	filter(m, &v, &e, &f)
}

/// Join vertices: `root[i]` is the one that stays for i. Values are averaged, faces that fall flat are gone.
pub fn weld(m: &Shape, root: &[u32]) -> Mesh {
	let mut to = vec![NONE; m.verts()];
	let mut n = 0;
	for i in 0..m.verts() {
		if root[i] == i as u32 {
			to[i] = n;
			n += 1;
		}
	}
	let to: Vec<u32> = root.iter().map(|r| to[*r as usize]).collect();
	let group = Csr::new(n as usize, || to.iter().enumerate().map(|(i, t)| (*t, i as u32)));
	let mix = Mixer { start: group.start.clone(), from: group.list.iter().map(|i| (*i, 1.0)).collect() };
	let mut cut = Cut { verts: (0..n).map(|i| group.row(i as usize)[0]).collect(), ..Cut::new() };
	let mut seen: FxHashMap<[u32; 2], u32> = FxHashMap::default();
	for (i, e) in m.edges.iter().enumerate() {
		let [a, b] = e.map(|v| to[v as usize]);
		if a != b {
			seen.entry([a.min(b), a.max(b)]).or_insert_with(|| {
				cut.edge(a, b, i as u32);
				i as u32
			});
		}
	}
	let mut faces: rustc_hash::FxHashSet<Vec<u32>> = Default::default();
	let mut row: Vec<(u32, u32)> = Vec::new();
	for f in 0..m.faces() {
		row.clear();
		for c in m.face_range(f) {
			let v = to[m.corner_verts[c] as usize];
			if row.last().is_none_or(|x| x.0 != v) {
				row.push((v, c as u32));
			}
		}
		while row.len() > 1 && row[0].0 == row[row.len() - 1].0 {
			row.pop();
		}
		// a face that touches itself falls apart into rings
		while row.len() >= 3 {
			let twice = (0..row.len()).find_map(|i| (i + 1..row.len()).find(|j| row[*j].0 == row[i].0).map(|j| (i, j)));
			let ring: Vec<(u32, u32)> = match twice {
				Some((i, j)) => row.drain(i..j).collect(),
				None => std::mem::take(&mut row),
			};
			if ring.len() < 3 {
				continue;
			}
			let mut key: Vec<u32> = ring.iter().map(|x| x.0).collect();
			key.sort_unstable();
			if faces.insert(key) {
				cut.face(f as u32, ring);
			}
		}
	}
	let mut o = cut.finish(m);
	o.positions = mix.run(&m.positions).into();
	for (k, a) in &m.attrs {
		if a.domain == Domain::Vertex && !k.starts_with('.') {
			o.set_attr(k, Domain::Vertex, remap(&a.data, |c| mix.col(c)));
		}
	}
	o
}
/// Who joins whom when everything closer than `d` is one: the lowest number wins.
pub fn clusters(p: &r3d_core::Buf<Vec3>, bvh: &crate::bvh::Bvh, d: f32, pick: &dyn Fn(usize) -> bool) -> Vec<u32> {
	// neighbours are looked up in parallel, the decision is taken in order
	let near: Vec<Vec<u32>> = (0..p.len())
		.into_par_iter()
		.with_min_len(512)
		.map(|i| {
			let mut l = Vec::new();
			bvh.within(p[i], d, |k, _| {
				if k as usize > i {
					l.push(k);
				}
			});
			l
		})
		.collect();
	let mut root: Vec<u32> = (0..p.len() as u32).collect();
	for i in 0..p.len() {
		if root[i] == i as u32 && pick(i) {
			for k in &near[i] {
				if root[*k as usize] == *k && pick(*k as usize) {
					root[*k as usize] = i as u32;
				}
			}
		}
	}
	root
}

pub struct Extrude {
	pub mesh: Mesh,
	/// marks per vertex, edge or face of the new mesh
	pub top: Vec<bool>,
	pub side: Vec<bool>,
	/// domain of the marks
	pub on: Domain,
	/// for every vertex, the old element whose offset moves it, or NONE; several faces may share a vertex
	pub moved: Csr,
}
/// Extrude faces (together or each on its own), edges or vertices. Offsets are applied by the caller through `moved`.
pub fn extrude(m: &Shape, on: Domain, pick: &[bool], single: bool) -> Extrude {
	let nv = m.verts() as u32;
	let mut c = Cut { verts: (0..nv).collect(), ..Cut::new() };
	// new vertex, old element
	let mut moved: Vec<(u32, u32)> = Vec::new();
	let copy_faces = |c: &mut Cut, skip: &dyn Fn(usize) -> bool| {
		for f in (0..m.faces()).filter(|f| !skip(*f)) {
			c.face(f as u32, m.face_range(f).map(|k| (m.corner_verts[k], k as u32)));
		}
	};
	match on {
		Domain::Vertex | Domain::Corner => {
			for (i, e) in m.edges.iter().enumerate() {
				c.edge(e[0], e[1], i as u32);
			}
			copy_faces(&mut c, &|_| false);
			let (mut top, mut side) = (vec![false; nv as usize], vec![false; c.edges.len()]);
			for v in 0..nv {
				if pick[v as usize] {
					moved.push((c.verts.len() as u32, v));
					c.verts.push(v);
					top.push(true);
					c.edge(v, c.verts.len() as u32 - 1, NONE);
					side.push(true);
				}
			}
			let moved = Csr::new(c.verts.len(), || moved.iter().copied());
			Extrude { mesh: c.finish(m), top, side, on: Domain::Vertex, moved }
		}
		Domain::Edge => {
			for (i, e) in m.edges.iter().enumerate() {
				c.edge(e[0], e[1], i as u32);
			}
			copy_faces(&mut c, &|_| false);
			let mut side = vec![false; m.faces()];
			let mut top = vec![false; m.edges.len()];
			let mut new: FxHashMap<u32, u32> = FxHashMap::default();
			let corners = m.edge_corners();
			for (i, e) in m.edges.iter().enumerate().filter(|x| pick[x.0]) {
				let mut up = |c: &mut Cut, v: u32| {
					let at = match new.get(&v).filter(|_| !single) {
						Some(a) => *a,
						None => {
							c.verts.push(v);
							let a = c.verts.len() as u32 - 1;
							new.insert(v, a);
							c.edge(v, a, NONE);
							top.push(false);
							a
						}
					};
					moved.push((at, i as u32));
					at
				};
				// against the direction of the face that is there, so that both look the same way
				let k = corners.row(i).first().copied();
				let (a, b) = match k {
					Some(k) => (m.corner_verts[m.next(k as usize)], m.corner_verts[k as usize]),
					None => (e[0], e[1]),
				};
				let (ta, tb) = (up(&mut c, a), up(&mut c, b));
				c.edge(ta, tb, i as u32);
				top.push(true);
				let src = |v: u32| k.map_or(NONE, |k| if m.corner_verts[k as usize] == v { k } else { m.next(k as usize) as u32 });
				let f = k.map_or(NONE, |k| m.corner_face()[k as usize]);
				c.face(f, [(a, src(a)), (b, src(b)), (tb, src(b)), (ta, src(a))]);
				side.push(true);
			}
			let moved = Csr::new(c.verts.len(), || moved.iter().copied());
			Extrude { mesh: c.finish(m), top, side, on: Domain::Edge, moved }
		}
		Domain::Face if single => {
			for (i, e) in m.edges.iter().enumerate() {
				c.edge(e[0], e[1], i as u32);
			}
			for f in (0..m.faces()).filter(|f| !pick[*f]) {
				c.face_on(f as u32, m.face_range(f).map(|k| (m.corner_verts[k], k as u32, m.corner_edges[k])));
			}
			let mut top = vec![false; c.face_src.len()];
			let mut side = top.clone();
			for f in (0..m.faces()).filter(|f| pick[*f]) {
				let r = m.face_range(f);
				let base = c.verts.len() as u32;
				for k in r.clone() {
					moved.push((c.verts.len() as u32, f as u32));
					c.verts.push(m.corner_verts[k]);
				}
				let n = r.len() as u32;
				// the new ring, then the edges up to it
				let ring = c.edges.len() as u32;
				for (i, k) in r.clone().enumerate() {
					c.edge(base + i as u32, base + (i as u32 + 1) % n, m.corner_edges[k]);
				}
				for (i, k) in r.clone().enumerate() {
					c.edge(m.corner_verts[k], base + i as u32, NONE);
				}
				c.face_on(f as u32, r.clone().enumerate().map(|(i, k)| (base + i as u32, k as u32, ring + i as u32)));
				top.push(true);
				side.push(false);
				for i in 0..n {
					let j = (i + 1) % n;
					let (a, b) = (r.start as u32 + i, r.start as u32 + j);
					c.face_on(f as u32, [(m.corner_verts[a as usize], a, m.corner_edges[a as usize]), (m.corner_verts[b as usize], b, ring + n + j), (base + j, b, ring + i), (base + i, a, ring + n + i)]);
					top.push(false);
					side.push(true);
				}
			}
			// edges and vertices that only the moved faces had
			let moved = Csr::new(c.verts.len(), || moved.iter().copied());
			let (mesh, moved) = drop_loose(c.finish(m), m, pick, moved);
			Extrude { mesh, top, side, on: Domain::Face, moved }
		}
		Domain::Face => {
			let (ec, cf) = (m.edge_corners(), m.corner_face());
			let rim = |e: usize| {
				let s = ec.row(e).iter().filter(|c| pick[cf[**c as usize] as usize]).count();
				s > 0 && (s < ec.row(e).len() || s == 1)
			};
			let mut new = vec![NONE; nv as usize];
			for f in (0..m.faces()).filter(|f| pick[*f]) {
				for &v in m.face_verts(f) {
					if new[v as usize] == NONE {
						new[v as usize] = c.verts.len() as u32;
						c.verts.push(v);
					}
					moved.push((new[v as usize], f as u32));
				}
			}
			let (mut low, mut high, mut up) = (vec![NONE; m.edges.len()], vec![NONE; m.edges.len()], vec![NONE; nv as usize]);
			for (i, e) in m.edges.iter().enumerate() {
				let row = ec.row(i);
				let all = !row.is_empty() && row.iter().all(|c| pick[cf[*c as usize] as usize]);
				if !all || rim(i) {
					low[i] = c.edge(e[0], e[1], i as u32);
				}
				if row.iter().any(|c| pick[cf[*c as usize] as usize]) {
					high[i] = c.edge(new[e[0] as usize], new[e[1] as usize], i as u32);
				}
			}
			for f in (0..m.faces()).filter(|f| !pick[*f]) {
				c.face_on(f as u32, m.face_range(f).map(|k| (m.corner_verts[k], k as u32, low[m.corner_edges[k] as usize])));
			}
			let mut top = vec![false; c.face_src.len()];
			let mut side = top.clone();
			for f in (0..m.faces()).filter(|f| pick[*f]) {
				c.face_on(f as u32, m.face_range(f).map(|k| (new[m.corner_verts[k] as usize], k as u32, high[m.corner_edges[k] as usize])));
				top.push(true);
				side.push(false);
			}
			for f in (0..m.faces()).filter(|f| pick[*f]) {
				for k in m.face_range(f) {
					let e = m.corner_edges[k] as usize;
					if rim(e) {
						let j = m.next(k);
						let (a, b) = (m.corner_verts[k], m.corner_verts[j]);
						let [ua, ub] = [a, b].map(|v| {
							if up[v as usize] == NONE {
								up[v as usize] = c.edge(v, new[v as usize], NONE);
							}
							up[v as usize]
						});
						c.face_on(f as u32, [(a, k as u32, low[e]), (b, j as u32, ub), (new[b as usize], j as u32, high[e]), (new[a as usize], k as u32, ua)]);
						top.push(false);
						side.push(true);
					}
				}
			}
			let moved = Csr::new(c.verts.len(), || moved.iter().copied());
			let (mesh, moved) = drop_loose(c.finish(m), m, pick, moved);
			Extrude { mesh, top, side, on: Domain::Face, moved }
		}
	}
}
/// Vertices and edges that had faces before and have none now.
fn drop_loose(o: Mesh, old: &Shape, pick: &[bool], moved: Csr) -> (Mesh, Csr) {
	let had: Vec<bool> = {
		let mut h = vec![false; old.verts()];
		(0..old.faces()).filter(|f| pick[*f]).for_each(|f| old.face_verts(f).iter().for_each(|v| h[*v as usize] = true));
		h
	};
	let mut used = vec![false; o.verts()];
	let mut eused = vec![false; o.edges.len()];
	for c in 0..o.corners() {
		used[o.corner_verts[c] as usize] = true;
		eused[o.corner_edges[c] as usize] = true;
	}
	let loose = |v: u32| (v as usize) < old.verts() && !had[v as usize];
	for (i, e) in o.edges.iter().enumerate() {
		if !eused[i] && (loose(e[0]) || loose(e[1])) {
			// an edge that hung there on its own stays
			eused[i] = true;
			e.iter().for_each(|v| used[*v as usize] = true);
		}
	}
	for v in 0..old.verts() {
		used[v] |= !had[v];
	}
	if used.iter().all(|x| *x) && eused.iter().all(|x| *x) {
		return (o, moved);
	}
	let mut left = Csr { start: vec![0], list: Vec::with_capacity(moved.list.len()) };
	for v in (0..used.len()).filter(|v| used[*v]) {
		left.list.extend_from_slice(moved.row(v));
		left.start.push(left.list.len() as u32);
	}
	let f = vec![true; o.faces()];
	(filter(&o.into(), &used, &eused, &f), left)
}

/// Every face with n corners becomes n quads; no smoothing.
pub fn subdivide(m: &Shape) -> Mesh {
	let (nv, ne) = (m.verts() as u32, m.edges.len() as u32);
	let nf = m.faces();
	let sizes: Vec<u32> = (0..nf).map(|f| m.face_range(f).len() as u32).collect();
	// a triangle becomes four triangles, everything else quads round a new middle
	let quad = |f: usize| sizes[f] != 3;
	let mid: Vec<u32> = {
		let mut at = nv + ne;
		(0..nf)
			.map(|f| {
				if quad(f) {
					at += 1;
					at - 1
				} else {
					NONE
				}
			})
			.collect()
	};
	let mut mix = Mixer::new();
	(0..nv).for_each(|v| mix.copy(v));
	m.edges.iter().for_each(|e| mix.push(&[(e[0], 0.5), (e[1], 0.5)]));
	(0..nf).filter(|f| quad(*f)).for_each(|f| {
		let v = m.face_verts(f);
		mix.push(&v.iter().map(|v| (*v, 1.0 / v_len(m.face_verts(f)))).collect::<Vec<_>>());
	});
	let mut c = Cut { offsets: vec![0], ..Default::default() };
	for (i, e) in m.edges.iter().enumerate() {
		c.edge(e[0], nv + i as u32, i as u32);
		c.edge(nv + i as u32, e[1], i as u32);
	}
	// corners are blends too: the middle of a face takes from all its corners
	let mut cm = Mixer::new();
	for f in 0..nf {
		let r = m.face_range(f);
		let n = r.len() as u32;
		let s = r.start as u32;
		let e = |i: u32| nv + m.corner_edges[(s + i % n) as usize];
		let v = |i: u32| m.corner_verts[(s + i % n) as usize];
		let half = |cm: &mut Mixer, i: u32| cm.push(&[(s + i % n, 0.5), (s + (i + 1) % n, 0.5)]);
		if quad(f) {
			for i in 0..n {
				let p = (i + n - 1) % n;
				c.face(f as u32, [(v(i), 0), (e(i), 0), (mid[f], 0), (e(p), 0)]);
				cm.copy(s + i);
				half(&mut cm, i);
				cm.push(&r.clone().map(|k| (k as u32, 1.0 / n as f32)).collect::<Vec<_>>());
				half(&mut cm, p);
			}
		} else {
			for i in 0..3 {
				let p = (i + 2) % 3;
				c.face(f as u32, [(v(i), 0), (e(i), 0), (e(p), 0)]);
				cm.copy(s + i);
				half(&mut cm, i);
				half(&mut cm, p);
			}
			c.face(f as u32, [(e(0), 0), (e(1), 0), (e(2), 0)]);
			(0..3).for_each(|i| half(&mut cm, i));
		}
	}
	c.verts = vec![0; mix.len()];
	let mut o = c.finish(&Mesh { attrs: m.attrs.iter().filter(|a| matches!(a.1.domain, Domain::Edge | Domain::Face)).map(|(k, a)| (k.clone(), a.clone())).collect(), ..m.mesh.clone() });
	o.positions = mix.run(&m.positions).into();
	for (k, a) in m.attrs.iter().filter(|a| !a.0.starts_with('.') && *a.0 != attr::NORMAL) {
		match a.domain {
			Domain::Vertex => o.set_attr(k, Domain::Vertex, remap(&a.data, |c| mix.col(c))),
			Domain::Corner => o.set_attr(k, Domain::Corner, remap(&a.data, |c| cm.col(c))),
			_ => {}
		}
	}
	o
}
fn v_len(v: &[u32]) -> f32 {
	v.len() as f32
}

/// Cut the mesh open along edges: every fan of faces round a vertex gets a vertex of its own.
pub fn split_edges(m: &Shape, cut: &[bool]) -> Mesh {
	let n = m.corners();
	let mut root: Vec<u32> = (0..n as u32).collect();
	fn find(r: &mut [u32], mut i: u32) -> u32 {
		while r[i as usize] != i {
			r[i as usize] = r[r[i as usize] as usize];
			i = r[i as usize];
		}
		i
	}
	let ec = m.edge_corners();
	for e in (0..m.edges.len()).filter(|e| !cut[*e]) {
		for w in ec.row(e).windows(2) {
			let (a, b) = (w[0] as usize, w[1] as usize);
			let ends = |c: usize| [c, m.next(c)];
			for x in ends(a) {
				for y in ends(b) {
					if m.corner_verts[x] == m.corner_verts[y] {
						let (p, q) = (find(&mut root, x as u32), find(&mut root, y as u32));
						root[p as usize] = q;
					}
				}
			}
		}
	}
	let mut c = Cut { verts: (0..m.verts() as u32).collect(), ..Cut::new() };
	let mut taken = vec![NONE; m.verts()];
	let mut name: FxHashMap<u32, u32> = FxHashMap::default();
	for f in 0..m.faces() {
		let row: Vec<(u32, u32)> = m
			.face_range(f)
			.map(|k| {
				let v = m.corner_verts[k];
				let r = find(&mut root, k as u32);
				let new = *name.entry(r).or_insert_with(|| {
					if taken[v as usize] == NONE {
						taken[v as usize] = r;
						return v;
					}
					c.verts.push(v);
					c.verts.len() as u32 - 1
				});
				(new, k as u32)
			})
			.collect();
		c.face(f as u32, row);
	}
	// edges: one per pair of new ends
	let mut seen: FxHashMap<[u32; 2], ()> = FxHashMap::default();
	for f in 0..m.faces() {
		let (a, b) = (c.offsets[f] as usize, c.offsets[f + 1] as usize);
		for k in a..b {
			let (x, y) = (c.corner_verts[k], c.corner_verts[if k + 1 == b { a } else { k + 1 }]);
			let e = m.corner_edges[c.corner_src[k] as usize];
			if seen.insert([x.min(y), x.max(y)], ()).is_none() {
				c.edge(x, y, e);
			}
		}
	}
	for e in (0..m.edges.len()).filter(|e| ec.row(*e).is_empty()) {
		c.edge(m.edges[e][0], m.edges[e][1], e as u32);
	}
	c.finish(m)
}
/// Groups of faces joined across edges that are not cut.
pub fn face_groups(m: &Shape, cut: &dyn Fn(usize) -> bool) -> (Vec<u32>, u32) {
	let mut id = vec![NONE; m.faces()];
	let (ec, cf) = (m.edge_corners(), m.corner_face());
	let mut n = 0;
	let mut stack = Vec::new();
	for f in 0..m.faces() {
		if id[f] != NONE {
			continue;
		}
		id[f] = n;
		stack.push(f);
		while let Some(f) = stack.pop() {
			for c in m.face_range(f) {
				let e = m.corner_edges[c] as usize;
				if cut(e) {
					continue;
				}
				for k in ec.row(e) {
					let g = cf[*k as usize] as usize;
					if id[g] == NONE {
						id[g] = n;
						stack.push(g);
					}
				}
			}
		}
		n += 1;
	}
	(id, n)
}
/// Vertices that hang together, over edges for which this says yes.
pub fn islands(n: usize, edges: impl Iterator<Item = [u32; 2]>) -> (Vec<u32>, u32) {
	let mut root: Vec<u32> = (0..n as u32).collect();
	fn find(r: &mut [u32], mut i: u32) -> u32 {
		while r[i as usize] != i {
			r[i as usize] = r[r[i as usize] as usize];
			i = r[i as usize];
		}
		i
	}
	for [a, b] in edges {
		let (a, b) = (find(&mut root, a), find(&mut root, b));
		// the lower number leads, so islands are numbered by their first vertex
		root[a.max(b) as usize] = a.min(b);
	}
	let mut id = vec![NONE; n];
	let mut k = 0;
	for i in 0..n {
		let r = find(&mut root, i as u32) as usize;
		if id[r] == NONE {
			id[r] = k;
			k += 1;
		}
		id[i] = id[r];
	}
	(id, k)
}

/// One polygon round every vertex, with a corner in the middle of every face.
pub fn dual(m: &Shape, keep_rim: bool) -> Mesh {
	let (ec, vc, cf) = (m.edge_corners(), m.vert_corners(), m.corner_face());
	let nf = m.faces() as u32;
	let mut mix = Mixer::new();
	for f in 0..m.faces() {
		let v = m.face_verts(f);
		mix.push(&v.iter().map(|x| (*x, 1.0 / v.len() as f32)).collect::<Vec<_>>());
	}
	let mut edge_at: FxHashMap<u32, u32> = FxHashMap::default();
	let mut vert_at: FxHashMap<u32, u32> = FxHashMap::default();
	let mut c = Cut::new();
	for v in 0..m.verts() {
		let row = vc.row(v);
		if row.is_empty() {
			continue;
		}
		// walk from face to face: out along the edge of this corner, in through the same edge of the next face
		let step = |k: u32| -> Option<u32> {
			let e = m.corner_edges[m.prev(k as usize)] as usize;
			let r = ec.row(e);
			if r.len() != 2 {
				return None;
			}
			let o = if cf[r[0] as usize] == cf[k as usize] { r[1] } else { r[0] };
			[o, m.next(o as usize) as u32].into_iter().find(|x| m.corner_verts[*x as usize] == v as u32)
		};
		let back = |k: u32| -> Option<u32> {
			let r = ec.row(m.corner_edges[k as usize] as usize);
			if r.len() != 2 {
				return None;
			}
			let o = if cf[r[0] as usize] == cf[k as usize] { r[1] } else { r[0] };
			[o, m.next(o as usize) as u32].into_iter().find(|x| m.corner_verts[*x as usize] == v as u32)
		};
		let mut first = row[0];
		let mut open = false;
		for _ in 0..row.len() {
			match back(first) {
				Some(k) if k == row[0] => break,
				Some(k) => first = k,
				None => {
					open = true;
					break;
				}
			}
		}
		if open && !keep_rim {
			continue;
		}
		let mut ring = vec![(cf[first as usize], first)];
		let mut k = first;
		while let Some(x) = step(k).filter(|x| *x != first) {
			if ring.len() > row.len() {
				break;
			}
			ring.push((cf[x as usize], x));
			k = x;
		}
		if open {
			let mut on_edge = |mix: &mut Mixer, e: u32| {
				*edge_at.entry(e).or_insert_with(|| {
					let [a, b] = m.edges[e as usize];
					mix.push(&[(a, 0.5), (b, 0.5)]);
					mix.len() as u32 - 1
				})
			};
			let a = on_edge(&mut mix, m.corner_edges[first as usize]);
			let b = on_edge(&mut mix, m.corner_edges[m.prev(k as usize)]);
			let own = *vert_at.entry(v as u32).or_insert_with(|| {
				mix.copy(v as u32);
				mix.len() as u32 - 1
			});
			ring.insert(0, (a, first));
			ring.push((b, k));
			ring.push((own, k));
		}
		if ring.len() >= 3 {
			// the walk goes clockwise seen from outside when corners run counter-clockwise
			c.face(NONE, ring);
		}
	}
	debug_assert!(mix.len() as u32 >= nf);
	c.verts = vec![0; mix.len()];
	let bare = Mesh { attrs: Default::default(), ..m.mesh.clone() };
	let mut o = c.finish(&bare);
	o.positions = mix.run(&m.positions).into();
	for (k, a) in m.attrs.iter().filter(|a| !a.0.starts_with('.') && *a.0 != attr::NORMAL) {
		if a.domain == Domain::Vertex {
			o.set_attr(k, Domain::Vertex, remap(&a.data, |c| mix.col(c)));
		}
	}
	// faces look the way the old vertices did
	let s: Shape = o.into();
	let turned = s.faces() > 0 && {
		let f = 0;
		let p = s.face_center(f);
		m.point_bvh().nearest(p, f32::INFINITY, |_| true).is_some_and(|x| m.vertex_normals()[x.prim as usize].dot(s.face_normals()[f]) < 0.0)
	};
	let mut o = s.mesh;
	if turned {
		let n = o.faces();
		flip_range(&mut o, 0..n);
	}
	o
}

pub(super) fn init() {
	reg(
		node("extrude_mesh", "Extrude Mesh", "mesh")
			.props([PropDef::choice("mode", &["faces", "edges", "vertices"])])
			.inputs([geo_in("Mesh"), selection(), implied("Offset", K::Vector).desc("Direction; the normal when nothing is given"), S::float("Offset Scale", 1.0), S::bool("Individual", true).desc("Every face on its own")])
			.outputs([geo_in("Mesh"), S::bool("Top", false), S::bool("Side", false)]),
		|r, n| {
			let on = match r.ps(n, "mode").as_str() {
				"edges" => Domain::Edge,
				"vertices" => Domain::Vertex,
				_ => Domain::Face,
			};
			let single = r.one::<bool>(n, "Individual")? && on == Domain::Face;
			let (s, scale) = (sel(r, n)?, r.field(n, "Offset Scale", Kind::Float)?);
			let given = matches!(r.input(n, "Offset")?, Val::Field(_));
			let off = r.field_or(n, "Offset", Field::normal, Kind::Vec)?;
			let off = off.zip(&scale, |o: Vec3, s: f32| o * s);
			let (top, side) = (secret(r, n, "top"), secret(r, n, "side"));
			let (tn, sn) = (top.clone(), side.clone());
			let g = each_mesh(r, n, "Mesh", move |_, g, m| {
				let at = g.at(On::Mesh(on));
				let v = evaluate(&at, &[&s, &off]);
				let (pick, off) = (v[0].typed::<bool>().buf(m.domain_len(on)), v[1].typed::<Vec3>());
				if !pick.iter().any(|x| *x) {
					let none = |d| Col::Bool(vec![false; m.domain_len(d)].into());
					return Ok(g.store(On::Mesh(on), &top, none(on)).store(On::Mesh(on), &side, none(on)));
				}
				let mut e = extrude(m, on, &pick, single);
				// a region that moves along its normals moves evenly: corners go further
				let even = !given && on == Domain::Face && !single;
				let p = e.mesh.positions.clone();
				let q = par(p.len(), |i| {
					let l = e.moved.row(i);
					if l.is_empty() {
						return p[i];
					}
					let mean = l.iter().map(|k| off.at(*k as usize)).sum::<Vec3>() / l.len() as f32;
					if !even {
						return p[i] + mean;
					}
					let dir = mean.normalize_or_zero();
					let far = l.iter().map(|k| off.at(*k as usize)).map(|o| o.length() / (o.normalize_or_zero().dot(dir)).max(0.25)).sum::<f32>() / l.len() as f32;
					let sign = if mean == Vec3::ZERO { 0.0 } else { 1.0 };
					p[i] + dir * far * sign
				});
				e.mesh.positions = q.into();
				let side_on = match e.on {
					Domain::Vertex => Domain::Edge,
					Domain::Edge => Domain::Face,
					d => d,
				};
				let (nt, ns) = (e.mesh.domain_len(e.on), e.mesh.domain_len(side_on));
				e.top.resize(nt, false);
				e.side.resize(ns, false);
				let mut o = g.clone();
				o.mesh = Some(Arc::new(e.mesh.into()));
				Ok(o.store(On::Mesh(e.on), &top, Col::Bool(e.top.into())).store(On::Mesh(side_on), &side, Col::Bool(e.side.into())))
			})?;
			put(r, n, "Mesh", g);
			r.out(n, "Top", attribute(Kind::Bool, &tn));
			r.out(n, "Side", attribute(Kind::Bool, &sn));
			Ok(())
		},
	);
	reg(
		node("subdivide_mesh", "Subdivide Mesh", "mesh").desc("Finer faces, same shape").inputs([geo_in("Mesh"), S::int("Level", 1).range(0.0, 11.0)]).outputs([geo_in("Mesh")]),
		|r, n| {
			let level = r.one::<i32>(n, "Level")?.clamp(0, 11);
			let g = each_mesh(r, n, "Mesh", |_, g, m| {
				limit(m.corners() as f64 * 4f64.powi(level - 1), 2e8, "faces")?;
				let mut m = m.clone();
				for _ in 0..level {
					m = Arc::new(subdivide(&m).into());
				}
				Ok(Geo { mesh: Some(m), ..g.clone() })
			})?;
			put(r, n, "Mesh", g);
			Ok(())
		},
	);
	reg(
		node("triangulate", "Triangulate", "mesh")
			.props([
				PropDef::choice("quad_method", &["shortest_diagonal", "beauty", "fixed", "fixed_alternate", "longest_diagonal"]).desc("Which way faces of four corners are cut"),
				PropDef::choice("ngon_method", &["beauty", "clip"]).desc("Even triangles, or ears cut off one by one"),
			])
			.inputs([geo_in("Mesh"), selection(), S::int("Minimum Vertices", 4).range(4.0, 1e6).desc("Leave faces with fewer corners")])
			.outputs([geo_in("Mesh")]),
		|r, n| {
			let (s, min) = (sel(r, n)?, r.one::<i32>(n, "Minimum Vertices")?.max(4) as usize);
			let (quad, ngon) = (r.ps(n, "quad_method"), r.ps(n, "ngon_method"));
			let quad = quad.split('_').next().filter(|q| matches!(*q, "shortest" | "longest")).unwrap_or(&quad).to_string();
			let g = each_mesh(r, n, "Mesh", |_, g, m| {
				let s = vals::<bool>(&g.at(On::Mesh(Domain::Face)), &s);
				let l: Vec<u32> = (0..m.faces()).filter(|f| s[*f] && m.face_range(*f).len() >= min).map(|f| f as u32).collect();
				if l.is_empty() {
					return Ok(g.clone());
				}
				let mut t = r3d_geom::Topo::new(&m.mesh);
				r3d_geom::edit::clean::triangulate(&mut t, &l, &quad, &ngon);
				Ok(Geo { mesh: Some(Arc::new(t.finish().into())), ..g.clone() })
			})?;
			put(r, n, "Mesh", g);
			Ok(())
		},
	);
	reg(
		node("mesh_bevel", "Bevel Mesh", "mesh")
			.desc("Cut edges or corners off")
			.props([PropDef::choice("affect", &["edges", "vertices"])])
			.inputs([
				geo_in("Mesh"),
				selection(),
				S::float("Start Left Offset", 0.1).min(0.0).show_if("affect=edges"),
				S::float("Start Right Offset", 0.1).min(0.0).show_if("affect=edges"),
				S::float("End Left Offset", 0.1).min(0.0).show_if("affect=edges"),
				S::float("End Right Offset", 0.1).min(0.0).show_if("affect=edges"),
				S::float("Offset", 0.1).min(0.0).show_if("affect=vertices"),
				S::int("Segments", 1).range(1.0, 1000.0),
				S::factor("Shape", 0.5).desc("0.5 = round, 1 = the old corner, 0 = hollow"),
			])
			.outputs([geo_in("Mesh"), S::plain("Vertex Face", K::Bool).desc("Faces where edges met"), S::plain("Edge Face", K::Bool).desc("Faces in the place of edges"), S::plain("Outer Edge", K::Bool).desc("Edges between new and old faces")]),
		|r, n| {
			use r3d_geom::edit::bevel::{self, Affect, Bevel};
			let edges = r.ps(n, "affect") != "vertices";
			let s = sel(r, n)?;
			let names: &[&str] = if edges { &["Start Left Offset", "Start Right Offset", "End Left Offset", "End Right Offset"] } else { &["Offset"] };
			let w: Vec<Field> = names.iter().map(|s| r.field(n, s, Kind::Float)).collect::<Result<_>>()?;
			let (rows, shape) = (r.one::<i32>(n, "Segments")?.clamp(1, 1000) as u32, r.one::<f32>(n, "Shape")?);
			let marks = ["corner", "strip", "rim"].map(|s| secret(r, n, s));
			let mut uneven = false;
			let g = each_mesh(r, n, "Mesh", |_, g, m| {
				let on = if edges { Domain::Edge } else { Domain::Vertex };
				let at = g.at(On::Mesh(on));
				let v: Vec<_> = w.iter().map(|w| vals::<f32>(&at, w)).collect();
				let wide = |i: usize| v.iter().map(|v| v[i].max(0.0)).sum::<f32>() / v.len() as f32;
				let l = picked(&at, &s);
				uneven |= l.iter().any(|i| v.iter().any(|x| (x[*i as usize] - wide(*i as usize)).abs() > 1e-6));
				let most = l.iter().map(|i| wide(*i as usize)).fold(0.0, f32::max);
				if most <= 0.0 {
					return Ok(g.clone());
				}
				let l: Vec<(u32, f32)> = l.iter().map(|i| (*i, wide(*i as usize) / most)).collect();
				let mut t = r3d_geom::Topo::new(&m.mesh);
				let p = Bevel { offset: most, segments: rows, profile: shape, affect: if edges { Affect::Edges } else { Affect::Vertices }, ..Default::default() };
				let Ok(made) = (if edges { bevel::bevel_edges(&mut t, &l, &p) } else { bevel::bevel_verts(&mut t, &l, &p) }) else { return Ok(g.clone()) };
				// numbers change when the holes in the lists are closed, so the marks travel as attributes
				let strips: rustc_hash::FxHashSet<u32> = made.strips.iter().copied().collect();
				for (f, mark) in made.faces.iter().map(|f| (*f, if strips.contains(f) { 2 } else { 1 })) {
					t.set_int(&marks[0], Domain::Face, f, mark);
				}
				let o: Shape = t.finish().into();
				let kind = o.attrs.get(&marks[0]).map(|a| whole(&a.data)).unwrap_or_else(|| vec![0; o.faces()].into());
				let mut near = vec![(false, false); o.edges.len()];
				for f in 0..o.faces() {
					for e in o.face_range(f).map(|c| o.corner_edges[c] as usize) {
						if kind[f] > 0 { near[e].0 = true } else { near[e].1 = true }
					}
				}
				let mut o = Geo { mesh: Some(Arc::new(o)), ..g.clone() };
				o = o.store(On::Mesh(Domain::Face), &marks[1], Col::Bool(kind.iter().map(|k| *k == 2).collect()));
				o = o.store(On::Mesh(Domain::Edge), &marks[2], Col::Bool(near.iter().map(|e| e.0 && e.1).collect()));
				Ok(o.store(On::Mesh(Domain::Face), &marks[0], Col::Bool(kind.iter().map(|k| *k == 1).collect())))
			})?;
			if uneven {
				r.warn(n, "the four widths of an edge are taken as one, their average");
			}
			put(r, n, "Mesh", g);
			for (s, m) in [("Vertex Face", 0), ("Edge Face", 1), ("Outer Edge", 2)] {
				r.out(n, s, attribute(Kind::Bool, &marks[m]));
			}
			Ok(())
		},
	);
	reg(node("flip_faces", "Flip Faces", "mesh").inputs([geo_in("Mesh"), selection()]).outputs([geo_in("Mesh")]), |r, n| {
		let s = sel(r, n)?;
		let g = each_mesh(r, n, "Mesh", |_, g, m| {
			let s = vals::<bool>(&g.at(On::Mesh(Domain::Face)), &s);
			let mut o = m.mesh.clone();
			flip_range(&mut o, (0..m.faces()).filter(|f| s[*f]));
			Ok(Geo { mesh: Some(Arc::new(o.into())), ..g.clone() })
		})?;
		put(r, n, "Mesh", g);
		Ok(())
	});
	reg(node("split_edges", "Split Edges", "mesh").desc("Cut the mesh open along edges").inputs([geo_in("Mesh"), selection()]).outputs([geo_in("Mesh")]), |r, n| {
		let s = sel(r, n)?;
		let g = each_mesh(r, n, "Mesh", |_, g, m| {
			let s = vals::<bool>(&g.at(On::Mesh(Domain::Edge)), &s);
			Ok(Geo { mesh: Some(Arc::new(split_edges(m, &s).into())), ..g.clone() })
		})?;
		put(r, n, "Mesh", g);
		Ok(())
	});
	reg(node("dual_mesh", "Dual Mesh", "mesh").desc("Faces become vertices and vertices faces: a sphere of triangles turns into hexagons").inputs([geo_in("Mesh"), S::bool("Keep Boundaries", false)]).outputs([geo_in("Dual Mesh")]), |r, n| {
		let k = r.one::<bool>(n, "Keep Boundaries")?;
		let g = each_mesh(r, n, "Mesh", |_, g, m| Ok(Geo { mesh: Some(Arc::new(dual(m, k).into())), ..g.clone() }))?;
		put(r, n, "Dual Mesh", g);
		Ok(())
	});
	reg(
		node("scale_elements", "Scale Elements", "mesh")
			.desc("Scale groups of faces or edges that touch, each about its middle")
			.props([PropDef::choice("domain", &["face", "edge"]), PropDef::choice("scale_mode", &["uniform", "single_axis"])])
			.inputs([geo_in("Geometry"), selection(), S::float("Scale", 1.0), implied("Center", K::Vector), S::vector("Axis", [1.0, 0.0, 0.0]).show_if("scale_mode=single_axis")])
			.outputs([geo_in("Geometry")]),
		|r, n| {
			let on = if r.ps(n, "domain") == "edge" { Domain::Edge } else { Domain::Face };
			let axis_only = r.ps(n, "scale_mode") == "single_axis";
			let fields = [sel(r, n)?, r.field(n, "Scale", Kind::Float)?, r.field_or(n, "Center", Field::position, Kind::Vec)?, r.field(n, "Axis", Kind::Vec)?];
			let g = each_mesh(r, n, "Geometry", |_, g, m| {
				let nn = m.domain_len(on);
				let v = evaluate(&g.at(On::Mesh(on)), &fields.iter().collect::<Vec<_>>());
				let (s, k, c, a) = (v[0].typed::<bool>(), v[1].typed::<f32>(), v[2].typed::<Vec3>(), v[3].typed::<Vec3>());
				let of = |i: usize| -> &[u32] { if on == Domain::Edge { &m.edges[i] } else { m.face_verts(i) } };
				let links = (0..nn).filter(|i| s.at(*i)).flat_map(|i| of(i).windows(2).map(|w| [w[0], w[1]]).collect::<Vec<_>>());
				let (id, count) = islands(m.verts(), links);
				let mut acc = vec![(0.0f32, 0.0f32, Vec3::ZERO, Vec3::ZERO); count as usize];
				for i in (0..nn).filter(|i| s.at(*i)) {
					let x = &mut acc[id[of(i)[0] as usize] as usize];
					*x = (x.0 + 1.0, x.1 + k.at(i), x.2 + c.at(i), x.3 + a.at(i));
				}
				let p = par(m.verts(), |i| {
					let x = &acc[id[i] as usize];
					if x.0 == 0.0 {
						return m.positions[i];
					}
					let (k, c, a) = (x.1 / x.0, x.2 / x.0, x.3.normalize_or(Vec3::X));
					let d = m.positions[i] - c;
					if axis_only { m.positions[i] + a * d.dot(a) * (k - 1.0) } else { c + d * k }
				});
				Ok(Geo { mesh: Some(Arc::new(m.moved(p.into()))), ..g.clone() })
			})?;
			put(r, n, "Geometry", g);
			Ok(())
		},
	);
}
