//! What the mouse and the keys do: every tool from its press to the command it ends in.
use super::snap::{Mark, Snaps};
use super::*;
use crate::cx::LastOp;
use crate::i18n::tr;
use crate::keys::Press;
use crate::props::number;
use crate::editors::view3d::Region;
use egui::{Event, Key, Modifiers, PointerButton, Response, Ui};
use r3d_2d::commands::select::Hit;
use r3d_core::{Drag, Mode, Stroke};
use r3d_render::view::{Probe, View};
use std::f32::consts::{PI, TAU};

/// The pointer in this frame.
#[derive(Clone, Copy)]
pub struct Mouse {
	pub at: Pos2,
	pub start: Pos2,
	pub pressed: bool,
	pub down: bool,
	pub right: bool,
	pub esc: bool,
	pub enter: bool,
	pub double: bool,
	pub m: Modifiers,
	pub wheel: f32,
}
impl Mouse {
	fn read(ui: &Ui) -> Mouse {
		ui.input(|i| {
			let at = i.pointer.latest_pos().unwrap_or(Pos2::new(-1.0, -1.0));
			let wheel = i.events.iter().filter_map(|e| if let Event::MouseWheel { delta, .. } = e { Some(delta.y.signum()) } else { None }).sum();
			Mouse {
				at,
				start: i.pointer.press_origin().unwrap_or(at),
				pressed: i.pointer.primary_pressed(),
				down: i.pointer.primary_down(),
				right: i.pointer.secondary_pressed(),
				esc: i.key_pressed(Key::Escape),
				enter: i.key_pressed(Key::Enter),
				double: i.pointer.button_double_clicked(PointerButton::Primary),
				m: i.modifiers,
				wheel,
			}
		})
	}
}
/// All places of the pointer since the last frame: a pen reports many. With its pressure if it has one.
fn trail(ui: &Ui) -> Vec<(Pos2, Option<f32>)> {
	ui.input(|i| {
		let pen: Vec<_> = i.events.iter().filter_map(|e| if let Event::Touch { pos, force: Some(f), phase: egui::TouchPhase::Start | egui::TouchPhase::Move, .. } = e { Some((*pos, Some(f.clamp(0.0, 1.0)))) } else { None }).collect();
		if !pen.is_empty() {
			return pen;
		}
		i.events.iter().filter_map(|e| if let Event::PointerMoved(p) = e { Some((*p, None)) } else { None }).collect()
	})
}

/// A command that runs again from the same start whenever its parameters change.
pub struct Live {
	base: (Document, Mode),
	before: (Document, Mode),
	steps: usize,
	run: Option<(&'static str, Json)>,
	pub error: Option<String>,
}
impl Live {
	pub fn new(cx: &mut Cx) -> Live {
		cx.commit();
		let before = cx.s.snapshot();
		// animated settings hold the values of the last edit; start from what is seen
		let t = cx.time();
		if !cx.eval.plan(&cx.s.doc).is_empty() {
			cx.s.doc = cx.eval.at(&cx.s.doc, t);
		}
		Live { base: cx.s.snapshot(), before, steps: cx.s.history().0.len(), run: None, error: None }
	}
	pub fn set(&mut self, cx: &mut Cx, id: &'static str, p: Json) -> Option<Json> {
		if self.run.as_ref().is_some_and(|r| r.0 == id && r.1 == p) {
			return None;
		}
		cx.s.restore(self.base.clone());
		let r = cx.s.quiet(id, p.clone());
		self.run = Some((id, p));
		match r {
			Ok(v) => {
				self.error = None;
				Some(v)
			}
			Err(e) => {
				cx.s.restore(self.base.clone());
				self.error = Some(format!("{e:#}"));
				None
			}
		}
	}
	/// Make it real: one step to undo, one line in the log, settings that can be changed afterwards.
	pub fn end(self, cx: &mut Cx) -> Option<Json> {
		let Some((id, p)) = self.run else {
			cx.s.restore(self.before);
			return None;
		};
		cx.s.restore(self.base);
		match cx.s.run(id, p.clone()) {
			Ok(r) => {
				let label = cx.s.reg.get(id).map_or(id, |c| c.label).to_string();
				cx.s.merge(self.steps, tr(&label), self.before.clone());
				cx.last = Some(LastOp { id, params: p, steps: self.steps, before: self.before, stamp: cx.s.doc.stamp() });
				Some(r)
			}
			Err(e) => {
				cx.s.restore(self.before);
				cx.fail(format!("{e:#}"));
				None
			}
		}
	}
	pub fn cancel(self, cx: &mut Cx) {
		cx.s.restore(self.before);
	}
}

/// Where the points of the pen go.
enum Sink {
	/// the plane of the layer
	Plane,
	/// a plane in the world: a point of it, its normal
	World(Vec3, Vec3),
	/// what the view shows, and the depth to go on with where there is nothing
	Surface(Probe, f32),
}
pub struct Pen {
	layer: usize,
	/// layer to drawing
	m: Mat4,
	sink: Sink,
	pub points: Vec<Vec3>,
	pub press: Vec<f32>,
	last: Pos2,
	force: f32,
	/// Shift: a straight line from the first point
	straight: bool,
	pub stroke: Option<Stroke>,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum What {
	Move,
	Turn,
	/// by the part of the frame that is held: 0, 0.5 or 1 along each side
	Scale(f32, f32),
	/// about the middle, both directions the same
	Size,
}
pub struct Grab {
	pub what: What,
	frame: Frame,
	from: Vec2,
	turned: f32,
	last: f32,
}
#[allow(clippy::large_enum_variant)] // there is one of it
pub enum Kind {
	Pen(Pen),
	/// the way of the eraser in the layer, or in the drawing when all layers are wiped
	Rub { path: Vec<Vec2>, m: Mat4, last: Pos2 },
	Box(Option<Pos2>),
	Lasso(Vec<Pos2>),
	Grab(Grab),
	/// a new shape from corner to corner
	Shape(Vec2),
	/// new text
	Words(Vec2),
	Knife(Vec<Pos2>),
	Trim(Vec<Vec2>),
	Pin(usize),
	Bone { armature: Id<Object>, name: String, head: Vec2, turned: f32, last: f32 },
	Handle { layer: usize, stroke: usize, point: usize, left: bool },
	/// from a thing in the scene to where its label goes; or to a second thing
	Label { from: Json, second: bool },
	/// a command with its own mouse parameter
	Drive { id: &'static str, params: Map<String, Json>, drag: Drag, center: Vec2, turned: f32, last: f32, wheel: Option<i64> },
	/// F: a setting of the tool by the distance to a point
	Dial { what: &'static str, center: Pos2, old: f32 },
	/// eyedropper
	Drop,
	/// a guide: 0 upright, 1 level; its number, or a new one
	Guide(usize, Option<usize>),
}
pub struct Work {
	pub page: u64,
	pub kind: Kind,
	live: Option<Live>,
	start: Pos2,
	pub moved: bool,
	/// begun with a key: a click ends it
	keys: bool,
	snaps: Option<Snaps>,
	pub marks: Vec<Mark>,
	typed: String,
	pub axis: Option<usize>,
}
impl Work {
	pub fn new(page: u64, kind: Kind, start: Pos2) -> Work {
		Work { page, kind, live: None, start, moved: false, keys: false, snaps: None, marks: Vec::new(), typed: String::new(), axis: None }
	}
	fn typed(&self) -> Option<f32> {
		let t = self.typed.trim_end_matches(['.', '/']);
		(!t.is_empty() && t != "-").then(|| r3d_anim::expr::eval(t, &|_| None).ok().map(|v| v as f32)).flatten()
	}
	/// Digits for exact numbers, X and Y for the axis.
	fn keyboard(&mut self, l: Vec<Press>) {
		for p in l {
			match p.key {
				Key::X | Key::Y if !p.mods.command => {
					let a = (p.key == Key::Y) as usize;
					self.axis = if self.axis == Some(a) { None } else { Some(a) };
				}
				Key::Backspace => {
					self.typed.pop();
				}
				Key::Minus => {
					self.typed = match self.typed.strip_prefix('-') { Some(r) => r.into(), None => format!("-{}", self.typed) };
				}
				k => {
					let c = match k {
						Key::Period | Key::Comma => ".",
						Key::Slash => "/",
						k if k.name().len() == 1 && k.name().as_bytes()[0].is_ascii_digit() => k.name(),
						_ => continue,
					};
					self.typed.push_str(c);
				}
			}
		}
	}
}

/// The vector pen: a line made of clicks.
pub struct PathPen {
	pub page: u64,
	pub layer: usize,
	pub m: Mat4,
	/// point, handle before, handle after; in the layer
	pub knots: Vec<[Vec2; 3]>,
	pub closed: bool,
	/// the button is down: the handles of the last point follow
	pull: bool,
	/// goes on with this stroke: number, turned round
	of: Option<(usize, bool)>,
}
/// Words being typed straight into a text.
pub struct Typing {
	pub page: u64,
	drawing: Id<Drawing>,
	pub layer: String,
	pub index: usize,
	pub caret: usize,
	pub anchor: usize,
	made: bool,
	steps: usize,
	before: (Document, Mode),
	pub since: f64,
	drag: bool,
}
/// The words of a label, in a small field.
pub struct Label {
	pub layer: String,
	pub index: usize,
	pub text: String,
	pub fresh: bool,
}

pub const TOOLS: &[(&str, &str, &str, &str, &str)] = &[
	("select", egui_phosphor::regular::CURSOR, "Select", "1", "Click or draw a box. Drag moves, the frame scales and turns"),
	("points", egui_phosphor::regular::VECTOR_THREE, "Edit Points", "2", "Points and handles. Ctrl+click: add or remove, Alt+click: sharp or smooth"),
	("lasso", egui_phosphor::regular::LASSO, "Lasso", "", "Select what lies inside a drawn line"),
	("pen", egui_phosphor::regular::PENCIL, "Pen", "3", "Draw. Shift: straight, Ctrl: erase, Alt: pick a colour, F: size"),
	("path", egui_phosphor::regular::PEN_NIB, "Vector Pen", "4", "Click for corners, drag for curves. Enter ends, a click on the first point closes"),
	("erase", egui_phosphor::regular::ERASER, "Eraser", "5", "Rub out exactly, whole strokes, or softly. F: size"),
	("fill", egui_phosphor::regular::PAINT_BUCKET, "Fill", "6", "Fill the area under the pointer"),
	("shape", egui_phosphor::regular::SHAPES, "Shapes", "7", "Draw from corner to corner. Shift: same sides, Alt: from the middle"),
	("text", egui_phosphor::regular::TEXT_T, "Text", "8", "Click to type, drag for a column, click text to edit it"),
	("drop", egui_phosphor::regular::EYEDROPPER, "Eyedropper", "9", "Take a colour for the line, with Shift for the fill"),
	("callout", egui_phosphor::regular::CHAT_CIRCLE_TEXT, "Callout", "0", "Drag from a thing in the scene to where its label goes"),
	("knife", egui_phosphor::regular::KNIFE, "Knife", "", "Cut strokes along a drawn line"),
	("trim", egui_phosphor::regular::SCISSORS, "Trim", "", "Take out the piece between two crossings"),
	("rig", egui_phosphor::regular::PUSH_PIN, "Pins and Bones", "", "Click sets a pin, drag bends the drawing, Alt+click takes a pin out"),
];
pub fn tool(id: &str) -> &'static (&'static str, &'static str, &'static str, &'static str, &'static str) {
	TOOLS.iter().find(|t| t.0 == id).unwrap_or(&TOOLS[0])
}

/// Everything a tool looks at again and again.
struct Env<'a> {
	pg: &'a Page,
	v: Option<&'a View>,
	m: Mouse,
	/// near enough, in units of the drawing
	near: f32,
}
const REACH: f32 = 8.0;

/// Tools and keys on a page. `v` is what the 3D view has drawn, for its surfaces. True when the mouse is taken.
pub fn run(cx: &mut Cx, ui: &mut Ui, resp: &Response, pg: &Page, v: Option<&View>) -> bool {
	let mut st = std::mem::take(&mut cx.sketch);
	let r = st.step(cx, ui, resp, pg, v);
	cx.sketch = st;
	r
}

impl State {
	fn step(&mut self, cx: &mut Cx, ui: &mut Ui, resp: &Response, pg: &Page, v: Option<&View>) -> bool {
		let m = Mouse::read(ui);
		// a surface that is gone hands over to the one that is there
		if self.work.is_none() && (resp.contains_pointer() || !self.last.iter().any(|p| p.id == self.page)) {
			self.page = pg.id;
		}
		if self.page != pg.id {
			return false;
		}
		self.shown.update(cx, pg);
		let near = pg.px(pg.from(m.at).unwrap_or(Vec2::ZERO)) * REACH;
		let e = Env { pg, v, m, near };
		if let Some(w) = self.work.take() {
			if w.page != pg.id {
				self.work = Some(w);
				return false;
			}
			self.go(cx, ui, &e, w);
			cx.presses.clear();
			ui.ctx().request_repaint();
			return true;
		}
		// ---- what a menu or a key of the program asked for
		if let Some((_, id, p)) = cx.asked.take_if(|a| a.0 == area()) {
			self.command(cx, &e, id, p);
			if self.work.is_some() {
				return true;
			}
		}
		if self.typing.is_some() && self.type_text(cx, ui, resp, &e) {
			return true;
		}
		if self.path.is_some() && self.path_keys(cx, &e) {
			return true;
		}
		if self.label.is_some() || !resp.contains_pointer() || ui.text_edit_focused() {
			return false;
		}
		self.keys(cx, ui, &e);
		if self.work.is_some() {
			return true;
		}
		let t = tool(&cx.prefs.draw.tool);
		if cx.hint.is_empty() {
			cx.hint = format!("{}: {}", tr(t.2), tr(t.4));
		}
		if m.pressed && resp.is_pointer_button_down_on() && !cx.muted {
			if cx.playing() {
				cx.play(false, false);
			}
			self.press(cx, ui, &e);
			return true;
		}
		// a drag that began beside everything does nothing, instead of turning the view
		m.down && resp.is_pointer_button_down_on()
	}

