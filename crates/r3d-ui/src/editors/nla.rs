//! Non-linear animation: actions as strips on tracks, mixed from bottom to top.
use super::Editor;
use crate::widgets::RightMenu as _;
use super::channels::{Line, scroll_bar};
use super::dopesheet::{self, header, hint, markers, menu_bar, splitter, toggle};
use super::graph::edit_text;
use super::timeline::{self, Scale};
use super::view3d::Region;
use crate::cx::Cx;
use crate::flat::{self, Band, Begin, Caught, Flat, Ground, Plane, has};
use crate::i18n::tr;
use crate::menus;
use crate::props::{self, Num, labelled};
use crate::theme;
use egui::epaint::Mesh;
use egui::{Align2, Color32, CursorIcon, FontId, PointerButton, Pos2, Rect, RichText, ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui, Vec2};
use egui_phosphor::regular as icon;
use r3d_core::{DataRef, Document, NlaKind, NlaStrip, Object};
use r3d_rig::keys;
use serde_json::{Value as Json, json};

const ROW: f32 = 25.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum What {
	Block,
	/// the action that is being worked on, over all tracks
	Action,
	Track(usize),
}
#[derive(Clone, Copy, Debug)]
struct Row {
	of: DataRef,
	what: What,
}
pub struct NlaEditor {
	x: Scale,
	list: f32,
	scroll: f32,
	all: bool,
	panel: bool,
	closed: Vec<DataRef>,
	/// datablock the commands are for
	at: Option<DataRef>,
	rows: Vec<Row>,
	band: Band,
	/// the view was fitted, with strips there or without
	framed: Option<bool>,
	body: Rect,
}
impl Default for NlaEditor {
	fn default() -> Self {
		NlaEditor { x: Scale { left: 0.0, px: 4.0 }, list: 200.0, scroll: 0.0, all: false, panel: false, closed: Vec::new(), at: None, rows: Vec::new(), band: Band::default(), framed: None, body: Rect::NOTHING }
	}
}
#[derive(Clone, Copy, PartialEq)]
enum Grip {
	Middle,
	Start,
	End,
}

