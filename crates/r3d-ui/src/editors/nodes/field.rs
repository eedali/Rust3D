//! The lines of a node: names of sockets, values, colour ramps, curves, pictures, lists. The side panel and the properties
//! editor use the same widgets.
use super::canvas::{Draw, group_name, holds, info_of, part, path, value};
use crate::widgets::RightMenu as _;
use super::paint;
use crate::cx::Cx;
use crate::i18n::{node, tr};
use crate::props::{self, Num};
use crate::theme;
use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{Align, Align2, Color32, ColorImage, FontId, Layout, Pos2, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind, TextEdit, TextureOptions, Ui, UiBuilder, Vec2};
use egui_phosphor::regular as icon;
use glam::Vec4;
use r3d_core::defs::{Def, SocketDef, SocketKind};
use r3d_core::reflect::seg;
use r3d_core::{Id, Image, Node, NodeGroup, PropInfo, PropKind, Value};
use r3d_nodes::graph::{self, Row, What};
use r3d_nodes::tex;
use serde_json::json;

/// Kinds of sockets a person may choose for items and interfaces.
pub const KINDS: &[&str] = &["float", "int", "bool", "vector", "color", "rotation", "matrix", "string", "shader", "geometry", "object", "collection", "material", "image"];
/// Kinds that make sense in a graph.
pub fn kinds(k: r3d_core::TreeKind) -> Vec<(String, String)> {
	use r3d_core::TreeKind::*;
	let ok = |s: &str| match k {
		Shader => matches!(s, "float" | "int" | "bool" | "vector" | "color" | "shader"),
		Geometry => s != "shader",
		_ => matches!(s, "float" | "int" | "bool" | "vector" | "color" | "string" | "image"),
	};
	KINDS.iter().filter(|s| ok(s)).map(|s| (s.to_string(), props::nice(s))).collect()
}

fn scope<R>(ui: &mut Ui, r: Rect, salt: impl egui::AsIdSalt, d: &Draw, f: impl FnOnce(&mut Ui) -> R) -> R {
	ui.scope_builder(UiBuilder::new().max_rect(r).id_salt(salt).layout(Layout::left_to_right(Align::Center)), |ui| {
		ui.set_style(d.style.clone());
		ui.set_clip_rect(r.expand(1.0).intersect(d.to.rect));
		f(ui)
	})
	.inner
}
fn text(ui: &Ui, r: Rect, right: bool, t: &str, z: f32, c: Color32) {
	let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
	let f = FontId::proportional(11.5 * z);
	if right {
		p.text(r.right_center(), Align2::RIGHT_CENTER, t, f, c);
	} else {
		p.text(r.left_center(), Align2::LEFT_CENTER, t, f, c);
	}
}
/// A value that cannot be touched: what fields look like from a distance.
fn plain(ui: &Ui, r: Rect, label: &str, v: &Value, z: f32) {
	let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
	let c = match v {
		Value::Vec4(c) => {
			let g = |v: f32| (r3d_render::film::srgb(v.clamp(0.0, 1.0)) * 255.0) as u8;
			Color32::from_rgb(g(c.x), g(c.y), g(c.z))
		}
		_ => theme::FIELD,
	};
	let split = matches!(v, Value::Vec4(_));
	p.rect_filled(if split { Rect::from_min_max(Pos2::new(r.center().x, r.top()), r.max) } else { r }, 3.0 * z, c);
	text(ui, r.shrink2(Vec2::new(4.0 * z, 0.0)), false, label, z, theme::TEXT);
}

