//! Meshes and pictures of the viewport on the graphics card. When a mesh is only a changed version of one that is
//! there already, the parts that differ are written over it: a brush stroke on a million triangles sends kilobytes.
use super::Renderer;
use anyhow::Result;
use glam::Vec4;
use r3d_core::{AttrData, Buf, ColorSpace, Domain, Id, Image, Mesh, Pixels, attr};
use r3d_geom::TriMesh;
use r3d_geom::tri::Normals;
use crate::skin::{Skinner, Task, looks};
use rayon::prelude::*;
use rustc_hash::FxHashSet;
use std::ops::Range;
use std::sync::Arc;

use crate::heap::Block;

pub struct Packed {
	block: Block,
	/// room for vertices and triangles
	room: (u32, u32),
	pub idx: u32,
	pub pos: u32,
	pub nrm: u32,
	/// normals per vertex instead of per corner
	pub soft: bool,
	pub slots: u32,
	mesh: Arc<TriMesh>,
	pub used: u64,
}
/// Something per vertex, triangle or edge that only some looks need.
pub struct Extra {
	pub block: Block,
	pub used: u64,
	room: u32,
	from: Vec<AttrData>,
}

impl Packed {
	pub fn block(&self) -> Block {
		self.block
	}
}
const PART: usize = 1024;
/// Where `b` differs from `a`.
pub fn changes<T: PartialEq + Sync>(a: &[T], b: &[T]) -> Vec<Range<usize>> {
	let n = a.len().min(b.len());
	let mut l: Vec<Range<usize>> = Vec::new();
	if a.as_ptr() != b.as_ptr() {
		let d: Vec<usize> = a[..n].par_chunks(PART).zip(b[..n].par_chunks(PART)).enumerate().with_min_len(32).filter(|(_, (x, y))| x != y).map(|x| x.0).collect();
		for k in d {
			let r = k * PART..((k + 1) * PART).min(n);
			match l.last_mut() {
				Some(o) if o.end == r.start => o.end = r.end,
				_ => l.push(r),
			}
		}
	}
	if b.len() > n {
		l.push(n..b.len());
	}
	l
}
fn data_changes(a: &AttrData, b: &AttrData) -> Option<Vec<Range<usize>>> {
	Some(match (a, b) {
		(AttrData::Bool(a), AttrData::Bool(b)) => changes(a, b),
		(AttrData::I32(a), AttrData::I32(b)) => changes(a, b),
		(AttrData::F32(a), AttrData::F32(b)) => changes(a, b),
		(AttrData::Vec2(a), AttrData::Vec2(b)) => changes(a, b),
		(AttrData::Vec3(a), AttrData::Vec3(b)) => changes(a, b),
		(AttrData::Vec4(a), AttrData::Vec4(b)) => changes(a, b),
		_ => return None,
	})
}
fn words<T: bytemuck::Pod>(v: &[T]) -> &[u32] {
	bytemuck::cast_slice(v)
}
/// First triangle of a face: a face with n corners has n - 2 of them.
fn first_tri(m: &Mesh, f: usize) -> usize {
	m.face_offsets[f] as usize - 2 * f
}
fn face_tris(m: &Mesh, r: &Range<usize>) -> Range<usize> {
	first_tri(m, r.start)..first_tri(m, r.end)
}
/// Triangles of the faces that own some corners.
fn corner_tris(m: &Mesh, r: &Range<usize>) -> Range<usize> {
	let a = m.face_offsets.partition_point(|o| *o as usize <= r.start) - 1;
	let b = m.face_offsets.partition_point(|o| (*o as usize) < r.end);
	face_tris(m, &(a..b))
}

