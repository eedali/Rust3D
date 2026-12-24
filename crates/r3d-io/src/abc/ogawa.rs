//! The container of Alembic files: groups and blocks by their place in the file, objects with properties on top of that.
use anyhow::{Context, Result, bail, ensure};
use rustc_hash::FxHashMap;
use std::io::{Seek, SeekFrom, Write};

const DATA: u64 = 1 << 63;
/// Cycle length of times that follow no rhythm.
pub const FREE: f64 = f64::MAX / 32.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pod {
	Bool,
	U8,
	I8,
	U16,
	I16,
	U32,
	I32,
	U64,
	I64,
	F16,
	F32,
	F64,
	Text,
	Wide,
}
impl Pod {
	const ALL: [Pod; 14] = [Pod::Bool, Pod::U8, Pod::I8, Pod::U16, Pod::I16, Pod::U32, Pod::I32, Pod::U64, Pod::I64, Pod::F16, Pod::F32, Pod::F64, Pod::Text, Pod::Wide];
	fn size(self) -> usize {
		match self {
			Pod::Bool | Pod::U8 | Pod::I8 | Pod::Text => 1,
			Pod::U16 | Pod::I16 | Pod::F16 => 2,
			Pod::U32 | Pod::I32 | Pod::F32 | Pod::Wide => 4,
			Pod::U64 | Pod::I64 | Pod::F64 => 8,
		}
	}
}

/// When the samples of a property were taken.
#[derive(Clone, Debug, PartialEq)]
pub struct Times {
	pub cycle: f64,
	pub stored: Vec<f64>,
}
impl Times {
	pub fn at(&self, i: usize) -> f64 {
		let n = self.stored.len().max(1);
		let s = |i: usize| self.stored.get(i).copied().unwrap_or(0.0);
		if self.cycle >= FREE * 0.99 { s(i.min(n - 1)) } else { s(i % n) + (i / n) as f64 * self.cycle }
	}
	/// The usual rhythm: one sample a cycle.
	pub fn even(&self) -> bool {
		self.stored.len() == 1 && self.cycle < FREE * 0.99
	}
}
#[derive(Clone, Debug, Default)]
pub struct Obj {
	pub name: String,
	pub meta: String,
	pub kids: Vec<Obj>,
	pub props: Vec<Prop>,
}
#[derive(Clone, Debug)]
pub struct Prop {
	pub name: String,
	pub meta: String,
	pub kind: Kind,
}
#[derive(Clone, Debug)]
pub enum Kind {
	Compound(Vec<Prop>),
	Values(Values),
}
#[derive(Clone, Debug)]
pub struct Values {
	pub array: bool,
	pub pod: Pod,
	pub extent: usize,
	/// how many samples there are; only those from the first to the last change are stored
	pub count: usize,
	first: usize,
	last: usize,
	pub times: usize,
	blocks: Vec<u64>,
}
/// The value of `key` in text like "a=1;b=2".
pub fn meta<'a>(m: &'a str, key: &str) -> Option<&'a str> {
	m.split(';').find_map(|p| p.strip_prefix(key)?.strip_prefix('='))
}
fn child<'a>(l: &'a [Prop], name: &str) -> Option<&'a Prop> {
	l.iter().find(|p| p.name == name)
}
impl Obj {
	pub fn prop(&self, name: &str) -> Option<&Prop> {
		child(&self.props, name)
	}
	pub fn schema(&self) -> &str {
		meta(&self.meta, "schema").unwrap_or("")
	}
}
impl Prop {
	pub fn kids(&self) -> &[Prop] {
		if let Kind::Compound(l) = &self.kind { l } else { &[] }
	}
	pub fn prop(&self, name: &str) -> Option<&Prop> {
		child(self.kids(), name)
	}
	pub fn values(&self) -> Option<&Values> {
		if let Kind::Values(v) = &self.kind { Some(v) } else { None }
	}
}
impl Values {
	/// Number of the stored sample that holds for sample `i`.
	fn stored(&self, i: usize) -> usize {
		if (self.first == 0 && self.last == 0) || i < self.first { 0 } else { i.min(self.last) - self.first + 1 }
	}
	/// Where the bytes of a sample are: the same place means the same values.
	pub fn place(&self, i: usize) -> u64 {
		let k = self.stored(i.min(self.count.max(1) - 1));
		self.blocks.get(if self.array { k * 2 } else { k }).copied().unwrap_or(DATA)
	}
	/// Do all samples say the same?
	pub fn still(&self) -> bool {
		(1..self.count).all(|i| self.place(i) == self.place(0))
	}
}

