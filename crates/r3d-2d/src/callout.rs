//! Labels locked to things in 3D: callouts with leader lines, dimensions, angles, highlights, numbers. They are live
//! shapes that look up their place through the camera at every frame. Made for drawings that lie on the screen
//! (`screen_space`), where sizes are pixels of the canvas; on other drawings they stay in the space of the drawing.
use crate::eval::{Ctx, Part, Piece, layer_matrix};
use crate::geo::{self, Path};
use crate::shape::{Get, HEADS, Make, ellipse, round_rect, with_heads};
use crate::text;
use crate::tween::curve;
use r3d_core::defs::{Def, PropDef};
use r3d_core::glam::{Mat4, Vec2, Vec3, Vec4};
use r3d_core::value::DataKind;
use r3d_core::{Armature, DrawingLayer, Id, Mesh, Object, PropMap, Stroke, Value};
use std::sync::LazyLock;

static DEFS: LazyLock<Vec<Def>> = LazyLock::new(definitions);
fn get<'a>(kind: &str, s: &'a Stroke) -> Get<'a> {
	Get { def: DEFS.iter().find(|d| d.id == kind).unwrap(), p: &s.params }
}
pub fn table() -> Vec<(Def, Make)> {
	let make = |id: &str| match id {
		"callout" => callout,
		"dimension" => dimension,
		"angle" => angle,
		"highlight" => highlight,
		_ => badge,
	};
	definitions().into_iter().map(|d| { let m = make(&d.id); (d, Make::Pieces(m)) }).collect()
}

fn definitions() -> Vec<Def> {
	let p = |n: &str, v: Value, d: &str| PropDef::new(n, v).desc(d);
	let target = |pre: &str, what: &str| {
		let n = |s: &str| format!("{pre}{s}");
		vec![
			PropDef::reference(&n("object"), DataKind::Object).desc(&format!("{what} is on this object; none = a place in the world")),
			p(&n("bone"), "".into(), "On this bone of an armature"),
			p(&n("vertex"), (-1).into(), "On this vertex of a mesh, -1 = none").min(-1.0),
			p(&n("point"), Vec3::ZERO.into(), "Place in the space of the object or bone").unit("length"),
		]
	};
	let words = |text: &str, size: f64| {
		vec![
			p("text", text.into(), "Text of the label; live numbers in braces"),
			p("font", "".into(), "Font family"),
			p("size", size.into(), "Size of the letters").min(0.0),
			p("weight", 600.into(), "Weight of the letters").range(1.0, 1000.0),
			p("styles", Value::List(Vec::new()), "Looks of parts of the text, as for texts"),
		]
	};
	let shown = || {
		vec![
			p("progress", 1.0.into(), "Write-on: 0 = nothing yet, 1 = complete").range(0.0, 1.0),
			PropDef::choice("style", &["draw", "type", "pop", "fade"]).desc("How it appears"),
			p("hidden", 0.15.into(), "Opacity while the point is hidden behind something").range(0.0, 1.0),
		]
	};
	let marker = PropDef::choice("marker", &["dot", "ring", "target", "cross", "number", "none"]).desc("What marks the point");
	vec![
		Def::new("callout", "Callout", "callout").desc("Label with a leader line to a point in 3D. Line colour for the line and marker, fill colour for the text").props(
			target("", "The point")
				.into_iter()
				.chain([p("offset", Vec2::new(90.0, 70.0).into(), "From the point to the label"), PropDef::choice("leader", &["elbow", "straight", "curve", "none"]).desc("Form of the line"), p("shelf", 28.0.into(), "Level part of an elbow").min(0.0), marker, p("marker_size", 14.0.into(), "Size of the marker").min(0.0), p("number", "1".into(), "Text inside a number marker"), PropDef::choice("tip", &["none", "triangle", "open", "barbed", "circle", "ring", "square", "diamond", "bar"]).desc("Arrow head at the point")])
				.chain(words("Label", 30.0))
				.chain([PropDef::choice("box", &["none", "fill", "outline", "underline", "side"]).desc("Panel of the label"), PropDef::color("box_color", Vec4::new(0.02, 0.025, 0.035, 0.85)).desc("Colour of the panel"), p("padding", Vec2::new(16.0, 10.0).into(), "Space round the text"), p("radius", 8.0.into(), "Corner radius of the panel").min(0.0)])
				.chain(shown())
				.chain([p("full_size_at", 0.0.into(), "Distance from the camera at which it has its full size; it gets smaller farther away. 0 = always the same").unit("length").min(0.0), p("keep_inside", 0.0.into(), "Keep the label this far inside the picture, 0 = off").min(0.0)]),
		),
		Def::new("dimension", "Dimension", "callout").desc("Distance between two points with a live number").props(
			target("a_", "The first point")
				.into_iter()
				.chain(target("b_", "The second point"))
				.chain([p("offset", 40.0.into(), "Shift of the line to the side"), p("extension", true.into(), "Thin lines from the points to the dimension line"), PropDef::choice("ends", HEADS).desc("Form of the ends"), PropDef::choice("label", &["above", "inside", "level"]).desc("Number above the line, in a gap of it, or level in a gap"), p("factor", 1.0.into(), "Multiplies the length, to show other units")])
				.chain(words("{length:.2} m", 28.0))
				.chain(shown()),
		),
		Def::new("angle", "Angle", "callout").desc("Angle between two directions from a corner, with a live number").props(
			target("a_", "The end of the first side")
				.into_iter()
				.chain(target("corner_", "The corner"))
				.chain(target("b_", "The end of the second side"))
				.chain([p("arc", 0.4.into(), "Radius of the arc in the scene").unit("length").min(0.0), p("sides", true.into(), "Draw the two sides too"), PropDef::choice("ends", &["none", "triangle", "open", "bar"]).desc("Form of the ends of the arc")])
				.chain(words("{angle:.0}\u{b0}", 28.0))
				.chain(shown()),
		),
		Def::new("highlight", "Highlight", "callout").desc("Ring, frame or line round a thing in the scene").props(
			target("", "What is highlighted")
				.into_iter()
				.chain([PropDef::choice("form", &["ellipse", "circle", "rectangle", "corners", "underline"]).desc("What is drawn round it"), p("margin", 24.0.into(), "Space between the thing and the line"), p("radius", 14.0.into(), "Corner radius of a frame").min(0.0), p("extent", 80.0.into(), "Size for single points").min(0.0), p("pulse", 0.0.into(), "Pulses per second"), p("rough", 0.0.into(), "Drawn by hand: how far it strays").min(0.0)])
				.chain(shown()),
		),
		Def::new("badge", "Number Badge", "callout").desc("Number in a disc at a point in 3D. Line colour for the disc, fill colour for the number").props(
			target("", "The point").into_iter().chain([p("offset", Vec2::ZERO.into(), "Shift from the point"), p("diameter", 46.0.into(), "Size of the disc").min(0.0)]).chain(words("1", 26.0)).chain(shown()),
		),
	]
}

