//! Taking an editor by its name and putting it somewhere else. The dock that draws the places can only move tabs, and a place
//! with a single editor shows none; here the name, the tab, the three dots and the strip of a floating window all do it.
use crate::cx::Cx;
use crate::dock::{self, Tab, Workspace};
use crate::editors;
use crate::i18n::tr;
use crate::theme;
use egui::{pos2, vec2, FontId, Pos2, Rect, Stroke, StrokeKind, Ui, Vec2};
use egui_dock::{Node, NodePath, Split, SurfaceIndex};
use egui_phosphor::regular as icon;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum Side {
	Left,
	Right,
	Above,
	Below,
}
/// Where an editor is, told by its neighbours: places have no name of their own, and they change whenever one is divided or
/// closed.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Spot {
	/// the others in the same place or, with a side, all that it stands beside
	with: Vec<String>,
	/// the same as long as the program runs
	#[serde(skip)]
	ids: Vec<u64>,
	/// which side of them, and the share of the room there
	side: Option<(Side, f32)>,
	/// which one of the tabs
	at: usize,
}
impl Spot {
	fn beside<'a>(l: impl Iterator<Item = &'a Tab>, side: Option<(Side, f32)>, at: usize) -> Spot {
		let (ids, with) = l.map(|t| (t.id, t.kind.to_string())).unzip();
		Spot { with, ids, side, at }
	}
}
fn window(s: SurfaceIndex) -> egui::Id {
	// the name egui_dock gives its windows
	egui::Id::unique(format!("window {s:?}"))
}

