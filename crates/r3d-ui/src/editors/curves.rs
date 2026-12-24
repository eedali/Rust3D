//! Editing curves, lattices and 3D text in the 3D view: points and handles, drawing by hand, typing.
use super::modelling::mouse;
use super::view3d::{self, Region};
use crate::cx::Cx;
use crate::i18n::tr;
use crate::modal::{self, Modal};
use crate::pick::{self, Vp};
use crate::tool::{Start, State, Tool, What};
use egui::{Color32, Event, Key, PointerButton, Pos2, Shape, Stroke, Ui};
use egui_phosphor::regular as icon;
use glam::{Mat3, Mat4, Vec3};
use r3d_core::{Curve, CurveHandle, CurvePoint, DataKind, Id, Lattice, Mode, Object, SplineKind};
use r3d_eval::EvalScene;
use r3d_render::view::{Overlay, View, rgba};
use serde_json::json;

pub fn register() {
	view3d::register_marks(draw);
	view3d::register_marks(cage);
	view3d::register_front(write);
	view3d::register_keys(keys);
	view3d::register_hook(Mode::Edit, hook);
	view3d::register_select(Mode::Edit, select);
	pick::register_points(Mode::Edit, DataKind::Curve, |cx, s| Some(points(cx, s)));
	pick::register_points(Mode::Edit, DataKind::Lattice, |cx, s| Some(points(cx, s)));
	modal::register_modal(begin);
	view3d::register_own_tool("curve.draw", icon::PENCIL_LINE, "Draw", |cx| view3d::context(cx) == "curve");
	for (id, i) in [("curve.extrude", icon::ARROW_FAT_LINES_UP), ("curve.radius", icon::ARROWS_OUT_LINE_HORIZONTAL), ("curve.tilt", icon::SPIRAL)] {
		view3d::register_tool(Mode::Edit, id, i);
	}
}

/// The curve being edited, and where it stands.
fn edited<'a>(cx: &'a Cx, s: &EvalScene) -> Option<(Id<Object>, &'a Curve, Mat4)> {
	let o = cx.active().filter(|_| view3d::context(cx) == "curve")?;
	Some((o, cx.s.doc.curves.get(cx.s.doc.objects.get(o)?.data_id::<Curve>()?)?, s.world.matrix(o)))
}
fn lattice<'a>(cx: &'a Cx, s: &EvalScene) -> Option<(&'a Lattice, Mat4)> {
	let o = cx.active().filter(|_| view3d::context(cx) == "lattice")?;
	Some((cx.s.doc.lattices.get(cx.s.doc.objects.get(o)?.data_id::<Lattice>()?)?, s.world.matrix(o)))
}
/// The handle taken hold of last, while its point is still the only one selected.
pub fn grip(cx: &Cx) -> Option<(usize, usize, bool)> {
	let g = cx.grip?;
	let c = cx.s.doc.curves.get(cx.s.doc.objects.get(cx.active().filter(|_| view3d::context(cx) == "curve")?)?.data_id::<Curve>()?)?;
	let mut l = c.splines.iter().enumerate().flat_map(|(i, s)| s.points.iter().enumerate().filter(|p| p.1.selected).map(move |p| (i, p.0)));
	(l.next() == Some((g.0, g.1)) && l.next().is_none()).then_some(g)
}

