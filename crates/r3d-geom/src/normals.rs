//! Corner normals: smooth inside a smooth area, split at sharp edges and flat faces.
use glam::Vec3;
use r3d_core::{AttrData, Domain, Mesh, attr, newell};
use rayon::prelude::*;

/// Unit normal of every face.
pub fn face_normals(m: &Mesh) -> Vec<Vec3> {
	(0..m.faces()).into_par_iter().with_min_len(4096).map(|f| m.face_normal(f)).collect()
}

/// Normal per corner. None: the whole mesh is flat shaded.
pub fn corner_normals(m: &Mesh) -> Option<Vec<Vec3>> {
	if let Some(c) = own(m) {
		return Some(c.to_vec());
	}
	let g = Joins::new(m)?;
	let n = g.normals(m);
	Some(g.of.par_iter().with_min_len(8192).map(|i| n[*i as usize]).collect())
}
/// Normals the mesh brings along.
pub fn own(m: &Mesh) -> Option<&r3d_core::Buf<Vec3>> {
	m.vec3s(attr::NORMAL).filter(|c| c.len() == m.corners())
}

/// Neither sharp edges nor flat faces.
pub(crate) fn all_smooth(m: &Mesh) -> bool {
	![attr::SHARP_FACE, attr::SHARP_EDGE].iter().any(|n| m.bools(n).is_some_and(|s| s.iter().any(|x| *x != 0)))
}

/// Which corners share one normal. This depends on the faces and the sharp edges only, so a mesh that merely moves
/// needs it once.
#[derive(Debug)]
pub struct Joins {
	/// join of every corner
	pub of: Vec<u32>,
	/// one join per vertex, by its number
	pub whole: bool,
	/// vertex of every join
	pub vert: Vec<u32>,
	/// corners of join `i`: `list[start[i]..start[i + 1]]` as face, vertex before, vertex after
	pub start: Vec<u32>,
	pub list: Vec<[u32; 3]>,
}
impl Joins {
	/// None: the whole mesh is flat shaded.
	pub fn new(m: &Mesh) -> Option<Joins> {
		let sharp_face = m.bools(attr::SHARP_FACE);
		if m.faces() > 0 && sharp_face.is_some_and(|s| s.iter().all(|x| *x != 0)) {
			return None;
		}
		let split = !all_smooth(m);
		let (of, n) = if split { Self::split(m) } else { (m.corner_verts.to_vec(), m.verts()) };
		let mut start = vec![0u32; n + 1];
		of.iter().for_each(|i| start[*i as usize + 1] += 1);
		for i in 0..n {
			start[i + 1] += start[i];
		}
		let mut at = start.clone();
		let mut list = vec![[0u32; 3]; of.len()];
		let mut vert = vec![0u32; n];
		for f in 0..m.faces() {
			let l = m.face_verts(f);
			for (i, c) in m.face_range(f).enumerate() {
				let j = of[c] as usize;
				list[at[j] as usize] = [f as u32, l[(i + l.len() - 1) % l.len()], l[(i + 1) % l.len()]];
				at[j] += 1;
				vert[j] = l[i];
			}
		}
		Some(Joins { of, whole: !split, vert, start, list })
	}
	/// Corners that meet across a smooth edge belong together.
	fn split(m: &Mesh) -> (Vec<u32>, usize) {
		let (sharp_face, sharp_edge) = (m.bools(attr::SHARP_FACE), m.bools(attr::SHARP_EDGE));
		let mut root: Vec<u32> = (0..m.corners() as u32).collect();
		fn find(r: &mut [u32], mut i: u32) -> u32 {
			while r[i as usize] != i {
				r[i as usize] = r[r[i as usize] as usize];
				i = r[i as usize];
			}
			i
		}
		let mut first: Vec<[u32; 2]> = vec![[u32::MAX; 2]; m.edges.len()];
		let flat = |f: usize| sharp_face.is_some_and(|s| s[f] != 0);
		for f in 0..m.faces() {
			if flat(f) {
				continue;
			}
			let r = m.face_range(f);
			for c in r.clone() {
				let e = m.corner_edges[c] as usize;
				if sharp_edge.is_some_and(|s| s[e] != 0) {
					continue;
				}
				let n = if c + 1 == r.end { r.start } else { c + 1 };
				let [a, b] = first[e];
				if a == u32::MAX {
					first[e] = [c as u32, n as u32];
					continue;
				}
				// (a, b) is the same edge seen from the other face, usually the other way round
				let (x, y) = if m.corner_verts[a as usize] == m.corner_verts[c] { (a, b) } else { (b, a) };
				for (p, q) in [(x, c as u32), (y, n as u32)] {
					let (p, q) = (find(&mut root, p), find(&mut root, q));
					root[p as usize] = q;
				}
			}
		}
		// number the groups one after the other
		let mut name = vec![u32::MAX; m.corners()];
		let mut n = 0;
		let of = (0..m.corners() as u32)
			.map(|c| {
				let k = &mut name[find(&mut root, c) as usize];
				if *k == u32::MAX {
					*k = n;
					n += 1;
				}
				*k
			})
			.collect();
		(of, n as usize)
	}
	/// The normal of every join: faces weighted by their angle at the corner.
	pub fn normals(&self, m: &Mesh) -> Vec<Vec3> {
		let face = face_normals(m);
		(0..self.start.len() - 1)
			.into_par_iter()
			.with_min_len(4096)
			.map(|i| {
				let l = &self.list[self.start[i] as usize..self.start[i + 1] as usize];
				let o = m.positions[self.vert[i] as usize];
				let at = |v: u32| m.positions[v as usize] - o;
				let angle = |a: Vec3, b: Vec3| Some(a.angle_between(b)).filter(|w| w.is_finite()).unwrap_or(0.0);
				l.iter().map(|[f, a, b]| face[*f as usize] * angle(at(*a), at(*b))).sum::<Vec3>().normalize_or(Vec3::Z)
			})
			.collect()
	}
}

