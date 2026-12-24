//! Fonts: system fonts, fonts kept in the project, variable axes, glyph outlines as shared curves.
use harfrust::font::Variation;
use parking_lot::{Mutex, RwLock};
use r3d_core::glam::{Mat3, Vec2, Vec3, Vec4};
use r3d_core::{Buf, Document, Paint, PaintKind};
use rustc_hash::FxHashMap;
use skrifa::color::{Brush, ColorPainter, CompositeMode, Transform};
use skrifa::instance::{Location, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, GlyphId, MetadataProvider, Tag};
use std::sync::{Arc, LazyLock};

type Bytes = Arc<dyn AsRef<[u8]> + Send + Sync>;

/// An outline in shares of the font size, base line at 0.
#[derive(Clone, Default)]
pub struct Glyph {
	pub points: Buf<Vec3>,
	pub handles: Buf<[f32; 6]>,
	pub contours: Buf<u32>,
}
/// One coloured part of an emoji.
#[derive(Clone)]
pub struct Tile {
	pub glyph: Glyph,
	/// None = colour of the text
	pub color: Option<Vec4>,
	pub paint: Paint,
}
pub struct Face {
	/// different for every face and every setting of its axes
	pub key: u64,
	pub family: String,
	data: Bytes,
	index: u32,
	pub shaper: harfrust::Font,
	at: Location,
	pub upem: f32,
	pub ascent: f32,
	/// below the base line, negative
	pub descent: f32,
	pub cap: f32,
	pub x_height: f32,
	/// middle and thickness
	pub underline: (f32, f32),
	pub strike: (f32, f32),
	/// slant to fake an italic the family lacks
	pub slant: f32,
	/// how much bolder the lines have to be made to reach the weight
	pub embolden: f32,
	colored: bool,
	glyphs: RwLock<FxHashMap<u32, Glyph>>,
	tiles: RwLock<FxHashMap<u32, Arc<Vec<Tile>>>>,
}

static DB: LazyLock<fontdb::Database> = LazyLock::new(|| {
	let mut d = fontdb::Database::new();
	d.load_system_fonts();
	let sans = ["Segoe UI", "Helvetica Neue", "Roboto", "Noto Sans", "DejaVu Sans", "Arial"];
	if let Some(f) = sans.iter().find(|n| d.faces().any(|f| f.families.iter().any(|x| x.0 == **n))) {
		d.set_sans_serif_family(*f);
	}
	d
});
type Faces = FxHashMap<String, Option<Arc<Face>>>;
static FACES: LazyLock<Mutex<Faces>> = LazyLock::new(Default::default);
/// Files read once and kept.
static FILES: LazyLock<Mutex<FxHashMap<String, Option<Bytes>>>> = LazyLock::new(Default::default);

/// What to look for.
#[derive(Clone, Debug, PartialEq)]
pub struct Wish {
	/// name of a font of the project, a system family, a list of them with commas, or a file
	pub family: String,
	pub weight: f32,
	pub italic: bool,
	/// 100 = normal
	pub width: f32,
	pub axes: Vec<(String, f32)>,
}
impl Default for Wish {
	fn default() -> Self {
		Wish { family: String::new(), weight: 400.0, italic: false, width: 100.0, axes: Vec::new() }
	}
}