// ---- drawing
const DARK: u32 = rgba(168, 178, 188, 255);
const PICKED: u32 = rgba(89, 244, 203, 255);
const HELD: u32 = rgba(255, 255, 255, 255);
fn handle_color(k: CurveHandle, on: bool) -> u32 {
	let a = if on { 255 } else { 150 };
	match k {
		CurveHandle::Free => rgba(232, 104, 92, a),
		CurveHandle::Aligned => rgba(212, 120, 210, a),
		CurveHandle::Vector => rgba(104, 200, 96, a),
		CurveHandle::Auto => rgba(224, 200, 72, a),
	}
}
fn shows(cx: &Cx, p: &CurvePoint) -> bool {
	!p.hidden && (cx.show.handles == 2 || cx.show.handles == 1 && p.selected)
}
fn draw(cx: &Cx, s: &EvalScene, vp: &Vp, o: &mut Overlay) {
	let Some((_, c, w)) = edited(cx, s) else { return };
	let at = |p: Vec3| w.transform_point3(p);
	let held = grip(cx);
	o.front = true;
	for (i, s) in c.splines.iter().enumerate() {
		let l = r3d_geom::curve::line(s, None);
		if l.p.len() > 1 {
			let q: Vec<Vec3> = l.p.iter().map(|p| at(*p)).collect();
			o.path(&q, l.cyclic, rgba(158, 170, 182, 235), 1.4);
			if cx.show.curve_normals {
				let f = r3d_geom::curve::frames(&l, &c.twist_mode, c.flat);
				for (j, p) in q.iter().enumerate() {
					// the thickness shows as well
					let k = cx.show.curve_normal_size * l.radius.get(j).copied().unwrap_or(1.0);
					let d = |v: Vec3| w.transform_vector3(v).normalize_or_zero();
					let (t, b) = (d(f.t[j]), d(f.b[j]));
					// arrows that show which way the curve runs
					for n in [d(f.n[j]), -d(f.n[j])] {
						o.line(*p, *p + (n - t) * k * 0.5, rgba(110, 170, 200, 200), 1.0);
					}
					o.line(*p, *p + b * k, rgba(110, 170, 200, 200), 1.0);
				}
			}
		}
		if matches!(s.kind, SplineKind::Nurbs) {
			let q: Vec<Vec3> = s.points.iter().map(|p| at(p.co)).collect();
			o.path(&q, s.cyclic, rgba(70, 130, 118, 200), 1.0);
		}
		for (j, p) in s.points.iter().enumerate().filter(|p| !p.1.hidden) {
			let q = at(p.co);
			if s.kind == SplineKind::Bezier && shows(cx, p) {
				for (h, k, right) in [(p.left, p.left_type, false), (p.right, p.right_type, true)] {
					let h = at(h);
					o.line(q, h, handle_color(k, p.selected), 1.4);
					o.dot(h, if held == Some((i, j, right)) { HELD } else { handle_color(k, p.selected) }, 6.5, 0);
				}
			}
			o.dot(q, if p.selected { PICKED } else { DARK }, 7.0, 1);
		}
		// the end an extrusion goes on from
		if let Some(p) = s.points.first().filter(|p| !s.cyclic && s.points.len() > 1 && !p.hidden) {
			o.dot(at(p.co), rgba(230, 230, 230, 160), 11.0, 3);
		}
	}
	o.front = false;
	let _ = vp;
}
fn cage(cx: &Cx, s: &EvalScene, _: &Vp, o: &mut Overlay) {
	let Some((l, w)) = lattice(cx, s) else { return };
	let (d, p) = places(l, w);
	o.front = true;
	let n = |u: usize, v: usize, k: usize| u + d[0] * (v + d[1] * k);
	for k in 0..d[2] {
		for v in 0..d[1] {
			for u in 0..d[0] {
				let a = n(u, v, k);
				for (b, on) in [(n((u + 1).min(d[0] - 1), v, k), u + 1 < d[0]), (n(u, (v + 1).min(d[1] - 1), k), v + 1 < d[1]), (n(u, v, (k + 1).min(d[2] - 1)), k + 1 < d[2])] {
					if on {
						o.line(p[a], p[b], rgba(150, 162, 174, 200), 1.2);
					}
				}
			}
		}
	}
	for (i, q) in p.iter().enumerate() {
		o.dot(*q, if l.selected.get(i).is_some_and(|x| *x != 0) { PICKED } else { DARK }, 7.0, 1);
	}
	o.front = false;
}
/// Points of a lattice in the world.
fn places(l: &Lattice, w: Mat4) -> ([usize; 3], Vec<Vec3>) {
	let d = l.dims();
	let n = d[0] * d[1] * d[2];
	(d, (0..n).map(|i| w.transform_point3(if l.points.len() == n { l.points[i] } else { l.rest_point(i % d[0], i / d[0] % d[1], i / d[0] / d[1]) })).collect())
}

