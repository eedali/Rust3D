//! Rulers in the 3D view. A drag lays one, a drag on its middle bends it into an angle. They belong to the scene and are
//! seen while the tool is chosen.
use super::modelling::mouse;
use super::view3d;
use crate::cx::Cx;
use crate::i18n::tr;
use crate::modal::{self, Modal};
use crate::pick::{Sight, Vp};
use crate::tool::{Start, State};
use crate::{props, theme};
use egui::{Color32, FontId, Id, Key, Pos2, Rect, Shape, Stroke, Ui, Vec2 as V2};
use egui_phosphor::regular as icon;
use glam::Vec3;
use r3d_core::{Mode, Value};
use r3d_eval::EvalScene;
use r3d_render::view::View;

pub const TOOL: &str = "measure";
const AT: &str = "scene/tools/extra/rulers";

pub fn register() {
	view3d::register_own_tool(TOOL, icon::RULER, "Measure", |cx| matches!(cx.s.mode, Mode::Object | Mode::Edit) && view3d::context(cx) != "text");
	view3d::register_front(front);
	view3d::register_keys(keys);
	modal::register_modal(begin);
}

/// Two ends, or two ends with the corner of an angle between them.
type Ruler = Vec<Vec3>;
pub fn rulers(cx: &Cx) -> Vec<Ruler> {
	let Some(Value::List(l)) = cx.s.doc.active_scene().tools.extra.get("rulers") else { return Vec::new() };
	// a file read as text has lists of numbers instead of vectors
	let point = |v: &Value| match v {
		Value::Vec3(p) => Some(*p),
		Value::List(l) if l.len() == 3 => Some(Vec3::from_array(std::array::from_fn(|i| l[i].as_f64().unwrap_or(0.0) as f32))),
		_ => None,
	};
	l.iter().filter_map(|r| if let Value::List(r) = r { Some(r) } else { None }).map(|r| r.iter().filter_map(point).collect::<Ruler>()).filter(|r| (2..=3).contains(&r.len())).collect()
}
fn store(cx: &mut Cx, l: &[Ruler]) {
	cx.set(AT, &Value::List(l.iter().map(|r| Value::List(r.iter().map(|p| Value::Vec3(*p)).collect())).collect()));
}
/// The one touched last.
fn active(ui: &Ui) -> usize {
	ui.data(|d| d.get_temp(Id::unique(AT))).unwrap_or(usize::MAX)
}
fn activate(ui: &Ui, i: usize) {
	ui.data_mut(|d| d.insert_temp(Id::unique(AT), i));
}

/// A length in the units of the scene.
pub fn length(cx: &Cx, v: f64) -> String {
	use r3d_core::UnitSystem as U;
	let s = cx.s.doc.active_scene();
	let m = v * s.unit_scale;
	let a = m.abs();
	let short = |x: f64, u: &str| {
		let t = format!("{x:.3}");
		format!("{} {u}", t.trim_end_matches('0').trim_end_matches('.'))
	};
	match s.units {
		U::None => props::number(v),
		_ if a == 0.0 => format!("0 {}", if s.units == U::Metric { "m" } else { "ft" }),
		U::Metric => match a {
			a if a >= 1000.0 => short(m / 1000.0, "km"),
			a if a >= 1.0 => short(m, "m"),
			a if a >= 0.01 => short(m * 100.0, "cm"),
			a if a >= 0.001 => short(m * 1000.0, "mm"),
			_ => short(m * 1e6, "µm"),
		},
		U::Imperial => match a / 0.3048 {
			f if f >= 5280.0 => short(m / 1609.344, "mi"),
			f if f >= 1.0 => {
				let inches = (f * 12.0 * 100.0).round() / 100.0;
				let feet = (inches / 12.0).floor();
				let rest = inches - feet * 12.0;
				if rest < 0.005 { format!("{feet:.0}'") } else { format!("{feet:.0}' {}\"", short(rest, "").trim_end()) }
			}
			f => format!("{}\"", short(f * 12.0, "").trim_end()),
		},
	}
}
/// The same for an area.
pub fn area(cx: &Cx, v: f64) -> String {
	use r3d_core::UnitSystem as U;
	let s = cx.s.doc.active_scene();
	let m = v * s.unit_scale * s.unit_scale;
	match s.units {
		U::None => props::number(v),
		U::Metric if m >= 0.01 || m == 0.0 => format!("{} m²", props::number(m)),
		U::Metric if m >= 1e-6 => format!("{} cm²", props::number(m * 1e4)),
		U::Metric => format!("{} mm²", props::number(m * 1e6)),
		U::Imperial => format!("{} ft²", props::number(m / 0.09290304)),
	}
}

