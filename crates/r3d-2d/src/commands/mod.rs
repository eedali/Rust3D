//! Commands of the 2D studio. They work on the selection unless told otherwise, so the pen, a menu and an agent use the
//! same ones. Coordinates are those of the layer (the drawing plane: x to the right, y up) unless `world` is given.
pub mod callout;
mod drawing;
mod erase;
mod export;
mod frame;
mod layer;
pub mod palette;
mod point;
mod rig;
pub mod select;
mod shape;
mod stroke;
pub(crate) mod text;

use crate::eval::{self, Ctx};
use crate::shape::bake;
use anyhow::{Result, anyhow, bail};
use r3d_core::commands::wild;
use r3d_core::glam::{Mat4, Vec2, Vec3, Vec4};
use r3d_core::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use std::collections::BTreeMap;

pub fn register(r: &mut Registry) {
	crate::init();
	drawing::register(r);
	layer::register(r);
	frame::register(r);
	stroke::register(r);
	select::register(r);
	erase::register(r);
	shape::register(r);
	text::register(r);
	rig::register(r);
	point::register(r);
	palette::register(r);
	callout::register(r);
	export::register(r);
	crate::motion::register(r);
}

pub type Settings = BTreeMap<String, Json>;

/// Where in a drawing.
#[derive(Deserialize, Serialize, JsonSchema, Default, Clone, Debug)]
#[serde(default)]
pub struct On {
	/// Drawing object; empty = the active one
	pub object: String,
	/// Layer; empty = the active one
	pub layer: String,
	/// The drawing that starts at this frame; empty = the one that is showing
	pub frame: Option<i32>,
}
#[derive(Deserialize, Serialize, JsonSchema, Clone, Debug)]
#[serde(untagged)]
pub enum Which {
	/// Place in the drawing, from the back
	Number(usize),
	/// Name; * and ? stand for anything
	Name(String),
}
/// Which strokes.
#[derive(Deserialize, Serialize, JsonSchema, Default, Clone, Debug)]
#[serde(default)]
pub struct Pick {
	#[serde(flatten)]
	pub on: On,
	/// Numbers or names of strokes in one layer ("*" = all); empty = the selected ones of all layers
	pub strokes: Vec<Which>,
	/// Edit the drawings of these frames at once: current, selected, all
	pub frames: String,
}
/// Strokes of one drawing.
#[derive(Clone, Debug, PartialEq)]
pub struct Site {
	pub layer: usize,
	pub frame: usize,
	pub strokes: Vec<usize>,
}

/// `#rrggbb`, `#rrggbbaa` or a colour name as on the web, `none`; or scene-linear numbers.
#[derive(Deserialize, Serialize, JsonSchema, Clone, Debug)]
#[serde(untagged)]
pub enum Color {
	Text(String),
	Numbers(Vec<f32>),
}
impl From<&str> for Color {
	fn from(s: &str) -> Color {
		Color::Text(s.into())
	}
}
impl Color {
	/// None = no colour at all
	pub fn get(&self) -> Result<Option<Vec4>> {
		Ok(Some(match self {
			Color::Text(s) if matches!(s.trim(), "none" | "") => return Ok(None),
			Color::Text(s) => web(s).ok_or_else(|| anyhow!("'{s}' is not a colour; write #rrggbb, a colour name, or linear numbers [r, g, b, a]"))?,
			Color::Numbers(v) if (3..=4).contains(&v.len()) && v.iter().all(|x| x.is_finite()) => Vec4::new(v[0], v[1], v[2], v.get(3).copied().unwrap_or(1.0)),
			Color::Numbers(v) => bail!("a colour has 3 or 4 numbers, not {}", v.len()),
		}))
	}
	pub fn need(&self) -> Result<Vec4> {
		self.get()?.ok_or_else(|| anyhow!("a colour is needed here"))
	}
}
/// A colour written the way of the web, made scene-linear.
pub fn web(s: &str) -> Option<Vec4> {
	let s = match s.trim() {
		"rebeccapurple" => "#663399",
		s => s,
	};
	let c: svgtypes::Color = s.parse().ok().or_else(|| format!("#{s}").parse().ok())?;
	let f = |v: u8| crate::raster::ink::linear(v as f32 / 255.0);
	Some(Vec4::new(f(c.red), f(c.green), f(c.blue), c.alpha as f32 / 255.0))
}

