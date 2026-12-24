//! What lies over drawings: outlines, points, frames, marks of the tools; and drawings on the screen over the 3D view.
use super::work::{self, HANDLES, Kind, What, away};
use super::*;
use crate::editors::view3d;
use crate::i18n::tr;
use crate::pick;
use crate::theme;
use egui::{Align2, Color32, CursorIcon, FontId, Painter, Response, Shape, Stroke as Line, StrokeKind, Ui};
use glam::Mat3;
use r3d_core::{DataKind, Mode};
use r3d_render::view::View;
use std::hash::{Hash, Hasher};

pub fn register() {
	for m in [Mode::Draw, Mode::Edit] {
		view3d::register_hook(m, hook);
		pick::register_points(m, DataKind::Drawing, points);
	}
	view3d::register_front(front);
}
/// Selected points in the world, for the tools of the 3D view.
fn points(cx: &Cx, s: &EvalScene) -> Option<Vec<(Vec3, Mat3)>> {
	let (o, d) = active(cx)?;
	let d = cx.s.doc.drawings.get(d)?;
	let w = s.world.matrix(o);
	let c = Ctx { object: o, world: Some(&s.world), ..Ctx::new(&s.doc, d, s.time) };
	let mut out = Vec::new();
	for l in d.layers.iter().filter(|l| !l.group && !l.locked && eval::shows(d, l)) {
		let Some((f, _)) = eval::drawing_at(l, s.time) else { continue };
		let m = w * eval::layer_matrix(&c, l);
		let r = r3d_core::decompose(m).1;
		for k in l.frames[f].strokes.iter().filter(|k| k.selected) {
			if k.kind.is_empty() {
				let some = k.point_selected.len() == k.points.len();
				out.extend(k.points.iter().enumerate().filter(|p| !some || k.point_selected[p.0] != 0).map(|p| (m.transform_point3(*p.1), r)));
			} else if let Some((a, b)) = geo::tight(&c2::settled(k)) {
				out.push((m.transform_point3((a + b) * 0.5), r));
			}
		}
	}
	Some(out)
}
fn hook(cx: &mut Cx, ui: &mut Ui, resp: &Response, vp: &Vp, v: &View) -> bool {
	if active(cx).is_none() {
		return false;
	}
	let Some(pg) = page(cx, vp) else {
		if resp.contains_pointer() {
			cx.hint = tr("This drawing lies on the screen: look through the camera (Numpad 0), or draw in the 2D canvas").into();
		}
		return false;
	};
	cx.sketch.pages.push(pg);
	work::run(cx, ui, resp, &pg, Some(v))
}
fn front(cx: &mut Cx, ui: &mut Ui, resp: &Response, vp: &Vp, _: &EvalScene) {
	if !matches!(cx.s.mode, Mode::Draw | Mode::Edit) || active(cx).is_none() {
		return;
	}
	let Some(pg) = page(cx, vp) else { return };
	let p = ui.painter_at(vp.rect);
	overlay(cx, ui, resp, &p, &pg);
}
/// Outlines and marks over a page, and the pointer.
pub fn overlay(cx: &mut Cx, ui: &mut Ui, resp: &Response, p: &Painter, pg: &Page) {
	let mut st = std::mem::take(&mut cx.sketch);
	st.overlay(cx, ui, resp, p, pg);
	cx.sketch = st;
}
fn hash(f: impl FnOnce(&mut rustc_hash::FxHasher)) -> u64 {
	let mut h = rustc_hash::FxHasher::default();
	f(&mut h);
	h.finish()
}
pub fn rect_bits(r: Rect, h: &mut impl Hasher) {
	[r.min.x, r.min.y, r.max.x, r.max.y].iter().for_each(|v| v.to_bits().hash(h));
}

