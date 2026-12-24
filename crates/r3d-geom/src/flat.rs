//! Whole-mesh operations on the packed arrays: merging vertices, taking parts out, putting meshes together.
use crate::topo::{NIL, gather};
use glam::{Mat3, Mat4, Vec3};
use r3d_core::{AttrData, Attribute, Domain, Id, Material, Mesh, attr};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

fn pair(a: u32, b: u32) -> [u32; 2] {
	if a < b { [a, b] } else { [b, a] }
}

/// Which old element every new one is.
#[derive(Default)]
pub struct Lists {
	pub verts: Vec<u32>,
	pub edges: Vec<u32>,
	pub faces: Vec<u32>,
	pub corners: Vec<u32>,
}
impl Lists {
	fn of(&self, d: Domain) -> &[u32] {
		match d {
			Domain::Vertex => &self.verts,
			Domain::Edge => &self.edges,
			Domain::Face => &self.faces,
			Domain::Corner => &self.corners,
		}
	}
	/// A mesh whose elements these are, given its connectivity.
	pub fn mesh(&self, m: &Mesh, positions: Vec<Vec3>, edges: Vec<[u32; 2]>, face_offsets: Vec<u32>, corner_verts: Vec<u32>, corner_edges: Vec<u32>) -> Mesh {
		let mut out = Mesh { positions: positions.into(), edges: edges.into(), face_offsets: face_offsets.into(), corner_verts: corner_verts.into(), corner_edges: corner_edges.into(), shape_keys: Vec::new(), ..header(m) };
		out.attrs = m.attrs.iter().map(|(n, a)| (n.clone(), Attribute { domain: a.domain, data: gather(&a.data, self.of(a.domain)) })).collect();
		out
	}
	/// Everything that is not connectivity, taken over from `m`.
	fn carry(&self, m: &Mesh, out: &mut Mesh) {
		out.positions = self.verts.par_iter().with_min_len(8192).map(|&v| m.positions[v as usize]).collect::<Vec<_>>().into();
		out.attrs = m.attrs.iter().map(|(n, a)| (n.clone(), Attribute { domain: a.domain, data: gather(&a.data, self.of(a.domain)) })).collect();
		for k in &mut out.shape_keys {
			k.positions = self.verts.iter().map(|&v| k.positions[v as usize]).collect();
		}
	}
}
fn header(m: &Mesh) -> Mesh {
	Mesh { positions: Default::default(), edges: Default::default(), face_offsets: Default::default(), corner_verts: Default::default(), corner_edges: Default::default(), attrs: Default::default(), ..m.clone() }
}

/// Merge vertices: `map[v]` is the vertex that v becomes; targets map to themselves. Faces and edges that lose their
/// shape or become equal to another one disappear.
pub fn weld(m: &Mesh, map: &[u32]) -> Mesh {
	let nv = m.verts();
	if (0..nv).all(|v| map[v] == v as u32) {
		return m.clone();
	}
	let mut touched = vec![false; nv];
	for v in 0..nv {
		if map[v] != v as u32 {
			touched[v] = true;
			touched[map[v] as usize] = true;
		}
	}
	let mut l = Lists { verts: (0..nv as u32).filter(|&v| map[v as usize] == v).collect(), ..Default::default() };
	let mut new = vec![NIL; nv];
	l.verts.iter().enumerate().for_each(|(i, &v)| new[v as usize] = i as u32);
	for v in 0..nv {
		new[v] = new[map[v] as usize];
	}
	let mut seen: FxHashMap<[u32; 2], u32> = Default::default();
	let mut emap = vec![NIL; m.edges.len()];
	let mut edges = Vec::with_capacity(m.edges.len());
	for (e, &[a, b]) in m.edges.iter().enumerate() {
		let k = [new[a as usize], new[b as usize]];
		if k[0] == k[1] {
			continue;
		}
		let i = edges.len() as u32;
		if touched[a as usize] || touched[b as usize] {
			let i = *seen.entry(pair(k[0], k[1])).or_insert(i);
			emap[e] = i;
			if i != edges.len() as u32 {
				continue;
			}
		} else {
			emap[e] = i;
		}
		edges.push(k);
		l.edges.push(e as u32);
	}
	let mut off = vec![0u32];
	let mut faces: FxHashMap<Vec<u32>, u32> = Default::default();
	let mut run: Vec<u32> = Vec::new();
	for f in 0..m.faces() {
		let r = m.face_range(f);
		if !m.corner_verts[r.clone()].iter().any(|&v| touched[v as usize]) {
			l.corners.extend(r.start as u32..r.end as u32);
			off.push(l.corners.len() as u32);
			l.faces.push(f as u32);
			continue;
		}
		run.clear();
		run.extend((r.start..r.end).filter(|&c| emap[m.corner_edges[c] as usize] != NIL).map(|c| c as u32));
		let at = |c: u32| new[m.corner_verts[c as usize] as usize];
		// a vertex met twice pinches the polygon into two
		let mut parts: Vec<Vec<u32>> = Vec::new();
		let mut i = 1;
		while i < run.len() {
			if let Some(j) = (0..i).find(|&j| at(run[j]) == at(run[i])) {
				parts.push(run.drain(j..i).collect());
				i = j;
			}
			i += 1;
		}
		parts.push(run.clone());
		for p in parts.into_iter().filter(|p| p.len() > 2) {
			let mut key: Vec<u32> = p.iter().map(|&c| at(c)).collect();
			key.sort_unstable();
			if faces.insert(key, f as u32).is_some() {
				continue;
			}
			l.corners.extend(p);
			off.push(l.corners.len() as u32);
			l.faces.push(f as u32);
		}
	}
	let mut out = header(m);
	out.corner_verts = l.corners.iter().map(|&c| new[m.corner_verts[c as usize] as usize]).collect();
	out.corner_edges = l.corners.iter().map(|&c| emap[m.corner_edges[c as usize] as usize]).collect();
	out.face_offsets = off.into();
	out.edges = edges.into();
	l.carry(m, &mut out);
	out
}

