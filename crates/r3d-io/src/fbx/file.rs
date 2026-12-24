//! The container of an FBX file: named records with values and children, binary or text.
use anyhow::{Context, Result, bail, ensure};
use std::io::{Read, Write};

#[derive(Clone, Debug, PartialEq)]
pub enum Prop {
	Bool(bool),
	I16(i16),
	I32(i32),
	I64(i64),
	F32(f32),
	F64(f64),
	Str(String),
	Raw(Vec<u8>),
	F32s(Vec<f32>),
	F64s(Vec<f64>),
	I32s(Vec<i32>),
	I64s(Vec<i64>),
	Bools(Vec<u8>),
}
impl Prop {
	pub fn f64(&self) -> Option<f64> {
		Some(match self {
			Prop::Bool(b) => *b as u8 as f64,
			Prop::I16(v) => *v as f64,
			Prop::I32(v) => *v as f64,
			Prop::I64(v) => *v as f64,
			Prop::F32(v) => *v as f64,
			Prop::F64(v) => *v,
			_ => return None,
		})
	}
	pub fn i64(&self) -> Option<i64> {
		match self {
			Prop::I64(v) => Some(*v),
			p => p.f64().map(|v| v as i64),
		}
	}
	pub fn str(&self) -> Option<&str> {
		match self {
			Prop::Str(s) => Some(s),
			_ => None,
		}
	}
	pub fn doubles(&self) -> Vec<f64> {
		match self {
			Prop::F32s(v) => v.iter().map(|v| *v as f64).collect(),
			Prop::F64s(v) => v.clone(),
			Prop::I32s(v) => v.iter().map(|v| *v as f64).collect(),
			Prop::I64s(v) => v.iter().map(|v| *v as f64).collect(),
			Prop::Bools(v) => v.iter().map(|v| *v as f64).collect(),
			p => p.f64().into_iter().collect(),
		}
	}
	pub fn ints(&self) -> Vec<i64> {
		match self {
			Prop::I32s(v) => v.iter().map(|v| *v as i64).collect(),
			Prop::I64s(v) => v.clone(),
			p => p.doubles().into_iter().map(|v| v as i64).collect(),
		}
	}
}
macro_rules! from {
	($($t:ty => $v:ident),*) => { $(impl From<$t> for Prop { fn from(v: $t) -> Prop { Prop::$v(v.into()) } })* };
}
from!(bool => Bool, i32 => I32, i64 => I64, f32 => F32, f64 => F64, String => Str, &str => Str, Vec<f64> => F64s, Vec<i32> => I32s, Vec<i64> => I64s, Vec<f32> => F32s, Vec<u8> => Raw);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
	pub name: String,
	pub props: Vec<Prop>,
	pub kids: Vec<Node>,
}
impl Node {
	pub fn new(name: &str) -> Node {
		Node { name: name.into(), ..Default::default() }
	}
	/// A record with one value.
	pub fn of(name: &str, v: impl Into<Prop>) -> Node {
		Node { name: name.into(), props: vec![v.into()], kids: vec![] }
	}
	pub fn with(mut self, v: impl Into<Prop>) -> Node {
		self.props.push(v.into());
		self
	}
	pub fn put(&mut self, n: Node) -> &mut Node {
		self.kids.push(n);
		self
	}
	pub fn get(&self, name: &str) -> Option<&Node> {
		self.kids.iter().find(|k| k.name == name)
	}
	pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
		self.kids.iter().filter(move |k| k.name == name)
	}
	/// First value of a child.
	pub fn value(&self, name: &str) -> Option<&Prop> {
		self.get(name)?.props.first()
	}
	pub fn doubles(&self, name: &str) -> Vec<f64> {
		self.value(name).map(Prop::doubles).unwrap_or_default()
	}
	pub fn ints(&self, name: &str) -> Vec<i64> {
		self.value(name).map(Prop::ints).unwrap_or_default()
	}
	pub fn text(&self, name: &str) -> &str {
		self.value(name).and_then(Prop::str).unwrap_or("")
	}
}

const MAGIC: &[u8] = b"Kaydara FBX Binary  \0\x1a\0";

