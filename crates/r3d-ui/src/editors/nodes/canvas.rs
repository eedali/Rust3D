//! Where nodes are and what they look like. Everything that only depends on the graph is kept until the graph changes, so
//! that a picture of a thousand nodes costs little more than the few that can be seen.
use super::field;
use super::mouse::Hit;
use super::paint;
use crate::cx::Cx;
use crate::i18n::{self, tr};
use crate::theme;
use egui::epaint::Mesh;
use egui::{Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Style, Ui, Vec2};
use egui_phosphor::regular as icon;
use r3d_core::defs::{Def, SocketDef, SocketKind};
use r3d_core::reflect::seg;
use r3d_core::{DataKind, DataRef, Document, Node, NodeGroup, NodeTree, PropInfo, PropKind, Value};
use r3d_nodes::commands::tree_of;
use r3d_nodes::graph::{self, HEADER, ROW, Row, Sockets, TIGHT, What};
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::Arc;

/// Below this size nodes are drawn without their fields.
pub const LIVE: f32 = 0.52;
/// Below this one they are plain boxes with a title.
const PLAIN: f32 = 0.33;

/// Part of the canvas in sight. Canvas points are node units with y down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
	pub center: Pos2,
	pub zoom: f32,
}
#[derive(Clone, Copy)]
pub struct To {
	pub rect: Rect,
	pub view: View,
}
impl To {
	pub fn p(&self, q: Pos2) -> Pos2 {
		self.rect.center() + (q - self.view.center) * self.view.zoom
	}
	pub fn back(&self, p: Pos2) -> Pos2 {
		self.view.center + (p - self.rect.center()) / self.view.zoom
	}
	pub fn r(&self, r: Rect) -> Rect {
		Rect::from_min_max(self.p(r.min), self.p(r.max))
	}
}

