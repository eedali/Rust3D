//! Smoothing of positions: by neighbours, and by curvature flow.
use crate::solve::Spd;
use glam::{DVec3, Vec3};
use r3d_core::Mesh;
use rayon::prelude::*;

/// Vertices joined by edges, packed: neighbours of v are `to[at[v]..at[v + 1]]`, with the edge of each.
pub struct Links {
	pub at: Vec<u32>,
	pub to: Vec<u32>,
	pub edge: Vec<u32>,
}
impl Links {
	pub fn new(verts: usize, edges: &[[u32; 2]]) -> Links {
		let mut at = vec![0u32; verts + 1];
		edges.iter().flatten().for_each(|&v| at[v as usize + 1] += 1);
		(0..verts).for_each(|i| at[i + 1] += at[i]);
		let mut fill = at.clone();
		let (mut to, mut edge) = (vec![0; edges.len() * 2], vec![0; edges.len() * 2]);
		for (e, &[a, b]) in edges.iter().enumerate() {
			for (x, y) in [(a, b), (b, a)] {
				let i = &mut fill[x as usize];
				(to[*i as usize], edge[*i as usize]) = (y, e as u32);
				*i += 1;
			}
		}
		Links { at, to, edge }
	}
	pub fn of(&self, v: usize) -> &[u32] {
		&self.to[self.at[v] as usize..self.at[v + 1] as usize]
	}
}

/// Move every vertex towards the mean of its neighbours. `w`: strength per vertex, `axes`: 0 or 1 per axis.
pub fn smooth(p: &mut Vec<Vec3>, l: &Links, w: &(dyn Fn(usize) -> f32 + Sync), axes: Vec3, repeat: u32) {
	let mut q = p.clone();
	for _ in 0..repeat {
		q.par_iter_mut().with_min_len(4096).enumerate().for_each(|(v, q)| {
			let (n, k) = (l.of(v), w(v));
			*q = p[v];
			if k != 0.0 && !n.is_empty() {
				let m = n.iter().map(|&i| p[i as usize]).sum::<Vec3>() / n.len() as f32;
				*q += (m - p[v]) * axes * k;
			}
		});
		std::mem::swap(p, &mut q);
	}
}

pub fn volume(p: &[Vec3], tris: &[[u32; 3]]) -> f64 {
	tris.par_iter().with_min_len(8192).map(|t| {
		let [a, b, c] = t.map(|v| p[v as usize].as_dvec3());
		a.dot(b.cross(c))
	}).sum::<f64>() / 6.0
}

/// Entries of the cotangent Laplacian: for every triangle the three edges, then the three corners.
pub fn cotan(p: &[Vec3], tris: &[[u32; 3]]) -> (Vec<[u32; 2]>, Vec<f64>) {
	let at = tris.par_iter().with_min_len(4096).flat_map_iter(|&[a, b, c]| [[a, b], [b, c], [c, a], [a, a], [b, b], [c, c]]).collect();
	let v = tris
		.par_iter()
		.with_min_len(4096)
		.flat_map_iter(|t| {
			let q = t.map(|v| p[v as usize].as_dvec3());
			// weight of the edge opposite to corner i; bounded, so that needles do no harm
			let k = |i: usize| {
				let (u, v) = (q[(i + 1) % 3] - q[i], q[(i + 2) % 3] - q[i]);
				(u.dot(v) / u.cross(v).length().max(1e-30)).clamp(-5.0, 1e3) * 0.5
			};
			let (ab, bc, ca) = (k(2), k(0), k(1));
			[-ab, -bc, -ca, ab + ca, ab + bc, bc + ca]
		})
		.collect();
	(at, v)
}

