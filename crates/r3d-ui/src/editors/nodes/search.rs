//! The list for adding nodes: by category, or by typing; for a link that was dropped only what fits it.
use super::NodeEditor;
use super::canvas::Draw;
use crate::cx::Cx;
use crate::i18n::{fold, node, tr};
use crate::theme;
use egui::{Context, Key, Modifiers, Pos2, RichText, ScrollArea, TextEdit, Ui};
use r3d_core::defs::{self, Def, DefKind, SocketKind};
use r3d_core::{Document, NodeTree, TreeKind, Value};
use r3d_nodes::graph;
use serde_json::{Map, Value as Json, json};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub enum Purpose {
	Add,
	/// something for the end of a link: `Node.Socket`, its kind, is it an output?
	Join { at: String, kind: SocketKind, output: bool },
	/// another kind for the selected nodes
	Switch,
	Find,
}
#[derive(Clone)]
pub struct Pick {
	pub text: String,
	doc: String,
	category: String,
	/// kind and group of a new node, or the name of one that is there
	pub kind: String,
	pub group: String,
	/// socket the link goes to
	pub socket: String,
	pub set: Map<String, Json>,
}
pub struct Search {
	pub purpose: Purpose,
	/// place on the canvas and on the screen
	pub at: Pos2,
	screen: Pos2,
	query: String,
	row: usize,
	all: Vec<Pick>,
	fresh: bool,
}

