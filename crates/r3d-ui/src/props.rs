//! Fields for properties, made from what the property says about itself: type, unit, limits, choices.
use crate::cx::{Cx, Motion};
use crate::i18n::{fold, tr, tr_in};
use crate::theme::{self, AXES};
use crate::widgets::{self, RightMenu as _, combo};
use egui::{Align, Atom, AtomExt as _, Color32, CornerRadius, DragValue, Layout, Rect, Response, RichText, Sense, Shape, TextEdit, Ui, Vec2};
use egui_phosphor::regular as icon;
use r3d_core::{DataKind, PropInfo, PropKind, Value, reflect::seg};
use serde_json::{Map, Value as Json, json};

/// Height of a field; smaller or larger where the style is scaled, as on the canvas of the node editor.
fn high(ui: &Ui) -> f32 {
	ui.spacing().interact_size.y
}

/// Number field. `bar` fills it like a slider between the limits.
#[derive(Default)]
pub struct Num<'a> {
	pub unit: &'a str,
	pub min: Option<f64>,
	pub max: Option<f64>,
	pub step: Option<f64>,
	pub int: bool,
	pub prefix: &'a str,
	pub fill: Option<Color32>,
	/// text inside the field on its left, and its colour
	pub label: &'a str,
	pub tone: Option<Color32>,
}
/// Letters of the parts of a vector, each in the colour of its axis.
pub const PARTS: [(&str, Option<Color32>); 4] = [("X", Some(AXES[0])), ("Y", Some(AXES[1])), ("Z", Some(AXES[2])), ("W", Some(theme::DIM))];
impl<'a> Num<'a> {
	pub fn of(i: &'a PropInfo) -> Num<'a> {
		Num { unit: &i.unit, min: i.min, max: i.max, step: i.step, int: i.kind == PropKind::Int, ..Default::default() }
	}
	pub fn show(&self, ui: &mut Ui, v: &mut f64, w: f32) -> Response {
		let k = if self.unit == "angle" { 180.0 / std::f64::consts::PI } else { 1.0 };
		let mut x = *v * k;
		let (lo, hi) = (self.min.map(|m| m * k), self.max.map(|m| m * k));
		let bar = match (lo, hi) {
			(Some(a), Some(b)) if !self.int && b - a <= 10.0 && b > a => Some((a, b)),
			_ => None,
		};
		let speed = self.step.map(|s| s * k).unwrap_or(if self.int {
			0.12
		} else if let Some((a, b)) = bar {
			(b - a) / w.max(40.0) as f64
		} else if self.unit == "angle" {
			0.5
		} else {
			(x.abs() * 0.01).clamp(0.002, 1000.0)
		});
		let suffix = match self.unit {
			"angle" => "°",
			"percent" => " %",
			"temperature" => " K",
			"power" => " W",
			"stops" => " EV",
			"time" => "",
			_ => "",
		};
		ui.scope(|ui| {
			let back = ui.painter().add(Shape::Noop);
			// the bar of a coloured field has the colour too
			let (fill, full) = match self.fill {
				Some(c) if bar.is_some() => (blend(c, Color32::BLACK, 0.4), blend(c, Color32::WHITE, 0.1)),
				c => (c.unwrap_or(theme::FIELD), theme::BAR),
			};
			let states = &mut ui.visuals_mut().widgets;
			for s in [&mut states.inactive, &mut states.hovered] {
				s.weak_bg_fill = Color32::TRANSPARENT;
				s.bg_fill = Color32::TRANSPARENT;
			}
			let int = self.int;
			let mut d = DragValue::new(&mut x)
				.speed(speed)
				.suffix(suffix)
				.clamp_existing_to_range(false)
				.range(lo.unwrap_or(f64::NEG_INFINITY)..=hi.unwrap_or(f64::INFINITY))
				.custom_parser(|s| r3d_anim::expr::eval(&s.replace(',', ".").replace('°', ""), &|_| None).ok())
				.custom_formatter(move |v, _| if int { format!("{v:.0}") } else { number(v) })
				.update_while_editing(false);
			if !self.label.is_empty() {
				d = d.prefix((Atom::from(RichText::new(self.label).color(self.tone.unwrap_or(theme::TEXT))).atom_shrink(true), Atom::grow()));
			} else if !self.prefix.is_empty() {
				d = d.prefix(format!("{} ", self.prefix));
			}
			let round = ui.visuals().widgets.inactive.corner_radius;
			let mut r = ui.add_sized([w, high(ui)], d);
			// only the left button drags values: the others belong to what is around the field
			if r.dragged() && !r.dragged_by(egui::PointerButton::Primary) {
				r.flags.remove(egui::response::Flags::CHANGED);
			}
			let rect = r.rect;
			let hot = r.hovered() && !r.has_focus();
			let fill = if hot { blend(fill, Color32::WHITE, 0.06) } else { fill };
			let mut shapes = vec![Shape::rect_filled(rect, round, fill)];
			if let Some((a, b)) = bar.filter(|_| !r.has_focus()) {
				let t = ((x - a) / (b - a)).clamp(0.0, 1.0) as f32;
				if t > 0.0 {
					let part = Rect::from_min_max(rect.min, egui::pos2(rect.left() + rect.width() * t, rect.bottom()));
					// straight where it ends inside the field
					let end = if part.right() > rect.right() - round.ne as f32 { round.ne } else { 0 };
					shapes.push(Shape::rect_filled(part, CornerRadius { ne: end, se: end, ..round }, if hot { blend(full, Color32::WHITE, 0.08) } else { full }));
				}
			}
			ui.painter().set(back, Shape::Vec(shapes));
			if r.changed() {
				*v = x / k;
				if self.int {
					*v = v.round();
				}
			}
			r
		})
		.inner
	}
}
/// Short and exact enough: 5 significant digits.
pub fn number(v: f64) -> String {
	let a = v.abs();
	let d = if a == 0.0 || a >= 1000.0 { 1 } else if a >= 10.0 { 2 } else if a >= 0.01 { 4 } else { 6 };
	let s = format!("{v:.d$}");
	let s = s.trim_end_matches('0');
	let s = if s.ends_with('.') { format!("{s}0") } else { s.into() };
	if s == "-0.0" { "0.0".into() } else { s }
}
pub fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
	let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
	Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// A quiet text in a place that is already taken; what is too long ends in dots.
fn caption(ui: &mut Ui, r: egui::Rect, label: &str) {
	ui.new_child(egui::UiBuilder::new().id_salt("caption").max_rect(r).layout(Layout::left_to_right(Align::Center))).add(egui::Label::new(RichText::new(label).color(theme::DIM)).truncate());
}
/// Label on the left, `add` on the right.
pub fn labelled<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui, f32) -> R) -> (R, Response) {
	let w = ui.available_width();
	let left = (w * 0.40).clamp(60.0, 190.0);
	ui.horizontal(|ui| {
		ui.spacing_mut().item_spacing.x = 6.0;
		let (r, resp) = ui.allocate_exact_size(Vec2::new(left, high(ui)), Sense::hover());
		caption(ui, r, label);
		let w = ui.available_width().max(40.0);
		// what is too long ends in dots and does not widen the panel
		ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
		(add(ui, w), resp)
	})
	.inner
}
/// The parts of a vector beside each other, under their label where there is no room beside it. Gives the part that was
/// changed; `each` hears of the field of every part.
pub fn vector(ui: &mut Ui, label: &str, base: &Num, v: &mut [f64], fills: [Option<Color32>; 4], each: impl FnMut(usize, &Response)) -> Option<usize> {
	vector_as(ui, label, base, v, fills, [0, 1, 2, 3], each)
}
fn vector_as(ui: &mut Ui, label: &str, base: &Num, v: &mut [f64], fills: [Option<Color32>; 4], letters: [usize; 4], mut each: impl FnMut(usize, &Response)) -> Option<usize> {
	let n = v.len();
	let mut hit = None;
	let mut fields = |ui: &mut Ui, w: f32| {
		ui.spacing_mut().item_spacing.x = 4.0;
		let one = ((w - 4.0 * (n - 1) as f32) / n as f32).max(20.0);
		for (i, x) in v.iter_mut().enumerate() {
			let (label, tone) = PARTS[letters[i.min(3)]];
			let f = Num { label, tone, fill: fills[i.min(3)], ..*base };
			let r = f.show(ui, x, one);
			if r.changed() {
				hit = Some(i);
			}
			each(i, &r);
		}
	};
	if ui.available_width() * 0.6 / n as f32 > 78.0 {
		labelled(ui, label, |ui, w| fields(ui, w));
	} else {
		ui.vertical(|ui| {
			ui.spacing_mut().item_spacing.y = 1.0;
			if !label.is_empty() {
				let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), Sense::hover());
				caption(ui, r, label);
			}
			ui.horizontal(|ui| fields(ui, ui.available_width()));
		});
	}
	hit
}