/// What tools take hold of.
fn points(cx: &Cx, s: &EvalScene) -> Vec<(Vec3, Mat3)> {
	if let Some((_, c, w)) = edited(cx, s) {
		let turn = r3d_core::decompose(w).1;
		if let Some((i, j, right)) = grip(cx) {
			let p = &c.splines[i].points[j];
			return vec![(w.transform_point3(if right { p.right } else { p.left }), turn)];
		}
		return c.splines.iter().flat_map(|s| &s.points).filter(|p| p.selected).map(|p| (w.transform_point3(p.co), turn)).collect();
	}
	let Some((l, w)) = lattice(cx, s) else { return Vec::new() };
	let turn = r3d_core::decompose(w).1;
	places(l, w).1.into_iter().enumerate().filter(|x| l.selected.get(x.0).is_some_and(|x| *x != 0)).map(|x| (x.1, turn)).collect()
}

// ---- picking
#[derive(Clone, Copy, PartialEq)]
enum Hit {
	Point(usize, usize),
	Handle(usize, usize, bool),
	/// of a lattice
	Node(usize),
}
fn hit(cx: &Cx, s: &EvalScene, vp: &Vp, p: Pos2, r: f32) -> Option<Hit> {
	let mut best: Option<(f32, Hit)> = None;
	let mut offer = |q: Vec3, late: f32, h: Hit| {
		if let Some(d) = vp.at(q).map(|q| q.distance(p)).filter(|d| *d < r)
			&& best.is_none_or(|b| d + late < b.0)
		{
			best = Some((d + late, h));
		}
	};
	if let Some((_, c, w)) = edited(cx, s) {
		for (i, s) in c.splines.iter().enumerate() {
			for (j, p) in s.points.iter().enumerate().filter(|p| !p.1.hidden) {
				offer(w.transform_point3(p.co), 0.0, Hit::Point(i, j));
				if s.kind == SplineKind::Bezier && shows(cx, p) {
					offer(w.transform_point3(p.left), 2.0, Hit::Handle(i, j, false));
					offer(w.transform_point3(p.right), 2.0, Hit::Handle(i, j, true));
				}
			}
		}
	} else if let Some((l, w)) = lattice(cx, s) {
		places(l, w).1.into_iter().enumerate().for_each(|(i, q)| offer(q, 0.0, Hit::Node(i)));
	}
	best.map(|b| b.1)
}
fn node(l: &Lattice, i: usize) -> [usize; 3] {
	let d = l.dims();
	[i % d[0], i / d[0] % d[1], i / d[0] / d[1]]
}
fn select(cx: &mut Cx, vp: &Vp, s: &EvalScene, r: &Region, action: &str) -> bool {
	match view3d::context(cx) {
		"curve" | "lattice" => {}
		// clicking a text moves the cursor in it
		"text" => return true,
		_ => return false,
	}
	let is_curve = view3d::context(cx) == "curve";
	let (cmd, none) = if is_curve { ("curve.select", "curve.select_none") } else { ("lattice.select", "lattice.select_none") };
	let mut l = Vec::new();
	if let Region::Point(p) = r {
		cx.grip = None;
		match hit(cx, s, vp, *p, 14.0) {
			Some(Hit::Handle(i, j, right)) => {
				cx.grip = Some((i, j, right));
				cx.run(cmd, json!({ "points": [[i, j]], "action": "set" }));
				return true;
			}
			Some(Hit::Point(i, j)) => l.push(json!([i, j])),
			Some(Hit::Node(i)) => l.extend(lattice(cx, s).map(|x| json!(node(x.0, i)))),
			None => {}
		}
	} else if let Some((_, c, w)) = edited(cx, s) {
		for (i, s) in c.splines.iter().enumerate() {
			l.extend(s.points.iter().enumerate().filter(|p| !p.1.hidden && vp.at(w.transform_point3(p.1.co)).is_some_and(|q| r.has(q))).map(|p| json!([i, p.0])));
		}
	} else if let Some((x, w)) = lattice(cx, s) {
		l.extend(places(x, w).1.into_iter().enumerate().filter(|p| vp.at(p.1).is_some_and(|q| r.has(q))).map(|p| json!(node(x, p.0))));
	}
	if !l.is_empty() {
		cx.run(cmd, json!({ "points": l, "action": action }));
	} else if action == "set" {
		cx.run(none, json!({}));
	}
	true
}

