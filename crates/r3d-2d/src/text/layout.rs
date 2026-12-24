//! From styled text to placed glyphs: fallback fonts, both directions of writing, line breaks, alignment.
use super::font::{Face, Wish, fallback};
use harfrust::{Buffer, Direction, Feature, Language, ShapeOptions, ShaperFont, Tag};
use r3d_core::glam::{Vec2, Vec4};
use std::ops::Range;
use std::str::FromStr;
use std::sync::Arc;
use unicode_bidi::{BidiInfo, Level};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Align {
	#[default]
	Left,
	Center,
	Right,
	Justify,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum VAlign {
	/// first base line at 0
	#[default]
	Baseline,
	Top,
	/// capitals centred: what the eye calls the middle
	Middle,
	Bottom,
}
/// How a range of the text looks.
#[derive(Clone)]
pub struct Style {
	pub face: Arc<Face>,
	pub wish: Wish,
	pub size: f32,
	/// added after every letter, in shares of the size
	pub tracking: f32,
	pub features: Vec<(String, u32)>,
	pub color: Option<Vec4>,
	pub underline: bool,
	pub strike: bool,
	/// above the base line, in shares of the size
	pub shift: f32,
}
pub struct Settings<'a> {
	pub text: &'a str,
	/// style by byte range, covering the text
	pub styles: Vec<(Range<usize>, Style)>,
	pub align: Align,
	pub valign: VAlign,
	/// wrap at this width, 0 = never
	pub width: f32,
	pub height: f32,
	/// base line to base line, in shares of the size
	pub leading: f32,
	pub paragraph: f32,
	pub language: &'a str,
}
/// A placed glyph; everything in units, base line of the first line depending on `VAlign`.
#[derive(Clone)]
pub struct Placed {
	pub face: Arc<Face>,
	pub glyph: u32,
	pub at: Vec2,
	pub size: f32,
	pub advance: f32,
	pub style: usize,
	/// first byte of its cluster
	pub byte: usize,
	pub letter: u32,
	pub word: u32,
	pub line: u32,
}
#[derive(Clone, Debug)]
pub struct Row {
	pub base: f32,
	pub left: f32,
	pub right: f32,
	pub top: f32,
	pub bottom: f32,
	pub bytes: Range<usize>,
}
/// Under or through the letters.
#[derive(Clone, Copy)]
pub struct Rule {
	pub from: Vec2,
	pub to: f32,
	pub thickness: f32,
	pub style: usize,
	pub line: u32,
}
#[derive(Clone, Default)]
pub struct Layout {
	pub glyphs: Vec<Placed>,
	pub rows: Vec<Row>,
	pub rules: Vec<Rule>,
	pub letters: u32,
	pub words: u32,
	/// box of all rows: ascent of the first to descent of the last
	pub lo: Vec2,
	pub hi: Vec2,
	/// middle of every word on its base line
	pub word_mid: Vec<Vec2>,
	/// left edge, right edge, row by letter
	pub edges: Vec<(f32, f32, u32)>,
	/// where the typing mark stands before and after every character, spaces and line ends included, and its row
	pub stops: Vec<(f32, f32, u32)>,
	/// place of the typing mark after everything: x, top, bottom
	pub end: (f32, f32, f32),
}

