//! Text: characters of a font laid out as closed splines.
use glam::Vec3;
use r3d_core::{Curve, CurveHandle, CurvePoint, Document, Spline, SplineKind, TextAlign, TextSettings};
use rustc_hash::FxHashMap;
use std::sync::{Arc, LazyLock};
use ttf_parser::gpos::{PairAdjustment, PositioningSubtable};
use ttf_parser::{Face, GlyphId, OutlineBuilder};

/// Inter, split into parts by script (SIL Open Font License, see assets/inter-OFL.txt).
static OWN: [&[u8]; 4] = [include_bytes!("../../assets/inter-latin.ttf"), include_bytes!("../../assets/inter-latin-ext.ttf"), include_bytes!("../../assets/inter-greek.ttf"), include_bytes!("../../assets/inter-cyrillic.ttf")];
/// Fonts of the system for everything else.
static SYSTEM: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
	["C:/Windows/Fonts/segoeui.ttf", "C:/Windows/Fonts/seguisym.ttf", "C:/Windows/Fonts/arial.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", "/usr/share/fonts/TTF/DejaVuSans.ttf", "/System/Library/Fonts/Supplemental/Arial Unicode.ttf", "/System/Library/Fonts/Helvetica.ttc"]
		.iter()
		.filter_map(|p| std::fs::read(p).ok())
		.collect()
});

struct Pen {
	out: Vec<Spline>,
	now: Vec<CurvePoint>,
	at: Vec3,
	scale: f32,
	shear: f32,
	resolution: i32,
}
impl Pen {
	fn v(&self, x: f32, y: f32) -> Vec3 {
		Vec3::new((x + y * self.shear) * self.scale, y * self.scale, 0.0) + self.at
	}
	fn point(co: Vec3) -> CurvePoint {
		CurvePoint { co, left: co, right: co, left_type: CurveHandle::Vector, right_type: CurveHandle::Vector, ..Default::default() }
	}
}
impl OutlineBuilder for Pen {
	fn move_to(&mut self, x: f32, y: f32) {
		let p = self.v(x, y);
		self.now = vec![Pen::point(p)];
	}
	fn line_to(&mut self, x: f32, y: f32) {
		let p = self.v(x, y);
		self.now.push(Pen::point(p));
	}
	fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
		let (c, p) = (self.v(x1, y1), self.v(x, y));
		let a = self.now.last_mut().unwrap();
		(a.right, a.right_type) = (a.co + (c - a.co) * (2.0 / 3.0), CurveHandle::Free);
		self.now.push(CurvePoint { left: p + (c - p) * (2.0 / 3.0), left_type: CurveHandle::Free, ..Pen::point(p) });
	}
	fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
		let (c, d, p) = (self.v(x1, y1), self.v(x2, y2), self.v(x, y));
		let a = self.now.last_mut().unwrap();
		(a.right, a.right_type) = (c, CurveHandle::Free);
		self.now.push(CurvePoint { left: d, left_type: CurveHandle::Free, ..Pen::point(p) });
	}
	fn close(&mut self) {
		let mut l = std::mem::take(&mut self.now);
		if l.len() > 2 && l[0].co.distance(l[l.len() - 1].co) < self.scale * 0.5 {
			// the last point is the first one again
			let e = l.pop().unwrap();
			(l[0].left, l[0].left_type) = (e.left, e.left_type);
		}
		if l.len() > 1 {
			self.out.push(Spline { kind: SplineKind::Bezier, cyclic: true, points: l, resolution: self.resolution, ..Default::default() });
		}
	}
}

/// Distance adjustment between two characters from the font's GPOS table, in font units.
fn kern(f: &Face, a: GlyphId, b: GlyphId) -> f32 {
	if let Some(g) = f.tables().gpos {
		for l in g.lookups {
			for s in l.subtables.into_iter::<PositioningSubtable>() {
				let PositioningSubtable::Pair(p) = s else { continue };
				let r = match p {
					PairAdjustment::Format1 { coverage, sets } => coverage.get(a).and_then(|i| sets.get(i)).and_then(|s| s.get(b)),
					PairAdjustment::Format2 { coverage, classes, matrix } => coverage.get(a).and_then(|_| matrix.get((classes.0.get(a), classes.1.get(b)))),
				};
				if let Some((v, _)) = r {
					return v.x_advance as f32;
				}
			}
		}
		return 0.0;
	}
	f.tables().kern.map_or(0.0, |k| k.subtables.into_iter().filter(|s| s.horizontal && !s.variable).find_map(|s| s.glyphs_kerning(a, b)).unwrap_or(0) as f32)
}