impl Workspace {
	/// Every tab of a part of the window.
	fn within(&self, at: NodePath) -> Vec<&Tab> {
		let (mut l, mut todo) = (Vec::new(), vec![at.node]);
		while let Some(node) = todo.pop() {
			match &self.dock[NodePath { surface: at.surface, node }] {
				Node::Leaf(f) => l.extend(f.tabs()),
				Node::Empty => {}
				_ => todo.extend([node.right(), node.left()]),
			}
		}
		l
	}
	fn path(&self, id: u64) -> Option<egui_dock::TabPath> {
		self.dock.find_tab_from(|t| t.id == id)
	}
	pub fn floats(&self, id: u64) -> bool {
		self.path(id).is_some_and(|p| !p.surface.is_main())
	}
	/// Every place with its editors, the windows after a line.
	pub fn told(&self) -> String {
		let l = self.dock.iter_leaves().map(|l| format!("{}{}", if l.0.surface.is_main() { "" } else { "| " }, l.1.tabs().iter().map(|t| t.kind).collect::<Vec<_>>().join("+")));
		l.collect::<Vec<_>>().join(" ")
	}
	/// Editors that are not in a window of their own.
	pub fn fixed(&self) -> usize {
		self.dock.main_surface().num_tabs()
	}
	fn spot(&self, id: u64) -> Option<Spot> {
		let p = self.path(id)?;
		let here = self.within(p.node_path());
		if here.len() > 1 {
			return Some(Spot::beside(here.into_iter().filter(|t| t.id != id), None, p.tab.0));
		}
		let up = p.node.parent()?;
		let first = p.node.is_left();
		let (split, side) = match &self.dock[NodePath { surface: p.surface, node: up }] {
			Node::Horizontal(s) => (s, if first { Side::Left } else { Side::Right }),
			Node::Vertical(s) => (s, if first { Side::Above } else { Side::Below }),
			_ => return None,
		};
		let part = if first { split.fraction } else { 1.0 - split.fraction };
		let node = if first { up.right() } else { up.left() };
		Some(Spot::beside(self.within(NodePath { surface: p.surface, node }).into_iter(), Some((side, part)), 0))
	}
	/// The place a spot tells about, or the smallest one that holds all of its neighbours.
	fn find(&self, s: &Spot) -> Option<NodePath> {
		let mut l: Vec<NodePath> = s.ids.iter().filter_map(|id| self.path(*id)).map(|p| p.node_path()).collect();
		if l.is_empty() {
			let main = |k: &String| self.dock.iter_all_tabs().find(|t| t.0.surface.is_main() && t.1.kind == k);
			l = s.with.iter().filter_map(main).map(|t| t.0.node_path()).collect();
		}
		let mut at = *l.first()?;
		if s.side.is_some() {
			for n in l.iter().filter(|n| n.surface == at.surface) {
				let mut b = n.node;
				while at.node != b {
					let deeper = if at.node.0 > b.0 { &mut at.node } else { &mut b };
					*deeper = deeper.parent()?;
				}
			}
		}
		Some(at)
	}
	fn take(&mut self, id: u64) -> Option<Tab> {
		let p = self.path(id)?;
		self.dock.remove_tab(p)
	}
	fn put(&mut self, mut t: Tab, s: &Spot) -> Result<(), Tab> {
		let Some(at) = self.find(s) else { return Err(t) };
		if at.surface.is_main() {
			t.home = None;
		}
		if let Some((side, part)) = s.side {
			let part = part.clamp(0.05, 0.95);
			let (split, part) = match side {
				Side::Left => (Split::Left, part),
				Side::Above => (Split::Above, part),
				Side::Right => (Split::Right, 1.0 - part),
				Side::Below => (Split::Below, 1.0 - part),
			};
			self.dock.split(at, split, part, Node::leaf(t));
		} else {
			if let Ok(l) = self.dock.leaf_mut(at) {
				l.insert_tab(s.at.min(l.len()), t);
			}
			self.dock.set_focused_node_and_surface(at);
		}
		Ok(())
	}
	/// Next to its relatives when there is room, else into the area with the largest editor.
	pub fn settle(&mut self, mut t: Tab) {
		const TIME: [&str; 6] = ["dopesheet", "graph", "nla", "drivers", "timeline", "sequencer"];
		t.home = None;
		let main = || self.dock.iter_leaves().filter(|l| l.0.surface.is_main());
		let kin = main().find(|l| TIME.contains(&t.kind) && l.1.rect.height() > 200.0 && l.1.tabs.iter().any(|t| TIME.contains(&t.kind)));
		match kin.or_else(|| main().max_by(|a, b| a.1.rect.area().total_cmp(&b.1.rect.area()))).map(|l| l.0) {
			Some(p) => {
				self.dock.set_focused_node_and_surface(p);
				self.dock.push_to_focused_leaf(t);
			}
			None => *self.dock.main_surface_mut() = egui_dock::Tree::new(vec![t]),
		}
	}
	/// Editors go to a place together; the first one leads.
	fn bring(&mut self, ids: &[u64], s: &Spot) {
		let mut s = s.clone();
		for id in ids {
			let home = self.spot(*id).filter(|_| !self.floats(*id));
			let Some(mut t) = self.take(*id) else { continue };
			t.home = home.or(t.home);
			if let Err(t) = self.put(t, &s) {
				self.settle(t);
			}
			s = Spot { ids: vec![*id], at: usize::MAX, ..Default::default() };
		}
	}
	/// Into a window of its own.
	fn release(&mut self, id: u64, r: Rect) {
		if !self.floats(id) && self.fixed() < 2 {
			return;
		}
		let home = self.spot(id).filter(|_| !self.floats(id));
		let Some(mut t) = self.take(id) else { return };
		t.home = home.or(t.home);
		let s = self.dock.add_window(vec![t]);
		if let Some(w) = self.dock.get_window_state_mut(s) {
			w.set_position(r.min).set_size(r.size());
		}
	}
	/// The same from a menu: in the middle, where it is seen.
	pub fn float(&mut self, id: u64) {
		let Some(all) = self.dock.main_surface().root_node().and_then(|n| n.rect()) else { return };
		self.release(id, Rect::from_center_size(all.center(), self.size(id, all)));
	}
	fn size(&self, id: u64, all: Rect) -> Vec2 {
		let Some(p) = self.path(id) else { return Vec2::ZERO };
		if let Some(w) = self.places.iter().find(|w| w.0 == p.surface.0) {
			return w.2;
		}
		let own = self.dock[p.node_path()].rect().map_or(vec2(320.0, 400.0), |r| r.size());
		vec2(own.x.clamp(260.0, (all.width() * 0.6).max(260.0)), own.y.clamp(200.0, (all.height() * 0.6).max(200.0)))
	}
	/// Out of its window, with those that share it, to where each one was before; else to where this workspace has it when it
	/// is new.
	pub fn back(&mut self, id: u64) {
		let Some(p) = self.path(id) else { return };
		let all: Vec<u64> = self.dock[p.surface].tabs().map(|t| t.id).collect();
		let new = dock::defaults().into_iter().find(|d| d.name == self.name.split('.').next().unwrap_or(""));
		for i in all {
			let Some(mut t) = self.take(i) else { continue };
			let home = t.home.take().or_else(|| {
				let d = new.as_ref()?;
				d.spot(d.dock.iter_all_tabs().find(|x| x.1.kind == t.kind)?.1.id)
			});
			match home {
				Some(s) => {
					if let Err(t) = self.put(t, &s) {
						self.settle(t);
					}
				}
				None => self.settle(t),
			}
		}
	}
	/// Windows are remembered by their number alone, which is the same in every workspace: whoever comes to the front says
	/// again where its own ones are.
	pub fn windows(&mut self, ctx: &egui::Context, fresh: bool) {
		for (s, p, size) in self.places.iter().filter(|_| fresh) {
			if self.dock.is_surface_valid(SurfaceIndex(*s))
				&& let Some(w) = self.dock.get_window_state_mut(SurfaceIndex(*s))
			{
				w.set_position(*p).set_size(*size);
			}
		}
		if !fresh {
			let l = self.dock.iter_surfaces_indexed().filter(|s| !s.0.is_main() && !s.1.is_empty()).map(|s| s.0);
			let at = |s: SurfaceIndex| egui::AreaState::load(ctx, window(s)).map(|a| (s.0, a.left_top_pos(), a.rect().size()));
			self.places = l.filter_map(at).collect();
		}
	}
}

