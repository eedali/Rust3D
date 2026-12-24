//! Words: strings and their way to curves.
use super::*;
use glam::{Mat4, Vec3};
use r3d_core::{Curve, Font, TextAlign, TextSettings};
use r3d_nodes::field::{Col, Nothing, items};

/// `*` stands for anything.
pub(super) fn wild(pattern: &str, s: &str) -> bool {
	let parts: Vec<&str> = pattern.split('*').collect();
	if parts.len() == 1 {
		return pattern == s;
	}
	let Some(mut rest) = s.strip_prefix(parts[0]) else { return false };
	for p in &parts[1..parts.len() - 1] {
		match rest.find(p) {
			Some(i) => rest = &rest[i + p.len()..],
			None => return false,
		}
	}
	rest.ends_with(parts[parts.len() - 1])
}
fn string(name: &str) -> S {
	S::new(name, K::String, "")
}
/// How a value is written, `[[fill]<>^][+| ][0][width][.digits][d x X b o c e E f F g G s]` as in Python; `###` are the digits of a frame number.
struct Form {
	fill: char,
	side: Option<char>,
	sign: Option<char>,
	zero: bool,
	width: usize,
	digits: Option<usize>,
	/// 'n' for none
	kind: char,
}
impl Form {
	fn read(how: &str) -> Option<Form> {
		let c: Vec<char> = how.chars().collect();
		let mut f = Form { fill: ' ', side: None, sign: None, zero: false, width: 0, digits: None, kind: 'n' };
		let mut i = 0;
		if c.len() > 1 && "<>^".contains(c[1]) {
			(f.fill, f.side, i) = (c[0], Some(c[1]), 2);
		} else if c.first().is_some_and(|c| "<>^".contains(*c)) {
			(f.side, i) = (Some(c[0]), 1);
		}
		if let Some(s) = c.get(i).filter(|c| "+- ".contains(**c)) {
			(f.sign, i) = (Some(*s), i + 1);
		}
		if c.get(i) == Some(&'#') {
			let n = c[i..].iter().filter(|c| **c == '#').count();
			return (n == c.len() - i).then_some(Form { zero: true, width: n, kind: 'd', ..f });
		}
		if c.get(i) == Some(&'0') {
			(f.zero, i) = (true, i + 1);
		}
		let number = |i: &mut usize| {
			let from = *i;
			while c.get(*i).is_some_and(|c| c.is_ascii_digit()) {
				*i += 1;
			}
			c[from..*i].iter().collect::<String>().parse::<usize>().ok()
		};
		f.width = number(&mut i).unwrap_or(0).min(1000);
		if c.get(i) == Some(&'.') {
			i += 1;
			f.digits = Some(number(&mut i)?.min(60));
		}
		if let Some(k) = c.get(i).filter(|k| "dxXbocCeEfFgGs".contains(**k)) {
			(f.kind, i) = (*k, i + 1);
		}
		(i == c.len()).then_some(f)
	}
	fn pad(&self, s: String, side: char) -> String {
		let gap = self.width.saturating_sub(s.chars().count());
		let left = match self.side.unwrap_or(side) {
			'<' => 0,
			'^' => gap / 2,
			_ => gap,
		};
		let fill = |n: usize| std::iter::repeat_n(self.fill, n);
		fill(left).chain(s.chars()).chain(fill(gap - left)).collect()
	}
	fn float(&self, x: f32) -> String {
		let x = x.abs();
		// 1.5e2 -> 1.5e+02
		let exp = |s: String| s.split_once('e').map(|(a, e)| { let e: i32 = e.parse().unwrap_or(0); format!("{a}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs()) }).unwrap_or(s);
		let small = |s: String| if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
		let s = match (self.kind.to_ascii_lowercase(), self.digits) {
			_ if !x.is_finite() => format!("{x}").to_lowercase(),
			('d', _) => format!("{:.0}", x.round()),
			('f', d) => format!("{x:.*}", d.unwrap_or(6)),
			('e', d) => exp(format!("{x:.*e}", d.unwrap_or(6))),
			('n', None) => {
				let e = format!("{x:e}");
				let p: i32 = e.split_once('e').and_then(|e| e.1.parse().ok()).unwrap_or(0);
				if (-4..7).contains(&p) { format!("{x}") } else { exp(e) }
			}
			(_, d) => {
				let d = d.unwrap_or(6).max(1);
				let e = format!("{x:.*e}", d - 1);
				let (a, p) = e.split_once('e').map(|(a, p)| (a, p.parse::<i32>().unwrap_or(0))).unwrap_or((&e, 0));
				if (-4..d as i32).contains(&p) { small(format!("{x:.*}", (d as i32 - 1 - p) as usize)) } else { exp(format!("{}e{p}", small(a.to_string()))) }
			}
		};
		if self.kind.is_uppercase() { s.to_uppercase() } else { s }
	}
	fn number(&self, below: bool, body: String) -> String {
		let sign = match self.sign {
			_ if below => "-",
			Some('+') => "+",
			Some(' ') => " ",
			_ => "",
		};
		let gap = if self.zero && self.side.is_none() { self.width.saturating_sub(sign.len() + body.len()) } else { 0 };
		self.pad(format!("{sign}{}{body}", "0".repeat(gap)), '>')
	}
}
/// A value as text; nothing when the form is wrong or not one for this kind of value.
fn shape(c: &Val, how: &str) -> Option<String> {
	let f = Form::read(how)?;
	let c = match c {
		Val::Str(s) => {
			let s: String = s.chars().take(f.digits.unwrap_or(usize::MAX)).collect();
			return ("ns".contains(f.kind) && !f.zero && f.sign.is_none()).then(|| f.pad(s, '<'));
		}
		Val::Field(x) => single(x),
		_ => return Some(String::new()),
	};
	if f.kind == 's' {
		return None;
	}
	let many = |v: &[f32]| f.pad(format!("({})", v.iter().map(|x| format!("{}{}", if x.is_sign_negative() { "-" } else { "" }, f.float(*x))).collect::<Vec<_>>().join(", ")), '>');
	Some(match c {
		Cell::Int(x) => {
			let v = x.unsigned_abs();
			match f.kind {
				'x' => f.number(x < 0, format!("{v:x}")),
				'X' => f.number(x < 0, format!("{v:X}")),
				'b' => f.number(x < 0, format!("{v:b}")),
				'o' => f.number(x < 0, format!("{v:o}")),
				'c' => f.pad(char::from_u32(x as u32)?.to_string(), '<'),
				'n' | 'd' if f.digits.is_none() => f.number(x < 0, v.to_string()),
				_ => f.number(x < 0, f.float(x as f32)),
			}
		}
		Cell::Float(_) if "xXboc".contains(f.kind) => return None,
		Cell::Float(x) => {
			let s = f.float(x);
			f.number(x.is_sign_negative() && (f.kind != 'd' || s != "0"), s)
		}
		Cell::Bool(x) => f.pad(x.to_string(), '<'),
		Cell::Vec(v) => many(&v.to_array()),
		Cell::Color(v) => many(&v.to_array()),
		Cell::Rot(q) => many(&r3d_nodes::field::to_euler(q).to_array()),
		Cell::Mat(m) => m.to_string(),
	})
}
/// A whole number with other digits than ten; the sign belongs to the length.
fn in_base(v: i32, base: u32, pad: usize) -> String {
	let mut d = Vec::new();
	let mut x = v.unsigned_abs();
	while x > 0 || d.is_empty() {
		d.push(char::from_digit(x % base, base).unwrap());
		x /= base;
	}
	let sign = if v < 0 { "-" } else { "" };
	while d.len() + sign.len() < pad {
		d.push('0');
	}
	sign.chars().chain(d.into_iter().rev()).collect()
}
fn single(f: &Field) -> Cell {
	evaluate(&Nothing(1), &[f]).pop().unwrap().get(0)
}

/// What a font says about itself, at the size at which its tallest box is one unit high.
struct Metric {
	scale: f32,
	up: f32,
	down: f32,
}
fn metric(doc: &Document, font: Id<Font>) -> Metric {
	let own = doc.fonts.get(font).and_then(|f| {
		let f = ttf_parser::Face::parse(&f.data, 0).ok()?;
		let (b, u) = (f.global_bounding_box(), f.units_per_em() as f32);
		let k = 1.0 / (b.y_max as f32 - b.y_min as f32);
		(k > 0.0 && k.is_finite()).then(|| Metric { scale: u * k, up: f.ascender() as f32 * k, down: -f.descender() as f32 * k })
	});
	// the font of the program, as tall as the one texts of .blend files are written in
	own.unwrap_or(Metric { scale: 0.9374, up: 0.8, down: 0.2 })
}
struct Letter {
	ch: char,
	line: usize,
	word: usize,
	x: f32,
	wide: f32,
}
struct Row {
	range: std::ops::Range<usize>,
	/// where its last letter ends; blanks behind it do not count
	end: f32,
	wrapped: bool,
}
/// Letters one behind the other, broken between words when they pass the limit. Blanks are letters without a shape.
fn rows(text: &str, wide: &dyn Fn(char) -> f32, limit: f32) -> (Vec<Letter>, Vec<Row>) {
	let mut l: Vec<Letter> = Vec::new();
	let mut out = Vec::new();
	let (mut x, mut word, mut first, mut cut) = (0.0, 0, 0, 0);
	let end = |l: &[Letter]| l.iter().rev().find(|c| !c.ch.is_whitespace()).map_or(0.0, |c| c.x + c.wide);
	for ch in text.chars().filter(|c| *c != '\r') {
		let blank = ch.is_whitespace();
		word += blank as usize;
		let w = if ch == '\n' { 0.0 } else { wide(ch) };
		l.push(Letter { ch, line: out.len(), word, x, wide: w });
		x += w;
		if ch == '\n' {
			out.push(Row { range: first..l.len(), end: end(&l[first..]), wrapped: false });
			(first, cut, x) = (l.len(), l.len(), 0.0);
		} else if blank {
			cut = l.len();
		} else if limit > 0.0 && x > limit * 1.0001 && cut > first {
			out.push(Row { range: first..cut, end: end(&l[first..cut]), wrapped: true });
			let back = l[cut].x;
			l[cut..].iter_mut().for_each(|c| (c.x, c.line) = (c.x - back, out.len()));
			(first, x) = (cut, x - back);
		}
	}
	out.push(Row { range: first..l.len(), end: end(&l[first..]), wrapped: false });
	(l, out)
}
/// Outline of a text as the layout of the program draws it.
fn drawn(doc: &Document, font: Id<Font>, body: &str, size: f32, align: TextAlign) -> Curve {
	let c = Curve { flat: true, text: TextSettings { enabled: true, body: body.into(), font, size, align, ..Default::default() }, ..Default::default() };
	r3d_geom::curve::text::layout(doc, &c)
}
fn string_to_curves(r: &mut Run, n: &Node) -> Result<()> {
	let body = r.text(n, "String")?;
	let font = r.id::<Font>(n, "font").unwrap_or(Id::NONE);
	let mut get = |s: &str| r.one::<f32>(n, s);
	let (size, chars, words, lines, width, height) = (get("Size")?, get("Character Spacing")?, get("Word Spacing")?, get("Line Spacing")?, get("Text Box Width")?, get("Text Box Height")?);
	let doc = r.doc;
	let m = metric(doc, font);
	// a letter on the right of the origin begins as far left of it as it is wide
	let start = |body: &str, skip: usize, a: TextAlign| drawn(doc, font, body, 1.0, a).splines.get(skip).and_then(|s| s.points.first()).map(|p| p.co.x);
	let advance = |c: char| start(c.encode_utf8(&mut [0; 4]), 0, TextAlign::Left).zip(start(c.encode_utf8(&mut [0; 4]), 0, TextAlign::Right)).map_or(0.0, |(a, b)| a - b);
	let mut known: rustc_hash::FxHashMap<char, f32> = Default::default();
	for c in body.chars() {
		known.entry(c).or_insert_with(|| match c {
			c if c.is_whitespace() => start("H", 0, TextAlign::Left).zip(start("H H", 1, TextAlign::Left)).map_or(0.3, |(a, b)| b - a - advance('H')) * words * if c == '\t' { 4.0 } else { 1.0 },
			c => advance(c),
		});
	}
	// closer letters keep their proportions, wider ones all get the same gap
	let gap = (chars - 1.0).max(0.0) * 0.5;
	let wide = |c: char| known[&c] * m.scale * chars.clamp(0.0, 1.0) + gap;
	let place = |size: f32| rows(&body, &wide, if size > 0.0 { width / size } else { 0.0 });
	let room = |size: f32| if height > 0.0 || width > 0.0 { ((height / (size * lines).max(1e-6) + 1e-3).floor() as usize).max(1) } else { usize::MAX };
	let over = r.ps(n, "overflow");
	let mut size = size;
	if over == "scale_to_fit" && size > 0.0 {
		let fits = |s: f32| {
			let (_, l) = place(s);
			l.len() <= room(s) && (width <= 0.0 || l.iter().all(|r| r.end * s <= width * 1.0001))
		};
		if !fits(size) {
			let (mut a, mut b) = (0.0, size);
			for _ in 0..24 {
				let c = (a + b) * 0.5;
				if fits(c) { a = c } else { b = c }
			}
			size = a;
		}
	}
	let (mut l, mut row) = place(size);
	let mut rest = String::new();
	if over == "truncate" && row.len() > room(size) {
		row.truncate(room(size));
		let k = row.last().unwrap().range.end;
		rest = l[k..].iter().map(|c| c.ch).collect();
		l.truncate(k);
	}
	let limit = if size > 0.0 { width / size } else { 0.0 };
	let (align, up) = (r.ps(n, "align"), r.ps(n, "align_y"));
	for w in &row {
		let l = &mut l[w.range.clone()];
		let free = if limit > 0.0 { limit - w.end } else { -w.end };
		let last = l.iter().rposition(|c| !c.ch.is_whitespace()).unwrap_or(0);
		let mut add = match align.as_str() {
			"center" => free * 0.5,
			"right" => free,
			_ => 0.0,
		};
		let gaps = l[..last].iter().filter(|c| c.ch.is_whitespace()).count();
		for (i, c) in l.iter_mut().enumerate() {
			if limit > 0.0 && align == "justify" && w.wrapped && gaps > 0 && i < last && c.ch.is_whitespace() {
				add += free / gaps as f32;
			} else if limit > 0.0 && align == "flush" && i > 0 && last > 0 {
				// up to the edge, without the gap after the last letter
				add += (free + gap) / last as f32;
			}
			c.x += add;
		}
	}
	let deep = (row.len() - 1) as f32 * lines;
	let y = match up.as_str() {
		"top" => -m.up,
		"middle" => (deep - m.up + m.down) * 0.5,
		"bottom_baseline" => deep,
		"bottom" => deep + m.down,
		_ => 0.0,
	};
	// ---- one shape for every kind of letter
	let pivot = r.ps(n, "pivot");
	let (dx, dy) = match pivot.as_str() {
		"midpoint" => (0.5, 0.5),
		p => (if p.ends_with("left") { 0.0 } else if p.ends_with("right") { 1.0 } else { 0.5 }, if p.starts_with("top") { 1.0 } else { 0.0 }),
	};
	let mut i = Instances::default();
	let mut seen: Vec<(char, Vec3)> = Vec::new();
	let mut index = Vec::with_capacity(l.len());
	for c in &l {
		let ch = if c.ch.is_whitespace() { ' ' } else { c.ch };
		let k = seen.iter().position(|x| x.0 == ch).unwrap_or_else(|| {
			let mut s = if ch == ' ' { Curve::default() } else { drawn(doc, font, ch.encode_utf8(&mut [0; 4]), size * m.scale, TextAlign::Left) };
			s.splines.iter_mut().for_each(|s| s.resolution = 12);
			let mut o = if s.splines.is_empty() { Geo::default() } else { Geo::from(crate::spline::Curves::from(&s)) };
			o.name = ch.to_string();
			let b = o.bounds(&|_| None).unwrap_or_default();
			seen.push((ch, Vec3::new(b.0.x + (b.1.x - b.0.x) * dx, b.0.y + (b.1.y - b.0.y) * dy, 0.0)));
			i.what.push(Source::Geo(Arc::new(o)));
			seen.len() - 1
		});
		index.push(k as u32);
	}
	let names = ["line", "word", "pivot"].map(|s| secret(r, n, s));
	i.matrix = l.iter().map(|c| Mat4::from_translation(Vec3::new(c.x, y - c.line as f32 * lines, 0.0) * size)).collect::<Vec<_>>().into();
	i.attrs.insert(names[0].clone(), Col::Int(l.iter().map(|c| c.line as i32).collect()));
	i.attrs.insert(names[1].clone(), Col::Int(l.iter().map(|c| c.word as i32).collect()));
	i.attrs.insert(names[2].clone(), Col::Vec(index.iter().map(|k| seen[*k as usize].1).collect()));
	i.index = index.into();
	put(r, n, "Curve Instances", if l.is_empty() { Geo::default() } else { i.into() });
	r.out(n, "Remainder", rest);
	r.out(n, "Line", attribute(Kind::Int, &names[0]));
	r.out(n, "Word", attribute(Kind::Int, &names[1]));
	r.out(n, "Pivot Point", attribute(Kind::Vec, &names[2]));
	Ok(())
}

pub(super) fn init() {
	reg(node("join_strings", "Join Strings", "text").inputs([string("Delimiter"), S::plain("Strings", K::String).many()]).outputs([S::plain("String", K::String)]), |r, n| {
		let d = r.text(n, "Delimiter")?;
		let l: Vec<String> = r.inputs(n, "Strings")?.into_iter().filter_map(|v| if let Val::Str(s) = v { Some(s.to_string()) } else { None }).collect();
		r.out(n, "String", l.join(&d));
		Ok(())
	});
	reg(node("replace_string", "Replace String", "text").inputs([string("String"), string("Find"), string("Replace")]).outputs([S::plain("String", K::String)]), |r, n| {
		let (s, f, t) = (r.text(n, "String")?, r.text(n, "Find")?, r.text(n, "Replace")?);
		r.out(n, "String", if f.is_empty() { s.to_string() } else { s.replace(&*f, &t) });
		Ok(())
	});
	reg(node("slice_string", "Slice String", "text").inputs([string("String"), S::int("Position", 0), S::int("Length", 10).min(0.0)]).outputs([S::plain("String", K::String)]), |r, n| {
		let (s, a, l) = (r.text(n, "String")?, r.one::<i32>(n, "Position")?.max(0), r.one::<i32>(n, "Length")?.max(0));
		r.out(n, "String", s.chars().skip(a as usize).take(l as usize).collect::<String>());
		Ok(())
	});
	reg(node("string_length", "String Length", "text").inputs([string("String")]).outputs([S::plain("Length", K::Int)]), |r, n| {
		let s = r.text(n, "String")?;
		r.out(n, "Length", s.chars().count() as i32);
		Ok(())
	});
	reg(
		node("find_in_string", "Find in String", "text")
			.props([PropDef::choice("mode", &["from_start", "from_end"])])
			.inputs([string("String"), string("Search")])
			.outputs([S::plain("First Found", K::Int).desc("Letters before it; 0 when it is not there, then Count is 0 too"), S::plain("Count", K::Int)]),
		|r, n| {
			let (s, f) = (r.text(n, "String")?, r.text(n, "Search")?);
			let at = if f.is_empty() { None } else if r.ps(n, "mode") == "from_end" { s.rfind(&*f) } else { s.find(&*f) };
			r.out(n, "First Found", at.map_or(0, |i| s[..i].chars().count() as i32));
			r.out(n, "Count", if f.is_empty() { 0 } else { s.matches(&*f).count() as i32 });
			Ok(())
		},
	);
	reg(
		node("match_string", "Match String", "text").props([PropDef::choice("operation", &["starts_with", "ends_with", "contains", "wildcard"])]).inputs([string("String"), string("Key")]).outputs([S::plain("Result", K::Bool)]),
		|r, n| {
			let (s, k) = (r.text(n, "String")?, r.text(n, "Key")?);
			let v = match r.ps(n, "operation").as_str() {
				"ends_with" => s.ends_with(&*k),
				"contains" => s.contains(&*k),
				"wildcard" => wild(&k, &s),
				_ => s.starts_with(&*k),
			};
			r.out(n, "Result", v);
			Ok(())
		},
	);
	reg(
		node("value_to_string", "Value to String", "text").props([PropDef::choice("data_type", &["float", "int", "vector"])]).inputs([any("Value"), S::int("Decimals", 0).range(0.0, 20.0).show_if("data_type=float|vector"), S::int("Base", 10).range(2.0, 36.0).show_if("data_type=int").desc("How many digits there are: 2, 10, 16 ..."), S::int("Padding", 0).min(0.0).show_if("data_type=int").desc("At least so long, filled up with zeros")]).outputs([S::plain("String", K::String)]),
		|r, n| {
			let k = kind_of(r, n);
			let v = r.field(n, "Value", k)?;
			if k == Kind::Int {
				let (base, pad) = (r.one::<i32>(n, "Base")?, r.one::<i32>(n, "Padding")?.clamp(0, 1000) as usize);
				let v = eval::<i32>(&Nothing(1), &v).at(0);
				r.out(n, "String", if (2..=36).contains(&base) { in_base(v, base as u32, pad) } else { String::new() });
				return Ok(());
			}
			let d = r.one::<i32>(n, "Decimals")?.clamp(0, 20);
			r.out(n, "String", shape(&Val::Field(v), &format!(".{d}f")).unwrap_or_default());
			Ok(())
		},
	);
	reg(
		node("string_to_value", "String to Value", "text")
			.props([PropDef::choice("data_type", &["float", "int"])])
			.inputs([string("String"), S::int("Base", 10).range(2.0, 36.0).show_if("data_type=int").desc("How many digits there are: 2, 10, 16 ...")])
			.outputs([S::plain("Value", K::Any), S::plain("Length", K::Int).desc("Letters that belong to the number")]),
		|r, n| {
			let s = r.text(n, "String")?;
			if r.ps(n, "data_type") == "int" {
				let base = r.one::<i32>(n, "Base")?;
				let sign = s.starts_with('-') as usize;
				let l = if (2..=36).contains(&base) { sign + s[sign..].bytes().take_while(|c| (*c as char).is_digit(base as u32)).count() } else { 0 };
				let v = i32::from_str_radix(&s[..l], base.clamp(2, 36) as u32).ok();
				r.out(n, "Value", v.unwrap_or(0));
				r.out(n, "Length", v.map_or(0, |_| l as i32));
				return Ok(());
			}
			// the longest beginning that is a number
			let l = if s.starts_with('+') { 0 } else { (1..=s.len()).rev().filter(|i| s.is_char_boundary(*i)).find(|i| s[..*i].parse::<f64>().is_ok()).unwrap_or(0) };
			r.out(n, "Value", s[..l].parse::<f64>().unwrap_or(0.0) as f32);
			r.out(n, "Length", l as i32);
			Ok(())
		},
	);
	reg(node("special_characters", "Special Characters", "text").outputs([S::plain("Line Break", K::String), S::plain("Tab", K::String)]), |r, n| {
		r.out(n, "Line Break", char::from(10).to_string());
		r.out(n, "Tab", char::from(9).to_string());
		Ok(())
	});
	graph::register_dynamic("format_string", |_, _, n| {
		let d = defs::def(DefKind::Node, &n.kind).unwrap();
		let mut i = d.inputs.clone();
		i.extend(super::attributes::item_sockets(&d.get(&n.params, "items")));
		Sockets { inputs: i, outputs: d.outputs.clone() }
	});
	reg(
		node("format_string", "Format String", "text")
			.desc("Values in the middle of a text: {name}, {name:.2f}, {name:03}, {} for the next one, {0} by number; {{ and }} for real braces")
			.props([PropDef::new("items", super::attributes::item_list(&[("value", "float")])).desc("Values: [[name, kind], ...]")])
			.inputs([S::new("Format", K::String, "{value}")])
			.outputs([S::plain("String", K::String)]),
		|r, n| {
			let f = r.text(n, "Format")?;
			let l = items(&r.param(n, "items"));
			let mut out = String::new();
			let mut rest = &f[..];
			// {} takes the next value, {1} the one with this number; a text has either one of them or names and numbers
			let (mut next, mut named) = (0, false);
			let mut wrong = None;
			while let Some(i) = rest.find(['{', '}']) {
				out.push_str(&rest[..i]);
				let c = &rest[i..i + 1];
				rest = &rest[i + 1..];
				if let Some(x) = rest.strip_prefix(c) {
					out.push_str(c);
					rest = x;
					continue;
				}
				let Some(end) = rest.find('}').filter(|_| c == "{") else {
					wrong = Some("a brace has no partner".to_string());
					break;
				};
				let (name, how) = rest[..end].split_once(':').unwrap_or((&rest[..end], ""));
				rest = &rest[end + 1..];
				let place = if name.is_empty() {
					next += 1;
					Some(next - 1)
				} else {
					named = true;
					l.iter().position(|x| x.0 == name).or_else(|| name.parse().ok())
				};
				if next > 0 && named {
					wrong = Some("{} does not go together with names or numbers".to_string());
					break;
				}
				let Some((name, _)) = place.and_then(|p| l.get(p)) else {
					wrong = Some(if name.is_empty() { format!("there are only {} values", l.len()) } else { format!("there is no value '{name}'") });
					break;
				};
				match shape(&r.input(n, name)?, how) {
					Some(s) => out.push_str(&s),
					None => {
						wrong = Some(format!("'{how}' is no way to write '{name}'"));
						break;
					}
				}
			}
			if let Some(w) = wrong {
				r.warn(n, w);
				return Ok(());
			}
			out.push_str(rest);
			r.out(n, "String", out);
			Ok(())
		},
	);
	reg(
		node("string_to_curves", "String to Curves", "text")
			.desc("Every letter as an instance of its outline; blanks are instances of nothing")
			.props([
				PropDef::reference("font", r3d_core::DataKind::Font),
				PropDef::choice("align", &["left", "center", "right", "justify", "flush"]),
				PropDef::choice("align_y", &["top_baseline", "top", "middle", "bottom_baseline", "bottom"]),
				PropDef::choice("pivot", &["midpoint", "top_left", "top_center", "top_right", "bottom_left", "bottom_center", "bottom_right"]).desc("Which place of a letter Pivot Point gives"),
				PropDef::choice("overflow", &["overflow", "scale_to_fit", "truncate"]).desc("What happens when the text does not fit into its box"),
			])
			.inputs([
				string("String"),
				S::float("Size", 1.0).min(0.0).desc("Height of the tallest box of the font"),
				S::float("Character Spacing", 1.0).min(0.0),
				S::float("Word Spacing", 1.0).min(0.0),
				S::float("Line Spacing", 1.0).min(0.0),
				S::float("Text Box Width", 0.0).min(0.0).desc("0 = as wide as it gets"),
				S::float("Text Box Height", 0.0).min(0.0),
			])
			.outputs([geo_in("Curve Instances"), S::plain("Remainder", K::String).desc("What was cut off"), S::plain("Line", K::Int), S::plain("Word", K::Int), S::plain("Pivot Point", K::Vector)]),
		string_to_curves,
	);
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn patterns_and_numbers() {
		assert!(wild("a*c", "abc") && wild("*", "") && wild("a*b*c", "a1b2c") && !wild("a*b", "abc") && !wild("ab", "abc"));
		let t = |v: Val, how: &str| shape(&v, how).unwrap_or("wrong".into());
		let f = |v: f32, how: &str| t(v.into(), how);
		let i = |v: i32, how: &str| t(v.into(), how);
		assert_eq!([f(4.14159, ".2f"), f(2.6, "d"), f(-1.0 / 3.0, ""), f(1e20, "+"), f(12345678.0, ""), f(1234567.0, ".3"), f(1e-4, "G"), f(2.5, "E"), f(2.5, "08.3f"), f(2.5, "x")], ["4.14", "3", "-0.33333334", "+1e+20", "1.2345678e+07", "1.23e+06", "0.0001", "2.500000E+00", "0002.500", "wrong"]);
		assert_eq!([i(7, "03"), i(-7, "03d"), i(-300, "X"), i(7, "+"), i(-300, "*^9"), i(7, "<4"), i(7, "####"), i(7, "_")], ["007", "-07", "-12C", "+7", "**-300***", "7   ", "0007", "wrong"]);
		assert_eq!([t("hey".into(), "^7"), t("hey".into(), "5"), t("hey".into(), ".2"), t("hey".into(), "05")], ["  hey  ", "hey  ", "he", "wrong"]);
		assert_eq!([in_base(255, 16, 0), in_base(-255, 16, 6), in_base(5, 2, 8), in_base(-7, 10, 3), in_base(0, 10, 0)], ["ff", "-000ff", "00000101", "-07", "0"]);
	}
	#[test]
	fn words_are_broken_and_spread() {
		let wide = |c: char| if c.is_whitespace() { 0.5 } else { 1.0 };
		let (l, r) = rows("ab cd\ne", &wide, 3.0);
		assert_eq!(l.iter().map(|c| (c.line, c.word)).collect::<Vec<_>>(), [(0, 0), (0, 0), (0, 1), (1, 1), (1, 1), (1, 2), (2, 2)]);
		assert_eq!(r.iter().map(|r| (r.end, r.wrapped)).collect::<Vec<_>>(), [(2.0, true), (2.0, false), (1.0, false)]);
		assert_eq!(rows("abcdef", &wide, 3.0).1.len(), 1);
	}
}