/// Vertices closer than `dist` become one: the target of every vertex. `only`: the vertices that may move or be hit.
pub fn near_map(p: &[Vec3], dist: f32, only: Option<&[bool]>) -> Vec<u32> {
	let mut map: Vec<u32> = (0..p.len() as u32).collect();
	if dist <= 0.0 {
		// equal positions only
		let mut at: FxHashMap<[u32; 3], u32> = FxHashMap::with_capacity_and_hasher(p.len(), Default::default());
		for (i, q) in p.iter().enumerate() {
			if only.is_none_or(|o| o[i]) {
				map[i] = *at.entry((*q + 0.0).to_array().map(f32::to_bits)).or_insert(i as u32);
			}
		}
		return map;
	}
	// a grid finer than the distance; each point looks into the cells it can reach
	let cell = dist as f64 * 1.001;
	let key = |q: Vec3| (q.as_dvec3() / cell).floor().as_i64vec3();
	let mut heads: FxHashMap<glam::I64Vec3, u32> = FxHashMap::with_capacity_and_hasher(p.len(), Default::default());
	let mut next = vec![NIL; p.len()];
	for i in 0..p.len() {
		if only.is_some_and(|o| !o[i]) {
			continue;
		}
		let k = key(p[i]);
		let mut hit = NIL;
		let f = p[i].as_dvec3() / cell - k.as_dvec3();
		'find: for x in if f.x < 0.5 { [0, -1, 1] } else { [0, 1, -1] } {
			for y in [0, -1, 1] {
				for z in [0, -1, 1] {
					let mut j = heads.get(&(k + glam::I64Vec3::new(x, y, z))).copied().unwrap_or(NIL);
					while j != NIL {
						if p[j as usize].distance(p[i]) <= dist {
							hit = j;
							break 'find;
						}
						j = next[j as usize];
					}
				}
			}
		}
		if hit != NIL {
			map[i] = hit;
		} else {
			let h = heads.entry(k).or_insert(NIL);
			next[i] = *h;
			*h = i as u32;
		}
	}
	map
}
pub fn weld_near(m: &Mesh, dist: f32) -> Mesh {
	weld(m, &near_map(&m.positions, dist, None))
}

