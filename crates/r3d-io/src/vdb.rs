//! OpenVDB files: sparse grids of smoke, fire, clouds and distances. Written after "VDB: A Deep Dive" (JangaFX, 2022) for
//! the order of the parts and after measured files for what it leaves out (packed inactive values, blocks, other maps).
//! A tree has a root, nodes of 32^3 and 16^3 places and leaves of 8^3 voxels; z runs fastest. All topology comes first,
//! then the voxels of all leaves in the same order. Here grids are dense, so they are cut to the box that is active.
use anyhow::{Context, Result, bail, ensure};
use glam::{DMat4, DVec3, IVec3, Mat3, UVec3, Vec3};
use half::f16;
use r3d_core::Grid;
use rayon::prelude::*;
use std::io::{Read, Write as _};

const MAGIC: u64 = 0x5644_4220;
const VERSION: u32 = 224;
const ZIP: u32 = 1;
const MASKED: u32 = 2;
const BLOSC: u32 = 4;
/// Cells of one grid before it is read coarser.
pub const MOST: f64 = 3e8;

/// A grid of a file with what the file says about it.
pub struct Layer {
	pub name: String,
	/// "fog volume", "level set", "staggered" or "unknown"
	pub class: String,
	/// value where nothing is stored
	pub back: f32,
	pub grid: Grid,
}

// ---- bytes
struct In<'a> {
	b: &'a [u8],
	at: usize,
}
impl<'a> In<'a> {
	fn take(&mut self, n: usize) -> Result<&'a [u8]> {
		let e = self.at.checked_add(n).filter(|e| *e <= self.b.len()).context("the file ends too early")?;
		let r = &self.b[self.at..e];
		self.at = e;
		Ok(r)
	}
	fn get<const N: usize>(&mut self) -> Result<[u8; N]> {
		Ok(self.take(N)?.try_into().unwrap())
	}
	fn u8(&mut self) -> Result<u8> {
		Ok(self.get::<1>()?[0])
	}
	fn u32(&mut self) -> Result<u32> {
		Ok(u32::from_le_bytes(self.get()?))
	}
	fn i64(&mut self) -> Result<i64> {
		Ok(i64::from_le_bytes(self.get()?))
	}
	fn i3(&mut self) -> Result<IVec3> {
		let v = [self.u32()? as i32, self.u32()? as i32, self.u32()? as i32];
		// numbers near the ends of the range would run over when sizes are added
		ensure!(v.iter().all(|c| c.unsigned_abs() < 1 << 30), "a cell lies impossibly far away");
		Ok(v.into())
	}
	fn d3(&mut self) -> Result<DVec3> {
		let mut f = || -> Result<f64> { Ok(f64::from_le_bytes(self.get()?)) };
		Ok(DVec3::new(f()?, f()?, f()?))
	}
	fn text(&mut self) -> Result<String> {
		let n = self.u32()? as usize;
		Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
	}
}

/// What the numbers of a tree are.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Num {
	Half,
	Float,
	Double,
	Int,
	Long,
	Bool,
}
impl Num {
	fn size(self) -> usize {
		match self {
			Num::Half => 2,
			Num::Float | Num::Int => 4,
			Num::Double | Num::Long => 8,
			Num::Bool => 1,
		}
	}
	fn at(self, b: &[u8]) -> f32 {
		match self {
			Num::Half => f16::from_le_bytes([b[0], b[1]]).to_f32(),
			Num::Float => f32::from_le_bytes(b[..4].try_into().unwrap()),
			Num::Double => f64::from_le_bytes(b[..8].try_into().unwrap()) as f32,
			Num::Int => i32::from_le_bytes(b[..4].try_into().unwrap()) as f32,
			Num::Long => i64::from_le_bytes(b[..8].try_into().unwrap()) as f32,
			Num::Bool => (b[0] != 0) as u8 as f32,
		}
	}
}
type V = [f32; 3];
/// One value as it is stored: a number or three.
#[derive(Clone, Copy)]
struct Form {
	num: Num,
	n: usize,
}
impl Form {
	fn size(self) -> usize {
		self.num.size() * self.n
	}
	fn at(self, b: &[u8]) -> V {
		let s = self.num.size();
		if self.n == 3 { [0, 1, 2].map(|k| self.num.at(&b[k * s..])) } else { [self.num.at(b); 3] }
	}
}