/// World place of a target given by the settings `object`, `bone`, `vertex`, `point` with a prefix.
pub fn place(c: &Ctx, g: &Get, pre: &str) -> Option<Vec3> {
	let n = |s: &str| format!("{pre}{s}");
	let p = g.v3(&n("point"));
	let Some(o) = g.v(&n("object")).as_ref().and_then(|r| r.id::<Object>()) else { return Some(p) };
	let x = c.doc.objects.get(o)?;
	let m = c.matrix(o);
	let bone = g.s(&n("bone"));
	if !bone.is_empty() {
		let a = c.doc.armatures.get(x.data_id::<Armature>()?)?;
		return Some(m.transform_point3(crate::rig::bone_change(c, o, &bone)?.transform_point3(a.bone(&bone)?.rest().transform_point3(p))));
	}
	let v = g.i(&n("vertex"));
	if v >= 0 {
		let q = *c.doc.meshes.get(x.data_id::<Mesh>()?)?.positions.get(v as usize)?;
		return Some(m.transform_point3(q + p));
	}
	Some(m.transform_point3(p))
}
/// A place in the scene as the layer sees it, and how well it can be seen. None behind the camera.
pub fn spot(c: &Ctx, l: &DrawingLayer, w: Vec3) -> Option<(Vec3, f32)> {
	let inner = layer_matrix(c, l).inverse();
	let seen = c.sees.map_or(1.0, |f| f(w)).clamp(0.0, 1.0);
	if !c.drawing.screen_space {
		let here = if c.object == Id::NONE { Mat4::IDENTITY } else { c.matrix(c.object) };
		return Some(((here * Mat4::IDENTITY).inverse().transform_point3(w), seen)).map(|p| (inner.transform_point3(p.0), p.1));
	}
	let v = c.view?;
	let q = v.pixel(w)?;
	let k = c.drawing.canvas.y.max(1.0) / v.height as f32;
	let p = Vec3::new((q.x - v.width as f32 * 0.5) * k, (v.height as f32 * 0.5 - q.y) * k, 0.0);
	Some((inner.transform_point3(p), seen))
}
/// Half the size of the picture in units of the drawing.
fn half(c: &Ctx) -> Vec2 {
	let h = c.drawing.canvas.y * 0.5;
	Vec2::new(c.view.map_or(c.drawing.canvas.x * 0.5, |v| h * v.width as f32 / v.height.max(1) as f32), h)
}

