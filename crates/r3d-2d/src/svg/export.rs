//! Drawings as SVG files. What the format has no words for, soft and shaded lines above all, goes in as small pictures.
use crate::eval::{self, Ctx, Piece, Sheet};
use crate::geo::{self, Path};
use crate::raster::encode::drawn;
use crate::raster::ink::{self, Tone, srgb};
use crate::{Canvas, Picture, text};
use base64::Engine;
use r3d_core::glam::{Mat4, Vec2, Vec3, Vec4, Vec4Swizzles};
use r3d_core::*;
use std::collections::BTreeSet;
use std::fmt::Write;

#[derive(Clone, Debug)]
pub struct Export {
	pub time: f64,
	/// pixels per unit; None = 1 on drawings that are measured in pixels, else 100
	pub scale: Option<f32>,
	/// the whole canvas instead of the box round the artwork
	pub canvas: bool,
	/// space round the artwork in pixels
	pub margin: f32,
	/// texts as text, for programs that have the fonts; else as outlines
	pub live_text: bool,
	pub background: Option<Vec4>,
	/// object that shows the drawing: its modifiers count, and callouts look from it
	pub object: Id<Object>,
	/// for callouts
	pub view: Option<crate::raster::View>,
}
impl Default for Export {
	fn default() -> Self {
		Export { time: 1.0, scale: None, canvas: false, margin: 0.0, live_text: false, background: None, object: Id::NONE, view: None }
	}
}

/// The file, and what could only be written approximately or not at all.
pub fn export(doc: &Document, id: Id<Drawing>, o: &Export) -> Option<(String, Vec<String>)> {
	let d = doc.drawings.get(id)?;
	let world = r3d_eval::World::new(doc);
	let c = Ctx { object: o.object, world: Some(&world), view: o.view.as_ref(), ..Ctx::new(doc, d, o.time) };
	let k = o.scale.filter(|k| *k > 0.0).unwrap_or(if d.screen_space { 1.0 } else { 100.0 });
	let (lo, hi) = if o.canvas || d.screen_space {
		(-d.canvas * 0.5, d.canvas * 0.5)
	} else {
		let b = crate::paint::bounds(&c).map_or((Vec2::ZERO, Vec2::ONE), |b| (b.0.truncate(), b.1.truncate()));
		(b.0 - o.margin / k, b.1 + o.margin / k)
	};
	let size = ((hi - lo) * k).max(Vec2::splat(0.01));
	let f = Mat4::from_scale(Vec3::new(k, -k, 1.0)) * Mat4::from_translation(Vec3::new(-lo.x, -hi.y, 0.0));
	let mut w = Writer { c, f, size, o, out: String::new(), defs: String::new(), ids: 0, lost: BTreeSet::new() };
	for (i, l) in d.layers.iter().enumerate() {
		if l.parent.is_empty() || d.layer(&l.parent).is_none() {
			w.layer(i, Tone::default(), false, 0);
		}
	}
	let mut s = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{0}\" height=\"{1}\" viewBox=\"0 0 {0} {1}\">\n", number(size.x), number(size.y));
	if !w.defs.is_empty() {
		let _ = write!(s, "<defs>\n{}</defs>\n", w.defs);
	}
	if let Some(b) = o.background {
		let _ = writeln!(s, "<rect width=\"100%\" height=\"100%\" fill=\"{}\"{}/>", hex(b), alpha("fill-opacity", b.w));
	}
	s.push_str(&w.out);
	s.push_str("</svg>\n");
	Some((s, w.lost.into_iter().collect()))
}

/// Three places after the point, and nothing that is not needed.
pub(crate) fn number(v: f32) -> String {
	if !v.is_finite() {
		return "0".into();
	}
	let mut s = format!("{v:.3}");
	s.truncate(s.trim_end_matches('0').trim_end_matches('.').len());
	if s == "-0" { "0".into() } else { s }
}
pub(crate) fn hex(c: Vec4) -> String {
	let f = |x: f32| (srgb(x.clamp(0.0, 1.0)) * 255.0).round() as u8;
	format!("#{:02x}{:02x}{:02x}", f(c.x), f(c.y), f(c.z))
}
fn alpha(name: &str, a: f32) -> String {
	if a >= 1.0 { String::new() } else { format!(" {name}=\"{}\"", number(a.max(0.0))) }
}
fn escape(s: &str) -> String {
	s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}