pub struct File {
	b: Vec<u8>,
	pub times: Vec<Times>,
	pub top: Obj,
	pub about: String,
}
fn u64_at(b: &[u8], p: u64) -> Result<u64> {
	let p = usize::try_from(p)?;
	Ok(u64::from_le_bytes(b.get(p..p.saturating_add(8)).context("the file ends too early")?.try_into()?))
}
/// Reads numbers and names one after another.
struct Reel<'a> {
	b: &'a [u8],
	p: usize,
}
impl<'a> Reel<'a> {
	fn take(&mut self, n: usize) -> Result<&'a [u8]> {
		let r = self.b.get(self.p..self.p.saturating_add(n)).context("a header ends too early")?;
		self.p += n;
		Ok(r)
	}
	fn num(&mut self, hint: u32) -> Result<usize> {
		Ok(match hint {
			0 => self.take(1)?[0] as usize,
			1 => u16::from_le_bytes(self.take(2)?.try_into()?) as usize,
			_ => u32::from_le_bytes(self.take(4)?.try_into()?) as usize,
		})
	}
	fn text(&mut self, n: usize) -> Result<String> {
		Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
	}
	fn left(&self) -> bool {
		self.p < self.b.len()
	}
}
impl File {
	pub fn open(b: Vec<u8>) -> Result<File> {
		ensure!(b.len() > 16, "the file is too short");
		if b.starts_with(b"\x89HDF") {
			bail!("this is an old Alembic file (HDF5); only the newer kind (Ogawa, since 2013) can be read");
		}
		ensure!(b.starts_with(b"Ogawa"), "this is no Alembic file");
		ensure!(b[5] == 0xff, "the file was not written to its end");
		let mut f = File { b, times: vec![], top: Obj::default(), about: String::new() };
		let root = f.group(u64_at(&f.b, 8)?)?;
		ensure!(root.len() > 5, "the file has no contents");
		f.about = String::from_utf8_lossy(f.block(root[3])?).into_owned();
		// ---- time samplings
		let mut r = Reel { b: f.block(root[4])?, p: 0 };
		let mut times = Vec::new();
		while r.left() {
			r.take(4)?;
			let cycle = f64::from_le_bytes(r.take(8)?.try_into()?);
			let n = r.num(2)?;
			ensure!(n <= r.b.len() / 8, "a list of times is longer than the file");
			times.push(Times { cycle, stored: (0..n).map(|_| Ok(f64::from_le_bytes(r.take(8)?.try_into()?))).collect::<Result<_>>()? });
		}
		// ---- texts that are used again and again
		let mut metas = vec![String::new()];
		let mut r = Reel { b: f.block(root[5])?, p: 0 };
		while r.left() {
			let n = r.num(0)?;
			metas.push(r.text(n)?);
		}
		let mut budget = 4_000_000usize;
		let top = f.object(root[2], String::new(), String::new(), &metas, 0, &mut budget)?;
		(f.times, f.top) = (times, top);
		Ok(f)
	}
	fn group(&self, at: u64) -> Result<Vec<u64>> {
		ensure!(at & DATA == 0, "a block stands where a group should");
		if at == 0 {
			return Ok(vec![]);
		}
		let n = u64_at(&self.b, at)?;
		ensure!(n <= (self.b.len() / 8) as u64, "a group is larger than the file");
		(0..n).map(|i| u64_at(&self.b, at + 8 + i * 8)).collect()
	}
	fn block(&self, at: u64) -> Result<&[u8]> {
		ensure!(at & DATA != 0, "a group stands where a block should");
		let at = at & !DATA;
		if at == 0 {
			return Ok(&[]);
		}
		let n = u64_at(&self.b, at)?;
		let p = usize::try_from(at)? + 8;
		self.b.get(p..p.saturating_add(usize::try_from(n)?)).context("the file ends too early")
	}
	fn object(&self, at: u64, name: String, meta: String, metas: &[String], depth: usize, budget: &mut usize) -> Result<Obj> {
		ensure!(depth < 400, "the objects are nested too deep");
		let g = self.group(at)?;
		let mut o = Obj { name, meta, ..Default::default() };
		if let Some(p) = g.first().filter(|p| **p & DATA == 0) {
			o.props = self.props(*p, metas, 0, budget)?;
		}
		let Some(h) = g.last().filter(|p| **p & DATA != 0) else { return Ok(o) };
		let b = self.block(*h)?;
		if b.len() <= 32 {
			return Ok(o);
		}
		let mut r = Reel { b: &b[..b.len() - 32], p: 0 };
		while r.left() {
			*budget = budget.checked_sub(1).context("the file has too many objects")?;
			let n = r.num(2)?;
			let name = r.text(n)?;
			let meta = match r.num(0)? {
				0xff => { let n = r.num(2)?; r.text(n)? }
				i => metas.get(i).cloned().unwrap_or_default(),
			};
			let at = *g.get(o.kids.len() + 1).context("an object is missing")?;
			o.kids.push(self.object(at, name, meta, metas, depth + 1, budget)?);
		}
		Ok(o)
	}
	fn props(&self, at: u64, metas: &[String], depth: usize, budget: &mut usize) -> Result<Vec<Prop>> {
		ensure!(depth < 100, "the properties are nested too deep");
		let g = self.group(at)?;
		let mut l = Vec::new();
		let Some(h) = g.last().filter(|p| **p & DATA != 0) else { return Ok(l) };
		let mut r = Reel { b: self.block(*h)?, p: 0 };
		while r.left() {
			*budget = budget.checked_sub(1).context("the file has too many properties")?;
			let info = r.num(2)? as u32;
			let hint = info >> 2 & 3;
			let at = *g.get(l.len()).context("a property is missing")?;
			let mut v = None;
			if info & 3 != 0 {
				let pod = *Pod::ALL.get((info >> 4 & 15) as usize).context("a property has an unknown kind of value")?;
				let count = r.num(hint)?;
				let (first, last) = if info & 0x200 != 0 { (r.num(hint)?, r.num(hint)?) } else if info & 0x800 != 0 { (0, 0) } else { (1, count.saturating_sub(1)) };
				let times = if info & 0x100 != 0 { r.num(hint)? } else { 0 };
				ensure!(first <= last || last == 0, "the samples of a property are in disorder");
				v = Some(Values { array: info & 3 != 1, pod, extent: (info >> 12 & 0xff).max(1) as usize, count, first, last, times, blocks: self.group(at)? });
			}
			let n = r.num(hint)?;
			let name = r.text(n)?;
			let meta = match info >> 20 & 0xff {
				0xff => { let n = r.num(hint)?; r.text(n)? }
				i => metas.get(i as usize).cloned().unwrap_or_default(),
			};
			let kind = match v {
				Some(v) => Kind::Values(v),
				None => Kind::Compound(self.props(at, metas, depth + 1, budget)?),
			};
			l.push(Prop { name, meta, kind });
		}
		Ok(l)
	}
	/// Bytes of a sample, without the 16 that tell equal ones.
	fn raw(&self, v: &Values, i: usize) -> Result<&[u8]> {
		let b = self.block(v.place(i))?;
		Ok(b.get(16..).unwrap_or(&[]))
	}
	pub fn floats(&self, v: &Values, i: usize) -> Result<Vec<f32>> {
		let b = self.raw(v, i)?;
		Ok(match v.pod {
			Pod::F32 => bytemuck::pod_collect_to_vec(&b[..b.len() / 4 * 4]),
			_ => self.numbers(v, i)?.into_iter().map(|v| v as f32).collect(),
		})
	}
	pub fn ints(&self, v: &Values, i: usize) -> Result<Vec<i32>> {
		let b = self.raw(v, i)?;
		Ok(match v.pod {
			Pod::I32 | Pod::U32 => bytemuck::pod_collect_to_vec(&b[..b.len() / 4 * 4]),
			_ => self.numbers(v, i)?.into_iter().map(|v| v as i32).collect(),
		})
	}
	pub fn numbers(&self, v: &Values, i: usize) -> Result<Vec<f64>> {
		let b = self.raw(v, i)?;
		macro_rules! read {
			($t:ty) => {
				b.as_chunks::<{ size_of::<$t>() }>().0.iter().map(|c| <$t>::from_le_bytes(*c) as f64).collect()
			};
		}
		Ok(match v.pod {
			Pod::Bool | Pod::U8 => b.iter().map(|v| *v as f64).collect(),
			Pod::I8 => b.iter().map(|v| *v as i8 as f64).collect(),
			Pod::U16 => read!(u16),
			Pod::I16 => read!(i16),
			Pod::U32 => read!(u32),
			Pod::I32 => read!(i32),
			Pod::U64 => read!(u64),
			Pod::I64 => read!(i64),
			Pod::F16 => b.as_chunks::<2>().0.iter().map(|c| half::f16::from_le_bytes(*c).to_f64()).collect(),
			Pod::F32 => read!(f32),
			Pod::F64 => read!(f64),
			Pod::Text | Pod::Wide => bail!("text stands where numbers should"),
		})
	}
	pub fn texts(&self, v: &Values, i: usize) -> Result<Vec<String>> {
		ensure!(v.pod == Pod::Text, "numbers stand where text should");
		let b = self.raw(v, i)?;
		let b = b.strip_suffix(&[0]).unwrap_or(b);
		Ok(b.split(|c| *c == 0).map(|s| String::from_utf8_lossy(s).into_owned()).collect())
	}
}