fn axes(f: &harfrust::Font, w: &Wish) -> (Vec<Variation>, bool, bool) {
	let mut v: Vec<Variation> = Vec::new();
	let (mut has_weight, mut has_slant) = (false, false);
	for a in f.axes().iter() {
		let t = a.tag().to_string();
		let given = w.axes.iter().find(|x| x.0 == t).map(|x| x.1);
		let value = given.or(match t.as_str() {
			"wght" => {
				has_weight = true;
				Some(w.weight)
			}
			"wdth" if w.width != 100.0 => Some(w.width),
			"ital" if w.italic => {
				has_slant = true;
				Some(1.0)
			}
			"slnt" if w.italic => {
				has_slant = true;
				Some(a.min_value().max(-12.0))
			}
			_ => None,
		});
		if let Some(x) = value {
			v.push(Variation::new(a.tag(), x.clamp(a.min_value(), a.max_value())));
		}
	}
	(v, has_weight, has_slant)
}
fn face(data: Bytes, index: u32, w: &Wish, family: &str, weight: f32, italic: bool) -> Option<Arc<Face>> {
	let blob: harfrust::font::Blob = data.clone().into();
	let base = harfrust::Font::new(blob, index)?;
	let (vars, has_weight, has_slant) = axes(&base, w);
	let shaper = if vars.is_empty() { base } else { base.instance_builder().variations(vars.iter().copied()).build() };
	let bytes: &[u8] = (*data).as_ref();
	let f = FontRef::from_index(bytes, index).ok()?;
	let at = f.axes().location(vars.iter().map(|v| (Tag::new(&v.tag.to_be_bytes()), v.value)));
	let m = f.metrics(Size::unscaled(), &at);
	let upem = m.units_per_em.max(1) as f32;
	let line = |d: Option<skrifa::metrics::Decoration>, or: (f32, f32)| d.filter(|d| d.thickness > 0.0).map_or(or, |d| ((d.offset - d.thickness * 0.5) / upem, d.thickness / upem));
	let (ascent, descent) = (m.ascent / upem, m.descent / upem);
	let cap = m.cap_height.filter(|c| *c > 0.0).map_or(ascent * 0.75, |c| c / upem);
	let x_height = m.x_height.filter(|c| *c > 0.0).map_or(cap * 0.7, |c| c / upem);
	let (underline, strike) = (line(m.underline, (-0.12, 0.06)), line(m.strikeout, (x_height * 0.55, 0.06)));
	let colored = f.colr().is_ok() && f.cpal().is_ok();
	static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
	Some(Arc::new(Face {
		key: NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
		family: family.into(),
		shaper,
		at,
		upem,
		ascent,
		descent,
		cap,
		x_height,
		underline,
		strike,
		slant: if w.italic && !italic && !has_slant { 0.21 } else { 0.0 },
		embolden: if has_weight || w.weight - weight < 150.0 { 0.0 } else { (w.weight - weight) / 300.0 * 0.028 },
		colored,
		glyphs: RwLock::default(),
		tiles: RwLock::default(),
		data,
		index,
	}))
}
fn from_db(id: fontdb::ID, w: &Wish) -> Option<Arc<Face>> {
	let info = DB.face(id)?;
	let name = match &info.source {
		fontdb::Source::File(p) => p.to_string_lossy().into_owned(),
		_ => format!("{id:?}"),
	};
	let data = FILES.lock().entry(name).or_insert_with(|| DB.with_face_data(id, |d, _| Arc::new(d.to_vec()) as Bytes)).clone()?;
	face(data, info.index, w, info.families.first().map_or("", |f| f.0.as_str()), info.weight.0 as f32, info.style != fontdb::Style::Normal)
}
fn search(doc: &Document, w: &Wish) -> Option<Arc<Face>> {
	for name in w.family.split(',').map(|n| n.trim().trim_matches(['"', '\''])).filter(|n| !n.is_empty()) {
		// fonts of the project
		if let Some((_, f)) = doc.fonts.iter().find(|f| f.1.name.eq_ignore_ascii_case(name)) {
			let data = if f.data.is_empty() { file(&f.path) } else { Some(Arc::new(f.data.to_vec()) as Bytes) };
			if let Some(d) = data {
				let (weight, italic) = FontRef::from_index((*d).as_ref(), 0).ok().map_or((400.0, false), |f| {
					let a = f.attributes();
					(a.weight.value(), a.style != skrifa::attribute::Style::Normal)
				});
				return face(d, 0, w, &f.name, weight, italic);
			}
		}
		let low = name.to_lowercase();
		if [".ttf", ".otf", ".ttc", ".otc"].iter().any(|e| low.ends_with(e))
			&& let Some(d) = file(name)
		{
			return face(d, 0, w, name, 400.0, false);
		}
		let q = |family: fontdb::Family| {
			DB.query(&fontdb::Query {
				families: &[family],
				weight: fontdb::Weight(w.weight.clamp(1.0, 1000.0) as u16),
				stretch: stretch(w.width),
				style: if w.italic { fontdb::Style::Italic } else { fontdb::Style::Normal },
			})
		};
		let id = match low.as_str() {
			"sans-serif" | "sans" | "system-ui" => q(fontdb::Family::SansSerif),
			"serif" => q(fontdb::Family::Serif),
			"monospace" | "mono" => q(fontdb::Family::Monospace),
			"cursive" => q(fontdb::Family::Cursive),
			"fantasy" => q(fontdb::Family::Fantasy),
			_ => {
				// names as people write them: any case, and full names such as "Arial Bold"
				let exact = DB.faces().flat_map(|f| f.families.iter().map(|x| x.0.as_str())).find(|n| n.to_lowercase() == low).and_then(|n| q(fontdb::Family::Name(n)));
				exact.or_else(|| DB.faces().find(|f| f.post_script_name.to_lowercase() == low.replace(' ', "-") || f.post_script_name.to_lowercase() == low).map(|f| f.id))
			}
		};
		if let Some(f) = id.and_then(|i| from_db(i, w)) {
			return Some(f);
		}
	}
	None
}
fn stretch(w: f32) -> fontdb::Stretch {
	use fontdb::Stretch::*;
	[(56.0, UltraCondensed), (69.0, ExtraCondensed), (81.0, Condensed), (94.0, SemiCondensed), (106.0, Normal), (119.0, SemiExpanded), (137.0, Expanded), (175.0, ExtraExpanded)].iter().find(|s| w < s.0).map_or(UltraExpanded, |s| s.1)
}
fn file(path: &str) -> Option<Bytes> {
	FILES.lock().entry(path.to_string()).or_insert_with(|| std::fs::read(path).ok().map(|d| Arc::new(d) as Bytes)).clone()
}
/// The face that comes closest; the system's plain one when the family is missing. None only on a machine without fonts.
pub fn find(doc: &Document, w: &Wish) -> Option<Arc<Face>> {
	// a font of the project can be replaced under the same name
	let own: Vec<(usize, usize)> = w.family.split(',').filter_map(|n| doc.fonts.iter().find(|f| f.1.name.eq_ignore_ascii_case(n.trim()))).map(|f| (f.1.data.key(), f.1.data.len())).collect();
	let key = format!("{w:?}{own:?}");
	if let Some(f) = FACES.lock().get(&key) {
		return f.clone();
	}
	let f = search(doc, w).or_else(|| {
		let q = |f| DB.query(&fontdb::Query { families: &[f], weight: fontdb::Weight(w.weight.clamp(1.0, 1000.0) as u16), style: if w.italic { fontdb::Style::Italic } else { fontdb::Style::Normal }, ..Default::default() });
		let id = q(fontdb::Family::SansSerif).or_else(|| DB.faces().next().map(|f| f.id))?;
		from_db(id, w)
	});
	FACES.lock().insert(key, f.clone());
	f
}
/// Is there a font of this name at all?
pub fn exists(doc: &Document, family: &str) -> bool {
	search(doc, &Wish { family: family.into(), ..Default::default() }).is_some()
}
/// A face that has a character the wanted one lacks.
pub fn fallback(c: char, w: &Wish) -> Option<Arc<Face>> {
	static SEEN: LazyLock<Mutex<FxHashMap<(char, u32, bool), Option<fontdb::ID>>>> = LazyLock::new(Default::default);
	let has = |id: fontdb::ID| DB.with_face_data(id, |d, i| FontRef::from_index(d, i).is_ok_and(|f| f.charmap().map(c).is_some_and(|g| g != GlyphId::new(0)))).unwrap_or(false);
	let key = (c, w.weight as u32, w.italic);
	let old = SEEN.lock().get(&key).copied();
	let id = old.unwrap_or_else(|| {
		let emoji = matches!(c as u32, 0x1f000..=0x1faff | 0x2600..=0x27bf | 0x2b00..=0x2bff);
		let mut names = vec!["Segoe UI", "Segoe UI Symbol", "Noto Sans", "Arial", "Helvetica Neue", "DejaVu Sans", "Microsoft YaHei", "Yu Gothic", "Malgun Gothic", "PingFang SC", "Hiragino Sans", "Noto Sans CJK SC", "Nirmala UI", "Leelawadee UI", "Ebrima", "Cambria Math"];
		let faces = ["Segoe UI Emoji", "Apple Color Emoji", "Noto Color Emoji"];
		if emoji { names.splice(0..0, faces) } else { names.splice(names.len().., faces) }.for_each(drop);
		let q = |n: &str| DB.query(&fontdb::Query { families: &[fontdb::Family::Name(n)], weight: fontdb::Weight(w.weight.clamp(1.0, 1000.0) as u16), style: if w.italic { fontdb::Style::Italic } else { fontdb::Style::Normal }, ..Default::default() });
		let r = names.iter().filter_map(|n| q(n)).find(|i| has(*i)).or_else(|| DB.faces().map(|f| f.id).find(|i| has(*i)));
		SEEN.lock().insert(key, r);
		r
	})?;
	let family = DB.face(id)?.families.first()?.0.clone();
	let k = format!("fallback {family} {w:?}");
	if let Some(f) = FACES.lock().get(&k) {
		return f.clone();
	}
	let f = from_db(id, w);
	FACES.lock().insert(k, f.clone());
	f
}
/// Family name in a font file.
pub fn name_of(data: &[u8]) -> Option<String> {
	let f = FontRef::from_index(data, 0).ok()?;
	Some(f.localized_strings(skrifa::string::StringId::TYPOGRAPHIC_FAMILY_NAME).english_or_first().or_else(|| f.localized_strings(skrifa::string::StringId::FAMILY_NAME).english_or_first())?.to_string())
}
/// Families of the system and the project, sorted.
pub fn families(doc: &Document) -> Vec<String> {
	let mut v: Vec<String> = DB.faces().filter_map(|f| f.families.first().map(|x| x.0.clone())).chain(doc.fonts.iter().map(|f| f.1.name.clone())).collect();
	v.sort_by_key(|n| n.to_lowercase());
	v.dedup();
	v
}

