//! Curves over time: keys, handles, modifiers. The same editor shows drivers.
use super::Editor;
use crate::widgets::RightMenu as _;
use super::channels::{Channels, Filter, ROW, color, label, scroll_bar};
use super::dopesheet::{filters, header, hint, markers, menu_bar, splitter, toggle};
use super::drivers::Drivers;
use super::plot::{self, Item, Layer};
use super::timeline::{self, Scale};
use super::view3d::Region;
use crate::cx::Cx;
use crate::flat::{self, Band, Begin, Caught, Flat, Ground, Plane, has};
use crate::i18n::tr;
use crate::menus;
use crate::props::{self, Num, labelled, number};
use crate::theme;
use egui::epaint::Mesh;
use egui::{Align2, Color32, FontId, PointerButton, Pos2, Rect, RichText, ScrollArea, Sense, Shape, Stroke, Ui, Vec2};
use egui_phosphor::regular as icon;
use r3d_core::{DefKind, Document, FCurve, HandleType, Interp, Keyframe, defs};
use rayon::prelude::*;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

/// This many pieces of lines are drawn as shapes; more become a picture.
const FEW: usize = 16_000;

#[derive(Clone, Copy, PartialEq)]
enum Part {
	Key,
	Left,
	Right,
	/// the line between keys
	Line,
}
#[derive(Clone, Copy)]
struct Hit {
	/// number in the list of drawn curves
	item: usize,
	key: usize,
	part: Part,
	far: f32,
	selected: bool,
}
struct Ghost {
	curve: FCurve,
	item: Item,
}
pub struct GraphEditor {
	ch: Channels,
	filter: Filter,
	list: f32,
	scroll: f32,
	x: Scale,
	top: f64,
	py: f64,
	normalized: bool,
	handles: bool,
	/// keys of selected curves only
	quiet: bool,
	panel: bool,
	tab: u8,
	/// value of the 2D cursor
	cursor: f64,
	/// scale round the cursor instead of the middle of the selection
	pivot_cursor: bool,
	ghosts: Vec<Ghost>,
	back: Layer,
	front: Layer,
	spans: Vec<(f64, f64)>,
	spans_of: u64,
	band: Band,
	/// the view was fitted, with curves there or without
	framed: Option<bool>,
	body: Rect,
	drivers: Option<Drivers>,
}
impl Default for GraphEditor {
	fn default() -> Self {
		GraphEditor {
			ch: Channels::default(),
			filter: Filter { no_summary: true, ..Default::default() },
			list: 200.0,
			scroll: 0.0,
			x: Scale { left: 0.0, px: 4.0 },
			top: 2.0,
			py: 80.0,
			normalized: false,
			handles: true,
			quiet: false,
			panel: false,
			tab: 0,
			cursor: 0.0,
			pivot_cursor: false,
			ghosts: Vec::new(),
			back: Layer::default(),
			front: Layer::default(),
			spans: Vec::new(),
			spans_of: 0,
			band: Band::default(),
			framed: None,
			body: Rect::NOTHING,
			drivers: None,
		}
	}
}
impl GraphEditor {
	pub fn drivers() -> GraphEditor {
		GraphEditor { drivers: Some(Drivers::default()), ..Default::default() }
	}
	fn plane(&self) -> Plane {
		Plane { x: self.x, body: self.body, top: self.top, py: self.py, row: 0.0 }
	}
	/// Heights of the curves, for the normalized view. They stand still while keys are being moved.
	fn measure(&mut self, d: &Document, moving: bool) {
		if self.normalized && (self.spans_of != self.ch.stamp() && !moving || self.spans.len() != self.ch.lines.len()) {
			self.spans_of = self.ch.stamp();
			self.spans = self.ch.lines.par_iter().with_min_len(64).map(|l| l.curve(d).map_or((0.0, 1.0), r3d_anim::curve::span)).collect();
		}
	}
	/// Curves that are drawn, the selected ones last.
	fn items(&self, d: &Document) -> (Vec<Item>, usize) {
		let (mut l, mut sel) = (Vec::with_capacity(self.ch.lines.len()), Vec::new());
		for (i, line) in self.ch.lines.iter().enumerate() {
			let Some(c) = line.curve(d).filter(|c| !c.hidden && (!c.keys.is_empty() || c.samples.is_some())) else { continue };
			let k = color(&c.path);
			let it = Item { line: *line, span: if self.normalized { self.spans.get(i).copied().unwrap_or((0.0, 1.0)) } else { (0.0, 1.0) }, color: k };
			if c.selected {
				sel.push(it);
			} else {
				l.push(Item { color: if c.mute { theme::FAINT } else { props::blend(k, theme::WELL, 0.45) }, ..it });
			}
		}
		let n = l.len();
		l.append(&mut sel);
		(l, n)
	}
	fn shows_handles(&self, c: &FCurve, k: &Keyframe) -> bool {
		self.handles && c.selected && (k.selected || k.selected_left || k.selected_right || c.keys.len() <= 24)
	}
	/// Which handles of a key do anything: those next to a Bézier piece.
	fn sides(c: &FCurve, i: usize) -> [bool; 2] {
		[i > 0 && c.keys[i - 1].interp == Interp::Bezier, i + 1 < c.keys.len() && c.keys[i].interp == Interp::Bezier]
	}
	fn hit(&self, d: &Document, items: &[Item], p: Pos2) -> Option<Hit> {
		let pl = self.plane();
		let near = 11.0f32;
		let t = pl.frame(p);
		let best = |a: Hit, b: Hit| if (b.far, !b.selected) < (a.far, !a.selected) { b } else { a };
		let point = items
			.par_iter()
			.enumerate()
			.with_min_len(64)
			.filter_map(|(n, it)| {
				let c = it.line.curve(d)?;
				let w = near as f64 / self.x.px;
				let (a, b) = (it.line.frame(t - w), it.line.frame(t + w));
				let (a, b) = (a.min(b), a.max(b));
				let (i, j) = (c.keys.partition_point(|k| k.frame < a), c.keys.partition_point(|k| k.frame <= b));
				let sel = if c.selected { 2.0 } else { 0.0 };
				let mut o = (i..j).map(|i| Hit { item: n, key: i, part: Part::Key, far: it.at(&pl, c.keys[i].frame, c.keys[i].value).distance(p) - sel, selected: c.keys[i].selected }).filter(|h| h.far < near - 2.0).reduce(best);
				if self.handles && c.selected {
					// handles may be far from their key
					let list = if c.keys.len() <= 2000 { 0..c.keys.len() } else { i.saturating_sub(4)..(j + 4).min(c.keys.len()) };
					for i in list {
						let k = &c.keys[i];
						if !self.shows_handles(c, k) {
							continue;
						}
						let s = Self::sides(c, i);
						for (on, part, x, y, sel) in [(s[0], Part::Left, k.left_x, k.left_y, k.selected_left), (s[1], Part::Right, k.right_x, k.right_y, k.selected_right)] {
							let far = it.at(&pl, k.frame + x, k.value + y).distance(p) - 2.0;
							// the key wins where they lie on each other
							if on && far < near - 2.0 && o.is_none_or(|o| far + 1.5 < o.far) {
								// with its key selected too it is still the handle that was meant
								o = Some(Hit { item: n, key: i, part, far, selected: sel && !k.selected });
							}
						}
					}
				}
				o
			})
			.reduce_with(best);
		if point.is_some() {
			return point;
		}
		// ---- the lines themselves
		items
			.par_iter()
			.enumerate()
			.with_min_len(64)
			.filter_map(|(n, it)| {
				let c = it.line.curve(d)?;
				let mut l = Vec::new();
				plot::points(c, it, &pl, p.x - 6.0, p.x + 6.0, &mut l);
				let far = l.windows(2).map(|w| to_line(p, w[0], w[1])).fold(f32::MAX, f32::min);
				(far < 6.0).then_some(Hit { item: n, key: 0, part: Part::Line, far: far - if c.selected { 1.5 } else { 0.0 }, selected: c.selected })
			})
			.reduce_with(best)
	}
	fn path(&self, d: &Document, it: &Item) -> String {
		r3d_rig::keys::full(d, it.line.of, it.line.curve(d).map_or("", |c| c.path.as_str()))
	}
	fn pick(&self, cx: &mut Cx, items: &[Item], h: Hit, mode: &str) {
		let d = &cx.s.doc;
		let it = &items[h.item];
		let p = self.path(d, it);
		let c = it.line.curve(d).unwrap();
		if h.part == Part::Line {
			cx.run("anim.select_keys", json!({ "paths": [p], "mode": mode }));
			return;
		}
		let mut j = json!({ "points": { p: [it.line.time(c.keys[h.key].frame)] }, "mode": mode });
		match h.part {
			Part::Left => j["handles"] = json!("left"),
			Part::Right => j["handles"] = json!("right"),
			_ => {}
		}
		cx.run("anim.select_keys", j);
	}
	/// Parameters for all curves that are drawn.
	fn all(&self, d: &Document, items: &[Item]) -> Json {
		if items.len() == self.ch.lines.len() { self.ch.pick(d, 0..items.len()) } else { json!({ "paths": items.iter().map(|i| self.path(d, i)).collect::<Vec<_>>() }) }
	}
	fn region(&self, cx: &mut Cx, items: &[Item], r: &Region, mode: &str) {
		let d = &cx.s.doc;
		let pl = self.plane();
		let b = r.bounds();
		let (t0, t1) = (pl.frame(b.min), pl.frame(b.max));
		let found: Vec<(String, Vec<f64>)> = items
			.par_iter()
			.with_min_len(32)
			.filter_map(|it| {
				let c = it.line.curve(d)?;
				let (x, y) = (it.line.frame(t0).min(it.line.frame(t1)), it.line.frame(t0).max(it.line.frame(t1)));
				let l = &c.keys[c.keys.partition_point(|k| k.frame < x)..c.keys.partition_point(|k| k.frame <= y)];
				let f: Vec<f64> = l.iter().filter(|k| r.has(it.at(&pl, k.frame, k.value))).map(|k| it.line.time(k.frame)).collect();
				(!f.is_empty()).then(|| (self.path(d, it), f))
			})
			.collect();
		if found.is_empty() {
			if mode == "set" && !items.is_empty() {
				let mut p = self.all(d, items);
				p["mode"] = json!("none");
				cx.run("anim.select_keys", p);
			}
			return;
		}
		let p = if matches!(r, Region::Box(_)) && !self.normalized && found.len() > 40 {
			// one box says the same in fewer words
			let mut p = self.all(d, items);
			(p["from"], p["to"], p["low"], p["high"], p["mode"]) = (json!(t0), json!(t1), json!(pl.value(b.max)), json!(pl.value(b.min)), json!(mode));
			p
		} else {
			json!({ "points": found.into_iter().collect::<BTreeMap<_, _>>(), "mode": mode })
		};
		cx.run("anim.select_keys", p);
	}
	/// Frames and values of the keys: all, or the selected ones.
	fn bounds(&self, d: &Document, items: &[Item], sel: bool) -> Option<Rect2> {
		items
			.par_iter()
			.with_min_len(32)
			.filter_map(|it| {
				let c = it.line.curve(d)?;
				let mut r = Rect2::NONE;
				for k in c.keys.iter().filter(|k| !sel || k.selected) {
					r.add(it.line.time(k.frame), it.value(k.value));
				}
				if let Some(s) = c.samples.as_ref().filter(|_| !sel) {
					s.grid.iter().zip(s.values.iter()).for_each(|(f, v)| r.add(it.line.time(*f), it.value(*v)));
				}
				if !sel && c.keys.len() < 400 && c.keys.len() > 1 {
					// the curve may leave the band of its keys
					for w in c.keys.windows(2).filter(|w| !matches!(w[0].interp, Interp::Constant | Interp::Linear)) {
						(1..8).map(|i| w[0].frame + (w[1].frame - w[0].frame) * i as f64 / 8.0).for_each(|f| r.add(it.line.time(f), it.value(r3d_anim::curve::raw(c, f))));
					}
				}
				(r.a <= r.b).then_some(r)
			})
			.reduce_with(|a, b| Rect2 { a: a.a.min(b.a), b: a.b.max(b.b), lo: a.lo.min(b.lo), hi: a.hi.max(b.hi) })
	}
	fn frame(&mut self, cx: &Cx, items: &[Item], sel: bool) {
		let (a, b) = cx.range();
		let Some(mut r) = self.bounds(&cx.s.doc, items, sel).or_else(|| (!sel).then_some(Rect2 { a: a as f64, b: b as f64, lo: -1.0, hi: 1.0 })) else { return };
		if r.b - r.a < 1e-6 {
			(r.a, r.b) = (r.a - 5.0, r.b + 5.0);
		}
		if r.hi - r.lo < 1e-9 {
			let h = (r.hi.abs() * 0.5).max(0.5);
			(r.lo, r.hi) = (r.lo - h, r.hi + h);
		}
		let mut area = self.body;
		if self.panel {
			area.max.x -= SIDE.min(area.width() * 0.5);
		}
		self.x.fit(area, r.a, r.b);
		self.py = (area.height() as f64 * 0.8) / (r.hi - r.lo);
		self.top = (r.hi + r.lo) * 0.5 + area.height() as f64 * 0.5 / self.py;
	}
	fn navigate(&mut self, ui: &Ui, resp: &egui::Response) {
		let m = ui.input(|i| i.modifiers);
		if resp.dragged_by(PointerButton::Middle) {
			let d = resp.drag_delta();
			if m.command {
				let c = self.plane().frame(self.body.center());
				self.x.px = (self.x.px * (d.x as f64 * 0.01).exp()).clamp(0.001, 400.0);
				self.x.left = c - self.body.width() as f64 * 0.5 / self.x.px;
				let v = self.top - self.body.height() as f64 * 0.5 / self.py;
				self.py = (self.py * (-d.y as f64 * 0.01).exp()).clamp(1e-9, 1e9);
				self.top = v + self.body.height() as f64 * 0.5 / self.py;
			} else {
				self.x.left -= d.x as f64 / self.x.px;
				self.top += d.y as f64 / self.py;
			}
		}
		let Some(p) = resp.hover_pos() else { return };
		let (w, z) = ui.input(|i| (i.smooth_scroll_delta(), i.zoom_delta() as f64));
		let k = ((w.x + w.y) as f64 * 0.004).exp();
		if k == 1.0 && z == 1.0 {
			return;
		}
		// wheel: both, Shift: values, Ctrl: time
		if !m.shift {
			let f = self.x.frame(self.body, p.x);
			self.x.px = (self.x.px * k * z).clamp(0.001, 400.0);
			self.x.left = f - (p.x - self.body.left()) as f64 / self.x.px;
		}
		if z == 1.0 {
			let v = self.plane().value(p);
			self.py = (self.py * k).clamp(1e-9, 1e9);
			self.top = v + (p.y - self.body.top()) as f64 / self.py;
		}
	}
	fn keys(&mut self, cx: &mut Cx, items: &[Item]) {
		if cx.press("Home") {
			self.frame(cx, items, false);
		}
		if cx.press("Numpad.") || cx.press(".") {
			self.frame(cx, items, true);
		}
		if cx.press("Numpad0") || cx.press("0") {
			self.x.left = cx.time() - self.body.width() as f64 * 0.5 / self.x.px;
		}
		if cx.press("N") {
			self.panel = !self.panel;
		}
		if cx.press("B") {
			self.band.box_next();
		}
		if cx.press("C") {
			self.band.circle();
		}
		if cx.press("P") {
			self.band.span_next();
		}
		if cx.press("Alt+P") {
			cx.run("prop.set", json!({ "path": "scene/use_preview_range", "value": false }));
		}
		if cx.press("Ctrl+H") {
			self.handles = !self.handles;
		}
		if cx.press("Ctrl+Tab") {
			cx.show_editor = Some("dopesheet");
		}
		if cx.press("M") {
			let t = cx.time();
			cx.run("marker.add", json!({ "frame": t }));
		}
		if self.ch.lines.is_empty() {
			return;
		}
		if cx.press("H") {
			let mut p = self.ch.curves(&cx.s.doc);
			p["hidden"] = json!(true);
			cx.run("anim.set_curve", p);
		}
		if cx.press("Alt+H") {
			let mut p = self.ch.pick(&cx.s.doc, 0..self.ch.lines.len());
			p["hidden"] = json!(false);
			cx.run("anim.set_curve", p);
		}
		if cx.press("Shift+H") {
			let mut all = self.ch.pick(&cx.s.doc, 0..self.ch.lines.len());
			all["hidden"] = json!(true);
			let mut p = self.ch.curves(&cx.s.doc);
			p["hidden"] = json!(false);
			cx.batch(tr("Hide Others"), vec![json!({ "id": "anim.set_curve", "params": all }), json!({ "id": "anim.set_curve", "params": p })]);
		}
		if items.is_empty() {
			return;
		}
		let t = cx.time();
		for (k, v) in [("A", json!({ "mode": "all" })), ("Alt+A", json!({ "mode": "none" })), ("Ctrl+I", json!({ "mode": "invert" })), ("[", json!({ "mode": "set", "to": t })), ("]", json!({ "mode": "set", "from": t })), ("Numpad+", json!({ "more": 1 })), ("Numpad-", json!({ "more": -1 }))] {
			if cx.press(k) {
				let mut p = self.all(&cx.s.doc, items);
				Cx::map(&v).into_iter().for_each(|(k, v)| p[k] = v);
				cx.run("anim.select_keys", p);
			}
		}
	}
	fn mouse(&mut self, cx: &mut Cx, ui: &Ui, resp: &egui::Response, owner: egui::Id, ruler: Rect, items: &[Item]) {
		match self.band.mouse(cx, ui, resp) {
			Some(Caught::Region(r, mode)) => return self.region(cx, items, &r, mode),
			Some(Caught::Span(a, b)) => return flat::preview(cx, self.x.frame(self.body, a), self.x.frame(self.body, b)),
			Some(Caught::Busy) => return,
			None => {}
		}
		let (at, start, m) = ui.input(|i| {
			let at = i.pointer.latest_pos().unwrap_or(self.body.center());
			(at, i.pointer.press_origin().unwrap_or(at), i.modifiers)
		});
		let pl = self.plane();
		let cursor = m.shift && !m.command && (resp.dragged_by(PointerButton::Secondary) || resp.clicked_by(PointerButton::Secondary));
		if cursor {
			self.cursor = pl.value(at);
		}
		if ruler.contains(start) && (resp.is_pointer_button_down_on() || resp.clicked() || resp.dragged()) || cursor {
			return timeline::scrub(cx, ui, resp, &self.x, cursor);
		}
		let mode = |sel: bool| if m.shift { if sel { "remove" } else { "add" } } else { "set" };
		if resp.drag_started_by(PointerButton::Primary) {
			if let Some(h) = self.hit(&cx.s.doc, items, start) {
				if !h.selected || h.part == Part::Line {
					self.pick(cx, items, h, if m.shift { "add" } else { "set" });
				}
				let p = self.ch.selected_keys(&cx.s.doc);
				let b = Begin { normalized: self.normalized, ..Begin::new("anim.move_keys", p) };
				Flat::start(cx, owner, &pl, start, b.held());
			} else {
				self.band.begin(start);
			}
			return;
		}
		if resp.clicked() {
			match self.hit(&cx.s.doc, items, at) {
				Some(h) => self.pick(cx, items, h, mode(h.selected)),
				None if !m.shift && !items.is_empty() => {
					let mut p = self.all(&cx.s.doc, items);
					p["mode"] = json!("none");
					cx.run("anim.select_keys", p);
				}
				None => {}
			}
		}
		if resp.clicked_by(PointerButton::Secondary) && m.command {
			// a new key where the pointer is, on the selected curves
			let (f, v) = (pl.frame(at), pl.value(at));
			let f = if cx.prefs.snap_frames { f.round() } else { f };
			let l: Vec<Json> = items.iter().filter(|i| i.line.curve(&cx.s.doc).is_some_and(|c| c.selected && !c.locked)).take(64).map(|i| json!({ "id": "anim.insert_key", "params": { "paths": [self.path(&cx.s.doc, i)], "frame": f, "value": v * i.span.1 + i.span.0 } })).collect();
			if l.is_empty() {
				cx.say(tr("Select the curve that gets the key first"));
			} else {
				cx.batch(tr("Insert Keyframe"), l);
			}
			return;
		}
		if !m.shift && !m.command && !cx.muted {
			cx.area = Some(owner);
			resp.right_menu(|ui| {
				ScrollArea::vertical().max_height(560.0).show(ui, |ui| menus::menu(cx, ui, "Key"));
			});
			cx.area = None;
		}
	}

