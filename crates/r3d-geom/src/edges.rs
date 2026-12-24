//! Convex sharp edges near every triangle, so that a shader can round or chamfer machined corners without extra geometry.
use crate::TriMesh;
use glam::{DVec3, Vec3};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

pub struct EdgeTable {
	/// point a, b - a, normal of the face across the edge
	pub edges: Vec<[Vec3; 3]>,
	/// `triangles + 1` entries into `list`
	pub start: Vec<u32>,
	pub list: Vec<u32>,
}

/// Closest distance between two segments.
fn seg_seg(p0: DVec3, p1: DVec3, q0: DVec3, q1: DVec3) -> f64 {
	let (u, v, w) = (p1 - p0, q1 - q0, p0 - q0);
	let (a, b, c, d, e) = (u.dot(u), u.dot(v), v.dot(v), u.dot(w), v.dot(w));
	let det = a * c - b * b;
	let s = if det > 1e-14 { ((b * e - c * d) / det).clamp(0.0, 1.0) } else { 0.0 };
	let t = if c > 1e-14 { ((b * s + e) / c).clamp(0.0, 1.0) } else { 0.0 };
	let s = if a > 1e-14 { ((b * t - d) / a).clamp(0.0, 1.0) } else { 0.0 };
	(w + u * s - v * t).length()
}

/// `radius` by triangle: how far away an edge still matters (0 = this surface has no use for edges).
pub fn table(m: &TriMesh, radius: &[f32]) -> EdgeTable {
	let n = m.indices.len();
	let v = |t: usize, k: usize| m.positions[m.indices[t][k] as usize].as_dvec3();
	let size = m.bounds.1 - m.bounds.0;
	let ext = size.max_element().max(1e-6) as f64;
	// points are one when they agree to a two-hundred-thousandth of the part, as cut meshes repeat their vertices
	let grid = 2e5 / ext.max(1e-9);
	let grid = if ext > 0.5 && ext < 100.0 { 2e4 } else { grid };
	let key = |p: DVec3| (p * grid).round().as_i64vec3().to_array();
	let face: Vec<DVec3> = (0..n).map(|t| (v(t, 1) - v(t, 0)).cross(v(t, 2) - v(t, 0)).normalize_or_zero()).collect();
	let mut half: FxHashMap<([i64; 3], [i64; 3]), u32> = FxHashMap::with_capacity_and_hasher(n * 3, Default::default());
	for t in 0..n {
		for k in 0..3 {
			half.insert((key(v(t, k)), key(v(t, (k + 1) % 3))), t as u32);
		}
	}
	struct E {
		a: DVec3,
		b: DVec3,
		own: DVec3,
		other: DVec3,
	}
	let rmax = radius.iter().copied().fold(0.0f32, f32::max) as f64;
	let edges: Vec<E> = (0..n)
		.into_par_iter()
		.filter(|t| radius[*t] > 0.0)
		.flat_map_iter(|t| {
			let (half, face) = (&half, &face);
			(0..3).filter_map(move |k| {
				let (a, b) = (v(t, k), v(t, (k + 1) % 3));
				let o = *half.get(&(key(b), key(a)))? as usize;
				if face[t].dot(face[o]) > 0.94 {
					return None;
				}
				let far = (0..3).map(|q| (v(o, q) - a).dot(face[t])).fold(f64::MAX, f64::min);
				// a corner that points inwards is not touched by the stone
				(far <= -1e-5 * (ext / 10.0).clamp(1e-3, 1.0)).then_some(E { a, b, own: face[t], other: face[o] })
			})
		})
		.collect();
	if edges.is_empty() || rmax <= 0.0 {
		return EdgeTable { edges: Vec::new(), start: vec![0; n + 1], list: Vec::new() };
	}
	let cell = (ext / 64.0).max(rmax * 2.0);
	let lo = |a: DVec3, b: DVec3, r: f64| ((a.min(b) - r) / cell).floor().as_i64vec3();
	let hi = |a: DVec3, b: DVec3, r: f64| ((a.max(b) + r) / cell).floor().as_i64vec3();
	let mut cells: FxHashMap<[i64; 3], Vec<u32>> = FxHashMap::default();
	for (i, e) in edges.iter().enumerate() {
		let (l, h) = (lo(e.a, e.b, 0.0), hi(e.a, e.b, 0.0));
		for x in l.x..=h.x {
			for y in l.y..=h.y {
				for z in l.z..=h.z {
					cells.entry([x, y, z]).or_default().push(i as u32);
				}
			}
		}
	}
	let lists: Vec<Vec<u32>> = (0..n)
		.into_par_iter()
		.map_init(Vec::new, |hits: &mut Vec<(f64, u32)>, t| {
			let r = radius[t] as f64;
			if r <= 0.0 {
				return Vec::new();
			}
			hits.clear();
			let p = [v(t, 0), v(t, 1), v(t, 2)];
			let (a, b) = (p[0].min(p[1]).min(p[2]) - r, p[0].max(p[1]).max(p[2]) + r);
			let (l, h) = (lo(a, b, 0.0), hi(a, b, 0.0));
			let mut test = |i: u32| {
				let e = &edges[i as usize];
				if e.own.dot(face[t]) < 0.985 || e.a.min(e.b).cmpgt(b).any() || e.a.max(e.b).cmplt(a).any() {
					return;
				}
				let d = seg_seg(e.a, e.b, p[0], p[1]).min(seg_seg(e.a, e.b, p[1], p[2])).min(seg_seg(e.a, e.b, p[2], p[0]));
				if d < r && !hits.iter().any(|x| x.1 == i) {
					hits.push((d, i));
				}
			};
			let count = (h - l + 1).as_dvec3();
			if count.x * count.y * count.z > cells.len() as f64 {
				(0..edges.len() as u32).for_each(&mut test);
			} else {
				for x in l.x..=h.x {
					for y in l.y..=h.y {
						for z in l.z..=h.z {
							if let Some(c) = cells.get(&[x, y, z]) {
								c.iter().for_each(|&i| test(i));
							}
						}
					}
				}
			}
			hits.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
			hits.truncate(if r > 0.05 * (ext / 10.0).max(0.1) { 32 } else { 10 });
			hits.iter().map(|h| h.1).collect()
		})
		.collect();
	let mut start = Vec::with_capacity(n + 1);
	start.push(0);
	let mut list = Vec::new();
	for l in lists {
		list.extend(l);
		start.push(list.len() as u32);
	}
	EdgeTable { edges: edges.iter().map(|e| [e.a.as_vec3(), (e.b - e.a).as_vec3(), e.other.as_vec3()]).collect(), start, list }
}
