//! Handles on the selection, the ball of axes in the corner, and round menus.
use crate::pick::Vp;
use crate::theme::{self, AXES};
use crate::tool::{Start, What};
use egui::{Align2, Color32, Context, FontId, Painter, Pos2, Rect, Response, Shape, Stroke, Ui, Vec2};
use glam::{Mat3, Quat, Vec3};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Handle {
	Axis(What, usize),
	Plane(What, usize),
	View(What),
}
impl Handle {
	pub fn start(self, basis: Mat3) -> Start {
		let (what, axis, plane) = match self {
			Handle::Axis(w, a) => (w, Some(a), false),
			Handle::Plane(w, a) => (w, Some(a), true),
			Handle::View(w) => (w, None, false),
		};
		Start { axis, plane, basis: Some(basis), hold: true, ..Start::new(what) }
	}
}
fn off(p: Pos2, a: Pos2, b: Pos2) -> f32 {
	let d = b - a;
	let t = ((p - a).dot(d) / d.length_sq().max(1e-6)).clamp(0.0, 1.0);
	(a + d * t).distance(p)
}
/// Draw the handles for these tools and say which one the pointer is on.
pub fn show(p: &Painter, vp: &Vp, c: Vec3, b: Mat3, tools: &[What], pointer: Option<Pos2>) -> Option<Handle> {
	let c2 = vp.at(c)?;
	let u = vp.unit(c);
	let r = 78.0 * u;
	let away = |a: Vec3| (vp.forward().dot(a)).abs();
	let mut hit: Option<(f32, Handle)> = None;
	let mut try_ = |d: f32, h: Handle| {
		if d < 8.0 && hit.is_none_or(|x| d < x.0) {
			hit = Some((d, h));
		}
	};
	let mouse = pointer.unwrap_or(Pos2::new(-1e4, -1e4));
	let both = tools.len() > 1;
	// what is hit first, then drawn, so that the hovered one can light up
	let ring = |a: usize| -> Vec<Pos2> {
		let (x, y) = (b.col((a + 1) % 3), b.col((a + 2) % 3));
		let n = 48;
		(0..=n)
			.filter_map(|i| {
				let t = i as f32 / n as f32 * std::f32::consts::TAU;
				let d = x * t.cos() + y * t.sin();
				// only the half that faces the viewer
				(d.dot(vp.forward()) < 0.08).then(|| vp.at(c + d * r)).flatten()
			})
			.collect()
	};
	let tip = |a: usize, w: What| vp.at(c + b.col(a) * r * match w { What::Scale if both => 0.72, _ => 1.0 });
	let quad = |a: usize| -> Option<[Pos2; 4]> {
		let (x, y) = (b.col((a + 1) % 3) * r, b.col((a + 2) % 3) * r);
		let k = [(0.28, 0.28), (0.46, 0.28), (0.46, 0.46), (0.28, 0.46)];
		let mut o = [Pos2::ZERO; 4];
		for (o, (i, j)) in o.iter_mut().zip(k) {
			*o = vp.at(c + x * i + y * j)?;
		}
		Some(o)
	};
	for w in tools {
		match w {
			What::Turn => {
				for a in 0..3 {
					let l = ring(a);
					let d = l.windows(2).filter(|w| w[0].distance(w[1]) < 40.0).map(|w| off(mouse, w[0], w[1])).fold(f32::INFINITY, f32::min);
					try_(d + if both { 1.0 } else { 0.0 }, Handle::Axis(*w, a));
				}
				try_((c2.distance(mouse) - 94.0).abs() + 1.0, Handle::View(*w));
			}
			w => {
				for a in (0..3).filter(|a| away(b.col(*a)) < 0.985) {
					if let Some(t) = tip(a, *w) {
						try_(off(mouse, c2 + (t - c2) * 0.25, t + (t - c2).normalized() * 10.0), Handle::Axis(*w, a));
					}
				}
				for a in (0..3).filter(|a| away(b.col(*a)) > 0.2 && !(both && *w == What::Scale)) {
					if quad(a).is_some_and(|q| crate::pick::inside(&q, mouse)) {
						try_(0.0, Handle::Plane(*w, a));
					}
				}
				if !(both && *w == What::Scale) {
					try_((c2.distance(mouse) - 9.0).max(0.0), Handle::View(*w));
				}
			}
		}
	}
	let hot = hit.map(|h| h.1);
	let col = |h: Handle, c: Color32| if hot == Some(h) { theme::BRIGHT } else { c.gamma_multiply(0.92) };
	for w in tools {
		match w {
			What::Turn => {
				for a in 0..3 {
					let k = col(Handle::Axis(*w, a), AXES[a]);
					for s in ring(a).windows(2).filter(|s| s[0].distance(s[1]) < 40.0) {
						p.line_segment([s[0], s[1]], Stroke::new(2.4, k));
					}
				}
				p.circle_stroke(c2, 94.0, Stroke::new(1.3, col(Handle::View(*w), theme::TEXT)));
			}
			w => {
				// far axes first
				let mut order = [0, 1, 2];
				order.sort_by(|x, y| b.col(*y).dot(vp.forward()).total_cmp(&b.col(*x).dot(vp.forward())));
				for a in order.into_iter().filter(|a| away(b.col(*a)) < 0.985) {
					let Some(t) = tip(a, *w) else { continue };
					let k = col(Handle::Axis(*w, a), AXES[a]);
					let d = (t - c2).normalized();
					let n = d.rot90();
					if !(both && *w == What::Scale) {
						p.line_segment([c2 + (t - c2) * 0.2, t], Stroke::new(2.2, k));
					}
					if *w == What::Scale {
						p.add(Shape::convex_polygon(vec![t + d * 5.0 + n * 5.0, t + d * 5.0 - n * 5.0, t - d * 5.0 - n * 5.0, t - d * 5.0 + n * 5.0], k, Stroke::NONE));
					} else {
						p.add(Shape::convex_polygon(vec![t + d * 14.0, t + n * 5.5, t - n * 5.5], k, Stroke::NONE));
					}
				}
				if !(both && *w == What::Scale) {
					for a in (0..3).filter(|a| away(b.col(*a)) > 0.2) {
						if let Some(q) = quad(a) {
							let k = col(Handle::Plane(*w, a), AXES[a]);
							p.add(Shape::convex_polygon(q.to_vec(), k.gamma_multiply(0.55), Stroke::new(1.0, k)));
						}
					}
					p.circle_stroke(c2, 9.0, Stroke::new(1.5, col(Handle::View(*w), theme::TEXT)));
				}
			}
		}
	}
	hot
}

