//! Texts for people. English is the key; other languages are tables of `English = Translation` lines in `lang`, where
//! `\n` is a new line and `\=` an equals sign that belongs to the English text. `@place English = Translation` is for a
//! word that means something else there, see `tr_in`. What a table does not have is shown in English.
use rustc_hash::FxHashMap;
use std::fmt::Display;
use std::hash::{Hash, Hasher};
use std::sync::{LazyLock, OnceLock};
use std::sync::atomic::{AtomicU8, Ordering};

static LANG: AtomicU8 = AtomicU8::new(0);

/// A text that is the same in capitals: `Edge length` and `Edge Length` share a line.
#[derive(Clone, Copy, Eq)]
struct Loose<'a>(&'a str);
impl PartialEq for Loose<'_> {
	fn eq(&self, o: &Self) -> bool {
		self.0.eq_ignore_ascii_case(o.0)
	}
}
impl Hash for Loose<'_> {
	fn hash<H: Hasher>(&self, h: &mut H) {
		for c in self.0.as_bytes().chunks(8) {
			let mut b = [0; 8];
			b[..c.len()].copy_from_slice(c);
			b.make_ascii_lowercase();
			h.write_u64(u64::from_le_bytes(b));
		}
		h.write_usize(self.0.len());
	}
}
struct Table {
	any: FxHashMap<Loose<'static>, (&'static str, &'static str)>,
	/// lines whose English differs from that of another line in its capitals only
	exact: FxHashMap<&'static str, &'static str>,
	/// places where a word means something else, by the word
	own: FxHashMap<Loose<'static>, Vec<(&'static str, &'static str)>>,
	/// lines with holes, for messages that are made elsewhere
	holes: Vec<(&'static str, &'static str)>,
}
pub struct Language {
	/// kept in the preferences: it stays with the language
	pub number: u8,
	pub code: &'static str,
	/// what its speakers call it
	pub name: &'static str,
	pub(crate) text: &'static str,
	table: OnceLock<Table>,
}
impl Language {
	const fn new(number: u8, code: &'static str, name: &'static str, text: &'static str) -> Self {
		Language { number, code, name, text, table: OnceLock::new() }
	}
	fn table(&self) -> &Table {
		self.table.get_or_init(|| read(self.text))
	}
}
macro_rules! language {
	($n:expr, $code:literal, $name:literal) => {
		Language::new($n, $code, $name, include_str!(concat!("../lang/", $code, ".txt")))
	};
}
/// What can be chosen, in the order of the list. English is the first, a new language takes the next number.
pub static LANGUAGES: [Language; 20] = [
	Language::new(0, "en", "English", ""),
	language!(3, "cs", "Čeština"),
	language!(DE, "de", "Deutsch"),
	language!(4, "es", "Español"),
	language!(5, "fr", "Français"),
	language!(6, "it", "Italiano"),
	language!(7, "hu", "Magyar"),
	language!(8, "nl", "Nederlands"),
	language!(9, "pl", "Polski"),
	language!(10, "pt-br", "Português (Brasil)"),
	language!(11, "ro", "Română"),
	language!(12, "fi", "Suomi"),
	language!(13, "sv", "Svenska"),
	language!(14, "vi", "Tiếng Việt"),
	language!(TR, "tr", "Türkçe"),
	language!(15, "ru", "Русский"),
	language!(16, "uk", "Українська"),
	language!(17, "zh", "简体中文"),
	language!(18, "ja", "日本語"),
	language!(19, "ko", "한국어"),
];
const TR: u8 = 1;
const DE: u8 = 2;
/// The one on show.
pub fn spoken() -> &'static Language {
	let n = language();
	LANGUAGES.iter().find(|l| l.number == n).unwrap_or(&LANGUAGES[0])
}
/// Its table; English needs none.
fn table() -> Option<&'static Table> {
	Some(spoken()).filter(|l| l.number != 0).map(|l| l.table())
}