/// A piece of text in one font, one style and one direction.
struct Run {
	bytes: Range<usize>,
	style: usize,
	face: Arc<Face>,
	rtl: bool,
}
struct Shaped {
	glyph: u32,
	byte: usize,
	advance: f32,
	off: Vec2,
}
fn shape(text: &str, r: &Run, s: &Style, language: &str) -> Vec<Shaped> {
	let mut b = Buffer::new();
	b.set_pre_context(&text[..r.bytes.start]);
	b.set_post_context(&text[r.bytes.end..]);
	for (i, c) in text[r.bytes.clone()].char_indices() {
		b.push(c as u32, (r.bytes.start + i) as u32);
	}
	b.set_direction(if r.rtl { Direction::RightToLeft } else { Direction::LeftToRight });
	if !language.is_empty() {
		b.set_language(Language::from_str(language).ok());
	}
	b.guess_segment_properties();
	let mut f: Vec<Feature> = s.features.iter().filter(|f| f.0.len() == 4).filter_map(|f| Some(Feature::new(Tag::from_str(&f.0).ok()?, f.1, ..))).collect();
	if s.tracking != 0.0 {
		// letters apart from each other cannot be joined
		f.extend([*b"liga", *b"clig"].map(|t| Feature::new(Tag::new(&t), 0, ..)));
	}
	let font = ShaperFont::new(&r.face.shaper);
	if harfrust::shape(&font, &mut b, ShapeOptions::new().features(&f)).is_err() {
		return Vec::new();
	}
	let k = s.size / r.face.upem;
	b.glyph_infos().iter().zip(b.glyph_positions()).map(|(i, p)| Shaped { glyph: i.glyph_id, byte: i.cluster as usize, advance: p.x_advance as f32 * k, off: Vec2::new(p.x_offset as f32, p.y_offset as f32) * k }).collect()
}
/// Split a range where style, direction or font changes.
fn runs(s: &Settings, range: Range<usize>, rtl: bool) -> Vec<Run> {
	let mut out: Vec<Run> = Vec::new();
	for (i, g) in s.text[range.clone()].grapheme_indices(true) {
		let a = range.start + i;
		let style = s.styles.iter().position(|x| x.0.contains(&a)).unwrap_or(0);
		let own = &s.styles[style].1;
		let c = g.chars().next().unwrap_or(' ');
		let emoji = g.contains('\u{fe0f}') || matches!(c as u32, 0x1f000..=0x1faff);
		let last = out.last();
		let face = if c.is_whitespace() || c.is_control() {
			// spaces do not need a font of their own
			last.filter(|l| l.style == style).map_or(&own.face, |l| &l.face).clone()
		} else if own.face.has(c) && !emoji {
			own.face.clone()
		} else {
			fallback(c, &own.wish).unwrap_or_else(|| own.face.clone())
		};
		match out.last_mut() {
			Some(l) if l.style == style && Arc::ptr_eq(&l.face, &face) => l.bytes.end = a + g.len(),
			_ => out.push(Run { bytes: a..a + g.len(), style, face, rtl }),
		}
	}
	out
}