/// What the mouse has.
#[derive(Clone)]
struct Carried {
	ids: Vec<u64>,
	/// a window that is moved by its strip: it goes into a place only where one means it
	whole: bool,
	since: u64,
}
fn carried() -> egui::Id {
	egui::Id::unique("carried editor")
}
fn pick(ctx: &egui::Context, ids: Vec<u64>, whole: bool) {
	let since = ctx.input(|i| i.time).to_bits();
	ctx.data_mut(|d| d.insert_temp(carried(), Carried { ids, whole, since }));
}
/// The name of an editor, wherever it stands: dragging it takes the editor along.
pub fn handle(r: &egui::Response, id: u64) {
	r.ctx.data_mut(|d| d.insert_temp(egui::Id::unique(("handle", id)), r.rect));
	if r.drag_started_by(egui::PointerButton::Primary) {
		pick(&r.ctx, vec![id], false);
	}
}
/// Where the handle of an editor was drawn.
pub(crate) fn handle_of(ctx: &egui::Context, id: u64) -> Option<Rect> {
	ctx.data(|d| d.get_temp(egui::Id::unique(("handle", id))))
}
pub fn carrying(ctx: &egui::Context) -> bool {
	ctx.data(|d| d.get_temp::<Carried>(carried())).is_some_and(|c| !c.whole)
}
/// Keys mean nothing else meanwhile, so this comes before the editors see them.
pub fn keys(cx: &mut Cx) {
	if carrying(&cx.ctx) {
		if cx.press("Esc") {
			cx.ctx.data_mut(|d| d.remove::<Carried>(carried()));
		}
		cx.presses.clear();
	}
}

#[derive(Debug, PartialEq)]
enum To {
	Spot(Spot),
	Window,
	Stay,
}
struct Goal {
	to: To,
	/// what it will cover
	look: Rect,
	/// between two tabs
	mark: Option<f32>,
	sign: &'static str,
	word: &'static str,
}
/// Height of a line of tabs, or of the first line of an editor.
pub const STRIP: f32 = 34.0;
const EDGE: f32 = 14.0;