	// ---- beginning
	fn begin(&mut self, e: &Env, k: Kind) -> &mut Work {
		self.work.insert(Work::new(e.pg.id, k, e.m.at))
	}
	fn press(&mut self, cx: &mut Cx, ui: &mut Ui, e: &Env) {
		let (pg, m) = (e.pg, e.m);
		let mut t = cx.prefs.draw.tool.clone();
		// a held key borrows another tool
		if t == "pen" && m.m.command {
			t = "erase".into();
		}
		if matches!(t.as_str(), "pen" | "fill") && m.m.alt {
			t = "drop".into();
		}
		let Some(at) = pg.from(m.at) else { return };
		match t.as_str() {
			"select" => self.press_select(cx, e, at),
			"points" => self.press_points(cx, e, at),
			"lasso" => {
				self.begin(e, Kind::Lasso(vec![m.at]));
			}
			"pen" => self.press_pen(cx, ui, e),
			"path" => self.press_path(cx, e),
			"erase" => {
				let Some((_, lm)) = self.layer(cx, pg) else { return };
				let lm = if cx.prefs.draw.all_layers { Mat4::IDENTITY } else { lm };
				let Some(q) = pg.on(m.at, &lm) else { return };
				let live = Live::new(cx);
				self.begin(e, Kind::Rub { path: vec![q], m: lm, last: m.at }).live = Some(live);
			}
			"fill" => {
				let Some((_, lm)) = self.layer(cx, pg) else { return };
				let Some(q) = pg.on(m.at, &lm) else { return };
				let st = &mut cx.prefs.draw;
				let c = st.fill;
				let mut p = json!({ "at": xy(q), "color": color(c) });
				if st.gap > 0.0 {
					p["gap"] = num(st.gap * pg.unit);
				}
				if st.expand != 0.0 {
					p["expand"] = num(st.expand * pg.unit);
				}
				st.used(c);
				cx.run("drawing.fill", p);
			}
			"shape" => {
				if self.layer(cx, pg).is_none() {
					return;
				}
				let snaps = self.snaps(cx, pg, false);
				let live = Live::new(cx);
				let mut marks = Vec::new();
				let a = if snapping(cx, m.m) { snaps.point(at, e.near, &mut marks) } else { at };
				let w = self.begin(e, Kind::Shape(a));
				(w.live, w.snaps) = (Some(live), Some(snaps));
			}
			"text" => {
				if let Some(h) = self.pick(cx, e, at)
					&& self.kind_of(cx, pg, &h) == "text"
				{
					let c = self.letter(cx, pg, h.layer, h.stroke, m.at).unwrap_or(0);
					self.begin_text(cx, e, h.layer, h.stroke, c, None);
					return;
				}
				if self.layer(cx, pg).is_some() {
					self.begin(e, Kind::Words(at));
				}
			}
			"drop" => {
				self.begin(e, Kind::Drop);
			}
			"callout" => self.press_label(cx, e),
			"knife" => {
				self.begin(e, Kind::Knife(vec![m.at]));
			}
			"trim" => {
				if self.layer(cx, pg).is_none() {
					return;
				}
				let live = Live::new(cx);
				self.begin(e, Kind::Trim(Vec::new())).live = Some(live);
			}
			_ => self.press_rig(cx, e),
		}
		// the first movement counts at once
		if let Some(w) = self.work.take() {
			self.go(cx, ui, e, w);
		}
	}
	/// Number and matrix of the layer that is drawn on; a message when there is none.
	fn layer(&self, cx: &mut Cx, pg: &Page) -> Option<(usize, Mat4)> {
		let s = cx.placed();
		let d = cx.s.doc.drawings.get(pg.drawing)?;
		if d.layers.is_empty() {
			return Some((0, Mat4::IDENTITY));
		}
		match c2::writable(d, "") {
			Ok(i) => Some((i, layer_matrix(&s, pg, i))),
			Err(e) => {
				cx.fail(e);
				None
			}
		}
	}
	fn snaps(&self, cx: &mut Cx, pg: &Page, moving: bool) -> Snaps {
		let st = cx.prefs.draw.clone();
		Snaps::new(cx, &st, pg, moving)
	}
	/// Where the pointer is, snapped if wanted.
	fn spot(cx: &Cx, e: &Env, w: &mut Work) -> Option<Vec2> {
		let p = e.pg.from(e.m.at)?;
		w.marks.clear();
		Some(match &w.snaps {
			Some(s) if snapping(cx, e.m.m) => s.point(p, e.near, &mut w.marks),
			_ => p,
		})
	}

	// ---- finding
	fn pick(&self, cx: &mut Cx, e: &Env, at: Vec2) -> Option<Hit> {
		let s = cx.placed();
		let hit = with(&s, e.pg, |c| c2::select::pick_in(c, at, e.near * 0.75)).flatten();
		if hit.is_some() || matches!(e.pg.see, See::Flat(_)) {
			return hit;
		}
		// lines that leave the plane are found by their place on the screen
		let mut best: Option<(f32, Hit)> = None;
		each_line(&s, e.pg, &mut |layer, frame, stroke, l, closed| {
			let p: Vec<Pos2> = l.iter().filter_map(|p| e.pg.to(*p)).collect();
			let d = away(&p, closed, e.m.at).0;
			if d < REACH && best.is_none_or(|b| d < b.0) {
				best = Some((d, Hit { layer, frame, stroke, point: 0, distance: d }));
			}
		});
		best.map(|b| b.1)
	}
	fn stroke<'a>(&self, cx: &'a Cx, pg: &Page, layer: usize, i: usize) -> Option<&'a Stroke> {
		let l = cx.s.doc.drawings.get(pg.drawing)?.layers.get(layer)?;
		l.frames[eval::drawing_at(l, cx.time())?.0].strokes.get(i)
	}
	fn kind_of(&self, cx: &Cx, pg: &Page, h: &Hit) -> String {
		self.stroke(cx, pg, h.layer, h.stroke).map(|s| s.kind.clone()).unwrap_or_default()
	}
	fn name(cx: &Cx, pg: &Page, layer: usize) -> String {
		cx.s.doc.drawings.get(pg.drawing).and_then(|d| d.layers.get(layer)).map(|l| l.name.clone()).unwrap_or_default()
	}
	fn choose(&self, cx: &mut Cx, e: &Env, h: &Hit, at: Vec2, toggle: bool) {
		if matches!(e.pg.see, See::Flat(_)) {
			let mut p = json!({ "at": xy(at), "radius": num(e.near * 0.75) });
			if toggle {
				p["toggle"] = json!(true);
			}
			cx.run("stroke.pick", p);
			return;
		}
		let layer = Self::name(cx, e.pg, h.layer);
		cx.run("stroke.select", json!({ "layer": layer, "strokes": [h.stroke], "action": if toggle { "toggle" } else { "set" }, "alone": !toggle }));
		if !toggle {
			cx.run("layer.activate", json!({ "layers": [layer] }));
		}
	}