/// Progress of a part that lasts from `a` to `b` of the whole.
fn part(t: f32, a: f32, b: f32) -> f32 {
	((t - a) / (b - a)).clamp(0.0, 1.0)
}
/// Collects pieces round a point of the layer.
struct Desk<'a> {
	c: &'a Ctx<'a>,
	l: &'a DrawingLayer,
	/// colours, width and dashes of the stroke
	s: &'a Stroke,
	base: Mat4,
	from: u32,
	out: Vec<Piece>,
}
impl Desk<'_> {
	fn blank(&self) -> Stroke {
		Stroke { kind: String::new(), params: PropMap::new(), modifiers: Vec::new(), fill: false, stroke: false, location: Vec3::ZERO, rotation: 0.0, scale: Vec2::ONE, pivot: Vec3::ZERO, trim_start: 0.0, trim_end: 1.0, trim_offset: 0.0, points: Default::default(), handles: Default::default(), contours: Default::default(), pressure: Default::default(), ..self.s.clone() }
	}
	fn add(&mut self, s: Stroke, m: Mat4) {
		self.out.push(Piece { s, m: self.base * m, blur: 0.0, part: Part::default(), from: self.from });
	}
	fn line(&mut self, p: Path, trim: f32, m: Mat4) {
		if trim <= 0.0 {
			return;
		}
		let mut s = Stroke { stroke: true, trim_end: trim, ..self.blank() };
		geo::set_paths(&mut s, &[p]);
		self.add(s, m);
	}
	fn area(&mut self, p: Vec<Path>, color: Vec4, m: Mat4) {
		let mut s = Stroke { fill: true, fill_color: color, fill_paint: Default::default(), ..self.blank() };
		geo::set_paths(&mut s, &p);
		self.add(s, m);
	}
	/// Text at a place; gives the box it takes, without anything drawn when `on` is 0.
	fn text(&mut self, set: PropMap, m: Mat4, color: Vec4, on: f32) -> (Vec2, Vec2) {
		let b = text::measure(self.c.doc, &set, self.c.time, self.c.fps());
		if on > 0.0 {
			let s = Stroke { kind: "text".into(), params: set, fill: true, fill_color: color, ..Stroke { stroke: false, fill_paint: self.s.fill_paint.clone(), ..self.blank() } };
			let n = self.out.len();
			self.out.extend(text::expand(self.c, self.l, &s, self.from));
			for p in &mut self.out[n..] {
				p.m = self.base * m * p.m;
				p.part.word_anchor = (self.base * m).transform_point3(p.part.word_anchor);
				p.part.line_anchor = (self.base * m).transform_point3(p.part.line_anchor);
				p.s.alpha *= on;
			}
		}
		b
	}
	fn finish(mut self, alpha: f32) -> Vec<Piece> {
		if alpha < 1.0 {
			self.out.iter_mut().for_each(|p| p.s.alpha *= alpha);
		}
		self.out
	}
}
fn words(g: &Get, more: &[(&str, Value)]) -> PropMap {
	let mut m: PropMap = ["text", "font", "size", "weight", "styles"].iter().map(|k| (k.to_string(), g.v(k))).collect();
	m.extend(more.iter().map(|(k, v)| (k.to_string(), v.clone())));
	m
}
fn at(p: Vec2) -> Mat4 {
	Mat4::from_translation(p.extend(0.0))
}

/// Box of the label of a callout relative to its point, for placing several without overlaps.
pub fn label_box(c: &Ctx, s: &Stroke, offset: Vec2) -> (Vec2, Vec2) {
	let g = get("callout", s);
	let (lo, hi) = text::measure(c.doc, &words(&g, &[("valign", "middle".into())]), c.time, c.fps());
	let pad = if g.s("box") == "none" { Vec2::new(8.0, 4.0) } else { g.v2("padding") };
	let size = hi - lo + pad * 2.0;
	let x = if offset.x >= 0.0 { 0.0 } else { -size.x };
	let y = if g.s("box") == "underline" { 0.0 } else { -size.y * 0.5 };
	(offset + Vec2::new(x, y), offset + Vec2::new(x, y) + size)
}

