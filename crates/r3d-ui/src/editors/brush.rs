//! Brushes for sculpting, painting and weights: what is in hand, its settings and keys, the stroke of the mouse or pen,
//! the ring at the pointer. A stroke is fed to the brush as it goes; at its end it is one step and one command.
use super::view3d;
use super::weights;
use crate::cx::Cx;
use crate::i18n::tr;
use crate::pick::Vp;
use crate::props::{self, Num, labelled};
use crate::theme;
use crate::widgets;
use egui::{Align2, Color32, CursorIcon, Event, FontId, Key, Modifiers, Pos2, Rect, RichText, Sense, Stroke as Line, TextureHandle, Ui, Vec2 as V2};
use egui_phosphor::regular as icon;
use glam::{Mat4, Vec3, Vec4};
use r3d_core::session::Logged;
use r3d_core::{Document, Id, Mesh, Mode, Object, Value};
use r3d_eval::EvalScene;
use r3d_paint::live::{self, Live, Under};
use r3d_paint::sculpt::brush as clay;
use r3d_paint::stroke::{MAPPINGS, PATTERNS, Texture, Tip};
use r3d_paint::{paint, sculpt};
use r3d_render::view::{Look, Paint, View};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json, json};
use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

pub fn register() {
	for m in [Mode::WeightPaint, Mode::Sculpt, Mode::VertexPaint, Mode::TexturePaint] {
		view3d::register_hook(m, hook);
		view3d::register_panel(Some(m), "Brush", settings);
	}
}
/// Panels below those that belong to one kind of brush.
pub fn register_rest() {
	for m in [Mode::WeightPaint, Mode::Sculpt, Mode::VertexPaint, Mode::TexturePaint] {
		view3d::register_folded(m, "Brush Stroke", stroke_panel);
		view3d::register_folded(m, "Falloff", falloff_panel);
		view3d::register_folded(m, "Texture", texture_panel);
		view3d::register_folded(m, "Symmetry", symmetry_panel);
	}
}

/// Brushes that share their command and settings.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kit {
	Weight,
	Sculpt,
	Paint,
}
pub fn kit(m: Mode) -> Option<Kit> {
	Some(match m {
		Mode::WeightPaint => Kit::Weight,
		Mode::Sculpt => Kit::Sculpt,
		Mode::VertexPaint | Mode::TexturePaint => Kit::Paint,
		_ => return None,
	})
}
impl Kit {
	pub fn command(self) -> &'static str {
		match self {
			Kit::Weight => "weights.paint",
			Kit::Sculpt => "sculpt.stroke",
			Kit::Paint => "paint.stroke",
		}
	}
	/// The parameter that names the brush.
	fn key(self) -> &'static str {
		if self == Kit::Weight { "mode" } else { "brush" }
	}
	/// What Shift makes of every brush.
	fn soft(self) -> &'static str {
		match self {
			Kit::Weight => "blur",
			Kit::Sculpt => "smooth",
			Kit::Paint => "soften",
		}
	}
	/// Settings that are the same for all brushes.
	fn shared(self) -> &'static [&'static str] {
		match self {
			Kit::Weight => &["weight", "strength", "front", "falloff", "curve", "spacing", "stabilize", "jitter", "pressure_radius", "pressure_strength", "texture", "method"],
			Kit::Sculpt => &["radial", "detail", "refine", "auto_topology", "auto_face_sets", "auto_border", "auto_set_border", "auto_steps", "auto_cavity", "stabilize", "pressure_radius", "pressure_strength"],
			Kit::Paint => &["radial", "color", "value", "through", "use_mask", "selected", "auto_face_sets", "auto_topology", "auto_cavity", "lock_alpha", "stabilize", "pressure_radius", "pressure_strength", "tolerance", "area", "form"],
		}
	}
}

/// The brushes of one kind, as the user left them.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Case {
	/// brush or tool in hand
	pub tool: String,
	/// radius in points of the screen
	pub size: f32,
	/// or in units of the object
	pub by_units: bool,
	pub units: f32,
	/// parameters of the command that all brushes share, as far as they were changed
	pub all: Map<String, Json>,
	/// and those of single brushes
	pub set: BTreeMap<String, Map<String, Json>>,
}
impl Default for Case {
	fn default() -> Self {
		Case { tool: "draw".into(), size: 50.0, by_units: false, units: 0.1, all: Map::new(), set: BTreeMap::new() }
	}
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Brushes {
	pub weight: Case,
	pub sculpt: Case,
	pub paint: Case,
	/// the other colour, for Ctrl and X
	pub second: [f32; 4],
	/// maps the paint brush changes beside the colour, with their values
	pub maps: BTreeMap<String, (bool, Json)>,
	/// map the view shows on surfaces; empty = the colour
	pub shown: String,
	pub palette: String,
	/// Dynamic topology
	pub dynamic: bool,
	/// how strongly mask and face sets are seen
	pub mask: f32,
	pub sets: f32,
	/// middle (parts of the view), half size in points, angle in degrees
	pub stencil: [f32; 4],
	pub remesh: Map<String, Json>,
	pub filter: Map<String, Json>,
	pub bake: Map<String, Json>,
	pub setup: Map<String, Json>,
}
impl Default for Brushes {
	fn default() -> Self {
		let map = |v: Json| v.as_object().cloned().unwrap_or_default();
		Brushes {
			weight: Case { tool: "mix".into(), size: 40.0, all: map(json!({ "weight": 1.0, "front": true })), ..Default::default() },
			sculpt: Case::default(),
			paint: Case { size: 40.0, all: map(json!({ "color": [0.75, 0.06, 0.04, 1.0] })), ..Default::default() },
			second: [1.0; 4],
			maps: Default::default(),
			shown: String::new(),
			palette: String::new(),
			dynamic: false,
			mask: 0.75,
			sets: 0.55,
			stencil: [0.5, 0.5, 160.0, 0.0],
			remesh: Map::new(),
			filter: Map::new(),
			bake: Map::new(),
			setup: Map::new(),
		}
	}
}
impl Brushes {
	pub fn case(&self, k: Kit) -> &Case {
		match k {
			Kit::Weight => &self.weight,
			Kit::Sculpt => &self.sculpt,
			Kit::Paint => &self.paint,
		}
	}
	pub fn case_mut(&mut self, k: Kit) -> &mut Case {
		match k {
			Kit::Weight => &mut self.weight,
			Kit::Sculpt => &mut self.sculpt,
			Kit::Paint => &mut self.paint,
		}
	}
}

/// What a tool does with the left button.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Does {
	Stroke,
	/// an outline over the view: what happens inside, how it is drawn
	Shape(&'static str, Form),
	Fill,
	Gradient,
	Pick,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Form {
	Box,
	Lasso,
	Line,
}
pub struct ToolDef {
	pub id: &'static str,
	pub label: &'static str,
	pub doc: &'static str,
	pub icon: &'static str,
	pub does: Does,
	pub key: &'static str,
}
static SCULPT: LazyLock<Vec<ToolDef>> = LazyLock::new(|| {
	let key = |id: &str| match id {
		"draw" => "V",
		"smooth" => "S",
		"pinch" => "P",
		"inflate" => "I",
		"grab" => "G",
		"layer" => "L",
		"flatten" => "Shift+T",
		"clay" => "C",
		"crease" => "Shift+C",
		"snake_hook" => "K",
		"mask" => "M",
		_ => "",
	};
	let mut l: Vec<ToolDef> = clay::BRUSHES.iter().map(|b| ToolDef { id: b.id, label: b.label, doc: b.doc, icon: "", does: Does::Stroke, key: key(b.id) }).collect();
	use Form::*;
	for (id, label, doc, i, what, f, key) in [
		("#mask_box", "Box Mask", "Mask what lies in a box; Ctrl clears the mask there", icon::SELECTION, "mask", Box, "B"),
		("#mask_lasso", "Lasso Mask", "Mask what lies in an outline; Ctrl clears the mask there", icon::LASSO, "mask", Lasso, ""),
		("#mask_line", "Line Mask", "Mask everything on one side of a line", icon::LINE_SEGMENT, "mask", Line, ""),
		("#set_lasso", "Lasso Face Set", "A new face set of what lies in an outline", icon::PALETTE, "face_set", Lasso, ""),
		("#hide_box", "Box Hide", "Hide what lies in a box; Ctrl hides everything else", icon::EYE_SLASH, "hide", Box, ""),
		("#trim_box", "Box Trim", "Cut off what lies in a box", icon::SCISSORS, "trim", Box, ""),
		("#trim_lasso", "Lasso Trim", "Cut off what lies in an outline", icon::KNIFE, "trim", Lasso, ""),
		("#trim_line", "Line Cut", "Cut off everything on one side of a line", icon::SLIDERS_HORIZONTAL, "trim", Line, ""),
		("#add_lasso", "Add Shape", "Add an outline as a solid", icon::PLUS_SQUARE, "add", Lasso, ""),
		("#project", "Line Project", "Press what lies beyond a line flat", icon::ALIGN_BOTTOM, "project", Line, ""),
	] {
		l.push(ToolDef { id, label, doc, icon: i, does: Does::Shape(what, f), key });
	}
	l
});
static PAINT: LazyLock<Vec<ToolDef>> = LazyLock::new(|| {
	let i = |id: &str| match id {
		"draw" => icon::PAINT_BRUSH,
		"soften" => icon::DROP_HALF,
		"smear" => icon::HAND_SWIPE_RIGHT,
		"clone" => icon::STAMP,
		_ => icon::ERASER,
	};
	let mut l: Vec<ToolDef> = paint::BRUSHES.iter().map(|b| ToolDef { id: b.1, label: b.2, doc: b.3, icon: i(b.1), does: Does::Stroke, key: "" }).collect();
	l.push(ToolDef { id: "#fill", label: "Fill", doc: "Fill an area with the colour of the brush", icon: icon::PAINT_BUCKET, does: Does::Fill, key: "" });
	l.push(ToolDef { id: "#gradient", label: "Gradient", doc: "Paint a gradient from one point to another", icon: icon::GRADIENT, does: Does::Gradient, key: "" });
	l.push(ToolDef { id: "#pick", label: "Pick Color", doc: "Take the colour under the pointer", icon: icon::EYEDROPPER, does: Does::Pick, key: "" });
	l
});
static WEIGHT: LazyLock<Vec<ToolDef>> = LazyLock::new(|| {
	[("mix", "Mix", icon::PAINT_BRUSH), ("add", "Add", icon::PLUS), ("subtract", "Subtract", icon::MINUS), ("multiply", "Multiply", icon::X), ("lighten", "Lighten", icon::SUN), ("darken", "Darken", icon::MOON), ("blur", "Blur", icon::DROP_HALF), ("average", "Average", icon::EQUALS)]
		.map(|(id, label, icon)| ToolDef { id, label, doc: "", icon, does: Does::Stroke, key: "" })
		.into()
});
pub fn tools(k: Kit) -> &'static [ToolDef] {
	match k {
		Kit::Weight => &WEIGHT,
		Kit::Sculpt => &SCULPT,
		Kit::Paint => &PAINT,
	}
}
pub fn tool(k: Kit, id: &str) -> &'static ToolDef {
	tools(k).iter().find(|t| t.id == id).unwrap_or(&tools(k)[0])
}

