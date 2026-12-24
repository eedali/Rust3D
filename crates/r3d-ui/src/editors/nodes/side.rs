//! The panel beside the graph: the active node, the sockets of the group, the graph as a whole.
use super::canvas::clock;
use super::{NodeEditor, Trail, field, paint, surface};
use crate::cx::Cx;
use crate::i18n::{message, node, tr};
use crate::props::{self, Num, labelled, panel};
use crate::theme;
use egui::{Button, RichText, ScrollArea, Sense, Ui, Vec2};
use egui_phosphor::regular as icon;
use r3d_core::defs::SocketKind;
use r3d_core::{DataKind, DataRef, IfaceSocket, NodeTree, PropInfo, Value};
use r3d_geonodes::modifier;
use r3d_nodes::commands::tree_of;
use r3d_nodes::graph;
use serde_json::{Value as Json, json};

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Tab {
	#[default]
	Node,
	Group,
	Tree,
}

impl NodeEditor {
	pub(super) fn side(&mut self, cx: &mut Cx, ui: &mut Ui, t: &Trail) {
		ui.horizontal(|ui| {
			for (k, n) in [(Tab::Node, "Node"), (Tab::Group, "Group"), (Tab::Tree, "Tree")] {
				ui.selectable_value(&mut self.tab, k, tr(n));
			}
		});
		let Some(tree) = tree_of(&cx.s.doc, t.now).cloned() else { return };
		let base = cx.s.doc.path_of(t.now);
		ScrollArea::vertical().id_salt(self.tab as u8).auto_shrink(false).show(ui, |ui| {
			ui.spacing_mut().item_spacing.y = 4.0;
			match self.tab {
				Tab::Node => self.side_node(cx, ui, t.now, &tree, &base),
				Tab::Group => group(cx, ui, t.now, &tree, &base),
				Tab::Tree => self.side_tree(cx, ui, t, &tree, &base),
			}
			ui.add_space(20.0);
		});
	}
	fn side_node(&mut self, cx: &mut Cx, ui: &mut Ui, r: DataRef, t: &NodeTree, base: &str) {
		let Some(n) = t.node(self.active) else {
			ui.label(RichText::new(tr("No active node")).color(theme::DIM));
			return;
		};
		let d = graph::def_of(&n.kind).ok();
		panel(ui, d.as_ref().map_or(&n.kind, |d| &d.label), true, |ui| {
			if let Some(d) = d.as_ref().filter(|d| !d.desc.is_empty()) {
				ui.label(RichText::new(tr(&d.desc)).color(theme::DIM));
			}
			for (k, now) in [("name", &n.name), ("label", &n.label)] {
				let new = labelled(ui, node(&props::nice(k)), |ui, w| field::typed(ui, (base, n.id, k), now, w)).0;
				if let Some(v) = new {
					cx.run("node.rename", json!({ "tree": base, "node": n.name, k: v }));
				}
			}
			for (id, l, mut on) in [("node.mute", "Mute", n.mute), ("node.collapse", "Hide", n.collapsed)] {
				if crate::widgets::check(ui, &mut on, tr(l)).changed() {
					cx.run(id, json!({ "tree": base, "nodes": [n.name], "on": on }));
				}
			}
			let i = PropInfo { label: "Width".into(), min: Some(60.0), max: Some(1600.0), step: Some(1.0), ..float() };
			let p = super::canvas::path_in(base, r, n, "width", "");
			props::loose(cx, ui, p.trim_end_matches('/'), &i, Value::Float(n.width as f64));
			let hidden = !n.hidden.is_empty();
			if ui.button(tr(if hidden { "Show All Sockets" } else { "Hide Unused Sockets" })).clicked() {
				cx.run("node.hide_sockets", json!({ "tree": base, "nodes": [n.name], "on": !hidden }));
			}
		});
		let s = graph::sockets(&cx.s.doc, t, n);
		panel(ui, "Settings", true, |ui| surface::settings(cx, ui, r, n, &mut self.thumbs));
		if !s.inputs.is_empty() {
			panel(ui, "Inputs", true, |ui| {
				for i in s.inputs.iter().filter(|i| graph::visible(n, &i.show_if)) {
					if let Some(l) = t.input_link(n.id, &i.name) {
						let from = t.node(l.from).map(|n| n.name.clone()).unwrap_or_default();
						labelled(ui, tr(&i.label), |ui, _| {
							if ui.add(Button::new(RichText::new(format!("{} {from}", icon::ARROW_BEND_UP_LEFT)).color(theme::DIM)).frame(false)).clicked() {
								cx.run("node.select", json!({ "tree": base, "nodes": [from], "mode": "set" }));
								self.active = l.from;
								self.fit = Some(true);
							}
						});
					} else if field::settable(i) {
						surface::input(cx, ui, r, n, i);
					}
				}
			});
		}
	}
	fn side_tree(&mut self, cx: &mut Cx, ui: &mut Ui, t: &Trail, tree: &NodeTree, base: &str) {
		panel(ui, "Graph", true, |ui| {
			let new = labelled(ui, tr("Name"), |ui, w| field::typed(ui, base, cx.s.doc.name_of(t.now).unwrap_or_default(), w)).0;
			if let Some(n) = new {
				cx.run("data.rename", json!({ "target": base, "name": n }));
			}
			if t.now.kind == DataKind::NodeGroup {
				props::rows(cx, ui, base, &["description"]);
				let users = users(cx, t.now);
				labelled(ui, tr("Used by"), |ui, _| ui.label(users.len().to_string()).on_hover_text(users.join("\n")));
			}
			for (l, n) in [("Nodes", tree.nodes.len()), ("Links", tree.links.len())] {
				labelled(ui, tr(l), |ui, _| ui.label(n.to_string()));
			}
			ui.horizontal(|ui| {
				if ui.button(tr("Arrange")).clicked() {
					cx.run("node.layout", json!({ "tree": base, "nodes": ["*"] }));
					self.fit = Some(false);
				}
				if ui.button(tr("Find Node")).clicked() {
					cx.invoke("node.find");
				}
			});
		});
		let mut list: Vec<(String, String, bool)> = graph::check(&cx.s.doc, tree).into_iter().map(|(n, m)| (n, m, true)).collect();
		let pre: String = t.steps.iter().map(|s| format!("{s}/")).collect();
		if let Some((o, m)) = &t.runs
			&& let Some(rep) = modifier::report(*o, m)
		{
			list.extend(rep.warnings.iter().filter_map(|w| Some((w.node.strip_prefix(&pre)?.to_string(), w.text.clone(), w.error))));
			if self.times {
				let mut l: Vec<(String, f64)> = rep.times.iter().filter_map(|(n, s)| Some((n.strip_prefix(&pre)?.to_string(), *s))).filter(|x| !x.0.contains('/')).collect();
				l.sort_by(|a, b| b.1.total_cmp(&a.1));
				panel(ui, "Time", true, |ui| {
					labelled(ui, tr("All"), |ui, _| ui.label(clock(rep.seconds)));
					for (n, s) in l.iter().take(20) {
						if labelled(ui, n, |ui, _| ui.add(Button::new(clock(*s)).frame(false))).0.clicked() {
							self.show(cx, tree, base, n);
						}
					}
				});
			}
		}
		if !list.is_empty() {
			panel(ui, "Warnings", true, |ui| {
				for (n, text, bad) in list {
					let c = if bad { theme::ERROR } else { theme::ACTIVE };
					if ui.add(Button::new(RichText::new(format!("{} {n}: {}", icon::WARNING, message(&text))).color(c)).frame(false).wrap()).clicked() {
						self.show(cx, tree, base, n.split('/').next().unwrap_or(&n));
					}
				}
			});
		}
	}
	/// Select a node and bring it into sight.
	fn show(&mut self, cx: &mut Cx, t: &NodeTree, base: &str, n: &str) {
		if let Some(x) = t.find(n) {
			cx.run("node.select", json!({ "tree": base, "nodes": [n], "mode": "set" }));
			self.active = x.id;
			self.fit = Some(true);
		}
	}
}
fn float() -> PropInfo {
	r3d_core::defs::PropDef::new("x", 0.0).info()
}
fn users(cx: &Cx, r: DataRef) -> Vec<String> {
	let doc = &cx.s.doc;
	let mut l: Vec<String> = r3d_nodes::commands::trees(doc).into_iter().filter(|t| tree_of(doc, *t).is_some_and(|t| t.nodes.iter().any(|n| n.kind == "group" && DataRef::from(n.group) == r))).map(|t| doc.path_of(t)).collect();
	for (_, o) in doc.objects.iter() {
		l.extend(o.modifiers.iter().filter(|m| m.kind == modifier::KIND && m.params.get(modifier::GROUP).and_then(|v| v.as_ref()) == Some(r)).map(|m| format!("{}: {}", o.name, m.name)));
	}
	l
}