fn callout(c: &Ctx, l: &DrawingLayer, s: &Stroke, from: u32) -> Vec<Piece> {
	let g = get("callout", s);
	let own = crate::eval::placement(s);
	let (p, seen, world) = match place(c, &g, "") {
		Some(w) if c.view.is_some() || !c.drawing.screen_space => match spot(c, l, w) {
			Some((p, seen)) => (p, seen, Some(w)),
			None => return Vec::new(),
		},
		// on the bare canvas it stands where the stroke is
		_ => (Vec3::ZERO, 1.0, None),
	};
	let t = g.f("progress").clamp(0.0, 1.0);
	if t <= 0.0 {
		return Vec::new();
	}
	let how = g.s("style");
	let k = match (g.f("full_size_at"), c.view, world) {
		(d, Some(v), Some(w)) if d > 0.0 => d / v.distance(w).max(1e-6),
		_ => 1.0,
	};
	let base = Mat4::from_translation(p) * own * Mat4::from_scale(Vec3::new(k, k, 1.0));
	let mut desk = Desk { c, l, s, base, from, out: Vec::new() };
	let fade = how == "fade";
	let time = |a: f32, b: f32| if fade { 1.0 } else { part(t, a, b) };
	let mut offset = g.v2("offset");
	let inside = g.f("keep_inside");
	if inside > 0.0 && c.drawing.screen_space {
		// move the label, not the point
		let (lo, hi) = label_box(c, s, offset);
		let (h, q) = (half(c) - inside, p.truncate());
		let (lo, hi) = (q + lo * k, q + hi * k);
		let push = |lo: f32, hi: f32, h: f32| if hi > h { h - hi } else if lo < -h { -h - lo } else { 0.0 };
		offset += Vec2::new(push(lo.x, hi.x, h.x), push(lo.y, hi.y, h.y)) / k;
	}
	let side = if offset.x < 0.0 { -1.0 } else { 1.0 };
	let ink = s.stroke_color;

	// leader first, so that the marker lies on it
	let leader = g.s("leader");
	let r = g.f("marker_size") * 0.5;
	let marker = g.s("marker");
	let gap = match marker.as_str() {
		"ring" | "number" => r,
		"target" => r * 1.5,
		_ => 0.0,
	};
	let go = curve("ease_in_out", time(0.12, 0.5));
	if leader != "none" && offset.length() > gap {
		let shelf = g.f("shelf").min(offset.x.abs()) * side;
		let bend = offset - Vec2::new(shelf, 0.0);
		let start = |to: Vec2| to.normalize_or(Vec2::Y) * gap;
		let path = match leader.as_str() {
			"straight" => Path::new([start(offset).extend(0.0), offset.extend(0.0)], false),
			"curve" => {
				let a = start(Vec2::new(0.0, offset.y));
				let mut q = Path::new([a.extend(0.0), offset.extend(0.0)], false);
				q.knots[0].r = Vec3::new(0.0, offset.y * 0.75, 0.0);
				q.knots[1].l = Vec3::new(offset.x * 0.3, offset.y, 0.0);
				q
			}
			_ => Path::new([start(bend), bend, offset].map(|p| p.extend(0.0)), false),
		};
		let tip = g.s("tip");
		if go > 0.0 {
			desk.line(path, go, Mat4::IDENTITY);
			if tip != "none"
				&& let Some(q) = desk.out.pop()
			{
				desk.out.extend(with_heads(q, &tip, "none", 5.0));
			}
		}
	}
	// marker
	let grow = if fade { 1.0 } else { curve("back_out", part(t, 0.0, 0.25)) };
	let m = Mat4::from_scale(Vec3::new(grow, grow, 1.0));
	if grow > 0.0 {
		match marker.as_str() {
			"dot" => desk.area(vec![ellipse(Vec2::ZERO, Vec2::splat(r))], ink, m),
			"ring" => desk.line(ellipse(Vec2::ZERO, Vec2::splat(r)), 1.0, m),
			"target" => {
				desk.line(ellipse(Vec2::ZERO, Vec2::splat(r * 1.5)), 1.0, m);
				desk.area(vec![ellipse(Vec2::ZERO, Vec2::splat(r * 0.6))], ink, m);
			}
			"cross" => {
				for d in [Vec2::new(r, 0.0), Vec2::new(0.0, r)] {
					desk.line(Path::new([(-d).extend(0.0), d.extend(0.0)], false), 1.0, m);
				}
			}
			"number" => {
				desk.area(vec![ellipse(Vec2::ZERO, Vec2::splat(r))], ink, m);
				let set = [("text", g.v("number")), ("size", (r as f64 * 1.15).into()), ("align", "center".into()), ("valign", "middle".into())];
				desk.text(words(&g, &set), m, contrast(ink), 1.0);
			}
			_ => {}
		}
	}
	// label
	let kind = g.s("box");
	let open = curve("ease_out", time(0.4, 0.75));
	let ink_in = time(0.55, 1.0);
	let (lo, hi) = label_box(c, s, offset);
	let pad = if kind == "none" { Vec2::new(8.0, 4.0) } else { g.v2("padding") };
	let mut set = words(&g, &[("valign", "middle".into()), ("align", if side < 0.0 { "right".into() } else { "left".into() })]);
	let mut lm = Mat4::IDENTITY;
	if how == "pop" {
		let z = curve("back_out", part(t, 0.35, 0.75));
		lm = at(offset) * Mat4::from_scale(Vec3::new(z.max(1e-3), z.max(1e-3), 1.0)) * at(-offset);
	}
	let wide = if how == "draw" || how == "type" { open } else { 1.0 };
	if (how == "pop" && t <= 0.35) || open <= 0.0 {
		return desk.finish(1.0 + (g.f("hidden") - 1.0) * (1.0 - seen));
	}
	let x = |u: f32| if side < 0.0 { hi.x - (hi.x - lo.x) * u } else { lo.x + (hi.x - lo.x) * u };
	let panel = round_rect(Vec2::new(x(0.0), lo.y), Vec2::new(x(wide), hi.y), [g.f("radius"); 4], 0.0);
	match kind.as_str() {
		"fill" => desk.area(vec![panel], g.v("box_color").vec4(), lm),
		"outline" => {
			desk.area(vec![panel.clone()], g.v("box_color").vec4(), lm);
			desk.line(panel, 1.0, lm);
		}
		"underline" => desk.line(Path::new([Vec3::new(x(0.0), lo.y, 0.0), Vec3::new(x(1.0), lo.y, 0.0)], false), wide, lm),
		"side" => {
			desk.area(vec![panel], g.v("box_color").vec4(), lm);
			let (y0, y1) = (offset.y - (offset.y - lo.y) * wide, offset.y + (hi.y - offset.y) * wide);
			desk.line(Path::new([Vec3::new(x(0.0), y0, 0.0), Vec3::new(x(0.0), y1, 0.0)], false), 1.0, lm);
		}
		_ => {}
	}
	let mut on = ink_in;
	let mut shift = 0.0;
	if how == "type" {
		set.insert("reveal".into(), (ink_in as f64).into());
		on = 1.0;
	} else if how == "draw" {
		shift = (1.0 - curve("ease_out", ink_in)) * -14.0 * side;
		on = curve("ease_out", ink_in);
	} else {
		on = on.max((how == "pop" || fade) as u8 as f32);
	}
	let anchor = Vec2::new(if side < 0.0 { hi.x - pad.x } else { lo.x + pad.x } + shift, (lo.y + hi.y) * 0.5);
	desk.text(set, lm * at(anchor), s.fill_color, on);
	desk.finish((1.0 + (g.f("hidden") - 1.0) * (1.0 - seen)) * if fade { curve("smooth", t) } else { 1.0 })
}
/// Black or white, whichever can be read on a colour.
fn luminance(c: Vec4) -> f32 {
	c.x * 0.2126 + c.y * 0.7152 + c.z * 0.0722
}
/// A colour for letters on a ground, replaced where it cannot be read (contrast of WCAG 2 below 1.6).
fn readable(ink: Vec4, ground: Vec4) -> Vec4 {
	let (a, b) = (luminance(ink) + 0.05, luminance(ground) + 0.05);
	if a.max(b) / a.min(b).max(1e-6) < 1.6 { contrast(ground) } else { ink }
}
fn contrast(c: Vec4) -> Vec4 {
	if luminance(c) > 0.25 { Vec4::new(0.0, 0.0, 0.0, 1.0) } else { Vec4::ONE }
}
/// Angle at which text along a line can be read without turning the head.
fn upright(a: f32) -> f32 {
	use std::f32::consts::{FRAC_PI_2, PI};
	if a > FRAC_PI_2 + 1e-3 { a - PI } else if a < -FRAC_PI_2 + 1e-3 { a + PI } else { a }
}
fn fill_in(text: Value, name: &str, v: f64) -> [(&'static str, Value); 2] {
	[("text", text), ("values", Value::Map([(name.to_string(), Value::Float(v))].into()))]
}

fn dimension(c: &Ctx, l: &DrawingLayer, s: &Stroke, from: u32) -> Vec<Piece> {
	let g = get("dimension", s);
	let (Some(wa), Some(wb)) = (place(c, &g, "a_"), place(c, &g, "b_")) else { return Vec::new() };
	let (Some((a, sa)), Some((b, sb))) = (spot(c, l, wa), spot(c, l, wb)) else { return Vec::new() };
	let t = g.f("progress").clamp(0.0, 1.0);
	if t <= 0.0 {
		return Vec::new();
	}
	let fade = g.s("style") == "fade";
	let time = |x: f32, y: f32| if fade { 1.0 } else { part(t, x, y) };
	let mut desk = Desk { c, l, s, base: crate::eval::placement(s), from, out: Vec::new() };
	let (a, b) = (a.truncate(), b.truncate());
	let dir = (b - a).normalize_or(Vec2::X);
	let n = dir.perp();
	let off = g.f("offset");
	let (p, q) = (a + n * off, b + n * off);
	if g.b("extension") && off != 0.0 {
		let e = curve("ease_out", time(0.0, 0.35));
		let over = off.signum() * 8.0;
		let thin = s.width * 0.6;
		for x in [a, b] {
			let start = x + n * off.signum() * 6f32.min(off.abs());
			desk.line(Path::new([start.extend(0.0), start.lerp(x + n * (off + over), e).extend(0.0)], false), (e > 0.0) as u8 as f32, Mat4::IDENTITY);
			if let Some(x) = desk.out.last_mut().filter(|_| e > 0.0) {
				x.s.width = thin;
			}
		}
	}
	let len = (wb - wa).length() * g.f("factor");
	let mid = (p + q) * 0.5;
	let grow = curve("ease_in_out", time(0.15, 0.7));
	let label = g.s("label");
	let set = |more: &[(&str, Value)]| { let mut m = words(&g, &fill_in(g.v("text"), "length", len as f64)); m.extend(more.iter().map(|(k, v)| (k.to_string(), v.clone()))); m };
	let turn = if label == "level" { 0.0 } else { upright(dir.to_angle()) };
	let up = Vec2::from_angle(turn).perp();
	let gap = if label == "above" {
		0.0
	} else {
		let (lo, hi) = text::measure(c.doc, &set(&[]), c.time, c.fps());
		let w = hi - lo;
		// half the line that has to give way to the text
		let d = Vec2::from_angle(-turn).rotate(dir).abs();
		(w.x * 0.5 / d.x.max(1e-6)).min(w.y * 0.5 / d.y.max(1e-6)) + 10.0
	};
	let ends = g.s("ends");
	let whole = p.distance(q) * 0.5;
	if grow > 0.0 {
		for e in [p, q] {
			let r = (e - mid).normalize_or(dir);
			let (x, y) = (mid + r * gap.min(whole * 0.9), mid + r * (gap.min(whole * 0.9) + (whole - gap.min(whole * 0.9)) * grow));
			desk.line(Path::new([x.extend(0.0), y.extend(0.0)], false), 1.0, Mat4::IDENTITY);
			if let Some(h) = desk.out.pop() {
				desk.out.extend(with_heads(h, "none", &ends, 5.0));
			}
		}
	}
	let on = time(0.5, 1.0);
	let size = g.f("size");
	let (m, v) = if label == "above" { (at(mid + up * size * 0.35) * Mat4::from_rotation_z(turn), "baseline") } else { (at(mid) * Mat4::from_rotation_z(turn), "middle") };
	let mut words = set(&[("align", "center".into()), ("valign", v.into())]);
	if g.s("style") == "type" {
		words.insert("reveal".into(), (on as f64).into());
	}
	desk.text(words, m, s.fill_color, if g.s("style") == "type" { 1.0 } else { on });
	desk.finish((1.0 + (g.f("hidden") - 1.0) * (1.0 - sa.max(sb))) * if fade { t } else { 1.0 })
}

fn angle(c: &Ctx, l: &DrawingLayer, s: &Stroke, from: u32) -> Vec<Piece> {
	let g = get("angle", s);
	let (Some(a), Some(v), Some(b)) = (place(c, &g, "a_"), place(c, &g, "corner_"), place(c, &g, "b_")) else { return Vec::new() };
	let t = g.f("progress").clamp(0.0, 1.0);
	let (da, db) = ((a - v).normalize_or_zero(), (b - v).normalize_or_zero());
	if t <= 0.0 || da == Vec3::ZERO || db == Vec3::ZERO {
		return Vec::new();
	}
	let Some((_, seen)) = spot(c, l, v) else { return Vec::new() };
	let fade = g.s("style") == "fade";
	let time = |x: f32, y: f32| if fade { 1.0 } else { part(t, x, y) };
	let full = da.dot(db).clamp(-1.0, 1.0).acos();
	let side = (db - da * da.dot(db)).normalize_or(da.any_orthonormal_vector());
	let r = g.f("arc");
	let to = |u: f32, r: f32| spot(c, l, v + (da * (full * u).cos() + side * (full * u).sin()) * r).map(|p| p.0);
	let mut desk = Desk { c, l, s, base: crate::eval::placement(s), from, out: Vec::new() };
	if g.b("sides") {
		let e = curve("ease_out", time(0.0, 0.4));
		for d in [a - v, b - v] {
			if let (Some(p), Some(q)) = (spot(c, l, v), spot(c, l, v + d * e)) {
				desk.line(Path::new([p.0, q.0], false), (e > 0.0) as u8 as f32, Mat4::IDENTITY);
			}
		}
	}
	let go = curve("ease_in_out", time(0.25, 0.75));
	let n = 48;
	let arc: Vec<Vec3> = (0..=n).filter_map(|i| to(i as f32 / n as f32, r)).collect();
	if go > 0.0 && arc.len() > 1 {
		desk.line(Path::new(arc, false), go, Mat4::IDENTITY);
		let ends = g.s("ends");
		if let Some(p) = desk.out.pop() {
			desk.out.extend(with_heads(p, &ends, &ends, 4.0));
		}
	}
	let on = time(0.55, 1.0);
	if let (Some(m), Some(o)) = (to(0.5, r), spot(c, l, v)) {
		let out = (m - o.0).truncate().normalize_or(Vec2::Y);
		let mut set = words(&g, &fill_in(g.v("text"), "angle", full.to_degrees() as f64));
		set.extend([("align".to_string(), "center".into()), ("valign".to_string(), "middle".into())]);
		let (lo, hi) = text::measure(c.doc, &set, c.time, c.fps());
		let push = ((hi - lo) * 0.5 * out.abs()).length() + g.f("size") * 0.35;
		desk.text(set, at(m.truncate() + out * push), s.fill_color, on);
	}
	desk.finish((1.0 + (g.f("hidden") - 1.0) * (1.0 - seen)) * if fade { t } else { 1.0 })
}

/// Box of an object as the layer sees it.
pub fn screen_box(c: &Ctx, l: &DrawingLayer, o: Id<Object>) -> Option<(Vec2, Vec2)> {
	let x = c.doc.objects.get(o)?;
	let m = c.matrix(o);
	let pts: Vec<Vec3> = if let Some(mesh) = x.data_id::<Mesh>().and_then(|d| c.doc.meshes.get(d)) {
		// enough points for a tight box, not all of a million
		let step = mesh.positions.len().div_ceil(20_000).max(1);
		mesh.positions.iter().step_by(step).copied().collect()
	} else if let Some(d) = x.data_id::<r3d_core::Drawing>().and_then(|d| c.doc.drawings.get(d)) {
		let b = crate::paint::bounds(&Ctx { drawing: d, object: o, ..*c })?;
		vec![b.0, b.1, Vec3::new(b.0.x, b.1.y, b.0.z), Vec3::new(b.1.x, b.0.y, b.0.z)]
	} else {
		vec![Vec3::ZERO]
	};
	pts.iter().filter_map(|p| spot(&Ctx { sees: None, ..*c }, l, m.transform_point3(*p))).map(|p| p.0.truncate()).fold(None, |b: Option<(Vec2, Vec2)>, p| Some(b.map_or((p, p), |b| (b.0.min(p), b.1.max(p)))))
}
fn highlight(c: &Ctx, l: &DrawingLayer, s: &Stroke, from: u32) -> Vec<Piece> {
	let g = get("highlight", s);
	let Some(w) = place(c, &g, "") else { return Vec::new() };
	let t = g.f("progress").clamp(0.0, 1.0);
	let Some((p, seen)) = spot(c, l, w).filter(|_| t > 0.0) else { return Vec::new() };
	let whole = g.v("object").as_ref().and_then(|r| r.id::<Object>()).filter(|_| g.i("vertex") < 0 && g.s("bone").is_empty() && g.v3("point") == Vec3::ZERO);
	let pad = g.f("margin");
	let half = Vec2::splat(g.f("extent") * 0.5);
	let (lo, hi) = whole.and_then(|o| screen_box(c, l, o)).filter(|b| b.1 != b.0).map_or((p.truncate() - half, p.truncate() + half), |b| (b.0 - pad, b.1 + pad));
	let (mid, mut r) = ((lo + hi) * 0.5, (hi - lo) * 0.5);
	let beat = g.f("pulse");
	if beat > 0.0 {
		r *= 1.0 + 0.06 * (c.time as f32 / c.fps() as f32 * beat * std::f32::consts::TAU).sin();
	}
	let how = g.s("style");
	let (go, alpha, zoom) = match how.as_str() {
		"fade" => (1.0, t, 1.0),
		"pop" => (1.0, part(t, 0.0, 0.4), curve("back_out", t)),
		_ => (curve("ease_in_out", t), 1.0, 1.0),
	};
	let mut desk = Desk { c, l, s, base: crate::eval::placement(s), from, out: Vec::new() };
	let m = at(mid) * Mat4::from_scale(Vec3::new(zoom, zoom, 1.0));
	let paths: Vec<Path> = match g.s("form").as_str() {
		"rectangle" => vec![round_rect(-r, r, [g.f("radius"); 4], 0.0)],
		"corners" => {
			let e = (r.min_element() * 0.45).min(60.0);
			[(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)].iter().map(|k| { let q = r * Vec2::new(k.0, k.1); Path::new([q - Vec2::new(e * k.0, 0.0), q, q - Vec2::new(0.0, e * k.1)].map(|p| p.extend(0.0)), false) }).collect()
		}
		"underline" => vec![Path::new([Vec3::new(-r.x, -r.y, 0.0), Vec3::new(r.x, -r.y, 0.0)], false)],
		"circle" => vec![ellipse(Vec2::ZERO, Vec2::splat(r.length()))],
		// round what is square: an ellipse through the corners is too large, one inside too small
		_ => vec![ellipse(Vec2::ZERO, r * 1.22)],
	};
	let rough = g.f("rough");
	for (i, mut p) in paths.into_iter().enumerate() {
		if rough > 0.0 {
			p = p.flat(0.5).resample(24.0);
			if p.closed {
				// a hand overshoots the start a little
				let n = p.knots.len();
				p.knots.extend(p.knots[..n / 12 + 1].to_vec());
				p.closed = false;
			}
			let n = p.knots.len() as f32;
			for (j, k) in p.knots.iter_mut().enumerate() {
				let d = geo::noise3(j as f32 * 0.22, 7 + i as u32) * rough;
				k.shift(Vec3::new(d.x, d.y, 0.0) + Vec3::new(0.0, rough * 1.5 * (j as f32 / n - 0.5), 0.0));
			}
			p.auto_handles();
		}
		desk.line(p, go, m);
	}
	desk.finish((1.0 + (g.f("hidden") - 1.0) * (1.0 - seen)) * alpha)
}
fn badge(c: &Ctx, l: &DrawingLayer, s: &Stroke, from: u32) -> Vec<Piece> {
	let g = get("badge", s);
	let t = g.f("progress").clamp(0.0, 1.0);
	let (p, seen) = match place(c, &g, "") {
		Some(w) if c.view.is_some() || !c.drawing.screen_space => match spot(c, l, w) {
			Some(p) => p,
			None => return Vec::new(),
		},
		_ => (Vec3::ZERO, 1.0),
	};
	if t <= 0.0 {
		return Vec::new();
	}
	let fade = g.s("style") == "fade";
	let z = if fade { 1.0 } else { curve("back_out", t).max(1e-3) };
	let base = Mat4::from_translation(p + g.v2("offset").extend(0.0)) * crate::eval::placement(s) * Mat4::from_scale(Vec3::new(z, z, 1.0));
	let mut desk = Desk { c, l, s, base, from, out: Vec::new() };
	desk.area(vec![ellipse(Vec2::ZERO, Vec2::splat(g.f("diameter") * 0.5))], s.stroke_color, Mat4::IDENTITY);
	desk.text(words(&g, &[("align", "center".into()), ("valign", "middle".into())]), Mat4::IDENTITY, readable(s.fill_color, s.stroke_color), 1.0);
	desk.finish((1.0 + (g.f("hidden") - 1.0) * (1.0 - seen)) * if fade { t } else { 1.0 })
}