/// A stroke while the button is down.
pub struct Stroke {
	/// the editor it is drawn in
	owner: egui::Id,
	base: (Document, Mode),
	kit: Kit,
	/// world to object
	inv: Mat4,
	points: Vec<[f64; 3]>,
	pressure: Vec<f64>,
	force: f32,
	/// where the last point was on the screen, and in the world
	last: Pos2,
	depth: Option<Vec3>,
	params: Map<String, Json>,
	label: String,
	does: Doing,
}
enum Doing {
	/// a command that runs again from its beginning for every movement
	Again,
	/// fed point by point; made when the brush first touches the surface
	Live { live: Option<Live>, floats: bool },
	Shape { form: Form, line: Vec<Pos2> },
	Gradient { from: Option<Vec3>, to: Option<Vec3>, line: [Pos2; 2] },
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Setting {
	Size,
	Strength,
	Weight,
	/// length of the edges: dynamic topology, or the cells of the remesher
	Detail,
}
/// F: the distance to a point is the setting.
#[derive(Clone, Copy)]
pub struct Dial {
	owner: egui::Id,
	kit: Kit,
	what: Setting,
	center: Pos2,
	old: f32,
	/// units of the object per point
	unit: f32,
}
/// Where the brush would touch the surface: for the ring.
#[derive(Clone, Copy)]
pub struct Hover {
	owner: egui::Id,
	p: Vec3,
	n: Vec3,
	r: f32,
	unit: f32,
}
/// What a brush works on: the surface in a view, or a picture lying flat in the image editor.
#[derive(Clone, Copy)]
pub enum Ground<'a> {
	View(&'a Vp, Id<Object>),
	/// where the picture is on the screen, its size in pixels
	Flat(Rect, V2),
}
impl Ground<'_> {
	fn inv(&self, cx: &mut Cx) -> Mat4 {
		match self {
			Ground::View(_, o) => cx.scene().world.matrix(*o).inverse(),
			Ground::Flat(..) => Mat4::IDENTITY,
		}
	}
}

// ---- settings
static SCHEMAS: LazyLock<parking_lot::Mutex<FxHashMap<&'static str, Arc<Json>>>> = LazyLock::new(Default::default);
/// Parameters of a command with the limits that make sense for sliders.
pub fn schema(cx: &Cx, id: &'static str) -> Arc<Json> {
	if let Some(s) = SCHEMAS.lock().get(id) {
		return s.clone();
	}
	let Some(mut s) = cx.s.reg.get(id).map(|c| c.schema.clone()) else { return Default::default() };
	const LIMITS: [(&[&str], f64, f64); 9] = [
		(&["strength", "weight", "value", "pinch", "roundness", "auto_smooth", "preserve", "vary", "metallic", "roughness", "height", "alpha", "tolerance", "cloth_damping", "opacity", "adaptivity"], 0.0, 1.0),
		(&["spacing"], 0.01, 2.0),
		(&["jitter", "normal_radius", "contrast"], 0.0, 2.0),
		(&["plane_offset", "auto_cavity"], -1.0, 1.0),
		(&["volume"], 0.0, 0.5),
		(&["angle"], 0.0, 160.0),
		(&["blur"], 0.5, 16.0),
		(&["segments", "auto_steps", "antialias"], 1.0, 8.0),
		(&["detail", "voxel", "stabilize", "extrusion", "depth", "distance", "scale"], 0.0, 1e8),
	];
	if let Some(p) = s["properties"].as_object_mut() {
		for (l, a, b) in LIMITS {
			for n in l {
				if let Some(x) = p.get_mut(*n).and_then(|x| x.as_object_mut()) {
					x.insert("minimum".into(), json!(a));
					if b < 1e8 {
						x.insert("maximum".into(), json!(b));
					}
				}
			}
		}
	}
	let s = Arc::new(s);
	SCHEMAS.lock().insert(id, s.clone());
	s
}
/// A setting of the brush in hand, or of another one.
pub fn value_of(cx: &Cx, k: Kit, tool: &str, name: &str) -> Json {
	let c = cx.prefs.brushes.case(k);
	if let Some(v) = c.set.get(tool).and_then(|m| m.get(name)).or_else(|| c.all.get(name)) {
		return v.clone();
	}
	if k == Kit::Sculpt
		&& let Some(p) = clay::BRUSHES.iter().find(|b| b.id == tool)
	{
		match name {
			"strength" => return json!(p.strength),
			"falloff" => return json!(p.falloff),
			"spacing" => return json!(p.spacing),
			"front" => return json!(p.front),
			"roundness" => return json!(if tool == "clay_strips" { 0.25 } else { 1.0 }),
			_ => {}
		}
	}
	match (k, name) {
		(Kit::Paint, "strength") => json!(if matches!(tool, "soften" | "smear") { 0.8 } else { 1.0 }),
		(Kit::Paint, "spacing") => json!(0.1),
		(_, "falloff") => json!("smooth"),
		_ => {
			let s = schema(cx, k.command());
			s["properties"][name].get("default").cloned().unwrap_or(Json::Null)
		}
	}
}
pub fn value(cx: &Cx, k: Kit, name: &str) -> Json {
	value_of(cx, k, &cx.prefs.brushes.case(k).tool, name)
}
fn num(cx: &Cx, k: Kit, name: &str) -> f32 {
	value(cx, k, name).as_f64().unwrap_or(0.0) as f32
}
pub fn put(cx: &mut Cx, k: Kit, name: &str, v: Json) {
	let c = cx.prefs.brushes.case_mut(k);
	if k.shared().contains(&name) {
		c.all.insert(name.into(), v);
	} else {
		let t = c.tool.clone();
		c.set.entry(t).or_default().insert(name.into(), v);
	}
}
/// Fields for some settings of the brush in hand.
pub fn fields(cx: &mut Cx, ui: &mut Ui, k: Kit, names: &[&str]) {
	let s = schema(cx, k.command());
	let mut m: Map<String, Json> = names.iter().map(|n| (n.to_string(), value(cx, k, n))).collect();
	let old = m.clone();
	if props::fields(ui, &s, &mut m, names) {
		for (n, v) in m {
			if old.get(&n) != Some(&v) {
				put(cx, k, &n, v);
			}
		}
	}
}
pub fn choose(cx: &mut Cx, k: Kit, id: &str) {
	cx.prefs.brushes.case_mut(k).tool = id.into();
	cx.ctx.request_repaint();
}
fn get(cx: &Cx, k: Kit, w: Setting) -> f32 {
	let c = cx.prefs.brushes.case(k);
	match w {
		Setting::Size if c.by_units => c.units,
		Setting::Size => c.size,
		Setting::Strength => num(cx, k, "strength"),
		Setting::Weight => num(cx, k, "weight"),
		Setting::Detail if cx.prefs.brushes.dynamic => num(cx, k, "detail"),
		Setting::Detail => cx.prefs.brushes.remesh.get("voxel").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
	}
}
fn set(cx: &mut Cx, k: Kit, w: Setting, v: f32) {
	let v64 = (v as f64 * 1e5).round() / 1e5;
	match w {
		Setting::Size => {
			let c = cx.prefs.brushes.case_mut(k);
			if c.by_units { c.units = v.max(1e-6) } else { c.size = v.clamp(1.0, 1000.0) }
		}
		Setting::Strength => put(cx, k, "strength", json!(v64.clamp(0.0, 1.0))),
		Setting::Weight => put(cx, k, "weight", json!(v64.clamp(0.0, 1.0))),
		Setting::Detail if cx.prefs.brushes.dynamic => put(cx, k, "detail", json!(v as f64)),
		Setting::Detail => drop(cx.prefs.brushes.remesh.insert("voxel".into(), json!(v as f64))),
	}
}
/// The two colours change places.
pub fn swap(cx: &mut Cx) {
	let c = color(cx);
	put(cx, Kit::Paint, "color", json!(cx.prefs.brushes.second));
	cx.prefs.brushes.second = c;
}
/// Colour of the paint brush.
pub fn color(cx: &Cx) -> [f32; 4] {
	serde_json::from_value(value(cx, Kit::Paint, "color")).unwrap_or([1.0; 4])
}
/// Parameters of the command for a brush, without its points. `other`: the way Ctrl turns it.
pub fn params(cx: &Cx, k: Kit, tool: &str, other: bool) -> Map<String, Json> {
	let b = &cx.prefs.brushes;
	let c = b.case(k);
	let mut m = c.all.clone();
	m.extend(c.set.get(tool).cloned().unwrap_or_default());
	m.insert(k.key().into(), json!(tool));
	let has = schema(cx, k.command());
	for n in ["strength", "front"] {
		if has["properties"].get(n).is_some() {
			m.insert(n.into(), value_of(cx, k, tool, n));
		}
	}
	let b = &cx.prefs.brushes;
	let flip = |n: usize| cx.s.doc.get_value(["scene/tools/mirror_x", "scene/tools/mirror_y", "scene/tools/mirror_z"][n]).ok().and_then(|v| v.as_bool()).unwrap_or(false);
	match k {
		Kit::Weight => {
			let t = match tool {
				"subtract" if other => "add",
				"lighten" if other => "darken",
				"darken" if other => "lighten",
				t @ ("blur" | "average") => t,
				_ if other => "subtract",
				t => t,
			};
			m.insert("mode".into(), json!(t));
			m.insert("posed".into(), json!(true));
		}
		Kit::Sculpt => {
			m.insert("mirror".into(), json!([flip(0), flip(1), flip(2)]));
			if other {
				m.insert("invert".into(), json!(!m.get("invert").and_then(|v| v.as_bool()).unwrap_or(false)));
			}
			// masks, sets and things that hold on to the surface leave the triangles alone
			let keeps = clay::BRUSHES.iter().find(|x| x.id == tool).is_some_and(|x| x.brush.anchored() || matches!(x.brush, clay::Brush::Mask | clay::Brush::FaceSets | clay::Brush::Cloth));
			if !b.dynamic || keeps {
				m.remove("detail");
			}
		}
		Kit::Paint => {
			m.insert("mirror".into(), json!([flip(0), flip(1), flip(2)]));
			if other {
				m.insert("color".into(), json!(b.second));
				if let Some(v) = m.get("value").and_then(|v| v.as_f64()).or(Some(1.0)) {
					m.insert("value".into(), json!(1.0 - v));
				}
			}
			for (n, (on, v)) in &b.maps {
				if n == "base_color" && !on {
					m.remove("color");
				} else if *on && n != "base_color" {
					m.insert(n.clone(), v.clone());
				}
			}
			if let Some(p) = cx.clone_from {
				m.insert("source".into(), json!(p));
			}
			m.remove("tolerance");
			m.remove("area");
			m.remove("form");
		}
	}
	m
}
/// Only the parameters a command has.
fn only(cx: &Cx, id: &'static str, m: Map<String, Json>) -> Map<String, Json> {
	let s = schema(cx, id);
	m.into_iter().filter(|(k, _)| s["properties"].get(k).is_some()).collect()
}

