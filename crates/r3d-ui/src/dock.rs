//! Areas and workspaces. An area holds editors as tabs; workspaces are arrangements of areas.
use crate::carry;
use crate::cx::Cx;
use crate::editors::{self, Editor};
use crate::i18n::tr;
use crate::theme;
use crate::widgets::{self, Named, Pane, RightMenu};
use egui::{FontId, RichText, Ui, WidgetText};
use egui_dock::{DockArea, DockState, Node, NodeIndex, Split, TabViewer};
use egui_phosphor::regular as icon;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

pub struct Tab {
	pub id: u64,
	pub kind: &'static str,
	pub ed: Box<dyn Editor>,
	/// where it was before it got a window of its own
	pub home: Option<carry::Spot>,
}
#[derive(Serialize, Deserialize, Clone)]
struct Saved {
	kind: String,
	state: Json,
	#[serde(default)]
	home: Option<carry::Spot>,
}
fn next() -> u64 {
	static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
	N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}
impl Tab {
	/// `properties:material` begins with that part of the editor.
	pub fn new(kind: &str) -> Tab {
		let (kind, part) = kind.split_once(':').unwrap_or((kind, ""));
		let d = editors::def(kind);
		let mut ed = (d.make)();
		if !part.is_empty() {
			ed.load(&part.into());
		}
		Tab { id: next(), kind: d.id, ed, home: None }
	}
}