pub enum Nav {
	Turn(Vec2),
	/// axis the viewer moves to: 0..2 positive, 3..5 negative
	Look(usize),
}
/// The ball of axes: click an end to look from there, drag to turn.
pub fn ball(ui: &mut Ui, center: Pos2, rotation: Quat) -> (Response, Option<Nav>) {
	let r = 29.0;
	let resp = ui.interact(Rect::from_center_size(center, Vec2::splat(r * 2.0 + 18.0)), ui.scope_id().with("ball"), egui::Sense::click_and_drag());
	let p = ui.painter();
	if resp.hovered() || resp.dragged() {
		p.circle_filled(center, r + 9.0, Color32::from_white_alpha(14));
	}
	let inv = rotation.inverse();
	let mut ends: Vec<(f32, usize, Pos2)> = (0..6)
		.map(|i| {
			let mut d = Vec3::ZERO;
			d[i % 3] = if i < 3 { 1.0 } else { -1.0 };
			let q = inv * d;
			(q.z, i, center + Vec2::new(q.x, -q.y) * r)
		})
		.collect();
	ends.sort_by(|a, b| a.0.total_cmp(&b.0));
	let mouse = resp.hover_pos();
	let hot = mouse.and_then(|m| ends.iter().rev().find(|e| e.2.distance(m) < 8.5)).map(|e| e.1);
	for (z, i, q) in &ends {
		let k = AXES[i % 3].lerp_to_gamma(theme::EDGE, ((0.4 - z) * 0.4).clamp(0.0, 0.55));
		let k = if hot == Some(*i) { Color32::WHITE } else { k };
		if *i < 3 {
			p.line_segment([center, *q], Stroke::new(1.8, k));
			p.circle_filled(*q, 7.5, k);
			p.text(*q, Align2::CENTER_CENTER, ["X", "Y", "Z"][*i], FontId::new(10.0, theme::semibold()), theme::BG);
		} else {
			p.circle(*q, if hot == Some(*i) { 6.0 } else { 4.5 }, theme::PANEL.lerp_to_gamma(k, 0.3), Stroke::new(1.2, k));
		}
	}
	let act = if resp.dragged() && resp.drag_delta() != Vec2::ZERO {
		Some(Nav::Turn(resp.drag_delta()))
	} else if resp.clicked() {
		hot.map(Nav::Look)
	} else {
		None
	};
	(resp, act)
}