// ---- the mouse
struct Hand {
	at: Pos2,
	/// movements since the last picture, with the pressure of a pen
	way: Vec<(Pos2, f32)>,
	force: f32,
	m: Modifiers,
	pressed: bool,
	down: bool,
	stop: bool,
	enter: bool,
}
fn hand(ui: &Ui, middle: Pos2, force: f32) -> Hand {
	ui.input(|i| {
		let mut f = force;
		let mut way = Vec::new();
		for e in &i.events {
			match e {
				Event::Touch { force: Some(x), .. } => f = *x,
				Event::PointerMoved(p) => way.push((*p, f)),
				Event::PointerButton { pos, pressed: true, button: egui::PointerButton::Primary, .. } => way = vec![(*pos, f)],
				_ => {}
			}
		}
		Hand {
			at: i.pointer.latest_pos().unwrap_or(middle),
			way,
			force: f,
			m: i.modifiers,
			pressed: i.pointer.primary_pressed(),
			down: i.pointer.primary_down(),
			stop: i.pointer.secondary_pressed() || i.key_pressed(Key::Escape),
			enter: i.key_pressed(Key::Enter),
		}
	})
}
/// The object the brushes of this mode work on.
pub fn worked(cx: &Cx) -> Option<(Kit, Id<Object>)> {
	let k = kit(cx.s.mode)?;
	let o = cx.active()?;
	cx.s.doc.meshes.get(cx.s.doc.objects.get(o)?.data_id()?)?;
	Some((k, o))
}
/// The surface under a point of the screen, in the space of the object.
fn under(cx: &mut Cx, vp: &Vp, at: Pos2, o: Id<Object>, inv: &Mat4) -> Option<Under> {
	let (a, d) = vp.ray(at);
	live::under(&mut cx.s, o, inv.transform_point3(a), inv.transform_vector3(d).normalize_or(Vec3::NEG_Z), vp.ortho())
}
/// Units of the object per point of the screen, at a place in the world.
fn unit(vp: &Vp, w: Vec3, inv: &Mat4) -> f32 {
	let k = r3d_core::decompose(*inv).0.abs();
	vp.unit(w) * (k.x * k.y * k.z).cbrt()
}

fn hook(cx: &mut Cx, ui: &mut Ui, resp: &egui::Response, vp: &Vp, _: &View) -> bool {
	let Some((k, o)) = worked(cx) else { return false };
	let g = Ground::View(vp, o);
	if cx.dial.is_some() || cx.stroke.is_some() {
		return go_on(cx, ui, resp, &g);
	}
	if !resp.contains_pointer() || ui.text_edit_focused() {
		return false;
	}
	let h = hand(ui, vp.rect.center(), 1.0);
	let inv = g.inv(cx);
	let hit = under(cx, vp, h.at, o, &inv);
	cx.hover = hit.map(|u| {
		let m = inv.inverse();
		let w = m.transform_point3(u.p);
		let one = unit(vp, w, &inv);
		Hover { owner: resp.id, p: u.p, n: u.n, r: radius(cx, k, one), unit: one }
	});
	if view_keys(cx, vp, resp.id, k, o, h.at, hit) {
		return true;
	}
	if resp.clicked_by(egui::PointerButton::Secondary) && !h.m.any() && !cx.muted {
		cx.picker = Some((resp.id, h.at));
		return true;
	}
	if stencil_mouse(cx, resp, vp, k, h.m) {
		return true;
	}
	begin(cx, resp, &g, &h)
}
/// The same for a picture that lies flat. True when the brush took the mouse.
pub fn flat(cx: &mut Cx, ui: &mut Ui, resp: &egui::Response, on: Rect, size: V2, target: Json) -> bool {
	let g = Ground::Flat(on, size);
	cx.flat_target = target;
	if cx.dial.is_some() || cx.stroke.is_some() {
		return go_on(cx, ui, resp, &g);
	}
	if !resp.contains_pointer() || ui.text_edit_focused() {
		return false;
	}
	let h = hand(ui, on.center(), 1.0);
	keys(cx, resp.id, Kit::Paint, h.at, size.x / on.width().max(1.0));
	if cx.dial.is_some() {
		return true;
	}
	if cx.press("S") || cx.press("Shift+X") {
		pick(cx, &g, h.at);
	}
	if resp.clicked_by(egui::PointerButton::Secondary) && !h.m.any() && !cx.muted {
		cx.picker = Some((resp.id, h.at));
		return true;
	}
	begin(cx, resp, &g, &h)
}
/// Radius in units of the object, where a point of the screen is `one` units long.
fn radius(cx: &Cx, k: Kit, one: f32) -> f32 {
	let c = cx.prefs.brushes.case(k);
	if c.by_units { c.units } else { c.size * one }
}
/// Keys all kinds of brushes share.
fn keys(cx: &mut Cx, owner: egui::Id, k: Kit, at: Pos2, one: f32) {
	let mut l = vec![("F", Setting::Size), ("Shift+F", Setting::Strength)];
	if k == Kit::Weight {
		l.push(("Ctrl+F", Setting::Weight));
	}
	if k == Kit::Sculpt {
		l.extend([("R", Setting::Detail), ("Shift+R", Setting::Detail)]);
	}
	for (key, what) in l {
		if cx.press(key) {
			let old = get(cx, k, what);
			let r = match what {
				Setting::Size if cx.prefs.brushes.case(k).by_units => old / one,
				Setting::Size => old,
				Setting::Detail => (old / one).max(4.0),
				_ => old * 100.0,
			};
			cx.brushing = true;
			cx.dial = Some(Dial { owner, kit: k, what, center: at - V2::new(r, 0.0), old, unit: one });
			return;
		}
	}
	for (key, f) in [("[", 1.0 / 1.2), ("]", 1.2)] {
		if cx.press(key) {
			let v = get(cx, k, Setting::Size) * f;
			set(cx, k, Setting::Size, v);
		}
	}
	for t in tools(k).iter().filter(|t| !t.key.is_empty()) {
		if cx.press(t.key) {
			if let Does::Shape(..) = t.does {
				// for once, then the brush again
				cx.once = Some(t.id);
			} else {
				choose(cx, k, t.id);
			}
		}
	}
	if cx.press("Shift+Space") {
		cx.picker = Some((owner, at));
	}
	if k == Kit::Paint && cx.press("X") {
		swap(cx);
	}
	if cx.press("E") {
		// the next way to make a stroke
		let l = props::choices(&schema(cx, k.command()), "method");
		let now = value(cx, k, "method");
		let i = l.iter().position(|x| now == json!(x)).unwrap_or(0);
		if let Some(n) = l.get((i + 1) % l.len().max(1)) {
			put(cx, k, "method", json!(n));
			cx.say(format!("{}: {}", tr("Method"), tr(&props::nice(n))));
		}
	}
}
fn view_keys(cx: &mut Cx, vp: &Vp, owner: egui::Id, k: Kit, o: Id<Object>, at: Pos2, hit: Option<Under>) -> bool {
	let one = cx.hover.map_or(0.01, |h| h.unit);
	keys(cx, owner, k, at, one);
	if cx.dial.is_some() {
		return true;
	}
	match k {
		Kit::Weight => weights::keys(cx, hit),
		Kit::Sculpt => {
			for (key, m) in [("A", "Mask"), ("W", "Face Sets")] {
				if cx.press(key) {
					cx.popup = Some((m.into(), at));
				}
			}
			if cx.press("Ctrl+D") {
				toggle_dynamic(cx);
			}
			if let Some(u) = hit {
				for (key, id, p) in [
					("H", "sculpt.hide", json!({ "what": "others", "face_set": u.set })),
					("Shift+H", "sculpt.hide", json!({ "what": "set", "face_set": u.set })),
					("Ctrl+W", "sculpt.face_set_edit", json!({ "op": "grow", "face_set": u.set })),
					("Ctrl+Alt+W", "sculpt.face_set_edit", json!({ "op": "shrink", "face_set": u.set })),
				] {
					if cx.press(key) {
						cx.run(id, p);
					}
				}
			}
			for (key, d) in [("PageUp", 1), ("PageDown", -1)] {
				if cx.press(key) {
					let l = level(cx, o).map_or(0, |l| l.0) as i64 + d;
					set_level(cx, o, l);
				}
			}
			for n in 0..=5 {
				if cx.press(&format!("Ctrl+{n}")) {
					set_level(cx, o, n);
				}
			}
			cx.hint = tr("Left: sculpt, Ctrl: the other way, Shift: smooth, F: size, Shift+F: strength, right: brushes, B: box mask, Shift+Ctrl: lasso mask, A: mask, W: face sets").into();
		}
		Kit::Paint => {
			if cx.press("S") || cx.press("Shift+X") {
				pick(cx, &Ground::View(vp, o), at);
			}
			if cx.press("Shift+K") {
				let mut p = only(cx, "paint.fill", params(cx, k, "draw", false));
				p.insert("area".into(), json!("all"));
				cx.run("paint.fill", Json::Object(p));
			}
			if cx.press("M") {
				let v = value(cx, k, "selected").as_bool().unwrap_or(false);
				put(cx, k, "selected", json!(!v));
			}
			cx.hint = tr("Left: paint, Ctrl: the other colour, Shift: soften, F: size, Shift+F: strength, S: pick a colour, X: swap colours, Shift+K: fill, right: brushes").into();
		}
	}
	false
}
/// Level that is sculpted, and how many there are.
pub fn level(cx: &Cx, o: Id<Object>) -> Option<(usize, usize)> {
	let ob = cx.s.doc.objects.get(o)?;
	let (_, l) = r3d_paint::multires::on(ob)?;
	let n = cx.s.doc.meshes.get(ob.data_id::<Mesh>()?)?.multires.levels.len();
	Some((l.min(n), n))
}
pub fn set_level(cx: &mut Cx, o: Id<Object>, l: i64) {
	let (Some((i, _)), Some((_, n))) = (cx.s.doc.objects.get(o).and_then(r3d_paint::multires::on), level(cx, o)) else { return };
	let p = format!("{}/modifiers/{i}/params", cx.path(o));
	let l = l.clamp(0, n as i64);
	cx.begin("Sculpt Level");
	for k in ["sculpt_levels", "levels"] {
		cx.set(&format!("{p}/{k}"), &Value::Int(l));
	}
	cx.commit();
}
pub fn toggle_dynamic(cx: &mut Cx) {
	let on = !cx.prefs.brushes.dynamic;
	cx.prefs.brushes.dynamic = on;
	if on && num(cx, Kit::Sculpt, "detail") <= 0.0 {
		let size = cx.s.active_mesh().ok().and_then(|m| cx.s.doc.meshes.get(m.1)?.bounds()).map_or(1.0, |(a, b)| (b - a).length());
		put(cx, Kit::Sculpt, "detail", json!(((size * 0.01) as f64 * 1e4).round() / 1e4));
	}
	cx.say(format!("{}: {}", tr("Dynamic Topology"), tr(if on { "on" } else { "off" })));
}