pub fn row(cx: &mut Cx, ui: &mut Ui, d: &Draw, i: usize, at: usize, row: Row, r: Rect, live: bool, thumbs: &mut super::Thumbs, me: egui::Id) {
	let (n, b) = (&d.plan.tree.nodes[i], &d.plan.bodies[i]);
	let z = d.to.view.zoom;
	let salt = (n.id, at);
	match row.what {
		What::Output(k) => {
			let s = &b.sockets.outputs[k];
			let on = graph::visible(n, &s.show_if);
			text(ui, r, true, node(&s.label), z, if on { theme::TEXT } else { theme::DIM });
		}
		What::MoreInput | What::MoreOutput => {}
		What::Input(k) => {
			let s = &b.sockets.inputs[k];
			let on = graph::visible(n, &s.show_if);
			let c = if on { theme::TEXT } else { theme::DIM };
			let thing = holds(s.kind);
			let bare = d.plan.linked(n.id, false, &s.name) || (s.implicit && thing.is_none()) || (s.default == Value::None && thing.is_none());
			if bare {
				return text(ui, r, false, node(&s.label), z, c);
			}
			let v = value(n, &s.name, Some(s), None);
			if !live {
				return plain(ui, r, node(&s.label), &v, z);
			}
			let p = path(d, n, part(n, s), &s.name);
			let info = info_of(&cx.s.doc, &d.plan.tree, n, s);
			scope(ui, r, salt, d, |ui| edit(cx, ui, &p, &info, v, r.size()));
		}
		What::Setting(k) => {
			let Some(s) = b.def.as_ref().and_then(|x| x.props.get(k)) else { return };
			let v = value(n, &s.name, None, b.def.as_deref());
			let info = s.info();
			if !live {
				let t = match (&info.kind, &v) {
					(PropKind::Enum(o), Value::Str(x)) => o.iter().find(|o| o.0 == *x).map_or("", |o| node(&o.1)),
					_ => node(&s.label),
				};
				return plain(ui, r, t, &v, z);
			}
			let p = path(d, n, "params", &s.name);
			scope(ui, r, salt, d, |ui| edit(cx, ui, &p, &info, v, r.size()));
		}
		What::Group => {
			let now = group_name(&cx.s.doc, n);
			if !live {
				return plain(ui, r, &now, &Value::None, z);
			}
			let w = r.width();
			let new = scope(ui, r, salt, d, |ui| groups(cx, ui, n, d.plan.tree.kind, w));
			if let Some(g) = new {
				cx.run("node.set", json!({ "tree": d.base, "node": n.name, "set": { "group": g } }));
			}
		}
		What::Ramp(k) => {
			let Some(s) = b.def.as_ref().and_then(|x| x.props.get(k)) else { return };
			let get = |k: &str| value(n, k, None, b.def.as_deref());
			let p = path(d, n, "params", &s.name);
			if live {
				scope(ui, r, salt, d, |ui| ramp(cx, ui, &p, &get, r, me.with("ramp")));
			} else {
				bar(ui, r.shrink2(Vec2::new(0.0, r.height() * 0.33)), &look(&get));
			}
		}
		What::Curves => {
			let Some(x) = &b.def else { return };
			let p = path(d, n, "params", "");
			scope(ui, r, salt, d, |ui| curves(cx, ui, p.trim_end_matches('/'), n, x, r, live, me.with("curves")));
		}
		What::Picture(k) => {
			let Some(s) = b.def.as_ref().and_then(|x| x.props.get(k)) else { return };
			let v = value(n, &s.name, None, b.def.as_deref());
			let Some(id) = v.as_ref().and_then(|r| r.id::<Image>()) else { return };
			thumbnail(cx, ui, id, r, thumbs);
		}
		What::Items(k) => {
			let Some(s) = b.def.as_ref().and_then(|x| x.props.get(k)) else { return };
			let l = r3d_nodes::field::items(&value(n, &s.name, None, b.def.as_deref()));
			let h = graph::ROW * z;
			for (i, (name, kind)) in l.iter().enumerate() {
				let q = Rect::from_min_size(Pos2::new(r.left(), r.top() + h * i as f32), Vec2::new(r.width(), h - 2.0 * z));
				if !live {
					plain(ui, q, name, &Value::None, z);
					continue;
				}
				scope(ui, q, (salt, i), d, |ui| item(cx, ui, &d.base, n, &s.name, name, *kind, d.plan.tree.kind, q.width()));
			}
		}
	}
}

