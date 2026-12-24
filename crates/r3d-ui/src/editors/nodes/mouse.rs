//! What the mouse does on the canvas. A drag only shows what will happen; one command does it when the button goes up.
use super::canvas::{Draw, Plan, To};
use super::search::{Purpose, Search};
use super::{NodeEditor, paint};
use crate::cx::Cx;
use crate::i18n::tr;
use crate::theme;
use egui::{Color32, CursorIcon, Key, Modifiers, PointerButton, Pos2, Rect, Response, Shape, Stroke, StrokeKind, Ui, Vec2};
use r3d_core::defs::SocketKind;
use r3d_core::{Document, Link, Mode};
use rustc_hash::FxHashMap;
use serde_json::{Value as Json, json};

/// Things under the pointer; numbers are places in the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
	Empty,
	Node(usize),
	/// the arrow in the header
	Fold(usize),
	/// node, output?, place among its sockets
	Socket(usize, bool, usize),
	/// the empty socket at the end
	More(usize, bool),
}

/// A command that already ran and runs again with its final place.
pub struct First {
	pub id: &'static str,
	pub params: Json,
	/// parameter that holds the place
	pub place: &'static str,
	pub base: [f32; 2],
	pub steps: usize,
	pub before: (Document, Mode),
	/// taking the move back takes the nodes away too
	pub undo: bool,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum How {
	Grab,
	Turn,
	Spread,
}
pub struct Move {
	pub ids: Vec<u32>,
	pub how: How,
	/// canvas point where it began; empty until the pointer is seen
	pub from: Option<Pos2>,
	pub now: Pos2,
	/// 1 = across only, 2 = up and down only
	pub axis: u8,
	pub typed: String,
	pub first: Option<Box<First>>,
	/// ends when the button goes up
	pub held: bool,
}
pub struct Wiring {
	pub node: u32,
	pub socket: String,
	pub output: bool,
	pub kind: SocketKind,
	/// the link that was picked up
	pub old: Option<Link>,
}
#[derive(Default)]
pub enum Act {
	#[default]
	Idle,
	Move(Move),
	Box { from: Option<Pos2>, mode: &'static str },
	Lasso { line: Vec<Pos2>, mode: &'static str },
	Circle { r: f32, on: Vec<u32>, mode: &'static str },
	Cut(Vec<Pos2>),
	Bend(Vec<Pos2>),
	Lazy { from: u32, line: Vec<Pos2> },
	Wire(Wiring),
	Size { node: u32, left: bool, from: f32, width: f32, x: f32 },
}
impl Act {
	/// Goes on without a button held down?
	pub fn modal(&self) -> bool {
		matches!(self, Act::Move(m) if !m.held) || matches!(self, Act::Box { from: None, .. } | Act::Circle { .. })
	}
	pub fn idle(&self) -> bool {
		matches!(self, Act::Idle)
	}
}

/// How far every node is from its place while a move goes on.
pub fn shifts(p: &Plan, a: &Act) -> FxHashMap<u32, Vec2> {
	let sizes = |i: u32| p.at.get(&i).map_or(Vec2::ZERO, |i| p.bodies[*i].size);
	let mut out = FxHashMap::default();
	match a {
		Act::Move(m) => {
			let Some(from) = m.from else { return out };
			let by = m.offset();
			match m.how {
				How::Grab => p.with_inner(&m.ids).into_iter().for_each(|i| { out.insert(i, by); }),
				_ => {
					let mid = |i: u32| p.tree.node(i).map(|n| Pos2::new(n.location.x, -n.location.y) + sizes(i) * 0.5);
					let l: Vec<(u32, Pos2)> = m.ids.iter().filter(|i| p.tree.node(**i).is_some_and(|n| n.kind != "frame")).filter_map(|i| Some((*i, mid(*i)?))).collect();
					if l.is_empty() {
						return out;
					}
					let c = mean(l.iter().map(|x| x.1));
					let (angle, k) = m.turn(from, c);
					for (i, q) in l {
						let d = q - c;
						let e = if m.how == How::Turn { egui::emath::Rot2::from_angle(angle) * d } else { d * k };
						out.insert(i, e - d);
					}
				}
			}
		}
		Act::Size { node, left: true, from, width, x } => {
			let w = (width - (x - from)).max(60.0);
			out.insert(*node, Vec2::new(width - w, 0.0));
		}
		_ => {}
	}
	out
}
impl Move {
	fn number(&self) -> Option<f32> {
		self.typed.parse().ok()
	}
	/// The way so far, in canvas units.
	pub fn offset(&self) -> Vec2 {
		if let Some(n) = self.number() {
			return if self.axis == 2 { Vec2::new(0.0, -n) } else { Vec2::new(n, 0.0) };
		}
		let d = self.from.map_or(Vec2::ZERO, |f| self.now - f);
		match self.axis {
			1 => Vec2::new(d.x, 0.0),
			2 => Vec2::new(0.0, d.y),
			_ => d,
		}
	}
	/// Angle on the screen and distances for turning and spreading round a point.
	pub fn turn(&self, from: Pos2, c: Pos2) -> (f32, Vec2) {
		let (a, b) = (from - c, self.now - c);
		let mut angle = (b.angle() - a.angle() + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
		let mut k = b.length() / a.length().max(1.0);
		if let Some(n) = self.number() {
			(angle, k) = (-n.to_radians(), n);
		}
		(angle, match self.axis {
			1 => Vec2::new(k, 1.0),
			2 => Vec2::new(1.0, k),
			_ => Vec2::splat(k),
		})
	}
}
fn mode(m: Modifiers, plain: &'static str) -> &'static str {
	if m.shift { "add" } else if m.command { "remove" } else { plain }
}

impl NodeEditor {
	/// Let go of whatever is going on and leave things as they were.
	pub(super) fn cancel(&mut self, cx: &mut Cx) {
		if let Act::Move(Move { first: Some(f), .. }) = std::mem::take(&mut self.act)
			&& f.undo
		{
			cx.s.rewind(f.steps, f.before);
			cx.last = None;
		}
		self.swallow = true;
	}
	/// Run a command and take what it made along with the pointer.
	pub(super) fn carry(&mut self, cx: &mut Cx, id: &'static str, params: Json, place: &'static str, undo: bool) -> bool {
		cx.commit();
		let (steps, before) = (cx.s.history().0.len(), cx.s.snapshot());
		if cx.run(id, params.clone()).is_none() {
			return false;
		}
		let base = [0, 1].map(|i| params[place][i].as_f64().unwrap_or(0.0) as f32);
		self.act = Act::Move(Move { ids: Vec::new(), how: How::Grab, from: None, now: self.mouse, axis: 0, typed: String::new(), first: Some(Box::new(First { id, params, place, base, steps, before, undo })), held: false });
		true
	}
	pub(super) fn grab(&mut self, how: How, ids: Vec<u32>) {
		if !ids.is_empty() {
			self.act = Act::Move(Move { ids, how, from: None, now: self.mouse, axis: 0, typed: String::new(), first: None, held: false });
		}
	}

	/// Mouse work that begins now, or goes on.
	pub(super) fn work(&mut self, cx: &mut Cx, ui: &Ui, d: &Draw, hits: &[(Hit, Response)], over: bool) {
		let ctx = ui.ctx().clone();
		let (mods, at, origin) = ctx.input(|i| (i.modifiers, i.pointer.latest_pos(), i.pointer.press_origin()));
		let down = |b: PointerButton| ctx.input(|i| i.pointer.button_down(b));
		let pressed = |b: PointerButton| ctx.input(|i| i.pointer.button_pressed(b));
		let now = at.map(|p| d.to.back(p)).unwrap_or(self.mouse);
		if self.swallow {
			// the press that ended the last work does nothing more
			if !ctx.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
				self.swallow = false;
			}
			return;
		}
		if !self.act.idle() {
			return self.go_on(cx, ui, d, hits, now, mods);
		}
		// ---- right button with a key: over nodes and fields alike
		if over && pressed(PointerButton::Secondary) && (mods.command || mods.shift || mods.alt) {
			self.right = at.map(|p| (p, mods));
		}
		if let Some((p, m)) = self.right {
			if !down(PointerButton::Secondary) {
				self.right = None;
			} else if at.is_some_and(|q| q.distance(p) > 5.0) {
				self.right = None;
				let q = d.to.back(p);
				self.act = if m.alt {
					match node_at(d, q) {
						Some(i) => Act::Lazy { from: d.plan.tree.nodes[i].id, line: vec![q] },
						None => return,
					}
				} else if m.shift {
					Act::Bend(vec![q])
				} else {
					Act::Cut(vec![q])
				};
			}
			return;
		}
		// ---- left button
		for (h, r) in hits {
			if r.double_clicked() && !mods.any() {
				if let Hit::Node(i) = h {
					let n = &d.plan.tree.nodes[*i];
					if n.kind == "group" && cx.s.doc.node_groups.get(n.group).is_some() {
						self.enter(n.id);
					} else {
						self.ask_name(n);
					}
				}
				return;
			}
			if r.clicked() {
				return self.click(cx, d, *h, mods);
			}
			if r.drag_started_by(PointerButton::Primary) {
				let from = origin.map(|p| d.to.back(p)).unwrap_or(now);
				return self.begin(cx, d, *h, from, now, mods);
			}
		}
		// ---- what the pointer could do here
		if let Some((Hit::Node(i), _)) = hits.iter().rev().find(|h| h.1.hovered()) {
			let r = d.rects[*i];
			let n = &d.plan.tree.nodes[*i];
			if n.kind != "reroute" && (n.kind != "frame") && ((now.x - r.left()).abs() < 5.0 / d.to.view.zoom || (now.x - r.right()).abs() < 5.0 / d.to.view.zoom) {
				ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
			}
		}
	}
	fn click(&mut self, cx: &mut Cx, d: &Draw, h: Hit, m: Modifiers) {
		let i = match h {
			Hit::Empty | Hit::More(..) => {
				if !m.any() && !d.plan.selected().is_empty() {
					cx.run("node.select_all", json!({ "tree": d.base, "action": "deselect" }));
				}
				return;
			}
			Hit::Fold(i) => {
				cx.run("node.collapse", json!({ "tree": d.base, "nodes": [d.plan.tree.nodes[i].name] }));
				return;
			}
			Hit::Node(i) => i,
			Hit::Socket(i, output, k) => {
				if output && m.command && m.shift {
					cx.run("node.preview", json!({ "tree": d.look.0, "node": format!("{}{}", d.look.1, d.plan.tree.nodes[i].name), "output": d.plan.bodies[i].sockets.outputs[k].name }));
					return;
				}
				i
			}
		};
		let n = &d.plan.tree.nodes[i];
		self.active = n.id;
		if m.command && m.shift {
			cx.run("node.preview", json!({ "tree": d.look.0, "node": format!("{}{}", d.look.1, n.name) }));
			return;
		}
		if !m.shift && n.selected && d.plan.selected().len() == 1 {
			return;
		}
		cx.run("node.select", json!({ "tree": d.base, "nodes": [n.name], "mode": if m.shift { "toggle" } else { "set" } }));
	}
	fn begin(&mut self, cx: &mut Cx, d: &Draw, h: Hit, from: Pos2, now: Pos2, m: Modifiers) {
		if m.command && m.alt {
			self.act = Act::Lasso { line: vec![from, now], mode: if m.shift { "remove" } else { "add" } };
			return;
		}
		match h {
			Hit::Empty => self.act = Act::Box { from: Some(from), mode: mode(m, "set") },
			Hit::Node(i) | Hit::Fold(i) => {
				let n = &d.plan.tree.nodes[i];
				let r = d.rects[i];
				let edge = 5.0 / d.to.view.zoom;
				if !matches!(n.kind.as_str(), "reroute" | "frame") && ((from.x - r.left()).abs() < edge || (from.x - r.right()).abs() < edge) {
					self.act = Act::Size { node: n.id, left: (from.x - r.left()).abs() < edge, from: from.x, width: n.width, x: now.x };
					return;
				}
				self.active = n.id;
				if !n.selected {
					cx.run("node.select", json!({ "tree": d.base, "nodes": [n.name], "mode": if m.shift { "add" } else { "set" } }));
				}
				let mut ids = if n.selected || m.shift { d.plan.selected() } else { Vec::new() };
				if !ids.contains(&n.id) {
					ids.push(n.id);
				}
				self.act = Act::Move(Move { ids, how: How::Grab, from: Some(from), now, axis: 0, typed: String::new(), first: None, held: true });
			}
			Hit::Socket(i, output, k) => {
				let (n, s) = (&d.plan.tree.nodes[i], &d.plan.bodies[i].sockets);
				let s = if output { &s.outputs[k] } else { &s.inputs[k] };
				let mut w = Wiring { node: n.id, socket: s.name.clone(), output, kind: s.kind, old: None };
				// a link that is there comes off the input
				let last = d.plan.tree.links.iter().rev().find(|l| !output && l.to == n.id && l.to_socket == s.name).cloned();
				if let Some(l) = last
					&& let Some(a) = d.plan.at.get(&l.from)
				{
					let kind = d.plan.bodies[*a].sockets.outputs.iter().find(|o| o.name == l.from_socket).map_or(SocketKind::Any, |o| o.kind);
					w = Wiring { node: l.from, socket: l.from_socket.clone(), output: true, kind, old: Some(l) };
				}
				self.act = Act::Wire(w);
			}
			Hit::More(..) => {}
		}
	}

	fn go_on(&mut self, cx: &mut Cx, ui: &Ui, d: &Draw, hits: &[(Hit, Response)], now: Pos2, m: Modifiers) {
		let ctx = ui.ctx().clone();
		ctx.request_repaint();
		let left_down = ctx.input(|i| i.pointer.primary_down());
		let left_press = ctx.input(|i| i.pointer.primary_pressed());
		let right_down = ctx.input(|i| i.pointer.secondary_down());
		let right_press = ctx.input(|i| i.pointer.secondary_pressed());
		if ctx.input(|i| i.key_pressed(Key::Escape)) || (right_press && !matches!(self.act, Act::Cut(_) | Act::Bend(_) | Act::Lazy { .. })) {
			cx.presses.clear();
			if let Act::Circle { on, mode, .. } = &self.act {
				let (on, mode) = (on.clone(), *mode);
				self.act = Act::Idle;
				self.swallow = true;
				self.choose(cx, d, on, mode);
				return;
			}
			return self.cancel(cx);
		}
		let p = ui.painter().with_clip_rect(d.to.rect);
		let white = Stroke::new(1.2, Color32::from_white_alpha(220));
		let near = d.to.rect.expand(-1.0);
		if let Act::Wire(_) = self.act {
			let target = self.target(d, hits, now);
			self.wire_line(ui, d, now, target);
			if !left_down && let Act::Wire(w) = std::mem::take(&mut self.act) {
				self.swallow = true;
				self.plug(cx, d, w, target, now);
			}
			return;
		}
		match &mut self.act {
			Act::Idle => {}
			Act::Move(mv) => {
				mv.now = now;
				if mv.ids.is_empty() {
					mv.ids = d.plan.selected();
				}
				if mv.from.is_none() {
					mv.from = Some(now);
				}
				let keys: Vec<_> = std::mem::take(&mut cx.presses);
				let mut done = false;
				for k in keys {
					match k.key {
						Key::X => mv.axis = if mv.axis == 1 { 0 } else { 1 },
						Key::Y => mv.axis = if mv.axis == 2 { 0 } else { 2 },
						Key::Enter | Key::Space => done = true,
						Key::Backspace => drop(mv.typed.pop()),
						Key::Minus => mv.typed = mv.typed.strip_prefix('-').map(String::from).unwrap_or_else(|| format!("-{}", mv.typed)),
						Key::Period => mv.typed.push('.'),
						k if k.name().len() == 1 && k.name().as_bytes()[0].is_ascii_digit() => mv.typed.push_str(k.name()),
						_ => {}
					}
				}
				let o = mv.offset();
				let what = match mv.how {
					How::Grab => format!("X {:.0}   Y {:.0}", o.x, -o.y),
					How::Turn => tr("Rotate").to_string(),
					How::Spread => tr("Scale").to_string(),
				};
				cx.hint = format!("{what} {}   {}", mv.typed, tr("Left or Enter: done   Right or Esc: back   X Y: one direction"));
				ctx.set_cursor_icon(CursorIcon::Grabbing);
				// a node on its way over a link shows where it would go in
				let on = landing(d, mv);
				if let Some(w) = on {
					let mut pts = Vec::new();
					d.wire(&d.plan.wires[w], &mut pts);
					p.add(Shape::line(pts, Stroke::new(3.0, Color32::WHITE)));
				}
				if if mv.held { !left_down } else { left_press } {
					done = true;
				}
				if done {
					self.land(cx, d, on);
				}
			}
			Act::Box { from, mode: how } => {
				cx.hint = tr("Drag: select   Shift: add   Ctrl: take away   Esc: back").into();
				let Some(a) = *from else {
					let q = d.to.p(now);
					p.hline(near.x_range(), q.y, Stroke::new(1.0, Color32::from_white_alpha(110)));
					p.vline(q.x, near.y_range(), Stroke::new(1.0, Color32::from_white_alpha(110)));
					if left_press {
						*from = Some(now);
						*how = mode(m, "set");
					}
					return;
				};
				let r = Rect::from_two_pos(a, now);
				p.rect(d.to.r(r), 0.0, Color32::from_white_alpha(14), white, StrokeKind::Middle);
				if !left_down {
					let how = if m.any() { mode(m, how) } else { how };
					let l = d.plan.tree.nodes.iter().enumerate().filter(|(i, n)| if n.kind == "frame" { r.contains_rect(d.rects[*i]) } else { r.intersects(d.rects[*i]) }).map(|(_, n)| n.id).collect();
					self.stop();
					self.choose(cx, d, l, how);
				}
			}
			Act::Lasso { line, mode } => {
				trail(line, now);
				let pts: Vec<Pos2> = line.iter().map(|q| d.to.p(*q)).collect();
				p.add(Shape::closed_line(pts, white));
				if !left_down {
					let (line, mode) = (std::mem::take(line), *mode);
					let l = d.plan.tree.nodes.iter().enumerate().filter(|(i, n)| n.kind != "frame" && paint::inside(d.rects[*i].center(), &line)).map(|(_, n)| n.id).collect();
					self.stop();
					self.choose(cx, d, l, mode);
				}
			}
			Act::Circle { r, on, mode } => {
				cx.hint = tr("Left: select   Shift: take away   Wheel: size   Right or Esc: done").into();
				let turn: f32 = ctx.input(|i| i.events.iter().filter_map(|e| if let egui::Event::MouseWheel { delta, .. } = e { Some(delta.y.signum()) } else { None }).sum());
				*r = (*r * 1.15f32.powf(turn)).clamp(6.0, 600.0);
				p.circle_stroke(d.to.p(now), *r, white);
				if left_down {
					if left_press {
						*mode = if m.shift { "remove" } else { "add" };
					}
					let q = d.to.p(now);
					for (i, n) in d.plan.tree.nodes.iter().enumerate().filter(|n| n.1.kind != "frame") {
						if d.to.r(d.rects[i]).distance_to_pos(q) < *r && !on.contains(&n.id) {
							on.push(n.id);
						}
					}
				} else if !on.is_empty() {
					let (l, mode) = (std::mem::take(on), *mode);
					self.choose(cx, d, l, mode);
				}
				if cx.press("Enter") {
					self.stop();
				}
				cx.presses.clear();
			}
			Act::Cut(line) | Act::Bend(line) => {
				trail(line, now);
				let pts: Vec<Pos2> = line.iter().map(|q| d.to.p(*q)).collect();
				p.add(Shape::line(pts.clone(), Stroke::new(1.6, theme::ERROR)));
				if !right_down {
					let bend = matches!(self.act, Act::Bend(_));
					self.stop();
					let mut hit = Vec::new();
					let mut wire = Vec::new();
					for w in &d.plan.wires {
						d.wire(w, &mut wire);
						if let Some(q) = paint::crossing(&pts, &wire) {
							hit.push((link_text(d.plan, &d.plan.tree.links[w.link]), d.to.back(q)));
						}
					}
					if hit.is_empty() {
						return;
					}
					let l: Vec<&String> = hit.iter().map(|h| &h.0).collect();
					if bend {
						let c = mean(hit.iter().map(|h| h.1));
						cx.run("node.reroute", json!({ "tree": d.base, "links": l, "at": [c.x, -c.y] }));
					} else {
						cx.run("node.unlink", json!({ "tree": d.base, "links": l }));
					}
				}
			}
			Act::Lazy { from, line } => {
				trail(line, now);
				let from = *from;
				let to = node_at(d, now).map(|i| d.plan.tree.nodes[i].id).filter(|i| *i != from);
				p.add(Shape::line(vec![d.to.p(line[0]), d.to.p(now)], Stroke::new(1.6, if to.is_some() { theme::ACTIVE } else { theme::DIM })));
				if !right_down {
					self.stop();
					if let Some(to) = to {
						let l = d.plan.names(&[from, to]);
						cx.run("node.link", json!({ "tree": d.base, "from": l[0], "to": l[1] }));
					}
				}
			}
			Act::Size { node, left, from, width, x } => {
				*x = now.x;
				ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
				if !left_down {
					let by = if *left { *from - *x } else { *x - *from };
					let (id, w, left) = (*node, (*width + by).clamp(60.0, 1600.0).round(), *left);
					let was = *width;
					self.stop();
					let Some(n) = d.plan.tree.node(id) else { return };
					let p = super::canvas::path(d, n, "width", "");
					let set = json!({ "id": "prop.set", "params": { "path": p.trim_end_matches('/'), "value": w } });
					let mv = json!({ "id": "node.move", "params": { "tree": d.base, "nodes": [n.name], "offset": [was - w, 0.0] } });
					if w != was {
						cx.batch(tr("Resize"), if left { vec![set, mv] } else { vec![set] });
					}
				}
			}
			Act::Wire(_) => {}
		}
	}
	fn stop(&mut self) {
		self.act = Act::Idle;
		self.swallow = true;
	}
	fn choose(&mut self, cx: &mut Cx, d: &Draw, ids: Vec<u32>, mode: &str) {
		let old = d.plan.selected();
		let same = match mode {
			"set" => old.len() == ids.len() && old.iter().all(|i| ids.contains(i)),
			"add" => ids.iter().all(|i| old.contains(i)),
			_ => !ids.iter().any(|i| old.contains(i)),
		};
		if same {
			return;
		}
		if mode != "remove"
			&& let Some(i) = ids.last()
		{
			self.active = *i;
		}
		cx.run("node.select", json!({ "tree": d.base, "nodes": d.plan.names(&ids), "mode": mode }));
	}
	/// The nodes have arrived.
	fn land(&mut self, cx: &mut Cx, d: &Draw, on: Option<usize>) {
		let Act::Move(m) = std::mem::take(&mut self.act) else { return };
		self.swallow = true;
		let o = m.offset();
		let names = d.plan.names(&m.ids);
		if m.how != How::Grab {
			let c = middle(d, &m.ids);
			let (angle, k) = m.turn(m.from.unwrap_or(m.now), c);
			if m.how == How::Turn {
				cx.run("node.rotate", json!({ "tree": d.base, "nodes": names, "angle": -angle }));
			} else {
				cx.run("node.scale", json!({ "tree": d.base, "nodes": names, "scale": [k.x, k.y] }));
			}
			return;
		}
		// into the link below, or into the frame below
		let mut then = Vec::new();
		if let (Some(w), [name]) = (on, names.as_slice()) {
			let l = &d.plan.tree.links[d.plan.wires[w].link];
			then.push(json!({ "id": "node.insert", "params": { "tree": d.base, "node": name, "to": end(d.plan, l.to, &l.to_socket) } }));
		}
		let free = m.ids.iter().all(|i| d.plan.tree.node(*i).is_some_and(|n| n.frame == 0));
		let frame = d.plan.tree.nodes.iter().enumerate().rev().find(|(i, n)| n.kind == "frame" && !m.ids.contains(&n.id) && d.rects[*i].contains(m.now));
		if let Some((_, f)) = frame.filter(|_| free && o != Vec2::ZERO) {
			then.push(json!({ "id": "node.frame", "params": { "tree": d.base, "nodes": names, "frame": f.name } }));
		}
		let step = [o.x.round(), -o.y.round()];
		let head = match m.first {
			Some(f) => {
				if o == Vec2::ZERO && then.is_empty() {
					return;
				}
				cx.s.rewind(f.steps, f.before);
				let mut p = f.params;
				p[f.place] = json!([f.base[0] + step[0], f.base[1] + step[1]]);
				json!({ "id": f.id, "params": p })
			}
			None if o == Vec2::ZERO => return,
			None => json!({ "id": "node.move", "params": { "tree": d.base, "nodes": names, "offset": step } }),
		};
		if then.is_empty() {
			cx.run(head["id"].as_str().unwrap_or(""), head["params"].clone());
		} else {
			then.insert(0, head);
			cx.batch(tr("Move"), then);
		}
	}

	// ---- links
	/// Socket or node a link on its way would go into.
	fn target(&self, d: &Draw, hits: &[(Hit, Response)], now: Pos2) -> Option<Hit> {
		let Act::Wire(w) = &self.act else { return None };
		let at = d.to.p(now);
		let mut best: Option<(f32, Hit)> = None;
		for (h, _) in hits {
			let (i, y) = match h {
				Hit::Socket(i, out, k) if *out != w.output || d.plan.tree.nodes[*i].kind == "reroute" => {
					let b = &d.plan.bodies[*i];
					let reroute = d.plan.tree.nodes[*i].kind == "reroute";
					let s = if reroute { b.sockets.inputs.first() } else if *out { b.sockets.outputs.get(*k) } else { b.sockets.inputs.get(*k) };
					let Some(s) = s else { continue };
					let fits = reroute || if *out { s.kind.converts(w.kind) } else { w.kind.converts(s.kind) };
					if !fits || d.plan.tree.nodes[*i].id == w.node {
						continue;
					}
					(*i, if reroute { 8.0 } else { b.socket(*out, *k).unwrap_or(0.0) })
				}
				Hit::More(i, out) if *out != w.output => {
					let Some(r) = d.plan.bodies[*i].rows.iter().find(|r| matches!(r.what, r3d_nodes::graph::What::MoreInput | r3d_nodes::graph::What::MoreOutput)) else { continue };
					(*i, super::canvas::middle(r))
				}
				_ => continue,
			};
			let out = matches!(h, Hit::Socket(_, true, _) | Hit::More(_, true));
			let q = d.socket_at(i, out, y).distance(at);
			if q < (16.0 * d.to.view.zoom).max(9.0) && best.is_none_or(|b| q < b.0) {
				best = Some((q, *h));
			}
		}
		best.map(|b| b.1).or_else(|| node_at(d, now).filter(|i| d.plan.tree.nodes[*i].id != w.node).map(Hit::Node))
	}
	fn wire_line(&self, ui: &Ui, d: &Draw, now: Pos2, target: Option<Hit>) {
		let Act::Wire(w) = &self.act else { return };
		let Some(&i) = d.plan.at.get(&w.node) else { return };
		let b = &d.plan.bodies[i];
		let list = if w.output { &b.sockets.outputs } else { &b.sockets.inputs };
		let y = list.iter().position(|s| s.name == w.socket).and_then(|k| b.socket(w.output, k)).unwrap_or(11.0);
		let a = d.socket_at(i, w.output, y);
		let mut to = d.to.p(now);
		if let Some(Hit::Socket(i, out, k)) = target
			&& let Some(y) = d.plan.bodies[i].socket(out, k)
		{
			to = d.socket_at(i, out, y);
		}
		let mut pts = Vec::new();
		let (p, q) = if w.output { (a, to) } else { (to, a) };
		paint::wire(p, q, d.to.view.zoom, &mut pts);
		let mut m = egui::Mesh::default();
		let c = paint::kind(w.kind);
		paint::ribbon(&mut m, &pts, 3.2 * d.to.view.zoom.clamp(0.4, 1.5), c, c);
		ui.painter().with_clip_rect(d.to.rect).add(m);
	}
	fn plug(&mut self, cx: &mut Cx, d: &Draw, w: Wiring, target: Option<Hit>, now: Pos2) {
		let me = end(d.plan, w.node, &w.socket);
		let cut = w.old.as_ref().map(|l| json!({ "id": "node.unlink", "params": { "tree": d.base, "links": [link_text(d.plan, l)] } }));
		let link = |a: String, b: String| json!({ "id": "node.link", "params": { "tree": d.base, "from": a, "to": b } });
		let add = match target {
			None => {
				if let Some(c) = cut {
					cx.run("node.unlink", c["params"].clone());
				} else {
					self.search = Some(Search::new(cx, d, Purpose::Join { at: me, kind: w.kind, output: w.output }, now));
				}
				return;
			}
			Some(Hit::Socket(i, out, k)) => {
				let n = &d.plan.tree.nodes[i];
				let s = &d.plan.bodies[i].sockets;
				if n.kind == "reroute" {
					let r = end(d.plan, n.id, if w.output { "Input" } else { "Output" });
					if w.output { link(me, r) } else { link(r, me) }
				} else {
					let other = end(d.plan, n.id, if out { &s.outputs[k].name } else { &s.inputs[k].name });
					if w.old.as_ref().is_some_and(|l| l.to == n.id && l.to_socket == s.inputs[k].name) {
						return;
					}
					if w.output { link(me, other) } else { link(other, me) }
				}
			}
			Some(Hit::More(i, out)) => {
				let n = &d.plan.tree.nodes[i];
				if n.kind.starts_with("group_") {
					json!({ "id": "node.socket_add", "params": { "tree": d.base, "output": !out, "from": me } })
				} else {
					json!({ "id": "node.item_add", "params": { "tree": d.base, "node": n.name, "from": me } })
				}
			}
			Some(Hit::Node(i) | Hit::Fold(i)) => {
				let n = d.plan.tree.nodes[i].name.clone();
				if d.plan.tree.nodes[i].kind == "frame" {
					self.search = Some(Search::new(cx, d, Purpose::Join { at: me, kind: w.kind, output: w.output }, now));
					return;
				}
				if w.output { link(me, n) } else { link(n, me) }
			}
			Some(Hit::Empty) => return,
		};
		match cut {
			Some(c) => cx.batch(tr("Link"), vec![c, add]),
			None => drop(cx.run(add["id"].as_str().unwrap_or(""), add["params"].clone())),
		}
	}
}

fn trail(line: &mut Vec<Pos2>, now: Pos2) {
	if line.last().is_none_or(|l| l.distance(now) > 2.0) {
		line.push(now);
	}
}
/// The node in front under a point of the canvas.
pub fn node_at(d: &Draw, q: Pos2) -> Option<usize> {
	let l = d.plan.tree.nodes.iter().enumerate().rev().filter(|(i, n)| n.kind != "frame" && d.rects[*i].contains(q));
	l.max_by_key(|x| x.1.selected).map(|x| x.0)
}
fn middle(d: &Draw, ids: &[u32]) -> Pos2 {
	// before the move: the boxes in `d` are on their way already
	let l = ids.iter().filter_map(|i| Some((d.plan.tree.node(*i).filter(|n| n.kind != "frame")?, d.plan.bodies[*d.plan.at.get(i)?].size))).map(|(n, s)| Pos2::new(n.location.x, -n.location.y) + s * 0.5);
	mean(l)
}
fn mean(l: impl Iterator<Item = Pos2>) -> Pos2 {
	let (n, s) = l.fold((0.0f32, Vec2::ZERO), |(n, s), p| (n + 1.0, s + p.to_vec2()));
	(s / n.max(1.0)).to_pos2()
}
/// `Node.Socket`
pub fn end(p: &Plan, n: u32, socket: &str) -> String {
	format!("{}.{socket}", p.tree.node(n).map_or("", |n| &n.name))
}
pub fn link_text(p: &Plan, l: &Link) -> String {
	format!("{} -> {}", end(p, l.from, &l.from_socket), end(p, l.to, &l.to_socket))
}
/// The link a node that hangs on nothing would be put into here.
fn landing(d: &Draw, m: &Move) -> Option<usize> {
	let [id] = m.ids.as_slice() else { return None };
	let i = *d.plan.at.get(id)?;
	let b = &d.plan.bodies[i];
	if m.how != How::Grab || m.offset() == Vec2::ZERO || b.sockets.inputs.is_empty() || b.sockets.outputs.is_empty() || d.plan.wires.iter().any(|w| w.a == i || w.b == i) {
		return None;
	}
	let r = d.to.r(d.rects[i]);
	let c = r.center();
	let mut pts = Vec::new();
	let mut best: Option<(f32, usize)> = None;
	for (k, w) in d.plan.wires.iter().enumerate() {
		d.wire(w, &mut pts);
		if !pts.windows(2).any(|p| r.contains(p[0]) || r.contains(p[1]) || r.contains(p[0] + (p[1] - p[0]) * 0.5)) {
			continue;
		}
		let q = paint::near(c, &pts);
		if best.is_none_or(|b| q < b.0) {
			best = Some((q, k));
		}
	}
	best.map(|b| b.1)
}
/// Boxes of nodes for framing; everything when none are named.
pub fn bounds(rects: &[Rect], p: &Plan, only: bool) -> Rect {
	let l = p.tree.nodes.iter().enumerate().filter(|n| !only || n.1.selected).map(|n| rects[n.0]);
	l.fold(Rect::NOTHING, |a, b| a.union(b))
}
/// Zoom and pan. Returns true when the view was changed.
pub fn navigate(ui: &Ui, to: &mut To, over: bool, panning: &mut bool, wheel_free: bool) -> bool {
	let (press, middle, delta, mods, at, pinch, wheel) = ui.input(|i| {
		let w: Vec2 = i.events.iter().filter_map(|e| if let egui::Event::MouseWheel { unit, delta, .. } = e { Some(if *unit == egui::MouseWheelUnit::Point { *delta / 50.0 } else { *delta }) } else { None }).fold(Vec2::ZERO, |a, b| a + b);
		(i.pointer.button_pressed(PointerButton::Middle), i.pointer.button_down(PointerButton::Middle), i.pointer.delta(), i.modifiers, i.pointer.latest_pos(), i.zoom_delta(), w)
	});
	if press && over {
		*panning = true;
	}
	if !middle {
		*panning = false;
	}
	let mut moved = false;
	let z = to.view.zoom;
	if *panning {
		ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
		if delta != Vec2::ZERO {
			if mods.command {
				to.view.zoom = (z * (1.0 - delta.y * 0.006)).clamp(0.05, 3.0);
			} else {
				to.view.center -= delta / z;
			}
			moved = true;
		}
	}
	if over && wheel_free && (wheel != Vec2::ZERO || pinch != 1.0) {
		let step = wheel.x + wheel.y;
		if mods.shift || mods.command && pinch == 1.0 {
			// along the graph instead of into it
			to.view.center -= if mods.shift { Vec2::new(0.0, step) } else { Vec2::new(step, 0.0) } * 60.0 / z;
		} else {
			let k = if pinch != 1.0 { pinch } else { 1.2f32.powf(wheel.y) };
			let q = at.map(|p| to.back(p)).unwrap_or(to.view.center);
			to.view.zoom = (z * k).clamp(0.05, 3.0);
			// what is under the pointer stays there
			to.view.center = q + (to.view.center - q) * (z / to.view.zoom);
		}
		moved = true;
	}
	moved
}
