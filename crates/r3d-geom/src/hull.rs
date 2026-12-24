//! Convex hull: quickhull (Barber, Dobkin, Huhdanpaa 1996) with exact orientation tests, so it never comes out broken.
use glam::{DVec3, Vec3};
use r3d_core::Mesh;
use rustc_hash::FxHashMap;

struct Face {
	v: [u32; 3],
	near: [u32; 3],
	out: Vec<u32>,
	dead: bool,
}
fn c(p: Vec3) -> robust::Coord3D<f64> {
	robust::Coord3D { x: p.x as f64, y: p.y as f64, z: p.z as f64 }
}
/// Positive when `d` lies on the outer side of the triangle.
pub fn above(a: Vec3, b: Vec3, cc: Vec3, d: Vec3) -> f64 {
	-robust::orient3d(c(a), c(b), c(cc), c(d))
}

/// Triangles of the hull as indices into the points, looking outwards. A flat set gives both sides of its outline; None
/// when all points lie on one line.
pub fn hull(p: &[Vec3]) -> Option<Vec<[u32; 3]>> {
	let n = p.len() as u32;
	if n < 3 {
		return None;
	}
	let far = |f: &dyn Fn(Vec3) -> f64| (0..n).map(|i| (f(p[i as usize]), i)).fold((f64::MIN, 0), |a, b| if b.0 > a.0 { b } else { a });
	let mut a = 0;
	let mut b = 0;
	let mut best = 0.0;
	for k in 0..3 {
		let (lo, hi) = (far(&|q| -q[k] as f64).1, far(&|q| q[k] as f64).1);
		let d = p[lo as usize].distance(p[hi as usize]);
		if d > best {
			(a, b, best) = (lo, hi, d);
		}
	}
	let (pa, pb) = (p[a as usize].as_dvec3(), p[b as usize].as_dvec3());
	let (d, cc) = far(&|q| (pb - pa).cross(q.as_dvec3() - pa).length());
	if best == 0.0 || d <= (pb - pa).length_squared() * 1e-12 {
		return None;
	}
	let q = |i: u32| p[i as usize];
	let nor = (pb - pa).cross(q(cc).as_dvec3() - pa);
	let (_, d1) = far(&|x| (x.as_dvec3() - pa).dot(nor).abs());
	let o = above(q(a), q(b), q(cc), q(d1));
	if o == 0.0 {
		return Some(flat(p, nor));
	}
	let (b, cc) = if o > 0.0 { (cc, b) } else { (b, cc) };
	let mut fs: Vec<Face> = [([a, b, cc], [1, 2, 3]), ([a, d1, b], [3, 2, 0]), ([b, d1, cc], [1, 3, 0]), ([cc, d1, a], [2, 1, 0])].map(|(v, near)| Face { v, near, out: Vec::new(), dead: false }).into();
	let place = |fs: &mut [Face], list: &[u32], from: usize| {
		for &i in list {
			for f in &mut fs[from..] {
				if !f.dead && !f.v.contains(&i) && above(q(f.v[0]), q(f.v[1]), q(f.v[2]), q(i)) > 0.0 {
					f.out.push(i);
					break;
				}
			}
		}
	};
	place(&mut fs, &(0..n).collect::<Vec<_>>(), 0);
	let mut todo: Vec<u32> = (0..4).collect();
	while let Some(k) = todo.pop() {
		if fs[k as usize].dead || fs[k as usize].out.is_empty() {
			continue;
		}
		let v = fs[k as usize].v;
		let o = q(v[0]).as_dvec3();
		let m = (q(v[1]).as_dvec3() - o).cross(q(v[2]).as_dvec3() - o);
		let top = fs[k as usize].out.iter().copied().max_by(|&a, &b| m.dot(q(a).as_dvec3()).total_cmp(&m.dot(q(b).as_dvec3()))).unwrap();
		// everything the point sees goes; the rim of that is joined with it
		let mut seen = vec![k];
		fs[k as usize].dead = true;
		let mut rim: FxHashMap<u32, (u32, u32)> = Default::default();
		let mut i = 0;
		while i < seen.len() {
			let f = seen[i] as usize;
			i += 1;
			for e in 0..3 {
				let g = fs[f].near[e] as usize;
				if fs[g].dead {
					continue;
				}
				let w = fs[g].v;
				if above(q(w[0]), q(w[1]), q(w[2]), q(top)) > 0.0 {
					fs[g].dead = true;
					seen.push(g as u32);
				} else {
					rim.insert(fs[f].v[e], (fs[f].v[(e + 1) % 3], g as u32));
				}
			}
		}
		// a face that was alive when its neighbour was looked at may have died since
		rim.retain(|_, x| !fs[x.1 as usize].dead);
		let first = fs.len();
		let start = *rim.keys().min().unwrap();
		let count = rim.len() as u32;
		let mut a = start;
		for i in 0..count {
			let (b, g) = rim[&a];
			let me = first as u32 + i;
			let e = (0..3).find(|&e| fs[g as usize].v[e] == b).unwrap();
			fs[g as usize].near[e] = me;
			fs.push(Face { v: [a, b, top], near: [g, first as u32 + (i + 1) % count, first as u32 + (i + count - 1) % count], out: Vec::new(), dead: false });
			a = b;
		}
		for f in seen {
			let l = std::mem::take(&mut fs[f as usize].out);
			let l: Vec<u32> = l.into_iter().filter(|&x| x != top).collect();
			place(&mut fs, &l, first);
		}
		todo.extend(first as u32..fs.len() as u32);
	}
	Some(fs.into_iter().filter(|f| !f.dead).map(|f| f.v).collect())
}
fn flat(p: &[Vec3], n: DVec3) -> Vec<[u32; 3]> {
	let (u, v) = n.normalize().any_orthonormal_pair();
	let mut l: Vec<(f64, f64, u32)> = p.iter().enumerate().map(|(i, q)| (q.as_dvec3().dot(u), q.as_dvec3().dot(v), i as u32)).collect();
	l.sort_by(|a, b| a.partial_cmp(b).unwrap());
	let mut h: Vec<(f64, f64, u32)> = Vec::new();
	for pass in 0..2 {
		let start = h.len();
		for x in &l {
			while h.len() >= start + 2 && {
				let (a, b) = (h[h.len() - 2], h[h.len() - 1]);
				(b.0 - a.0) * (x.1 - a.1) - (b.1 - a.1) * (x.0 - a.0) <= 0.0
			} {
				h.pop();
			}
			h.push(*x);
		}
		h.pop();
		if pass == 0 {
			l.reverse();
		}
	}
	(1..h.len().saturating_sub(1)).flat_map(|i| [[h[0].2, h[i].2, h[i + 1].2], [h[0].2, h[i + 1].2, h[i].2]]).collect()
}

