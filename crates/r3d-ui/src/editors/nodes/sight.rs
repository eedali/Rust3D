//! What the graph of the compositor makes, seen where it is made: small pictures over the nodes, what went wrong in them,
//! and the Viewer behind the canvas.
use super::canvas::Draw;
use crate::cx::Cx;
use crate::theme;
use egui::{Color32, ColorImage, Pos2, Rect, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2};
use r3d_comp::comp::Previews;
use r3d_core::defs::SocketKind;
use rustc_hash::{FxHashMap, FxHashSet};

/// Width of the small pictures; they are drawn as wide as the node.
const MOST: u32 = 160;

pub struct Sight {
	/// small pictures over the nodes
	pub small: bool,
	/// the Viewer behind the canvas
	pub back: bool,
	/// screen points per pixel of the picture behind the canvas; 0 = as large as fits
	pub zoom: f32,
	/// from the middle of the canvas
	pub shift: Vec2,
	/// the picture is being moved
	moving: bool,
	/// where it was drawn, and its size in pixels
	last: (Rect, Vec2),
	work: Previews,
	tex: FxHashMap<u32, TextureHandle>,
	/// nodes the textures belong to, by the groups round them
	of: Vec<u32>,
	wrong: Option<String>,
}
impl Default for Sight {
	fn default() -> Self {
		Sight { small: true, back: false, zoom: 0.0, shift: Vec2::ZERO, moving: false, last: (Rect::NOTHING, Vec2::ZERO), work: Previews::default(), tex: FxHashMap::default(), of: Vec::new(), wrong: None }
	}
}
impl Sight {
	/// Work out what can be seen of the graph inside these group nodes.
	pub fn update(&mut self, cx: &Cx, way: &[u32], d: &Draw) {
		let shown = |i: usize| self.small && !d.plan.tree.nodes[i].collapsed && d.to.r(d.rects[i]).expand2(Vec2::new(0.0, d.rects[i].width() * d.to.view.zoom)).intersects(d.to.rect);
		let l: Vec<(Vec<u32>, u32)> = (0..d.plan.tree.nodes.len()).filter(|i| shown(*i) && picture(d, *i)).map(|i| (way.to_vec(), d.plan.tree.nodes[i].id)).collect();
		let root = cx.s.path.as_ref().and_then(|p| p.parent()).map(|p| p.to_path_buf());
		match self.work.update(&cx.gpu, &cx.s.doc, root, cx.time(), &l, MOST) {
			Ok(false) if self.of == way => return,
			Ok(_) => self.wrong = None,
			Err(e) => self.wrong = Some(format!("{e:#}")),
		}
		self.of = way.to_vec();
		// what went wrong is written at the nodes before they are drawn
		cx.ctx.request_repaint();
		let on: FxHashSet<u32> = l.iter().map(|x| x.1).collect();
		self.tex.retain(|k, _| on.contains(k));
		for k in l {
			let Some(t) = self.work.get(&k) else {
				self.tex.remove(&k.1);
				continue;
			};
			let img = ColorImage::from_rgba_premultiplied([t.width as usize, t.height as usize], &t.px);
			match self.tex.get_mut(&k.1) {
				Some(h) => h.set(img, TextureOptions::LINEAR),
				None => drop(self.tex.insert(k.1, cx.ctx.load_texture("node", img, TextureOptions::LINEAR))),
			}
		}
	}
	/// Notes by the names of the nodes of the graph on show; what happens in a group stands at the node that calls it.
	pub fn notes(&self, way: &[u32], d: &r3d_core::NodeTree, out: &mut FxHashMap<String, Vec<(String, bool)>>) {
		for n in &self.work.notes {
			let Some(rest) = n.id.0.strip_prefix(way) else { continue };
			let (at, text) = match rest.first() {
				Some(g) => (*g, format!("{}: {}", n.node, n.text)),
				None => (n.id.1, n.text.clone()),
			};
			if let Some(x) = d.node(at) {
				let l = out.entry(x.name.clone()).or_default();
				if !l.iter().any(|x| x.0 == text) {
					l.push((text, n.error));
				}
			}
		}
	}
	pub fn wrong(&self) -> Option<&str> {
		self.wrong.as_deref()
	}
	/// The small picture of a node, standing on its header.
	pub fn over(&self, ui: &Ui, d: &Draw, i: usize) {
		let n = &d.plan.tree.nodes[i];
		let z = d.to.view.zoom;
		let Some(t) = self.tex.get(&n.id).filter(|_| self.small && !n.collapsed && z > 0.15) else { return };
		let r = d.to.r(d.rects[i]);
		let [w, h] = t.resolution();
		let (w, h) = (w as f32, h as f32);
		let k = (r.width() / w).min(r.width() * 0.75 / h);
		let q = Rect::from_min_max(Pos2::new(r.center().x - w * k * 0.5, r.top() - h * k - 3.0 * z), Pos2::new(r.center().x + w * k * 0.5, r.top() - 3.0 * z));
		let p = ui.painter().with_clip_rect(d.to.rect);
		p.rect_filled(q, 2.0 * z, theme::PANEL);
		p.image(t.id(), q, UV, if n.mute { Color32::from_white_alpha(110) } else { Color32::WHITE });
		p.rect_stroke(q, 2.0 * z, Stroke::new(1.0, theme::BG), StrokeKind::Outside);
	}