/// Value to show: animated properties as they are at this frame.
pub fn current(cx: &mut Cx, path: &str, motion: Option<Motion>) -> Option<Value> {
	if motion.is_some() {
		// the edit of the video editor needs no surfaces
		let s = if path.starts_with("scene/") { cx.placed() } else { cx.scene() };
		if let Ok(v) = s.doc.get_value(path) {
			return Some(v);
		}
	}
	cx.s.doc.get_value(path).ok()
}
pub fn tint(m: Option<Motion>) -> Option<Color32> {
	m.map(|m| match m {
		Motion::Animated => theme::ANIMATED,
		Motion::Keyed => theme::KEYED,
		Motion::Driven => theme::DRIVEN,
	})
}

/// Show by the colour of a widget that something moves the property.
fn tinted<R>(ui: &mut Ui, m: Option<Motion>, add: impl FnOnce(&mut Ui) -> R) -> R {
	let Some(c) = tint(m) else { return add(ui) };
	ui.scope(|ui| {
		let w = &mut ui.visuals_mut().widgets;
		for w in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
			(w.bg_fill, w.weak_bg_fill) = (c, c);
		}
		add(ui)
	})
	.inner
}
/// A dot in front of a switch that something moves: it has no ground that could show it.
fn moved_mark(ui: &mut Ui, m: Option<Motion>, add: impl FnOnce(&mut Ui) -> Response) -> Response {
	let r = add(ui);
	if let Some(c) = tint(m) {
		ui.painter().circle_filled(egui::pos2(r.rect.right() - 34.0, r.rect.center().y), 3.5, blend(c, Color32::WHITE, 0.35));
	}
	r
}
/// Text field that is finished with Enter or by leaving it. True then, when it was changed.
pub fn text(ui: &mut Ui, id: &str, s: &mut String, w: f32) -> (Response, bool) {
	let key = ui.scope_id().with(id);
	let mut t: String = ui.data(|d| d.get_temp(key)).unwrap_or_else(|| s.clone());
	let r = ui.add_sized([w, high(ui)], TextEdit::singleline(&mut t).id(key.with("field")).align(egui::Align2::LEFT_CENTER));
	if r.has_focus() {
		ui.data_mut(|d| d.insert_temp(key, t));
		return (r, false);
	}
	ui.data_mut(|d| d.remove::<String>(key));
	if r.lost_focus() && t != *s && !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
		*s = t;
		return (r, true);
	}
	(r, false)
}

