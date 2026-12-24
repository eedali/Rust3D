//! SVG files as layers of strokes. `usvg` reads them and resolves styles, units, references and basic shapes.
use crate::eval;
use crate::geo::{self, Knot, Path, plane_scale};
use crate::raster::ink::{decode, linear};
use crate::text::font;
use anyhow::{Result, anyhow, bail};
use r3d_core::glam::{Mat4, Vec2, Vec3, Vec4};
use r3d_core::*;
use rustc_hash::FxHashMap;
use std::collections::BTreeSet;
use std::sync::Mutex;
use tiny_skia_path::PathSegment;
use usvg::{Node, Transform};

/// What to do with a file.
#[derive(Clone, Debug)]
pub struct Import {
	/// folder that pictures named in the file are looked for in
	pub folder: Option<std::path::PathBuf>,
	/// units per pixel of the file; None = make it `height` high
	pub scale: Option<f32>,
	pub height: f32,
	/// where the middle of the picture goes
	pub at: Vec3,
	/// texts stay texts where the file allows it
	pub live_text: bool,
	/// one layer for every named group at the top
	pub split: bool,
	/// put before the names of layers
	pub prefix: String,
}
impl Default for Import {
	fn default() -> Self {
		Import { folder: None, scale: None, height: 2.0, at: Vec3::ZERO, live_text: false, split: true, prefix: String::new() }
	}
}
pub struct Imported {
	/// bottom to top; masks are among them
	pub layers: Vec<DrawingLayer>,
	/// size of the picture in the file's pixels
	pub size: Vec2,
	/// what could not be taken over
	pub lost: Vec<String>,
}

/// Fonts of the project and the system, chosen the same way as for texts.
struct Fonts<'a>(&'a Document, Mutex<Vec<usvg::FontData>>, Mutex<FxHashMap<u64, u64>>);
impl Fonts<'_> {
	fn key(&self, f: &font::Face) -> usvg::FontKey {
		let mut keys = self.2.lock().unwrap();
		usvg::FontKey(*keys.entry(f.key).or_insert_with(|| {
			let mut v = self.1.lock().unwrap();
			let (data, index) = f.file();
			v.push(usvg::FontData { data, index });
			v.len() as u64 - 1
		}))
	}
	fn wish(f: &usvg::Font) -> font::Wish {
		font::Wish { family: families(f), weight: f.weight() as f32, italic: f.style() != usvg::FontStyle::Normal, ..Default::default() }
	}
}
fn families(f: &usvg::Font) -> String {
	f.families().iter().map(|f| f.to_string().replace(['"', '\''], "")).collect::<Vec<_>>().join(", ")
}
impl usvg::FontResolver for Fonts<'_> {
	fn select_font(&self, f: &usvg::Font) -> Option<usvg::FontKey> {
		font::find(self.0, &Self::wish(f)).map(|f| self.key(&f))
	}
	fn select_fallback(&self, c: char, f: &usvg::Font, used: &[usvg::FontKey]) -> Option<usvg::FontKey> {
		font::fallback(c, &Self::wish(f)).map(|f| self.key(&f)).filter(|k| !used.contains(k))
	}
	fn load(&self, k: usvg::FontKey) -> Option<usvg::FontData> {
		self.1.lock().unwrap().get(k.0 as usize).cloned()
	}
}

/// Read an SVG. Pictures in it become image datablocks of `doc`.
pub fn import(doc: &mut Document, data: &[u8], o: &Import) -> Result<Imported> {
	let opt = usvg::Options { resources_dir: o.folder.clone(), font_family: "Times New Roman, serif".into(), ..Default::default() };
	let tree = {
		let fonts = Fonts(doc, Mutex::default(), Mutex::default());
		let res = usvg::Resolvers { font: &fonts, ..Default::default() };
		usvg::Tree::from_data(data, &opt, &res).map_err(|e| anyhow!("this is not an SVG that can be read: {e}"))?
	};
	let size = Vec2::new(tree.size().width(), tree.size().height());
	let k = o.scale.unwrap_or(o.height / size.y.max(1e-6));
	if !(k.is_finite() && k > 0.0) {
		bail!("the scale must be a number above 0");
	}
	let base = Mat4::from_translation(o.at) * Mat4::from_scale(Vec3::new(k, -k, 1.0)) * Mat4::from_translation(Vec3::new(-size.x * 0.5, -size.y * 0.5, 0.0));
	let mut r = Reader { doc, o, layers: Vec::new(), masks: FxHashMap::default(), patterns: FxHashMap::default(), lost: BTreeSet::new(), inner: false };
	let root = tree.root();
	let m = base * mat(root.transform());
	if isolated(root) {
		r.group(root, base, "", &mut None, 1);
	} else {
		r.nodes(root.children(), m, "", &mut None, 0);
	}
	Ok(Imported { layers: r.layers, size, lost: r.lost.into_iter().collect() })
}

