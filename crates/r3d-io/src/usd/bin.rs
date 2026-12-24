//! `.usdc`, the binary "crate" form: tables of tokens, paths, fields and specs, with the values between them.
use super::{Edit, Layer, Prim, Prop, Ref, Spec, V};
use anyhow::{Context, Result, bail, ensure};
use rustc_hash::FxHashMap;
use std::sync::Arc;

pub const MAGIC: &[u8] = b"PXR-USDC";
const ARRAY: u64 = 1 << 63;
const INLINE: u64 = 1 << 62;
const PACKED: u64 = 1 << 61;
/// Shorter arrays are never packed.
const SHORT: usize = 16;

/// Kinds of values.
mod t {
	pub const BOOL: u8 = 1;
	pub const UCHAR: u8 = 2;
	pub const INT: u8 = 3;
	pub const UINT: u8 = 4;
	pub const INT64: u8 = 5;
	pub const UINT64: u8 = 6;
	pub const HALF: u8 = 7;
	pub const FLOAT: u8 = 8;
	pub const DOUBLE: u8 = 9;
	pub const STRING: u8 = 10;
	pub const TOKEN: u8 = 11;
	pub const ASSET: u8 = 12;
	pub const MATRIX2D: u8 = 13;
	pub const MATRIX3D: u8 = 14;
	pub const MATRIX4D: u8 = 15;
	pub const QUATD: u8 = 16;
	pub const QUATF: u8 = 17;
	pub const VEC2D: u8 = 19;
	pub const VEC4I: u8 = 30;
	pub const DICT: u8 = 31;
	pub const TOKEN_OP: u8 = 32;
	pub const STRING_OP: u8 = 33;
	pub const PATH_OP: u8 = 34;
	pub const REF_OP: u8 = 35;
	pub const PATHS: u8 = 40;
	pub const TOKENS: u8 = 41;
	pub const SPECIFIER: u8 = 42;
	pub const VARIABILITY: u8 = 44;
	pub const VARIANTS: u8 = 45;
	pub const SAMPLES: u8 = 46;
	pub const PAYLOAD: u8 = 47;
	pub const DOUBLES: u8 = 48;
	pub const OFFSETS: u8 = 49;
	pub const STRINGS: u8 = 50;
	pub const BLOCK: u8 = 51;
	pub const VALUE: u8 = 52;
	pub const PAYLOAD_OP: u8 = 55;
	pub const TIMECODE: u8 = 56;
	pub const BLOCK2: u8 = 60;
}
/// Kinds of specs.
mod sp {
	pub const ATTRIBUTE: i32 = 1;
	pub const PRIM: i32 = 6;
	pub const ROOT: i32 = 7;
	pub const RELATION: i32 = 8;
	pub const VARIANT: i32 = 10;
	pub const VARIANT_SET: i32 = 11;
}

// ---- packing
fn unlz4(b: &[u8], most: usize, out: &mut Vec<u8>) -> Result<()> {
	let start = out.len();
	let mut i = 0;
	let long = |i: &mut usize, mut n: usize| -> Result<usize> {
		if n == 15 {
			loop {
				let c = *b.get(*i).context("packed data ends early")?;
				*i += 1;
				n += c as usize;
				if c != 255 {
					break;
				}
			}
		}
		Ok(n)
	};
	while i < b.len() {
		let k = b[i];
		i += 1;
		let n = long(&mut i, (k >> 4) as usize)?;
		out.extend_from_slice(b.get(i..i + n).context("packed data ends early")?);
		i += n;
		if i >= b.len() {
			break;
		}
		let far = u16::from_le_bytes([b[i], *b.get(i + 1).context("packed data ends early")?]) as usize;
		i += 2;
		let n = long(&mut i, (k & 15) as usize)? + 4;
		ensure!(far > 0 && far <= out.len() - start && out.len() - start + n <= most, "packed data is broken");
		let from = out.len() - far;
		if far >= n {
			out.extend_from_within(from..from + n);
		} else {
			(0..n).for_each(|k| out.push(out[from + k]));
		}
	}
	ensure!(out.len() - start <= most, "packed data is larger than it says");
	Ok(())
}
fn lz4(b: &[u8]) -> Vec<u8> {
	let mut o = Vec::with_capacity(b.len() / 2 + 16);
	let put = |o: &mut Vec<u8>, words: &[u8], copy: Option<(usize, usize)>| {
		let n = words.len();
		let m = copy.map_or(0, |c| c.1 - 4);
		o.push((n.min(15) << 4 | m.min(15)) as u8);
		let long = |o: &mut Vec<u8>, n: usize| {
			if n >= 15 {
				let mut r = n - 15;
				while r >= 255 {
					o.push(255);
					r -= 255;
				}
				o.push(r as u8);
			}
		};
		long(o, n);
		o.extend_from_slice(words);
		if let Some((far, _)) = copy {
			o.extend((far as u16).to_le_bytes());
			long(o, m);
		}
	};
	let mut last = vec![u32::MAX; 1 << 14];
	let (mut i, mut done) = (0usize, 0usize);
	// the format wants the last 5 bytes as they are, and no copy to start in the last 12
	while i + 12 < b.len() {
		let v = u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
		let h = (v.wrapping_mul(2654435761) >> 18) as usize;
		let p = std::mem::replace(&mut last[h], i as u32) as usize;
		if p != u32::MAX as usize && i - p < 65536 && b[p..p + 4] == b[i..i + 4] {
			let most = b.len() - 5 - i;
			let n = 4 + (4..most).take_while(|k| b[p + k] == b[i + k]).count();
			put(&mut o, &b[done..i], Some((i - p, n)));
			i += n;
			done = i;
		} else {
			// run faster over what does not repeat
			i += 1 + ((i - done) >> 6);
		}
	}
	put(&mut o, &b[done..], None);
	o
}
/// One byte with the number of blocks stands before the blocks.
fn unpack(b: &[u8], size: usize) -> Result<Vec<u8>> {
	let (n, b) = b.split_first().context("packed data is empty")?;
	let mut o = Vec::with_capacity(size.min(b.len().saturating_mul(255)));
	if *n == 0 {
		unlz4(b, size, &mut o)?;
		return Ok(o);
	}
	let mut i = 0;
	for _ in 0..*n {
		let l = i32::from_le_bytes(b.get(i..i + 4).context("packed data ends early")?.try_into()?).max(0) as usize;
		unlz4(b.get(i + 4..i + 4 + l).context("packed data ends early")?, 0x7E00_0000, &mut o)?;
		i += 4 + l;
	}
	Ok(o)
}
fn packed(b: &[u8]) -> Vec<u8> {
	let mut o = vec![0];
	o.extend(lz4(b));
	o
}
/// Whole numbers as steps from one to the next, with two bits each that say how long the step is.
fn unpack_ints(b: &[u8], n: usize, wide: bool) -> Result<Vec<i64>> {
	if n == 0 {
		return Ok(vec![]);
	}
	let w = if wide { 8 } else { 4 };
	let codes = (n * 2).div_ceil(8);
	let b = unpack(b, w + codes + n * w)?;
	let get = |i: usize, n: usize| -> Result<i64> {
		let s = b.get(i..i + n).context("packed numbers end early")?;
		Ok(match n { 1 => s[0] as i8 as i64, 2 => i16::from_le_bytes(s.try_into()?) as i64, 4 => i32::from_le_bytes(s.try_into()?) as i64, _ => i64::from_le_bytes(s.try_into()?) })
	};
	let common = get(0, w)?;
	let mut at = w + codes;
	let mut o = Vec::with_capacity(n);
	let mut v = 0i64;
	for i in 0..n {
		let c = b.get(w + i / 4).context("packed numbers end early")? >> (2 * (i % 4)) & 3;
		let size = if wide { [0, 2, 4, 8] } else { [0, 1, 2, 4] }[c as usize];
		v = v.wrapping_add(if c == 0 { common } else { get(at, size)? });
		if !wide {
			v = v as i32 as i64;
		}
		at += size;
		o.push(v);
	}
	Ok(o)
}
fn packed_ints(l: impl Iterator<Item = i32> + Clone) -> Vec<u8> {
	let mut last = 0i32;
	let steps: Vec<i32> = l.map(|v| v.wrapping_sub(std::mem::replace(&mut last, v))).collect();
	let mut count: FxHashMap<i32, usize> = FxHashMap::default();
	steps.iter().for_each(|s| *count.entry(*s).or_default() += 1);
	let common = count.iter().max_by_key(|c| (*c.1, *c.0)).map_or(0, |c| *c.0);
	let mut o = common.to_le_bytes().to_vec();
	let codes = (steps.len() * 2).div_ceil(8);
	o.resize(4 + codes, 0);
	for (i, s) in steps.iter().enumerate() {
		let c = if *s == common {
			0
		} else if let Ok(v) = i8::try_from(*s) {
			o.push(v as u8);
			1
		} else if let Ok(v) = i16::try_from(*s) {
			o.extend(v.to_le_bytes());
			2
		} else {
			o.extend(s.to_le_bytes());
			3
		};
		o[4 + i / 4] |= c << (2 * (i % 4));
	}
	packed(&o)
}
fn to_half(v: f32) -> u16 {
	let s = ((v.to_bits() >> 16) & 0x8000) as u16;
	let a = v.abs();
	s | if a.is_nan() {
		0x7e00
	} else if a >= 65520.0 {
		0x7c00
	} else if a < 6.103_515_6e-5 {
		(a * 16_777_216.0).round_ties_even() as u16
	} else {
		// round the last 13 of 23 digits away; what spills over raises the exponent
		let b = a.to_bits() - (112 << 23);
		let (k, rest) = (b >> 13, b & 0x1fff);
		(k + (rest > 0x1000 || rest == 0x1000 && k & 1 == 1) as u32) as u16
	}
}
fn half(b: u16) -> f32 {
	let (s, e, m) = ((b >> 15) as u32, (b >> 10 & 31) as i32, (b & 1023) as f32);
	let v = match e { 0 => m * 2f32.powi(-24), 31 if m == 0.0 => f32::INFINITY, 31 => f32::NAN, e => (1.0 + m / 1024.0) * 2f32.powi(e - 15) };
	if s == 1 { -v } else { v }
}