/// The same as a title that can be written over: no ground until the pointer is on it.
pub fn name(ui: &mut Ui, id: &str, s: &mut String, w: f32) -> (Response, bool) {
	let back = ui.painter().add(Shape::Noop);
	let (r, new) = ui.scope(|ui| {
		ui.visuals_mut().extreme_bg_color = Color32::TRANSPARENT;
		ui.visuals_mut().text_edit_bg_color = Some(Color32::TRANSPARENT);
		ui.style_mut().override_font_id = Some(egui::FontId::new(12.5, theme::medium()));
		text(ui, id, s, w)
	}).inner;
	if r.has_focus() || r.hovered() {
		ui.painter().set(back, Shape::rect_filled(r.rect, theme::ROUND, if r.has_focus() { theme::INPUT } else { theme::FIELD }));
	}
	(r, new)
}
/// A row for the property at `path`. True when it was changed.
pub fn row(cx: &mut Cx, ui: &mut Ui, path: &str, info: &PropInfo) -> bool {
	// which kind it is says the field below it
	let label = tr_in(path, if path.contains("/rotation_") && matches!(info.kind, PropKind::Vec(_) | PropKind::Quat) { "Rotation" } else { &info.label }).to_string();
	let motion = cx.curve_of(path);
	let mut changed = false;
	match &info.kind {
		PropKind::Vec(_) | PropKind::Quat if !info.color => {
			let Some(v) = current(cx, path, motion) else { return false };
			let mut a = v.vec4().to_array();
			let order: &[usize] = match &info.kind {
				PropKind::Vec(n) => &[0, 1, 2, 3][..(*n as usize).min(4)],
				_ => &[3, 0, 1, 2],
			};
			let subs: Vec<String> = order.iter().map(|i| format!("{path}/{i}")).collect();
			let mut x: Vec<f64> = order.iter().map(|i| a[*i] as f64).collect();
			let mut fills = [None; 4];
			if motion.is_some() {
				fills.iter_mut().zip(&subs).for_each(|(f, s)| *f = tint(cx.curve_of(s)));
			}
			let letters = if order.len() == 4 && order[0] == 3 { [3, 0, 1, 2] } else { [0, 1, 2, 3] };
			let mut fields = Vec::new();
			let hit = vector_as(ui, &label, &Num::of(info), &mut x, fills, letters, |i, r| fields.push((i, r.clone())));
			if let Some(i) = hit {
				a[order[i]] = x[i] as f32;
				cx.set(&subs[i], &Value::Float(a[order[i]] as f64));
				changed = true;
			}
			for (i, r) in fields {
				context(cx, &r.on_hover_text(hover(info, &subs[i])), &subs[i], path);
			}
		}
		PropKind::Struct | PropKind::List | PropKind::Map => {
			let empty = cx.s.doc.describe(path).is_ok_and(|l| l.is_empty());
			if !empty {
				widgets::fold(label).id_salt(path).show(ui, |ui| changed = all(cx, ui, path, &[]));
			}
		}
		PropKind::Matrix => {}
		PropKind::Bool => {
			let Some(v) = current(cx, path, motion) else { return false };
			let mut b = v.as_bool().unwrap_or(false);
			let r = tinted(ui, motion, |ui| moved_mark(ui, motion, |ui| widgets::check(ui, &mut b, &label)));
			if r.changed() {
				cx.set(path, &Value::Bool(b));
				changed = true;
			}
			context(cx, &r.on_hover_text(hover(info, path)), path, path);
		}
		_ => {
			let Some(v) = current(cx, path, motion) else { return false };
			let (r, _) = labelled(ui, &label, |ui, w| field(cx, ui, path, info, v, motion, w));
			if let Some((r, new)) = r {
				if let Some(n) = new {
					if info.kind == PropKind::Str {
						// a name takes everything along that uses it
						cx.run("prop.set", json!({ "path": path, "value": n.as_str().unwrap_or("") }));
					} else {
						cx.set(path, &n);
					}
					changed = true;
				}
				context(cx, &r.on_hover_text(hover(info, path)), path, path);
			}
		}
	}
	changed
}
fn hover(i: &PropInfo, path: &str) -> String {
	if i.desc.is_empty() { path.to_string() } else { format!("{}\n{path}", tr(&i.desc)) }
}

