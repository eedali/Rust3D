//! Numbers and other values inside text: `{value:,.1}`, `{objects/Cube/location/0:.2}`, `{=frame/24:.1}`.
use r3d_core::{Document, PropMap, Value};

/// Marks between thousands and before decimals.
pub fn marks(locale: &str) -> (&'static str, &'static str) {
	match locale {
		"tr" | "de" | "es" | "it" | "pt" | "nl" | "id" | "da" | "el" => (".", ","),
		"fr" | "pl" | "cs" | "sv" | "fi" | "nb" | "uk" | "ru" | "hu" => ("\u{202f}", ","),
		"ch" => ("\u{2019}", "."),
		_ => (",", "."),
	}
}
/// `[+][0][width][,][.decimals][kind]`; kinds: `%` share, `s` 1.2K, `t` 1:05, `T` 1:02:05, `x` hexadecimal.
/// None when that is not what the text says.
pub fn format(v: f64, spec: &str, locale: &str) -> Option<String> {
	let mut s = spec.trim();
	let mut eat = |c: char| s.strip_prefix(c).map(|r| s = r).is_some();
	let plus = eat('+');
	let zero = eat('0');
	let digits = |s: &mut &str| {
		let n = s.bytes().take_while(u8::is_ascii_digit).count();
		let v = s[..n].parse::<usize>().ok();
		*s = &s[n..];
		v
	};
	let width = digits(&mut s).unwrap_or(0).min(64);
	let group = s.strip_prefix(',').map(|r| s = r).is_some();
	let mut decimals = None;
	if let Some(r) = s.strip_prefix('.') {
		s = r;
		decimals = Some(digits(&mut s)?.min(12));
	}
	let kind = s;
	let (thousand, point) = marks(locale);
	if !v.is_finite() {
		return Some("-".into());
	}
	let mut v = v;
	let (mut head, mut tail) = ("", String::new());
	match kind {
		"" => {}
		"%" => {
			v *= 100.0;
			if locale == "tr" { head = "%" } else { tail = "%".into() }
		}
		"s" => {
			let tr = locale == "tr";
			let list: [(f64, &str); 4] = if tr { [(1e12, " Tn"), (1e9, " Mr"), (1e6, " Mn"), (1e3, " B")] } else { [(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "K")] };
			// 999.95 thousand is a million when it is rounded
			let edge = 1.0 - 0.5 * 10f64.powi(-(decimals.unwrap_or(1) as i32) - 3);
			if let Some((k, t)) = list.iter().find(|k| v.abs() >= k.0 * edge) {
				v /= k;
				tail = t.to_string();
			}
			decimals = Some(decimals.unwrap_or(if tail.is_empty() { 0 } else { 1 }));
		}
		"t" | "T" => {
			let d = decimals.unwrap_or(0);
			let unit = 10f64.powi(d as i32);
			let all = (v.abs() * unit).floor() / unit;
			let (h, m, sec) = ((all / 3600.0).floor(), (all / 60.0).floor(), all % 60.0);
			let sec = std::format!("{:0w$.d$}", sec, w = if d > 0 { d + 3 } else { 2 }).replace('.', point);
			let sign = if v < 0.0 { "\u{2212}" } else { "" };
			return Some(if kind == "T" || width > 5 { std::format!("{sign}{h}:{:02}:{sec}", m % 60.0) } else { std::format!("{sign}{m:0w$}:{sec}", w = if zero { 2 } else { 1 }) });
		}
		"x" => return Some(std::format!("{:0width$x}", v.round() as i64)),
		_ => return None,
	}
	// without a wish: as many decimals as the number has, up to three
	let text = match decimals {
		Some(d) => std::format!("{:.d$}", v.abs()),
		None => {
			let t = std::format!("{:.3}", v.abs());
			t.trim_end_matches('0').trim_end_matches('.').to_string()
		}
	};
	let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
	let mut w = whole.to_string();
	if zero {
		while w.len() < width {
			w.insert(0, '0');
		}
	}
	if group {
		let n = w.len();
		w = w.chars().enumerate().flat_map(|(i, c)| (i > 0 && (n - i) % 3 == 0).then_some(thousand).into_iter().flat_map(str::chars).chain([c])).collect();
	}
	let nothing = text.bytes().all(|b| b == b'0' || b == b'.');
	let sign = if v < 0.0 && !nothing { "\u{2212}" } else if plus && !nothing { "+" } else { "" };
	let mut out = std::format!("{sign}{head}{w}{}{part}{tail}", if part.is_empty() { "" } else { point });
	while !zero && out.chars().count() < width {
		// a space as wide as a digit
		out.insert(0, '\u{2007}');
	}
	Some(out)
}