// ---- packed data
fn lz4(mut b: &[u8], out: &mut [u8]) -> Option<()> {
	// blocks of LZ4: token, literals, distance, length (github.com/lz4/lz4/blob/dev/doc/lz4_Block_format.md)
	fn long(b: &mut &[u8], mut n: usize) -> Option<usize> {
		if n == 15 {
			loop {
				let (x, r) = b.split_first()?;
				*b = r;
				n += *x as usize;
				if *x < 255 {
					break;
				}
			}
		}
		Some(n)
	}
	let mut at = 0;
	loop {
		let (token, r) = b.split_first()?;
		b = r;
		let n = long(&mut b, (token >> 4) as usize)?;
		out.get_mut(at..at + n)?.copy_from_slice(b.get(..n)?);
		(at, b) = (at + n, &b[n..]);
		if b.is_empty() {
			return (at == out.len()).then_some(());
		}
		let back = u16::from_le_bytes([*b.first()?, *b.get(1)?]) as usize;
		b = &b[2..];
		let n = long(&mut b, (token & 15) as usize)? + 4;
		if back == 0 || back > at || at + n > out.len() {
			return None;
		}
		for i in at..at + n {
			out[i] = out[i - back];
		}
		at += n;
	}
}
/// Chunks of Blosc 1 (README_CHUNK_FORMAT.rst of c-blosc): blocks, each cut into one stream per byte of a number.
fn blosc(b: &[u8], out: &mut [u8]) -> Result<()> {
	let word = |i: usize| -> Result<usize> { Ok(u32::from_le_bytes(b.get(i..i + 4).context("a packed block ends too early")?.try_into().unwrap()) as usize) };
	let (bytes, block, flags, step) = (word(4)?, word(8)?, b[2], (b[3] as usize).max(1));
	ensure!(bytes == out.len(), "a packed block has another size than its node");
	if bytes == 0 {
		return Ok(());
	}
	if flags & 2 != 0 {
		out.copy_from_slice(b.get(16..16 + bytes).context("a packed block ends too early")?);
		return Ok(());
	}
	ensure!(block > 0, "a packed block is broken");
	let mut plain = vec![0; block.min(bytes)];
	for (i, o) in out.chunks_mut(block).enumerate() {
		let plain = &mut plain[..o.len()];
		let mut at = word(16 + 4 * i)?;
		let split = flags & 0x10 == 0 && step <= 16 && block / step >= 128 && o.len() == block;
		let part = if split { block / step } else { o.len() };
		for p in plain.chunks_mut(part) {
			let n = word(at)?;
			let s = b.get(at + 4..at + 4 + n).context("a packed block ends too early")?;
			at += 4 + n;
			if n == p.len() {
				p.copy_from_slice(s);
				continue;
			}
			let good = match flags >> 5 {
				1 => lz4(s, p).is_some(),
				3 => flate2::read::ZlibDecoder::new(s).read_exact(p).is_ok(),
				4 => zstd::stream::read::Decoder::new(s).is_ok_and(|mut d| d.read_exact(p).is_ok()),
				k => bail!("the file is packed with {}, which cannot be read; save it with zip or blosc (lz4)", if k == 0 { "blosclz" } else { "an unknown method" }),
			};
			ensure!(good, "a packed block is broken");
		}
		let n = plain.len() / step;
		if flags & 1 != 0 && step > 1 {
			for (k, v) in o[..n * step].chunks_mut(step).enumerate() {
				for (j, v) in v.iter_mut().enumerate() {
					*v = plain[j * n + k];
				}
			}
			o[n * step..].copy_from_slice(&plain[n * step..]);
		} else if flags & 4 != 0 {
			// every bit of the numbers has its own run, eight numbers at a time
			let m = n & !7;
			o.fill(0);
			for bit in 0..step * 8 {
				for k in 0..m {
					o[k * step + bit / 8] |= (plain[bit * m / 8 + k / 8] >> (k & 7) & 1) << (bit & 7);
				}
			}
			o[m * step..].copy_from_slice(&plain[m * step..]);
		} else {
			o.copy_from_slice(plain);
		}
	}
	Ok(())
}
/// Raw bytes of `n` values, packed or not.
fn unpack(b: &[u8], flags: u32, bytes: usize) -> Result<Vec<u8>> {
	let mut s = In { b, at: 0 };
	if flags & (ZIP | BLOSC) == 0 {
		return Ok(s.take(bytes)?.to_vec());
	}
	let n = s.i64()?;
	if n <= 0 {
		// packing would have made it larger
		ensure!(n.unsigned_abs() as usize == bytes, "a node has another size than it should");
		return Ok(s.take(bytes)?.to_vec());
	}
	let b = s.take(n as usize)?;
	let mut out = vec![0; bytes];
	if flags & BLOSC != 0 {
		ensure!(b.len() >= 16, "a packed block is broken");
		blosc(b, &mut out)?;
	} else {
		flate2::read::ZlibDecoder::new(b).read_exact(&mut out).context("a packed block is broken")?;
	}
	Ok(out)
}