/// Full name of a font file, None when it is none.
pub fn name(data: &[u8]) -> Option<String> {
	let f = Face::parse(data, 0).ok()?;
	let get = |id: u16| f.names().into_iter().filter(|n| n.name_id == id && n.is_unicode()).find_map(|n| n.to_string());
	Some(get(4).or_else(|| get(1)).unwrap_or_else(|| "Font".into()))
}

struct Glyph {
	font: usize,
	id: GlyphId,
	x: f32,
	ch: char,
	material: i32,
}
/// The curve with its text as splines. The first line stands on the X axis.
pub fn layout(doc: &Document, c: &Curve) -> Curve {
	set(doc, c, None).0
}
/// A character on its own: its outline, which characters of the same kind share, where it stands and on which line.
pub struct Letter {
	pub ch: char,
	pub curve: Arc<Curve>,
	pub at: Vec3,
	pub line: u32,
}
/// The text letter by letter; spaces are left out.
pub fn letters(doc: &Document, t: &TextSettings) -> Vec<Letter> {
	let mut l = Vec::new();
	let mut c = Curve { flat: true, text: t.clone(), ..Default::default() };
	c.text.enabled = true;
	set(doc, &c, Some(&mut l));
	l
}
/// Where every character of the text begins on its line, and after them the end of the text.
pub fn carets(doc: &Document, c: &Curve) -> Vec<Vec3> {
	set(doc, c, None).1
}
fn set(doc: &Document, c: &Curve, mut single: Option<&mut Vec<Letter>>) -> (Curve, Vec<Vec3>) {
	let t = &c.text;
	let mut data: Vec<&[u8]> = Vec::new();
	if let Some(f) = doc.fonts.get(t.font) {
		data.push(&f.data);
	}
	data.extend(OWN);
	let mut faces: Vec<Face> = data.iter().filter_map(|d| Face::parse(d, 0).ok()).collect();
	if t.body.chars().any(|ch| !ch.is_whitespace() && faces.iter().all(|f| f.glyph_index(ch).is_none())) {
		faces.extend(SYSTEM.iter().filter_map(|d| Face::parse(d, 0).ok()));
	}
	let mut out = Curve { flat: true, splines: Vec::new(), ..c.clone() };
	if faces.is_empty() {
		return (out, vec![Vec3::ZERO; t.body.chars().count() + 1]);
	}
	// line, place and number of drawn characters before it
	let mut marks: Vec<(usize, f32, usize)> = Vec::new();
	let unit = |f: usize| 1.0 / faces[f].units_per_em() as f32;
	let find = |ch: char| faces.iter().enumerate().find_map(|(i, f)| f.glyph_index(ch).map(|g| (i, g)));
	let space = find(' ').map_or(0.3, |(f, g)| faces[f].glyph_hor_advance(g).unwrap_or(0) as f32 * unit(f)) * t.word_spacing;
	let size = t.size.max(1e-6);
	let limit = t.box_width / size;
	// lines of characters with their place, in units of the size
	let mut lines: Vec<(Vec<Glyph>, f32, bool)> = Vec::new();
	for para in t.body.split('\n') {
		let mut line: Vec<Glyph> = Vec::new();
		let mut x = 0.0;
		let mut last: Option<(usize, GlyphId)> = None;
		// start of the current word: index and place
		let mut word = (0, 0.0);
		let mut begin = marks.len();
		for ch in para.chars() {
			marks.push((lines.len(), x, line.len()));
			if ch == '\r' {
				continue;
			}
			if ch == ' ' || ch == '\t' {
				begin = marks.len();
				x += if ch == '\t' { space * 4.0 } else { space };
				last = None;
				word = (line.len(), x);
				continue;
			}
			let Some((f, id)) = find(ch) else { continue };
			if let Some((_, l)) = last.filter(|l| l.0 == f) {
				x += kern(&faces[f], l, id) * unit(f);
			}
			line.push(Glyph { font: f, id, x, ch, material: 0 });
			let wide = faces[f].glyph_hor_advance(id).unwrap_or(0) as f32 * unit(f);
			x += wide + (t.char_spacing - 1.0) * wide.max(0.2);
			last = Some((f, id));
			if limit > 0.0 && x > limit && word.0 > 0 {
				let mut rest = line.split_off(word.0);
				rest.iter_mut().for_each(|g| g.x -= word.1);
				let end = line.last().map_or(0.0, |g| g.x + faces[g.font].glyph_hor_advance(g.id).unwrap_or(0) as f32 * unit(g.font));
				marks[begin..].iter_mut().for_each(|m| *m = (m.0 + 1, m.1 - word.1, m.2 - word.0));
				lines.push((std::mem::replace(&mut line, rest), end, true));
				x -= word.1;
				word = (0, 0.0);
			}
		}
		let end = line.last().map_or(0.0, |g| g.x + faces[g.font].glyph_hor_advance(g.id).unwrap_or(0) as f32 * unit(g.font));
		marks.push((lines.len(), x, line.len()));
		lines.push((line, end, false));
	}
	let mut places = vec![Vec3::ZERO; marks.len()];
	let box_w = if limit > 0.0 { limit } else { lines.iter().map(|l| l.1).fold(0.0, f32::max) };
	let mut pen = Pen { out: Vec::new(), now: Vec::new(), at: Vec3::ZERO, scale: 1.0, shear: t.shear, resolution: c.splines.first().map_or(6, |s| s.resolution) };
	let mut shapes: FxHashMap<(usize, u16), Arc<Curve>> = FxHashMap::default();
	for (row, (line, end, wrapped)) in lines.iter().enumerate() {
		let shift = match t.align {
			TextAlign::Center => if limit > 0.0 { (limit - end) * 0.5 } else { -end * 0.5 },
			TextAlign::Right => if limit > 0.0 { limit - end } else { -end },
			_ => 0.0,
		};
		// justified lines spread their gaps
		let gaps = line.windows(2).filter(|w| gap(&faces, w)).count();
		let extra = if t.align == TextAlign::Justify && *wrapped && gaps > 0 { (box_w - end) / gaps as f32 } else { 0.0 };
		let mut add = 0.0;
		let mut adds = Vec::with_capacity(line.len() + 1);
		for (i, g) in line.iter().enumerate() {
			if i > 0 && gap(&faces, &line[i - 1..=i]) {
				add += extra;
			}
			adds.push(add);
			pen.scale = unit(g.font) * size;
			pen.at = Vec3::new((g.x + shift + add) * size, -(row as f32) * size * t.line_spacing, 0.0);
			if let Some(l) = &mut single {
				let at = std::mem::take(&mut pen.at);
				let curve = shapes.entry((g.font, g.id.0)).or_insert_with(|| {
					faces[g.font].outline_glyph(g.id, &mut pen);
					unite(&mut pen.out, 0);
					Arc::new(Curve { name: g.ch.to_string(), flat: true, splines: std::mem::take(&mut pen.out), ..Default::default() })
				});
				if !curve.splines.is_empty() {
					l.push(Letter { ch: g.ch, curve: curve.clone(), at, line: row as u32 });
				}
				continue;
			}
			let first = pen.out.len();
			faces[g.font].outline_glyph(g.id, &mut pen);
			unite(&mut pen.out, first);
			pen.out[first..].iter_mut().for_each(|s| s.material = g.material);
		}
		adds.push(add);
		for (p, m) in places.iter_mut().zip(&marks).filter(|x| x.1.0 == row) {
			*p = Vec3::new((m.1 + shift + adds[m.2.min(adds.len() - 1)]) * size, -(row as f32) * size * t.line_spacing, 0.0);
		}
	}
	out.splines = pen.out;
	(out, places)
}
fn gap(faces: &[Face], w: &[Glyph]) -> bool {
	let f = &faces[w[0].font];
	let end = w[0].x + f.glyph_hor_advance(w[0].id).unwrap_or(0) as f32 / f.units_per_em() as f32;
	w[1].x - end > 0.12 && w[0].ch != ' '
}

