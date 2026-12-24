//! Time: the playhead, the frame range, keys of the selected objects, markers.
use super::Editor;
use super::dopesheet::{Sheet, header, menu_bar, toggle};
use crate::cx::Cx;
use crate::i18n::tr;
use crate::props::Num;
use crate::theme;
use egui::{Align2, Color32, FontId, Pos2, Rect, Stroke, Ui, Vec2};
use egui_phosphor::regular as icon;
use r3d_core::Value;
use r3d_rig::keys;
use serde_json::{Value as Json, json};

/// Frames on the screen: which one is at the left and how wide one is.
#[derive(Clone, Copy, Debug)]
pub struct Scale {
	pub left: f64,
	pub px: f64,
}
impl Scale {
	pub fn x(&self, r: Rect, f: f64) -> f32 {
		r.left() + ((f - self.left) * self.px) as f32
	}
	pub fn frame(&self, r: Rect, x: f32) -> f64 {
		self.left + (x - r.left()) as f64 / self.px
	}
	pub fn fit(&mut self, r: Rect, a: f64, b: f64) {
		let n = (b - a).max(1.0) * 1.06;
		self.px = r.width() as f64 / n;
		self.left = a - (n - (b - a)) * 0.5;
	}
	/// Middle mouse moves, the wheel zooms round the pointer.
	pub fn navigate(&mut self, ui: &Ui, resp: &egui::Response) {
		if resp.dragged_by(egui::PointerButton::Middle) {
			self.left -= resp.drag_delta().x as f64 / self.px;
		}
		if let Some(p) = resp.hover_pos() {
			let (w, z) = ui.input(|i| (if i.modifiers.shift { Vec2::ZERO } else { i.smooth_scroll_delta() }, i.zoom_delta()));
			let k = (w.y as f64 * 0.004).exp() * z as f64;
			if k != 1.0 {
				let f = self.frame(resp.rect, p.x);
				self.px = (self.px * k).clamp(0.001, 400.0);
				self.left = f - (p.x - resp.rect.left()) as f64 / self.px;
			}
			if !ui.input(|i| i.modifiers.shift) {
				self.left -= w.x as f64 / self.px;
			}
		}
	}
	/// Frame numbers along the top.
	pub fn ruler(&self, ui: &Ui, r: Rect, body: Rect, range: (i32, i32)) {
		let p = ui.painter_at(body.union(r));
		p.rect_filled(r, 0.0, theme::HEADER);
		let dark = Color32::from_black_alpha(66);
		let (a, b) = (self.x(body, range.0 as f64), self.x(body, range.1 as f64));
		if a > body.left() {
			p.rect_filled(Rect::from_min_max(body.min, Pos2::new(a.min(body.right()), body.bottom())), 0.0, dark);
		}
		if b < body.right() {
			p.rect_filled(Rect::from_min_max(Pos2::new(b.max(body.left()), body.top()), body.max), 0.0, dark);
		}
		let step = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0].into_iter().find(|s| s * self.px > 52.0).unwrap_or(20000.0);
		let mut f = (self.left / step).floor() * step;
		while self.x(r, f) < r.right() {
			let x = self.x(r, f);
			p.vline(x, body.y_range(), Stroke::new(1.0, theme::PANEL));
			p.text(Pos2::new(x + 3.0, r.center().y), Align2::LEFT_CENTER, format!("{f:.0}"), FontId::proportional(10.5), theme::DIM);
			f += step;
		}
	}
	pub fn playhead(&self, ui: &Ui, r: Rect, body: Rect, f: f64) {
		let p = ui.painter_at(body.union(r));
		let x = self.x(body, f);
		p.vline(x, body.y_range(), Stroke::new(1.6, theme::ACCENT));
		let g = p.layout_no_wrap(if f.fract() == 0.0 { format!("{f:.0}") } else { format!("{f:.2}") }, FontId::new(11.0, theme::semibold()), theme::ON_ACCENT);
		let b = Rect::from_center_size(Pos2::new(x, r.center().y), Vec2::new(g.size().x + 10.0, r.height() - 3.0));
		p.rect_filled(b, 5.0, theme::ACCENT);
		p.galley(b.center() - g.size() * 0.5, g, theme::ON_ACCENT);
	}
}

