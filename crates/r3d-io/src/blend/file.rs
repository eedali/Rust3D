//! The container of a .blend file. The file describes its own structs (DNA), so every version can be read by name.
use anyhow::{Context, Result, bail, ensure};
use rustc_hash::FxHashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

struct Field {
	name: String,
	ty: u16,
	pointer: bool,
	offset: usize,
	/// size of one element
	size: usize,
	count: usize,
}
struct Struct {
	ty: u16,
	fields: Vec<Field>,
	names: FxHashMap<String, usize>,
}
struct Block {
	code: [u8; 4],
	/// address in the memory of the program that wrote the file; pointers name things by it
	old: u64,
	st: u32,
	count: usize,
	start: usize,
	len: usize,
	/// number of the datablock this belongs to
	part: u32,
}
/// What one file holds.
struct Part {
	data: Vec<u8>,
	version: u32,
	dir: PathBuf,
	blocks: Vec<Block>,
	/// datablocks by address
	ids: FxHashMap<u64, u32>,
	/// what belongs to a datablock: the same address may be used again in another one
	at: FxHashMap<(u32, u64), u32>,
	types: Vec<String>,
	sizes: Vec<usize>,
	structs: Vec<Struct>,
	by_type: FxHashMap<u16, usize>,
	wide: bool,
	/// blocks that only name something in another file -> file and block there
	links: FxHashMap<u32, (u32, u32)>,
}
/// A file with all files it takes something from. A pointer to a linked datablock leads straight into the other file.
pub struct File {
	parts: Vec<Part>,
	/// what the file is called, without the ending
	pub stem: String,
	/// files that are missing
	pub notes: Vec<String>,
}
/// One plain value somewhere in the file.
#[derive(Clone, Copy)]
pub struct Leaf<'a> {
	pub ty: &'a str,
	pub pointer: bool,
	pub offset: usize,
	pub count: usize,
	pub size: usize,
	st: Option<usize>,
}
/// A struct in the file.
#[derive(Clone, Copy)]
pub struct At<'a> {
	f: &'a File,
	/// number of the file
	n: u32,
	st: usize,
	pub o: usize,
	part: u32,
}

fn open(mut b: Vec<u8>) -> Result<Vec<u8>> {
	if b.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
		let mut out = Vec::new();
		// many frames are written, one after the other
		zstd::stream::read::Decoder::new(&b[..])?.read_to_end(&mut out).context("the compressed file is damaged")?;
		b = out;
	} else if b.starts_with(&[0x1f, 0x8b]) {
		bail!("this .blend is packed with gzip (versions before 3.0); open and save it once with a newer version");
	}
	Ok(b)
}
fn four(b: &[u8], o: usize) -> Result<u32> {
	Ok(u32::from_le_bytes(b.get(o..o + 4).context("the file ends early")?.try_into().unwrap()))
}
fn eight(b: &[u8], o: usize) -> Result<u64> {
	Ok(u64::from_le_bytes(b.get(o..o + 8).context("the file ends early")?.try_into().unwrap()))
}