/// Drawings that lie on the screen, over what the camera sees. `f` is the frame of its picture.
pub fn screen(cx: &mut Cx, ui: &Ui, view: u64, f: Rect, rect: Rect) {
	let s = cx.placed();
	if !r3d_2d::has_screen(&s.doc, false) {
		cx.sketch.papers.remove(&view);
		return;
	}
	let r = f.intersect(rect);
	if !r.is_positive() {
		return;
	}
	let ppp = ui.ctx().pixels_per_point();
	let key = hash(|h| {
		s.doc.stamp().hash(h);
		s.time.to_bits().hash(h);
		rect_bits(r, h);
		rect_bits(f, h);
		ppp.to_bits().hash(h);
	});
	let d = (r.center() - f.center()) / f.height();
	let (w, h) = ((r.width() * ppp).round().max(1.0) as usize, (r.height() * ppp).round().max(1.0) as usize);
	let k = r3d_2d::Canvas::new(w, h, Vec2::new(d.x, -d.y), f.height() * ppp);
	// only for the picture of a moment ago while the next one is made
	let flat = Some(Flat { mid: f.center(), center: Vec2::ZERO, scale: f.height(), turn: 0.0, mirror: false });
	let now = cx.patient;
	let mut paper = cx.sketch.papers.remove(&view).unwrap_or_default();
	paper.update(ui.ctx(), "screen drawings", key, flat, r, now, move || r3d_2d::paint_screen(&s.doc, &s.world, s.time, &k, false));
	paper.draw(&ui.painter_at(rect), flat, r);
	cx.sketch.papers.insert(view, paper);
}

const LIGHT: Color32 = Color32::from_rgb(120, 180, 255);
const PIN: Color32 = Color32::from_rgb(255, 214, 64);

fn square(p: &Painter, at: Pos2, r: f32, fill: Color32) {
	p.rect(Rect::from_center_size(at, V2::splat(2.0 * r)), 0.0, fill, Line::new(1.0, theme::WELL), StrokeKind::Outside);
}
fn dashed(p: &Painter, l: &[Pos2], c: Color32) {
	p.extend(Shape::dashed_line(l, Line::new(1.0, c), 5.0, 4.0));
}

