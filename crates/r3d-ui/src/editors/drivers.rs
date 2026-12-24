//! Drivers: which properties follow others, by what expression, and what comes out right now.
use super::channels::{ROW, color, label, scroll_bar};
use super::dopesheet::{hint, toggle};
use super::graph::{edit_text, nice_step};
use crate::cx::Cx;
use crate::flat::Plane;
use crate::i18n::{fold, message, tr, trf};
use crate::props::{self, labelled, number};
use crate::theme;
use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, ScrollArea, Sense, Shape, Stroke, Ui, Vec2};
use egui_phosphor::regular as icon;
use glam::Mat4;
use r3d_anim::plan::{TRANSFORM_CHANNELS, channel, who};
use r3d_core::{DataRef, Driver, DriverVar};
use r3d_rig::keys;
use serde_json::{Value as Json, json};

struct Entry {
	of: DataRef,
	/// datablock and property
	full: String,
	block: String,
	label: String,
	mute: bool,
	error: Option<String>,
}
#[derive(Default)]
pub struct Drivers {
	/// drivers of what is not selected too
	all: bool,
	query: String,
	at: Option<String>,
	list: Vec<Entry>,
	seen: Option<(u64, bool, String)>,
	scroll: f32,
	/// what it was made from, first frame, values
	plot: Option<((u64, String, i32, i32), Vec<(f64, f64)>)>,
}
impl Drivers {
	pub fn header(&mut self, cx: &mut Cx, ui: &mut Ui) {
		crate::menus::exists(cx, "Animation/Driver");
		let mut only = !self.all;
		if toggle(ui, &mut only, icon::CURSOR, "Only what is selected") {
			self.all = !only;
		}
		crate::widgets::search(ui, &mut self.query, 120.0);
		let bad = self.list.iter().filter(|e| e.error.is_some()).count();
		if bad > 0 {
			ui.colored_label(theme::ERROR, format!("{}  {}", icon::WARNING, trf("{} do not work", &[&bad])));
		}
	}
	fn update(&mut self, cx: &Cx) {
		let key = (cx.s.doc.stamp(), self.all, self.query.clone());
		if self.seen.as_ref() == Some(&key) {
			return;
		}
		self.seen = Some(key);
		self.list.clear();
		let d = &cx.s.doc;
		let mut blocks: Vec<DataRef> = if self.all { Vec::new() } else { keys::shown(&cx.s).into_iter().map(|x| x.0).filter(|r| d.anim(*r).is_some_and(|a| !a.drivers.is_empty())).collect() };
		if blocks.is_empty() {
			blocks = d.animated();
		}
		let plan = cx.eval.plan(d);
		let q = fold(&self.query);
		for of in blocks {
			let Some(a) = d.anim(of) else { continue };
			for x in &a.drivers {
				let full = keys::full(d, of, &x.path);
				if !q.is_empty() && !fold(&full).contains(&q) && !fold(&x.expression).contains(&q) && !fold(&label(&x.path)).contains(&q) {
					continue;
				}
				let error = plan.errors.iter().find(|e| e.of == of && e.path == x.path).map(|e| e.message.clone());
				self.list.push(Entry { of, block: d.name_of(of).unwrap_or("").into(), label: label(&x.path), full, mute: x.mute, error });
			}
		}
		if self.at.as_ref().is_none_or(|a| !self.list.iter().any(|e| e.full == *a)) {
			self.at = self.list.first().map(|e| e.full.clone());
		}
	}
	pub fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		self.update(cx);
		let rect = ui.available_rect_before_wrap();
		if rect.width() < 80.0 || rect.height() < 30.0 {
			return;
		}
		let left = Rect::from_min_size(rect.min, Vec2::new((rect.width() * 0.32).clamp(120.0, 260.0), rect.height()));
		self.rows(cx, ui, left);
		let right = Rect::from_min_max(Pos2::new(left.right() + 1.0, rect.top()), rect.max);
		ui.painter().rect_filled(right, 0.0, theme::PANEL);
		let Some(full) = self.at.clone() else {
			hint(&ui.painter_at(right), right, tr("No drivers. Right click a field and choose Add Driver to let it follow others"));
			return;
		};
		let Some((of, d)) = self.list.iter().find(|e| e.full == full).and_then(|e| cx.s.doc.anim(e.of)?.drivers.iter().find(|d| keys::full(&cx.s.doc, e.of, &d.path) == full).map(|d| (e.of, d.clone()))) else { return };
		// the settings, and beside them or below what comes out
		let beside = right.width() > 560.0;
		let (form, plot) = if beside { right.split_left_right_at_x(right.left() + (right.width() * 0.5).min(430.0)) } else { right.split_top_bottom_at_y(right.top() + right.height() * 0.62) };
		let mut u = ui.new_child(egui::UiBuilder::new().max_rect(form.shrink2(Vec2::new(6.0, 5.0))).id_salt("form"));
		ScrollArea::vertical().id_salt("form").auto_shrink(false).show(&mut u, |ui| self.form(cx, ui, of, &full, &d));
		self.draw(cx, ui, plot.shrink(6.0), &full);
	}
	fn rows(&mut self, cx: &mut Cx, ui: &mut Ui, r: Rect) {
		let p = ui.painter_at(r);
		p.rect_filled(r, 0.0, theme::PANEL);
		let resp = ui.interact(r, ui.scope_id().with("list"), Sense::click());
		if resp.contains_pointer() {
			self.scroll -= ui.input(|i| i.smooth_scroll_delta().y);
		}
		scroll_bar(ui, r, &mut self.scroll, self.list.len() as f32 * ROW + 10.0);
		let first = (self.scroll / ROW) as usize;
		for (i, e) in self.list.iter().enumerate().skip(first).take((r.height() / ROW) as usize + 2) {
			let b = Rect::from_min_size(Pos2::new(r.left(), r.top() + i as f32 * ROW - self.scroll), Vec2::new(r.width(), ROW));
			let on = self.at.as_ref() == Some(&e.full);
			let over = resp.hover_pos().is_some_and(|h| b.contains(h));
			if on || over {
				p.rect_filled(b.shrink2(Vec2::new(0.0, 0.5)), 0.0, if on { theme::TINT } else { theme::CARD });
			}
			p.rect_filled(Rect::from_min_size(b.min + Vec2::new(4.0, 5.0), Vec2::new(3.0, ROW - 10.0)), 1.0, color(&e.full));
			let k = if e.mute { theme::FAINT } else if on { Color32::WHITE } else { theme::TEXT };
			let g = p.layout_no_wrap(e.label.clone(), FontId::proportional(11.5), k);
			let w = g.size().x;
			p.galley(Pos2::new(b.left() + 12.0, b.center().y - g.size().y * 0.5), g, k);
			p.text(Pos2::new(b.left() + 20.0 + w, b.center().y), Align2::LEFT_CENTER, &e.block, FontId::proportional(10.5), theme::DIM);
			if let Some(m) = &e.error {
				p.rect_filled(Rect::from_min_max(Pos2::new(b.right() - 24.0, b.top()), b.max), 0.0, if on { theme::TINT } else { theme::PANEL });
				p.text(Pos2::new(b.right() - 8.0, b.center().y), Align2::RIGHT_CENTER, icon::WARNING, FontId::proportional(12.0), theme::ERROR);
				if over {
					resp.clone().on_hover_text_at_pointer(m);
				}
			} else if over {
				resp.clone().on_hover_text_at_pointer(&e.full);
			}
		}
		if resp.clicked()
			&& let Some(h) = resp.interact_pointer_pos()
			&& let Some(e) = self.list.get(((h.y - r.top() + self.scroll) / ROW) as usize)
		{
			self.at = Some(e.full.clone());
		}
		let _ = cx;
	}
	fn form(&mut self, cx: &mut Cx, ui: &mut Ui, of: DataRef, full: &str, d: &Driver) {
		ui.horizontal(|ui| {
			let mut on = !d.mute;
			if crate::widgets::check(ui, &mut on, "").on_hover_text(tr("Mute")).changed() {
				cx.run("driver.set", json!({ "path": full, "mute": !on }));
			}
			ui.label(RichText::new(format!("{}  {}", cx.s.doc.name_of(of).unwrap_or(""), label(&d.path))).strong()).on_hover_text(full);
			ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
				if crate::widgets::icon_button(ui, icon::TRASH, false).on_hover_text(tr("Remove Driver")).clicked() {
					cx.run("driver.remove", json!({ "paths": [full] }));
				}
				if crate::widgets::icon_button(ui, icon::COPY, false).on_hover_text(tr("Copy Property Path")).clicked() {
					ui.ctx().copy_text(full.into());
				}
			});
		});
		let now = cx.scene().doc.get_value(full).ok();
		let now = now.and_then(|v| v.as_f64().or(v.as_bool().map(|b| b as u8 as f64)));
		labelled(ui, tr("Expression"), |ui, w| {
			let mut e = d.expression.clone();
			if edit_text(ui, &format!("expr{full}"), &mut e, w) {
				cx.run("driver.set", json!({ "path": full, "expression": e }));
			}
		});
		labelled(ui, tr("Value"), |ui, _| ui.label(RichText::new(now.map_or("-".into(), number)).color(theme::ACTIVE)));
		if let Some(m) = self.list.iter().find(|e| e.full == full).and_then(|e| e.error.as_ref()) {
			ui.colored_label(theme::ERROR, format!("{} {}", icon::WARNING, message(m)));
		}
		if ui.button(format!("{}  {}", icon::PLUS, tr("Add Variable"))).clicked() {
			let name = r3d_core::rename::unique("var", |n| d.vars.iter().any(|v| v.name == n)).replace('.', "_");
			let o = cx.active().or(of.id()).or(cx.s.doc.objects.ids().first().copied());
			match o.map(|o| cx.path(o)) {
				Some(p) => {
					cx.run("driver.set", json!({ "path": full, "vars": [{ "name": name, "path": format!("{p}/location/0") }] }));
				}
				None => cx.say(tr("There is no object to read from")),
			}
		}
		for v in &d.vars {
			self.variable(cx, ui, of, full, v);
		}
		ui.add_space(4.0);
		ui.label(RichText::new(tr("Also known: frame, time, pi, and functions such as sin, clamp, lerp, min, max. 1 if a > 0 else 0")).color(theme::DIM).size(11.0));
	}
	fn variable(&mut self, cx: &mut Cx, ui: &mut Ui, of: DataRef, full: &str, v: &DriverVar) {
		let set = |cx: &mut Cx, n: DriverVar| {
			let j = json!({ "name": n.name, "kind": n.kind, "path": n.path, "other": n.other, "channel": n.channel, "space": n.space });
			let gone: Vec<&str> = if n.name == v.name { Vec::new() } else { vec![&v.name] };
			cx.run("driver.set", json!({ "path": full, "vars": [j], "remove": gone }));
		};
		egui::Frame::new().fill(theme::CARD).corner_radius(4).inner_margin(egui::Margin::symmetric(5, 4)).show(ui, |ui| {
			ui.set_width(ui.available_width());
			ui.push_id(&v.name, |ui| {
				ui.horizontal(|ui| {
					let mut n = v.name.clone();
					if edit_text(ui, "name", &mut n, 90.0) && !n.is_empty() {
						set(cx, DriverVar { name: n, ..v.clone() });
					}
					let kinds: Vec<(String, String)> = ["property", "transform", "distance", "rotation_difference"].iter().map(|k| (k.to_string(), props::nice(k))).collect();
					let kind = if v.kind.is_empty() { "property" } else { &v.kind };
					if let (_, Some(k)) = props::choice(ui, "kind", kind, &kinds, 130.0) {
						// carry the object over, so that the variable goes on working
						let o = who(&cx.s.doc, &v.path).or_else(|| cx.s.doc.resolve(&v.path).ok().and_then(|r| r.0.id()).map(|i| (i, None)));
						let p = o.map(|o| named(cx, &o)).or(cx.active().map(|a| cx.path(a))).unwrap_or_default();
						let mut n = DriverVar { kind: k.clone(), path: p.clone(), ..v.clone() };
						match k.as_str() {
							"property" => n.path = format!("{p}/location/0"),
							"transform" => n.channel = "loc_x".into(),
							_ => n.other = if v.other.is_empty() { p } else { v.other.clone() },
						}
						set(cx, n);
					}
					if let Some(x) = value(cx, of, v) {
						ui.label(RichText::new(number(x)).color(theme::ACTIVE));
					}
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
						if crate::widgets::icon_button(ui, icon::X, false).on_hover_text(tr("Remove")).clicked() {
							cx.run("driver.set", json!({ "path": full, "remove": [v.name] }));
						}
					});
				});
				if matches!(v.kind.as_str(), "" | "property") {
					labelled(ui, tr("Property"), |ui, w| {
						let mut p = v.path.clone();
						if edit_text(ui, "path", &mut p, w) {
							set(cx, DriverVar { path: p, ..v.clone() });
						}
					});
					return;
				}
				if let Some(p) = target(cx, ui, "path", "Target", &v.path) {
					set(cx, DriverVar { path: p, ..v.clone() });
				}
				if v.kind != "transform" {
					if let Some(p) = target(cx, ui, "other", "Second Target", &v.other) {
						set(cx, DriverVar { other: p, ..v.clone() });
					}
					return;
				}
				let ch: Vec<(String, String)> = TRANSFORM_CHANNELS.iter().map(|c| (c.to_string(), props::nice(c))).collect();
				if let Some(c) = labelled(ui, tr("Channel"), |ui, w| props::choice(ui, "channel", &v.channel, &ch, w)).0.1 {
					set(cx, DriverVar { channel: c, ..v.clone() });
				}
				let sp: Vec<(String, String)> = [("world", "World Space"), ("transform", "Own Channels"), ("local", "Local Space")].map(|(a, b)| (a.into(), b.into())).to_vec();
				let now = if v.space.is_empty() { "world" } else { &v.space };
				if let Some(c) = labelled(ui, tr("Space"), |ui, w| props::choice(ui, "space", now, &sp, w)).0.1 {
					set(cx, DriverVar { space: c, ..v.clone() });
				}
			});
		});
	}
	/// The driven value over the frames of the scene.
	fn draw(&mut self, cx: &mut Cx, ui: &Ui, r: Rect, full: &str) {
		if r.width() < 60.0 || r.height() < 40.0 {
			return;
		}
		let (a, b) = cx.range();
		let key = (cx.s.doc.stamp(), full.to_string(), a, b);
		let busy = ui.input(|i| i.pointer.any_down()) || cx.busy() || cx.playing();
		if self.plot.as_ref().is_none_or(|p| p.0.1 != key.1 || p.0 != key && !busy) {
			let step = ((b - a) as f64 / 90.0).max(1.0);
			let v = cx.s.quiet("anim.evaluate", json!({ "paths": [full], "from": a, "to": b, "step": step })).ok();
			let l = v.map(|v| {
				let f: Vec<f64> = v["frames"].as_array().into_iter().flatten().filter_map(Json::as_f64).collect();
				let y: Vec<f64> = v["values"][full].as_array().into_iter().flatten().map(|x| x.as_f64().or(x.as_bool().map(|b| b as u8 as f64)).unwrap_or(0.0)).collect();
				f.into_iter().zip(y).collect::<Vec<_>>()
			});
			self.plot = Some((key, l.unwrap_or_default()));
		}
		let p = ui.painter_at(r);
		p.rect_filled(r, 4.0, theme::WELL);
		let l = &self.plot.as_ref().unwrap().1;
		if l.is_empty() {
			return;
		}
		let (lo, hi) = l.iter().fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v.1), b.max(v.1)));
		let (lo, hi) = if hi - lo < 1e-9 { (lo - 0.5, hi + 0.5) } else { (lo, hi) };
		let py = r.height() as f64 * 0.72 / (hi - lo);
		let mut x = super::timeline::Scale { left: 0.0, px: 1.0 };
		x.fit(r, a as f64, b as f64);
		let pl = Plane { x, body: r, top: hi + r.height() as f64 * 0.16 / py, py, row: 0.0 };
		let step = nice_step(30.0 / py);
		let mut v = (pl.value(r.max) / step).floor() * step;
		while v < pl.top {
			p.hline(r.x_range(), pl.y(v), Stroke::new(1.0, theme::CARD));
			p.text(Pos2::new(r.left() + 4.0, pl.y(v)), Align2::LEFT_CENTER, number(v), FontId::proportional(10.0), theme::DIM);
			v += step;
		}
		p.add(Shape::line(l.iter().map(|q| pl.at(q.0, q.1)).collect(), Stroke::new(1.8, color(full))));
		p.vline(pl.at(cx.time(), 0.0).x, r.y_range(), Stroke::new(1.4, theme::ACCENT));
		p.text(r.right_top() + Vec2::new(-6.0, 5.0), Align2::RIGHT_TOP, tr("Value over time"), FontId::proportional(10.5), theme::DIM);
	}
}
/// Path of an object or bone.
fn named(cx: &Cx, w: &(r3d_core::Id<r3d_core::Object>, Option<String>)) -> String {
	let o = cx.path(w.0);
	match &w.1 {
		Some(b) => format!("{o}/pose/{}", r3d_core::reflect::seg(b)),
		None => o,
	}
}
/// Pick an object, and a bone of it.
fn target(cx: &mut Cx, ui: &mut Ui, id: &str, title: &str, now: &str) -> Option<String> {
	let w = who(&cx.s.doc, now);
	let v = w.as_ref().map_or(r3d_core::Value::None, |w| r3d_core::Value::Ref(w.0.into()));
	let mut out = None;
	if let Some(r3d_core::Value::Str(n)) = labelled(ui, tr(title), |ui, w| props::reference(cx, ui, id, r3d_core::DataKind::Object, &v, w)).0.1 {
		out = cx.s.doc.find::<r3d_core::Object>(&n).map(|o| cx.path(o));
	}
	if let Some((o, b)) = w {
		let names = keys::bone_names(&cx.s.doc, o);
		if !names.is_empty() {
			let mut l = vec![(String::new(), tr("Whole Object").to_string())];
			l.extend(names.into_iter().map(|n| (n.clone(), n)));
			if let Some(n) = labelled(ui, tr("Bone"), |ui, w| props::choice(ui, (id, "bone"), b.as_deref().unwrap_or(""), &l, w)).0.1 {
				out = Some(named(cx, &(o, (!n.is_empty()).then_some(n))));
			}
		}
	}
	out
}
/// What a variable reads right now, where that can be told from the scene on the screen.
fn value(cx: &mut Cx, of: DataRef, v: &DriverVar) -> Option<f64> {
	let s = cx.scene();
	let d = &s.doc;
	let m = |p: &str| -> Option<Mat4> {
		let (o, b) = who(d, p)?;
		let w = s.world.matrix(o);
		Some(match b {
			Some(b) => w * *s.world.poses.get(&o)?.get(&b)?,
			None => w,
		})
	};
	match v.kind.as_str() {
		"" | "property" => {
			let p = match v.path.strip_prefix("self/") {
				Some(r) => format!("{}/{r}", d.path_of(of)),
				None => v.path.clone(),
			};
			let v = d.get_value(&p).ok()?;
			v.as_f64().or(v.as_bool().map(|b| b as u8 as f64))
		}
		"distance" => Some((m(&v.path)?.w_axis - m(&v.other)?.w_axis).truncate().length() as f64),
		"rotation_difference" => {
			let q = |m: Mat4| glam::Quat::from_mat3(&r3d_core::decompose(m).1);
			let a = q(m(&v.path)?).dot(q(m(&v.other)?)).abs().min(1.0);
			Some(2.0 * a.acos() as f64)
		}
		_ if matches!(v.space.as_str(), "" | "world") => Some(channel(m(&v.path)?, &v.channel)),
		_ => None,
	}
}