// ---- reading
struct In<'a> {
	b: &'a [u8],
	version: (u8, u8),
	tokens: Vec<String>,
	strings: Vec<u32>,
	paths: Vec<Node>,
	made: FxHashMap<u64, V>,
	depth: usize,
}
#[derive(Default, Clone)]
struct Node {
	name: String,
	prop: bool,
	parent: Option<usize>,
	kids: Vec<usize>,
	full: String,
}
struct Cur<'a> {
	b: &'a [u8],
	i: usize,
}
impl<'a> Cur<'a> {
	fn take(&mut self, n: usize) -> Result<&'a [u8]> {
		let r = self.b.get(self.i..self.i.saturating_add(n)).context("the file ends early")?;
		self.i += n;
		Ok(r)
	}
	fn u32(&mut self) -> Result<u32> {
		Ok(u32::from_le_bytes(self.take(4)?.try_into()?))
	}
	fn u64(&mut self) -> Result<u64> {
		Ok(u64::from_le_bytes(self.take(8)?.try_into()?))
	}
	fn f64(&mut self) -> Result<f64> {
		Ok(f64::from_le_bytes(self.take(8)?.try_into()?))
	}
	/// A number of things that take at least `size` bytes each.
	fn count(&mut self, size: usize) -> Result<usize> {
		let n = self.u64()? as usize;
		ensure!(n.saturating_mul(size) <= self.b.len() - self.i, "a list of the file is longer than the file");
		Ok(n)
	}
	fn ints(&mut self, n: usize) -> Result<Vec<i64>> {
		let size = self.u64()? as usize;
		let b = self.take(size)?;
		ensure!(n / 1024 <= size, "a list of the file is longer than the file");
		unpack_ints(b, n, false)
	}
}

