//! Pixels in the forms they are kept in, and pictures that change in parts.
use super::texels::SIDE;
use glam::Vec4;
use parking_lot::Mutex;
use r3d_core::{Buf, Image, Pixels, Tiles, buf};
use rayon::prelude::*;

pub const AREA: usize = SIDE * SIDE;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
	/// four bytes
	Color,
	/// four floats
	Float,
	/// 16 bit number, 16 bit alpha
	Number,
	/// one byte
	Mask,
}
impl Format {
	pub fn bytes(self) -> usize {
		match self {
			Format::Color | Format::Number => 4,
			Format::Float => 16,
			Format::Mask => 1,
		}
	}
	#[inline]
	pub fn read(self, b: &[u8], i: usize) -> Vec4 {
		match self {
			Format::Color => {
				let c = &b[i * 4..i * 4 + 4];
				Vec4::new(c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32) * (1.0 / 255.0)
			}
			Format::Float => {
				let c = &b[i * 16..i * 16 + 16];
				let f = |k: usize| f32::from_le_bytes([c[k], c[k + 1], c[k + 2], c[k + 3]]);
				Vec4::new(f(0), f(4), f(8), f(12))
			}
			Format::Number => {
				let c = &b[i * 4..i * 4 + 4];
				let (v, a) = (u16::from_le_bytes([c[0], c[1]]) as f32 / 65535.0, u16::from_le_bytes([c[2], c[3]]) as f32 / 65535.0);
				Vec4::new(v, v, v, a)
			}
			Format::Mask => {
				let v = b[i] as f32 / 255.0;
				Vec4::new(v, v, v, 1.0)
			}
		}
	}
	#[inline]
	pub fn write(self, b: &mut [u8], i: usize, v: Vec4) {
		match self {
			Format::Color => {
				let c = v.clamp(Vec4::ZERO, Vec4::ONE) * 255.0 + 0.5;
				b[i * 4..i * 4 + 4].copy_from_slice(&[c.x as u8, c.y as u8, c.z as u8, c.w as u8]);
			}
			Format::Float => v.to_array().iter().zip(b[i * 16..i * 16 + 16].as_chunks_mut::<4>().0).for_each(|(x, o)| *o = x.to_le_bytes()),
			Format::Number => {
				let q = |x: f32| ((x.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16).to_le_bytes();
				let (x, a) = (q(v.x), q(v.w));
				b[i * 4..i * 4 + 4].copy_from_slice(&[x[0], x[1], a[0], a[1]]);
			}
			Format::Mask => b[i] = (v.x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
		}
	}
}

/// Where pixels come from.
#[derive(Clone)]
pub enum Source {
	Picture(Pixels, usize, usize),
	/// squares, columns of squares, what is where nothing was painted
	Tiles(Tiles, Vec4),
}
fn bytes(p: &Pixels) -> &[u8] {
	match p {
		Pixels::U8(b) => b,
		Pixels::F32(b) => bytemuck::cast_slice(b),
		Pixels::None => &[],
	}
}
impl Source {
	pub fn picture(i: &Image) -> Option<(Source, Format)> {
		let (w, h) = (i.width.max(0) as usize, i.height.max(0) as usize);
		let f = if matches!(i.pixels, Pixels::F32(_)) { Format::Float } else { Format::Color };
		(w * h > 0 && bytes(&i.pixels).len() == w * h * f.bytes()).then(|| (Source::Picture(i.pixels.clone(), w, h), f))
	}
	#[inline]
	pub fn at(&self, f: Format, x: usize, y: usize) -> Vec4 {
		match self {
			Source::Picture(p, w, _) => f.read(bytes(p), x + y * w),
			Source::Tiles(t, empty) => t.0.get(&Tiles::key((x / SIDE) as u32, (y / SIDE) as u32)).map_or(*empty, |b| f.read(b, x % SIDE + y % SIDE * SIDE)),
		}
	}
	/// A whole square; what lies outside of the picture is zero.
	pub fn load(&self, f: Format, cx: usize, cy: usize, out: &mut [Vec4]) {
		match self {
			Source::Picture(p, w, h) => {
				let b = bytes(p);
				out.fill(Vec4::ZERO);
				for y in 0..SIDE.min(h - cy * SIDE) {
					let at = cx * SIDE + (cy * SIDE + y) * w;
					for x in 0..SIDE.min(w - cx * SIDE) {
						out[x + y * SIDE] = f.read(b, at + x);
					}
				}
			}
			Source::Tiles(t, empty) => match t.0.get(&Tiles::key(cx as u32, cy as u32)) {
				Some(b) => out.iter_mut().enumerate().for_each(|(i, o)| *o = f.read(b, i)),
				None => out.fill(*empty),
			},
		}
	}
}
/// Bytes of a square.
pub fn pack(f: Format, px: &[Vec4]) -> Vec<u8> {
	let mut b = vec![0; px.len() * f.bytes()];
	px.iter().enumerate().for_each(|(i, v)| f.write(&mut b, i, *v));
	b
}

/// Copies of one picture that take turns: one is shown while the next one is written.
struct Turn {
	now: Pixels,
	/// older copies, and the squares in which they differ from the newest
	old: Vec<(Pixels, Vec<u64>)>,
}
static TURNS: Mutex<Vec<Turn>> = Mutex::new(Vec::new());
fn same(a: &Pixels, b: &Pixels) -> bool {
	match (a, b) {
		(Pixels::U8(a), Pixels::U8(b)) => a.same(b),
		(Pixels::F32(a), Pixels::F32(b)) => a.same(b),
		_ => false,
	}
}
fn key(p: &Pixels) -> usize {
	match p {
		Pixels::U8(b) => b.key(),
		Pixels::F32(b) => b.key(),
		Pixels::None => 0,
	}
}
fn own(p: &mut Pixels) -> Option<&mut [u8]> {
	match p {
		Pixels::U8(b) => b.own().map(|v| v.as_mut_slice()),
		Pixels::F32(b) => b.own().map(|v| bytemuck::cast_slice_mut(v.as_mut_slice())),
		Pixels::None => None,
	}
}
/// The picture with some squares replaced. The old one stays as it is for whoever holds it.
pub fn update(px: &Pixels, w: usize, h: usize, squares: &[(usize, Vec<u8>)]) -> Pixels {
	let cols = w.div_ceil(SIDE);
	let size = bytes(px).len() / (w * h).max(1);
	if squares.is_empty() || size == 0 {
		return px.clone();
	}
	let mut turns = TURNS.lock();
	let mut turn = turns.iter().position(|t| same(&t.now, px)).map(|i| turns.remove(i)).unwrap_or(Turn { now: px.clone(), old: Vec::new() });
	drop(turns);
	let words = (cols * h.div_ceil(SIDE)).div_ceil(64);
	let free = turn.old.iter_mut().position(|(p, _)| own(p).is_some());
	let (mut next, stale) = match free.map(|i| turn.old.remove(i)) {
		Some((p, s)) => (p, Some(s)),
		None => match px {
			Pixels::U8(b) => (Pixels::U8(copy(b)), None),
			Pixels::F32(b) => (Pixels::F32(copy(b)), None),
			Pixels::None => return Pixels::None,
		},
	};
	let from = bytes(&turn.now);
	let row = w * size;
	let mut bands: Vec<Vec<usize>> = vec![Vec::new(); h.div_ceil(SIDE)];
	squares.iter().enumerate().for_each(|(i, s)| bands[s.0 / cols].push(i));
	own(&mut next).unwrap().par_chunks_mut(row * SIDE).zip(&bands).enumerate().for_each(|(b, (out, l))| {
		let rows = out.len() / row;
		if let Some(s) = &stale {
			for x in 0..cols {
				let k = x + b * cols;
				if s[k / 64] >> (k % 64) & 1 == 1 {
					let (a, n) = (x * SIDE * size, SIDE.min(w - x * SIDE) * size);
					for y in 0..rows {
						let at = (b * SIDE + y) * row + a;
						out[y * row + a..y * row + a + n].copy_from_slice(&from[at..at + n]);
					}
				}
			}
		}
		for i in l {
			let (k, new) = &squares[*i];
			let x = k % cols;
			let (a, n) = (x * SIDE * size, SIDE.min(w - x * SIDE) * size);
			for y in 0..rows {
				out[y * row + a..y * row + a + n].copy_from_slice(&new[y * SIDE * size..y * SIDE * size + n]);
			}
		}
	});
	buf::painted(key(&turn.now), key(&next), squares.iter().map(|(k, _)| { let (x, y) = (k % cols * SIDE, k / cols * SIDE); [x as u32, y as u32, SIDE.min(w - x) as u32, SIDE.min(h - y) as u32] }).collect());
	let mut mark = vec![0u64; words];
	squares.iter().for_each(|s| mark[s.0 / 64] |= 1 << (s.0 % 64));
	turn.old.iter_mut().for_each(|o| o.1.iter_mut().zip(&mark).for_each(|(a, b)| *a |= b));
	turn.old.push((std::mem::replace(&mut turn.now, next.clone()), mark));
	// the document, the picture on the card, one to write
	if turn.old.len() > 3 {
		buf::forget(key(&turn.old.remove(0).0));
	}
	let mut turns = TURNS.lock();
	turns.push(turn);
	if turns.len() > 8 {
		drop(turns.remove(0));
	}
	next
}
impl Drop for Turn {
	fn drop(&mut self) {
		self.old.iter().map(|o| &o.0).chain([&self.now]).for_each(|p| buf::forget(key(p)));
	}
}
fn copy<T: Copy + Send + Sync + Default>(b: &Buf<T>) -> Buf<T> {
	let mut v = vec![T::default(); b.len()];
	v.par_chunks_mut(1 << 20).zip(b.par_chunks(1 << 20)).for_each(|(a, b)| a.copy_from_slice(b));
	v.into()
}
/// A stroke is over: give most of the memory back.
pub fn rest() {
	let mut l = TURNS.lock();
	let n = l.len();
	for (i, t) in l.iter_mut().enumerate() {
		let keep = if n - i <= 6 { 1 } else { 0 };
		while t.old.len() > keep {
			buf::forget(key(&t.old.remove(0).0));
		}
	}
	l.retain(|t| !t.old.is_empty());
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::testing::Rng;
	#[test]
	fn pictures_take_turns() {
		let (w, h) = (200, 130);
		let mut want: Vec<u8> = (0..w * h * 4).map(|i| (i % 251) as u8).collect();
		let mut px = Pixels::U8(want.clone().into());
		let mut r = Rng(9);
		let mut seen = std::collections::BTreeSet::new();
		for k in 0..40u8 {
			let l: Vec<(usize, Vec<u8>)> = (0..12).filter(|_| r.f() < 0.3).map(|s| (s, vec![k; AREA * 4])).collect();
			for (s, _) in &l {
				for y in 0..SIDE {
					for x in 0..SIDE {
						let (x, y) = (s % 4 * SIDE + x, s / 4 * SIDE + y);
						if x < w && y < h {
							want[(x + y * w) * 4..(x + y * w) * 4 + 4].fill(k);
						}
					}
				}
			}
			let old = px.clone();
			let before = bytes(&old).to_vec();
			px = update(&px, w, h, &l);
			assert!(bytes(&px) == want, "round {k}");
			assert!(bytes(&old) == before, "the old picture stays");
			if !l.is_empty() {
				assert_eq!(buf::painted_since(key(&old), key(&px)).unwrap().len(), l.len());
			}
			seen.insert(key(&px));
		}
		assert!(seen.len() < 8, "arrays are used again: {}", seen.len());
	}
	#[test]
	fn formats_keep_what_they_get() {
		for f in [Format::Color, Format::Float, Format::Number, Format::Mask] {
			let mut b = vec![0; 3 * f.bytes()];
			let v = Vec4::new(0.2, 0.2, 0.2, 1.0);
			f.write(&mut b, 1, v);
			assert!(f.read(&b, 1).abs_diff_eq(v, 1e-6) && f.read(&b, 0).x == 0.0 && f.read(&b, 2).x == 0.0, "{f:?}");
		}
	}
}