/// Where a point put down in the view goes: onto the surface under the pointer when snapping to faces is on, else as
/// deep as `at`.
fn put(cx: &Cx, vp: &Vp, v: Option<&View>, p: Pos2, at: Vec3) -> Option<Vec3> {
	let t = &cx.s.doc.active_scene().tools;
	if t.snap && t.snap_to == "face"
		&& let Some(q) = v.and_then(|v| pick::near(&cx.draw, v, vp, p, 0.0, 0)).and_then(|q| q.nearest().map(|i| q.points[i]))
	{
		return Some(q);
	}
	// flat curves are drawn in their plane
	if let Some((_, c, w)) = cx.last_scene().and_then(|s| edited(cx, &s))
		&& c.flat
		&& let Some(q) = vp.plane(p, w.w_axis.truncate(), w.z_axis.truncate().normalize_or(Vec3::Z))
	{
		return Some(q);
	}
	vp.plane(p, at, vp.forward())
}
fn hook(cx: &mut Cx, ui: &mut Ui, resp: &egui::Response, vp: &Vp, v: &View) -> bool {
	let k = view3d::context(cx);
	if k == "text" {
		return caret_mouse(cx, ui, resp, vp);
	}
	let m = ui.input(|i| i.modifiers);
	// a new point where the pointer is, going on from the selected end
	let add = m.command && !m.shift && !m.alt && (resp.clicked() || resp.clicked_by(PointerButton::Secondary));
	if k == "curve" && add {
		let s = cx.scene();
		let at = points(cx, &s).last().map_or(cx.s.doc.active_scene().cursor.location, |p| p.0);
		if let Some(q) = resp.interact_pointer_pos().and_then(|p| put(cx, vp, Some(v), p, at)) {
			cx.grip = None;
			cx.run("curve.add_point", json!({ "location": q }));
		}
		return true;
	}
	// a point or handle that is pressed and moved goes with the mouse
	if (k == "curve" || k == "lattice") && resp.drag_started_by(PointerButton::Primary) && !m.any() && !cx.muted {
		let s = cx.scene();
		let from = ui.input(|i| i.pointer.press_origin()).unwrap_or_default();
		let Some(h) = hit(cx, &s, vp, from, 10.0) else { return false };
		let on = match h {
			Hit::Point(i, j) => { cx.grip = None; edited(cx, &s).is_some_and(|c| c.1.splines[i].points[j].selected) }
			Hit::Node(i) => lattice(cx, &s).is_some_and(|l| l.0.selected.get(i).is_some_and(|x| *x != 0)),
			Hit::Handle(i, j, r) => grip(cx) == Some((i, j, r)),
		};
		if !on {
			select(cx, vp, &s, &Region::Point(from), "set");
		}
		cx.tool = Tool::start(cx, vp, from, Start { hold: true, ..Start::new(What::Move) });
		return true;
	}
	false
}
fn keys(cx: &mut Cx, ui: &Ui, vp: &Vp, _: Option<&View>, at: Pos2) {
	match view3d::context(cx) {
		"curve" => {}
		"text" => return typing(cx, ui),
		_ => return,
	}
	if cx.press("V") {
		cx.popup = Some(("Handle Type".into(), at));
	}
	if cx.press("Shift+H") {
		cx.run("curve.hide", json!({ "value": false }));
	}
	for (k, off) in [("L", false), ("Shift+L", true)] {
		if cx.press(k) {
			let s = cx.scene();
			if let Some(Hit::Point(i, j) | Hit::Handle(i, j, _)) = hit(cx, &s, vp, at, 60.0) {
				cx.run("curve.select_linked", json!({ "point": [i, j], "deselect": off }));
			}
		}
	}
}