/// The part of a mesh made of these faces, with their edges and vertices, plus further edges and vertices.
pub fn part(m: &Mesh, faces: &[u32], edges: &[u32], verts: &[u32]) -> Mesh {
	parts(m, vec![(faces.to_vec(), edges.to_vec(), verts.to_vec())]).pop().unwrap()
}
pub fn parts(m: &Mesh, groups: Vec<(Vec<u32>, Vec<u32>, Vec<u32>)>) -> Vec<Mesh> {
	let (mut vn, mut en) = (vec![NIL; m.verts()], vec![NIL; m.edges.len()]);
	groups
		.into_iter()
		.map(|(faces, edges, verts)| {
			let mut l = Lists { faces, ..Default::default() };
			let mut off = vec![0u32];
			for &f in &l.faces {
				let r = m.face_range(f as usize);
				l.corners.extend(r.start as u32..r.end as u32);
				off.push(l.corners.len() as u32);
			}
			l.edges = l.corners.iter().map(|&c| m.corner_edges[c as usize]).chain(edges).collect();
			l.edges.sort_unstable();
			l.edges.dedup();
			l.verts = l.edges.iter().flat_map(|&e| m.edges[e as usize]).chain(verts).collect();
			l.verts.sort_unstable();
			l.verts.dedup();
			l.verts.iter().enumerate().for_each(|(i, &v)| vn[v as usize] = i as u32);
			l.edges.iter().enumerate().for_each(|(i, &e)| en[e as usize] = i as u32);
			let mut out = header(m);
			out.face_offsets = off.into();
			out.corner_verts = l.corners.iter().map(|&c| vn[m.corner_verts[c as usize] as usize]).collect();
			out.corner_edges = l.corners.iter().map(|&c| en[m.corner_edges[c as usize] as usize]).collect();
			out.edges = l.edges.iter().map(|&e| m.edges[e as usize].map(|v| vn[v as usize])).collect();
			l.carry(m, &mut out);
			out
		})
		.collect()
}
/// Vertices with the corners that stand on them, packed.
pub struct Fans {
	pub at: Vec<u32>,
	pub to: Vec<u32>,
}
impl Fans {
	pub fn new(m: &Mesh) -> Fans {
		let (at, to) = buckets(m.verts(), m.corners(), |c| m.corner_verts[c]);
		Fans { at, to }
	}
	pub fn of(&self, v: usize) -> &[u32] {
		&self.to[self.at[v] as usize..self.at[v + 1] as usize]
	}
}
/// Fill something that has one entry per corner, face by face on all cores.
pub fn by_faces<T: Send>(m: &Mesh, all: &mut [T], fill: impl Fn(usize, &mut [T]) + Sync) {
	const MANY: usize = 4096;
	let mut parts = Vec::with_capacity(m.faces() / MANY + 1);
	let mut rest = all;
	for f in (0..m.faces()).step_by(MANY) {
		let end = (f + MANY).min(m.faces());
		let (a, b) = rest.split_at_mut((m.face_offsets[end] - m.face_offsets[f]) as usize);
		parts.push((f..end, a));
		rest = b;
	}
	parts.into_par_iter().for_each(|(faces, mut l)| {
		for f in faces {
			let (a, b) = l.split_at_mut(m.face_range(f).len());
			fill(f, a);
			l = b;
		}
	});
}
/// The face every corner belongs to.
pub fn corner_faces(m: &Mesh) -> Vec<u32> {
	let mut l = vec![0; m.corners()];
	by_faces(m, &mut l, |f, l| l.fill(f as u32));
	l
}
/// Sort 0..n into `k` buckets: start of every bucket, and the members in order.
pub fn buckets(k: usize, n: usize, key: impl Fn(usize) -> u32) -> (Vec<u32>, Vec<u32>) {
	let mut at = vec![0u32; k + 1];
	(0..n).for_each(|i| at[key(i) as usize + 1] += 1);
	(0..k).for_each(|i| at[i + 1] += at[i]);
	let mut fill = at.clone();
	let mut to = vec![0u32; n];
	for i in 0..n {
		let f = &mut fill[key(i) as usize];
		to[*f as usize] = i as u32;
		*f += 1;
	}
	(at, to)
}

