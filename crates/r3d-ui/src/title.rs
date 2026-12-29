//! The bar at the top of the window: the mark with the main menu, the file, the workspaces, Render, and what a window has
//! at its corner. The bar at the bottom as well: what the mouse does, and what is going on.
use crate::dock::{self, Workspace};
use crate::i18n::{after_colon, tr, tr_in};
use crate::logo::{self, Part};
use crate::theme::{self, ACCENT, DIM, TEXT};
use crate::widgets::{self, RightMenu as _, icon_button, menu_from, tip};
use crate::{App, editors, menus};
use egui::{Align, Align2, Button, Color32, CornerRadius, CursorIcon, FontId, Layout, Painter, Pos2, Rect, ResizeDirection, Response, RichText, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, ViewportCommand, WidgetInfo, pos2};
use egui_phosphor::regular as icon;
use r3d_core::Mode;
use serde_json::json;

pub const HEIGHT: f32 = 42.0;
/// Width of the buttons of the window.
const CORNER: f32 = 44.0;

impl App {
	pub(crate) fn title_bar(&mut self, ui: &mut Ui) {
		let bar = ui.max_rect();
		widgets::line_below(ui, bar);
		let own = !self.cx.prefs.system_title;
		if own {
			// what is not a button moves the window
			let r = ui.interact(bar, ui.scope_id().with("move the window"), Sense::click_and_drag());
			if r.double_clicked() {
				let big = ui.input(|i| i.viewport().maximized.unwrap_or(false));
				ui.send_viewport_cmd(ViewportCommand::Maximized(!big));
			} else if r.drag_started_by(egui::PointerButton::Primary) {
				ui.send_viewport_cmd(ViewportCommand::StartDrag);
			}
		}
		let part = |ui: &mut Ui, a: f32, b: f32, l: Layout| ui.new_child(UiBuilder::new().max_rect(Rect::from_min_max(pos2(a, bar.top()), pos2(b.max(a), bar.bottom() - 1.0))).layout(l));
		let wide = bar.width();
		let mut r = part(ui, bar.left(), bar.right(), Layout::right_to_left(Align::Center));
		r.spacing_mut().item_spacing.x = 0.0;
		if own {
			corner(&mut r);
			r.add_space(6.0);
		} else {
			r.add_space(8.0);
		}
		self.render_button(&mut r);
		r.add_space(8.0);
		self.search(&mut r, wide > 1240.0);
		let right = r.min_rect().left() - 10.0;
		let mut l = part(ui, bar.left() + 6.0, right, Layout::left_to_right(Align::Center));
		l.spacing_mut().item_spacing.x = 2.0;
		self.logo(&mut l, wide > 1020.0);
		self.file(&mut l, wide > 1180.0);
		let left = l.min_rect().right() + 10.0;
		let mut m = part(ui, left, right, Layout::left_to_right(Align::Center));
		self.workspaces_row(&mut m, bar.center().x);
	}
	/// The mark opens the main menu.
	fn logo(&mut self, ui: &mut Ui, word: bool) {
		const H: f32 = 17.0;
		// proportions of `docs/logo/wordmark.png`
		let (m, w) = (H * Part::Mark.aspect(), H * 0.674 * Part::Word.aspect());
		let (r, resp) = ui.allocate_exact_size(Vec2::new(m + if word { w + 9.0 } else { 0.0 } + 32.0, 32.0), Sense::click());
		resp.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, tr("Menu")));
		if resp.hovered() {
			ui.painter().rect_filled(r, theme::ROUND, theme::FIELD);
		}
		let at = pos2(r.left() + 9.0, r.center().y - H * 0.5);
		logo::paint(ui, Part::Mark, at, H, logo::MINT);
		if word {
			logo::paint(ui, Part::Word, at + Vec2::new(m + 9.0, H * 0.174), H * 0.674, theme::BRIGHT);
		}
		widgets::caret(ui.painter(), pos2(r.right() - 11.0, r.center().y), DIM);
		let cx = &mut self.cx;
		let mut quit = false;
		widgets::menu_on(&resp, |ui| {
			ui.set_min_width(210.0);
			for (i, n) in [(icon::FILE, "File"), (icon::PENCIL_SIMPLE, "Edit"), (icon::IMAGE, "Render"), (icon::SQUARES_FOUR, "Window"), (icon::QUESTION, "Help")] {
				widgets::menu(ui, format!("{i}  {}", tr(n)), |ui| menus::main(cx, ui, n));
			}
			ui.separator();
			if ui.add(Button::new(format!("{}  {}", icon::GEAR, tr("Preferences..."))).shortcut_text(RichText::new(crate::widgets::key_names("Ctrl+,")).color(DIM))).clicked() {
				cx.show_editor = Some("preferences");
			}
			if ui.add(Button::new(format!("{}  {}", icon::SIGN_OUT, tr("Quit"))).shortcut_text(RichText::new(crate::widgets::key_names("Ctrl+Q")).color(DIM))).clicked() {
				quit = true;
			}
		});
		if !egui::Popup::is_any_open(ui.ctx()) {
			tip(resp, tr("Menu"), "", tr("File, edit, render, the editors of the window, help"));
		}
		cx.quit |= quit;
	}
	/// Name of the file and the scene, undo and redo.
	fn file(&mut self, ui: &mut Ui, scene: bool) {
		let cx = &mut self.cx;
		widgets::gap(ui);
		let name = cx.s.path.as_ref().and_then(|p| p.file_stem()).map(|n| n.to_string_lossy().into_owned()).unwrap_or(tr("untitled").into());
		let short = |s: &str, n: usize| if s.chars().count() > n { s.chars().take(n - 1).chain(['…']).collect() } else { s.to_string() };
		let text = RichText::new(short(&name, 22)).font(FontId::new(12.5, theme::medium())).color(theme::BRIGHT);
		let dirty = cx.s.dirty();
		let b = Button::new(text).right_text(RichText::new(if dirty { "●" } else { icon::CARET_DOWN }).size(if dirty { 9.0 } else { 10.0 }).color(if dirty { ACCENT } else { DIM })).frame_when_inactive(false).gap(6.0);
		let r = menu_from(ui, b, |ui| menus::main(cx, ui, "File")).response;
		let path = cx.s.path.as_ref().map(|p| p.display().to_string());
		tip(r, path.as_deref().unwrap_or(&name), "", tr(if dirty { "Not saved yet. Ctrl+S saves." } else { "New, open, save, import, export" }));
		if scene {
			ui.label(RichText::new("/").color(theme::FAINT));
			let now = cx.s.doc.active_scene().name.clone();
			let b = Button::new(RichText::new(short(&now, 18)).color(TEXT)).right_text(RichText::new(icon::CARET_DOWN).size(10.0).color(DIM)).frame_when_inactive(false).gap(6.0);
			let r = menu_from(ui, b, |ui| {
				ui.set_min_width(170.0);
				let mut l = cx.s.doc.names(r3d_core::DataKind::Scene);
				l.sort();
				for n in l {
					if ui.add(Button::selectable(n == now, format!("{}  {n}", icon::FILM_SLATE))).clicked() && n != now {
						cx.run("scene.switch", json!({ "name": n }));
					}
				}
				ui.separator();
				if ui.button(format!("{}  {}", icon::PLUS, tr("New Scene"))).clicked() {
					cx.run("scene.new", json!({}));
				}
			}).response;
			tip(r, tr("Scene"), "", tr("Every scene of a file has its own objects, camera and settings"));
		}
		widgets::gap(ui);
		let (back, forth) = cx.s.history();
		for (i, id, n, k, l) in [(icon::ARROW_U_UP_LEFT, "edit.undo", "Undo", "Ctrl+Z", &back), (icon::ARROW_U_UP_RIGHT, "edit.redo", "Redo", "Ctrl+Shift+Z", &forth)] {
			let r = ui.add_enabled_ui(!l.is_empty(), |ui| icon_button(ui, i, false)).inner;
			if tip(r, tr(n), k, l.last().map_or("", |l| tr_in("command", l))).clicked() {
				cx.invoke(id);
			}
		}
	}
	fn workspaces_row(&mut self, ui: &mut Ui, middle: f32) {
		ui.spacing_mut().item_spacing.x = 0.0;
		let room = ui.max_rect();
		let font = FontId::new(12.5, theme::medium());
		let look: Vec<(&'static str, String)> = self.spaces.iter().map(|s| dock::look(&s.name)).map(|(i, t)| (i, tr_in("workspace", &t).to_string())).collect();
		let width = |t: &str| ui.painter().layout_no_wrap(t.into(), font.clone(), TEXT).size().x + 15.0 + 6.0 + 20.0;
		let wide: Vec<f32> = look.iter().map(|l| width(&l.1)).collect();
		let more = width(tr("More")) - 8.0;
		let all = wide.iter().sum::<f32>() <= room.width();
		// as many as fit from the left; the one that is open is always among them
		let mut left = room.width() - if all { 0.0 } else { more + wide[self.at] };
		let mut shown = Vec::new();
		for (i, w) in wide.iter().enumerate() {
			if i == self.at {
				shown.push(i);
			} else if left >= *w {
				left -= w;
				shown.push(i);
			} else {
				left = 0.0;
			}
		}
		let need: f32 = shown.iter().map(|i| wide[*i]).sum::<f32>() + if all { 0.0 } else { more };
		ui.add_space((middle - need * 0.5 - room.left()).min(room.width() - need).max(0.0));
		let (mut to, mut act) = (None, None);
		for i in &shown {
			let (r, resp) = ui.allocate_exact_size(Vec2::new(wide[*i], room.height()), Sense::click());
			let on = *i == self.at;
			resp.widget_info(|| WidgetInfo::selected(egui::Role::Tab, true, on, &look[*i].1));
			let c = if on { theme::BRIGHT } else if resp.hovered() { TEXT } else { DIM };
			let p = ui.painter();
			p.text(pos2(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER, look[*i].0, FontId::proportional(15.0), if on { ACCENT } else { c });
			p.text(pos2(r.left() + 31.0, r.center().y), Align2::LEFT_CENTER, &look[*i].1, font.clone(), c);
			if on {
				p.rect_filled(Rect::from_min_max(pos2(r.left() + 8.0, r.bottom() - 2.0), pos2(r.right() - 8.0, r.bottom() + 1.0)), 1.0, ACCENT);
			}
			if resp.clicked() {
				to = Some(*i);
			}
			resp.right_menu(|ui| self.workspace_menu(ui, *i, &mut act));
			tip(resp, &look[*i].1, if on { "" } else { "Ctrl+PageDown" }, tr(dock::about(&self.spaces[*i].name)));
		}
		if !all {
			let hidden: Vec<usize> = (0..look.len()).filter(|i| !shown.contains(i)).collect();
			let b = Button::new(RichText::new(tr("More")).font(font).color(DIM)).right_text(RichText::new(icon::CARET_DOWN).size(10.0).color(DIM)).frame_when_inactive(false);
			menu_from(ui, b, |ui| {
				ui.set_min_width(190.0);
				for i in hidden {
					let r = ui.button(format!("{}  {}", look[i].0, look[i].1));
					let r = tip(r, &look[i].1, "", tr(dock::about(&self.spaces[i].name)));
					if r.clicked() {
						to = Some(i);
					}
				}
				ui.separator();
				widgets::menu(ui, format!("{}  {}", icon::SQUARES_FOUR, tr("This Workspace")), |ui| self.workspace_menu(ui, self.at, &mut act));
			});
		}
		if let Some(i) = to {
			self.go_to(i);
		}
		match act {
			Some((i, Act::Copy)) => {
				let mut s = Workspace::load(&self.spaces[i].save());
				let base = s.name.split('.').next().unwrap_or(&s.name).to_string();
				s.name = (1..).map(|n| format!("{base}.{n:03}")).find(|n| self.spaces.iter().all(|s| s.name != *n)).unwrap_or(base);
				self.spaces.insert(i + 1, s);
				self.at = i + 1;
			}
			Some((i, Act::Back)) => {
				if let Some(d) = dock::defaults().into_iter().find(|d| d.name == self.spaces[i].name) {
					self.spaces[i] = d;
				}
			}
			Some((i, Act::Delete)) => {
				self.spaces.remove(i);
				self.at = if self.at > i { self.at - 1 } else { self.at.min(self.spaces.len() - 1) };
			}
			Some((i, Act::Name(n))) if !n.trim().is_empty() && self.spaces.iter().all(|s| s.name != n) => self.spaces[i].name = n,
			_ => {}
		}
	}
	fn workspace_menu(&self, ui: &mut Ui, i: usize, act: &mut Option<(usize, Act)>) {
		ui.set_min_width(190.0);
		let ours = dock::defaults().iter().any(|d| d.name == self.spaces[i].name);
		if !ours {
			let mut n = self.spaces[i].name.clone();
			if crate::props::text(ui, "name", &mut n, 180.0).1 {
				*act = Some((i, Act::Name(n)));
				ui.close();
			}
		}
		if ui.button(format!("{}  {}", icon::COPY, tr("Duplicate"))).clicked() {
			*act = Some((i, Act::Copy));
		}
		if ours && ui.button(format!("{}  {}", icon::ARROW_COUNTER_CLOCKWISE, tr("Back to the Default"))).clicked() {
			*act = Some((i, Act::Back));
		}
		if self.spaces.len() > 1 && ui.button(format!("{}  {}", icon::TRASH, tr("Delete"))).clicked() {
			*act = Some((i, Act::Delete));
		}
	}
	/// Open a workspace. Those for brushes begin with the mode they are for, and leaving them ends it.
	pub(crate) fn go_to(&mut self, i: usize) {
		let of = |n: &str| match n {
			"Sculpting" => Some(Mode::Sculpt),
			"Texture Paint" => Some(Mode::TexturePaint),
			_ => None,
		};
		let (old, new) = (of(&self.spaces[self.at].name), of(&self.spaces[i].name));
		self.at = i;
		let cx = &mut self.cx;
		if cx.busy() {
			return;
		}
		let solid = cx.active().and_then(|a| cx.s.doc.objects.get(a)).is_some_and(|o| o.data.is_some_and(|d| d.kind == r3d_core::DataKind::Mesh));
		match new {
			Some(m) if solid && cx.s.mode != m => {
				cx.run("mode.set", json!({ "mode": m.as_str() }));
			}
			None if old == Some(cx.s.mode) => {
				cx.run("mode.set", json!({ "mode": Mode::Object.as_str() }));
			}
			_ => {}
		}
	}
	fn search(&mut self, ui: &mut Ui, wide: bool) {
		let r = if wide {
			let (r, resp) = ui.allocate_exact_size(Vec2::new(150.0, 28.0), Sense::click());
			resp.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, tr("Find Command...")));
			let hot = resp.hovered();
			ui.painter().rect_filled(r, 7.0, theme::INPUT);
			widgets::edge(ui, r, 7.0, false, hot);
			let c = if hot { TEXT } else { DIM };
			ui.painter().text(pos2(r.left() + 9.0, r.center().y), Align2::LEFT_CENTER, icon::MAGNIFYING_GLASS, FontId::proportional(14.0), c);
			ui.painter().text(pos2(r.left() + 29.0, r.center().y), Align2::LEFT_CENTER, tr("Search"), FontId::proportional(12.5), c);
			let mut k = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_max(r.min, pos2(r.right() - 7.0, r.bottom()))).layout(Layout::right_to_left(Align::Center)));
			widgets::keycaps(&mut k, "F3");
			resp
		} else {
			icon_button(ui, icon::MAGNIFYING_GLASS, false)
		};
		if tip(r, tr("Find Command..."), "F3", tr("Everything the program can do, by its name")).clicked() {
			self.cx.palette = Some(Default::default());
		}
	}
	/// The button that makes the picture; while one is being made, how far it is and a way to stop it.
	fn render_button(&mut self, ui: &mut Ui) {
		let cx = &mut self.cx;
		let jobs: Vec<_> = cx.s.ext::<r3d_render::Studio>().running().cloned().collect();
		let font = FontId::new(12.5, theme::semibold());
		let (text, sign, part) = match jobs.first() {
			Some(j) => {
				let p = j.progress.lock();
				let one = p.samples.0 as f32 / p.samples.1.max(1) as f32;
				let k = if p.total > 1 { (p.done.len() as f32 + one.min(1.0)) / p.total as f32 } else { one };
				(format!("{:.0} %", k * 100.0), icon::STOP, Some(k.clamp(0.0, 1.0)))
			}
			None => (tr("Render").to_string(), icon::PLAY, None),
		};
		let w = ui.painter().layout_no_wrap(if part.is_some() { "100 %".into() } else { text.clone() }, font.clone(), TEXT).size().x;
		const MORE: f32 = 22.0;
		// from the right: first the arrow, then the button
		let (m, more) = ui.allocate_exact_size(Vec2::new(MORE, 28.0), Sense::click());
		let (r, go) = ui.allocate_exact_size(Vec2::new(w + 38.0, 28.0), Sense::click());
		more.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, tr("Render Settings")));
		go.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, &text));
		let p = ui.painter();
		let (a, b) = (CornerRadius { nw: 7, sw: 7, ne: 0, se: 0 }, CornerRadius { nw: 0, sw: 0, ne: 7, se: 7 });
		let fill = |x: &Response| match part {
			None => if x.is_pointer_button_down_on() { theme::SELECT } else if x.hovered() { theme::ACCENT_HOT } else { ACCENT },
			Some(_) => if x.hovered() { theme::TINT_HOT } else { theme::TINT },
		};
		let ink = if part.is_some() { ACCENT } else { theme::ON_ACCENT };
		p.rect_filled(r, a, fill(&go));
		p.rect_filled(m, b, fill(&more));
		if let Some(k) = part {
			p.with_clip_rect(Rect::from_min_max(r.min, pos2(r.left() + r.width() * k, r.bottom()))).rect_filled(r, a, theme::BAR);
			ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
		}
		p.vline(m.left(), (r.top() + 6.0)..=(r.bottom() - 6.0), Stroke::new(1.0, ink.gamma_multiply(0.3)));
		p.text(pos2(r.left() + 11.0, r.center().y), Align2::LEFT_CENTER, sign, FontId::proportional(13.0), ink);
		p.text(pos2(r.left() + 29.0, r.center().y), Align2::LEFT_CENTER, &text, font, ink);
		widgets::caret(p, m.center(), ink);
		let go = if part.is_some() { tip(go, tr("Stop"), "", jobs[0].name.as_str()) } else { tip(go, tr("Render"), "F12", tr("Make the picture the camera sees")) };
		if go.clicked() {
			match jobs.first() {
				Some(j) => j.stop(),
				None => cx.invoke("render.still"),
			}
		}
		widgets::menu_on(&more, |ui| {
			ui.set_min_width(220.0);
			for j in &jobs {
				let t = { let p = j.progress.lock(); if p.total > 1 { format!("{}  {}/{}", j.name, p.done.len(), p.total) } else { j.name.clone() } };
				if ui.button(format!("{}  {} — {t}", icon::STOP, tr("Stop"))).clicked() {
					j.stop();
				}
			}
			if !jobs.is_empty() {
				ui.separator();
			}
			menus::main(cx, ui, "Render");
			ui.separator();
			if ui.button(format!("{}  {}", icon::SLIDERS, tr("Render Settings"))).clicked() {
				cx.show_editor = Some("properties");
				cx.turn_to = Some("render");
			}
			if ui.button(format!("{}  {}", icon::IMAGE, tr("Show the Picture"))).clicked() {
				cx.show_editor = Some("image");
			}
		});
	}
	pub(crate) fn status_bar(&mut self, ui: &mut Ui) {
		let cx = &mut self.cx;
		ui.painter().hline(ui.max_rect().expand(8.0).x_range(), ui.max_rect().top() + 0.5, Stroke::new(1.0, theme::LINE));
		ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
			ui.spacing_mut().item_spacing.x = 12.0;
			let small = |t: String| egui::Label::new(RichText::new(t).color(theme::FAINT).size(11.0)).selectable(false);
			ui.add(small(format!("{} {}", r3d_core::APP_NAME, r3d_core::VERSION)));
			if let Some(b) = &self.bridge {
				let r = ui.add(egui::Label::new(RichText::new(format!("{}  {}", icon::ROBOT, b.port)).color(theme::DIM).size(11.0)));
				tip(r, tr("Agents can work in this window"), "", tr("They use the same commands as the buttons here. Preferences > Agents switches it off."));
			}
			for j in cx.s.ext::<r3d_render::Studio>().running() {
				let p = j.progress.lock();
				let part = p.samples.0 * 100 / p.samples.1.max(1);
				ui.label(RichText::new(if p.total > 1 { format!("{} {}/{}", j.name, p.done.len(), p.total) } else { format!("{} {part} %", j.name) }).color(ACCENT).size(11.0));
			}
			if let Some(l) = cx.s.log.last().filter(|l| l.error.is_none()) {
				let r = ui.add(small(l.id.clone()));
				tip(r, tr("The last command"), "", tr("Agents and scripts call it by this name"));
			}
			ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
				ui.spacing_mut().item_spacing.x = 5.0;
				if !cx.hint.is_empty() {
					ui.add(egui::Label::new(RichText::new(&cx.hint).color(theme::ACTIVE).size(12.0)).truncate());
					return;
				}
				hints(ui, editors::hint(cx.under));
			});
		});
		cx.hint.clear();
	}
	/// A window without a frame of the system is made larger and smaller at its own edges.
	pub(crate) fn borders(&self, ctx: &egui::Context) {
		let own = ctx.input(|i| i.viewport().inner_rect.is_some() && !i.viewport().maximized.unwrap_or(false) && !i.viewport().fullscreen.unwrap_or(false));
		if self.cx.prefs.system_title || !own {
			return;
		}
		use ResizeDirection::*;
		let r = ctx.content_rect();
		let Some(p) = ctx.input(|i| i.pointer.latest_pos()) else { return };
		const NEAR: f32 = 5.0;
		const EDGE: f32 = 14.0;
		let (l, t, e, b) = (p.x - r.left(), p.y - r.top(), r.right() - p.x, r.bottom() - p.y);
		if l.min(t).min(e).min(b) > NEAR || ctx.input(|i| i.pointer.any_down() && !i.pointer.primary_pressed()) {
			return;
		}
		let (n, s, w, o) = (t < EDGE, b < EDGE, l < EDGE, e < EDGE);
		let (d, c) = match (n, s, w, o) {
			(true, _, true, _) => (NorthWest, CursorIcon::ResizeNwSe),
			(true, _, _, true) => (NorthEast, CursorIcon::ResizeNeSw),
			(_, true, true, _) => (SouthWest, CursorIcon::ResizeNeSw),
			(_, true, _, true) => (SouthEast, CursorIcon::ResizeNwSe),
			(true, ..) => (North, CursorIcon::ResizeVertical),
			(_, true, ..) => (South, CursorIcon::ResizeVertical),
			(_, _, true, _) => (West, CursorIcon::ResizeHorizontal),
			_ => (East, CursorIcon::ResizeHorizontal),
		};
		// lies over everything, so that the button below does not take the click
		egui::Area::new(egui::Id::unique("edge of the window")).order(egui::Order::Tooltip).fixed_pos(p - Vec2::splat(4.0)).constrain(false).show(ctx, |ui| {
			let (_, resp) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::click_and_drag());
			ctx.set_cursor_icon(c);
			if resp.is_pointer_button_down_on() && ctx.input(|i| i.pointer.primary_pressed()) {
				ctx.send_viewport_cmd(ViewportCommand::BeginResize(d));
			}
		});
	}
}
enum Act {
	Copy,
	Back,
	Delete,
	Name(String),
}
/// Smaller, larger, closed: drawn, so that the lines are sharp.
fn corner(ui: &mut Ui) {
	let big = ui.input(|i| i.viewport().maximized.unwrap_or(false));
	let h = ui.max_rect().height();
	for (k, name) in [(0, "Close"), (1, if big { "Restore" } else { "Maximize" }), (2, "Minimize")] {
		let (r, resp) = ui.allocate_exact_size(Vec2::new(CORNER, h), Sense::click());
		resp.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, tr(name)));
		let hot = resp.hovered();
		if hot {
			ui.painter().rect_filled(r, 0.0, if k == 0 { Color32::from_rgb(214, 52, 62) } else { theme::FIELD });
		}
		let s = Stroke::new(1.0, if hot { theme::BRIGHT } else { DIM });
		sign(ui.painter(), r.center(), k, big, s, if hot { theme::FIELD } else { theme::HEADER });
		if resp.clicked() {
			match k {
				0 => ui.send_viewport_cmd(ViewportCommand::Close),
				1 => ui.send_viewport_cmd(ViewportCommand::Maximized(!big)),
				_ => ui.send_viewport_cmd(ViewportCommand::Minimized(true)),
			}
		}
	}
}
fn sign(p: &Painter, c: Pos2, k: usize, big: bool, s: Stroke, ground: Color32) {
	let ppp = p.pixels_per_point();
	let c = pos2((c.x * ppp).floor() + 0.5, (c.y * ppp).floor() + 0.5) / ppp;
	let d = 4.5;
	match k {
		0 => {
			p.line_segment([c - Vec2::splat(d), c + Vec2::splat(d)], s);
			p.line_segment([c + Vec2::new(-d, d), c + Vec2::new(d, -d)], s);
		}
		1 if big => {
			let r = Rect::from_center_size(c, Vec2::splat(7.0));
			p.rect_stroke(r.translate(Vec2::new(1.5, -1.5)), 1.5, s, StrokeKind::Middle);
			p.rect(r.translate(Vec2::new(-1.0, 1.0)), 1.5, ground, s, StrokeKind::Middle);
		}
		1 => {
			p.rect_stroke(Rect::from_center_size(c, Vec2::splat(9.0)), 1.5, s, StrokeKind::Middle);
		}
		_ => {
			p.hline((c.x - d)..=(c.x + d), c.y, s);
		}
	}
}
/// `Left: select   Shift+Middle: move` as signs and words.
fn hints(ui: &mut Ui, l: &'static str) {
	let t = tr(l);
	let font = FontId::proportional(11.0);
	for (en, it) in l.split("   ").zip(t.split("   ")) {
		let (Some((keys, _)), Some(text)) = (en.split_once(": "), after_colon(it)) else { continue };
		// what does not fit is left out as a whole
		let w = ui.painter().layout_no_wrap(text.into(), font.clone(), DIM).size().x + 24.0 + 22.0 * keys.matches('+').count() as f32;
		if ui.available_width() < w {
			return;
		}
		for k in keys.split('+') {
			let i = match k {
				"Left" => icon::MOUSE_LEFT_CLICK,
				"Middle" => icon::MOUSE_MIDDLE_CLICK,
				"Right" => icon::MOUSE_RIGHT_CLICK,
				"Wheel" => icon::MOUSE_SCROLL,
				k => {
					ui.scope(|ui| widgets::keycaps(ui, k));
					continue;
				}
			};
			ui.label(RichText::new(i).size(14.0).color(DIM));
		}
		ui.label(RichText::new(text).size(11.0).color(DIM));
		ui.add_space(9.0);
	}
}