// ---- drawing by hand
fn begin(cx: &mut Cx, vp: &Vp, v: Option<&View>, at: Pos2, id: &str, s: &Start) -> Option<Box<dyn Modal>> {
	if id != "curve.draw" || view3d::context(cx) != "curve" {
		return None;
	}
	let mut d = Draw { p: Vec::new(), depth: cx.s.doc.active_scene().cursor.location };
	if s.hold {
		d.add(cx, vp, v, at, 1.0);
	}
	Some(Box::new(d))
}
struct Draw {
	p: Vec<(Pos2, Vec3, f32)>,
	depth: Vec3,
}
impl Draw {
	fn add(&mut self, cx: &Cx, vp: &Vp, v: Option<&View>, at: Pos2, force: f32) {
		if self.p.last().is_none_or(|l| l.0.distance(at) > 1.5)
			&& let Some(q) = put(cx, vp, v, at, self.depth)
		{
			self.p.push((at, q, force));
		}
	}
}
impl Modal for Draw {
	fn update(&mut self, cx: &mut Cx, ui: &mut Ui, vp: &Vp, v: Option<&View>) -> State {
		let m = mouse(ui);
		if cx.presses.drain(..).any(|p| p.key == Key::Escape) || m.right {
			cx.muted = m.right;
			return State::Cancelled;
		}
		// a pen tells how hard it is pressed
		let force = ui.input(|i| i.events.iter().rev().find_map(|e| if let Event::Touch { force, .. } = e { *force } else { None })).unwrap_or(1.0);
		cx.hint = tr("Draw a line, Esc: cancel").into();
		if m.down {
			self.add(cx, vp, v, m.at, force);
			return State::Going;
		}
		if self.p.is_empty() {
			return State::Going;
		}
		let (a, b) = (self.p[0].0, self.p[self.p.len() - 1].0);
		let long: f32 = self.p.windows(2).map(|w| w[0].0.distance(w[1].0)).sum();
		if long < 4.0 {
			return State::Done;
		}
		let q: Vec<Vec3> = self.p.iter().map(|p| p.1).collect();
		let r: Vec<f32> = self.p.iter().map(|p| p.2).collect();
		cx.run("object.add_curve", json!({ "kind": "points", "points": q, "radii": r, "fit": vp.unit(q[0]) * 2.0, "cyclic": long > 60.0 && a.distance(b) < 10.0 }));
		State::Done
	}
	fn front(&self, _: &Cx, _: &Vp, p: &egui::Painter) {
		p.add(Shape::line(self.p.iter().map(|p| p.0).collect(), Stroke::new(2.0, crate::theme::ACCENT)));
	}
}