/// One value with its name in or before the field. Used where a line is narrow.
pub fn edit(cx: &mut Cx, ui: &mut Ui, path: &str, info: &PropInfo, v: Value, size: Vec2) {
	let label = node(&info.label).to_string();
	let motion = cx.curve_of(path);
	let v = if motion.is_some() { props::current(cx, path, motion).unwrap_or(v) } else { v };
	let w = size.x;
	let tip = |r: Response| if info.desc.is_empty() { r } else { r.on_hover_text(tr(&info.desc)) };
	let (r, new): (Response, Option<Value>) = match &info.kind {
		PropKind::Float | PropKind::Int => {
			let mut x = v.as_f64().unwrap_or(0.0);
			let r = Num { label: &label, fill: props::tint(motion), ..Num::of(info) }.show(ui, &mut x, w);
			let new = r.changed().then(|| if info.kind == PropKind::Int { Value::Int(x as i64) } else { Value::Float(x) });
			(r, new)
		}
		PropKind::Bool => {
			let mut b = v.as_bool().unwrap_or(false);
			let r = crate::widgets::check(ui, &mut b, &label);
			let new = r.changed().then_some(Value::Bool(b));
			(r, new)
		}
		PropKind::Vec(k) if !info.color => {
			let high = ui.spacing().interact_size.y;
			let gap = ui.spacing().item_spacing.x * 0.6;
			ui.vertical(|ui| {
				ui.spacing_mut().item_spacing = Vec2::new(gap, size.y * 0.04);
				let (q, _) = ui.allocate_exact_size(Vec2::new(w, high), Sense::hover());
				ui.painter().text(q.left_center(), Align2::LEFT_CENTER, &label, egui::TextStyle::Body.resolve(ui.style()), theme::TEXT);
				ui.horizontal(|ui| {
					let mut a = v.vec4().to_array();
					let each = (w - gap * (*k as f32 - 1.0)) / *k as f32;
					for (i, x) in a.iter_mut().enumerate().take(*k as usize) {
						let sub = format!("{path}/{i}");
						let m = if motion.is_some() { cx.curve_of(&sub) } else { None };
						let mut y = *x as f64;
						let r = Num { fill: props::tint(m), step: info.step.or(Some(0.01)), ..Num::of(info) }.show(ui, &mut y, each);
						if r.changed() {
							whole(cx, path, &v);
							cx.set(&sub, &Value::Float(y));
						}
						props::context(cx, &r.on_hover_text(format!("{label} {}", ["X", "Y", "Z", "W"][i])), &sub, path);
					}
				});
			});
			return;
		}
		PropKind::Vec(k) => {
			let c = v.vec4().to_array();
			let (r, new) = split(ui, &label, w, |ui, w| props::color(ui, c, *k == 4, w));
			(r, new.map(|c| if *k == 4 { Value::Vec4(c.into()) } else { Value::Vec3(glam::Vec3::new(c[0], c[1], c[2])) }))
		}
		PropKind::Str => {
			let mut s = v.as_str().unwrap_or("").to_string();
			let high = ui.spacing().interact_size.y;
			let r = split(ui, &label, w, |ui, w| ui.add_sized([w, high], TextEdit::singleline(&mut s).font(egui::TextStyle::Body)));
			let new = r.changed().then_some(Value::Str(s));
			(r, new)
		}
		PropKind::Enum(o) => {
			let now = v.as_str().unwrap_or("").to_string();
			let (r, new) = props::choice(ui, path, &now, o, w);
			(r.on_hover_text(&label), new.map(Value::Str))
		}
		PropKind::Ref(k) => {
			let (r, new) = split(ui, if w > 230.0 * ui.spacing().interact_size.y / 18.0 { &label } else { "" }, w, |ui, w| props::reference(cx, ui, path, *k, &v, w));
			let new = new.map(|v| v.as_str().and_then(|n| cx.s.doc.lookup(*k, n)).map_or(Value::None, Value::Ref));
			(r.on_hover_text(&label), new)
		}
		_ => {
			ui.label(RichText::new(&label).color(theme::DIM));
			return;
		}
	};
	if let Some(v) = new {
		cx.set(path, &v);
	}
	props::context(cx, &tip(r), path, path);
}
/// A part of a vector can only be written when the vector is there.
fn whole(cx: &mut Cx, path: &str, v: &Value) {
	if cx.s.doc.get_value(path).is_err() {
		cx.set(path, v);
	}
}
/// Name on the left, field on the right; no name gives the field all the room.
fn split<R>(ui: &mut Ui, label: &str, w: f32, f: impl FnOnce(&mut Ui, f32) -> R) -> R {
	if label.is_empty() {
		return f(ui, w);
	}
	let h = ui.spacing().interact_size.y;
	let name = ui.painter().layout_no_wrap(label.into(), egui::TextStyle::Body.resolve(ui.style()), theme::TEXT);
	let left = (name.size().x + 3.0).clamp(w * 0.46, w * 0.7);
	let (q, _) = ui.allocate_exact_size(Vec2::new(left, h), Sense::hover());
	ui.painter().with_clip_rect(q.intersect(ui.clip_rect())).galley(q.left_center() - Vec2::new(0.0, name.size().y * 0.5), name, theme::TEXT);
	let w = w - left - ui.spacing().item_spacing.x;
	f(ui, w)
}
/// Choose the group a node calls.
pub fn groups(cx: &Cx, ui: &mut Ui, n: &Node, kind: r3d_core::TreeKind, w: f32) -> Option<String> {
	let mut new = None;
	let now = group_name(&cx.s.doc, n);
	crate::widgets::combo((n.id, "group")).width(w).selected_text(&now).show_ui(ui, |ui| {
		for (_, g) in cx.s.doc.node_groups.iter().filter(|g: &(Id<NodeGroup>, &NodeGroup)| g.1.nodes.kind == kind) {
			if ui.selectable_label(g.name == now, &g.name).on_hover_text(&g.description).clicked() {
				new = Some(g.name.clone());
			}
		}
	});
	new
}
/// One entry of a list: its name, its kind, away with it.
pub fn item(cx: &mut Cx, ui: &mut Ui, tree: &str, n: &Node, list: &str, name: &str, kind: SocketKind, tk: r3d_core::TreeKind, w: f32) {
	let h = ui.spacing().interact_size.y;
	let with = |mut j: serde_json::Value| {
		for (k, v) in [("tree", tree), ("node", &n.name), ("list", list), ("item", name)] {
			j[k] = v.into();
		}
		j
	};
	let menu = n.kind == "menu_switch";
	let gap = ui.spacing().item_spacing.x;
	let k = if menu { 0.0 } else { w * 0.4 };
	if let Some(t) = typed(ui, (tree, &n.name, list, name), name, w - k - h - gap * 2.0) {
		cx.run("node.item_set", with(json!({ "rename": t })));
	}
	if !menu {
		let (_, new) = props::choice(ui, (name, "kind"), kind.name(), &kinds(tk), k);
		if let Some(k) = new {
			cx.run("node.item_set", with(json!({ "kind": k })));
		}
	}
	if ui.add(egui::Button::new(icon::X).frame(false).min_size(Vec2::splat(h * 0.8))).on_hover_text(tr("Remove")).clicked() {
		cx.run("node.item_remove", with(json!({})));
	}
}
/// A text that is taken over when the typing is done.
pub fn typed(ui: &mut Ui, salt: impl std::hash::Hash + std::fmt::Debug, now: &str, w: f32) -> Option<String> {
	let id = ui.scope_id().with(egui::Id::unique(&salt));
	let h = ui.spacing().interact_size.y;
	let mut s: String = ui.data(|d| d.get_temp(id)).unwrap_or_else(|| now.to_string());
	let r = ui.add_sized([w.max(10.0), h], TextEdit::singleline(&mut s).font(egui::TextStyle::Body));
	if r.has_focus() || r.lost_focus() {
		ui.data_mut(|d| d.insert_temp(id, s.clone()));
	}
	if r.lost_focus() {
		ui.data_mut(|d| d.remove::<String>(id));
		if s != now && !s.is_empty() && !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
			return Some(s);
		}
	}
	None
}