/// The hull as a mesh of its own.
pub fn mesh(name: &str, p: &[Vec3]) -> Option<Mesh> {
	let t = hull(p)?;
	let mut id: FxHashMap<u32, u32> = Default::default();
	let mut co = Vec::new();
	let f: Vec<[u32; 3]> = t
		.iter()
		.map(|t| {
			t.map(|v| {
				*id.entry(v).or_insert_with(|| {
					co.push(p[v as usize]);
					co.len() as u32 - 1
				})
			})
		})
		.collect();
	Some(Mesh::from_faces(name, co, &f))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::testing::{Rng, closed, euler, volume};
	#[test]
	fn hulls_hold_everything() {
		for seed in 0..60 {
			let mut r = Rng(seed + 1);
			let n = 4 + r.below(200);
			// random, on a grid (many points in one plane), nearly flat
			let p: Vec<Vec3> = (0..n).map(|_| match seed % 3 { 0 => r.v3(), 1 => (r.v3() * 2.0).round(), _ => r.v3() * Vec3::new(1.0, 1.0, 1e-5) }).collect();
			let Some(m) = mesh("h", &p) else { continue };
			m.check().unwrap();
			if volume(&m) < 1e-12 {
				continue;
			}
			assert!(closed(&m) && euler(&m) == 2, "{seed}");
			for f in 0..m.faces() {
				let v = m.face_verts(f);
				let q = |i: usize| m.positions[v[i] as usize];
				assert!(p.iter().all(|x| above(q(0), q(1), q(2), *x) <= 0.0), "{seed}");
			}
		}
		let ball: Vec<Vec3> = { let mut r = Rng(5); (0..100_000).map(|_| r.v3().normalize_or_zero()).collect() };
		let v = volume(&mesh("b", &ball).unwrap());
		assert!((v - 4.18879).abs() < 0.01, "{v}");
		// a flat set
		let sq = [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::X + Vec3::Y, Vec3::splat(0.5) * Vec3::new(1.0, 1.0, 0.0)];
		assert_eq!(hull(&sq).unwrap().len(), 4);
		assert!(hull(&[Vec3::ZERO, Vec3::X, Vec3::X * 2.0]).is_none());
	}
}