	// ---- selecting and moving
	fn grab(&mut self, cx: &mut Cx, e: &Env, what: What) -> Option<&mut Work> {
		self.shown.update(cx, e.pg);
		let frame = self.shown.frame?;
		let from = e.pg.from(e.m.at)?;
		let c = e.pg.to2(frame.mid());
		let snaps = self.snaps(cx, e.pg, true);
		let live = Live::new(cx);
		let w = self.begin(e, Kind::Grab(Grab { what, frame, from, turned: 0.0, last: (e.m.at - c).angle() }));
		(w.live, w.snaps) = (Some(live), Some(snaps));
		Some(w)
	}
	/// Part of the frame under the pointer.
	pub fn part(&self, pg: &Page, at: Pos2) -> Option<What> {
		let f = self.shown.frame?;
		let q = |u: f32, v: f32| pg.to2(f.at(u, v));
		let (w, h) = (q(0.0, 0.0).distance(q(1.0, 0.0)), q(0.0, 0.0).distance(q(0.0, 1.0)));
		if w.max(h) < 6.0 {
			return None;
		}
		let mut best: Option<(f32, What)> = None;
		for (u, v) in HANDLES {
			// a flat frame has handles only along its length
			if (u == 0.5 && w < 24.0) || (v == 0.5 && h < 24.0) || (w < 6.0 && u != 0.5) || (h < 6.0 && v != 0.5) {
				continue;
			}
			let d = q(u, v).distance(at);
			if d < REACH && best.is_none_or(|b| d < b.0) {
				best = Some((d, What::Scale(u, v)));
			}
		}
		if best.is_some() {
			return best.map(|b| b.1);
		}
		let inside = crate::pick::inside(&f.corners().map(|p| pg.to2(p)), at);
		if inside {
			return Some(What::Move);
		}
		[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].iter().any(|c| q(c.0, c.1).distance(at) < 24.0).then_some(What::Turn)
	}
	fn press_select(&mut self, cx: &mut Cx, e: &Env, at: Vec2) {
		let m = e.m;
		let part = self.part(e.pg, m.at).filter(|_| !m.m.shift || !matches!(self.part(e.pg, m.at), Some(What::Move)));
		if let Some(p @ (What::Scale(..) | What::Turn)) = part {
			self.grab(cx, e, p);
			return;
		}
		let hit = self.pick(cx, e, at);
		if m.double
			&& let Some(h) = &hit
		{
			match self.kind_of(cx, e.pg, h).as_str() {
				"text" => {
					let c = self.letter(cx, e.pg, h.layer, h.stroke, m.at).unwrap_or(0);
					return self.begin_text(cx, e, h.layer, h.stroke, c, None);
				}
				"" => {
					cx.prefs.draw.tool = "points".into();
					return;
				}
				k if r3d_2d::shape::def(k).is_some_and(|d| d.prop("text").is_some()) => return self.begin_label(cx, e.pg, h.layer, h.stroke),
				_ => {}
			}
		}
		let own = hit.as_ref().is_some_and(|h| self.stroke(cx, e.pg, h.layer, h.stroke).is_some_and(|s| s.selected));
		match hit {
			Some(h) if !own || m.m.shift => {
				self.choose(cx, e, &h, at, m.m.shift);
				if !m.m.shift {
					self.grab(cx, e, What::Move);
				}
			}
			_ if part == Some(What::Move) || own => {
				self.grab(cx, e, What::Move);
			}
			_ => {
				self.begin(e, Kind::Box(Some(m.at)));
			}
		}
	}
	/// Point or handle under the pointer: number in `shown`, number of the point, which handle.
	pub fn dot(&self, pg: &Page, at: Pos2) -> Option<(usize, usize, Option<bool>)> {
		let mut best: Option<(f32, (usize, usize, Option<bool>))> = None;
		let mut offer = |p: Vec3, reach: f32, x| {
			if let Some(q) = pg.to(p) {
				let d = q.distance(at);
				if d < reach && best.as_ref().is_none_or(|b| d < b.0) {
					best = Some((d, x));
				}
			}
		};
		for (i, s) in self.shown.strokes.iter().enumerate() {
			for (k, d) in s.dots.iter().enumerate() {
				offer(d.p, REACH, (i, k, None));
				if d.sel && s.curved {
					for (h, left) in [(d.l, true), (d.r, false)] {
						if h != d.p {
							offer(h, REACH * 0.85, (i, k, Some(left)));
						}
					}
				}
			}
		}
		best.map(|b| b.1)
	}
	fn press_points(&mut self, cx: &mut Cx, e: &Env, at: Vec2) {
		let (pg, m) = (e.pg, e.m);
		if let Some((i, k, handle)) = self.dot(pg, m.at) {
			let s = &self.shown.strokes[i];
			let (layer, index, sel) = (s.layer, s.index, s.dots[k].sel && (self.shown.some || s.dots.len() == 1));
			let p = s.dots[k];
			if let Some(left) = handle {
				let live = Live::new(cx);
				self.begin(e, Kind::Handle { layer, stroke: index, point: k, left }).live = Some(live);
				return;
			}
			let name = Self::name(cx, pg, layer);
			let q = p.p.truncate();
			let only = |cx: &mut Cx, action: &str| cx.run("stroke.select", json!({ "layer": name, "how": "circle", "shape": [xy(q)], "radius": num((e.near * 0.02).max(q.length() * 2e-6)), "points": true, "action": action, "alone": action == "set" })).is_some();
			if m.m.shift {
				only(cx, "toggle");
				return;
			}
			if m.m.command {
				if only(cx, "set") {
					cx.run("stroke.delete", json!({ "points": true }));
				}
				return;
			}
			if m.m.alt {
				let round = s_curved(&p);
				if only(cx, "set") {
					cx.run("stroke.set_handles", json!({ "kind": if round { "corner" } else { "auto" } }));
				}
				return;
			}
			if !sel && !only(cx, "set") {
				return;
			}
			self.grab(cx, e, What::Move);
			return;
		}
		// on a line: a new point, or the whole piece
		let on = self.shown.strokes.iter().find(|s| s.lines.iter().any(|(l, c)| { let p: Vec<Pos2> = l.iter().filter_map(|p| pg.to(*p)).collect(); away(&p, *c, m.at).0 < REACH })).map(|s| (s.layer, s.index, s.kind.is_empty()));
		if let Some((layer, index, true)) = on
			&& (m.m.command || m.double)
		{
			let s = cx.placed();
			let Some(q) = pg.on(m.at, &layer_matrix(&s, pg, layer)) else { return };
			cx.run("stroke.add_point", json!({ "layer": Self::name(cx, pg, layer), "strokes": [index], "at": xy(q) }));
			self.grab(cx, e, What::Move);
			return;
		}
		match self.pick(cx, e, at) {
			Some(h) if on.is_none() || m.m.shift => self.choose(cx, e, &h, at, m.m.shift),
			_ if on.is_some() => {
				self.grab(cx, e, What::Move);
			}
			_ => {
				self.begin(e, Kind::Box(Some(m.at)));
			}
		}
	}
	/// Select what lies in a part of the screen.
	fn region(&self, cx: &mut Cx, e: &Env, r: &Region) {
		let points = cx.prefs.draw.tool == "points";
		let action = if e.m.m.command { "remove" } else if e.m.m.shift { "add" } else { "set" };
		let outline: Vec<Pos2> = match r {
			Region::Box(r) => vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()],
			Region::Lasso(l) => l.clone(),
			_ => return,
		};
		let flat = matches!(e.pg.see, See::Flat(_));
		if flat || points {
			let l: Vec<Vec2> = outline.iter().filter_map(|p| e.pg.from(*p)).collect();
			if l.len() < 3 {
				return;
			}
			let straight = matches!(r, Region::Box(_)) && matches!(e.pg.see, See::Flat(f) if f.turn == 0.0);
			let mut p = if straight { json!({ "how": "box", "shape": [xy(l[0]), xy(l[2])] }) } else { json!({ "how": "lasso", "shape": l.iter().map(|p| xy(*p)).collect::<Vec<_>>() }) };
			p["action"] = json!(action);
			if points {
				p["points"] = json!(true);
			}
			cx.run("stroke.select", p);
			return;
		}
		// in the scene lines may lie anywhere: their place on the screen counts
		let s = cx.placed();
		let mut found: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
		each_line(&s, e.pg, &mut |layer, _, stroke, l, _| {
			let v = found.entry(layer).or_default();
			if v.last() != Some(&stroke) && l.iter().filter_map(|p| e.pg.to(*p)).any(|p| r.has(p)) {
				v.push(stroke);
			}
		});
		found.retain(|_, v| !v.is_empty());
		let mut l: Vec<Json> = Vec::new();
		if action == "set" {
			l.push(json!({ "id": "stroke.select", "params": { "how": "none" } }));
		}
		l.extend(found.into_iter().map(|(i, v)| json!({ "id": "stroke.select", "params": { "layer": Self::name(cx, e.pg, i), "strokes": v, "action": if action == "set" { "add" } else { action } } })));
		if !l.is_empty() {
			cx.batch(tr("Select Strokes"), l);
		}
	}

	// ---- drawing
	fn press_pen(&mut self, cx: &mut Cx, ui: &Ui, e: &Env) {
		let pg = e.pg;
		let Some((layer, m)) = self.layer(cx, pg) else { return };
		let place = if matches!(pg.see, See::Flat(_)) { "plane".to_string() } else { cx.prefs.draw.place.clone() };
		let s = cx.placed();
		let sink = match (&pg.see, place.as_str()) {
			(See::Space(vp, _), "cursor") => Sink::World(cx.s.doc.active_scene().cursor.location, -vp.forward()),
			(See::Space(vp, w), "view") => Sink::World(w.w_axis.truncate(), -vp.forward()),
			(See::Space(vp, w), "surface") => {
				let (w0, h0) = pg.size();
				let far = (w.w_axis.truncate() - vp.lens.position()).dot(vp.forward()).max(0.1);
				match e.v.and_then(|v| cx.draw.probe(v, 0, 0, w0 as u32, h0 as u32, 0).ok()) {
					Some(p) => Sink::Surface(p, far),
					None => Sink::Plane,
				}
			}
			_ => Sink::Plane,
		};
		let mut p = Pen { layer, m, sink, points: Vec::new(), press: Vec::new(), last: Pos2::new(-1e6, -1e6), force: 1.0, straight: e.m.m.shift, stroke: None };
		let first = trail(ui).last().and_then(|t| t.1);
		p.add(cx, pg, &s, e.m.at, first.unwrap_or(if cx.prefs.draw.speed { 0.5 } else { 1.0 }));
		if p.points.is_empty() {
			cx.say(tr("There is nothing under the pointer to draw on"));
			return;
		}
		self.begin(e, Kind::Pen(p));
	}
	fn press_path(&mut self, cx: &mut Cx, e: &Env) {
		let pg = e.pg;
		if self.path.is_none() {
			let Some((layer, m)) = self.layer(cx, pg) else { return };
			let mut p = PathPen { page: pg.id, layer, m, knots: Vec::new(), closed: false, pull: true, of: None };
			// go on where a selected line ends
			let end = self.shown.strokes.iter().filter(|s| s.layer == layer && s.kind.is_empty() && s.lines.len() == 1 && !s.lines[0].1 && s.dots.len() > 1).find_map(|s| {
				let hit = |d: &Dot| pg.to(d.p).is_some_and(|q| q.distance(e.m.at) < REACH);
				if hit(&s.dots[s.dots.len() - 1]) { Some((s.index, false, &s.dots)) } else if hit(&s.dots[0]) { Some((s.index, true, &s.dots)) } else { None }
			});
			if let Some((i, back, dots)) = end {
				let q = m.inverse();
				let f = |p: Vec3| q.transform_point3(p).truncate();
				p.knots = dots.iter().map(|d| [f(d.p), f(d.l), f(d.r)]).collect();
				if back {
					p.knots.reverse();
					p.knots.iter_mut().for_each(|k| k.swap(1, 2));
				}
				p.of = Some((i, back));
				self.path = Some(p);
				return;
			}
			self.path = Some(p);
		}
		let snaps = self.snaps(cx, pg, false);
		let Some(p) = &mut self.path else { return };
		let Some(mut q) = pg.on(e.m.at, &p.m) else { return };
		if snapping(cx, e.m.m)
			&& let Some(d) = pg.from(e.m.at)
		{
			q = p.m.inverse().transform_point3(snaps.point(d, e.near, &mut Vec::new()).extend(0.0)).truncate();
		}
		let on = |k: &[Vec2; 3]| pg.to(p.m.transform_point3(k[0].extend(0.0))).is_some_and(|s| s.distance(e.m.at) < REACH);
		if p.knots.len() > 1 && on(&p.knots[0]) {
			(p.closed, p.pull) = (true, true);
			return;
		}
		if p.knots.last().is_some_and(on) && p.knots.len() > 1 {
			// a click on the last point takes its handle away: the next piece starts straight
			let k = p.knots.last_mut().unwrap();
			k[2] = k[0];
			p.pull = true;
			return;
		}
		if e.m.m.shift
			&& let Some(k) = p.knots.last()
		{
			q = k[0] + around(q - k[0], PI / 4.0);
		}
		p.knots.push([q; 3]);
		p.pull = true;
	}
	/// The vector pen between two clicks. True when it used the mouse.
	fn path_keys(&mut self, cx: &mut Cx, e: &Env) -> bool {
		let Some(p) = &mut self.path else { return false };
		if p.page != e.pg.id || cx.s.doc.drawings.get(e.pg.drawing).is_none_or(|d| p.layer >= d.layers.len().max(1)) {
			self.path = None;
			return false;
		}
		cx.hint = tr("Click: corner, drag: curve, Alt: only one handle, Shift: 45 degrees, Backspace: back, Enter: done, first point: close, Esc: cancel").into();
		if p.pull {
			if e.m.down {
				if let (Some(q), true) = (e.pg.on(e.m.at, &p.m), e.m.at.distance(e.m.start) > 3.0) {
					let i = if p.closed { 0 } else { p.knots.len() - 1 };
					let k = &mut p.knots[i];
					let mut d = q - k[0];
					if e.m.m.shift {
						d = around(d, PI / 4.0);
					}
					if p.closed {
						k[1] = k[0] - d;
					} else {
						k[2] = k[0] + d;
						if !e.m.m.alt {
							k[1] = k[0] - d;
						}
					}
				}
				cx.presses.clear();
				return true;
			}
			p.pull = false;
			if p.closed {
				self.end_path(cx, e.pg);
				return true;
			}
		}
		if e.m.esc {
			self.path = None;
			cx.presses.clear();
			return true;
		}
		if e.m.enter || e.m.right || e.m.double {
			cx.muted = e.m.right || e.m.double;
			self.end_path(cx, e.pg);
			cx.presses.clear();
			return true;
		}
		if cx.press("Backspace") {
			p.knots.pop();
			if p.knots.is_empty() {
				self.path = None;
			}
		}
		false
	}
	/// Turn the clicks into a stroke.
	pub fn end_path(&mut self, cx: &mut Cx, pg: &Page) {
		let Some(p) = self.path.take() else { return };
		if p.knots.len() < 2 {
			return;
		}
		let curved = p.knots.iter().any(|k| k[1] != k[0] || k[2] != k[0]);
		let points: Vec<Json> = p.knots.iter().map(|k| xy(k[0])).collect();
		let handles: Vec<Json> = p.knots.iter().filter(|_| curved).map(|k| json!([num(k[1].x), num(k[1].y), num(k[2].x), num(k[2].y)])).collect();
		if let Some((i, _)) = p.of {
			cx.run("stroke.set_points", json!({ "layer": Self::name(cx, pg, p.layer), "strokes": [i], "points": points, "handles": handles, "closed": p.closed }));
			return;
		}
		let st = &mut cx.prefs.draw;
		let mut j = st.style(pg.unit, p.closed);
		let c = st.line;
		st.used(c);
		j.extend(Cx::map(&json!({ "points": points, "closed": p.closed, "select": true })));
		if curved {
			j.insert("handles".into(), json!(handles));
		}
		if st.behind {
			j.insert("behind".into(), json!(true));
		}
		cx.run("drawing.add_stroke", Json::Object(j));
	}

	// ---- labels
	/// The thing in the scene under a point of the page: an object with the place on it, or a place in the world.
	fn target(&self, cx: &mut Cx, e: &Env, at: Pos2) -> Option<Json> {
		let Some(v) = e.v else { return self.target_flat(cx, e.pg, at) };
		let p = at - e.pg.rect.min;
		let (x, y) = ((p.x * e.pg.ppp) as i64, (p.y * e.pg.ppp) as i64);
		let q = cx.draw.probe(v, x - 4, y - 4, 9, 9, 0).ok()?;
		target_of(cx, &q).or_else(|| if let See::Space(vp, _) = &e.pg.see { origin_of(cx, e.pg, vp, at, 12.0) } else { None })
	}
	fn target_flat(&self, cx: &mut Cx, pg: &Page, at: Pos2) -> Option<Json> {
		let See::Flat(f) = pg.see else { return None };
		let s = cx.scene();
		let l = s.camera?;
		let d = s.doc.drawings.get(pg.drawing)?;
		// a small picture of what the camera sees round that point
		let q = f.from(at) / d.canvas.y.max(1.0);
		let a = cx.aspect();
		let lens = window_lens(&l, a, q, Vec2::splat(0.02));
		let size = (17, 17);
		let mut v = cx.draw.view(size);
		let look = r3d_render::view::Look { outline: false, ..Default::default() };
		let hidden = Default::default();
		let i = r3d_render::view::Input { scene: &s, stamp: 1, lens, size, look: &look, overlay: &Default::default(), edit: None, film: None, hidden: &hidden, behind: None };
		cx.draw.draw_all(&mut v, &i).ok()?;
		let q = cx.draw.probe(&v, 0, 0, 17, 17, 0).ok()?;
		let vp = crate::pick::Vp::new(lens, Rect::from_min_size(Pos2::ZERO, V2::splat(17.0)), 1.0);
		target_of(cx, &q).or_else(|| origin_of(cx, pg, &vp, Pos2::new(8.5, 8.5), 12.0))
	}
	fn press_label(&mut self, cx: &mut Cx, e: &Env) {
		let Some(from) = self.target(cx, e, e.m.at) else {
			let t = if cx.placed().camera.is_none() { "Labels need a camera in the scene" } else { "Start on a thing in the scene" };
			cx.say(tr(t));
			return;
		};
		let second = cx.prefs.draw.callout == "dimension";
		self.begin(e, Kind::Label { from, second });
	}

	// ---- pins, cage, bones
	pub fn pin(&self, pg: &Page, at: Pos2) -> Option<usize> {
		let d = |p: &Vec2| pg.to2(*p).distance(at);
		(0..self.shown.pins.len()).filter(|i| d(&self.shown.pins[*i]) < 10.0).min_by(|a, b| d(&self.shown.pins[*a]).total_cmp(&d(&self.shown.pins[*b])))
	}
	pub fn bone(&self, pg: &Page, at: Pos2) -> Option<usize> {
		let d = |b: &Bone| geo::seg_dist(v2(at), v2(pg.to2(b.head)), v2(pg.to2(b.tail))).0;
		(0..self.shown.bones.len()).filter(|i| d(&self.shown.bones[*i]) < 9.0).min_by(|a, b| d(&self.shown.bones[*a]).total_cmp(&d(&self.shown.bones[*b])))
	}
	fn press_rig(&mut self, cx: &mut Cx, e: &Env) {
		let (pg, m) = (e.pg, e.m);
		if let Some(i) = self.pin(pg, m.at) {
			if m.m.alt {
				cx.run("drawing.remove_pin", json!({ "index": i }));
				return;
			}
			let live = Live::new(cx);
			self.begin(e, Kind::Pin(i)).live = Some(live);
			return;
		}
		if let Some(b) = self.bone(pg, m.at).map(|i| &self.shown.bones[i]) {
			let k = Kind::Bone { armature: b.armature, name: b.name.clone(), head: b.head, turned: 0.0, last: (m.at - pg.to2(b.head)).angle() };
			let live = Live::new(cx);
			self.begin(e, k).live = Some(live);
			return;
		}
		if self.shown.cage || !self.shown.bones.is_empty() && self.shown.pins.is_empty() && !m.m.shift {
			return;
		}
		let Some((_, lm)) = self.layer(cx, pg) else { return };
		let Some(q) = pg.on(m.at, &lm) else { return };
		if cx.run("drawing.add_pins", json!({ "at": [xy(q)] })).is_some() {
			self.shown.update(cx, pg);
			let live = Live::new(cx);
			let i = self.shown.pins.len().saturating_sub(1);
			self.begin(e, Kind::Pin(i)).live = Some(live);
		}
	}

	// ---- keys
	fn keys(&mut self, cx: &mut Cx, ui: &Ui, e: &Env) {
		for t in TOOLS.iter().filter(|t| !t.3.is_empty()) {
			if cx.press(t.3) {
				cx.prefs.draw.tool = t.0.into();
			}
		}
		if cx.press("Tab") {
			let t = &mut cx.prefs.draw.tool;
			*t = if t == "points" { "select".into() } else { "points".into() };
		}
		let t = cx.prefs.draw.tool.clone();
		let painting = matches!(t.as_str(), "pen" | "erase");
		for (k, f) in [("[", 1.0 / 1.15), ("]", 1.15)] {
			if cx.press(k) {
				let st = &mut cx.prefs.draw;
				if t == "erase" {
					st.eraser_size = (st.eraser_size * f).clamp(1.0, 500.0);
				} else {
					let w = st.brush_value("width") * f;
					st.set_brush("width", w.into());
				}
			}
		}
		if painting {
			for (k, what) in [("F", "size"), ("Shift+F", "strength")] {
				if cx.press(k) {
					let old = dial(cx, e.pg, what, &t);
					let r = if what == "size" { old } else { old * 100.0 };
					self.begin(e, Kind::Dial { what, center: e.m.at - V2::new(r, 0.0), old }).keys = true;
					return;
				}
			}
		}
		for (k, how) in [("A", "all"), ("Alt+A", "none"), ("Ctrl+I", "invert")] {
			if cx.press(k) {
				let mut p = json!({ "how": how });
				if t == "points" && how != "invert" {
					p["points"] = json!(true);
				}
				cx.run("stroke.select", p);
			}
		}
		if cx.press("B") {
			self.begin(e, Kind::Box(None)).keys = true;
			return;
		}
		if matches!(e.pg.see, See::Flat(_)) {
			for (k, w) in [("G", What::Move), ("R", What::Turn), ("S", What::Size)] {
				if cx.press(k) {
					self.start(cx, e, w);
					return;
				}
			}
		} else {
			// in the scene the tools of the 3D view do it, along all three axes
			for (k, w) in [("G", crate::tool::What::Move), ("R", crate::tool::What::Turn), ("S", crate::tool::What::Scale)] {
				if cx.press(k) {
					cx.start = Some(crate::tool::Start::new(w));
					return;
				}
			}
		}
		if self.shown.some && (cx.press("X") || cx.press("Delete")) {
			cx.run("stroke.delete", json!({ "points": true }));
		}
		let _ = ui;
		cx.area = Some(area());
		cx.shortcuts(&["drawing"]);
		cx.area = None;
	}
	fn start(&mut self, cx: &mut Cx, e: &Env, what: What) {
		match self.grab(cx, e, what) {
			Some(w) => (w.keys, w.moved) = (true, true),
			None => cx.say(tr("Select strokes first")),
		}
	}
	/// A command from a menu or a key: tools take over what the mouse does better, the rest runs.
	fn command(&mut self, cx: &mut Cx, e: &Env, id: &'static str, p: Option<Json>) {
		cx.area = None;
		let reg = cx.s.reg.clone();
		let Some(c) = reg.get(id) else { return };
		let ours = ["drawing.", "stroke.", "shape.", "text.", "callout.", "layer.", "frame.", "motion.", "palette."].iter().any(|x| id.starts_with(x));
		if !ours || matches!(id, "drawing.add" | "drawing.export_image" | "text.load_font") {
			let last = std::mem::take(&mut self.last);
			cx.invoke(id);
			self.last = last;
			return;
		}
		if id.starts_with("frame.") && c.drag.is_some() && p.is_none() {
			// along the time there is nothing to pull here
			cx.ask = Some(crate::cx::Ask { id, params: json!({}) });
			return;
		}
		let tool = |cx: &mut Cx, t: &str| cx.prefs.draw.tool = t.into();
		match id {
			"stroke.cut" => return tool(cx, "knife"),
			"stroke.trim" => return tool(cx, "trim"),
			"drawing.erase" => return tool(cx, "erase"),
			"text.add" => return tool(cx, "text"),
			"stroke.transform" | "drawing.transform" if p.is_none() => return self.start(cx, e, What::Move),
			"stroke.select" if p.is_none() => {
				self.begin(e, Kind::Box(None)).keys = true;
				return;
			}
			"drawing.fill" if p.is_none() => {
				tool(cx, "fill");
				return;
			}
			"drawing.move_pin" | "drawing.add_pins" | "drawing.remove_pin" => return tool(cx, "rig"),
			"callout.add" | "callout.badge" | "callout.highlight" | "callout.dimension" => {
				cx.prefs.draw.callout = match id { "callout.add" => "callout", "callout.badge" => "badge", "callout.highlight" => "highlight", _ => "dimension" }.into();
				return tool(cx, "callout");
			}
			_ => {}
		}
		if let Some(k) = id.strip_prefix("shape.").filter(|k| r3d_2d::shape::def(k).is_some()) {
			cx.prefs.draw.shape = k.into();
			return tool(cx, "shape");
		}
		if let (Some(d), None) = (c.drag, &p) {
			let center = self.shown.frame.map_or_else(|| e.pg.from(e.m.at).unwrap_or(Vec2::ZERO), |f| f.mid());
			let live = Live::new(cx);
			let last = (e.m.at - e.pg.to2(center)).angle();
			let w = self.begin(e, Kind::Drive { id, params: Map::new(), drag: d, center, turned: 0.0, last, wheel: None });
			(w.live, w.keys, w.moved) = (Some(live), true, true);
			return;
		}
		if let Err(why) = c.available(&cx.s) {
			return cx.fail(why);
		}
		let need = c.schema["required"].as_array().is_some_and(|r| !r.is_empty());
		let params = p.unwrap_or(json!({}));
		// what does not work without settings asks for them
		if need || cx.run(id, params.clone()).is_none() {
			cx.ask = Some(crate::cx::Ask { id, params });
		}
	}

	// ---- going on
	fn go(&mut self, cx: &mut Cx, ui: &mut Ui, e: &Env, mut w: Work) {
		let (pg, m) = (e.pg, e.m);
		w.moved |= m.at.distance(w.start) > 3.0;
		if m.esc || (m.right && !matches!(w.kind, Kind::Pen(_))) {
			cx.muted = m.right;
			if let Kind::Dial { what, old, .. } = w.kind {
				let t = cx.prefs.draw.tool.clone();
				set_dial(cx, pg, what, &t, old);
			}
			if let Some(l) = w.live {
				l.cancel(cx);
			}
			return;
		}
		let presses = std::mem::take(&mut cx.presses);
		w.keyboard(presses);
		let done = if w.keys { m.pressed || m.enter } else { !m.down };
		if w.keys && m.pressed {
			// the click that ends it selects nothing
			cx.muted = true;
		}
		match &mut w.kind {
			Kind::Pen(p) => {
				let s = cx.placed();
				let speed = cx.prefs.draw.speed;
				for (q, f) in trail(ui) {
					let f = f.unwrap_or_else(|| if speed { p.guess(q) } else { 1.0 });
					p.add(cx, pg, &s, q, f);
				}
				if p.straight && m.m.shift && p.points.len() > 1 {
					// 15 degree steps with Ctrl
					let n = p.points.len();
					let (a, mut b) = (p.points[0], p.points[n - 1]);
					if m.m.command {
						b = a + around((b - a).truncate(), PI / 12.0).extend(b.z - a.z);
					}
					p.points = vec![a, b];
					p.press = vec![1.0, 1.0];
				}
				let (d, set) = cx.prefs.draw.brush_params(pg.unit);
				let mut k = r3d_2d::pen::stroke(&d, &set, &p.points, &p.press, cx.prefs.draw.pen_fill);
				(k.stroke_color, k.fill_color, k.fill) = (cx.prefs.draw.line.into(), cx.prefs.draw.fill.into(), cx.prefs.draw.pen_fill);
				p.stroke = Some(k);
				if done {
					let Kind::Pen(p) = w.kind else { return };
					let id = d.id.trim_start_matches("draw_").to_string();
					let pts: Vec<Json> = p.points.iter().map(|q| if q.z.abs() < 1e-7 { xy(q.truncate()) } else { json!([num(q.x), num(q.y), num(q.z)]) }).collect();
					let own: Map<String, Json> = set.iter().map(|(k, v)| (k.clone(), v.to_json())).collect();
					let st = &mut cx.prefs.draw;
					let c = st.line;
					st.used(c);
					let mut j = json!({ "points": pts, "brush": id, "color": color(c) });
					if !own.is_empty() {
						j["brush_settings"] = Json::Object(own);
					}
					if p.press.iter().any(|x| *x != 1.0) {
						j["pressure"] = p.press.iter().map(|x| num(*x)).collect();
					}
					if st.pen_fill {
						(j["fill"], j["closed"]) = (color(st.fill), json!(true));
					}
					if st.behind {
						j["behind"] = json!(true);
					}
					cx.run("drawing.add_stroke", j);
					return;
				}
			}
			Kind::Rub { path, m: lm, last } => {
				let r = {
					let k = geo::plane_scale(lm).max(1e-9);
					cx.prefs.draw.eraser_size * pg.px(pg.from(m.at).unwrap_or(Vec2::ZERO)) / k
				};
				let mut new = Vec::new();
				for (q, _) in trail(ui) {
					if q.distance(*last) > (cx.prefs.draw.eraser_size * 0.2).max(1.0)
						&& let Some(p) = pg.on(q, lm)
					{
						new.push(p);
						*last = q;
					}
				}
				let st = &cx.prefs.draw;
				let mode = if st.tool == "pen" { "point".to_string() } else { st.eraser.clone() };
				let mut j = json!({ "radius": num(r), "mode": mode });
				if st.all_layers {
					j["all_layers"] = json!(true);
				}
				if mode == "soft" {
					j["strength"] = num(st.eraser_strength);
				}
				let live = w.live.as_mut().unwrap();
				let first = live.run.is_none();
				let from = path[path.len() - 1];
				path.extend(&new);
				let whole = |j: &Json, p: &[Vec2]| { let mut j = j.clone(); j["path"] = p.iter().map(|p| xy(*p)).collect(); j };
				if first || (mode == "soft" && !new.is_empty()) {
					live.set(cx, "drawing.erase", whole(&j, path));
				} else if !new.is_empty() {
					// only the new piece of the way: what is gone is gone
					new.insert(0, from);
					if let Err(e) = cx.s.quiet("drawing.erase", whole(&j, &new)) {
						live.error = Some(format!("{e:#}"));
					}
					live.run = Some(("drawing.erase", whole(&j, path)));
				}
				if done {
					let live = w.live.take().unwrap();
					if let Some(e) = &live.error {
						cx.fail(e.clone());
					}
					live.end(cx);
					return;
				}
			}
			Kind::Box(from) => {
				if from.is_none() {
					if m.pressed {
						(*from, w.keys) = (Some(m.at), false);
						cx.muted = false;
					}
					self.work = Some(w);
					return;
				}
				if done {
					let a = from.unwrap();
					if a.distance(m.at) > 3.0 {
						self.region(cx, e, &Region::Box(Rect::from_two_pos(a, m.at)));
					} else if !m.m.shift && !self.shown.strokes.is_empty() {
						cx.run("stroke.select", json!({ "how": "none" }));
					}
					return;
				}
			}
			Kind::Lasso(l) => {
				if l.last().is_none_or(|p| p.distance(m.at) > 3.0) {
					l.push(m.at);
				}
				if done {
					let Kind::Lasso(l) = w.kind else { return };
					if l.len() > 2 {
						self.region(cx, e, &Region::Lasso(l));
					} else if !self.shown.strokes.is_empty() {
						cx.run("stroke.select", json!({ "how": "none" }));
					}
					return;
				}
			}
			Kind::Grab(_) => {
				if w.moved {
					self.pull(cx, e, &mut w);
				}
				if done {
					let live = w.live.take().unwrap();
					if w.moved { live.end(cx); } else { live.cancel(cx); }
					return;
				}
			}
			Kind::Shape(a) => {
				let a = *a;
				if let Some(b) = Self::spot(cx, e, &mut w) {
					let (st, k) = (&cx.prefs.draw, pg.unit);
					let kind = st.shape.clone();
					let def = r3d_2d::shape::def(&kind);
					let has = |n: &str| def.as_ref().is_some_and(|d| d.prop(n).is_some());
					let line = has("from") && has("to") || has("wavelength") || matches!(kind.as_str(), "polyline" | "arc" | "spiral");
					let mut p = st.style(k, !line);
					p.insert("kind".into(), json!(kind));
					let s = cx.placed();
					let li = cx.s.doc.drawings.get(pg.drawing).and_then(|d| c2::writable(d, "").ok()).unwrap_or(0);
					let back = layer_matrix(&s, pg, li).inverse();
					let f = |p: Vec2| xy(back.transform_point3(p.extend(0.0)).truncate());
					if w.moved {
						let mut d = b - a;
						if m.m.shift {
							d = if line { around(d, PI / 12.0) } else { Vec2::splat(d.abs().max_element()) * Vec2::new(d.x.signum(), d.y.signum()) };
						}
						let (x, y) = if m.m.alt { (a - d, a + d) } else { (a, a + d) };
						p.insert("corner_a".into(), f(x));
						p.insert("corner_b".into(), f(y));
						cx.hint = format!("{}   {} x {}      {}", tr(def.as_ref().map_or("Shape", |d| &d.label)), number(d.x.abs() as f64), number(d.y.abs() as f64), tr("Shift: same sides, Alt: from the middle, Ctrl: snap"));
					} else {
						p.insert("at".into(), f(a));
					}
					let live = w.live.as_mut().unwrap();
					if w.moved || done {
						live.set(cx, "shape.add", Json::Object(p));
					}
				}
				if done {
					let c = cx.prefs.draw.fill;
					cx.prefs.draw.used(c);
					w.live.take().unwrap().end(cx);
					return;
				}
			}
			Kind::Words(a) => {
				let a = *a;
				if done {
					let b = pg.from(m.at).unwrap_or(a);
					let s = cx.placed();
					let Some((li, lm)) = self.layer(cx, pg) else { return };
					let _ = s;
					let f = |p: Vec2| xy(lm.inverse().transform_point3(p.extend(0.0)).truncate());
					let st = &mut cx.prefs.draw;
					let c = st.fill;
					st.used(c);
					let mut p = json!({ "text": "", "size": num(st.text_size * pg.unit), "color": color(c) });
					if !st.font.is_empty() {
						p["font"] = json!(st.font);
					}
					if w.moved && (b - a).abs().min_element() > e.near {
						(p["corner_a"], p["corner_b"]) = (f(a), f(b));
					} else {
						p["at"] = f(a);
					}
					cx.commit();
					let (steps, before) = (cx.s.history().0.len(), cx.s.snapshot());
					if cx.run("text.add", p).is_some() {
						let n = cx.s.doc.drawings.get(pg.drawing).and_then(|d| { let l = d.layers.get(li)?; Some(l.frames[eval::drawing_at(l, cx.time())?.0].strokes.len()) }).unwrap_or(1);
						self.begin_text(cx, e, li, n.saturating_sub(1), 0, Some((steps, before)));
					}
					return;
				}
			}
			Kind::Knife(l) => {
				if l.last().is_none_or(|p| p.distance(m.at) > 3.0) {
					l.push(m.at);
				}
				if done {
					let Kind::Knife(l) = w.kind else { return };
					let Some((_, lm)) = self.layer(cx, pg) else { return };
					let mut p: Vec<Vec2> = l.iter().filter_map(|q| pg.on(*q, &lm)).collect();
					if m.m.shift && p.len() > 2 {
						p = vec![p[0], p[p.len() - 1]];
					}
					if p.len() > 1 {
						let mut j = json!({ "path": p.iter().map(|p| xy(*p)).collect::<Vec<_>>() });
						if self.shown.strokes.is_empty() {
							j["strokes"] = json!(["*"]);
						}
						cx.run("stroke.cut", j);
					}
					return;
				}
			}
			Kind::Trim(list) => {
				let s = cx.placed();
				let li = cx.s.doc.drawings.get(pg.drawing).and_then(|d| c2::writable(d, "").ok()).unwrap_or(0);
				let lm = layer_matrix(&s, pg, li);
				let r = e.near * 0.75 / geo::plane_scale(&lm).max(1e-9);
				for q in trail(ui).into_iter().map(|t| t.0).chain(list.is_empty().then_some(m.at)) {
					let Some(p) = pg.on(q, &lm) else { continue };
					if cx.s.quiet("stroke.trim", json!({ "at": xy(p), "radius": num(r) })).is_ok() {
						list.push(p);
					}
				}
				if done {
					let l = std::mem::take(list);
					let live = w.live.take().unwrap();
					live.cancel(cx);
					if l.is_empty() {
						cx.say(tr("There is no line here"));
					} else {
						cx.batch(tr("Trim Stroke"), l.iter().map(|p| json!({ "id": "stroke.trim", "params": { "at": xy(*p), "radius": num(r) } })).collect());
					}
					return;
				}
			}
			Kind::Pin(i) => {
				let i = *i;
				let s = cx.placed();
				let li = cx.s.doc.drawings.get(pg.drawing).and_then(|d| c2::writable(d, "").ok()).unwrap_or(0);
				if w.moved
					&& let Some(q) = pg.on(m.at, &layer_matrix(&s, pg, li))
				{
					let key = c2::auto_key(&cx.s);
					w.live.as_mut().unwrap().set(cx, "drawing.move_pin", json!({ "index": i, "to": xy(q), "key": key }));
				}
				if done {
					let live = w.live.take().unwrap();
					if live.run.is_some() { live.end(cx); } else { live.cancel(cx); }
					return;
				}
			}
			Kind::Bone { armature, name, head, turned, last } => {
				let a = (m.at - pg.to2(*head)).angle();
				*turned += wrap(a - *last);
				*last = a;
				let s = cx.placed();
				let w3 = s.world.matrix(pg.object);
				let mut deg = -turned.to_degrees() * if matches!(pg.see, See::Flat(Flat { mirror: true, .. })) { -1.0 } else { 1.0 };
				if snapping(cx, m.m) {
					deg = (deg / 15.0).round() * 15.0;
				}
				let axis = w3.z_axis.truncate().normalize_or(Vec3::Z);
				let at = w3.transform_point3(head.extend(0.0));
				let arm = cx.s.doc.objects.get(*armature).map(|o| o.name.clone()).unwrap_or_default();
				let p = json!({ "armature": arm, "bones": [name.clone()], "axis": [num(axis.x), num(axis.y), num(axis.z)], "angle": num(deg), "center": [num(at.x), num(at.y), num(at.z)] });
				cx.hint = format!("{name}   {}°", number(deg as f64));
				w.live.as_mut().unwrap().set(cx, "pose.transform", p);
				if done {
					let live = w.live.take().unwrap();
					if w.moved { live.end(cx); } else { live.cancel(cx); }
					return;
				}
			}
			Kind::Handle { layer, stroke, point, left } => {
				let s = cx.placed();
				let (layer, stroke, point, left) = (*layer, *stroke, *point, *left);
				if w.moved
					&& let Some(q) = pg.on(m.at, &layer_matrix(&s, pg, layer))
				{
					let mut p = json!({ "layer": Self::name(cx, pg, layer), "strokes": [stroke], "point": point, "handle": if left { "left" } else { "right" }, "to": xy(q) });
					if m.m.alt || m.m.shift {
						p["other"] = json!(if m.m.alt { "free" } else { "mirrored" });
					}
					w.live.as_mut().unwrap().set(cx, "stroke.move_point", p);
				}
				cx.hint = tr("Alt: only this handle, Shift: both the same").into();
				if done {
					let live = w.live.take().unwrap();
					if live.run.is_some() { live.end(cx); } else { live.cancel(cx); }
					return;
				}
			}
			Kind::Label { from, second } => {
				if done {
					let (from, second) = (from.clone(), *second);
					let to = if second { self.target(cx, e, m.at) } else { None };
					self.end_label(cx, e, from, to, second, w.start, w.moved);
					return;
				}
			}
			Kind::Drive { id, params, drag, center, turned, last, wheel } => {
				let id = *id;
				let c = pg.to2(*center);
				if m.wheel != 0.0
					&& let Some(n) = cx.s.reg.get(id).and_then(|c| c.wheel)
				{
					let base = cx.s.reg.get(id).and_then(|c| c.schema["properties"][n]["default"].as_i64()).unwrap_or(1);
					*wheel = Some((wheel.unwrap_or(base) + m.wheel as i64).max(1));
					params.insert(n.into(), json!(wheel));
				}
				let t = { let s = w.typed.trim_end_matches(['.', '/']); (!s.is_empty() && s != "-").then(|| r3d_anim::expr::eval(s, &|_| None).ok().map(|v| v as f32)).flatten() };
				let snap = m.m.command;
				let px = pg.px(*center);
				let far = |p: Pos2| (p - c).length().max(1.0);
				match *drag {
					Drag::Length(n) => {
						params.insert(n.into(), num(t.unwrap_or((far(m.at) - far(w.start)) * px)));
					}
					Drag::Factor(n) => {
						let v = match id {
							"stroke.thickness" => far(m.at) / far(w.start),
							"stroke.opacity" => (1.0 + (m.at.x - w.start.x) / 300.0).clamp(0.0, 1.0),
							_ => (m.at.x - w.start.x) / 300.0,
						};
						params.insert(n.into(), num(t.unwrap_or(if snap { (v * 10.0).round() / 10.0 } else { v })));
					}
					Drag::Angle(n) => {
						let a = (m.at - c).angle();
						*turned += wrap(a - *last);
						*last = a;
						params.insert(n.into(), num(t.map_or(-*turned, |t| t.to_radians())));
					}
					Drag::Vector(n) => {
						let s = cx.placed();
						let li = self.shown.strokes.first().map_or(0, |s| s.layer);
						let back = layer_matrix(&s, pg, li).inverse();
						if let (Some(a), Some(b)) = (pg.from(w.start), pg.from(m.at)) {
							let mut d = b - a;
							match (w.axis, t) {
								(Some(k), Some(t)) => { d = Vec2::ZERO; d[k] = t }
								(Some(k), None) => d[1 - k] = 0.0,
								(None, Some(t)) => d = Vec2::new(t, 0.0),
								_ => {}
							}
							let v = back.transform_vector3(d.extend(0.0));
							params.insert(n.into(), json!([num(v.x), num(v.y), 0.0]));
						}
					}
					Drag::Point(n) => {
						let s = cx.placed();
						let li = cx.s.doc.drawings.get(pg.drawing).and_then(|d| c2::writable(d, "").ok()).unwrap_or(0);
						if let Some(q) = pg.on(m.at, &layer_matrix(&s, pg, li)) {
							params.insert(n.into(), xy(q));
						}
					}
				}
				let p = Json::Object(params.clone());
				let label = cx.s.reg.get(id).map_or(id, |c| c.label);
				let show: Vec<String> = params.iter().map(|(k, v)| format!("{}: {}", tr(&crate::props::nice(k)), match v { Json::Array(l) => l.iter().take(2).filter_map(|x| x.as_f64()).map(number).collect::<Vec<_>>().join("  "), Json::Number(n) => number(n.as_f64().unwrap_or(0.0)), v => v.to_string() })).collect();
				let live = w.live.as_mut().unwrap();
				live.set(cx, id, p);
				let bad = live.error.clone().unwrap_or_default();
				cx.hint = format!("{}   {}   {bad}      {}", tr(label), show.join("   "), tr("X Y: axis, numbers, Enter: confirm, Esc: cancel"));
				if done {
					w.live.take().unwrap().end(cx);
					return;
				}
			}
			Kind::Dial { what, center, .. } => {
				let (what, far) = (*what, m.at.distance(*center));
				let t = cx.prefs.draw.tool.clone();
				let v = w.typed();
				set_dial(cx, pg, what, &t, if what == "size" { v.unwrap_or(far) } else { v.unwrap_or(far / 100.0) });
				if done {
					return;
				}
			}
			Kind::Drop => {
				if let Some(c) = self.sample(cx, e) {
					let st = &mut cx.prefs.draw;
					let fill = m.m.shift || st.tool == "fill";
					if fill { st.fill = c } else { st.line = c }
				}
				if done {
					return;
				}
			}
			Kind::Guide(k, i) => {
				let (k, i) = (*k, *i);
				if done {
					let out = pg.rect.shrink(18.0).contains(m.at);
					if let Some(d) = cx.s.doc.drawings.get(pg.drawing) {
						let (mut x, mut y) = c2::palette::guides(d);
						let l = if k == 0 { &mut x } else { &mut y };
						if let Some(i) = i.filter(|i| *i < l.len()) {
							l.remove(i);
						}
						if let (true, Some(p)) = (out, Self::spot(cx, e, &mut w)) {
							let v = if cx.prefs.draw.snap_grid { let g = cx.prefs.draw.grid_step * pg.unit; (p[k] / g).round() * g } else { p[k] };
							l.push(v);
						}
						let p = json!({ if k == 0 { "x" } else { "y" }: l.iter().map(|v| num(*v)).collect::<Vec<_>>() });
						cx.run("drawing.guides", p);
					}
					return;
				}
			}
		}
		self.work = Some(w);
	}
	/// Move, turn or scale by the pointer.
	fn pull(&mut self, cx: &mut Cx, e: &Env, w: &mut Work) {
		let (pg, m) = (e.pg, e.m);
		let (typed, axis, keys) = (w.typed(), w.axis, w.keys);
		let snap = snapping(cx, m.m);
		let Kind::Grab(g) = &mut w.kind else { return };
		let Some(at) = pg.from(m.at) else { return };
		w.marks.clear();
		let mid = g.frame.mid();
		let mut p = json!({ "space": "drawing" });
		let text = match g.what {
			What::Move => {
				let mut d = at - g.from;
				let lock = axis.or_else(|| (!keys && m.m.shift).then(|| (d.y.abs() > d.x.abs()) as usize));
				if let Some(k) = lock {
					d[1 - k] = 0.0;
				}
				if let (true, Some(s)) = (snap, &w.snaps) {
					let c = g.frame.corners();
					let l: Vec<Vec2> = c.iter().copied().chain([mid]).map(|p| p + d).collect();
					let mut k = s.shift(&l, e.near, &mut w.marks);
					if let Some(a) = lock {
						k[1 - a] = 0.0;
						w.marks.retain(|x| x.0 == a);
					}
					d += k;
				}
				if let Some(t) = typed {
					d = match lock { Some(1) => Vec2::new(0.0, t), _ => Vec2::new(t, 0.0) };
				}
				p["translate"] = json!([num(d.x), num(d.y), 0.0]);
				format!("{}   {}  {}", tr("Move"), number(d.x as f64), number(d.y as f64))
			}
			What::Turn => {
				let a = (m.at - pg.to2(mid)).angle();
				g.turned += wrap(a - g.last);
				g.last = a;
				let mut deg = -g.turned.to_degrees() * if matches!(pg.see, See::Flat(Flat { mirror: true, .. })) { -1.0 } else { 1.0 };
				if m.m.shift || snap {
					deg = (deg / 15.0).round() * 15.0;
				}
				let deg = typed.unwrap_or(deg);
				(p["axis"], p["angle"], p["center"]) = (json!([0, 0, 1]), num(deg), json!([num(mid.x), num(mid.y), 0.0]));
				format!("{}   {}°", tr("Rotate"), number(deg as f64))
			}
			What::Size => {
				let c = pg.to2(mid);
				let k = typed.unwrap_or(m.at.distance(c) / w.start.distance(c).max(4.0));
				let k = if snap && typed.is_none() { (k * 10.0).round() / 10.0 } else { k };
				let v = match axis { Some(0) => Vec2::new(k, 1.0), Some(_) => Vec2::new(1.0, k), None => Vec2::splat(k) };
				(p["scale"], p["center"]) = (json!([num(v.x), num(v.y), 1.0]), json!([num(mid.x), num(mid.y), 0.0]));
				format!("{}   {}  {}", tr("Scale"), number(v.x as f64), number(v.y as f64))
			}
			What::Scale(u, v) => {
				let hold = g.frame.at(u, v);
				let fix = if m.m.alt { mid } else { g.frame.at(1.0 - u, 1.0 - v) };
				let (ex, ey) = g.frame.axes();
				let mut to = hold + (at - g.from);
				if snap && let Some(s) = &w.snaps {
					to += s.shift(&[to], e.near, &mut w.marks);
				}
				let f = |x: Vec2, part: f32| { let l = (hold - fix).dot(x); if part == 0.5 || l.abs() < 1e-9 { 1.0 } else { (to - fix).dot(x) / l } };
				let mut k = Vec2::new(f(ex, u), f(ey, v));
				if m.m.shift {
					let b = if v == 0.5 || u != 0.5 && k.x.abs() > k.y.abs() { k.x } else { k.y };
					k = Vec2::splat(b);
				}
				if let Some(t) = typed {
					k = Vec2::new(if u == 0.5 && !m.m.shift { 1.0 } else { t }, if v == 0.5 && !m.m.shift { 1.0 } else { t });
				}
				// nothing can be scaled back from zero
				k = Vec2::new(if k.x.abs() < 1e-3 { 1e-3 } else { k.x }, if k.y.abs() < 1e-3 { 1e-3 } else { k.y });
				(p["scale"], p["center"]) = (json!([num(k.x), num(k.y), 1.0]), json!([num(fix.x), num(fix.y), 0.0]));
				if ex.y.abs() > 1e-6 {
					p["basis"] = json!([[num(ex.x), num(ex.y), 0.0], [num(-ex.y), num(ex.x), 0.0], [0, 0, 1]]);
				}
				format!("{}   {}  {}", tr("Scale"), number(k.x as f64), number(k.y as f64))
			}
		};
		let t = &cx.s.doc.active_scene().tools;
		if t.proportional && self.shown.some {
			p["falloff"] = num(t.proportional_size * pg.unit);
		}
		let live = w.live.as_mut().unwrap();
		live.set(cx, "stroke.transform", p);
		let bad = live.error.clone().unwrap_or_default();
		cx.hint = format!("{text}   {bad}      {}", if keys { tr("X Y: axis, Ctrl: snap, numbers, Enter: confirm, Esc: cancel") } else { tr("Shift: straight or in proportion, Alt: from the middle, Ctrl: snap") });
	}
	/// Colour under the pointer: what the canvas shows, or that of a stroke in the scene.
	fn sample(&self, cx: &mut Cx, e: &Env) -> Option<[f32; 4]> {
		if let Some(c) = self.colors.get(&e.pg.id).and_then(|c| c.at(e.m.at)).filter(|c| c[3] > 0.02) {
			return Some(c);
		}
		let h = self.pick(cx, e, e.pg.from(e.m.at)?)?;
		let s = self.stroke(cx, e.pg, h.layer, h.stroke)?;
		Some(if s.stroke { s.stroke_color } else { s.fill_color }.to_array())
	}
	#[allow(clippy::too_many_arguments)]
	fn end_label(&mut self, cx: &mut Cx, e: &Env, from: Json, to: Option<Json>, second: bool, start: Pos2, moved: bool) {
		let pg = e.pg;
		let screen = matches!(pg.see, See::Flat(_)) && pg.screen;
		// on the canvas in pixels; in a view that does not look through the camera only the point counts
		let off = (screen && moved).then(|| pg.from(e.m.at).zip(pg.from(start))).flatten().map(|(a, b)| a - b);
		let st = &cx.prefs.draw;
		let kind = st.callout.clone();
		let mut p = json!({ "look": st.look });
		let id = match kind.as_str() {
			"badge" => "callout.badge",
			"highlight" => "callout.highlight",
			"dimension" => "callout.dimension",
			_ => "callout.add",
		};
		if second {
			let Some(to) = to else { return cx.say(tr("End on a second thing in the scene")) };
			(p["a"], p["b"]) = (from, to);
		} else {
			p["at"] = from;
			if kind == "highlight" {
				// the whole thing, not the point
				if let Some(n) = p["at"]["object"].as_str().map(str::to_string) {
					p["at"] = json!(n);
				}
			} else if let Some(o) = off.filter(|_| kind == "callout") {
				p["offset"] = xy(o);
			}
			if kind == "callout" {
				p["text"] = p["at"]["object"].as_str().unwrap_or("Label").into();
			}
		}
		if pg.screen {
			p["drawing"] = json!(cx.s.doc.objects.get(pg.object).map(|o| o.name.clone()).unwrap_or_default());
		}
		let Some(r) = cx.run(id, p) else { return };
		if kind != "callout" {
			return;
		}
		let (Some(n), Some(o)) = (r["name"].as_str(), r["drawing"].as_str()) else { return };
		let Some(d) = cx.s.doc.find::<Object>(o).and_then(|o| cx.s.doc.objects.get(o)?.data_id::<Drawing>()).and_then(|d| cx.s.doc.drawings.get(d)) else { return };
		let li = d.layer_index(&d.active_layer).unwrap_or(0);
		let Some((f, _)) = d.layers.get(li).and_then(|l| eval::drawing_at(l, cx.time())) else { return };
		if let Some(i) = d.layers[li].frames[f].strokes.iter().position(|s| s.name == n) {
			self.label = Some(Label { layer: d.layers[li].name.clone(), index: i, text: n.into(), fresh: true });
		}
	}
	pub fn begin_label(&mut self, cx: &mut Cx, pg: &Page, layer: usize, i: usize) {
		let Some(s) = self.stroke(cx, pg, layer, i) else { return };
		let text = r3d_2d::shape::def(&s.kind).map(|d| d.get(&s.params, "text")).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
		self.label = Some(Label { layer: Self::name(cx, pg, layer), index: i, text, fresh: true });
	}

	// ---- typing
	/// The letter next to a point of the screen.
	fn letter(&self, cx: &mut Cx, pg: &Page, layer: usize, i: usize, at: Pos2) -> Option<usize> {
		let s = cx.placed();
		let k = self.stroke(cx, pg, layer, i)?;
		let b = r3d_2d::text::block(&s.doc, &k.params, s.time, s.doc.active_scene().fps)?;
		let p = pg.on(at, &(layer_matrix(&s, pg, layer) * eval::placement(k)))?;
		Some(r3d_2d::text::letter_at(&b, p))
	}
	fn begin_text(&mut self, cx: &mut Cx, e: &Env, layer: usize, i: usize, caret: usize, new: Option<(usize, (Document, Mode))>) {
		cx.commit();
		let made = new.is_some();
		let (steps, before) = new.unwrap_or_else(|| (cx.s.history().0.len(), cx.s.snapshot()));
		let name = Self::name(cx, e.pg, layer);
		if !made {
			cx.run("stroke.select", json!({ "layer": name, "strokes": [i], "alone": true }));
		}
		let since = cx.ctx.input(|i| i.time);
		self.typing = Some(Typing { page: e.pg.id, drawing: e.pg.drawing, layer: name, index: i, caret, anchor: caret, made, steps, before, since, drag: !made });
		cx.ctx.request_repaint();
	}
	/// The stroke being typed into.
	pub fn typed<'a>(&self, cx: &'a Cx) -> Option<(usize, &'a Stroke)> {
		let t = self.typing.as_ref()?;
		let d = cx.s.doc.drawings.get(t.drawing)?;
		let li = d.layer_index(&t.layer)?;
		let l = &d.layers[li];
		l.frames[eval::drawing_at(l, cx.time())?.0].strokes.get(t.index).filter(|s| s.kind == "text").map(|s| (li, s))
	}
	pub fn end_text(&mut self, cx: &mut Cx) {
		let empty = self.typed(cx).is_none_or(|s| s.1.params.get("text").and_then(|v| v.as_str()).is_some_and(|t| t.trim().is_empty()));
		let Some(t) = self.typing.take() else { return };
		if empty {
			cx.s.rewind(t.steps, t.before);
			if !t.made {
				cx.run("stroke.delete", json!({ "layer": t.layer, "strokes": [t.index] }));
			}
		} else {
			cx.s.merge(t.steps, tr("Edit Text"), t.before);
		}
		cx.last = None;
	}
	/// Letters go into the text. True while it wants everything.
	fn type_text(&mut self, cx: &mut Cx, ui: &Ui, resp: &Response, e: &Env) -> bool {
		if self.typing.as_ref().is_some_and(|t| t.page != e.pg.id) {
			return false;
		}
		let s = cx.placed();
		let Some((li, k)) = self.typed(cx) else {
			// somebody took it away
			self.typing = None;
			return false;
		};
		let b = r3d_2d::text::block(&s.doc, &k.params, s.time, s.doc.active_scene().fps);
		let mut words: Vec<String> = { use unicode_segmentation::UnicodeSegmentation; k.params.get("text").and_then(|v| v.as_str()).unwrap_or("").graphemes(true).map(str::to_string).collect() };
		let place = layer_matrix(&s, e.pg, li) * eval::placement(k);
		if e.m.pressed && resp.contains_pointer() {
			let inside = b.as_ref().zip(e.pg.on(e.m.at, &place)).is_some_and(|(b, p)| { let pad = b.size * 0.4; p.cmpge(b.layout.lo - pad).all() && p.cmple(b.layout.hi + pad).all() });
			if !inside {
				self.end_text(cx);
				cx.muted = true;
				return true;
			}
			self.typing.as_mut().unwrap().drag = true;
		}
		let near = b.as_ref().zip(e.pg.on(e.m.at, &place)).map(|(b, p)| r3d_2d::text::letter_at(b, p));
		let t = self.typing.as_mut().unwrap();
		if t.drag {
			if e.m.down {
				if let Some(n) = near {
					t.caret = n;
					if e.m.pressed && !e.m.m.shift {
						t.anchor = n;
					}
				}
			} else {
				t.drag = false;
			}
		}
		cx.presses.clear();
		cx.hint = tr("Type. Enter: new line, Shift+arrows: select, Esc or a click beside: done").into();
		let (layer, index) = (t.layer.clone(), t.index);
		let up_down = |c: usize, dir: f32| b.as_ref().map_or(c, |b| { let (x, top, bottom) = r3d_2d::text::caret(b, c); r3d_2d::text::letter_at(b, Vec2::new(x, (top + bottom) * 0.5 + dir * (top - bottom).abs() * 1.05)) });
		let put = |cx: &mut Cx, t: &mut Typing, words: &mut Vec<String>, new: &str| {
			let (a, z) = (t.caret.min(t.anchor).min(words.len()), t.caret.max(t.anchor).min(words.len()));
			if a == z && new.is_empty() {
				return;
			}
			if let Some(r) = cx.run("text.edit", json!({ "layer": layer, "strokes": [index], "from": a, "to": z, "insert": new })) {
				t.caret = r["cursor"].as_u64().unwrap_or(0) as usize;
				t.anchor = t.caret;
				use unicode_segmentation::UnicodeSegmentation;
				*words = r["text"].as_str().unwrap_or("").graphemes(true).map(str::to_string).collect();
			}
		};
		let events = ui.input(|i| i.events.clone());
		let mut end = false;
		for ev in events {
			let t = self.typing.as_mut().unwrap();
			let n = words.len();
			match ev {
				Event::Text(x) if !e.m.m.command => put(cx, t, &mut words, &x),
				Event::Ime(egui::ImeEvent::Commit(x)) | Event::Paste(x) => put(cx, t, &mut words, &x.replace("\r\n", "\n")),
				Event::Copy | Event::Cut => {
					let (a, z) = (t.caret.min(t.anchor), t.caret.max(t.anchor).min(n));
					if a < z {
						ui.ctx().copy_text(words[a..z].concat());
						if matches!(ev, Event::Cut) {
							put(cx, t, &mut words, "");
						}
					}
				}
				Event::Key { key, pressed: true, modifiers, .. } => {
					let word = |mut i: usize, back: bool| {
						let blank = |i: usize| words[i].chars().all(char::is_whitespace);
						if back {
							while i > 0 && blank(i - 1) { i -= 1 }
							while i > 0 && !blank(i - 1) { i -= 1 }
						} else {
							while i < n && !blank(i) { i += 1 }
							while i < n && blank(i) { i += 1 }
						}
						i
					};
					let line = |i: usize, back: bool| if back { (0..i).rev().find(|j| words[*j] == "\n").map_or(0, |j| j + 1) } else { (i..n).find(|j| words[*j] == "\n").unwrap_or(n) };
					let (ctrl, c) = (modifiers.command, t.caret.min(n));
					let go = match key {
						Key::ArrowLeft => Some(if ctrl { word(c, true) } else if t.caret != t.anchor && !modifiers.shift { t.caret.min(t.anchor) } else { c.saturating_sub(1) }),
						Key::ArrowRight => Some(if ctrl { word(c, false) } else if t.caret != t.anchor && !modifiers.shift { t.caret.max(t.anchor) } else { (c + 1).min(n) }),
						Key::ArrowUp => Some(up_down(c, 1.0)),
						Key::ArrowDown => Some(up_down(c, -1.0)),
						Key::Home => Some(if ctrl { 0 } else { line(c, true) }),
						Key::End => Some(if ctrl { n } else { line(c, false) }),
						_ => None,
					};
					if let Some(c) = go {
						t.caret = c;
						if !modifiers.shift {
							t.anchor = c;
						}
						t.since = ui.input(|i| i.time);
						continue;
					}
					match key {
						Key::Escape => end = true,
						Key::Enter if ctrl => end = true,
						Key::Enter => put(cx, t, &mut words, "\n"),
						Key::A if ctrl => (t.anchor, t.caret) = (0, n),
						Key::Z if ctrl => {
							// one letter back, but never past the beginning
							if cx.s.history().0.len() > t.steps + t.made as usize {
								cx.s.undo();
								t.caret = t.caret.saturating_sub(1);
								t.anchor = t.caret;
							}
						}
						Key::Backspace | Key::Delete => {
							if t.caret == t.anchor {
								t.anchor = match (key == Key::Backspace, ctrl) {
									(true, false) => c.saturating_sub(1),
									(true, true) => word(c, true),
									(false, false) => (c + 1).min(n),
									_ => word(c, false),
								};
							}
							put(cx, t, &mut words, "");
						}
						_ => {}
					}
				}
				_ => {}
			}
		}
		if end {
			self.end_text(cx);
			cx.muted = true;
			return true;
		}
		ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
		true
	}
}