/// The left button: a stroke, an outline, a click with a tool.
fn begin(cx: &mut Cx, resp: &egui::Response, g: &Ground, h: &Hand) -> bool {
	if !h.pressed || !resp.is_pointer_button_down_on() || cx.muted {
		// a drag that began beside the mesh does nothing, instead of drawing a box
		return h.down && resp.is_pointer_button_down_on();
	}
	let k = if let Ground::Flat(..) = g { Kit::Paint } else { kit(cx.s.mode).unwrap() };
	if k == Kit::Weight && h.m.alt && let Ground::View(vp, _) = g {
		weights::bone(cx, vp, h.at);
		return true;
	}
	let mut t = tool(k, cx.once.take().unwrap_or(&cx.prefs.brushes.case(k).tool.clone()));
	if k == Kit::Sculpt && h.m.shift && h.m.command {
		t = tool(k, "#mask_lasso");
	} else if t.does == Does::Stroke && h.m.shift {
		t = tool(k, k.soft());
	}
	if k == Kit::Paint && t.id == "clone" && h.m.command {
		// where to copy from
		cx.clone_from = spot(cx, g, h.at).map(|p| p.to_array());
		return true;
	}
	cx.commit();
	let inv = g.inv(cx);
	let mut s = Stroke {
		owner: resp.id,
		base: cx.s.snapshot(),
		kit: k,
		inv,
		points: Vec::new(),
		pressure: Vec::new(),
		force: h.force,
		last: h.at,
		depth: None,
		params: Map::new(),
		label: tr(t.label).into(),
		does: Doing::Again,
	};
	match t.does {
		Does::Pick => {
			pick(cx, g, h.at);
			return true;
		}
		Does::Fill => {
			let Some(p) = spot(cx, g, h.at) else { return true };
			let mut m = params(cx, k, "draw", h.m.command);
			for n in ["tolerance", "area"] {
				let v = value(cx, k, n);
				if !v.is_null() {
					m.insert(n.into(), v);
				}
			}
			let mut m = only(cx, "paint.fill", m);
			m.insert("point".into(), json!(p.to_array()));
			aim(cx, g, &mut m);
			cx.run("paint.fill", Json::Object(m));
			return true;
		}
		Does::Gradient => {
			s.params = params(cx, k, "draw", h.m.command);
			s.does = Doing::Gradient { from: spot(cx, g, h.at), to: None, line: [h.at; 2] };
		}
		Does::Shape(what, form) => {
			let what = match what {
				"mask" if h.m.command && !h.m.shift => "unmask",
				"hide" if h.m.command => "show_only",
				w => w,
			};
			let m = params(cx, k, "draw", false);
			s.params = [("what".to_string(), json!(what)), ("outline".into(), json!(if form == Form::Line { "line" } else { "polygon" })), ("mirror".into(), m["mirror"].clone())].into_iter().collect();
			s.does = Doing::Shape { form, line: vec![h.at] };
		}
		Does::Stroke => {
			s.params = params(cx, k, t.id, h.m.command);
			if s.params.get("texture").is_some_and(|t| t["mapping"] == "stencil") && let Ground::View(vp, _) = g {
				s.params["texture"]["matrix"] = json!(stencil_matrix(cx, vp, &inv).to_cols_array());
			}
			let floats = k == Kit::Sculpt && clay::BRUSHES.iter().find(|b| b.id == t.id).is_some_and(|b| b.brush.floats());
			if k != Kit::Weight {
				s.does = Doing::Live { live: None, floats };
			}
			if !feed(cx, g, &mut s, &h.way, h.at) {
				give_up(cx, s);
				return true;
			}
		}
	}
	cx.stroke = Some(s);
	cx.brushing = true;
	true
}
/// Once per picture, after all editors: a stroke whose editor is gone is over.
pub fn watch(cx: &mut Cx) {
	if std::mem::take(&mut cx.brushing) {
		return;
	}
	cx.dial = None;
	if let Some(s) = cx.stroke.take() {
		give_up(cx, s);
	}
}
/// How one looks at the surface, and what is painted on.
fn aim(cx: &Cx, g: &Ground, m: &mut Map<String, Json>) {
	if let Ground::Flat(..) = g
		&& let Some(t) = cx.flat_target.as_object()
	{
		m.extend(t.clone());
		for n in ["front", "mirror", "radial"] {
			m.remove(n);
		}
	}
}
/// A place on the surface or in the picture.
fn spot(cx: &mut Cx, g: &Ground, at: Pos2) -> Option<Vec3> {
	match g {
		Ground::View(vp, o) => {
			let inv = g.inv(cx);
			under(cx, vp, at, *o, &inv).map(|u| u.p)
		}
		Ground::Flat(r, size) => {
			let q = (at - r.min) / r.size() * *size;
			Some(Vec3::new(q.x, q.y, 0.0))
		}
	}
}
fn pick(cx: &mut Cx, g: &Ground, at: Pos2) {
	let Some(p) = spot(cx, g, at) else { return };
	let mut m = Map::new();
	aim(cx, g, &mut m);
	m.insert("point".into(), json!(p.to_array()));
	let Some(r) = cx.run("paint.pick", Json::Object(m)) else { return };
	if let Some(c) = r.get("color").filter(|c| c.is_array()) {
		put(cx, Kit::Paint, "color", c.clone());
	}
	for (n, (on, v)) in &mut cx.prefs.brushes.maps {
		if let Some(x) = r.get(n).filter(|_| *on) {
			*v = x.clone();
		}
	}
}
fn short(p: Vec3) -> [f64; 3] {
	p.to_array().map(|x| (x as f64 * 1e6).round() / 1e6)
}
/// Give new movements to the brush. False when that is not possible; the stroke is over then.
fn feed(cx: &mut Cx, g: &Ground, s: &mut Stroke, way: &[(Pos2, f32)], at: Pos2) -> bool {
	let still = [(at, s.force)];
	let way = if way.is_empty() { &still[..] } else { way };
	let mut new = false;
	for (p, f) in way {
		s.force = *f;
		let first = s.points.is_empty();
		let local = match (g, &s.does) {
			(Ground::Flat(..), _) => spot(cx, g, *p),
			(Ground::View(vp, o), does) => {
				let (a, d) = vp.ray(*p);
				let (a, d) = (s.inv.transform_point3(a), s.inv.transform_vector3(d).normalize_or(Vec3::NEG_Z));
				let hit = match does {
					Doing::Live { live: Some(l), floats } => (!floats).then(|| l.hit(a, d, vp.ortho())).flatten().map(|h| h.p),
					_ => live::under(&mut cx.s, *o, a, d, vp.ortho()).map(|u| u.p),
				};
				match (hit, s.depth) {
					(Some(h), _) => Some(h),
					// beside the mesh, or in the air: on a plane that faces the viewer
					(None, Some(w)) => vp.plane(*p, w, vp.forward()).map(|w| s.inv.transform_point3(w)),
					(None, None) => None,
				}
			}
		};
		let Some(local) = local else { continue };
		if let Ground::View(vp, _) = g {
			let w = s.inv.inverse().transform_point3(local);
			if s.depth.is_none() {
				s.params.insert("radius".into(), json!(radius(cx, s.kit, unit(vp, w, &s.inv))));
				if s.kit == Kit::Weight {
					if s.params.remove("front").is_some_and(|f| f == json!(true)) {
						let f = s.inv.transform_vector3(if vp.ortho() { -vp.forward() } else { vp.lens.position() - w }).normalize_or(Vec3::Z);
						s.params.insert("facing".into(), json!(f.to_array()));
					}
				} else if vp.ortho() {
					s.params.insert("sight".into(), json!(s.inv.transform_vector3(vp.forward()).normalize_or(Vec3::NEG_Z).to_array()));
				} else {
					s.params.insert("eye".into(), json!(s.inv.transform_point3(vp.lens.position()).to_array()));
				}
			}
			let stays = s.depth.is_some() && matches!(s.does, Doing::Live { floats: true, .. });
			if !stays {
				s.depth = Some(w);
			}
		} else if first && let Ground::Flat(r, size) = g {
			let one = size.x / r.width().max(1.0);
			s.params.insert("radius".into(), json!(cx.prefs.brushes.paint.size * one));
			let mut m = std::mem::take(&mut s.params);
			aim(cx, g, &mut m);
			s.params = m;
		}
		let q = short(local);
		if matches!(s.does, Doing::Again) && (s.points.last() == Some(&q) || !first && p.distance(s.last) <= 3.0) {
			continue;
		}
		if let Doing::Live { live, .. } = &mut s.does {
			if live.is_none() {
				let v = Json::Object(s.params.clone());
				let made = if s.kit == Kit::Sculpt { serde_json::from_value(v).map_err(Into::into).and_then(|a| Live::sculpt(&mut cx.s, &a)) } else { serde_json::from_value(v).map_err(Into::into).and_then(|a| Live::paint(&mut cx.s, &a)) };
				match made {
					Ok(l) => *live = Some(l),
					Err(e) => {
						cx.fail(format!("{e:#}"));
						return false;
					}
				}
			}
			live.as_mut().unwrap().feed(Vec3::from(q.map(|x| x as f32)), *f);
		}
		s.points.push(q);
		s.pressure.push((*f as f64 * 1e3).round() / 1e3);
		s.last = *p;
		new = true;
	}
	if !new {
		return true;
	}
	match &mut s.does {
		Doing::Live { live: Some(l), .. } => l.show(&mut cx.s),
		Doing::Again => {
			cx.s.restore(s.base.clone());
			let id = s.kit.command();
			let p = weights::finish(cx, only(cx, id, s.whole()));
			if !cx.live(&s.label, id, Json::Object(p)) {
				return false;
			}
		}
		_ => {}
	}
	true
}
impl Stroke {
	/// Parameters with the points.
	fn whole(&self) -> Map<String, Json> {
		let mut m = self.params.clone();
		m.insert("points".into(), json!(self.points));
		if self.pressure.iter().any(|p| *p != 1.0) {
			m.insert("pressure".into(), json!(self.pressure));
		}
		m
	}
}
/// Everything as it was before the stroke.
fn give_up(cx: &mut Cx, s: Stroke) {
	if let Doing::Live { live: Some(l), .. } = s.does {
		l.cancel(&mut cx.s);
	}
	cx.s.restore(s.base);
	cx.forget();
	cx.muted = true;
}
fn go_on(cx: &mut Cx, ui: &mut Ui, resp: &egui::Response, g: &Ground) -> bool {
	let h = hand(ui, resp.rect.center(), cx.stroke.as_ref().map_or(1.0, |s| s.force));
	if let Some(d) = cx.dial {
		if d.owner != resp.id {
			return true;
		}
		cx.brushing = true;
		turn(cx, ui, d, &h);
		return true;
	}
	let Some(mut s) = cx.stroke.take() else { return false };
	if s.owner != resp.id {
		// another view has the mouse
		cx.stroke = Some(s);
		return true;
	}
	cx.brushing = true;
	cx.presses.clear();
	ui.ctx().request_repaint();
	if h.stop {
		give_up(cx, s);
		return true;
	}
	match &mut s.does {
		Doing::Shape { form, line } => {
			let far = line.last().is_none_or(|p| p.distance(h.at) > 3.0);
			match form {
				Form::Lasso if far => line.push(h.at),
				Form::Box | Form::Line => {
					line.truncate(1);
					line.push(h.at);
				}
				_ => {}
			}
		}
		Doing::Gradient { to, line, .. } => {
			line[1] = h.at;
			*to = spot(cx, g, h.at).or(*to);
		}
		_ => {
			if h.down && !feed(cx, g, &mut s, &h.way, h.at) {
				give_up(cx, s);
				return true;
			}
		}
	}
	if h.down {
		cx.stroke = Some(s);
		return true;
	}
	finish(cx, g, s, &h);
	true
}
fn finish(cx: &mut Cx, g: &Ground, mut s: Stroke, h: &Hand) {
	match std::mem::replace(&mut s.does, Doing::Again) {
		Doing::Again => cx.commit(),
		Doing::Live { live, .. } => {
			let Some(l) = live else { return };
			if l.finish(&mut cx.s) == 0 {
				cx.s.restore(s.base);
				return;
			}
			let p = Json::Object(only(cx, s.kit.command(), s.whole()));
			cx.s.commit(&s.label, s.base);
			cx.s.log.push(Logged { id: s.kit.command().into(), params: p, error: None });
			cx.ctx.request_repaint();
		}
		Doing::Gradient { from, to, line } => {
			let (Some(a), Some(b)) = (from, to) else { return };
			if line[0].distance(line[1]) < 3.0 {
				return;
			}
			let mut m = only(cx, "paint.gradient", s.params);
			m.insert("from".into(), json!(short(a)));
			m.insert("to".into(), json!(short(b)));
			m.insert("form".into(), json!(value(cx, Kit::Paint, "form").as_str().unwrap_or("linear")));
			aim(cx, g, &mut m);
			cx.run("paint.gradient", Json::Object(m));
		}
		Doing::Shape { form, mut line } => {
			let Ground::View(vp, _) = g else { return };
			if form == Form::Box && line.len() == 2 {
				let r = Rect::from_two_pos(line[0], line[1]);
				line = vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()];
			}
			if form == Form::Line && h.m.shift && line.len() == 2 {
				// steps of 15 degrees
				let d = line[1] - line[0];
				let a = (d.angle() / 15f32.to_radians()).round() * 15f32.to_radians();
				line[1] = line[0] + V2::angled(a) * d.length();
			}
			if Rect::from_points(&line).size().max_elem() < 4.0 {
				return;
			}
			let l: Vec<[f64; 3]> = line.iter().map(|p| { let (a, d) = vp.ray(*p); short(s.inv.transform_point3(a + d * if vp.ortho() { 0.0 } else { vp.lens.focus.max(1.0) })) }).collect();
			let mut m = s.params;
			m.insert("points".into(), json!(l));
			if vp.ortho() {
				m.insert("sight".into(), json!(s.inv.transform_vector3(vp.forward()).normalize_or(Vec3::NEG_Z).to_array()));
			} else {
				m.insert("eye".into(), json!(s.inv.transform_point3(vp.lens.position()).to_array()));
			}
			cx.run("sculpt.gesture", Json::Object(m));
		}
	}
}
/// The mouse turns a setting.
fn turn(cx: &mut Cx, ui: &Ui, d: Dial, h: &Hand) {
	let far = h.at.distance(d.center);
	let v = match d.what {
		Setting::Size if cx.prefs.brushes.case(d.kit).by_units => far * d.unit,
		Setting::Size => far,
		Setting::Detail => far * d.unit,
		_ => far / 100.0,
	};
	set(cx, d.kit, d.what, if h.stop { d.old } else { v });
	if h.stop {
		cx.muted = true;
	}
	if h.stop || h.pressed || h.enter {
		cx.dial = None;
		// this click does not paint
		cx.muted = true;
	}
	cx.presses.clear();
	ui.ctx().request_repaint();
}

