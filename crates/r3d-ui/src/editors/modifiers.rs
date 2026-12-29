//! Modifier tab of the properties: adding by category or by typing, cards that are dragged into order, applying,
//! copying, what went wrong beside the one it happened to, and curves drawn by hand.
use crate::cx::Cx;
use crate::i18n::{fold, message, tr};
use crate::props::{self, Num, labelled};
use crate::{theme, widgets};
use egui::{Color32, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, Ui, Vec2};
use egui_phosphor::regular as icon;
use r3d_core::{DataKind, Def, DefKind, Id, Object, PropInfo, Value, defs};
use r3d_geom::curvemap;
use serde_json::{Value as Json, json};
use std::sync::Arc;

/// On or off; the first one is for few and stands in the menu.
const TOGGLES: [(&str, [&str; 2], &str); 3] = [("show_edit", ["", ""], "Edit Mode"), ("show_viewport", [icon::EYE, icon::EYE_SLASH], "Viewport"), ("show_render", [icon::CAMERA, icon::CAMERA_SLASH], "Render")];

/// Modifiers of drawings and those of surfaces do not mix.
fn fits(d: &Def, drawing: bool) -> bool {
	d.id.starts_with("draw_") == drawing
}
fn sign(category: &str) -> &'static str {
	match category {
		"generate" => icon::SHAPES,
		"deform" => icon::WAVE_SINE,
		"edit" => icon::PENCIL_SIMPLE,
		"normals" => icon::ARROWS_OUT,
		"simulate" | "physics" => icon::ATOM,
		"nodes" => icon::GRAPH,
		_ => icon::WRENCH,
	}
}
/// Type a few letters, or go by the categories. Returns the kind that was picked.
fn add_menu(cx: &mut Cx, ui: &mut Ui, drawing: bool) -> Option<String> {
	let mut hit = None;
	let r = ui.add_sized([ui.available_width(), 28.0], egui::Button::new(format!("{}  {}", icon::PLUS, tr("Add Modifier"))));
	cx.spot("add modifier", r.rect);
	let key = r.id.with("search");
	egui::Popup::menu(&r).style(widgets::menu_look).gap(4.0).info(widgets::menu_info()).width(r.rect.width() - 14.0).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
		let mut q: String = ui.data(|d| d.get_temp(key)).unwrap_or_default();
		let f = ui.add(egui::TextEdit::singleline(&mut q).hint_text(tr("Search")).margin(egui::Margin::symmetric(8, 5)).desired_width(f32::INFINITY));
		if !f.has_focus() && !egui::Popup::is_any_open(ui.ctx()) || q.is_empty() {
			f.request_focus();
		}
		ui.data_mut(|d| d.insert_temp(key, q.clone()));
		let l: Vec<Arc<Def>> = defs::list(DefKind::Modifier).into_iter().filter(|d| fits(d, drawing)).collect();
		let mut one = |ui: &mut Ui, d: &Def, first: bool| {
			let r = ui.add(egui::Button::new(format!("{}  {}", sign(&d.category), tr(&d.label))).min_size(Vec2::new(ui.available_width(), 0.0)).selected(first)).on_hover_text(tr(&d.desc));
			if r.clicked() || first && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
				hit = Some(d.id.clone());
			}
		};
		let q = fold(q.trim());
		if !q.is_empty() {
			let name = |d: &Def| [fold(tr(&d.label)), fold(&d.label), d.id.replace('_', " ")];
			let mut l: Vec<&Arc<Def>> = l.iter().filter(|d| name(d).iter().any(|n| n.contains(&q))).collect();
			l.sort_by_key(|d| (!name(d).iter().any(|n| n.starts_with(&q)), d.label.clone()));
			if l.is_empty() {
				ui.label(RichText::new(tr("Nothing found")).color(theme::DIM));
			}
			l.iter().take(14).enumerate().for_each(|(i, d)| one(ui, d, i == 0));
			return;
		}
		let mut cats: Vec<&str> = l.iter().map(|d| d.category.as_str()).collect();
		cats.sort_by_key(|c| (["generate", "deform", "edit", "normals", "simulate", "physics", "nodes"].iter().position(|x| x == c).unwrap_or(9), *c));
		cats.dedup();
		for c in cats {
			widgets::menu(ui, format!("{}  {}", sign(c), tr(&props::nice(if c.is_empty() { "other" } else { c }))), |ui| {
				ui.set_min_width(190.0);
				crate::menus::scroll(ui, |ui| l.iter().filter(|d| d.category == c).for_each(|d| one(ui, d, false)));
			});
		}
	});
	if hit.is_some() {
		egui::Popup::close_all(ui.ctx());
		ui.data_mut(|d| d.remove::<String>(key));
	}
	hit
}
struct Card {
	name: String,
	kind: String,
	open: bool,
	on: [bool; 3],
}
pub fn show(cx: &mut Cx, ui: &mut Ui, o: Id<Object>) {
	let x = cx.s.doc.objects.get(o).unwrap();
	let (object, base) = (x.name.clone(), cx.path(o));
	let drawing = x.data.is_some_and(|d| d.kind == DataKind::Drawing);
	if let Some(k) = add_menu(cx, ui, drawing) {
		cx.run("modifier.add", json!({ "object": object, "kind": k }));
	}
	let l: Vec<Card> = cx.s.doc.objects.get(o).unwrap().modifiers.iter().map(|m| Card { name: m.name.clone(), kind: m.kind.clone(), open: m.expanded, on: [m.show_edit, m.show_viewport, m.show_render] }).collect();
	let wrong: Vec<String> = cx.scene().errors.iter().filter(|e| e.0 == o).flat_map(|e| e.1.lines().map(String::from).collect::<Vec<_>>()).collect();
	let mut told = vec![false; wrong.len()];
	let n = l.len();
	let me = |name: &str, more: &[(&str, Json)]| {
		let mut p = json!({ "object": object, "name": name });
		more.iter().for_each(|(k, v)| p[*k] = v.clone());
		p
	};
	if n == 0 {
		ui.add_space(4.0);
		ui.vertical_centered(|ui| ui.label(RichText::new(tr("Modifiers change the shape without touching the original.")).color(theme::DIM)));
	}
	if n > 1 {
		ui.horizontal_wrapped(|ui| {
			if ui.button(tr("Apply All")).on_hover_text(tr("Make the result of the whole stack the new shape")).clicked() {
				cx.run("modifier.apply", json!({ "object": object }));
			}
			if ui.button(tr("Copy All to Selected")).clicked() {
				cx.run("modifier.copy_to", json!({ "object": object }));
			}
		});
	}
	let grip = ui.scope_id().with("grip");
	let held: Option<usize> = ui.data(|d| d.get_temp(grip));
	let mut rects: Vec<Rect> = Vec::new();
	for (i, m) in l.iter().enumerate() {
		let p = format!("{base}/modifiers/{i}");
		let d = defs::def(DefKind::Modifier, &m.kind);
		let bad: Vec<&String> = wrong.iter().enumerate().filter(|(_, e)| e.strip_prefix(m.name.as_str()).is_some_and(|r| r.starts_with(": "))).map(|(k, e)| { told[k] = true; e }).collect();
		let edge = if held == Some(i) { Stroke::new(1.0, theme::ACTIVE) } else if bad.is_empty() { Stroke::new(1.0, theme::LINE) } else { Stroke::new(1.0, theme::ERROR) };
		let card = widgets::card().stroke(edge).inner_margin(egui::Margin::symmetric(6, 3)).show(ui, |ui| {
			ui.set_width(ui.available_width());
			ui.horizontal(|ui| {
				ui.spacing_mut().item_spacing.x = 1.0;
				let c = widgets::fold_arrow(ui, m.open).on_hover_text(tr("Ctrl: close all others"));
				if c.clicked() {
					let only = ui.input(|i| i.modifiers.command);
					cx.set(&format!("{p}/expanded"), &Value::Bool(only || !m.open));
					if only {
						(0..n).filter(|j| *j != i).for_each(|j| cx.set(&format!("{base}/modifiers/{j}/expanded"), &Value::Bool(false)));
					}
				}
				ui.label(RichText::new(sign(d.as_ref().map_or("", |d| &d.category))).size(15.0).color(if m.on[1] { theme::ACCENT } else { theme::FAINT })).on_hover_text(d.as_ref().map_or(m.kind.clone(), |d| format!("{}\n{}", tr(&d.label), tr(&d.desc))));
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
					ui.spacing_mut().item_spacing.x = 0.0;
					// grip: takes the card along
					let g = ui.add(egui::Label::new(RichText::new(icon::DOTS_SIX_VERTICAL).color(theme::DIM)).selectable(false).sense(Sense::drag())).on_hover_cursor(egui::CursorIcon::Grab);
					cx.spot(&format!("modifier {} grip", m.name), g.rect);
					if g.drag_started() {
						ui.data_mut(|d| d.insert_temp(grip, i));
					}
					let r = widgets::small_icon(ui, icon::X, false).on_hover_text(tr("Remove"));
					cx.spot(&format!("modifier {} remove", m.name), r.rect);
					if r.clicked() {
						cx.run("modifier.remove", me(&m.name, &[]));
					}
					let more = widgets::dots(ui, |ui| {
						if ui.add(egui::Button::new(tr("Apply")).shortcut_text(crate::widgets::key_names("Ctrl+A"))).clicked() {
							cx.run("modifier.apply", me(&m.name, &[]));
						}
						if ui.button(tr("Apply as Shape Key")).clicked() {
							cx.run("modifier.apply", me(&m.name, &[("as_shape_key", true.into())]));
						}
						if ui.button(tr("Save as Shape Key")).on_hover_text(tr("The modifier stays")).clicked() {
							cx.run("modifier.apply", me(&m.name, &[("as_shape_key", true.into()), ("keep_modifier", true.into())]));
						}
						if ui.add(egui::Button::new(tr("Duplicate")).shortcut_text(crate::widgets::key_names("Shift+D"))).clicked() {
							duplicate(cx, o, &object, i);
						}
						if ui.button(tr("Copy to Selected")).clicked() {
							cx.run("modifier.copy_to", me(&m.name, &[]));
						}
						ui.separator();
						let mut on = m.on[0];
						if widgets::check(ui, &mut on, tr("Show in Edit Mode")).changed() {
							cx.run("prop.set", json!({ "path": format!("{p}/show_edit"), "value": on }));
						}
						ui.separator();
						for (t, to, ok) in [("Move Up", i.wrapping_sub(1), i > 0), ("Move Down", i + 1, i + 1 < n), ("Move to First", 0, i > 0), ("Move to Last", n - 1, i + 1 < n)] {
							if ui.add_enabled(ok, egui::Button::new(tr(t))).clicked() {
								cx.run("modifier.move", me(&m.name, &[("index", json!(to))]));
							}
						}
					});
					cx.spot(&format!("modifier {} menu", m.name), more.rect);
					for (k, (f, signs, tip)) in TOGGLES.iter().enumerate().skip(1).rev() {
						let r = widgets::small_icon(ui, signs[!m.on[k] as usize], false).on_hover_text(tr(tip));
						cx.spot(&format!("modifier {} {f}", m.name), r.rect);
						if r.clicked() {
							cx.run("prop.set", json!({ "path": format!("{p}/{f}"), "value": !m.on[k] }));
						}
					}
					let mut s = m.name.clone();
					let w = ui.available_width();
					let (_, new) = props::name(ui, &p, &mut s, w);
					if new && !s.is_empty() {
						cx.run("prop.set", json!({ "path": format!("{p}/name"), "value": s }));
					}
				});
			});
			for e in bad {
				ui.add(egui::Label::new(RichText::new(format!("{} {}", icon::WARNING, message(e[m.name.len()..].trim_start_matches(": ")))).color(theme::ERROR)).wrap());
			}
			if m.open {
				widgets::inside(ui);
				match &d {
					Some(_) if m.kind == r3d_geonodes::modifier::KIND => super::nodes::panels::modifier(cx, ui, o, i),
					Some(d) => {
						props::params(cx, ui, &format!("{p}/params"), d);
					}
					None => {
						ui.colored_label(theme::ERROR, format!("{} {}", icon::WARNING, m.kind));
					}
				}
			}
		});
		let r = card.response.rect;
		rects.push(r);
		if ui.rect_contains_pointer(r) && !ui.ctx().text_edit_focused() {
			if cx.press("Ctrl+A") {
				cx.run("modifier.apply", me(&m.name, &[]));
			} else if cx.press("Shift+D") {
				duplicate(cx, o, &object, i);
			} else if cx.press("X") || cx.press("Delete") {
				cx.run("modifier.remove", me(&m.name, &[]));
			}
		}
	}
	for (e, _) in wrong.iter().zip(told).filter(|x| !x.1) {
		ui.add(egui::Label::new(RichText::new(format!("{} {}", icon::WARNING, message(e))).color(theme::ERROR)).wrap());
	}
	// ---- the card that is carried
	let Some(i) = held.filter(|i| *i < n) else { return };
	let y = ui.input(|i| i.pointer.latest_pos()).map_or(0.0, |p| p.y);
	let slot = rects.iter().filter(|r| y > r.center().y).count();
	let line = if slot == 0 { rects[0].top() - 2.0 } else { rects[slot - 1].bottom() + 2.0 };
	ui.painter().hline(rects[0].x_range(), line, Stroke::new(2.0, theme::ACTIVE));
	ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
	if ui.input(|i| !i.pointer.primary_down()) {
		ui.data_mut(|d| d.remove::<usize>(grip));
		let to = if slot > i { slot - 1 } else { slot };
		if to != i {
			cx.run("modifier.move", me(&l[i].name, &[("index", json!(to))]));
		}
	}
}
/// The same modifier once more, right below.
fn duplicate(cx: &mut Cx, o: Id<Object>, object: &str, i: usize) {
	let Some(m) = cx.s.doc.objects.get(o).and_then(|o| o.modifiers.get(i)).cloned() else { return };
	let params: serde_json::Map<String, Json> = m.params.keys().filter_map(|k| Some((k.clone(), cx.s.doc.get_json(&format!("{}/modifiers/{i}/params/{k}", cx.path(o))).ok()?))).collect();
	let before = cx.s.snapshot();
	let steps = cx.s.history().0.len();
	if let Some(r) = cx.run("modifier.add", json!({ "object": object, "kind": m.kind, "params": params })) {
		cx.run("modifier.move", json!({ "object": object, "name": r["name"], "index": i + 1 }));
		cx.s.merge(steps, tr("Duplicate Modifier"), before);
		cx.last = None;
	}
}