impl Pen {
	fn add(&mut self, cx: &Cx, pg: &Page, s: &EvalScene, q: Pos2, force: f32) {
		if q.distance(self.last) < 0.4 {
			// pressing harder on the spot
			if let Some(p) = self.press.last_mut() {
				*p = p.max(force);
			}
			return;
		}
		let p = match (&self.sink, &pg.see) {
			(Sink::Plane, _) | (_, See::Flat(_)) => pg.on(q, &self.m).map(|p| p.extend(0.0)),
			(Sink::World(c, n), See::Space(vp, w)) => vp.plane(q, *c, *n).map(|p| (*w * self.m).inverse().transform_point3(p)),
			(Sink::Surface(d, far), See::Space(vp, w)) => {
				let (x, y) = vp.pixel(q);
				let i = (x >= 0 && y >= 0 && x < d.w as i64 && y < d.h as i64).then(|| (y * d.w as i64 + x) as usize).filter(|i| d.ids[*i] != 0);
				let own = i.is_some_and(|i| crate::pick::object_of(cx, d.ids[i]) == Some(pg.object));
				let p = match i {
					Some(i) => {
						// a little in front, or the line would fight with the surface
						let eye = if vp.ortho() { -vp.forward() } else { (vp.lens.position() - d.points[i]).normalize_or_zero() };
						let far = (d.points[i] - vp.lens.position()).dot(vp.forward()).abs();
						Some(d.points[i] + eye * if own { 0.0 } else { far * 1.5e-3 })
					}
					// beside everything: go on as deep as before
					None if !self.points.is_empty() => {
						let last = (*w * self.m).transform_point3(self.points[self.points.len() - 1]);
						vp.plane(q, last, -vp.forward())
					}
					None => {
						let _ = far;
						None
					}
				};
				p.map(|p| (*w * self.m).inverse().transform_point3(p))
			}
		};
		let _ = s;
		self.last = q;
		if let Some(p) = p.filter(|p| p.is_finite()) {
			self.force = force;
			self.points.push(p);
			self.press.push(force);
		}
	}
	/// Pressure of a mouse: fast is light. It changes slowly, as a hand does.
	fn guess(&self, q: Pos2) -> f32 {
		let v = q.distance(self.last);
		let want = (1.1 - v / 45.0).clamp(0.25, 1.0);
		self.force + (want - self.force) * 0.25
	}
	pub fn layer(&self) -> usize {
		self.layer
	}
}
pub const HANDLES: [(f32, f32); 8] = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (0.5, 0.0), (1.0, 0.5), (0.5, 1.0), (0.0, 0.5)];

