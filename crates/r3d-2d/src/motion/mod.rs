//! motion.*: ready-made motion graphics. Every preset makes one layer of live shapes and texts with ordinary keys, so
//! that anything about it can be changed afterwards. Sizes are given for a canvas 1080 high.
mod charts;
mod marks;
mod titles;

use crate::commands::text::{Entrance, enter};
use crate::commands::{Color, On, drawing_of, now, put, unique};
use crate::{eval, geo, keys, shape, text};
use anyhow::{Result, anyhow, bail};
use r3d_core::glam::{Vec2, Vec3, Vec4};
use r3d_core::*;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value as Json, json};

pub fn register(r: &mut Registry) {
	titles::register(r);
	charts::register(r);
	marks::register(r);
}

/// Where, when and in which colours.
#[derive(Deserialize, JsonSchema, Default, Clone)]
#[serde(default)]
struct Common {
	/// Drawing that takes it; empty = the active one if it lies on the screen, else "Graphics", which is made when missing
	drawing: String,
	/// Name of the new layer
	name: String,
	/// Where its middle goes; the middle of the picture is 0, 0
	at: Option<[f32; 2]>,
	/// Size, 1 = made for a picture 1080 high
	scale: Option<f32>,
	/// First frame; default: the present one
	start: Option<f64>,
	/// Frames it takes to appear
	duration: Option<f64>,
	/// Frames it stays before it goes away again; empty = it stays
	hold: Option<f64>,
	/// Colour of the texts
	color: Option<Color>,
	/// Colour of lines, bars and marks
	accent: Option<Color>,
	/// Colour of the panel behind
	panel: Option<Color>,
	/// Font family; empty = the plain one of the system
	font: String,
}

