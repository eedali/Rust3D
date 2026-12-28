//! The 2D canvas: a drawing seen straight on, with paper, grid, guides and rulers, and the scene, the last render or a
//! picture behind it. The tools are those of `sketch`.
use super::Editor;
use crate::cx::Cx;
use crate::i18n::{message, tr};
use crate::menus;
use crate::props::number;
use crate::sketch::over::{self, GUIDE, clip};
use crate::sketch::paper::Paper;
use crate::sketch::{self, Flat, Page, See, Work, panels, window_lens};
use crate::theme;
use egui::{Align2, Button, Color32, ColorImage, CursorIcon, FontId, Key, Mesh, PointerButton, Pos2, Rect, RichText, ScrollArea, Sense, Shape, Stroke as Line, TextureHandle, TextureOptions, Ui, Vec2 as V2};
use egui_phosphor::regular as icon;
use glam::{Mat4, Vec2};
use r3d_core::{CameraKind, DataKind, Drawing, Id, Image, Lens, Object};
use r3d_render::view::{Input, Look, Overlay, View};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::hash::{Hash, Hasher};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Opts {
	paper: bool,
	onion: bool,
	rulers: bool,
	guides: bool,
	/// empty, scene, render, or the name of an image
	behind: String,
	behind_opacity: f32,
	sidebar: bool,
	tab: u8,
	toolbar: bool,
}
impl Default for Opts {
	fn default() -> Self {
		Opts { paper: true, onion: false, rulers: true, guides: true, behind: String::new(), behind_opacity: 1.0, sidebar: true, tab: 0, toolbar: true }
	}
}
pub struct CanvasEditor {
	id: u64,
	o: Opts,
	/// point of the drawing in the middle, points of the screen per unit, turned by, seen in a mirror
	center: Vec2,
	scale: f32,
	turn: f32,
	mirror: bool,
	fit: bool,
	/// drawing the view was made for
	seen: Id<Drawing>,
	paper: Paper,
	view: Option<View>,
	tex: crate::shown::Shown,
	picture: Option<(usize, V2, TextureHandle)>,
}
impl Default for CanvasEditor {
	fn default() -> Self {
		// numbers of 3D views begin at 1
		static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1 << 32);
		CanvasEditor { id: N.fetch_add(1, std::sync::atomic::Ordering::Relaxed), o: Opts::default(), center: Vec2::ZERO, scale: 100.0, turn: 0.0, mirror: false, fit: true, seen: Id::NONE, paper: Paper::default(), view: None, tex: Default::default(), picture: None }
	}
}
const RULER: f32 = 18.0;
/// Pictures the drawing is traced from have this height when it lies in the scene.
const HEIGHT: f32 = 5.0;

fn new_drawing(cx: &mut Cx, screen: bool) {
	let r = &cx.s.doc.active_scene().render;
	let size = [r.width, r.height];
	cx.run("drawing.add", if screen { json!({ "screen": true, "name": "Graphics", "canvas": size }) } else { json!({}) });
}
/// A round number near `v`: 1, 2 or 5 times a power of ten.
fn step(v: f32) -> f32 {
	let p = 10f32.powf(v.max(1e-9).log10().floor());
	[1.0, 2.0, 5.0, 10.0].into_iter().map(|k| k * p).find(|k| *k >= v * 0.999).unwrap_or(10.0 * p)
}