pub struct Body {
	pub sockets: Sockets,
	pub rows: Vec<Row>,
	pub size: Vec2,
	pub def: Option<Arc<Def>>,
	pub title: String,
	/// what is wrong with the node itself
	pub fault: Option<String>,
}
impl Body {
	/// Height of a socket on the side of the node; None when it is not to be seen.
	pub fn socket(&self, output: bool, i: usize) -> Option<f32> {
		let w = if output { What::Output(i) } else { What::Input(i) };
		self.rows.iter().find(|r| r.what == w).map(middle)
	}
}
/// Where on a row its socket is.
pub fn middle(r: &Row) -> f32 {
	r.y + if r.h == TIGHT { TIGHT } else { ROW } * 0.5
}
pub struct Wire {
	pub a: usize,
	pub b: usize,
	ay: f32,
	by: f32,
	ka: SocketKind,
	kb: SocketKind,
	good: bool,
	/// place among the links of the tree
	pub link: usize,
}
struct Zone {
	color: Color32,
	nodes: Vec<usize>,
}
/// A graph ready for drawing.
pub struct Plan {
	key: Vec<u64>,
	pub tree: Arc<NodeTree>,
	pub at: FxHashMap<u32, usize>,
	pub bodies: Vec<Body>,
	pub wires: Vec<Wire>,
	linked: FxHashSet<(u32, bool, String)>,
	zones: Vec<Zone>,
	/// frames from the inside out, with what is in them
	frames: Vec<(usize, Vec<usize>)>,
	groups: Vec<DataRef>,
}
impl Plan {
	pub fn linked(&self, n: u32, output: bool, socket: &str) -> bool {
		// the key owns its text: a look with a borrowed one would need a type of its own
		self.linked.contains(&(n, output, socket.to_string()))
	}
	pub fn selected(&self) -> Vec<u32> {
		self.tree.nodes.iter().filter(|n| n.selected).map(|n| n.id).collect()
	}
	pub fn names(&self, ids: &[u32]) -> Vec<String> {
		ids.iter().filter_map(|i| self.tree.node(*i)).map(|n| n.name.clone()).collect()
	}
	/// These nodes and everything inside the frames among them.
	pub fn with_inner(&self, ids: &[u32]) -> Vec<u32> {
		let mut on: FxHashSet<u32> = ids.iter().copied().collect();
		loop {
			let n = on.len();
			on.extend(self.tree.nodes.iter().filter(|n| n.frame != 0 && on.contains(&n.frame)).map(|n| n.id).collect::<Vec<_>>());
			if on.len() == n {
				return on.into_iter().collect();
			}
		}
	}
}
pub fn key(doc: &Document, r: DataRef, groups: &[DataRef]) -> Vec<u64> {
	std::iter::once(&r).chain(groups).map(|r| doc.stamp_of(*r)).collect()
}
/// What stands in the header.
pub fn title(doc: &Document, n: &Node, d: Option<&Def>) -> String {
	if !n.label.is_empty() {
		return n.label.clone();
	}
	if let Some(g) = doc.node_groups.get(n.group).filter(|_| n.kind == "group") {
		return g.name.clone();
	}
	let Some(d) = d else { return n.kind.clone() };
	// the operation says more than "Math"
	if let Some(p) = d.prop("operation").filter(|_| !matches!(n.kind.as_str(), "compare")) {
		let v = n.params.get("operation").unwrap_or(&p.default);
		if let Some(o) = p.options.iter().find(|o| Some(o.0.as_str()) == v.as_str()) {
			return i18n::node(&o.1).to_string();
		}
	}
	i18n::node(&d.label).to_string()
}
pub fn plan(doc: &Document, r: DataRef) -> Option<Plan> {
	let tree = Arc::new(tree_of(doc, r)?.clone());
	let at: FxHashMap<u32, usize> = tree.nodes.iter().enumerate().map(|(i, n)| (n.id, i)).collect();
	let mut linked = FxHashSet::default();
	for l in &tree.links {
		linked.insert((l.from, true, l.from_socket.clone()));
		linked.insert((l.to, false, l.to_socket.clone()));
	}
	let mut groups: Vec<DataRef> = Vec::new();
	let bodies: Vec<Body> = tree
		.nodes
		.iter()
		.map(|n| {
			let sockets = graph::sockets(doc, &tree, n);
			let (rows, h) = graph::rows(doc, &tree, n, &sockets, &|o, s| linked.contains(&(n.id, o, s.to_string())));
			let def = graph::def_of(&n.kind).ok();
			let mut fault = None;
			match &def {
				None => fault = Some(format!("{} '{}'", tr("Unknown kind of node:"), n.kind)),
				Some(d) => {
					if let Err(e) = graph::fits(d, tree.kind) {
						fault = Some(e.to_string());
					}
				}
			}
			if n.kind == "group" {
				if doc.node_groups.get(n.group).is_some() {
					groups.push(n.group.into());
				} else {
					fault = Some(tr("No group chosen").to_string());
				}
			}
			Body { title: title(doc, n, def.as_deref()), size: Vec2::new(n.width.max(16.0), h), sockets, rows, def, fault }
		})
		.collect();
	let mut wires = Vec::with_capacity(tree.links.len());
	for (link, l) in tree.links.iter().enumerate() {
		let (Some(&a), Some(&b)) = (at.get(&l.from), at.get(&l.to)) else { continue };
		let find = |i: usize, o: bool, s: &str| {
			let body = &bodies[i];
			let list = if o { &body.sockets.outputs } else { &body.sockets.inputs };
			let k = list.iter().position(|x| x.name == s);
			let y = k.and_then(|k| body.socket(o, k)).unwrap_or(HEADER * 0.5);
			(k.map(|k| list[k].kind), if tree.nodes[i].kind == "reroute" { 8.0 } else { y })
		};
		let ((ka, ay), (kb, by)) = (find(a, true, &l.from_socket), find(b, false, &l.to_socket));
		let good = matches!((ka, kb), (Some(x), Some(y)) if x.converts(y));
		wires.push(Wire { a, b, ay, by, ka: ka.unwrap_or(SocketKind::Any), kb: kb.unwrap_or(SocketKind::Any), good, link });
	}
	let zones = zones(&tree, &at);
	let mut frames: Vec<(usize, Vec<usize>, usize)> = Vec::new();
	for (i, n) in tree.nodes.iter().enumerate().filter(|(_, n)| n.kind == "frame") {
		let mut depth = 0;
		let mut f = n.frame;
		while f != 0 && depth < 64 {
			depth += 1;
			f = tree.node(f).map_or(0, |n| n.frame);
		}
		frames.push((i, tree.nodes.iter().enumerate().filter(|m| m.1.frame == n.id).map(|m| m.0).collect(), depth));
	}
	frames.sort_by_key(|f| std::cmp::Reverse(f.2));
	groups.sort_by_key(|g| doc.path_of(*g));
	groups.dedup();
	Some(Plan { key: key(doc, r, &groups), tree, at, bodies, wires, linked, zones, frames: frames.into_iter().map(|f| (f.0, f.1)).collect(), groups })
}
impl Plan {
	pub fn fresh(&self, doc: &Document, r: DataRef) -> bool {
		key(doc, r, &self.groups) == self.key
	}
}
/// Nodes of each zone: what its beginning feeds and its end needs.
fn zones(t: &NodeTree, at: &FxHashMap<u32, usize>) -> Vec<Zone> {
	let mut out = Vec::new();
	for e in t.nodes.iter().filter(|n| n.kind.ends_with("_output") && n.params.contains_key("zone")) {
		let Some(s) = r3d_nodes::field::partner(t, e, &e.kind.replace("_output", "_input")) else { continue };
		let reach = |from: u32, up: bool| {
			let (mut seen, mut stack) = (FxHashSet::default(), vec![from]);
			while let Some(x) = stack.pop() {
				if seen.insert(x) {
					stack.extend(t.links.iter().filter(|l| if up { l.to == x } else { l.from == x }).map(|l| if up { l.from } else { l.to }));
				}
			}
			seen
		};
		let (down, up) = (reach(s.id, false), reach(e.id, true));
		let mut nodes: Vec<usize> = down.intersection(&up).chain([&s.id, &e.id]).filter_map(|i| at.get(i).copied()).collect();
		nodes.sort_unstable();
		nodes.dedup();
		out.push(Zone { color: paint::zone(&e.kind), nodes });
	}
	// the largest at the back
	out.sort_by_key(|z| std::cmp::Reverse(z.nodes.len()));
	out
}
/// Boxes of all nodes on the canvas; `shift` is where nodes are on their way.
pub fn boxes(p: &Plan, shift: &FxHashMap<u32, Vec2>) -> Vec<Rect> {
	let mut r: Vec<Rect> = p.tree.nodes.iter().zip(&p.bodies).map(|(n, b)| Rect::from_min_size(Pos2::new(n.location.x, -n.location.y) + shift.get(&n.id).copied().unwrap_or_default(), b.size)).collect();
	for (f, inner) in &p.frames {
		if inner.is_empty() {
			r[*f] = Rect::from_min_size(r[*f].min, Vec2::new(p.bodies[*f].size.x, 90.0));
			continue;
		}
		let b = inner.iter().map(|i| r[*i]).fold(Rect::NOTHING, |a, b| a.union(b));
		r[*f] = Rect::from_min_max(b.min - Vec2::new(16.0, 34.0), b.max + Vec2::splat(16.0));
	}
	r
}