	/// The Viewer behind the canvas. Alt and the middle button move it, V and Alt+V make it smaller and larger.
	pub fn behind(&mut self, cx: &mut Cx, ui: &Ui, rect: Rect, over: bool) {
		if !self.back {
			return;
		}
		let mut v = std::mem::take(&mut cx.viewer);
		let got = v.texture(cx);
		cx.viewer = v;
		let Some((id, size)) = got else { return };
		let fit = (rect.width() / size.x).min(rect.height() / size.y);
		let (press, down, by, alt, ctrl) = ui.input(|i| (i.pointer.button_pressed(egui::PointerButton::Middle), i.pointer.button_down(egui::PointerButton::Middle), i.pointer.delta(), i.modifiers.alt, i.modifiers.command));
		self.moving = down && (self.moving || press && alt && over);
		if self.moving {
			if ctrl {
				self.zoom = (if self.zoom > 0.0 { self.zoom } else { fit } * (1.0 - by.y * 0.006)).clamp(0.01, 40.0);
			} else {
				self.shift += by;
			}
		}
		let r = Rect::from_center_size(rect.center() + self.shift, size * if self.zoom > 0.0 { self.zoom } else { fit });
		let p = ui.painter().with_clip_rect(rect);
		p.image(id, r, UV, Color32::WHITE);
		p.rect_stroke(r, 0.0, Stroke::new(1.0, theme::DIM.gamma_multiply(0.5)), StrokeKind::Outside);
		cx.pictures.push((crate::editors::image::VIEWER.into(), r));
		self.last = (r, size);
	}
	/// One step of the zoom of the picture behind the canvas.
	pub fn step(&mut self, k: f32) {
		let now = if self.zoom > 0.0 { self.zoom } else { self.last.0.width() / self.last.1.x.max(1.0) };
		self.zoom = (now * k).clamp(0.01, 40.0);
	}
	pub fn fit(&mut self) {
		(self.zoom, self.shift) = (0.0, Vec2::ZERO);
	}
	pub fn moving(&self) -> bool {
		self.moving
	}
}
const UV: Rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));

/// Does the node make something that can be looked at?
fn picture(d: &Draw, i: usize) -> bool {
	let n = &d.plan.tree.nodes[i];
	!matches!(n.kind.as_str(), "frame" | "reroute" | "group_input" | "group_output") && d.plan.bodies[i].sockets.outputs.iter().any(|o| matches!(o.kind, SocketKind::Color | SocketKind::Float | SocketKind::Vector))
}