impl State {
	fn overlay(&mut self, cx: &mut Cx, ui: &mut Ui, resp: &Response, p: &Painter, pg: &Page) {
		self.shown.update(cx, pg);
		let tool = cx.prefs.draw.tool.clone();
		self.ghost(cx, ui, p, pg);
		let mine = self.page == pg.id;
		let typing = self.typing.is_some();
		// ---- the selection
		let quiet = matches!(tool.as_str(), "pen" | "erase" | "fill" | "drop");
		if !quiet {
			let line = Line::new(1.3, theme::SELECT);
			let n: usize = self.shown.strokes.iter().flat_map(|s| &s.lines).map(|l| l.0.len()).sum();
			if n < 120_000 {
				for (l, closed) in self.shown.strokes.iter().flat_map(|s| &s.lines) {
					let q: Vec<Pos2> = l.iter().filter_map(|q| pg.to(*q)).collect();
					if q.len() > 1 {
						p.add(if *closed && q.len() == l.len() { Shape::closed_line(q, line) } else { Shape::line(q, line) });
					} else if let Some(q) = q.first() {
						square(p, *q, 2.0, theme::SELECT);
					}
				}
			}
		}
		if matches!(tool.as_str(), "points" | "path") {
			self.dots(p, pg);
		}
		if tool == "select" && !typing && self.path.is_none() {
			self.frame(p, pg);
		}
		if tool == "rig" {
			self.rig(cx, p, pg);
		}
		if self.typed(cx).is_some_and(|_| mine) {
			self.caret(cx, ui, p, pg);
		}
		if mine {
			self.pen_path(ui, p, pg);
			self.marks(cx, ui, p, pg);
			if self.label.is_some() {
				self.words(cx, ui, pg);
			}
			if resp.contains_pointer() && self.work.is_none() && !typing {
				self.cursor(cx, ui, p, pg);
			}
		}
	}
	/// The stroke that is being drawn, as it will look.
	fn ghost(&mut self, cx: &mut Cx, ui: &Ui, p: &Painter, pg: &Page) {
		let Some(Work { page, kind: Kind::Pen(pen), .. }) = &self.work else {
			// it stays until the picture of the drawing has it too
			if self.page == pg.id && !self.ghost.empty() {
				if self.late { self.ghost.there(p) } else { self.ghost.clear() }
			}
			return;
		};
		let Some(k) = pen.stroke.clone().filter(|_| *page == pg.id) else { return };
		let s = cx.placed();
		let (li, m) = (pen.layer(), layer_matrix(&s, pg, pen.layer()));
		let r = rect_of(pen.points.iter().filter_map(|q| pg.to(m.transform_point3(*q))));
		if !r.is_finite() {
			return;
		}
		let at = m.transform_point3(pen.points[pen.points.len() - 1]).truncate();
		let r = r.expand(k.width * geo::plane_scale(&m) / pg.px(at).max(1e-9) + 6.0).intersect(pg.rect);
		// on whole pixels, or the line would tremble
		let f = |v: f32| (v * pg.ppp).round() / pg.ppp;
		let r = Rect::from_min_max(Pos2::new(f(r.min.x), f(r.min.y)), Pos2::new(f(r.max.x), f(r.max.y)));
		if r.width() * pg.ppp < 1.0 || r.height() * pg.ppp < 1.0 {
			return;
		}
		let key = hash(|h| {
			pen.points.len().hash(h);
			pen.points.iter().rev().take(2).flat_map(|p| p.to_array()).for_each(|v| v.to_bits().hash(h));
			pen.press.last().map(|v| v.to_bits()).hash(h);
			s.doc.stamp().hash(h);
			rect_bits(r, h);
		});
		let (view, m) = pg.window(r);
		let (id, o, now) = (pg.drawing, pg.object, cx.patient);
		self.ghost.update(ui.ctx(), "pen", key, None, r, now, move || match s.doc.drawings.get(id) {
			Some(d) => r3d_2d::paint_stroke(&s.doc, d, o, li, k, s.time, &view, m),
			None => r3d_2d::Picture::new(1, 1),
		});
		self.ghost.there(p);
	}
	fn dots(&self, p: &Painter, pg: &Page) {
		let thin = Line::new(1.0, Color32::from_white_alpha(170));
		let n: usize = self.shown.strokes.iter().map(|s| s.dots.len()).sum();
		for s in &self.shown.strokes {
			for d in &s.dots {
				let Some(q) = pg.to(d.p).filter(|q| pg.rect.expand(8.0).contains(*q)) else { continue };
				if d.sel && s.curved && n < 4000 {
					for h in [d.l, d.r].into_iter().filter(|h| *h != d.p).filter_map(|h| pg.to(h)) {
						p.line_segment([q, h], thin);
						p.circle(h, 3.2, Color32::WHITE, Line::new(1.0, theme::SELECT));
					}
				}
				if n < 20_000 {
					square(p, q, if n > 1500 { 1.5 } else { 2.8 }, if d.sel { theme::SELECT } else { theme::TEXT });
				}
			}
		}
	}
	fn frame(&self, p: &Painter, pg: &Page) {
		let Some(f) = self.shown.frame else { return };
		let q = f.corners().map(|c| pg.to2(c));
		p.add(Shape::closed_line(q.to_vec(), Line::new(1.0, LIGHT)));
		let (w, h) = (q[0].distance(q[1]), q[0].distance(q[3]));
		if w.max(h) < 6.0 {
			return;
		}
		for (u, v) in HANDLES {
			if (u == 0.5 && w < 24.0) || (v == 0.5 && h < 24.0) || (w < 6.0 && u != 0.5) || (h < 6.0 && v != 0.5) {
				continue;
			}
			p.rect(Rect::from_center_size(pg.to2(f.at(u, v)), V2::splat(7.0)), 1.0, Color32::WHITE, Line::new(1.0, theme::ACCENT), StrokeKind::Middle);
		}
	}
	fn rig(&self, cx: &Cx, p: &Painter, pg: &Page) {
		let at = cx.ctx.input(|i| i.pointer.latest_pos()).unwrap_or_default();
		let hot = self.work.is_none().then(|| self.bone(pg, at)).flatten();
		for (i, b) in self.shown.bones.iter().enumerate() {
			let (a, z) = (pg.to2(b.head), pg.to2(b.tail));
			let d = z - a;
			let n = V2::new(-d.y, d.x) * 0.1;
			let c = if hot == Some(i) || matches!(&self.work, Some(Work { kind: Kind::Bone { name, .. }, .. }) if *name == b.name) { theme::ACTIVE } else { Color32::from_rgb(130, 200, 255) };
			p.add(Shape::convex_polygon(vec![a, a + d * 0.2 + n, z, a + d * 0.2 - n], c.gamma_multiply(0.35), Line::new(1.3, c)));
			p.circle(a, 4.0, c.gamma_multiply(0.7), Line::new(1.0, theme::WELL));
		}
		if self.shown.cage {
			self.cage(cx, p, pg);
		}
		let hot = self.work.is_none().then(|| self.pin(pg, at)).flatten();
		for (i, q) in self.shown.pins.iter().enumerate() {
			let q = pg.to2(*q);
			let on = hot == Some(i) || matches!(self.work, Some(Work { kind: Kind::Pin(k), .. }) if k == i);
			p.circle(q, if on { 6.5 } else { 5.0 }, if on { theme::SELECT } else { PIN }, Line::new(1.3, theme::WELL));
			p.circle_filled(q, 1.6, theme::WELL);
		}
	}
	/// Lines between the neighbouring corners of a cage.
	fn cage(&self, cx: &Cx, p: &Painter, pg: &Page) {
		let Some(d) = cx.s.doc.drawings.get(pg.drawing) else { return };
		let k = d.layer(&d.active_layer).and_then(|l| l.modifiers.iter().rfind(|k| k.kind == "draw_cage"));
		let n = |s: &str| k.and_then(|k| k.params.get(s)).and_then(Value::as_i64).unwrap_or(0).max(1) as usize + 1;
		let l: Vec<Pos2> = self.shown.pins.iter().map(|q| pg.to2(*q)).collect();
		let (nx, ny) = (n("columns"), n("rows"));
		if nx * ny != l.len() {
			return;
		}
		let line = Line::new(1.0, PIN.gamma_multiply(0.8));
		for y in 0..ny {
			for x in 0..nx {
				let i = y * nx + x;
				if x + 1 < nx {
					p.line_segment([l[i], l[i + 1]], line);
				}
				if y + 1 < ny {
					p.line_segment([l[i], l[i + nx]], line);
				}
			}
		}
	}
	/// The line made of clicks, with the piece the next click would add.
	fn pen_path(&self, ui: &Ui, p: &Painter, pg: &Page) {
		let Some(k) = self.path.as_ref().filter(|k| k.page == pg.id) else { return };
		let to = |q: Vec2| pg.to(k.m.transform_point3(q.extend(0.0))).unwrap_or(Pos2::new(-1e5, -1e5));
		let line = Line::new(1.6, theme::SELECT);
		let bow = |a: &[Vec2; 3], b: &[Vec2; 3], s: Line| {
			let l = [to(a[0]), to(a[2]), to(b[1]), to(b[0])];
			p.add(Shape::CubicBezier(egui::epaint::CubicBezierShape::from_points_stroke(l, false, Color32::TRANSPARENT, s)));
		};
		for w in k.knots.windows(2) {
			bow(&w[0], &w[1], line);
		}
		let (Some(last), Some(first)) = (k.knots.last(), k.knots.first()) else { return };
		if k.closed {
			bow(last, first, line);
		} else if let Some(q) = ui.input(|i| i.pointer.latest_pos()).filter(|_| !ui.input(|i| i.pointer.primary_down())).and_then(|q| pg.on(q, &k.m)) {
			bow(last, &[q; 3], Line::new(1.0, theme::SELECT.gamma_multiply(0.6)));
		}
		let thin = Line::new(1.0, Color32::from_white_alpha(170));
		for (i, x) in k.knots.iter().enumerate() {
			if i + 1 == k.knots.len() || k.closed && i == 0 {
				for h in [x[1], x[2]].into_iter().filter(|h| *h != x[0]) {
					p.line_segment([to(x[0]), to(h)], thin);
					p.circle(to(h), 3.2, Color32::WHITE, Line::new(1.0, theme::SELECT));
				}
			}
			square(p, to(x[0]), 3.0, if i == 0 { LIGHT } else { Color32::WHITE });
		}
	}
	/// What the running tool shows of itself.
	fn marks(&self, cx: &Cx, ui: &Ui, p: &Painter, pg: &Page) {
		let Some(w) = &self.work else { return };
		let at = ui.input(|i| i.pointer.latest_pos()).unwrap_or_default();
		let white = Line::new(1.0, Color32::from_white_alpha(200));
		for (k, v) in &w.marks {
			let e = 1e4 * pg.px(Vec2::ZERO);
			let (a, b) = if *k == 0 { (Vec2::new(*v, -e), Vec2::new(*v, e)) } else { (Vec2::new(-e, *v), Vec2::new(e, *v)) };
			if let (Some(a), Some(b)) = (pg.to(a.extend(0.0)), pg.to(b.extend(0.0))) {
				dashed(&p.with_clip_rect(pg.rect), &clip(a, b, pg.rect), LIGHT);
			}
		}
		match &w.kind {
			Kind::Box(None) => {
				p.hline(pg.rect.x_range(), at.y, Line::new(1.0, Color32::from_white_alpha(90)));
				p.vline(at.x, pg.rect.y_range(), Line::new(1.0, Color32::from_white_alpha(90)));
			}
			Kind::Box(Some(a)) => {
				p.rect(Rect::from_two_pos(*a, at), 0.0, Color32::from_white_alpha(14), white, StrokeKind::Inside);
			}
			Kind::Lasso(l) => {
				p.add(Shape::closed_line(l.clone(), white));
			}
			Kind::Knife(l) => {
				let l = if ui.input(|i| i.modifiers.shift) && l.len() > 2 { vec![l[0], l[l.len() - 1]] } else { l.clone() };
				p.add(Shape::line(l, Line::new(1.5, theme::ERROR)));
			}
			Kind::Rub { .. } => {
				p.circle_stroke(at, cx.prefs.draw.eraser_size, white);
			}
			Kind::Pen(_) => ui.ctx().set_cursor_icon(CursorIcon::Crosshair),
			Kind::Words(a) => {
				p.rect_stroke(Rect::from_two_pos(pg.to2(*a), at), 0.0, Line::new(1.0, LIGHT), StrokeKind::Inside);
			}
			Kind::Label { second, .. } => {
				let a = ui.input(|i| i.pointer.press_origin()).unwrap_or(at);
				p.line_segment([a, at], Line::new(1.5, theme::SELECT));
				p.circle(a, 4.0, theme::SELECT, Line::new(1.0, Color32::WHITE));
				if *second {
					p.circle(at, 4.0, theme::SELECT, Line::new(1.0, Color32::WHITE));
				} else {
					p.rect(Rect::from_center_size(at, V2::new(84.0, 22.0)), 4.0, Color32::from_black_alpha(120), Line::new(1.0, theme::SELECT), StrokeKind::Inside);
				}
			}
			Kind::Grab(g) => {
				ui.ctx().set_cursor_icon(icon(g.what, &self.shown.frame, pg));
				if g.what == What::Turn {
					dashed(p, &[pg.to2(self.shown.frame.map_or(Vec2::ZERO, |f| f.mid())), at], Color32::from_white_alpha(150));
				}
			}
			Kind::Drive { center, .. } => dashed(p, &[pg.to2(*center), at], Color32::from_white_alpha(150)),
			Kind::Bone { head, .. } => dashed(p, &[pg.to2(*head), at], Color32::from_white_alpha(150)),
			Kind::Dial { what, center, .. } => {
				let t = &cx.prefs.draw.tool;
				let v = work::dial(cx, pg, what, t);
				let r = if *what == "size" { v } else { v * 100.0 };
				if *what != "size" {
					p.circle_stroke(*center, 100.0, Line::new(1.0, Color32::from_white_alpha(70)));
				}
				p.circle(*center, r, Color32::from_white_alpha(14), white);
				let s = if *what == "size" { format!("{r:.0}") } else { format!("{v:.2}") };
				p.text(*center, Align2::CENTER_CENTER, s, FontId::proportional(13.0), Color32::WHITE);
			}
			Kind::Drop => {
				let st = &cx.prefs.draw;
				let c = if ui.input(|i| i.modifiers.shift) || st.tool == "fill" { st.fill } else { st.line };
				p.circle(at + V2::new(18.0, -18.0), 11.0, shown(c), Line::new(1.5, Color32::WHITE));
			}
			Kind::Guide(k, _) => {
				let l = if *k == 0 { [Vec2::new(0.0, -1.0), Vec2::new(0.0, 1.0)] } else { [Vec2::new(-1.0, 0.0), Vec2::new(1.0, 0.0)] };
				if let Some(q) = pg.from(at) {
					let e = 1e4 * pg.px(Vec2::ZERO);
					p.line_segment([pg.to2(q + l[0] * e), pg.to2(q + l[1] * e)], Line::new(1.0, GUIDE));
				}
			}
			_ => {}
		}
	}
	/// The typing mark and the letters it has run over.
	fn caret(&mut self, cx: &mut Cx, ui: &Ui, p: &Painter, pg: &Page) {
		let s = cx.placed();
		let (Some((li, k)), Some(t)) = (self.typed(cx), self.typing.as_ref()) else { return };
		let m = layer_matrix(&s, pg, li) * eval::placement(k);
		let to = |x: f32, y: f32| pg.to(m.transform_point3(Vec3::new(x, y, 0.0)));
		let now = ui.input(|i| i.time);
		let mark = |a: Option<Pos2>, b: Option<Pos2>| {
			if let (Some(a), Some(b), true) = (a, b, ((now - t.since) * 1.9) as i64 % 2 == 0) {
				p.line_segment([a, b], Line::new(3.0, Color32::from_black_alpha(130)));
				p.line_segment([a, b], Line::new(1.5, Color32::WHITE));
			}
		};
		let Some(b) = r3d_2d::text::block(&s.doc, &k.params, s.time, s.doc.active_scene().fps) else {
			let h = k.params.get("size").map_or(0.5, Value::f32);
			return mark(to(0.0, -0.25 * h), to(0.0, 0.8 * h));
		};
		let (a, z) = (t.caret.min(t.anchor), t.caret.max(t.anchor));
		for e in b.layout.stops.iter().skip(a).take(z - a) {
			let r = &b.layout.rows[e.2 as usize];
			if let [Some(a), Some(b), Some(c), Some(d)] = [to(e.0, r.top), to(e.1, r.top), to(e.1, r.bottom), to(e.0, r.bottom)] {
				p.add(Shape::convex_polygon(vec![a, b, c, d], theme::ACCENT.gamma_multiply(0.55), Line::NONE));
			}
		}
		let (lo, hi) = (b.layout.lo, b.layout.hi);
		if let [Some(a), Some(b), Some(c), Some(d)] = [to(lo.x, lo.y), to(hi.x, lo.y), to(hi.x, hi.y), to(lo.x, hi.y)] {
			dashed(p, &[a, b, c, d, a], LIGHT);
		}
		let (x, top, bottom) = r3d_2d::text::caret(&b, t.caret);
		mark(to(x, bottom), to(x, top));
		// where the window of an input method belongs
		if let (Some(a), Some(z)) = (to(x, top), to(x, bottom)) {
			let r = Rect::from_two_pos(a, z);
			ui.output_mut(|o| o.ime = Some(egui::output::IMEOutput { purpose: Default::default(), rect: r, cursor_rect: r, should_interrupt_composition: false }));
		}
	}
	/// A small field for the words of a label.
	fn words(&mut self, cx: &mut Cx, ui: &Ui, pg: &Page) {
		let Some(l) = &mut self.label else { return };
		let Some(li) = cx.s.doc.drawings.get(pg.drawing).and_then(|d| d.layer_index(&l.layer)) else {
			self.label = None;
			return;
		};
		let own = |s: &&Sel| s.layer == li && s.index == l.index;
		let at = self.shown.strokes.iter().find(own).map(|s| rect_of(s.lines.iter().flat_map(|l| &l.0).filter_map(|q| pg.to(*q)))).filter(|r| r.is_finite());
		let at = at.map_or_else(|| ui.input(|i| i.pointer.latest_pos()).unwrap_or(pg.rect.center()), |r| r.center());
		let (mut done, mut stop) = (false, false);
		egui::Area::new(egui::Id::unique("label words")).order(egui::Order::Foreground).fixed_pos(at).pivot(Align2::CENTER_CENTER).constrain_to(pg.rect).show(ui.ctx(), |ui| {
			egui::Frame::popup(ui.style()).show(ui, |ui| {
				let r = ui.add(egui::TextEdit::multiline(&mut l.text).desired_rows(1).desired_width(190.0).return_key(egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::Enter)));
				if std::mem::take(&mut l.fresh) {
					r.request_focus();
					// typing replaces the words that stand there
					let mut s = egui::text_edit::TextEditState::load(ui.ctx(), r.id).unwrap_or_default();
					s.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), egui::text::CCursor::new(l.text.chars().count()))));
					s.store(ui.ctx(), r.id);
				} else {
					stop = ui.input(|i| i.key_pressed(egui::Key::Escape));
					done = r.lost_focus() || ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift);
				}
			});
		});
		if done || stop {
			let l = self.label.take().unwrap();
			ui.ctx().memory_mut(|m| m.stop_text_input());
			if !stop {
				cx.run("shape.set", json!({ "layer": l.layer, "strokes": [l.index], "params": { "text": l.text.trim_end() } }));
			}
		}
	}
	fn cursor(&self, cx: &mut Cx, ui: &Ui, p: &Painter, pg: &Page) {
		let (Some(at), m) = ui.input(|i| (i.pointer.latest_pos(), i.modifiers)) else { return };
		let c = ui.ctx();
		let mut t = cx.prefs.draw.tool.clone();
		if t == "pen" && m.command {
			t = "erase".into();
		}
		if matches!(t.as_str(), "pen" | "fill") && m.alt {
			t = "drop".into();
		}
		let ring = |r: f32, col: Color32| {
			p.circle_stroke(at, r + 1.0, Line::new(1.0, Color32::from_black_alpha(120)));
			p.circle_stroke(at, r, Line::new(1.0, col));
		};
		match t.as_str() {
			"pen" => {
				let r = work::dial(cx, pg, "size", "pen");
				if r > 1.5 {
					ring(r, Color32::from_white_alpha(220));
				}
				c.set_cursor_icon(CursorIcon::Crosshair);
			}
			"erase" => {
				ring(cx.prefs.draw.eraser_size, Color32::from_white_alpha(230));
				c.set_cursor_icon(CursorIcon::Crosshair);
			}
			"select" => {
				if let Some(w) = self.part(pg, at) {
					c.set_cursor_icon(icon(w, &self.shown.frame, pg));
				}
			}
			"points" => {
				let hot = self.dot(pg, at).is_some();
				let on = !hot && self.shown.strokes.iter().any(|s| s.kind.is_empty() && s.lines.iter().any(|(l, k)| { let l: Vec<Pos2> = l.iter().filter_map(|q| pg.to(*q)).collect(); away(&l, *k, at).0 < 8.0 }));
				if hot {
					c.set_cursor_icon(CursorIcon::PointingHand);
				} else if on && m.command {
					p.circle(at, 3.5, theme::SELECT, Line::new(1.0, Color32::WHITE));
					c.set_cursor_icon(CursorIcon::Copy);
				}
			}
			"text" => c.set_cursor_icon(CursorIcon::Text),
			"rig" => {
				if self.pin(pg, at).is_some() || self.bone(pg, at).is_some() {
					c.set_cursor_icon(CursorIcon::Grab);
				}
			}
			"drop" => {
				p.circle(at + V2::new(18.0, -18.0), 9.0, shown(if m.shift { cx.prefs.draw.fill } else { cx.prefs.draw.line }), Line::new(1.5, Color32::WHITE));
				c.set_cursor_icon(CursorIcon::Crosshair);
			}
			_ => c.set_cursor_icon(CursorIcon::Crosshair),
		}
	}
}
pub const GUIDE: Color32 = Color32::from_rgb(70, 200, 220);
/// A colour in linear light on the screen.
pub fn shown(c: [f32; 4]) -> Color32 {
	egui::Rgba::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]).into()
}
/// Pointer for a part of the frame, by the direction in which it pulls.
fn icon(w: What, f: &Option<Frame>, pg: &Page) -> CursorIcon {
	match w {
		What::Move => CursorIcon::Move,
		What::Turn => CursorIcon::Alias,
		What::Size => CursorIcon::ResizeNwSe,
		What::Scale(u, v) => {
			let Some(f) = f else { return CursorIcon::Default };
			let d = pg.to2(f.at(u, v)) - pg.to2(f.mid());
			let k = ((d.y.atan2(d.x) / (std::f32::consts::PI / 4.0)).round() as i32).rem_euclid(4);
			[CursorIcon::ResizeHorizontal, CursorIcon::ResizeNwSe, CursorIcon::ResizeVertical, CursorIcon::ResizeNeSw][k as usize]
		}
	}
}
/// The part of a long line inside a rectangle: dashes outside cost time.
pub fn clip(a: Pos2, b: Pos2, r: Rect) -> [Pos2; 2] {
	let d = b - a;
	let (mut t0, mut t1) = (0.0f32, 1.0f32);
	for (p, q) in [(-d.x, a.x - r.min.x), (d.x, r.max.x - a.x), (-d.y, a.y - r.min.y), (d.y, r.max.y - a.y)] {
		if p.abs() < 1e-9 {
			if q < 0.0 {
				return [a, a];
			}
			continue;
		}
		let t = q / p;
		if p < 0.0 { t0 = t0.max(t) } else { t1 = t1.min(t) }
	}
	if t0 > t1 { [a, a] } else { [a + d * t0, a + d * t1] }
}