/// The edges of faces (with further ones that no face has), in the order of their lower vertex, and the edge of every corner.
pub fn find_edges(verts: usize, off: &[u32], cv: &[u32], loose: &[[u32; 2]]) -> (Vec<[u32; 2]>, Vec<u32>) {
	let n = cv.len();
	let mut ends = vec![[0u32; 2]; n + loose.len()];
	for w in off.windows(2) {
		let (a, b) = (w[0] as usize, w[1] as usize);
		for c in a..b {
			ends[c] = pair(cv[c], cv[if c + 1 == b { a } else { c + 1 }]);
		}
	}
	loose.iter().enumerate().for_each(|(i, e)| ends[n + i] = pair(e[0], e[1]));
	let (at, mut to) = buckets(verts, ends.len(), |i| ends[i][0]);
	// at every vertex, corners with the same other end are neighbours after sorting
	let mut lists: Vec<&mut [u32]> = Vec::with_capacity(verts);
	let mut rest = &mut to[..];
	for v in 0..verts {
		let (a, b) = rest.split_at_mut((at[v + 1] - at[v]) as usize);
		lists.push(a);
		rest = b;
	}
	let count: Vec<u32> = lists
		.par_iter_mut()
		.with_min_len(1024)
		.map(|l| {
			l.sort_unstable_by_key(|&i| (ends[i as usize][1], i));
			(!l.is_empty()) as u32 + l.windows(2).filter(|w| ends[w[0] as usize][1] != ends[w[1] as usize][1]).count() as u32
		})
		.collect();
	let mut edges = Vec::with_capacity(count.iter().sum::<u32>() as usize);
	let mut ce = vec![0u32; n];
	for v in 0..verts {
		let l = &to[at[v] as usize..at[v + 1] as usize];
		let mut last = NIL;
		for &i in l {
			let e = ends[i as usize];
			if e[1] != last {
				last = e[1];
				edges.push(e);
			}
			if (i as usize) < n {
				ce[i as usize] = edges.len() as u32 - 1;
			}
		}
	}
	(edges, ce)
}

/// A mesh put together from elements of an old one. `NIL` stands for no origin.
#[derive(Default)]
pub struct Build {
	pub pos: Vec<Vec3>,
	/// the old vertex every new one takes its attributes from
	pub verts: Vec<u32>,
	pub off: Vec<u32>,
	pub cv: Vec<u32>,
	pub corners: Vec<u32>,
	pub faces: Vec<u32>,
	/// edges that are more than the side of a face, with the old edge they are like
	pub edges: Vec<([u32; 2], u32)>,
}
impl Build {
	pub fn vert(&mut self, p: Vec3, like: u32) -> u32 {
		self.pos.push(p);
		self.verts.push(like);
		self.pos.len() as u32 - 1
	}
	pub fn face(&mut self, v: &[u32], c: &[u32], like: u32) -> usize {
		if self.off.is_empty() {
			self.off.push(0);
		}
		self.cv.extend_from_slice(v);
		self.corners.extend_from_slice(c);
		self.off.push(self.cv.len() as u32);
		self.faces.push(like);
		self.faces.len() - 1
	}
	pub fn finish(mut self, m: &Mesh) -> Mesh {
		if self.off.is_empty() {
			self.off.push(0);
		}
		let loose: Vec<[u32; 2]> = self.edges.iter().map(|e| e.0).collect();
		let (edges, ce) = find_edges(self.pos.len(), &self.off, &self.cv, &loose);
		let mut like: FxHashMap<[u32; 2], u32> = Default::default();
		if m.attrs.values().any(|a| a.domain == Domain::Edge) {
			like.reserve(self.edges.len());
			self.edges.iter().for_each(|&(e, o)| {
				like.insert(pair(e[0], e[1]), o);
			});
		}
		let src: Vec<u32> = if like.is_empty() { vec![NIL; edges.len()] } else { edges.par_iter().map(|e| like.get(e).copied().unwrap_or(NIL)).collect() };
		let mut out = Mesh { positions: self.pos.into(), edges: edges.into(), face_offsets: self.off.into(), corner_verts: self.cv.into(), corner_edges: ce.into(), shape_keys: Vec::new(), ..header(m) };
		let l = Lists { verts: self.verts, edges: src, faces: self.faces, corners: self.corners };
		out.attrs = m.attrs.iter().map(|(n, a)| (n.clone(), Attribute { domain: a.domain, data: gather(&a.data, l.of(a.domain)) })).collect();
		out
	}
}

/// Number of the connected piece every vertex belongs to, and how many there are.
pub fn islands(m: &Mesh) -> (Vec<u32>, usize) {
	let mut root: Vec<u32> = (0..m.verts() as u32).collect();
	fn find(r: &mut [u32], mut i: u32) -> u32 {
		while r[i as usize] != i {
			r[i as usize] = r[r[i as usize] as usize];
			i = r[i as usize];
		}
		i
	}
	for &[a, b] in m.edges.iter() {
		let (a, b) = (find(&mut root, a), find(&mut root, b));
		// the smaller number wins, so pieces come in the order of their first vertex
		root[a.max(b) as usize] = a.min(b);
	}
	let mut n = 0;
	let mut id = vec![NIL; m.verts()];
	for v in 0..m.verts() {
		let r = find(&mut root, v as u32) as usize;
		if id[r] == NIL {
			id[r] = n;
			n += 1;
		}
		id[v] = id[r];
	}
	(id, n as usize)
}
/// One mesh per connected piece.
pub fn loose_parts(m: &Mesh) -> Vec<Mesh> {
	let (id, n) = islands(m);
	let mut g = vec![(Vec::new(), Vec::new(), Vec::new()); n];
	(0..m.faces()).for_each(|f| g[id[m.face_verts(f)[0] as usize] as usize].0.push(f as u32));
	m.edges.iter().enumerate().for_each(|(i, e)| g[id[e[0] as usize] as usize].1.push(i as u32));
	(0..m.verts()).for_each(|v| g[id[v] as usize].2.push(v as u32));
	parts(m, g)
}

