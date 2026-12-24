//! Motion tracking: a film with the points that are followed through it, the camera that took it, and how well both fit.
use super::Editor;
use crate::widgets::RightMenu as _;
use super::dopesheet::{header, hint, menu_bar, toggle};
use super::film::{Film, is_film};
use super::image::Canvas;
use super::timeline::{self, Scale};
use crate::cx::{Cx, Held};
use crate::flat::{Band, Caught};
use crate::i18n::{message, tr, trf};
use crate::menus::{self, Entry};
use crate::props;
use crate::theme;
use egui::{Align2, Color32, CursorIcon, FontId, Mesh, PointerButton, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2};
use egui_phosphor::regular as icon;
use r3d_core::reflect::seg;
use r3d_core::{Document, Id, Image, Mode, Track, Tracking};
use r3d_track::commands::{film, seen};
use serde_json::{Value as Json, json};

const ALL: Rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
const FOOT: f32 = 86.0;
const GOOD: Color32 = Color32::from_rgb(96, 200, 110);
const BAD: Color32 = Color32::from_rgb(236, 80, 70);

/// Points are being moved.
struct Grab {
	before: (Document, Mode),
	/// way of the pointer, slow parts counted as such
	way: Vec2,
	last: Pos2,
	/// the button is held; otherwise a click ends it
	hold: bool,
	/// points on the screen for the whole picture
	size: Vec2,
	names: Vec<String>,
}
/// Where the points are in the graph below, made anew when something changes.
#[derive(Default)]
struct Sums {
	key: (u64, i32),
	/// how many points are seen, per picture from the first on
	count: Vec<u16>,
	most: u16,
}
pub struct ClipEditor {
	/// name of the film; empty = the one that is tracked
	name: String,
	canvas: Canvas,
	film: Film,
	band: Band,
	grab: Option<Grab>,
	/// what is drawn over the picture
	squares: bool,
	search: bool,
	paths: bool,
	names: bool,
	/// where the points should be by the solution
	found: bool,
	/// the active point stays in the middle
	hold: bool,
	/// new points go to the nearest corner
	snap: bool,
	side: bool,
	graph: bool,
	scale: Scale,
	framed: Option<(Id<Image>, i32)>,
	sums: Sums,
	/// names of the points the floor is laid through and so on, as they were chosen
	between: f64,
}
impl Default for ClipEditor {
	fn default() -> Self {
		ClipEditor { name: String::new(), canvas: Canvas::default(), film: Film::default(), band: Band::default(), grab: None, squares: true, search: false, paths: true, names: false, found: true, hold: false, snap: true, side: true, graph: true, scale: Scale { left: 0.0, px: 4.0 }, framed: None, sums: Sums::default(), between: 1.0 }
	}
}
const TRACK: &[Entry] = &[
	Entry::Do("", "track.auto", ""),
	Entry::Do("", "track.detect", ""),
	Entry::Line,
	Entry::Do("", "track.follow", ""),
	Entry::Do("Follow Backwards", "track.follow", r#"{"backwards":true,"go":true}"#),
	Entry::Line,
	Entry::Do("Clear What Follows", "track.clear", r#"{"side":"after"}"#),
	Entry::Do("Clear What Was Before", "track.clear", r#"{"side":"before"}"#),
	Entry::Do("Hidden Here", "track.marker", r#"{"off":true}"#),
	Entry::Do("Remove Marker", "track.marker", r#"{"remove":true}"#),
	Entry::Line,
	Entry::Do("Lock", "track.set", r#"{"values":{"locked":true}}"#),
	Entry::Do("Unlock All", "track.set", r#"{"tracks":["*"],"values":{"locked":false}}"#),
	Entry::Do("Hide", "track.set", r#"{"values":{"hide":true}}"#),
	Entry::Do("Show All", "track.set", r#"{"tracks":["*"],"values":{"hide":false}}"#),
	Entry::Line,
	Entry::Do("", "track.join", ""),
	Entry::Do("", "track.clean", ""),
	Entry::Do("", "track.delete", ""),
	Entry::Line,
	Entry::Do("", "track.solve", ""),
	Entry::Do("", "track.orient", ""),
	Entry::Do("", "track.to_scene", ""),
	Entry::Line,
	Entry::Rest("Track"),
];
pub fn register() {
	menus::register_menus("", &[("Track", TRACK)]);
}
/// From green to red.
fn grade(error: f32) -> Color32 {
	props::blend(GOOD, BAD, (error / 2.0).clamp(0.0, 1.0))
}
fn tint(t: &Track) -> Color32 {
	let c = t.color;
	Color32::from_rgb((c.x * 255.0) as u8, (c.y * 255.0) as u8, (c.z * 255.0) as u8)
}

impl ClipEditor {
	fn find(&self, cx: &Cx) -> Option<Id<Image>> {
		let d = &cx.s.doc;
		d.find::<Image>(&self.name).filter(|i| is_film(d.get(*i).unwrap())).or_else(|| film(d, "").ok()).or_else(|| d.images.iter().find(|i| is_film(i.1)).map(|i| i.0))
	}
	/// Run a command on this film.
	fn run(&self, cx: &mut Cx, clip: &str, id: &str, mut p: Json) -> Option<Json> {
		p["clip"] = json!(clip);
		cx.run(id, p)
	}
	fn open(&mut self, cx: &mut Cx) {
		if let Some(p) = crate::dialog::Files::new(tr("Films and pictures")).filter(tr("Films and pictures"), &["mp4", "mov", "mkv", "avi", "webm", "m4v", "wmv", "png", "jpg", "jpeg", "tif", "tiff", "exr"]).open() {
			self.take(cx, &p);
		}
	}
	fn take(&mut self, cx: &mut Cx, p: &std::path::Path) {
		// one picture of many stands for all of them
		if let Some(r) = cx.run("image.open", json!({ "path": p, "sequence": !r3d_core::file::reels().is_some_and(|r| (r.is_film)(p)) })) {
			self.name = r["image"].as_str().unwrap_or("").into();
			(self.canvas.fit, self.framed) = (true, None);
		}
	}
	fn head(&mut self, cx: &mut Cx, ui: &mut Ui, clip: Option<(&str, i32)>) {
		let owner = ui.scope_id().with("clip");
		header(ui, |ui| {
			let mut l: Vec<String> = cx.s.doc.images.iter().filter(|i| is_film(i.1)).map(|i| i.1.name.clone()).collect();
			l.sort();
			crate::widgets::combo("film").width(150.0).selected_text(clip.map_or(tr("No Film").to_string(), |c| c.0.to_string())).show_ui(ui, |ui| {
				for n in l {
					if ui.selectable_label(clip.is_some_and(|c| c.0 == n), &n).clicked() {
						(self.name, self.canvas.fit, self.framed) = (n, true, None);
					}
				}
			});
			if crate::widgets::icon_button(ui, icon::FOLDER_OPEN, false).on_hover_text(tr("Open a film, or the first of numbered pictures")).clicked() {
				self.open(cx);
			}
			let Some((clip, _)) = clip else { return };
			menu_bar(cx, ui, owner, &[("Track", "Track")]);
			ui.separator();
			let one = cx.time();
			for (i, tip, p) in [
				(icon::SKIP_BACK, "Follow to the beginning (Shift+Ctrl+T)", json!({ "backwards": true, "go": true })),
				(icon::CARET_LEFT, "Follow one frame back (Alt+Left)", json!({ "to": one - 1.0, "go": true })),
				(icon::CARET_RIGHT, "Follow one frame on (Alt+Right)", json!({ "to": one + 1.0, "go": true })),
				(icon::SKIP_FORWARD, "Follow to the end (Ctrl+T)", json!({ "go": true })),
			] {
				if ui.button(i).on_hover_text(tr(tip)).clicked() {
					self.run(cx, clip, "track.follow", p);
				}
			}
			ui.separator();
			toggle(ui, &mut self.squares, icon::BOUNDING_BOX, "The square round a point that is compared");
			toggle(ui, &mut self.search, icon::FRAME_CORNERS, "How far a point is searched for");
			toggle(ui, &mut self.paths, icon::PATH, "Ways of the points");
			toggle(ui, &mut self.names, icon::TAG, "Names");
			toggle(ui, &mut self.found, icon::CROSSHAIR_SIMPLE, "Where the points should be by the camera that was found");
			ui.separator();
			toggle(ui, &mut self.snap, icon::MAGNET, "New points go to the nearest corner");
			toggle(ui, &mut self.hold, icon::LOCK_SIMPLE, "Keep the active point in the middle (L)");
			toggle(ui, &mut self.graph, icon::CHART_LINE, "Errors and number of points over time");
			toggle(ui, &mut self.side, icon::SIDEBAR_SIMPLE, "Settings (N)");
			if crate::widgets::icon_button(ui, icon::CORNERS_OUT, false).on_hover_text(tr("Fit (Home)")).clicked() {
				self.canvas.fit = true;
			}
		});
	}
	fn keys(&mut self, cx: &mut Cx, clip: &str, at: Pos2, size: Vec2) {
		let now = cx.time();
		for (k, id, p) in [
			("Shift+Ctrl+T", "track.follow", json!({ "backwards": true, "go": true })),
			("Ctrl+T", "track.follow", json!({ "go": true })),
			("Alt+ArrowRight", "track.follow", json!({ "to": now + 1.0, "go": true })),
			("Alt+ArrowLeft", "track.follow", json!({ "to": now - 1.0, "go": true })),
			("Alt+T", "track.clear", json!({ "side": "after" })),
			("Shift+T", "track.clear", json!({ "side": "before" })),
			("Shift+Alt+T", "track.clear", json!({ "side": "all" })),
			("Shift+D", "track.marker", json!({ "off": true })),
			("Shift+X", "track.marker", json!({ "remove": true })),
			("A", "track.select", json!({ "mode": "all" })),
			("Alt+A", "track.select", json!({ "mode": "none" })),
			("H", "track.set", json!({ "values": { "hide": true } })),
			("Alt+H", "track.set", json!({ "tracks": ["*"], "values": { "hide": false } })),
			("Ctrl+L", "track.set", json!({ "values": { "locked": true } })),
			("Alt+Ctrl+L", "track.set", json!({ "values": { "locked": false } })),
		] {
			if cx.press(k) {
				self.run(cx, clip, id, p);
			}
		}
		if cx.press("N") {
			self.side = !self.side;
		}
		if cx.press("L") {
			self.hold = !self.hold;
		}
		if cx.press("B") {
			self.band.box_next();
		}
		if cx.press("C") {
			self.band.circle();
		}
		if cx.press("G") {
			self.begin(cx, clip, at, size, false);
		}
	}
	/// Begin to move the selected points.
	fn begin(&mut self, cx: &mut Cx, clip: &str, at: Pos2, size: Vec2, hold: bool) {
		let Some(i) = cx.s.doc.find::<Image>(clip).and_then(|i| cx.s.doc.get(i)) else { return };
		let names: Vec<String> = i.tracking.tracks.iter().filter(|t| t.selected && !t.hide && !t.locked).map(|t| t.name.clone()).collect();
		if names.is_empty() {
			return cx.say(tr("Select a point first; Ctrl and a click set a new one"));
		}
		cx.commit();
		cx.play(false, false);
		self.grab = Some(Grab { before: cx.s.snapshot(), way: Vec2::ZERO, last: at, hold, size, names });
	}
	/// One frame of moving. True while it goes on.
	fn moving(&mut self, cx: &mut Cx, ui: &Ui, clip: &str, px: Vec2) -> bool {
		let Some(mut g) = self.grab.take() else { return false };
		let (pos, shift, click, right, up) = ui.input(|i| (i.pointer.latest_pos(), i.modifiers.shift, i.pointer.primary_pressed(), i.pointer.secondary_pressed(), i.pointer.primary_released()));
		if let Some(p) = pos {
			// a point is meant to a tenth of a pixel
			g.way += (p - g.last) * if shift { 0.1 } else { 1.0 };
			g.last = p;
		}
		let (mut done, mut stop) = ((click && !g.hold) || (up && g.hold), right);
		for p in std::mem::take(&mut cx.presses) {
			match p.key {
				egui::Key::Escape => stop = true,
				egui::Key::Enter | egui::Key::Space => done = true,
				_ => {}
			}
		}
		cx.held = None;
		cx.s.restore(g.before.clone());
		if stop {
			cx.muted = right;
			return true;
		}
		let by = Vec2::new(g.way.x / g.size.x, -g.way.y / g.size.y);
		let p = json!({ "clip": clip, "tracks": g.names, "frame": cx.time(), "offset": [by.x, by.y] });
		if done {
			if g.way != Vec2::ZERO {
				cx.run("track.marker", p);
			}
			return true;
		}
		if let Err(e) = cx.s.quiet("track.marker", p) {
			cx.fail(format!("{e:#}"));
		}
		let d = by * px;
		cx.hint = format!("X {:.2}  Y {:.2} px      {}", d.x, d.y, tr("Shift: ten times finer, Enter: confirm, Esc: cancel"));
		cx.held = Some(Held { alive: true, before: g.before.clone() });
		self.grab = Some(g);
		ui.ctx().request_repaint();
		ui.ctx().set_cursor_icon(CursorIcon::Move);
		true
	}
	fn update(&mut self, stamp: u64, t: &Tracking, n: i32) {
		if self.sums.key == (stamp, n) {
			return;
		}
		let mut c = vec![0u16; n.max(1) as usize];
		for t in t.tracks.iter() {
			for m in t.markers.iter().filter(|m| !m.off && m.frame >= 1 && m.frame <= n) {
				c[m.frame as usize - 1] += 1;
			}
		}
		self.sums = Sums { key: (stamp, n), most: c.iter().copied().max().unwrap_or(0), count: c };
	}
	/// Number of points and errors over time; clicking moves the playhead.
	fn foot(&mut self, cx: &mut Cx, ui: &mut Ui, r: Rect, i: &Image) {
		let ruler = Rect::from_min_max(r.min, Pos2::new(r.right(), r.top() + 17.0));
		let body = Rect::from_min_max(ruler.left_bottom(), r.max);
		let (first, n) = (i.frame_start as f64, i.frame_count.max(1));
		let resp = ui.interact(r, ui.scope_id().with("graph"), Sense::click_and_drag());
		if !cx.busy() {
			self.scale.navigate(ui, &resp);
			if resp.contains_pointer() && cx.press("Home") {
				self.scale.fit(body, first, first + n as f64);
			}
			timeline::scrub(cx, ui, &resp, &self.scale, false);
		}
		ui.painter().rect_filled(body, 0.0, theme::BG);
		self.scale.ruler(ui, ruler, body, (i.frame_start, i.frame_start + n - 1));
		let p = ui.painter_at(r);
		let t = &i.tracking;
		// ---- how many points there are
		let (h, most) = (body.height() - 8.0, self.sums.most.max(8) as f32);
		let mut m = Mesh::default();
		for (k, c) in self.sums.count.iter().enumerate() {
			let x = self.scale.x(body, first + k as f64);
			if x > body.right() || x + (self.scale.px as f32) < body.left() || *c == 0 {
				continue;
			}
			// fewer than eight are not enough for a camera
			let c1 = if *c < 8 { Color32::from_rgb(120, 60, 56) } else { Color32::from_rgb(52, 66, 90) };
			m.add_colored_rect(Rect::from_min_max(Pos2::new(x, body.bottom() - h * *c as f32 / most), Pos2::new(x + (self.scale.px as f32).max(1.0), body.bottom())), c1);
		}
		p.add(m);
		// ---- where the active one is known
		if let Some(a) = t.find(&t.active) {
			let mut last: Option<(i32, i32)> = None;
			let line = |a: i32, b: i32| p.hline(self.scale.x(body, first + a as f64 - 1.0)..=self.scale.x(body, first + b as f64), body.top() + 4.0, Stroke::new(3.0, theme::ACTIVE));
			for m in t.tracks[a].markers.iter().filter(|m| !m.off) {
				match &mut last {
					Some(l) if l.1 + 1 == m.frame => l.1 = m.frame,
					_ => {
						if let Some(l) = last.replace((m.frame, m.frame)) {
							line(l.0, l.1);
						}
					}
				}
			}
			if let Some(l) = last {
				line(l.0, l.1);
			}
		}
		// ---- the errors of the camera: the upper edge is four times the mean
		if t.solved {
			let top = (t.error * 4.0).max(0.5);
			let y = |e: f32| body.bottom() - (e / top).min(1.0) * h;
			let l: Vec<Pos2> = t.cameras.iter().map(|c| Pos2::new(self.scale.x(body, first + c.frame as f64 - 0.5), y(c.error))).filter(|q| q.x > body.left() - 50.0 && q.x < body.right() + 50.0).collect();
			p.hline(body.x_range(), y(t.error), Stroke::new(1.0, Color32::from_white_alpha(40)));
			p.add(Shape::line(l, Stroke::new(1.5, grade(t.error))));
			p.text(body.right_top() + Vec2::new(-6.0, 9.0), Align2::RIGHT_TOP, trf("{} px at the top", &[&format!("{top:.1}")]), FontId::proportional(10.5), theme::DIM);
		}
		if let Some(q) = resp.hover_pos() {
			let f = self.scale.frame(body, q.x).floor();
			let k = (f - first) as i64;
			if k >= 0 && k < n as i64 {
				let e = t.camera(k as i32 + 1).map_or(String::new(), |c| format!("   {:.2} px", c.error));
				p.text(body.left_top() + Vec2::new(6.0, 9.0), Align2::LEFT_TOP, format!("{f}   {}{e}", trf("{} points", &[&self.sums.count.get(k as usize).copied().unwrap_or(0)])), FontId::proportional(10.5), theme::TEXT);
			}
		}
		self.scale.playhead(ui, ruler, body, cx.time());
	}
	/// Settings of the active point, the lens, and what was found.
	fn panel(&mut self, cx: &mut Cx, ui: &mut Ui, id: Id<Image>, tex: Option<egui::TextureId>, frame: i32) {
		let i = cx.s.doc.get(id).unwrap();
		let (clip, t, size) = (i.name.clone(), i.tracking.clone(), Vec2::new(i.width.max(1) as f32, i.height.max(1) as f32));
		let root = format!("images/{}/tracking", seg(&clip));
		let active = t.find(&t.active);
		props::panel(ui, "Camera", true, |ui| {
			let w = ui.available_width();
			let wide = |ui: &mut Ui, t: &str, tip: &str| ui.add_sized([w, 22.0], egui::Button::new(t)).on_hover_text(tr(tip)).clicked();
			if wide(ui, &format!("{}  {}", icon::MAGIC_WAND, tr("Track Everything")), "Find points in a film, follow them from beginning to end, and work out the camera that took it. track.to_scene then brings the camera into the scene.") {
				self.run(cx, &clip, "track.auto", json!({}));
			}
			if wide(ui, &format!("{}  {}", icon::VIDEO_CAMERA, tr("Solve Camera")), "Work out where the camera was in every picture of a film, its lens, and where the tracked points lie in space.") {
				self.run(cx, &clip, "track.solve", json!({ "distortion": t.distortion != glam::Vec3::ZERO }));
			}
			if t.solved {
				ui.horizontal(|ui| {
					ui.label(tr("Error"));
					ui.colored_label(grade(t.error), format!("{:.2} px", t.error)).on_hover_text(tr("Mean distance between where the points are and where they should be, in pixels"));
					ui.label(egui::RichText::new(trf("{} of {} points", &[&t.tracks.iter().filter(|t| t.solved).count(), &t.tracks.len()])).color(theme::DIM));
				});
				if wide(ui, &format!("{}  {}", icon::CUBE, tr("Set Up Scene")), "Bring the camera of a solved film into the scene, with the film behind it and the tracked points as a mesh. Things put into the scene then stay in their place in the film.") {
					self.run(cx, &clip, "track.to_scene", json!({}));
				}
			}
			props::rows(cx, ui, &root, &["sensor_width", "lens", "center", "distortion"]);
		});
		if t.solved {
			props::panel(ui, "Orientation", true, |ui| {
				let chosen: Vec<String> = t.tracks.iter().filter(|t| t.selected && t.solved).map(|t| t.name.clone()).collect();
				let w = (ui.available_width() - ui.spacing().item_spacing.x) * 0.5;
				let mut p = None;
				ui.horizontal_wrapped(|ui| {
					for (on, t, tip, v) in [
						(true, "By Itself", "Lay the floor where most points lie", json!({ "auto": true })),
						(chosen.len() >= 3, "Floor", "The selected points lie on the floor: three or more", json!({ "floor": chosen })),
						(chosen.len() == 1, "Origin", "The selected point is the middle of the scene", json!({ "origin": chosen.first() })),
						(chosen.len() == 1, "X Axis", "The X axis goes through the selected point", json!({ "x_axis": chosen.first() })),
						(chosen.len() == 1, "Y Axis", "The Y axis goes through the selected point", json!({ "y_axis": chosen.first() })),
					] {
						if ui.add_enabled(on, egui::Button::new(tr(t)).min_size(Vec2::new(w, 20.0))).on_hover_text(tr(tip)).on_disabled_hover_text(tr(tip)).clicked() {
							p = Some(v);
						}
					}
				});
				ui.horizontal(|ui| {
					props::Num { min: Some(0.0001), ..props::Num::default() }.show(ui, &mut self.between, w);
					if ui.add_enabled(chosen.len() == 2, egui::Button::new(tr("Distance")).min_size(Vec2::new(w, 20.0))).on_hover_text(tr("The two selected points are this far apart")).on_disabled_hover_text(tr("The two selected points are this far apart")).clicked() {
						p = Some(json!({ "between": chosen, "distance": self.between }));
					}
				});
				if let Some(p) = p {
					self.run(cx, &clip, "track.orient", p);
				}
			});
		}
		let Some(a) = active else { return };
		let k = &t.tracks[a];
		props::panel(ui, "Point", true, |ui| {
			// what is compared, large
			if let (Some(tex), Some(m)) = (tex, k.at(frame)) {
				let w = ui.available_width().min(240.0);
				let (r, resp) = ui.allocate_exact_size(Vec2::splat(w), Sense::click_and_drag());
				let half = k.pattern * 0.75;
				let c = Pos2::new(m.at.x, 1.0 - m.at.y);
				let e = Vec2::splat(half) / size;
				let p = ui.painter_at(r);
				p.rect_filled(r, 0.0, Color32::BLACK);
				p.image(tex, r, Rect::from_min_max(c - e, c + e), Color32::WHITE);
				let line = Stroke::new(1.0, theme::ACTIVE);
				p.rect_stroke(Rect::from_center_size(r.center(), Vec2::splat(w / 1.5)), 0.0, Stroke::new(1.0, Color32::from_white_alpha(80)), StrokeKind::Inside);
				for d in [Vec2::new(1.0, 0.0), Vec2::new(-1.0, 0.0), Vec2::new(0.0, 1.0), Vec2::new(0.0, -1.0)] {
					p.line_segment([r.center() + d * 5.0, r.center() + d * 16.0], line);
				}
				cx.spot("clip-close", r);
				if resp.drag_started() && !k.locked {
					self.run(cx, &clip, "track.select", json!({ "tracks": [k.name] }));
					// the picture goes with the pointer, not the point
					let far = size * (w / (half * 2.0));
					self.begin(cx, &clip, resp.interact_pointer_pos().unwrap_or(r.center()), -far, true);
				}
				resp.on_hover_text(tr("Draw the picture until the right place is in the middle"));
			}
			let at = format!("{root}/tracks/{}", seg(&k.name));
			props::rows(cx, ui, &at, &["name", "pattern", "search", "model", "compare", "least", "weight", "color", "locked", "hide"]);
			if k.solved {
				ui.horizontal(|ui| {
					ui.label(tr("Error"));
					ui.colored_label(grade(k.error), format!("{:.2} px", k.error));
				});
				ui.label(egui::RichText::new(format!("X {:.3}  Y {:.3}  Z {:.3}", k.place.x, k.place.y, k.place.z)).color(theme::DIM));
			}
			if let Some((x, y, n)) = k.span() {
				ui.label(egui::RichText::new(trf("Frames {} to {}, {} of them", &[&(x + cx.s.doc.get(id).unwrap().frame_start - 1), &(y + cx.s.doc.get(id).unwrap().frame_start - 1), &n])).color(theme::DIM));
			}
		});
	}
	/// Points, their ways and squares over the picture. Returns where each one is on the screen.
	fn points(&self, cx: &mut Cx, p: &egui::Painter, pic: Rect, i: &Image, frame: i32) -> Vec<(usize, Pos2)> {
		let t = &i.tracking;
		let size = Vec2::new(i.width.max(1) as f32, i.height.max(1) as f32);
		let to = |v: glam::Vec2| pic.min + Vec2::new(v.x, 1.0 - v.y) * pic.size();
		let px = pic.width() / size.x;
		let clip = p.clip_rect();
		let mut out = Vec::new();
		let mut lines = Vec::new();
		let many = t.tracks.len() > 400;
		for (k, t1) in t.tracks.iter().enumerate().filter(|t| !t.1.hide) {
			let main = t1.name == t.active && t1.selected;
			let c = if main { theme::ACTIVE } else if t1.selected { Color32::WHITE } else if t1.locked { theme::DIM } else { tint(t1) };
			let near = |f: i32| (f - frame).abs() <= 24;
			if self.paths && (!many || t1.selected) {
				let a = t1.markers.partition_point(|m| m.frame < frame - 24);
				let mut l: Vec<Pos2> = Vec::new();
				let mut last = i32::MIN;
				for m in t1.markers[a..].iter().take_while(|m| near(m.frame)) {
					if m.off || m.frame != last + 1 && !l.is_empty() {
						lines.push((std::mem::take(&mut l), c));
					}
					if !m.off {
						l.push(to(m.at));
					}
					last = m.frame;
				}
				lines.push((l, c));
			}
			let Some(m) = t1.at(frame) else { continue };
			let q = to(m.at);
			if !clip.expand(60.0).contains(q) {
				continue;
			}
			out.push((k, q));
			cx.spots.push((format!("track:{}", t1.name), Rect::from_center_size(q, Vec2::splat(8.0))));
			let shape = |half: f32| {
				let (x, y) = (Vec2::new(m.shape.x, -m.shape.y) * half * px, Vec2::new(m.shape.z, -m.shape.w) * half * px);
				[q - x - y, q + x - y, q + x + y, q - x + y]
			};
			if self.squares && (!many || t1.selected) {
				p.add(Shape::closed_line(shape(t1.pattern * 0.5).to_vec(), Stroke::new(if t1.selected { 1.4 } else { 1.0 }, c.gamma_multiply(if t1.selected { 1.0 } else { 0.55 }))));
			}
			if self.search && t1.selected {
				p.rect_stroke(Rect::from_center_size(q, Vec2::splat(t1.search * px)), 0.0, Stroke::new(1.0, c.gamma_multiply(0.45)), StrokeKind::Inside);
			}
			p.circle_filled(q, if m.key { 3.4 } else { 2.6 }, Color32::from_black_alpha(170));
			p.circle_filled(q, if m.key { 2.4 } else { 1.6 }, c);
			if self.found && t1.solved
				&& let Some(s) = seen(t, glam::Vec2::new(size.x, size.y), frame, t1.place)
			{
				let e = grade(t1.error);
				let s = to(s);
				p.line_segment([s - Vec2::splat(4.0), s + Vec2::splat(4.0)], Stroke::new(1.2, e));
				p.line_segment([s + Vec2::new(-4.0, 4.0), s + Vec2::new(4.0, -4.0)], Stroke::new(1.2, e));
			}
			if self.names || main {
				let s = if t1.solved { format!("{}  {:.2}", t1.name, t1.error) } else { t1.name.clone() };
				p.text(q + Vec2::new(8.0, -8.0) + Vec2::splat(1.0), Align2::LEFT_BOTTOM, &s, FontId::proportional(11.0), Color32::from_black_alpha(200));
				p.text(q + Vec2::new(8.0, -8.0), Align2::LEFT_BOTTOM, s, FontId::proportional(11.0), c);
			}
		}
		p.extend(lines.into_iter().filter(|l| l.0.len() > 1).map(|(l, c)| Shape::line(l, Stroke::new(1.0, c.gamma_multiply(0.6)))));
		out
	}
	#[allow(clippy::too_many_arguments)]
	fn mouse(&mut self, cx: &mut Cx, ui: &Ui, resp: &egui::Response, clip: &str, t: &Tracking, pic: Rect, l: &[(usize, Pos2)]) {
		let near = |q: Pos2| l.iter().filter(|x| x.1.distance(q) < 12.0).min_by(|a, b| a.1.distance(q).total_cmp(&b.1.distance(q))).map(|x| x.0);
		match self.band.mouse(cx, ui, resp) {
			Some(Caught::Region(r, how)) => {
				let names: Vec<&str> = l.iter().filter(|x| r.has(x.1)).map(|x| t.tracks[x.0].name.as_str()).collect();
				let mode = if names.is_empty() && how == "set" { "none" } else { how };
				if !names.is_empty() || how == "set" {
					self.run(cx, clip, "track.select", json!({ "tracks": names, "mode": mode }));
				}
				return;
			}
			Some(_) => return,
			None => {}
		}
		let (at, start, m) = ui.input(|i| {
			let at = i.pointer.latest_pos().unwrap_or(resp.rect.center());
			(at, i.pointer.press_origin().unwrap_or(at), i.modifiers)
		});
		if resp.contains_pointer() && near(at).is_some() {
			ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
		}
		if resp.drag_started_by(PointerButton::Primary) {
			match near(start) {
				Some(k) => {
					if !t.tracks[k].selected {
						self.run(cx, clip, "track.select", json!({ "tracks": [t.tracks[k].name] }));
					}
					self.begin(cx, clip, start, pic.size(), true);
				}
				None => self.band.begin(start),
			}
		} else if resp.clicked() {
			if m.command {
				let q = (at - pic.min) / pic.size();
				if ALL.contains(q.to_pos2()) {
					let like = t.find(&t.active).map(|k| &t.tracks[k]);
					let mut p = json!({ "at": [q.x, 1.0 - q.y], "snap": self.snap });
					// like the one before
					if let Some(k) = like {
						(p["pattern"], p["search"], p["model"], p["compare"], p["least"]) = (json!(k.pattern), json!(k.search), json!(k.model.as_str()), json!(k.compare.as_str()), json!(k.least));
					}
					self.run(cx, clip, "track.add", p);
				}
				return;
			}
			match near(at) {
				Some(k) => {
					let mode = if !m.shift { "set" } else if t.tracks[k].selected { "remove" } else { "add" };
					self.run(cx, clip, "track.select", json!({ "tracks": [t.tracks[k].name], "mode": mode }));
				}
				None if !m.shift && t.tracks.iter().any(|t| t.selected) => _ = self.run(cx, clip, "track.select", json!({ "mode": "none" })),
				None => {}
			}
		}
	}
}

impl Editor for ClipEditor {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		let owner = ui.scope_id().with("clip");
		let id = self.find(cx);
		let i = id.and_then(|i| cx.s.doc.get(i)).cloned();
		self.head(cx, ui, i.as_ref().map(|i| (i.name.as_str(), i.frame_start)));
		let all = ui.available_rect_before_wrap();
		if all.width() < 60.0 || all.height() < 60.0 {
			return;
		}
		let (Some(id), Some(i)) = (id, i) else {
			ui.painter().rect_filled(all, 0.0, theme::WELL);
			let r = ui.interact(all, ui.scope_id().with("empty"), Sense::click());
			hint(ui.painter(), all, tr("Open a film to follow points in it and to find the camera that took it. A click here chooses one"));
			if r.clicked() {
				self.open(cx);
			}
			return;
		};
		let clip = i.name.clone();
		// what the menus and keys asked for is meant for this film
		if let Some((_, c, p)) = cx.asked.take_if(|a| a.0 == owner) {
			let mut p = p.unwrap_or(json!({}));
			if cx.s.reg.get(c).is_some_and(|c| c.schema["properties"].get("clip").is_some()) {
				p["clip"] = json!(clip);
			}
			cx.invoke_with(c, p);
		}
		let side = if self.side && all.width() > 480.0 { 250.0 } else { 0.0 };
		let foot = if self.graph && all.height() > 260.0 { FOOT } else { 0.0 };
		let bar = Rect::from_min_max(Pos2::new(all.left(), all.bottom() - crate::widgets::FOOT), all.max);
		let right = Rect::from_min_max(Pos2::new(all.right() - side, all.top()), Pos2::new(all.right(), bar.top()));
		let low = Rect::from_min_max(Pos2::new(all.left(), bar.top() - foot), Pos2::new(right.left(), bar.top()));
		let rect = Rect::from_min_max(all.min, low.right_top());
		crate::widgets::foot(ui, bar, |ui| timeline::transport(cx, ui));
		let n = i.frame_count.max(1);
		if self.framed != Some((id, n)) {
			self.framed = Some((id, n));
			self.scale.fit(low, i.frame_start as f64, i.frame_start as f64 + n as f64);
		}
		let frame = (cx.time() + 0.5).floor() as i32 - i.frame_start + 1;
		// ---- the picture
		let resp = ui.interact(rect, ui.scope_id().with("film"), Sense::click_and_drag());
		let p = ui.painter_at(rect);
		p.rect_filled(rect, 0.0, theme::WELL);
		let size = Vec2::new(i.width.max(1) as f32, i.height.max(1) as f32);
		if self.grab.is_none() {
			self.canvas.navigate(cx, ui, &resp, rect, size, false);
			if self.canvas.fit {
				self.canvas.zoom = (rect.width() / size.x).min(rect.height() / size.y) * 0.97;
			}
			let t = &i.tracking;
			if self.hold
				&& let Some(m) = t.find(&t.active).and_then(|k| t.tracks[k].at(frame))
			{
				self.canvas.fit = false;
				self.canvas.shift = -(Vec2::new(m.at.x - 0.5, 0.5 - m.at.y) * size * self.canvas.zoom);
			}
		}
		let pic = self.canvas.rect(rect, size);
		let busy = self.moving(cx, ui, &clip, size);
		let free = !busy && !cx.busy() && cx.choices.is_none() && !ui.text_edit_focused();
		if free && (resp.contains_pointer() || ui.rect_contains_pointer(low)) {
			let at = ui.input(|i| i.pointer.latest_pos()).unwrap_or(rect.center());
			self.keys(cx, &clip, at, pic.size());
			cx.area = Some(owner);
			cx.shortcuts(&["clip"]);
			cx.area = None;
		}
		let shown = self.film.show(cx, &i);
		if let Some((t, ..)) = shown {
			p.image(t, pic, ALL, Color32::WHITE);
		}
		if frame < 1 || frame > n {
			p.rect_filled(pic, 0.0, Color32::from_black_alpha(130));
		}
		p.rect_stroke(pic, 0.0, Stroke::new(1.0, theme::EDGE), StrokeKind::Outside);
		cx.pictures.push((clip.clone(), pic));
		// what was moved in this frame is seen in this frame
		let i = cx.s.doc.get(id).cloned().unwrap_or(i);
		let l = self.points(cx, &p, pic, &i, frame);
		if free && !cx.busy() {
			self.mouse(cx, ui, &resp, &clip, &i.tracking, pic, &l);
			if !cx.muted && !self.band.is_circle() {
				cx.area = Some(owner);
				resp.right_menu(|ui| menus::scroll(ui, |ui| menus::menu(cx, ui, "Track")));
				cx.area = None;
			}
		}
		self.band.draw(ui, rect);
		if let Some(e) = &self.film.error {
			hint(&p, rect, &message(e));
		} else if i.tracking.tracks.is_empty() {
			let r = Rect::from_center_size(Pos2::new(rect.center().x, rect.bottom() - 34.0), Vec2::new(rect.width(), 40.0));
			hint(&p, r, tr("Track Everything does all of it; Ctrl and a click set a point by hand"));
		}
		let t = format!("{} x {}   {:.0} %   {} {}/{n}", i.width, i.height, self.canvas.zoom * ui.ctx().pixels_per_point() * 100.0, tr("Picture"), frame.clamp(1, n));
		let q = rect.left_bottom() + Vec2::new(8.0, -6.0);
		p.text(q + Vec2::splat(1.0), Align2::LEFT_BOTTOM, &t, FontId::proportional(11.5), Color32::from_black_alpha(200));
		p.text(q, Align2::LEFT_BOTTOM, t, FontId::proportional(11.5), theme::TEXT);
		// ---- below and beside it
		if foot > 0.0 {
			self.update(cx.s.doc.images.stamp(), &i.tracking, n);
			self.foot(cx, ui, low, &i);
		}
		if side > 0.0 {
			ui.painter().rect_filled(right, 0.0, theme::PANEL);
			ui.scope_builder(egui::UiBuilder::new().max_rect(right.shrink2(Vec2::new(6.0, 4.0))), |ui| {
				egui::ScrollArea::vertical().id_salt("clip-side").auto_shrink(false).show(ui, |ui| self.panel(cx, ui, id, shown.map(|s| s.0), frame));
			});
		}
	}
	fn save(&self) -> Json {
		json!({ "name": self.name, "squares": self.squares, "search": self.search, "paths": self.paths, "names": self.names, "found": self.found, "snap": self.snap, "side": self.side, "graph": self.graph })
	}
	fn load(&mut self, j: &Json) {
		self.name = j["name"].as_str().unwrap_or("").into();
		for (k, v) in [("squares", &mut self.squares), ("search", &mut self.search), ("paths", &mut self.paths), ("names", &mut self.names), ("found", &mut self.found), ("snap", &mut self.snap), ("side", &mut self.side), ("graph", &mut self.graph)] {
			*v = j[k].as_bool().unwrap_or(*v);
		}
	}
}