// ---- writing
/// MurmurHash3 of 128 bits by Austin Appleby (public domain): readers take blocks with the same one for equal.
fn hash(b: &[u8]) -> [u8; 16] {
	let (c1, c2) = (0x87c3_7b91_1142_53d5u64, 0x4cf5_ad43_2745_937fu64);
	let mix1 = |k: u64| k.wrapping_mul(c1).rotate_left(31).wrapping_mul(c2);
	let mix2 = |k: u64| k.wrapping_mul(c2).rotate_left(33).wrapping_mul(c1);
	let (mut h1, mut h2) = (0u64, 0u64);
	let (blocks, tail) = b.as_chunks::<16>();
	let two = |c: &[u8; 16]| (u64::from_le_bytes(c[..8].try_into().unwrap()), u64::from_le_bytes(c[8..].try_into().unwrap()));
	for c in blocks {
		let (k1, k2) = two(c);
		h1 = (h1 ^ mix1(k1)).rotate_left(27).wrapping_add(h2).wrapping_mul(5).wrapping_add(0x52dc_e729);
		h2 = (h2 ^ mix2(k2)).rotate_left(31).wrapping_add(h1).wrapping_mul(5).wrapping_add(0x3849_5ab5);
	}
	let mut last = [0u8; 16];
	last[..tail.len()].copy_from_slice(tail);
	let (k1, k2) = two(&last);
	h1 ^= mix1(k1) ^ b.len() as u64;
	h2 ^= mix2(k2) ^ b.len() as u64;
	let fin = |mut k: u64| {
		k = (k ^ k >> 33).wrapping_mul(0xff51_afd7_ed55_8ccd);
		k = (k ^ k >> 33).wrapping_mul(0xc4ce_b9fe_1a85_ec53);
		k ^ k >> 33
	};
	h1 = h1.wrapping_add(h2);
	h2 = h2.wrapping_add(h1);
	(h1, h2) = (fin(h1), fin(h2));
	h1 = h1.wrapping_add(h2);
	h2 = h2.wrapping_add(h1);
	let mut r = [0; 16];
	r[..8].copy_from_slice(&h1.to_le_bytes());
	r[8..].copy_from_slice(&h2.to_le_bytes());
	r
}