impl CanvasEditor {
	fn flat(&self, rect: Rect) -> Flat {
		Flat { mid: rect.center(), center: self.center, scale: self.scale, turn: self.turn, mirror: self.mirror }
	}
	fn header(&mut self, cx: &mut Cx, ui: &mut Ui) {
		crate::widgets::bar(ui, |ui| self.head(cx, ui));
	}
	fn head(&mut self, cx: &mut Cx, ui: &mut Ui) {
		let now = sketch::active(cx);
		let mut l: Vec<(Id<Object>, String)> = cx.s.doc.objects.iter().filter(|o| o.1.data.is_some_and(|d| d.kind == DataKind::Drawing)).map(|o| (o.0, o.1.name.clone())).collect();
		l.sort_by(|a, b| a.1.cmp(&b.1));
		let name = now.and_then(|n| l.iter().find(|x| x.0 == n.0)).map_or(tr("No Drawing").to_string(), |x| x.1.clone());
		let mut to = None;
		crate::widgets::combo("drawing").width(120.0).selected_text(format!("{} {name}", icon::PENCIL)).show_ui(ui, |ui| {
			for (o, n) in &l {
				if ui.selectable_label(now.is_some_and(|x| x.0 == *o), n).clicked() {
					to = Some(n.clone());
				}
			}
		});
		if let Some(n) = to {
			cx.run("object.select", json!({ "objects": [n], "action": "set" }));
		}
		crate::widgets::menu(ui, icon::PLUS, |ui| {
			if ui.button(tr("Drawing in the Scene")).clicked() {
				new_drawing(cx, false);
			}
			if ui.button(tr("Drawing on the Screen")).on_hover_text(tr("Lies over the picture of the camera: titles, labels, graphics")).clicked() {
				new_drawing(cx, true);
			}
			if ui.button(tr("Import SVG")).clicked() {
				cx.invoke("svg.import");
			}
		});
		if now.is_some() {
			// what the menus run goes through the tools of this page
			cx.area = Some(sketch::area());
			for m in ["Stroke", "Shape", "Text", "Layer", "Frame", "Callout", "Motion"] {
				if menus::exists(cx, m) {
					crate::widgets::menu(ui, tr(m), |ui| ScrollArea::vertical().max_height(640.0).show(ui, |ui| menus::menu(cx, ui, m)));
				}
			}
			cx.area = None;
			if cx.asked.as_ref().is_some_and(|a| a.0 == sketch::area()) {
				cx.sketch.page = self.id;
			}
		}
		crate::widgets::menu(ui, tr("View"), |ui| {
			if ui.add(Button::new(tr("Show All")).shortcut_text(crate::widgets::key_names("Home"))).clicked() {
				self.fit = true;
			}
			if ui.add(Button::new(tr("Not Turned")).shortcut_text("Numpad 5")).clicked() {
				(self.turn, self.mirror) = (0.0, false);
			}
			crate::widgets::check(ui, &mut self.mirror, tr("Mirrored"));
			ui.separator();
			crate::widgets::check(ui, &mut self.o.paper, tr("Paper"));
			crate::widgets::check(ui, &mut self.o.rulers, tr("Rulers"));
			crate::widgets::check(ui, &mut self.o.guides, tr("Guides"));
			if ui.button(tr("Remove All Guides")).clicked() {
				cx.run("drawing.guides", json!({ "x": [], "y": [] }));
			}
			crate::widgets::check(ui, &mut cx.prefs.draw.grid, tr("Grid"));
			ui.separator();
			crate::widgets::check(ui, &mut self.o.toolbar, tr("Toolbar"));
			crate::widgets::check(ui, &mut self.o.sidebar, tr("Sidebar"));
		});
		ui.separator();
		crate::widgets::flip(ui, &mut cx.prefs.draw.snap, icon::MAGNET).on_hover_text(tr("Snap (hold Ctrl to invert)"));
		crate::widgets::flip(ui, &mut cx.prefs.draw.grid, icon::GRID_FOUR).on_hover_text(tr("Grid"));
		crate::widgets::flip(ui, &mut self.o.onion, icon::GHOST).on_hover_text(tr("Onion Skin"));
		let mut images = cx.s.doc.names(DataKind::Image);
		images.sort();
		let label = match self.behind(cx).as_str() { "" => tr("Paper"), "scene" => tr("Scene"), "render" => tr("Render"), n => n }.to_string();
		crate::widgets::combo("behind").width(90.0).selected_text(format!("{} {label}", icon::IMAGE)).show_ui(ui, |ui| {
			for (k, t) in [("", "Automatic"), ("paper", "Paper"), ("scene", "Scene"), ("render", "Render")] {
				ui.selectable_value(&mut self.o.behind, k.to_string(), tr(t));
			}
			for n in images {
				ui.selectable_value(&mut self.o.behind, n.clone(), n);
			}
		}).response.on_hover_text(tr("What shows behind the drawing"));
		if !self.behind(cx).is_empty() {
			ui.add(egui::DragValue::new(&mut self.o.behind_opacity).range(0.0..=1.0).speed(0.01));
		}
		crate::widgets::flip(ui, &mut self.o.sidebar, icon::SIDEBAR_SIMPLE).on_hover_text(tr("Sidebar"));
	}
	fn sidebar(&mut self, cx: &mut Cx, ui: &mut Ui, rect: Rect) {
		ui.painter().rect_filled(rect, 0.0, theme::PANEL);
		ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink2(V2::new(5.0, 4.0))), |ui| {
			ui.set_clip_rect(rect.intersect(ui.clip_rect()));
			ui.horizontal(|ui| {
				for (i, (t, tip)) in [(icon::PENCIL, "Tool"), (icon::STACK, "Layers"), (icon::BEZIER_CURVE, "Stroke"), (icon::SPARKLE, "Motion Graphics"), (icon::FRAME_CORNERS, "Canvas")].iter().enumerate() {
					if ui.add(Button::selectable(self.o.tab == i as u8, RichText::new(*t).size(16.0)).min_size(V2::new(40.0, 24.0))).on_hover_text(tr(tip)).clicked() {
						self.o.tab = i as u8;
					}
				}
			});
			ScrollArea::vertical().id_salt(("side", self.o.tab)).auto_shrink(false).show(ui, |ui| {
				ui.spacing_mut().item_spacing.y = 4.0;
				panels::show(cx, ui, [panels::TOOL, panels::LAYERS, panels::STROKE, panels::MOTION, panels::PAPER][self.o.tab.min(4) as usize]);
				ui.add_space(20.0);
			});
		});
	}

	// ---- looking around
	fn frame(&mut self, cx: &mut Cx, id: Id<Drawing>, rect: Rect) {
		let s = cx.placed();
		let Some(d) = s.doc.drawings.get(id) else { return };
		let (lo, hi) = if d.screen_space { (d.canvas * -0.5, d.canvas * 0.5) } else { r3d_2d::paint::bounds(&r3d_2d::eval::Ctx { world: Some(&s.world), ..r3d_2d::eval::Ctx::new(&s.doc, d, s.time) }).map_or((Vec2::new(-4.0, -2.25), Vec2::new(4.0, 2.25)), |b| (b.0.truncate(), b.1.truncate())) };
		let size = (hi - lo).max(Vec2::splat(1e-3));
		let room = rect.shrink(if self.o.rulers { 34.0 } else { 16.0 }).size();
		(self.center, self.turn, self.mirror) = ((lo + hi) * 0.5, 0.0, false);
		self.scale = (room.x / size.x).min(room.y / size.y).clamp(1e-4, 1e6);
	}
	fn navigate(&mut self, cx: &mut Cx, ui: &Ui, resp: &egui::Response, rect: Rect) {
		let (d, m, wheel, pinch, at) = ui.input(|i| {
			let w: f32 = i.events.iter().filter_map(|e| if let egui::Event::MouseWheel { unit, delta, .. } = e { Some(match unit { egui::MouseWheelUnit::Point => delta.y / 50.0, _ => delta.y }) } else { None }).sum();
			(i.pointer.delta(), i.modifiers, w, i.zoom_delta(), i.pointer.latest_pos().unwrap_or(rect.center()))
		});
		let f = self.flat(rect);
		let zoom = |me: &mut Self, k: f32, q: Pos2| {
			let was = me.flat(rect).from(q);
			me.scale = (me.scale * k).clamp(1e-4, 1e6);
			me.center += was - me.flat(rect).from(q);
		};
		let space = ui.input(|i| i.key_down(Key::Space));
		if resp.dragged_by(PointerButton::Middle) || space && resp.dragged_by(PointerButton::Primary) {
			ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
			if m.alt {
				let a = |p: Pos2| (p - rect.center()).angle();
				self.turn -= a(at) - a(at - d);
				cx.hint = format!("{}°", number(self.turn.to_degrees() as f64));
			} else if m.command {
				zoom(self, 1.0 - d.y * 0.006, ui.input(|i| i.pointer.press_origin()).unwrap_or(rect.center()));
			} else {
				self.center -= f.from(at) - f.from(at - d);
			}
		}
		if resp.contains_pointer() && !cx.sketch.wheel_taken() {
			let k = 1.2f32.powf(wheel) * pinch;
			if (k - 1.0).abs() > 1e-4 {
				zoom(self, k, at);
			}
		}
		if !resp.contains_pointer() || ui.text_edit_focused() || cx.sketch.typing() {
			return;
		}
		if cx.press("Home") {
			self.fit = true;
		}
		for (k, a) in [("Numpad4", 15.0f32), ("Numpad6", -15.0)] {
			if cx.press(k) {
				self.turn += a.to_radians();
			}
		}
		if cx.press("Numpad5") {
			(self.turn, self.mirror) = (0.0, false);
		}
		if cx.press("Numpad+") || cx.press("Ctrl+=") {
			zoom(self, 1.25, at);
		}
		if cx.press("Numpad-") || cx.press("Ctrl+-") {
			zoom(self, 0.8, at);
		}
		if cx.press("Ctrl+1") {
			// one point of the canvas is one pixel
			self.scale = 1.0 / ui.ctx().pixels_per_point();
		}
		if cx.press("N") {
			self.o.sidebar = !self.o.sidebar;
		}
		if cx.press("T") {
			self.o.toolbar = !self.o.toolbar;
		}
	}

	// ---- what lies behind
	/// Empty: paper. By itself a drawing on the screen shows the scene it lies on.
	fn behind(&self, cx: &Cx) -> String {
		match self.o.behind.as_str() {
			"paper" => String::new(),
			"" => {
				let screen = sketch::active(cx).and_then(|a| cx.s.doc.drawings.get(a.1)).is_some_and(|d| d.screen_space);
				if screen && r3d_eval::camera_at(&cx.s.doc, cx.time()) != Id::NONE { "scene".into() } else { String::new() }
			}
			b => b.into(),
		}
	}
	fn background(&mut self, cx: &mut Cx, ui: &Ui, p: &egui::Painter, pg: &Page, f: &Flat, behind: &str) {
		let tint = Color32::from_white_alpha((self.o.behind_opacity.clamp(0.0, 1.0) * 255.0) as u8);
		let canvas = cx.s.doc.drawings.get(pg.drawing).map_or(Vec2::ONE, |d| d.canvas);
		if behind == "scene" {
			self.behind_scene(cx, ui, p, pg, f, canvas, tint);
			return;
		}
		let (key, size, rgb) = if behind == "render" {
			let Some(r) = cx.job.as_ref().and_then(|j| j.progress.lock().picture.clone()) else {
				p.text(pg.rect.center_top() + V2::new(0.0, 30.0), Align2::CENTER_TOP, tr("F12 renders the picture"), FontId::proportional(12.0), theme::DIM);
				return;
			};
			(std::sync::Arc::as_ptr(&r) as usize, [r.width, r.height], Some(r.rgb.clone()))
		} else {
			let Some(i) = cx.s.doc.find::<Image>(behind) else { return };
			let key = cx.s.doc.stamp_of(i.into()) as usize;
			let x = cx.s.doc.images.get(i).unwrap();
			let rgb = if self.picture.as_ref().is_some_and(|p| p.0 == key) { None } else { super::image::rgb(x).map(std::sync::Arc::new) };
			(key, [x.width as usize, x.height as usize], rgb)
		};
		if self.picture.as_ref().is_none_or(|p| p.0 != key) {
			let Some(rgb) = rgb.filter(|r| r.len() == size[0] * size[1] * 3) else { return };
			let t = ui.ctx().load_texture("behind the canvas", ColorImage::from_rgb(size, &rgb), TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..TextureOptions::LINEAR });
			self.picture = Some((key, V2::new(size[0] as f32, size[1] as f32), t));
		}
		let Some((_, size, t)) = &self.picture else { return };
		let h = if pg.screen { canvas.y } else { HEIGHT };
		let half = Vec2::new(size.x / size.y.max(1.0) * h, h) * 0.5;
		quad(p, t.id(), f, -half, half, tint);
	}
	/// The scene as the camera sees it, or straight onto the plane of the drawing.
	#[allow(clippy::too_many_arguments)]
	fn behind_scene(&mut self, cx: &mut Cx, ui: &Ui, p: &egui::Painter, pg: &Page, f: &Flat, canvas: Vec2, tint: Color32) {
		let s = cx.scene();
		// the part of the drawing in sight, as an upright box
		let c = [pg.rect.left_top(), pg.rect.right_top(), pg.rect.right_bottom(), pg.rect.left_bottom()].map(|q| f.from(q));
		let (lo, hi) = c.iter().fold((Vec2::MAX, Vec2::MIN), |b, q| (b.0.min(*q), b.1.max(*q)));
		let (mid, size) = ((lo + hi) * 0.5, hi - lo);
		let lens = if pg.screen {
			let Some(l) = s.camera else {
				p.text(pg.rect.center_top() + V2::new(0.0, 30.0), Align2::CENTER_TOP, tr("The scene has no camera"), FontId::proportional(12.0), theme::DIM);
				return;
			};
			let h = canvas.y.max(1.0);
			window_lens(&l, cx.aspect(), mid / h, size / h)
		} else {
			let w = s.world.matrix(pg.object);
			let (_, r, k) = r3d_core::decompose(w);
			let far = 1000.0;
			let at = w.transform_point3(mid.extend(0.0)) + r.z_axis * far;
			Lens { kind: CameraKind::Orthographic, tan: size.x * 0.5 * k.x.abs(), shift: Vec2::ZERO, near: 0.1, far: far * 2.0, matrix: Mat4::from_translation(at) * Mat4::from_mat3(r), focus: far, aperture: 0.0, blades: 0, blade_rotation: 0.0, ratio: 1.0, ..Default::default() }
		};
		let k = f.scale * pg.ppp;
		let most = 4096.0 / (size.x.max(size.y) * k).max(1.0);
		let px = ((size.x * k * most.min(1.0)).round().max(1.0) as u32, (size.y * k * most.min(1.0)).round().max(1.0) as u32);
		let mut h = rustc_hash::FxHasher::default();
		(cx.s.doc.stamp(), s.time.to_bits(), px).hash(&mut h);
		lens.matrix.to_cols_array().iter().chain([&lens.tan, &lens.shift.x, &lens.shift.y]).for_each(|v| v.to_bits().hash(&mut h));
		let look = Look { outline: false, grid: 0.0, cavity: 0.5, ..Default::default() };
		let hidden = [pg.object].into_iter().collect();
		let v = self.view.get_or_insert_with(|| cx.draw.view(px));
		let i = Input { scene: &s, stamp: h.finish(), lens, size: px, look: &look, overlay: &Overlay::default(), edit: None, film: None, hidden: &hidden, behind: None };
		let r = if cx.patient { cx.draw.draw_all(v, &i).map(|()| false) } else { cx.draw.draw(v, &i) };
		match r {
			Ok(true) => ui.ctx().request_repaint(),
			Ok(false) => {}
			Err(e) => return cx.fail(format!("{e:#}")),
		}
		let id = self.tex.show(cx, &v.shown, v.epoch as u64, egui_wgpu::wgpu::FilterMode::Linear);
		quad(p, id, f, lo, hi, tint);
	}

	// ---- the page
	fn body(&mut self, cx: &mut Cx, ui: &mut Ui, rect: Rect, object: Id<Object>, id: Id<Drawing>) {
		let resp = ui.interact(rect, ui.scope_id().with("canvas"), Sense::click_and_drag());
		if self.seen != id {
			(self.seen, self.fit) = (id, true);
		}
		if std::mem::take(&mut self.fit) {
			self.frame(cx, id, rect);
		}
		self.navigate(cx, ui, &resp, rect);
		if std::mem::take(&mut self.fit) {
			self.frame(cx, id, rect);
		}
		let f = self.flat(rect);
		let ppp = ui.ctx().pixels_per_point();
		let d = cx.s.doc.drawings.get(id).unwrap();
		let pg = Page { id: self.id, rect, ppp, object, drawing: id, see: See::Flat(f), unit: sketch::unit(d), screen: d.screen_space };
		cx.sketch.pages.push(pg);
		if cx.sketch.work.is_none() && self.o.guides {
			self.grab_guide(cx, ui, &resp, &pg);
		}
		let hand = resp.dragged_by(PointerButton::Middle) || ui.input(|i| i.key_down(Key::Space));
		if !hand || cx.sketch.busy() {
			sketch::run(cx, ui, &resp, &pg, None);
		}
		if !resp.has_focus() && resp.contains_pointer() && resp.secondary_clicked() && cx.sketch.work.is_none() && !cx.muted {
			let at = ui.input(|i| i.pointer.latest_pos()).unwrap_or(rect.center());
			cx.popup = Some(("Stroke".into(), at));
		}

		// ---- the picture
		let s = cx.placed();
		let Some(d) = s.doc.drawings.get(id) else { return };
		let p = ui.painter_at(rect);
		p.rect_filled(rect, 0.0, theme::WELL);
		let behind = self.behind(cx);
		let with_paper = self.o.paper && behind.is_empty();
		if !behind.is_empty() {
			self.background(cx, ui, &p, &pg, &f, &behind);
		}
		let onion = self.o.onion && !cx.playing();
		let key = {
			let mut h = rustc_hash::FxHasher::default();
			(cx.s.doc.stamp(), s.time.to_bits(), id.idx, with_paper, onion).hash(&mut h);
			over::rect_bits(rect, &mut h);
			[f.center.x, f.center.y, f.scale, f.turn, ppp].iter().for_each(|v| v.to_bits().hash(&mut h));
			f.mirror.hash(&mut h);
			h.finish()
		};
		let (w, h) = pg.size();
		let camera = r3d_2d::commands::sight(&s.doc, &s.world, d, s.time);
		let k = r3d_2d::Canvas { paper: with_paper, onion, camera, turn: f.turn, mirror: f.mirror, ..r3d_2d::Canvas::new(w, h, f.center, f.scale * ppp) };
		let (doc, now) = (s.clone(), cx.patient);
		self.paper.update(ui.ctx(), "canvas", key, Some(f), rect, now, move || r3d_2d::paint_drawing(&doc.doc, id, object, doc.time, &k));
		self.paper.draw(&p, Some(f), rect);
		if cx.sketch.page == self.id {
			cx.sketch.late = !self.paper.ready(key);
		}
		if self.paper.ready(key)
			&& let Some(c) = self.paper.colors()
		{
			cx.sketch.colors.insert(self.id, c);
		}
		// ---- the edge of the canvas
		if d.screen_space {
			let c = d.canvas * 0.5;
			let q = [Vec2::new(-c.x, -c.y), Vec2::new(c.x, -c.y), c, Vec2::new(-c.x, c.y)].map(|q| f.to(q));
			let far = |a: Pos2, b: Pos2| a + (a - b).normalized() * 1e4;
			let dark = Color32::from_black_alpha(120);
			for i in 0..4 {
				// what lies outside each side, up to the next side's line
				let (a, b, z) = (q[i], q[(i + 1) % 4], q[(i + 3) % 4]);
				let out = (a - z).normalized() * 1e4;
				p.add(Shape::convex_polygon(vec![a, far(b, a), far(b, a) + out, a + out], dark, Line::NONE));
			}
			p.add(Shape::closed_line(q.to_vec(), Line::new(1.0, theme::DIM)));
		}
		if cx.prefs.draw.grid {
			grid(&p, &f, rect, cx.prefs.draw.grid_step * pg.unit);
		}
		if self.o.guides {
			let (x, y) = r3d_2d::commands::palette::guides(d);
			let e = 1e5 / f.scale;
			let l = x.iter().map(|x| [Vec2::new(*x, -e), Vec2::new(*x, e)]).chain(y.iter().map(|y| [Vec2::new(-e, *y), Vec2::new(e, *y)]));
			for [a, b] in l {
				p.line_segment(clip(f.to(a), f.to(b), rect), Line::new(1.0, GUIDE.gamma_multiply(0.8)));
			}
		}
		over::overlay(cx, ui, &resp, &p, &pg);
		if self.o.rulers {
			self.rulers(cx, ui, &pg, &f);
		}
		// ---- texts
		let at = resp.hover_pos().map(|q| f.from(q)).map_or(String::new(), |q| format!("   X {}  Y {}", number(q.x as f64), number(q.y as f64)));
		let zoom = if d.screen_space { format!("{:.0} %", f.scale * ppp * 100.0) } else { format!("{} px", number((f.scale * ppp) as f64)) };
		let turn = if f.turn == 0.0 { String::new() } else { format!("   {:.0}°", f.turn.to_degrees()) };
		let note = p.layout_no_wrap(format!("{zoom}{turn}   {} {}{at}", tr("Frame"), number(cx.time())), FontId::proportional(11.5), theme::TEXT);
		for (i, (_, e)) in s.errors.iter().filter(|e| e.0 == object).take(3).enumerate() {
			p.text(rect.center_top() + V2::new(0.0, 26.0 + i as f32 * 15.0), Align2::CENTER_TOP, format!("{} {}", icon::WARNING, message(e)), FontId::proportional(11.5), theme::ERROR);
		}
		let mut r = rect.shrink(4.0);
		if self.o.rulers {
			r.min += V2::splat(RULER);
		}
		let mut low = rect.bottom() - 6.0;
		let left = rect.left() + if self.o.rulers { RULER + 6.0 } else { 6.0 };
		if self.o.toolbar {
			let t = panels::toolbar(cx, ui, r, Pos2::new(r.center().x, r.bottom() - 4.0));
			if t.left() < r.left() + 270.0 {
				r.max.y = t.top() + 14.0;
			}
			if t.left() < left + note.size().x + 24.0 {
				low = t.top() - 6.0;
			}
		}
		// on its own ground: paper is as light as the words
		let q = Rect::from_min_size(Pos2::new(left, low - 20.0), V2::new(note.size().x + 14.0, 20.0));
		p.rect_filled(q, theme::ROUND, theme::FLOAT.gamma_multiply(0.8));
		p.galley(q.center() - note.size() * 0.5, note, theme::TEXT);
		if cx.sketch.page == self.id && cx.sketch.work.is_none() && !cx.sketch.typing() {
			r.max.y = r.max.y.min(q.top() - 4.0);
			menus::adjust(cx, ui, r);
		}
	}
	/// A guide under the pointer can be pulled away, off the page to remove it.
	fn grab_guide(&self, cx: &mut Cx, ui: &Ui, resp: &egui::Response, pg: &Page) {
		let Some(at) = resp.hover_pos().filter(|_| cx.prefs.draw.tool == "select") else { return };
		if cx.sketch.part(pg, at).is_some() {
			return;
		}
		let (Some(d), Some(q)) = (cx.s.doc.drawings.get(pg.drawing), pg.from(at)) else { return };
		let (x, y) = r3d_2d::commands::palette::guides(d);
		let near = 3.5 * pg.px(q);
		let hit = x.iter().position(|v| (v - q.x).abs() < near).map(|i| (0, i)).or(y.iter().position(|v| (v - q.y).abs() < near).map(|i| (1, i)));
		let Some((k, i)) = hit else { return };
		ui.ctx().set_cursor_icon(if k == 0 { CursorIcon::ResizeHorizontal } else { CursorIcon::ResizeVertical });
		if ui.input(|i| i.pointer.primary_pressed()) && !cx.muted {
			cx.sketch.page = pg.id;
			cx.sketch.work = Some(Work::new(pg.id, sketch::Kind::Guide(k, Some(i)), at));
		}
	}
	/// Numbers along the top and the left side. Guides are pulled out of them.
	fn rulers(&self, cx: &mut Cx, ui: &mut Ui, pg: &Page, f: &Flat) {
		let r = pg.rect;
		let top = Rect::from_min_max(r.min, Pos2::new(r.right(), r.top() + RULER));
		let left = Rect::from_min_max(Pos2::new(r.left(), r.top() + RULER), Pos2::new(r.left() + RULER, r.bottom()));
		let p = ui.painter_at(r);
		for (k, bar) in [(1, top), (0, left)] {
			p.rect_filled(bar, 0.0, theme::HEADER);
			let s = ui.interact(bar, ui.scope_id().with(("ruler", k)), Sense::click_and_drag());
			if s.hovered() {
				ui.ctx().set_cursor_icon(if k == 1 { CursorIcon::ResizeVertical } else { CursorIcon::ResizeHorizontal });
			}
			if s.drag_started_by(PointerButton::Primary) && cx.sketch.work.is_none() {
				cx.sketch.page = pg.id;
				cx.sketch.work = Some(Work::new(pg.id, sketch::Kind::Guide(k, None), r.min));
			}
		}
		if f.turn != 0.0 || f.mirror {
			return;
		}
		let big = step(64.0 / f.scale);
		let thin = Line::new(1.0, theme::DIM);
		let (a, b) = (f.from(r.left_bottom()), f.from(r.right_top()));
		let small = FontId::proportional(9.0);
		let hot = ui.input(|i| i.pointer.latest_pos()).filter(|q| r.contains(*q));
		for i in (a.x / big).floor() as i64..=(b.x / big).ceil() as i64 {
			let v = i as f32 * big;
			let x = f.to(Vec2::new(v, 0.0)).x;
			p.vline(x, r.top()..=r.top() + RULER, thin);
			p.text(Pos2::new(x + 3.0, r.top() + 1.0), Align2::LEFT_TOP, number(v as f64), small.clone(), theme::DIM);
			for j in 1..5 {
				p.vline(x + big * f.scale * j as f32 / 5.0, r.top() + RULER - 5.0..=r.top() + RULER, thin);
			}
		}
		for i in (a.y / big).floor() as i64..=(b.y / big).ceil() as i64 {
			let v = i as f32 * big;
			let y = f.to(Vec2::new(0.0, v)).y;
			if y > r.top() + RULER {
				p.hline(r.left()..=r.left() + RULER, y, thin);
				let g = p.layout_no_wrap(number(v as f64), small.clone(), theme::DIM);
				p.add(egui::epaint::TextShape::new(Pos2::new(r.left() + 1.0, y - 3.0), g, theme::DIM).with_angle(-std::f32::consts::FRAC_PI_2));
			}
			for j in 1..5 {
				let y = y - big * f.scale * j as f32 / 5.0;
				if y > r.top() + RULER {
					p.hline(r.left() + RULER - 5.0..=r.left() + RULER, y, thin);
				}
			}
		}
		if let Some(q) = hot {
			p.vline(q.x, r.top()..=r.top() + RULER, Line::new(1.0, theme::ACTIVE));
			p.hline(r.left()..=r.left() + RULER, q.y, Line::new(1.0, theme::ACTIVE));
		}
		p.rect_filled(Rect::from_min_size(r.min, V2::splat(RULER)), 0.0, theme::HEADER);
	}
}
/// A picture over a box of the drawing, turned with it.
fn quad(p: &egui::Painter, t: egui::TextureId, f: &Flat, lo: Vec2, hi: Vec2, tint: Color32) {
	let mut m = Mesh::with_texture(t);
	for (q, uv) in [(Vec2::new(lo.x, hi.y), (0.0, 0.0)), (hi, (1.0, 0.0)), (Vec2::new(hi.x, lo.y), (1.0, 1.0)), (lo, (0.0, 1.0))] {
		m.vertices.push(egui::epaint::Vertex { pos: f.to(q), uv: Pos2::new(uv.0, uv.1), color: tint });
	}
	m.indices.extend([0, 1, 2, 0, 2, 3]);
	p.add(Shape::mesh(m));
}
fn grid(p: &egui::Painter, f: &Flat, rect: Rect, by: f32) {
	let mut by = by.max(1e-6);
	while by * f.scale < 7.0 {
		by *= 5.0;
	}
	let c = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()].map(|q| f.from(q));
	let (lo, hi) = c.iter().fold((Vec2::MAX, Vec2::MIN), |b, q| (b.0.min(*q), b.1.max(*q)));
	for k in 0..2 {
		for i in (lo[k] / by).floor() as i64..=(hi[k] / by).ceil() as i64 {
			let v = i as f32 * by;
			let (a, b) = if k == 0 { (Vec2::new(v, lo.y), Vec2::new(v, hi.y)) } else { (Vec2::new(lo.x, v), Vec2::new(hi.x, v)) };
			// readable on white paper and on black
			let c = Color32::from_rgba_unmultiplied(110, 130, 160, if i == 0 { 170 } else if i % 5 == 0 { 100 } else { 45 });
			p.line_segment([f.to(a), f.to(b)], Line::new(1.0, c));
		}
	}
}