/// Collects an outline; quadratic curves become cubic.
#[derive(Default)]
struct Pen {
	p: Vec<Vec3>,
	h: Vec<[f32; 6]>,
	c: Vec<u32>,
	k: f32,
	m: Option<[f32; 6]>,
}
impl Pen {
	fn at(&self, x: f32, y: f32) -> Vec3 {
		let (x, y) = self.m.map_or((x, y), |m| (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]));
		Vec3::new(x * self.k, y * self.k, 0.0)
	}
	fn curve(&mut self, a: Vec3, b: Vec3, q: Vec3) {
		if let Some(h) = self.h.last_mut() {
			(h[3], h[4], h[5]) = (a.x, a.y, a.z);
		}
		self.p.push(q);
		self.h.push([b.x, b.y, b.z, q.x, q.y, q.z]);
	}
	fn done(self) -> Glyph {
		let curved = self.h.iter().zip(&self.p).any(|(h, p)| h[0] != p.x || h[1] != p.y || h[3] != p.x || h[4] != p.y);
		Glyph { points: self.p.into(), handles: if curved { self.h.into() } else { Buf::default() }, contours: self.c.into_iter().skip(1).collect() }
	}
}
impl OutlinePen for Pen {
	fn move_to(&mut self, x: f32, y: f32) {
		self.c.push(self.p.len() as u32);
		let q = self.at(x, y);
		self.p.push(q);
		self.h.push([q.x, q.y, q.z, q.x, q.y, q.z]);
	}
	fn line_to(&mut self, x: f32, y: f32) {
		let q = self.at(x, y);
		self.p.push(q);
		self.h.push([q.x, q.y, q.z, q.x, q.y, q.z]);
	}
	fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
		let (c, q, p) = (self.at(cx, cy), self.at(x, y), self.p.last().copied().unwrap_or_default());
		self.curve(p.lerp(c, 2.0 / 3.0), q.lerp(c, 2.0 / 3.0), q);
	}
	fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
		let (a, b, q) = (self.at(ax, ay), self.at(bx, by), self.at(x, y));
		self.curve(a, b, q);
	}
	fn close(&mut self) {
		// the last point often repeats the first
		let a = self.c.last().map_or(0, |c| *c as usize);
		let n = self.p.len();
		if n > a + 2 && self.p[a].distance_squared(self.p[n - 1]) < 1e-12 {
			let h = self.h.pop().unwrap();
			self.p.pop();
			(self.h[a][0], self.h[a][1], self.h[a][2]) = (h[0], h[1], h[2]);
		}
	}
}