pub(crate) fn png(w: usize, h: usize, rgba: &[u8]) -> Vec<u8> {
	let mut out = Vec::new();
	let mut e = png::Encoder::new(&mut out, w as u32, h as u32);
	e.set_color(png::ColorType::Rgba);
	e.set_depth(png::BitDepth::Eight);
	// writing to memory cannot fail with sizes that fit
	if let Ok(mut e) = e.write_header() {
		let _ = e.write_image_data(rgba);
	}
	out
}
fn uri(w: usize, h: usize, rgba: &[u8]) -> String {
	format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png(w, h, rgba)))
}
fn matrix(x: Vec2, y: Vec2, o: Vec2) -> String {
	let n = |v: f32| if v.abs() < 1e-7 { "0".to_string() } else { format!("{v}") };
	format!("matrix({} {} {} {} {} {})", n(x.x), n(x.y), n(y.x), n(y.y), number(o.x), number(o.y))
}
fn data(p: &[Path]) -> String {
	let mut s = String::new();
	let pt = |s: &mut String, v: Vec3| { let _ = write!(s, "{} {}", number(v.x), number(v.y)); };
	for p in p {
		let Some(first) = p.knots.first() else { continue };
		s.push('M');
		pt(&mut s, first.p);
		for i in 0..p.segs() {
			let (a, b) = p.seg(i);
			if a.r == a.p && b.l == b.p {
				if p.closed && i + 1 == p.segs() {
					continue;
				}
				s.push('L');
			} else {
				s.push('C');
				pt(&mut s, a.r);
				s.push(' ');
				pt(&mut s, b.l);
				s.push(' ');
			}
			pt(&mut s, b.p);
		}
		if p.closed {
			s.push('Z');
		}
	}
	s
}
/// The one value of a list, when it is the same everywhere.
fn even(v: &[f32]) -> Option<f32> {
	let Some(f) = v.first() else { return Some(1.0) };
	v.iter().all(|x| (x - f).abs() < 1e-3).then_some(*f)
}