/// A round menu: move towards an entry and let go or click. Some(None) = closed without a choice.
pub struct Pie {
	pub kind: &'static str,
	pub at: Pos2,
	pub items: Vec<(String, String)>,
	pub key: egui::Key,
	moved: bool,
}
impl Pie {
	pub fn new(kind: &'static str, at: Pos2, key: egui::Key, items: &[(&str, &str)]) -> Pie {
		Pie { kind, at, key, items: items.iter().map(|i| (i.0.to_string(), i.1.to_string())).collect(), moved: false }
	}
	pub fn show(&mut self, ctx: &Context) -> Option<Option<String>> {
		let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("pie")));
		let (mouse, click, cancel, up) = ctx.input(|i| (i.pointer.latest_pos().unwrap_or(self.at), i.pointer.primary_pressed(), i.pointer.secondary_pressed() || i.key_pressed(egui::Key::Escape), i.key_released(self.key)));
		let d = mouse - self.at;
		let n = self.items.len();
		// where the entries of a pie sit: left, right, below, above, then the corners
		const PLACE: [(f32, f32); 8] = [(-1.0, 0.0), (1.0, 0.0), (0.0, 1.0), (0.0, -1.0), (-0.72, -0.72), (0.72, -0.72), (-0.72, 0.72), (0.72, 0.72)];
		let on = (d.length() > 16.0).then(|| (0..n.min(8)).max_by(|a, b| { let k = |i: usize| { let v = Vec2::new(PLACE[i].0, PLACE[i].1).normalized(); v.dot(d.normalized()) }; k(*a).total_cmp(&k(*b)) })).flatten();
		self.moved |= d.length() > 28.0;
		p.circle(self.at, 14.0, theme::FLOAT, Stroke::new(4.0, theme::EDGE));
		if on.is_some() {
			let a = d.angle();
			p.add(Shape::line((-6..=6).map(|i| self.at + Vec2::angled(a + i as f32 * 0.06) * 14.0).collect(), Stroke::new(4.0, theme::ACCENT)));
		}
		for (i, (_, l)) in self.items.iter().take(8).enumerate() {
			let c = self.at + Vec2::new(PLACE[i].0 * 118.0, PLACE[i].1 * 76.0);
			let g = p.layout_no_wrap(crate::i18n::tr(l).to_string(), FontId::new(12.5, theme::medium()), if on == Some(i) { theme::ON_ACCENT } else { theme::TEXT });
			let r = Rect::from_center_size(c, g.size() + Vec2::new(24.0, 13.0));
			p.rect(r, theme::ROUND_CARD, if on == Some(i) { theme::ACCENT } else { theme::FLOAT }, Stroke::new(1.0, theme::EDGE), egui::StrokeKind::Outside);
			p.galley(c - g.size() * 0.5, g, theme::TEXT);
		}
		if cancel {
			return Some(None);
		}
		if click || up && self.moved {
			return Some(on.map(|i| self.items[i].0.clone()));
		}
		ctx.request_repaint();
		None
	}
}
