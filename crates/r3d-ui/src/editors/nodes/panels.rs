//! What the properties editor shows of graphs: materials, worlds, lights and the inputs of a nodes modifier.
use super::{Thumbs, field, group_choice, has_nodes, surface};
use crate::cx::Cx;
use crate::i18n::{fold, message, node, tr};
use crate::props::{self, labelled, panel, rows};
use crate::theme;
use egui::{Button, Color32, RichText, ScrollArea, Ui, Vec2};
use egui_phosphor::regular as icon;
use r3d_core::defs::SocketKind;
use r3d_core::reflect::seg;
use r3d_core::{DataKind, DataRef, Id, Object, PropKind, Value};
use r3d_geonodes::modifier;
use r3d_nodes::graph;
use serde_json::{Value as Json, json};

fn screen(c: glam::Vec4) -> Color32 {
	let g = |v: f32| (r3d_render::film::srgb(v.clamp(0.0, 1.0)) * 255.0) as u8;
	Color32::from_rgb(g(c.x), g(c.y), g(c.z))
}
/// Slots of the object, the material in the active one, its nodes from the surface backwards.
pub fn material(cx: &mut Cx, ui: &mut Ui, o: Id<Object>, thumbs: &mut Thumbs) {
	let base = cx.path(o);
	let x = cx.s.doc.objects.get(o).unwrap().clone();
	let data = x.data.map(|d| cx.s.doc.path_of(d)).unwrap_or_default();
	let slots = match cx.s.doc.get_value(&format!("{data}/materials")) {
		Ok(Value::List(l)) => l.len(),
		_ => 0,
	};
	let act = (x.active_material as usize).min(slots.saturating_sub(1));
	egui::Frame::new().fill(theme::INPUT).corner_radius(theme::ROUND_CARD).inner_margin(3).show(ui, |ui| {
		let w = ui.available_width();
		ui.set_width(w);
		ui.spacing_mut().item_spacing.y = 1.0;
		for i in 0..slots {
			let m = cx.s.doc.material_in(&x, i);
			let (n, c) = m.and_then(|m| cx.s.doc.materials.get(m)).map(|m| (m.name.clone(), m.viewport_color)).unwrap_or((tr("Empty slot").into(), glam::Vec4::splat(0.5)));
			let r = props::entry(ui, i == act, &format!("       {n}"), w, 24.0);
			ui.painter().circle(r.rect.left_center() + Vec2::X * 14.0, 6.0, screen(c), egui::Stroke::new(1.0, theme::EDGE));
			if r.clicked() {
				cx.run("prop.set", json!({ "path": format!("{base}/active_material"), "value": i }));
			}
		}
		if slots == 0 {
			ui.horizontal(|ui| {
				ui.add_space(6.0);
				ui.label(RichText::new(tr("No material yet")).color(theme::DIM));
			});
		}
	});
	ui.horizontal(|ui| {
		if ui.button(format!("{}  {}", icon::PLUS, tr("New"))).clicked() {
			cx.run("material.new", json!({ "objects": [x.name], "slot": act }));
		}
		library(cx, ui, &x.name, act);
		if slots > 0 && cx.s.reg.get("material.assign_faces").is_some_and(|c| c.available(&cx.s).is_ok()) && ui.button(tr("Assign")).on_hover_text(tr("Give the slot to the selected faces")).clicked() {
			cx.run("material.assign_faces", json!({ "object": x.name, "slot": act }));
		}
		ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
			ui.spacing_mut().item_spacing.x = 1.0;
			let slot = |to: usize| json!({ "object": x.name, "slot": act, "to": to });
			let copy = cx.s.doc.material_in(&x, act).and_then(|m| cx.s.doc.materials.get(m)).map(|m| m.name.clone());
			crate::widgets::dots(ui, |ui| {
				let mut one = |ui: &mut Ui, on: bool, i: &str, t: &str, id: &str, p: Json| {
					if ui.add_enabled(on, Button::new(format!("{i}  {}", tr(t)))).clicked() {
						cx.run(id, p);
					}
				};
				one(ui, copy.is_some(), icon::COPY, "A copy for this object", "material.copy", json!({ "material": copy, "objects": [x.name] }));
				one(ui, slots > 1 && act > 0, icon::CARET_UP, "Move Up", "material.move_slot", slot(act.saturating_sub(1)));
				one(ui, act + 1 < slots, icon::CARET_DOWN, "Move Down", "material.move_slot", slot(act + 1));
			});
			if slots > 0 && crate::widgets::small_icon(ui, icon::MINUS, false).on_hover_text(tr("Remove Slot")).clicked() {
				cx.run("material.remove_slot", slot(0));
			}
			if crate::widgets::small_icon(ui, icon::PLUS, false).on_hover_text(tr("Add Slot")).clicked() {
				cx.run("material.add_slot", slot(0));
			}
		});
	});
	if slots == 0 {
		return;
	}
	let q = if x.material_slots.get(act).is_some_and(|m| *m != Id::NONE) { format!("{base}/material_slots") } else { format!("{data}/materials") };
	let v = cx.s.doc.get_value(&format!("{q}/{act}")).unwrap_or(Value::None);
	let w = ui.available_width() - 4.0;
	if let (_, Some(v)) = props::reference(cx, ui, "slot", DataKind::Material, &v, w) {
		cx.run("prop.set", json!({ "path": format!("{q}/{act}"), "value": v.as_str() }));
	}
	let Some(m) = cx.s.doc.material_in(&x, act) else { return };
	let p = cx.path(m);
	nodes(cx, ui, m.into(), "Surface", thumbs);
	panel(ui, "Settings", false, |ui| {
		rows(cx, ui, &p, &["alpha_mode", "alpha_clip", "backface_culling", "displacement", "pass_index"]);
	});
	panel(ui, "Viewport Display", false, |ui| {
		rows(cx, ui, &p, &["viewport_color", "viewport_metallic", "viewport_roughness"]);
	});
}
/// Ready materials by name, category or what they are said to be.
fn library(cx: &mut Cx, ui: &mut Ui, object: &str, slot: usize) {
	let mut pick = None;
	let b = ui.button(format!("{}  {}", icon::BOOKS, tr("Library")));
	crate::widgets::drop_on(&b, |ui| {
		ui.set_width(260.0);
		let id = egui::Id::unique("material library");
		let mut q: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
		let r = crate::widgets::search(ui, &mut q, 260.0);
		if !r.has_focus() && q.is_empty() {
			r.request_focus();
		}
		let words = fold(&q);
		ui.data_mut(|d| d.insert_temp(id, q));
		ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
			let mut last = "";
			for p in r3d_nodes::commands::library::presets() {
				let all = fold(&format!("{} {} {} {} {} {}", p.name, p.category, p.doc, tr(&props::nice(&p.name)), tr(&props::nice(&p.category)), tr(&p.doc)));
				if !words.split_whitespace().all(|w| all.contains(w)) {
					continue;
				}
				if last != p.category {
					last = &p.category;
					ui.label(RichText::new(tr(&props::nice(last))).color(theme::DIM));
				}
				if props::entry(ui, false, tr(&props::nice(&p.name)), ui.available_width(), 19.0).on_hover_text(tr(&p.doc)).clicked() {
					pick = Some(&p.name);
					ui.close();
				}
			}
		});
	});
	if let Some(p) = pick {
		cx.run("material.library", json!({ "preset": p, "objects": [object], "slot": slot }));
	}
}
/// The nodes of a material, world or light in a panel, or a button to begin with them.
pub fn nodes(cx: &mut Cx, ui: &mut Ui, r: DataRef, title: &str, thumbs: &mut Thumbs) {
	let p = cx.s.doc.path_of(r);
	if !has_nodes(&cx.s.doc, r) {
		if ui.button(format!("{}  {}", icon::GRAPH, tr("Use Nodes"))).clicked() {
			cx.run("node.start", json!({ "tree": p }));
		}
		return;
	}
	panel(ui, title, true, |ui| {
		surface::tree(cx, ui, r, thumbs);
		if r.kind != DataKind::Material && ui.button(tr("Without Nodes")).on_hover_text(tr("Back to the plain settings")).clicked() {
			cx.run("node.delete", json!({ "tree": p, "nodes": ["*"] }));
		}
	});
}