// ---- stencils
fn uses_stencil(cx: &Cx, k: Kit) -> bool {
	let t = value(cx, k, "texture");
	t["mapping"] == "stencil" && t["name"].as_str().is_some_and(|n| !n.is_empty())
}
/// From the object to the picture that lies over the view, 0 to 1.
fn stencil_matrix(cx: &Cx, vp: &Vp, inv: &Mat4) -> Mat4 {
	let [x, y, r, a] = cx.prefs.brushes.stencil;
	let half = vp.rect.size() * 0.5;
	let c = Vec3::new((x * 2.0 - 1.0) * half.x, (1.0 - y * 2.0) * half.y, 0.0);
	let h = picture_shape(cx) * r;
	Mat4::from_translation(Vec3::new(0.5, 0.5, 0.0)) * Mat4::from_scale(Vec3::new(0.5 / h.x, 0.5 / h.y, 1.0)) * Mat4::from_rotation_z(-a.to_radians()) * Mat4::from_translation(-c) * Mat4::from_scale(Vec3::new(half.x, half.y, 1.0)) * vp.matrix() * inv.inverse()
}
/// Width and height of the texture of the brush, the longer side 1.
fn picture_shape(cx: &Cx) -> V2 {
	let t = kit(cx.s.mode).map(|k| value(cx, k, "texture")).unwrap_or_default();
	let i = t["name"].as_str().and_then(|n| cx.s.doc.images.get(cx.s.doc.find::<r3d_core::Image>(n)?));
	i.filter(|i| i.width > 0 && i.height > 0).map_or(V2::splat(1.0), |i| { let v = V2::new(i.width as f32, i.height as f32); v / v.max_elem() })
}
/// The right button moves the stencil, with Shift its size, with Ctrl its angle.
fn stencil_mouse(cx: &mut Cx, resp: &egui::Response, vp: &Vp, k: Kit, m: Modifiers) -> bool {
	if !uses_stencil(cx, k) || !resp.dragged_by(egui::PointerButton::Secondary) {
		return false;
	}
	let d = resp.drag_delta();
	let s = &mut cx.prefs.brushes.stencil;
	if m.shift {
		s[2] = (s[2] * (1.0 - d.y * 0.006)).clamp(8.0, 4000.0);
	} else if m.command {
		s[3] += d.x * 0.5;
	} else {
		s[0] += d.x / vp.rect.width();
		s[1] += d.y / vp.rect.height();
	}
	true
}
/// The texture of a brush as a picture, dark is transparent.
fn tip_picture(cx: &Cx, t: &Json) -> Option<TextureHandle> {
	let mut t: Texture = serde_json::from_value(t.clone()).ok()?;
	if t.name.is_empty() {
		return None;
	}
	(t.mapping, t.scale, t.angle, t.matrix) = (Default::default(), 1.0, 0.0, Vec::new());
	let stamp = cx.s.doc.find::<r3d_core::Image>(&t.name).map_or(0, |i| cx.s.doc.stamp_of(i.into()));
	let key = egui::Id::unique(("brush texture", serde_json::to_string(&t).ok()?, stamp));
	if let Some(h) = cx.ctx.data(|d| d.get_temp::<TextureHandle>(key)) {
		return Some(h);
	}
	let tip = Tip::new(&t, &cx.s.doc).ok()?;
	const N: usize = 128;
	let px = (0..N * N).map(|i| { let q = glam::Vec2::new((i % N) as f32 + 0.5, (i / N) as f32 + 0.5) / N as f32 * 2.0 - 1.0; Color32::from_white_alpha((tip.at(glam::Vec2::new(q.x, -q.y), Vec3::ZERO, glam::Vec2::X) * 255.0) as u8) }).collect();
	let h = cx.ctx.load_texture("brush texture", egui::ColorImage::new([N, N], px), Default::default());
	cx.ctx.data_mut(|d| d.insert_temp(key, h.clone()));
	Some(h)
}