pub struct Timeline {
	sheet: Sheet,
}
impl Default for Timeline {
	fn default() -> Self {
		Timeline { sheet: Sheet::new(true) }
	}
}
/// The keying set, and what auto keying does.
fn keying(cx: &mut Cx, ui: &mut Ui) {
	let extra = |cx: &Cx, k: &str| cx.s.doc.active_scene().tools.extra.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
	let now = extra(cx, "keying_set");
	let mut l: Vec<String> = ["location", "rotation", "scale", "loc_rot", "loc_scale", "rot_scale", "loc_rot_scale", "visual_loc_rot_scale", "available", "whole_character", "bendy", "shape_keys"].map(String::from).to_vec();
	l.extend(keys::custom_sets(&cx.s.doc).into_iter().flat_map(|m| m.keys().cloned().collect::<Vec<_>>()));
	let title = if now.is_empty() { tr("Keying Set").to_string() } else { tr(&crate::props::nice(&now)).to_string() };
	crate::widgets::menu(ui, format!("{} {title}", icon::KEY), |ui| {
		ui.set_min_width(170.0);
		if ui.button(tr("Insert Keyframe")).clicked() {
			cx.run("anim.insert_key", json!({}));
			ui.close();
		}
		ui.separator();
		let mut to = None;
		if ui.selectable_label(now.is_empty(), tr("Default")).clicked() {
			to = Some(String::new());
		}
		for n in l {
			if ui.selectable_label(n == now, tr(&crate::props::nice(&n))).clicked() {
				to = Some(n);
			}
		}
		if let Some(n) = to {
			cx.run("prop.set", json!({ "path": "scene/tools/extra/keying_set", "value": n }));
		}
		ui.separator();
		let mut only = extra(cx, "auto_key_mode") == "replace";
		if crate::widgets::check(ui, &mut only, tr("Auto Keying: only animated properties")).changed() {
			cx.run("prop.set", json!({ "path": "scene/tools/extra/auto_key_mode", "value": if only { "replace" } else { "add" } }));
		}
	});
}
/// Buttons for playing, jumping and the range.
pub fn transport(cx: &mut Cx, ui: &mut Ui) {
	let auto = cx.s.doc.active_scene().tools.auto_keyframe;
	if crate::widgets::icon_button(ui, icon::RECORD, auto).on_hover_text(tr("Auto Keying")).clicked() {
		cx.set("scene/tools/auto_keyframe", &Value::Bool(!auto));
	}
	keying(cx, ui);
	ui.separator();
	let (a, b) = cx.range();
	let t = cx.time();
	ui.spacing_mut().item_spacing.x = 1.0;
	if crate::widgets::icon_button(ui, icon::SKIP_BACK, false).on_hover_text(tr("To the start")).clicked() {
		cx.go(a as f64);
	}
	if crate::widgets::icon_button(ui, icon::CARET_LINE_LEFT, false).on_hover_text(tr("Previous key")).clicked() {
		jump(cx, -1);
	}
	if cx.playing() {
		if crate::widgets::icon_button(ui, icon::PAUSE, false).clicked() {
			cx.play(false, false);
		}
	} else {
		if ui.button(egui::RichText::new(icon::PLAY).size(13.0)).on_hover_text(tr("Play")).clicked() {
			cx.play(true, false);
		}
		if crate::widgets::icon_button(ui, icon::REWIND, false).on_hover_text(tr("Play backwards")).clicked() {
			cx.play(true, true);
		}
	}
	if crate::widgets::icon_button(ui, icon::CARET_LINE_RIGHT, false).on_hover_text(tr("Next key")).clicked() {
		jump(cx, 1);
	}
	if crate::widgets::icon_button(ui, icon::SKIP_FORWARD, false).on_hover_text(tr("To the end")).clicked() {
		cx.go(b as f64);
	}
	ui.spacing_mut().item_spacing.x = 5.0;
	let mut f = t;
	if (Num { int: true, ..Default::default() }).show(ui, &mut f, 62.0).changed() {
		cx.go(f);
	}
	let preview = cx.s.doc.active_scene().use_preview_range;
	if crate::widgets::icon_button(ui, icon::TIMER, preview).on_hover_text(tr("Preview range")).clicked() {
		cx.set("scene/use_preview_range", &Value::Bool(!preview));
	}
	for (p, l, v) in [(if preview { "scene/preview_start" } else { "scene/frame_start" }, "Start", a), (if preview { "scene/preview_end" } else { "scene/frame_end" }, "End", b)] {
		let mut x = v as f64;
		if (Num { int: true, prefix: tr(l), ..Default::default() }).show(ui, &mut x, 92.0).changed() {
			cx.set(p, &Value::Int(x as i64));
		}
	}
	let mut on = cx.prefs.sound;
	let i = if on { icon::SPEAKER_HIGH } else { icon::SPEAKER_SLASH };
	if toggle(ui, &mut on, i, "Sound while playing") {
		cx.prefs.sound = on;
	}
	if on {
		let mut on = cx.prefs.scrub;
		if toggle(ui, &mut on, icon::EAR, "Sound while the playhead is moved") {
			cx.prefs.scrub = on;
		}
	}
}
/// Seconds as minutes, seconds and hundredths.
pub fn clock(s: f64) -> String {
	let c = (s.max(0.0) * 100.0).round() as u64;
	let (h, m) = (c / 360_000, c / 6000 % 60);
	if h > 0 { format!("{h}:{m:02}:{:02}.{:02}", c / 100 % 60, c % 100) } else { format!("{m}:{:02}.{:02}", c / 100 % 60, c % 100) }
}
/// To the next key of what is selected, forwards or backwards.
pub fn jump(cx: &mut Cx, dir: i32) {
	let d = &cx.s.doc;
	let now = cx.time();
	let mut to: Option<f64> = None;
	for (of, bones) in keys::shown(&cx.s) {
		let Some(x) = d.anim(of) else { continue };
		let Some(a) = d.actions.get(x.action) else { continue };
		let (slope, shift) = keys::timing(x);
		let f = now * slope + shift;
		for c in &a.curves {
			if c.path.starts_with("pose/") && bones.as_ref().is_some_and(|b| r3d_core::reflect::split(&c.path).get(1).is_some_and(|n| !b.contains(n))) {
				continue;
			}
			let k = if (dir > 0) == (slope > 0.0) { c.keys.get(c.keys.partition_point(|k| k.frame <= f + 0.005)) } else { c.keys.partition_point(|k| k.frame < f - 0.005).checked_sub(1).map(|i| &c.keys[i]) };
			if let Some(k) = k {
				let t = (k.frame - shift) / slope;
				to = Some(to.map_or(t, |o| if dir > 0 { o.min(t) } else { o.max(t) }));
			}
		}
	}
	for id in crate::sketch::active(cx).into_iter().map(|a| a.1) {
		// drawings are keys too
		let Some(d) = cx.s.doc.drawings.get(id) else { continue };
		for (i, l) in d.layers.iter().enumerate().filter(|l| l.1.visible) {
			let c = super::channels::Cel::new(r3d_core::Id::NONE, id, i, l);
			let t = l.frames.iter().map(|f| c.time(f.frame as f64)).filter(|t| if dir > 0 { *t > now + 0.005 } else { *t < now - 0.005 });
			if let Some(t) = if dir > 0 { t.min_by(f64::total_cmp) } else { t.max_by(f64::total_cmp) } {
				to = Some(to.map_or(t, |o| if dir > 0 { o.min(t) } else { o.max(t) }));
			}
		}
	}
	if let Some(t) = to {
		cx.go(t);
	}
}
/// Moving the playhead with the mouse on the ruler.
pub fn scrub(cx: &mut Cx, ui: &Ui, resp: &egui::Response, s: &Scale, right: bool) {
	if (right || resp.dragged_by(egui::PointerButton::Primary) || resp.clicked() || resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down()))
		&& let Some(p) = ui.input(|i| i.pointer.latest_pos())
	{
		let f = s.frame(resp.rect, p.x);
		cx.go(if ui.input(|i| i.modifiers.shift) && !right { (f * 100.0).round() / 100.0 } else { f.round() });
	}
}

impl Editor for Timeline {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		let owner = ui.scope_id().with("sheet");
		header(ui, |ui| {
			transport(cx, ui);
			ui.separator();
			menu_bar(cx, ui, owner, &[("Marker", "Marker"), ("Key", "Key")]);
			let mut on = cx.prefs.snap_frames;
			if toggle(ui, &mut on, icon::MAGNET, "Snap to whole frames (hold Ctrl to invert)") {
				cx.prefs.snap_frames = on;
			}
		});
		self.sheet.ui(cx, ui);
	}
	fn save(&self) -> Json {
		Json::Null
	}
}