	fn graph(&mut self, cx: &mut Cx, ui: &mut Ui) {
		let owner = ui.scope_id().with("sheet");
		let rect = ui.available_rect_before_wrap();
		if rect.height() < 30.0 || rect.width() < 60.0 {
			return;
		}
		let left = self.list.min(rect.width() * 0.7);
		let ruler = Rect::from_min_max(Pos2::new(rect.left() + left, rect.top()), Pos2::new(rect.right(), rect.top() + 19.0));
		let body = Rect::from_min_max(ruler.left_bottom(), rect.max);
		let list = Rect::from_min_max(Pos2::new(rect.left(), ruler.bottom()), Pos2::new(body.left(), rect.bottom()));
		self.body = body;
		let mine = flat::update(cx, ui.ctx(), owner, &self.plane());
		self.ch.update(cx, &self.filter);
		self.measure(&cx.s.doc, cx.flat.is_some());
		let (mut items, mut dim) = self.items(&cx.s.doc);
		let was = self.ch.stamp();
		if self.framed.is_none() || self.framed == Some(false) && !items.is_empty() {
			// an empty editor shows the range of the scene
			self.framed = Some(!items.is_empty());
			self.frame(cx, &items, false);
		}
		cx.planes.push(("graph", self.plane()));
		let resp = ui.interact(body.union(ruler), ui.scope_id().with("time"), Sense::click_and_drag());
		if !self.band.is_circle() && !cx.busy() {
			self.navigate(ui, &resp);
			if ui.rect_contains_pointer(list) {
				self.scroll -= ui.input(|i| i.smooth_scroll_delta().y);
			}
		}
		let free = !mine && !cx.busy() && cx.choices.is_none();
		let near = (resp.contains_pointer() || ui.rect_contains_pointer(list)) && !ui.text_edit_focused();
		if free && near {
			self.keys(cx, &items);
		}
		{
			let at = ui.input(|i| i.pointer.latest_pos()).unwrap_or(body.center());
			let now = cx.time();
			let pivot = |d: &Document| if self.pivot_cursor || self.ch.lines.is_empty() { [now, self.cursor] } else { self.bounds(d, &items, true).map_or([now, 0.0], |r| [(r.a + r.b) * 0.5, (r.lo + r.hi) * 0.5]) };
			let ch = &self.ch;
			let scope = |cx: &mut Cx, c: &r3d_core::Command| {
				let d = &cx.s.doc;
				match c.id {
					"anim.insert_key" => json!({ "paths": ch.chosen(d).into_iter().map(|i| ch.path(d, i)).collect::<Vec<_>>() }),
					"anim.set_curve" | "anim.set_extrapolation" | "anim.add_modifier" | "anim.remove_modifier" | "anim.delete_curves" | "anim.bake_curves" | "anim.samples_to_keys" | "anim.euler_filter" => ch.curves(d),
					"anim.select_keys" => {
						let mut p = ch.pick(d, 0..ch.lines.len());
						p["mode"] = json!("all");
						p
					}
					"anim.retime" | "anim.jump_key" => json!({}),
					_ if has(c, "actions") && has(c, "selected") => ch.selected_keys(d),
					_ => json!({}),
				}
			};
			let g = Ground { owner, plane: self.plane(), at, pivot: &pivot, normalized: self.normalized, scope: &scope, own: &|_, _| false };
			flat::asked(cx, &g, &["graph"], free && near && !cx.busy());
		}
		if free {
			self.mouse(cx, ui, &resp, owner, ruler, &items);
		}
		self.ch.update(cx, &self.filter);
		if self.ch.stamp() != was {
			self.measure(&cx.s.doc, cx.flat.is_some());
			(items, dim) = self.items(&cx.s.doc);
		}
		self.paint(cx, ui, ruler, &items, dim);
		self.band.draw(ui, body);
		if let Some(t) = cx.flat.as_ref().filter(|t| t.owner == owner)
			&& let Some([a, b]) = t.rope(&self.plane())
		{
			ui.painter_at(body).extend(Shape::dashed_line(&[a, b], Stroke::new(1.0, Color32::from_white_alpha(170)), 5.0, 4.0));
		}
		self.ch.ui(cx, ui, list, self.scroll, true);
		ui.painter().rect_filled(Rect::from_min_max(rect.min, Pos2::new(body.left(), ruler.bottom())), 0.0, theme::HEADER);
		ui.painter().text(Pos2::new(rect.left() + 6.0, ruler.center().y), Align2::LEFT_CENTER, format!("{}: {}", tr("Channels"), super::view3d::thousands(self.ch.lines.len())), FontId::proportional(10.5), theme::DIM);
		splitter(ui, Rect::from_min_max(Pos2::new(body.left() - 3.0, rect.top()), Pos2::new(body.left() + 3.0, rect.bottom())), &mut self.list);
		scroll_bar(ui, list, &mut self.scroll, self.ch.rows.len() as f32 * ROW + 20.0);
		if self.panel && body.width() > 160.0 {
			self.side(cx, ui, body);
		}
	}
	fn paint(&mut self, cx: &mut Cx, ui: &Ui, ruler: Rect, items: &[Item], dim: usize) {
		let body = self.body;
		let pl = self.plane();
		let d = &cx.s.doc;
		let p = ui.painter_at(body);
		p.rect_filled(body, 0.0, theme::WELL);
		self.x.ruler(ui, ruler, body, cx.range());
		// ---- values
		let step = nice_step(34.0 / self.py);
		let mut v = (pl.value(body.max) / step).floor() * step;
		let mut names = Vec::new();
		while v < self.top {
			let y = pl.y(v);
			p.hline(body.x_range(), y, Stroke::new(1.0, if v.abs() < step * 0.01 { theme::FIELD } else { theme::PANEL }));
			names.push((y, v));
			v += step;
		}
		if self.normalized {
			for v in [-1.0, 1.0] {
				p.hline(body.x_range(), pl.y(v), Stroke::new(1.0, theme::EDGE));
			}
		}
		// ---- curves
		for g in &self.ghosts {
			let mut l = Vec::new();
			plot::points(&g.curve, &g.item, &pl, body.left(), body.right(), &mut l);
			p.add(Shape::line(l, Stroke::new(1.0, g.item.color)));
		}
		let heavy = |l: &[Item]| {
			let mut n = 0;
			l.iter().any(|i| { n += i.line.curve(d).map_or(0, |c| plot::weight(c, &i.line, &pl)); n > FEW })
		};
		let shapes = |l: &[Item], w: f32| {
			let s: Vec<Shape> = l
				.par_iter()
				.with_min_len(8)
				.filter_map(|i| {
					let mut o = Vec::new();
					plot::points(i.line.curve(d)?, i, &pl, body.left(), body.right(), &mut o);
					let (a, b) = o.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.y), b.max(p.y)));
					(b > body.top() - 2.0 && a < body.bottom() + 2.0).then(|| Shape::line(o, Stroke::new(w, i.color)))
				})
				.collect();
			p.extend(s);
		};
		let (back, front) = items.split_at(dim);
		let many = heavy(back);
		if many {
			self.back.draw(d, &p, back, &pl);
		} else {
			self.back.clear();
			shapes(back, 1.2);
		}
		if heavy(front) {
			self.front.draw(d, &p, front, &pl);
		} else {
			self.front.clear();
			shapes(front, 1.9);
		}
		// ---- keys and handles
		let (mut lines, mut dots) = (Mesh::default(), Mesh::default());
		let (t0, t1) = (self.x.frame(body, body.left() - 5.0), self.x.frame(body, body.right() + 5.0));
		let shown = if many || self.quiet { &items[dim..] } else { items };
		let shown: Vec<(&Item, &FCurve, usize, usize)> = shown
			.iter()
			.filter_map(|it| {
				let c = it.line.curve(d)?;
				let (a, b) = (it.line.frame(t0).min(it.line.frame(t1)), it.line.frame(t0).max(it.line.frame(t1)));
				Some((it, c, c.keys.partition_point(|k| k.frame < a), c.keys.partition_point(|k| k.frame <= b)))
			})
			.collect();
		// so many that they cover each other: one small mark for each spot, and no handles
		let crowd = shown.iter().map(|x| x.3 - x.2).sum::<usize>() > 4000;
		let cell = if crowd { 4.0 } else { 1.5 };
		let (gw, gh) = ((body.width() / cell) as usize + 8, (body.height() / cell) as usize + 8);
		let mut spots = vec![0u8; gw * gh];
		for (it, c, i, j) in shown {
			if self.handles && c.selected && !crowd {
				for i in i.saturating_sub(2)..(j + 2).min(c.keys.len()) {
					let k = &c.keys[i];
					if !self.shows_handles(c, k) {
						continue;
					}
					let q = it.at(&pl, k.frame, k.value);
					let s = Self::sides(c, i);
					for (on, ty, x, y, sel) in [(s[0], k.left_type, k.left_x, k.left_y, k.selected_left), (s[1], k.right_type, k.right_x, k.right_y, k.selected_right)] {
						if on {
							let h = it.at(&pl, k.frame + x, k.value + y);
							let col = handle_color(ty);
							bar(&mut lines, q, h, 1.1, if sel { col } else { col.gamma_multiply(0.7) });
							disc(&mut dots, h, 3.0, if sel { Color32::WHITE } else { col });
						}
					}
				}
			}
			for k in &c.keys[i..j] {
				let q = it.at(&pl, k.frame, k.value);
				if q.y < body.top() - 5.0 || q.y > body.bottom() + 5.0 {
					continue;
				}
				let s = &mut spots[((q.y - body.top() + 5.0) / cell) as usize * gw + ((q.x - body.left() + 5.5) / cell).max(0.0) as usize];
				let bit = 1u8 << (k.selected as u8 * 2 + c.selected as u8);
				if *s & bit != 0 {
					continue;
				}
				*s |= bit;
				let col = if k.selected { theme::ACTIVE } else if c.selected { theme::TEXT } else { props::blend(it.color, Color32::WHITE, 0.15) };
				if crowd {
					dots.add_colored_rect(Rect::from_center_size(q, Vec2::splat(2.6)), col);
				} else {
					disc(&mut dots, q, if c.selected { 3.4 } else { 2.4 }, col);
				}
			}
		}
		p.add(Shape::mesh(lines));
		p.add(Shape::mesh(dots));
		if items.is_empty() {
			hint(&p, body, tr(if cx.s.doc.animated().is_empty() { "Nothing is animated yet. Press I in the 3D view, or over any field, to set a keyframe" } else if self.ch.lines.is_empty() { "No curves on what is selected. Turn off the arrow button to see everything" } else { "All curves are hidden. Alt+H shows them again" }));
		}
		// ---- cursor, markers, numbers
		let y = pl.y(self.cursor);
		if self.pivot_cursor {
			p.extend(Shape::dashed_line(&[Pos2::new(body.left(), y), Pos2::new(body.right(), y)], Stroke::new(1.0, theme::ACCENT), 5.0, 4.0));
		}
		markers(cx, &p, body, &self.x);
		for (y, v) in names {
			if y > body.top() + 6.0 && y < body.bottom() - 6.0 {
				let g = p.layout_no_wrap(number(v), FontId::proportional(10.0), theme::DIM);
				let r = Rect::from_min_size(Pos2::new(body.left() + 3.0, y - 6.0), g.size() + Vec2::new(4.0, 0.0));
				p.rect_filled(r, 2.0, Color32::from_black_alpha(120));
				p.galley(r.min + Vec2::new(2.0, 0.0), g, theme::DIM);
			}
		}
		self.x.playhead(ui, ruler, body, cx.time());
	}

	// ---- the sidebar
	fn side(&mut self, cx: &mut Cx, ui: &mut Ui, body: Rect) {
		let w = SIDE.min(body.width() * 0.6);
		let r = Rect::from_min_max(Pos2::new(body.right() - w, body.top()), body.max);
		egui::Area::new(ui.scope_id().with("side")).fixed_pos(r.min).constrain_to(r).show(ui.ctx(), |ui| {
			crate::widgets::shelf().show(ui, |ui| {
				ui.set_width(w - 12.0);
				ui.set_height(r.height() - 10.0);
				ui.horizontal(|ui| {
					for (i, t) in ["F-Curve", "Modifiers", "View"].iter().enumerate() {
						ui.selectable_value(&mut self.tab, i as u8, tr(t));
					}
				});
				ScrollArea::vertical().id_salt("side").show(ui, |ui| {
					ui.set_width(w - 22.0);
					let act = self.ch.lines.iter().position(|l| l.curve(&cx.s.doc).is_some_and(|c| c.selected));
					match (self.tab, act) {
						(2, _) => self.view_tab(cx, ui),
						(_, None) => {
							ui.add_space(6.0);
							ui.label(RichText::new(tr("Select a curve to see its settings")).color(theme::DIM));
						}
						(0, Some(i)) => self.curve_tab(cx, ui, i),
						(_, Some(i)) => self.modifier_tab(cx, ui, i),
					}
				});
			});
		});
	}
	fn curve_tab(&mut self, cx: &mut Cx, ui: &mut Ui, i: usize) {
		let l = self.ch.lines[i];
		let Some(c) = l.curve(&cx.s.doc).cloned() else { return };
		let full = self.ch.path(&cx.s.doc, i);
		props::panel(ui, "Active F-Curve", true, |ui| {
			ui.horizontal(|ui| {
				let (r, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
				ui.painter().rect_filled(r, 3.0, color(&c.path));
				ui.label(label(&c.path)).on_hover_text(&full);
			});
			let now = match c.extrapolation { r3d_core::Extrapolation::Linear => "linear", _ => if c.modifiers.iter().any(|m| m.kind == "cycles") { "cyclic" } else { "constant" } };
			let o: Vec<(String, String)> = ["constant", "linear", "cyclic", "cyclic_offset", "clear_cyclic"].iter().map(|k| (k.to_string(), props::nice(k))).collect();
			if let Some(v) = labelled(ui, tr("Extrapolation"), |ui, w| props::choice(ui, "extra", now, &o, w)).0.1 {
				cx.run("anim.set_extrapolation", json!({ "paths": [full], "extrapolation": v }));
			}
			let mut g = c.group.clone();
			let r = labelled(ui, tr("Group"), |ui, w| edit_text(ui, "group", &mut g, w)).0;
			if r {
				cx.run("anim.set_curve", json!({ "paths": [full], "group": g }));
			}
		});
		let k = c.keys.iter().find(|k| k.selected).or(c.keys.iter().find(|k| k.selected_left || k.selected_right)).cloned();
		let Some(k) = k else {
			ui.label(RichText::new(tr("Select a key to see its values")).color(theme::DIM));
			return;
		};
		let t = l.time(k.frame);
		props::panel(ui, "Active Keyframe", true, |ui| {
			let mut f = t;
			let name = tr("Move Keys");
			if labelled(ui, tr("Frame"), |ui, w| Num::default().show(ui, &mut f, w)).0.changed() {
				cx.live(name, "anim.set_key", json!({ "path": full, "frame": t, "to": f }));
			}
			let mut v = k.value;
			let deg = c.path.contains("rotation_euler");
			if labelled(ui, tr("Value"), |ui, w| Num { unit: if deg { "angle" } else { "" }, ..Default::default() }.show(ui, &mut v, w)).0.changed() {
				cx.live(name, "anim.set_key", json!({ "path": full, "frame": t, "value": v }));
			}
			let one = json!({ "paths": [full], "from": t - 1e-3, "to": t + 1e-3 });
			let pick = |cx: &mut Cx, ui: &mut Ui, title: &str, id: &str, param: &str, now: &str| {
				let reg = cx.s.reg.clone();
				let o: Vec<(String, String)> = reg.get(id).map(|c| props::choices(&c.schema, param)).unwrap_or_default().into_iter().map(|o| (o.clone(), props::nice(&o))).collect();
				if let Some(v) = labelled(ui, tr(title), |ui, w| props::choice_in(ui, param, title, now, &o, w)).0.1 {
					let mut p = one.clone();
					p[param] = json!(v);
					cx.run(id, p);
				}
			};
			pick(cx, ui, "Interpolation", "anim.set_interpolation", "interp", k.interp.as_str());
			if !matches!(k.interp, Interp::Bezier | Interp::Linear | Interp::Constant | Interp::Monotone) {
				pick(cx, ui, "Easing", "anim.set_easing", "easing", k.easing.as_str());
			}
			pick(cx, ui, "Key Type", "anim.set_key_type", "kind", k.kind.as_str());
			let num = |cx: &mut Cx, ui: &mut Ui, title: &str, param: &str, v: f32| {
				let mut x = v as f64;
				if labelled(ui, tr(title), |ui, w| Num::default().show(ui, &mut x, w)).0.changed() {
					cx.live(name, "anim.set_key", json!({ "path": full, "frame": t, param: x }));
				}
			};
			match k.interp {
				Interp::Back => num(cx, ui, "Overshoot", "back", k.back),
				Interp::Elastic => {
					num(cx, ui, "Amplitude", "amplitude", k.amplitude);
					num(cx, ui, "Period", "period", k.period);
				}
				_ => {}
			}
			if k.interp == Interp::Bezier || c.keys.iter().any(|q| q.interp == Interp::Bezier) {
				for (side, ty, x, y) in [("left", k.left_type, k.left_x, k.left_y), ("right", k.right_type, k.right_x, k.right_y)] {
					ui.add_space(3.0);
					ui.label(RichText::new(format!("{} ({})", tr(if side == "left" { "Left Handle" } else { "Right Handle" }), tr(&props::nice(ty.as_str())))).color(handle_color(ty)));
					let (mut a, mut b) = (x, y);
					let r = labelled(ui, tr("Frame"), |ui, w| Num::default().show(ui, &mut a, w)).0.changed() | labelled(ui, tr("Value"), |ui, w| Num { unit: if deg { "angle" } else { "" }, ..Default::default() }.show(ui, &mut b, w)).0.changed();
					if r {
						cx.live(name, "anim.set_key", json!({ "path": full, "frame": t, side: [a, b] }));
					}
				}
			}
		});
	}
	fn modifier_tab(&mut self, cx: &mut Cx, ui: &mut Ui, i: usize) {
		let l = self.ch.lines[i];
		let full = self.ch.path(&cx.s.doc, i);
		let Some(c) = l.curve(&cx.s.doc).cloned() else { return };
		ui.label(label(&c.path)).on_hover_text(&full);
		if let Some(k) = super::properties::def_menu(ui, "Add Modifier", DefKind::FModifier) {
			cx.run("anim.add_modifier", json!({ "paths": [full], "kind": k }));
		}
		let Some(a) = cx.s.doc.actions.get(l.action).map(|a| a.name.clone()) else { return };
		for (n, m) in c.modifiers.iter().enumerate() {
			let p = format!("actions/{}/curves/{}/modifiers/{n}", r3d_core::reflect::seg(&a), l.index);
			let d = defs::def(DefKind::FModifier, &m.kind);
			egui::Frame::new().fill(theme::CARD).corner_radius(4).inner_margin(egui::Margin::symmetric(5, 3)).show(ui, |ui| {
				ui.set_width(ui.available_width());
				ui.horizontal(|ui| {
					ui.label(tr(d.as_ref().map_or(&m.kind, |d| &d.label)));
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
						if crate::widgets::icon_button(ui, icon::X, false).on_hover_text(tr("Remove")).clicked() {
							cx.run("anim.remove_modifier", json!({ "paths": [full], "name": m.name }));
						}
						if ui.selectable_label(!m.mute, if m.mute { icon::EYE_SLASH } else { icon::EYE }).on_hover_text(tr("Mute")).clicked() {
							cx.run("prop.set", json!({ "path": format!("{p}/mute"), "value": !m.mute }));
						}
					});
				});
				props::rows(cx, ui, &p, &["influence"]);
				if let Some(d) = &d {
					props::params(cx, ui, &format!("{p}/params"), d);
				}
			});
		}
		if c.modifiers.is_empty() {
			ui.label(RichText::new(tr("Cycles repeat the curve, noise shakes it, and there are more")).color(theme::DIM));
		}
	}
	fn view_tab(&mut self, cx: &mut Cx, ui: &mut Ui) {
		props::panel(ui, "View", true, |ui| {
			crate::widgets::check(ui, &mut self.normalized, tr("Normalize"));
			crate::widgets::check(ui, &mut self.handles, tr("Handles"));
			crate::widgets::check(ui, &mut self.quiet, tr("Only Keys of Selected Curves"));
		});
		props::panel(ui, "2D Cursor", true, |ui| {
			crate::widgets::check(ui, &mut self.pivot_cursor, tr("Scale round the cursor"));
			let mut t = cx.time();
			if labelled(ui, tr("Frame"), |ui, w| Num::default().show(ui, &mut t, w)).0.changed() {
				cx.go(t);
			}
			labelled(ui, tr("Value"), |ui, w| Num::default().show(ui, &mut self.cursor, w));
			if ui.button(tr("Cursor to Selected")).clicked() {
				let (items, _) = self.items(&cx.s.doc);
				if let Some(r) = self.bounds(&cx.s.doc, &items, true) {
					self.cursor = (r.lo + r.hi) * 0.5;
					cx.go((r.a + r.b) * 0.5);
				}
			}
		});
	}
}
const SIDE: f32 = 236.0;
pub fn edit_text(ui: &mut Ui, id: &str, s: &mut String, w: f32) -> bool {
	crate::props::text(ui, id, s, w).1
}
#[derive(Clone, Copy, Debug)]
struct Rect2 {
	a: f64,
	b: f64,
	lo: f64,
	hi: f64,
}
impl Rect2 {
	const NONE: Rect2 = Rect2 { a: f64::MAX, b: f64::MIN, lo: f64::MAX, hi: f64::MIN };
	fn add(&mut self, f: f64, v: f64) {
		(self.a, self.b, self.lo, self.hi) = (self.a.min(f), self.b.max(f), self.lo.min(v), self.hi.max(v));
	}
}
/// 1, 2 or 5 times a power of ten, not below `v`.
pub fn nice_step(v: f64) -> f64 {
	let p = 10f64.powf(v.max(1e-300).log10().floor());
	[1.0, 2.0, 5.0, 10.0].into_iter().map(|k| k * p).find(|k| *k >= v).unwrap_or(p * 10.0)
}
fn handle_color(t: HandleType) -> Color32 {
	match t {
		HandleType::Free => Color32::from_rgb(196, 92, 92),
		HandleType::Aligned => Color32::from_rgb(200, 128, 190),
		HandleType::Vector => Color32::from_rgb(108, 180, 92),
		HandleType::Auto => Color32::from_rgb(206, 190, 84),
		HandleType::AutoClamped => Color32::from_rgb(214, 150, 74),
	}
}
fn to_line(p: Pos2, a: Pos2, b: Pos2) -> f32 {
	let d = b - a;
	let t = if d.length_sq() > 1e-9 { ((p - a).dot(d) / d.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
	(a + d * t).distance(p)
}
/// A round dot with a dark rim.
pub fn disc(m: &mut Mesh, c: Pos2, r: f32, k: Color32) {
	use egui::epaint::{Vertex, WHITE_UV};
	const N: u32 = 10;
	let b = m.vertices.len() as u32;
	for (r, k) in [(r - 0.4, k), (r + 0.6, theme::BG), (r + 1.5, Color32::TRANSPARENT)] {
		m.vertices.extend((0..N).map(|i| { let a = i as f32 / N as f32 * std::f32::consts::TAU; Vertex { pos: c + Vec2::new(a.cos(), a.sin()) * r, uv: WHITE_UV, color: k } }));
	}
	m.indices.extend((1..N - 1).flat_map(|i| [b, b + i, b + i + 1]));
	for ring in 0..2 {
		for i in 0..N {
			let (p, q) = (b + ring * N + i, b + ring * N + (i + 1) % N);
			m.indices.extend([p, q, q + N, p, q + N, p + N]);
		}
	}
}
/// A thin straight line.
pub fn bar(m: &mut Mesh, a: Pos2, b: Pos2, w: f32, k: Color32) {
	use egui::epaint::{Vertex, WHITE_UV};
	let n = (b - a).normalized().rot90();
	let i = m.vertices.len() as u32;
	for (o, k) in [(-w * 0.5 - 0.6, Color32::TRANSPARENT), (-w * 0.5 + 0.2, k), (w * 0.5 - 0.2, k), (w * 0.5 + 0.6, Color32::TRANSPARENT)] {
		m.vertices.extend([a, b].map(|p| Vertex { pos: p + n * o, uv: WHITE_UV, color: k }));
	}
	for s in 0..3 {
		let j = i + s * 2;
		m.indices.extend([j, j + 1, j + 3, j, j + 3, j + 2]);
	}
}

impl Editor for GraphEditor {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		let owner = ui.scope_id().with("sheet");
		header(ui, |ui| {
			let now = self.drivers.is_some();
			let mut to = now;
			crate::widgets::combo("mode").width(100.0).selected_text(tr(if now { "Drivers" } else { "F-Curves" })).show_ui(ui, |ui| {
				ui.selectable_value(&mut to, false, tr("F-Curves"));
				ui.selectable_value(&mut to, true, tr("Drivers"));
			});
			if to != now {
				self.drivers = to.then(Drivers::default);
			}
			if let Some(d) = &mut self.drivers {
				d.header(cx, ui);
				return;
			}
			menu_bar(cx, ui, owner, &[("Key/Select", "Select"), ("Channel", "Channel"), ("Key", "Key")]);
			ui.separator();
			filters(cx, ui, &mut self.filter);
			if toggle(ui, &mut self.normalized, icon::ARROWS_VERTICAL, "Normalize: every curve fills the same height") {
				self.framed = None;
			}
			toggle(ui, &mut self.handles, icon::BEZIER_CURVE, "Handles");
			let mut on = !self.ghosts.is_empty();
			if toggle(ui, &mut on, icon::GHOST, "Ghost Curves: keep the present shape in the background") {
				self.ghosts.clear();
				if on {
					self.ch.update(cx, &self.filter);
					self.measure(&cx.s.doc, false);
					let (l, _) = self.items(&cx.s.doc);
					let l: Vec<Item> = if l.len() > 300 { l.into_iter().filter(|i| i.line.curve(&cx.s.doc).is_some_and(|c| c.selected)).take(300).collect() } else { l };
					self.ghosts = l.into_iter().filter_map(|i| Some(Ghost { curve: i.line.curve(&cx.s.doc)?.clone(), item: Item { color: Color32::from_white_alpha(56), ..i } })).collect();
				}
			}
			toggle(ui, &mut self.pivot_cursor, icon::CROSSHAIR, "Scale round the 2D cursor (Shift+right click places it)");
			toggle(ui, &mut self.panel, icon::SIDEBAR, "Sidebar");
		});
		match &mut self.drivers {
			Some(d) => d.ui(cx, ui),
			None => self.graph(cx, ui),
		}
	}
	fn save(&self) -> Json {
		json!({ "list": self.list, "all": self.filter.all, "normalized": self.normalized, "handles": self.handles, "panel": self.panel, "drivers": self.drivers.is_some() })
	}
	fn load(&mut self, j: &Json) {
		self.list = j["list"].as_f64().map_or(self.list, |v| v as f32);
		let b = |k: &str, d: bool| j[k].as_bool().unwrap_or(d);
		(self.filter.all, self.normalized, self.handles, self.panel) = (b("all", false), b("normalized", false), b("handles", true), b("panel", false));
		self.drivers = b("drivers", self.drivers.is_some()).then(Drivers::default);
	}
}