// ---- colour ramps
fn look(get: &dyn Fn(&str) -> Value) -> tex::Ramp {
	let s = |k: &str| get(k).as_str().unwrap_or("").to_string();
	tex::Ramp::new(&get("stops"), &s("interpolation"), &s("mode"), &s("hue"))
}
fn shade(c: Vec4) -> Color32 {
	let g = |v: f32| (r3d_render::film::srgb(v.clamp(0.0, 1.0)) * 255.0) as u8;
	Color32::from_rgb(g(c.x), g(c.y), g(c.z))
}
fn bar(ui: &Ui, r: Rect, l: &tex::Ramp) {
	let mut m = Mesh::default();
	let n = 96;
	for i in 0..=n {
		let t = i as f32 / n as f32;
		let x = r.left() + r.width() * t;
		let c = shade(l.at(t));
		m.vertices.push(Vertex { pos: Pos2::new(x, r.top()), uv: WHITE_UV, color: c });
		m.vertices.push(Vertex { pos: Pos2::new(x, r.bottom()), uv: WHITE_UV, color: c });
		if i < n {
			let k = i * 2;
			m.indices.extend([k, k + 1, k + 2, k + 1, k + 3, k + 2].map(|v| v as u32));
		}
	}
	ui.painter().add(m);
	ui.painter().rect_stroke(r, 0.0, Stroke::new(1.0, theme::BG), StrokeKind::Outside);
}
/// Buttons, the gradient with a handle for every stop, place and colour of the chosen one.
pub fn ramp(cx: &mut Cx, ui: &mut Ui, path: &str, get: &dyn Fn(&str) -> Value, r: Rect, id: egui::Id) {
	let l = look(get);
	let mut stops: Vec<(f32, Vec4)> = l.stops.clone();
	let mut at: usize = ui.data(|d| d.get_temp(id)).unwrap_or(0).min(stops.len().saturating_sub(1));
	let h = r.height() / 3.0;
	let line = |i: f32| Rect::from_min_size(Pos2::new(r.left(), r.top() + h * i), Vec2::new(r.width(), h * 0.9));
	let mut changed = false;
	ui.scope_builder(UiBuilder::new().max_rect(line(0.0)).id_salt("tools"), |ui| {
		ui.horizontal(|ui| {
			if crate::widgets::icon_button(ui, icon::PLUS, false).on_hover_text(tr("Add a stop")).clicked() {
				let i = (at + 1).min(stops.len().saturating_sub(1)).max(1).min(stops.len());
				let p = if stops.len() > 1 { (stops[i - 1].0 + stops[i].0) * 0.5 } else { 0.5 };
				stops.insert(i, (p, l.at(p)));
				(at, changed) = (i, true);
			}
			if ui.add_enabled(stops.len() > 1, egui::Button::new(icon::MINUS)).on_hover_text(tr("Remove the stop")).clicked() {
				stops.remove(at);
				(at, changed) = (at.saturating_sub(1), true);
			}
			if crate::widgets::icon_button(ui, icon::ARROWS_LEFT_RIGHT, false).on_hover_text(tr("Turn round")).clicked() {
				stops = stops.iter().rev().map(|s| (1.0 - s.0, s.1)).collect();
				(at, changed) = (stops.len() - 1 - at, true);
			}
			if crate::widgets::icon_button(ui, icon::DOTS_THREE, false).on_hover_text(tr("Equal distances")).clicked() && stops.len() > 1 {
				let n = stops.len() as f32 - 1.0;
				stops.iter_mut().enumerate().for_each(|(i, s)| s.0 = i as f32 / n);
				changed = true;
			}
		});
	});
	let g = line(1.0).shrink2(Vec2::new(h * 0.25, 0.0));
	bar(ui, g, &l);
	let back = ui.interact(g, id.with("bar"), Sense::click());
	let spot = |x: f32| ((x - g.left()) / g.width()).clamp(0.0, 1.0);
	if back.double_clicked() && let Some(p) = back.interact_pointer_pos() {
		let t = spot(p.x);
		at = stops.iter().position(|s| s.0 > t).unwrap_or(stops.len());
		stops.insert(at, (t, l.at(t)));
		changed = true;
	}
	let mut order: Vec<usize> = (0..stops.len()).filter(|i| *i != at).collect();
	if at < stops.len() {
		order.push(at);
	}
	let mut drag = None;
	for i in order {
		let x = g.left() + g.width() * stops[i].0.clamp(0.0, 1.0);
		let w = h * 0.24;
		let foot = Rect::from_min_max(Pos2::new(x - w, g.bottom() - h * 0.42), Pos2::new(x + w, g.bottom() + h * 0.12));
		let resp = ui.interact(foot.expand(1.5), id.with(("stop", i)), Sense::click_and_drag());
		if resp.clicked() || resp.drag_started() {
			at = i;
		}
		if resp.dragged_by(egui::PointerButton::Primary) && let Some(p) = resp.interact_pointer_pos() {
			drag = Some((i, spot(p.x)));
		}
		let edge = if i == at { Color32::WHITE } else { theme::BG };
		let p = ui.painter();
		p.line_segment([Pos2::new(x, g.top()), Pos2::new(x, foot.top())], Stroke::new(1.0, edge));
		p.rect(foot, 1.5, shade(stops[i].1), Stroke::new(1.3, edge), StrokeKind::Outside);
	}
	if let Some((i, t)) = drag {
		stops[i].0 = t;
		let me = stops[i];
		stops.sort_by(|a, b| a.0.total_cmp(&b.0));
		at = stops.iter().position(|s| *s == me).unwrap_or(i);
		changed = true;
		// the handle under the pointer keeps the drag when it passes another
		if at != i {
			ui.ctx().set_dragged_id(id.with(("stop", at)));
		}
	}
	if let Some(s) = stops.get_mut(at) {
		ui.scope_builder(UiBuilder::new().max_rect(line(2.0)).id_salt("stop"), |ui| {
			ui.horizontal(|ui| {
				let w = (r.width() - ui.spacing().item_spacing.x) * 0.5;
				let mut p = s.0 as f64;
				if (Num { label: tr("Position"), min: Some(0.0), max: Some(1.0), ..Default::default() }).show(ui, &mut p, w).changed() {
					(s.0, changed) = (p as f32, true);
				}
				if let (_, Some(c)) = props::color(ui, s.1.to_array(), true, w) {
					(s.1, changed) = (c.into(), true);
				}
			});
		});
	}
	ui.data_mut(|d| d.insert_temp(id, at));
	if changed {
		let l = stops.iter().map(|(p, c)| tex::stop(*p as f64, c.to_array().map(|v| v as f64))).collect();
		cx.set(path, &Value::List(l));
	}
}