pub fn parse(b: &[u8]) -> Result<Layer> {
	ensure!(b.starts_with(MAGIC) && b.len() > 88, "this is not a binary USD file");
	let version = (b[8], b[9]);
	ensure!(version.0 == 0 && version.1 >= 4, "USD crate version {}.{} is not read; open and save it with a newer program", version.0, version.1);
	let mut c = Cur { b, i: u64::from_le_bytes(b[16..24].try_into()?) as usize };
	let mut s: FxHashMap<String, usize> = FxHashMap::default();
	for _ in 0..c.count(32)? {
		let name = String::from_utf8_lossy(c.take(16)?).trim_end_matches('\0').to_string();
		s.insert(name, c.u64()? as usize);
		c.u64()?;
	}
	let at = |k: &str| s.get(k).map(|i| Cur { b, i: *i }).with_context(|| format!("the file has no {k}"));
	let mut c = at("TOKENS")?;
	let n = c.u64()? as usize;
	let (size, small) = (c.u64()? as usize, c.u64()? as usize);
	let text = unpack(c.take(small)?, size)?;
	let tokens: Vec<String> = text.split(|b| *b == 0).take(n).map(|t| String::from_utf8_lossy(t).into_owned()).collect();
	ensure!(tokens.len() == n, "the names of the file are broken");
	let mut c = at("STRINGS")?;
	let n = c.count(4)?;
	let strings = (0..n).map(|_| c.u32()).collect::<Result<_>>()?;
	let mut c = at("FIELDS")?;
	let n = c.u64()? as usize;
	let names = c.ints(n)?;
	let small = c.u64()? as usize;
	let reps = unpack(c.take(small)?, n * 8)?;
	ensure!(reps.len() == n * 8, "the fields of the file are broken");
	let fields: Vec<(usize, u64)> = names.iter().zip(reps.as_chunks::<8>().0).map(|(n, r)| (*n as usize, u64::from_le_bytes(*r))).collect();
	let mut c = at("FIELDSETS")?;
	let n = c.u64()? as usize;
	let sets = c.ints(n)?;
	let mut c = at("PATHS")?;
	let all = c.count(0)?;
	let n = c.u64()? as usize;
	let (index, names, jumps) = (c.ints(n)?, c.ints(n)?, c.ints(n)?);
	ensure!(all <= b.len() * 255, "the paths of the file are broken");
	let mut f = In { b, version, tokens, strings, paths: vec![Node::default(); all], made: Default::default(), depth: 0 };
	let root = f.tree(&index, &names, &jumps)?;
	let mut c = at("SPECS")?;
	let n = c.u64()? as usize;
	let (p, set, kind) = (c.ints(n)?, c.ints(n)?, c.ints(n)?);
	let mut specs: Vec<Option<(usize, i32)>> = vec![None; all];
	for i in 0..n {
		*specs.get_mut(p[i] as usize).context("a part of the file has no path")? = Some((set[i] as usize, kind[i] as i32));
	}
	let of = |set: usize| -> Vec<(usize, u64)> { sets.iter().skip(set).take_while(|i| **i >= 0).filter_map(|i| fields.get(*i as usize).copied()).collect() };
	let mut l = Layer::default();
	let Some(root) = root else { return Ok(l) };
	if let Some((set, _)) = specs[root] {
		let mut shift = None;
		for (k, r) in of(set) {
			match f.token(k)?.as_str() {
				"primChildren" => {}
				"subLayerOffsets" => shift = Some(f.value(r)?),
				k => l.meta.push((k.to_string(), f.value(r)?)),
			}
		}
		if let Some((_, v)) = l.meta.iter_mut().find(|m| m.0 == "subLayers") {
			let o = shift.as_ref().and_then(V::floats).cloned().unwrap_or_default();
			*v = V::Edit(Edit { explicit: true, items: v.words().into_iter().enumerate().map(|(i, file)| V::Ref(Ref { file, path: String::new(), offset: o.get(i * 2).map_or(0.0, |v| *v as f64), scale: o.get(i * 2 + 1).map_or(1.0, |v| *v as f64) })).collect(), deleted: vec![] });
		}
	}
	for k in f.paths[root].kids.clone() {
		if specs[k].is_some_and(|s| s.1 == sp::PRIM) {
			l.prims.push(f.prim(k, &specs, &of, 0)?);
		}
	}
	Ok(l)
}
type Specs<'a> = &'a [Option<(usize, i32)>];
impl In<'_> {
	fn token(&self, i: usize) -> Result<String> {
		self.tokens.get(i).cloned().context("a name of the file is missing")
	}
	fn string(&self, i: usize) -> Result<String> {
		self.token(*self.strings.get(i).context("a text of the file is missing")? as usize)
	}
	fn path(&self, i: usize) -> Result<String> {
		Ok(self.paths.get(i).context("a path of the file is missing")?.full.clone())
	}
	/// Every path is told by its own name, whether it has children, and how far the next one beside it is.
	fn tree(&mut self, index: &[i64], names: &[i64], jumps: &[i64]) -> Result<Option<usize>> {
		let mut todo: Vec<(usize, Option<usize>)> = vec![(0, None)];
		let mut seen = 0usize;
		while let Some((mut i, mut parent)) = todo.pop() {
			if index.is_empty() {
				break;
			}
			loop {
				let (Some(p), Some(n), Some(j)) = (index.get(i), names.get(i), jumps.get(i)) else { bail!("the paths of the file are broken") };
				let p = *p as usize;
				seen += 1;
				ensure!(p < self.paths.len() && seen <= index.len(), "the paths of the file are broken");
				let name = if parent.is_none() { String::new() } else { self.token(n.unsigned_abs() as usize)? };
				let full = match parent.map(|p| self.paths[p].full.as_str()) {
					None => "/".to_string(),
					Some(up) if *n < 0 => format!("{up}.{name}"),
					Some(up) if up == "/" || up.ends_with('}') || name.starts_with(['{', '[']) => format!("{up}{name}"),
					Some(up) => format!("{up}/{name}"),
				};
				let node = &mut self.paths[p];
				(node.name, node.prop, node.parent, node.full) = (name, parent.is_some() && *n < 0, parent, full);
				if let Some(u) = parent {
					self.paths[u].kids.push(p);
				}
				let (kid, beside) = (*j > 0 || *j == -1, *j >= 0);
				if kid {
					if beside {
						todo.push((i + *j as usize, parent));
					}
					parent = Some(p);
				} else if !beside {
					break;
				}
				i += 1;
			}
		}
		Ok(index.first().map(|i| *i as usize))
	}
	fn prim(&mut self, i: usize, specs: Specs, of: &dyn Fn(usize) -> Vec<(usize, u64)>, depth: usize) -> Result<Prim> {
		ensure!(depth < 1000, "the tree of the file is too deep");
		let mut p = Prim { name: self.paths[i].name.clone(), ..Default::default() };
		let mut order: Vec<String> = vec![];
		for (k, r) in of(specs[i].unwrap().0) {
			let k = self.token(k)?;
			match k.as_str() {
				"specifier" => p.spec = match r & 3 { 0 => Spec::Def, 2 => Spec::Class, _ => Spec::Over },
				"typeName" => p.kind = self.value(r)?.word().unwrap_or("").to_string(),
				"primChildren" => order.extend(self.value(r)?.words()),
				"properties" | "variantSetChildren" | "variantChildren" | "primOrder" | "propertyOrder" => {}
				_ => {
					let v = self.value(r)?;
					p.meta.push((k, v));
				}
			}
		}
		for k in self.paths[i].kids.clone() {
			let Some((set, kind)) = specs[k] else { continue };
			match kind {
				sp::PRIM => p.kids.push(self.prim(k, specs, of, depth + 1)?),
				sp::ATTRIBUTE | sp::RELATION => p.props.push(self.prop(k, of(set), kind)?),
				sp::VARIANT_SET => {}
				sp::VARIANT => {
					let mut v = self.prim(k, specs, of, depth + 1)?;
					let n = v.name.trim_matches(['{', '}']).to_string();
					let (set, one) = n.split_once('=').unwrap_or((&n, ""));
					v.name = one.to_string();
					match p.variants.iter_mut().find(|x| x.0 == set) {
						Some(x) => x.1.push(v),
						None => p.variants.push((set.to_string(), vec![v])),
					}
				}
				_ => {}
			}
		}
		if !order.is_empty() {
			let at: FxHashMap<&str, usize> = order.iter().enumerate().map(|(i, n)| (n.as_str(), i)).collect();
			p.kids.sort_by_key(|k| at.get(k.name.as_str()).copied().unwrap_or(usize::MAX));
		}
		Ok(p)
	}
	fn prop(&mut self, i: usize, fields: Vec<(usize, u64)>, kind: i32) -> Result<Prop> {
		let mut p = Prop { name: self.paths[i].name.clone(), ..Default::default() };
		for (k, r) in fields {
			let k = self.token(k)?;
			match k.as_str() {
				"typeName" => p.ty = self.value(r)?.word().unwrap_or("").to_string(),
				"custom" => p.custom = r & 1 != 0,
				"variability" => p.uniform = kind == sp::ATTRIBUTE && r & 1 != 0,
				"default" => p.value = Some(self.value(r)?),
				"timeSamples" => p.samples = self.samples(r)?,
				"connectionPaths" | "targetPaths" => p.targets = Some(self.value(r)?),
				"connectionChildren" | "targetChildren" => {}
				_ => {
					let v = self.value(r)?;
					p.meta.push((k, v));
				}
			}
		}
		if kind == sp::RELATION {
			p.ty.clear();
		}
		Ok(p)
	}
	fn samples(&mut self, r: u64) -> Result<Vec<(f64, V)>> {
		if (r >> 48) as u8 != t::SAMPLES {
			return Ok(vec![]);
		}
		let mut c = Cur { b: self.b, i: (r & 0xFFFF_FFFF_FFFF) as usize };
		let i = c.i;
		c.i = i.wrapping_add(c.u64()? as usize);
		let times = self.value(c.u64()?)?;
		let i = c.i;
		c.i = i.wrapping_add(c.u64()? as usize);
		let n = c.count(8)?;
		let V::Floats(times, 1) = times else { bail!("a movement of the file has no times") };
		let mut o = Vec::with_capacity(n);
		for k in 0..n.min(times.len()) {
			o.push((times[k] as f64, self.value(c.u64()?)?));
		}
		Ok(o)
	}
	fn value(&mut self, r: u64) -> Result<V> {
		if r & (ARRAY | INLINE) == ARRAY {
			if let Some(v) = self.made.get(&r) {
				return Ok(v.clone());
			}
			let v = self.array(r)?;
			self.made.insert(r, v.clone());
			return Ok(v);
		}
		self.depth += 1;
		ensure!(self.depth < 100, "a value of the file is too deep");
		let v = self.single(r);
		self.depth -= 1;
		v
	}
	fn single(&mut self, r: u64) -> Result<V> {
		let ty = (r >> 48) as u8;
		let load = r & 0xFFFF_FFFF_FFFF;
		let word = load as u32;
		let inline = r & INLINE != 0;
		let mut c = Cur { b: self.b, i: load as usize };
		let i8s = |n: usize| -> Vec<f64> { (0..n).map(|k| (word >> (8 * k)) as u8 as i8 as f64).collect() };
		Ok(match ty {
			t::BOOL => V::Bool(word != 0),
			t::UCHAR | t::INT => V::Int(word as i32 as i64),
			t::UINT => V::Int(word as i64),
			t::INT64 | t::UINT64 => V::Int(if inline { word as i32 as i64 } else { c.u64()? as i64 }),
			t::HALF => V::Num(half(word as u16) as f64),
			t::FLOAT => V::Num(f32::from_bits(word) as f64),
			t::DOUBLE | t::TIMECODE => V::Num(if inline { f32::from_bits(word) as f64 } else { c.f64()? }),
			t::STRING => V::Word(self.string(word as usize)?),
			t::TOKEN => V::Word(self.token(word as usize)?),
			t::ASSET => V::Asset(self.token(word as usize)?),
			t::MATRIX2D | t::MATRIX3D | t::MATRIX4D => {
				let n = [2, 3, 4][(ty - t::MATRIX2D) as usize];
				if inline {
					let d = i8s(n);
					V::Tuple((0..n * n).map(|k| if k % (n + 1) == 0 { d[k / (n + 1)] } else { 0.0 }).collect())
				} else {
					V::Tuple((0..n * n).map(|_| c.f64()).collect::<Result<_>>()?)
				}
			}
			t::QUATD..=t::VEC4I => {
				let (n, kind) = parts(ty);
				if inline && kind == b'h' && n == 2 {
					V::Tuple(vec![half(word as u16) as f64, half((word >> 16) as u16) as f64])
				} else if inline {
					V::Tuple(i8s(n))
				} else {
					V::Tuple(numbers(&mut c, n, kind)?.into_iter().collect())
				}
			}
			t::DICT => {
				let mut o = vec![];
				if !inline {
					for _ in 0..c.count(12)? {
						let k = self.string(c.u32()? as usize)?;
						let i = c.i;
						c.i = i.wrapping_add(c.u64()? as usize);
						let r = c.u64()?;
						o.push((k, self.value(r)?));
					}
				}
				V::Dict(o)
			}
			t::TOKEN_OP..=39 | t::PAYLOAD_OP => {
				let head = c.take(1)?[0];
				let mut e = Edit { explicit: head & 1 != 0, ..Default::default() };
				// explicit, added, prepended, appended, deleted, ordered
				let mut lists: [Vec<V>; 6] = Default::default();
				for (k, bit) in [2u8, 4, 32, 64, 8, 16].into_iter().enumerate() {
					if head & bit != 0 {
						for _ in 0..c.count(4)? {
							lists[k].push(self.item(&mut c, ty)?);
						}
					}
				}
				let [all, add, pre, app, del, _] = lists;
				e.items = pre.into_iter().chain(all).chain(add).chain(app).collect();
				e.deleted = del;
				V::Edit(e)
			}
			t::PAYLOAD => V::Edit(Edit { explicit: true, items: vec![self.item(&mut c, ty)?], deleted: vec![] }),
			t::PATHS => V::Edit(Edit { explicit: true, items: (0..c.count(4)?).map(|_| Ok(V::Path(self.path(c.u32()? as usize)?))).collect::<Result<_>>()?, deleted: vec![] }),
			t::TOKENS => V::Words(Arc::new((0..c.count(4)?).map(|_| self.token(c.u32()? as usize)).collect::<Result<_>>()?)),
			t::STRINGS => V::Words(Arc::new((0..c.count(4)?).map(|_| self.string(c.u32()? as usize)).collect::<Result<_>>()?)),
			t::SPECIFIER | 43 | t::VARIABILITY => V::Int(word as i64),
			t::VARIANTS => V::Dict((0..c.count(8)?).map(|_| Ok((self.string(c.u32()? as usize)?, V::Word(self.string(c.u32()? as usize)?)))).collect::<Result<_>>()?),
			t::DOUBLES => V::Floats(Arc::new((0..c.count(8)?).map(|_| c.f64().map(|v| v as f32)).collect::<Result<_>>()?), 1),
			t::OFFSETS => V::Floats(Arc::new((0..c.count(16)? * 2).map(|_| c.f64().map(|v| v as f32)).collect::<Result<_>>()?), 2),
			t::VALUE => {
				let r = c.u64()?;
				self.value(r)?
			}
			t::BLOCK | t::BLOCK2 => V::None,
			// kinds that say nothing to us: path expressions, relocations, splines
			_ => V::None,
		})
	}
	fn item(&self, c: &mut Cur, ty: u8) -> Result<V> {
		Ok(match ty {
			t::TOKEN_OP => V::Word(self.token(c.u32()? as usize)?),
			t::STRING_OP => V::Word(self.string(c.u32()? as usize)?),
			t::PATH_OP => V::Path(self.path(c.u32()? as usize)?),
			36 | 38 => V::Int(c.u32()? as i32 as i64),
			37 | 39 => V::Int(c.u64()? as i64),
			t::REF_OP | t::PAYLOAD | t::PAYLOAD_OP => {
				let mut r = Ref { file: self.string(c.u32()? as usize)?, path: self.path(c.u32()? as usize).unwrap_or_default(), offset: 0.0, scale: 1.0 };
				if r.path == "/" {
					r.path.clear();
				}
				if ty == t::REF_OP || self.version.1 >= 8 {
					(r.offset, r.scale) = (c.f64()?, c.f64()?);
				}
				if ty == t::REF_OP {
					// data of the reference itself: only step over it
					for _ in 0..c.count(12)? {
						c.u32()?;
						let i = c.i;
						c.i = i.wrapping_add(c.u64()? as usize);
						c.u64()?;
					}
				}
				V::Ref(r)
			}
			_ => bail!("a list of the file has an unknown kind"),
		})
	}
	fn array(&mut self, r: u64) -> Result<V> {
		let ty = (r >> 48) as u8;
		let load = (r & 0xFFFF_FFFF_FFFF) as usize;
		let whole = matches!(ty, t::BOOL..=t::UINT64 | 22 | 26 | t::VEC4I);
		let comps = match ty { t::QUATD..=t::VEC4I => parts(ty).0, t::MATRIX2D => 4, t::MATRIX3D => 9, t::MATRIX4D => 16, _ => 1 };
		let mut c = Cur { b: self.b, i: load };
		let n = if load == 0 {
			0
		} else {
			if self.version.1 < 5 {
				c.u32()?;
			}
			if self.version.1 < 7 { c.u32()? as usize } else { c.u64()? as usize }
		};
		if matches!(ty, t::STRING | t::TOKEN | t::ASSET) {
			ensure!(n.saturating_mul(4) <= self.b.len(), "a list of the file is longer than the file");
			return Ok(V::Words(Arc::new((0..n).map(|_| { let i = c.u32()? as usize; if ty == t::STRING { self.string(i) } else { self.token(i) } }).collect::<Result<_>>()?)));
		}
		if (ty == t::TIMECODE || ty == t::DOUBLE && comps == 1 || ty == t::FLOAT || ty == t::HALF || whole && comps == 1) && r & PACKED != 0 && n >= SHORT {
			ensure!(n / 1024 <= self.b.len(), "a list of the file is longer than the file");
			if whole {
				let size = c.u64()? as usize;
				let l = unpack_ints(c.take(size)?, n, matches!(ty, t::INT64 | t::UINT64))?;
				return Ok(V::Ints(Arc::new(l.into_iter().map(|v| v as i32).collect())));
			}
			return Ok(V::Floats(
				Arc::new(match c.take(1)?[0] {
					b'i' => c.ints(n)?.into_iter().map(|v| v as i32 as f32).collect(),
					b't' => {
						let k = c.u32()? as usize;
						ensure!(k <= self.b.len(), "a table of the file is longer than the file");
						let table = numbers(&mut c, k, kind(ty))?;
						c.ints(n)?.into_iter().map(|i| table.get(i as usize).map(|v| *v as f32).context("a table of the file is too short")).collect::<Result<_>>()?
					}
					_ => bail!("numbers are packed in an unknown way"),
				}),
				1,
			));
		}
		let each = match kind(ty) { b'b' => 1, b'h' => 2, b'd' | b'l' => 8, _ => 4 };
		ensure!(n.saturating_mul(comps * each) <= self.b.len(), "a list of the file is longer than the file");
		if whole {
			let b = c.take(n * comps * each)?;
			return Ok(V::Ints(Arc::new(b.chunks_exact(each).map(|v| match each { 1 => v[0] as i32, _ => i32::from_le_bytes([v[0], v[1], v[2], v[3]]) }).collect())));
		}
		if each == 4 {
			return Ok(V::Floats(Arc::new(c.take(n * comps * 4)?.as_chunks::<4>().0.iter().map(|v| f32::from_le_bytes(*v)).collect()), comps as u8));
		}
		ensure!(matches!(kind(ty), b'h' | b'd'), "a list of the file has an unknown kind ({ty})");
		Ok(V::Floats(Arc::new(numbers(&mut c, n * comps, kind(ty))?.into_iter().map(|v| v as f32).collect()), comps as u8))
	}
}
/// Numbers of a vector or quaternion type and how they are stored.
fn parts(ty: u8) -> (usize, u8) {
	if ty < t::VEC2D {
		return (4, b"dfh"[(ty - t::QUATD) as usize]);
	}
	let k = ty - t::VEC2D;
	((k / 4) as usize + 2, b"dfhi"[(k % 4) as usize])
}
fn kind(ty: u8) -> u8 {
	match ty {
		t::BOOL | t::UCHAR => b'b',
		t::INT | t::UINT => b'i',
		t::INT64 | t::UINT64 => b'l',
		t::HALF => b'h',
		t::FLOAT => b'f',
		t::DOUBLE | t::TIMECODE | t::MATRIX2D..=t::MATRIX4D => b'd',
		t::QUATD..=t::VEC4I => parts(ty).1,
		_ => b'?',
	}
}
fn numbers(c: &mut Cur, n: usize, kind: u8) -> Result<Vec<f64>> {
	(0..n).map(|_| Ok(match kind {
		b'd' => c.f64()?,
		b'h' => half(u16::from_le_bytes(c.take(2)?.try_into()?)) as f64,
		b'i' => c.u32()? as i32 as f64,
		_ => f32::from_bits(c.u32()?) as f64,
	})).collect()
}