/// The field alone. Returns its response and the new value.
pub fn field(cx: &mut Cx, ui: &mut Ui, path: &str, info: &PropInfo, v: Value, motion: Option<Motion>, w: f32) -> Option<(Response, Option<Value>)> {
	Some(match &info.kind {
		PropKind::Float | PropKind::Int => {
			let mut x = v.as_f64().unwrap_or(0.0);
			let r = Num { fill: tint(motion), ..Num::of(info) }.show(ui, &mut x, w);
			let n = r.changed().then(|| if info.kind == PropKind::Int { Value::Int(x as i64) } else { Value::Float(x) });
			(r, n)
		}
		PropKind::Vec(n) if info.color => {
			let a = v.vec4().to_array();
			let (r, c) = color(ui, a, *n == 4, w);
			if let Some(c) = tint(motion) {
				ui.painter().rect_stroke(r.rect, 2.0, egui::Stroke::new(2.0, blend(c, Color32::WHITE, 0.25)), egui::StrokeKind::Inside);
			}
			(r, c.map(|c| if *n == 4 { Value::from(glam::Vec4::from(c)) } else { Value::from(glam::Vec3::new(c[0], c[1], c[2])) }))
		}
		PropKind::Str => {
			let mut s = v.as_str().unwrap_or("").to_string();
			let l = words(&info.desc);
			if !l.is_empty() {
				let l: Vec<(String, String)> = l.into_iter().map(|x| (x.clone(), nice(&x))).collect();
				let (r, n) = choice_in(ui, path, path, &s, &l, w);
				return Some((r, n.map(Value::Str)));
			}
			if let Some(l) = crate::editors::rig_panels::names_for(cx, path) {
				let (r, n) = pick_name(ui, path, &s, l, w);
				return Some((r, n.map(|n| Value::Str(n.unwrap_or_default()))));
			}
			let Some(folder) = on_disk(path) else {
				let (r, done) = text(ui, path, &mut s, w);
				return Some((r, done.then_some(Value::Str(s))));
			};
			let (r, mut done) = text(ui, path, &mut s, w - 28.0);
			if crate::widgets::icon_button(ui, icon::FOLDER_OPEN, false).on_hover_text(tr(if folder { "Choose a Folder" } else { "Choose a File" })).clicked() {
				let home = cx.s.path.as_ref().and_then(|p| p.parent()).map(|p| p.to_path_buf());
				let mut d = crate::dialog::Files::new(tr(&info.label));
				if let Some(h) = &home {
					d = d.directory(h);
				}
				if let Some(p) = if folder { d.folder() } else { d.open() } {
					// what lies beside the project moves with it
					s = match home.and_then(|h| p.strip_prefix(h).ok().map(|p| p.to_path_buf())) {
						Some(p) => format!("//{}", p.display()),
						None => p.display().to_string(),
					}
					.replace('\\', "/");
					if folder {
						s.push('/');
					}
					done = true;
				}
			}
			(r, done.then_some(Value::Str(s)))
		}
		PropKind::Enum(o) => {
			let now = v.as_str().unwrap_or("").to_string();
			let (r, n) = tinted(ui, motion, |ui| choice_in(ui, path, path, &now, o, w));
			(r, n.map(Value::Str))
		}
		PropKind::Ref(k) => {
			let (r, n) = reference(cx, ui, path, *k, &v, w);
			(r, n)
		}
		PropKind::Any => match &v {
			Value::Ref(k) => {
				let k = k.kind;
				let (r, n) = reference(cx, ui, path, k, &v, w);
				(r, n)
			}
			_ => return None,
		},
		_ => return None,
	})
}
/// Text that names something on the disk; true for a folder.
fn on_disk(path: &str) -> Option<bool> {
	match path.rsplit('/').next()? {
		"output" | "bake" => Some(true),
		"lut" | "file" => Some(false),
		"path" if !path.contains("/anim/") => Some(false),
		_ => None,
	}
}
/// Colour button with a picker; numbers are scene-linear.
pub fn color(ui: &mut Ui, mut c: [f32; 4], alpha: bool, w: f32) -> (Response, Option<[f32; 4]>) {
	let r = ui
		.scope(|ui| {
			ui.spacing_mut().interact_size = Vec2::new(w, high(ui));
			if alpha {
				ui.color_edit_button_rgba_unmultiplied(&mut c)
			} else {
				let mut x = [c[0], c[1], c[2]];
				let r = ui.color_edit_button_rgb(&mut x);
				(c[0], c[1], c[2]) = (x[0], x[1], x[2]);
				r
			}
		})
		.inner;
	let n = r.changed().then_some(c);
	(r, n)
}
pub fn choice(ui: &mut Ui, id: impl egui::AsIdSalt, now: &str, options: &[(String, String)], w: f32) -> (Response, Option<String>) {
	choice_in(ui, "", id, now, options, w)
}
/// The same where words may mean something else, see `tr_in`.
pub fn choice_in(ui: &mut Ui, place: &str, id: impl egui::AsIdSalt, now: &str, options: &[(String, String)], w: f32) -> (Response, Option<String>) {
	let mut new = None;
	let label = options.iter().find(|o| o.0 == now).map_or(now, |o| o.1.as_str());
	// a few short words stand beside each other: nothing has to be opened to see them
	if (2..=3).contains(&options.len()) && options.iter().any(|o| o.0 == now) {
		let font = egui::TextStyle::Body.resolve(ui.style());
		let need = options.iter().map(|o| ui.painter().layout_no_wrap(tr_in(place, &o.1).into(), font.clone(), theme::TEXT).size().x + 12.0).fold(0.0, f32::max) * options.len() as f32 + 6.0;
		if need <= w {
			return parts(ui, place, now, options, w);
		}
	}
	let r = combo(id).width(w).truncate().selected_text(tr_in(place, label)).show_ui(ui, |ui| {
		for (k, l) in options {
			if ui.selectable_label(k == now, tr_in(place, l)).clicked() {
				new = Some(k.clone());
			}
		}
	});
	(r.response, new)
}
fn parts(ui: &mut Ui, place: &str, now: &str, options: &[(String, String)], w: f32) -> (Response, Option<String>) {
	let mut new = None;
	let (all, whole) = ui.allocate_exact_size(Vec2::new(w, high(ui)), Sense::hover());
	ui.painter().rect_filled(all, theme::ROUND, theme::INPUT);
	let one = (w - 4.0) / options.len() as f32;
	let mut sum = whole;
	for (i, (k, l)) in options.iter().enumerate() {
		let r = Rect::from_min_size(all.min + Vec2::new(2.0 + one * i as f32, 2.0), Vec2::new(one, all.height() - 4.0));
		let resp = ui.interact(r, sum.id.with(i), Sense::click());
		let on = k == now;
		let text = tr_in(place, l);
		resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), on, text));
		if on || resp.hovered() {
			ui.painter().rect_filled(r, theme::ROUND - 2, if on { theme::TINT } else { theme::FIELD });
		}
		ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, text, egui::TextStyle::Body.resolve(ui.style()), if on { theme::ACCENT } else if resp.hovered() { theme::TEXT } else { theme::DIM });
		if resp.clicked() && !on {
			new = Some(k.clone());
		}
		let id = sum.id;
		sum = sum.union(resp);
		sum.id = id;
	}
	(sum, new)
}
/// Pick a datablock: list with a search field, new, unlink.
pub fn reference(cx: &mut Cx, ui: &mut Ui, id: &str, kind: DataKind, v: &Value, w: f32) -> (Response, Option<Value>) {
	let name = v.as_ref().and_then(|r| cx.s.doc.name_of(r)).unwrap_or("").to_string();
	let (r, n) = pick_name(ui, id, &name, cx.s.doc.names(kind), w);
	(r, n.map(|n| n.map_or(Value::None, Value::Str)))
}
/// Pick one of many names: list with a search field, unlink. Some(None) = nothing any more.
pub fn pick_name(ui: &mut Ui, id: &str, name: &str, mut l: Vec<String>, w: f32) -> (Response, Option<Option<String>>) {
	let mut new = None;
	let r = ui.horizontal(|ui| {
		ui.spacing_mut().item_spacing.x = 1.0;
		let has = !name.is_empty();
		let room = w - if has { 26.0 } else { 0.0 };
		// a long name must not push the rest out of the panel
		let mut ui2 = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(ui.cursor().min, Vec2::new(room, high(ui)))).layout(Layout::left_to_right(Align::Center)));
		let r = combo((id, "ref")).width(room).truncate().selected_text(name).show_ui(&mut ui2, |ui| {
			let key = ui.scope_id().with("search");
			let mut q: String = ui.data(|d| d.get_temp(key)).unwrap_or_default();
			if l.len() > 8 {
				let r = ui.add(TextEdit::singleline(&mut q).hint_text(tr("Search")));
				if !r.has_focus() && q.is_empty() {
					r.request_focus();
				}
				ui.data_mut(|d| d.insert_temp(key, q.clone()));
			}
			l.sort_by_key(|n| n.to_lowercase());
			let q = fold(&q);
			for n in l.into_iter().filter(|n| q.is_empty() || fold(n).contains(&q)).take(400) {
				if ui.selectable_label(n == name, &n).clicked() {
					new = Some(Some(n));
				}
			}
		});
		ui.advance_cursor_after_rect(r.response.rect);
		if has && ui.add(egui::Button::new(icon::X).min_size(Vec2::new(19.0, high(ui)))).on_hover_text(tr("Unlink")).clicked() {
			new = Some(None);
		}
		r.response
	});
	(r.inner, new)
}