struct Reader<'a> {
	doc: &'a mut Document,
	o: &'a Import,
	layers: Vec<DrawingLayer>,
	/// mask layers by the thing they came from and its place
	masks: FxHashMap<(String, [u32; 16]), String>,
	patterns: FxHashMap<String, Id<Image>>,
	lost: BTreeSet<String>,
	/// inside a pattern or a picture
	inner: bool,
}
fn mat(t: Transform) -> Mat4 {
	Mat4::from_cols(Vec4::new(t.sx, t.ky, 0.0, 0.0), Vec4::new(t.kx, t.sy, 0.0, 0.0), Vec4::Z, Vec4::new(t.tx, t.ty, 0.0, 1.0))
}
fn color(c: usvg::Color, a: f32) -> Vec4 {
	let f = |v: u8| linear(v as f32 / 255.0);
	Vec4::new(f(c.red), f(c.green), f(c.blue), a)
}
/// Does a group have to be painted by itself before it is laid over the rest?
fn isolated(g: &usvg::Group) -> bool {
	g.opacity().get() < 1.0 || g.blend_mode() != usvg::BlendMode::Normal || g.clip_path().is_some() || g.mask().is_some() || !g.filters().is_empty()
}
/// Nothing in it that needs a layer of its own.
fn plain(g: &usvg::Group) -> bool {
	g.children().iter().all(|n| match n {
		Node::Group(g) => !isolated(g) && plain(g),
		_ => true,
	})
}
fn blend(b: usvg::BlendMode) -> BlendMode {
	use usvg::BlendMode as B;
	match b {
		B::Normal => BlendMode::Normal,
		B::Multiply => BlendMode::Multiply,
		B::Screen => BlendMode::Screen,
		B::Overlay => BlendMode::Overlay,
		B::Darken => BlendMode::Darken,
		B::Lighten => BlendMode::Lighten,
		B::ColorDodge => BlendMode::ColorDodge,
		B::ColorBurn => BlendMode::ColorBurn,
		B::HardLight => BlendMode::HardLight,
		B::SoftLight => BlendMode::SoftLight,
		B::Difference => BlendMode::Difference,
		B::Exclusion => BlendMode::Exclusion,
		B::Hue => BlendMode::Hue,
		B::Saturation => BlendMode::Saturation,
		B::Color => BlendMode::Color,
		B::Luminosity => BlendMode::Luminosity,
		B::PlusLighter => BlendMode::Add,
	}
}
/// Subpaths with cubic handles.
fn outline(p: &tiny_skia_path::Path) -> Vec<Path> {
	let v = |p: tiny_skia_path::Point| Vec3::new(p.x, p.y, 0.0);
	let mut out: Vec<Path> = Vec::new();
	for s in p.segments() {
		if let PathSegment::MoveTo(p) = s {
			out.push(Path { knots: vec![Knot::new(v(p))], closed: false });
			continue;
		}
		// after a closed subpath the next one starts where that one did
		if out.last().is_some_and(|p| p.closed) {
			let start = out.last().unwrap().knots[0].p;
			out.push(Path { knots: vec![Knot::new(start)], closed: false });
		}
		let Some(path) = out.last_mut() else { continue };
		let last = path.knots.last_mut().unwrap();
		match s {
			PathSegment::LineTo(p) => path.knots.push(Knot::new(v(p))),
			PathSegment::QuadTo(c, p) => {
				let (a, c, p) = (last.p, v(c), v(p));
				last.r = a + (c - a) * (2.0 / 3.0);
				path.knots.push(Knot { l: p + (c - p) * (2.0 / 3.0), ..Knot::new(p) });
			}
			PathSegment::CubicTo(c, d, p) => {
				last.r = v(c);
				path.knots.push(Knot { l: v(d), ..Knot::new(v(p)) });
			}
			PathSegment::Close => {
				let n = path.knots.len();
				let first = path.knots[0].p;
				if n > 1 && path.knots[n - 1].p.distance_squared(first) < 1e-10 {
					let l = path.knots.pop().unwrap().l;
					path.knots[0].l = l;
				}
				path.closed = true;
			}
			PathSegment::MoveTo(_) => {}
		}
	}
	out.retain(|p| p.knots.len() > 1 || p.closed);
	out
}