// ---- writing
#[derive(Default)]
struct Out {
	b: Vec<u8>,
	tokens: Vec<String>,
	token: FxHashMap<String, u32>,
	strings: Vec<u32>,
	string: FxHashMap<u32, u32>,
	paths: Vec<Node>,
	path: FxHashMap<String, usize>,
	fields: Vec<(u32, u64)>,
	field: FxHashMap<(u32, u64), u32>,
	sets: Vec<i32>,
	set: FxHashMap<Vec<i32>, i32>,
	/// path, fields, kind
	specs: Vec<(i32, i32, i32)>,
	/// arrays that are written already, by where they are in memory
	shared: FxHashMap<(usize, usize, String), u64>,
}
fn rep(ty: u8, load: u64) -> u64 {
	(ty as u64) << 48 | load
}
/// Fields whose words are texts, not tokens.
const TEXTS: [&str; 4] = ["documentation", "comment", "displayName", "displayGroup"];
impl Out {
	fn token(&mut self, s: &str) -> u32 {
		if let Some(i) = self.token.get(s) {
			return *i;
		}
		let i = self.tokens.len() as u32;
		self.tokens.push(s.into());
		self.token.insert(s.into(), i);
		i
	}
	fn string(&mut self, s: &str) -> u32 {
		let t = self.token(s);
		*self.string.entry(t).or_insert_with(|| {
			self.strings.push(t);
			self.strings.len() as u32 - 1
		})
	}
	fn path(&mut self, p: &str) -> usize {
		if let Some(i) = self.path.get(p) {
			return *i;
		}
		let (up, name, prop) = match p.rfind(['/', '.']) {
			_ if p == "/" => (None, String::new(), false),
			Some(i) => {
				let up = if i == 0 { "/" } else { &p[..i] };
				(Some(self.path(up)), p[i + 1..].to_string(), p.as_bytes()[i] == b'.')
			}
			None => return 0,
		};
		self.token(&name);
		let i = self.paths.len();
		self.paths.push(Node { name, prop, parent: up, kids: vec![], full: p.into() });
		if let Some(u) = up {
			self.paths[u].kids.push(i);
		}
		self.path.insert(p.into(), i);
		i
	}
	fn u64(&mut self, v: u64) {
		self.b.extend(v.to_le_bytes());
	}
	/// Where the next value starts; they stand at even places.
	fn here(&mut self) -> u64 {
		self.b.resize(self.b.len().next_multiple_of(8), 0);
		self.b.len() as u64
	}
	fn ints(&mut self, l: impl Iterator<Item = i32> + Clone) {
		let p = packed_ints(l);
		self.u64(p.len() as u64);
		self.b.extend(p);
	}
	fn value(&mut self, v: &V, ty: &str) -> Result<u64> {
		let base = ty.trim_end_matches("[]");
		let key = |p: usize, n: usize| (p, n, ty.to_string());
		Ok(match v {
			V::None => rep(t::BLOCK, 0) | INLINE,
			V::Bool(v) => rep(t::BOOL, *v as u64) | INLINE,
			V::Int(v) => rep(t::INT, *v as i32 as u32 as u64) | INLINE,
			V::Num(v) => match base {
				"float" => rep(t::FLOAT, (*v as f32).to_bits() as u64) | INLINE,
				_ => {
					let ty = if base == "timecode" { t::TIMECODE } else { t::DOUBLE };
					if (*v as f32) as f64 == *v {
						rep(ty, (*v as f32).to_bits() as u64) | INLINE
					} else {
						let at = self.here();
						self.b.extend(v.to_le_bytes());
						rep(ty, at)
					}
				}
			},
			V::Word(s) if base == "string" => rep(t::STRING, self.string(s) as u64) | INLINE,
			V::Word(s) => rep(t::TOKEN, self.token(s) as u64) | INLINE,
			V::Asset(s) => rep(t::ASSET, self.token(s) as u64) | INLINE,
			V::Tuple(l) => {
				let at = self.here();
				let (k, double) = kind_code(base, l.len())?;
				l.iter().for_each(|v| if double { self.b.extend(v.to_le_bytes()) } else { self.b.extend((*v as f32).to_le_bytes()) });
				rep(k, at)
			}
			V::Ints(l) => {
				let k = key(Arc::as_ptr(l) as usize, l.len());
				if let Some(r) = self.shared.get(&k) {
					return Ok(*r);
				}
				let r = if l.is_empty() {
					rep(t::INT, 0) | ARRAY
				} else {
					let at = self.here();
					self.u64(l.len() as u64);
					if base == "bool" {
						self.b.extend(l.iter().map(|v| *v as u8));
						rep(t::BOOL, at) | ARRAY
					} else if l.len() < SHORT {
						l.iter().for_each(|v| self.b.extend(v.to_le_bytes()));
						rep(t::INT, at) | ARRAY
					} else {
						self.ints(l.iter().copied());
						rep(t::INT, at) | ARRAY | PACKED
					}
				};
				self.shared.insert(k, r);
				r
			}
			V::Floats(l, n) => {
				let k = key(Arc::as_ptr(l) as usize, l.len());
				if let Some(r) = self.shared.get(&k) {
					return Ok(*r);
				}
				let small = base.starts_with("half");
				let (code, double) = if small { (if *n == 1 { t::HALF } else { t::VEC2D + (*n - 2) * 4 + 2 }, false) } else if *n == 1 { if base == "double" { (t::DOUBLE, true) } else { (t::FLOAT, false) } } else { kind_code(base, *n as usize)? };
				let r = if l.is_empty() {
					rep(code, 0) | ARRAY
				} else {
					let at = self.here();
					self.u64((l.len() / (*n).max(1) as usize) as u64);
					l.iter().for_each(|v| if double { self.b.extend((*v as f64).to_le_bytes()) } else if small { self.b.extend(to_half(*v).to_le_bytes()) } else { self.b.extend(v.to_le_bytes()) });
					rep(code, at) | ARRAY
				};
				self.shared.insert(k, r);
				r
			}
			V::Words(l) => {
				let text = base == "string";
				let i: Vec<u32> = l.iter().map(|s| if text { self.string(s) } else { self.token(s) }).collect();
				let code = if text { t::STRING } else if base == "asset" { t::ASSET } else { t::TOKEN };
				if i.is_empty() {
					return Ok(rep(code, 0) | ARRAY);
				}
				let at = self.here();
				self.u64(i.len() as u64);
				i.iter().for_each(|v| self.b.extend(v.to_le_bytes()));
				rep(code, at) | ARRAY
			}
			V::Dict(d) => {
				let mut l = Vec::new();
				for (k, v) in d {
					l.push((self.string(k), self.value(v, super::text::kind_of(v))?));
				}
				let at = self.here();
				self.u64(l.len() as u64);
				for (k, r) in l {
					self.b.extend(k.to_le_bytes());
					self.u64(8);
					self.u64(r);
				}
				rep(t::DICT, at)
			}
			V::Edit(e) => {
				let first = e.items.first().or(e.deleted.first());
				let code = match first { Some(V::Path(_)) => t::PATH_OP, Some(V::Ref(_)) if base == "payload" => t::PAYLOAD_OP, Some(V::Ref(_)) => t::REF_OP, _ if base == "string" => t::STRING_OP, _ => t::TOKEN_OP };
				let mut o = vec![if e.explicit { 3u8 } else { 32 } | if e.deleted.is_empty() { 0 } else { 8 }];
				for (i, l) in [&e.items, &e.deleted].into_iter().enumerate() {
					if i == 1 && l.is_empty() {
						continue;
					}
					o.extend((l.len() as u64).to_le_bytes());
					for v in l {
						match v {
							V::Path(p) => o.extend((self.path(p) as u32).to_le_bytes()),
							V::Word(w) => o.extend(if code == t::STRING_OP { self.string(w) } else { self.token(w) }.to_le_bytes()),
							V::Ref(r) => {
								o.extend(self.string(&r.file).to_le_bytes());
								o.extend((self.path(if r.path.is_empty() { "/" } else { &r.path }) as u32).to_le_bytes());
								o.extend(r.offset.to_le_bytes());
								o.extend(r.scale.to_le_bytes());
								if code == t::REF_OP {
									o.extend(0u64.to_le_bytes());
								}
							}
							_ => bail!("a list of names has something else in it"),
						}
					}
				}
				let at = self.here();
				self.b.extend(o);
				rep(code, at)
			}
			V::Path(_) | V::Ref(_) => self.value(&V::Edit(Edit { explicit: true, items: vec![v.clone()], deleted: vec![] }), ty)?,
		})
	}
	fn list(&mut self, words: &[String]) -> u64 {
		let i: Vec<u32> = words.iter().map(|w| self.token(w)).collect();
		let at = self.here();
		self.u64(i.len() as u64);
		i.iter().for_each(|v| self.b.extend(v.to_le_bytes()));
		rep(t::TOKENS, at)
	}
	fn spec(&mut self, path: usize, kind: i32, f: Vec<(&str, u64)>) {
		let l: Vec<i32> = f.into_iter().map(|(k, r)| {
			let k = self.token(k);
			*self.field.entry((k, r)).or_insert_with(|| {
				self.fields.push((k, r));
				self.fields.len() as u32 - 1
			}) as i32
		}).collect();
		let at = match self.set.get(&l) {
			Some(i) => *i,
			None => {
				let i = self.sets.len() as i32;
				self.sets.extend(&l);
				self.sets.push(-1);
				self.set.insert(l, i);
				i
			}
		};
		self.specs.push((path as i32, at, kind));
	}
	fn metas<'a>(&mut self, m: &'a [(String, V)], f: &mut Vec<(&'a str, u64)>) -> Result<()> {
		for (k, v) in m {
			let ty = match (k.as_str(), v) {
				(k, _) if TEXTS.contains(&k) => "string",
				("variantSetNames", _) => "string",
				("payload", _) => "payload",
				_ => "",
			};
			let r = match (k.as_str(), v) {
				("variantSelection", V::Dict(d)) => {
					let l: Vec<u32> = d.iter().flat_map(|(k, v)| [k.as_str(), v.word().unwrap_or("")]).map(|s| self.string(s)).collect();
					let at = self.here();
					self.u64(d.len() as u64);
					l.iter().for_each(|v| self.b.extend(v.to_le_bytes()));
					rep(t::VARIANTS, at)
				}
				("subLayers", v) => {
					let l: Vec<u32> = v.words().iter().map(|s| self.string(s)).collect();
					let at = self.here();
					self.u64(l.len() as u64);
					l.iter().for_each(|v| self.b.extend(v.to_le_bytes()));
					rep(t::STRINGS, at)
				}
				_ => self.value(v, ty)?,
			};
			f.push((k, r));
		}
		Ok(())
	}
	fn prim(&mut self, p: &Prim, up: &str) -> Result<()> {
		let path = format!("{}/{}", up.trim_end_matches('/'), p.name);
		let at = self.path(&path);
		let mut f = vec![("specifier", rep(t::SPECIFIER, match p.spec { Spec::Def => 0, Spec::Over => 1, Spec::Class => 2 }) | INLINE)];
		if !p.kind.is_empty() {
			f.push(("typeName", rep(t::TOKEN, self.token(&p.kind) as u64) | INLINE));
		}
		self.metas(&p.meta, &mut f)?;
		if !p.props.is_empty() {
			let l: Vec<String> = p.props.iter().map(|p| p.name.clone()).collect();
			f.push(("properties", self.list(&l)));
		}
		if !p.kids.is_empty() {
			let l: Vec<String> = p.kids.iter().map(|p| p.name.clone()).collect();
			f.push(("primChildren", self.list(&l)));
		}
		self.spec(at, sp::PRIM, f);
		for a in &p.props {
			let at = self.path(&format!("{path}.{}", a.name));
			let rel = a.ty.is_empty();
			let mut f = vec![];
			if !rel {
				f.push(("typeName", rep(t::TOKEN, self.token(&a.ty) as u64) | INLINE));
			}
			if a.custom {
				f.push(("custom", rep(t::BOOL, 1) | INLINE));
			}
			if a.uniform || rel {
				f.push(("variability", rep(t::VARIABILITY, 1) | INLINE));
			}
			if let Some(v) = &a.value {
				f.push(("default", self.value(v, &a.ty)?));
			}
			if !a.samples.is_empty() {
				let l = a.samples.iter().map(|s| self.value(&s.1, &a.ty)).collect::<Result<Vec<_>>>()?;
				let times = self.here();
				self.u64(l.len() as u64);
				a.samples.iter().for_each(|s| self.b.extend(s.0.to_le_bytes()));
				let at = self.here();
				self.u64(8);
				self.u64(rep(t::DOUBLES, times));
				self.u64(8);
				self.u64(l.len() as u64);
				l.iter().for_each(|r| self.u64(*r));
				f.push(("timeSamples", rep(t::SAMPLES, at)));
			}
			if let Some(v) = &a.targets {
				f.push((if rel { "targetPaths" } else { "connectionPaths" }, self.value(v, "")?));
			}
			self.metas(&a.meta, &mut f)?;
			self.spec(at, if rel { sp::RELATION } else { sp::ATTRIBUTE }, f);
		}
		p.kids.iter().try_for_each(|k| self.prim(k, &path))
	}
}
/// Code of a vector, quaternion or matrix type, and whether it is stored in double.
fn kind_code(ty: &str, n: usize) -> Result<(u8, bool)> {
	if ty.starts_with("quat") {
		let d = ty.ends_with('d');
		return Ok((if d { t::QUATD } else { t::QUATF }, d));
	}
	let double = ty.ends_with('d') && !ty.starts_with("matrix") || ty.starts_with("double") || ty.is_empty();
	Ok(match n {
		16 => (t::MATRIX4D, true),
		9 => (t::MATRIX3D, true),
		2..=4 => (t::VEC2D + (n as u8 - 2) * 4 + !double as u8, double),
		_ => bail!("a value of type '{ty}' has {n} numbers"),
	})
}
pub fn print(l: &Layer) -> Result<Vec<u8>> {
	let mut o = Out { b: vec![0; 88], ..Default::default() };
	// a property is told by a name with a minus, so the first name must not be one
	o.token(";-)");
	let root = o.path("/");
	let mut f = vec![];
	o.metas(&l.meta, &mut f)?;
	let kids: Vec<String> = l.prims.iter().map(|p| p.name.clone()).collect();
	f.push(("primChildren", o.list(&kids)));
	o.spec(root, sp::ROOT, f);
	l.prims.iter().try_for_each(|p| o.prim(p, "/"))?;
	// ---- the tables
	let mut toc: Vec<(&str, usize, usize)> = Vec::new();
	let mut section = |o: &mut Out, name: &'static str, f: &mut dyn FnMut(&mut Out)| {
		let a = o.here() as usize;
		f(o);
		toc.push((name, a, o.b.len() - a));
	};
	section(&mut o, "TOKENS", &mut |o| {
		let mut text: Vec<u8> = Vec::new();
		o.tokens.iter().for_each(|t| {
			text.extend(t.bytes().filter(|b| *b != 0));
			text.push(0);
		});
		let p = packed(&text);
		[o.tokens.len(), text.len(), p.len()].iter().for_each(|v| o.u64(*v as u64));
		o.b.extend(p);
	});
	section(&mut o, "STRINGS", &mut |o| {
		o.u64(o.strings.len() as u64);
		o.b.extend(o.strings.iter().flat_map(|v| v.to_le_bytes()));
	});
	section(&mut o, "FIELDS", &mut |o| {
		let f = std::mem::take(&mut o.fields);
		o.u64(f.len() as u64);
		o.ints(f.iter().map(|f| f.0 as i32));
		let p = packed(&f.iter().flat_map(|f| f.1.to_le_bytes()).collect::<Vec<u8>>());
		o.u64(p.len() as u64);
		o.b.extend(p);
	});
	section(&mut o, "FIELDSETS", &mut |o| {
		let s = std::mem::take(&mut o.sets);
		o.u64(s.len() as u64);
		o.ints(s.iter().copied());
	});
	section(&mut o, "PATHS", &mut |o| {
		let (mut index, mut names, mut jumps) = (vec![], vec![], vec![]);
		fn walk(o: &Out, i: usize, beside: bool, index: &mut Vec<i32>, names: &mut Vec<i32>, jumps: &mut Vec<i32>) {
			let n = &o.paths[i];
			let at = index.len();
			index.push(i as i32);
			let t = o.token.get(&n.name).map_or(0, |t| *t as i32);
			names.push(if n.parent.is_none() { 0 } else if n.prop { -t } else { t });
			jumps.push(0);
			for (k, c) in n.kids.iter().enumerate() {
				walk(o, *c, k + 1 < n.kids.len(), index, names, jumps);
			}
			jumps[at] = match (n.kids.is_empty(), beside) { (true, false) => -2, (true, true) => 0, (false, false) => -1, (false, true) => (index.len() - at) as i32 };
		}
		walk(o, 0, false, &mut index, &mut names, &mut jumps);
		o.u64(o.paths.len() as u64);
		o.u64(index.len() as u64);
		[index, names, jumps].into_iter().for_each(|l| o.ints(l.into_iter()));
	});
	section(&mut o, "SPECS", &mut |o| {
		let s = std::mem::take(&mut o.specs);
		o.u64(s.len() as u64);
		o.ints(s.iter().map(|s| s.0));
		o.ints(s.iter().map(|s| s.1));
		o.ints(s.iter().map(|s| s.2));
	});
	let at = o.here();
	o.u64(toc.len() as u64);
	for (name, a, n) in toc {
		let mut b = [0u8; 16];
		b[..name.len()].copy_from_slice(name.as_bytes());
		o.b.extend(b);
		o.u64(a as u64);
		o.u64(n as u64);
	}
	o.b[..8].copy_from_slice(MAGIC);
	o.b[8..11].copy_from_slice(&[0, 8, 0]);
	o.b[16..24].copy_from_slice(&at.to_le_bytes());
	Ok(o.b)
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn packing() {
		for n in [0usize, 1, 5, 12, 13, 64, 1000, 200_000] {
			let mut x = 1u32;
			let b: Vec<u8> = (0..n).map(|i| { x = x.wrapping_mul(1103515245).wrapping_add(12345); if i / 300 % 2 == 0 { (i % 7) as u8 } else { (x >> 16) as u8 } }).collect();
			assert_eq!(unpack(&packed(&b), n).unwrap(), b, "{n}");
			let l: Vec<i32> = (0..n as i32).map(|i| match i % 5 { 0 => i, 1 => -i * 1000, 2 => i32::MIN + i, 3 => 7, _ => i32::MAX }).collect();
			assert_eq!(unpack_ints(&packed_ints(l.iter().copied()), n, false).unwrap(), l.iter().map(|v| *v as i64).collect::<Vec<_>>(), "{n}");
		}
		assert!(unpack(&[0, 0xff, 1], 10).is_err());
		assert!(unpack(&[0, 0x10, 1, 9, 0], 100).is_err(), "a copy from before the start");
	}
	#[test]
	fn half_numbers() {
		for v in [0.0f32, 1.0, -2.5, 0.1, 65504.0, 1e-7, 6e-5, f32::INFINITY, 1e9] {
			let b = half(to_half(v));
			assert!(b == v || (b - v).abs() <= v.abs() * 0.0005 + 3e-8 || v > 65504.0 && b.is_infinite(), "{v} {b}");
		}
		(0..=0x7c00u16).for_each(|k| assert_eq!(to_half(half(k)), k));
	}
	#[test]
	fn there_and_back() {
		let t = br##"#usda 1.0
(
    defaultPrim = "A"
    doc = "a \"text\""
    metersPerUnit = 0.01
)

def Xform "A" (
    prepend apiSchemas = ["X", "Y"]
    customData = {
        bool yes = 1
        dictionary deep = {
            double3 v = (1, 2, 3.25)
            string w = "z"
        }
    }
    instanceable = true
    prepend references = [@b.usda@</B> (offset = 2; scale = 0.5), </C>]
    variants = {
        string color = "red"
    }
    prepend variantSets = ["color"]
)
{
    double3 xformOp:translate = (0.1, 2, -3)
    quatf turn = (1, 0, 0.5, 0)
    custom string note = "hello"
    uniform token[] order = ["a", "b"]
    float[] w.timeSamples = {
        1: [1, 2],
        2.5: [3, 4],
    }
    int[] many = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 300, 90000]
    point3f[] p = [(1, 2, 3), (4, 5, 6)] (
        interpolation = "vertex"
    )
    half3[] h = [(1, 0.5, 2)]
    asset file = @x/y.png@
    float in = 0.5
    float in.connect = </A/K.outputs:r>
    rel to = [</A/K>, </A>]
    bool off = None

    def Shader "K"
    {
    }
}

class "C"
{
}
"##;
		let a = super::super::text::parse(t).unwrap();
		let text = super::super::text::print(&a);
		assert_eq!(super::super::text::parse(text.as_bytes()).unwrap(), a, "{text}");
		let mut b = parse(&print(&a).unwrap()).unwrap();
		// binary files keep no order of metadata and properties worth comparing
		fn sort(p: &mut Prim) {
			p.meta.sort_by(|a, b| a.0.cmp(&b.0));
			p.props.sort_by(|a, b| a.name.cmp(&b.name));
			p.kids.iter_mut().for_each(sort);
		}
		let mut a = a;
		a.prims.iter_mut().chain(&mut b.prims).for_each(sort);
		a.meta.sort_by(|a, b| a.0.cmp(&b.0));
		b.meta.sort_by(|a, b| a.0.cmp(&b.0));
		assert_eq!(super::super::text::print(&b), super::super::text::print(&a));
	}
}