/// The mesh in pieces that have no edge in common, for work on all cores: small islands are taken together. Only itself
/// when that would be of no use.
pub fn batches(m: &Mesh) -> Vec<Mesh> {
	const MANY: usize = 1 << 14;
	if m.corners() < 2 * MANY {
		return vec![m.clone()];
	}
	let (id, n) = islands(m);
	let mut size = vec![0usize; n];
	(0..m.faces()).for_each(|f| size[id[m.face_verts(f)[0] as usize] as usize] += m.face_range(f).len());
	let (mut group, mut k, mut full) = (Vec::with_capacity(n), 0, 0);
	for s in &size {
		if full > 0 && full + s > MANY {
			(k, full) = (k + 1, 0);
		}
		full += s;
		group.push(k);
	}
	if k == 0 || size.iter().max().is_some_and(|s| 2 * s > m.corners()) {
		return vec![m.clone()];
	}
	let mut g = vec![(Vec::new(), Vec::new(), Vec::new()); k + 1];
	let of = |v: u32| group[id[v as usize] as usize];
	(0..m.faces()).for_each(|f| g[of(m.face_verts(f)[0])].0.push(f as u32));
	m.edges.iter().enumerate().for_each(|(i, e)| g[of(e[0])].1.push(i as u32));
	(0..m.verts()).for_each(|v| g[of(v as u32)].2.push(v as u32));
	parts(m, g)
}