/// The same address in two files is not the same thing.
fn mix(file: u32, address: u64) -> u64 {
	if address == 0 { 0 } else { address ^ (file as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) }
}
impl File {
	pub fn open(path: &Path) -> Result<File> {
		let mut f = File { parts: vec![Part::open(path)?], stem: path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), notes: vec![] };
		let mut known: Vec<PathBuf> = vec![path.canonicalize().unwrap_or(path.into())];
		let mut missing: FxHashMap<PathBuf, usize> = FxHashMap::default();
		let mut i = 0;
		while i < f.parts.len() {
			let mut last = 0;
			let named: Vec<(u32, String, PathBuf)> = f.parts[i]
				.blocks
				.iter()
				.enumerate()
				.filter_map(|(k, b)| {
					if b.code.starts_with(b"LI") {
						last = b.old;
					}
					let a = f.first(i as u32, b).filter(|_| &b.code == b"ID\0\0")?;
					// it stands behind its library
					let l = a.ptr("lib").or_else(|| f.at(i as u32, 0, last))?;
					Some((k as u32, a.str("name"), l.file(&l.str(if l.has("filepath") { "filepath" } else { "name" }))))
				})
				.collect();
			for (k, name, path) in named {
				let real = path.canonicalize().unwrap_or(path.clone());
				let n = known.iter().position(|p| *p == real).or_else(|| {
					if missing.contains_key(&path) || f.parts.len() > 500 {
						return None;
					}
					f.parts.push(Part::open(&path).ok()?);
					known.push(real);
					Some(known.len() - 1)
				});
				let there = n.and_then(|n| f.parts[n].blocks.iter().position(|b| name.as_bytes().starts_with(&b.code[..2]) && f.first(n as u32, b).is_some_and(|a| a.str(if a.name() == "ID" { "name" } else { "id.name" }) == name)).map(|b| (n as u32, b as u32)));
				match there {
					Some(t) if t != (i as u32, k) => drop(f.parts[i].links.insert(k, t)),
					_ => *missing.entry(path).or_default() += 1,
				}
			}
			i += 1;
		}
		let mut l: Vec<_> = missing.into_iter().map(|(p, n)| format!("linked from {}: {n} things were not found", p.display())).collect();
		l.sort();
		f.notes = l;
		Ok(f)
	}
	/// First struct of a block.
	fn first(&self, n: u32, b: &Block) -> Option<At<'_>> {
		let (p, st) = (&self.parts[n as usize], b.st as usize);
		(st < p.structs.len() && b.len >= p.sizes[p.structs[st].ty as usize] && b.len > 0).then_some(At { f: self, n, st, o: b.start, part: b.part })
	}
	/// Where a pointer inside of a datablock really leads.
	fn find(&self, n: u32, part: u32, address: u64) -> Option<(u32, &Block)> {
		let mut n = n;
		let mut i = self.parts[n as usize].near(part, address)?;
		for _ in 0..16 {
			let Some(t) = self.parts[n as usize].links.get(&i) else { break };
			(n, i) = *t;
		}
		Some((n, &self.parts[n as usize].blocks[i as usize]))
	}
	fn at(&self, n: u32, part: u32, address: u64) -> Option<At<'_>> {
		self.find(n, part, address).and_then(|(n, b)| self.first(n, b))
	}
	/// A datablock by its key.
	pub fn block(&self, key: u64) -> Option<At<'_>> {
		(0..self.parts.len() as u32).find_map(|n| {
			let p = &self.parts[n as usize];
			p.ids.get(&mix(n, key)).and_then(|i| self.first(n, &p.blocks[*i as usize]))
		})
	}
	/// Datablocks of the file itself by their two letters.
	pub fn ids(&self, code: &str) -> impl Iterator<Item = At<'_>> {
		let mut c = [0; 4];
		c[..code.len()].copy_from_slice(code.as_bytes());
		self.parts[0].blocks.iter().filter(move |b| b.code == c).filter_map(|b| self.first(0, b))
	}
}
impl Part {
	fn open(path: &Path) -> Result<Part> {
		let data = open(std::fs::read(path).with_context(|| path.display().to_string())?)?;
		ensure!(data.starts_with(b"BLEND") && data.len() > 17, "this is not a .blend file");
		// seven letters, then "-v405" or "17-01v0502"
		let newer = data[7].is_ascii_digit();
		let head = if newer { std::str::from_utf8(&data[7..9])?.parse::<usize>().context("an unknown kind of .blend file")? } else { 12 };
		let wide = newer || data[7] == b'-';
		let v = data[..head].iter().position(|c| *c == b'v').context("the file was written on a machine with another byte order")?;
		let version = std::str::from_utf8(&data[v + 1..head])?.trim().parse::<u32>().context("no version in the file")?;
		let (mut p, mut blocks, mut at) = (head, Vec::new(), FxHashMap::default());
		let (mut ids, mut part) = (FxHashMap::default(), 0);
		let mut dna = None;
		loop {
			let code: [u8; 4] = data.get(p..p + 4).context("the file ends early")?.try_into().unwrap();
			let (len, old, st, count, h) = if newer {
				(eight(&data, p + 16)? as usize, eight(&data, p + 8)?, four(&data, p + 4)?, eight(&data, p + 24)? as usize, 32)
			} else if wide {
				(four(&data, p + 4)? as usize, eight(&data, p + 8)?, four(&data, p + 16)?, four(&data, p + 20)? as usize, 24)
			} else {
				(four(&data, p + 4)? as usize, four(&data, p + 8)? as u64, four(&data, p + 12)?, four(&data, p + 16)? as usize, 20)
			};
			if &code == b"ENDB" {
				break;
			}
			let start = p + h;
			ensure!(start.checked_add(len).is_some_and(|e| e <= data.len()), "the file ends early");
			if &code == b"DNA1" {
				dna = Some((start, len));
			}
			let i = blocks.len() as u32;
			if &code != b"DATA" {
				part += 1;
				ids.entry(old).or_insert(i);
			}
			at.entry((part, old)).or_insert(i);
			blocks.push(Block { code, old, st, count, start, len, part });
			p = start + len;
		}
		let (o, len) = dna.context("the file does not describe its data")?;
		let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
		let mut f = Part { data, version, dir, blocks, ids, at, types: vec![], sizes: vec![], structs: vec![], by_type: Default::default(), wide, links: Default::default() };
		f.read_dna(o, len)?;
		Ok(f)
	}
	fn read_dna(&mut self, o: usize, len: usize) -> Result<()> {
		let b = &self.data[..o + len];
		let align = |p: usize| o + (p - o).next_multiple_of(4);
		let tag = |p: usize, t: &[u8; 4]| -> Result<()> {
			ensure!(b.get(p..p + 4) == Some(t), "the description of the data is damaged");
			Ok(())
		};
		let strings = |mut p: usize| -> Result<(Vec<String>, usize)> {
			let n = four(b, p + 4)? as usize;
			p += 8;
			let mut l = Vec::with_capacity(n.min(1 << 16));
			for _ in 0..n {
				let e = b[p..].iter().position(|c| *c == 0).context("the description of the data is damaged")?;
				l.push(String::from_utf8_lossy(&b[p..p + e]).into_owned());
				p += e + 1;
			}
			Ok((l, align(p)))
		};
		tag(o, b"SDNA")?;
		tag(o + 4, b"NAME")?;
		let (names, p) = strings(o + 4)?;
		tag(p, b"TYPE")?;
		let (types, mut p) = strings(p)?;
		tag(p, b"TLEN")?;
		p += 4;
		let short = |p: usize| -> Result<u16> { Ok(u16::from_le_bytes(b.get(p..p + 2).context("the description of the data is damaged")?.try_into().unwrap())) };
		let sizes = (0..types.len()).map(|i| short(p + 2 * i).map(usize::from)).collect::<Result<Vec<_>>>()?;
		p = align(p + 2 * types.len());
		tag(p, b"STRC")?;
		let n = four(b, p + 4)? as usize;
		p += 8;
		let ptr = if self.wide { 8 } else { 4 };
		let mut structs = Vec::with_capacity(n.min(1 << 16));
		for _ in 0..n {
			let (ty, k) = (short(p)?, short(p + 2)? as usize);
			p += 4;
			let mut s = Struct { ty, fields: Vec::with_capacity(k), names: Default::default() };
			let mut at = 0;
			for _ in 0..k {
				let (t, c) = (short(p)?, short(p + 2)?);
				p += 4;
				let full = names.get(c as usize).context("the description of the data is damaged")?;
				let pointer = full.starts_with('*') || full.starts_with('(');
				let count: usize = full.split('[').skip(1).filter_map(|x| x.trim_end_matches([']', ')']).parse::<usize>().ok()).product();
				let size = if pointer { ptr } else { *sizes.get(t as usize).context("the description of the data is damaged")? };
				let name = full.trim_start_matches(['*', '(']).split(['[', ')']).next().unwrap_or("").to_string();
				s.names.insert(name.clone(), s.fields.len());
				s.fields.push(Field { name, ty: t, pointer, offset: at, size, count });
				at += size * count;
			}
			structs.push(s);
		}
		self.by_type = structs.iter().enumerate().map(|(i, s)| (s.ty, i)).collect();
		(self.types, self.sizes, self.structs) = (types, sizes, structs);
		Ok(())
	}
	/// What a pointer inside of a datablock means.
	fn near(&self, part: u32, address: u64) -> Option<u32> {
		if address == 0 {
			return None;
		}
		self.at.get(&(part, address)).or_else(|| self.ids.get(&address)).copied()
	}
}