/// Everything the drawing of one picture shares.
pub struct Draw<'a> {
	pub plan: &'a Plan,
	pub rects: &'a [Rect],
	pub to: To,
	/// path of the datablock
	pub base: String,
	pub data: DataRef,
	pub style: Arc<Style>,
	pub notes: FxHashMap<String, Vec<(String, bool)>>,
	pub times: FxHashMap<String, f64>,
	/// what a link on its way wants: kind, looking for an output?, not this node
	pub drag: Option<(SocketKind, bool, u32)>,
	/// link that was picked up, by its place in the tree
	pub gone: Option<usize>,
	pub active: u32,
	pub hot: Option<Hit>,
	/// the outermost graph, and the names of the group nodes on the way from there
	pub look: (String, String),
}
impl Draw<'_> {
	pub fn socket_at(&self, i: usize, output: bool, y: f32) -> Pos2 {
		let r = self.rects[i];
		if self.plan.tree.nodes[i].kind == "reroute" {
			return self.to.p(r.center());
		}
		self.to.p(Pos2::new(if output { r.right() } else { r.left() }, r.top() + y))
	}
	/// Points of a link on the screen.
	pub fn wire(&self, w: &Wire, out: &mut Vec<Pos2>) {
		paint::wire(self.socket_at(w.a, true, w.ay), self.socket_at(w.b, false, w.by), self.to.view.zoom, out);
	}
	/// Does a link on its way fit here?
	fn takes(&self, node: u32, output: bool, k: SocketKind) -> bool {
		self.drag.is_none_or(|(kind, outputs, me)| outputs == output && node != me && if output { k.converts(kind) } else { kind.converts(k) })
	}
}