pub fn read(b: &[u8]) -> Result<(Node, u32)> {
	if !b.starts_with(&MAGIC[..20]) {
		return text(b);
	}
	let v = u32::from_le_bytes(b.get(23..27).context("the file ends too early")?.try_into()?);
	let mut s = Src { b, at: 27, wide: v >= 7500 };
	let mut root = Node::default();
	while let Some(n) = s.node(0)? {
		root.kids.push(n);
	}
	Ok((root, v))
}
struct Src<'a> {
	b: &'a [u8],
	at: usize,
	wide: bool,
}
impl<'a> Src<'a> {
	fn take(&mut self, n: usize) -> Result<&'a [u8]> {
		let r = self.at.checked_add(n).and_then(|e| self.b.get(self.at..e)).context("the file ends too early")?;
		self.at += n;
		Ok(r)
	}
	fn u32(&mut self) -> Result<usize> {
		Ok(u32::from_le_bytes(self.take(4)?.try_into()?) as usize)
	}
	fn len(&mut self) -> Result<usize> {
		if self.wide { Ok(u64::from_le_bytes(self.take(8)?.try_into()?) as usize) } else { self.u32() }
	}
	fn node(&mut self, depth: usize) -> Result<Option<Node>> {
		ensure!(depth < 64, "the records of the file are nested too deep");
		if self.at >= self.b.len() {
			return Ok(None);
		}
		let (end, count, _) = (self.len()?, self.len()?, self.len()?);
		let n = self.take(1)?[0] as usize;
		let name = String::from_utf8_lossy(self.take(n)?).into_owned();
		if end == 0 {
			return Ok(None);
		}
		ensure!(end <= self.b.len() && end > self.at && count < 1 << 24, "a record of the file is broken");
		let mut r = Node { name, ..Default::default() };
		for _ in 0..count {
			r.props.push(self.prop()?);
		}
		while self.at < end {
			match self.node(depth + 1)? {
				Some(k) => r.kids.push(k),
				None => break,
			}
		}
		self.at = end;
		Ok(Some(r))
	}
	fn list(&mut self, size: usize) -> Result<Vec<u8>> {
		let (n, packed, bytes) = (self.u32()?, self.u32()?, self.u32()?);
		let want = n.checked_mul(size).context("a list is too long")?;
		if packed == 0 {
			return Ok(self.take(want)?.to_vec());
		}
		let mut out = Vec::new();
		flate2::read::ZlibDecoder::new(self.take(bytes)?).take(want as u64 + 1).read_to_end(&mut out).context("a packed list is broken")?;
		ensure!(out.len() == want, "a packed list has the wrong length");
		Ok(out)
	}
	fn prop(&mut self) -> Result<Prop> {
		Ok(match self.take(1)?[0] {
			b'C' | b'B' => Prop::Bool(self.take(1)?[0] & 1 != 0),
			b'Y' => Prop::I16(i16::from_le_bytes(self.take(2)?.try_into()?)),
			b'I' => Prop::I32(i32::from_le_bytes(self.take(4)?.try_into()?)),
			b'L' => Prop::I64(i64::from_le_bytes(self.take(8)?.try_into()?)),
			b'F' => Prop::F32(f32::from_le_bytes(self.take(4)?.try_into()?)),
			b'D' => Prop::F64(f64::from_le_bytes(self.take(8)?.try_into()?)),
			b'S' => {
				let n = self.u32()?;
				Prop::Str(String::from_utf8_lossy(self.take(n)?).into_owned())
			}
			b'R' => {
				let n = self.u32()?;
				Prop::Raw(self.take(n)?.to_vec())
			}
			b'f' => Prop::F32s(self.list(4)?.as_chunks().0.iter().map(|c| f32::from_le_bytes(*c)).collect()),
			b'd' => Prop::F64s(self.list(8)?.as_chunks().0.iter().map(|c| f64::from_le_bytes(*c)).collect()),
			b'i' => Prop::I32s(self.list(4)?.as_chunks().0.iter().map(|c| i32::from_le_bytes(*c)).collect()),
			b'l' => Prop::I64s(self.list(8)?.as_chunks().0.iter().map(|c| i64::from_le_bytes(*c)).collect()),
			b'b' | b'c' => Prop::Bools(self.list(1)?),
			t => bail!("a value of unknown kind '{}'", t as char),
		})
	}
}