/// Characters drawn as overlapping parts become one outline: fonts fill by winding, plates by nesting.
fn unite(out: &mut Vec<Spline>, first: usize) {
	let polys: Vec<Vec<Vec3>> = out[first..].iter().map(|s| super::line(s, None).p).collect();
	if polys.len() < 2 {
		return;
	}
	let area = |p: &[Vec3]| (0..p.len()).map(|i| p[i].truncate().perp_dot(p[(i + 1) % p.len()].truncate())).sum::<f32>();
	let bounds = |p: &[Vec3]| p.iter().fold((Vec3::MAX, Vec3::MIN), |b, x| (b.0.min(*x), b.1.max(*x)));
	let hit = (0..polys.len()).any(|i| {
		(0..i).any(|j| {
			let ((a, b), (c, d)) = (bounds(&polys[i]), bounds(&polys[j]));
			(area(&polys[i]) > 0.0) == (area(&polys[j]) > 0.0) && a.x < d.x && c.x < b.x && a.y < d.y && c.y < b.y
		})
	});
	if !hit {
		return;
	}
	let paths: clipper2_rust::PathsD = polys.iter().map(|p| p.iter().map(|q| clipper2_rust::PointD::new(q.x as f64, q.y as f64)).collect()).collect();
	let r = clipper2_rust::union_subjects_d(&paths, clipper2_rust::FillRule::NonZero, 6);
	let res = out[first].resolution;
	out.truncate(first);
	out.extend(r.iter().filter(|p| p.len() > 2).map(|p| Spline {
		kind: SplineKind::Poly,
		cyclic: true,
		resolution: res,
		points: p.iter().map(|q| Pen::point(Vec3::new(q.x as f32, q.y as f32, 0.0))).collect(),
		..Default::default()
	}));
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::curve::solid;
	use crate::testing::*;
	fn text(body: &str) -> Curve {
		let mut c = Curve { flat: true, extrude: 0.05, ..Default::default() };
		(c.text.enabled, c.text.body) = (true, body.into());
		c
	}
	#[test]
	fn letters_are_solid() {
		let d = Document::default();
		for body in ["Rust3D", "Çığ façade naïve İĞ", "@&%$#8B", "Ωμέγα Жизнь", "a\nb"] {
			let c = layout(&d, &text(body));
			let m = solid::mesh(&d, &c);
			m.check().unwrap();
			assert!(closed(&m) && volume(&m) > 0.01, "{body} {}", volume(&m));
		}
		// O has a hole
		let o = solid::mesh(&d, &layout(&d, &text("O")));
		assert_eq!(euler(&o), 0);
		// B has two
		assert_eq!(euler(&solid::mesh(&d, &layout(&d, &text("B")))), -2);
	}
	#[test]
	fn every_character_has_a_place() {
		let d = Document::default();
		let mut c = text("ab cd\n\nIi");
		let p = carets(&d, &c);
		assert_eq!(p.len(), 10);
		assert!(p[0] == Vec3::ZERO && p[1].x > 0.3 && p[2].x > p[1].x && p[5].x > p[4].x && p[5].y == 0.0);
		assert!(p[6].y == -1.0 && p[7].y == -2.0 && p[7].x == 0.0 && p[9].x > p[8].x, "{p:?}");
		// wrapped words take their places with them
		c.text.body = "aaaa bbbb".into();
		c.text.box_width = 3.5;
		let p = carets(&d, &c);
		assert!(p[4].y == 0.0 && p[5].y == -1.0 && p[5].x.abs() < 1e-5 && p[9].x > 1.5, "{p:?}");
		c.text.align = TextAlign::Right;
		assert!((carets(&d, &c)[9].x - 3.5).abs() < 0.2);
	}
	#[test]
	fn letters_one_by_one() {
		let d = Document::default();
		let c = text("Anna an\nB");
		let l = letters(&d, &c.text);
		assert_eq!(l.iter().map(|l| l.ch).collect::<String>(), "AnnaanB");
		assert!(Arc::ptr_eq(&l[1].curve, &l[2].curve) && Arc::ptr_eq(&l[3].curve, &l[4].curve) && l[6].line == 1);
		// together they are the text
		let all: Vec<Vec3> = l.iter().flat_map(|l| l.curve.splines.iter().flat_map(|s| s.points.iter().map(|p| p.co + l.at))).collect();
		let whole: Vec<Vec3> = layout(&d, &c).splines.iter().flat_map(|s| s.points.iter().map(|p| p.co)).collect();
		assert!(all.len() == whole.len() && all.iter().zip(&whole).all(|(a, b)| a.distance(*b) < 1e-4));
	}
	#[test]
	fn lines_keep_to_their_side() {
		let d = Document::default();
		let wide = |f: &dyn Fn(&mut Curve)| {
			let mut c = text("The quick brown fox jumps over the lazy dog");
			f(&mut c);
			let p: Vec<Vec3> = layout(&d, &c).splines.iter().flat_map(|s| s.points.iter().map(|p| p.co)).collect();
			p.iter().fold((Vec3::MAX, Vec3::MIN), |b, x| (b.0.min(*x), b.1.max(*x)))
		};
		let (a, b) = wide(&|_| {});
		assert!(a.x > -0.1 && b.x > 15.0 && b.y < 1.0);
		let (a, b) = wide(&|c| c.text.align = TextAlign::Center);
		assert!((a.x + b.x).abs() < 0.2);
		let (_, b) = wide(&|c| c.text.align = TextAlign::Right);
		assert!(b.x.abs() < 0.2);
		for al in [TextAlign::Left, TextAlign::Justify, TextAlign::Center] {
			let (a, b) = wide(&|c| (c.text.box_width, c.text.align) = (6.0, al));
			assert!(b.x <= 6.05 && a.x >= -0.05 && a.y < -1.0, "{a} {b}");
			assert!(al != TextAlign::Justify || b.x > 5.8);
		}
	}
}