/// Put meshes together, each moved by its matrix. Materials are matched, attributes are united by name.
pub fn join(list: &[(&Mesh, Mat4)]) -> Mesh {
	let Some((first, _)) = list.first() else { return Mesh::default() };
	let mut out = header(first);
	let mut mats: Vec<Id<Material>> = Vec::new();
	let (mut pos, mut edges, mut off, mut cv, mut ce) = (Vec::new(), Vec::new(), vec![0u32], Vec::new(), Vec::new());
	let mut names: Vec<(String, Domain, AttrData)> = Vec::new();
	for (m, _) in list {
		for (n, a) in &m.attrs {
			if !names.iter().any(|x| x.0 == *n) {
				names.push((n.clone(), a.domain, a.data.zeros_like(0)));
			}
		}
	}
	let slots = list.iter().any(|(m, _)| m.materials != first.materials);
	if slots && !names.iter().any(|n| n.0 == attr::MATERIAL) {
		names.push((attr::MATERIAL.into(), Domain::Face, AttrData::I32(Default::default())));
	}
	let mut keys: Vec<Vec<Vec3>> = vec![Vec::new(); first.shape_keys.len()];
	for (m, w) in list {
		let (v0, e0) = (pos.len() as u32, edges.len() as u32);
		let (c0, plain) = (cv.len() as u32, *w == Mat4::IDENTITY);
		let flip = w.determinant() < 0.0;
		let turned;
		let m: &Mesh = if flip {
			let mut x = (*m).clone();
			r3d_core::commands::flip_faces(&mut x);
			turned = x;
			&turned
		} else {
			m
		};
		if plain { pos.extend_from_slice(&m.positions) } else { pos.extend(m.positions.iter().map(|p| w.transform_point3(*p))) }
		for (k, key) in keys.iter_mut().enumerate() {
			let src = m.shape_keys.iter().find(|x| x.name == first.shape_keys[k].name).map_or(&m.positions, |x| &x.positions);
			key.extend(src.iter().map(|p| w.transform_point3(*p)));
		}
		edges.extend(m.edges.iter().map(|e| e.map(|v| v + v0)));
		cv.extend(m.corner_verts.iter().map(|v| v + v0));
		ce.extend(m.corner_edges.iter().map(|e| e + e0));
		off.extend(m.face_offsets[1..].iter().map(|o| o + c0));
		let slot: Vec<i32> = m
			.materials
			.iter()
			.map(|x| {
				mats.iter().position(|y| y == x).unwrap_or_else(|| {
					mats.push(*x);
					mats.len() - 1
				}) as i32
			})
			.collect();
		let nm = Mat3::from_mat4(*w).inverse().transpose();
		for (n, d, data) in &mut names {
			let len = m.domain_len(*d);
			let own = m.attrs.get(n).filter(|a| a.domain == *d).map(|a| &a.data);
			let own = match (n.as_str(), own) {
				(attr::MATERIAL, x) if slots => {
					let old = match x {
						Some(AttrData::I32(b)) => b.to_vec(),
						_ => vec![0; len],
					};
					Some(AttrData::I32(old.iter().map(|&i| slot.get(i.max(0) as usize).copied().unwrap_or(0)).collect()))
				}
				(attr::NORMAL, Some(AttrData::Vec3(b))) if !plain => Some(AttrData::Vec3(b.iter().map(|x| (nm * *x).normalize_or_zero()).collect())),
				(_, x) => x.cloned(),
			};
			match own {
				Some(x) if data.append(&x) => {}
				_ => {
					let z = data.zeros_like(len);
					data.append(&z);
				}
			}
		}
	}
	out.positions = pos.into();
	out.edges = edges.into();
	out.face_offsets = off.into();
	out.corner_verts = cv.into();
	out.corner_edges = ce.into();
	if slots {
		out.materials = mats;
	}
	out.attrs = names.into_iter().map(|(n, d, a)| (n, Attribute { domain: d, data: a })).collect();
	for (k, p) in out.shape_keys.iter_mut().zip(keys) {
		k.positions = p.into();
	}
	crate::normals::complete(&mut out);
	out
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{prim, testing::*};
	#[test]
	fn pieces_come_apart_and_together_again() {
		for m in zoo() {
			let two = join(&[(&m, Mat4::IDENTITY), (&m, Mat4::from_translation(Vec3::X * 20.0))]);
			two.check().unwrap();
			assert_eq!(two.verts(), 2 * m.verts());
			let l = loose_parts(&two);
			assert_eq!(l.len(), 2 * loose_parts(&m).len(), "{}", m.name);
			l.iter().for_each(|p| p.check().unwrap());
			let back = join(&l.iter().map(|p| (p, Mat4::IDENTITY)).collect::<Vec<_>>());
			back.check().unwrap();
			assert_eq!((back.verts(), back.edges.len(), back.faces()), (two.verts(), two.edges.len(), two.faces()));
			assert!((area(&back) - area(&two)).abs() < 1e-3);
			let same = weld_near(&join(&[(&m, Mat4::IDENTITY), (&m, Mat4::IDENTITY)]), 0.0);
			same.check().unwrap();
			assert_eq!((same.verts(), same.edges.len(), same.faces()), (m.verts(), m.edges.len(), m.faces()));
		}
	}
	#[test]
	fn edges_are_found_like_the_slow_way() {
		for m in zoo() {
			let (e, ce) = find_edges(m.verts(), &m.face_offsets, &m.corner_verts, &m.edges);
			assert_eq!(e.len(), m.edges.len());
			assert!((0..m.corners()).all(|c| { let [a, b] = m.edges[m.corner_edges[c] as usize]; e[ce[c] as usize] == pair(a, b) }));
			let f = Fans::new(&m);
			assert!((0..m.verts()).all(|v| f.of(v).iter().all(|&c| m.corner_verts[c as usize] == v as u32)));
		}
	}
	#[test]
	fn mirrored_joins_look_outwards() {
		let c = prim::cube(2.0);
		let two = join(&[(&c, Mat4::IDENTITY), (&c, Mat4::from_translation(Vec3::X * 3.0) * Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0)))]);
		assert!((volume(&two) - 16.0).abs() < 1e-5);
	}
	#[test]
	fn welding_everything_leaves_little() {
		let mut r = Rng(9);
		for m in zoo() {
			for d in [0.05, 0.3, 1.0] {
				let w = weld_near(&m, d);
				w.check().unwrap_or_else(|e| panic!("{} {d}: {e}", m.name));
				assert!(w.verts() <= m.verts());
			}
			// random targets
			let map: Vec<u32> = (0..m.verts()).map(|v| if v > 3 && r.f() < 0.5 { r.below(3) as u32 } else { v as u32 }).collect();
			weld(&m, &map).check().unwrap();
		}
	}
}