/// The style with all sizes multiplied, so that text stays sharp at every zoom.
pub fn scaled(s: &Style, z: f32) -> Arc<Style> {
	let mut s = s.clone();
	for f in s.text_styles.values_mut() {
		f.size = (f.size * z * 0.92 * 4.0).round().max(4.0) / 4.0;
	}
	let p = &mut s.spacing;
	p.item_spacing = Vec2::new(4.0, 2.0) * z;
	p.button_padding = Vec2::new(5.0, 1.0) * z;
	p.interact_size = Vec2::new(16.0, 18.0) * z;
	p.icon_width = 12.0 * z;
	p.icon_width_inner = 7.0 * z;
	p.icon_spacing = 4.0 * z;
	p.combo_width = 20.0 * z;
	let r = CornerRadius::same((4.0 * z).round().clamp(1.0, 12.0) as u8);
	let w = &mut s.visuals.widgets;
	for x in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
		x.corner_radius = r;
	}
	Arc::new(s)
}

pub fn background(p: &Painter, to: &To) {
	p.rect_filled(to.rect, 0.0, theme::WELL);
	let mut step = 20.0;
	while step * to.view.zoom < 14.0 {
		step *= 5.0;
	}
	let (a, b) = (to.back(to.rect.min), to.back(to.rect.max));
	let mut m = Mesh::default();
	let near = ((step * to.view.zoom - 14.0) / 40.0).clamp(0.25, 1.0);
	let (x0, y0) = ((a.x / step).ceil() as i32, (a.y / step).ceil() as i32);
	for i in x0..=(b.x / step) as i32 {
		for k in y0..=(b.y / step) as i32 {
			let big = i % 5 == 0 && k % 5 == 0;
			let q = to.p(Pos2::new(i as f32 * step, k as f32 * step));
			m.add_colored_rect(Rect::from_center_size(q, Vec2::splat(if big { 2.0 } else { 1.2 })), Color32::from_white_alpha(if big { 36 } else { (26.0 * near) as u8 }));
		}
	}
	p.add(m);
}
/// Frames, zones and links: everything behind the nodes.
pub fn behind(ui: &Ui, d: &Draw, hits: &mut Vec<(Hit, egui::Response)>, id: egui::Id) {
	let z = d.to.view.zoom;
	let p = ui.painter();
	for (f, _) in d.plan.frames.iter().rev() {
		let r = d.to.r(d.rects[*f]);
		if !r.intersects(d.to.rect) {
			continue;
		}
		let n = &d.plan.tree.nodes[*f];
		let edge = if n.selected { Stroke::new(1.5, if n.id == d.active { Color32::WHITE } else { theme::SELECT }) } else { Stroke::new(1.0, theme::BG) };
		p.rect(r, 6.0 * z, Color32::from_rgba_unmultiplied(70, 70, 74, 96), edge, StrokeKind::Middle);
		let head = Rect::from_min_size(r.min, Vec2::new(r.width(), 28.0 * z));
		if 14.0 * z > 5.0 {
			let t = if n.label.is_empty() { tr("Frame") } else { &n.label };
			p.with_clip_rect(r.intersect(d.to.rect)).text(head.center(), Align2::CENTER_CENTER, t, FontId::proportional(15.0 * z), theme::TEXT);
		}
		hits.push((Hit::Node(*f), ui.interact(head.intersect(d.to.rect), id.with((n.id, "frame")), Sense::click_and_drag())));
	}
	for zone in &d.plan.zones {
		let b: Vec<Rect> = zone.nodes.iter().map(|i| d.to.r(d.rects[*i])).collect();
		if !b.iter().fold(Rect::NOTHING, |a, b| a.union(*b)).intersects(d.to.rect.expand(40.0)) {
			continue;
		}
		let h = paint::hull(&b, 22.0 * z);
		if h.len() > 2 {
			p.add(Shape::convex_polygon(h, paint::fade(zone.color, 0.22), Stroke::new(1.5, paint::fade(zone.color, 0.8))));
		}
	}
	let mut m = Mesh::default();
	let mut pts = Vec::new();
	let near = d.to.rect.expand(6.0);
	let mut top: Vec<&Wire> = Vec::new();
	let mut draw = |w: &Wire, hot: bool| {
		let (a, b) = (d.socket_at(w.a, true, w.ay), d.socket_at(w.b, false, w.by));
		if !Rect::from_two_pos(a, b).expand(60.0 * z).intersects(near) {
			return;
		}
		paint::wire(a, b, z, &mut pts);
		let muted = d.plan.tree.nodes[w.a].mute || d.plan.tree.nodes[w.b].mute;
		let (mut x, mut y) = if w.good { (paint::kind(w.ka), paint::kind(w.kb)) } else { (theme::ERROR, theme::ERROR) };
		if hot {
			(x, y) = (crate::props::blend(x, Color32::WHITE, 0.45), crate::props::blend(y, Color32::WHITE, 0.45));
		}
		if muted {
			(x, y) = (paint::fade(x, 0.45), paint::fade(y, 0.45));
		}
		let width = if hot { 3.2 } else { 2.4 } * z.clamp(0.35, 1.4);
		paint::ribbon(&mut m, &pts, width + 2.0 * z.clamp(0.3, 1.0), Color32::from_black_alpha(150), Color32::BLACK);
		paint::ribbon(&mut m, &pts, width, x, y);
	};
	for w in d.plan.wires.iter().filter(|w| d.gone != Some(w.link)) {
		if d.plan.tree.nodes[w.a].selected || d.plan.tree.nodes[w.b].selected {
			top.push(w);
		} else {
			draw(w, false);
		}
	}
	top.into_iter().for_each(|w| draw(w, true));
	p.add(m);
}