pub struct Workspace {
	pub name: String,
	pub dock: DockState<Tab>,
	/// this tab alone fills the window
	pub full: Option<u64>,
	/// its windows: number, corner, size
	pub places: Vec<(usize, egui::Pos2, egui::Vec2)>,
}
#[derive(Serialize, Deserialize)]
pub struct SavedSpace {
	name: String,
	dock: DockState<Saved>,
	#[serde(default)]
	places: Vec<(usize, egui::Pos2, egui::Vec2)>,
}
/// Areas of a new workspace: main editor, then what is split off from it.
fn build(main: &[&str], splits: &[(&str, usize, f32, &[&str])]) -> DockState<Tab> {
	let tabs = |l: &[&str]| l.iter().map(|k| Tab::new(k)).collect::<Vec<_>>();
	let mut d = DockState::new(tabs(main));
	let t = d.main_surface_mut();
	// where every area made so far has gone
	let mut at = vec![NodeIndex::root()];
	for (side, from, part, l) in splits {
		let n = at[*from];
		let [old, new] = match *side {
			"left" => t.split_left(n, *part, tabs(l)),
			"right" => t.split_right(n, *part, tabs(l)),
			"up" => t.split_above(n, *part, tabs(l)),
			_ => t.split_below(n, *part, tabs(l)),
		};
		at[*from] = old;
		at.push(new);
	}
	d
}
pub fn defaults() -> Vec<Workspace> {
	type Parts<'a> = &'a [(&'a str, usize, f32, &'a [&'a str])];
	// what is in the scene on the left, what is chosen on the right, the work between them
	let scene: (&str, usize, f32, &[&str]) = ("left", 0, 0.165, &["outliner", "assets"]);
	let with = |main: &[&str], side: &'static str, more: Parts| {
		let mut l = vec![scene, ("right", 0, 0.76, std::slice::from_ref(&side))];
		l.extend_from_slice(more);
		build(main, &l)
	};
	// films and finished pictures need the room more than the list of objects
	let wide = |main: &[&str], side: &'static str, more: Parts| {
		let mut l: Vec<(&str, usize, f32, &[&str])> = vec![("right", 0, 0.8, std::slice::from_ref(&side))];
		l.extend_from_slice(more);
		build(main, &l)
	};
	let w = |name: &str, dock| Workspace { name: name.into(), dock, full: None, places: Vec::new() };
	vec![
		w("Layout", with(&["view3d"], "properties", &[("down", 0, 0.8, &["timeline"])])),
		w("Modeling", with(&["view3d"], "properties", &[])),
		w("Sculpting", with(&["view3d"], "properties", &[])),
		w("UV Editing", with(&["view3d"], "properties", &[("left", 0, 0.5, &["uv"])])),
		w("Texture Paint", with(&["view3d"], "properties", &[("left", 0, 0.5, &["image"])])),
		w("Shading", with(&["view3d"], "properties:material", &[("down", 0, 0.52, &["shader"])])),
		w("Animation", with(&["view3d"], "properties", &[("down", 0, 0.6, &["dopesheet", "graph", "nla"])])),
		w("Rendering", wide(&["image"], "properties:render", &[])),
		w("Compositing", wide(&["image"], "properties:render", &[("down", 0, 0.5, &["compositor"])])),
		w("Geometry Nodes", with(&["view3d"], "properties:modifiers", &[("down", 0, 0.5, &["geometry"])])),
		w("Video Editing", wide(&["preview", "image"], "properties", &[("down", 0, 0.52, &["sequencer"])])),
		w("Motion Tracking", wide(&["clip"], "properties", &[("down", 0, 0.62, &["view3d"])])),
		w("2D", with(&["canvas"], "properties", &[("down", 0, 0.78, &["timeline", "dopesheet"])])),
		w("Scripting", with(&["view3d"], "properties", &[("left", 0, 0.45, &["text"]), ("down", 0, 0.7, &["info"])])),
	]
}
/// Sign and short name of a workspace, as the bar at the top shows it. Those a person made keep the name they were given.
pub fn look(name: &str) -> (&'static str, String) {
	let (i, t) = match name {
		"Layout" => (icon::CUBE, "Layout"),
		"Modeling" => (icon::POLYGON, "Model"),
		"Sculpting" => (icon::HAND_GRABBING, "Sculpt"),
		"UV Editing" => (icon::GRID_NINE, "UV"),
		"Texture Paint" => (icon::PAINT_BRUSH, "Paint"),
		"Shading" => (icon::SPHERE, "Material"),
		"Animation" => (icon::DIAMONDS_FOUR, "Animate"),
		"Rendering" => (icon::IMAGE, "Picture"),
		"Compositing" => (icon::STACK, "Composite"),
		"Geometry Nodes" => (icon::GRAPH, "Nodes"),
		"Video Editing" => (icon::FILM_STRIP, "Video"),
		"Motion Tracking" => (icon::CROSSHAIR, "Track"),
		"2D" => (icon::PENCIL, "2D"),
		"Scripting" => (icon::CODE, "Script"),
		n => (icon::SQUARES_FOUR, n),
	};
	(i, t.into())
}
/// What a workspace is for.
pub fn about(name: &str) -> &'static str {
	match name {
		"Layout" => "Put a scene together: objects, lights, camera, time",
		"Modeling" => "Shape meshes and curves",
		"Sculpting" => "Shape with brushes, as with clay",
		"UV Editing" => "Lay a surface out flat for its textures",
		"Texture Paint" => "Paint on the surface and on its picture",
		"Shading" => "Make materials from nodes",
		"Animation" => "Set keys and shape the motion between them",
		"Rendering" => "The finished picture",
		"Compositing" => "Work on the finished picture with nodes",
		"Geometry Nodes" => "Shapes that nodes work out",
		"Video Editing" => "Cut films, sound and titles",
		"Motion Tracking" => "Find the camera of a film",
		"2D" => "Draw and animate on paper",
		"Scripting" => "Write scripts and add-ons",
		_ => "A workspace of your own",
	}
}
/// A workspace with a single editor.
pub fn alone(kind: &str, state: &Json) -> Workspace {
	let mut t = Tab::new(kind);
	t.ed.load(state);
	Workspace { name: kind.into(), dock: DockState::new(vec![t]), full: None, places: Vec::new() }
}
impl Workspace {
	pub fn save(&self) -> SavedSpace {
		SavedSpace { name: self.name.clone(), dock: self.dock.map_tabs(|t| Saved { kind: t.kind.into(), state: t.ed.save(), home: t.home.clone() }), places: self.places.clone() }
	}
	pub fn load(s: &SavedSpace) -> Workspace {
		let dock = s.dock.map_tabs(|t| {
			let mut x = Tab::new(&t.kind);
			x.ed.load(&t.state);
			x.home = t.home.clone();
			x
		});
		Workspace { name: s.name.clone(), dock, full: None, places: s.places.clone() }
	}
	pub fn rest(&mut self) {
		self.dock.iter_all_tabs_mut().for_each(|t| t.1.ed.rest());
	}
	/// The editor under the pointer takes the whole window, or gives it back.
	pub fn fill(&mut self, at: Option<egui::Pos2>) {
		self.full = match self.full {
			Some(_) => None,
			None => at.and_then(|p| self.dock.iter_leaves().filter(|l| l.1.rect.contains(p)).last()).and_then(|l| l.1.tabs.get(l.1.active.0)).map(|t| t.id),
		};
	}
	/// Bring an editor to the front, or open it.
	pub fn show(&mut self, kind: &'static str) {
		self.full = None;
		if let Some(p) = self.dock.find_tab_from(|t| t.kind == kind) {
			let _ = self.dock.set_active_tab(p);
			return;
		}
		self.settle(Tab::new(kind));
	}
}

