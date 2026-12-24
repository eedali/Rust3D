//! Text in drawings: a live shape whose letters are filled outlines, one piece each, so that animators can move them.
pub mod font;
pub mod layout;
pub mod number;

use crate::eval::{Ctx, Part, Piece, placement};
use crate::geo;
use font::{Face, Wish};
use layout::{Align, Layout, Settings, Style, VAlign};
use parking_lot::Mutex;
use r3d_core::defs::{Def, PropDef};
use r3d_core::glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use r3d_core::value::DataKind;
use r3d_core::{CapStyle, Document, DrawingLayer, JoinStyle, Object, PaintKind, PropMap, Stroke, Value};
use rustc_hash::{FxHashMap, FxHasher};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::{Arc, LazyLock};
use unicode_segmentation::UnicodeSegmentation;

pub fn def() -> Def {
	let p = |n: &str, v: Value, d: &str| PropDef::new(n, v).desc(d);
	Def::new("text", "Text", "text").desc("Lines of text in any font, along a path, with live numbers").props([
		p("text", "Text".into(), "Numbers come alive in braces: {value:,.1}, {objects/Cube/location/0:.2}, {=frame/24:.1}"),
		p("font", "".into(), "Family, or several with commas in order of preference; a font of the project; a font file"),
		p("size", 0.5.into(), "Size of the letters (em)").unit("length").min(0.0),
		p("weight", 400.into(), "100 thin, 400 regular, 700 bold, 900 black").range(1.0, 1000.0),
		p("italic", false.into(), "Slanted letters"),
		p("stretch", 100.0.into(), "Width of the letters in percent, for families that have it").range(25.0, 200.0),
		p("axes", Value::Map(Default::default()), "Axes of variable fonts by tag: { wght: 550, opsz: 32 }"),
		p("tracking", 0.0.into(), "Space between letters, in thousandths of the size"),
		p("leading", 1.2.into(), "From line to line, as a factor of the size").min(0.0),
		p("paragraph", 0.0.into(), "Further space between paragraphs, as a factor of the size"),
		PropDef::choice("align", &["left", "center", "right", "justify"]).desc("Which side of the lines is even; a box starts, is centred or ends at the place of the text"),
		PropDef::choice("valign", &["baseline", "top", "middle", "bottom"]).desc("What lies at the place of the text"),
		p("box", Vec2::ZERO.into(), "Width to wrap at and height, 0 = open").unit("length"),
		PropDef::choice("fit", &["none", "shrink"]).desc("Shrink the text until it fits the box"),
		PropDef::choice("case", &["none", "upper", "lower", "title"]).desc("Capitals and small letters, by the rules of the language"),
		p("language", "auto".into(), "Language code such as tr or en; auto recognises Turkish letters"),
		p("locale", "auto".into(), "Language whose way of writing numbers is used"),
		p("kerning", true.into(), "Pairs such as AV move together"),
		p("tabular", false.into(), "Digits of one width, for counters"),
		p("features", "".into(), "OpenType features: ss01, -liga, cv05=2"),
		p("styles", Value::List(Vec::new()), "Looks of parts: [{ find: \"word\" | from: 0, to: 3 | line: 1, color, size, weight, italic, font, tracking, underline, strike, shift }]"),
		p("value", 0.0.into(), "Number shown by {value}"),
		p("values", Value::Map(Default::default()), "Further numbers and words by name"),
		p("reveal", 1.0.into(), "Typewriter: share of the letters that show").range(0.0, 1.0),
		p("scramble", 0.into(), "So many letters flicker before they are typed").min(0.0),
		PropDef::choice("cursor", &["none", "bar", "block", "underline"]).desc("Typing mark"),
		p("cursor_blink", 0.5.into(), "Seconds it is on and off, 0 = always on").min(0.0),
		p("path", "".into(), "Name of a stroke the text runs along"),
		PropDef::reference("path_object", DataKind::Object).desc("Or a curve or drawing object"),
		p("path_offset", 0.0.into(), "Start along the path, in lengths of it"),
		PropDef::choice("gradient_over", &["text", "letter"]).desc("Gradients run over all of the text or over each letter"),
		PropDef::choice("background", &["none", "box", "lines"]).desc("Panel behind all of the text or behind every line"),
		PropDef::color("background_color", Vec4::new(0.0, 0.0, 0.0, 0.7)).desc("Colour of the panel").show_if("background=box|lines"),
		p("padding", Vec2::new(0.3, 0.2).into(), "Space round the text, in sizes").show_if("background=box|lines"),
		p("radius", 0.2.into(), "Corner radius of the panel, in sizes").min(0.0).show_if("background=box|lines"),
	])
}
static DEF: LazyLock<Def> = LazyLock::new(def);