/// What a right click on a property offers. `whole` is the vector `path` belongs to.
pub fn context(cx: &mut Cx, r: &Response, path: &str, whole: &str) {
	if r.hovered() && !r.has_focus() && r.ctx.input(|i| i.key_pressed(egui::Key::I) && i.modifiers.is_none()) {
		cx.begin("Insert Keyframe");
		cx.key(whole);
	}
	r.right_menu(|ui| {
		ui.set_min_width(190.0);
		let item = |ui: &mut Ui, t: &str| ui.button(tr(t)).clicked();
		if cx.s.reg.get("anim.insert_key").is_some() {
			if item(ui, "Insert Keyframe") {
				cx.begin("Insert Keyframe");
				cx.key(whole);
			}
			if path != whole && item(ui, "Insert Single Keyframe") {
				cx.begin("Insert Keyframe");
				cx.key(path);
			}
			let f = cx.time();
			if cx.curve_of(whole).is_some() {
				if item(ui, "Delete Keyframe") {
					cx.run("anim.delete_key", json!({ "paths": [whole], "frame": f }));
				}
				if item(ui, "Clear Animation") {
					cx.run("anim.clear", json!({ "paths": [whole] }));
				}
			}
			if cx.curve_of(path) == Some(Motion::Driven) {
				if item(ui, "Edit Driver") {
					cx.show_editor = Some("drivers");
				}
				if item(ui, "Remove Driver") {
					cx.run("driver.remove", json!({ "paths": [path] }));
				}
			} else if item(ui, "Add Driver") {
				// it starts out as the value it has
				let v = cx.s.doc.get_value(path).ok().and_then(|v| v.as_f64()).unwrap_or(0.0);
				if cx.run("driver.add", json!({ "path": path, "expression": number(v) })).is_some() {
					cx.show_editor = Some("drivers");
				}
			}
			ui.separator();
		}
		if item(ui, "Copy Value") {
			let v = cx.s.doc.get_json(whole).unwrap_or(Json::Null).to_string();
			ui.ctx().copy_text(v);
		}
		if item(ui, "Copy Property Path") {
			ui.ctx().copy_text(path.into());
		}
	});
}