/// Colours that run into each other.
#[derive(Deserialize, Serialize, JsonSchema, Clone, Debug, Default)]
#[serde(default)]
pub struct Gradient {
	/// linear, radial, conic
	pub kind: String,
	/// Two or more colours
	pub colors: Vec<Color>,
	/// Places of the colours from 0 to 1; empty = evenly spread
	pub positions: Vec<f32>,
	/// Direction of a linear gradient in degrees: 0 = to the right, 90 = upwards
	pub angle: f32,
	/// Start, or centre, in shares of the shape's box; overrides `angle`
	pub from: Option<[f32; 2]>,
	/// End, or edge, in shares of the shape's box
	pub to: Option<[f32; 2]>,
	/// pad, repeat, reflect
	pub spread: String,
}
impl Gradient {
	pub fn paint(&self) -> Result<Paint> {
		if self.colors.len() < 2 {
			bail!("a gradient needs at least two colors");
		}
		if !self.positions.is_empty() && self.positions.len() != self.colors.len() {
			bail!("give as many positions as colors ({})", self.colors.len());
		}
		let n = self.colors.len();
		let stops = self.colors.iter().enumerate().map(|(i, c)| Ok(GradientStop { position: self.positions.get(i).copied().unwrap_or(i as f32 / (n - 1) as f32), color: c.need()? })).collect::<Result<Vec<_>>>()?;
		let kind = choice::<PaintKind>("kind", if self.kind.is_empty() { "linear" } else { &self.kind })?;
		let spread = if self.spread.is_empty() { Spread::Pad } else { choice("spread", &self.spread)? };
		let mid = Vec2::splat(0.5);
		let (start, end) = if kind == PaintKind::Linear {
			// corner to corner along the direction, as in CSS
			let d = Vec2::from_angle(self.angle.to_radians());
			let h = (d.x.abs() + d.y.abs()) * 0.5;
			(mid - d * h, mid + d * h)
		} else {
			(mid, mid + Vec2::from_angle(self.angle.to_radians()) * 0.5)
		};
		let (start, end) = (self.from.map_or(start, Vec2::from), self.to.map_or(end, Vec2::from));
		Ok(Paint { kind, stops, start, end, spread, ..Default::default() })
	}
}

pub fn choice<T: Reflect + Default>(what: &str, s: &str) -> Result<T> {
	let mut t = T::default();
	t.assign(&Value::Str(s.into())).map_err(|e| anyhow!("{what}: '{s}' does not exist; {e}"))?;
	Ok(t)
}

/// How a stroke looks. What is left out stays as it is.
#[derive(Deserialize, Serialize, JsonSchema, Clone, Debug, Default)]
#[serde(default)]
pub struct Style {
	/// Line colour: #rrggbb, a colour name, linear [r, g, b, a], or none
	pub color: Option<Color>,
	/// Line width
	pub line_width: Option<f32>,
	/// Fill colour, or none
	pub fill: Option<Color>,
	/// Gradient of the fill
	pub gradient: Option<Gradient>,
	/// Gradient of the line
	pub line_gradient: Option<Gradient>,
	/// Name of an image that fills the shape
	pub image: String,
	/// Opacity of the whole stroke
	pub opacity: Option<f32>,
	/// 1 = sharp edge, 0 = airbrush
	pub hardness: Option<f32>,
	/// round, butt, square
	pub cap: String,
	/// round, miter, bevel
	pub join: String,
	/// Dash, gap, ... lengths
	pub dash: Option<Vec<f32>>,
	/// non_zero, even_odd
	pub fill_rule: String,
}
impl Style {
	pub fn apply(&self, doc: &Document, s: &mut Stroke) -> Result<()> {
		if let Some(c) = &self.color {
			match c.get()? {
				None => s.stroke = false,
				Some(c) => (s.stroke, s.stroke_color, s.stroke_paint) = (true, c, Paint::default()),
			}
		}
		if let Some(c) = &self.fill {
			match c.get()? {
				None => s.fill = false,
				Some(c) => (s.fill, s.fill_color, s.fill_paint) = (true, c, Paint::default()),
			}
		}
		if let Some(g) = &self.gradient {
			(s.fill, s.fill_paint) = (true, g.paint()?);
		}
		if let Some(g) = &self.line_gradient {
			(s.stroke, s.stroke_paint) = (true, g.paint()?);
		}
		if !self.image.is_empty() {
			let image = doc.images.find(&self.image).ok_or_else(|| anyhow!("no image '{}'; load it first", self.image))?;
			(s.fill, s.fill_paint) = (true, Paint { kind: PaintKind::Image, image, start: Vec2::ZERO, end: Vec2::X, side: Vec2::Y, ..Default::default() });
		}
		if let Some(w) = self.line_width {
			s.width = w.max(0.0);
		}
		if let Some(o) = self.opacity {
			s.alpha = o.clamp(0.0, 1.0);
		}
		if let Some(h) = self.hardness {
			s.hardness = h.clamp(0.0, 1.0);
		}
		if !self.cap.is_empty() {
			s.cap = choice("cap", &self.cap)?;
		}
		if !self.join.is_empty() {
			s.join = choice("join", &self.join)?;
		}
		if !self.fill_rule.is_empty() {
			s.fill_rule = choice("fill_rule", &self.fill_rule)?;
		}
		if let Some(d) = &self.dash {
			s.dash = d.clone();
		}
		Ok(())
	}
}