impl Renderer {
	fn room(&mut self, words: u32) -> Result<Block> {
		if self.heap.tight(words) {
			self.forget(2);
		}
		self.heap.alloc(&self.gpu, words)
	}
	pub(super) fn upload(&mut self, m: &Arc<TriMesh>, busy: &FxHashSet<u64>) -> Result<(u32, u32, u32, u32, bool)> {
		if !self.meshes.contains_key(&m.key) {
			let old = self.meshes.iter().find(|(k, p)| p.mesh.kin == m.kin && !busy.contains(k)).map(|x| *x.0);
			let old = old.and_then(|k| {
				let l: Vec<u64> = self.extra.keys().filter(|x| x.0 == k).map(|x| x.1).collect();
				for kind in l {
					let e = self.extra.remove(&(k, kind)).unwrap();
					self.extra.insert((m.key, kind), e);
				}
				self.meshes.remove(&k)
			});
			let p = self.pack(m, old)?;
			self.meshes.insert(m.key, p);
		}
		let p = self.meshes.get_mut(&m.key).unwrap();
		p.used = self.tick;
		Ok((p.idx, p.pos, p.nrm, p.slots, p.soft))
	}
	fn pack(&mut self, m: &Arc<TriMesh>, old: Option<Packed>) -> Result<Packed> {
		let (nv, nt) = (m.verts() as u32, m.indices.len() as u32);
		let (smooth, soft) = looks(m);
		let card = Skinner::takes(&self.gpu, m);
		if let Some(mut p) = old {
			let same = p.room.0 >= nv && p.room.1 >= nt && p.soft == soft && (p.nrm != 0) == smooth && (p.slots != 0) == !m.slots.is_empty();
			if same {
				let o = std::mem::replace(&mut p.mesh, m.clone());
				let mut put = |at: u32, k: u32, l: Vec<Range<usize>>, w: &[u32]| {
					for r in l {
						self.sent += (r.len() * k as usize) as u64;
						self.heap.write(&self.gpu, at + r.start as u32 * k, &w[r.start * k as usize..r.end * k as usize]);
					}
				};
				if card {
					self.tasks.push(Task { mesh: m.clone(), pos: p.pos, nrm: p.nrm, idx: p.idx, soft });
				} else if o.skin.is_some() {
					put(p.pos, 3, std::iter::once(0..nv as usize).collect(), words(&m.positions));
				} else {
					put(p.pos, 3, changes(&o.positions, &m.positions), words(&m.positions));
				}
				put(p.idx, 3, changes(&o.indices, &m.indices), words(&m.indices));
				match (o.skin.is_some(), if card { &None } else { &*m.normals }) {
					(true, Some(Normals::Vertex(b))) => put(p.nrm, 1, std::iter::once(0..b.len()).collect(), b),
					(true, Some(Normals::Corner(b))) => put(p.nrm, 3, std::iter::once(0..b.len()).collect(), b.as_flattened()),
					(false, Some(b)) => match (&*o.normals, b) {
						(Some(Normals::Vertex(a)), Normals::Vertex(b)) => put(p.nrm, 1, changes(a, b), b),
						(Some(Normals::Corner(a)), Normals::Corner(b)) => put(p.nrm, 3, changes(a, b), b.as_flattened()),
						_ => {}
					},
					_ => {}
				}
				put(p.slots, 1, changes(&o.slots, &m.slots), &m.slots);
				return Ok(p);
			}
			self.heap.release(p.block);
			if p.room.0 < nv || p.room.1 < nt {
				// it grows: leave room for more
				return self.fresh(m, (nv + nv / 4, nt + nt / 4));
			}
		}
		self.fresh(m, (nv, nt))
	}
	fn fresh(&mut self, m: &Arc<TriMesh>, room: (u32, u32)) -> Result<Packed> {
		let (cv, ct) = (room.0 as usize, room.1 as usize);
		let (smooth, soft) = looks(m);
		let card = Skinner::takes(&self.gpu, m);
		let mut w: Vec<u32> = Vec::with_capacity(cv * 4 + ct * 7);
		if !card {
			w.extend_from_slice(words(&m.positions));
		}
		w.resize(cv * 3, 0);
		let idx = w.len() as u32;
		w.extend_from_slice(m.indices.as_flattened());
		w.resize(idx as usize + ct * 3, 0);
		let nrm = w.len() as u32;
		match if card { &None } else { &*m.normals } {
			_ if card => w.resize(nrm as usize + if soft { cv } else if smooth { ct * 3 } else { 0 }, 0),
			Some(Normals::Vertex(n)) => {
				w.extend_from_slice(n);
				w.resize(nrm as usize + cv, 0);
			}
			Some(Normals::Corner(n)) => {
				w.extend_from_slice(n.as_flattened());
				w.resize(nrm as usize + ct * 3, 0);
			}
			None => {}
		}
		let slots = w.len() as u32;
		if !m.slots.is_empty() {
			w.extend_from_slice(&m.slots);
			w.resize(slots as usize + ct, 0);
		}
		let block = self.room(w.len() as u32)?;
		self.sent += w.len() as u64;
		self.heap.write(&self.gpu, block.at, &w);
		let on = |yes: bool, o: u32| if yes { o + block.at } else { 0 };
		let nrm = on(smooth, nrm);
		if card {
			self.tasks.push(Task { mesh: m.clone(), pos: block.at, nrm, idx: idx + block.at, soft });
		}
		Ok(Packed { block, room, idx: idx + block.at, pos: block.at, nrm, soft, slots: on(!m.slots.is_empty(), slots), mesh: m.clone(), used: self.tick })
	}
	/// `n` words of some kind that follow from arrays of the mesh. `make` gives the words of a range, `part` the range of
	/// words that depends on a range of the array with that number.
	fn follow(&mut self, m: &TriMesh, kind: u64, n: usize, from: Vec<AttrData>, part: impl Fn(usize, &Range<usize>) -> Range<usize>, make: impl Fn(Range<usize>) -> Vec<u32>) -> Result<u32> {
		if n == 0 {
			return Ok(0);
		}
		let k = (m.key, kind);
		if let Some(e) = self.extra.get_mut(&k) {
			e.used = self.tick;
			let l: Option<Vec<Vec<Range<usize>>>> = (e.room as usize >= n && e.from.len() == from.len()).then(|| e.from.iter().zip(&from).map(|(a, b)| data_changes(a, b)).collect()).flatten();
			if let Some(l) = l {
				e.from = from;
				let at = e.block.at;
				for (i, l) in l.iter().enumerate() {
					for r in l {
						let r = part(i, r);
						let r = r.start.min(n)..r.end.min(n);
						if !r.is_empty() {
							self.sent += r.len() as u64;
							self.heap.write(&self.gpu, at + r.start as u32, &make(r));
						}
					}
				}
				return Ok(at);
			}
			let e = self.extra.remove(&k).unwrap();
			self.heap.release(e.block);
		}
		// a mesh that grows gets room to do so
		let room = if self.meshes.get(&m.key).is_some_and(|p| p.room.1 as usize > m.indices.len()) { n + n / 4 } else { n };
		let block = self.room(room as u32)?;
		self.sent += n as u64;
		self.heap.write(&self.gpu, block.at, &make(0..n));
		self.extra.insert(k, Extra { block, used: self.tick, room: room as u32, from });
		Ok(block.at)
	}
	pub(super) fn edges(&mut self, m: &TriMesh) -> Result<u32> {
		let e = m.src.edges.clone();
		// edges follow the faces: when those stay, so do the edges
		let key: Buf<i32> = if self.extra.get(&(m.key, 0)).is_some_and(|x| x.room as usize == e.len() * 2) { Buf::default() } else { vec![0].into() };
		self.follow(m, 0, e.len() * 2, vec![AttrData::I32(key)], |_, _| 0..e.len() * 2, |r| e.as_flattened()[r].to_vec())
	}
	/// An attribute as colours: where they are, and whether there is one per vertex instead of one per corner.
	pub(super) fn colors(&mut self, m: &TriMesh, name: &str, salt: &str, f: impl Fn(Vec4) -> u32 + Sync) -> Result<(u32, bool)> {
		let kind = 1 + (std::hash::BuildHasher::hash_one(&rustc_hash::FxBuildHasher, (salt, name)) >> 1);
		let Some((a, per)) = m.attr(name) else { return Ok((0, false)) };
		if a.domain == Domain::Vertex {
			let (n, last) = (m.verts(), a.data.len().max(1) - 1);
			return Ok((self.follow(m, kind, n, vec![a.data.clone()], |_, r| r.start * per..r.end * per, |r| r.into_par_iter().with_min_len(4096).map(|i| f(a.data.get4((i / per).min(last)))).collect())?, true));
		}
		let at = |t: usize, k: usize| match a.domain {
			Domain::Corner => m.corners[t][k] as usize,
			Domain::Face => m.faces[t] as usize,
			_ => m.src.corner_edges[m.corners[t][k] as usize] as usize,
		};
		let part = |_: usize, r: &Range<usize>| {
			let t = match a.domain {
				Domain::Corner => corner_tris(&m.src, r),
				Domain::Face => face_tris(&m.src, r),
				_ => 0..m.indices.len(),
			};
			t.start * 3..t.end * 3
		};
		Ok((self.follow(m, kind, m.indices.len() * 3, vec![a.data.clone()], part, |r| r.into_par_iter().with_min_len(4096).map(|i| f(a.data.get4(at(i / 3, i % 3)))).collect())?, false))
	}
	/// Sculpt mask per vertex.
	pub(super) fn mask(&mut self, m: &TriMesh) -> Result<u32> {
		let Some(a) = m.src.floats(attr::MASK).filter(|a| a.len() == m.verts()) else { return Ok(0) };
		self.follow(m, 1, a.len(), vec![AttrData::F32(a.clone())], |_, r| r.clone(), |r| words(&a[r]).to_vec())
	}
	/// Colour of the face set per triangle, and 0xff000000 for a hidden one.
	pub(super) fn cover(&mut self, m: &TriMesh, sets: bool) -> Result<u32> {
		let n = m.src.faces();
		let hide = m.src.bools(attr::HIDE_FACE).filter(|a| a.len() == n && a.iter().any(|h| *h != 0)).cloned();
		let sets = m.src.ints(attr::FACE_SET).filter(|a| sets && a.len() == n).cloned();
		if hide.is_none() && sets.is_none() {
			return Ok(0);
		}
		let from = vec![AttrData::Bool(hide.clone().unwrap_or_default()), AttrData::I32(sets.clone().unwrap_or_default())];
		self.follow(m, 2, m.indices.len(), from, |_, r| face_tris(&m.src, &(r.start.min(n)..r.end.min(n))), |r| {
			r.into_par_iter().with_min_len(4096).map(|t| {
				let f = m.faces[t] as usize;
				if hide.as_ref().is_some_and(|h| h[f] != 0) { 0xff00_0000 } else { sets.as_ref().map_or(0x00ff_ffff, |s| set_color(s[f])) }
			}).collect()
		})
	}
	/// Texture coordinates per triangle corner, for looks that show pictures.
	pub(super) fn uvs(&mut self, m: &TriMesh) -> Result<u32> {
		let Some(u) = &m.uvs else { return Ok(0) };
		self.follow(m, 3, u.len() * 6, vec![AttrData::Vec2(m.src.uvs().cloned().unwrap_or_default())], |_, r| { let t = corner_tris(&m.src, r); t.start * 6..t.end * 6 }, |r| words::<glam::Vec2>(u.as_flattened())[r].to_vec())
	}