/// Lists of numbers that are a curve have a picture to draw them in. True when it was changed; None: something else.
pub fn curve(cx: &mut Cx, ui: &mut Ui, path: &str, info: &PropInfo, v: &Value) -> Option<bool> {
	let profile = info.name.contains("profile");
	if !profile && !info.name.contains("curve") {
		return None;
	}
	let mut l = curvemap::points(v);
	if l.len() < 2 {
		l = vec![[0.0, 0.0], [1.0, 1.0]];
	}
	let mut changed = false;
	let id = ui.scope_id().with(path);
	let mut at: Option<usize> = ui.data(|d| d.get_temp::<usize>(id)).filter(|i| *i < l.len());
	ui.horizontal_wrapped(|ui| {
		ui.spacing_mut().item_spacing.x = 2.0;
		let arc: Vec<[f32; 2]> = (0..=8).map(|i| { let (s, c) = (i as f32 / 8.0 * std::f32::consts::FRAC_PI_2).sin_cos(); [1.0 - c, s] }).collect();
		let steps: Vec<[f32; 2]> = (0..4).flat_map(|i| [[i as f32 / 4.0, i as f32 / 4.0], [i as f32 / 4.0, (i + 1) as f32 / 4.0]]).chain([[1.0, 1.0]]).collect();
		let bead: Vec<[f32; 2]> = [[0.0, 0.0], [0.0, 0.2], [0.15, 0.2], [0.15, 0.3], [0.25, 0.55], [0.45, 0.75], [0.7, 0.85], [0.8, 0.85], [0.8, 1.0], [1.0, 1.0]].into();
		let sets: Vec<(&str, &str, Vec<[f32; 2]>)> = if profile {
			vec![(icon::LINE_SEGMENT, "Line", vec![[0.0, 0.0], [1.0, 1.0]]), (icon::CIRCLE_HALF, "Arc", arc), (icon::STAIRS, "Steps", steps), (icon::COLUMNS, "Molding", bead)]
		} else {
			let of = |f: fn(f32) -> f32| (0..=4).map(|i| [i as f32 / 4.0, f(i as f32 / 4.0)]).collect::<Vec<_>>();
			vec![(icon::LINE_SEGMENT, "Linear", vec![[0.0, 0.0], [1.0, 1.0]]), (icon::WAVE_SINE, "Smooth", of(|x| x * x * (3.0 - 2.0 * x))), (icon::TREND_UP, "Sharp", of(|x| x * x)), (icon::CIRCLE_HALF, "Round", of(|x| (2.0 * x - x * x).sqrt())), (icon::MOUNTAINS, "Middle", vec![[0.0, 0.0], [0.5, 1.0], [1.0, 0.0]])]
		};
		for (i, t, p) in sets {
			if ui.small_button(i).on_hover_text(tr(t)).clicked() {
				(l, changed, at) = (p, true, None);
			}
		}
		if crate::widgets::small_icon(ui, icon::FLIP_HORIZONTAL, false).on_hover_text(tr("Mirror")).clicked() {
			l = if profile { l.iter().rev().map(|p| [1.0 - p[1], 1.0 - p[0]]).collect() } else { l.iter().rev().map(|p| [1.0 - p[0], p[1]]).collect() };
			(changed, at) = (true, None);
		}
	});
	let w = ui.available_width().min(260.0);
	let (rect, r) = ui.allocate_exact_size(Vec2::new(w, if profile { w } else { w * 0.62 }), Sense::click_and_drag());
	cx.spot(&info.name, rect);
	let body = rect.shrink(8.0);
	let to = |p: [f32; 2]| Pos2::new(body.left() + p[0] * body.width(), body.bottom() - p[1] * body.height());
	let of = |p: Pos2| [((p.x - body.left()) / body.width()).clamp(0.0, 1.0), ((body.bottom() - p.y) / body.height()).clamp(0.0, 1.0)];
	let near = |l: &[[f32; 2]], p: Pos2| (0..l.len()).map(|i| (i, to(l[i]).distance(p))).filter(|x| x.1 < 9.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0);
	let round = |v: f32| (v * 1e3).round() / 1e3;
	// place of a new point: between its neighbours, for a profile on the nearest piece
	let slot = |l: &[[f32; 2]], q: [f32; 2]| {
		if !profile {
			return l.partition_point(|p| p[0] < q[0]).clamp(1, l.len() - 1);
		}
		let far = |a: [f32; 2], b: [f32; 2]| { let (a, b, q) = (glam::Vec2::from(a), glam::Vec2::from(b), glam::Vec2::from(q)); let d = b - a; (a + d * ((q - a).dot(d) / d.length_squared().max(1e-9)).clamp(0.0, 1.0)).distance(q) };
		(1..l.len()).min_by(|a, b| far(l[a - 1], l[*a]).total_cmp(&far(l[b - 1], l[*b]))).unwrap_or(1)
	};
	if (r.drag_started() || r.clicked())
		&& let Some(p) = ui.input(|i| i.pointer.press_origin()).or(r.interact_pointer_pos())
	{
		at = near(&l, p).or_else(|| {
			let q = of(p);
			let k = slot(&l, q);
			l.insert(k, q.map(round));
			changed = true;
			Some(k)
		});
	}
	if r.dragged()
		&& let (Some(i), Some(p)) = (at, r.interact_pointer_pos())
		&& r.drag_delta() != Vec2::ZERO
	{
		let mut q = of(p);
		if ui.input(|i| i.modifiers.command) {
			q = q.map(|v| (v * 10.0).round() / 10.0);
		}
		let end = i == 0 || i + 1 == l.len();
		if profile && end {
			q = l[i];
		} else if !profile {
			q[0] = if i == 0 { 0.0 } else if i + 1 == l.len() { 1.0 } else { q[0].clamp(l[i - 1][0], l[i + 1][0]) };
		}
		if q.map(round) != l[i] {
			l[i] = q.map(round);
			changed = true;
		}
	}
	let gone = r.secondary_clicked().then(|| r.interact_pointer_pos().and_then(|p| near(&l, p))).flatten().or_else(|| at.filter(|_| r.hovered() && (cx.press("Delete") || cx.press("X"))));
	if let Some(i) = gone.filter(|i| *i > 0 && *i + 1 < l.len()) {
		l.remove(i);
		(changed, at) = (true, None);
	}
	// ---- the picture
	let p = ui.painter_at(rect);
	p.rect(rect, 3.0, theme::INPUT, Stroke::new(1.0, theme::EDGE), StrokeKind::Inside);
	for i in 1..4 {
		let t = i as f32 / 4.0;
		p.vline(to([t, 0.0]).x, body.y_range(), Stroke::new(1.0, theme::LINE));
		p.hline(body.x_range(), to([0.0, t]).y, Stroke::new(1.0, theme::LINE));
	}
	let line: Vec<Pos2> = if profile { l.iter().map(|q| to(*q)).collect() } else { (0..=96).map(|i| { let x = i as f32 / 96.0; to([x, curvemap::eval(&l, x)]) }).collect() };
	if profile {
		// what is left of the material: below and to the right
		let mut m = egui::Mesh::default();
		let c = theme::ACCENT.gamma_multiply(0.12);
		for w in line.windows(2) {
			let k = m.vertices.len() as u32;
			for q in [w[0], w[1], to([1.0, 0.0])] {
				m.colored_vertex(q, c);
			}
			m.add_triangle(k, k + 1, k + 2);
		}
		p.add(Shape::mesh(m));
	}
	p.add(Shape::line(line, Stroke::new(1.6, theme::ACTIVE)));
	for (i, q) in l.iter().enumerate() {
		p.circle(to(*q), 3.5, if at == Some(i) { Color32::WHITE } else { theme::SELECT }, Stroke::new(1.0, theme::BG));
	}
	r.on_hover_text(tr("Click: new point, drag: move, right click: remove, Ctrl: snap"));
	if let Some(i) = at {
		for (k, t) in ["X", "Y"].into_iter().enumerate() {
			let mut v = l[i][k] as f64;
			if labelled(ui, t, |ui, w| Num { min: Some(0.0), max: Some(1.0), ..Default::default() }.show(ui, &mut v, w)).0.changed() {
				l[i][k] = round(v as f32);
				changed = true;
			}
		}
		ui.data_mut(|d| d.insert_temp(id, i));
	} else {
		ui.data_mut(|d| d.remove::<usize>(id));
	}
	if changed {
		cx.set(path, &curvemap::value(&l));
	}
	Some(changed)
}