impl Reader<'_> {
	fn name(&self, want: &str, or: &str) -> String {
		let want = format!("{}{}", self.o.prefix, if want.is_empty() { or } else { want });
		crate::commands::unique(&want, self.layers.iter().map(|l| l.name.as_str()))
	}
	fn layer(&mut self, l: DrawingLayer) -> usize {
		self.layers.push(DrawingLayer { frames: if l.group { Vec::new() } else { vec![DrawingFrame::default()] }, ..l });
		self.layers.len() - 1
	}
	/// `slot` is the layer that takes strokes at this height; a layer above ends it.
	fn put(&mut self, s: Stroke, parent: &str, slot: &mut Option<usize>) {
		let i = *slot.get_or_insert_with(|| {
			let name = self.name("", if self.inner { "Part" } else { "Artwork" });
			self.layer(DrawingLayer { name, parent: parent.into(), ..Default::default() })
		});
		self.layers[i].frames[0].strokes.push(s);
	}
	fn nodes(&mut self, list: &[Node], m: Mat4, parent: &str, slot: &mut Option<usize>, depth: u32) {
		for n in list {
			match n {
				Node::Group(g) => self.group(g, m, parent, slot, depth),
				Node::Path(p) => {
					for s in self.path(p, &m) {
						self.put(s, parent, slot);
					}
				}
				Node::Image(i) => self.image(i, &m, parent, slot, depth),
				Node::Text(t) => {
					let live = if self.o.live_text { self.text(t, &m) } else { None };
					match live {
						Some(v) => v.into_iter().for_each(|s| self.put(s, parent, slot)),
						None => self.group(t.flattened(), m, parent, slot, depth + 1),
					}
				}
			}
		}
	}
	fn group(&mut self, g: &usvg::Group, up: Mat4, parent: &str, slot: &mut Option<usize>, depth: u32) {
		let m = up * mat(g.transform());
		let own = self.o.split && depth == 0 && !g.id().is_empty();
		if depth > 200 {
			self.lost.insert("groups nested too deeply".into());
			return;
		}
		if !isolated(g) && !own {
			return self.nodes(g.children(), m, parent, slot, depth + 1);
		}
		let alpha = g.opacity().get();
		// a single shape without overlap of its own does not need a layer to be see-through
		if !own && alpha < 1.0 && g.blend_mode() == usvg::BlendMode::Normal && g.clip_path().is_none() && g.mask().is_none() && g.filters().is_empty()
			&& let [Node::Path(p)] = g.children()
			&& p.fill().is_some() != p.stroke().is_some()
		{
			for mut s in self.path(p, &m) {
				s.alpha *= alpha;
				self.put(s, parent, slot);
			}
			return;
		}
		let simple = plain(g);
		let mut l = DrawingLayer { name: self.name(g.id(), "Group"), parent: parent.into(), group: !simple, opacity: alpha, blend: blend(g.blend_mode()), ..Default::default() };
		for f in g.filters() {
			self.filter(f, plane_scale(&m), &mut l.effects);
		}
		if let Some(c) = g.clip_path() {
			l.masks.push(self.clip(c, &m));
		}
		if let Some(k) = g.mask() {
			l.mask_luma = k.kind() == usvg::MaskType::Luminance;
			l.masks.push(self.mask(k, &m));
		}
		let name = l.name.clone();
		let i = self.layer(l);
		if simple {
			self.nodes(g.children(), m, parent, &mut Some(i), depth + 1);
		} else {
			self.nodes(g.children(), m, &name, &mut None, depth + 1);
		}
		*slot = None;
	}
	/// A layer that only masks. White, so that it can be used for its brightness and its opacity alike.
	fn masking(&mut self, id: String, m: &Mat4, what: &str, make: impl FnOnce(&mut Self, &str) -> (bool, Vec<String>)) -> String {
		let key = (id, m.to_cols_array().map(f32::to_bits));
		if let Some(n) = self.masks.get(&key) {
			return n.clone();
		}
		let name = self.name("", what);
		let i = self.layer(DrawingLayer { name: name.clone(), group: true, mask_only: true, ..Default::default() });
		self.masks.insert(key, name.clone());
		let (luma, masks) = make(self, &name);
		(self.layers[i].mask_luma, self.layers[i].masks) = (luma, masks);
		name
	}
	fn clip(&mut self, c: &usvg::ClipPath, m: &Mat4) -> String {
		self.masking(format!("clip {}", c.id()), m, "Clip", |r, name| {
			let m = *m * mat(c.transform());
			let first = r.layers.len();
			r.nodes(c.root().children(), m, name, &mut None, 2);
			for l in &mut r.layers[first..] {
				for s in l.frames.iter_mut().flat_map(|f| f.strokes.iter_mut()) {
					(s.fill, s.fill_color, s.fill_paint, s.stroke) = (true, Vec4::ONE, Paint::default(), false);
				}
			}
			(false, c.clip_path().map(|c| r.clip(c, &m)).into_iter().collect())
		})
	}
	fn mask(&mut self, k: &usvg::Mask, m: &Mat4) -> String {
		self.masking(format!("mask {}", k.id()), m, "Mask", |r, name| {
			r.nodes(k.root().children(), *m, name, &mut None, 2);
			let mut masks = Vec::new();
			// nothing outside its rectangle counts
			let q = k.rect();
			let inside = k.root().abs_bounding_box().is_none_or(|b| b.left() >= q.left() && b.right() <= q.right() && b.top() >= q.top() && b.bottom() <= q.bottom());
			if !inside {
				masks.push(r.masking(format!("rect {}", k.id()), m, "Clip", |r, name| {
					let mut s = Stroke { fill: true, stroke: false, fill_color: Vec4::ONE, ..Default::default() };
					geo::set_paths(&mut s, &[rect(q.left(), q.top(), q.width(), q.height())]);
					eval::transform(&mut s, m);
					r.put(s, name, &mut None);
					(false, Vec::new())
				}));
			}
			let luma = k.mask().is_some_and(|k| k.kind() == usvg::MaskType::Luminance);
			masks.extend(k.mask().map(|k| r.mask(k, m)));
			(luma, masks)
		})
	}
	fn path(&mut self, p: &usvg::Path, m: &Mat4) -> Vec<Stroke> {
		if !p.is_visible() {
			return Vec::new();
		}
		let paths = outline(p.data());
		if paths.is_empty() {
			return Vec::new();
		}
		let mut s = Stroke { name: p.id().into(), stroke: false, ..Default::default() };
		geo::set_paths(&mut s, &paths);
		s.cyclic = paths.iter().all(|p| p.closed);
		if let Some(f) = p.fill() {
			s.fill = true;
			(s.fill_color, s.fill_paint) = self.paint(f.paint(), f.opacity().get());
			s.fill_rule = if f.rule() == usvg::FillRule::EvenOdd { FillRule::EvenOdd } else { FillRule::NonZero };
		}
		let Some(k) = p.stroke() else {
			eval::transform(&mut s, m);
			return vec![s];
		};
		s.stroke = true;
		(s.stroke_color, s.stroke_paint) = self.paint(k.paint(), k.opacity().get());
		s.width = k.width().get();
		s.miter_limit = k.miterlimit().get();
		s.cap = match k.linecap() {
			usvg::LineCap::Butt => CapStyle::Butt,
			usvg::LineCap::Round => CapStyle::Round,
			usvg::LineCap::Square => CapStyle::Square,
		};
		s.join = match k.linejoin() {
			usvg::LineJoin::Miter | usvg::LineJoin::MiterClip => JoinStyle::Miter,
			usvg::LineJoin::Round => JoinStyle::Round,
			usvg::LineJoin::Bevel => JoinStyle::Bevel,
		};
		s.dash = k.dasharray().map(<[f32]>::to_vec).unwrap_or_default();
		s.dash_offset = k.dashoffset();
		let (x, y) = (m.x_axis.truncate(), m.y_axis.truncate());
		let even = (x.length() - y.length()).abs() < 0.01 * x.length().max(y.length()) && x.dot(y).abs() < 0.01 * x.length() * y.length();
		let line_first = p.paint_order() == usvg::PaintOrder::StrokeAndFill && s.fill;
		let mixed = paths.iter().any(|p| p.closed) && !s.cyclic;
		if even && !line_first && !mixed {
			eval::transform(&mut s, m);
			return vec![s];
		}
		// a line stretched unevenly is wider in one direction: it becomes an area; and open and closed parts of one path
		// need strokes of their own
		let fill = Stroke { stroke: false, ..s.clone() };
		let mut lines = Vec::new();
		for closed in [true, false] {
			let list: Vec<Path> = paths.iter().filter(|p| p.closed == closed).cloned().collect();
			if list.is_empty() {
				continue;
			}
			let mut l = Stroke { fill: false, ..s.clone() };
			geo::set_paths(&mut l, &list);
			l.cyclic = closed;
			if !even {
				eval::absolute(&mut l);
				let tol = crate::boolean::extent(&l) * 2e-4;
				let area = crate::boolean::line_area(&l, tol);
				let (color, paint) = (l.stroke_color, l.stroke_paint.clone());
				l = Stroke { fill: true, fill_color: color, fill_paint: paint, stroke: false, dash: Vec::new(), ..crate::boolean::shape(&area, &l, 0.0, tol * 2.0) };
			}
			lines.push(l);
		}
		if s.fill {
			lines.insert(if line_first { lines.len() } else { 0 }, fill);
		}
		lines.iter_mut().for_each(|s| eval::transform(s, m));
		lines
	}
	fn paint(&mut self, p: &usvg::Paint, a: f32) -> (Vec4, Paint) {
		let stops = |g: &usvg::BaseGradient, f: &dyn Fn(f32) -> f32| -> Vec<GradientStop> { g.stops().iter().map(|s| GradientStop { position: f(s.offset().get()), color: color(s.color(), s.opacity().get() * a) }).collect() };
		let base = |g: &usvg::BaseGradient| Paint {
			spread: match g.spread_method() {
				usvg::SpreadMethod::Pad => Spread::Pad,
				usvg::SpreadMethod::Reflect => Spread::Reflect,
				usvg::SpreadMethod::Repeat => Spread::Repeat,
			},
			mix: if g.color_interpolation() == usvg::ColorInterpolation::LinearRGB { ColorMix::Linear } else { ColorMix::Srgb },
			relative: false,
			..Default::default()
		};
		match p {
			usvg::Paint::Color(c) => (color(*c, a), Paint::default()),
			usvg::Paint::LinearGradient(g) => {
				let t = mat(g.transform());
				let at = |v: Vec2| t.transform_point3(v.extend(0.0)).truncate();
				let (s, e) = (Vec2::new(g.x1(), g.y1()), Vec2::new(g.x2(), g.y2()));
				let p = Paint { kind: PaintKind::Linear, stops: stops(g, &|o| o), start: at(s), end: at(e), side: at(s + (e - s).perp()) - at(s), ..base(g) };
				(p.stops.last().map_or(Vec4::ZERO, |s| s.color), p)
			}
			usvg::Paint::RadialGradient(g) => {
				let t = mat(g.transform());
				let at = |v: Vec2| t.transform_point3(v.extend(0.0)).truncate();
				let (c, r) = (Vec2::new(g.cx(), g.cy()), g.r().get());
				let inner = (g.fr().get() / r.max(1e-9)).min(0.999);
				let p = Paint { kind: PaintKind::Radial, stops: stops(g, &|o| inner + o * (1.0 - inner)), start: at(c), end: at(c + Vec2::X * r), side: at(c + Vec2::Y * r) - at(c), focus: (Vec2::new(g.fx(), g.fy()) - c) / r.max(1e-9), ..base(g) };
				(p.stops.last().map_or(Vec4::ZERO, |s| s.color), p)
			}
			usvg::Paint::Pattern(q) => match self.pattern(q, a) {
				Some(p) => (Vec4::ONE, p),
				None => {
					self.lost.insert("a pattern".into());
					(Vec4::new(0.5, 0.5, 0.5, a), Paint::default())
				}
			},
		}
	}
	/// The tile of a pattern is painted once and becomes a picture that repeats.
	fn pattern(&mut self, q: &usvg::Pattern, a: f32) -> Option<Paint> {
		let r = q.rect();
		let key = format!("{} {a}", q.id());
		let id = match self.patterns.get(&key) {
			Some(i) => *i,
			None => {
				let k = (1024.0 / r.width().max(r.height())).clamp(1.0, 8.0);
				let (w, h) = ((r.width() * k).round().clamp(1.0, 4096.0), (r.height() * k).round().clamp(1.0, 4096.0));
				// pixels of the tile, y upwards, its lower left corner at 0, 0
				let m = Mat4::from_scale(Vec3::new(w / r.width(), -h / r.height(), 1.0)) * Mat4::from_translation(Vec3::new(-r.x(), -r.y() - r.height(), 0.0));
				let mut doc = Document::new();
				doc.images = self.doc.images.clone();
				let mut tile = Reader { doc: &mut doc, o: self.o, layers: Vec::new(), masks: FxHashMap::default(), patterns: self.patterns.clone(), lost: BTreeSet::new(), inner: true };
				tile.nodes(q.root().children(), m, "", &mut None, 2);
				let (layers, lost) = (tile.layers, tile.lost);
				self.lost.extend(lost);
				let id = doc.add(Drawing { layers, screen_mixing: true, ..Default::default() });
				let mut p = crate::paint_drawing(&doc, id, Id::NONE, 0.0, &crate::Canvas::new(w as usize, h as usize, Vec2::new(w, h) * 0.5, 1.0));
				p.px.iter_mut().for_each(|c| *c *= a);
				let name = if q.id().is_empty() { "Pattern" } else { q.id() };
				let id = self.doc.add(Image { name: name.into(), width: w as i32, height: h as i32, packed: true, pixels: Pixels::U8(Buf::from(p.rgba8())), ..Default::default() });
				self.patterns.insert(key, id);
				id
			}
		};
		let t = mat(q.transform());
		let at = |x: f32, y: f32| t.transform_point3(Vec3::new(x, y, 0.0)).truncate();
		Some(Paint { kind: PaintKind::Image, image: id, start: at(r.x(), r.bottom()), end: at(r.right(), r.bottom()), side: at(r.x(), r.y()) - at(r.x(), r.bottom()), relative: false, spread: Spread::Repeat, ..Default::default() })
	}
	fn image(&mut self, i: &usvg::Image, m: &Mat4, parent: &str, slot: &mut Option<usize>, depth: u32) {
		if !i.is_visible() {
			return;
		}
		let data = match i.kind() {
			usvg::ImageKind::SVG(t) => {
				let old = std::mem::replace(&mut self.inner, true);
				self.group(t.root(), *m, parent, slot, depth + 1);
				self.inner = old;
				return;
			}
			usvg::ImageKind::JPEG(d) | usvg::ImageKind::PNG(d) | usvg::ImageKind::GIF(d) | usvg::ImageKind::WEBP(d) => d,
		};
		let name = if i.id().is_empty() { "Image" } else { i.id() };
		let Some(image) = decode(name, data) else {
			self.lost.insert(format!("the picture '{name}'"));
			return;
		};
		let image = self.doc.add(image);
		let (w, h) = (i.size().width(), i.size().height());
		let mut s = Stroke { name: name.into(), fill: true, stroke: false, fill_color: Vec4::ONE, ..Default::default() };
		geo::set_paths(&mut s, &[rect(0.0, 0.0, w, h)]);
		s.fill_paint = Paint { kind: PaintKind::Image, image, start: Vec2::new(0.0, h), end: Vec2::new(w, h), side: Vec2::new(0.0, -h), relative: false, ..Default::default() };
		eval::transform(&mut s, m);
		self.put(s, parent, slot);
	}
	/// Texts that need nothing our texts do not have.
	fn text(&mut self, t: &usvg::Text, m: &Mat4) -> Option<Vec<Stroke>> {
		let (x, y) = (m.x_axis.truncate(), m.y_axis.truncate());
		let k = x.length();
		if t.dx().iter().chain(t.dy()).chain(t.rotate()).any(|v| *v != 0.0) || t.writing_mode() != usvg::WritingMode::LeftToRight || (y.length() - k).abs() > k * 0.01 || x.dot(y).abs() > k * k * 0.01 {
			return None;
		}
		let mut out = Vec::new();
		for c in t.chunks() {
			if !matches!(c.text_flow(), usvg::TextFlow::Linear) || (!out.is_empty() && (c.x().is_none() || c.y().is_none())) {
				return None;
			}
			let first = c.spans().iter().find(|s| s.is_visible())?;
			let size = first.font_size().get();
			let letters = |byte: usize| unicode_segmentation::UnicodeSegmentation::graphemes(&c.text()[..byte], true).count() as i64;
			let mut styles = Vec::new();
			for s in c.spans() {
				if !s.is_visible() || s.text_length().is_some() || s.baseline_shift().iter().any(|b| !matches!(b, usvg::BaselineShift::Baseline)) || s.dominant_baseline() != usvg::DominantBaseline::Auto || s.word_spacing() != 0.0 {
					return None;
				}
				let mut p = std::collections::BTreeMap::new();
				let mut set = |k: &str, v: Value| { p.insert(k.to_string(), v); };
				let (f, g) = (s.font(), first.font());
				if families(f) != families(g) {
					set("font", families(f).into());
				}
				if f.weight() != g.weight() {
					set("weight", (f.weight() as i64).into());
				}
				if f.style() != g.style() {
					set("italic", (f.style() != usvg::FontStyle::Normal).into());
				}
				if s.font_size().get() != size {
					set("size", ((s.font_size().get() / size) as f64).into());
				}
				match (s.fill().map(usvg::Fill::paint), first.fill().map(usvg::Fill::paint)) {
					(a, b) if a == b => {}
					(Some(usvg::Paint::Color(c)), _) => set("color", Value::Vec4(color(*c, s.fill().unwrap().opacity().get()))),
					_ => return None,
				}
				if s.decoration().underline().is_some() {
					set("underline", true.into());
				}
				if s.decoration().line_through().is_some() {
					set("strike", true.into());
				}
				if !p.is_empty() {
					p.insert("from".into(), letters(s.start()).into());
					p.insert("to".into(), letters(s.end()).into());
					styles.push(Value::Map(p));
				}
			}
			let at = m.transform_point3(Vec3::new(c.x().unwrap_or(0.0), c.y().unwrap_or(0.0), 0.0));
			let mut s = Stroke { name: c.text().chars().take(24).collect(), kind: "text".into(), location: at, rotation: x.y.atan2(x.x), stroke: false, ..Default::default() };
			let align = match c.anchor() {
				usvg::TextAnchor::Start => "left",
				usvg::TextAnchor::Middle => "center",
				usvg::TextAnchor::End => "right",
			};
			let f = first.font();
			// braces are for live numbers in our texts
			let text = c.text().replace('{', "{{").replace('}', "}}");
			let set: [(&str, Value); 9] = [
				("text", text.into()),
				("font", families(f).into()),
				("size", ((size * k) as f64).into()),
				("weight", (f.weight() as i64).into()),
				("italic", (f.style() != usvg::FontStyle::Normal).into()),
				("tracking", ((first.letter_spacing() / size * 1000.0) as f64).into()),
				("align", align.into()),
				("styles", Value::List(styles)),
				("kerning", first.apply_kerning().into()),
			];
			s.params = set.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
			// gradients are given in the file's pixels, the text stands at its own origin
			let own = eval::placement(&s).inverse() * *m;
			let mut look = Stroke::default();
			if let Some(f) = first.fill() {
				look.fill = true;
				(look.fill_color, look.fill_paint) = self.paint(f.paint(), f.opacity().get());
			}
			look.stroke = false;
			if let Some(k) = first.stroke() {
				look.stroke = true;
				(look.stroke_color, look.stroke_paint) = self.paint(k.paint(), k.opacity().get());
				look.width = k.width().get();
			}
			eval::transform(&mut look, &own);
			(s.fill, s.fill_color, s.fill_paint, s.stroke, s.stroke_color, s.stroke_paint, s.width) = (look.fill, look.fill_color, look.fill_paint, look.stroke, look.stroke_color, look.stroke_paint, look.width);
			out.push(s);
		}
		(!out.is_empty()).then_some(out)
	}
	/// Blurs and drop shadows in the ways design programs write them.
	fn filter(&mut self, f: &usvg::filter::Filter, k: f32, out: &mut Vec<Modifier>) {
		use usvg::filtra_types::{ColorMatrix, Input, Primitive as P};
		let mut add = |kind: &str, set: &[(&str, f64)], color: Option<Vec4>| {
			let mut params: PropMap = set.iter().map(|(k, v)| (k.to_string(), Value::Float(*v))).collect();
			if let Some(c) = color {
				params.insert("color".into(), Value::Vec4(c));
			}
			let label = defs::def(DefKind::Effect, kind).map_or(kind.to_string(), |d| d.label.clone());
			out.push(Modifier { name: crate::commands::unique(&label, out.iter().map(|m| m.name.as_str())), kind: kind.into(), params, ..Default::default() });
		};
		let n = f.nodes();
		let v = |x: f32| (x * k) as f64;
		if let [one] = n
			&& let P::GaussianBlur(b) = &one.primitive
		{
			return add("blur", &[("size", v(b.std_dev_x)), ("size_y", v(b.std_dev_y))], None);
		}
		let mut found = false;
		let (mut x, mut y, mut blur, mut tint, mut from_alpha) = (0.0, 0.0, 0.0, Vec4::new(0.0, 0.0, 0.0, 1.0), false);
		for node in n {
			from_alpha |= node.inputs.contains(&Input::SourceAlpha);
			match &node.primitive {
				P::DropShadow(d) => {
					let c = [d.color.r, d.color.g, d.color.b].map(linear);
					add("shadow", &[("x", v(d.dx)), ("y", v(-d.dy)), ("size", v(d.std_dev_x))], Some(Vec4::new(c[0], c[1], c[2], d.opacity * d.color.a)));
					found = true;
				}
				P::Offset(o) => (x, y) = (o.dx, o.dy),
				P::GaussianBlur(b) => blur = b.std_dev_x,
				P::Flood(c) if c.opacity > 0.0 => tint = Vec4::new(linear(c.color.r), linear(c.color.g), linear(c.color.b), c.opacity),
				P::ColorMatrix(ColorMatrix::Matrix(a)) if a[18] <= 1.0 && a[..3] == [0.0; 3] => tint = Vec4::new(linear(a[4]), linear(a[9]), linear(a[14]), a[18]),
				_ => {}
			}
		}
		if !found && from_alpha && blur > 0.0 {
			add("shadow", &[("x", v(x)), ("y", v(-y)), ("size", v(blur))], Some(tint));
			found = true;
		}
		if !found && !n.is_empty() {
			self.lost.insert(format!("the filter '{}'", f.id()));
		}
	}
}
fn rect(x: f32, y: f32, w: f32, h: f32) -> Path {
	Path::new([(x, y), (x + w, y), (x + w, y + h), (x, y + h)].map(|p| Vec3::new(p.0, p.1, 0.0)), true)
}
