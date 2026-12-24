//! Solids on a grid: every grid line is cut with the triangles, which gives the inside at the nodes and the exact places
//! where the surface crosses. A new surface with one vertex per cell and patch (dual contouring, Ju et al. 2002, with
//! the patches of dual marching cubes, Nielson 2004) is drawn through them.
use anyhow::{Result, bail};
use glam::{DMat3, DVec2, DVec3, Vec3};
use r3d_core::Mesh;
use rayon::prelude::*;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

#[derive(Clone, Copy, Debug)]
struct Cross {
	/// place along the line in cells
	at: f32,
	tri: u32,
	/// +1 the line enters, -1 it leaves
	turn: i8,
}
/// Crossings of all grid lines of one direction, packed by line and sorted.
#[derive(Default)]
struct Lines {
	at: Vec<u32>,
	hits: Vec<Cross>,
}

pub struct Grid {
	/// nodes per axis
	pub dims: [usize; 3],
	pub origin: Vec3,
	pub step: f32,
	/// 1 inside
	pub inside: Vec<u8>,
	lines: [Lines; 3],
	normals: Vec<Vec3>,
}

/// Which side of a-b does x lie on? The same edge gives opposite answers to the triangles on both sides, always.
fn side(a: (u32, DVec2), b: (u32, DVec2), x: DVec2) -> (bool, f64) {
	let (p, q, turned) = if a.0 < b.0 { (a.1, b.1, false) } else { (b.1, a.1, true) };
	let d = (q - p).perp_dot(x - p);
	((d >= 0.0) != turned, if turned { -d } else { d })
}