pub struct Values<'a> {
	pub doc: &'a Document,
	pub params: &'a PropMap,
	pub time: f64,
	pub fps: f64,
	pub locale: &'a str,
}
impl Values<'_> {
	fn number(&self, name: &str) -> Option<f64> {
		match name {
			"frame" => return Some(self.time),
			"time" | "seconds" => return Some(self.time / self.fps),
			"fps" => return Some(self.fps),
			_ => {}
		}
		self.find(name)?.as_f64()
	}
	fn find(&self, name: &str) -> Option<Value> {
		if let Some(Value::Map(m)) = self.params.get("values")
			&& let Some(v) = m.get(name)
		{
			return Some(v.clone());
		}
		if name == "value" {
			return Some(self.params.get("value").cloned().unwrap_or(Value::Float(0.0)));
		}
		if name.contains('/') { self.doc.get_value(name).ok() } else { None }
	}
	fn one(&self, body: &str) -> Option<String> {
		let get = |name: &str, spec: &str| {
			if let Some(e) = name.strip_prefix('=') {
				let v = r3d_anim::expr::eval(e, &|n| self.number(n)).ok()?;
				return format(v, spec, self.locale);
			}
			if let Some(v) = self.number(name) {
				return format(v, spec, self.locale);
			}
			match self.find(name)? {
				Value::Str(s) => Some(s),
				_ => None,
			}
		};
		let body = body.trim();
		if let Some((n, s)) = body.rsplit_once(':')
			&& let Some(t) = get(n.trim(), s)
		{
			return Some(t);
		}
		get(body, "")
	}
	/// Text with its placeholders filled in. What cannot be resolved stays as it is; `{{` is a brace.
	pub fn fill(&self, text: &str) -> String {
		if !text.contains(['{', '}']) {
			return text.to_string();
		}
		let mut out = String::with_capacity(text.len() + 16);
		let mut rest = text;
		while let Some(i) = rest.find(['{', '}']) {
			out.push_str(&rest[..i]);
			let (c, after) = (rest.as_bytes()[i], &rest[i + 1..]);
			if after.as_bytes().first() == Some(&c) {
				out.push(c as char);
				rest = &after[1..];
			} else if c == b'{'
				&& let Some(e) = after.find('}')
				&& let Some(v) = self.one(&after[..e])
			{
				out.push_str(&v);
				rest = &after[e + 1..];
			} else {
				out.push(c as char);
				rest = after;
			}
		}
		out + rest
	}
}

/// Letters that only Turkish and its neighbours use give the language away.
pub fn turkic(language: &str, text: &str) -> bool {
	match language {
		"" | "auto" => text.contains(['ğ', 'Ğ', 'ş', 'Ş', 'ı', 'İ']),
		l => matches!(l.split(['-', '_']).next().unwrap_or(""), "tr" | "az" | "tt" | "crh"),
	}
}
pub fn upper(s: &str, turkic: bool) -> String {
	if turkic { s.chars().flat_map(|c| if c == 'i' { vec!['İ'] } else { c.to_uppercase().collect() }).collect() } else { s.to_uppercase() }
}
pub fn lower(s: &str, turkic: bool) -> String {
	if !turkic {
		return s.to_lowercase();
	}
	let mut out = String::with_capacity(s.len());
	let mut it = s.chars().peekable();
	while let Some(c) = it.next() {
		match c {
			'İ' => out.push('i'),
			// a capital I with its dot written apart
			'I' if it.peek() == Some(&'\u{307}') => {
				it.next();
				out.push('i');
			}
			'I' => out.push('ı'),
			c => out.extend(c.to_lowercase()),
		}
	}
	out
}
pub fn title(s: &str, turkic: bool) -> String {
	use unicode_segmentation::UnicodeSegmentation;
	s.split_word_bounds()
		.map(|w| {
			let mut c = w.chars();
			c.next().map_or(String::new(), |f| upper(f.encode_utf8(&mut [0; 4]), turkic) + &lower(c.as_str(), turkic))
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn numbers() {
		let f = |v, s, l| format(v, s, l).unwrap();
		assert_eq!(f(1234567.891, ",.1", "en"), "1,234,567.9");
		assert_eq!(f(1234567.891, ",.1", "tr"), "1.234.567,9");
		assert_eq!(f(0.256, ".0%", "en"), "26%");
		assert_eq!(f(0.256, ".0%", "tr"), "%26");
		assert_eq!(f(7.0, "03", "en"), "007");
		assert_eq!(f(-3.5, "", "en"), "\u{2212}3.5");
		assert_eq!(f(-0.001, ".1", "en"), "0.0");
		assert_eq!(f(1_260_000.0, "s", "en"), "1.3M");
		assert_eq!(f(999_999.0, "s", "en"), "1.0M");
		assert_eq!(f(125.4, "t", "en"), "2:05");
		assert_eq!(f(3725.0, "T", "en"), "1:02:05");
		assert_eq!(f(12.0, "+.0", "en"), "+12");
		assert_eq!(format(1.0, "nonsense", "en"), None);
	}
	#[test]
	fn placeholders() {
		let doc = Document::new();
		let params: PropMap = [("value".to_string(), Value::Float(1500.0)), ("values".to_string(), Value::Map([("name".to_string(), Value::Str("Ada".into())), ("n".to_string(), Value::Float(2.0))].into()))].into();
		let v = Values { doc: &doc, params: &params, time: 48.0, fps: 24.0, locale: "tr" };
		assert_eq!(v.fill("{name}: {value:,} TL, {=n*3:.1} {{x}} {unknown} {time:.1}s"), "Ada: 1.500 TL, 6,0 {x} {unknown} 2,0s");
	}
	#[test]
	fn turkish_letters() {
		assert_eq!(upper("ışık içinde ığdır", true), "IŞIK İÇİNDE IĞDIR");
		assert_eq!(lower("IŞIK İÇİNDE IĞDIR", true), "ışık içinde ığdır");
		assert_eq!(title("iSTANBUL ılıca", true), "İstanbul Ilıca");
		assert_eq!(upper("insight", false), "INSIGHT");
		assert!(turkic("", "Işık") && !turkic("", "Light") && turkic("tr-TR", "i") && !turkic("en", "ışık"));
	}
}