pub struct Read<'a>(pub &'a PropMap);
impl Read<'_> {
	fn v(&self, n: &str) -> Value {
		DEF.get(self.0, n)
	}
	fn f(&self, n: &str) -> f32 {
		let v = self.v(n).f32();
		if v.is_finite() { v } else { 0.0 }
	}
	fn b(&self, n: &str) -> bool {
		self.v(n).as_bool().unwrap_or(false)
	}
	fn s(&self, n: &str) -> String {
		self.v(n).as_str().unwrap_or_default().to_string()
	}
	pub fn align(&self) -> String {
		self.s("align")
	}
	/// Nothing but letters in rows: no path, panel, typing or justified lines.
	pub fn bare(&self) -> bool {
		self.s("path").is_empty() && self.v("path_object").as_ref().is_none_or(|r| r.id::<Object>().is_none_or(|i| i == r3d_core::Id::NONE)) && self.s("background") == "none" && self.f("reveal") >= 1.0 && self.s("cursor") == "none" && self.s("align") != "justify"
	}
}

/// Text after placeholders and case, laid out.
#[derive(Clone)]
pub struct Block {
	pub text: String,
	pub layout: Arc<Layout>,
	pub styles: Vec<Style>,
	pub size: f32,
	/// letters that show
	pub shown: u32,
}
fn features(list: &str) -> Vec<(String, u32)> {
	list.split([',', ';'])
		.map(str::trim)
		.filter(|s| !s.is_empty())
		.map(|s| match (s.split_once('='), s.strip_prefix('-'), s.strip_prefix('+')) {
			(Some((n, v)), ..) => (n.trim().to_string(), v.trim().parse().unwrap_or(1)),
			(_, Some(n), _) => (n.to_string(), 0),
			(.., Some(n)) => (n.to_string(), 1),
			_ => (s.to_string(), 1),
		})
		.collect()
}
/// Byte range of the letters `a..b`.
fn letters(text: &str, a: usize, b: usize) -> Range<usize> {
	let at = |n: usize| text.grapheme_indices(true).nth(n).map_or(text.len(), |g| g.0);
	at(a)..at(b.max(a))
}
fn ranges(text: &str, m: &std::collections::BTreeMap<String, Value>) -> Vec<Range<usize>> {
	let n = |k: &str| m.get(k).and_then(Value::as_i64).map(|v| v.max(0) as usize);
	if let Some(f) = m.get("find").and_then(Value::as_str).filter(|f| !f.is_empty()) {
		return text.match_indices(f).map(|(i, s)| i..i + s.len()).collect();
	}
	if let Some(l) = n("line") {
		let mut a = 0;
		for (i, x) in text.split('\n').enumerate() {
			if i == l {
				return std::iter::once(a..a + x.len()).collect();
			}
			a += x.len() + 1;
		}
		return Vec::new();
	}
	if let Some(w) = n("word") {
		return text.split_whitespace().nth(w).map(|x| { let a = x.as_ptr() as usize - text.as_ptr() as usize; a..a + x.len() }).into_iter().collect();
	}
	vec![letters(text, n("from").unwrap_or(0), n("to").unwrap_or(usize::MAX))]
}
fn style_with(doc: &Document, s: &Style, m: &std::collections::BTreeMap<String, Value>) -> Style {
	let mut s = s.clone();
	let f = |k: &str| m.get(k).and_then(Value::as_f64).map(|v| v as f32);
	let b = |k: &str| m.get(k).and_then(Value::as_bool);
	let old = s.wish.clone();
	if let Some(w) = f("weight") {
		s.wish.weight = w;
	}
	if let Some(i) = b("italic") {
		s.wish.italic = i;
	}
	if let Some(n) = m.get("font").and_then(Value::as_str) {
		s.wish.family = n.into();
	}
	if s.wish != old && let Some(face) = font::find(doc, &s.wish) {
		s.face = face;
	}
	s.size *= f("size").unwrap_or(1.0).max(0.0);
	if let Some(t) = f("tracking") {
		s.tracking = t / 1000.0;
	}
	if let Some(c) = m.get("color").filter(|c| c.numeric()) {
		s.color = Some(c.vec4());
	}
	s.underline = b("underline").unwrap_or(s.underline);
	s.strike = b("strike").unwrap_or(s.strike);
	s.shift += f("shift").unwrap_or(0.0);
	s
}
fn hash_of(s: &Settings) -> u64 {
	let mut h = FxHasher::default();
	s.text.hash(&mut h);
	for (r, x) in &s.styles {
		(r, x.face.key, x.size.to_bits(), x.tracking.to_bits(), &x.features, x.underline, x.strike, x.shift.to_bits(), x.wish.weight.to_bits(), x.wish.italic).hash(&mut h);
	}
	(s.align as u8, s.valign as u8, s.width.to_bits(), s.height.to_bits(), s.leading.to_bits(), s.paragraph.to_bits(), s.language).hash(&mut h);
	h.finish()
}
/// Laid out once and kept while it is used: text is the same in most frames.
fn cached(s: &Settings) -> Arc<Layout> {
	static KEPT: LazyLock<Mutex<FxHashMap<u64, Arc<Layout>>>> = LazyLock::new(Default::default);
	let k = hash_of(s);
	if let Some(l) = KEPT.lock().get(&k) {
		return l.clone();
	}
	let l = Arc::new(layout::layout(s));
	let mut m = KEPT.lock();
	if m.len() > 4096 {
		m.clear();
	}
	m.insert(k, l.clone());
	l
}