impl Grid {
	/// `margin`: empty cells around everything.
	pub fn new(p: &[Vec3], tris: &[[u32; 3]], step: f32, margin: usize) -> Result<Grid> {
		let (lo, hi) = p.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(*p), b.max(*p)));
		if step.is_nan() || step <= 0.0 || !lo.is_finite() {
			bail!("the size of the cells has to be larger than 0");
		}
		let n = ((hi - lo) / step).as_dvec3();
		let dims = [n.x, n.y, n.z].map(|n| n.ceil() as usize + 1 + 2 * margin.max(1));
		if dims.iter().map(|d| *d as f64).product::<f64>() > 6e8 {
			bail!("{} x {} x {} cells are too many; take larger ones", dims[0], dims[1], dims[2]);
		}
		// off the round numbers, so that flat faces do not lie in a plane of nodes
		let off = Vec3::new(0.4871, 0.4933, 0.4817);
		let origin = lo - (Vec3::splat(margin.max(1) as f32) - off + 0.5) * step;
		let q: Vec<DVec3> = p.par_iter().with_min_len(8192).map(|p| (*p - origin).as_dvec3() / step as f64).collect();
		let normals = tris.par_iter().with_min_len(8192).map(|t| { let [a, b, c] = t.map(|v| p[v as usize]); (b - a).cross(c - a).normalize_or_zero() }).collect();
		let lines = [0, 1, 2].map(|a| scan(&q, tris, dims, a));
		let votes: Vec<AtomicU8> = (0..dims[0] * dims[1] * dims[2]).into_par_iter().with_min_len(1 << 16).map(|_| AtomicU8::new(0)).collect();
		let stride = [1, dims[0], dims[0] * dims[1]];
		for (a, l) in lines.iter().enumerate() {
			let (u, v) = ((a + 1) % 3, (a + 2) % 3);
			(0..dims[u] * dims[v]).into_par_iter().with_min_len(256).for_each(|k| {
				let h = &l.hits[l.at[k] as usize..l.at[k + 1] as usize];
				let base = (k % dims[u]) * stride[u] + (k / dims[u]) * stride[v];
				let mut w = 0i32;
				for (i, x) in h.iter().enumerate() {
					w += x.turn as i32;
					// an open line has no inside that ends
					let Some(y) = h.get(i + 1).filter(|_| w != 0) else { continue };
					let (from, to) = (x.at.max(0.0).ceil() as usize, (y.at.ceil() as usize).min(dims[a]));
					(from..to).for_each(|j| {
						votes[base + j * stride[a]].fetch_add(1, Relaxed);
					});
				}
			});
		}
		let inside = votes.into_par_iter().with_min_len(1 << 16).map(|v| (v.into_inner() >= 2) as u8).collect();
		Ok(Grid { dims, origin, step, inside, lines, normals })
	}
	/// The solid where a field is larger than 0. `v`: its values at the nodes, x first; the outermost ones must be outside.
	pub fn of_field(dims: [usize; 3], origin: Vec3, step: f32, v: &[f32]) -> Grid {
		let stride = [1, dims[0], dims[0] * dims[1]];
		let lines = [0, 1, 2].map(|a| {
			let (u, w) = ((a + 1) % 3, (a + 2) % 3);
			let each: Vec<Vec<Cross>> = (0..dims[u] * dims[w])
				.into_par_iter()
				.with_min_len(256)
				.map(|k| {
					let base = (k % dims[u]) * stride[u] + (k / dims[u]) * stride[w];
					let mut out = Vec::new();
					for j in 0..dims[a] - 1 {
						let (x, y) = (v[base + j * stride[a]], v[base + (j + 1) * stride[a]]);
						if (x > 0.0) != (y > 0.0) {
							out.push(Cross { at: j as f32 + (x / (x - y)).clamp(0.0, 1.0), tri: 0, turn: if y > 0.0 { 1 } else { -1 } });
						}
					}
					out
				})
				.collect();
			let mut at = vec![0u32];
			each.iter().for_each(|l| at.push(at[at.len() - 1] + l.len() as u32));
			Lines { at, hits: each.concat() }
		});
		Grid { dims, origin, step, inside: v.par_iter().with_min_len(1 << 16).map(|v| (*v > 0.0) as u8).collect(), lines, normals: vec![Vec3::Z] }
	}
	pub fn node(&self, x: usize, y: usize, z: usize) -> usize {
		x + self.dims[0] * (y + self.dims[1] * z)
	}
	/// Where the surface crosses the piece of a grid line that begins at a node: share of the way and normal.
	pub(crate) fn crossing(&self, a: usize, n: [usize; 3]) -> (f32, Vec3) {
		let (u, v) = ((a + 1) % 3, (a + 2) % 3);
		let l = &self.lines[a];
		let k = n[u] + self.dims[u] * n[v];
		let h = &l.hits[l.at[k] as usize..l.at[k + 1] as usize];
		let i = h.partition_point(|x| x.at < n[a] as f32);
		match h.get(i).filter(|x| x.at <= (n[a] + 1) as f32) {
			Some(x) => (x.at - n[a] as f32, self.normals[x.tri as usize]),
			None => (0.5, Vec3::ZERO),
		}
	}
	/// A closed surface round the inside.
	pub fn surface(&self, how: Place) -> (Vec<Vec3>, Vec<[u32; 4]>) {
		let [nx, ny, nz] = self.dims;
		struct Cell {
			at: u32,
			kind: u8,
			first: u32,
		}
		let stride = [1, nx, nx * ny];
		let slabs: Vec<(Vec<Cell>, Vec<Vec3>)> = (0..nz - 1)
			.into_par_iter()
			.map(|z| {
				let (mut cells, mut verts) = (Vec::new(), Vec::new());
				for y in 0..ny - 1 {
					let b = self.node(0, y, z);
					let rows = [0, nx, nx * ny, nx * ny + nx].map(|o| &self.inside[b + o..b + o + nx]);
					let mut left = rows.iter().enumerate().map(|(i, r)| r[0] << (2 * i)).sum::<u8>();
					for x in 0..nx - 1 {
						let right = rows[0][x + 1] | rows[1][x + 1] << 2 | rows[2][x + 1] << 4 | rows[3][x + 1] << 6;
						let kind = left | right << 1;
						left = right;
						if kind == 0 || kind == 255 {
							continue;
						}
						cells.push(Cell { at: (x + nx * y) as u32, kind, first: verts.len() as u32 });
						let t = &PATCHES[kind as usize];
						for p in 0..t.1 {
							let edges = (0..12).filter(|&e| t.0[e] == p);
							verts.push(self.place(how, [x, y, z], edges));
						}
					}
				}
				(cells, verts)
			})
			.collect();
		let mut base = vec![0u32];
		slabs.iter().for_each(|s| base.push(base[base.len() - 1] + s.1.len() as u32));
		let find = |z: usize, at: u32, e: usize| {
			let l = &slabs[z].0;
			let c = &l[l.binary_search_by_key(&at, |c| c.at).unwrap()];
			base[z] + c.first + PATCHES[c.kind as usize].0[e] as u32
		};
		let quads: Vec<[u32; 4]> = (0..nz - 1)
			.into_par_iter()
			.flat_map_iter(|z| {
				let mut out = Vec::new();
				for c in &slabs[z].0 {
					for a in 0..3 {
						let (lo, hi) = (c.kind & 1, c.kind >> (1 << a) & 1);
						if lo == hi {
							continue;
						}
						let (u, v) = ((a + 1) % 3, (a + 2) % 3);
						// the cells round this edge
						let cell = |du: usize, dv: usize| {
							let zz = z - if u == 2 { du } else { 0 } - if v == 2 { dv } else { 0 };
							let at = c.at as usize - if u < 2 { du * stride[u] } else { 0 } - if v < 2 { dv * stride[v] } else { 0 };
							find(zz, at as u32, 4 * a + du + 2 * dv)
						};
						let mut q = [cell(0, 0), cell(1, 0), cell(1, 1), cell(0, 1)];
						if lo == 0 {
							q.reverse();
						}
						out.push(q);
					}
				}
				out
			})
			.collect();
		(slabs.into_iter().flat_map(|s| s.1).collect(), quads)
	}
	fn place(&self, how: Place, c: [usize; 3], edges: impl Iterator<Item = usize>) -> Vec3 {
		let base = Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32);
		if how == Place::Middle {
			return self.origin + (base + 0.5) * self.step;
		}
		let (mut sum, mut n) = (DVec3::ZERO, 0);
		let mut planes = [(DVec3::ZERO, DVec3::ZERO); 12];
		for e in edges {
			let (a, u, v) = (e / 4, (e / 4 + 1) % 3, (e / 4 + 2) % 3);
			let mut node = c;
			node[u] += e & 1;
			node[v] += e >> 1 & 1;
			let (t, nor) = self.crossing(a, node);
			let mut p = DVec3::ZERO;
			p[a] = t as f64;
			p[u] = (e & 1) as f64;
			p[v] = (e >> 1 & 1) as f64;
			planes[n] = (p, nor.as_dvec3());
			sum += p;
			n += 1;
		}
		let mid = sum / n as f64;
		let mut x = mid;
		if let Place::Sharp(k) = how {
			// the point that lies on all tangent planes, held near the middle where they do not say
			let (mut a, mut b) = (DMat3::ZERO, DVec3::ZERO);
			for (p, m) in &planes[..n] {
				a += DMat3::from_cols(*m * m.x, *m * m.y, *m * m.z);
				b += *m * m.dot(*p - mid);
			}
			let s = (a + DMat3::from_diagonal(DVec3::splat(0.02 / k.max(1e-3) as f64))).inverse() * b;
			if s.is_finite() {
				x = (mid + s).clamp(DVec3::splat(0.001), DVec3::splat(0.999));
			}
		}
		self.origin + (base + x.as_vec3()) * self.step
	}
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
	/// middle of the cell: blocks
	Middle,
	/// mean of the crossings: smooth
	Mean,
	/// on edges and corners of the old surface; the number says how firmly
	Sharp(f32),
}