// ---- 3D text
/// The text being edited with the cursor and the other end of the selection.
fn caret(cx: &mut Cx) -> Option<(Id<Curve>, usize, usize)> {
	let c = view3d::writing(cx)?;
	let n = cx.s.doc.curves.get(c)?.text.body.chars().count();
	let (a, b) = cx.caret.filter(|x| x.0 == c).map_or((n, n), |x| (x.1.min(n), x.2.min(n)));
	cx.caret = Some((c, a, b));
	cx.caret
}
fn typing(cx: &mut Cx, ui: &Ui) {
	let Some((id, mut at, mut from)) = caret(cx) else { return };
	let old: Vec<char> = cx.s.doc.curves.get(id).unwrap().text.body.chars().collect();
	let mut t = old.clone();
	let put = |t: &mut Vec<char>, at: &mut usize, from: &mut usize, s: &str| {
		let (a, b) = ((*at).min(*from), (*at).max(*from));
		let s: Vec<char> = s.chars().filter(|c| *c == '\n' || !c.is_control()).collect();
		(*at, *from) = (a + s.len(), a + s.len());
		t.splice(a..b, s);
	};
	let word = |t: &[char], i: usize, on: bool| {
		let mut i = i;
		let solid = |i: usize| t[i].is_alphanumeric();
		if on {
			while i < t.len() && !solid(i) { i += 1 }
			while i < t.len() && solid(i) { i += 1 }
		} else {
			while i > 0 && !solid(i - 1) { i -= 1 }
			while i > 0 && solid(i - 1) { i -= 1 }
		}
		i
	};
	let line = |t: &[char], i: usize| (t[..i].iter().rposition(|c| *c == '\n').map_or(0, |k| k + 1), t[i..].iter().position(|c| *c == '\n').map_or(t.len(), |k| i + k));
	for e in ui.input(|i| i.events.clone()) {
		match e {
			Event::Text(s) if !ui.input(|i| i.modifiers.command) => put(&mut t, &mut at, &mut from, &s),
			Event::Paste(s) | Event::Ime(egui::ImeEvent::Commit(s)) => put(&mut t, &mut at, &mut from, &s),
			Event::Copy | Event::Cut if at != from => {
				ui.ctx().copy_text(t[at.min(from)..at.max(from)].iter().collect());
				if matches!(e, Event::Cut) {
					put(&mut t, &mut at, &mut from, "");
				}
			}
			Event::Key { key, pressed: true, modifiers: m, .. } => {
				let go = |to: usize, at: &mut usize, from: &mut usize| {
					*at = to;
					if !m.shift {
						*from = to;
					}
				};
				match key {
					Key::Enter => put(&mut t, &mut at, &mut from, "\n"),
					Key::Backspace | Key::Delete => {
						if at == from {
							at = match (key, m.command) { (Key::Backspace, true) => word(&t, at, false), (Key::Backspace, _) => at.saturating_sub(1), (_, true) => word(&t, at, true), _ => (at + 1).min(t.len()) };
						}
						put(&mut t, &mut at, &mut from, "");
					}
					Key::ArrowLeft => {
						let to = if m.command { word(&t, at, false) } else if at != from && !m.shift { at.min(from) } else { at.saturating_sub(1) };
						go(to, &mut at, &mut from);
					}
					Key::ArrowRight => {
						let to = if m.command { word(&t, at, true) } else if at != from && !m.shift { at.max(from) } else { (at + 1).min(t.len()) };
						go(to, &mut at, &mut from);
					}
					Key::Home => go(if m.command { 0 } else { line(&t, at).0 }, &mut at, &mut from),
					Key::End => go(if m.command { t.len() } else { line(&t, at).1 }, &mut at, &mut from),
					Key::ArrowUp | Key::ArrowDown => {
						let (a, b) = line(&t, at);
						let to = match key {
							Key::ArrowUp if a > 0 => { let (c, d) = line(&t, a - 1); (c + at - a).min(d) }
							Key::ArrowDown if b < t.len() => { let (c, d) = line(&t, b + 1); (c + at - a).min(d) }
							Key::ArrowUp => 0,
							_ => t.len(),
						};
						go(to, &mut at, &mut from);
					}
					Key::A if m.command => (at, from) = (t.len(), 0),
					_ => {}
				}
			}
			_ => {}
		}
	}
	// only what is no writing goes on to the shortcuts
	cx.presses.retain(|p| p.key == Key::Tab || (Key::F1 as u32..=Key::F35 as u32).contains(&(p.key as u32)) || p.mods.command && matches!(p.key, Key::S | Key::Z | Key::N | Key::O | Key::Y));
	cx.caret = Some((id, at, from));
	if t != old {
		cx.run("text3d.set", json!({ "text": t.into_iter().collect::<String>() }));
	}
}
/// Places of the cursor in the world, up and size of the letters.
fn carets(cx: &Cx, s: &EvalScene, id: Id<Curve>) -> Option<(Vec<Vec3>, Vec3, Vec3)> {
	let c = cx.s.doc.curves.get(id)?;
	let w = s.world.matrix(cx.active()?);
	let l = r3d_geom::curve::text::carets(&cx.s.doc, c).into_iter().map(|p| w.transform_point3(p)).collect();
	Some((l, w.transform_vector3(Vec3::Y * c.text.size), w.transform_vector3(Vec3::X * c.text.size)))
}
fn caret_mouse(cx: &mut Cx, ui: &Ui, resp: &egui::Response, vp: &Vp) -> bool {
	let (press, down, double, m) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.button_double_clicked(PointerButton::Primary), i.modifiers));
	if !(resp.is_pointer_button_down_on() || double) || !(down || double) || cx.muted {
		return false;
	}
	let Some((id, _, from)) = caret(cx) else { return false };
	let s = cx.scene();
	let Some(p) = resp.interact_pointer_pos() else { return false };
	let Some((l, up, _)) = carets(cx, &s, id) else { return false };
	// the line first, then the place on it
	let best = l.iter().enumerate().filter_map(|(i, q)| { let (a, b) = (vp.at(*q)?, vp.at(*q + up * 0.7)?); let d = (b - a).normalized(); let v = p - (a + (b - a) * 0.5); Some((i, v.dot(d).abs() * 4.0 + (v - d * v.dot(d)).length())) }).min_by(|a, b| a.1.total_cmp(&b.1));
	let Some((i, _)) = best else { return false };
	cx.caret = Some((id, i, if press && !m.shift { i } else { from }));
	if double {
		let t: Vec<char> = cx.s.doc.curves.get(id).unwrap().text.body.chars().collect();
		let a = (0..i).rev().take_while(|k| t[*k].is_alphanumeric()).last().unwrap_or(i);
		let b = (i..t.len()).take_while(|k| t[*k].is_alphanumeric()).last().map_or(i, |k| k + 1);
		cx.caret = Some((id, b, a));
	}
	ui.ctx().request_repaint();
	true
}
fn write(cx: &mut Cx, ui: &mut Ui, _: &egui::Response, vp: &Vp, s: &EvalScene) {
	let Some((id, at, from)) = caret(cx) else { return };
	let Some((l, up, _)) = carets(cx, s, id) else { return };
	let p = ui.painter_at(vp.rect);
	let (low, high) = (up * -0.22, up * 0.78);
	for i in at.min(from)..at.max(from) {
		let (a, b) = (l[i], l[i + 1]);
		// the end of a line is no letter
		if (b - a).dot(up).abs() > up.length_squared() * 0.1 {
			continue;
		}
		let q: Vec<Pos2> = [a + low, b + low, b + high, a + high].into_iter().filter_map(|q| vp.at(q)).collect();
		if q.len() == 4 {
			p.add(Shape::convex_polygon(q, Color32::from_rgba_unmultiplied(90, 150, 255, 70), Stroke::NONE));
		}
	}
	if let (Some(a), Some(b)) = (vp.at(l[at] + low), vp.at(l[at] + high)) {
		let on = ui.input(|i| i.time) % 1.0 < 0.55;
		p.line_segment([a, b], Stroke::new(if on { 2.0 } else { 1.0 }, Color32::from_white_alpha(if on { 255 } else { 90 })));
		ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
	}
	cx.hint = tr("Type to write, Shift with the arrows selects, Ctrl+C / X / V, Tab: done").into();
}