// ---- trees
type Mask = Vec<u64>;
fn mask(s: &mut In, log: u32) -> Result<Mask> {
	Ok(s.take(1 << (3 * log - 3))?.as_chunks::<8>().0.iter().map(|c| u64::from_le_bytes(*c)).collect())
}
fn is(m: &[u64], i: usize) -> bool {
	m[i >> 6] >> (i & 63) & 1 != 0
}
fn bits(m: &[u64]) -> impl Iterator<Item = usize> + '_ {
	m.iter().enumerate().flat_map(|(w, v)| {
		let mut v = *v;
		std::iter::from_fn(move || {
			let i = (v != 0).then(|| w * 64 + v.trailing_zeros() as usize);
			v &= v.wrapping_sub(1);
			i
		})
	})
}
fn count(m: &[u64]) -> usize {
	m.iter().map(|v| v.count_ones() as usize).sum()
}
/// Values of a node before they are unpacked: what the inactive places hold, and where the bytes are.
struct Packed<'a> {
	inactive: [V; 2],
	select: Option<Mask>,
	/// only active places are stored
	few: bool,
	data: &'a [u8],
}
/// The first byte says how inactive places are kept: 0 background, 1 minus background, 2 one value, 3 background or minus
/// background by a mask, 4 background or one value by a mask, 5 two values by a mask, 6 everything is stored.
/// Those values are never half.
fn packed<'a>(s: &mut In<'a>, on: &[u64], log: u32, (f, whole): (Form, Form), back: V, flags: u32) -> Result<Packed<'a>> {
	let how = s.u8()?;
	let minus = back.map(|v| -v);
	let one = |s: &mut In| -> Result<V> { Ok(whole.at(s.take(whole.size())?)) };
	let inactive = match how {
		0 | 6 => [back; 2],
		1 => [minus; 2],
		2 => [one(s)?; 2],
		3 => [minus, back],
		4 => [one(s)?, back],
		5 => [one(s)?, one(s)?],
		_ => bail!("a node of the file is kept in a way that is not known ({how})"),
	};
	let select = if (3..=5).contains(&how) { Some(mask(s, log)?) } else { None };
	let few = flags & MASKED != 0 && how != 6;
	let n = if few { count(on) } else { 1 << (3 * log) } * f.size();
	let from = s.at;
	if flags & (ZIP | BLOSC) == 0 || f.num == Num::Half && n == 0 {
		// not even a length where nothing was turned into half numbers
		s.take(n)?;
	} else {
		let k = s.i64()?.unsigned_abs() as usize;
		s.take(k)?;
	}
	Ok(Packed { inactive, select, few, data: &s.b[from..s.at] })
}
impl Packed<'_> {
	fn values(&self, on: &[u64], log: u32, f: Form, flags: u32) -> Result<Vec<V>> {
		let n = 1usize << (3 * log);
		let k = f.size();
		let bytes = if self.few { count(on) } else { n } * k;
		let raw = if bytes == 0 { Vec::new() } else { unpack(self.data, flags, bytes)? };
		if !self.few {
			return Ok(raw.chunks_exact(k).map(|b| f.at(b)).collect());
		}
		let mut out: Vec<V> = (0..n).map(|i| self.inactive[self.select.as_ref().is_some_and(|m| is(m, i)) as usize]).collect();
		for (i, b) in bits(on).zip(raw.chunks_exact(k)) {
			out[i] = f.at(b);
		}
		Ok(out)
	}
}
struct Leaf<'a> {
	at: IVec3,
	on: Mask,
	data: Option<Packed<'a>>,
}
/// A cube of one value.
struct Tile {
	at: IVec3,
	log: u32,
	v: V,
	on: bool,
}
struct Tree<'a> {
	form: Form,
	/// the same before it was made half
	whole: Form,
	/// leaves of truth values: a mask instead of packed numbers
	truth: bool,
	/// leaves of masks: nothing but their own places
	bare: bool,
	flags: u32,
	logs: Vec<u32>,
	back: V,
	leaves: Vec<Leaf<'a>>,
	tiles: Vec<Tile>,
}
impl<'a> Tree<'a> {
	/// Nodes below `level`, depth first.
	fn node(&mut self, s: &mut In<'a>, level: usize, at: IVec3) -> Result<()> {
		let log = self.logs[level];
		if level + 1 == self.logs.len() {
			self.leaves.push(Leaf { at, on: mask(s, log)?, data: None });
			return Ok(());
		}
		let below: u32 = self.logs[level + 1..].iter().sum();
		let (kids, on) = (mask(s, log)?, mask(s, log)?);
		if !self.bare {
			let v = packed(s, &on, log, (self.form, self.whole), self.back, self.flags)?.values(&on, log, self.form, self.flags)?;
			for (i, v) in v.iter().enumerate() {
				if !is(&kids, i) && (is(&on, i) || *v != self.back) {
					self.tiles.push(Tile { at: at + place(i, log) * (1 << below), log: below, v: *v, on: is(&on, i) });
				}
			}
		} else {
			self.tiles.extend(bits(&on).filter(|i| !is(&kids, *i)).map(|i| Tile { at: at + place(i, log) * (1 << below), log: below, v: [1.0; 3], on: true }));
		}
		for i in bits(&kids) {
			self.node(s, level + 1, at + place(i, log) * (1 << below))?;
		}
		Ok(())
	}
	fn read(s: &mut In<'a>, form: Form, half: bool, truth: bool, bare: bool, logs: Vec<u32>, flags: u32) -> Result<Tree<'a>> {
		s.u32()?;
		// the root keeps whole numbers even when the rest is half
		let back = if bare { [0.0; 3] } else { form.at(s.take(form.size())?) };
		let mut t = Tree { form: if half { Form { num: Num::Half, ..form } } else { form }, whole: form, truth, bare, flags, logs, back, leaves: Vec::new(), tiles: Vec::new() };
		let (tiles, kids) = (s.u32()?, s.u32()?);
		let all: u32 = t.logs.iter().sum();
		for _ in 0..tiles {
			let at = s.i3()?;
			let v = if bare { [1.0; 3] } else { form.at(s.take(form.size())?) };
			t.tiles.push(Tile { at, log: all, v, on: s.u8()? != 0 });
		}
		for _ in 0..kids {
			let at = s.i3()?;
			t.node(s, 0, at)?;
		}
		Ok(t)
	}
	/// The voxels of all leaves, in the order of the topology.
	fn buffers(&mut self, s: &mut In<'a>) -> Result<()> {
		let log = *self.logs.last().unwrap();
		for l in &mut self.leaves {
			l.on = mask(s, log)?;
			if self.truth {
				s.take(12)?;
				let from = s.at;
				s.take(1 << (3 * log - 3))?;
				l.data = Some(Packed { inactive: [[0.0; 3]; 2], select: None, few: false, data: &s.b[from..s.at] });
			} else if !self.bare {
				l.data = Some(packed(s, &l.on, log, (self.form, self.whole), self.back, self.flags)?);
			}
		}
		Ok(())
	}
	fn values(&self, l: &Leaf) -> Result<Vec<V>> {
		let log = *self.logs.last().unwrap();
		match &l.data {
			Some(p) if self.truth => {
				let m = mask(&mut In { b: p.data, at: 0 }, log)?;
				Ok((0..1usize << (3 * log)).map(|i| [is(&m, i) as u8 as f32; 3]).collect())
			}
			Some(p) => p.values(&l.on, log, self.form, self.flags),
			None => Ok((0..1usize << (3 * log)).map(|i| [is(&l.on, i) as u8 as f32; 3]).collect()),
		}
	}
	/// Everything active in one box of cells, two, four, ... voxels wide if there would be too many. Also how much coarser.
	fn dense(&self, frame: DMat4, most: f64) -> Result<Option<(Grid, u32)>> {
		let log = *self.logs.last().unwrap();
		let (mut lo, mut hi) = (IVec3::MAX, IVec3::MIN);
		for l in &self.leaves {
			for i in bits(&l.on) {
				let p = l.at + place(i, log);
				(lo, hi) = (lo.min(p), hi.max(p + 1));
			}
		}
		for t in self.tiles.iter().filter(|t| t.on) {
			(lo, hi) = (lo.min(t.at), hi.max(t.at + (1 << t.log)));
		}
		if lo.x >= hi.x {
			return Ok(None);
		}
		let c = self.form.n;
		let mut k = 0;
		let size = |k: i32| if k == 0 { hi - lo } else { ((hi - 1) >> k) - (lo >> k) + 1 };
		while size(k).as_dvec3().element_product() * c as f64 > most {
			k += 1;
		}
		let d = size(k);
		let base = if k == 0 { lo } else { (lo >> k) << k };
		// layers that whole leaves fall into can be filled side by side
		let unit = log.max(k as u32);
		let slab = |z: i32| ((z >> unit) - (base.z >> unit)) as usize;
		let n = slab(hi.z - 1) + 1;
		let mut leaves: Vec<Vec<&Leaf>> = vec![Vec::new(); n];
		for l in &self.leaves {
			if let Some(s) = leaves.get_mut(slab(l.at.z)).filter(|_| l.at.z + (1 << log) > base.z) {
				s.push(l);
			}
		}
		let mut tiles: Vec<Vec<&Tile>> = vec![Vec::new(); n];
		for t in &self.tiles {
			let (a, b) = (t.at.z.max(base.z), (t.at.z + (1 << t.log)).min(hi.z));
			if a < b {
				tiles[slab(a)..=slab(b - 1)].iter_mut().for_each(|s| s.push(t));
			}
		}
		let row = d.x as usize * c;
		let mut data = vec![0.0f32; row * d.y as usize * d.z as usize];
		let mut parts = Vec::with_capacity(n);
		let mut rest = data.as_mut_slice();
		for i in 0..n {
			let a = ((((base.z >> unit) + i as i32) << unit).max(base.z) - base.z) >> k;
			let b = (((((base.z >> unit) + i as i32 + 1) << unit) - base.z) >> k).min(d.z);
			let (x, y) = rest.split_at_mut(row * d.y as usize * (b - a) as usize);
			parts.push((a, b, x));
			rest = y;
		}
		parts.into_par_iter().zip(leaves).zip(tiles).try_for_each(|(((za, zb, out), leaves), tiles)| -> Result<()> {
			out.chunks_exact_mut(c).for_each(|o| o.copy_from_slice(&self.back[..c]));
			let at = |p: IVec3| ((p.x + d.x * (p.y + d.y * (p.z - za))) as usize) * c;
			for t in tiles {
				// relative to the box, in its cells
				let a = ((t.at - base) >> k).max(IVec3::new(0, 0, za));
				if (t.log as i32) < k {
					let w = (0.5f32).powi(3 * (k - t.log as i32));
					if a.cmplt(IVec3::new(d.x, d.y, zb)).all() && (t.at - base).cmpge(IVec3::ZERO).all() {
						let o = at(a);
						(0..c).for_each(|j| out[o + j] += (t.v[j] - self.back[j]) * w);
					}
					continue;
				}
				let b = ((t.at + (1 << t.log) - base) >> k).min(IVec3::new(d.x, d.y, zb));
				for z in a.z..b.z {
					for y in a.y..b.y.max(a.y) {
						if a.x < b.x {
							let o = at(IVec3::new(a.x, y, z));
							out[o..o + (b.x - a.x) as usize * c].chunks_exact_mut(c).for_each(|o| o.copy_from_slice(&t.v[..c]));
						}
					}
				}
			}
			let w = (0.5f32).powi(3 * k);
			for l in leaves {
				for (i, v) in self.values(l)?.iter().enumerate() {
					let p = l.at + place(i, log) - base;
					let p = IVec3::new(p.x >> k, p.y >> k, p.z >> k);
					if p.cmpge(IVec3::new(0, 0, za)).all() && p.cmplt(IVec3::new(d.x, d.y, zb)).all() {
						let o = at(p);
						if k == 0 {
							out[o..o + c].copy_from_slice(&v[..c]);
						} else {
							(0..c).for_each(|j| out[o + j] += (v[j] - self.back[j]) * w);
						}
					}
				}
			}
			Ok(())
		})?;
		// a voxel lies round its place, a cell of ours from it onwards
		let to = frame * DMat4::from_translation(base.as_dvec3() - 0.5) * DMat4::from_scale(DVec3::splat((1i64 << k) as f64));
		Ok(Some((Grid { dims: d.as_uvec3(), channels: c as u32, data: data.into(), transform: to.as_mat4() }, k as u32)))
	}
}
/// Place of number `i` in a node.
fn place(i: usize, log: u32) -> IVec3 {
	let m = (1 << log) - 1;
	IVec3::new((i >> (2 * log)) as i32, (i >> log) as i32 & m, i as i32 & m)
}

// ---- files
/// From places of voxels to the space of the object.
fn frame(s: &mut In) -> Result<Option<DMat4>> {
	let kind = s.text()?;
	Ok(Some(match kind.as_str() {
		// the scale is followed by its size, inverse, inverse square and half inverse
		"ScaleMap" | "UniformScaleMap" => {
			let v = s.d3()?;
			s.take(96)?;
			DMat4::from_scale(v)
		}
		"ScaleTranslateMap" | "UniformScaleTranslateMap" => {
			let (t, v) = (s.d3()?, s.d3()?);
			s.take(96)?;
			DMat4::from_translation(t) * DMat4::from_scale(v)
		}
		"TranslationMap" => DMat4::from_translation(s.d3()?),
		"AffineMap" | "UnitaryMap" => {
			let mut m = [0.0; 16];
			for v in &mut m {
				*v = f64::from_le_bytes(s.get()?);
			}
			DMat4::from_cols_array(&m)
		}
		_ => return Ok(None),
	}))
}
/// All grids of a file and what could not be taken over. Grids of more than `most` numbers are read coarser.
pub fn read(b: &[u8], most: f64) -> Result<(Vec<Layer>, Vec<String>)> {
	let mut s = In { b, at: 0 };
	ensure!(b.len() > 60 && s.i64()? as u64 == MAGIC, "this is not a VDB file");
	let version = s.u32()?;
	ensure!(version >= 222, "the file is from OpenVDB before version 3 (file version {version}); save it again with a newer program");
	s.take(8)?;
	let offsets = s.u8()? != 0;
	s.take(36)?;
	for _ in 0..s.u32()? {
		s.text()?;
		s.text()?;
		let n = s.u32()? as usize;
		s.take(n)?;
	}
	struct Found {
		unique: String,
		parent: String,
		class: String,
		back: V,
		frame: DMat4,
		tree: usize,
	}
	let (mut found, mut notes): (Vec<Found>, Vec<String>) = Default::default();
	let mut trees: Vec<Tree> = Vec::new();
	for _ in 0..s.u32()? {
		// equal names get a number behind a separator
		let unique = s.text()?;
		let name = unique.replace('\u{1e}', " ");
		let (kind, parent) = (s.text()?, s.text()?);
		let (start, _, end) = (s.i64()?, s.i64()?, s.i64()?);
		if offsets {
			s.at = usize::try_from(start).context("the file is broken")?;
		}
		let flags = s.u32()?;
		let mut class = String::from("unknown");
		for _ in 0..s.u32()? {
			let (n, t) = (s.text()?, s.text()?);
			let l = s.u32()? as usize;
			let v = s.take(l)?;
			if n == "class" && t == "string" {
				class = String::from_utf8_lossy(v).into_owned();
			}
		}
		let place = frame(&mut s)?;
		let words: Vec<&str> = kind.split('_').collect();
		let half = kind.ends_with("_HalfFloat");
		let logs: Vec<u32> = words.iter().skip(2).map_while(|w| w.parse().ok()).collect();
		let form = match words.get(1).copied().unwrap_or("") {
			"float" => Some((Num::Float, 1)),
			"double" => Some((Num::Double, 1)),
			"half" => Some((Num::Half, 1)),
			"int32" => Some((Num::Int, 1)),
			"int64" => Some((Num::Long, 1)),
			"bool" | "mask" => Some((Num::Bool, 1)),
			"vec3s" => Some((Num::Float, 3)),
			"vec3d" => Some((Num::Double, 3)),
			"vec3i" => Some((Num::Int, 3)),
			"vec3h" => Some((Num::Half, 3)),
			_ => None,
		};
		let sizes = logs.len() >= 2 && logs.iter().all(|l| (1..=6).contains(l)) && logs.iter().sum::<u32>() <= 20;
		match (form, place) {
			(Some((num, n)), Some(frame)) if sizes => {
				let mut back = [0.0; 3];
				let mut tree = usize::MAX;
				if parent.is_empty() {
					let (truth, bare) = (words[1] == "bool", words[1] == "mask");
					let mut t = Tree::read(&mut s, Form { num, n }, half && matches!(num, Num::Float | Num::Double), truth, bare, logs, flags).with_context(|| format!("grid '{name}'"))?;
					t.buffers(&mut s).with_context(|| format!("grid '{name}'"))?;
					(back, tree) = (t.back, trees.len());
					trees.push(t);
				}
				found.push(Found { unique, parent, class, back, frame, tree });
			}
			(f, _) => {
				let why = if f.is_none() || !sizes { format!("values of the kind {}", words.get(1).unwrap_or(&"?")) } else { "a bent space".into() };
				notes.push(format!("grid '{name}' was left out: it has {why}"));
				ensure!(offsets, "grid '{name}' cannot be skipped: it has {why}");
			}
		}
		if offsets {
			s.at = usize::try_from(end).context("the file is broken")?;
		}
	}
	let mut out: Vec<Layer> = Vec::new();
	for f in &found {
		// a grid that shares the cells of another one only has its own place
		let own = if f.tree == usize::MAX { found.iter().find(|p| p.unique == f.parent && p.tree != usize::MAX) } else { Some(f) };
		let first = f.unique.split('\u{1e}').next().unwrap_or("").to_string();
		let name = (0..).map(|i| if i == 0 { if first.is_empty() { "grid".into() } else { first.clone() } } else { format!("{first}[{i}]") }).find(|n| out.iter().all(|l| l.name != *n)).unwrap();
		let Some(own) = own else {
			notes.push(format!("grid '{name}' was left out: the grid it shares its cells with is missing"));
			continue;
		};
		match trees[own.tree].dense(f.frame, most).with_context(|| format!("grid '{name}'"))? {
			Some((grid, k)) => {
				if k > 0 {
					notes.push(format!("grid '{name}' has too many cells and was read {} times coarser", 1 << k));
				}
				out.push(Layer { name, class: f.class.clone(), back: own.back[0], grid });
			}
			None => notes.push(format!("grid '{name}' is empty")),
		}
	}
	Ok((out, notes))
}

// ---- writing
#[derive(Clone, Copy)]
pub struct Settings {
	/// 16 bits per number
	pub half: bool,
	/// pack with zip
	pub zip: bool,
}
/// Value around a grid: a distance goes on where it ends, everything else is nothing there.
fn background(g: &Grid) -> (f32, bool) {
	let most = g.data.par_iter().copied().reduce(|| 0.0, f32::max);
	let d = g.dims - 1;
	let corners = (0..8u32).all(|k| {
		let c = UVec3::new(k & 1, k >> 1 & 1, k >> 2) * d;
		(g.data[((c.z * g.dims.y + c.y) as usize) * g.dims.x as usize + c.x as usize] - most).abs() <= most * 1e-4
	});
	let distance = g.channels == 1 && most > 0.0 && corners && g.data.par_iter().any(|v| *v < 0.0);
	(if distance { most } else { 0.0 }, distance)
}
struct Out {
	b: Vec<u8>,
	flags: u32,
	half: bool,
}
impl Out {
	fn u32(&mut self, v: u32) {
		self.b.extend(v.to_le_bytes());
	}
	fn i3(&mut self, v: IVec3) {
		v.to_array().iter().for_each(|v| self.u32(*v as u32));
	}
	fn text(&mut self, t: &str) {
		self.u32(t.len() as u32);
		self.b.extend(t.as_bytes());
	}
	fn meta(&mut self, name: &str, kind: &str, v: &[u8]) {
		self.text(name);
		self.text(kind);
		self.u32(v.len() as u32);
		self.b.extend(v);
	}
	fn mask(&mut self, m: &[u64]) {
		m.iter().for_each(|v| self.b.extend(v.to_le_bytes()));
	}
}
/// Active values of a node; the others are background.
fn values(v: &[f32], half: bool, zip: bool) -> Vec<u8> {
	let raw: Vec<u8> = if half { v.iter().flat_map(|v| f16::from_f32(*v).to_le_bytes()).collect() } else { v.iter().flat_map(|v| v.to_le_bytes()).collect() };
	let mut o = vec![0u8];
	if !zip || half && raw.is_empty() {
		o.extend(raw);
		return o;
	}
	let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
	let packed = z.write_all(&raw).and_then(|_| z.finish()).unwrap_or_default();
	if !packed.is_empty() && packed.len() < raw.len() {
		o.extend((packed.len() as i64).to_le_bytes());
		o.extend(packed);
	} else {
		o.extend((-(raw.len() as i64)).to_le_bytes());
		o.extend(raw);
	}
	o
}
/// Eight cells wide cubes of a grid that hold something.
struct Brick {
	at: IVec3,
	on: [u64; 8],
	/// everything has this value
	flat: Option<V>,
	data: Vec<u8>,
}
/// Grids as a file.
pub fn write(l: &[(&str, &Grid)], set: &Settings) -> Result<Vec<u8>> {
	ensure!(!l.is_empty(), "there is no grid to write");
	let mut o = Out { b: Vec::new(), flags: MASKED | if set.zip { ZIP } else { 0 }, half: set.half };
	o.b.extend(MAGIC.to_le_bytes());
	[VERSION, 9, 0].iter().for_each(|v| o.u32(*v));
	o.b.push(1);
	// any identifier will do, the same for the same content
	let mut h = [0x9e37_79b9_7f4a_7c15u64, 0xc2b2_ae3d_27d4_eb4f];
	for (n, g) in l {
		for b in n.bytes().map(|b| b as u64).chain(g.data.iter().step_by(g.data.len() / 4096 + 1).map(|v| v.to_bits() as u64)) {
			h[0] = (h[0] ^ b).wrapping_mul(0x0100_0000_01b3);
			h[1] = h[1].rotate_left(7) ^ h[0];
		}
	}
	let x = format!("{:016x}{:016x}", h[0], h[1]);
	o.b.extend(format!("{}-{}-{}-{}-{}", &x[..8], &x[8..12], &x[12..16], &x[16..20], &x[20..]).as_bytes());
	o.u32(1);
	o.meta("creator", "string", b"Rust3D");
	o.u32(l.len() as u32);
	for (name, g) in l {
		one(&mut o, name, g)?;
	}
	Ok(o.b)
}
fn one(o: &mut Out, name: &str, g: &Grid) -> Result<()> {
	let c = g.channels.max(1) as usize;
	ensure!(c == 1 || c == 3, "grid '{name}' has {c} numbers per cell; a VDB file takes one or three");
	ensure!(g.data.len() == g.dims.x as usize * g.dims.y as usize * g.dims.z as usize * c, "grid '{name}' is broken");
	let (back, distance) = background(g);
	// the number of the first cell keeps the place of cell zero near the origin
	let m = g.transform;
	let l3 = Mat3::from_mat4(m);
	let origin = if l3.determinant().abs() > 1e-30 { (l3.inverse() * m.w_axis.truncate() + 0.5).round().clamp(Vec3::splat(-1e8), Vec3::splat(1e8)).as_ivec3() } else { IVec3::ZERO };
	let frame = m.as_dmat4() * DMat4::from_translation(DVec3::splat(0.5) - origin.as_dvec3());
	let d = g.dims.as_ivec3();
	// ---- cubes in the order of the tree: by nodes of 4096, by nodes of 128, by x, y, z
	let (a, b): (IVec3, IVec3) = (origin >> 3, (origin + d - 1) >> 3);
	let mut spots: Vec<IVec3> = Vec::new();
	for x in a.x..=b.x {
		for y in a.y..=b.y {
			spots.extend((a.z..=b.z).map(|z| IVec3::new(x, y, z)));
		}
	}
	let up = |p: &IVec3, l: i32| (*p >> l).to_array();
	spots.sort_by_key(|p| (up(p, 9), up(p, 4), p.to_array()));
	let bricks: Vec<Brick> = spots
		.par_iter()
		.filter_map(|p| {
			let at: IVec3 = *p << 3;
			let (mut on, mut v) = ([0u64; 8], Vec::with_capacity(512 * c));
			for i in 0..512 {
				let q: IVec3 = at + place(i, 3) - origin;
				if q.cmplt(IVec3::ZERO).any() || q.cmpge(d).any() {
					continue;
				}
				let k = ((q.z * d.y + q.y) as usize * d.x as usize + q.x as usize) * c;
				let w = &g.data[k..k + c];
				if w.iter().any(|w| *w != back) {
					on[i >> 6] |= 1 << (i & 63);
					v.extend(w);
				}
			}
			let n = count(&on);
			if n == 0 {
				return None;
			}
			let first = [v[0], v[1 % c], v[2 % c]];
			let flat = (n == 512 && v.chunks_exact(c).all(|x| x == &v[..c])).then_some(first);
			Some(Brick { at, on, flat, data: if flat.is_some() { Vec::new() } else { values(&v, o.half, o.flags & ZIP != 0) } })
		})
		.collect();
	// ---- the part before the grid
	o.text(name);
	o.text(&format!("Tree_{}_5_4_3{}", if c == 3 { "vec3s" } else { "float" }, if o.half { "_HalfFloat" } else { "" }));
	o.text("");
	let marks = o.b.len();
	o.b.extend([0; 24]);
	let start = o.b.len();
	o.u32(o.flags);
	let (lo, hi) = (origin, origin + d - 1);
	let v3 = |v: IVec3| v.to_array().iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
	let voxels: usize = bricks.iter().map(|b| count(&b.on)).sum();
	o.u32(if c == 3 { 7 } else { 6 });
	o.meta("class", "string", if distance { b"level set" } else if c == 1 { b"fog volume" } else { b"unknown" });
	o.meta("file_bbox_max", "vec3i", &v3(hi));
	o.meta("file_bbox_min", "vec3i", &v3(lo));
	o.meta("file_voxel_count", "int64", &(voxels as i64).to_le_bytes());
	o.meta("is_saved_as_half_float", "bool", &[o.half as u8]);
	o.meta("name", "string", name.as_bytes());
	if c == 3 {
		o.meta("vector_type", "string", b"invariant");
	}
	o.text("AffineMap");
	frame.to_cols_array().iter().enumerate().for_each(|(i, v)| o.b.extend(if i == 15 { 1.0 } else if i % 4 == 3 { 0.0 } else { *v }.to_le_bytes()));
	// ---- topology
	o.u32(1);
	(0..c).for_each(|_| o.b.extend(back.to_le_bytes()));
	o.u32(0);
	let tops: Vec<&[Brick]> = bricks.chunk_by(|a, b| a.at >> 12 == b.at >> 12).collect();
	o.u32(tops.len() as u32);
	let node = |o: &mut Out, log: u32, kids: &[usize], flat: &[(usize, V)]| {
		let mut m = vec![0u64; 1 << (3 * log - 6)];
		kids.iter().for_each(|i| m[i >> 6] |= 1 << (i & 63));
		o.mask(&m);
		m.fill(0);
		flat.iter().for_each(|(i, _)| m[i >> 6] |= 1 << (i & 63));
		o.mask(&m);
		let v: Vec<f32> = flat.iter().flat_map(|(_, v)| v[..c].to_vec()).collect();
		let v = values(&v, o.half, o.flags & ZIP != 0);
		o.b.extend(v);
	};
	let number = |at: IVec3, below: i32, log: i32| {
		let q = (at >> below) & ((1 << log) - 1);
		((q.x << (2 * log)) | (q.y << log) | q.z) as usize
	};
	for top in tops {
		o.i3((top[0].at >> 12) << 12);
		let mids: Vec<&[Brick]> = top.chunk_by(|a, b| a.at >> 7 == b.at >> 7).collect();
		node(o, 5, &mids.iter().map(|m| number(m[0].at, 7, 5)).collect::<Vec<_>>(), &[]);
		for mid in mids {
			let (kids, flat): (Vec<&Brick>, Vec<&Brick>) = mid.iter().partition(|b| b.flat.is_none());
			node(o, 4, &kids.iter().map(|b| number(b.at, 3, 4)).collect::<Vec<_>>(), &flat.iter().map(|b| (number(b.at, 3, 4), b.flat.unwrap())).collect::<Vec<_>>());
			kids.iter().for_each(|b| o.mask(&b.on));
		}
	}
	let blocks = o.b.len();
	for b in bricks.iter().filter(|b| b.flat.is_none()) {
		o.mask(&b.on);
		o.b.extend(&b.data);
	}
	let end = o.b.len();
	for (i, v) in [start, blocks, end].iter().enumerate() {
		o.b[marks + i * 8..marks + i * 8 + 8].copy_from_slice(&(*v as i64).to_le_bytes());
	}
	Ok(())
}