pub fn block(doc: &Document, params: &PropMap, time: f64, fps: f64) -> Option<Block> {
	let r = Read(params);
	let raw = r.s("text");
	let lang = r.s("language");
	let tr = number::turkic(&lang, &raw);
	let locale = match r.s("locale").as_str() {
		"" | "auto" => if tr { "tr".to_string() } else if lang == "auto" { "en".into() } else { lang.split(['-', '_']).next().unwrap_or("en").to_string() },
		l => l.to_string(),
	};
	let mut text = number::Values { doc, params, time, fps, locale: &locale }.fill(&raw).replace("\r\n", "\n");
	match r.s("case").as_str() {
		"upper" => text = number::upper(&text, tr),
		"lower" => text = number::lower(&text, tr),
		"title" => text = number::title(&text, tr),
		_ => {}
	}
	let total = text.graphemes(true).filter(|g| !g.chars().all(char::is_whitespace)).count() as u32;
	let mut shown = (r.f("reveal").clamp(0.0, 1.0) * total as f32).round() as u32;
	let flicker = r.f("scramble").max(0.0) as u32;
	if flicker > 0 && shown < total {
		let end = (shown + flicker).min(total);
		text = scramble(&text, shown, end, time as u32);
		shown = end;
	}
	let mut feats = features(&r.s("features"));
	if !r.b("kerning") {
		feats.push(("kern".into(), 0));
	}
	if r.b("tabular") {
		feats.push(("tnum".into(), 1));
	}
	let axes = match r.v("axes") {
		Value::Map(m) => m.iter().filter_map(|(k, v)| Some((k.clone(), v.as_f64()? as f32))).collect(),
		_ => Vec::new(),
	};
	let wish = Wish { family: r.s("font"), weight: r.f("weight"), italic: r.b("italic"), width: r.f("stretch"), axes };
	let size = r.f("size").max(0.0);
	let base = Style { face: font::find(doc, &wish)?, wish, size, tracking: r.f("tracking") / 1000.0, features: feats, color: None, underline: false, strike: false, shift: 0.0 };
	// later entries go on top of earlier ones
	let mut styles = vec![(0..text.len(), base)];
	if let Value::List(l) = r.v("styles") {
		for v in &l {
			let Value::Map(m) = v else { continue };
			for range in ranges(&text, m) {
				let mut next = Vec::with_capacity(styles.len() + 2);
				for (a, s) in styles {
					let (x, y) = (range.start.max(a.start), range.end.min(a.end));
					if x >= y {
						next.push((a, s));
						continue;
					}
					if a.start < x {
						next.push((a.start..x, s.clone()));
					}
					next.push((x..y, style_with(doc, &s, m)));
					if y < a.end {
						next.push((y..a.end, s));
					}
				}
				styles = next;
			}
		}
	}
	let bounds = r.v("box").vec2();
	let align = match r.s("align").as_str() {
		"center" => Align::Center,
		"right" => Align::Right,
		"justify" => Align::Justify,
		_ => Align::Left,
	};
	let valign = match r.s("valign").as_str() {
		"top" => VAlign::Top,
		"middle" => VAlign::Middle,
		"bottom" => VAlign::Bottom,
		_ => VAlign::Baseline,
	};
	let mut s = Settings { text: &text, styles, align, valign, width: bounds.x.max(0.0), height: bounds.y.max(0.0), leading: r.f("leading"), paragraph: r.f("paragraph"), language: if tr && (lang == "auto" || lang.is_empty()) { "tr" } else if lang == "auto" { "" } else { &lang } };
	let mut size = size;
	if r.s("fit") == "shrink" && s.width > 0.0 {
		let scale = |s: &mut Settings, k: f32| s.styles.iter_mut().for_each(|x| x.1.size *= k);
		if s.height <= 0.0 {
			let w = s.width;
			s.width = 0.0;
			let l = cached(&s);
			let k = (w / (l.hi.x - l.lo.x).max(1e-9)).min(1.0);
			scale(&mut s, k);
			size *= k;
		} else {
			let fits = |s: &Settings| {
				let l = cached(s);
				l.hi.y - l.lo.y <= s.height * 1.0001 && l.hi.x - l.lo.x <= s.width * 1.0001
			};
			let mut now = 1.0;
			if !fits(&s) {
				let (mut lo, mut hi) = (0.02f32, 1.0f32);
				for _ in 0..10 {
					let k = (lo + hi) * 0.5;
					scale(&mut s, k / now);
					now = k;
					if fits(&s) { lo = k } else { hi = k }
				}
				scale(&mut s, lo / now);
				size *= lo;
			}
		}
	}
	let layout = cached(&s);
	let styles = s.styles.into_iter().map(|x| x.1).collect();
	Some(Block { text, layout, styles, size, shown })
}
/// Letters that have not settled yet, replaced by others of their kind.
fn scramble(t: &str, a: u32, b: u32, frame: u32) -> String {
	let mut n = 0;
	t.graphemes(true)
		.map(|g| {
			let c = g.chars().next().unwrap_or(' ');
			if c.is_whitespace() {
				return g.to_string();
			}
			n += 1;
			if n <= a || n > b {
				return g.to_string();
			}
			let set: &[u8] = if c.is_numeric() { b"0123456789" } else if c.is_uppercase() { b"ABCDEFGHKLMNPRSTUVXYZ#%&" } else if c.is_alphabetic() { b"abcdeghknopqsuvxyz" } else { return g.to_string() };
			(set[(geo::rand(n, frame ^ 0x5c1) * set.len() as f32) as usize % set.len()] as char).to_string()
		})
		.collect()
}
/// Width and height of a text, for things that grow with it.
pub fn measure(doc: &Document, params: &PropMap, time: f64, fps: f64) -> (Vec2, Vec2) {
	block(doc, params, time, fps).map_or((Vec2::ZERO, Vec2::ZERO), |b| (b.layout.lo, b.layout.hi))
}
/// Where the typing mark stands before a character, spaces and line ends counted: x, top and bottom.
pub fn caret(b: &Block, at: usize) -> (f32, f32, f32) {
	let l = &b.layout;
	if l.rows.is_empty() {
		return (0.0, b.size, 0.0);
	}
	l.stops.get(at).map_or(l.end, |e| { let r = &l.rows[e.2 as usize]; (e.0, r.top, r.bottom) })
}
/// Number of the character nearest to a place in the space of the text; past the end gives the count.
pub fn letter_at(b: &Block, p: Vec2) -> usize {
	let l = &b.layout;
	let row = (0..l.rows.len()).min_by(|x, y| (l.rows[*x].base - p.y).abs().total_cmp(&(l.rows[*y].base - p.y).abs())).unwrap_or(0) as u32;
	let n = l.stops.len();
	// the empty line after a last line end
	if l.end.1 < l.rows.last().map_or(0.0, |r| r.top) && p.y < l.end.1 {
		return n;
	}
	let mut best = (f32::MAX, n);
	for (i, e) in l.stops.iter().enumerate().filter(|e| e.1.2 == row) {
		// past a line end lies the next row
		let ends = e.0 == e.1 && l.stops.get(i + 1).is_none_or(|s| s.2 != row);
		for (x, n) in [(e.0, i), (e.1, i + 1)].into_iter().take(if ends { 1 } else { 2 }) {
			if (x - p.x).abs() < best.0 {
				best = ((x - p.x).abs(), n);
			}
		}
	}
	best.1
}

