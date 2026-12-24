//! Modal tools of the editors with time from left to right: dope sheet, graph editor, NLA, video sequencer. Like the tools of the 3D
//! view they run one command again and again from the same start, so that a script can do the same.
use crate::cx::{Cx, LastOp};
use crate::editors::timeline::Scale;
use crate::i18n::{tr, tr_in};
use crate::props::{nice, number};
use egui::{Key, Pos2, Rect};
use r3d_core::{Command, Document, Drag, Mode};
use serde_json::{Map, Value as Json, json};

/// Frames, values and rows as they lie on the screen.
#[derive(Clone, Copy, Debug)]
pub struct Plane {
	pub x: Scale,
	pub body: Rect,
	/// value at the top edge
	pub top: f64,
	/// pixels per unit, 0 when up and down mean nothing
	pub py: f64,
	/// height of a row that things can be moved between
	pub row: f32,
}
impl Plane {
	pub fn flat(x: Scale, body: Rect) -> Plane {
		Plane { x, body, top: 0.0, py: 0.0, row: 0.0 }
	}
	pub fn at(&self, f: f64, v: f64) -> Pos2 {
		Pos2::new(self.x.x(self.body, f), self.y(v))
	}
	pub fn y(&self, v: f64) -> f32 {
		self.body.top() + ((self.top - v) * self.py) as f32
	}
	pub fn frame(&self, p: Pos2) -> f64 {
		self.x.frame(self.body, p.x)
	}
	pub fn value(&self, p: Pos2) -> f64 {
		if self.py == 0.0 { 0.0 } else { self.top - (p.y - self.body.top()) as f64 / self.py }
	}
}
#[derive(Clone, Debug)]
enum How {
	/// frames, and values or rows
	Move { y: Option<&'static str> },
	Scale { x: &'static str, y: Option<&'static str> },
	Factor(&'static str),
	/// numbers that follow the pointer in time: name, start, share of the movement
	Edge(Vec<(&'static str, f64, f64)>),
}
/// A tool to start.
#[derive(Clone, Debug)]
pub struct Begin {
	pub id: &'static str,
	pub params: Json,
	/// ends when the mouse button comes up
	pub hold: bool,
	pub edge: Vec<(&'static str, f64, f64)>,
	/// frame and value that stay in place when scaling
	pub pivot: [f64; 2],
	/// values are in the units of the normalized view
	pub normalized: bool,
	/// commands that do the same to other things: id, parameters, name of the frames in them
	pub also: Vec<(&'static str, Json, &'static str)>,
	/// frames that attract what is moved, and the frames of it that they attract
	pub magnets: (Vec<f64>, Vec<f64>),
}
impl Begin {
	pub fn new(id: &'static str, params: Json) -> Begin {
		Begin { id, params, hold: false, edge: Vec::new(), pivot: [0.0; 2], normalized: false, also: Vec::new(), magnets: Default::default() }
	}
	pub fn held(self) -> Begin {
		Begin { hold: true, ..self }
	}
}
/// Moving, scaling or sliding that is going on.
pub struct Flat {
	pub owner: egui::Id,
	pub id: &'static str,
	how: How,
	params: Map<String, Json>,
	also: Vec<(&'static str, Json, &'static str)>,
	base: (Document, Mode),
	before: (Document, Mode),
	steps: usize,
	/// where it began: frame, value, place on the screen
	from: (f64, f64, Pos2),
	now: Pos2,
	raw: Pos2,
	pivot: [f64; 2],
	normalized: bool,
	snaps: bool,
	/// 0 = only time, 1 = only values
	axis: Option<u8>,
	typed: [String; 2],
	field: usize,
	pub hold: bool,
	seen: Option<String>,
	error: Option<String>,
	label: String,
	/// its editor was drawn in this frame
	pub alive: bool,
	magnets: (Vec<f64>, Vec<f64>),
	/// the frame it is attached to right now
	stuck: std::cell::Cell<Option<f64>>,
}
pub fn has(c: &Command, p: &str) -> bool {
	c.schema["properties"].get(p).is_some()
}

impl Flat {
	pub fn start(cx: &mut Cx, owner: egui::Id, pl: &Plane, at: Pos2, b: Begin) {
		cx.commit();
		let reg = cx.s.reg.clone();
		let Some(c) = reg.get(b.id) else { return cx.fail(format!("{}?", b.id)) };
		if let Err(e) = c.available(&cx.s) {
			return cx.fail(e);
		}
		let y = if pl.row > 0.0 && has(c, "tracks") { Some("tracks") } else if pl.row > 0.0 && has(c, "channels") { Some("channels") } else if pl.py > 0.0 && has(c, "value") { Some("value") } else { None };
		let how = if !b.edge.is_empty() {
			How::Edge(b.edge)
		} else {
			match c.drag {
				Some(Drag::Factor("time")) => How::Scale { x: "time", y },
				Some(Drag::Factor(n)) if n == "factor" && has(c, "pivot") => How::Scale { x: n, y: None },
				Some(Drag::Factor(n)) => How::Factor(n),
				_ => How::Move { y },
			}
		};
		cx.play(false, false);
		let mut t = Flat {
			owner,
			id: c.id,
			how,
			params: Cx::map(&b.params),
			also: b.also,
			base: cx.s.snapshot(),
			before: cx.s.snapshot(),
			steps: cx.s.history().0.len(),
			from: (pl.frame(at), pl.value(at), at),
			now: at,
			raw: at,
			pivot: b.pivot,
			normalized: b.normalized,
			snaps: has(c, "snap"),
			axis: None,
			typed: Default::default(),
			field: 0,
			hold: b.hold,
			seen: None,
			error: None,
			label: c.label.into(),
			alive: true,
			magnets: b.magnets,
			stuck: Default::default(),
		};
		t.apply(cx, pl, false);
		if let Some(e) = t.error.take() {
			cx.s.restore(t.before);
			return cx.fail(e);
		}
		cx.flat = Some(t);
	}
	/// Put everything back as it was.
	pub fn cancel(self, cx: &mut Cx) {
		cx.s.restore(self.before);
		cx.hint.clear();
	}
	fn number(&self, i: usize) -> Option<f64> {
		let t = &self.typed[i];
		(!t.is_empty() && t != "-").then(|| r3d_anim::expr::eval(t.trim_end_matches(['.', '/']), &|_| None).ok()).flatten()
	}
	/// The movement that puts an edge on a frame that attracts it.
	fn pulled(&self, pl: &Plane, dx: f64) -> Option<f64> {
		let reach = 9.0 / pl.x.px.max(1e-9);
		let (to, edges) = &self.magnets;
		let l = edges.iter().flat_map(|e| to.iter().map(move |t| (t - e, *t)));
		let best = l.filter(|d| (d.0 - dx).abs() < reach).min_by(|a, b| (a.0 - dx).abs().total_cmp(&(b.0 - dx).abs()))?;
		self.stuck.set(Some(best.1));
		Some(best.0)
	}
	/// Where a line shows what holds it.
	pub fn stuck(&self) -> Option<f64> {
		self.stuck.get()
	}
	fn build(&self, cx: &Cx, pl: &Plane, ctrl: bool) -> Map<String, Json> {
		self.stuck.set(None);
		let snap = cx.prefs.snap_frames != ctrl;
		let mut p = self.params.clone();
		let n = |v: f64| json!((v * 1e7).round() / 1e7);
		let fix = |v: f64| if snap { v.round() } else { v };
		let (a, b) = (self.number(0), self.number(1));
		let any = a.is_some() || b.is_some();
		let dx = pl.frame(self.now) - self.from.0;
		match &self.how {
			How::Move { y } => {
				// typed numbers fill the axis that is locked, else frames first
				let (x, v) = if any {
					match self.axis {
						Some(1) => (0.0, a.unwrap_or(0.0)),
						_ => (a.unwrap_or(0.0), b.unwrap_or(0.0)),
					}
				} else {
					let v = if pl.row > 0.0 { ((self.from.2.y - self.now.y) / pl.row).round() as f64 } else { pl.value(self.now) - self.from.1 };
					(if self.axis == Some(1) { 0.0 } else { self.pulled(pl, dx).filter(|_| snap).unwrap_or(fix(dx)) }, if self.axis == Some(0) { 0.0 } else { v })
				};
				p.insert("frames".into(), n(x));
				match y {
					Some(k @ ("tracks" | "channels")) => {
						p.insert((*k).into(), json!(v as i64));
					}
					Some(k) => {
						p.insert((*k).into(), n(v));
						if self.normalized {
							p.insert("normalized".into(), true.into());
						}
					}
					None => {}
				}
			}
			How::Scale { x, y } => {
				let c = pl.at(self.pivot[0], self.pivot[1]);
				let k = |a: f32, b: f32| if b.abs() < 1.0 { 1.0 + (a - b) as f64 / 100.0 } else { (a / b) as f64 };
				let (d, e) = (self.now - c, self.from.2 - c);
				let t = a.unwrap_or_else(|| {
					let t = if y.is_none() || self.axis == Some(0) { k(d.x, e.x) } else if self.axis == Some(1) { k(d.y, e.y) } else { crate::tool::ratio(d, e) as f64 };
					if ctrl { (t * 10.0).round() / 10.0 } else { t }
				});
				p.insert((*x).into(), n(if self.axis == Some(1) { 1.0 } else { t }));
				p.insert("pivot".into(), n(self.pivot[0]));
				if let Some(y) = y {
					p.insert((*y).into(), n(if self.axis == Some(0) { 1.0 } else { t }));
					p.insert("pivot_value".into(), n(self.pivot[1]));
					if self.normalized {
						p.insert("normalized".into(), true.into());
					}
				}
				if self.snaps && snap {
					p.insert("snap".into(), true.into());
				}
			}
			How::Factor(k) => {
				let v = ((self.now.x - self.from.2.x) / 250.0) as f64;
				let v = a.unwrap_or(if ctrl { (v * 10.0).round() / 10.0 } else { v });
				p.insert((*k).into(), n(v));
			}
			How::Edge(l) => {
				let held = if snap && a.is_none() { self.pulled(pl, dx) } else { None };
				let d = a.or(held).unwrap_or(dx);
				for (k, v, s) in l {
					let x = if snap && held.is_none() && *s != 0.0 { v + (((v + d).round() - v) * s) } else { v + d * s };
					// frames of drawings are whole
					p.insert((*k).into(), if *k == "by" { json!(x.round() as i64) } else { n(x) });
				}
			}
		}
		p
	}
	/// Did it do anything at all?
	fn idle(&self, p: &Map<String, Json>) -> bool {
		let z = |k: &str| p.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0) == 0.0;
		match &self.how {
			How::Move { y } => z("frames") && y.is_none_or(z) && p.get("copy").is_none(),
			How::Edge(l) if matches!(l[..], [("by", ..)]) => z("by") && p.get("copy").is_none(),
			_ => false,
		}
	}
	fn apply(&mut self, cx: &mut Cx, pl: &Plane, ctrl: bool) {
		let p = self.build(cx, pl, ctrl);
		let key = Json::Object(p.iter().filter(|x| !x.1.is_array()).map(|(k, v)| (k.clone(), v.clone())).collect()).to_string();
		if self.seen.as_ref() == Some(&key) {
			return;
		}
		self.seen = Some(key);
		cx.s.restore(self.base.clone());
		self.error = None;
		if self.idle(&p) {
			return;
		}
		let more = self.more(&p);
		for (id, p) in std::iter::once((self.id, Json::Object(p))).chain(more) {
			if let Err(e) = cx.s.quiet(id, p) {
				cx.s.restore(self.base.clone());
				self.error = Some(format!("{e:#}"));
				return;
			}
		}
	}
	/// The other commands, with the same number.
	fn more(&self, p: &Map<String, Json>) -> Vec<(&'static str, Json)> {
		let v = ["frames", "by", "time"].iter().find_map(|k| p.get(*k)).and_then(|v| v.as_f64()).unwrap_or(0.0);
		self.also
			.iter()
			.map(|(id, q, k)| {
				let mut q = q.clone();
				q[*k] = if *k == "by" { json!(v.round() as i64) } else { json!(v) };
				if let Some(c) = p.get("pivot") {
					q["pivot"] = c.clone();
				}
				(*id, q)
			})
			.collect()
	}
	fn finish(self, cx: &mut Cx, pl: &Plane, ctrl: bool) {
		let p = self.build(cx, pl, ctrl);
		cx.hint.clear();
		cx.s.restore(self.before.clone());
		if let Some(e) = self.error {
			return cx.fail(e);
		}
		if self.idle(&p) {
			return;
		}
		let more = self.more(&p);
		let alone = more.is_empty();
		let p = Json::Object(p);
		for (id, p) in std::iter::once((self.id, p.clone())).chain(more) {
			if let Err(e) = cx.s.run(id, p) {
				cx.s.rewind(self.steps, self.before);
				return cx.fail(format!("{e:#}"));
			}
		}
		cx.s.merge(self.steps, tr(&self.label), self.before.clone());
		if !alone {
			cx.ctx.request_repaint();
			return;
		}
		cx.last = Some(LastOp { id: self.id, params: p, steps: self.steps, before: self.before, stamp: cx.s.doc.stamp() });
		cx.ctx.request_repaint();
	}
	fn text(&self) -> String {
		let p = self.seen.as_ref().and_then(|s| serde_json::from_str::<Json>(s).ok()).unwrap_or_default();
		let mut o = tr(&self.label).to_string();
		let names: Vec<&str> = match &self.how {
			How::Move { y } => std::iter::once("frames").chain(*y).collect(),
			How::Scale { x, y } => std::iter::once(*x).chain(*y).collect(),
			How::Factor(n) => vec![n],
			How::Edge(l) => l.iter().filter(|x| x.2 != 0.0).map(|x| x.0).collect(),
		};
		for n in names {
			o += &format!("   {}: {}", tr(&nice(n)), number(p[n].as_f64().unwrap_or(0.0)));
		}
		if self.typed.iter().any(|t| !t.is_empty()) {
			o += &format!("   [{}]", self.typed.join(" | ").trim_end_matches([' ', '|']));
		}
		if let Some(a) = self.axis {
			o += &format!("   {}", ["X", "Y"][a as usize]);
		}
		if let Some(e) = &self.error {
			o += &format!("   {e}");
		}
		o + "      " + tr("X Y: axis, Shift: precise, Ctrl: snap, numbers, Enter: confirm, Esc: cancel")
	}
	/// True while a line shows what scaling is relative to.
	pub fn rope(&self, pl: &Plane) -> Option<[Pos2; 2]> {
		let How::Scale { y, .. } = &self.how else { return None };
		let c = pl.at(self.pivot[0], self.pivot[1]);
		Some(if y.is_some() { [c, self.raw] } else { [Pos2::new(c.x, self.raw.y), self.raw] })
	}
}

/// One frame of the tool, if the editor `owner` has one. True while it goes on.
pub fn update(cx: &mut Cx, ctx: &egui::Context, owner: egui::Id, pl: &Plane) -> bool {
	if cx.flat.as_ref().is_none_or(|t| t.owner != owner) {
		return false;
	}
	let mut t = cx.flat.take().unwrap();
	t.alive = true;
	let (pos, shift, ctrl, click, right, up) = ctx.input(|i| (i.pointer.latest_pos(), i.modifiers.shift, i.modifiers.command, i.pointer.primary_pressed(), i.pointer.secondary_pressed(), i.pointer.primary_released()));
	if let Some(p) = pos {
		t.now += (p - t.raw) * if shift { 0.1 } else { 1.0 };
		t.raw = p;
	}
	let (mut done, mut stop) = ((click && !t.hold) || (up && t.hold), right);
	for p in std::mem::take(&mut cx.presses) {
		t.seen = None;
		let f = &mut t.typed[t.field];
		match p.key {
			Key::Escape => stop = true,
			Key::Enter | Key::Space => done = true,
			Key::X => t.axis = if t.axis == Some(0) { None } else { Some(0) },
			Key::Y => t.axis = if t.axis == Some(1) { None } else { Some(1) },
			Key::Tab => t.field ^= 1,
			Key::Backspace => {
				f.pop();
			}
			Key::Minus => {
				if let Some(r) = f.strip_prefix('-') { *f = r.into() } else { f.insert(0, '-') }
			}
			Key::Period | Key::Comma => f.push('.'),
			Key::Slash => f.push('/'),
			k => f.extend(k.name().chars().filter(|c| c.is_ascii_digit() && k.name().len() == 1)),
		}
	}
	if stop {
		cx.muted = right;
		t.cancel(cx);
		return true;
	}
	if done {
		t.finish(cx, pl, ctrl);
		return true;
	}
	t.apply(cx, pl, ctrl);
	cx.hint = t.text();
	cx.flat = Some(t);
	ctx.request_repaint();
	true
}

/// What an editor of this kind offers to a command.
pub struct Ground<'a> {
	pub owner: egui::Id,
	pub plane: Plane,
	/// where the pointer is
	pub at: Pos2,
	/// looked up only when a tool begins
	pub pivot: &'a dyn Fn(&Document) -> [f64; 2],
	pub normalized: bool,
	/// parameters that name what is worked on
	pub scope: &'a dyn Fn(&mut Cx, &Command) -> Json,
	/// commands the editor runs itself; true when it did
	pub own: &'a dyn Fn(&mut Cx, &Command) -> bool,
}
/// Commands that need a choice first: which parameter.
const CHOICES: &[(&str, &str)] = &[
	("anim.set_interpolation", "interp"),
	("anim.set_handles", "handles"),
	("anim.set_extrapolation", "extrapolation"),
	("anim.set_easing", "easing"),
	("anim.set_key_type", "kind"),
	("anim.snap_keys", "snap"),
	("anim.mirror_keys", "by"),
	("anim.slide", "op"),
	("anim.add_modifier", "kind"),
	("anim.jump_key", "to"),
	("nla.add_strip", "action"),
	("strip.add", "kind"),
	("strip.add_modifier", "kind"),
	("strip.transition", "kind"),
	("strip.select_grouped", "by"),
];
/// Run a command the way a person starts it in one of these editors.
pub fn command(cx: &mut Cx, g: &Ground, id: &str) {
	let reg = cx.s.reg.clone();
	let Some(c) = reg.get(id) else { return cx.fail(format!("{id}?")) };
	if let Err(e) = c.available(&cx.s) {
		return cx.fail(e);
	}
	if (g.own)(cx, c) {
		return;
	}
	let p = (g.scope)(cx, c);
	if let Some((_, k)) = CHOICES.iter().find(|x| x.0 == id && p.get(x.1).is_none()) {
		let l: Vec<(String, String)> = match id {
			"strip.transition" => r3d_core::defs::list(r3d_core::DefKind::Strip).into_iter().filter(|d| d.category == "Transitions").map(|d| (d.id.clone(), tr(&d.label).to_string())).collect(),
			"strip.add" => r3d_core::defs::list(r3d_core::DefKind::Strip).into_iter().filter(|d| d.category != "Media").map(|d| (d.id.clone(), tr(&d.label).to_string())).collect(),
			"strip.add_modifier" => r3d_core::defs::list(r3d_core::DefKind::StripModifier).into_iter().map(|d| (d.id.clone(), tr(&d.label).to_string())).collect(),
			"nla.add_strip" => cx.s.doc.names(r3d_core::DataKind::Action).into_iter().map(|n| (n.clone(), n)).collect(),
			"anim.add_modifier" => r3d_core::defs::list(r3d_core::DefKind::FModifier).into_iter().map(|d| (d.id.clone(), tr(&d.label).to_string())).collect(),
			_ => crate::props::choices(&c.schema, k).into_iter().map(|o| (o.clone(), tr_in(k, &nice(&o)).to_string())).collect(),
		};
		if l.is_empty() {
			return cx.say(tr("There is nothing to choose from"));
		}
		let list = l
			.into_iter()
			.map(|(v, t)| {
				let mut q = Cx::map(&p);
				q.insert((*k).into(), v.into());
				(t, c.id, Json::Object(q))
			})
			.collect();
		cx.choices = Some(crate::menus::Choices { title: tr_in("command", c.label).into(), list, at: g.at, cursor: None, owner: g.owner });
		return;
	}
	start(cx, g, c, p);
}
/// Run it with these parameters; the mouse drives what can be driven.
pub fn start(cx: &mut Cx, g: &Ground, c: &Command, p: Json) {
	if c.drag.is_some() {
		return Flat::start(cx, g.owner, &g.plane, g.at, Begin { pivot: (g.pivot)(&cx.s.doc), normalized: g.normalized, ..Begin::new(c.id, p) });
	}
	let need = c.schema["required"].as_array().is_some_and(|r| r.iter().any(|r| p.get(r.as_str().unwrap_or("")).is_none()));
	if need || ASK.contains(&c.id) {
		cx.ask = Some(crate::cx::Ask { id: c.id, params: p });
	} else {
		cx.run(c.id, p);
	}
}
/// Commands that do nothing useful without their settings.
const ASK: &[&str] = &["anim.set_curve", "anim.smooth", "anim.clean", "anim.sample_keys", "anim.bake_curves", "anim.retime", "marker.set", "nla.set_strip", "nla.bake", "anim.bake", "frame.hold", "frame.exposure", "frame.tween", "frame.name", "strip.speed", "strip.retime", "strip.set", "strip.mark_beats", "strip.to_markers", "strip.duck", "strip.normalize", "strip.channel", "strip.insert_gap", "strip.freeze", "strip.crop", "strip.mixdown", "strip.export"];
/// What a menu, a choice or a key of this editor asked for.
pub fn asked(cx: &mut Cx, g: &Ground, contexts: &[&str], keys: bool) {
	if let Some((o, id, p)) = cx.asked.take_if(|a| a.0 == g.owner) {
		let _ = o;
		match p {
			Some(p) => {
				let reg = cx.s.reg.clone();
				if let Some(c) = reg.get(id) {
					start(cx, g, c, p);
				}
			}
			None => command(cx, g, id),
		}
	}
	if !keys {
		return;
	}
	let reg = cx.s.reg.clone();
	for p in std::mem::take(&mut cx.presses) {
		let own = cx.prefs.keys.iter().find(|(id, k)| crate::keys::is(&p, k) && reg.get(id).is_some()).and_then(|(id, _)| reg.get(id)).map(|c| c.id);
		// global shortcuts stay with the window
		match own.or_else(|| crate::keys::find(&reg, &p, contexts, &|_| true)).filter(|id| reg.get(id).is_some_and(|c| c.keys.iter().any(|k| contexts.iter().any(|x| k.starts_with(x))))) {
			Some(id) => command(cx, g, id),
			None => cx.presses.push(p),
		}
	}
}

enum Shape {
	Box(Pos2),
	Lasso(Vec<Pos2>),
	/// painting a selection
	Circle,
	/// a stretch of time
	Span(Pos2),
}
/// Boxes, lassos and the circle that things are selected with.
#[derive(Default)]
pub struct Band {
	now: Option<Shape>,
	/// the next drag draws a box, or a stretch of time
	next: Option<bool>,
	radius: f32,
}
pub enum Caught {
	/// the mouse is busy with it
	Busy,
	Region(crate::editors::view3d::Region, &'static str),
	Span(f32, f32),
}
impl Band {
	/// The next drag draws a box, wherever it begins.
	pub fn box_next(&mut self) {
		self.next = Some(false);
	}
	pub fn span_next(&mut self) {
		self.next = Some(true);
	}
	pub fn circle(&mut self) {
		self.radius = if self.radius < 1.0 { 24.0 } else { self.radius };
		self.now = Some(Shape::Circle);
	}
	pub fn begin(&mut self, p: Pos2) {
		self.now = Some(Shape::Box(p));
	}
	pub fn is_circle(&self) -> bool {
		matches!(self.now, Some(Shape::Circle))
	}
	pub fn waits(&self) -> bool {
		self.next.is_some()
	}
	/// Deal with the mouse. None: it is free for other things.
	pub fn mouse(&mut self, cx: &mut Cx, ui: &egui::Ui, resp: &egui::Response) -> Option<Caught> {
		use crate::editors::view3d::Region;
		use egui::PointerButton;
		let (at, start, m) = ui.input(|i| {
			let at = i.pointer.latest_pos().unwrap_or(resp.rect.center());
			(at, i.pointer.press_origin().unwrap_or(at), i.modifiers)
		});
		let mode = if m.command { "remove" } else if m.shift { "add" } else { "set" };
		if self.is_circle() {
			let (wheel, down, take, stop) = ui.input(|i| (i.smooth_scroll_delta().y, i.pointer.primary_down(), i.pointer.middle_down(), i.pointer.secondary_pressed() || i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter)));
			self.radius = (self.radius - wheel * 0.15).clamp(4.0, 400.0);
			cx.hint = tr("Left: select, middle or Shift: deselect, wheel: size, right or Esc: done").into();
			ui.ctx().request_repaint();
			if stop {
				self.now = None;
				cx.muted = true;
			} else if (down || take) && resp.contains_pointer() {
				return Some(Caught::Region(Region::Circle(at, self.radius), if take || m.shift { "remove" } else { "add" }));
			}
			return Some(Caught::Busy);
		}
		if let Some(s) = &mut self.now {
			let (up, cancel) = ui.input(|i| (i.pointer.any_released(), i.key_pressed(Key::Escape)));
			if let Shape::Lasso(l) = s
				&& l.last().is_none_or(|p| p.distance(at) > 3.0)
			{
				l.push(at);
			}
			ui.ctx().request_repaint();
			if cancel {
				self.now = None;
			} else if up {
				return Some(match self.now.take() {
					Some(Shape::Box(a)) => Caught::Region(Region::Box(Rect::from_two_pos(a, at)), mode),
					Some(Shape::Lasso(l)) => {
						cx.muted = true;
						// Ctrl holds the lasso itself
						Caught::Region(Region::Lasso(l), if m.shift { "remove" } else { "add" })
					}
					Some(Shape::Span(a)) => Caught::Span(a.x.min(at.x), a.x.max(at.x)),
					_ => Caught::Busy,
				});
			}
			return Some(Caught::Busy);
		}
		if let Some(n) = self.next {
			cx.hint = tr(if n { "Draw the part that is played" } else { "Draw a box round what is meant. Shift: add, Ctrl: remove" }).into();
			if ui.input(|i| i.key_pressed(Key::Escape) || i.pointer.secondary_pressed()) {
				self.next = None;
				cx.muted = true;
			} else if resp.drag_started_by(PointerButton::Primary) {
				self.next = None;
				self.now = Some(if n { Shape::Span(start) } else { Shape::Box(start) });
			}
			return Some(Caught::Busy);
		}
		if resp.drag_started_by(PointerButton::Secondary) && m.command {
			self.now = Some(Shape::Lasso(vec![start]));
			return Some(Caught::Busy);
		}
		None
	}
	pub fn draw(&self, ui: &egui::Ui, body: Rect) {
		use egui::{Color32, Stroke, StrokeKind};
		let p = ui.painter_at(body);
		let at = ui.input(|i| i.pointer.latest_pos()).unwrap_or(body.center());
		let line = Stroke::new(1.0, Color32::from_white_alpha(200));
		match &self.now {
			Some(Shape::Box(a)) => {
				p.rect(Rect::from_two_pos(*a, at), 0.0, Color32::from_white_alpha(14), line, StrokeKind::Inside);
			}
			Some(Shape::Span(a)) => {
				p.rect(Rect::from_x_y_ranges(a.x.min(at.x)..=a.x.max(at.x), body.y_range()), 0.0, Color32::from_rgba_unmultiplied(89, 244, 203, 26), Stroke::new(1.0, crate::theme::SELECT), StrokeKind::Inside);
			}
			Some(Shape::Lasso(l)) => {
				p.add(egui::Shape::closed_line(l.clone(), line));
			}
			Some(Shape::Circle) => {
				p.circle_stroke(at, self.radius, Stroke::new(1.2, Color32::from_white_alpha(210)));
			}
			None if self.next.is_some() && body.contains(at) => {
				let thin = Stroke::new(1.0, Color32::from_white_alpha(90));
				p.hline(body.x_range(), at.y, thin);
				p.vline(at.x, body.y_range(), thin);
			}
			None => {}
		}
	}
}
/// Set the part of the scene that is played.
pub fn preview(cx: &mut Cx, a: f64, b: f64) {
	let set = |p: &str, v: Json| json!({ "id": "prop.set", "params": { "path": format!("scene/{p}"), "value": v } });
	cx.batch(tr("Preview Range"), vec![set("use_preview_range", json!(true)), set("preview_start", json!(a.round() as i64)), set("preview_end", json!(b.round() as i64))]);
}
