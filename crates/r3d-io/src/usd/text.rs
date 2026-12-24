//! `.usda`, the text form.
use super::{Edit, Layer, Prim, Prop, Ref, Spec, V, shape};
use anyhow::{Result, bail, ensure};
use std::fmt::Write;
use std::sync::Arc;

// ---- reading
struct In<'a> {
	b: &'a [u8],
	i: usize,
	depth: usize,
}
pub fn parse(text: &[u8]) -> Result<Layer> {
	ensure!(text.starts_with(b"#usda") || text.starts_with(b"#sdf"), "this is not a USD text file");
	let mut s = In { b: text, i: 0, depth: 0 };
	s.layer().map_err(|e| {
		let l = text[..s.i.min(text.len())].iter().filter(|c| **c == b'\n').count() + 1;
		e.context(format!("line {l}"))
	})
}
/// Names of prim metadata in text and in binary files.
const NAMES: [(&str, &str); 4] = [("inherits", "inheritPaths"), ("variants", "variantSelection"), ("variantSets", "variantSetNames"), ("doc", "documentation")];
const EDITS: [&str; 6] = ["prepend", "append", "add", "delete", "reorder", "explicit"];

impl<'a> In<'a> {
	fn skip(&mut self) {
		while let Some(c) = self.b.get(self.i) {
			match c {
				b' ' | b'\t' | b'\r' | b'\n' | b';' => self.i += 1,
				b'#' => self.line(),
				b'/' if self.b.get(self.i + 1) == Some(&b'/') => self.line(),
				b'/' if self.b.get(self.i + 1) == Some(&b'*') => {
					self.i += 2;
					while self.i < self.b.len() && !self.b[self.i..].starts_with(b"*/") {
						self.i += 1;
					}
					self.i += 2;
				}
				_ => break,
			}
		}
	}
	fn line(&mut self) {
		while self.b.get(self.i).is_some_and(|c| *c != b'\n') {
			self.i += 1;
		}
	}
	fn peek(&mut self) -> u8 {
		self.skip();
		self.b.get(self.i).copied().unwrap_or(0)
	}
	fn eat(&mut self, c: u8) -> bool {
		let y = self.peek() == c;
		self.i += y as usize;
		y
	}
	fn want(&mut self, c: u8) -> Result<()> {
		ensure!(self.eat(c), "'{}' is missing before '{}'", c as char, String::from_utf8_lossy(&self.b[self.i.min(self.b.len())..(self.i + 20).min(self.b.len())]).lines().next().unwrap_or(""));
		Ok(())
	}
	/// A name with its spaces and suffixes: `primvars:st`, `xformOp:translate.timeSamples`, `float3[]`.
	fn name(&mut self) -> Result<&'a str> {
		self.skip();
		let a = self.i;
		while self.b.get(self.i).is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b':' | b'.' | b'|') || *c >= 128) {
			self.i += 1;
		}
		if self.b[self.i.min(self.b.len())..].starts_with(b"[]") {
			self.i += 2;
		}
		ensure!(self.i > a, "a name is missing");
		Ok(std::str::from_utf8(&self.b[a..self.i])?)
	}
	fn string(&mut self) -> Result<String> {
		let q = self.peek();
		ensure!(q == b'"' || q == b'\'', "a text in quotes is missing");
		let long = self.b[self.i..].starts_with(&[q, q, q]);
		self.i += if long { 3 } else { 1 };
		let mut o = Vec::new();
		loop {
			let Some(c) = self.b.get(self.i).copied() else { bail!("a text does not end") };
			if c == q && (!long || self.b[self.i..].starts_with(&[q, q, q])) {
				self.i += if long { 3 } else { 1 };
				break;
			}
			self.i += 1;
			if c != b'\\' {
				o.push(c);
				continue;
			}
			let e = self.b.get(self.i).copied().unwrap_or(b'\\');
			self.i += 1;
			match e {
				b'n' => o.push(b'\n'),
				b't' => o.push(b'\t'),
				b'r' => o.push(b'\r'),
				b'x' => {
					let h = self.b.get(self.i..self.i + 2).and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
					self.i += if h.is_some() { 2 } else { 0 };
					o.push(h.unwrap_or(b'x'));
				}
				e => o.push(e),
			}
		}
		Ok(String::from_utf8_lossy(&o).into_owned())
	}
	fn asset(&mut self) -> Result<String> {
		self.want(b'@')?;
		self.i -= 1;
		let end: &[u8] = if self.b[self.i..].starts_with(b"@@@") { b"@@@" } else { b"@" };
		self.i += end.len();
		let a = self.i;
		while !self.b[self.i..].starts_with(end) {
			ensure!(self.i < self.b.len(), "a file name does not end");
			self.i += 1;
		}
		self.i += end.len();
		Ok(String::from_utf8_lossy(&self.b[a..self.i - end.len()]).into_owned())
	}
	fn path(&mut self) -> Result<String> {
		self.want(b'<')?;
		let a = self.i;
		while self.b.get(self.i).is_some_and(|c| *c != b'>') {
			self.i += 1;
		}
		self.i += 1;
		ensure!(self.i <= self.b.len(), "a path does not end");
		Ok(String::from_utf8_lossy(&self.b[a..self.i - 1]).into_owned())
	}
	fn number(&mut self) -> Result<f64> {
		self.skip();
		let a = self.i;
		while self.b.get(self.i).is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.')) {
			self.i += 1;
		}
		let t = std::str::from_utf8(&self.b[a..self.i])?;
		match t {
			"true" | "True" => return Ok(1.0),
			"false" | "False" => return Ok(0.0),
			_ => {}
		}
		t.parse().map_err(|_| anyhow::anyhow!("'{t}' is not a number"))
	}
	/// Numbers in brackets inside brackets, all in a row.
	fn numbers(&mut self, out: &mut Vec<f64>) -> Result<()> {
		self.want(b'(')?;
		while !self.eat(b')') {
			if self.peek() == b'(' { self.numbers(out)? } else { out.push(self.number()?) }
			self.eat(b',');
		}
		Ok(())
	}
	fn word(&mut self, w: &str) -> bool {
		self.skip();
		let y = self.b[self.i.min(self.b.len())..].starts_with(w.as_bytes()) && !self.b.get(self.i + w.len()).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_');
		self.i += if y { w.len() } else { 0 };
		y
	}
	/// A value; the type decides between whole and other numbers and turns quaternions round.
	fn value(&mut self, ty: &str) -> Result<V> {
		let quat = ty.starts_with("quat");
		let turn = |v: &mut [f64]| if quat { v.as_chunks_mut::<4>().0.iter_mut().for_each(|q| q.rotate_left(1)) };
		Ok(match self.peek() {
			b'"' | b'\'' => V::Word(self.string()?),
			b'@' => {
				let a = self.asset()?;
				if self.peek() == b'<' { V::Ref(self.reference(a)?) } else { V::Asset(a) }
			}
			b'<' => V::Path(self.path()?),
			b'(' => {
				let mut v = vec![];
				self.numbers(&mut v)?;
				turn(&mut v);
				V::Tuple(v)
			}
			b'{' => V::Dict(self.dict()?),
			b'[' => {
				self.i += 1;
				let (mut n, mut f, mut w) = (vec![], Vec::<f32>::new(), vec![]);
				let mut comps = 0;
				let whole = shape(ty).1 && ty.ends_with("[]");
				loop {
					match self.peek() {
						b']' => break,
						b',' => self.i += 1,
						b'(' => {
							n.clear();
							self.numbers(&mut n)?;
							turn(&mut n);
							comps = n.len();
							f.extend(n.iter().map(|v| *v as f32));
						}
						b'"' | b'\'' => w.push(V::Word(self.string()?)),
						b'@' => {
							let a = self.asset()?;
							w.push(if matches!(self.peek(), b'<' | b'(') { V::Ref(self.reference(a)?) } else { V::Asset(a) });
						}
						b'<' => w.push(V::Path(self.path()?)),
						0 => bail!("a list does not end"),
						_ => {
							let v = self.number()?;
							if whole {
								comps = comps.max(1);
								f.push(f32::from_bits(v as i64 as i32 as u32));
							} else {
								comps = 1;
								f.push(v as f32);
							}
						}
					}
				}
				self.i += 1;
				if !w.is_empty() || matches!(ty, "string[]" | "token[]" | "asset[]") {
					if ty.is_empty() { V::Edit(Edit { explicit: true, items: w, deleted: vec![] }) } else { V::Words(Arc::new(w.iter().filter_map(|v| v.word().map(String::from)).collect())) }
				} else if whole && comps == 1 {
					V::Ints(Arc::new(f.iter().map(|v| v.to_bits() as i32).collect()))
				} else if whole {
					V::Ints(Arc::new(f.iter().map(|v| *v as i32).collect()))
				} else {
					V::Floats(Arc::new(f), comps.max(shape(ty).0) as u8)
				}
			}
			_ => {
				if self.word("None") || self.word("AnimationBlock") {
					V::None
				} else if self.b.get(self.i).is_some_and(|c| c.is_ascii_alphabetic()) && !["inf", "nan", "true", "false", "True", "False"].iter().any(|w| self.b[self.i..].starts_with(w.as_bytes())) {
					V::Word(self.name()?.into())
				} else {
					let v = self.number()?;
					if ty == "bool" { V::Bool(v != 0.0) } else if shape(ty) == (1, true) { V::Int(v as i64) } else { V::Num(v) }
				}
			}
		})
	}
	fn reference(&mut self, file: String) -> Result<Ref> {
		let mut r = Ref { file, path: String::new(), offset: 0.0, scale: 1.0 };
		if self.peek() == b'<' {
			r.path = self.path()?;
		}
		if self.eat(b'(') {
			while !self.eat(b')') {
				let k = self.name()?;
				self.want(b'=')?;
				match k {
					"offset" => r.offset = self.number()?,
					"scale" => r.scale = self.number()?,
					_ => drop(self.value("")?),
				}
				self.eat(b',');
			}
		}
		Ok(r)
	}
	fn dict(&mut self) -> Result<Vec<(String, V)>> {
		self.want(b'{')?;
		self.depth += 1;
		ensure!(self.depth < 200, "a dictionary is too deep");
		let mut o = Vec::new();
		while !self.eat(b'}') {
			let ty = self.name()?;
			let k = if matches!(self.peek(), b'"' | b'\'') { self.string()? } else { self.name()?.into() };
			self.want(b'=')?;
			let v = self.value(if ty == "dictionary" { "" } else { ty })?;
			o.push((k, v));
			self.eat(b',');
		}
		self.depth -= 1;
		Ok(o)
	}
	/// What stands in brackets after a prim, a property or the head of the file.
	fn meta(&mut self) -> Result<Vec<(String, V)>> {
		let mut o: Vec<(String, V)> = Vec::new();
		if !self.eat(b'(') {
			return Ok(o);
		}
		while !self.eat(b')') {
			if matches!(self.peek(), b'"' | b'\'') {
				let s = self.string()?;
				o.push(("comment".into(), V::Word(s)));
				continue;
			}
			let mut k = self.name()?;
			let how = EDITS.contains(&k).then_some(k);
			if how.is_some() {
				k = self.name()?;
			}
			self.want(b'=')?;
			let k = NAMES.iter().find(|n| n.0 == k).map_or(k, |n| n.1);
			let list = matches!(k, "references" | "payload" | "inheritPaths" | "specializes" | "apiSchemas" | "variantSetNames" | "subLayers");
			if k == "subLayers" {
				let v = self.value("")?;
				o.push((k.into(), v));
				continue;
			}
			let v = self.value("")?;
			if !list && how.is_none() {
				o.push((k.into(), v));
				continue;
			}
			// a single file or path is a reference too
			let one = |v: V| match (k, v) {
				("references" | "payload", V::Asset(file)) => V::Ref(Ref { file, path: String::new(), offset: 0.0, scale: 1.0 }),
				("references" | "payload", V::Path(path)) => V::Ref(Ref { file: String::new(), path, offset: 0.0, scale: 1.0 }),
				(_, v) => v,
			};
			let offset = if matches!(v, V::Asset(_)) && self.peek() == b'(' { Some(self.reference(String::new())?) } else { None };
			let mut l: Vec<V> = match v {
				V::Edit(e) => e.items.into_iter().map(one).collect(),
				V::None => vec![],
				v => vec![one(v)],
			};
			if let (Some(V::Ref(r)), Some(f)) = (l.first_mut(), offset) {
				(r.offset, r.scale) = (f.offset, f.scale);
			}
			edit(&mut o, k, how, l);
		}
		Ok(o)
	}
	fn layer(&mut self) -> Result<Layer> {
		self.line();
		let mut l = Layer { meta: self.meta()?, prims: vec![] };
		while self.peek() != 0 {
			let k = self.name()?;
			if k == "reorder" {
				self.name()?;
				self.want(b'=')?;
				self.value("")?;
				continue;
			}
			l.prims.push(self.prim(k)?);
		}
		Ok(l)
	}
	fn prim(&mut self, spec: &str) -> Result<Prim> {
		let spec = match spec { "def" => Spec::Def, "over" => Spec::Over, "class" => Spec::Class, s => bail!("'{s}' is not known here") };
		let kind = if self.peek() == b'"' { String::new() } else { self.name()?.into() };
		let mut p = Prim { spec, kind, name: self.string()?, meta: self.meta()?, ..Default::default() };
		self.body(&mut p)?;
		Ok(p)
	}
	fn body(&mut self, p: &mut Prim) -> Result<()> {
		self.want(b'{')?;
		self.depth += 1;
		ensure!(self.depth < 1000, "the tree of the file is too deep");
		while !self.eat(b'}') {
			let at = self.i;
			let k = self.name()?;
			match k {
				"def" | "over" | "class" => {
					let c = self.prim(k)?;
					p.kids.push(c);
				}
				"variantSet" => {
					let set = self.string()?;
					self.want(b'=')?;
					self.want(b'{')?;
					let mut l = Vec::new();
					while !self.eat(b'}') {
						let mut v = Prim { name: self.string()?, meta: self.meta()?, ..Default::default() };
						self.body(&mut v)?;
						l.push(v);
					}
					p.variants.push((set, l));
				}
				_ => {
					self.i = at;
					self.prop(p)?;
				}
			}
		}
		self.depth -= 1;
		Ok(())
	}
	fn prop(&mut self, prim: &mut Prim) -> Result<()> {
		let mut how = None;
		let (mut custom, mut uniform) = (false, false);
		let ty = loop {
			match self.name()? {
				"custom" => custom = true,
				"uniform" => uniform = true,
				"varying" | "config" => {}
				k if EDITS.contains(&k) => how = Some(k),
				k => break k,
			}
		};
		if how == Some("reorder") {
			// "reorder properties" and "reorder nameChildren": only an order
			self.want(b'=')?;
			self.value("")?;
			return Ok(());
		}
		let full = self.name()?;
		let (name, part) = ["timeSamples", "connect", "spline", "default"].iter().find_map(|s| Some((full.strip_suffix(s)?.strip_suffix('.')?, *s))).unwrap_or((full, ""));
		let rel = ty == "rel";
		let k = prim.props.iter().position(|p| p.name == name).unwrap_or_else(|| {
			prim.props.push(Prop { name: name.into(), ty: if rel { String::new() } else { ty.into() }, ..Default::default() });
			prim.props.len() - 1
		});
		let mut p = std::mem::take(&mut prim.props[k]);
		(p.custom, p.uniform) = (p.custom | custom, p.uniform | uniform);
		if self.eat(b'=') {
			match part {
				"timeSamples" => {
					self.want(b'{')?;
					while !self.eat(b'}') {
						let t = self.number()?;
						self.want(b':')?;
						let v = self.value(ty)?;
						p.samples.push((t, v));
						self.eat(b',');
					}
					p.samples.sort_by(|a, b| a.0.total_cmp(&b.0));
				}
				"spline" => {
					let mut deep = 0;
					while self.i < self.b.len() {
						match self.peek() {
							b'"' | b'\'' => {
								self.string()?;
								continue;
							}
							b'{' => deep += 1,
							b'}' => deep -= 1,
							_ => {}
						}
						self.i += 1;
						if deep == 0 {
							break;
						}
					}
				}
				_ if rel || part == "connect" => {
					let l = match self.value("")? {
						V::Edit(e) => e.items,
						V::None => vec![],
						v => vec![v],
					};
					let mut m: Vec<(String, V)> = p.targets.take().map(|t| ("t".to_string(), t)).into_iter().collect();
					edit(&mut m, "t", how, l);
					p.targets = m.pop().map(|x| x.1);
				}
				_ => p.value = Some(self.value(ty)?),
			}
		}
		if self.peek() == b'(' {
			p.meta.extend(self.meta()?);
		}
		prim.props[k] = p;
		Ok(())
	}
}
fn edit(o: &mut Vec<(String, V)>, k: &str, how: Option<&str>, l: Vec<V>) {
	let i = o.iter().position(|x| x.0 == k).unwrap_or_else(|| {
		o.push((k.into(), V::Edit(Edit::default())));
		o.len() - 1
	});
	let V::Edit(e) = &mut o[i].1 else { return };
	match how {
		None | Some("explicit") => *e = Edit { explicit: true, items: l, deleted: vec![] },
		Some("prepend") => {
			let old = std::mem::replace(&mut e.items, l);
			e.items.extend(old);
		}
		Some("delete") => e.deleted.extend(l),
		Some("reorder") => {}
		_ => e.items.extend(l),
	}
}