fn scan(q: &[DVec3], tris: &[[u32; 3]], dims: [usize; 3], a: usize) -> Lines {
	let (u, v) = ((a + 1) % 3, (a + 2) % 3);
	let raw: Vec<Vec<(u32, Cross)>> = tris
		.par_chunks(4096)
		.enumerate()
		.map(|(part, l)| {
			let mut out = Vec::new();
			for (i, t) in l.iter().enumerate() {
				let p = t.map(|k| (k, DVec2::new(q[k as usize][u], q[k as usize][v])));
				let area = (p[1].1 - p[0].1).perp_dot(p[2].1 - p[0].1);
				let lo = p[0].1.min(p[1].1).min(p[2].1).ceil();
				let hi = p[0].1.max(p[1].1).max(p[2].1).floor();
				let depth = t.map(|k| q[k as usize][a]);
				let (near, far) = (depth[0].min(depth[1]).min(depth[2]), depth[0].max(depth[1]).max(depth[2]));
				let mut y = lo.y;
				while y <= hi.y {
					let mut x = lo.x;
					while x <= hi.x {
						let s = [0, 1, 2].map(|k| side(p[k], p[(k + 1) % 3], DVec2::new(x, y)));
						if s[0].0 == s[1].0 && s[1].0 == s[2].0 {
							let sum = s[0].1 + s[1].1 + s[2].1;
							let d = if sum != 0.0 && area != 0.0 { (s[1].1 * depth[0] + s[2].1 * depth[1] + s[0].1 * depth[2]) / sum } else { (near + far) * 0.5 };
							let line = x as u32 + dims[u] as u32 * y as u32;
							out.push((line, Cross { at: d.clamp(near, far) as f32, tri: (part * 4096 + i) as u32, turn: if s[0].0 { -1 } else { 1 } }));
						}
						x += 1.0;
					}
					y += 1.0;
				}
			}
			out
		})
		.collect();
	let n = dims[u] * dims[v];
	let mut at = vec![0u32; n + 1];
	raw.iter().flatten().for_each(|x| at[x.0 as usize + 1] += 1);
	(0..n).for_each(|i| at[i + 1] += at[i]);
	let mut fill = at.clone();
	let mut hits = vec![Cross { at: 0.0, tri: 0, turn: 0 }; at[n] as usize];
	for (l, c) in raw.iter().flatten() {
		hits[fill[*l as usize] as usize] = *c;
		fill[*l as usize] += 1;
	}
	let mut rest = &mut hits[..];
	let mut each = Vec::with_capacity(n);
	for i in 0..n {
		let (a, b) = rest.split_at_mut((at[i + 1] - at[i]) as usize);
		each.push(a);
		rest = b;
	}
	each.into_par_iter().with_min_len(512).for_each(|l| l.sort_unstable_by(|a, b| a.at.total_cmp(&b.at).then(b.turn.cmp(&a.turn))));
	Lines { at, hits }
}