/// How a part is painted.
#[derive(Clone, Copy, Default)]
struct Look {
	fill: Option<Vec4>,
	/// colour and width
	line: Option<(Vec4, f32)>,
	/// flat ends instead of round ones
	flat: bool,
}
fn filled(c: Vec4) -> Look {
	Look { fill: Some(c), ..Default::default() }
}
fn lined(c: Vec4, w: f32) -> Look {
	Look { line: Some((c, w)), ..Default::default() }
}
/// How a line of text is set.
#[derive(Clone, Copy)]
struct Set<'a> {
	size: f32,
	weight: i64,
	color: Vec4,
	/// left, center, right
	align: &'a str,
	/// baseline, top, middle, bottom
	valign: &'a str,
	/// wrap at this width, 0 = never
	wrap: f32,
}
struct Track {
	path: String,
	part: (f64, f64),
	from: Value,
	to: Value,
	ease: &'static str,
}
struct Comes {
	name: String,
	preset: String,
	by: String,
	part: (f64, f64),
	amount: f32,
}
/// Puts parts into a layer and remembers how they come in. `finish` writes the keys, and those for going away.
struct Kit<'a> {
	s: &'a mut Session,
	id: Id<Drawing>,
	object: String,
	layer: String,
	/// units per pixel of a canvas 1080 high
	u: f32,
	at: Vec2,
	/// size of the canvas in those pixels
	canvas: Vec2,
	start: f64,
	dur: f64,
	hold: Option<f64>,
	color: Vec4,
	accent: Vec4,
	panel: Vec4,
	font: String,
	tracks: Vec<Track>,
	comes: Vec<Comes>,
	first: i32,
}
fn curve_out(e: &str) -> &'static str {
	match e {
		"ease_out" => "ease_in",
		"expo_out" => "expo_in",
		"back_out" => "back_in",
		"linear" => "linear",
		"ease_in_out" => "ease_in_out",
		"expo_in_out" => "expo_in_out",
		_ => "smooth",
	}
}
fn fade(c: Vec4, a: f32) -> Vec4 {
	c.truncate().extend(c.w * a)
}
impl<'a> Kit<'a> {
	fn new(s: &'a mut Session, c: &Common, what: &str, dur: f64) -> Result<Kit<'a>> {
		let pick = |v: &Option<Color>, or: &str| match v {
			Some(c) => Ok::<Vec4, anyhow::Error>(c.get()?.unwrap_or(Vec4::ZERO)),
			None => Color::from(or).need(),
		};
		let (color, accent, panel) = (pick(&c.color, "#ffffff")?, pick(&c.accent, "#4f8cff")?, pick(&c.panel, "#10141be6")?);
		let object = graphics(s, &c.drawing)?;
		let (_, id) = drawing_of(s, &object)?;
		let start = c.start.unwrap_or(now(s));
		let first = start.floor() as i32;
		let d = s.doc.drawings.get_mut(id).unwrap();
		let layer = unique(if c.name.is_empty() { what } else { &c.name }, d.layers.iter().map(|l| l.name.as_str()));
		d.layers.push(DrawingLayer { name: layer.clone(), frames: vec![DrawingFrame { frame: first, ..Default::default() }], ..Default::default() });
		d.active_layer = layer.clone();
		let base = if d.screen_space { d.canvas.y / 1080.0 } else { 5.0 / 1080.0 };
		let canvas = d.canvas * (1080.0 / d.canvas.y.max(1.0));
		let u = (base * c.scale.unwrap_or(1.0)).max(1e-9);
		Ok(Kit { s, id, object, layer, u, at: c.at.map_or(Vec2::ZERO, Vec2::from), canvas, start, dur: c.duration.unwrap_or(dur).max(1.0), hold: c.hold, color, accent, panel, font: c.font.clone(), tracks: Vec::new(), comes: Vec::new(), first })
	}
	/// Units of the drawing for a place in pixels.
	fn to(&self, p: Vec2) -> Vec2 {
		// `at` is a place on the canvas, everything else grows with `scale`
		let d = self.s.doc.drawings.get(self.id).unwrap();
		self.at * if d.screen_space { d.canvas.y / 1080.0 } else { 5.0 / 1080.0 } + p * self.u
	}
	fn put(&mut self, t: Stroke) -> Result<String> {
		let on = On { object: self.object.clone(), layer: self.layer.clone(), frame: Some(self.first) };
		Ok(put(self.s, &on, t)?.0)
	}
	/// A live shape; settings that are lengths are given in pixels.
	fn shape(&mut self, name: &str, kind: &str, at: Vec2, set: &[(&str, Value)], look: Look) -> Result<String> {
		let d = shape::def(kind).ok_or_else(|| anyhow!("no shape '{kind}'"))?;
		let mut p = d.defaults();
		for (k, v) in set {
			let def = d.prop(k);
			debug_assert!(def.is_some(), "{kind} has no {k}");
			p.insert(k.to_string(), if def.is_some_and(|d| d.unit == "length") { self.scaled(v) } else { v.clone() });
		}
		if kind == "polyline"
			&& let Some(v) = p.get("points").cloned()
		{
			p.insert("points".into(), self.scaled(&v));
		}
		self.put(Stroke {
			name: name.into(),
			kind: kind.into(),
			location: self.to(at).extend(0.0),
			params: p,
			fill: look.fill.is_some(),
			fill_color: look.fill.unwrap_or(Vec4::ONE),
			stroke: look.line.is_some(),
			stroke_color: look.line.map_or(Vec4::ONE, |l| l.0),
			width: look.line.map_or(2.0, |l| l.1) * self.u,
			cap: if look.flat { CapStyle::Butt } else { CapStyle::Round },
			..Default::default()
		})
	}
	fn scaled(&self, v: &Value) -> Value {
		match v {
			Value::Float(f) => Value::Float(f * self.u as f64),
			Value::Int(f) => Value::Float(*f as f64 * self.u as f64),
			Value::Vec2(v) => Value::Vec2(*v * self.u),
			Value::Vec3(v) => Value::Vec3(*v * self.u),
			Value::List(l) => Value::List(l.iter().map(|v| self.scaled(v)).collect()),
			v => v.clone(),
		}
	}
	fn text_params(&self, words: &str, set: &Set, more: &[(&str, Value)]) -> PropMap {
		let mut p = shape::def("text").unwrap().defaults();
		// *words* in stars get the accent colour
		let (mut plain, mut styles, mut on) = (String::new(), Vec::new(), None);
		for c in words.chars() {
			if c == '*' {
				let n = unicode_segmentation::UnicodeSegmentation::graphemes(plain.as_str(), true).count() as i64;
				match on.take() {
					Some(a) => styles.push(Value::Map([("from".to_string(), Value::Int(a)), ("to".into(), Value::Int(n)), ("color".into(), Value::Vec4(self.accent))].into())),
					None => on = Some(n),
				}
			} else {
				plain.push(c);
			}
		}
		if on.is_some() || words.matches('*').count() % 2 == 1 {
			(plain, styles) = (words.to_string(), Vec::new());
		}
		let list = [
			("text", Value::Str(plain)),
			("font", self.font.as_str().into()),
			("size", ((set.size * self.u) as f64).into()),
			("weight", set.weight.into()),
			("align", set.align.into()),
			("valign", set.valign.into()),
			("leading", 1.15.into()),
			("box", Value::Vec2(Vec2::new(set.wrap * self.u, 0.0))),
			("styles", Value::List(styles)),
		];
		p.extend(list.into_iter().map(|(k, v)| (k.to_string(), v)));
		p.extend(more.iter().map(|(k, v)| (k.to_string(), v.clone())));
		p
	}
	/// Box of a text in pixels, relative to its place.
	fn measure(&self, words: &str, set: &Set, more: &[(&str, Value)]) -> (Vec2, Vec2) {
		let b = text::measure(&self.s.doc, &self.text_params(words, set, more), self.start, 24.0);
		(b.0 / self.u, b.1 / self.u)
	}
	fn text(&mut self, name: &str, words: &str, at: Vec2, set: &Set, more: &[(&str, Value)]) -> Result<String> {
		let p = self.text_params(words, set, more);
		self.put(Stroke { name: name.into(), kind: "text".into(), location: self.to(at).extend(0.0), params: p, fill: true, fill_color: set.color, stroke: false, ..Default::default() })
	}
	/// A property goes from one value to another during a part of the time.
	fn track(&mut self, name: &str, prop: &str, part: (f64, f64), from: impl Into<Value>, to: impl Into<Value>, ease: &'static str) {
		self.tracks.push(Track { path: format!("{}/{prop}", keys::stroke(&self.layer, 0, name)), part, from: from.into(), to: to.into(), ease });
	}
	/// The same for a setting that is a length in pixels.
	fn length(&mut self, name: &str, prop: &str, part: (f64, f64), from: f32, to: f32, ease: &'static str) {
		let u = self.u;
		self.track(name, &format!("params/{prop}"), part, (from * u) as f64, (to * u) as f64, ease);
	}
	fn draw(&mut self, name: &str, part: (f64, f64)) {
		self.track(name, "trim_end", part, 0.0, 1.0, "ease_in_out");
	}
	fn pop(&mut self, name: &str, part: (f64, f64)) {
		self.track(name, "scale", part, Vec2::ZERO, Vec2::ONE, "back_out");
	}
	fn fade(&mut self, name: &str, part: (f64, f64)) {
		self.track(name, "alpha", part, 0.0, 1.0, "smooth");
	}
	/// A place in pixels that something slides from.
	fn slide(&mut self, name: &str, part: (f64, f64), from: Vec2, to: Vec2) {
		let (a, b) = (self.to(from).extend(0.0), self.to(to).extend(0.0));
		self.track(name, "location", part, a, b, "expo_out");
	}
	fn come(&mut self, name: &str, preset: &str, by: &str, part: (f64, f64)) {
		self.comes.push(Comes { name: name.into(), preset: preset.into(), by: by.into(), part, amount: 1.0 });
	}
	fn finish(self) -> Result<Json> {
		let Kit { s, id, layer, start, dur, hold, tracks, comes, .. } = self;
		let out = hold.map(|h| start + dur + h.max(0.0));
		// going takes less time than coming, and the last to come is the first to go
		let short = dur * 0.6;
		let away = |p: (f64, f64)| out.map(|o| (o + (1.0 - p.1.min(1.0)) * short, o + (1.0 - p.0) * short));
		for t in &tracks {
			let (a, b) = (start + t.part.0 * dur, start + t.part.1 * dur);
			let mut k = vec![(a, t.from.clone(), t.ease), (b, t.to.clone(), "linear")];
			if let Some((c, d)) = away(t.part) {
				k.push((c.max(b), t.to.clone(), curve_out(t.ease)));
				k.push((d.max(b + 1.0), t.from.clone(), "linear"));
			}
			keys::set_value(&mut s.doc, id, &t.path, &k);
		}
		for c in &comes {
			let path = keys::stroke(&layer, 0, &c.name);
			let find = |d: &Drawing| d.layer(&layer).and_then(|l| l.frames[0].strokes.iter().position(|s| s.name == c.name));
			let Some(i) = find(s.doc.drawings.get(id).unwrap()) else { continue };
			let mut t = s.doc.drawings.get(id).unwrap().layer(&layer).unwrap().frames[0].strokes[i].clone();
			let e = Entrance { preset: &c.preset, by: &c.by, order: "", overlap: None, amount: c.amount, start: start + c.part.0 * dur, end: start + c.part.1 * dur, out: false, ease: "" };
			enter(&mut s.doc, id, &path, &mut t, &e)?;
			if let Some((a, b)) = away(c.part).filter(|_| !matches!(c.preset.as_str(), "wave" | "shake" | "float")) {
				enter(&mut s.doc, id, &path, &mut t, &Entrance { start: a, end: b, out: true, preset: if c.preset == "decode" { "type" } else { &c.preset }, ..e })?;
			}
			let li = s.doc.drawings.get(id).unwrap().layer_index(&layer).unwrap();
			s.doc.drawings.get_mut(id).unwrap().layers[li].frames[0].strokes[i] = t;
		}
		let end = out.map(|o| o + short);
		let d = s.doc.drawings.get_mut(id).unwrap();
		let i = d.layer_index(&layer).unwrap();
		if let Some(e) = end {
			// an empty drawing afterwards: nothing to look at, nothing to paint
			d.layers[i].frames.push(DrawingFrame { frame: e.ceil() as i32 + 1, ..Default::default() });
		}
		d.layers[i].frames[0].strokes.iter_mut().for_each(|s| s.selected = false);
		let strokes: Vec<String> = d.layers[i].frames[0].strokes.iter().map(|s| s.name.clone()).collect();
		let path = format!("drawings/{}/{}", reflect::seg(&d.name), keys::layer(&layer));
		Ok(json!({ "layer": layer, "path": path, "strokes": strokes, "start": start, "shown": start + dur, "end": end }))
	}
}
/// The drawing on the screen that takes graphics.
fn graphics(s: &mut Session, name: &str) -> Result<String> {
	if !name.is_empty() {
		drawing_of(s, name)?;
		return Ok(name.into());
	}
	let flat = |s: &Session, o: Id<Object>| s.doc.objects.get(o).and_then(|x| x.data_id::<Drawing>()).and_then(|d| s.doc.drawings.get(d)).is_some_and(|d| d.screen_space);
	if let Some(o) = s.doc.active().filter(|o| flat(s, *o)).or_else(|| s.doc.find("Graphics").filter(|o| flat(s, *o))) {
		return Ok(s.doc.objects.get(o).unwrap().name.clone());
	}
	let r = &s.doc.active_scene().render;
	let canvas = [r.width.max(1), r.height.max(1)];
	let j = s.quiet("drawing.add", json!({ "name": "Graphics", "screen": true, "canvas": canvas }))?;
	let name = j["name"].as_str().unwrap_or("Graphics").to_string();
	let (_, id) = drawing_of(s, &name)?;
	// the empty first layer would only be in the way
	let d = s.doc.drawings.get_mut(id).unwrap();
	d.layers.clear();
	d.active_layer.clear();
	Ok(name)
}
/// Box of a stroke with this name, seen on the canvas, in pixels.
fn box_of(k: &Kit, name: &str) -> Result<(Vec2, Vec2)> {
	let d = k.s.doc.drawings.get(k.id).unwrap();
	let c = eval::Ctx::new(&k.s.doc, d, now(k.s));
	for l in d.layers.iter().rev().filter(|l| l.name != k.layer) {
		// the present frame first, then any other
		let shown = eval::drawing_at(l, now(k.s)).map(|x| x.0);
		for f in shown.into_iter().chain(0..l.frames.len()) {
			let Some(s) = l.frames[f].strokes.iter().find(|s| s.name == name) else { continue };
			let mut still = s.clone();
			// where it stands, not where it is on its way
			still.modifiers.clear();
			still.alpha = 1.0;
			still.trim_end = 1.0;
			let bare = DrawingLayer { modifiers: Vec::new(), ..l.clone() };
			let m = eval::layer_matrix(&c, l);
			let b = eval::pieces_from(&c, &bare, &[still]).into_iter().filter_map(|p| geo::tight(&eval::plain(p))).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
			let Some((a, b)) = b else { continue };
			let px = k.canvas.y / if d.screen_space { d.canvas.y } else { 5.0 };
			let (p, q) = (m.transform_point3(a).truncate() * px, m.transform_point3(b).truncate() * px);
			return Ok((p.min(q), p.max(q)));
		}
	}
	bail!("no stroke '{name}' in the drawing")
}
fn v2(x: f32, y: f32) -> Value {
	Value::Vec2(Vec2::new(x, y))
}
fn v3(x: f32, y: f32) -> Value {
	Value::Vec3(Vec3::new(x, y, 0.0))
}
/// Share of the time of part `i` of `n`, one after another within `a..b`.
fn turn(i: usize, n: usize, a: f64, b: f64) -> (f64, f64) {
	let len = (b - a) / (1.0 + (n.max(1) - 1) as f64 * 0.35);
	let s = a + i as f64 * len * 0.35;
	(s, s + len)
}