fn part_of(r: Rect, side: Side, part: f32) -> Rect {
	let (w, h) = (r.width() * part, r.height() * part);
	match side {
		Side::Left => r.with_max_x(r.left() + w),
		Side::Right => r.with_min_x(r.right() - w),
		Side::Above => r.with_max_y(r.top() + h),
		Side::Below => r.with_min_y(r.bottom() - h),
	}
}
fn split(look: Rect, l: Vec<&Tab>, side: Side, part: f32) -> Goal {
	let (sign, word) = match side {
		Side::Left => (icon::ARROW_LINE_LEFT, "On the Left"),
		Side::Right => (icon::ARROW_LINE_RIGHT, "On the Right"),
		Side::Above => (icon::ARROW_LINE_UP, "Above"),
		Side::Below => (icon::ARROW_LINE_DOWN, "Below"),
	};
	Goal { to: To::Spot(Spot::beside(l.into_iter(), Some((side, part)), 0)), look: part_of(look, side, part), mark: None, sign, word }
}
/// What letting go here would do. `over` is a floating window under the pointer.
fn goal(w: &Workspace, c: &Carried, p: Pos2, area: Rect, over: Option<SurfaceIndex>, float: bool, tab: impl Fn(u64) -> Option<Rect>) -> Option<Goal> {
	let mine = |t: &&Tab| !c.ids.contains(&t.id);
	let first = *c.ids.first()?;
	let from = w.path(first)?;
	let rest: Vec<&Tab> = w.dock.main_surface().tabs().filter(mine).collect();
	let stay = |look| Some(Goal { to: To::Stay, look, mark: None, sign: icon::PROHIBIT, word: "Stays Here" });
	if rest.is_empty() {
		return (!c.whole).then(|| w.dock[from.node_path()].rect().and_then(stay)).flatten();
	}
	let own = w.dock[from.node_path()].rect()?.size();
	if float {
		// the name stays under the pointer
		let size = w.size(first, area);
		let min = p - vec2(48.0, STRIP * 0.5);
		let min = pos2(min.x.min(area.right() - size.x).max(area.left()), min.y.min(area.bottom() - size.y).max(area.top()));
		return (!c.whole).then_some(Goal { to: To::Window, look: Rect::from_min_size(min, size), mark: None, sign: icon::PICTURE_IN_PICTURE, word: "As a Window" });
	}
	if !area.contains(p) {
		return None;
	}
	if over.is_none() {
		// along the whole side
		let share = |own: f32, all: f32, most: f32| (own / all).clamp(0.12, most).max(180.0 / all).min(0.5);
		let (x, y) = (share(own.x, area.width(), 0.3), share(own.y, area.height(), 0.4));
		for (near, side, part) in [(p.x - area.left(), Side::Left, x), (area.right() - p.x, Side::Right, x), (area.bottom() - p.y, Side::Below, y)] {
			if near < EDGE {
				return Some(split(area, rest, side, part));
			}
		}
	}
	let (_, l) = w.dock.iter_leaves().find(|l| l.0.surface == over.unwrap_or(SurfaceIndex::main()) && l.1.rect.contains(p))?;
	let (r, others) = (l.rect, l.tabs().iter().filter(mine).collect::<Vec<_>>());
	let at = l.tabs().iter().position(|t| t.id == first);
	if others.is_empty() {
		return if c.whole { None } else { stay(r) };
	}
	let as_tab = |look, at, mark| Some(Goal { to: To::Spot(Spot::beside(others.iter().copied(), None, at)), look, mark, sign: icon::TABS, word: "As a Tab" });
	// a view has no line of its own at the top, only things that float over the picture
	let bare = l.tab_bar_hidden && matches!(l.tabs()[0].kind, "view3d");
	if p.y < r.top() + STRIP && !bare {
		let bar = r.with_max_y(r.top() + STRIP);
		let places: Vec<Rect> = others.iter().filter_map(|t| tab(t.id)).collect();
		if l.tab_bar_hidden || places.len() < others.len() {
			return as_tab(bar, usize::MAX, None);
		}
		let i = places.iter().filter(|r| r.center().x < p.x).count();
		if at == Some(i) {
			return stay(bar);
		}
		let x = places.get(i).map_or_else(|| places.last().map_or(bar.left(), |r| r.right() + 1.0), |r| r.left() - 1.0);
		return as_tab(bar, i, Some(x));
	}
	if c.whole {
		return None;
	}
	let q = (p - r.min) / r.size();
	let (near, side) = [(q.x, Side::Left), (1.0 - q.x, Side::Right), (q.y, Side::Above), (1.0 - q.y, Side::Below)].into_iter().min_by(|a, b| a.0.total_cmp(&b.0))?;
	let (own, room) = if matches!(side, Side::Left | Side::Right) { (own.x, r.width()) } else { (own.y, r.height()) };
	if near < 0.25 && room >= 240.0 {
		return Some(split(r, others, side, (own / room).max(120.0 / room).clamp(0.15, 0.5)));
	}
	if at.is_some() {
		return stay(r);
	}
	as_tab(r, usize::MAX, None)
}

