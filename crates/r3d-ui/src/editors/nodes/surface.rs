//! Nodes as rows of a panel: the settings and inputs of one node, or a whole graph from its output backwards.
use super::canvas::{info_of, part, path_in, value};
use super::search::{self, Purpose, Search};
use super::{Thumbs, field, paint};
use crate::cx::Cx;
use crate::i18n::{node, tr};
use crate::props;
use crate::theme;
use egui::{Button, Color32, Rect, RichText, Sense, Ui, Vec2};
use egui_phosphor::regular as icon;
use r3d_core::defs::{SocketDef, SocketKind};
use r3d_core::{DataRef, Image, Node, TreeKind, Value};
use r3d_nodes::commands::tree_of;
use r3d_nodes::graph::{self, What};
use serde_json::json;

/// Settings of a node; ramps, curves, lists and pictures as on the canvas.
pub fn settings(cx: &mut Cx, ui: &mut Ui, r: DataRef, n: &Node, thumbs: &mut Thumbs) {
	let base = cx.s.doc.path_of(r);
	let Ok(d) = graph::def_of(&n.kind) else { return };
	let Some(t) = tree_of(&cx.s.doc, r).cloned() else { return };
	let whole = Node { collapsed: false, ..n.clone() };
	let s = graph::sockets(&cx.s.doc, &t, n);
	let (rows, _) = graph::rows(&cx.s.doc, &t, &whole, &s, &|_, _| false);
	let id = ui.scope_id().with((&base, &n.name));
	let z = ui.spacing().interact_size.y / 18.0;
	let mut done = Vec::new();
	let space = |ui: &mut Ui, h: f32| ui.allocate_exact_size(Vec2::new(ui.available_width() - 4.0, h * z), Sense::hover()).0.with_min_x(ui.cursor().left() + 8.0);
	for w in rows {
		match w.what {
			What::Group => {
				if let Some(g) = super::group_choice(cx, ui, &n.name, Some(n.group), t.kind, ui.available_width() - 8.0) {
					cx.run("node.set", json!({ "tree": base, "node": n.name, "set": { "group": g } }));
				}
			}
			What::Ramp(k) => {
				done.extend(["stops", "interpolation", "mode", "hue"]);
				let q = space(ui, w.h);
				let get = |k: &str| value(n, k, None, Some(&d));
				field::ramp(cx, ui, &path_in(&base, r, n, "params", &d.props[k].name), &get, q, id.with("ramp"));
				for p in d.props.iter().filter(|p| ["interpolation", "mode", "hue"].contains(&p.name.as_str())) {
					props::loose(cx, ui, &path_in(&base, r, n, "params", &p.name), &p.info(), value(n, &p.name, None, Some(&d)));
				}
			}
			What::Curves => {
				let q = space(ui, w.h + 20.0);
				field::curves(cx, ui, path_in(&base, r, n, "params", "").trim_end_matches('/'), n, &d, q, true, id.with("curves"));
			}
			What::Items(k) => {
				let l = r3d_nodes::field::items(&value(n, &d.props[k].name, None, Some(&d)));
				for (name, kind) in l {
					ui.horizontal(|ui| {
						let w = ui.available_width() - 4.0;
						field::item(cx, ui, &base, n, &d.props[k].name, &name, kind, t.kind, w);
					});
				}
			}
			What::Picture(k) => {
				if let Some(i) = value(n, &d.props[k].name, None, Some(&d)).as_ref().and_then(|v| v.id::<Image>()) {
					let q = space(ui, w.h);
					field::thumbnail(cx, ui, i, q, thumbs);
				}
			}
			What::Setting(k) => {
				let p = &d.props[k];
				if !done.contains(&p.name.as_str()) {
					// in line with the names of the sockets
					ui.horizontal(|ui| {
						ui.add_space(12.0);
						ui.vertical(|ui| row(cx, ui, &path_in(&base, r, n, "params", &p.name), &p.info(), value(n, &p.name, None, Some(&d))));
					});
				}
			}
			_ => {}
		}
	}
	if let Some((z, list)) = graph::growing(&t, n)
		&& list != "count"
		&& ui.button(format!("{}  {}", icon::PLUS, tr("Add Item"))).clicked()
	{
		cx.run("node.item_add", json!({ "tree": base, "node": z.name, "kind": if t.kind == r3d_core::TreeKind::Shader { "color" } else { "float" } }));
	}
}
/// With keyframes and the like when the value is there, else from its default.
fn row(cx: &mut Cx, ui: &mut Ui, path: &str, i: &r3d_core::PropInfo, v: Value) {
	if cx.s.doc.get_value(path).is_ok_and(|v| v != Value::None) {
		props::row(cx, ui, path, i);
	} else {
		props::loose(cx, ui, path, i, v);
	}
}
/// An input nothing is plugged into.
pub fn input(cx: &mut Cx, ui: &mut Ui, r: DataRef, n: &Node, s: &SocketDef) {
	let Some(t) = tree_of(&cx.s.doc, r) else { return };
	if s.implicit && s.kind == SocketKind::Vector && t.kind == TreeKind::Shader && !s.name.contains("ormal") && !s.name.contains("angent") {
		places(cx, ui, r, n, s);
		return;
	}
	if !field::settable(s) {
		props::labelled(ui, node(&s.label), |ui, _| ui.label(RichText::new(if s.implicit && s.kind == SocketKind::Vector { tr("From the surface") } else { "" }).color(theme::DIM)));
		return;
	}
	let p = path_in(&cx.s.doc.path_of(r), r, n, part(n, s), &s.name);
	let i = info_of(&cx.s.doc, t, n, s);
	row(cx, ui, &p, &i, value(n, &s.name, Some(s), None));
}