// ---- the text form
fn text(b: &[u8]) -> Result<(Node, u32)> {
	let s = String::from_utf8_lossy(b);
	ensure!(s.trim_start().starts_with(';') || s.contains("FBXHeaderExtension"), "not an FBX file");
	let mut t = Words { s: &s, at: 0 };
	let mut root = Node::default();
	while let Some(n) = t.node(0)? {
		root.kids.push(n);
	}
	let v = root.get("FBXHeaderExtension").and_then(|h| h.value("FBXVersion")).and_then(Prop::i64).unwrap_or(0) as u32;
	ensure!(v >= 7000, "this text FBX is older than version 7; save it again with a newer program");
	Ok((root, v))
}
struct Words<'a> {
	s: &'a str,
	at: usize,
}
impl Words<'_> {
	/// Next character that means something; `lines`: a line end does.
	fn peek(&mut self, lines: bool) -> Option<u8> {
		let b = self.s.as_bytes();
		while let Some(c) = b.get(self.at) {
			match c {
				b';' => while b.get(self.at).is_some_and(|c| *c != b'\n') { self.at += 1 },
				b'\n' if lines => return Some(b'\n'),
				c if c.is_ascii_whitespace() => self.at += 1,
				c => return Some(*c),
			}
		}
		None
	}
	fn word(&mut self) -> &str {
		let a = self.at;
		let b = self.s.as_bytes();
		while b.get(self.at).is_some_and(|c| !c.is_ascii_whitespace() && !b",:{}\";".contains(c)) {
			self.at += 1;
		}
		&self.s[a..self.at]
	}
	fn node(&mut self, depth: usize) -> Result<Option<Node>> {
		ensure!(depth < 64, "the records of the file are nested too deep");
		match self.peek(false) {
			None => return Ok(None),
			Some(b'}') => {
				self.at += 1;
				return Ok(None);
			}
			_ => {}
		}
		let mut n = Node::new(self.word());
		ensure!(self.peek(true) == Some(b':'), "broken text near '{}'", n.name);
		self.at += 1;
		loop {
			match self.peek(true) {
				None | Some(b'\n') => break,
				Some(b',') => {
					self.at += 1;
					// a list may go on in the next line
					self.peek(false);
				}
				Some(b'"') => {
					let a = self.at + 1;
					let e = self.s[a..].find('"').context("a text without end")? + a;
					self.at = e + 1;
					let s = self.s[a..e].replace("&quot;", "\"");
					// "Model::Cube" here is "Cube\0\x01Model" in the binary form
					n.props.push(Prop::Str(match s.split_once("::") {
						Some((k, v)) if k.chars().all(char::is_alphanumeric) => format!("{v}\0\x01{k}"),
						_ => s,
					}));
				}
				Some(b'*') => {
					self.word();
					ensure!(self.peek(false) == Some(b'{'), "a list without values");
					self.at += 1;
					self.peek(false);
					self.word();
					ensure!(self.peek(false) == Some(b':'), "a list without values");
					let e = self.s[self.at..].find('}').context("a list without end")? + self.at;
					let l: Vec<&str> = self.s[self.at + 1..e].split(',').map(str::trim).filter(|v| !v.is_empty()).collect();
					self.at = e + 1;
					n.props.push(if l.iter().all(|v| v.parse::<i64>().is_ok()) { Prop::I64s(l.iter().map(|v| v.parse().unwrap()).collect()) } else { Prop::F64s(l.iter().map(|v| v.parse().unwrap_or(0.0)).collect()) });
				}
				Some(b'{') => {
					self.at += 1;
					while let Some(k) = self.node(depth + 1)? {
						n.kids.push(k);
					}
					break;
				}
				Some(b'}') => break,
				_ => {
					let w = self.word();
					ensure!(!w.is_empty(), "broken text");
					n.props.push(if let Ok(i) = w.parse::<i64>() { Prop::I64(i) } else if let Ok(f) = w.parse::<f64>() { Prop::F64(f) } else { Prop::Str(w.into()) });
				}
			}
		}
		Ok(Some(n))
	}
}