pub struct Flow<'a> {
	/// strength: 1 smooths over about one edge length
	pub lambda: f32,
	/// strength at open borders
	pub border: f32,
	pub repeat: u32,
	pub keep_volume: bool,
	pub axes: Vec3,
	/// 0 = the vertex stays
	pub weight: Option<&'a (dyn Fn(usize) -> f32 + Sync)>,
}
/// Implicit curvature flow (Desbrun, Meyer, Schröder, Barr 1999). False when the system could not be solved.
pub fn flow(m: &Mesh, p: &mut Vec<Vec3>, o: &Flow) -> bool {
	let n = p.len();
	let tris: Vec<[u32; 3]> = m.tris().0.iter().map(|t| t.map(|c| m.corner_verts[c as usize])).filter(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2]).collect();
	let mut used = vec![0u8; m.edges.len()];
	m.corner_edges.iter().for_each(|&e| used[e as usize] = used[e as usize].saturating_add(1));
	let rim: Vec<[u32; 2]> = m.edges.iter().zip(&used).filter(|x| *x.1 == 1).map(|x| *x.0).collect();
	let mut on_rim = vec![false; n];
	rim.iter().flatten().for_each(|&v| on_rim[v as usize] = true);
	let mean = m.edges.iter().map(|e| p[e[0] as usize].distance_squared(p[e[1] as usize]) as f64).sum::<f64>() / m.edges.len().max(1) as f64;
	if mean <= 0.0 {
		return true;
	}
	let before = if o.keep_volume { volume(p, &tris) } else { 0.0 };
	let mid = |p: &[Vec3]| p.iter().map(|q| q.as_dvec3()).sum::<DVec3>() / n as f64;
	let c0 = mid(p);
	let mut at: Vec<[u32; 2]> = tris.iter().flat_map(|&[a, b, c]| [[a, b], [b, c], [c, a], [a, a], [b, b], [c, c]]).collect();
	at.extend((0..n as u32).map(|v| [v, v]));
	let Some(plan) = Spd::new(n, 1, &at) else { return false };
	let edge = Links::new(n, &rim);
	for _ in 0..o.repeat {
		// the border follows only itself, everything inside follows the border
		if o.border != 0.0 {
			smooth(p, &edge, &|v| if edge.of(v).len() == 2 { (o.border * 0.5).min(0.5) * o.weight.map_or(1.0, |w| w(v)) } else { 0.0 }, o.axes, 1);
		}
		let (_, mut v) = cotan(p, &tris);
		let step = o.lambda as f64 * mean;
		v.iter_mut().for_each(|x| *x *= step);
		let mut mass = vec![mean * 1e-6; n];
		for t in &tris {
			let [a, b, c] = t.map(|v| p[v as usize].as_dvec3());
			let k = (b - a).cross(c - a).length() / 6.0;
			t.iter().for_each(|&v| mass[v as usize] += k);
		}
		if let Some(w) = o.weight {
			mass.iter_mut().enumerate().for_each(|(i, m)| {
				let k = w(i).clamp(0.0, 1.0) as f64;
				*m = if k < 1e-4 { *m * 1e9 + step * 1e6 } else { *m / k };
			});
		}
		mass.iter_mut().zip(&on_rim).for_each(|(m, r)| if *r { *m = *m * 1e9 + step * 1e6 });
		v.extend(&mass);
		let Some(f) = plan.factor(&v) else { return false };
		let mut r: Vec<f64> = (0..3).flat_map(|k| p.iter().zip(&mass).map(move |(q, m)| q[k] as f64 * m)).collect();
		f.solve(&mut r);
		p.par_iter_mut().with_min_len(8192).enumerate().for_each(|(i, q)| {
			for k in 0..3 {
				if o.axes[k] != 0.0 {
					q[k] = r[k * n + i] as f32;
				}
			}
		});
	}
	if o.keep_volume && rim.is_empty() && o.weight.is_none() {
		let after = volume(p, &tris);
		let s = (before / after).cbrt();
		if s.is_finite() && s > 0.0 && s < 100.0 {
			let c = mid(p);
			p.iter_mut().for_each(|q| *q = (c0 + (q.as_dvec3() - c) * s).as_vec3());
		}
	}
	true
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{prim, testing};
	#[test]
	fn noise_goes_and_volume_stays() {
		let clean = prim::ico_sphere(1.0, 4);
		let m = testing::noisy(clean.clone(), 0.02, 3);
		let rough = |m: &Mesh| m.positions.iter().map(|p| (p.length() - 1.0).abs()).sum::<f32>() / m.verts() as f32;
		let mut p = m.positions.to_vec();
		assert!(flow(&m, &mut p, &Flow { lambda: 1.0, border: 0.0, repeat: 3, keep_volume: true, axes: Vec3::ONE, weight: None }));
		let mut n = m.clone();
		n.positions = p.into();
		assert!((testing::volume(&n) - testing::volume(&m)).abs() < 1e-4);
		assert!(rough(&n) < rough(&m) * 0.45, "{} {}", rough(&n), rough(&m));
		// a flat sheet stays flat, its border stays when told so
		let g = testing::noisy(prim::grid(2.0, 20, 20), 0.0, 1);
		let mut p = g.positions.to_vec();
		assert!(flow(&g, &mut p, &Flow { lambda: 2.0, border: 0.0, repeat: 2, keep_volume: false, axes: Vec3::ONE, weight: None }));
		assert!(p.iter().zip(g.positions.iter()).all(|(a, b)| a.distance(*b) < 1e-3));
	}
}