/// A drawing object by name, or the active one.
pub fn drawing_of(s: &Session, name: &str) -> Result<(Id<Object>, Id<Drawing>)> {
	let o = s.object(name)?;
	let x = s.doc.objects.get(o).unwrap();
	let d = x.data_id::<Drawing>().filter(|d| s.doc.drawings.get(*d).is_some());
	Ok((o, d.ok_or_else(|| anyhow!("'{}' is not a drawing; select one or make it with drawing.add", x.name))?))
}
pub fn has_drawing(s: &Session) -> Result<(), String> {
	match s.active() {
		Err(_) => Err("select a drawing first, or make one with drawing.add".into()),
		Ok(_) => Ok(()),
	}
}
pub fn layer_of(d: &Drawing, name: &str) -> Result<usize> {
	if !name.is_empty() {
		return d.layer_index(name).ok_or_else(|| anyhow!("no layer '{name}'; there are {}", d.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>().join(", ")));
	}
	d.layer_index(&d.active_layer).or_else(|| d.layers.iter().rposition(|l| !l.group)).ok_or_else(|| anyhow!("the drawing has no layer; add one with layer.add"))
}
/// An unlocked layer that holds strokes.
pub fn writable(d: &Drawing, name: &str) -> Result<usize> {
	let i = layer_of(d, name)?;
	let l = &d.layers[i];
	if l.group {
		bail!("'{}' is a group; choose a layer in it", l.name);
	}
	if l.locked {
		bail!("the layer '{}' is locked", l.name);
	}
	Ok(i)
}
pub fn now(s: &Session) -> f64 {
	s.doc.active_scene().frame
}
/// The drawing meant by `frame`, or the one showing.
pub fn frame_of(l: &DrawingLayer, frame: Option<i32>, t: f64) -> Option<usize> {
	match frame {
		Some(f) => l.frames.iter().position(|x| x.frame == f),
		None => eval::drawing_at(l, t).map(|x| x.0),
	}
}
/// The drawing to draw into; made when there is none, or when a new one is wanted.
pub fn frame_for(l: &mut DrawingLayer, frame: Option<i32>, t: f64, new: bool) -> usize {
	let f = frame.unwrap_or_else(|| eval::layer_time(l, t).round() as i32);
	let i = l.frames.partition_point(|x| x.frame <= f);
	if i > 0 && (l.frames[i - 1].frame == f || (frame.is_none() && !new)) {
		return if frame.is_none() && !new { eval::drawing_at(l, t).map_or(i - 1, |x| x.0) } else { i - 1 };
	}
	l.frames.insert(i, DrawingFrame { frame: f, ..Default::default() });
	i
}
pub fn auto_key(s: &Session) -> bool {
	s.doc.active_scene().tools.auto_keyframe
}