/// Nodes and groups that can stand in a graph of this kind.
fn kinds(doc: &Document, k: TreeKind, inside: bool) -> Vec<(Arc<Def>, String, String)> {
	let mut l: Vec<(Arc<Def>, String, String)> = Vec::new();
	let skip = |d: &Def| d.id == "group" || d.id == "preview" || d.id.ends_with("_output") && d.prop("zone").is_some() || (!inside && d.id.starts_with("group_"));
	for d in defs::list(DefKind::Node).into_iter().filter(|d| graph::fits(d, k).is_ok() && !skip(d)) {
		let t = if d.prop("zone").is_some() { format!("{} {}", crate::props::nice(d.id.trim_end_matches("_input")), "Zone") } else { d.label.clone() };
		l.push((d, t, String::new()));
	}
	if let Some(g) = defs::def(DefKind::Node, "group") {
		l.extend(doc.node_groups.iter().filter(|x| x.1.nodes.kind == k).map(|x| (g.clone(), x.1.name.clone(), x.1.name.clone())));
	}
	l
}
impl Search {
	pub fn new(cx: &Cx, d: &Draw, purpose: Purpose, at: Pos2) -> Search {
		Search::with(cx, &d.plan.tree, purpose, at, d.to.p(at), !d.plan.tree.interface.is_empty() || d.data.kind == r3d_core::DataKind::NodeGroup)
	}
	pub fn with(cx: &Cx, t: &NodeTree, purpose: Purpose, at: Pos2, screen: Pos2, inside: bool) -> Search {
		let doc = &cx.s.doc;
		let mut all = Vec::new();
		let plain = |d: &Def, text: String, group: String| Pick { text, doc: d.desc.clone(), category: d.category.clone(), kind: d.id.clone(), group, socket: String::new(), set: Map::new() };
		match &purpose {
			Purpose::Find => {
				for n in t.nodes.iter().filter(|n| n.kind != "reroute") {
					let d = defs::def(DefKind::Node, &n.kind);
					let label = d.as_ref().map_or(n.kind.as_str(), |d| node(&d.label));
					let text = if n.label.is_empty() { format!("{}   {label}", n.name) } else { format!("{}   {}   {label}", n.label, n.name) };
					all.push(Pick { text, doc: String::new(), category: String::new(), kind: n.name.clone(), group: String::new(), socket: String::new(), set: Map::new() });
				}
			}
			Purpose::Add | Purpose::Switch => {
				for (d, text, group) in kinds(doc, t.kind, inside) {
					if purpose == Purpose::Switch && (d.id == "frame" || d.prop("zone").is_some()) {
						continue;
					}
					all.push(plain(&d, node(&text).to_string(), group));
				}
			}
			Purpose::Join { kind, output, .. } => {
				for (d, text, group) in kinds(doc, t.kind, inside) {
					if d.id == "frame" || d.id == "group_input" || d.id == "group_output" {
						continue;
					}
					let mut n = r3d_core::Node { kind: d.id.clone(), ..Default::default() };
					n.params = d.defaults();
					if let Some(g) = doc.lookup(r3d_core::DataKind::NodeGroup, &group).filter(|_| !group.is_empty()) {
						n.group = g.id().unwrap_or_default();
					}
					// a node that works on several types takes the one of the link
					let mut set = Map::new();
					if let Some(p) = d.prop("data_type").filter(|p| p.options.iter().any(|o| o.0 == kind.name())) {
						n.params.insert(p.name.clone(), Value::Str(kind.name().into()));
						set.insert(p.name.clone(), json!(kind.name()));
					}
					let s = graph::sockets(doc, t, &n);
					let list = if *output { &s.inputs } else { &s.outputs };
					let mut hits: Vec<_> = list.iter().filter(|x| graph::visible(&n, &x.show_if) && if *output { kind.converts(x.kind) } else { x.kind.converts(*kind) }).collect();
					// sockets of the same kind first
					hits.sort_by_key(|x| x.kind != *kind);
					for x in hits {
						let mut e = plain(&d, node(&text).to_string(), group.clone());
						if list.len() > 1 {
							e.text = format!("{}  ›  {}", e.text, node(&x.label));
						}
						e.socket = x.name.clone();
						e.set = set.clone();
						all.push(e);
					}
				}
			}
		}
		Search { purpose, at, screen, query: String::new(), row: 0, all, fresh: true }
	}
	/// Every node once, with the socket that fits best.
	pub fn once(mut self) -> Search {
		let mut seen = rustc_hash::FxHashSet::default();
		self.all.retain(|e| seen.insert((e.kind.clone(), e.group.clone())));
		for e in &mut self.all {
			if let Some(i) = e.text.find("  ›  ") {
				e.text.truncate(i);
			}
		}
		self
	}
	/// Entries for what was typed, best first.
	fn hits(&self) -> Vec<&Pick> {
		let q = fold(&self.query);
		let words: Vec<&str> = q.split_whitespace().collect();
		let mut l: Vec<(i32, usize, &Pick)> = Vec::new();
		for (i, e) in self.all.iter().enumerate() {
			let t = fold(&e.text);
			let mut n = 0;
			let ok = words.iter().all(|w| {
				let s = if t.starts_with(w) {
					9
				} else if t.split([' ', '/']).any(|x| x.starts_with(w)) {
					6
				} else if t.contains(w) || e.kind.contains(w) {
					3
				} else if fold(&e.doc).contains(w) || fold(tr(&e.doc)).contains(w) || e.category.contains(w) {
					1
				} else {
					return false;
				};
				n += s * 100;
				true
			});
			if ok {
				// short names first; the sockets of one node stay in their order, the best one in front
				let name = t.split("  ›  ").next().unwrap_or("").len() as i32;
				l.push((-n + if words.is_empty() { 0 } else { name }, i, e));
			}
		}
		l.sort_by_key(|x| (x.0, x.1));
		l.into_iter().map(|x| x.2).collect()
	}
}
fn category(e: &Pick) -> String {
	if !e.group.is_empty() { "Group".into() } else { crate::props::nice(&e.category.replace(' ', "_")) }
}
impl NodeEditor {
	/// The open list. Runs what is chosen.
	pub(super) fn searching(&mut self, cx: &mut Cx, ctx: &Context, d: &Draw) {
		let Some(mut s) = self.search.take() else { return };
		let id = egui::Id::unique("node search");
		let (mut pick, mut close): (Option<Pick>, bool) = (None, false);
		let hits: Vec<Pick> = s.hits().into_iter().take(if s.query.is_empty() && s.purpose == Purpose::Find { 400 } else { 120 }).cloned().collect();
		if s.fresh {
			s.fresh = false;
		} else {
			ctx.input_mut(|i| {
				if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
					s.row += 1;
				}
				if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
					s.row = s.row.saturating_sub(1);
				}
				close = i.key_pressed(Key::Escape);
				if i.key_pressed(Key::Enter) {
					pick = hits.get(s.row).cloned();
				}
			});
		}
		s.row = s.row.min(hits.len().saturating_sub(1));
		let whole = s.query.is_empty() && matches!(s.purpose, Purpose::Add | Purpose::Switch);
		let title = match &s.purpose {
			Purpose::Add => tr("Add").to_string(),
			Purpose::Switch => tr("Switch Type").to_string(),
			Purpose::Find => tr("Find Node").to_string(),
			Purpose::Join { at, .. } => at.clone(),
		};
		let r = egui::Popup::new(id, ctx.clone(), s.screen, egui::LayerId::new(egui::Order::Foreground, id)).open(true).kind(egui::PopupKind::Menu).close_behavior(egui::PopupCloseBehavior::IgnoreClicks).show(|ui| {
			ui.set_min_width(if whole { 190.0 } else { 270.0 });
			ui.label(RichText::new(title).color(theme::DIM));
			let r = ui.add(TextEdit::singleline(&mut s.query).hint_text(tr("Search")).desired_width(f32::INFINITY));
			r.request_focus();
			if r.changed() {
				s.row = 0;
			}
			ui.separator();
			if whole {
				pick = pick.take().filter(|_| false).or(menu(ui, &s));
			} else {
				ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
					for (i, e) in hits.iter().enumerate() {
						let r = crate::props::entry(ui, i == s.row, &e.text, ui.available_width(), 19.0);
						ui.painter().text(r.rect.right_center() - egui::Vec2::X * 6.0, egui::Align2::RIGHT_CENTER, node(&category(e)), egui::FontId::proportional(11.0), theme::DIM);
						if i == s.row && s.row > 0 {
							r.scroll_to_me(None);
						}
						let r = if e.doc.is_empty() { r } else { r.on_hover_text(tr(&e.doc)) };
						if r.clicked() {
							pick = Some(e.clone());
						}
					}
				});
			}
		});
		if ctx.input(|i| i.pointer.any_pressed()) && r.is_some_and(|r| !ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| r.response.rect.expand(4.0).contains(p))) && !egui::Popup::is_any_open(ctx) {
			close = true;
		}
		match pick {
			Some(e) => {
				self.swallow = true;
				self.chosen(cx, d, &s, &e);
			}
			None if close => self.swallow = true,
			None => self.search = Some(s),
		}
	}
	fn chosen(&mut self, cx: &mut Cx, d: &Draw, s: &Search, e: &Pick) {
		match &s.purpose {
			Purpose::Find => {
				cx.run("node.select", json!({ "tree": d.base, "nodes": [e.kind], "mode": "set" }));
				self.active = d.plan.tree.find(&e.kind).map_or(0, |n| n.id);
				self.fit = Some(true);
			}
			Purpose::Switch => {
				let mut set = e.set.clone();
				if !e.group.is_empty() {
					set.insert("group".into(), json!(e.group));
				}
				cx.run("node.switch_kind", json!({ "tree": d.base, "kind": e.kind, "set": set }));
			}
			Purpose::Add => {
				let zone = e.kind.ends_with("_input") && defs::def(DefKind::Node, &e.kind).is_some_and(|d| d.prop("zone").is_some());
				let p = json!({ "tree": d.base, "kind": if zone { e.kind.trim_end_matches("_input") } else { &e.kind }, "group": e.group, "set": e.set, "at": place(s.at, 80.0) });
				self.carry(cx, "node.add", p, "at", true);
			}
			Purpose::Join { at, output, .. } => {
				let mut set = e.set.clone();
				let mut p = json!({ "tree": d.base, "kind": e.kind, "group": e.group, "at": place(s.at, if *output { 0.0 } else { 160.0 }) });
				if *output {
					set.insert(e.socket.clone(), json!(format!("@{at}")));
				} else {
					p["to"] = json!(at);
					p["output"] = json!(e.socket);
				}
				p["set"] = Json::Object(set);
				self.carry(cx, "node.add", p, "at", true);
			}
		}
	}
}
/// Upper left corner of a new node, a little beside the pointer.
fn place(p: Pos2, left: f32) -> [f32; 2] {
	[(p.x - left).round(), (-p.y + 11.0).round()]
}
/// Submenus by category.
pub fn menu(ui: &mut Ui, s: &Search) -> Option<Pick> {
	let all = &s.all;
	let mut l: Vec<String> = all.iter().map(category).collect();
	l.sort();
	l.dedup();
	let mut pick = None;
	for c in l {
		crate::widgets::menu(ui, node(&c), |ui| {
			ScrollArea::vertical().max_height(560.0).show(ui, |ui| {
				for e in all.iter().filter(|e| category(e) == c) {
					let r = ui.button(&e.text);
					let r = if e.doc.is_empty() { r } else { r.on_hover_text(tr(&e.doc)) };
					if r.clicked() {
						pick = Some(e.clone());
						ui.close();
					}
				}
			});
		});
	}
	pick
}
