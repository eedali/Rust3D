//! Node editor for materials, worlds, lights, geometry and compositing. All changes are `node.*` commands with the path of
//! the graph on show, so that undo and agents see the same as the window.
use super::Editor;
use crate::menus::Entry::{self, Do, Key, Line, Sub};
use crate::cx::{Ask, Cx};
use crate::i18n::{messages, tr};
use crate::props;
use crate::{menus, theme};
use egui::{Align2, Button, FontId, Frame, Margin, Modifiers, Pos2, Rect, Response, RichText, Sense, TextureHandle, Ui, UiBuilder, Vec2};
use egui_phosphor::regular as icon;
use r3d_core::{DataKind, DataRef, Document, Id, Image, Node, NodeGroup, Object, TreeKind};
use r3d_geonodes::modifier;
use r3d_nodes::commands::{modifier_group, tree_of};
use rustc_hash::FxHashMap;
use serde_json::{Value as Json, json};
use std::sync::atomic::Ordering;

pub mod canvas;
pub mod field;
mod mouse;
pub mod paint;
pub mod panels;
mod search;
mod side;
mod sight;
pub mod surface;

use canvas::{Draw, Plan, To, View};
use mouse::{Act, Hit, How};
use search::{Purpose, Search};

/// Object selection has a menu of the same name, and its own hands.
const MENUS: &[(&str, &[Entry])] = &[
	("Select", &[
		Do("All", "node.select_all", r#"{"action":"select"}"#), Do("None", "node.select_all", r#"{"action":"deselect"}"#), Do("Invert", "node.select_all", r#"{"action":"invert"}"#), Line,
		Key("Box Select", "B"), Key("Circle Select", "C"), Line,
		Do("Linked From", "node.select_linked", ""), Do("Linked To", "node.select_linked_to", ""), Sub("Select/Grouped"), Line,
		Do("", "node.find", ""),
	]),
	("Select/Grouped", &[Do("Type", "node.select_grouped", r#"{"by":"kind"}"#), Do("Label", "node.select_grouped", r#"{"by":"label"}"#), Do("Frame", "node.select_grouped", r#"{"by":"frame"}"#)]),
];
pub fn register() {
	menus::register_menus("node", MENUS);
}

/// Small pictures of images, with the state they were made from.
pub type Thumbs = FxHashMap<Id<Image>, (u64, Option<(TextureHandle, Vec2)>)>;

/// What the editor shows, from the outside in.
struct Trail {
	/// names for the way in; the first ones are the object and the like
	above: Vec<String>,
	root: DataRef,
	/// graph on show: the root, or a group somewhere inside it
	now: DataRef,
	/// names of the group nodes passed through
	steps: Vec<String>,
	/// their numbers
	way: Vec<u32>,
	/// the modifier that runs the graph
	runs: Option<(Id<Object>, String)>,
}
pub struct NodeEditor {
	pub kind: TreeKind,
	/// shader graphs: the world's instead of the object's
	world: bool,
	pinned: Option<DataRef>,
	/// which nodes modifier, when an object has several
	modifier: String,
	/// group nodes entered, below the root
	inside: Vec<u32>,
	root: Option<DataRef>,
	seen: Option<DataRef>,
	views: FxHashMap<DataRef, View>,
	side: bool,
	tab: side::Tab,
	times: bool,
	panning: bool,
	/// bring the selected nodes (true) or all of them into sight
	pub(self) fit: Option<bool>,
	act: Act,
	swallow: bool,
	mouse: Pos2,
	right: Option<(Pos2, Modifiers)>,
	active: u32,
	hot: Option<Hit>,
	search: Option<Search>,
	/// node being named: number, text, just opened
	naming: Option<(u32, String, bool)>,
	menu: Option<Pos2>,
	plan: Option<(DataRef, Plan)>,
	/// what the shader compiler says, for the state it was asked about
	wrong: (u64, Vec<String>),
	thumbs: Thumbs,
	sight: sight::Sight,
}
impl NodeEditor {
	pub fn new(kind: TreeKind) -> Self {
		NodeEditor {
			kind,
			world: false,
			pinned: None,
			modifier: String::new(),
			inside: Vec::new(),
			root: None,
			seen: None,
			views: FxHashMap::default(),
			side: false,
			tab: side::Tab::default(),
			times: false,
			panning: false,
			fit: None,
			act: Act::Idle,
			swallow: false,
			mouse: Pos2::ZERO,
			right: None,
			active: 0,
			hot: None,
			search: None,
			naming: None,
			menu: None,
			plan: None,
			wrong: Default::default(),
			thumbs: Thumbs::default(),
			sight: Default::default(),
		}
	}
	/// The graph that belongs to what is active.
	fn trail(&mut self, cx: &Cx) -> Option<Trail> {
		let doc = &cx.s.doc;
		if self.pinned.is_some_and(|r| tree_of(doc, r).is_none_or(|t| t.kind != self.kind)) {
			self.pinned = None;
		}
		let o = doc.active().and_then(|o| Some((o, doc.objects.get(o)?)));
		let mut above = Vec::new();
		let mut runs = None;
		let mut root = None;
		match self.kind {
			TreeKind::Geometry => {
				if let Some((id, o)) = o {
					let m = o.modifiers.iter().filter(|m| m.kind == modifier::KIND);
					let m = m.clone().find(|m| m.name == self.modifier).or_else(|| m.clone().next());
					if let Some(m) = m {
						root = modifier_group(doc, o, &m.name).map(DataRef::from);
						runs = Some((id, m.name.clone()));
						above = vec![o.name.clone(), m.name.clone()];
					}
				}
			}
			TreeKind::Compositor => root = Some(doc.scene.into()),
			_ if self.world => root = Some(DataRef::from(doc.active_scene().world)).filter(|r| tree_of(doc, *r).is_some()),
			_ => {
				if let Some((_, o)) = o {
					above = vec![o.name.clone()];
					root = o.data.filter(|d| d.kind == DataKind::Light).or_else(|| doc.material_in(o, o.active_material as usize).map(DataRef::from));
				}
			}
		}
		if let Some(p) = self.pinned {
			if root != Some(p) {
				(above, runs) = (Vec::new(), None);
			}
			root = Some(p);
		}
		if root != self.root {
			self.inside.clear();
			self.root = root;
		}
		let root = root?;
		let (mut now, mut steps) = (root, Vec::new());
		for (i, n) in self.inside.iter().enumerate() {
			let g = tree_of(doc, now).and_then(|t| t.node(*n)).filter(|n| n.kind == "group" && doc.node_groups.get(n.group).is_some());
			let Some(n) = g else {
				self.inside.truncate(i);
				break;
			};
			steps.push(n.name.clone());
			now = n.group.into();
		}
		Some(Trail { above, root, now, steps, way: self.inside.clone(), runs })
	}
	/// Go into the group a node calls.
	fn enter(&mut self, node: u32) {
		self.inside.push(node);
		self.act = Act::Idle;
		self.active = 0;
	}
	fn leave(&mut self) {
		if let Some(n) = self.inside.pop() {
			self.active = n;
		}
	}
	fn ask_name(&mut self, n: &Node) {
		self.naming = Some((n.id, n.label.clone(), true));
	}

	// ---- header
	fn header(&mut self, cx: &mut Cx, ui: &mut Ui, t: Option<&Trail>) {
		ui.horizontal(|ui| {
			ui.spacing_mut().item_spacing.x = 3.0;
			for (k, i, n) in [(TreeKind::Shader, icon::SPHERE, "Shader Editor"), (TreeKind::Geometry, icon::GRAPH, "Geometry Nodes"), (TreeKind::Compositor, icon::STACK, "Compositor")] {
				if ui.selectable_label(self.kind == k, i).on_hover_text(tr(n)).clicked() && self.kind != k {
					*self = NodeEditor { side: self.side, tab: self.tab, ..NodeEditor::new(k) };
				}
			}
			ui.separator();
			if self.kind == TreeKind::Shader {
				for (w, n) in [(false, "Object"), (true, "World")] {
					if ui.selectable_label(self.world == w, tr(n)).clicked() {
						(self.world, self.pinned) = (w, None);
					}
				}
				ui.separator();
			}
			for m in ["View", "Select", "Add", "Node", "Link", "Group"] {
				if t.is_none() && m != "View" {
					ui.add_enabled(false, Button::new(tr(m)).frame_when_inactive(false)).on_disabled_hover_text(tr("There is no graph yet"));
					continue;
				}
				crate::widgets::menu(ui, tr(m), |ui| match m {
					"View" => self.view_menu(cx, ui),
					"Add" => {
						if ui.add(Button::new(format!("{}  {}", icon::MAGNIFYING_GLASS, tr("Search..."))).shortcut_text(crate::widgets::key_names("Shift+A"))).clicked() {
							cx.invoke("node.add");
							ui.close();
						}
						ui.separator();
						if let Some(e) = t.and_then(|t| tree_of(&cx.s.doc, t.now)).and_then(|x| search::menu(ui, &Search::with(cx, x, Purpose::Add, Pos2::ZERO, Pos2::ZERO, t.is_some_and(|t| t.now.kind == DataKind::NodeGroup)))) {
							self.add_from_menu(cx, e, t.unwrap());
						}
					}
					_ => menus::menu(cx, ui, m),
				});
			}
			ui.separator();
			self.picker(cx, ui, t);
			ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
				if crate::widgets::icon_button(ui, icon::SIDEBAR_SIMPLE, self.side).on_hover_text(format!("{} (N)", tr("Side Panel"))).clicked() {
					self.side = !self.side;
				}
				if self.kind == TreeKind::Compositor {
					crate::widgets::flip(ui, &mut self.sight.back, icon::IMAGE).on_hover_text(tr("The Viewer behind the nodes. V and Alt+V zoom it, Alt and the middle button move it"));
					crate::widgets::flip(ui, &mut self.sight.small, icon::IMAGES).on_hover_text(tr("Small pictures over the nodes"));
				}
				if self.kind == TreeKind::Geometry && crate::widgets::icon_button(ui, icon::TIMER, self.times).on_hover_text(tr("Time of every node")).clicked() {
					self.times = !self.times;
					modifier::MEASURE.store(self.times, Ordering::Relaxed);
					cx.again();
				}
				if crate::widgets::icon_button(ui, icon::CORNERS_OUT, false).on_hover_text(format!("{} (Home)", tr("Show All"))).clicked() {
					self.fit = Some(false);
				}
				if let Some(t) = t {
					let on = self.pinned.is_some();
					if crate::widgets::icon_button(ui, icon::PUSH_PIN, on).on_hover_text(tr("Keep showing this graph")).clicked() {
						self.pinned = if on { None } else { Some(t.root) };
					}
				}
			});
		});
	}
	fn view_menu(&mut self, cx: &mut Cx, ui: &mut Ui) {
		for (t, k, f) in [("Show All", "Home", Some(false)), ("Show Selected", "Numpad .", Some(true))] {
			if ui.add(Button::new(tr(t)).shortcut_text(RichText::new(crate::widgets::key_names(k)).color(theme::DIM))).clicked() {
				self.fit = f;
				ui.close();
			}
		}
		if ui.add(Button::new(tr("Side Panel")).shortcut_text(RichText::new("N").color(theme::DIM))).clicked() {
			self.side = !self.side;
			ui.close();
		}
		if ui.add_enabled(!self.inside.is_empty(), Button::new(tr("Leave Group")).shortcut_text(RichText::new("Tab").color(theme::DIM))).clicked() {
			self.leave();
			ui.close();
		}
		if self.kind == TreeKind::Compositor {
			ui.separator();
			crate::widgets::check(ui, &mut self.sight.small, tr("Small Pictures"));
			crate::widgets::check(ui, &mut self.sight.back, tr("Viewer as Backdrop"));
			ui.add_enabled_ui(self.sight.back, |ui| {
				for (t, k, z) in [("Zoom Backdrop In", "Alt+V", 1.2), ("Zoom Backdrop Out", "V", 1.0 / 1.2), ("Fit Backdrop", "Alt+Home", 0.0)] {
					if ui.add(Button::new(tr(t)).shortcut_text(RichText::new(crate::widgets::key_names(k)).color(theme::DIM))).clicked() {
						if z == 0.0 { self.sight.fit() } else { self.sight.step(z) }
						ui.close();
					}
				}
			});
		}
		menus::menu(cx, ui, "Node/View");
	}
	/// Which datablock the graph belongs to.
	fn picker(&mut self, cx: &mut Cx, ui: &mut Ui, t: Option<&Trail>) {
		let w = 170.0;
		let active = cx.active().and_then(|o| cx.s.doc.objects.get(o)).map(|o| (o.name.clone(), o.data, o.active_material));
		let slot = |cx: &mut Cx, ui: &mut Ui, path: String, k: DataKind| {
			let v = cx.s.doc.get_value(&path).unwrap_or_default();
			let new = props::reference(cx, ui, &path, k, &v, w).1;
			if let Some(v) = new {
				cx.run("prop.set", json!({ "path": path, "value": v.as_str() }));
			}
		};
		if let Some(p) = self.pinned {
			ui.label(RichText::new(format!("{} {}", icon::PUSH_PIN, cx.s.doc.name_of(p).unwrap_or_default())));
			return;
		}
		match self.kind {
			TreeKind::Compositor => {
				let p = "scene/render/use_compositor";
				let mut on = cx.s.doc.get_value(p).ok().and_then(|v| v.as_bool()).unwrap_or(false);
				if crate::widgets::check(ui, &mut on, tr("Use in Renders")).changed() {
					cx.run("prop.set", json!({ "path": p, "value": on }));
				}
			}
			TreeKind::Geometry => {
				let Some((name, ..)) = active else { return };
				let l: Vec<String> = cx.s.doc.active().and_then(|o| cx.s.doc.objects.get(o)).map(|o| o.modifiers.iter().filter(|m| m.kind == modifier::KIND).map(|m| m.name.clone()).collect()).unwrap_or_default();
				let now = t.and_then(|t| t.runs.as_ref()).map(|r| r.1.clone()).or(l.first().cloned()).unwrap_or_default();
				if l.len() > 1 {
					crate::widgets::combo("modifier").width(100.0).selected_text(&now).show_ui(ui, |ui| {
						for n in &l {
							if ui.selectable_label(*n == now, n).clicked() {
								self.modifier = n.clone();
							}
						}
					});
				}
				if !l.is_empty() {
					let g = cx.s.doc.objects.get(cx.s.doc.active().unwrap_or(Id::NONE)).and_then(|o| modifier_group(&cx.s.doc, o, &now));
					if let Some(g) = group_choice(cx, ui, "group", g, self.kind, w) {
						cx.run("nodes.set", json!({ "object": name, "modifier": now, "group": g }));
					}
				}
				if crate::widgets::icon_button(ui, icon::PLUS, false).on_hover_text(tr("New graph on the object")).clicked() {
					if l.is_empty() {
						cx.run("nodes.add", json!({}));
					} else if let Some(r) = cx.run("node.new_group", json!({ "kind": "geometry", "name": "Geometry Nodes" })) {
						let g = r["path"].as_str().and_then(|p| p.strip_prefix("node_groups/")).unwrap_or("").to_string();
						cx.run("nodes.set", json!({ "object": name, "modifier": now, "group": g }));
					}
				}
			}
			_ if self.world => {
				slot(cx, ui, "scene/world".into(), DataKind::World);
				if crate::widgets::icon_button(ui, icon::PLUS, false).on_hover_text(tr("New World")).clicked() {
					cx.run("world.new", json!({}));
				}
			}
			_ => {
				let Some((name, data, at)) = active else { return };
				let Some(data) = data else { return };
				if data.kind == DataKind::Light {
					ui.label(format!("{} {}", icon::LIGHTBULB, cx.s.doc.name_of(data).unwrap_or_default()));
					return;
				}
				let base = cx.s.doc.path_of(data);
				let n = match cx.s.doc.get_value(&format!("{base}/materials")) {
					Ok(r3d_core::Value::List(l)) => l.len(),
					_ => return,
				};
				let at = (at as usize).min(n.saturating_sub(1));
				if n > 1 {
					crate::widgets::combo("slot").width(60.0).selected_text(format!("{} {}", tr("Slot"), at + 1)).show_ui(ui, |ui| {
						for i in 0..n {
							if ui.selectable_label(i == at, format!("{} {}", tr("Slot"), i + 1)).clicked() {
								cx.run("prop.set", json!({ "path": format!("objects/{}/active_material", r3d_core::reflect::seg(&name)), "value": i }));
							}
						}
					});
				}
				if n > 0 {
					let own = cx.s.doc.find::<Object>(&name).and_then(|o| cx.s.doc.objects.get(o)).is_some_and(|o| o.material_slots.get(at).is_some_and(|m| *m != Id::NONE));
					let q = if own { format!("objects/{}/material_slots/{at}", r3d_core::reflect::seg(&name)) } else { format!("{base}/materials/{at}") };
					slot(cx, ui, q, DataKind::Material);
				}
				if crate::widgets::icon_button(ui, icon::PLUS, false).on_hover_text(tr("New Material")).clicked() {
					cx.run("material.new", json!({ "objects": [name], "slot": at }));
				}
			}
		}
	}
	/// Buttons where a graph would be.
	fn nothing(&mut self, cx: &mut Cx, ui: &mut Ui, r: Rect, t: Option<&Trail>) {
		let what = match (self.kind, t) {
			(_, Some(t)) => match t.now.kind {
				DataKind::World | DataKind::Light | DataKind::Material => ("node.start", tr("Use Nodes"), json!({ "tree": cx.s.doc.path_of(t.now) })),
				DataKind::Scene => ("comp.setup", tr("Use Nodes"), json!({})),
				_ => return,
			},
			(TreeKind::Geometry, _) if cx.active().is_some() => ("nodes.add", tr("New graph on the object"), json!({})),
			(TreeKind::Shader, _) if self.world => ("world.new", tr("New World"), json!({})),
			(TreeKind::Shader, _) if cx.active().is_some() => ("material.new", tr("New Material"), json!({})),
			_ => {
				ui.painter().text(r.center(), Align2::CENTER_CENTER, tr("Nothing is active"), FontId::proportional(14.0), theme::DIM);
				return;
			}
		};
		let q = Rect::from_center_size(r.center(), Vec2::new(200.0, 28.0));
		if ui.put(q, Button::new(format!("{}  {}", icon::PLUS, what.1))).clicked() {
			cx.run(what.0, what.2);
		}
	}

	// ---- the graph itself
	fn canvas(&mut self, cx: &mut Cx, ui: &mut Ui, t: &Trail, rect: Rect) {
		let r = t.now;
		if self.plan.as_ref().is_none_or(|p| p.0 != r || !p.1.fresh(&cx.s.doc, r)) {
			self.plan = canvas::plan(&cx.s.doc, r).map(|p| (r, p));
		}
		let Some((_, plan)) = self.plan.take() else { return };
		if !plan.at.contains_key(&self.active) {
			self.active = plan.selected().last().copied().unwrap_or(0);
		}
		let id = ui.scope_id().with("canvas");
		let bg = ui.interact(rect, id, Sense::click_and_drag());
		let over = ui.rect_contains_pointer(rect) && self.search.is_none() && self.naming.is_none() && self.menu.is_none();
		// ---- what is in sight
		let shift = mouse::shifts(&plan, &self.act);
		let mut rects = canvas::boxes(&plan, &shift);
		if let Act::Size { node, left, from, width, x } = &self.act
			&& let Some(i) = plan.at.get(node)
		{
			let w = (width + if *left { from - x } else { x - from }).max(60.0);
			rects[*i].max.x = rects[*i].min.x + w;
		}
		let blank = !self.views.contains_key(&r);
		let mut view = self.views.get(&r).copied().unwrap_or(View { center: Pos2::ZERO, zoom: 1.0 });
		let mut to = To { rect, view };
		// (a graph that gets its first nodes is looked at afresh)
		if self.seen != Some(r) && !plan.tree.nodes.is_empty() {
			self.seen = Some(r);
			// a view of another project may look at nothing
			if blank || !rects.iter().any(|b| to.r(*b).intersects(rect)) {
				self.fit = Some(false);
			}
		}
		if let Some(only) = self.fit.take() {
			let mut b = mouse::bounds(&rects, &plan, only && plan.tree.nodes.iter().any(|n| n.selected));
			if self.kind == TreeKind::Compositor && self.sight.small {
				// the small pictures stand on the nodes
				let r = &cx.s.doc.active_scene().render;
				b.min.y -= 140.0 * (r.height as f32 / r.width.max(1) as f32).min(0.75);
			}
			if b.is_positive() {
				let room = rect.size() - Vec2::new(60.0, 80.0);
				let z = (room.x / b.width()).min(room.y / b.height());
				view = View { center: b.center(), zoom: z.clamp(0.05, 1.0) };
				to.view = view;
			}
		}
		// Alt and the middle button belong to the picture behind the canvas
		let free = !(self.sight.back && self.kind == TreeKind::Compositor && (self.sight.moving() || ui.input(|i| i.modifiers.alt)));
		mouse::navigate(ui, &mut to, over && free, &mut self.panning, !matches!(self.act, Act::Circle { .. }));
		if !plan.tree.nodes.is_empty() {
			self.views.insert(r, to.view);
		}
		if let Some(p) = ui.input(|i| i.pointer.latest_pos()) {
			self.mouse = to.back(p);
		}
		// ---- what nodes have to say
		let (mut notes, times) = self.notes(cx, t);
		if self.kind == TreeKind::Compositor {
			self.sight.notes(&t.way, &plan.tree, &mut notes);
		}
		let base = cx.s.doc.path_of(r);
		let drag = match &self.act {
			Act::Wire(w) => Some((w.kind, !w.output, w.node)),
			_ => None,
		};
		let gone = match &self.act {
			Act::Wire(w) => w.old.as_ref().and_then(|o| plan.tree.links.iter().position(|l| l == o)),
			_ => None,
		};
		let d = Draw { plan: &plan, rects: &rects, to, base, data: r, style: canvas::scaled(ui.style(), to.view.zoom), notes, times, drag, gone, active: self.active, hot: self.hot, look: (cx.s.doc.path_of(t.root), t.steps.iter().map(|s| format!("{s}/")).collect()) };
		let mut hits: Vec<(Hit, Response)> = vec![(Hit::Empty, bg)];
		ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
			ui.set_clip_rect(rect.intersect(ui.clip_rect()));
			canvas::background(ui.painter(), &d.to);
			if self.kind == TreeKind::Compositor {
				self.sight.behind(cx, ui, rect, over);
				self.sight.update(cx, &t.way, &d);
			}
			canvas::behind(ui, &d, &mut hits, id);
			let mut thumbs = std::mem::take(&mut self.thumbs);
			for top in [false, true] {
				for (i, n) in plan.tree.nodes.iter().enumerate() {
					if n.selected == top {
						canvas::node(cx, ui, &d, i, &mut hits, &mut thumbs, id);
						if self.kind == TreeKind::Compositor {
							self.sight.over(ui, &d, i);
						}
					}
				}
			}
			self.thumbs = thumbs;
			if self.act.modal() {
				// keeps the fields of the nodes from taking the click that ends the work
				ui.interact(rect, id.with("cover"), Sense::click_and_drag());
			}
			self.hot = hits.iter().rev().find(|h| h.1.hovered() || h.1.dragged()).map(|h| h.0).filter(|h| matches!(h, Hit::Socket(..) | Hit::More(..)));
			crate::headless::note(ui.ctx(), || self.places(&d));
			if over || !self.act.idle() {
				self.keys(cx, &d, over);
			}
			self.work(cx, ui, &d, &hits, over);
			self.right_click(cx, ui, &d, &hits);
			self.crumbs(cx, ui, &d, t);
		});
		let ctx = ui.ctx().clone();
		self.searching(cx, &ctx, &d);
		self.name_box(cx, &ctx, &d);
		if plan.tree.nodes.is_empty() {
			self.nothing(cx, ui, rect, Some(t));
		}
		if cx.last.as_ref().is_some_and(|l| l.id.starts_with("node.")) && self.act.idle() {
			menus::adjust(cx, ui, rect);
		}
		let own = cx.own.take().unwrap_or_default();
		for (id, given) in own {
			self.command(cx, id, given, &d);
		}
		drop(d);
		// a command may have changed the graph: then a new plan is made anyway
		self.plan = Some((r, plan));
	}
	/// Where things are on the screen, for whoever drives the window without seeing it.
	fn places(&self, d: &Draw) -> Vec<(String, Pos2)> {
		let mut out = Vec::new();
		for (i, n) in d.plan.tree.nodes.iter().enumerate() {
			let r = d.to.r(d.rects[i]);
			out.push((n.name.clone(), if n.kind == "reroute" { r.center() } else { r.center_top() + Vec2::Y * 11.0 * d.to.view.zoom }));
			let b = &d.plan.bodies[i];
			for (output, l) in [(false, &b.sockets.inputs), (true, &b.sockets.outputs)] {
				for (k, s) in l.iter().enumerate() {
					if let Some(y) = b.socket(output, k) {
						out.push((format!("{}.{}{}", n.name, if output { ">" } else { "" }, s.name), d.socket_at(i, output, y)));
					}
				}
			}
			for w in &b.rows {
				if matches!(w.what, r3d_nodes::graph::What::MoreInput | r3d_nodes::graph::What::MoreOutput) {
					let o = w.what == r3d_nodes::graph::What::MoreOutput;
					out.push((format!("{}.{}+", n.name, if o { ">" } else { "" }), d.socket_at(i, o, canvas::middle(w))));
				}
				if let r3d_nodes::graph::What::Ramp(_) | r3d_nodes::graph::What::Curves = w.what {
					let q = d.to.r(Rect::from_min_size(d.rects[i].min + Vec2::new(9.0, w.y), Vec2::new(d.rects[i].width() - 18.0, w.h)));
					out.push((format!("{}#box", n.name), q.min));
					out.push((format!("{}#end", n.name), q.max));
				}
			}
		}
		out.push(("".into(), d.to.rect.center()));
		out
	}
	/// Warnings and times of the nodes on show, from the last run of the modifier.
	#[allow(clippy::type_complexity)]
	fn notes(&mut self, cx: &mut Cx, t: &Trail) -> (FxHashMap<String, Vec<(String, bool)>>, FxHashMap<String, f64>) {
		let (mut notes, mut times) = (FxHashMap::<String, Vec<(String, bool)>>::default(), FxHashMap::default());
		if let Some((o, m)) = &t.runs {
			cx.scene();
			let Some(rep) = modifier::report(*o, m) else { return (notes, times) };
			let pre: String = t.steps.iter().map(|s| format!("{s}/")).collect();
			for w in &rep.warnings {
				let Some(rest) = w.node.strip_prefix(&pre) else { continue };
				let (n, inner) = rest.split_once('/').unwrap_or((rest, ""));
				let text = if inner.is_empty() { w.text.clone() } else { format!("{inner}: {}", w.text) };
				notes.entry(n.into()).or_default().push((text, w.error));
			}
			if self.times {
				times = rep.times.iter().filter_map(|(n, s)| Some((n.strip_prefix(&pre)?.to_string(), *s))).filter(|x| !x.0.contains('/')).collect();
			}
		} else if self.kind == TreeKind::Shader
			&& let Some(tree) = tree_of(&cx.s.doc, t.root)
		{
			let stamp = cx.s.doc.stamp_of(t.now) ^ cx.s.doc.stamp_of(t.root).rotate_left(20);
			// compiling takes its time: not while something is dragged, and not for giants
			if self.wrong.0 != stamp && tree.nodes.len() <= 400 && !tree.nodes.is_empty() && !cx.ctx.input(|i| i.pointer.any_down()) {
				use r3d_nodes::shader;
				let p = match t.root.kind {
					DataKind::World => shader::compile_world(&cx.s.doc, tree, Default::default(), false),
					DataKind::Light => shader::compile_light(&cx.s.doc, tree, Default::default(), false),
					DataKind::Material => shader::compile(&cx.s.doc, tree, Default::default(), false),
					_ => Default::default(),
				};
				self.wrong = (stamp, p.errors);
			}
		}
		(notes, times)
	}
	/// The way in, warnings about the whole graph.
	fn crumbs(&mut self, cx: &mut Cx, ui: &mut Ui, d: &Draw, t: &Trail) {
		let r = Rect::from_min_size(d.to.rect.min + Vec2::new(8.0, 6.0), Vec2::new(d.to.rect.width() - 16.0, 22.0));
		let mut up = None;
		ui.scope_builder(UiBuilder::new().max_rect(r).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
			ui.spacing_mut().item_spacing.x = 4.0;
			let dim = |s: &str| RichText::new(s).color(theme::DIM);
			for a in &t.above {
				ui.label(dim(a));
				ui.label(dim(icon::CARET_RIGHT));
			}
			let root = cx.s.doc.name_of(t.root).unwrap_or_default().to_string();
			let names: Vec<String> = std::iter::once(root).chain(t.steps.iter().cloned()).collect();
			for (i, n) in names.iter().enumerate() {
				if i > 0 {
					ui.label(dim(icon::CARET_RIGHT));
				}
				let last = i + 1 == names.len();
				if ui.add(Button::new(RichText::new(n).color(if last { theme::TEXT } else { theme::DIM })).frame(false)).clicked() && !last {
					up = Some(i);
				}
			}
		});
		if let Some(i) = up {
			self.inside.truncate(i);
		}
		if !self.wrong.1.is_empty() && self.kind == TreeKind::Shader {
			let t = format!("{} {}", icon::WARNING, messages(&self.wrong.1));
			ui.painter().text(d.to.rect.left_bottom() + Vec2::new(10.0, -8.0), Align2::LEFT_BOTTOM, t, FontId::proportional(12.0), theme::ERROR);
		}
		if let Some(w) = self.sight.wrong().filter(|_| self.kind == TreeKind::Compositor) {
			ui.painter().text(d.to.rect.left_bottom() + Vec2::new(10.0, -8.0), Align2::LEFT_BOTTOM, format!("{} {w}", icon::WARNING), FontId::proportional(12.0), theme::ERROR);
		}
	}

	// ---- keys and commands
	fn keys(&mut self, cx: &mut Cx, d: &Draw, over: bool) {
		if !self.act.idle() || !over || cx.tool.is_some() || cx.ask.is_some() || cx.palette.is_some() {
			return;
		}
		if cx.press("Tab") {
			let n = d.plan.tree.node(self.active).filter(|n| n.selected && n.kind == "group" && cx.s.doc.node_groups.get(n.group).is_some());
			match n {
				Some(n) => self.enter(n.id),
				None => self.leave(),
			}
		}
		for (k, f) in [("Home", Some(false)), ("Numpad.", Some(true)), (".", Some(true))] {
			if cx.press(k) {
				self.fit = f;
			}
		}
		for (k, z) in [("Numpad+", 1.25), ("Numpad-", 0.8), ("Ctrl+=", 1.25), ("Ctrl+-", 0.8)] {
			if cx.press(k)
				&& let Some(v) = self.views.get_mut(&d.data)
			{
				v.zoom = (v.zoom * z).clamp(0.05, 3.0);
			}
		}
		if cx.press("N") {
			self.side = !self.side;
		}
		if self.kind == TreeKind::Compositor && self.sight.back {
			for (k, z) in [("V", 1.0 / 1.2), ("Alt+V", 1.2)] {
				if cx.press(k) {
					self.sight.step(z);
				}
			}
			if cx.press("Alt+Home") {
				self.sight.fit();
			}
		}
		if cx.press("B") {
			self.act = Act::Box { from: None, mode: "set" };
		}
		for (k, a) in [("Alt+A", "deselect"), ("Ctrl+I", "invert")] {
			if cx.press(k) {
				cx.run("node.select_all", json!({ "tree": d.base, "action": a }));
			}
		}
		if cx.press("C") {
			self.act = Act::Circle { r: 30.0, on: Vec::new(), mode: "add" };
		}
		cx.shortcuts(&["node"]);
	}
	/// Commands get the graph on show; those with a place of their own follow the pointer.
	fn command(&mut self, cx: &mut Cx, id: &'static str, given: Json, d: &Draw) {
		let mut tree = json!({ "tree": d.base });
		if let (Some(t), Some(g)) = (tree.as_object_mut(), given.as_object()) {
			t.extend(g.clone());
		}
		let on = d.plan.selected();
		match id {
			"node.move" => self.grab(How::Grab, on),
			"node.rotate" => self.grab(How::Turn, on),
			"node.scale" => self.grab(How::Spread, on),
			"node.duplicate" | "node.duplicate_linked" => {
				self.carry(cx, id, json!({ "tree": d.base, "offset": [0.0, 0.0] }), "offset", false);
			}
			"node.add" => self.search = Some(Search::new(cx, d, Purpose::Add, self.mouse)),
			"node.switch_kind" if !on.is_empty() => self.search = Some(Search::new(cx, d, Purpose::Switch, self.mouse)),
			"node.find" => self.search = Some(Search::new(cx, d, Purpose::Find, self.mouse)),
			"node.paste" => {
				cx.run(id, json!({ "tree": d.base, "at": [self.mouse.x.round(), -self.mouse.y.round()] }));
			}
			"node.group" => {
				let r = cx.run(id, tree);
				let n = r.as_ref().and_then(|r| r["node"].as_str()).and_then(|n| tree_of(&cx.s.doc, d.data)?.find(n));
				if let Some(n) = n {
					self.enter(n.id);
				}
			}
			"node.rename" => {
				if let Some(n) = d.plan.tree.node(self.active) {
					self.ask_name(n);
				}
			}
			"node.preview" => {
				if let Some(n) = d.plan.tree.node(self.active) {
					cx.run(id, json!({ "tree": d.look.0, "node": format!("{}{}", d.look.1, n.name) }));
				}
			}
			"node.new_group" => cx.ask = Some(Ask { id, params: json!({ "kind": format!("{:?}", self.kind).to_lowercase() }) }),
			"node.align" | "node.insert" | "node.reroute" | "node.item_add" | "node.item_remove" | "node.item_set" | "node.socket_add" | "node.socket_remove" | "node.socket_move" | "node.socket_set" | "node.unlink" => {
				let mut p = tree;
				if let Some(n) = d.plan.tree.node(self.active).filter(|_| id == "node.unlink" || id.starts_with("node.item")) {
					p["node"] = json!(n.name);
				}
				cx.ask = Some(Ask { id, params: p });
			}
			_ if id.starts_with("node.") => drop(cx.run(id, tree)),
			_ => cx.invoke(id),
		}
	}
	fn add_from_menu(&mut self, cx: &mut Cx, e: search::Pick, t: &Trail) {
		let p = json!({ "tree": cx.s.doc.path_of(t.now), "kind": e.kind, "group": e.group, "set": e.set, "at": [self.mouse.x.round(), -self.mouse.y.round()] });
		self.carry(cx, "node.add", p, "at", true);
	}
	fn right_click(&mut self, cx: &mut Cx, ui: &Ui, d: &Draw, hits: &[(Hit, Response)]) {
		if let Some((h, r)) = hits.iter().find(|h| h.1.secondary_clicked()).filter(|_| self.act.idle() && !self.swallow && !ui.input(|i| i.modifiers.any())) {
			if let Hit::Node(i) | Hit::Fold(i) | Hit::Socket(i, ..) = h {
				let n = &d.plan.tree.nodes[*i];
				self.active = n.id;
				if !n.selected {
					cx.run("node.select", json!({ "tree": d.base, "nodes": [n.name], "mode": "set" }));
				}
			}
			self.menu = r.interact_pointer_pos().or(ui.input(|i| i.pointer.latest_pos()));
		}
		let Some(at) = self.menu else { return };
		let id = ui.scope_id().with("node menu");
		let some = !d.plan.selected().is_empty();
		let keep = menus::open_at(ui.ctx(), id, at, |ui| {
			if some {
				menus::menu(cx, ui, "Node");
				ui.separator();
				menus::menu(cx, ui, "Group");
			} else {
				for id in ["node.add", "node.paste", "node.select_all", "node.find", "node.layout"] {
					let reg = cx.s.reg.clone();
					if let Some(c) = reg.get(id) {
						menus::item(cx, ui, c);
					}
				}
			}
		});
		if !keep {
			self.menu = None;
			self.swallow = true;
		}
	}
	/// A small field over the header of the node that gets a name.
	fn name_box(&mut self, cx: &mut Cx, ctx: &egui::Context, d: &Draw) {
		let Some((n, mut text, new)) = self.naming.take() else { return };
		let Some(&i) = d.plan.at.get(&n) else { return };
		let r = d.to.r(d.rects[i]);
		let mut keep = true;
		egui::Area::new(egui::Id::unique("node name")).order(egui::Order::Foreground).fixed_pos(r.min).show(ctx, |ui| {
			Frame::popup(ui.style()).inner_margin(Margin::same(4)).show(ui, |ui| {
				let f = ui.add(egui::TextEdit::singleline(&mut text).hint_text(&d.plan.tree.nodes[i].name).desired_width(r.width().max(140.0)));
				if new {
					f.request_focus();
				} else if f.lost_focus() {
					keep = false;
				}
			});
		});
		if keep {
			self.naming = Some((n, text, false));
			return;
		}
		self.swallow = true;
		let node = &d.plan.tree.nodes[i];
		if !ctx.input(|i| i.key_pressed(egui::Key::Escape)) && text != node.label {
			cx.run("node.rename", json!({ "tree": d.base, "node": node.name, "label": text }));
		}
	}
}
/// Choose a node group of a kind.
pub fn group_choice(cx: &Cx, ui: &mut Ui, id: &str, now: Option<Id<NodeGroup>>, kind: TreeKind, w: f32) -> Option<String> {
	let name = |doc: &Document, g: Id<NodeGroup>| doc.node_groups.get(g).map(|g| g.name.clone());
	let mut new = None;
	let text = now.and_then(|g| name(&cx.s.doc, g)).unwrap_or_default();
	crate::widgets::combo((id, "groups")).width(w).selected_text(&text).show_ui(ui, |ui| {
		for (i, g) in cx.s.doc.node_groups.iter().filter(|g| g.1.nodes.kind == kind) {
			if ui.selectable_label(Some(i) == now, &g.name).on_hover_text(&g.description).clicked() {
				new = Some(g.name.clone());
			}
		}
	});
	new
}
impl Editor for NodeEditor {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		cx.own = Some(Vec::new());
		let t = self.trail(cx);
		crate::widgets::bar(ui, |ui| self.header(cx, ui, t.as_ref()));
		// the header may have chosen something else
		let t = self.trail(cx);
		if self.side
			&& let Some(t) = &t
		{
			egui::Panel::right(ui.scope_id().with("side")).default_size(250.0).size_range(190.0..=460.0).frame(Frame::new().fill(theme::PANEL).inner_margin(Margin::symmetric(5, 4))).show(ui, |ui| self.side(cx, ui, t));
		}
		let rect = ui.available_rect_before_wrap();
		ui.allocate_rect(rect, Sense::hover());
		match &t {
			Some(t) => self.canvas(cx, ui, t, rect),
			None => {
				ui.painter().rect_filled(rect, 0.0, theme::WELL);
				self.act = Act::Idle;
				self.nothing(cx, ui, rect, None);
			}
		}
		// without a graph the commands say themselves what is missing
		for (id, given) in cx.own.take().unwrap_or_default() {
			cx.invoke_with(id, given);
		}
	}
	fn save(&self) -> Json {
		json!({ "kind": format!("{:?}", self.kind), "world": self.world, "side": self.side, "small": self.sight.small, "back": self.sight.back })
	}
	fn load(&mut self, j: &Json) {
		if let Some(k) = j["kind"].as_str().and_then(|k| TreeKind::from_name(&k.to_lowercase())) {
			self.kind = k;
		}
		self.world = j["world"].as_bool().unwrap_or(false);
		self.side = j["side"].as_bool().unwrap_or(false);
		(self.sight.small, self.sight.back) = (j["small"].as_bool().unwrap_or(true), j["back"].as_bool().unwrap_or(false));
	}
}
/// Is this light, world or material one with nodes?
pub fn has_nodes(doc: &Document, r: DataRef) -> bool {
	tree_of(doc, r).is_some_and(|t| !t.nodes.is_empty())
}