/// For every pattern of inside corners: the patch each edge belongs to (255 = none), and the number of patches.
/// Corner i has x = bit 0, y = bit 1, z = bit 2; edge 4a + s + 2t runs along axis a at s, t on the two next axes.
static PATCHES: LazyLock<Vec<([u8; 12], u8)>> = LazyLock::new(|| {
	let edge = |c: usize, d: usize| {
		let a = (c ^ d).trailing_zeros() as usize;
		4 * a + (c >> ((a + 1) % 3) & 1) + 2 * (c >> ((a + 2) % 3) & 1)
	};
	(0..256usize)
		.map(|k| {
			let on = |c: usize| k >> c & 1 == 1;
			let mut r: [usize; 12] = std::array::from_fn(|i| i);
			let mut cut = [false; 12];
			fn find(r: &[usize; 12], mut i: usize) -> usize {
				while r[i] != i {
					i = r[i];
				}
				i
			}
			for a in 0..3 {
				let (u, v) = (1 << ((a + 1) % 3), 1 << ((a + 2) % 3));
				for s in [0, 1 << a] {
					let c = [s, s + u, s + u + v, s + v];
					let e: Vec<usize> = (0..4).filter(|&i| on(c[i]) != on(c[(i + 1) % 4])).map(|i| edge(c[i], c[(i + 1) % 4])).collect();
					e.iter().for_each(|&e| cut[e] = true);
					let mut join = |x: usize, y: usize| {
						let (x, y) = (find(&r, x), find(&r, y));
						r[x] = y;
					};
					if e.len() == 2 {
						join(e[0], e[1]);
					} else if e.len() == 4 {
						// two inside corners face to face stay apart
						for i in (0..4).filter(|&i| on(c[i])) {
							join(edge(c[i], c[(i + 1) % 4]), edge(c[i], c[(i + 3) % 4]));
						}
					}
				}
			}
			let mut out = [255u8; 12];
			let mut names = Vec::new();
			for e in (0..12).filter(|&e| cut[e]) {
				let f = find(&r, e);
				let i = names.iter().position(|x| *x == f).unwrap_or_else(|| {
					names.push(f);
					names.len() - 1
				});
				out[e] = i as u8;
			}
			(out, names.len() as u8)
		})
		.collect()
});