/// Rows for some fields of a thing. Names that do not exist are left out.
pub fn rows(cx: &mut Cx, ui: &mut Ui, path: &str, names: &[&str]) -> bool {
	let Ok(l) = cx.s.doc.describe(path) else { return false };
	let mut c = false;
	for n in names {
		if let Some(i) = l.iter().find(|i| i.name == *n) {
			c |= row(cx, ui, &format!("{path}/{}", seg(n)), i);
		}
	}
	c
}
/// Rows for everything below a path, except `skip`.
pub fn all(cx: &mut Cx, ui: &mut Ui, path: &str, skip: &[&str]) -> bool {
	let Ok(l) = cx.s.doc.describe(path) else { return false };
	let mut c = false;
	for mut i in l.into_iter().filter(|i| !skip.contains(&i.name.as_str()) && !i.readonly) {
		// names a person has given stay as they are
		if !path.ends_with("/props") && i.label == i.name && i.name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
			i.label = nice(&i.name);
		}
		c |= row(cx, ui, &format!("{path}/{}", seg(&i.name)), &i);
	}
	c
}
/// Parameters of a modifier, constraint or node by its definition.
pub fn params(cx: &mut Cx, ui: &mut Ui, path: &str, d: &r3d_core::Def) -> bool {
	let mut c = false;
	let now = match cx.s.doc.get_value(path) {
		Ok(Value::Map(m)) => m,
		_ => Default::default(),
	};
	let now: r3d_core::PropMap = now.into_iter().collect();
	for p in d.props.iter().filter(|p| p.visible(&with_defaults(d, &now))) {
		if let Some(k) = p.name.strip_suffix("subtarget")
			&& !["target", "object"].iter().any(|t| matches!(now.get(&format!("{k}{t}")), Some(Value::Ref(_))))
		{
			// a part of nothing
			continue;
		}
		let q = format!("{path}/{}", seg(&p.name));
		let mut i = p.info();
		if i.label.to_lowercase() == p.name.replace('_', " ") {
			// written like the labels of all other fields
			i.label = nice(&p.name);
		}
		i.label = tr_in(&d.id, &i.label).to_string();
		if matches!(p.default, Value::List(_)) {
			// curves are drawn, matrices are nobody's business
			if d.props.iter().filter(|p| matches!(p.default, Value::List(_))).nth(1).is_some() {
				ui.label(egui::RichText::new(&i.label).color(theme::DIM));
			}
			c |= crate::editors::modifiers::curve(cx, ui, &q, &i, now.get(&p.name).unwrap_or(&p.default)).unwrap_or(false);
			continue;
		}
		if now.contains_key(&p.name) {
			c |= row(cx, ui, &q, &i);
			continue;
		}
		// not set yet: show the default, write it on the first change
		c |= loose(cx, ui, &q, &i, p.default.clone());
	}
	c
}
/// A row for something that may not be there yet, with the value it has now.
pub fn loose(cx: &mut Cx, ui: &mut Ui, path: &str, i: &PropInfo, v: Value) -> bool {
	if let PropKind::Vec(n) = i.kind
		&& !i.color
	{
		let mut a: Vec<f64> = v.vec4().to_array()[..(n as usize).min(4)].iter().map(|x| *x as f64).collect();
		let hit = vector(ui, tr_in(path, &i.label), &Num::of(i), &mut a, [None; 4], |_, _| {}).is_some();
		if hit {
			cx.set(path, &Value::List(a.iter().map(|x| Value::Float(*x)).collect()).cast_like(&v).unwrap_or(v));
		}
		return hit;
	}
	if i.kind == PropKind::Bool {
		let mut b = v.as_bool().unwrap_or(false);
		let hit = widgets::check(ui, &mut b, tr_in(path, &i.label)).on_hover_text(tr(&i.desc)).changed();
		if hit {
			cx.set(path, &Value::Bool(b));
		}
		return hit;
	}
	let (r, _) = labelled(ui, tr_in(path, &i.label), |ui, w| field(cx, ui, path, i, v, None, w));
	let Some((r, new)) = r else { return false };
	r.on_hover_text(hover(i, path));
	if let Some(n) = &new {
		cx.set(path, n);
	}
	new.is_some()
}
fn with_defaults(d: &r3d_core::Def, m: &r3d_core::PropMap) -> r3d_core::PropMap {
	let mut o: r3d_core::PropMap = d.props.iter().map(|p| (p.name.clone(), p.default.clone())).collect();
	o.extend(m.iter().map(|(k, v)| (k.clone(), v.clone())));
	o
}