/// The letters of a text stroke in the space of the layer.
pub fn expand(c: &Ctx, l: &DrawingLayer, s: &Stroke, from: u32) -> Vec<Piece> {
	let Some(b) = block(c.doc, &s.params, c.time, c.fps()) else { return Vec::new() };
	let r = Read(&s.params);
	let base = placement(s);
	let lay = &b.layout;
	let object = r.v("path_object").as_ref().and_then(|x| x.id::<Object>());
	let guide = crate::modify::guide(c, l, object, &r.s("path")).filter(|g| g.p.len() > 1);
	let ds = guide.as_ref().map(|g| g.view().distances());
	let start = r.f("path_offset");
	// a place of the text and the turn there
	let place = |x: f32, y: f32| -> Option<Mat4> {
		let (Some(g), Some(d)) = (&guide, &ds) else { return Some(base * Mat4::from_translation(Vec3::new(x, y, 0.0))) };
		let total = d[d.len() - 1];
		// centred and right-aligned text is centred on the path and ends with it
		let lead = match r.s("align").as_str() {
			"center" => 0.5,
			"right" => 1.0,
			_ => 0.0,
		};
		let mut at = x + (start + if g.closed && lead == 1.0 { 0.0 } else { lead }) * total;
		if g.closed {
			at = at.rem_euclid(total.max(1e-9));
		} else if at < 0.0 || at > total {
			return None;
		}
		let (p, t) = g.view().at(d, at);
		Some(Mat4::from_translation(p) * Mat4::from_quat(Quat::from_rotation_z(t.y.atan2(t.x))) * Mat4::from_translation(Vec3::new(0.0, y, 0.0)))
	};
	let mut proto = Stroke { kind: String::new(), params: PropMap::new(), modifiers: Vec::new(), cyclic: true, location: Vec3::ZERO, rotation: 0.0, scale: Vec2::ONE, pivot: Vec3::ZERO, ..s.clone() };
	let painted = |p: &r3d_core::Paint| p.kind != PaintKind::Solid;
	let whole = r.s("gradient_over") != "letter" && (painted(&s.fill_paint) || painted(&s.stroke_paint));
	if whole {
		crate::eval::absolute_in(&mut proto, (lay.lo, lay.hi));
	}
	let lines = lay.rows.len() as u32;
	let mut out = Vec::with_capacity(lay.glyphs.len() + 2);
	background(&r, &b, &base, s, from, &mut out);
	let still = Part { letters: u32::MAX, words: lay.words, lines, ..Part::default() };
	for g in lay.glyphs.iter().filter(|g| g.letter < b.shown) {
		let half = g.advance * 0.5;
		let Some(m) = place(g.at.x + half, g.at.y) else { continue };
		let size = g.size.max(1e-9);
		let mut own = Mat4::from_translation(Vec3::new(-half, 0.0, 0.0)) * Mat4::from_scale(Vec3::new(size, size, 1.0));
		if g.face.slant != 0.0 {
			own *= Mat4::from_cols(Vec4::X, Vec4::new(g.face.slant, 1.0, 0.0, 0.0), Vec4::Z, Vec4::W);
		}
		let m = m * own;
		let mid = |x: f32, y: f32| place(x, y).map_or(m.w_axis.truncate(), |m| m.w_axis.truncate());
		let row = &lay.rows[g.line as usize];
		let word = lay.word_mid.get(g.word as usize).copied().unwrap_or_default();
		let part = Part { letter: g.letter, word: g.word, line: g.line, letters: lay.letters, words: lay.words, lines, anchor: Vec3::new(half / size, 0.0, 0.0), word_anchor: mid(word.x, word.y), line_anchor: mid((row.left + row.right) * 0.5, row.base) };
		let mut push = |o: font::Glyph, color: Option<Vec4>, paint: Option<r3d_core::Paint>| {
			if o.points.is_empty() {
				return;
			}
			let mut t = proto.clone();
			(t.points, t.handles, t.contours) = (o.points, o.handles, o.contours);
			t.width /= size;
			t.dash.iter_mut().for_each(|d| *d /= size);
			t.dash_offset /= size;
			if whole {
				let back = |v: Vec2| (v - g.at) / size;
				for p in [&mut t.fill_paint, &mut t.stroke_paint] {
					(p.start, p.end, p.side) = (back(p.start), back(p.end), p.side / size);
				}
			}
			if let Some(c) = b.styles[g.style].color {
				(t.fill_color, t.fill_paint) = (c, Default::default());
			}
			if let Some(c) = color {
				(t.fill_color, t.fill_paint, t.stroke) = (c, paint.unwrap_or_default(), false);
			} else if g.face.embolden > 0.0 && t.fill && !t.stroke {
				// no bold cut: thicken the letters
				(t.stroke, t.width, t.join, t.cap) = (true, g.face.embolden, JoinStyle::Miter, CapStyle::Butt);
				(t.stroke_color, t.stroke_paint) = (t.fill_color, t.fill_paint.clone());
			}
			out.push(Piece { s: t, m, blur: 0.0, part, from });
		};
		match g.face.tiles(g.glyph) {
			Some(t) => t.iter().for_each(|t| push(t.glyph.clone(), Some(t.color.unwrap_or(s.fill_color)), Some(t.paint.clone()))),
			None => push(g.face.glyph(g.glyph), None, None),
		}
	}
	for (i, k) in lay.rules.iter().enumerate() {
		if b.shown < lay.letters || guide.is_some() {
			// a line under half a word would run ahead of the typing
			let end = lay.glyphs.iter().filter(|g| g.line == k.line && g.style == k.style && g.letter < b.shown).map(|g| g.at.x + g.advance).fold(k.from.x, f32::max).min(k.to);
			if guide.is_none() && end > k.from.x {
				out.push(bar(&proto, k.from, end, k.thickness, base, Part { line: k.line, ..still }, from, b.styles[k.style].color));
			}
			continue;
		}
		let _ = i;
		out.push(bar(&proto, k.from, k.to, k.thickness, base, Part { line: k.line, line_anchor: base.transform_point3(k.from.extend(0.0)), ..still }, from, b.styles[k.style].color));
	}
	cursor(c, &r, &b, &proto, base, from, still, &mut out);
	out
}
fn rect(lo: Vec2, hi: Vec2) -> r3d_core::Buf<Vec3> {
	vec![lo.extend(0.0), Vec3::new(hi.x, lo.y, 0.0), hi.extend(0.0), Vec3::new(lo.x, hi.y, 0.0)].into()
}
#[allow(clippy::too_many_arguments)]
fn bar(proto: &Stroke, a: Vec2, to: f32, t: f32, m: Mat4, part: Part, from: u32, color: Option<Vec4>) -> Piece {
	let mut s = proto.clone();
	s.points = rect(a - Vec2::new(0.0, t * 0.5), Vec2::new(to, a.y + t * 0.5));
	if let Some(c) = color {
		(s.fill_color, s.fill_paint) = (c, Default::default());
	}
	Piece { s, m, blur: 0.0, part, from }
}
#[allow(clippy::too_many_arguments)]
fn cursor(c: &Ctx, r: &Read, b: &Block, proto: &Stroke, m: Mat4, from: u32, part: Part, out: &mut Vec<Piece>) {
	let kind = r.s("cursor");
	if kind == "none" || kind.is_empty() {
		return;
	}
	let blink = r.f("cursor_blink");
	let typing = b.shown > 0 && b.shown < b.layout.letters;
	if blink > 0.0 && !typing && (c.time / c.fps() / blink as f64).rem_euclid(2.0) >= 1.0 {
		return;
	}
	let e = b.size;
	let (x, top, bottom) = if b.shown == 0 { caret(b, 0) } else { b.layout.edges.get(b.shown as usize - 1).map_or_else(|| caret(b, usize::MAX), |e| (e.1, b.layout.rows[e.2 as usize].top, b.layout.rows[e.2 as usize].bottom)) };
	let x = x + e * 0.06;
	let (lo, hi) = match kind.as_str() {
		"block" => (Vec2::new(x, bottom), Vec2::new(x + e * 0.5, top)),
		"underline" => (Vec2::new(x, bottom * 0.6 + top * 0.0), Vec2::new(x + e * 0.5, bottom * 0.6 + e * 0.07)),
		_ => (Vec2::new(x, bottom * 0.9), Vec2::new(x + e * 0.07, top * 0.9)),
	};
	let mut s = proto.clone();
	(s.points, s.stroke, s.fill) = (rect(lo, hi), false, true);
	out.push(Piece { s, m, blur: 0.0, part, from });
}
fn background(r: &Read, b: &Block, m: &Mat4, s: &Stroke, from: u32, out: &mut Vec<Piece>) {
	let kind = r.s("background");
	if kind != "box" && kind != "lines" || b.layout.rows.is_empty() {
		return;
	}
	let (pad, radius, color) = (r.v("padding").vec2() * b.size, r.f("radius") * b.size, r.v("background_color").vec4());
	let l = &b.layout;
	let part = Part { letters: u32::MAX, words: l.words, lines: l.rows.len() as u32, line_anchor: m.transform_point3(((l.lo + l.hi) * 0.5).extend(0.0)), ..Default::default() };
	let boxes: Vec<(Vec2, Vec2, u32)> = if kind == "box" { vec![(l.lo, l.hi, 0)] } else { l.rows.iter().enumerate().filter(|r| r.1.right > r.1.left).map(|(i, r)| (Vec2::new(r.left, r.bottom), Vec2::new(r.right, r.top), i as u32)).collect() };
	for (lo, hi, line) in boxes {
		let p = crate::shape::round_rect(lo - pad, hi + pad, [radius; 4], 0.0);
		let mut t = Stroke { name: s.name.clone(), alpha: s.alpha, cyclic: true, stroke: false, fill: true, fill_color: color, material: s.material, ..Default::default() };
		geo::set_paths(&mut t, &[p]);
		out.push(Piece { s: t, m: *m, blur: 0.0, part: Part { line, ..part }, from });
	}
}
/// The face used for plain text settings, for the axis sliders of the window.
pub fn face_of(doc: &Document, params: &PropMap) -> Option<Arc<Face>> {
	let r = Read(params);
	font::find(doc, &Wish { family: r.s("font"), weight: r.f("weight"), italic: r.b("italic"), width: r.f("stretch"), axes: Vec::new() })
}