impl Face {
	/// The font file and the number of the face in it.
	pub fn file(&self) -> (Bytes, u32) {
		(self.data.clone(), self.index)
	}
	fn raw(&self) -> Option<FontRef<'_>> {
		FontRef::from_index((*self.data).as_ref(), self.index).ok()
	}
	fn draw(&self, g: u32, m: Option<[f32; 6]>) -> Glyph {
		let mut pen = Pen { k: 1.0 / self.upem, m, ..Default::default() };
		if let Some(o) = self.raw().and_then(|f| f.outline_glyphs().get(GlyphId::new(g))) {
			let _ = o.draw(DrawSettings::unhinted(Size::unscaled(), &self.at), &mut pen);
		}
		pen.done()
	}
	pub fn glyph(&self, g: u32) -> Glyph {
		if let Some(x) = self.glyphs.read().get(&g) {
			return x.clone();
		}
		let x = self.draw(g, None);
		self.glyphs.write().insert(g, x.clone());
		x
	}
	pub fn has(&self, c: char) -> bool {
		self.shaper.charmap().map_unicode(c).is_some_and(|g| g.to_u32() != 0)
	}
	/// Coloured parts of a glyph; None for ordinary ones.
	pub fn tiles(&self, g: u32) -> Option<Arc<Vec<Tile>>> {
		if !self.colored {
			return None;
		}
		if let Some(x) = self.tiles.read().get(&g) {
			return Some(x.clone()).filter(|x| !x.is_empty());
		}
		let made = self.raw().and_then(|f| {
			let c = f.color_glyphs().get(GlyphId::new(g))?;
			let mut p = Painter { face: self, colors: palette(&f), m: vec![Transform::default()], clip: Vec::new(), out: Vec::new() };
			c.paint(&self.at, &mut p).ok()?;
			Some(p.out)
		});
		let x = Arc::new(made.unwrap_or_default());
		self.tiles.write().insert(g, x.clone());
		Some(x).filter(|x| !x.is_empty())
	}
	/// Names, ranges and defaults of the variable axes.
	pub fn axes(&self) -> Vec<(String, f32, f32, f32)> {
		self.shaper.axes().iter().map(|a| (a.tag().to_string(), a.min_value(), a.default_value(), a.max_value())).collect()
	}
}
fn palette(f: &FontRef) -> Vec<Vec4> {
	use crate::raster::ink::linear;
	let k = |x: u8| linear(x as f32 / 255.0);
	f.color_palettes().get(0).map(|p| p.colors().iter().map(|c| Vec4::new(k(c.red), k(c.green), k(c.blue), c.alpha as f32 / 255.0)).collect()).unwrap_or_default()
}
/// Takes a colour glyph apart into filled outlines. Group blending is left out: emoji fonts hardly use it.
struct Painter<'a> {
	face: &'a Face,
	colors: Vec<Vec4>,
	m: Vec<Transform>,
	clip: Vec<Option<(GlyphId, Transform)>>,
	out: Vec<Tile>,
}
impl Painter<'_> {
	fn color(&self, i: u16, alpha: f32) -> Option<Vec4> {
		// 0xffff stands for the colour of the text
		(i != 0xffff).then(|| self.colors.get(i as usize).copied().unwrap_or(Vec4::ONE) * Vec4::new(1.0, 1.0, 1.0, alpha))
	}
}
impl ColorPainter for Painter<'_> {
	fn push_transform(&mut self, t: Transform) {
		self.m.push(*self.m.last().unwrap() * t);
	}
	fn pop_transform(&mut self) {
		self.m.pop();
	}
	fn push_clip_glyph(&mut self, g: GlyphId) {
		self.clip.push(Some((g, *self.m.last().unwrap())));
	}
	fn push_clip_box(&mut self, _: skrifa::metrics::BoundingBox) {
		self.clip.push(None);
	}
	fn pop_clip(&mut self) {
		self.clip.pop();
	}
	fn fill(&mut self, b: Brush<'_>) {
		let Some((g, t)) = self.clip.iter().rev().flatten().next().copied() else { return };
		let k = 1.0 / self.face.upem;
		let glyph = self.face.draw(g.to_u32(), Some([t.xx, t.yx, t.xy, t.yy, t.dx, t.dy]));
		let m = self.m.last().unwrap();
		let m = Mat3::from_cols(Vec3::new(m.xx, m.yx, 0.0), Vec3::new(m.xy, m.yy, 0.0), Vec3::new(m.dx, m.dy, 1.0));
		let at = |x: f32, y: f32| m.transform_point2(Vec2::new(x, y)) * k;
		let stops = |s: &[skrifa::color::ColorStop]| s.iter().map(|s| r3d_core::GradientStop { position: s.offset, color: self.color(s.palette_index, s.alpha).unwrap_or(Vec4::W) }).collect::<Vec<_>>();
		let base = Paint { relative: false, mix: r3d_core::ColorMix::Srgb, ..Default::default() };
		let (color, paint) = match b {
			Brush::Solid { palette_index, alpha } => (self.color(palette_index, alpha), Paint::default()),
			Brush::LinearGradient { p0, p1, color_stops, .. } => {
				let s = at(p0.x, p0.y);
				(Some(Vec4::ONE), Paint { kind: PaintKind::Linear, stops: stops(color_stops), start: s, end: at(p1.x, p1.y), ..base })
			}
			Brush::RadialGradient { c1, r1, color_stops, .. } => {
				let s = at(c1.x, c1.y);
				(Some(Vec4::ONE), Paint { kind: PaintKind::Radial, stops: stops(color_stops), start: s, end: at(c1.x + r1, c1.y), side: at(c1.x, c1.y + r1) - s, ..base })
			}
			Brush::SweepGradient { c0, color_stops, .. } => {
				let s = at(c0.x, c0.y);
				(Some(Vec4::ONE), Paint { kind: PaintKind::Conic, stops: stops(color_stops), start: s, end: at(c0.x + 1.0, c0.y), ..base })
			}
		};
		self.out.push(Tile { glyph, color, paint });
	}
	fn push_layer(&mut self, _: CompositeMode) {}
}