fn read(text: &'static str) -> Table {
	let plain = |s: &'static str| -> &'static str {
		if !s.contains('\\') {
			return s;
		}
		let (mut out, mut c) = (String::with_capacity(s.len()), s.chars());
		while let Some(x) = c.next() {
			out.push(if x != '\\' { x } else { c.next().map_or('\\', |x| if x == 'n' { '\n' } else { x }) });
		}
		out.leak()
	};
	let mut t = Table { any: FxHashMap::with_capacity_and_hasher(text.len() / 60, Default::default()), exact: Default::default(), own: Default::default(), holes: Vec::new() };
	for (a, b) in text.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once(" = ")) {
		let (a, b) = (plain(a.trim()), plain(b.trim()));
		if let Some((place, a)) = a.strip_prefix('@').and_then(|a| a.split_once(' ')) {
			t.own.entry(Loose(a)).or_default().push((place, b));
			continue;
		}
		if a.contains("{}") {
			t.holes.push((a, b));
		}
		if t.any.entry(Loose(a)).or_insert((a, b)).0 != a {
			t.exact.insert(a, b);
		}
	}
	t
}
impl Table {
	fn get(&self, s: &str) -> Option<(&'static str, &'static str)> {
		if let Some((a, b)) = self.exact.get_key_value(s) {
			return Some((a, b));
		}
		// a table of texts that live for ever can be asked about one that does not
		let any: &FxHashMap<Loose<'_>, (&'static str, &'static str)> = &self.any;
		any.get(&Loose(s)).copied()
	}
	fn get_in(&self, place: &str, s: &str) -> Option<&'static str> {
		let own: &FxHashMap<Loose<'_>, Vec<(&'static str, &'static str)>> = &self.own;
		own.get(&Loose(s)).and_then(|l| l.iter().find(|o| place.split('/').any(|p| p == o.0))).map(|o| o.1).or_else(|| self.get(s).map(|t| t.1))
	}
}