/// Corners that share a normal: they meet across a smooth edge between smooth faces. Every corner names one of its group.
pub fn smooth_groups(m: &Mesh) -> Vec<u32> {
	let (of, n) = Joins::split(m);
	let mut first = vec![u32::MAX; n];
	of.iter().enumerate().for_each(|(c, g)| first[*g as usize] = first[*g as usize].min(c as u32));
	of.iter().map(|g| first[*g as usize]).collect()
}

/// Kept corner normals that are zero stand for "not known any more": compute those.
pub fn complete(m: &mut Mesh) {
	let Some(n) = m.vec3s(attr::NORMAL) else { return };
	if n.par_iter().all(|n| *n != Vec3::ZERO) {
		return;
	}
	let Some(mut a) = m.attrs.remove(attr::NORMAL) else { return };
	let auto = corner_normals(m);
	let AttrData::Vec3(b) = &mut a.data else { return };
	let b = b.make_mut();
	for f in 0..m.faces() {
		for c in m.face_range(f) {
			if b[c] == Vec3::ZERO {
				b[c] = auto.as_ref().map_or_else(|| m.face_normal(f), |n| n[c]);
			}
		}
	}
	m.attrs.insert(attr::NORMAL.into(), a);
}

/// Unit normal of every vertex, weighted by the angles of its faces.
pub fn vertex_normals(m: &Mesh) -> Vec<Vec3> {
	let mut acc = summed(m);
	acc.par_iter_mut().with_min_len(8192).for_each(|n| *n = n.normalize_or_zero());
	acc
}
/// Sum of the face normals round every vertex, weighted by their angle there.
pub(crate) fn summed(m: &Mesh) -> Vec<Vec3> {
	// plain numbers: memory that is zero from the start and is first touched by the threads that fill it
	let mut part = vec![[0f32; 3]; m.corners()];
	crate::flat::by_faces(m, &mut part, |f, out| {
		let n = m.face_normal(f);
		let l = m.face_verts(f);
		let p = |i: usize| m.positions[l[i] as usize];
		for (i, o) in out.iter_mut().enumerate() {
			let (prev, next) = (if i == 0 { l.len() - 1 } else { i - 1 }, if i + 1 == l.len() { 0 } else { i + 1 });
			let w = (p(prev) - p(i)).angle_between(p(next) - p(i));
			if w.is_finite() {
				*o = (n * w).to_array();
			}
		}
	});
	let mut acc = vec![Vec3::ZERO; m.verts()];
	// every thread looks at all corners and adds up those of its own vertices, so the order stays the same
	let own = acc.len().div_ceil(rayon::current_num_threads()).max(1 << 14);
	acc.par_chunks_mut(own).enumerate().for_each(|(k, acc)| {
		let lo = (k * own) as u32;
		for (&v, n) in m.corner_verts.iter().zip(&part) {
			if let Some(a) = acc.get_mut(v.wrapping_sub(lo) as usize) {
				*a += Vec3::from_array(*n);
			}
		}
	});
	acc
}

/// How far every vertex sticks out: half on a plane, towards one on tips and ridges, towards zero in grooves. The angle between the
/// normal and the middle of the ways to the neighbours, by half a turn, evened out once with the neighbours.
pub fn pointiness(m: &Mesh) -> Vec<f32> {
	let n = vertex_normals(m);
	let mut way = vec![(Vec3::ZERO, 0u32); m.verts()];
	for &[a, b] in m.edges.iter() {
		let d = (m.positions[b as usize] - m.positions[a as usize]).normalize_or_zero();
		for (v, d) in [(a, d), (b, -d)] {
			way[v as usize].0 += d;
			way[v as usize].1 += 1;
		}
	}
	let raw: Vec<f32> = way.par_iter().zip(&n).with_min_len(8192).map(|((d, k), n)| n.dot(*d / (*k).max(1) as f32).clamp(-1.0, 1.0).acos() / std::f32::consts::PI).collect();
	let mut sum = raw.clone();
	for &[a, b] in m.edges.iter() {
		sum[a as usize] += raw[b as usize];
		sum[b as usize] += raw[a as usize];
	}
	sum.par_iter_mut().zip(&way).with_min_len(8192).for_each(|(s, w)| *s /= (w.1 + 1) as f32);
	sum
}