impl NlaEditor {
	fn update(&mut self, cx: &Cx) {
		let d = &cx.s.doc;
		let l: Vec<DataRef> = if self.all { d.animated() } else { keys::shown(&cx.s).into_iter().map(|x| x.0).collect() };
		self.rows.clear();
		for of in l {
			let Some(a) = d.anim(of).filter(|a| !a.nla.is_empty() || d.actions.get(a.action).is_some()) else { continue };
			self.rows.push(Row { of, what: What::Block });
			if self.closed.contains(&of) {
				continue;
			}
			self.rows.push(Row { of, what: What::Action });
			self.rows.extend((0..a.nla.len()).rev().map(|t| Row { of, what: What::Track(t) }));
		}
		if !self.at.is_some_and(|a| self.rows.iter().any(|r| r.of == a)) {
			self.at = cx.active().map(DataRef::from).filter(|a| self.rows.iter().any(|r| r.of == *a)).or(self.rows.first().map(|r| r.of));
		}
	}
	fn row_at(&self, p: Pos2) -> Option<Row> {
		let i = (p.y - self.body.top() + self.scroll) / ROW;
		if i < 0.0 { None } else { self.rows.get(i as usize).copied() }
	}
	fn y(&self, i: usize) -> f32 {
		self.body.top() + i as f32 * ROW - self.scroll
	}
	fn box_of(&self, i: usize, s: &NlaStrip) -> Rect {
		let y = self.y(i);
		Rect::from_min_max(Pos2::new(self.x.x(self.body, s.start), y + 2.0), Pos2::new(self.x.x(self.body, s.end), y + ROW - 2.0))
	}
	fn hit(&self, d: &Document, p: Pos2) -> Option<(DataRef, usize, usize, Grip)> {
		let r = self.row_at(p)?;
		let What::Track(t) = r.what else { return None };
		let l = &d.anim(r.of)?.nla.get(t)?.strips;
		let x = |f: f64| self.x.x(self.body, f);
		l.iter().enumerate().filter(|(_, s)| p.x >= x(s.start) - 4.0 && p.x <= x(s.end) + 4.0).min_by(|a, b| { let c = |s: &NlaStrip| ((x(s.start) + x(s.end)) * 0.5 - p.x).abs(); c(a.1).total_cmp(&c(b.1)) }).map(|(i, s)| {
			let (a, b) = (x(s.start), x(s.end));
			let edge = 6.0f32.min((b - a) * 0.25).max(1.0);
			(r.of, t, i, if p.x > b - edge { Grip::End } else if p.x < a + edge { Grip::Start } else { Grip::Middle })
		})
	}
	/// Nothing selected in the other datablocks, these strips here.
	fn select(&mut self, cx: &mut Cx, l: Vec<(DataRef, Vec<String>)>, mode: &str) {
		let mut o = Vec::new();
		if mode == "set" {
			let mut seen = Vec::new();
			for r in &self.rows {
				if !seen.contains(&r.of) && cx.s.doc.anim(r.of).is_some_and(|a| a.nla.iter().any(|t| t.strips.iter().any(|s| s.selected))) {
					seen.push(r.of);
					o.push(json!({ "id": "nla.select", "params": { "path": cx.s.doc.path_of(r.of), "mode": "none" } }));
				}
			}
		}
		for (of, n) in l {
			self.at = Some(of);
			o.push(json!({ "id": "nla.select", "params": { "path": cx.s.doc.path_of(of), "strips": n, "mode": if mode == "set" { "add" } else { mode } } }));
		}
		if !o.is_empty() {
			cx.batch(tr("Select Strips"), o);
		}
	}
	fn frame(&mut self, cx: &Cx, sel: bool) {
		let d = &cx.s.doc;
		let mut r: Option<(f64, f64)> = None;
		let mut add = |a: f64, b: f64| r = Some(r.map_or((a, b), |r| (r.0.min(a), r.1.max(b))));
		for w in &self.rows {
			let Some(a) = d.anim(w.of) else { continue };
			match w.what {
				What::Track(t) => a.nla.get(t).into_iter().flat_map(|t| &t.strips).filter(|s| !sel || s.selected).for_each(|s| add(s.start, s.end)),
				What::Action if !sel => {
					if let Some((x, y)) = d.actions.get(a.action).and_then(|x| x.range()) {
						add(x, y);
					}
				}
				_ => {}
			}
		}
		let (a, b) = cx.range();
		if let Some((a, b)) = r.or_else(|| (!sel).then_some((a as f64, b as f64))) {
			self.x.fit(self.body, a, b.max(a + 1.0));
		}
	}
	fn keys(&mut self, cx: &mut Cx) {
		if cx.press("Home") {
			self.frame(cx, false);
		}
		if cx.press("Numpad.") || cx.press(".") {
			self.frame(cx, true);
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
		if cx.press("P") {
			self.band.span_next();
		}
		if cx.press("Alt+P") {
			cx.run("prop.set", json!({ "path": "scene/use_preview_range", "value": false }));
		}
		if cx.press("M") {
			let t = cx.time();
			cx.run("marker.add", json!({ "frame": t }));
		}
		let Some(at) = self.at else { return };
		if cx.press("A") {
			let mut l: Vec<DataRef> = self.rows.iter().filter(|r| matches!(r.what, What::Track(_))).map(|r| r.of).collect();
			l.dedup();
			self.select(cx, l.into_iter().map(|r| (r, vec!["*".into()])).collect(), "set");
		}
		if cx.press("Alt+A") {
			self.select(cx, Vec::new(), "set");
		}
		if cx.press("H") {
			let on = cx.s.doc.anim(at).is_some_and(|a| a.nla.iter().flat_map(|t| &t.strips).filter(|s| s.selected).all(|s| s.mute));
			cx.run("nla.set_strip", json!({ "path": cx.s.doc.path_of(at), "mute": !on }));
		}
	}
	fn mouse(&mut self, cx: &mut Cx, ui: &Ui, resp: &egui::Response, owner: egui::Id, ruler: Rect) {
		match self.band.mouse(cx, ui, resp) {
			Some(Caught::Region(r, mode)) => {
				let b = r.bounds();
				let mut l: Vec<(DataRef, Vec<String>)> = Vec::new();
				for (i, w) in self.rows.iter().enumerate() {
					let What::Track(t) = w.what else { continue };
					let Some(k) = cx.s.doc.anim(w.of).and_then(|a| a.nla.get(t)) else { continue };
					let hit = k.strips.iter().filter(|s| match &r {
						Region::Box(_) => self.box_of(i, s).intersects(b),
						r => r.has(self.box_of(i, s).center()),
					});
					let n: Vec<String> = hit.map(|s| s.name.clone()).collect();
					if !n.is_empty() {
						match l.last_mut().filter(|x| x.0 == w.of) {
							Some(x) => x.1.extend(n),
							None => l.push((w.of, n)),
						}
					}
				}
				if !l.is_empty() || mode == "set" {
					self.select(cx, l, mode);
				}
				return;
			}
			Some(Caught::Span(a, b)) => return flat::preview(cx, self.x.frame(self.body, a), self.x.frame(self.body, b)),
			Some(Caught::Busy) => return,
			None => {}
		}
		let (at, start, m) = ui.input(|i| {
			let at = i.pointer.latest_pos().unwrap_or(self.body.center());
			(at, i.pointer.press_origin().unwrap_or(at), i.modifiers)
		});
		let cursor = m.shift && !m.command && (resp.dragged_by(PointerButton::Secondary) || resp.clicked_by(PointerButton::Secondary));
		if ruler.contains(start) && (resp.is_pointer_button_down_on() || resp.clicked() || resp.dragged()) || cursor {
			return timeline::scrub(cx, ui, resp, &self.x, cursor);
		}
		let hot = resp.hover_pos().and_then(|p| self.hit(&cx.s.doc, p));
		if hot.is_some_and(|h| h.3 != Grip::Middle) {
			ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
		}
		let get = |cx: &Cx, h: (DataRef, usize, usize, Grip)| cx.s.doc.anim(h.0).map(|a| a.nla[h.1].strips[h.2].clone()).unwrap_or_default();
		if resp.drag_started_by(PointerButton::Primary) {
			let Some(h) = self.hit(&cx.s.doc, start) else {
				self.band.begin(start);
				return;
			};
			let s = get(cx, h);
			self.at = Some(h.0);
			let path = cx.s.doc.path_of(h.0);
			let plane = Plane { row: ROW, ..Plane::flat(self.x, self.body) };
			if h.3 != Grip::Middle && (h.3 == Grip::End || s.kind == NlaKind::Clip && !s.reversed) {
				let edge = if h.3 == Grip::End { vec![("end", s.end, 1.0)] } else { vec![("start", s.start, 1.0), ("end", s.end, 0.0), ("action_start", s.action_start, 1.0 / s.scale.max(1e-9))] };
				return Flat::start(cx, owner, &plane, start, Begin { edge, ..Begin::new("nla.set_strip", json!({ "path": path, "strips": [s.name] })) }.held());
			}
			if !s.selected {
				self.select(cx, vec![(h.0, vec![s.name])], if m.shift { "add" } else { "set" });
			}
			return Flat::start(cx, owner, &plane, start, Begin::new("nla.move_strips", json!({ "path": path })).held());
		}
		if resp.double_clicked()
			&& let Some(h) = self.hit(&cx.s.doc, at)
		{
			let s = get(cx, h);
			if s.kind == NlaKind::Clip {
				cx.run("nla.tweak", json!({ "path": cx.s.doc.path_of(h.0), "strip": s.name }));
			}
			return;
		}
		if resp.clicked() {
			match self.hit(&cx.s.doc, at) {
				Some(h) => {
					let s = get(cx, h);
					let mode = if !m.shift { "set" } else if s.selected { "remove" } else { "add" };
					self.select(cx, vec![(h.0, vec![s.name])], mode);
				}
				None if !m.shift => {
					if let Some(r) = self.row_at(at) {
						self.at = Some(r.of);
					}
					self.select(cx, Vec::new(), "set");
				}
				None => {}
			}
		}
		if !m.shift && !m.command && !cx.muted {
			cx.area = Some(owner);
			resp.right_menu(|ui| {
				ScrollArea::vertical().max_height(560.0).show(ui, |ui| menus::menu(cx, ui, "NLA/Strip"));
			});
			cx.area = None;
		}
	}
	fn show(&mut self, cx: &mut Cx, ui: &mut Ui) {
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
		cx.planes.push(("nla", Plane { row: ROW, ..Plane::flat(self.x, body) }));
		let mine = flat::update(cx, ui.ctx(), owner, &Plane { row: ROW, ..Plane::flat(self.x, body) });
		self.update(cx);
		if self.framed.is_none() || self.framed == Some(false) && !self.rows.is_empty() {
			self.framed = Some(!self.rows.is_empty());
			self.frame(cx, false);
		}
		let resp = ui.interact(body.union(ruler), ui.scope_id().with("time"), Sense::click_and_drag());
		if !cx.busy() && !self.band.is_circle() {
			self.x.navigate(ui, &resp);
			if resp.dragged_by(PointerButton::Middle) {
				self.scroll -= resp.drag_delta().y;
			}
			let shift = ui.input(|i| i.modifiers.shift);
			if ui.rect_contains_pointer(list) || resp.contains_pointer() && shift {
				let w = ui.input(|i| i.smooth_scroll_delta());
				self.scroll -= w.y + if shift { w.x } else { 0.0 };
			}
		}
		let free = !mine && !cx.busy() && cx.choices.is_none();
		let near = (resp.contains_pointer() || ui.rect_contains_pointer(list)) && !ui.text_edit_focused();
		if free && near {
			self.keys(cx);
		}
		{
			let at = ui.input(|i| i.pointer.latest_pos()).unwrap_or(body.center());
			let path = self.at.map(|a| cx.s.doc.path_of(a));
			let first = self.at.and_then(|a| cx.s.doc.anim(a)).and_then(|a| a.nla.iter().flat_map(|t| &t.strips).filter(|s| s.selected).map(|s| s.start).reduce(f64::min)).unwrap_or(cx.time());
			let scope = |_: &mut Cx, c: &r3d_core::Command| match &path {
				Some(p) if has(c, "path") => json!({ "path": p }),
				_ => json!({}),
			};
			let g = Ground { owner, plane: Plane { row: ROW, ..Plane::flat(self.x, body) }, at, pivot: &|_| [first, 0.0], normalized: false, scope: &scope, own: &|_, _| false };
			flat::asked(cx, &g, &["nla"], free && near && !cx.busy());
		}
		if free {
			self.mouse(cx, ui, &resp, owner, ruler);
		}
		self.update(cx);
		self.paint(cx, ui, ruler);
		self.band.draw(ui, body);
		self.names(cx, ui, list);
		ui.painter().rect_filled(Rect::from_min_max(rect.min, Pos2::new(body.left(), ruler.bottom())), 0.0, theme::HEADER);
		splitter(ui, Rect::from_min_max(Pos2::new(body.left() - 3.0, rect.top()), Pos2::new(body.left() + 3.0, rect.bottom())), &mut self.list);
		scroll_bar(ui, body, &mut self.scroll, self.rows.len() as f32 * ROW + 24.0);
		if self.panel && body.width() > 160.0 {
			self.side(cx, ui, body);
		}
	}
	/// The column on the left.
	fn names(&mut self, cx: &mut Cx, ui: &mut Ui, r: Rect) {
		let p = ui.painter_at(r);
		p.rect_filled(r, 0.0, theme::PANEL);
		let resp = ui.interact(r, ui.scope_id().with("names"), Sense::click());
		let hover = resp.hover_pos();
		let first = (self.scroll / ROW).max(0.0) as usize;
		let mut hit: Option<(Row, u8)> = None;
		for i in first..self.rows.len().min(first + (r.height() / ROW) as usize + 2) {
			let w = self.rows[i];
			let Some(a) = cx.s.doc.anim(w.of) else { continue };
			let b = Rect::from_min_size(Pos2::new(r.left(), r.top() + i as f32 * ROW - self.scroll), Vec2::new(r.width(), ROW));
			let over = hover.is_some_and(|h| b.contains(h));
			if over {
				hit = Some((w, 0));
			}
			let act = self.at == Some(w.of);
			let back = p.add(Shape::Noop);
			let mut right = b.right() - 4.0;
			let mut button = |p: &egui::Painter, k: u8, t: &str, on: bool, tip: &str| {
				let q = Rect::from_min_max(Pos2::new(right - 17.0, b.top()), Pos2::new(right, b.bottom()));
				let hot = over && hover.is_some_and(|h| q.contains(h));
				if hot {
					hit = Some((w, k));
					resp.clone().on_hover_text_at_pointer(tr(tip));
				}
				p.text(q.center(), Align2::CENTER_CENTER, t, FontId::proportional(13.0), if hot { Color32::WHITE } else if on { theme::ACTIVE } else { Color32::from_gray(if over { 150 } else { 96 }) });
				right -= 18.0;
			};
			let (fill, x, t, col) = match w.what {
				What::Block => {
					let k = match w.of.id::<Object>().and_then(|o| cx.s.doc.objects.get(o)) {
						Some(o) => o.data.map_or(icon::CROSSHAIR_SIMPLE, |d| super::outliner::kind_icon(d.kind)),
						None => icon::DATABASE,
					};
					let c = if self.closed.contains(&w.of) { icon::CARET_RIGHT } else { icon::CARET_DOWN };
					(Color32::from_rgb(31, 41, 50), 4.0, format!("{c} {k} {}", cx.s.doc.name_of(w.of).unwrap_or("")), if act { Color32::WHITE } else { theme::TEXT })
				}
				What::Action => {
					let on = cx.s.doc.actions.get(a.action);
					let tweak = a.tweak.is_some();
					if on.is_some() && !tweak {
						button(&p, 1, icon::ARROW_LINE_DOWN, false, "Push Down: make a strip of the action");
						button(&p, 2, icon::SNOWFLAKE, false, "Stash: put it away on a muted track");
					}
					if tweak {
						button(&p, 3, icon::CHECK, true, "Leave Tweak Mode");
					}
					let t = on.map_or(tr("No action").to_string(), |a| a.name.clone());
					(if tweak { Color32::from_rgb(84, 62, 28) } else { theme::TINT }, 16.0, format!("{} {t}", if tweak { icon::PENCIL_SIMPLE } else { icon::PLAY_CIRCLE }), if on.is_some() { theme::TEXT } else { theme::DIM })
				}
				What::Track(t) => {
					let k = &a.nla[t];
					button(&p, 4, if k.locked { icon::LOCK } else { icon::LOCK_OPEN }, k.locked, "Lock");
					button(&p, 5, if k.mute { icon::SQUARE } else { icon::CHECK_SQUARE }, k.mute, "Mute");
					button(&p, 6, icon::STAR, k.solo, "Solo: only tracks with a star play");
					let off = k.mute || a.nla.iter().any(|t| t.solo) && !k.solo;
					(theme::FIELD, 16.0, k.name.clone(), if off { theme::DIM } else { theme::TEXT })
				}
			};
			p.set(back, Shape::rect_filled(b.shrink2(Vec2::new(0.0, 0.5)), 0.0, if over { props::blend(fill, Color32::WHITE, 0.05) } else { fill }));
			let g = p.layout_no_wrap(t, FontId::proportional(12.0), col);
			p.with_clip_rect(Rect::from_min_max(b.min, Pos2::new(right - 2.0, b.bottom())).intersect(r)).galley(Pos2::new(b.left() + x, b.center().y - g.size().y * 0.5), g, col);
		}
		p.vline(r.right(), r.y_range(), Stroke::new(1.0, theme::BG));
		let Some((w, k)) = hit else { return };
		if resp.double_clicked()
			&& let What::Track(t) = w.what
			&& k == 0
		{
			let n = cx.s.doc.anim(w.of).map(|a| a.nla[t].name.clone()).unwrap_or_default();
			cx.ask = Some(crate::cx::Ask { id: "nla.set_track", params: json!({ "path": cx.s.doc.path_of(w.of), "track": n, "name": n }) });
			return;
		}
		if !resp.clicked() {
			return;
		}
		self.at = Some(w.of);
		let path = cx.s.doc.path_of(w.of);
		match (w.what, k) {
			(What::Block, _) => {
				if hover.is_some_and(|h| h.x < r.left() + 18.0) {
					match self.closed.iter().position(|c| *c == w.of) {
						Some(i) => { self.closed.remove(i); }
						None => self.closed.push(w.of),
					}
				} else if let Some(n) = w.of.id::<Object>().and_then(|o| cx.s.doc.objects.get(o)).map(|o| o.name.clone()) {
					cx.run("object.select", json!({ "objects": [n], "action": if ui.input(|i| i.modifiers.shift) { "add" } else { "set" } }));
				}
			}
			(What::Action, 1) => {
				cx.run("action.push_down", json!({ "path": path }));
			}
			(What::Action, 2) => {
				cx.run("action.push_down", json!({ "path": path, "stash": true }));
			}
			(What::Action, 3) => {
				cx.run("nla.tweak", json!({ "path": path, "exit": true }));
			}
			(What::Track(t), 4..=6) => {
				let Some(x) = cx.s.doc.anim(w.of).map(|a| a.nla[t].clone()) else { return };
				let (f, v) = match k { 4 => ("locked", !x.locked), 5 => ("mute", !x.mute), _ => ("solo", !x.solo) };
				cx.run("nla.set_track", json!({ "path": path, "track": x.name, f: v }));
			}
			_ => {}
		}
	}
	fn paint(&mut self, cx: &mut Cx, ui: &Ui, ruler: Rect) {
		let body = self.body;
		let p = ui.painter_at(body);
		p.rect_filled(body, 0.0, theme::WELL);
		let first = (self.scroll / ROW).max(0.0) as usize;
		let seen = first..self.rows.len().min(first + (body.height() / ROW) as usize + 2);
		for i in seen.clone() {
			let k = match self.rows[i].what {
				What::Block => Color32::from_rgb(23, 30, 37),
				What::Action => Color32::from_rgb(17, 34, 32),
				What::Track(_) => theme::PANEL,
			};
			p.rect_filled(Rect::from_min_size(Pos2::new(body.left(), self.y(i) + 0.5), Vec2::new(body.width(), ROW - 1.0)), 0.0, k);
		}
		self.x.ruler(ui, ruler, body, cx.range());
		let d = &cx.s.doc;
		let mut mesh = Mesh::default();
		for i in seen {
			let w = self.rows[i];
			let Some(a) = d.anim(w.of) else { continue };
			match w.what {
				What::Block => {}
				What::Action => {
					let Some(x) = d.actions.get(a.action) else { continue };
					let (slope, shift) = keys::timing(a);
					let l: Vec<Line> = (0..x.curves.len()).map(|index| Line { of: w.of, action: a.action, index, slope, shift }).collect();
					if let Some((s, e)) = x.range() {
						let (s, e) = ((s - shift) / slope, (e - shift) / slope);
						let r = Rect::from_min_max(Pos2::new(self.x.x(body, s.min(e)), self.y(i) + 3.0), Pos2::new(self.x.x(body, e.max(s)), self.y(i) + ROW - 3.0));
						p.rect_filled(r, 3.0, if a.tweak.is_some() { Color32::from_rgb(122, 88, 34) } else { Color32::from_rgb(30, 90, 78) });
					}
					dopesheet::draw(&mut mesh, &dopesheet::columns(d, &l, &self.x, body), self.y(i) + ROW * 0.5, 0.9);
				}
				What::Track(t) => {
					let k = &a.nla[t];
					let off = k.mute || a.nla.iter().any(|t| t.solo) && !k.solo;
					for s in &k.strips {
						let r = self.box_of(i, s);
						if r.right() > body.left() && r.left() < body.right() {
							let tweak = a.tweak.as_ref().is_some_and(|w| w.strip == s.name);
							self.strip(d, &p, r, s, off, tweak);
						}
					}
				}
			}
		}
		p.add(Shape::mesh(mesh));
		if self.rows.is_empty() {
			hint(&p, body, tr("Nothing to mix yet. Animate the object, then push its action down to make a strip of it"));
		} else if let Some(i) = self.rows.iter().rposition(|r| r.what == What::Action).filter(|i| *i + 1 == self.rows.len() && self.rows.len() < 4) {
			let y = self.y(i) + ROW + 14.0;
			if y < body.bottom() - 20.0 {
				hint(&p, Rect::from_min_max(Pos2::new(body.left(), y), Pos2::new(body.right(), y + 26.0)), tr("The arrow beside the action makes a strip of it. Shift+A adds a strip"));
			}
		}
		markers(cx, &p, body, &self.x);
		self.x.playhead(ui, ruler, body, cx.time());
	}
	fn strip(&self, d: &Document, p: &egui::Painter, r: Rect, s: &NlaStrip, off: bool, tweak: bool) {
		let base = match s.kind {
			_ if tweak => Color32::from_rgb(140, 100, 38),
			NlaKind::Clip => Color32::from_rgb(72, 92, 128),
			NlaKind::Transition => Color32::from_rgb(104, 72, 126),
			NlaKind::Meta => Color32::from_rgb(56, 108, 112),
		};
		let mut fill = if s.selected { props::blend(base, theme::ACTIVE, 0.42) } else { base };
		if off || s.mute {
			fill = props::blend(fill, theme::CARD, 0.65);
		}
		p.rect_filled(r, 3.0, fill);
		let x = |f: f64| self.x.x(self.body, f);
		// ---- the ends of repetitions
		if s.kind == NlaKind::Clip && s.repeat > 1.0 {
			let one = (s.end - s.start) / s.repeat;
			if one * self.x.px > 4.0 {
				for n in 1..(s.repeat.ceil() as usize).min(4000) {
					p.vline(x(s.start + one * n as f64), r.y_range(), Stroke::new(1.0, Color32::from_black_alpha(110)));
				}
			}
		}
		// ---- fades
		let shade = Color32::from_black_alpha(80);
		let line = Stroke::new(1.2, Color32::from_white_alpha(150));
		if s.blend_in > 0.0 {
			let q = Pos2::new(x(s.start + s.blend_in), r.top());
			p.add(Shape::convex_polygon(vec![r.left_top(), q, r.left_bottom()], shade, Stroke::NONE));
			p.line_segment([r.left_bottom(), q], line);
		}
		if s.blend_out > 0.0 {
			let q = Pos2::new(x(s.end - s.blend_out), r.top());
			p.add(Shape::convex_polygon(vec![q, r.right_top(), r.right_bottom()], shade, Stroke::NONE));
			p.line_segment([q, r.right_bottom()], line);
		}
		p.rect_stroke(r, 3.0, if s.selected { Stroke::new(1.4, theme::ACTIVE) } else { Stroke::new(1.0, theme::BG) }, StrokeKind::Inside);
		let mut t = s.name.clone();
		if s.kind == NlaKind::Clip {
			if s.reversed {
				t = format!("{} {t}", icon::ARROW_LEFT);
			}
			if (s.repeat - 1.0).abs() > 1e-6 {
				t += &format!("  x{}", props::number(s.repeat));
			}
			if d.actions.get(s.action).is_none() {
				t = format!("{} {t}", icon::WARNING);
			}
		}
		if s.influence < 1.0 {
			t += &format!("  {:.0}%", s.influence * 100.0);
		}
		let c = r.shrink2(Vec2::new(5.0, 0.0)).intersect(self.body);
		if c.width() > 12.0 {
			p.with_clip_rect(c).text(c.left_center(), Align2::LEFT_CENTER, t, FontId::proportional(11.5), if off || s.mute { theme::DIM } else { Color32::WHITE });
		}
	}
	fn side(&mut self, cx: &mut Cx, ui: &mut Ui, body: Rect) {
		let w = 240.0f32.min(body.width() * 0.6);
		let r = Rect::from_min_max(Pos2::new(body.right() - w, body.top()), body.max);
		egui::Area::new(ui.scope_id().with("side")).fixed_pos(r.min).constrain_to(r).show(ui.ctx(), |ui| {
			crate::widgets::shelf().show(ui, |ui| {
				ui.set_width(w - 12.0);
				ui.set_height(r.height() - 10.0);
				ScrollArea::vertical().id_salt("side").show(ui, |ui| {
					ui.set_width(w - 22.0);
					let s = self.at.and_then(|of| Some((of, cx.s.doc.anim(of)?.nla.iter().flat_map(|t| &t.strips).find(|s| s.selected)?.clone())));
					match s {
						Some((of, s)) => strip_fields(cx, ui, of, &s),
						None => {
							ui.label(RichText::new(tr("Select a strip to see its settings")).color(theme::DIM));
						}
					}
				});
			});
		});
	}
}
/// Everything that can be set about a strip.
pub fn strip_fields(cx: &mut Cx, ui: &mut Ui, of: DataRef, s: &NlaStrip) {
	let me = json!({ "path": cx.s.doc.path_of(of), "strips": [s.name] });
	let with = |k: &str, v: Json| {
		let mut p = me.clone();
		p[k] = v;
		p
	};
	let title = tr("Change Strip");
	let num = |cx: &mut Cx, ui: &mut Ui, t: &str, k: &str, v: f64, n: Num| {
		let mut x = v;
		if labelled(ui, tr(t), |ui, w| n.show(ui, &mut x, w)).0.changed() {
			cx.live(title, "nla.set_strip", with(k, json!(x)));
		}
	};
	props::panel(ui, "Active Strip", true, |ui| {
		let mut n = s.name.clone();
		if labelled(ui, tr("Name"), |ui, w| edit_text(ui, "name", &mut n, w)).0 && !n.is_empty() {
			cx.run("nla.set_strip", with("name", json!(n)));
		}
		num(cx, ui, "Start", "start", s.start, Num::default());
		num(cx, ui, "End", "end", s.end, Num::default());
		let choose = |cx: &mut Cx, ui: &mut Ui, t: &str, k: &str, now: &str, l: &[&str]| {
			let o: Vec<(String, String)> = l.iter().map(|x| (x.to_string(), props::nice(x))).collect();
			if let Some(v) = labelled(ui, tr(t), |ui, w| props::choice(ui, k, now, &o, w)).0.1 {
				cx.run("nla.set_strip", with(k, json!(v)));
			}
		};
		choose(cx, ui, "Blending", "blend", s.blend.as_str(), &["replace", "combine", "add", "subtract", "multiply"]);
		choose(cx, ui, "Extrapolation", "extend", s.extend.as_str(), &["hold", "hold_forward", "nothing"]);
		num(cx, ui, "Influence", "influence", s.influence as f64, Num { min: Some(0.0), max: Some(1.0), ..Default::default() });
		num(cx, ui, "Blend In", "blend_in", s.blend_in, Num { min: Some(0.0), ..Default::default() });
		num(cx, ui, "Blend Out", "blend_out", s.blend_out, Num { min: Some(0.0), ..Default::default() });
		ui.horizontal_wrapped(|ui| {
			if ui.button(tr("Auto Blend")).on_hover_text(tr("Fade over the part that overlaps strips on other tracks")).clicked() {
				cx.run("nla.set_strip", with("auto_blend", json!(true)));
			}
			let (mut a, mut b) = (s.mute, s.reversed);
			if crate::widgets::check(ui, &mut a, tr("Mute")).changed() {
				cx.run("nla.set_strip", with("mute", json!(a)));
			}
			if s.kind == NlaKind::Clip && crate::widgets::check(ui, &mut b, tr("Reversed")).changed() {
				cx.run("nla.set_strip", with("reversed", json!(b)));
			}
		});
	});
	if s.kind != NlaKind::Clip {
		return;
	}
	props::panel(ui, "Action Clip", true, |ui| {
		let v = if cx.s.doc.actions.get(s.action).is_some() { r3d_core::Value::Ref(s.action.into()) } else { r3d_core::Value::None };
		if let Some(r3d_core::Value::Str(n)) = labelled(ui, tr("Action"), |ui, w| props::reference(cx, ui, "action", r3d_core::DataKind::Action, &v, w)).0.1 {
			cx.run("nla.set_strip", with("action", json!(n)));
		}
		num(cx, ui, "First Frame", "action_start", s.action_start, Num::default());
		num(cx, ui, "Last Frame", "action_end", s.action_end, Num::default());
		num(cx, ui, "Scale", "scale", s.scale, Num { min: Some(1e-3), ..Default::default() });
		num(cx, ui, "Repeat", "repeat", s.repeat, Num { min: Some(0.1), ..Default::default() });
	});
}

impl Editor for NlaEditor {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		let owner = ui.scope_id().with("sheet");
		header(ui, |ui| {
			menu_bar(cx, ui, owner, &[("NLA/Select", "Select"), ("Marker", "Marker"), ("NLA/Track", "Track"), ("NLA/Strip", "Strip")]);
			let tweak = self.at.and_then(|a| cx.s.doc.anim(a)).is_some_and(|a| a.tweak.is_some());
			ui.separator();
			let mut only = !self.all;
			if toggle(ui, &mut only, icon::CURSOR, "Only what is selected") {
				self.all = !only;
			}
			let mut on = cx.prefs.snap_frames;
			if toggle(ui, &mut on, icon::MAGNET, "Snap to whole frames (hold Ctrl to invert)") {
				cx.prefs.snap_frames = on;
			}
			let mut t = tweak;
			if let Some(a) = self.at
				&& toggle(ui, &mut t, icon::PENCIL_SIMPLE, "Tweak Mode: edit the action of the selected strip (Tab)")
			{
				cx.run("nla.tweak", json!({ "path": cx.s.doc.path_of(a) }));
			}
			toggle(ui, &mut self.panel, icon::SIDEBAR, "Sidebar");
			if tweak {
				ui.colored_label(theme::WARN, tr("Tweak mode: keys go into the action of the strip"));
			}
		});
		self.show(cx, ui);
	}
	fn save(&self) -> Json {
		json!({ "list": self.list, "all": self.all, "panel": self.panel })
	}
	fn load(&mut self, j: &Json) {
		self.list = j["list"].as_f64().map_or(self.list, |v| v as f32);
		self.all = j["all"].as_bool().unwrap_or(false);
		self.panel = j["panel"].as_bool().unwrap_or(false);
	}
}