impl<'a> At<'a> {
	fn p(&self) -> &'a Part {
		&self.f.parts[self.n as usize]
	}
	/// All bytes of the file this is in.
	pub fn data(&self) -> &'a [u8] {
		&self.p().data
	}
	/// Version of the program that wrote it: 502 is 5.2.
	pub fn version(&self) -> u32 {
		self.p().version
	}
	/// A path as the file has it: "//" means its own folder.
	pub fn file(&self, path: &str) -> PathBuf {
		match path.strip_prefix("//") {
			Some(r) => self.p().dir.join(r.replace('\\', "/")),
			None => path.into(),
		}
	}
	/// Order in the file.
	pub fn order(&self) -> (u32, usize) {
		(self.n, self.o)
	}
	pub fn name(&self) -> &'a str {
		&self.p().types[self.p().structs[self.st].ty as usize]
	}
	pub fn size(&self) -> usize {
		self.p().sizes[self.p().structs[self.st].ty as usize]
	}
	/// `a.b[2].c` inside this struct, or `x>b` behind the pointer x.
	pub fn leaf(&self, path: &str) -> Option<Leaf<'a>> {
		if let Some((p, rest)) = path.split_once('>') {
			return self.ptr(p)?.leaf(rest);
		}
		let (mut st, mut o) = (self.st, self.o);
		let mut parts = path.split('.').peekable();
		loop {
			let p = parts.next()?;
			let (n, i) = match p.split_once('[') {
				Some((n, i)) => (n, i.trim_end_matches(']').parse::<usize>().ok()?),
				None => (p, 0),
			};
			let s = &self.p().structs[st];
			let f = &s.fields[*s.names.get(n)?];
			if i >= f.count.max(1) {
				return None;
			}
			debug_assert_eq!(f.name, n);
			o += f.offset + i * f.size;
			let inner = if f.pointer { None } else { self.p().by_type.get(&f.ty).copied() };
			if parts.peek().is_none() {
				return (o + f.size <= self.p().data.len()).then_some(Leaf { ty: &self.p().types[f.ty as usize], pointer: f.pointer, offset: o, count: f.count - i, size: f.size, st: inner });
			}
			st = inner?;
		}
	}
	pub fn has(&self, path: &str) -> bool {
		self.leaf(path).is_some()
	}
	fn number(&self, l: Leaf<'a>, i: usize) -> Option<f64> {
		if i >= l.count || l.pointer {
			return None;
		}
		let o = l.offset + i * l.size;
		let b = self.p().data.get(o..o + l.size)?;
		Some(match l.ty {
			"float" => f32::from_le_bytes(b.try_into().ok()?) as f64,
			"double" => f64::from_le_bytes(b.try_into().ok()?),
			"int" => i32::from_le_bytes(b.try_into().ok()?) as f64,
			"short" => i16::from_le_bytes(b.try_into().ok()?) as f64,
			"ushort" => u16::from_le_bytes(b.try_into().ok()?) as f64,
			"char" | "int8_t" => b[0] as i8 as f64,
			"uchar" | "uint8_t" | "bool" => b[0] as f64,
			"int64_t" => i64::from_le_bytes(b.try_into().ok()?) as f64,
			"uint64_t" => u64::from_le_bytes(b.try_into().ok()?) as f64,
			_ => return None,
		})
	}
	pub fn num(&self, path: &str) -> Option<f64> {
		self.number(self.leaf(path)?, 0)
	}
	pub fn f(&self, path: &str) -> f32 {
		self.num(path).unwrap_or(0.0) as f32
	}
	pub fn i(&self, path: &str) -> i64 {
		self.num(path).unwrap_or(0.0) as i64
	}
	/// `n` numbers that follow each other, also over several fields (r, g, b).
	pub fn floats<const N: usize>(&self, path: &str) -> Option<[f32; N]> {
		let l = self.leaf(path)?;
		let mut r = [0.0; N];
		for (i, r) in r.iter_mut().enumerate() {
			let o = l.offset + i * 4;
			*r = if l.ty == "float" { f32::from_le_bytes(self.p().data.get(o..o + 4)?.try_into().ok()?) } else { self.number(l, i)? as f32 };
		}
		Some(r)
	}
	pub fn str(&self, path: &str) -> String {
		let Some(l) = self.leaf(path) else { return String::new() };
		let b = if l.pointer {
			match self.behind(l) {
				Some(b) => &self.p().data[b.start..b.start + b.len],
				None => return String::new(),
			}
		} else {
			&self.p().data[l.offset..l.offset + l.count]
		};
		String::from_utf8_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())]).into_owned()
	}
	fn address(&self, l: Leaf<'a>) -> u64 {
		self.number_at(l.offset)
	}
	fn number_at(&self, o: usize) -> u64 {
		if self.p().wide { eight(&self.p().data, o).unwrap_or(0) } else { four(&self.p().data, o).unwrap_or(0) as u64 }
	}
	/// The block a pointer leads to, in this file.
	fn behind(&self, l: Leaf<'a>) -> Option<&'a Block> {
		self.p().near(self.part, self.address(l)).map(|i| &self.p().blocks[i as usize])
	}
	fn pointer(&self, path: &str) -> Option<Leaf<'a>> {
		self.leaf(path).filter(|l| l.pointer)
	}
	/// A name for what a pointer leads to: a key to find the same thing again.
	pub fn key(&self, path: &str) -> u64 {
		self.pointer(path).map_or(0, |l| self.key_of(self.address(l)))
	}
	fn key_of(&self, address: u64) -> u64 {
		if !self.p().links.is_empty()
			&& let Some((n, b)) = self.f.find(self.n, self.part, address).filter(|x| x.0 != self.n)
		{
			return mix(n, b.old);
		}
		mix(self.n, address)
	}
	pub fn ptr(&self, path: &str) -> Option<At<'a>> {
		self.f.at(self.n, self.part, self.address(self.pointer(path)?))
	}
	/// Bytes behind a pointer.
	pub fn raw(&self, path: &str) -> &'a [u8] {
		self.pointer(path).and_then(|l| self.behind(l)).map_or(&[], |b| &self.p().data[b.start..b.start + b.len])
	}
	/// All structs of an array behind a pointer.
	pub fn array(&self, path: &str) -> Vec<At<'a>> {
		let Some(b) = self.pointer(path).and_then(|l| self.behind(l)) else { return vec![] };
		let Some(a) = self.f.first(self.n, b) else { return vec![] };
		(0..b.count.min(b.len / a.size().max(1))).map(|i| At { o: a.o + i * a.size(), ..a }).collect()
	}
	/// The structs an array of pointers points to.
	pub fn pointers(&self, path: &str, n: usize) -> Vec<Option<At<'a>>> {
		self.addresses(path, n).into_iter().map(|k| self.f.at(self.n, self.part, k)).collect()
	}
	fn addresses(&self, path: &str, n: usize) -> Vec<u64> {
		let w = if self.p().wide { 8 } else { 4 };
		self.raw(path).chunks_exact(w).take(n).map(|c| if w == 8 { u64::from_le_bytes(c.try_into().unwrap()) } else { u32::from_le_bytes(c.try_into().unwrap()) as u64 }).collect()
	}
	/// Address of this very struct.
	pub fn address_of(&self) -> u64 {
		let l = &self.p().blocks;
		let i = l.partition_point(|b| b.start <= self.o);
		i.checked_sub(1).map_or(0, |i| mix(self.n, l[i].old + (self.o - l[i].start) as u64))
	}
	/// Members of a linked list.
	pub fn list(&self, path: &str) -> Vec<At<'a>> {
		let mut out = Vec::new();
		let mut k = self.pointer(&format!("{path}.first")).map_or(0, |l| self.address(l));
		// every member starts with the address of the next one
		while let Some(a) = self.p().near(self.part, k).and_then(|b| self.f.first(self.n, &self.p().blocks[b as usize])) {
			out.push(a);
			k = self.number_at(a.o);
			if out.len() > 1 << 24 {
				break;
			}
		}
		out
	}
	/// A struct inside this one, or behind it.
	pub fn part(&self, path: &str) -> Option<At<'a>> {
		let l = self.leaf(path)?;
		if l.pointer { self.ptr(path) } else { Some(At { st: l.st?, o: l.offset, ..*self }) }
	}
	/// Name of a datablock without its two letters.
	pub fn id(&self) -> String {
		// a linked block whose file is missing only has its name
		self.str(if self.name() == "ID" { "name" } else { "id.name" }).get(2..).unwrap_or("").to_string()
	}
}