/// Mark edges sharper than `angle` (radians) as sharp; everything else is smooth. `keep` leaves sharp edges that were set by hand.
pub fn smooth_by_angle(m: &mut Mesh, angle: f32, keep: bool) {
	let n = face_normals(m);
	let mut two = vec![[u32::MAX; 2]; m.edges.len()];
	for f in 0..m.faces() {
		for c in m.face_range(f) {
			let e = &mut two[m.corner_edges[c] as usize];
			if e[0] == u32::MAX { e[0] = f as u32 } else { e[1] = f as u32 }
		}
	}
	let old = m.bools(attr::SHARP_EDGE).cloned().filter(|_| keep);
	let cos = angle.cos();
	let s: Vec<u8> = two.iter().enumerate().map(|(i, e)| (e[1] != u32::MAX && n[e[0] as usize].dot(n[e[1] as usize]) < cos || old.as_ref().is_some_and(|o| o[i] != 0)) as u8).collect();
	m.set_attr(attr::SHARP_EDGE, Domain::Edge, AttrData::Bool(s.into()));
	m.attrs.remove(attr::SHARP_FACE);
	m.attrs.remove(attr::NORMAL);
}

/// Normals for a soup of cut parts: at every point, faces of this part that meet under the angle are averaged by area,
/// whatever the connectivity says. Points closer than 1 / `grid` count as one.
pub fn rebuild_by_position(m: &mut Mesh, cos: f32, grid: f64) {
	let key = |v: Vec3| [(v.x as f64 * grid).round() as i32, (v.y as f64 * grid).round() as i32, (v.z as f64 * grid).round() as i32];
	let face: Vec<Vec3> = (0..m.faces()).map(|f| newell(m.face_verts(f).iter().map(|&v| m.positions[v as usize]))).collect();
	let dir: Vec<Vec3> = face.iter().map(|n| n.normalize_or_zero()).collect();
	let mut at: rustc_hash::FxHashMap<[i32; 3], Vec<u32>> = Default::default();
	for f in 0..m.faces() {
		for &v in m.face_verts(f) {
			at.entry(key(m.positions[v as usize])).or_default().push(f as u32);
		}
	}
	let n: Vec<Vec3> = (0..m.faces())
		.into_par_iter()
		.flat_map_iter(|f| {
			let (at, dir, face, m) = (&at, &dir, &face, &*m);
			m.face_verts(f).iter().map(move |&v| at[&key(m.positions[v as usize])].iter().filter(|&&j| dir[f].dot(dir[j as usize]) > cos).map(|&j| face[j as usize]).sum::<Vec3>().normalize_or(dir[f]))
		})
		.collect();
	m.set_attr(attr::NORMAL, Domain::Corner, AttrData::Vec3(n.into()));
}

/// Unit vector in 32 bits.
pub fn oct(n: Vec3) -> u32 {
	let s = n.x.abs() + n.y.abs() + n.z.abs();
	let (mut x, mut y) = (n.x / s, n.y / s);
	if n.z < 0.0 {
		(x, y) = ((1.0 - y.abs()) * if x >= 0.0 { 1.0 } else { -1.0 }, (1.0 - x.abs()) * if y >= 0.0 { 1.0 } else { -1.0 });
	}
	let q = |v: f32| ((v.clamp(-1.0, 1.0) * 32767.0).round() as i32 as u32) & 0xffff;
	q(x) | q(y) << 16
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn corners_stick_out() {
		// the reference has the same numbers for its cube and its grid
		assert!(pointiness(&crate::prim::cube(2.0)).iter().all(|p| (p - 0.695913).abs() < 1e-5));
		let mut m = crate::prim::grid(2.0, 4, 4);
		assert!(pointiness(&m).iter().zip(m.positions.iter()).filter(|(_, p)| p.x.abs().max(p.y.abs()) < 0.9).all(|(p, _)| (p - 0.5).abs() < 1e-6));
		// a bowl
		m.positions.make_mut().iter_mut().for_each(|p| p.z = p.x * p.x + p.y * p.y);
		let k = m.positions.iter().position(|p| p.length() < 1e-6).unwrap();
		assert!(pointiness(&m)[k] < 0.45);
	}
}