// ---- writing
pub fn print(l: &Layer) -> String {
	let mut o = String::from("#usda 1.0\n");
	metas(&mut o, &l.meta, 0);
	if !l.meta.is_empty() {
		o.push('\n');
	}
	for p in &l.prims {
		o.push('\n');
		prim(&mut o, p, 0);
	}
	o
}
fn tabs(o: &mut String, n: usize) {
	(0..n).for_each(|_| o.push_str("    "));
}
fn quoted(s: &str) -> String {
	let mut o = String::from("\"");
	for c in s.chars() {
		match c {
			'"' => o.push_str("\\\""),
			'\\' => o.push_str("\\\\"),
			'\n' => o.push_str("\\n"),
			'\r' => o.push_str("\\r"),
			'\t' => o.push_str("\\t"),
			c => o.push(c),
		}
	}
	o.push('"');
	o
}
fn metas(o: &mut String, m: &[(String, V)], deep: usize) {
	if m.is_empty() {
		return;
	}
	o.push_str("(\n");
	for (k, v) in m {
		tabs(o, deep + 1);
		let k = NAMES.iter().find(|n| n.1 == k).map_or(k.as_str(), |n| n.0);
		match v {
			V::Edit(e) => {
				let parts: [(&str, &[V]); 2] = [(if e.explicit { "" } else { "prepend " }, &e.items), ("delete ", &e.deleted)];
				for (how, l) in parts.into_iter().filter(|p| !p.1.is_empty()) {
					let _ = write!(o, "{how}{k} = [");
					list(o, l, deep);
					o.push(']');
				}
			}
			v => {
				let _ = write!(o, "{k} = ");
				value(o, v, "", deep + 1);
			}
		}
		o.push('\n');
	}
	tabs(o, deep);
	o.push(')');
}
fn list(o: &mut String, l: &[V], deep: usize) {
	for (i, v) in l.iter().enumerate() {
		if i > 0 {
			o.push_str(", ");
		}
		value(o, v, "", deep);
	}
}
fn float(o: &mut String, v: f64, single: bool) {
	let _ = if v.is_nan() {
		write!(o, "nan")
	} else if v.is_infinite() {
		write!(o, "{}inf", if v < 0.0 { "-" } else { "" })
	} else if single {
		write!(o, "{}", v as f32)
	} else {
		write!(o, "{v}")
	};
}
fn value(o: &mut String, v: &V, ty: &str, deep: usize) {
	let single = !matches!(ty.trim_end_matches("[]"), "double" | "double2" | "double3" | "double4" | "matrix4d" | "timecode" | "");
	let tuple = |o: &mut String, v: &[f64]| {
		let row = match v.len() { 16 => 4, 9 => 3, n => n };
		let quat = ty.starts_with("quat");
		if v.len() > row {
			o.push('(');
		}
		for (i, r) in v.chunks(row).enumerate() {
			o.push_str(if i > 0 { ", (" } else { "(" });
			for k in 0..r.len() {
				if k > 0 {
					o.push_str(", ");
				}
				float(o, r[if quat { (k + 3) % 4 } else { k }], single);
			}
			o.push(')');
		}
		if v.len() > row {
			o.push(')');
		}
	};
	match v {
		V::None => o.push_str("None"),
		V::Bool(b) => o.push_str(if *b { if ty == "bool" { "1" } else { "true" } } else if ty == "bool" { "0" } else { "false" }),
		V::Int(i) => drop(write!(o, "{i}")),
		V::Num(n) => float(o, *n, single),
		V::Word(s) => o.push_str(&quoted(s)),
		V::Asset(s) => {
			let q = if s.contains('@') { "@@@" } else { "@" };
			let _ = write!(o, "{q}{s}{q}");
		}
		V::Path(p) => drop(write!(o, "<{p}>")),
		V::Tuple(v) => tuple(o, v),
		V::Ints(l) => {
			o.push('[');
			for (i, v) in l.iter().enumerate() {
				let _ = write!(o, "{}{v}", if i > 0 { ", " } else { "" });
			}
			o.push(']');
		}
		V::Floats(l, 1) => {
			o.push('[');
			for (i, v) in l.iter().enumerate() {
				if i > 0 {
					o.push_str(", ");
				}
				float(o, *v as f64, true);
			}
			o.push(']');
		}
		V::Floats(l, n) => {
			o.push('[');
			let mut d = Vec::with_capacity(16);
			for (i, v) in l.chunks_exact((*n).max(1) as usize).enumerate() {
				if i > 0 {
					o.push_str(", ");
				}
				d.clear();
				d.extend(v.iter().map(|v| *v as f64));
				tuple(o, &d);
			}
			o.push(']');
		}
		V::Words(l) => {
			o.push('[');
			for (i, s) in l.iter().enumerate() {
				let _ = if ty == "asset[]" { write!(o, "{}@{s}@", if i > 0 { ", " } else { "" }) } else { write!(o, "{}{}", if i > 0 { ", " } else { "" }, quoted(s)) };
			}
			o.push(']');
		}
		V::Dict(d) => {
			o.push_str("{\n");
			for (k, v) in d {
				tabs(o, deep + 1);
				let ty = kind_of(v);
				let _ = write!(o, "{ty} {} = ", quoted(k));
				value(o, v, ty, deep + 1);
				o.push('\n');
			}
			tabs(o, deep);
			o.push('}');
		}
		V::Edit(e) => {
			o.push('[');
			list(o, &e.items, deep);
			o.push(']');
		}
		V::Ref(r) => {
			if !r.file.is_empty() {
				let _ = write!(o, "@{}@", r.file);
			}
			if !r.path.is_empty() {
				let _ = write!(o, "<{}>", r.path);
			}
			if (r.offset, r.scale) != (0.0, 1.0) {
				let _ = write!(o, " (offset = {}; scale = {})", r.offset, r.scale);
			}
		}
	}
}
/// The type of a value that has none of its own, in dictionaries.
pub fn kind_of(v: &V) -> &'static str {
	match v {
		V::Bool(_) => "bool",
		V::Int(_) => "int",
		V::Num(_) => "double",
		V::Asset(_) => "asset",
		V::Tuple(t) => match t.len() { 2 => "double2", 3 => "double3", 4 => "double4", 9 => "matrix3d", _ => "matrix4d" },
		V::Ints(_) => "int[]",
		V::Floats(_, 1) => "float[]",
		V::Floats(_, 2) => "float2[]",
		V::Floats(_, 3) => "float3[]",
		V::Floats(..) => "float4[]",
		V::Words(_) => "string[]",
		V::Dict(_) => "dictionary",
		_ => "string",
	}
}
fn prim(o: &mut String, p: &Prim, deep: usize) {
	tabs(o, deep);
	o.push_str(match p.spec { Spec::Def => "def ", Spec::Over => "over ", Spec::Class => "class " });
	if !p.kind.is_empty() {
		let _ = write!(o, "{} ", p.kind);
	}
	let _ = write!(o, "{} ", quoted(&p.name));
	if !p.meta.is_empty() {
		metas(o, &p.meta, deep);
	}
	o.push('\n');
	tabs(o, deep);
	o.push_str("{\n");
	for a in &p.props {
		let head = |o: &mut String| {
			tabs(o, deep + 1);
			if a.custom {
				o.push_str("custom ");
			}
			if a.uniform {
				o.push_str("uniform ");
			}
			o.push_str(if a.ty.is_empty() { "rel" } else { &a.ty });
			o.push(' ');
			o.push_str(&a.name);
		};
		let to = |o: &mut String| {
			if let Some(V::Edit(e)) = &a.targets {
				if let [v] = &e.items[..] {
					value(o, v, "", deep + 1);
				} else {
					o.push('[');
					list(o, &e.items, deep + 1);
					o.push(']');
				}
			}
		};
		if a.ty.is_empty() || a.value.is_some() || (a.samples.is_empty() && a.targets.is_none()) {
			head(o);
			if a.ty.is_empty() {
				if a.targets.is_some() {
					o.push_str(" = ");
					to(o);
				}
			} else if let Some(v) = &a.value {
				o.push_str(" = ");
				value(o, v, &a.ty, deep + 1);
			}
			if !a.meta.is_empty() {
				o.push(' ');
				metas(o, &a.meta, deep + 1);
			}
			o.push('\n');
		}
		if !a.samples.is_empty() {
			head(o);
			o.push_str(".timeSamples = {\n");
			for (t, v) in &a.samples {
				tabs(o, deep + 2);
				let _ = write!(o, "{t}: ");
				value(o, v, &a.ty, deep + 2);
				o.push_str(",\n");
			}
			tabs(o, deep + 1);
			o.push('}');
			if a.value.is_none() && !a.meta.is_empty() {
				o.push(' ');
				metas(o, &a.meta, deep + 1);
			}
			o.push('\n');
		}
		if !a.ty.is_empty() && a.targets.is_some() {
			head(o);
			o.push_str(".connect = ");
			to(o);
			o.push('\n');
		}
	}
	for (i, k) in p.kids.iter().enumerate() {
		if i > 0 || !p.props.is_empty() {
			o.push('\n');
		}
		prim(o, k, deep + 1);
	}
	tabs(o, deep);
	o.push_str("}\n");
}
