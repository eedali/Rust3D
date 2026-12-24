//! Which place of a surface every pixel of its texture shows. Pixels beside the islands belong to the nearest triangle
//! and take the nearest place on it, so paint and bakes run over the edges and no seam is left.
use glam::{Vec2, Vec3};
use parking_lot::Mutex;
use r3d_core::{AttrData, Buf, Mesh, attr};
use r3d_geom::bvh::closest_on_triangle;
use r3d_geom::normals;
use rayon::prelude::*;
use std::sync::Arc;

pub const NONE: u32 = u32::MAX;
/// Side of the squares work is divided into.
pub const SIDE: usize = 64;

pub struct Texels {
	pub w: usize,
	pub h: usize,
	/// triangle of every pixel, first row on top
	pub tri: Vec<u32>,
	/// corners of the triangles in the picture, in pixels
	pub uv: Vec<[Vec2; 3]>,
	pub pos: Vec<[Vec3; 3]>,
	pub nrm: Vec<[Vec3; 3]>,
	/// corners of the mesh, face
	pub corners: Vec<[u32; 3]>,
	pub faces: Vec<u32>,
	/// box in space of what every square shows
	pub boxes: Vec<(Vec3, Vec3)>,
	/// first own pixels, before the margin
	pub covered: usize,
}
/// Weights of the corners at a place, held inside the triangle.
#[inline]
pub fn weights(t: &[Vec2; 3], q: Vec2) -> Vec3 {
	let (a, b, c) = (t[0], t[1] - t[0], t[2] - t[0]);
	let d = b.perp_dot(c);
	let e = q - a;
	if d.abs() > 1e-12 {
		let (v, w) = (e.perp_dot(c) / d, b.perp_dot(e) / d);
		if v >= 0.0 && w >= 0.0 && v + w <= 1.0 {
			return Vec3::new(1.0 - v - w, v, w);
		}
	}
	closest_on_triangle(q.extend(0.0), t.map(|p| p.extend(0.0))).1
}
fn blend(p: &[Vec3; 3], w: Vec3) -> Vec3 {
	p[0] * w.x + p[1] * w.y + p[2] * w.z
}
impl Texels {
	/// `tile`: the UDIM square (0, 0 for an ordinary texture). `faces`: only these.
	pub fn new(m: &Mesh, pos: &[Vec3], uvs: &[Vec2], w: usize, h: usize, margin: usize, tile: (i32, i32), faces: Option<&(dyn Fn(u32) -> bool + Sync)>) -> Texels {
		let (tc, tf) = m.tris();
		let keep: Vec<usize> = (0..tc.len()).filter(|t| faces.is_none_or(|f| f(tf[*t]))).collect();
		let size = Vec2::new(w as f32, h as f32);
		let off = Vec2::new(tile.0 as f32, tile.1 as f32);
		let uv: Vec<[Vec2; 3]> = keep.par_iter().with_min_len(4096).map(|t| tc[*t].map(|c| { let q = uvs[c as usize] - off; Vec2::new(q.x, 1.0 - q.y) * size })).collect();
		let cn = normals::corner_normals(m);
		let flat = |t: [u32; 3]| { let [a, b, c] = t.map(|c| pos[m.corner_verts[c as usize] as usize]); [(b - a).cross(c - a).normalize_or(Vec3::Z); 3] };
		let nrm: Vec<[Vec3; 3]> = keep.par_iter().with_min_len(4096).map(|t| cn.as_ref().map_or_else(|| flat(tc[*t]), |n| tc[*t].map(|c| n[c as usize]))).collect();
		let p3: Vec<[Vec3; 3]> = keep.par_iter().with_min_len(4096).map(|t| tc[*t].map(|c| pos[m.corner_verts[c as usize] as usize])).collect();
		// ---- pixels whose middle lies in a triangle
		let mut tri = vec![NONE; w * h];
		let bands = h.div_ceil(SIDE);
		let mut lists: Vec<Vec<u32>> = vec![Vec::new(); bands];
		for (i, t) in uv.iter().enumerate() {
			let (lo, hi) = (t[0].y.min(t[1].y).min(t[2].y), t[0].y.max(t[1].y).max(t[2].y));
			if hi < 0.0 || lo > size.y || !(hi - lo).is_finite() {
				continue;
			}
			for b in (lo.max(0.0) as usize / SIDE)..=(hi.min(size.y - 1.0).max(0.0) as usize / SIDE) {
				lists[b].push(i as u32);
			}
		}
		tri.par_chunks_mut(w * SIDE).zip(&lists).enumerate().for_each(|(b, (out, l))| {
			let y0 = b * SIDE;
			let rows = out.len() / w;
			for &i in l {
				let t = &uv[i as usize];
				let (lo, hi) = (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
				let d = (t[1] - t[0]).perp_dot(t[2] - t[0]);
				if d == 0.0 {
					continue;
				}
				for y in ((lo.y - 0.5).ceil().max(y0 as f32) as usize)..=((hi.y - 0.5).floor().min((y0 + rows) as f32 - 1.0).max(-1.0) as isize).max(-1) as usize {
					if y >= y0 + rows {
						break;
					}
					// the part of the row between the edges
					let q = y as f32 + 0.5;
					let (mut a, mut b) = (lo.x, hi.x);
					for k in 0..3 {
						let (p, e) = (t[k], t[(k + 1) % 3] - t[k]);
						let s = e.y * d.signum();
						// inside: e x (x - p) has the sign of d
						if s == 0.0 {
							if e.x * d.signum() * (q - p.y) < 0.0 {
								b = a - 1.0;
							}
							continue;
						}
						let x = p.x + (q - p.y) * e.x / e.y;
						if s > 0.0 { b = b.min(x) } else { a = a.max(x) }
					}
					let (x0, x1) = ((a - 0.5).ceil().max(0.0) as usize, (b - 0.5).floor().min(w as f32 - 1.0));
					if x1 < 0.0 {
						continue;
					}
					for x in x0..=x1 as usize {
						let o = &mut out[x + (y - y0) * w];
						if *o == NONE {
							*o = i;
						}
					}
				}
			}
		});
		let covered = tri.par_iter().filter(|t| **t != NONE).count();
		grow(&mut tri, &uv, w, h, margin);
		let (cols, rows) = (w.div_ceil(SIDE), h.div_ceil(SIDE));
		let mut out = Texels { w, h, tri, uv, pos: p3, nrm, corners: keep.iter().map(|t| tc[*t]).collect(), faces: keep.iter().map(|t| tf[*t]).collect(), boxes: Vec::new(), covered };
		out.boxes = (0..cols * rows)
			.into_par_iter()
			.map(|k| {
				let mut b = (Vec3::MAX, Vec3::MIN);
				let mut last = NONE;
				out.each(k, |_, t, x, y| {
					// corners of the triangle when it is small, else the place itself
					let u = &out.uv[t as usize];
					let small = (u[0].max(u[1]).max(u[2]) - u[0].min(u[1]).min(u[2])).max_element() < 24.0;
					if small && t == last {
						return;
					}
					last = t;
					if small {
						out.pos[t as usize].iter().for_each(|p| b = (b.0.min(*p), b.1.max(*p)));
					} else {
						let p = out.place(t, x, y).0;
						b = (b.0.min(p), b.1.max(p));
					}
				});
				b
			})
			.collect();
		out
	}
	pub fn cols(&self) -> usize {
		self.w.div_ceil(SIDE)
	}
	/// Pixels of a square that show something: number in the square, triangle, x, y.
	#[inline]
	pub fn each(&self, square: usize, mut f: impl FnMut(usize, u32, usize, usize)) {
		let (x0, y0) = (square % self.cols() * SIDE, square / self.cols() * SIDE);
		for y in y0..(y0 + SIDE).min(self.h) {
			for x in x0..(x0 + SIDE).min(self.w) {
				let t = self.tri[x + y * self.w];
				if t != NONE {
					f(x - x0 + (y - y0) * SIDE, t, x, y);
				}
			}
		}
	}
	#[inline]
	pub fn weights_at(&self, t: u32, x: usize, y: usize) -> Vec3 {
		weights(&self.uv[t as usize], Vec2::new(x as f32 + 0.5, y as f32 + 0.5))
	}
	/// Place and normal of a pixel.
	#[inline]
	pub fn place(&self, t: u32, x: usize, y: usize) -> (Vec3, Vec3) {
		let w = self.weights_at(t, x, y);
		(blend(&self.pos[t as usize], w), blend(&self.nrm[t as usize], w).normalize_or(Vec3::Z))
	}
	/// Width of a pixel on the surface, about.
	pub fn pixel_size(&self) -> f32 {
		let (mut a, mut b) = (0.0f64, 0.0f64);
		for (u, p) in self.uv.iter().zip(&self.pos) {
			a += (u[1] - u[0]).perp_dot(u[2] - u[0]).abs() as f64;
			b += (p[1] - p[0]).cross(p[2] - p[0]).length() as f64;
		}
		if a > 0.0 { (b / a).sqrt() as f32 } else { 0.0 }
	}
}
/// Give pixels beside covered ones the nearest triangle, ring by ring.
fn grow(tri: &mut [u32], uv: &[[Vec2; 3]], w: usize, h: usize, margin: usize) {
	let near = |tri: &[u32], i: usize| {
		let (x, y) = (i % w, i / w);
		let q = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
		let mut best = (f32::MAX, NONE);
		for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
			let (a, b) = (x as i32 + dx, y as i32 + dy);
			if a < 0 || b < 0 || a >= w as i32 || b >= h as i32 {
				continue;
			}
			let t = tri[a as usize + b as usize * w];
			if t == NONE || t == best.1 {
				continue;
			}
			let p = weights(&uv[t as usize], q);
			let u = &uv[t as usize];
			let d = (u[0] * p.x + u[1] * p.y + u[2] * p.z).distance_squared(q);
			if d < best.0 {
				best = (d, t);
			}
		}
		best.1
	};
	let mut edge: Vec<u32> = Vec::new();
	for k in 0..margin {
		let found: Vec<(u32, u32)> = if k == 0 {
			let t = &*tri;
			(0..w * h).into_par_iter().with_min_len(1 << 16).filter(|i| t[*i] == NONE).filter_map(|i| Some((i as u32, near(t, i))).filter(|x| x.1 != NONE)).collect()
		} else {
			let mut l: Vec<u32> = edge
				.iter()
				.flat_map(|i| {
					let (x, y) = (*i as usize % w, *i as usize / w);
					[(-1i32, 0i32), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)].into_iter().filter_map(move |(dx, dy)| {
						let (a, b) = (x as i32 + dx, y as i32 + dy);
						(a >= 0 && b >= 0 && a < w as i32 && b < h as i32).then(|| a as u32 + b as u32 * w as u32)
					})
				})
				.filter(|i| tri[*i as usize] == NONE)
				.collect();
			l.par_sort_unstable();
			l.dedup();
			let t = &*tri;
			l.into_par_iter().with_min_len(1024).filter_map(|i| Some((i, near(t, i as usize))).filter(|x| x.1 != NONE)).collect()
		};
		if found.is_empty() {
			break;
		}
		found.iter().for_each(|(i, t)| tri[*i as usize] = *t);
		edge = found.into_iter().map(|x| x.0).collect();
	}
}