// ---- curves
/// Place and kind: 0 smooth, 1 corner, 2 automatic handles, 3 automatic between its neighbours
type Points = Vec<(f32, f32, u8)>;
const BENDS: [&str; 4] = ["Smooth", "Corner", "Automatic Handles", "Automatic, Clamped"];
fn points(v: &Value) -> Points {
	let Value::List(l) = v else { return Vec::new() };
	let mut p: Points = l.iter().filter_map(|v| if let Value::List(x) = v { Some((x.first()?.f32(), x.get(1)?.f32(), x.get(2).map_or(0, |c| c.f32().round().clamp(0.0, 3.0) as u8))) } else { None }).collect();
	p.sort_by(|a, b| a.0.total_cmp(&b.0));
	p
}
fn listed(p: &Points) -> Value {
	Value::List(p.iter().map(|p| Value::List([p.0, p.1].into_iter().chain((p.2 > 0).then_some(p.2 as f32)).map(|v| Value::Float(v as f64)).collect())).collect())
}
/// All curves of a node in one box; tabs choose the one to change. `base` is the path of the settings.
pub fn curves(cx: &mut Cx, ui: &mut Ui, base: &str, n: &Node, d: &Def, r: Rect, live: bool, id: egui::Id) {
	let l = graph::curves(d);
	let mut on: usize = ui.data(|d| d.get_temp(id)).unwrap_or(0).min(l.len().saturating_sub(1));
	let color = |name: &str| match name {
		"red" | "x" => theme::AXES[0],
		"green" | "y" => theme::AXES[1],
		"blue" | "z" => theme::AXES[2],
		_ => theme::TEXT,
	};
	let z = ui.spacing().interact_size.y / 18.0;
	let mut top = r.top();
	if l.len() > 1 {
		let h = graph::ROW * z;
		if live {
			ui.scope_builder(UiBuilder::new().max_rect(Rect::from_min_size(r.min, Vec2::new(r.width(), h - 2.0 * z))).id_salt("tabs"), |ui| {
				ui.horizontal(|ui| {
					for (i, k) in l.iter().enumerate() {
						let p = &d.props[*k];
						let t = if p.name == "combined" { icon::PALETTE.to_string() } else { p.name[..1].to_uppercase() };
						if ui.selectable_label(i == on, RichText::new(t).color(color(&p.name))).on_hover_text(node(&p.label)).clicked() {
							on = i;
						}
					}
				});
			});
			ui.data_mut(|d| d.insert_temp(id, on));
		}
		top += h;
	}
	let g = Rect::from_min_max(Pos2::new(r.left(), top), r.max);
	let p = ui.painter().with_clip_rect(g.expand(3.0).intersect(ui.clip_rect()));
	p.rect_filled(g, 2.0, theme::WELL);
	let Some(k) = l.get(on) else { return };
	let first = &d.props[*k];
	let lo = points(&first.default).first().map_or(0.0, |p| p.0);
	let to = |x: f32, y: f32| Pos2::new(g.left() + (x - lo) / (1.0 - lo) * g.width(), g.bottom() - (y - lo) / (1.0 - lo) * g.height());
	for i in 1..4 {
		let t = i as f32 / 4.0;
		let s = Stroke::new(1.0, Color32::from_white_alpha(if lo < 0.0 && i == 2 { 38 } else { 16 }));
		p.hline(g.x_range(), g.top() + g.height() * t, s);
		p.vline(g.left() + g.width() * t, g.y_range(), s);
	}
	let line = |k: usize, w: f32, a: f32| {
		let s = &d.props[k];
		let c = tex::Curve::new(&value(n, &s.name, None, Some(d)), lo, 1.0);
		let pts = (0..=64).map(|i| lo + (1.0 - lo) * i as f32 / 64.0).map(|x| to(x, c.at(x, true))).collect();
		p.add(Shape::line(pts, Stroke::new(w, paint::fade(color(&s.name), a))));
	};
	for k in l.iter().enumerate().filter(|(i, _)| *i != on).map(|x| *x.1) {
		line(k, 1.0, 0.35);
	}
	line(*k, 1.7, 1.0);
	let now = value(n, &first.name, None, Some(d));
	let mut pts = points(&now);
	if pts.is_empty() {
		pts = vec![(lo, lo, 0), (1.0, 1.0, 0)];
	}
	if !live {
		return;
	}
	let from = |q: Pos2| (lo + (q.x - g.left()) / g.width() * (1.0 - lo), lo + (g.bottom() - q.y) / g.height() * (1.0 - lo));
	let mut changed = false;
	// new points are of the kind that the others have
	let round = pts.iter().map(|p| p.2).find(|k| *k != 1).unwrap_or(0);
	let me = id.with(&first.name);
	let back = ui.interact(g, me, Sense::click_and_drag());
	// a press on the curve makes a point and takes it along
	if (back.drag_started_by(egui::PointerButton::Primary) || back.clicked())
		&& let Some(q) = ui.input(|i| i.pointer.press_origin()).or(back.interact_pointer_pos())
	{
		let (x, y) = from(q);
		let i = pts.iter().position(|p| p.0 > x).unwrap_or(pts.len());
		pts.insert(i, (x.clamp(lo, 1.0), y.clamp(lo, 1.0), round));
		changed = true;
		if back.drag_started() {
			ui.ctx().set_dragged_id(me.with(i));
		}
	}
	let mut gone = None;
	for i in 0..pts.len() {
		let c = to(pts[i].0, pts[i].1);
		let resp = ui.interact(Rect::from_center_size(c, Vec2::splat(13.0 * z)), me.with(i), Sense::click_and_drag());
		if resp.dragged_by(egui::PointerButton::Primary) && let Some(q) = resp.interact_pointer_pos() {
			let (x, y) = from(q);
			let a = if i > 0 { pts[i - 1].0 + 1e-3 } else { lo };
			let b = pts.get(i + 1).map_or(1.0, |p| p.0 - 1e-3);
			let new = (x.clamp(a.min(b), b.max(a)), y.clamp(lo, 1.0), pts[i].2);
			changed |= new != pts[i];
			pts[i] = new;
		}
		if resp.double_clicked() {
			pts[i].2 = if pts[i].2 == 1 { round } else { 1 };
			changed = true;
		}
		resp.right_menu(|ui| {
			for (k, l) in BENDS.iter().enumerate() {
				if ui.radio(pts[i].2 == k as u8, tr(l)).clicked() {
					pts[i].2 = k as u8;
					changed = true;
					ui.close();
				}
			}
			ui.separator();
			if ui.add_enabled(pts.len() > 2, egui::Button::new(tr("Delete"))).clicked() {
				gone = Some(i);
				ui.close();
			}
			if ui.button(tr("Straight Line")).clicked() {
				(pts, changed) = (vec![(lo, lo, round), (1.0, 1.0, round)], true);
				ui.close();
			}
		});
		if i >= pts.len() {
			break;
		}
		let c = to(pts[i].0, pts[i].1);
		let hot = resp.hovered() || resp.dragged();
		if pts[i].2 == 1 {
			p.rect(Rect::from_center_size(c, Vec2::splat(6.0 * z)), 0.0, if hot { theme::ACTIVE } else { Color32::WHITE }, Stroke::NONE, StrokeKind::Middle);
		} else {
			p.circle_filled(c, 3.3 * z, if hot { theme::ACTIVE } else { Color32::WHITE });
		}
	}
	if let Some(i) = gone {
		pts.remove(i);
		changed = true;
	}
	if changed {
		cx.set(&format!("{base}/{}", seg(&first.name)), &listed(&pts));
	}
}