struct Drag {
	/// ruler and point of it
	at: (usize, usize),
	all: Vec<Ruler>,
	from: Pos2,
	new: bool,
	moved: bool,
	sight: Option<Sight>,
	shown: Option<Vec3>,
}
fn begin(cx: &mut Cx, vp: &Vp, v: Option<&View>, at: Pos2, id: &str, _: &Start) -> Option<Box<dyn Modal>> {
	if id != TOOL {
		return None;
	}
	cx.commit();
	let mut all = rulers(cx);
	let mut best: Option<(f32, (usize, usize))> = None;
	for (i, r) in all.iter().enumerate() {
		for (j, p) in r.iter().enumerate() {
			if let Some(d) = vp.at(*p).map(|q| q.distance(at)).filter(|d| *d < 10.0 && best.is_none_or(|b| *d < b.0)) {
				best = Some((d, (i, j)));
			}
		}
	}
	let sight = v.and_then(|v| Sight::new(&cx.draw, v));
	// the line itself: it gets a corner there
	if best.is_none() {
		for (i, r) in all.iter_mut().enumerate().filter(|r| r.1.len() == 2) {
			let Some([a, b]) = vp.line(r[0], r[1]) else { continue };
			let t = (at - a).dot(b - a) / (b - a).length_sq().max(1e-6);
			if (0.0..=1.0).contains(&t) && (a + (b - a) * t).distance(at) < 7.0 {
				r.insert(1, r[0].lerp(r[1], t));
				best = Some((0.0, (i, 1)));
				break;
			}
		}
	}
	let new = best.is_none();
	let to = best.map_or((all.len(), 1), |b| b.1);
	if new {
		let snap = sight.as_ref().and_then(|s| snapped(cx, s, vp, at, cx.ctx.input(|i| i.modifiers.command)));
		let p = snap.or_else(|| vp.plane(at, cx.s.doc.active_scene().cursor.location, vp.forward()))?;
		all.push(vec![p, p]);
	}
	Some(Box::new(Drag { at: to, all, from: at, new, moved: false, sight, shown: None }))
}
/// On a vertex, on an edge or on a surface.
fn snapped(cx: &Cx, s: &Sight, vp: &Vp, at: Pos2, fine: bool) -> Option<Vec3> {
	let scene = cx.last_scene()?;
	let none = Default::default();
	let kinds: &[&str] = if fine { &["vertex", "edge_midpoint", "edge", "face"] } else { &["face"] };
	kinds.iter().find_map(|k| s.snap(cx, &scene, vp, at, k, &none)).map(|h| h.point)
}
impl Modal for Drag {
	fn update(&mut self, cx: &mut Cx, ui: &mut Ui, vp: &Vp, _: Option<&View>) -> State {
		let m = mouse(ui);
		if cx.presses.drain(..).any(|p| p.key == Key::Escape) || m.right {
			cx.muted = m.right;
			return State::Cancelled;
		}
		cx.hint = tr("Ctrl: snap to vertices, edges and surfaces, Esc: cancel").into();
		self.moved |= m.at.distance(self.from) > 3.0;
		if !m.down {
			let (i, _) = self.at;
			if self.moved {
				activate(ui, i);
				store(cx, &self.all);
				cx.commit();
			} else if !self.new {
				activate(ui, i);
			}
			return State::Done;
		}
		if self.moved {
			let (i, j) = self.at;
			let old = self.all[i][j];
			let hit = m.mods.command.then(|| self.sight.as_ref().and_then(|s| snapped(cx, s, vp, m.at, true))).flatten();
			self.shown = hit;
			if let Some(p) = hit.or_else(|| vp.plane(m.at, old, vp.forward())) {
				self.all[i][j] = p;
			}
		}
		State::Going
	}
	fn front(&self, cx: &Cx, vp: &Vp, p: &egui::Painter) {
		if self.moved || !self.new {
			for (i, r) in self.all.iter().enumerate() {
				draw(cx, vp, p, r, i == self.at.0);
			}
		}
		if let Some(q) = self.shown.and_then(|q| vp.at(q)) {
			p.circle_stroke(q, 8.0, Stroke::new(1.5, theme::ACTIVE));
		}
	}
}