/// Inputs of the group a `nodes` modifier runs, attributes for its outputs, and what went wrong.
pub fn modifier(cx: &mut Cx, ui: &mut Ui, o: Id<Object>, at: usize) {
	let Some((object, m)) = cx.s.doc.objects.get(o).and_then(|x| Some((x.name.clone(), x.modifiers.get(at)?.clone()))) else { return };
	let base = format!("{}/modifiers/{at}/params", cx.path(o));
	let g = m.params.get(modifier::GROUP).and_then(|v| v.as_ref()).and_then(|r| r.id::<r3d_core::NodeGroup>()).filter(|g| cx.s.doc.node_groups.get(*g).is_some());
	ui.horizontal(|ui| {
		let w = ui.available_width() - 56.0;
		if let Some(n) = group_choice(cx, ui, &m.name, g, r3d_core::TreeKind::Geometry, w) {
			cx.run("nodes.set", json!({ "object": object, "modifier": m.name, "group": n }));
		}
		if crate::widgets::icon_button(ui, icon::PLUS, false).on_hover_text(tr("New graph")).clicked()
			&& let Some(r) = cx.run("node.new_group", json!({ "kind": "geometry", "name": "Geometry Nodes" }))
		{
			let n = r["path"].as_str().and_then(|p| p.strip_prefix("node_groups/")).unwrap_or("").to_string();
			cx.run("nodes.set", json!({ "object": object, "modifier": m.name, "group": n }));
		}
		if crate::widgets::icon_button(ui, icon::GRAPH, false).on_hover_text(tr("Edit the graph")).clicked() {
			cx.show_editor = Some("geometry");
		}
	});
	let Some(g) = g else { return };
	let Some(face) = cx.s.doc.node_groups.get(g).map(|g| g.nodes.interface.clone()) else { return };
	let set = |cx: &mut Cx, k: &str, v: Json| {
		cx.run("nodes.set", json!({ "object": object, "modifier": m.name, "inputs": { k: v } }));
	};
	let room = ui.available_width() - 26.0;
	let mut panel = String::new();
	for i in face.iter().filter(|i| !i.output && i.kind != "geometry") {
		let s = graph::iface_socket(i);
		if matches!(s.kind, SocketKind::Bundle | SocketKind::Closure) {
			continue;
		}
		if i.panel != panel {
			panel = i.panel.clone();
			ui.label(RichText::new(node(panel.rsplit('/').next().unwrap_or(""))).strong());
		}
		let mut info = s.info();
		if let Some(k) = super::canvas::holds(s.kind) {
			info.kind = PropKind::Ref(k);
		} else if s.kind == SocketKind::Menu {
			info.kind = super::canvas::words(cx.s.doc.node_groups.get(g).map(|x| graph::menu_of(&cx.s.doc, &x.nodes, &i.name, 0)).unwrap_or_default());
		}
		let now = m.params.get(&i.name).filter(|v| **v != Value::None).cloned();
		let named = match &now {
			Some(Value::Map(m)) => m.get("attribute").map(|a| a.as_str().unwrap_or("").to_string()),
			_ => None,
		};
		let fields = matches!(s.kind, SocketKind::Float | SocketKind::Int | SocketKind::Bool | SocketKind::Vector | SocketKind::Color | SocketKind::Rotation);
		ui.horizontal_top(|ui| {
			ui.spacing_mut().item_spacing.x = 2.0;
			ui.vertical(|ui| {
				ui.set_width(room);
				match &named {
					Some(n) => {
						if let Some(n) = labelled(ui, node(&i.name), |ui, w| field::typed(ui, (&base, &i.name), n, w)).0 {
							set(cx, &i.name, json!({ "attribute": n }));
						}
					}
					None => drop(props::loose(cx, ui, &format!("{base}/{}", seg(&i.name)), &info, now.clone().unwrap_or_else(|| i.default.clone()))),
				}
			});
			if fields {
				let on = named.is_some();
				if crate::widgets::icon_button(ui, icon::DATABASE, on).on_hover_text(tr("An attribute instead of a value")).clicked() {
					set(cx, &i.name, if on { Json::Null } else { json!({ "attribute": "" }) });
				}
			}
		});
	}
	let outs: Vec<_> = face.iter().filter(|i| i.output && i.kind != "geometry").collect();
	if !outs.is_empty() {
		ui.label(RichText::new(tr("Attributes for the outputs")).color(theme::DIM));
		for i in outs {
			let key = format!("{}{}", modifier::OUT, i.name);
			let now = match m.params.get(&key) {
				Some(Value::Str(s)) => s.clone(),
				Some(Value::Map(m)) => m.get("attribute").and_then(|a| a.as_str()).unwrap_or("").to_string(),
				_ => String::new(),
			};
			if let Some(n) = labelled(ui, node(&i.name), |ui, w| field::typed(ui, (&base, &key), &now, w)).0 {
				set(cx, &key, json!(n));
			}
		}
	}
	if let Some(r) = modifier::report(o, &m.name) {
		for w in &r.warnings {
			let t = format!("{} {}: {}", icon::WARNING, w.node, message(&w.text));
			ui.add(egui::Label::new(RichText::new(t).color(if w.error { theme::ERROR } else { theme::ACTIVE })).wrap());
		}
		ui.label(RichText::new(super::canvas::clock(r.seconds)).color(theme::DIM));
	}
}