// ---- what is drawn over the view
fn tone(cx: &Cx, k: Kit, m: Modifiers) -> Color32 {
	match k {
		Kit::Weight => weights::tone(num(cx, k, "weight")).lerp_to_gamma(Color32::WHITE, 0.45),
		Kit::Paint => Color32::WHITE,
		Kit::Sculpt if m.shift => Color32::from_rgb(150, 220, 150),
		Kit::Sculpt if m.command != value(cx, k, "invert").as_bool().unwrap_or(false) => Color32::from_rgb(130, 180, 255),
		Kit::Sculpt => Color32::from_rgb(255, 160, 140),
	}
}
pub fn paint_color(c: [f32; 4]) -> Color32 {
	let v = r3d_paint::stroke::encode(Vec4::from(c)).clamp(Vec4::ZERO, Vec4::ONE) * 255.0;
	Color32::from_rgb(v.x as u8, v.y as u8, v.z as u8)
}
fn ring(p: &egui::Painter, c: Pos2, r: f32, k: Color32) {
	p.circle_stroke(c, r, Line::new(2.6, Color32::from_black_alpha(130)));
	p.circle_stroke(c, r, Line::new(1.3, k));
}
pub fn front(cx: &mut Cx, ui: &mut Ui, resp: &egui::Response, vp: &Vp, s: &EvalScene) {
	let Some((k, o)) = worked(cx) else {
		cx.picker = None;
		return;
	};
	picker(cx, ui, k, vp.rect, resp.id);
	let p = ui.painter_at(vp.rect);
	if uses_stencil(cx, k) && let Some(t) = tip_picture(cx, &value(cx, k, "texture")) {
		let [x, y, r, a] = cx.prefs.brushes.stencil;
		let c = vp.rect.min + vp.rect.size() * V2::new(x, y);
		let h = picture_shape(cx) * r;
		let mut m = egui::Mesh::with_texture(t.id());
		m.add_rect_with_uv(Rect::from_center_size(c, h * 2.0), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::from_white_alpha(70));
		m.rotate(egui::emath::Rot2::from_angle(-a.to_radians()), c);
		p.add(m);
	}
	let world = s.world.matrix(o);
	if let Some(q) = cx.clone_from.filter(|_| k == Kit::Paint && cx.prefs.brushes.paint.tool == "clone").and_then(|q| vp.at(world.transform_point3(q.into()))) {
		ring(&p, q, 6.0, Color32::from_rgb(120, 220, 255));
		p.line_segment([q - V2::X * 9.0, q + V2::X * 9.0], Line::new(1.0, Color32::WHITE));
		p.line_segment([q - V2::Y * 9.0, q + V2::Y * 9.0], Line::new(1.0, Color32::WHITE));
	}
	if marks(cx, ui, resp, &p) {
		return;
	}
	if !resp.contains_pointer() && cx.stroke.is_none() {
		return;
	}
	let Some(at) = ui.input(|i| i.pointer.latest_pos()) else { return };
	let m = ui.input(|i| i.modifiers);
	let t = tool(k, cx.once.unwrap_or(&cx.prefs.brushes.case(k).tool));
	ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
	if t.does != Does::Stroke && !m.shift {
		return;
	}
	let c = tone(cx, k, m);
	match cx.hover.filter(|h| h.owner == resp.id && cx.stroke.is_none()) {
		Some(h) => {
			// a ring that lies on the surface
			let (q, n) = (world.transform_point3(h.p), glam::Mat3::from_mat4(world).inverse().transpose() * h.n);
			let n = n.normalize_or(Vec3::Z);
			let r = h.r * vp.unit(q) / h.unit;
			let x = n.any_orthonormal_vector();
			let y = n.cross(x);
			let l: Vec<Pos2> = (0..=64).filter_map(|i| { let a = i as f32 / 64.0 * std::f32::consts::TAU; vp.at(q + (x * a.cos() + y * a.sin()) * r) }).collect();
			p.line(l.clone(), Line::new(2.6, Color32::from_black_alpha(130)));
			p.line(l, Line::new(1.3, c));
			if let (Some(a), Some(b)) = (vp.at(q), vp.at(q + n * r * 0.45)) {
				p.line_segment([a, b], Line::new(1.2, c));
			}
			// where the mirrored brushes are
			let flip = params(cx, k, t.id, false);
			let mirror: [bool; 3] = flip.get("mirror").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
			let radial: [u32; 3] = flip.get("radial").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or([1; 3]);
			for m in r3d_paint::stroke::copies(mirror, radial).into_iter().skip(1).take(64) {
				if let Some(a) = vp.at(world.transform_point3(m * h.p)) {
					p.circle_filled(a, 2.4, c);
				}
			}
		}
		None => {
			let r = if cx.prefs.brushes.case(k).by_units { cx.hover.map_or(0.0, |h| cx.prefs.brushes.case(k).units / h.unit) } else { cx.prefs.brushes.case(k).size };
			ring(&p, at, r, c);
		}
	}
	if k == Kit::Paint {
		p.circle(at, 3.0, paint_color(if m.command { cx.prefs.brushes.second } else { color(cx) }), Line::new(1.0, Color32::BLACK));
	} else {
		p.circle_filled(at, 1.8, Color32::WHITE);
	}
}
/// The dial, outlines and lines that are being drawn. True when nothing else belongs there.
fn marks(cx: &Cx, ui: &Ui, resp: &egui::Response, p: &egui::Painter) -> bool {
	if let Some(d) = cx.dial.filter(|d| d.owner == resp.id) {
		let v = get(cx, d.kit, d.what);
		let by = cx.prefs.brushes.case(d.kit).by_units;
		let (r, t) = match d.what {
			Setting::Size if !by => (v, format!("{v:.0} px")),
			Setting::Size | Setting::Detail => (v / d.unit, props::number(v as f64)),
			_ => (v * 100.0, props::number(v as f64)),
		};
		let c = tone(cx, d.kit, Modifiers::NONE);
		if d.what == Setting::Detail {
			// squares of that size
			let n = ((90.0 / r.max(2.0)) as i32).clamp(1, 40);
			let far = n as f32 * r;
			for i in -n..=n {
				let k = i as f32 * r;
				let l = Line::new(1.0, Color32::from_white_alpha(110));
				p.line_segment([d.center + V2::new(k, -far), d.center + V2::new(k, far)], l);
				p.line_segment([d.center + V2::new(-far, k), d.center + V2::new(far, k)], l);
			}
		} else {
			p.circle_filled(d.center, r, c.gamma_multiply(0.22));
			ring(p, d.center, r, Color32::WHITE);
			if d.what != Setting::Size {
				ring(p, d.center, 100.0, Color32::from_white_alpha(120));
			}
		}
		let name = match d.what { Setting::Size => "Size", Setting::Strength => "Strength", Setting::Weight => "Weight", Setting::Detail => "Detail" };
		p.text(d.center - V2::Y * 9.0, Align2::CENTER_CENTER, tr(name), FontId::proportional(11.0), theme::TEXT);
		p.text(d.center + V2::Y * 7.0, Align2::CENTER_CENTER, t, FontId::proportional(15.0), Color32::WHITE);
		return true;
	}
	let Some(s) = cx.stroke.as_ref().filter(|s| s.owner == resp.id) else { return false };
	let white = Line::new(1.4, Color32::from_white_alpha(230));
	match &s.does {
		Doing::Shape { form, line } => {
			let at = ui.input(|i| i.pointer.latest_pos()).unwrap_or(line[0]);
			match form {
				Form::Box => drop(p.rect(Rect::from_two_pos(line[0], at), 0.0, Color32::from_white_alpha(16), white, egui::StrokeKind::Inside)),
				Form::Lasso => drop(p.add(egui::Shape::closed_line(line.clone(), white))),
				Form::Line => {
					// the side that is meant is dark
					let d = (at - line[0]).normalized();
					let n = V2::new(-d.y, d.x) * 3000.0;
					let (a, b) = (line[0] - d * 3000.0, line[0] + d * 3000.0);
					p.add(egui::Shape::convex_polygon(vec![a, b, b + n, a + n], Color32::from_black_alpha(90), Line::NONE));
					p.line_segment([a, b], white);
				}
			}
			true
		}
		Doing::Gradient { line, .. } => {
			p.line_segment(*line, Line::new(3.0, Color32::from_black_alpha(130)));
			p.line_segment(*line, white);
			p.circle(line[0], 5.0, paint_color(color(cx)), white);
			p.circle_stroke(line[1], 5.0, white);
			true
		}
		_ => false,
	}
}
/// The ring in the image editor.
pub fn flat_front(cx: &mut Cx, ui: &mut Ui, resp: &egui::Response, p: &egui::Painter) {
	picker(cx, ui, Kit::Paint, resp.rect, resp.id);
	if marks(cx, ui, resp, p) || !resp.contains_pointer() && cx.stroke.is_none() {
		return;
	}
	let Some(at) = ui.input(|i| i.pointer.latest_pos()) else { return };
	ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
	if tool(Kit::Paint, &cx.prefs.brushes.paint.tool).does == Does::Stroke {
		ring(p, at, cx.prefs.brushes.paint.size, Color32::WHITE);
	}
	p.circle(at, 3.0, paint_color(color(cx)), Line::new(1.0, Color32::BLACK));
}

// ---- pictures of brushes
type Pictures = parking_lot::Mutex<FxHashMap<&'static str, Arc<Vec<u8>>>>;
static PICTURES: LazyLock<Pictures> = LazyLock::new(Default::default);
const SIDE: usize = 56;
static BEGIN: std::sync::Once = std::sync::Once::new();
/// A small picture of what a sculpting brush does. Made in the background, once.
fn picture(ctx: &egui::Context, id: &'static str) -> Option<TextureHandle> {
	BEGIN.call_once(|| {
		let c = ctx.clone();
		rayon::spawn(move || {
			for b in clay::BRUSHES {
				let px = live::preview(b.brush, SIDE);
				PICTURES.lock().insert(b.id, Arc::new(px));
				c.request_repaint();
			}
		});
	});
	let key = egui::Id::unique(("brush picture", id));
	if let Some(h) = ctx.data(|d| d.get_temp::<TextureHandle>(key)) {
		return Some(h);
	}
	let px = PICTURES.lock().get(id).cloned()?;
	let h = ctx.load_texture(id, egui::ColorImage::from_rgb([SIDE, SIDE], &px), Default::default());
	ctx.data_mut(|d| d.insert_temp(key, h.clone()));
	Some(h)
}
/// All pictures anybody asked for are there; pictures of the window wait for that.
pub fn pictures_ready() -> bool {
	!BEGIN.is_completed() || PICTURES.lock().len() == clay::BRUSHES.len()
}
/// A button for a tool. True when it was clicked.
fn button(cx: &Cx, ui: &mut Ui, k: Kit, t: &ToolDef, side: f32) -> bool {
	let on = cx.prefs.brushes.case(k).tool == t.id;
	let (r, resp) = ui.allocate_exact_size(V2::splat(side), Sense::click());
	let p = ui.painter();
	if t.icon.is_empty() {
		match picture(ui.ctx(), t.id) {
			Some(h) => {
				p.add(egui::epaint::RectShape::filled(r.shrink(1.0), 4.0, Color32::WHITE).with_texture(h.id(), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))));
			}
			None => drop(p.text(r.center(), Align2::CENTER_CENTER, t.label.chars().take(2).collect::<String>(), FontId::proportional(side * 0.4), theme::DIM)),
		}
	} else {
		p.rect_filled(r, theme::ROUND, if on { theme::TINT } else if resp.hovered() { theme::FIELD_HOT } else { Color32::TRANSPARENT });
		p.text(r.center(), Align2::CENTER_CENTER, t.icon, FontId::proportional((side * 0.55).min(18.0)), if on { theme::ACCENT } else { theme::TEXT });
	}
	if on || resp.hovered() && t.icon.is_empty() {
		p.rect_stroke(r, theme::ROUND, Line::new(1.5, if on { theme::ACCENT } else { Color32::from_white_alpha(120) }), egui::StrokeKind::Inside);
	}
	let hit = resp.clicked();
	widgets::tip(resp, tr(t.label), t.key, if t.doc.is_empty() { "" } else { tr(t.doc) });
	hit
}
/// All brushes side by side, in as many rows as they need.
fn tray(cx: &mut Cx, ui: &mut Ui, k: Kit, room: f32) {
	let side = if k == Kit::Sculpt { 32.0 } else { 27.0 };
	let most = ((room + 3.0) / (side + 3.0)).floor().clamp(4.0, 18.0) as usize;
	let (strokes, rest): (Vec<&ToolDef>, Vec<&ToolDef>) = tools(k).iter().partition(|t| t.does == Does::Stroke);
	let mut hit = None;
	ui.spacing_mut().item_spacing = V2::splat(3.0);
	// what does something else than strokes has its own row where there are many
	let groups = if strokes.len() + rest.len() <= most { vec![[strokes, rest].concat()] } else { vec![strokes, rest] };
	for l in groups.iter().filter(|l| !l.is_empty()) {
		for l in l.chunks(l.len().div_ceil(l.len().div_ceil(most))) {
			ui.horizontal(|ui| l.iter().for_each(|t| if button(cx, ui, k, t, side) { hit = Some(t.id) }));
		}
	}
	if let Some(id) = hit {
		choose(cx, k, id);
	}
}
/// All brushes at the pointer.
fn picker(cx: &mut Cx, ui: &mut Ui, k: Kit, rect: Rect, owner: egui::Id) {
	let Some((_, at)) = cx.picker.filter(|p| p.0 == owner) else { return };
	let mut hit = None;
	let r = egui::Area::new(ui.scope_id().with("picker")).order(egui::Order::Foreground).fixed_pos(at - V2::new(120.0, 20.0)).constrain_to(rect).show(ui.ctx(), |ui| {
		egui::Frame::popup(ui.style()).show(ui, |ui| {
			ui.set_width(252.0);
			ui.spacing_mut().item_spacing = V2::splat(3.0);
			for l in tools(k).chunks(6) {
				ui.horizontal(|ui| l.iter().for_each(|t| if button(cx, ui, k, t, 39.0) { hit = Some(t.id) }));
			}
			ui.add_space(3.0);
			size_row(cx, ui, k);
			fields(cx, ui, k, &["strength"]);
		});
	});
	let (press, esc, p) = ui.input(|i| (i.pointer.any_pressed(), i.key_pressed(Key::Escape), i.pointer.interact_pos()));
	if let Some(id) = hit {
		choose(cx, k, id);
		cx.picker = None;
	} else if esc || press && !p.is_some_and(|p| r.response.rect.expand(4.0).contains(p)) && !egui::Popup::is_any_open(ui.ctx()) {
		cx.picker = None;
	}
}