pub fn layout(s: &Settings) -> Layout {
	let text = s.text;
	let mut out = Layout::default();
	if text.is_empty() || s.styles.is_empty() {
		return out;
	}
	// numbers of letters and words in reading order, spaces not counted
	let mut letter_of: Vec<u32> = vec![0; text.len() + 1];
	let mut word_of: Vec<u32> = vec![0; text.len() + 1];
	let (mut letters, mut words, mut gap) = (0u32, 0u32, true);
	let mut chars: Vec<usize> = Vec::new();
	let mut char_of: Vec<u32> = vec![0; text.len() + 1];
	for (i, g) in text.grapheme_indices(true) {
		char_of[i..i + g.len()].fill(chars.len() as u32);
		chars.push(i);
		let space = g.chars().all(char::is_whitespace);
		if !space && gap {
			words += 1;
		}
		gap = space;
		for b in i..i + g.len() {
			letter_of[b] = letters.saturating_sub(space as u32);
			word_of[b] = words.saturating_sub(1);
		}
		letters += !space as u32;
	}
	(out.letters, out.words) = (letters, words);
	out.edges = vec![(0.0, 0.0, 0); letters as usize];
	out.stops = vec![(f32::NAN, f32::NAN, 0); chars.len()];

	let bidi = BidiInfo::new(text, None);
	let mut lines: Vec<(Range<usize>, usize, bool)> = Vec::new();
	for (n, p) in bidi.paragraphs.iter().enumerate() {
		let end = p.range.end - text[p.range.clone()].chars().next_back().filter(|c| matches!(c, '\n' | '\r' | '\u{2029}')).map_or(0, |c| c.len_utf8());
		let end = if end > p.range.start && text[..end].ends_with('\r') { end - 1 } else { end };
		let range = p.range.start..end;
		if s.width <= 0.0 || range.is_empty() {
			lines.push((range, n, true));
			continue;
		}
		let mut adv = vec![0f32; range.len() + 1];
		for r in runs(s, range.clone(), p.level.is_rtl()) {
			let st = &s.styles[r.style].1;
			for g in shape(text, &r, st, s.language) {
				adv[g.byte - range.start] += g.advance + st.tracking * st.size;
			}
		}
		let part = &text[range.clone()];
		let mut from = 0;
		let (mut at, mut width) = (0, 0.0);
		// width without the spaces a line ends with
		let measure = |a: usize, b: usize| {
			let t = part[a..b].trim_end();
			adv[a..a + t.len()].iter().sum::<f32>()
		};
		for (b, _) in unicode_linebreak::linebreaks(part) {
			let mut w = width + measure(at, b);
			if w > s.width * 1.0001 && at > from {
				lines.push((range.start + from..range.start + at, n, false));
				(from, width) = (at, 0.0);
				w = measure(at, b);
			}
			if w > s.width * 1.0001 {
				// a word longer than a line breaks anywhere
				let mut x = 0.0;
				for (i, g) in part[at..b].grapheme_indices(true) {
					let gw: f32 = adv[at + i..at + i + g.len()].iter().sum();
					if x + gw > s.width && at + i > from && !g.trim().is_empty() {
						lines.push((range.start + from..range.start + at + i, n, false));
						from = at + i;
						x = 0.0;
					}
					x += gw;
				}
				width = x;
			} else {
				width += adv[at..b].iter().sum::<f32>();
			}
			at = b;
		}
		lines.push((range.start + from..range.end, n, true));
	}

	let mut y = 0.0;
	let mut last_para = 0;
	let mut first_cap = 0.0;
	for (li, (range, para, ends)) in lines.iter().enumerate() {
		let shown = range.start..range.start + text[range.clone()].trim_end().len();
		let p = &bidi.paragraphs[*para];
		let mut parts: Vec<(Run, Vec<Shaped>)> = Vec::new();
		if !shown.is_empty() {
			let (levels, vis): (Vec<Level>, Vec<Range<usize>>) = if bidi.has_rtl() { bidi.visual_runs(p, shown.clone()) } else { (Vec::new(), vec![shown.clone()]) };
			for v in vis {
				let rtl = levels.get(v.start).is_some_and(|l| l.is_rtl());
				let mut r = runs(s, v, rtl);
				if rtl {
					r.reverse();
				}
				parts.extend(r.into_iter().map(|r| {
					let g = shape(text, &r, &s.styles[r.style].1, s.language);
					(r, g)
				}));
			}
		}
		// the tallest style of the line sets its height
		let lead = |i: usize| &s.styles[i].1;
		let here = s.styles.iter().position(|x| x.0.contains(&range.start)).unwrap_or(s.styles.len() - 1);
		let size = parts.iter().map(|r| lead(r.0.style).size).reduce(f32::max).unwrap_or(lead(here).size);
		let up = parts.iter().map(|r| lead(r.0.style)).map(|s| (s.face.ascent + s.shift.max(0.0)) * s.size).reduce(f32::max).unwrap_or(lead(here).face.ascent * size);
		let down = parts.iter().map(|r| lead(r.0.style)).map(|s| (s.face.descent + s.shift.min(0.0)) * s.size).reduce(f32::min).unwrap_or(lead(here).face.descent * size);
		if li > 0 {
			y -= size * s.leading + if *para != last_para { s.paragraph * size } else { 0.0 };
		} else {
			first_cap = parts.iter().map(|r| lead(r.0.style)).map(|s| s.face.cap * s.size).reduce(f32::max).unwrap_or(lead(here).face.cap * size);
		}
		last_para = *para;
		let track = |r: &Run| lead(r.style).tracking * lead(r.style).size;
		// clusters get the tracking once, however many glyphs they have
		let mut total = 0.0;
		let mut spaces = 0;
		for (r, g) in &parts {
			let mut last = usize::MAX;
			for g in g {
				total += g.advance + if g.byte != last { track(r) } else { 0.0 };
				if g.byte != last && text[g.byte..].starts_with(' ') {
					spaces += 1;
				}
				last = g.byte;
			}
		}
		if let Some((r, _)) = parts.last() {
			total -= track(r);
		}
		let slack = s.width - total;
		let wide = if s.align == Align::Justify && s.width > 0.0 && !ends && spaces > 0 && slack > 0.0 { slack / spaces as f32 } else { 0.0 };
		let total = total + wide * spaces as f32;
		let rtl = p.level.is_rtl();
		// a box starts, is centred or ends at 0, like the alignment
		let x0 = match s.align {
			Align::Center => -total * 0.5,
			Align::Right => -total,
			_ if rtl && s.width > 0.0 => s.width - total,
			_ => 0.0,
		};
		let mut x = x0;
		for (r, list) in &parts {
			let st = lead(r.style);
			let start = x;
			let mut i = 0;
			while i < list.len() {
				let mut j = i + 1;
				while j < list.len() && list[j].byte == list[i].byte {
					j += 1;
				}
				let from = x;
				for g in &list[i..j] {
					let at = Vec2::new(x, y + st.shift * st.size) + g.off;
					let (letter, word) = (letter_of[g.byte], word_of[g.byte]);
					out.glyphs.push(Placed { face: r.face.clone(), glyph: g.glyph, at, size: st.size, advance: g.advance, style: r.style, byte: g.byte, letter, word, line: li as u32 });
					x += g.advance;
				}
				if text[list[i].byte..].starts_with(' ') {
					x += wide;
				} else if let Some(e) = out.edges.get_mut(letter_of[list[i].byte] as usize) {
					*e = (from, x, li as u32);
				}
				out.stops[char_of[list[i].byte] as usize] = if r.rtl { (x, from, li as u32) } else { (from, x, li as u32) };
				x += track(r);
				i = j;
			}
			for (on, (mid, t)) in [(st.underline, r.face.underline), (st.strike, r.face.strike)] {
				if on && x > start {
					out.rules.push(Rule { from: Vec2::new(start, y + (st.shift + mid) * st.size), to: x - track(r), thickness: t * st.size, style: r.style, line: li as u32 });
				}
			}
		}
		// spaces at the end take no room, but the mark goes along
		let rtl = p.level.is_rtl();
		let mut x = if rtl { x0 } else { x0 + total };
		for r in runs(s, shown.end..range.end, rtl) {
			for g in shape(text, &r, lead(r.style), s.language) {
				let to = if rtl { x - g.advance } else { x + g.advance };
				out.stops[char_of[g.byte] as usize] = (x, to, li as u32);
				x = to;
			}
		}
		out.rows.push(Row { base: y, left: x0, right: x0 + total, top: y + up, bottom: y + down, bytes: range.clone() });
	}
	let (top, bottom) = (out.rows[0].top, out.rows[out.rows.len() - 1].bottom);
	let dy = match s.valign {
		VAlign::Baseline => 0.0,
		VAlign::Top => -top,
		VAlign::Middle => -(first_cap + y) * 0.5,
		VAlign::Bottom => -bottom,
	} + if s.height > 0.0 {
		match s.valign {
			VAlign::Middle => -s.height * 0.5,
			VAlign::Bottom => -s.height,
			_ => 0.0,
		}
	} else {
		0.0
	};
	out.glyphs.iter_mut().for_each(|g| g.at.y += dy);
	out.rules.iter_mut().for_each(|r| r.from.y += dy);
	for r in &mut out.rows {
		(r.base, r.top, r.bottom) = (r.base + dy, r.top + dy, r.bottom + dy);
	}
	// line ends, and the letters inside a ligature
	let mut k = 0;
	while k < chars.len() {
		if !out.stops[k].0.is_nan() {
			k += 1;
			continue;
		}
		let row = out.rows.partition_point(|r| r.bytes.start <= chars[k]).saturating_sub(1);
		let before = k.checked_sub(1).map(|i| out.stops[i]).filter(|s| s.2 == row as u32);
		if text[chars[k]..].starts_with(char::is_whitespace) || before.is_none() {
			let x = before.map_or(out.rows[row].left, |s| s.1);
			out.stops[k] = (x, x, row as u32);
			k += 1;
			continue;
		}
		let n = (k..chars.len()).take_while(|i| out.stops[*i].0.is_nan() && !text[chars[*i]..].starts_with(char::is_whitespace)).count();
		let (a, b, _) = before.unwrap();
		for i in 0..=n {
			let at = |i: usize| a + (b - a) * i as f32 / (n + 1) as f32;
			out.stops[k - 1 + i] = (at(i), at(i + 1), row as u32);
		}
		k += n;
	}
	let last = out.rows.last().unwrap();
	out.end = if text.ends_with(['\n', '\r', '\u{2029}']) {
		let st = &s.styles[s.styles.len() - 1].1;
		let down = st.size * (s.leading + s.paragraph);
		(if s.align == Align::Center || s.align == Align::Right { 0.0 } else { last.left }, last.top - down, last.bottom - down)
	} else {
		(out.stops.last().map_or(last.right, |s| s.1), last.top, last.bottom)
	};
	out.lo = Vec2::new(out.rows.iter().map(|r| r.left).fold(f32::MAX, f32::min), bottom + dy);
	out.hi = Vec2::new(out.rows.iter().map(|r| r.right).fold(f32::MIN, f32::max), top + dy);
	let mut mids: Vec<(f32, f32, f32)> = vec![(f32::MAX, f32::MIN, 0.0); words as usize];
	for g in &out.glyphs {
		if let Some(m) = mids.get_mut(g.word as usize).filter(|_| !text[g.byte..].starts_with(char::is_whitespace)) {
			*m = (m.0.min(g.at.x), m.1.max(g.at.x + g.advance), out.rows[g.line as usize].base);
		}
	}
	out.word_mid = mids.into_iter().map(|m| if m.0 <= m.1 { Vec2::new((m.0 + m.1) * 0.5, m.2) } else { Vec2::ZERO }).collect();
	out
}