	// ---- pictures
	/// An image for solid views: place in the memory, width, height, and whether it needs decoding.
	pub(super) fn picture(&mut self, id: Id<Image>, i: &Image) -> Result<Option<[u32; 4]>> {
		let (w, h) = (i.width.max(0) as u32, i.height.max(0) as u32);
		let key = pixels_key(&i.pixels);
		if w == 0 || h == 0 || w > 16384 || h > 16384 || !match &i.pixels { Pixels::U8(b) => b.len() == (w * h * 4) as usize, Pixels::F32(b) => b.len() == (w * h * 4) as usize, Pixels::None => false } {
			return Ok(None);
		}
		let flags = (i.color_space == ColorSpace::Srgb || matches!(i.pixels, Pixels::F32(_))) as u32;
		let sizes = levels(w, h);
		let total: u32 = sizes.iter().map(|s| s.0.div_ceil(TILE) * s.1.div_ceil(TILE) * TILE * TILE).sum();
		if let Some(p) = self.pictures.get_mut(&id.idx) {
			p.used = self.tick;
			if (p.w, p.h) == (w, h) {
				if pixels_key(&p.from) == key {
					return Ok(Some([p.block.at, w, h, flags]));
				}
				let at = p.block.at;
				let rects = r3d_core::buf::painted_since(pixels_key(&p.from), key).unwrap_or_else(|| vec![[0, 0, w, h]]);
				p.from = i.pixels.clone();
				// whole tiles, each once
				let mut tiles: FxHashSet<(u32, u32)> = FxHashSet::default();
				for [x, y, rw, rh] in rects {
					for ty in y / TILE..(y + rh).div_ceil(TILE).min(h.div_ceil(TILE)) {
						for tx in x / TILE..(x + rw).div_ceil(TILE).min(w.div_ceil(TILE)) {
							tiles.insert((tx, ty));
						}
					}
				}
				self.send_tiles(at, i, &sizes, tiles);
				return Ok(Some([at, w, h, flags]));
			}
			let p = self.pictures.remove(&id.idx).unwrap();
			self.heap.release(p.block);
		}
		let block = self.room(total)?;
		self.pictures.insert(id.idx, Picture { block, w, h, from: i.pixels.clone(), used: self.tick, small: Vec::new() });
		let all = (0..h.div_ceil(TILE)).flat_map(|y| (0..w.div_ceil(TILE)).map(move |x| (x, y))).collect();
		self.send_tiles(block.at, i, &sizes, all);
		Ok(Some([block.at, w, h, flags]))
	}
	fn send_tiles(&mut self, at: u32, i: &Image, sizes: &[(u32, u32)], tiles: FxHashSet<(u32, u32)>) {
		let id = self.pictures.iter().find(|p| p.1.block.at == at).map(|p| *p.0).unwrap();
		let mut small = std::mem::take(&mut self.pictures.get_mut(&id).unwrap().small);
		small.resize_with(sizes.len() - 1, Vec::new);
		let pixel: Box<dyn Fn(u32, u32) -> u32 + Sync> = match &i.pixels {
			Pixels::U8(b) => {
				let w: &[[u8; 4]] = bytemuck::cast_slice(b);
				Box::new(move |x, y| u32::from_le_bytes(w[(x + y * sizes[0].0) as usize]))
			}
			Pixels::F32(b) => Box::new(move |x, y| {
				let k = ((x + y * sizes[0].0) * 4) as usize;
				let s = |v: f32| (crate::film::srgb(v.clamp(0.0, 1.0)) * 255.0 + 0.5) as u8;
				u32::from_le_bytes([s(b[k]), s(b[k + 1]), s(b[k + 2]), (b[k + 3].clamp(0.0, 1.0) * 255.0) as u8])
			}),
			Pixels::None => return,
		};
		let mut base = at;
		let mut tiles: Vec<(u32, u32)> = tiles.into_iter().collect();
		for (l, &(w, h)) in sizes.iter().enumerate() {
			let (cols, first) = (w.div_ceil(TILE), l == 0);
			tiles.sort_unstable_by_key(|t| (t.1, t.0));
			tiles.dedup();
			let above = if l > 1 { small[l - 2].clone() } else { Vec::new() };
			let from = if l > 0 { sizes[l - 1] } else { (w, h) };
			let get = |x: u32, y: u32| if l == 1 { pixel(x, y) } else { above[(x + y * from.0) as usize] };
			let made: Vec<Vec<u32>> = tiles
				.par_iter()
				.map(|&(tx, ty)| {
					let mut t = vec![0u32; (TILE * TILE) as usize];
					for y in 0..TILE.min(h - ty * TILE) {
						for x in 0..TILE.min(w - tx * TILE) {
							let (px, py) = (tx * TILE + x, ty * TILE + y);
							t[(x + y * TILE) as usize] = if first { pixel(px, py) } else { mean4([0, 1, 2, 3].map(|k| get((px * 2 + (k & 1)).min(from.0 - 1), (py * 2 + (k >> 1)).min(from.1 - 1)))) };
						}
					}
					t
				})
				.collect();
			if !first {
				small[l - 1].resize((w * h) as usize, 0);
			}
			for (&(tx, ty), t) in tiles.iter().zip(&made) {
				self.sent += t.len() as u64;
				self.heap.write(&self.gpu, base + (tx + ty * cols) * TILE * TILE, t);
				if !first {
					for y in 0..TILE.min(h - ty * TILE) {
						for x in 0..TILE.min(w - tx * TILE) {
							small[l - 1][(tx * TILE + x + (ty * TILE + y) * w) as usize] = t[(x + y * TILE) as usize];
						}
					}
				}
			}
			base += cols * h.div_ceil(TILE) * TILE * TILE;
			tiles.iter_mut().for_each(|t| *t = (t.0 / 2, t.1 / 2));
		}
		self.pictures.get_mut(&id).unwrap().small = small;
	}
}
pub struct Picture {
	pub block: Block,
	w: u32,
	h: u32,
	from: Pixels,
	pub used: u64,
	/// the smaller versions, to change them in parts
	small: Vec<Vec<u32>>,
}
const TILE: u32 = 64;
pub fn pixels_key(p: &Pixels) -> usize {
	match p {
		Pixels::None => 0,
		Pixels::U8(b) => b.key(),
		Pixels::F32(b) => b.key(),
	}
}
/// Sizes of a picture and its smaller versions.
fn levels(w: u32, h: u32) -> Vec<(u32, u32)> {
	let mut l = vec![(w, h)];
	while let Some(&(w, h)) = l.last().filter(|s| s.0 > TILE || s.1 > TILE) {
		l.push(((w / 2).max(1), (h / 2).max(1)));
	}
	l
}
fn mean4(p: [u32; 4]) -> u32 {
	let b = p.map(u32::to_le_bytes);
	u32::from_le_bytes(std::array::from_fn(|k| ((b[0][k] as u32 + b[1][k] as u32 + b[2][k] as u32 + b[3][k] as u32 + 2) / 4) as u8))
}
/// Light colours that are easy to tell apart; the first set stays white.
pub fn set_color(id: i32) -> u32 {
	if id <= 1 {
		return 0x00ff_ffff;
	}
	let h = (id as f32 * 0.618_034).fract() * 6.0;
	let l = 0.62 + 0.38 * ((id as f32 * 0.381_966).fract() - 0.5);
	let c = glam::Vec3::new((h - 3.0).abs() - 1.0, 2.0 - (h - 2.0).abs(), 2.0 - (h - 4.0).abs()).clamp(glam::Vec3::ZERO, glam::Vec3::ONE);
	let c = (glam::Vec3::splat(1.0).lerp(c, 0.55) * (0.75 + l * 0.35)).min(glam::Vec3::ONE) * 255.0;
	c.x as u32 | (c.y as u32) << 8 | (c.z as u32) << 16
}