/// The strokes a command works on.
pub fn sites(s: &Session, p: &Pick) -> Result<(Id<Drawing>, Vec<Site>)> {
	let (_, id) = drawing_of(s, &p.on.object)?;
	let d = s.doc.drawings.get(id).unwrap();
	let t = now(s);
	let layers: Vec<usize> = if !p.on.layer.is_empty() {
		vec![writable(d, &p.on.layer)?]
	} else if !p.strokes.is_empty() {
		vec![writable(d, "")?]
	} else {
		(0..d.layers.len()).filter(|i| !d.layers[*i].group && !d.layers[*i].locked && eval::shows(d, &d.layers[*i])).collect()
	};
	let mut out = Vec::new();
	for li in layers {
		let l = &d.layers[li];
		let frames: Vec<usize> = match p.frames.as_str() {
			"" | "current" => frame_of(l, p.on.frame, t).into_iter().collect(),
			"selected" => (0..l.frames.len()).filter(|i| l.frames[*i].selected).collect(),
			"all" => (0..l.frames.len()).collect(),
			x => bail!("frames: '{x}' is not one of current, selected, all"),
		};
		for frame in frames {
			let list = &l.frames[frame].strokes;
			let strokes: Vec<usize> = if p.strokes.is_empty() {
				(0..list.len()).filter(|i| list[*i].selected).collect()
			} else {
				let mut v = Vec::new();
				for w in &p.strokes {
					let n = v.len();
					match w {
						Which::Number(i) if *i < list.len() => v.push(*i),
						Which::Number(_) => {}
						Which::Name(n) => v.extend((0..list.len()).filter(|i| wild(n, &list[*i].name) || n.parse() == Ok(*i))),
					}
					if v.len() == n && matches!(p.frames.as_str(), "" | "current") && !matches!(w, Which::Name(n) if n == "*") {
						bail!("the layer '{}' has no stroke {}", l.name, serde_json::to_string(w)?);
					}
				}
				v.sort_unstable();
				v.dedup();
				v
			};
			if !strokes.is_empty() {
				out.push(Site { layer: li, frame, strokes });
			}
		}
	}
	if out.is_empty() {
		bail!(if p.strokes.is_empty() { "select strokes first, or name them in `strokes` (\"*\" = all)" } else { "no such strokes at this frame" });
	}
	Ok((id, out))
}
/// Change strokes in place; returns how many the function changed.
pub fn edit(s: &mut Session, p: &Pick, mut f: impl FnMut(&mut Stroke) -> Result<bool>) -> Result<usize> {
	let (id, list) = sites(s, p)?;
	let d = s.doc.drawings.get_mut(id).unwrap();
	let mut n = 0;
	for x in list {
		let v = &mut d.layers[x.layer].frames[x.frame].strokes;
		for i in x.strokes {
			n += f(&mut v[i])? as usize;
		}
	}
	Ok(n)
}
/// Change the list of strokes of every drawing that is meant.
pub fn edit_lists<R>(s: &mut Session, p: &Pick, mut f: impl FnMut(&mut Vec<Stroke>, &[usize]) -> Result<R>) -> Result<Vec<R>> {
	let (id, list) = sites(s, p)?;
	let d = s.doc.drawings.get_mut(id).unwrap();
	list.iter().map(|x| f(&mut d.layers[x.layer].frames[x.frame].strokes, &x.strokes)).collect()
}