/// What a map was made from; equal arrays mean that it still fits.
#[derive(Clone, PartialEq)]
struct Made {
	pos: Buf<Vec3>,
	cv: Buf<u32>,
	uv: Buf<Vec2>,
	/// material per face, and the ones that count
	slots: (usize, Option<Vec<usize>>),
	hidden: usize,
	size: (usize, usize, usize),
	tile: (i32, i32),
}
static MADE: Mutex<Vec<(Made, Arc<Texels>)>> = Mutex::new(Vec::new());
/// The UV map of that name, or the active one.
pub fn uv_map<'a>(m: &'a Mesh, name: &str) -> Option<&'a Buf<Vec2>> {
	let b = if name.is_empty() { m.uvs() } else { m.vec2s(name) }?;
	(b.len() == m.corners()).then_some(b)
}
/// The map of a mesh, kept for the next stroke. `slots`: only faces with these materials.
pub fn of(m: &Mesh, uv: &Buf<Vec2>, w: usize, h: usize, margin: usize, tile: (i32, i32), slots: Option<&[usize]>) -> Arc<Texels> {
	let key = |n: &str| m.attrs.get(n).map_or(0, |a| a.data.key());
	let made = Made { pos: m.positions.clone(), cv: m.corner_verts.clone(), uv: uv.clone(), slots: (key(attr::MATERIAL), slots.map(|s| s.to_vec())), hidden: key(attr::HIDE_FACE), size: (w, h, margin), tile };
	let same = |a: &Made| a.pos.same(&made.pos) && a.cv.same(&made.cv) && a.uv.same(&made.uv) && a.slots == made.slots && (a.hidden, a.size, a.tile) == (made.hidden, made.size, made.tile);
	if let Some(x) = MADE.lock().iter().find(|x| same(&x.0)) {
		return x.1.clone();
	}
	let hidden = m.bools(attr::HIDE_FACE).filter(|h| h.contains(&1));
	let pick = |f: u32| slots.is_none_or(|s| s.contains(&m.material_of(f as usize))) && hidden.is_none_or(|h| h[f as usize] == 0);
	let t = Arc::new(Texels::new(m, &m.positions, uv, w, h, margin, tile, Some(&pick)));
	let mut l = MADE.lock();
	l.insert(0, (made, t.clone()));
	// large ones take a quarter of a gigabyte; the newest always stays
	let mut sum = 0;
	l.retain(|x| { let first = sum == 0; sum += x.1.w * x.1.h; first || sum <= 3 * 4096 * 4096 });
	t
}
/// An attribute of the mesh between three corners of a face.
pub fn attribute(m: &Mesh, name: &str, c: [u32; 3], face: u32, w: Vec3) -> Option<glam::Vec4> {
	let a = m.attrs.get(name)?;
	let at = |i: usize| match a.domain {
		r3d_core::Domain::Vertex => a.data.get4(m.corner_verts[c[i] as usize] as usize),
		r3d_core::Domain::Corner => a.data.get4(c[i] as usize),
		r3d_core::Domain::Face => a.data.get4(face as usize),
		r3d_core::Domain::Edge => a.data.get4(m.corner_edges[c[i] as usize] as usize),
	};
	Some(if matches!(a.data, AttrData::I32(_) | AttrData::Bool(_)) || a.domain == r3d_core::Domain::Face { at(0) } else { at(0) * w.x + at(1) * w.y + at(2) * w.z })
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::testing::*;
	use r3d_core::Domain;
	use r3d_geom::prim;

	#[test]
	fn pixels_know_their_place() {
		// a sheet over the middle of the texture
		let mut m = prim::grid(2.0, 4, 4);
		let uv: Vec<Vec2> = m.corner_verts.iter().map(|v| m.positions[*v as usize].truncate() * 0.3 + 0.5).collect();
		m.set_attr("UVMap", Domain::Corner, AttrData::Vec2(uv.into()));
		let t = of(&m, m.uvs().unwrap(), 200, 100, 4, (0, 0), None);
		assert!((t.covered as f32 / 20000.0 - 0.36).abs() < 0.01, "{}", t.covered);
		let mut n = 0;
		for k in 0..t.boxes.len() {
			t.each(k, |_, f, x, y| {
				let (p, up) = t.place(f, x, y);
				let q = Vec2::new((x as f32 + 0.5) / 200.0, 1.0 - (y as f32 + 0.5) / 100.0);
				let want = ((q - 0.5) / 0.3).clamp(Vec2::NEG_ONE, Vec2::ONE);
				assert!(p.truncate().distance(want) < 1e-4 && up.z > 0.99, "{p} {want}");
				assert!((p.cmpge(t.boxes[k].0 - 1e-5) & p.cmple(t.boxes[k].1 + 1e-5)).all());
				n += 1;
			});
		}
		// 120 x 60 pixels and four more on every side
		assert_eq!((t.covered, n), (120 * 60, 128 * 68));
		assert!(Arc::ptr_eq(&t, &of(&m, m.uvs().unwrap(), 200, 100, 4, (0, 0), None)));
		assert!((t.pixel_size() - (2.0f32 / 120.0 * 2.0 / 60.0).sqrt()).abs() < 1e-4);
	}
	#[test]
	#[ignore]
	fn speed() {
		let mut m = ball(8);
		let uv: Vec<Vec2> = m.corner_verts.iter().map(|v| { let p = m.positions[*v as usize]; Vec2::new(p.x, p.y) * 0.24 + if p.z > 0.0 { Vec2::new(0.25, 0.5) } else { Vec2::new(0.75, 0.5) } }).collect();
		m.set_attr("UVMap", Domain::Corner, AttrData::Vec2(uv.into()));
		let t = std::time::Instant::now();
		let x = of(&m, m.uvs().unwrap(), 4096, 4096, 8, (0, 0), None);
		println!("map of 4096 x 4096 for {} triangles: {:.0} ms", x.uv.len(), t.elapsed().as_secs_f64() * 1e3);
	}
}