struct Writer<'a> {
	c: Ctx<'a>,
	/// drawing to pixels of the file, y down
	f: Mat4,
	size: Vec2,
	o: &'a Export,
	out: String,
	defs: String,
	ids: usize,
	lost: BTreeSet<String>,
}
impl Writer<'_> {
	fn id(&mut self, what: &str) -> String {
		self.ids += 1;
		format!("{what}{}", self.ids)
	}
	fn lose(&mut self, s: impl Into<String>) {
		self.lost.insert(s.into());
	}
	fn layer(&mut self, i: usize, tone: Tone, masking: bool, depth: u32) {
		let d = self.c.drawing;
		let l = &d.layers[i];
		if depth > 32 || l.opacity <= 0.0 || (!masking && (l.mask_only || !(l.group && l.visible || eval::shows(d, l)))) {
			return;
		}
		let tone = if l.tint_factor > 0.0 { Tone { tint: l.tint, factor: l.tint_factor.min(1.0), ..tone } } else { tone };
		let before = std::mem::take(&mut self.out);
		if l.group {
			for j in 0..d.layers.len() {
				if d.layers[j].parent == l.name && j != i {
					self.layer(j, tone, masking, depth + 1);
				}
			}
		} else {
			let s = eval::sheet(&self.c, i);
			self.sheet(&s, &tone);
		}
		let body = std::mem::replace(&mut self.out, before);
		if body.is_empty() {
			return;
		}
		let mut a = format!("<g id=\"{}\"{}", escape(&l.name), alpha("opacity", l.opacity));
		let mut style = String::new();
		if l.blend != BlendMode::Normal && !masking {
			let b = l.blend.as_str().replace('_', "-");
			match l.blend {
				BlendMode::Add => style = "mix-blend-mode:plus-lighter".into(),
				BlendMode::Subtract => self.lose("the blend mode Subtract"),
				_ => style = format!("mix-blend-mode:{b}"),
			}
		}
		if !style.is_empty() {
			let _ = write!(a, " style=\"{style}\"");
		}
		let scale = geo::plane_scale(&(self.f * eval::layer_matrix(&self.c, l)));
		if let Some(f) = self.effects(&l.effects, scale) {
			let _ = write!(a, " filter=\"url(#{f})\"");
		}
		let masks: Vec<String> = l.masks.iter().filter_map(|n| d.layer_index(n)).filter(|j| *j != i && depth < 8).map(|j| self.mask(j, l.invert_mask, l.mask_luma, depth)).collect();
		let mut wrap = 0;
		for (n, m) in masks.iter().enumerate() {
			if n == 0 {
				let _ = write!(a, " mask=\"url(#{m})\"");
			} else {
				a = format!("<g mask=\"url(#{m})\">{a}");
				wrap += 1;
			}
		}
		let _ = write!(self.out, "{a}>\n{body}</g>{}\n", "</g>".repeat(wrap));
	}
	fn mask(&mut self, j: usize, invert: bool, luma: bool, depth: u32) -> String {
		let id = self.id("mask");
		let before = std::mem::take(&mut self.out);
		self.layer(j, Tone::default(), true, depth + 1);
		let mut body = std::mem::replace(&mut self.out, before);
		let (w, h) = (number(self.size.x), number(self.size.y));
		let mut alpha_type = !luma;
		if invert {
			let f = self.id("filter");
			let row = if luma { "-0.2126 -0.7152 -0.0722 0 1" } else { "0 0 0 -1 1" };
			let _ = writeln!(self.defs, "<filter id=\"{f}\" filterUnits=\"userSpaceOnUse\" x=\"0\" y=\"0\" width=\"{w}\" height=\"{h}\" color-interpolation-filters=\"sRGB\"><feColorMatrix values=\"0 0 0 0 1 0 0 0 0 1 0 0 0 0 1 {row}\"/></filter>");
			let black = if luma { format!("<rect width=\"{w}\" height=\"{h}\"/>") } else { String::new() };
			body = format!("<g filter=\"url(#{f})\">{black}{body}</g>");
			alpha_type = true;
		}
		let _ = writeln!(self.defs, "<mask id=\"{id}\" maskUnits=\"userSpaceOnUse\" x=\"0\" y=\"0\" width=\"{w}\" height=\"{h}\"{}>{body}</mask>", if alpha_type { " style=\"mask-type:alpha\"" } else { "" });
		id
	}
	/// Blur and shadow; the others have no counterpart that looks the same.
	fn effects(&mut self, list: &[Modifier], scale: f32) -> Option<String> {
		let mut body = String::new();
		let mut far = 0f32;
		for m in list.iter().filter(|m| m.show_render) {
			let Some(d) = defs::def(DefKind::Effect, &m.kind) else { continue };
			let f = |n: &str| d.get(&m.params, n).f32() * scale;
			let yes = |n: &str| d.get(&m.params, n).as_bool().unwrap_or(false);
			match m.kind.as_str() {
				"blur" => {
					let (x, y) = (f("size"), f("size_y"));
					let y = if y < 0.0 { x } else { y };
					far += x.max(y) * 3.0;
					let _ = write!(body, "<feGaussianBlur stdDeviation=\"{} {}\"/>", number(x), number(y));
				}
				"shadow" if !yes("inner") && !yes("only") => {
					let c = d.get(&m.params, "color").vec4();
					if f("spread") != 0.0 {
						self.lose("the spread of a shadow");
					}
					far += f("size") * 3.0 + f("x").abs().max(f("y").abs());
					let _ = write!(body, "<feDropShadow dx=\"{}\" dy=\"{}\" stdDeviation=\"{}\" flood-color=\"{}\" flood-opacity=\"{}\"/>", number(f("x")), number(-f("y")), number(f("size")), hex(c), number(c.w));
				}
				_ => self.lose(format!("the effect {}", d.label)),
			}
		}
		if body.is_empty() {
			return None;
		}
		let id = self.id("filter");
		let space = if self.c.drawing.screen_mixing { "sRGB" } else { "linearRGB" };
		let _ = writeln!(self.defs, "<filter id=\"{id}\" filterUnits=\"userSpaceOnUse\" x=\"{0}\" y=\"{0}\" width=\"{1}\" height=\"{2}\" color-interpolation-filters=\"{space}\">{body}</filter>", number(-far), number(self.size.x + far * 2.0), number(self.size.y + far * 2.0));
		Some(id)
	}
	fn sheet(&mut self, s: &Sheet, tone: &Tone) {
		let l = &self.c.drawing.layers[s.layer];
		let live = if self.o.live_text && l.modifiers.is_empty() { eval::strokes_at(l, crate::modify::time(&self.c, l)) } else { Default::default() };
		let mut written = None;
		for p in &s.pieces {
			if written == Some(p.from) {
				continue;
			}
			if let Some(t) = live.get(p.from as usize).filter(|t| t.kind == "text" && t.modifiers.is_empty())
				&& self.text(t, &(self.f * s.m), tone)
			{
				written = Some(p.from);
				continue;
			}
			self.piece(p, s.m, tone);
		}
	}
	fn piece(&mut self, p: &Piece, m: Mat4, tone: &Tone) {
		let mut s = p.s.clone();
		eval::absolute(&mut s);
		for q in [&mut s.fill_paint, &mut s.stroke_paint] {
			// the file's y axis points down: the third handle has to be told
			if q.kind == PaintKind::Image && q.side == Vec2::ZERO {
				let k = ink::picture(self.c.doc, q.image).map_or(1.0, |i| { let (w, h) = i.size(); h as f32 / w.max(1) as f32 });
				q.side = (q.end - q.start).perp() * k;
			}
		}
		eval::transform(&mut s, &(self.f * m * p.m));
		let line = s.stroke && s.width > 0.0 && s.stroke_color.w > 0.0 || s.stroke && s.stroke_paint.kind != PaintKind::Solid;
		let soft = line && (s.hardness < 0.999 || even(&s.opacity).is_none() || (!s.colors.is_empty() && s.stroke_paint.kind == PaintKind::Solid));
		let conic = |p: &Paint| p.kind == PaintKind::Conic;
		if soft || (s.fill && conic(&s.fill_paint)) || (line && conic(&s.stroke_paint)) || p.blur > 0.0 {
			self.lose("soft, shaded and conic parts, which became pictures");
			return self.picture(s, p.blur * geo::plane_scale(&(self.f * m)), tone);
		}
		let a = s.alpha.clamp(0.0, 1.0);
		let trimmed = s.trim_start > 0.0 || s.trim_end < 1.0 || s.trim_offset != 0.0;
		let width = even(&s.pressure);
		// one element when fill and line share an outline
		let whole = line && width.is_some() && !trimmed;
		let look = |w: &mut Self, s: &Stroke| {
			let (paint, op) = w.paint(&s.stroke_paint, s.stroke_color, tone);
			let mut t = format!(" stroke=\"{paint}\"{} stroke-width=\"{}\"", alpha("stroke-opacity", op * a * even(&s.opacity).unwrap_or(1.0)), number(s.width * width.unwrap_or(1.0)));
			match s.cap {
				CapStyle::Round => t += " stroke-linecap=\"round\"",
				CapStyle::Square => t += " stroke-linecap=\"square\"",
				CapStyle::Butt => {}
			}
			match s.join {
				JoinStyle::Round => t += " stroke-linejoin=\"round\"",
				JoinStyle::Bevel => t += " stroke-linejoin=\"bevel\"",
				JoinStyle::Miter => { let _ = write!(t, " stroke-miterlimit=\"{}\"", number(s.miter_limit)); }
			}
			if s.dash.iter().sum::<f32>() > 1e-9 {
				let _ = write!(t, " stroke-dasharray=\"{}\"", s.dash.iter().map(|d| number(*d)).collect::<Vec<_>>().join(" "));
				if s.dash_offset != 0.0 {
					let _ = write!(t, " stroke-dashoffset=\"{}\"", number(s.dash_offset));
				}
			}
			t
		};
		let name = if s.name.is_empty() { String::new() } else { format!(" id=\"{}\"", escape(&s.name)) };
		if s.fill || whole {
			let d = data(&geo::paths(&s));
			let mut e = format!("<path{name} d=\"{d}\"");
			if s.fill {
				let (paint, op) = self.paint(&s.fill_paint, s.fill_color, tone);
				let _ = write!(e, " fill=\"{paint}\"{}", alpha("fill-opacity", op * a));
				if s.fill_rule == FillRule::EvenOdd {
					e += " fill-rule=\"evenodd\"";
				}
			} else {
				e += " fill=\"none\"";
			}
			if whole {
				e += &look(self, &s);
			}
			let _ = writeln!(self.out, "{e}/>");
		}
		if !line || whole {
			return;
		}
		let tol = 0.02;
		if width.is_some() {
			// what trimming leaves
			let mut parts: Vec<Path> = Vec::new();
			let bare = Stroke { dash: Vec::new(), ..s.clone() };
			geo::each_line(&s, tol, &mut |l| drawn(&bare, l, &mut |l, _| parts.push(Path::new(geo::simplify(l.p, &[], tol).into_iter().map(|i| l.p[i]), l.closed))));
			let e = format!("<path{} d=\"{}\" fill=\"none\"{}/>", if s.fill { "" } else { &name }, data(&parts), look(self, &s));
			let _ = writeln!(self.out, "{e}");
			return;
		}
		// a line of varying width is an area
		let area = crate::boolean::line_area(&s, tol);
		let (paint, op) = self.paint(&s.stroke_paint, s.stroke_color, tone);
		let _ = writeln!(self.out, "<path{} d=\"{}\" fill=\"{paint}\"{}/>", if s.fill { "" } else { &name }, data(&crate::boolean::to_paths(&area, 0.0, tol * 2.0)), alpha("fill-opacity", op * a * even(&s.opacity).unwrap_or(1.0)));
	}
	/// Something painted at twice the size of the file.
	fn picture(&mut self, mut s: Stroke, blur: f32, tone: &Tone) {
		let Some((a, b)) = geo::bounds(&s) else { return };
		let r = s.pressure.iter().fold(1f32, |a, b| a.max(*b)) * s.width * s.miter_limit.max(1.5) * 0.5 + 1.0 + blur * 3.0;
		let lo = (a.truncate() - r).max(Vec2::splat(-self.size.max_element())).floor();
		let hi = (b.truncate() + r).min(self.size * 2.0).ceil();
		let k = (4096.0 / (hi - lo).max_element()).min(2.0);
		let n = ((hi - lo) * k).round();
		if n.min_element() < 1.0 {
			return;
		}
		eval::transform(&mut s, &(Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0))));
		let mut doc = Document::new();
		doc.images = self.c.doc.images.clone();
		let effects = if blur > 0.0 { vec![Modifier { kind: "blur".into(), params: PropMap::from([("size".to_string(), Value::Float(blur as f64))]), ..Default::default() }] } else { Vec::new() };
		let l = DrawingLayer { tint: tone.tint, tint_factor: tone.factor, effects, frames: vec![DrawingFrame { strokes: vec![s].into(), ..Default::default() }], ..Default::default() };
		let id = doc.add(Drawing { layers: vec![l], ..Default::default() });
		let mid = (lo + hi) * 0.5;
		let p: Picture = crate::paint_drawing(&doc, id, Id::NONE, 0.0, &Canvas::new(n.x as usize, n.y as usize, Vec2::new(mid.x, -mid.y), k));
		let _ = writeln!(self.out, "<image x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" preserveAspectRatio=\"none\" href=\"{}\"/>", number(lo.x), number(lo.y), number(hi.x - lo.x), number(hi.y - lo.y), uri(p.width, p.height, &p.rgba8()));
	}
	/// A colour or a reference to a gradient, and the opacity.
	fn paint(&mut self, p: &Paint, c: Vec4, tone: &Tone) -> (String, f32) {
		// strokes keep their colours in light, tints are laid on before
		let toned = |c: Vec4| { let v = Tone { encoded: false, ..*tone }.apply(c); if v.w > 0.0 { (v.xyz() / v.w).extend(v.w) } else { v } };
		if p.kind == PaintKind::Solid || (p.kind != PaintKind::Image && p.stops.is_empty()) {
			let c = toned(c);
			return (hex(c), c.w);
		}
		let x = p.end - p.start;
		let y = if p.side == Vec2::ZERO { x.perp() } else { p.side };
		if p.kind == PaintKind::Image {
			let Some(i) = self.c.doc.images.get(p.image).and_then(ink::load) else {
				let c = toned(c);
				return (hex(c), c.w);
			};
			if p.spread == Spread::Reflect {
				self.lose("mirrored repeats of a picture");
			}
			let id = self.id("image");
			let mut pic = Picture::new(i.0, i.1);
			pic.px = i.2.iter().map(|c| (c.xyz() * c.w).extend(c.w)).collect();
			// a picture that does not repeat gets empty space round it
			let (at, tile) = if p.spread == Spread::Pad { (-1, 3) } else { (0, 1) };
			let _ = writeln!(self.defs, "<pattern id=\"{id}\" patternUnits=\"userSpaceOnUse\" x=\"{at}\" y=\"{at}\" width=\"{tile}\" height=\"{tile}\" patternTransform=\"{}\"><image width=\"1\" height=\"1\" preserveAspectRatio=\"none\" href=\"{}\"/></pattern>", matrix(x, -y, p.start + y), uri(i.0, i.1, &pic.rgba8()));
			return (format!("url(#{id})"), 1.0);
		}
		let id = self.id("gradient");
		let mut stops: Vec<GradientStop> = p.stops.clone();
		stops.sort_by(|a, b| a.position.total_cmp(&b.position));
		if p.mix != ColorMix::Srgb {
			// the format mixes sRGB numbers: points in between keep the look
			let ramp = ink::ramp(&stops, p.mix, &Tone::default());
			let mut v = Vec::new();
			for w in stops.windows(2) {
				v.push(w[0].clone());
				let same = w[0].color.abs_diff_eq(w[1].color, 1e-4);
				for i in 1..if same { 1 } else { 8 } {
					let t = w[0].position + (w[1].position - w[0].position) * i as f32 / 8.0;
					let c = ramp[((t.clamp(0.0, 1.0) * (ramp.len() - 1) as f32) as usize).min(ramp.len() - 1)];
					v.push(GradientStop { position: t, color: if c.w > 0.0 { (c.xyz() / c.w).extend(c.w) } else { c } });
				}
			}
			v.extend(stops.last().cloned());
			stops = v;
		}
		let list: String = stops.iter().map(|s| { let c = toned(s.color); format!("<stop offset=\"{}\" stop-color=\"{}\"{}/>", number(s.position), hex(c), alpha("stop-opacity", c.w)) }).collect();
		let spread = match p.spread {
			Spread::Pad => "",
			Spread::Repeat => " spreadMethod=\"repeat\"",
			Spread::Reflect => " spreadMethod=\"reflect\"",
		};
		let t = matrix(x, y, p.start);
		let _ = if p.kind == PaintKind::Linear {
			writeln!(self.defs, "<linearGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" x1=\"0\" y1=\"0\" x2=\"1\" y2=\"0\" gradientTransform=\"{t}\"{spread}>{list}</linearGradient>")
		} else {
			writeln!(self.defs, "<radialGradient id=\"{id}\" gradientUnits=\"userSpaceOnUse\" cx=\"0\" cy=\"0\" r=\"1\" fx=\"{}\" fy=\"{}\" gradientTransform=\"{t}\"{spread}>{list}</radialGradient>", number(p.focus.x), number(p.focus.y))
		};
		(format!("url(#{id})"), 1.0)
	}
	/// A text as text. False when it does things SVG cannot.
	fn text(&mut self, s: &Stroke, m: &Mat4, tone: &Tone) -> bool {
		let r = text::Read(&s.params);
		if r.bare() && s.stroke_paint.kind == PaintKind::Solid && s.fill_paint.kind == PaintKind::Solid {
			let Some(b) = text::block(self.c.doc, &s.params, self.c.time, self.c.fps()) else { return false };
			let m = *m * eval::placement(s) * Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));
			let (x, y, o) = (m.x_axis.truncate().truncate(), m.y_axis.truncate().truncate(), m.w_axis.truncate().truncate());
			let k = x.length();
			let flat = x.y.abs() < 1e-5 * k && (y - Vec2::new(0.0, k)).length() < 1e-4 * k;
			let (k, o, t) = if flat { (k, o, String::new()) } else { (1.0, Vec2::ZERO, format!(" transform=\"{}\"", matrix(x, y, o))) };
			let a = s.alpha.clamp(0.0, 1.0);
			let base = &b.styles[0];
			let (fill, op) = if s.fill { self.paint(&s.fill_paint, s.fill_color, tone) } else { ("none".into(), 1.0) };
			let family = |s: &text::layout::Style| escape(if s.wish.family.is_empty() { &s.face.family } else { &s.wish.family });
			let mut e = format!("<text font-family=\"{}\" font-size=\"{}\" font-weight=\"{}\"{}{} fill=\"{fill}\"{} xml:space=\"preserve\"{t}", family(base), number(base.size * k), base.wish.weight, if base.wish.italic { " font-style=\"italic\"" } else { "" }, if base.tracking != 0.0 { format!(" letter-spacing=\"{}\"", number(base.tracking * base.size * k)) } else { String::new() }, alpha("fill-opacity", op * a));
			if s.stroke && s.width > 0.0 {
				let (c, op) = self.paint(&s.stroke_paint, s.stroke_color, tone);
				let _ = write!(e, " stroke=\"{c}\"{} stroke-width=\"{}\"", alpha("stroke-opacity", op * a), number(s.width * k));
			}
			let anchor = match r.align().as_str() {
				"center" => "middle",
				"right" => "end",
				_ => "start",
			};
			if anchor != "start" {
				let _ = write!(e, " text-anchor=\"{anchor}\"");
			}
			e.push('>');
			for row in &b.layout.rows {
				let x = match anchor {
					"middle" => (row.left + row.right) * 0.5,
					"end" => row.right,
					_ => row.left,
				};
				let _ = write!(e, "<tspan x=\"{}\" y=\"{}\">", number(o.x + x * k), number(o.y - row.base * k));
				let mut at: Vec<(usize, usize)> = b.layout.glyphs.iter().filter(|g| row.bytes.contains(&g.byte)).map(|g| (g.byte, g.style)).collect();
				at.sort_unstable();
				at.dedup_by_key(|x| x.1);
				let line = b.text[row.bytes.clone()].trim_end_matches('\n');
				let end = row.bytes.start + line.len();
				if at.is_empty() {
					e.push_str(&escape(line));
				}
				for (i, (from, style)) in at.iter().enumerate() {
					let from = if i == 0 { row.bytes.start } else { *from };
					let to = at.get(i + 1).map_or(end, |n| n.0).clamp(from, end.max(from));
					let (st, part) = (&b.styles[*style], escape(&b.text[from..to]));
					let mut l = String::new();
					if st.wish.weight != base.wish.weight {
						let _ = write!(l, " font-weight=\"{}\"", st.wish.weight);
					}
					if st.wish.italic != base.wish.italic {
						let _ = write!(l, " font-style=\"{}\"", if st.wish.italic { "italic" } else { "normal" });
					}
					if st.size != base.size {
						let _ = write!(l, " font-size=\"{}\"", number(st.size * k));
					}
					if family(st) != family(base) {
						let _ = write!(l, " font-family=\"{}\"", family(st));
					}
					if let Some(c) = st.color {
						let _ = write!(l, " fill=\"{}\"{}", hex(c), alpha("fill-opacity", c.w * a));
					}
					match (st.underline, st.strike) {
						(true, true) => l += " text-decoration=\"underline line-through\"",
						(true, _) => l += " text-decoration=\"underline\"",
						(_, true) => l += " text-decoration=\"line-through\"",
						_ => {}
					}
					let _ = if l.is_empty() { write!(e, "{part}") } else { write!(e, "<tspan{l}>{part}</tspan>") };
				}
				e.push_str("</tspan>");
			}
			let _ = writeln!(self.out, "{e}</text>");
			return true;
		}
		false
	}
}