/// After the places are drawn: show where the editor under the mouse would go, and put it there.
pub fn show(cx: &mut Cx, ui: &Ui, w: &mut Workspace) {
	let ctx = ui.ctx().clone();
	let area = ui.max_rect();
	if ctx.data(|d| d.get_temp::<Carried>(carried())).is_none() {
		let moved = w.dock.iter_surfaces_indexed().map(|s| s.0).find(|s| !s.is_main() && ctx.is_being_dragged(window(*s).with("move")));
		let Some(s) = moved.filter(|s| w.dock.is_surface_valid(*s) && w.dock[*s].root_node().is_some_and(|n| n.is_leaf())) else { return };
		let ids = w.dock[s].tabs().map(|t| t.id).collect();
		pick(&ctx, ids, true);
	}
	let Some(c) = ctx.data(|d| d.get_temp::<Carried>(carried())) else { return };
	let end = || ctx.data_mut(|d| d.remove::<Carried>(carried()));
	let (p, down, up, shift) = ctx.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down(), i.pointer.primary_released(), i.modifiers.shift));
	let there = c.ids.first().and_then(|id| w.path(*id));
	let (Some(p), Some(there), true) = (p, there, down || up) else { return end() };
	let own = (!there.surface.is_main() && w.dock[there.surface].num_tabs() == c.ids.len()).then_some(there.surface);
	let top = ctx.layer_id_at(p).map(|l| l.id);
	let over = w.dock.iter_surfaces_indexed().map(|s| s.0).find(|s| !s.is_main() && Some(*s) != own && !c.whole && Some(window(*s)) == top);
	let mut g = goal(w, &c, p, area, over, shift, |id| handle_of(&ctx, id));
	if let Some(s) = own.filter(|_| !c.whole && !shift) {
		// what lies behind its own window counts, only its strip is a way to leave it alone
		let strip = w.dock[s].root_node().and_then(|n| n.rect()).map(|r| r.with_max_y(r.top() + STRIP));
		if let Some(look) = strip.filter(|r| r.contains(p)) {
			g = Some(Goal { to: To::Stay, look, mark: None, sign: icon::PROHIBIT, word: "Stays Here" });
		}
	}
	if up {
		end();
		match g.map(|g| (g.to, g.look)) {
			Some((To::Spot(s), _)) => w.bring(&c.ids, &s),
			Some((To::Window, r)) => c.ids.iter().for_each(|id| w.release(*id, r)),
			_ => {}
		}
		ctx.request_repaint();
		return;
	}
	if !c.whole {
		// nothing else happens meanwhile
		cx.under = "carry";
		ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
	}
	let name = w.dock[there.node_path()].get_leaf().and_then(|l| l.tabs().get(there.tab.0)).map_or("", |t| t.kind);
	paint(&ctx, &c, p, g.as_ref(), name);
}
fn paint(ctx: &egui::Context, c: &Carried, p: Pos2, g: Option<&Goal>, kind: &str) {
	if c.whole && g.is_none() {
		return;
	}
	let id = carried().with(c.since);
	let ink = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, carried()));
	if let Some(g) = g {
		// it glides from one place to the next, so that the eye can follow
		let to = [g.look.left(), g.look.top(), g.look.right(), g.look.bottom()];
		let v: Vec<f32> = to.iter().enumerate().map(|(i, v)| ctx.animate_value_with_time(id.with(i), *v, 0.09)).collect();
		let r = Rect::from_min_max(pos2(v[0], v[1]), pos2(v[2], v[3])).shrink(1.0);
		if g.to == To::Stay {
			ink.rect(r, theme::ROUND_CARD, theme::DIM.gamma_multiply(0.06), Stroke::new(1.0, theme::DIM.gamma_multiply(0.5)), StrokeKind::Inside);
		} else {
			ink.rect(r, theme::ROUND_CARD, theme::ACCENT.gamma_multiply(if g.mark.is_some() { 0.08 } else { 0.16 }), Stroke::new(1.5, theme::ACCENT), StrokeKind::Inside);
		}
		if let Some(x) = g.mark {
			ink.rect_filled(Rect::from_x_y_ranges(x - 1.5..=x + 1.5, g.look.top() + 5.0..=g.look.bottom() - 5.0), 1.5, theme::ACCENT);
		}
	}
	let d = editors::def(kind);
	let more = if c.ids.len() > 1 { format!("  +{}", c.ids.len() - 1) } else { String::new() };
	let title = ink.layout_no_wrap(format!("{}  {}{more}", d.icon, tr(d.label)), FontId::new(12.5, theme::medium()), theme::BRIGHT);
	let (sign, word) = g.map_or((icon::PROHIBIT, "Stays Here"), |g| (g.sign, g.word));
	let does = ink.layout_no_wrap(format!("{sign}  {}", tr(word)), FontId::proportional(11.5), if g.is_some_and(|g| g.to != To::Stay) { theme::ACCENT } else { theme::DIM });
	let size = vec2(title.size().x.max(does.size().x) + 20.0, title.size().y + does.size().y + 15.0);
	let all = ctx.content_rect().shrink(4.0);
	let at = p + vec2(16.0, 18.0);
	let r = Rect::from_min_size(pos2(at.x.min(all.right() - size.x), if at.y + size.y > all.bottom() { p.y - size.y - 10.0 } else { at.y }), size);
	ink.rect(r, theme::ROUND_FLOAT, theme::FLOAT, Stroke::new(1.0, theme::EDGE), StrokeKind::Inside);
	let below = r.min + vec2(10.0, 9.0 + title.size().y);
	ink.galley(r.min + vec2(10.0, 6.0), title, theme::BRIGHT);
	ink.galley(below, does, theme::DIM);
}