/// Where the last form has put the field of a parameter, for whoever drives the window without looking at it.
pub fn field_id(name: &str) -> egui::Id {
	egui::Id::unique(("field", name))
}
/// Have the names ready that parameters of a command can take (`"format": "objects"`), for the form that comes next.
pub fn offer(cx: &Cx, schema: &Json) {
	for k in schema["properties"].as_object().into_iter().flat_map(|p| p.values()).filter_map(|p| p["format"].as_str()) {
		if let Some(d) = DataKind::from_root(k) {
			cx.ctx.data_mut(|m| m.insert_temp(egui::Id::unique(("names", k)), cx.s.doc.names(d)));
		}
	}
}
/// Fields for the parameters of a command, from its schema. True when something changed.
pub fn form(ui: &mut Ui, schema: &Json, p: &mut Map<String, Json>) -> bool {
	let Some(props) = schema["properties"].as_object() else { return false };
	let l: Vec<&str> = props.keys().map(|k| k.as_str()).collect();
	fields(ui, schema, p, &l)
}
/// The same for some of the parameters, in this order.
pub fn fields(ui: &mut Ui, schema: &Json, p: &mut Map<String, Json>, names: &[&str]) -> bool {
	let mut changed = false;
	for name in names.iter().copied() {
		// the graph an editor has filled in already
		if name == "tree" && p.contains_key(name) {
			continue;
		}
		let Some(s) = schema["properties"].get(name) else { continue };
		let s = resolve(schema, s);
		let doc = s["description"].as_str().unwrap_or("").to_string();
		let label = tr_in(name, &nice(name)).to_string();
		let default = s.get("default").cloned().unwrap_or(Json::Null);
		let now = p.get(name).cloned().unwrap_or(default);
		let ty = kind(&s);
		let new: Option<Json> = match ty {
			"boolean" => {
				let mut b = now.as_bool().unwrap_or(false);
				widgets::check(ui, &mut b, &label).on_hover_text(tr(&doc)).changed().then(|| b.into())
			}
			"number" | "integer" => {
				let mut x = now.as_f64().unwrap_or(0.0);
				let int = ty == "integer";
				let n = Num { int, min: s["minimum"].as_f64(), max: s["maximum"].as_f64().filter(|m| *m < 1e9), step: s["step"].as_f64(), unit: s["unit"].as_str().unwrap_or(""), ..Default::default() };
				labelled(ui, &label, |ui, w| n.show(ui, &mut x, w).on_hover_text(tr(&doc))).0.changed().then(|| if int { json!(x as i64) } else { json!(x) })
			}
			"enum" => {
				let o: Vec<(String, String)> = options(&s).into_iter().map(|o| (o.clone(), nice(&o))).collect();
				labelled(ui, &label, |ui, w| choice_in(ui, name, name, now.as_str().unwrap_or(""), &o, w)).0.1.map(Json::from)
			}
			"string" => {
				let mut t = now.as_str().unwrap_or("").to_string();
				if let Some(l) = s["format"].as_str().and_then(|k| ui.data(|d| d.get_temp::<Vec<String>>(egui::Id::unique(("names", k))))) {
					let n = labelled(ui, &label, |ui, w| pick_name(ui, name, &t, l, w)).0;
					n.0.on_hover_text(tr(&doc));
					n.1.map(|n| n.unwrap_or_default().into())
				} else {
				labelled(ui, &label, |ui, w| ui.add_sized([w, high(ui)], TextEdit::singleline(&mut t)).on_hover_text(tr(&doc))).0.changed().then(|| t.into())
				}
			}
			"vector" if s["format"] == "color" => {
				let c = [0, 1, 2].map(|i| now.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32);
				labelled(ui, &label, |ui, w| color(ui, [c[0], c[1], c[2], 1.0], false, w)).0.1.map(|c| json!(c[..3]))
			}
			"vector" => {
				let n = s["maxItems"].as_u64().unwrap_or(3) as usize;
				let mut a: Vec<f64> = (0..n).map(|i| now.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0)).collect();
				vector(ui, &label, &Num::default(), &mut a, [None; 4], |_, _| {}).map(|_| json!(a))
			}
			// lists and objects have no field of their own
			_ => None,
		};
		let row = ui.min_rect();
		ui.data_mut(|d| d.insert_temp(field_id(name), Rect::from_min_max(egui::pos2(row.left() + row.width() * 0.5, row.bottom() - high(ui)), row.max)));
		if let Some(v) = new {
			p.insert(name.into(), v);
			changed = true;
		}
	}
	changed
}
fn resolve(root: &Json, s: &Json) -> Json {
	let mut s = s.clone();
	for _ in 0..4 {
		let r = s["$ref"].as_str().or_else(|| s["allOf"][0]["$ref"].as_str()).or_else(|| s["anyOf"][0]["$ref"].as_str()).map(|r| r.trim_start_matches('#').to_string());
		let Some(t) = r.and_then(|r| root.pointer(&r)).cloned() else { break };
		let mut t = t;
		if let (Some(o), Some(d)) = (t.as_object_mut(), s.get("description")) {
			o.insert("description".into(), d.clone());
		}
		if let (Some(o), Some(d)) = (t.as_object_mut(), s.get("default")) {
			o.insert("default".into(), d.clone());
		}
		s = t;
	}
	s
}
/// Everything the parameters of a command can be set to.
pub fn all_choices(schema: &Json) -> Vec<String> {
	fn walk(j: &Json, out: &mut Vec<String>) {
		match j {
			Json::Object(o) => o.iter().for_each(|(k, v)| match v {
				Json::Array(l) if k == "enum" => out.extend(l.iter().filter_map(Json::as_str).map(String::from)),
				Json::String(s) if k == "const" => out.push(s.clone()),
				Json::String(s) if k == "description" => out.extend(words(s)),
				v => walk(v, out),
			}),
			Json::Array(l) => l.iter().for_each(|v| walk(v, out)),
			_ => {}
		}
	}
	let mut out = Vec::new();
	walk(schema, &mut out);
	out
}
/// What a text parameter of a command can be: from its type, or from a description like `left | right (the other side)`.
pub fn choices(schema: &Json, name: &str) -> Vec<String> {
	let s = resolve(schema, &schema["properties"][name]);
	let l = options(&s);
	if !l.is_empty() {
		return l;
	}
	words(s["description"].as_str().unwrap_or(""))
}
/// The words of `left | right (the other side)`.
pub fn words(d: &str) -> Vec<String> {
	let d = d.split_once(": ").filter(|x| !x.0.contains('|')).map_or(d, |x| x.1);
	d.split(" | ").filter(|_| d.contains(" | ")).map(|x| x.split([' ', '(', ',', '.']).next().unwrap_or("").to_string()).filter(|x| !x.is_empty()).collect()
}
fn options(s: &Json) -> Vec<String> {
	if let Some(e) = s["enum"].as_array() {
		return e.iter().filter_map(|x| x.as_str().map(String::from)).collect();
	}
	s["oneOf"].as_array().map(|l| l.iter().flat_map(|x| x["const"].as_str().map(String::from).into_iter().chain(options(x))).collect()).unwrap_or_default()
}
fn kind(s: &Json) -> &'static str {
	if !options(s).is_empty() {
		return "enum";
	}
	let t = match &s["type"] {
		Json::String(t) => t.as_str(),
		Json::Array(l) => l.iter().filter_map(|x| x.as_str()).find(|x| *x != "null").unwrap_or(""),
		_ => "",
	};
	match t {
		"boolean" => "boolean",
		"number" => "number",
		"integer" => "integer",
		"string" => "string",
		"array" if s["items"]["type"] == "number" && s["maxItems"].as_u64().is_some_and(|n| n <= 4) => "vector",
		_ => "",
	}
}
/// `edge_length` becomes `Edge Length`.
pub fn nice(s: &str) -> String {
	let one = |w: &str| match w {
		"uv" | "ao" | "id" | "fps" | "lut" | "ik" | "fk" | "lod" => w.to_uppercase(),
		"directx" => "DirectX".into(),
		_ => { let mut c = w.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() }
	};
	s.split('_').map(one).collect::<Vec<_>>().join(" ")
}
/// A line of a list: text on the left, as wide as said.
pub fn entry(ui: &mut Ui, on: bool, text: &str, w: f32, h: f32) -> Response {
	let r = ui.scope(|ui| ui.add_sized([w, h], egui::Button::selectable(on, ""))).inner;
	let c = if on { theme::ACCENT } else { theme::TEXT };
	ui.painter().with_clip_rect(r.rect.intersect(ui.clip_rect())).text(r.rect.left_center() + Vec2::X * 8.0, egui::Align2::LEFT_CENTER, text, egui::TextStyle::Body.resolve(ui.style()), c);
	r
}
/// The arrow of something that folds away: to the right when it is closed, down when it is open.
pub fn arrow(p: &egui::Painter, c: egui::Pos2, open: f32, k: Color32) {
	let r = egui::emath::Rot2::from_angle(open * std::f32::consts::FRAC_PI_2);
	let l = [(-1.8, -3.5), (1.8, 0.0), (-1.8, 3.5)].map(|(x, y)| c + r * Vec2::new(x, y));
	p.add(Shape::line(l.to_vec(), egui::Stroke::new(1.3, k)));
}
/// While this is true every panel is open: for looking through all of them.
pub(crate) const UNFOLDED: &str = "unfolded_all";
/// A card with a title that folds away.
pub fn panel(ui: &mut Ui, title: &str, open: bool, add: impl FnOnce(&mut Ui)) {
	let all = ui.data(|d| d.get_temp::<bool>(egui::Id::unique(UNFOLDED)).unwrap_or(false));
	let f = egui::Frame::new().fill(theme::CARD).stroke(egui::Stroke::new(1.0, theme::LINE)).corner_radius(theme::ROUND_CARD).inner_margin(egui::Margin::symmetric(10, 0));
	f.show(ui, |ui| {
		ui.set_width(ui.available_width());
		let id = ui.make_persistent_id(title);
		let mut st = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, open);
		if all {
			st.set_open(true);
		}
		if head(ui, st.openness(ui.ctx()), "", tr(title)).clicked() {
			st.toggle(ui);
		}
		st.show_body_unindented(ui, |ui| {
			add(ui);
			ui.add_space(9.0);
		});
	});
	ui.add_space(1.0);
}
/// First line of a card: arrow, sign, title. All of it folds the card.
pub fn head(ui: &mut Ui, openness: f32, sign: &str, title: &str) -> Response {
	let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
	resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), title));
	let c = if resp.hovered() { theme::BRIGHT } else { theme::TEXT };
	let p = ui.painter();
	arrow(p, egui::pos2(r.left() + 4.0, r.center().y), openness, if resp.hovered() { theme::TEXT } else { theme::DIM });
	let mut x = r.left() + 15.0;
	if !sign.is_empty() {
		p.text(egui::pos2(x + 7.0, r.center().y), egui::Align2::CENTER_CENTER, sign, egui::FontId::proportional(15.0), theme::DIM);
		x += 20.0;
	}
	p.with_clip_rect(r.intersect(ui.clip_rect())).text(egui::pos2(x, r.center().y), egui::Align2::LEFT_CENTER, title, egui::FontId::new(12.5, theme::medium()), c);
	resp
}