fn s_curved(d: &Dot) -> bool {
	d.l != d.p || d.r != d.p
}
fn v2(p: Pos2) -> Vec2 {
	Vec2::new(p.x, p.y)
}
fn wrap(a: f32) -> f32 {
	a - (a / TAU).round() * TAU
}
/// A vector turned to the nearest of equal steps.
fn around(d: Vec2, step: f32) -> Vec2 {
	Vec2::from_angle((d.y.atan2(d.x) / step).round() * step) * d.length()
}
/// Distance of a point of the screen from a line, and the piece it is nearest to.
pub fn away(l: &[Pos2], closed: bool, p: Pos2) -> (f32, usize) {
	let n = l.len();
	if n == 1 {
		return (l[0].distance(p), 0);
	}
	(0..if closed { n } else { n.saturating_sub(1) }).map(|i| (geo::seg_dist(v2(p), v2(l[i]), v2(l[(i + 1) % n])).0, i)).min_by(|a, b| a.0.total_cmp(&b.0)).unwrap_or((f32::MAX, 0))
}
fn snapping(cx: &Cx, m: Modifiers) -> bool {
	cx.prefs.draw.snap != m.command
}
/// The lines of all strokes that show, in the space of the drawing: layer, frame, stroke, line, closed.
fn each_line(s: &EvalScene, pg: &Page, f: &mut dyn FnMut(usize, usize, usize, &[Vec3], bool)) {
	with(s, pg, |c| {
		for (li, l) in c.drawing.layers.iter().enumerate().rev().filter(|(_, l)| !l.group && !l.locked && eval::shows(c.drawing, l)) {
			let Some((fi, _)) = eval::drawing_at(l, c.time) else { continue };
			let m = eval::layer_matrix(c, l);
			for (i, k) in l.frames[fi].strokes.iter().enumerate().rev().filter(|x| x.1.visible) {
				let t = c2::settled(k);
				geo::each_line(&t, r3d_2d::boolean::extent(&t) * 2e-3, &mut |l| {
					let p: Vec<Vec3> = l.p.iter().map(|p| m.transform_point3(*p)).collect();
					f(li, fi, i, &p, l.closed);
				});
			}
		}
	});
}
/// The nearest thing of a probe as the target of a label.
fn target_of(cx: &Cx, q: &Probe) -> Option<Json> {
	let i = q.nearest()?;
	let o = crate::pick::object_of(cx, q.ids[i])?;
	let s = cx.last_scene()?;
	let p = s.world.matrix(o).inverse().transform_point3(q.points[i]);
	Some(json!({ "object": cx.s.doc.objects.get(o)?.name, "point": [num(p.x), num(p.y), num(p.z)] }))
}
/// Things without a surface, such as an empty or a lamp, by their middle.
fn origin_of(cx: &Cx, pg: &Page, vp: &crate::pick::Vp, at: Pos2, reach: f32) -> Option<Json> {
	let s = cx.last_scene()?;
	let near = |o: Id<Object>| vp.at(s.world.matrix(o).w_axis.truncate()).map(|p| p.distance(at));
	let all = r3d_eval::visible_objects(&cx.s.doc, false);
	let bare = all.iter().filter_map(|(id, _)| Some((*id, cx.s.doc.objects.get(*id)?))).filter(|(id, o)| *id != pg.object && o.data.is_none_or(|d| matches!(d.kind, r3d_core::DataKind::Light | r3d_core::DataKind::Camera)));
	let (d, name) = bare.filter_map(|(id, o)| Some((near(id)?, o.name.clone()))).min_by(|a, b| a.0.total_cmp(&b.0))?;
	(d < reach).then(|| json!({ "object": name, "point": [0, 0, 0] }))
}
/// Size (on the screen, half the width) or strength of the pen or the eraser.
pub fn dial(cx: &Cx, pg: &Page, what: &str, tool: &str) -> f32 {
	let st = &cx.prefs.draw;
	match (what, tool) {
		("size", "erase") => st.eraser_size,
		("size", _) => st.brush_value("width") * pg.unit * 0.5 / pg.px(Vec2::ZERO).max(1e-9),
		(_, "erase") => st.eraser_strength,
		_ => st.brush_value("opacity"),
	}
}
fn set_dial(cx: &mut Cx, pg: &Page, what: &str, tool: &str, v: f32) {
	let st = &mut cx.prefs.draw;
	match (what, tool) {
		("size", "erase") => st.eraser_size = v.clamp(1.0, 500.0),
		("size", _) => st.set_brush("width", Value::from((v * 2.0 * pg.px(Vec2::ZERO) / pg.unit).max(1e-4))),
		(_, "erase") => st.eraser_strength = v.clamp(0.0, 1.0),
		_ => st.set_brush("opacity", Value::from(v.clamp(0.0, 1.0))),
	}
}