// ---- the bar at the bottom, and the panels
pub fn number(ui: &mut Ui, v: &mut f64, name: &str, max: f64, w: f32) -> bool {
	Num { min: Some(if max > 1.0 { 1.0 } else { 0.0 }), max: Some(max), step: (max > 1.0).then_some(1.0), prefix: name, ..Default::default() }.show(ui, v, w).changed()
}
pub fn swatch(ui: &mut Ui, c: &mut [f32; 4], w: f32) -> bool {
	let (_, n) = props::color(ui, *c, false, w);
	if let Some(n) = n {
		*c = n;
	}
	n.is_some()
}
/// The brushes and the settings one needs all the time, at the bottom of an editor. `solid`: on a surface in space.
pub fn bar(cx: &mut Cx, ui: &mut Ui, rect: Rect, at: Pos2, solid: bool, owner: egui::Id, all: bool) -> Option<Rect> {
	if rect.width() < 420.0 {
		return None;
	}
	let k = if solid { worked(cx)?.0 } else { Kit::Paint };
	let r = egui::Area::new(ui.scope_id().with("brush")).pivot(Align2::CENTER_BOTTOM).fixed_pos(at).constrain_to(rect).show(ui.ctx(), |ui| {
		widgets::float().inner_margin(egui::Margin::symmetric(7, 6)).show(ui, |ui| {
			if all {
				tray(cx, ui, k, rect.width() - 32.0);
				ui.add_space(3.0);
			}
			ui.horizontal(|ui| {
				ui.spacing_mut().item_spacing.x = 6.0;
				let t = tool(k, &cx.prefs.brushes.case(k).tool.clone());
				if !all && button(cx, ui, k, t, 26.0) {
					cx.picker = Some((owner, ui.cursor().min - V2::new(0.0, 330.0)));
				}
				ui.label(RichText::new(tr(t.label)).font(FontId::new(12.5, theme::medium())).color(theme::BRIGHT));
				if k == Kit::Weight {
					weights::bar(cx, ui);
				}
				if k == Kit::Paint {
					let mut c = color(cx);
					if swatch(ui, &mut c, 30.0) {
						put(cx, k, "color", json!(c));
					}
					let mut c = cx.prefs.brushes.second;
					if swatch(ui, &mut c, 18.0) {
						cx.prefs.brushes.second = c;
					}
				}
				let by = cx.prefs.brushes.case(k).by_units;
				let mut v = get(cx, k, Setting::Size) as f64;
				let done = if by { Num { min: Some(0.0), prefix: tr("Size"), ..Default::default() }.show(ui, &mut v, 92.0).changed() } else { number(ui, &mut v, tr("Size"), 1000.0, 92.0) };
				if done {
					set(cx, k, Setting::Size, v as f32);
				}
				let mut v = num(cx, k, "strength") as f64;
				if number(ui, &mut v, tr("Strength"), 1.0, 108.0) {
					put(cx, k, "strength", json!(v));
				}
				if k == Kit::Sculpt {
					let inv = value(cx, k, "invert").as_bool().unwrap_or(false);
					let r = widgets::icon_button(ui, if inv { icon::MINUS } else { icon::PLUS }, inv);
					if r.clicked() {
						put(cx, k, "invert", json!(!inv));
					}
					widgets::tip(r, tr("Direction"), "Ctrl", tr("Raise or dig in. Ctrl turns it round while it is held"));
					let r = widgets::icon_button(ui, icon::TRIANGLE, cx.prefs.brushes.dynamic);
					if r.clicked() {
						toggle_dynamic(cx);
					}
					widgets::tip(r, tr("Dynamic Topology"), "", tr("The mesh gets finer where the brush works"));
				}
				if solid {
					widgets::gap(ui);
					ui.spacing_mut().item_spacing.x = 1.0;
					ui.label(RichText::new(icon::FLIP_HORIZONTAL).color(theme::DIM));
					mirrors(cx, ui, k);
				}
			});
		});
	});
	Some(r.response.rect)
}
fn mirrors(cx: &mut Cx, ui: &mut Ui, k: Kit) {
	for (n, a) in [("X", "x"), ("Y", "y"), ("Z", "z")].into_iter().take(if k == Kit::Weight { 1 } else { 3 }) {
		let p = format!("scene/tools/mirror_{a}");
		let on = cx.s.doc.get_value(&p).ok().and_then(|v| v.as_bool()).unwrap_or(false);
		if ui.selectable_label(on, n).on_hover_text(tr("Do the same on the other side")).clicked() {
			cx.set(&p, &Value::Bool(!on));
		}
	}
}
fn size_row(cx: &mut Cx, ui: &mut Ui, k: Kit) {
	let c = cx.prefs.brushes.case(k).clone();
	let mut v = get(cx, k, Setting::Size) as f64;
	let on = labelled(ui, tr("Size"), |ui, w| {
		let w = w - 27.0;
		let done = if c.by_units { Num { min: Some(0.0), ..Default::default() }.show(ui, &mut v, w).changed() } else { number(ui, &mut v, "", 1000.0, w) };
		(done, crate::widgets::icon_button(ui, icon::RULER, c.by_units).on_hover_text(tr("Size in units of the object instead of the screen")).clicked())
	})
	.0;
	if on.0 {
		set(cx, k, Setting::Size, v as f32);
	}
	if on.1 {
		let one = cx.hover.map_or(0.004, |h| h.unit);
		let c = cx.prefs.brushes.case_mut(k);
		if c.by_units {
			c.size = (c.units / one).clamp(1.0, 1000.0);
		} else {
			c.units = c.size * one;
		}
		c.by_units = !c.by_units;
	}
}
fn settings(cx: &mut Cx, ui: &mut Ui) {
	let Some((k, _)) = worked(cx) else { return };
	settings_of(cx, ui, k);
}
pub fn settings_of(cx: &mut Cx, ui: &mut Ui, k: Kit) {
	let t = tool(k, &cx.prefs.brushes.case(k).tool.clone());
	ui.horizontal(|ui| {
		button(cx, ui, k, t, 40.0);
		ui.vertical(|ui| {
			ui.label(RichText::new(tr(t.label)).strong());
			ui.add(egui::Label::new(RichText::new(tr(t.doc)).color(theme::DIM).size(11.0)).wrap());
		});
	});
	match t.does {
		Does::Fill => return fields_of(cx, ui, k, "paint.fill", &["area", "tolerance"]),
		Does::Gradient => return fields_of(cx, ui, k, "paint.gradient", &["form"]),
		Does::Shape(..) | Does::Pick => return,
		Does::Stroke => {}
	}
	size_row(cx, ui, k);
	let own: &[&str] = match (k, t.id) {
		(Kit::Weight, _) => &["weight", "strength", "front"],
		(_, "draw") if k == Kit::Paint => &["strength", "blend", "accumulate", "vary"],
		(_, "soften") => &["strength", "blur"],
		(Kit::Paint, _) => &["strength"],
		(_, "draw") => &["strength", "invert", "accumulate", "toward", "normal_radius", "auto_smooth"],
		(_, "draw_sharp" | "inflate") => &["strength", "invert", "accumulate", "auto_smooth"],
		(_, "clay") => &["strength", "invert", "plane_offset", "normal_radius", "auto_smooth"],
		(_, "clay_strips") => &["strength", "invert", "plane_offset", "roundness", "normal_radius", "auto_smooth"],
		(_, "layer") => &["strength", "invert", "height", "auto_smooth"],
		(_, "blob" | "crease") => &["strength", "invert", "accumulate", "pinch", "auto_smooth"],
		(_, "smooth") => &["strength", "preserve"],
		(_, "flatten" | "fill" | "scrape") => &["strength", "invert", "plane_offset", "normal_radius", "auto_smooth"],
		(_, "multiplane_scrape") => &["strength", "invert", "angle", "auto_smooth"],
		(_, "pinch") => &["strength", "invert", "auto_smooth"],
		(_, "elastic_grab") => &["strength", "elastic", "volume"],
		(_, "snake_hook") => &["strength", "pinch"],
		(_, "pose") => &["strength", "pose", "segments", "pose_smooth"],
		(_, "boundary") => &["strength", "boundary"],
		(_, "cloth") => &["strength", "cloth", "cloth_damping"],
		(_, "mask") => &["strength", "invert", "mask_smooth"],
		(_, "face_sets") => &["face_set"],
		(_, "density") => &["strength"],
		_ => &["strength", "auto_smooth"],
	};
	fields(cx, ui, k, own);
	if t.id == "clone" {
		ui.label(RichText::new(tr(if cx.clone_from.is_some() { "Ctrl+click: copy from another place" } else { "Ctrl+click where to copy from" })).color(theme::DIM));
	}
	ui.add_space(4.0);
	if ui.button(format!("{}  {}", icon::ARROW_COUNTER_CLOCKWISE, tr("Reset Brush"))).clicked() {
		cx.prefs.brushes.case_mut(k).set.remove(t.id);
	}
}
/// Fields of another command that keep their values with the brushes.
fn fields_of(cx: &mut Cx, ui: &mut Ui, k: Kit, id: &'static str, names: &[&str]) {
	let s = schema(cx, id);
	let mut m: Map<String, Json> = names.iter().map(|n| { let v = value(cx, k, n); (n.to_string(), if v.is_null() { s["properties"][*n]["default"].clone() } else { v }) }).collect();
	if props::fields(ui, &s, &mut m, names) {
		m.into_iter().for_each(|(n, v)| put(cx, k, &n, v));
	}
}
fn stroke_panel(cx: &mut Cx, ui: &mut Ui) {
	let Some((k, _)) = worked(cx) else { return };
	fields(cx, ui, k, &["method", "spacing", "stabilize", "jitter", "pressure_strength", "pressure_radius"]);
	match k {
		Kit::Sculpt => fields(cx, ui, k, &["front"]),
		Kit::Paint => fields(cx, ui, k, &["through"]),
		_ => {}
	}
}
/// The curve of the falloff, with points to drag when it is a custom one.
fn falloff_panel(cx: &mut Cx, ui: &mut Ui) {
	let Some((k, _)) = worked(cx) else { return };
	fields(cx, ui, k, &["falloff"]);
	let f: r3d_paint::stroke::Falloff = serde_json::from_value(value(cx, k, "falloff")).unwrap_or_default();
	let custom = f == r3d_paint::stroke::Falloff::Custom;
	let mut l: Vec<[f32; 2]> = serde_json::from_value(value(cx, k, "curve")).unwrap_or_default();
	if l.len() < 2 {
		l = vec![[0.0, 1.0], [0.5, 0.5], [1.0, 0.0]];
	}
	let (r, resp) = ui.allocate_exact_size(V2::new(ui.available_width(), 84.0), Sense::click_and_drag());
	let p = ui.painter_at(r);
	p.rect_filled(r, 4.0, theme::FIELD);
	let b = r.shrink(6.0);
	let to = |q: [f32; 2]| Pos2::new(b.left() + b.width() * q[0], b.bottom() - b.height() * q[1]);
	let prof = r3d_paint::stroke::Profile::new(f, &l);
	let line: Vec<Pos2> = (0..=64).map(|i| i as f32 / 64.0).map(|t| to([t, prof.at(t.min(0.9999))])).collect();
	p.line(line, Line::new(1.6, theme::ACTIVE));
	if !custom {
		return;
	}
	let key = ui.scope_id().with("point");
	let mut held: Option<usize> = ui.data(|d| d.get_temp(key));
	let from = |q: Pos2| [((q.x - b.left()) / b.width()).clamp(0.0, 1.0), ((b.bottom() - q.y) / b.height()).clamp(0.0, 1.0)];
	let mut changed = false;
	if let Some(q) = resp.interact_pointer_pos() {
		let near = l.iter().position(|x| to(*x).distance(q) < 9.0);
		if resp.drag_started() {
			held = near;
		}
		if resp.clicked_by(egui::PointerButton::Secondary) && let Some(i) = near.filter(|_| l.len() > 2) {
			l.remove(i);
			changed = true;
		} else if resp.double_clicked() && near.is_none() {
			l.push(from(q));
			l.sort_by(|a, b| a[0].total_cmp(&b[0]));
			changed = true;
		} else if let Some(i) = held.filter(|i| resp.dragged() && *i < l.len()) {
			let mut v = from(q);
			let (lo, hi) = (if i > 0 { l[i - 1][0] + 0.01 } else { 0.0 }, if i + 1 < l.len() { l[i + 1][0] - 0.01 } else { 1.0 });
			v[0] = v[0].clamp(lo, hi.max(lo));
			l[i] = v;
			changed = true;
		}
	}
	if resp.drag_stopped() {
		held = None;
	}
	ui.data_mut(|d| match held {
		Some(i) => {
			d.insert_temp(key, i);
		}
		None => d.remove::<usize>(key),
	});
	for q in &l {
		p.circle(to(*q), 3.5, Color32::WHITE, Line::new(1.0, Color32::BLACK));
	}
	resp.on_hover_text(tr("Drag points, double click: new one, right click: remove"));
	if changed {
		put(cx, k, "curve", json!(l));
	}
}
fn texture_panel(cx: &mut Cx, ui: &mut Ui) {
	let Some((k, _)) = worked(cx) else { return };
	texture_of(cx, ui, k, "texture");
	if k == Kit::Paint && cx.prefs.brushes.paint.tool == "draw" {
		ui.separator();
		ui.label(RichText::new(tr("Paint a Picture")).color(theme::DIM));
		texture_of(cx, ui, k, "picture");
	}
}
fn texture_of(cx: &mut Cx, ui: &mut Ui, k: Kit, name: &str) {
	let old: Texture = serde_json::from_value(value(cx, k, name)).unwrap_or_default();
	let mut t = old.clone();
	let mut l: Vec<(String, String)> = vec![(String::new(), "None".into())];
	if name == "texture" {
		l.extend(PATTERNS.iter().map(|p| (p.0.to_string(), p.1.to_string())));
	}
	l.extend(cx.s.doc.names(r3d_core::DataKind::Image).into_iter().map(|n| (n.clone(), n)));
	ui.push_id(name, |ui| {
		if let Some(n) = labelled(ui, tr("Texture"), |ui, w| props::choice(ui, "name", &t.name, &l, w)).0.1 {
			t.name = n;
		}
		if ui.small_button(format!("{}  {}", icon::FOLDER_OPEN, tr("Open Image"))).clicked() && let Some(p) = crate::dialog::Files::new(tr("Open Image")).filter("*", &["png", "jpg", "jpeg", "tga", "bmp", "webp", "tif", "tiff", "exr", "hdr"]).open()
			&& let Some(r) = cx.run("image.open", json!({ "path": p, "data": name == "texture" }))
		{
			t.name = r["image"].as_str().unwrap_or("").into();
		}
		if t.name.is_empty() {
			return;
		}
		if let Some(h) = tip_picture(cx, &json!(t)) {
			let (r, _) = ui.allocate_exact_size(V2::new(ui.available_width(), 74.0), Sense::hover());
			ui.painter().rect_filled(r, 4.0, theme::WELL);
			ui.painter().image(h.id(), Rect::from_center_size(r.center(), V2::splat(70.0)), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
		}
		let maps: Vec<(String, String)> = MAPPINGS.iter().map(|m| (m.0.into(), m.1.into())).collect();
		let now = json!(t.mapping);
		if let Some(m) = labelled(ui, tr("Mapping"), |ui, w| props::choice(ui, "map", now.as_str().unwrap_or(""), &maps, w)).0.1 {
			t.mapping = serde_json::from_value(json!(m)).unwrap_or_default();
		}
		let n = |ui: &mut Ui, label: &str, v: &mut f32, min: Option<f64>, max: Option<f64>| {
			let mut x = *v as f64;
			if labelled(ui, tr(label), |ui, w| Num { min, max, ..Default::default() }.show(ui, &mut x, w)).0.changed() {
				*v = x as f32;
			}
		};
		n(ui, "Scale", &mut t.scale, Some(1e-4), None);
		n(ui, "Angle", &mut t.angle, None, None);
		n(ui, "Contrast", &mut t.contrast, Some(0.0), Some(4.0));
		crate::widgets::check(ui, &mut t.invert, tr("Invert"));
		if now == "stencil" {
			ui.label(RichText::new(tr("Right button: move, Shift: size, Ctrl: turn")).color(theme::DIM));
		}
	});
	if t != old {
		put(cx, k, name, json!(t));
	}
}
fn symmetry_panel(cx: &mut Cx, ui: &mut Ui) {
	let Some((k, _)) = worked(cx) else { return };
	labelled(ui, tr("Mirror"), |ui, _| mirrors(cx, ui, k));
	if k == Kit::Weight {
		return;
	}
	let mut r: [u32; 3] = serde_json::from_value(value(cx, k, "radial")).unwrap_or([1; 3]);
	let old = r;
	for (i, a) in ["X", "Y", "Z"].iter().enumerate() {
		let mut x = r[i] as f64;
		if labelled(ui, if i == 0 { tr("Radial") } else { "" }, |ui, w| Num { int: true, min: Some(1.0), max: Some(64.0), prefix: a, ..Default::default() }.show(ui, &mut x, w)).0.changed() {
			r[i] = x as u32;
		}
	}
	if r != old {
		put(cx, k, "radial", json!(r));
	}
}
/// What the view shows of the thing the brushes work on: mask and face sets, vertex colours, the picture that is painted.
pub fn look(cx: &Cx, l: &mut Look) {
	let Some((k, o)) = worked(cx) else { return };
	let b = &cx.prefs.brushes;
	match cx.s.mode {
		Mode::Sculpt => l.cover = Some((o, b.mask, b.sets)),
		Mode::VertexPaint if l.paint == Paint::Material => l.paint = Paint::Vertex,
		Mode::TexturePaint if k == Kit::Paint => {
			let d = &cx.s.doc;
			let ob = d.objects.get(o).unwrap();
			l.pictures = (0..64).filter_map(|i| d.material_in(ob, i)).filter_map(|m| {
				let p = &d.materials.get(m)?.paint;
				Some((m, p.image(if b.shown.is_empty() { "base_color" } else { &b.shown }).or_else(|| paint::color_image(d, m))?))
			}).collect();
		}
		_ => {}
	}
}
/// The surface as the brushes of this mode see it goes into the picture.
pub fn shown(cx: &Cx, doc: &mut Document) {
	if matches!(cx.s.mode, Mode::Sculpt | Mode::VertexPaint) && let Some((_, o)) = worked(cx) {
		sculpt::shown(doc, o);
	}
}