/// One node with its sockets and fields.
pub fn node(cx: &mut Cx, ui: &mut Ui, d: &Draw, i: usize, hits: &mut Vec<(Hit, egui::Response)>, thumbs: &mut super::Thumbs, id: egui::Id) {
	let (n, b) = (&d.plan.tree.nodes[i], &d.plan.bodies[i]);
	let (z, r) = (d.to.view.zoom, d.to.r(d.rects[i]));
	if n.kind == "frame" || !r.expand(24.0 * z).intersects(d.to.rect) {
		return;
	}
	let me = id.with(n.id);
	let alpha = if n.mute { 0.5 } else { 1.0 };
	let line = if n.selected { Some(if n.id == d.active { Color32::WHITE } else { theme::SELECT }) } else { None };
	if n.kind == "reroute" {
		let k = b.sockets.outputs.first().map_or(SocketKind::Any, |s| s.kind);
		if let Some(c) = line {
			ui.painter().circle(r.center(), 7.5 * z, Color32::TRANSPARENT, Stroke::new(1.5, c));
		}
		paint::socket(ui.painter(), r.center(), k, false, 5.0 * z, if d.takes(n.id, false, k) || d.takes(n.id, true, k) { alpha } else { 0.3 }, d.hot == Some(Hit::Socket(i, true, 0)) || d.hot == Some(Hit::Socket(i, false, 0)));
		if !n.label.is_empty() && z > PLAIN {
			ui.painter().text(r.center_top() - Vec2::Y * 3.0 * z, Align2::CENTER_BOTTOM, &n.label, FontId::proportional(11.5 * z), theme::TEXT);
		}
		hits.push((Hit::Node(i), ui.interact(r.expand(5.0 * z).intersect(d.to.rect), me, Sense::click_and_drag())));
		if z > PLAIN {
			hits.push((Hit::Socket(i, true, 0), ui.interact(Rect::from_center_size(r.center(), Vec2::splat(9.0 * z)).intersect(d.to.rect), me.with("dot"), Sense::click_and_drag())));
		}
		return;
	}
	let round = 8.0 * z;
	let head = Rect::from_min_size(r.min, Vec2::new(r.width(), if n.collapsed { r.height() } else { HEADER * z }));
	let color = b.def.as_ref().map_or(Color32::from_rgb(110, 30, 30), |d| paint::category(&d.category));
	let color = crate::props::blend(color, theme::CARD, if n.mute { 0.85 } else { 0.42 });
	let p = ui.painter();
	if z > PLAIN {
		p.add(egui::Shadow { offset: [0, (3.0 * z) as i8], blur: (9.0 * z) as u8, spread: 0, color: Color32::from_black_alpha(90) }.as_shape(r, round));
	}
	let notes = d.notes.get(&n.name);
	let bad = b.fault.is_some() || notes.is_some_and(|l| l.iter().any(|x| x.1));
	p.rect_filled(r, round, paint::fade(theme::CARD, if n.mute { 0.75 } else { 0.97 }));
	let c = CornerRadius::from(round);
	p.rect_filled(head, if n.collapsed { c } else { CornerRadius { sw: 0, se: 0, ..c } }, color);
	let edge = line.map(|c| Stroke::new(1.6, c)).or(bad.then(|| Stroke::new(1.4, theme::ERROR))).unwrap_or(Stroke::new(1.0, theme::BG));
	p.rect_stroke(r, round, edge, StrokeKind::Outside);
	let body = ui.interact(r.intersect(d.to.rect), me, Sense::click_and_drag());
	let size = 12.0 * z;
	if size < 4.0 {
		hits.push((Hit::Node(i), body));
		return;
	}
	// ---- header
	let clip = head.intersect(d.to.rect);
	let q = ui.painter().with_clip_rect(clip);
	let mid = head.center().y;
	let text = if n.mute { theme::DIM } else { theme::TEXT };
	q.text(Pos2::new(head.left() + 9.0 * z, mid), Align2::CENTER_CENTER, if n.collapsed { icon::CARET_RIGHT } else { icon::CARET_DOWN }, FontId::proportional(10.5 * z), text);
	let mut right = head.right() - 5.0 * z;
	let marks = [(b.fault.is_some() || notes.is_some(), icon::WARNING, if bad { Color32::from_rgb(255, 120, 104) } else { theme::ACTIVE }), (n.mute, icon::EYE_CLOSED, theme::DIM), (n.kind == "group", icon::STACK, text)];
	for (_, i, c) in marks.iter().filter(|m| m.0) {
		q.text(Pos2::new(right, mid), Align2::RIGHT_CENTER, *i, FontId::proportional(size), *c);
		right -= 15.0 * z;
	}
	let name = ui.painter().with_clip_rect(Rect::from_min_max(clip.min, Pos2::new(right.min(clip.right()), clip.bottom())));
	name.text(Pos2::new(head.left() + 17.0 * z, mid), Align2::LEFT_CENTER, &b.title, FontId::proportional(size), text);
	let body = match (&b.fault, notes) {
		(None, None) => body,
		(f, l) => {
			let t: Vec<&str> = f.iter().map(String::as_str).chain(l.into_iter().flatten().map(|x| x.0.as_str())).collect();
			body.on_hover_text(t.join("\n"))
		}
	};
	hits.push((Hit::Node(i), body));
	if let Some(t) = d.times.get(&n.name) {
		ui.painter().text(r.left_top() - Vec2::Y * 3.0 * z, Align2::LEFT_BOTTOM, clock(*t), FontId::proportional(10.5 * z), theme::DIM);
	}
	if z > PLAIN {
		hits.push((Hit::Fold(i), ui.interact(Rect::from_min_size(head.min, Vec2::new(17.0 * z, HEADER * z)).intersect(d.to.rect), me.with("fold"), Sense::click())));
	}
	// ---- rows
	if z > PLAIN && !n.collapsed {
		if n.mute {
			pass(ui.painter(), d, i);
		}
		let live = z >= LIVE;
		for (k, row) in b.rows.iter().enumerate() {
			let at = Rect::from_min_size(Pos2::new(r.left() + 9.0 * z, r.top() + row.y * z), Vec2::new(r.width() - 18.0 * z, row.h * z - 2.0 * z));
			if at.intersects(d.to.rect) {
				field::row(cx, ui, d, i, k, *row, at, live, thumbs, me);
			}
		}
	}
	// ---- sockets on top, half outside
	if z > 0.2 {
		for row in &b.rows {
			let (out, k, s) = match row.what {
				What::Output(k) => (true, k, &b.sockets.outputs[k]),
				What::Input(k) => (false, k, &b.sockets.inputs[k]),
				What::MoreInput | What::MoreOutput => {
					let out = row.what == What::MoreOutput;
					let c = d.socket_at(i, out, middle(row));
					let hot = d.hot == Some(Hit::More(i, out));
					ui.painter().circle(c, 4.2 * z, theme::CARD, Stroke::new(1.3, if hot { Color32::WHITE } else { theme::DIM }));
					if z > PLAIN {
						hits.push((Hit::More(i, out), ui.interact(Rect::from_center_size(c, Vec2::splat(15.0 * z)).intersect(d.to.rect), me.with(("more", out)), Sense::click_and_drag())));
					}
					continue;
				}
				_ => continue,
			};
			let c = d.socket_at(i, out, middle(row));
			let usable = d.takes(n.id, out, s.kind) && graph::visible(n, &s.show_if);
			paint::socket(ui.painter(), c, s.kind, s.many, 4.6 * z, alpha * if usable { 1.0 } else { 0.28 }, d.hot == Some(Hit::Socket(i, out, k)));
			if z > PLAIN {
				let w = Vec2::new(15.0, if n.collapsed { TIGHT } else { 17.0 }) * z;
				let resp = ui.interact(Rect::from_center_size(c, w).intersect(d.to.rect), me.with((out, &s.name)), Sense::click_and_drag());
				let resp = if resp.hovered() { resp.on_hover_text(about(s)) } else { resp };
				hits.push((Hit::Socket(i, out, k), resp));
			}
		}
	}
}
fn about(s: &SocketDef) -> String {
	let mut t = format!("{} ({})", i18n::node(&s.label), i18n::node(&crate::props::nice(s.kind.name())));
	if !s.desc.is_empty() {
		t = format!("{t}\n{}", tr(&s.desc));
	}
	t
}
pub fn clock(s: f64) -> String {
	if s >= 1.0 { format!("{s:.2} s") } else if s >= 0.0001 { format!("{:.1} ms", s * 1000.0) } else { "< 0.1 ms".into() }
}
/// What a muted node hands on, drawn through it.
fn pass(p: &Painter, d: &Draw, i: usize) {
	let b = &d.plan.bodies[i];
	let n = d.plan.tree.nodes[i].id;
	let mut m = Mesh::default();
	let mut pts = Vec::new();
	for (k, o) in b.sockets.outputs.iter().enumerate() {
		let from = b.sockets.inputs.iter().position(|x| x.kind == o.kind && d.plan.linked(n, false, &x.name)).or_else(|| b.sockets.inputs.iter().position(|x| x.kind == o.kind));
		if let (Some(a), Some(c)) = (from.and_then(|f| b.socket(false, f)), b.socket(true, k)) {
			paint::wire(d.socket_at(i, false, a), d.socket_at(i, true, c), d.to.view.zoom, &mut pts);
			let c = paint::fade(Color32::from_rgb(210, 80, 70), 0.8);
			paint::ribbon(&mut m, &pts, 2.0 * d.to.view.zoom, c, c);
		}
	}
	p.add(m);
}
/// Kind of thing a socket or setting holds, when it is a thing of the project.
pub fn holds(k: SocketKind) -> Option<DataKind> {
	Some(match k {
		SocketKind::Object => DataKind::Object,
		SocketKind::Collection => DataKind::Collection,
		SocketKind::Material => DataKind::Material,
		SocketKind::Image => DataKind::Image,
		SocketKind::Font => DataKind::Font,
		SocketKind::Sound => DataKind::Sound,
		_ => return None,
	})
}
/// How an input is edited: things are chosen from the project, words from their menu.
pub fn info_of(doc: &Document, t: &NodeTree, n: &Node, s: &SocketDef) -> PropInfo {
	let mut i = s.info();
	if let Some(k) = holds(s.kind) {
		i.kind = PropKind::Ref(k);
	} else if s.kind == SocketKind::Menu {
		i.kind = words(graph::menu(doc, t, n, &s.name));
	}
	i
}
/// A menu of these, or free text when nobody says what there is.
pub fn words(l: Vec<String>) -> PropKind {
	if l.is_empty() { PropKind::Str } else { PropKind::Enum(l.into_iter().map(|w| (w.clone(), crate::props::nice(&w))).collect()) }
}
/// Where the value of an input is kept.
pub fn part(n: &Node, s: &SocketDef) -> &'static str {
	if n.exposed.contains(&s.name) { "params" } else { "inputs" }
}
/// Path of a node's value below its datablock.
pub fn path(d: &Draw, n: &Node, part: &str, name: &str) -> String {
	path_in(&d.base, d.data, n, part, name)
}
pub fn path_in(base: &str, data: DataRef, n: &Node, part: &str, name: &str) -> String {
	let root = if data.kind == DataKind::Scene { "compositor" } else { "nodes" };
	format!("{base}/{root}/{}/{part}/{}", seg(&n.name), seg(name))
}
/// Does the group a node calls show pictures of itself? Name for the tooltip of the group field.
pub fn group_name(doc: &Document, n: &Node) -> String {
	doc.node_groups.get(n.group).map(|g: &NodeGroup| g.name.clone()).unwrap_or_default()
}
/// Present value of a socket or setting.
pub fn value(n: &Node, name: &str, socket: Option<&SocketDef>, d: Option<&Def>) -> Value {
	match socket {
		Some(s) => n.inputs.get(name).filter(|v| **v != Value::None).cloned().unwrap_or_else(|| s.default.clone()),
		None => n.params.get(name).cloned().or_else(|| d?.prop(name).map(|p| p.default.clone())).unwrap_or_default(),
	}
}