/// A stroke as plain points in the space of its layer: live shapes become outlines, its own transform goes into them.
pub fn settle(s: &mut Stroke) {
	if !s.kind.is_empty() {
		*s = bake(s);
	}
	let m = eval::placement(s);
	if m != Mat4::IDENTITY {
		(s.location, s.rotation, s.scale, s.pivot) = (Vec3::ZERO, 0.0, Vec2::ONE, Vec3::ZERO);
		eval::transform(s, &m);
	}
}
pub fn settled(s: &Stroke) -> Stroke {
	let mut s = s.clone();
	settle(&mut s);
	s
}
/// Matrix from the world to a layer.
pub fn to_layer(s: &Session, o: Id<Object>, id: Id<Drawing>, layer: usize) -> Mat4 {
	let d = s.doc.drawings.get(id).unwrap();
	let c = Ctx { object: o, ..Ctx::new(&s.doc, d, now(s)) };
	(s.doc.world_matrix(o) * eval::layer_matrix(&c, &d.layers[layer])).inverse()
}
/// What the camera sees, in pixels of the canvas: labels need it to find their places.
pub fn sight(doc: &Document, world: &r3d_eval::World, d: &Drawing, t: f64) -> Option<crate::raster::View> {
	if !d.screen_space {
		return None;
	}
	let r = &doc.active_scene().render;
	let aspect = r.width.max(1) as f32 / r.height.max(1) as f32;
	let lens = r3d_eval::lens(doc, world, r3d_eval::camera_at(doc, t), aspect)?;
	let h = d.canvas.y.clamp(1.0, 16384.0);
	Some(crate::raster::View::of(&lens, (h * aspect).round().max(1.0) as usize, h as usize))
}
/// Points given as lists of two or three numbers.
pub fn points(v: &[Vec<f32>]) -> Result<Vec<Vec3>> {
	v.iter()
		.enumerate()
		.map(|(i, p)| {
			if !(2..=3).contains(&p.len()) || p.iter().any(|x| !x.is_finite()) {
				bail!("point {i} must be two or three finite numbers");
			}
			Ok(Vec3::new(p[0], p[1], p.get(2).copied().unwrap_or(0.0)))
		})
		.collect()
}
pub fn v2(v: Vec2) -> [f32; 2] {
	[round(v.x), round(v.y)]
}
pub fn round(v: f32) -> f32 {
	(v * 1e5).round() / 1e5
}
/// A name no other stroke of the list has.
pub fn unique<'a>(want: &str, taken: impl Iterator<Item = &'a str>) -> String {
	let taken: Vec<&str> = taken.collect();
	// in a path a bare number means a place in the list
	let mark = format!("#{want}");
	let want = if want.parse::<usize>().is_ok() { &mark } else { want };
	if !taken.contains(&want) {
		return want.into();
	}
	(1..).map(|i| format!("{want}.{i:03}")).find(|n| !taken.contains(&n.as_str())).unwrap()
}
/// Add a named stroke to the drawing showing in a layer and select nothing else. Returns its name and property path.
pub fn put(s: &mut Session, on: &On, mut stroke: Stroke) -> Result<(String, String)> {
	let (_, id) = drawing_of(s, &on.object)?;
	let (t, new) = (now(s), false);
	let d = s.doc.drawings.get_mut(id).unwrap();
	if d.layers.is_empty() {
		add_layer(d, "Layer");
	}
	let li = writable(d, &on.layer)?;
	let fi = frame_for(&mut d.layers[li], on.frame, t, new);
	let l = &mut d.layers[li];
	let v = &mut l.frames[fi].strokes;
	// all settings get a value of their own: only what is there can be keyed and shown in panels
	if let Some(def) = crate::shape::def(&stroke.kind) {
		for p in &def.props {
			stroke.params.entry(p.name.clone()).or_insert_with(|| p.default.clone());
		}
	}
	if stroke.name.parse::<usize>().is_ok() {
		stroke.name = format!("{} {}", crate::shape::def(&stroke.kind).map_or("Stroke".into(), |d| d.label.clone()), stroke.name);
	}
	stroke.name = unique(&stroke.name, v.iter().map(|s| s.name.as_str()));
	stroke.selected = true;
	let name = stroke.name.clone();
	v.push(stroke);
	// what is new is selected alone, whatever layer the rest lies on
	let last = v.len() - 1;
	for (i, l) in d.layers.iter_mut().enumerate() {
		for (j, f) in l.frames.iter_mut().enumerate().filter(|f| f.1.strokes.iter().any(|s| s.selected)) {
			f.strokes.iter_mut().enumerate().filter(|(k, s)| s.selected && (i, j, *k) != (li, fi, last)).for_each(|(_, s)| s.selected = false);
		}
	}
	let path = format!("drawings/{}/{}", reflect::seg(&d.name), crate::keys::stroke(&d.layers[li].name, fi, &name));
	Ok((name, path))
}
pub fn add_layer(d: &mut Drawing, name: &str) -> usize {
	let name = unique(name, d.layers.iter().map(|l| l.name.as_str()));
	let at = d.layer_index(&d.active_layer).map_or(d.layers.len(), |i| i + 1);
	let parent = d.layer(&d.active_layer).map(|l| if l.group { l.name.clone() } else { l.parent.clone() }).unwrap_or_default();
	d.active_layer = name.clone();
	d.layers.insert(at, DrawingLayer { name, parent, ..Default::default() });
	at
}
/// Settings for a definition, checked.
pub fn fill(doc: &Document, d: &Def, given: &Settings) -> Result<PropMap> {
	r3d_core::commands::fill_params(doc, d, given)
}
/// The same, but only what was given: the rest keeps following the defaults of the definition.
pub fn given(doc: &Document, d: &Def, given: &Settings) -> Result<PropMap> {
	let full = fill(doc, d, given)?;
	Ok(full.into_iter().filter(|(k, _)| given.contains_key(k)).collect())
}
/// Parameters every command that adds or finds strokes has; a flattened map of settings sees them too.
pub const COMMON: &[&str] = &["object", "layer", "frame", "strokes", "frames", "name", "at", "turn", "corner_a", "corner_b", "color", "line_width", "fill", "gradient", "line_gradient", "image", "opacity", "hardness", "cap", "join", "dash", "fill_rule", "outline", "outline_width"];
/// The settings of a definition out of a flattened map; anything unknown is a mistake.
pub fn own(mut given: Settings, d: &Def, more: &[&str]) -> Result<Settings> {
	given.retain(|k, _| !COMMON.contains(&k.as_str()) && !more.contains(&k.as_str()));
	if let Some(k) = given.keys().find(|k| d.prop(k).is_none()) {
		bail!("{} has no setting '{k}'; it has {}", d.id, d.props.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", "));
	}
	Ok(given)
}