/// A property while its samples come in.
pub struct Track {
	name: String,
	meta: String,
	array: bool,
	pod: Pod,
	extent: usize,
	times: usize,
	count: usize,
	first: usize,
	last: usize,
	/// hash and places of the values and of their number
	now: Option<([u8; 16], u64, u64)>,
	blocks: Vec<u64>,
	even: Option<usize>,
	same: bool,
}
/// What a writer makes a file from.
pub struct Node {
	pub name: String,
	pub meta: String,
	pub props: Vec<Branch>,
	pub kids: Vec<Node>,
}
pub enum Branch {
	Compound { name: String, meta: String, kids: Vec<Branch> },
	Track(Track),
}
pub struct Pen<W: Write + Seek> {
	w: W,
	at: u64,
	known: FxHashMap<[u8; 16], u64>,
	metas: Vec<String>,
	pub times: Vec<Times>,
	most: Vec<usize>,
}
impl Track {
	pub fn new(name: &str, meta: &str, array: bool, pod: Pod, extent: usize, times: usize) -> Track {
		Track { name: name.into(), meta: meta.into(), array, pod, extent, times, count: 0, first: 0, last: 0, now: None, blocks: vec![], even: None, same: true }
	}
	pub fn len(&self) -> usize {
		self.count
	}
	/// As it was, once more.
	pub fn hold(&mut self) {
		self.count += (self.count > 0) as usize;
	}
	pub fn hold_to(&mut self, n: usize) {
		if self.count > 0 {
			self.count = self.count.max(n);
		}
	}
}
impl<W: Write + Seek> Pen<W> {
	pub fn new(mut w: W, times: Vec<Times>) -> Result<Self> {
		w.write_all(b"Ogawa\x00\x00\x01\0\0\0\0\0\0\0\0")?;
		let most = vec![0; times.len()];
		Ok(Pen { w, at: 16, known: Default::default(), metas: vec![String::new()], times, most })
	}
	fn block(&mut self, parts: &[&[u8]]) -> Result<u64> {
		let n: usize = parts.iter().map(|p| p.len()).sum();
		if n == 0 {
			return Ok(DATA);
		}
		let at = self.at;
		self.w.write_all(&(n as u64).to_le_bytes())?;
		for p in parts {
			self.w.write_all(p)?;
		}
		self.at += 8 + n as u64;
		Ok(at | DATA)
	}
	fn group(&mut self, l: &[u64]) -> Result<u64> {
		if l.is_empty() {
			return Ok(0);
		}
		let at = self.at;
		self.w.write_all(&(l.len() as u64).to_le_bytes())?;
		for v in l {
			self.w.write_all(&v.to_le_bytes())?;
		}
		self.at += 8 + 8 * l.len() as u64;
		Ok(at)
	}
	/// The next sample of a property.
	pub fn put(&mut self, t: &mut Track, bytes: &[u8]) -> Result<()> {
		let mut key = hash(bytes);
		// equal bytes of another kind are another thing
		key[15] ^= t.pod as u8 ^ (t.extent as u8) << 4;
		if t.now.is_none_or(|n| n.0 != key) {
			if t.first != 0 {
				let (_, a, b) = t.now.unwrap();
				for _ in t.last + 1..t.count {
					t.blocks.push(a);
					if t.array {
						t.blocks.push(b);
					}
				}
			}
			let a = if bytes.is_empty() && t.array { DATA } else if let Some(a) = self.known.get(&key) { *a } else {
				let a = self.block(&[&key, bytes])?;
				self.known.insert(key, a);
				a
			};
			t.blocks.push(a);
			let n = bytes.len() / (t.pod.size() * t.extent);
			if t.array {
				t.blocks.push(DATA);
			}
			t.same &= t.even.is_none_or(|e| e == n);
			t.even = Some(n);
			if t.count > 0 {
				if t.first == 0 {
					t.first = t.count;
				}
				t.last = t.count;
			}
			t.now = Some((key, a, DATA));
		}
		t.count += 1;
		self.most[t.times] = self.most[t.times].max(t.count);
		Ok(())
	}
	/// Number of a text in the list of those used again and again.
	fn meta(&mut self, m: &str) -> u32 {
		if let Some(i) = self.metas.iter().position(|x| x == m) {
			return i as u32;
		}
		if self.metas.len() >= 254 || m.len() > 255 {
			return 0xff;
		}
		self.metas.push(m.into());
		self.metas.len() as u32 - 1
	}
	fn props(&mut self, l: Vec<Branch>) -> Result<u64> {
		let mut places = Vec::new();
		let mut head = Vec::new();
		for b in l {
			let (name, meta) = match &b {
				Branch::Compound { name, meta, .. } => (name.clone(), meta.clone()),
				Branch::Track(t) => (t.name.clone(), t.meta.clone()),
			};
			let m = self.meta(&meta);
			let mut info = m << 20;
			let mut most = name.len().max(if m == 0xff { meta.len() } else { 0 });
			let mut nums: Vec<usize> = Vec::new();
			match b {
				Branch::Compound { kids, .. } => places.push(self.props(kids)?),
				Branch::Track(t) => {
					self.most[t.times] = self.most[t.times].max(t.count);
					info |= if t.array { 2 } else { 1 } | (t.pod as u32) << 4 | (t.extent as u32) << 12;
					if t.same {
						info |= 0x400;
					}
					nums.push(t.count);
					if t.first == 0 && t.last == 0 {
						info |= 0x800;
					} else if t.first != 1 || t.last + 1 != t.count {
						info |= 0x200;
						nums.extend([t.first, t.last]);
					}
					if t.times != 0 {
						info |= 0x100;
						nums.push(t.times);
					}
					places.push(self.group(&t.blocks)?);
				}
			}
			most = most.max(nums.iter().copied().max().unwrap_or(0));
			let hint = if most < 1 << 8 { 0 } else if most < 1 << 16 { 1 } else { 2 };
			head.extend((info | hint << 2).to_le_bytes());
			let mut num = |v: usize| head.extend(&(v as u32).to_le_bytes()[..1 << hint]);
			nums.into_iter().for_each(&mut num);
			num(name.len());
			head.extend(name.as_bytes());
			if m == 0xff {
				head.extend(&(meta.len() as u32).to_le_bytes()[..1 << hint]);
				head.extend(meta.as_bytes());
			}
		}
		if !head.is_empty() {
			places.push(self.block(&[&head])?);
		}
		self.group(&places)
	}
	fn object(&mut self, n: Node) -> Result<u64> {
		let mut places = vec![self.props(n.props)?];
		let mut head = Vec::new();
		for k in n.kids {
			let m = self.meta(&k.meta);
			head.extend((k.name.len() as u32).to_le_bytes());
			head.extend(k.name.as_bytes());
			head.push(m as u8);
			if m == 0xff {
				head.extend((k.meta.len() as u32).to_le_bytes());
				head.extend(k.meta.as_bytes());
			}
			places.push(self.object(k)?);
		}
		let h = [hash(&head), hash(&places.iter().flat_map(|p| p.to_le_bytes()).collect::<Vec<_>>())].concat();
		places.push(self.block(&[&head, &h])?);
		self.group(&places)
	}
	pub fn close(mut self, top: Node, about: &str) -> Result<W> {
		let version = self.block(&[&0u32.to_le_bytes()])?;
		let library = self.block(&[&10805u32.to_le_bytes()])?;
		let top = self.object(top)?;
		let about = self.block(&[about.as_bytes()])?;
		let mut t = Vec::new();
		for (x, n) in self.times.iter().zip(&self.most) {
			t.extend((*n as u32).to_le_bytes());
			t.extend(x.cycle.to_le_bytes());
			t.extend((x.stored.len() as u32).to_le_bytes());
			x.stored.iter().for_each(|v| t.extend(v.to_le_bytes()));
		}
		let t = self.block(&[&t])?;
		let m: Vec<u8> = self.metas[1..].iter().flat_map(|m| std::iter::once(m.len() as u8).chain(m.bytes())).collect();
		let m = self.block(&[&m])?;
		let root = self.group(&[version, library, top, about, t, m])?;
		self.w.seek(SeekFrom::Start(5))?;
		self.w.write_all(&[0xff])?;
		self.w.seek(SeekFrom::Start(8))?;
		self.w.write_all(&root.to_le_bytes())?;
		self.w.flush()?;
		Ok(self.w)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn sample(v: &[f32]) -> Vec<u8> {
		bytemuck::cast_slice(v).to_vec()
	}
	#[test]
	fn samples_come_back() {
		let mut p = Pen::new(std::io::Cursor::new(Vec::new()), vec![Times { cycle: 1.0, stored: vec![0.0] }, Times { cycle: 1.0 / 24.0, stored: vec![0.5] }]).unwrap();
		// still, moving all the time, moving only in the middle
		let runs: [&[f32]; 3] = [&[1.0; 6], &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0], &[1.0, 1.0, 2.0, 2.0, 3.0, 3.0]];
		let mut l = Vec::new();
		for (k, r) in runs.iter().enumerate() {
			for array in [false, true] {
				let mut t = Track::new(&format!("t{k}{array}"), if array { "geoScope=vtx" } else { "" }, array, Pod::F32, 3, 1);
				r.iter().for_each(|v| p.put(&mut t, &sample(&[*v, 0.0, -v])).unwrap());
				l.push(Branch::Track(t));
			}
		}
		let mut s = Track::new("words", "", false, Pod::Text, 1, 0);
		p.put(&mut s, b"hello\0").unwrap();
		let long = "x".repeat(300);
		let kid = Node { name: "Kid".into(), meta: "schema=Some;a=b".into(), props: vec![Branch::Compound { name: ".geom".into(), meta: long.clone(), kids: l }, Branch::Track(s)], kids: vec![] };
		let b = p.close(Node { name: "ABC".into(), meta: String::new(), props: vec![], kids: vec![kid] }, "_ai_Application=test").unwrap().into_inner();
		let f = File::open(b.clone()).unwrap();
		assert_eq!(f.about, "_ai_Application=test");
		assert_eq!(f.times[1].at(3), 0.5 + 3.0 / 24.0);
		let k = &f.top.kids[0];
		assert_eq!((k.name.as_str(), k.schema(), meta(&k.meta, "a")), ("Kid", "Some", Some("b")));
		let g = k.prop(".geom").unwrap();
		assert_eq!(g.meta, long);
		assert_eq!(f.texts(k.prop("words").unwrap().values().unwrap(), 0).unwrap(), ["hello"]);
		for (k, r) in runs.iter().enumerate() {
			for array in [false, true] {
				let v = g.prop(&format!("t{k}{array}")).unwrap().values().unwrap();
				assert_eq!((v.count, v.extent, v.times, v.still()), (6, 3, 1, k == 0));
				let got: Vec<f32> = (0..6).map(|i| f.floats(v, i).unwrap()[0]).collect();
				assert_eq!(got, *r);
			}
		}
		// broken files end in a message
		for cut in [17, 40, 200, b.len() / 2, b.len() - 9] {
			let _ = File::open(b[..cut].to_vec()).err();
		}
		for i in (16..b.len()).step_by(7) {
			let mut c = b.clone();
			c[i] ^= 0xff;
			if let Ok(f) = File::open(c) {
				f.top.kids.iter().flat_map(|k| &k.props).flat_map(|p| p.kids()).filter_map(|p| p.values()).for_each(|v| {
					let _ = f.floats(v, 1);
				});
			}
		}
	}
	#[test]
	fn hashes_are_the_known_ones() {
		// values of the reference implementation, seed 0
		let hex = |b: &[u8]| hash(b).iter().map(|v| format!("{v:02x}")).collect::<String>();
		assert_eq!(hex(b""), "00000000000000000000000000000000");
		assert_eq!(hex(b"hello"), "029bbd41b3a7d8cb191dae486a901e5b");
	}
}