/// Triangles of a mesh by vertices.
pub fn vert_tris(m: &Mesh) -> (Vec<[u32; 3]>, Vec<u32>) {
	let (t, f) = m.tris();
	(t.iter().map(|t| t.map(|c| m.corner_verts[c as usize])).collect(), f)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{prim, testing::*};
	fn go(m: &Mesh, step: f32, how: Place) -> Mesh {
		let (p, q) = Grid::new(&m.positions, &vert_tris(m).0, step, 1).unwrap().surface(how);
		let r = Mesh::from_faces("R", p, &q);
		r.check().unwrap();
		r
	}
	#[test]
	fn grids_become_closed_surfaces() {
		let b = prim::uv_sphere(1.0, 64, 32);
		for how in [Place::Middle, Place::Mean, Place::Sharp(1.0)] {
			let r = go(&b, 0.05, how);
			assert!(closed(&r) && euler(&r) == 2 && (volume(&r) / volume(&b) - 1.0).abs() < 0.02, "{how:?} {} {}", volume(&r), euler(&r));
		}
		let r = go(&prim::torus(1.0, 0.3, 48, 24), 0.05, Place::Mean);
		assert!(closed(&r) && euler(&r) == 0);
		// corners survive
		let mut c = prim::cube(2.0);
		c.positions.make_mut().iter_mut().for_each(|p| *p = glam::Quat::from_rotation_y(0.4) * glam::Quat::from_rotation_x(0.7) * *p);
		let r = go(&c, 0.13, Place::Sharp(1.0));
		assert!(closed(&r) && (volume(&r) - 8.0).abs() < 0.02, "{}", volume(&r));
		assert!((volume(&go(&c, 0.13, Place::Mean)) - 8.0).abs() < 0.3);
	}
	#[test]
	fn tangles_stay_manifold() {
		// noise leaves every ambiguous pattern behind
		let mut r = Rng(3);
		let mut two = 0;
		for _ in 0..8 {
			let m = noisy(prim::ico_sphere(1.0, 3), 0.35, r.bits());
			let s = go(&m, 0.11, Place::Mean);
			let mut n = vec![0; s.edges.len()];
			s.corner_edges.iter().for_each(|&e| n[e as usize] += 1);
			assert!(n.iter().all(|x| x % 2 == 0));
			two += n.iter().filter(|x| **x > 2).count();
		}
		assert!(two < 60, "{two}");
	}
}