struct Viewer<'a> {
	cx: &'a mut Cx,
	add: Option<(egui_dock::NodePath, &'static str)>,
	/// tabs in front, for the line below their names
	front: Vec<u64>,
	/// tabs that are alone in their place and have no bar of tabs
	alone: Vec<u64>,
	/// editors in windows of their own
	floats: Vec<u64>,
	/// the last editor of a workspace stays: there would be no way to open another
	last: bool,
}
impl Viewer<'_> {
	fn named(&self, t: &Tab) -> Named {
		let floats = self.floats.contains(&t.id);
		Named { id: t.id, kind: t.kind, closes: floats || !self.last, full: false, floats }
	}
}
impl TabViewer for Viewer<'_> {
	type Tab = Tab;
	fn id(&mut self, t: &mut Tab) -> egui::Id {
		egui::Id::unique(("tab", t.id))
	}
	fn title(&mut self, t: &mut Tab) -> WidgetText {
		let d = editors::def(t.kind);
		RichText::new(format!("{}  {}", d.icon, tr(d.label))).font(FontId::new(12.5, theme::medium())).into()
	}
	fn on_tab_button(&mut self, t: &mut Tab, r: &egui::Response) {
		carry::handle(r, t.id);
		r.right_menu(|ui| widgets::pane_menu(ui, self.named(t)));
		if !carry::carrying(&r.ctx) {
			widgets::tip(r.clone(), tr(editors::def(t.kind).label), "", tr("Drag it to another place, the right button has more"));
		}
		if self.front.contains(&t.id) {
			let l = egui::Rect::from_min_max(egui::pos2(r.rect.left() + 8.0, r.rect.bottom() - 2.0), egui::pos2(r.rect.right() - 8.0, r.rect.bottom()));
			r.ctx.layer_painter(r.layer_id).with_clip_rect(r.rect).rect_filled(l, 1.0, theme::ACCENT);
		}
	}
	fn ui(&mut self, ui: &mut Ui, t: &mut Tab) {
		let id = t.id;
		under(self.cx, ui, t.kind);
		if self.floats.contains(&id) {
			self.strip(ui, t);
		}
		widgets::name_next(ui.ctx(), self.alone.contains(&id).then(|| self.named(t)));
		ui.push_id(id, |ui| t.ed.ui(self.cx, ui));
		widgets::name_next(ui.ctx(), None);
	}
	fn add_popup(&mut self, ui: &mut Ui, path: egui_dock::NodePath) {
		ui.set_min_width(170.0);
		widgets::menu_look(ui.style_mut());
		if let Some(k) = widgets::editor_list(ui, "") {
			self.add = Some((path, k));
			ui.close();
		}
	}
	fn is_closeable(&self, _: &Tab) -> bool {
		false
	}
	fn scroll_bars(&self, _: &Tab) -> [bool; 2] {
		[false, false]
	}
}
impl Viewer<'_> {
	/// The way back and the way out, at the end of the strip of a window.
	fn strip(&self, ui: &mut Ui, t: &Tab) {
		let b = ui.max_rect();
		let r = egui::Rect::from_min_max(egui::pos2(b.right() - 66.0, b.top() - carry::STRIP), egui::pos2(b.right() - 5.0, b.top()));
		let mut ui = Ui::new(ui.ctx().clone(), ui.scope_id().with("strip"), egui::UiBuilder::new().layer_id(ui.layer_id()).max_rect(r).layout(egui::Layout::right_to_left(egui::Align::Center)));
		ui.spacing_mut().item_spacing.x = 2.0;
		// more tabs than fit go on below
		ui.painter().rect_filled(r.with_max_y(r.bottom() - 1.0), 0.0, theme::HEADER);
		let mut w = None;
		if widgets::tip(widgets::icon_button(&mut ui, icon::X, false), tr("Close"), "", "").clicked() {
			w = Some(Pane::Close);
		}
		if widgets::tip(widgets::icon_button(&mut ui, icon::ARROW_SQUARE_IN, false), tr("Put Back"), "", tr("Back to the place it had. Dragging its name puts it anywhere else.")).clicked() {
			w = Some(Pane::Back);
		}
		if let Some(p) = w {
			widgets::ask_for(ui.ctx(), t.id, p);
		}
	}
}
fn under(cx: &mut Cx, ui: &Ui, kind: &'static str) {
	if ui.ui_contains_pointer() {
		cx.under = kind;
	}
}
pub fn show(cx: &mut Cx, ui: &mut Ui, w: &mut Workspace) {
	let style = crate::theme::dock(ui.ctx());
	carry::keys(cx);
	if let Some(id) = w.full {
		if let Some((_, t)) = w.dock.iter_all_tabs_mut().find(|t| t.1.id == id) {
			let d = editors::def(t.kind);
			let r = egui::Frame::new().fill(theme::HEADER).inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
				ui.horizontal(|ui| {
					ui.set_width(ui.available_width());
					ui.set_min_height(26.0);
					let r = ui.add(egui::Button::new(format!("{}  {}", icon::ARROW_LEFT, tr("Back to the Areas"))).frame_when_inactive(false));
					if widgets::tip(r, tr("Back to the Areas"), "Ctrl+Space", "").clicked() {
						w.full = None;
					}
					widgets::gap(ui);
					ui.label(RichText::new(format!("{}  {}", d.icon, tr(d.label))).font(FontId::new(12.5, theme::medium())));
				});
			});
			widgets::line_below(ui, r.response.rect);
			under(cx, ui, t.kind);
			ui.push_id(("full", id), |ui| t.ed.ui(cx, ui));
			return;
		}
		w.full = None;
	}
	if w.fixed() == 0 {
		// nothing but windows would leave no place to put them back to
		let one = w.dock.iter_all_tabs().next().map(|t| t.1.id);
		match one {
			Some(id) => w.back(id),
			None => w.dock = DockState::new(vec![Tab::new("view3d")]),
		}
	}
	let shown = egui::Id::unique("dock shown");
	let fresh = ui.data_mut(|d| std::mem::replace(d.get_temp_mut_or_default::<String>(shown), w.name.clone())) != w.name;
	if fresh {
		w.windows(ui.ctx(), true);
	}
	let tabs = cx.prefs.all_tabs;
	let (mut front, mut alone, mut floats) = (Vec::new(), Vec::new(), Vec::new());
	for (at, l) in w.dock.iter_leaves_mut() {
		let main = at.surface.is_main();
		// a window needs something to be held by
		l.tab_bar_hidden = l.tabs.len() == 1 && !tabs && main;
		if !main {
			floats.extend(l.tabs.iter().map(|t| t.id));
		}
		front.extend(l.tabs.get(l.active.0).map(|t| t.id));
		if l.tab_bar_hidden {
			alone.extend(l.tabs.iter().map(|t| t.id));
		}
	}
	let last = w.fixed() < 2;
	let mut v = Viewer { cx, add: None, front, alone, floats, last };
	ui.spacing_mut().window_margin = egui::Margin { left: 1, right: 1, top: 3, bottom: 3 };
	ui.visuals_mut().window_corner_radius = theme::ROUND.into();
	ui.visuals_mut().window_fill = theme::HEADER;
	DockArea::new(&mut w.dock).id(egui::Id::unique(("dock", &w.name))).style(style).window_bounds(ui.max_rect()).draggable_tabs(false).tab_context_menus(false).hidable_tab_bars(true).show_add_buttons(true).show_add_popup(true).show_close_buttons(false).show_leaf_close_all_buttons(false).show_leaf_collapse_buttons(false).show_inside(ui, &mut v);
	w.windows(ui.ctx(), false);
	if let Some((p, k)) = v.add {
		w.dock.set_focused_node_and_surface(p);
		w.dock.push_to_focused_leaf(Tab::new(k));
	}
	if let Some((id, p)) = widgets::wished(ui.ctx()) {
		w.change(id, p);
	}
	carry::show(cx, ui, w);
}
impl Workspace {
	/// What the menu at the name of an editor asks for.
	fn change(&mut self, id: u64, p: Pane) {
		let Some(at) = self.dock.find_tab_from(|t| t.id == id) else { return };
		match p {
			Pane::Swap(k) => {
				if let Some((_, t)) = self.dock.iter_all_tabs_mut().find(|t| t.1.id == id) {
					let home = t.home.take();
					*t = Tab { home, ..Tab::new(k) };
				}
			}
			Pane::Add(k) => {
				self.dock.set_focused_node_and_surface(at.node_path());
				self.dock.push_to_focused_leaf(Tab::new(k));
			}
			Pane::Right(k) => {
				self.dock.split(at.node_path(), Split::Right, 0.5, Node::leaf(Tab::new(k)));
			}
			Pane::Down(k) => {
				self.dock.split(at.node_path(), Split::Below, 0.5, Node::leaf(Tab::new(k)));
			}
			Pane::Float => self.float(id),
			Pane::Back => self.back(id),
			Pane::Full => self.full = if self.full.is_some() { None } else { Some(id) },
			Pane::Close => {
				self.dock.remove_tab(at);
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	fn kinds(w: &Workspace) -> Vec<&'static str> {
		w.dock.iter_all_tabs().map(|t| t.1.kind).collect()
	}
	#[test]
	fn places_are_divided_swapped_and_closed() {
		let mut w = alone("view3d", &Json::Null);
		let id = |w: &Workspace, k: &str| w.dock.iter_all_tabs().find(|t| t.1.kind == k).unwrap().1.id;
		w.change(id(&w, "view3d"), Pane::Right("image"));
		w.change(id(&w, "image"), Pane::Down("timeline"));
		w.change(id(&w, "timeline"), Pane::Add("graph"));
		assert_eq!((kinds(&w).len(), w.dock.iter_leaves().count()), (4, 3));
		w.change(id(&w, "image"), Pane::Swap("uv"));
		w.change(id(&w, "view3d"), Pane::Close);
		let mut k = kinds(&w);
		k.sort();
		assert_eq!(k, ["graph", "timeline", "uv"]);
		w.change(id(&w, "uv"), Pane::Full);
		assert!(w.full.is_some());
	}
	#[test]
	fn every_workspace_has_a_name_and_a_line_about_it() {
		for w in defaults() {
			assert_ne!(look(&w.name).0, icon::SQUARES_FOUR, "{}", w.name);
			assert_ne!(about(&w.name), about(""), "{}", w.name);
			assert!(w.dock.iter_all_tabs().any(|t| t.1.kind == "properties"), "{}", w.name);
		}
	}
}