/// Which coordinates an input takes that nothing is plugged into.
fn places(cx: &mut Cx, ui: &mut Ui, r: DataRef, n: &Node, s: &SocketDef) {
	let now = n.inputs.get(&s.name).and_then(|v| v.as_str()).unwrap_or("").to_string();
	let label = |w: &str| if w == "uv" { "UV".to_string() } else { format!("{}{}", w[..1].to_uppercase(), &w[1..]) };
	let l: Vec<(String, String)> = std::iter::once((String::new(), "From the surface".to_string())).chain(graph::PLACES.iter().map(|w| (w.to_string(), label(w)))).collect();
	let id = ui.scope_id().with((&n.name, &s.name, "place"));
	let ((_, new), _) = props::labelled(ui, node(&s.label), |ui, w| {
		let (r, new) = props::choice(ui, id, &now, &l, w);
		(r.on_hover_text(tr("The coordinates that are used while nothing is plugged in")), new)
	});
	if let Some(w) = new {
		let v = if w.is_empty() { json!(null) } else { json!(w) };
		cx.run("node.set", json!({ "tree": cx.s.doc.path_of(r), "node": n.name, "set": { s.name.as_str(): v } }));
	}
}

/// The nodes of a graph from its output backwards, each input with what is plugged into it unfolding below.
pub fn tree(cx: &mut Cx, ui: &mut Ui, r: DataRef, thumbs: &mut Thumbs) {
	let Some(t) = tree_of(&cx.s.doc, r) else { return };
	let ends: Vec<Node> = t.nodes.iter().filter(|n| n.kind.starts_with("output_") || n.kind == "group_output").cloned().collect();
	for e in ends.first().into_iter().chain(ends.iter().skip(1).filter(|_| r.kind == r3d_core::DataKind::NodeGroup)) {
		inputs(cx, ui, r, e, thumbs, &mut vec![e.id]);
	}
}
fn inputs(cx: &mut Cx, ui: &mut Ui, r: DataRef, n: &Node, thumbs: &mut Thumbs, way: &mut Vec<u32>) {
	let Some(t) = tree_of(&cx.s.doc, r).cloned() else { return };
	let base = cx.s.doc.path_of(r);
	let sockets = graph::sockets(&cx.s.doc, &t, n);
	for s in sockets.inputs.iter().filter(|s| graph::visible(n, &s.show_if)) {
		let from = t.links.iter().filter(|l| l.to == n.id && l.to_socket == s.name).filter_map(|l| t.node(l.from)).collect::<Vec<_>>();
		let id = ui.scope_id().with((&base, &n.name, &s.name));
		// surfaces are open, everything else folded
		let deep = way.len();
		let mut open = ui.data(|d| d.get_temp(id)).unwrap_or(s.kind == SocketKind::Shader && deep < 4);
		ui.horizontal(|ui| {
			ui.spacing_mut().item_spacing.x = 2.0;
			let (q, resp) = ui.allocate_exact_size(Vec2::new(12.0, 18.0), Sense::click());
			if !from.is_empty() {
				ui.painter().text(q.center(), egui::Align2::CENTER_CENTER, if open { icon::CARET_DOWN } else { icon::CARET_RIGHT }, egui::FontId::proportional(11.0), theme::DIM);
				if resp.clicked() {
					open = !open;
					ui.data_mut(|d| d.insert_temp(id, open));
				}
			}
			plug(cx, ui, &t, r, &base, n, s, &from);
			if from.is_empty() {
				ui.vertical(|ui| input(cx, ui, r, n, s));
			} else {
				let l: Vec<String> = from.iter().map(|f| super::canvas::title(&cx.s.doc, f, graph::def_of(&f.kind).ok().as_deref())).collect();
				props::labelled(ui, node(&s.label), |ui, w| {
					let b = Button::new(l.join(", ")).truncate().min_size(Vec2::new(w, 19.0));
					if ui.add(b).on_hover_text(tr("Click: fold or unfold")).clicked() {
						open = !open;
						ui.data_mut(|d| d.insert_temp(id, open));
					}
				});
			}
		});
		if !open {
			continue;
		}
		for f in from.iter().filter(|f| !way.contains(&f.id)).copied().cloned().collect::<Vec<_>>() {
			if way.len() > 24 {
				break;
			}
			way.push(f.id);
			let top = ui.cursor().top();
			let color = paint::kind(s.kind);
			let r2 = ui.indent(id.with(f.id), |ui| {
				if from.len() > 1 {
					ui.label(RichText::new(&f.name).strong());
				}
				settings(cx, ui, r, &f, thumbs);
				inputs(cx, ui, r, &f, thumbs, way);
			});
			let x = r2.response.rect.left() + 5.0;
			ui.painter().vline(x, top..=r2.response.rect.bottom(), egui::Stroke::new(1.0, paint::fade(color, 0.5)));
			way.pop();
		}
	}
}
/// The dot in front of an input: what to plug in here.
#[allow(clippy::too_many_arguments)]
fn plug(cx: &mut Cx, ui: &mut Ui, t: &r3d_core::NodeTree, r: DataRef, base: &str, n: &Node, s: &SocketDef, from: &[&Node]) {
	let to = format!("{}.{}", n.name, s.name);
	let b = crate::widgets::menu(ui, "   ", |ui| {
		if !from.is_empty() {
			if ui.button(tr("Disconnect")).clicked() {
				cx.run("node.unlink", json!({ "tree": base, "to": to }));
				ui.close();
			}
			if ui.button(tr("Remove")).on_hover_text(tr("Delete the node that is plugged in")).clicked() {
				let l: Vec<&String> = from.iter().map(|f| &f.name).collect();
				cx.run("node.delete", json!({ "tree": base, "nodes": l }));
				ui.close();
			}
			ui.separator();
		}
		let list = Search::with(cx, t, Purpose::Join { at: to.clone(), kind: s.kind, output: false }, egui::Pos2::ZERO, egui::Pos2::ZERO, r.kind == r3d_core::DataKind::NodeGroup).once();
		if let Some(e) = search::menu(ui, &list) {
			cx.run("node.add", json!({ "tree": base, "kind": e.kind, "group": e.group, "set": e.set, "to": to, "output": e.socket }));
			ui.close();
		}
	});
	let q = Rect::from_center_size(b.response.rect.center(), Vec2::splat(10.0));
	paint::socket(ui.painter(), q.center(), s.kind, s.many, 4.4, 1.0, b.response.hovered());
	if !from.is_empty() {
		ui.painter().circle_filled(q.center(), 1.6, Color32::BLACK);
	}
	b.response.on_hover_text(tr("Plug in a node"));
}