// ---- pictures
pub fn thumbnail(cx: &Cx, ui: &Ui, id: Id<Image>, r: Rect, thumbs: &mut super::Thumbs) {
	let Some(i) = cx.s.doc.images.get(id) else { return };
	let key = cx.s.doc.stamp_of(id.into());
	let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
	if thumbs.get(&id).is_none_or(|t| t.0 != key) {
		let made = tex::image::Picture::new(i).map(|x| {
			let k = (128.0 / x.w.max(x.h) as f32).min(1.0);
			let (w, h) = (((x.w as f32 * k) as usize).max(1), ((x.h as f32 * k) as usize).max(1));
			let px = (0..w * h).map(|i| {
				let (u, v) = (i % w, i / w);
				let c = x.pixel(u * x.w / w, v * x.h / h);
				shade(c).gamma_multiply(1.0)
			});
			let img = ColorImage::new([w, h], px.collect());
			(ui.ctx().load_texture("thumbnail", img, TextureOptions::LINEAR), Vec2::new(w as f32, h as f32))
		});
		thumbs.insert(id, (key, made));
	}
	match thumbs.get(&id).and_then(|t| t.1.as_ref()) {
		Some((t, size)) => {
			let k = (r.width() / size.x).min(r.height() / size.y);
			let q = Rect::from_center_size(r.center(), *size * k);
			p.image(t.id(), q, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
		}
		None => {
			p.rect_filled(r, 3.0, theme::INPUT);
			p.text(r.center(), Align2::CENTER_CENTER, format!("{}  {}", icon::IMAGE_BROKEN, tr("Not loaded")), FontId::proportional((r.height() * 0.13).max(4.0)), theme::DIM);
		}
	}
}
/// Is there anything to set when nothing is plugged in?
pub fn settable(s: &SocketDef) -> bool {
	holds(s.kind).is_some() || s.kind == SocketKind::Menu || (!s.implicit && s.default != Value::None)
}