fn label(p: &egui::Painter, at: Pos2, t: &str, c: Color32) {
	let g = p.layout_no_wrap(t.into(), FontId::proportional(12.0), c);
	let r = Rect::from_center_size(at, g.size() + V2::new(10.0, 4.0));
	p.rect_filled(r, 4.0, Color32::from_black_alpha(190));
	p.galley(r.min + V2::new(5.0, 2.0), g, c);
}
fn draw(cx: &Cx, vp: &Vp, p: &egui::Painter, r: &[Vec3], on: bool) {
	let c = if on { theme::ACTIVE } else { theme::TEXT };
	let dark = Color32::from_black_alpha(170);
	for w in r.windows(2) {
		let Some([a, b]) = vp.line(w[0], w[1]) else { continue };
		p.line_segment([a, b], Stroke::new(3.5, dark));
		p.line_segment([a, b], Stroke::new(1.5, c));
		if a.distance(b) > 24.0 {
			label(p, a.lerp(b, 0.5), &length(cx, w[0].distance(w[1]) as f64), Color32::WHITE);
		}
	}
	if let [a, m, b] = r[..] {
		let (x, y) = ((a - m).normalize_or_zero(), (b - m).normalize_or_zero());
		let t = x.angle_between(y);
		// a bow in the plane of the angle
		let size = vp.unit(m) * 34.0;
		let side = (y - x * x.dot(y)).normalize_or_zero();
		let l: Vec<Pos2> = (0..=24).filter_map(|i| { let (s, c) = (t * i as f32 / 24.0).sin_cos(); vp.at(m + (x * c + side * s) * size) }).collect();
		if l.len() > 1 {
			p.add(Shape::line(l.clone(), Stroke::new(3.0, dark)));
			p.add(Shape::line(l, Stroke::new(1.3, c)));
		}
		if let (Some(q), Some(o)) = (vp.at(m + (x + y).normalize_or(side) * size), vp.at(m)) {
			let out = (q - o).normalized();
			label(p, o + out * 56.0, &format!("{:.2}°", t.to_degrees()), theme::ACTIVE);
		}
	}
	for q in r.iter().filter_map(|q| vp.at(*q)) {
		p.circle(q, 4.0, theme::PANEL, Stroke::new(1.6, c));
	}
}
fn front(cx: &mut Cx, ui: &mut Ui, resp: &egui::Response, vp: &Vp, _: &EvalScene) {
	if cx.shelf != TOOL || cx.modal.is_some() {
		return;
	}
	let p = ui.painter_at(vp.rect);
	let on = active(ui);
	let l = rulers(cx);
	for (i, r) in l.iter().enumerate() {
		draw(cx, vp, &p, r, i == on);
	}
	if resp.contains_pointer() && cx.tool.is_none() {
		cx.hint = tr(if l.is_empty() { "Drag: measure a length, Ctrl: snap" } else { "Drag: measure a length, on a ruler: bend it to an angle, X: remove the active one" }).into();
	}
}
fn keys(cx: &mut Cx, ui: &Ui, _: &Vp, _: Option<&View>, _: Pos2) {
	if cx.shelf != TOOL {
		return;
	}
	let mut l = rulers(cx);
	let i = active(ui);
	if i < l.len() && (cx.press("X") || cx.press("Delete")) {
		l.remove(i);
		activate(ui, l.len().wrapping_sub(1));
		store(cx, &l);
		cx.commit();
	}
}