/// Keeps a value while the mouse holds it and hands it over when it lets go.
fn later(ui: &mut Ui, id: egui::Id, now: &Value, show: impl FnOnce(&mut Ui, Value) -> Option<Value>) -> Option<Value> {
	let kept: Option<Value> = ui.data(|d| d.get_temp(id));
	let new = show(ui, kept.clone().unwrap_or_else(|| now.clone()));
	if let Some(v) = &new {
		ui.data_mut(|d| d.insert_temp(id, v.clone()));
	}
	let v = new.or(kept)?;
	if ui.input(|i| i.pointer.any_down()) || ui.ctx().text_edit_focused() {
		return None;
	}
	ui.data_mut(|d| d.remove::<Value>(id));
	(v != *now).then_some(v)
}
/// Sockets of the group: add, remove, move, and everything about the chosen one.
fn group(cx: &mut Cx, ui: &mut Ui, r: DataRef, t: &NodeTree, base: &str) {
	if r.kind != DataKind::NodeGroup {
		ui.label(RichText::new(tr("Only groups have sockets of their own. Ctrl+G makes one from the selected nodes.")).color(theme::DIM));
		return;
	}
	let id = ui.scope_id().with(("sockets", base));
	let (mut out, mut name): (bool, String) = ui.data(|d| d.get_temp(id)).unwrap_or_default();
	for output in [false, true] {
		let l: Vec<&IfaceSocket> = t.interface.iter().filter(|i| i.output == output).collect();
		panel(ui, if output { "Outputs" } else { "Inputs" }, true, |ui| {
			for i in &l {
				let k = SocketKind::from_name(&i.kind).unwrap_or_default();
				let on = out == output && name == i.name;
				let b = Button::selectable(on, format!("      {}", i.name)).shortcut_text(RichText::new(node(&props::nice(&i.kind))).color(theme::DIM));
				let q = ui.add_sized([ui.available_width(), 20.0], b);
				paint::socket(ui.painter(), q.rect.left_center() + Vec2::X * 11.0, k, false, 4.6, 1.0, false);
				let q = if i.desc.is_empty() { q } else { q.on_hover_text(&i.desc) };
				if q.clicked() {
					(out, name) = (output, i.name.clone());
				}
			}
			let at = l.iter().position(|i| out == output && i.name == name);
			ui.horizontal(|ui| {
				crate::widgets::menu(ui, icon::PLUS, |ui| {
					for (k, l) in field::kinds(t.kind) {
						let b = ui.add(Button::new(format!("      {}", node(&l))));
						paint::socket(ui.painter(), b.rect.left_center() + Vec2::X * 11.0, SocketKind::from_name(&k).unwrap_or_default(), false, 4.6, 1.0, false);
						if b.clicked() {
							let r = cx.run("node.socket_add", json!({ "tree": base, "name": l, "kind": k, "output": output }));
							if let Some(n) = r.as_ref().and_then(|r| r["socket"].as_str()) {
								(out, name) = (output, n.into());
							}
							ui.close();
						}
					}
				})
				.response
				.on_hover_text(tr("Add a socket"));
				let Some(at) = at else { return };
				let p = |more: Json| {
					let mut j = json!({ "tree": base, "name": name, "output": output });
					more.as_object().into_iter().flatten().for_each(|(k, v)| j[k] = v.clone());
					j
				};
				if crate::widgets::icon_button(ui, icon::MINUS, false).on_hover_text(tr("Remove")).clicked() {
					cx.run("node.socket_remove", p(json!({})));
				}
				if ui.add_enabled(at > 0, Button::new(icon::CARET_UP)).on_hover_text(tr("Move Up")).clicked() {
					cx.run("node.socket_move", p(json!({ "to": at.saturating_sub(1) })));
				}
				if ui.add_enabled(at + 1 < l.len(), Button::new(icon::CARET_DOWN)).on_hover_text(tr("Move Down")).clicked() {
					cx.run("node.socket_move", p(json!({ "to": at + 1 })));
				}
			});
		});
	}
	if let Some(i) = t.interface.iter().find(|i| i.output == out && i.name == name) {
		panel(ui, "Socket", true, |ui| {
			let set = |cx: &mut Cx, more: Json| {
				let mut j = json!({ "tree": base, "name": i.name, "output": out });
				more.as_object().into_iter().flatten().for_each(|(k, v)| j[k] = v.clone());
				cx.run("node.socket_set", j)
			};
			if let Some(n) = labelled(ui, tr("Name"), |ui, w| field::typed(ui, (base, &i.name, "name"), &i.name, w)).0
				&& let Some(r) = set(cx, json!({ "rename": n }))
			{
				name = r["socket"].as_str().unwrap_or(&n).into();
			}
			let kinds = field::kinds(t.kind);
			if let Some(k) = labelled(ui, tr("Kind"), |ui, w| props::choice(ui, (base, "kind"), &i.kind, &kinds, w)).0.1 {
				set(cx, json!({ "kind": k }));
			}
			if let Some(d) = labelled(ui, tr("Description"), |ui, w| field::typed(ui, (base, &i.name, "desc"), &i.desc, w)).0 {
				set(cx, json!({ "desc": d }));
			}
			let k = SocketKind::from_name(&i.kind).unwrap_or_default();
			if !out && matches!(k, SocketKind::Float | SocketKind::Int | SocketKind::Bool | SocketKind::Vector | SocketKind::Color | SocketKind::Rotation | SocketKind::String) {
				let mut info = graph::iface_socket(i).info();
				info.label = "Default".into();
				let fid = id.with((&i.name, "default"));
				let new = later(ui, fid, &i.default, |ui, v| plain(cx, ui, &info, v));
				if let Some(v) = new {
					set(cx, json!({ "default": v.to_json() }));
				}
			}
			if !out && matches!(k, SocketKind::Float | SocketKind::Int | SocketKind::Vector) {
				for (key, now, far) in [("min", i.min, "No lower limit"), ("max", i.max, "No upper limit")] {
					let label = tr(if key == "min" { "Smallest" } else { "Largest" });
					let v = Value::Float(now.unwrap_or(if key == "min" { 0.0 } else { 1.0 }));
					let new = later(ui, id.with((&i.name, key)), &v, |ui, v| {
						let mut x = v.as_f64().unwrap_or(0.0);
						let r = labelled(ui, label, |ui, w| Num { prefix: if now.is_none() { icon::INFINITY } else { "" }, ..Default::default() }.show(ui, &mut x, w)).0;
						let changed = r.changed();
						if now.is_none() {
							r.on_hover_text(tr(far));
						}
						changed.then_some(Value::Float(x))
					});
					if let Some(v) = new {
						set(cx, json!({ key: v.as_f64() }));
					}
				}
				if (i.min.is_some() || i.max.is_some()) && ui.button(tr("Remove Limits")).clicked() {
					set(cx, json!({ "unlimited": true }));
				}
			}
		});
	}
	ui.data_mut(|d| d.insert_temp(id, (out, name)));
	ui.allocate_response(Vec2::ZERO, Sense::hover());
}
/// A row for a value that belongs to no property.
fn plain(cx: &mut Cx, ui: &mut Ui, i: &PropInfo, v: Value) -> Option<Value> {
	use r3d_core::PropKind::*;
	match &i.kind {
		Vec(n) if !i.color => {
			let mut a = v.vec4().to_array();
			let mut hit = false;
			for (k, x) in a.iter_mut().enumerate().take(*n as usize) {
				let mut y = *x as f64;
				hit |= labelled(ui, if k == 0 { tr(&i.label) } else { "" }, |ui, w| Num { prefix: ["X", "Y", "Z", "W"][k], ..Num::of(i) }.show(ui, &mut y, w)).0.changed();
				*x = y as f32;
			}
			hit.then(|| Value::Vec3(glam::Vec3::new(a[0], a[1], a[2])))
		}
		Bool => {
			let mut b = v.as_bool().unwrap_or(false);
			crate::widgets::check(ui, &mut b, tr(&i.label)).changed().then_some(Value::Bool(b))
		}
		_ => labelled(ui, tr(&i.label), |ui, w| props::field(cx, ui, "default", i, v, None, w)).0.and_then(|x| x.1),
	}
}