#[cfg(test)]
mod tests {
	use super::*;
	fn params(list: &[(&str, Value)]) -> PropMap {
		list.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
	}
	fn make(list: &[(&str, Value)]) -> Block {
		block(&Document::new(), &params(list), 0.0, 24.0).expect("a system font")
	}
	#[test]
	fn lines_wrap_and_align() {
		let b = make(&[("text", "one two three four five six".into()), ("size", 1.0.into()), ("box", Vec2::new(5.0, 0.0).into())]);
		assert!(b.layout.rows.len() > 1);
		assert!(b.layout.rows.iter().all(|r| r.right <= 5.001 && r.left == 0.0));
		assert_eq!((b.layout.words, b.layout.letters), (6, 22));
		let c = make(&[("text", "wide\ni".into()), ("size", 1.0.into()), ("align", "center".into())]);
		assert!(c.layout.rows.iter().all(|r| (r.left + r.right).abs() < 1e-4));
		let j = make(&[("text", "one two three four five six".into()), ("size", 1.0.into()), ("box", Vec2::new(5.0, 0.0).into()), ("align", "justify".into())]);
		assert!((j.layout.rows[0].right - 5.0).abs() < 1e-3);
		// a word longer than the box breaks inside
		let w = make(&[("text", "Donaudampfschifffahrt".into()), ("size", 1.0.into()), ("box", Vec2::new(3.0, 0.0).into())]);
		assert!(w.layout.rows.len() > 2 && w.layout.rows.iter().all(|r| r.right <= 3.001));
	}
	#[test]
	fn size_and_tracking_scale_the_width() {
		let w = |l: &[(&str, Value)]| { let b = make(l); b.layout.hi.x - b.layout.lo.x };
		let a = w(&[("text", "Metric".into()), ("size", 1.0.into())]);
		let b = w(&[("text", "Metric".into()), ("size", 2.0.into())]);
		assert!((b / a - 2.0).abs() < 1e-4);
		let t = w(&[("text", "Metric".into()), ("size", 1.0.into()), ("tracking", 100.0.into())]);
		assert!((t - a - 0.5).abs() < 0.05, "{t} {a}");
	}
	#[test]
	fn turkish_text_has_all_its_letters() {
		let b = make(&[("text", "ığüşöç İĞÜŞÖÇ".into()), ("case", "upper".into())]);
		assert_eq!(b.text, "IĞÜŞÖÇ İĞÜŞÖÇ");
		assert!(b.layout.glyphs.iter().all(|g| g.glyph != 0), "a letter is missing in the font");
		assert_eq!(b.layout.letters, 12);
		let c = make(&[("text", "iğne".into()), ("case", "upper".into())]);
		assert_eq!(c.text, "İĞNE");
		// dotted and dotless are different drawings
		let (i, d) = (make(&[("text", "ı".into())]), make(&[("text", "i".into())]));
		let count = |b: &Block| b.layout.glyphs[0].face.glyph(b.layout.glyphs[0].glyph).contours.len();
		assert_eq!((count(&i), count(&d)), (0, 1));
	}
	#[test]
	fn styles_reveal_and_right_to_left() {
		let b = make(&[("text", "red and big".into()), ("size", 1.0.into()), ("styles", Value::List(vec![Value::Map([("find".to_string(), Value::Str("red".into())), ("color".to_string(), Value::Vec4(Vec4::new(1.0, 0.0, 0.0, 1.0)))].into()), Value::Map([("word".to_string(), Value::Int(2)), ("size".to_string(), Value::Float(2.0))].into())])), ("reveal", 0.5.into())]);
		assert_eq!(b.shown, 5);
		assert_eq!(b.styles.len(), 3);
		assert_eq!(b.styles[0].color, Some(Vec4::new(1.0, 0.0, 0.0, 1.0)));
		assert_eq!(b.layout.glyphs.last().unwrap().size, 2.0);
		let h = make(&[("text", "abc שלום def".into())]);
		let x = |c: char| h.layout.glyphs.iter().find(|g| h.text[g.byte..].starts_with(c)).unwrap().at.x;
		assert!(x('ש') > x('ם') && x('a') < x('ם') && x('d') > x('ש'));
	}
}