impl Editor for CanvasEditor {
	fn rest(&mut self) {
		(self.view, self.tex) = (None, Default::default());
	}
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		self.header(cx, ui);
		let mut rect = ui.available_rect_before_wrap();
		if self.o.sidebar && rect.width() > 420.0 && sketch::active(cx).is_some() {
			let side = Rect::from_min_max(Pos2::new(rect.right() - 256.0, rect.top()), rect.max);
			rect.max.x = side.left();
			self.sidebar(cx, ui, side);
		}
		if rect.width() < 8.0 || rect.height() < 8.0 {
			return;
		}
		if let Some((o, d)) = sketch::active(cx) {
			return self.body(cx, ui, rect, o, d);
		}
		ui.painter().rect_filled(rect, 0.0, theme::WELL);
		ui.scope_builder(egui::UiBuilder::new().max_rect(Rect::from_center_size(rect.center(), V2::new(320.0, 150.0))), |ui| {
			ui.vertical_centered(|ui| {
				ui.label(RichText::new(tr("Select a drawing, or make a new one")).color(theme::DIM));
				ui.add_space(8.0);
				if ui.add_sized([230.0, 26.0], Button::new(format!("{}  {}", icon::PENCIL, tr("Drawing in the Scene")))).clicked() {
					new_drawing(cx, false);
				}
				if ui.add_sized([230.0, 26.0], Button::new(format!("{}  {}", icon::MONITOR, tr("Drawing on the Screen")))).clicked() {
					new_drawing(cx, true);
				}
				if ui.add_sized([230.0, 26.0], Button::new(format!("{}  {}", icon::FILE_SVG, tr("Import SVG")))).clicked() {
					cx.invoke("svg.import");
				}
			});
		});
	}
	fn save(&self) -> Json {
		serde_json::to_value(&self.o).unwrap_or_default()
	}
	fn load(&mut self, j: &Json) {
		if let Ok(o) = serde_json::from_value(j.clone()) {
			self.o = o;
		}
	}
}