/// One of `LANGUAGES`, by its number; one that is not there is English.
pub fn set_language(l: u8) {
	LANG.store(l, Ordering::Relaxed);
	// read while the rest of the window gets ready
	if l != 0 && l != MARKED {
		std::thread::spawn(table);
	}
}
/// The number of a language by its code, `de`.
pub fn by_code(code: &str) -> Option<u8> {
	LANGUAGES.iter().find(|l| l.code == code).map(|l| l.number)
}
pub fn language() -> u8 {
	LANG.load(Ordering::Relaxed)
}
/// For tests: every text that went through `tr` is put between `⟦` and `⟧`.
pub const MARKED: u8 = u8::MAX;
/// The text in the language of the interface.
pub fn tr(s: &str) -> &str {
	if language() == MARKED {
		return marked(s);
	}
	table().and_then(|t| t.get(s)).map_or(s, |t| t.1)
}
/// The same for a word in a place, the path of a property or the name of a parameter: the volume of a sound is not the
/// volume of a cloud. What belongs to a node stays as it is, see `node`.
pub fn tr_in<'a>(place: &str, s: &'a str) -> &'a str {
	if ["/nodes/", "/compositor/"].iter().any(|p| place.contains(p)) {
		return node(s);
	}
	table().map_or_else(|| tr(s), |t| t.get_in(place, s).unwrap_or(s))
}
/// What stands on a key, `Ctrl`: `Strg` in German. Lines `@key Ctrl = …` say so, other keys are called the same everywhere.
pub fn key(k: &str) -> &str {
	table().and_then(|t| t.own.get(&Loose(k))).and_then(|l| l.iter().find(|o| o.0 == "key")).map_or(k, |o| o.1)
}
/// Names of nodes, their sockets and settings: English everywhere, as in tutorials, scripts and paths.
pub fn node(s: &str) -> &str {
	if language() == MARKED { marked(s) } else { s }
}
fn marked(s: &str) -> &'static str {
	static SEEN: LazyLock<parking_lot::Mutex<FxHashMap<String, &'static str>>> = LazyLock::new(Default::default);
	if s.is_empty() {
		return "";
	}
	SEEN.lock().entry(s.into()).or_insert_with(|| format!("⟦{s}⟧").leak())
}
/// Whether the language on show has a line for this text, or for one that differs from it inside the words' capitals only.
pub fn has(s: &str) -> bool {
	let small = |s: &str| s.chars().find(|c| c.is_alphabetic()).is_some_and(char::is_lowercase);
	table().and_then(|t| t.get(s)).is_some_and(|t| small(t.0) == small(s))
}
/// A sentence with holes: `{}` takes the next value, `{1}` the second, wherever the language wants it.
pub fn fill(t: &str, v: &[&dyn Display]) -> String {
	use std::fmt::Write;
	let (mut out, mut next) = (String::with_capacity(t.len() + 16), 0);
	let mut rest = t;
	while let Some((a, b)) = rest.split_once('{') {
		out.push_str(a);
		let Some((n, b)) = b.split_once('}') else {
			out.push('{');
			rest = b;
			continue;
		};
		let n = n.parse().unwrap_or(next);
		next += 1;
		if let Some(v) = v.get(n) {
			let _ = write!(out, "{v}");
		}
		rest = b;
	}
	out.push_str(rest);
	out
}
/// `fill(tr(text), values)`.
pub fn trf(t: &str, v: &[&dyn Display]) -> String {
	fill(tr(t), v)
}
/// What a command or a file says when something goes wrong: a sentence of the table as it is, or one whose holes fit.
/// What fills a hole is translated when it begins with a small letter and stands in no quotes: anything else is a name.
/// Looks at some hundred patterns: for what went wrong, not for lists.
pub fn message(s: &str) -> String {
	let Some(table) = table() else { return tr(s).into() };
	if let Some(t) = table.get(s) {
		return t.1.into();
	}
	let fits = |p: &str| -> Option<Vec<String>> {
		let mut parts = p.split("{}");
		let mut before = parts.next()?;
		let mut rest = s.strip_prefix(before)?;
		let parts: Vec<&str> = parts.collect();
		let mut found = Vec::new();
		for (i, q) in parts.iter().enumerate() {
			let at = if i + 1 == parts.len() { rest.len().checked_sub(q.len()).filter(|a| rest.is_char_boundary(*a) && &rest[*a..] == *q)? } else { rest.find(q)? };
			let v = &rest[..at];
			// "Bevel: the mesh is empty" is not something that is empty
			if p.starts_with("{}") && i == 0 && v.contains(": ") {
				return None;
			}
			let word = !before.ends_with('\'') && v.starts_with(char::is_lowercase);
			// German nouns keep their capital
			found.push(if !word { v.into() } else if language() == DE { message(v) } else { small(message(v)) });
			before = q;
			rest = &rest[at + q.len()..];
		}
		Some(found)
	};
	// the one that says most itself
	let best = table.holes.iter().filter_map(|h| Some((h, fits(h.0)?))).max_by_key(|(h, _)| h.0.len());
	best.map_or_else(|| s.into(), |(h, v)| fill(h.1, &v.iter().map(|v| v as &dyn Display).collect::<Vec<_>>()))
}
/// Small letters in the language on show: `I` is `ı` in Turkish.
pub fn lower(s: &str) -> String {
	if language() == TR { s.replace('I', "ı").replace('İ', "i").to_lowercase() } else { s.to_lowercase() }
}
/// Several of them, a line for each.
pub fn messages(l: &[String]) -> String {
	l.iter().map(|m| message(m)).collect::<Vec<_>>().join("\n")
}
/// What follows a colon. Chinese and Japanese have a wide one, without a space.
pub(crate) fn after_colon(t: &str) -> Option<&str> {
	t.split_once(": ").or_else(|| t.split_once('：')).map(|x| x.1)
}
/// Small letters at the beginning, in the language on show.
fn small(s: String) -> String {
	let mut c = s.chars();
	match (c.next(), c.clone().next()) {
		(Some('I'), Some(b)) if b.is_lowercase() && language() == TR => format!("ı{}", c.as_str()),
		(Some('İ'), _) => format!("i{}", c.as_str()),
		(Some(a), Some(b)) if b.is_lowercase() || b == ' ' => a.to_lowercase().chain(c).collect(),
		_ => s,
	}
}
/// Letters by the one without a mark that people type for them.
const MARKS: [&str; 18] = [
	"aàáâãäåāăąảạấầẩẫậắằẳẵặ", "cçćč", "dďđ", "eèéêëēėęěẻẽẹếềểễệ", "gğģ", "iìíîïīįıỉĩị", "lĺľł", "nñńňņ", "oòóôõöøőỏọốồổỗộớờởỡợơ", "rŕř", "sśşšș", "tţťț", "uùúûüūůűųủũụứừửữựư", "yýÿỳỷỹỵ", "zźżž",
	"её", "гґ", "kķ",
];
/// Small letters without the marks of the alphabet, for searching: `Işık`, `ISIK` and `isik` are one word. The two ways to
/// write Japanese sounds are one, too.
pub fn fold(s: &str) -> String {
	static PLAIN: LazyLock<FxHashMap<char, char>> = LazyLock::new(|| MARKS.iter().flat_map(|l| l.chars().skip(1).map(|c| (c, l.chars().next().unwrap()))).collect());
	let mut out = String::with_capacity(s.len());
	for c in s.chars().flat_map(char::to_lowercase) {
		match c {
			c if c.is_ascii() => out.push(c),
			'ß' => out.push_str("ss"),
			'æ' => out.push_str("ae"),
			'œ' => out.push_str("oe"),
			// marks on their own, such as the dot of a decomposed capital İ
			'\u{300}'..='\u{36f}' => {}
			'ァ'..='ヶ' => out.extend(char::from_u32(c as u32 - 0x60)),
			c => out.push(PLAIN.get(&c).copied().unwrap_or(c)),
		}
	}
	out
}
/// Every word of what was typed (folded) is in the English text or in its translation.
pub fn finds(q: &str, text: &str) -> bool {
	let (a, b) = (fold(text), fold(tr(text)));
	q.split_whitespace().all(|w| a.contains(w) || b.contains(w))
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn holes_and_letters() {
		assert_eq!(fill("{1} of {0}: {}", &[&"a", &2, &"c"]), "2 of a: c");
		assert_eq!(fill("{} and {}", &[&1, &2.5]), "1 and 2.5");
		for s in ["Işık", "IŞIK", "ışık", "isik", "İSIK", "i\u{307}şık"] {
			assert_eq!(fold(s), "isik");
		}
		let t = read("# note\nEdge Length = Kenar Uzunluğu\nedge length = kenar uzunluğu\na \\= b = c \\= d\\ne\nx \\\\n = y\nVolume = Hacim\n@strips Volume = Ses\nNo \"{}\" in {} = {1} içinde \"{0}\" yok");
		assert_eq!(t.get("Edge length").unwrap().1, "Kenar Uzunluğu");
		assert_eq!(t.get("edge length").unwrap().1, "kenar uzunluğu");
		assert_eq!(t.get("a = b").unwrap().1, "c = d\ne");
		assert_eq!(t.get("x \\n").unwrap().1, "y");
		assert_eq!(t.get_in("scene/strips/A/volume", "Volume"), Some("Ses"));
		assert_eq!(t.get_in("objects/A/volume", "Volume"), Some("Hacim"));
		assert_eq!(t.holes.len(), 1);
		assert!(t.get("nothing").is_none());
	}
	/// Numbers and codes are those of one language each, and a line of any table has the holes of its English.
	#[test]
	fn tables_fit_the_program() {
		for (i, l) in LANGUAGES.iter().enumerate() {
			assert!(LANGUAGES[..i].iter().all(|o| o.number != l.number && o.code != l.code && o.name != l.name), "{} is there twice", l.code);
		}
		// `{}` and `{1}`, not the braces of JSON
		let holes = |s: &str| s.split('{').skip(1).filter(|p| p.split_once('}').is_some_and(|p| p.0.chars().all(|c| c.is_ascii_digit()))).count();
		for l in &LANGUAGES[1..] {
			let t = l.table();
			let bad: Vec<_> = t.any.values().copied().chain(t.exact.iter().map(|t| (*t.0, *t.1))).filter(|(en, own)| holes(en) != holes(own) || own.is_empty()).collect();
			assert!(bad.is_empty(), "{}.txt: other holes than in English: {bad:#?}", l.code);
			// `Left: select   Middle: turn` is shown part by part
			let parts = |s: &str| s.split("   ").map(|p| after_colon(p).is_some()).collect::<Vec<_>>();
			let bad: Vec<_> = t.any.values().filter(|(en, own)| en.contains("   ") && en.contains(": ") && parts(en) != parts(own)).collect();
			assert!(bad.is_empty(), "{}.txt: other parts than in English: {bad:#?}", l.code);
		}
	}
	#[test]
	fn searching_does_without_marks() {
		for (a, b) in [("Größe", "grosse"), ("Éclairage", "eclairage"), ("Světlo", "svetlo"), ("Światło", "swiatlo"), ("Ánh sáng", "anh sang"), ("Đường", "duong"), ("Räätälöity", "raataloity"), ("Ещё", "еще"), ("ライト", "らいと"), ("Ștergere", "stergere"), ("光源", "光源"), ("한국어", "한국어")] {
			assert_eq!(fold(a), b);
		}
	}
	#[test]
	#[ignore = "timings"]
	fn timings() {
		let t = std::time::Instant::now();
		let table = read(include_str!("../lang/tr.txt"));
		println!("read {} lines: {:?}", table.any.len() + table.exact.len(), t.elapsed());
		let words = ["Location", "Rotation Mode", "edge Length", "Not in the table", "Select every element of the mesh, or none, or the others"];
		let t = std::time::Instant::now();
		let n = (0..200_000).filter(|i| table.get(std::hint::black_box(words[i % words.len()])).is_some()).count();
		println!("a word: {:?}, {n} found", t.elapsed() / 200_000);
		let t = std::time::Instant::now();
		let n = (0..200_000).filter(|i| table.get_in(std::hint::black_box("scene/strips/A/volume"), words[i % words.len()]).is_some()).count();
		println!("a word in a place: {:?}, {n} found", t.elapsed() / 200_000);
	}
}