// ---- writing
pub fn write(root: &Node, version: u32) -> Result<Vec<u8>> {
	let mut o = MAGIC.to_vec();
	o.extend(version.to_le_bytes());
	for k in &root.kids {
		put(&mut o, k, false)?;
	}
	o.extend([0; 13]);
	// the footer every reader of the format expects
	o.extend([0xfa, 0xbc, 0xab, 0x09, 0xd0, 0xc8, 0xd4, 0x66, 0xb1, 0x76, 0xfb, 0x83, 0x1c, 0xf7, 0x26, 0x7e, 0, 0, 0, 0]);
	let n = 16 - o.len() % 16;
	o.resize(o.len() + n, 0);
	o.extend(version.to_le_bytes());
	o.resize(o.len() + 120, 0);
	o.extend([0xf8, 0x5a, 0x8c, 0x6a, 0xde, 0xf5, 0xd9, 0x7e, 0xec, 0xe9, 0x0c, 0xe3, 0x75, 0x8f, 0x29, 0x0b]);
	Ok(o)
}
fn put(o: &mut Vec<u8>, n: &Node, last: bool) -> Result<()> {
	let _ = last;
	let at = o.len();
	o.extend([0; 12]);
	o.push(n.name.len() as u8);
	o.extend(n.name.as_bytes());
	let a = o.len();
	for p in &n.props {
		prop(o, p)?;
	}
	let props = o.len() - a;
	if !n.kids.is_empty() || n.props.is_empty() {
		for k in &n.kids {
			put(o, k, false)?;
		}
		o.extend([0; 13]);
	}
	let end = u32::try_from(o.len()).context("the file would be larger than 4 GB")?;
	for (i, v) in [end, n.props.len() as u32, props as u32].iter().enumerate() {
		o[at + i * 4..at + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
	}
	Ok(())
}
fn prop(o: &mut Vec<u8>, p: &Prop) -> Result<()> {
	let mut list = |kind: u8, n: usize, b: Vec<u8>| -> Result<()> {
		o.push(kind);
		o.extend((n as u32).to_le_bytes());
		let packed = if b.len() > 128 {
			let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
			z.write_all(&b)?;
			Some(z.finish()?)
		} else {
			None
		};
		o.extend((packed.is_some() as u32).to_le_bytes());
		let b = packed.unwrap_or(b);
		o.extend((b.len() as u32).to_le_bytes());
		o.extend(b);
		Ok(())
	};
	match p {
		Prop::F32s(v) => return list(b'f', v.len(), v.iter().flat_map(|v| v.to_le_bytes()).collect()),
		Prop::F64s(v) => return list(b'd', v.len(), v.iter().flat_map(|v| v.to_le_bytes()).collect()),
		Prop::I32s(v) => return list(b'i', v.len(), v.iter().flat_map(|v| v.to_le_bytes()).collect()),
		Prop::I64s(v) => return list(b'l', v.len(), v.iter().flat_map(|v| v.to_le_bytes()).collect()),
		Prop::Bools(v) => return list(b'b', v.len(), v.clone()),
		Prop::Bool(v) => o.extend([b'C', *v as u8]),
		Prop::I16(v) => {
			o.push(b'Y');
			o.extend(v.to_le_bytes());
		}
		Prop::I32(v) => {
			o.push(b'I');
			o.extend(v.to_le_bytes());
		}
		Prop::I64(v) => {
			o.push(b'L');
			o.extend(v.to_le_bytes());
		}
		Prop::F32(v) => {
			o.push(b'F');
			o.extend(v.to_le_bytes());
		}
		Prop::F64(v) => {
			o.push(b'D');
			o.extend(v.to_le_bytes());
		}
		Prop::Str(v) => {
			o.push(b'S');
			o.extend((v.len() as u32).to_le_bytes());
			o.extend(v.as_bytes());
		}
		Prop::Raw(v) => {
			o.push(b'R');
			o.extend((v.len() as u32).to_le_bytes());
			o.extend(v);
		}
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn there_and_back() {
		let mut r = Node::default();
		let mut o = Node::new("Objects");
		o.put(Node::of("Model", 7i64).with("Cube\0\x01Model").with("Mesh")).put(Node::of("Vertices", (0..500).map(|i| i as f64 * 0.1).collect::<Vec<f64>>())).put(Node::of("Flags", true).with(3i32).with(2.5f64).with(vec![1u8, 2, 3]));
		r.put(o).put(Node::new("Empty"));
		let b = write(&r, 7400).unwrap();
		let (back, v) = read(&b).unwrap();
		assert_eq!((v, &back), (7400, &r));
		assert!(read(&b[..b.len() / 3]).is_err());
	}
	#[test]
	fn text_form() {
		let s = "; FBX 7.4.0 project file\nFBXHeaderExtension:  {\n\tFBXVersion: 7400\n}\nObjects:  {\n\tGeometry: 12, \"Geometry::Cube\", \"Mesh\" {\n\t\tVertices: *6 {\n\t\t\ta: 0,1.5,\n-2,3,4,5\n\t\t} \n\t\tP: \"Size\", \"double\", \"\", \"\",1e-3\n\t}\n}\n";
		let (r, v) = read(s.as_bytes()).unwrap();
		assert_eq!(v, 7400);
		let g = &r.kids[1].kids[0];
		assert_eq!((g.props[0].i64(), g.props[1].str()), (Some(12), Some("Cube\0\x01Geometry")));
		assert_eq!(g.doubles("Vertices"), [0.0, 1.5, -2.0, 3.0, 4.0, 5.0]);
		assert_eq!(g.get("P").unwrap().props[4].f64(), Some(1e-3));
	}
}