/// Neighbours of a place are looked for again after the program was closed, and then only their kind is known.
#[cfg(test)]
mod tests {
	use super::*;
	use egui_dock::NodeIndex;
	fn layout() -> Workspace {
		let mut w = dock::defaults().remove(0);
		assert_eq!(w.name, "Layout");
		rects(&mut w);
		w
	}
	const AREA: Rect = Rect { min: Pos2 { x: 0.0, y: 40.0 }, max: Pos2 { x: 1600.0, y: 940.0 } };
	/// What the dock does before it draws.
	fn rects(w: &mut Workspace) {
		let mut todo = vec![(NodeIndex::root(), AREA)];
		while let Some((n, r)) = todo.pop() {
			let t = w.dock.main_surface_mut();
			let (h, f) = match &t[n] {
				Node::Horizontal(s) => (true, s.fraction),
				Node::Vertical(s) => (false, s.fraction),
				_ => {
					t[n].set_rect(r);
					let l = t[n].get_leaf_mut().unwrap();
					(l.tab_bar_hidden, l.viewport) = (l.tabs().len() == 1, r);
					continue;
				}
			};
			t[n].set_rect(r);
			let (a, b) = if h { r.split_left_right_at_fraction(f) } else { r.split_top_bottom_at_fraction(f) };
			todo.extend([(n.left(), a), (n.right(), b)]);
		}
		for s in w.dock.iter_surfaces_mut().skip(1) {
			let r = Rect::from_min_size(pos2(500.0, 300.0), vec2(300.0, 400.0));
			s.iter_nodes_mut().filter_map(|n| n.get_leaf_mut()).for_each(|l| (l.rect, l.viewport) = (r, r));
		}
	}
	fn id(w: &Workspace, k: &str) -> u64 {
		w.dock.iter_all_tabs().find(|t| t.1.kind == k).unwrap().1.id
	}
	fn places(w: &Workspace) -> String {
		w.told()
	}
	fn rect(w: &Workspace, k: &str) -> Rect {
		w.dock[w.path(id(w, k)).unwrap().node_path()].rect().unwrap()
	}
	fn drop(w: &mut Workspace, k: &str, p: Pos2) -> &'static str {
		let c = Carried { ids: vec![id(w, k)], whole: false, since: 0 };
		let g = goal(w, &c, p, AREA, None, false, |_| None).unwrap();
		if let To::Spot(s) = &g.to {
			w.bring(&c.ids, s);
		}
		rects(w);
		g.word
	}
	#[test]
	fn a_window_goes_back_to_where_it_was() {
		let was = places(&layout());
		for k in ["assets", "outliner", "properties", "timeline", "view3d"] {
			let mut w = layout();
			let r = rect(&w, k);
			w.float(id(&w, k));
			assert!(places(&w).ends_with(&format!("| {k}")), "{}", places(&w));
			rects(&mut w);
			// also when the program was closed in between
			let saved = serde_json::to_string(&w.save()).unwrap();
			let mut again = Workspace::load(&serde_json::from_str(&saved).unwrap());
			for w in [&mut w, &mut again] {
				w.back(id(w, k));
				rects(w);
				assert_eq!(places(w), was, "{k}");
				assert!((rect(w, k).min - r.min).length() < 1.0 && (rect(w, k).max - r.max).length() < 1.0, "{k}");
			}
		}
	}
	#[test]
	fn a_window_of_an_older_version_finds_its_place() {
		let mut w = layout();
		w.float(id(&w, "assets"));
		w.dock.iter_all_tabs_mut().for_each(|t| t.1.home = None);
		w.back(id(&w, "assets"));
		assert_eq!(places(&w), places(&layout()));
		// neither known here nor in the arrangement of a new one
		w.settle(Tab::new("graph"));
		w.float(id(&w, "graph"));
		w.dock.iter_all_tabs_mut().for_each(|t| t.1.home = None);
		w.back(id(&w, "graph"));
		assert_eq!((w.fixed(), w.dock.iter_all_tabs().count()), (6, 6));
	}
	#[test]
	fn an_editor_alone_in_its_place_can_be_moved_again() {
		let mut w = layout();
		let v = rect(&w, "view3d");
		assert_eq!(drop(&mut w, "assets", v.right_center() - vec2(60.0, 0.0)), "On the Right");
		assert_eq!(rect(&w, "assets").width().round(), rect(&w, "outliner").width().round(), "as wide as it was");
		// and back beside the list, on whose name it is let go
		assert_eq!(drop(&mut w, "assets", rect(&layout(), "outliner").min + vec2(60.0, 10.0)), "As a Tab");
		assert_eq!(places(&w), places(&layout()));
		let v = rect(&w, "view3d");
		assert_eq!(drop(&mut w, "timeline", v.center_top() + vec2(0.0, 50.0)), "Above");
		assert!(rect(&w, "timeline").top() < rect(&w, "view3d").top());
		let p = rect(&w, "view3d").center();
		assert_eq!(drop(&mut w, "timeline", p), "As a Tab");
		assert!(places(&w).contains("view3d+timeline"), "{}", places(&w));
		assert_eq!(drop(&mut w, "properties", pos2(4.0, 400.0)), "On the Left");
		assert_eq!((rect(&w, "properties").left(), rect(&w, "properties").height()), (0.0, AREA.height()), "along the whole side");
		let p = rect(&w, "properties").center();
		assert_eq!(drop(&mut w, "properties", p), "Stays Here");
	}
	#[test]
	fn the_last_editor_stays() {
		let mut w = dock::alone("view3d", &serde_json::Value::Null);
		rects(&mut w);
		w.float(id(&w, "view3d"));
		assert_eq!(places(&w), "view3d");
		assert_eq!(drop(&mut w, "view3d", pos2(3.0, 300.0)), "Stays Here");
	}
	#[test]
	fn a_moved_window_goes_only_where_it_is_meant_to() {
		let mut w = layout();
		w.float(id(&w, "assets"));
		rects(&mut w);
		let c = Carried { ids: vec![id(&w, "assets")], whole: true, since: 0 };
		let at = |w: &Workspace, p: Pos2| goal(w, &c, p, AREA, None, false, |_| None).map(|g| g.word);
		let v = rect(&w, "view3d");
		for p in [v.center(), v.min + vec2(80.0, 10.0), v.left_center() + vec2(40.0, 0.0), rect(&w, "outliner").center()] {
			assert_eq!(at(&w, p), None, "{p}");
		}
		assert_eq!(at(&w, rect(&w, "outliner").min + vec2(60.0, 10.0)), Some("As a Tab"));
		assert_eq!(at(&w, pos2(AREA.right() - 3.0, 400.0)), Some("On the Right"));
	}
}
