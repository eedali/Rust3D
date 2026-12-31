//! The window: editors in areas, menus and shortcuts made from the command registry, tools that work with the mouse.
pub mod addons;
mod carry;
pub mod cx;
pub mod dialog;
pub mod dock;
pub mod editors;
#[cfg(target_os = "macos")]
mod finder;
pub mod flat;
pub mod gizmo;
pub mod headless;
pub mod i18n;
pub mod keys;
pub mod logo;
pub mod menus;
mod middle;
pub mod modal;
#[cfg(not(windows))]
mod numpad;
pub mod pick;
pub mod props;
pub mod shown;
pub mod sketch;
mod start;
pub mod theme;
pub mod title;
pub mod tool;
pub mod widgets;

use anyhow::{Context as _, Result};
use cx::{Cx, Prefs, Then};
use dock::{SavedSpace, Workspace};
use i18n::tr;
use menus::Unsaved;
use r3d_core::{Registry, Session};
use r3d_gpu::Gpu;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// What the window begins with.
#[derive(Default)]
struct Start {
	open: Option<PathBuf>,
	/// without a file: a cube, a camera and a light instead of nothing
	scene: bool,
	prefs: Option<Prefs>,
	spaces: Option<(usize, Vec<SavedSpace>)>,
	language: Option<u8>,
	/// show the card with the ways to begin
	welcome: bool,
}
struct App {
	cx: Cx,
	spaces: Vec<Workspace>,
	at: usize,
	/// the workspace that was on the screen last
	seen: usize,
	bridge: Option<r3d_mcp::Bridge>,
	title: String,
	closing: bool,
	welcome: Option<start::Welcome>,
	right: middle::AltRight,
}
const PREFS: &str = "prefs";
/// Another name than before the window got its present form: the old arrangements do not fit it.
const SPACES: &str = "spaces";

/// Opens the window and stays in it. What goes wrong is told in a box, because a window has no console to read, and is
/// written to `crash.log` in the folder of the automatic saves.
pub fn run(reg: Arc<Registry>, open: Option<PathBuf>) -> Result<()> {
	let log = r3d_core::data_dir().map(|d| d.join("crash.log"));
	let old = std::panic::take_hook();
	let file = log.clone();
	std::panic::set_hook(Box::new(move |p| {
		use std::io::Write;
		if let Some(f) = &file
			&& f.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok())
			&& let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(f)
		{
			let _ = writeln!(f, "{p}\n{}\n", std::backtrace::Backtrace::force_capture());
		}
		old(p);
	}));
	let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| window(reg, open)));
	let text = match &r {
		Ok(Ok(())) => return Ok(()),
		Ok(Err(e)) => format!("{e:#}"),
		Err(_) => format!("{} {}", tr("The program stopped because of an error. File > Recover opens the last automatic save."), log.map(|f| f.display().to_string()).unwrap_or_default()),
	};
	rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title(r3d_core::APP_NAME).set_description(&text).show();
	r.unwrap_or_else(|_| Err(anyhow::anyhow!("{text}")))
}

fn window(reg: Arc<Registry>, open: Option<PathBuf>) -> Result<()> {
	let gpu = Gpu::shared()?;
	let setup = egui_wgpu::WgpuSetupExisting { instance: gpu.instance.clone(), adapter: gpu.adapter.clone(), device: gpu.device.clone(), queue: gpu.queue.clone() };
	let view = egui::ViewportBuilder::default().with_inner_size([1600.0, 950.0]).with_maximized(true).with_min_inner_size([760.0, 480.0]).with_decorations(false).with_title(r3d_core::APP_NAME).with_drag_and_drop(true).with_icon(app_icon());
	let o = eframe::NativeOptions { viewport: view, renderer: eframe::Renderer::Wgpu, wgpu_options: egui_wgpu::WgpuConfiguration { wgpu_setup: egui_wgpu::WgpuSetup::Existing(setup), ..Default::default() }, persist_window: true, ..Default::default() };
	#[cfg(target_os = "macos")]
	finder::listen();
	let make: eframe::AppCreator<'_> = Box::new(move |c| {
			#[cfg(target_os = "macos")]
			let open = open.or(finder::come_in(&c.egui_ctx).pop());
			let get = |s: &dyn eframe::Storage| (eframe::get_value(s, PREFS), eframe::get_value(s, SPACES));
			let (prefs, spaces) = c.storage.map(get).unwrap_or_default();
			let state = c.wgpu_render_state.clone().context("no graphics device in the window")?;
			let app = App::new(&c.egui_ctx, state, reg, gpu, Start { welcome: open.is_none(), open, scene: true, prefs, spaces, language: None })?;
			// the window stays usable while a simulation works out its frames
			app.cx.eval.patience.store(25, Ordering::Relaxed);
			if app.cx.prefs.system_title {
				c.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(true));
			}
			Ok(Box::new(app))
		});
	#[cfg(windows)]
	let end = eframe::run_native(r3d_core::APP_NAME, o, make).map_err(|e| anyhow::anyhow!("{e}"));
	#[cfg(not(windows))]
	let end = numpad::run(r3d_core::APP_NAME, o, make);
	end.context("window")
}
fn app_icon() -> egui::IconData {
	let n = 256;
	egui::IconData { rgba: logo::icon(n), width: n as u32, height: n as u32 }
}

impl App {
	fn new(ctx: &egui::Context, state: egui_wgpu::RenderState, reg: Arc<Registry>, gpu: Arc<Gpu>, start: Start) -> Result<App> {
		let keep = start.prefs.is_some() || start.language.is_none();
		let prefs = start.prefs.unwrap_or_default();
		i18n::set_language(start.language.or(prefs.language).unwrap_or(0));
		theme::apply(ctx, prefs.scale);
		// these keys belong to the editors
		ctx.options_mut(|o| o.zoom_with_keyboard = false);
		editors::register();
		let mut cx = Cx::new(Session::new(reg), gpu, state, ctx.clone(), prefs)?;
		if keep {
			let c = ctx.clone();
			r3d_addon::start(&mut cx.s, Some(Arc::new(move || c.request_repaint())));
		}
		if let Some(p) = start.open {
			cx.run("file.open", json!({ "path": p }));
		} else if start.scene {
			cx.s.reset(r3d_core::commands::start_scene(), None);
		}
		if keep && cx.prefs.autosave {
			cx.s.set_autosave(r3d_core::data_dir().map(|d| d.join("autosave")));
		}
		let mut spaces = dock::defaults();
		let mut at = 0;
		if let Some((i, l)) = start.spaces.filter(|s| !s.1.is_empty()) {
			spaces = l.iter().map(Workspace::load).collect();
			at = i.min(spaces.len() - 1);
		}
		let mut app = App { cx, spaces, at, bridge: None, title: String::new(), closing: false, seen: 0, welcome: None, right: Default::default() };
		if start.welcome && app.cx.prefs.welcome {
			app.greet();
		}
		Ok(app)
	}
	/// Requests of agents run here, on the thread that owns the session, between two pictures.
	fn agents(&mut self) {
		if self.cx.prefs.agents && self.bridge.is_none() {
			let (ctx, wake) = (self.cx.ctx.clone(), self.cx.wake.clone());
			match r3d_mcp::Bridge::open(move || {
				wake.store(true, Ordering::Relaxed);
				ctx.request_repaint();
			}) {
				Ok(b) => self.bridge = Some(b),
				Err(e) => {
					self.cx.prefs.agents = false;
					self.cx.fail(format!("{e:#}"));
				}
			}
		} else if !self.cx.prefs.agents {
			self.bridge = None;
		}
		let asked = self.cx.wake.swap(false, Ordering::Relaxed);
		let Some(b) = &self.bridge else { return };
		let begin = std::time::Instant::now();
		if asked && self.cx.sketch.typing.is_some() {
			// words being typed become one step before somebody else changes the file
			sketch::finish(&mut self.cx);
		}
		// not while the mouse is in the middle of something
		while !self.cx.busy() && begin.elapsed().as_millis() < 30 {
			let Ok(p) = b.requests.try_recv() else { return };
			self.cx.commit();
			if !self.cx.patient && r3d_addon::meant(&self.cx.s.reg, &p.request) {
				self.cx.work_for(p);
				break;
			}
			let a = r3d_mcp::answer(&mut self.cx.s, &p.request);
			let _ = p.reply.send(a);
			self.cx.last = None;
		}
		self.cx.ctx.request_repaint();
	}
	fn global_keys(&mut self) {
		let cx = &mut self.cx;
		if cx.busy() || cx.choices.is_some() || cx.ask.is_some() || cx.palette.is_some() || cx.leave.is_some() {
			return;
		}
		if cx.press("F3") {
			cx.palette = Some(Default::default());
		}
		if cx.press("F9") {
			if cx.last.is_some() {
				cx.unfold = Some(!cx.unfolded);
			} else {
				cx.say(tr("There is no last operation to change"));
			}
		}
		if cx.press("Ctrl+Q") {
			cx.quit = true;
		}
		if cx.press("Ctrl+,") {
			cx.show_editor = Some("preferences");
		}
		let at = cx.ctx.input(|i| i.pointer.latest_pos());
		if cx.press("Q") {
			cx.popup = Some((menus::FAVORITES.into(), at.unwrap_or_else(|| cx.ctx.content_rect().center())));
		}
		if cx.press("Ctrl+Space") || cx.press("Ctrl+Alt+Space") {
			self.spaces[self.at].fill(at);
		}
		let mut next = None;
		for (k, d) in [("Ctrl+PageUp", self.spaces.len() - 1), ("Ctrl+PageDown", 1)] {
			if cx.press(k) {
				next = Some((self.at + d) % self.spaces.len());
			}
		}
		if cx.press("Space") {
			let on = cx.playing();
			cx.play(!on, false);
		}
		if cx.press("Shift+Ctrl+Space") {
			let on = cx.playing();
			cx.play(!on, true);
		}
		if cx.playing() && cx.press("Esc") {
			cx.play(false, false);
		}
		let t = cx.time();
		let (a, b) = cx.range();
		for (k, f) in [("ArrowRight", t.floor() + 1.0), ("ArrowLeft", t.ceil() - 1.0), ("Shift+ArrowLeft", a as f64), ("Shift+ArrowRight", b as f64)] {
			if cx.press(k) {
				cx.go(f);
			}
		}
		if cx.press("ArrowUp") {
			editors::timeline::jump(cx, 1);
		}
		if cx.press("ArrowDown") {
			editors::timeline::jump(cx, -1);
		}
		if cx.press("F12") {
			cx.invoke("render.still");
		}
		if cx.press("Ctrl+F12") {
			let (a, b) = cx.range();
			let st = cx.s.doc.active_scene().frame_step.max(1) as usize;
			cx.render((a..=b).step_by(st).collect());
		}
		if cx.press("Ctrl+Shift+S") {
			let old = cx.s.path.take();
			cx.invoke("file.save");
			if cx.s.path.is_none() {
				cx.s.path = old;
			}
		}
		cx.shortcuts(&[]);
		cx.presses.clear();
		if let Some(i) = next {
			self.go_to(i);
		}
	}
	fn frame(&mut self, ui: &mut egui::Ui) {
		let ctx = ui.ctx().clone();
		theme::follow_language(&ctx);
		self.cx.finish_work();
		addons::tend(&mut self.cx);
		self.cx.presses = keys::presses(&ctx);
		shown::sweep(&self.cx);
		if std::mem::replace(&mut self.seen, self.at) != self.at {
			// pictures of a big window take hundreds of megabytes on the card, for every view
			self.spaces.iter_mut().enumerate().filter(|s| s.0 != self.at).for_each(|s| s.1.rest());
		}
		if let Some(c) = self.cx.gpu.complaint() {
			self.cx.fail(format!("the graphics card refused the work: {}", c));
		}
		// Tab changes the mode; it must not walk to a button that the next Enter or Space would press
		if !ctx.text_edit_focused() && self.cx.ask.is_none() && self.cx.leave.is_none() {
			ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
		}
		if self.cx.popup.is_some() {
			self.cx.menu_keys = std::mem::take(&mut self.cx.presses);
		}
		if let Some(k) = self.cx.send.take().and_then(keys::press) {
			self.cx.presses.push(k);
		}
		if self.cx.sketch.typing() {
			// letters now, not shortcuts
			self.cx.presses.clear();
		}
		self.cx.frame = None;
		let k = &mut self.cx.sketch;
		k.last = std::mem::take(&mut k.pages);
		k.colors.retain(|id, _| k.last.iter().any(|p| p.id == *id));
		k.papers.retain(|id, _| self.cx.views.iter().any(|v| v.0 == *id));
		self.cx.views.clear();
		self.cx.eyes.clear();
		self.cx.planes.clear();
		self.cx.sheet = None;
		self.cx.spots.clear();
		self.cx.pictures.clear();
		let asked = self.cx.ask.is_some();
		let leaving = self.cx.leave.is_some();
		if asked || leaving || self.cx.palette.is_some() || self.cx.choices.is_some() {
			self.cx.presses.clear();
		}
		if self.cx.work.is_some() {
			menus::working(&mut self.cx, &ctx);
		}
		if self.cx.flat.is_some() || self.cx.held.is_some() {
			// everything else stands still while things are moved
			let r = ctx.content_rect();
			egui::Area::new(egui::Id::unique("grab")).order(egui::Order::Foreground).fixed_pos(r.min).show(&ctx, |ui| ui.allocate_rect(r, egui::Sense::click_and_drag()).on_hover_cursor(if self.cx.held.is_some() { egui::CursorIcon::Move } else { egui::CursorIcon::ResizeHorizontal }));
		}
		egui::Panel::top("top").exact_size(title::HEIGHT).resizable(false).show_separator_line(false).frame(egui::Frame::new().fill(theme::HEADER)).show(ui, |ui| self.title_bar(ui));
		egui::Panel::bottom("status").exact_size(24.0).resizable(false).show_separator_line(false).frame(egui::Frame::new().fill(theme::HEADER).inner_margin(egui::Margin::symmetric(10, 0))).show(ui, |ui| self.status_bar(ui));
		egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::BG)).show(ui, |ui| dock::show(&mut self.cx, ui, &mut self.spaces[self.at]));
		self.welcome(&ctx);
		self.global_keys();
		menus::popup(&mut self.cx, &ctx);
		menus::choices(&mut self.cx, &ctx);
		menus::palette(&mut self.cx, &ctx);
		menus::ask(&mut self.cx, &ctx, asked);
		self.leave(&ctx, leaving);
		menus::toasts(&mut self.cx, &ctx);
		self.borders(&ctx);
		if std::mem::take(&mut self.cx.greet) {
			self.greet();
		}
		if let Some(k) = self.cx.show_editor.take() {
			self.spaces[self.at].show(k);
		}
		self.cx.end_frame();
		self.cx.listen();
	}
	/// Do what waits for unsaved work to be out of the way, once it is.
	fn leave(&mut self, ctx: &egui::Context, there: bool) {
		let Some(then) = self.cx.leave.take() else { return };
		// it is for the window, not for the editor drawn last
		self.cx.area = None;
		if self.cx.s.dirty() && !self.cx.sure {
			match menus::unsaved(&self.cx, ctx, there) {
				None => return self.cx.leave = Some(then),
				Some(Unsaved::Stay) => return,
				Some(Unsaved::Drop) => {}
				Some(Unsaved::Save) => {
					self.cx.invoke("file.save");
					if self.cx.s.dirty() {
						return;
					}
				}
			}
		}
		let old = std::mem::replace(&mut self.cx.sure, true);
		match then {
			Then::Quit => {
				self.closing = true;
				ctx.send_viewport_cmd(egui::ViewportCommand::Close);
			}
			Then::Invoke(id, p) => self.cx.invoke_with(id, p),
			Then::Run(id, p) => drop(self.cx.run(id, p)),
			Then::New(i) => self.new_file(i),
		}
		self.cx.sure = old;
		ctx.request_repaint();
	}
	/// The window is about to close: not while there is unsaved work.
	fn close(&mut self, ctx: &egui::Context) {
		if ctx.input(|i| i.viewport().close_requested()) && !self.closing {
			if self.cx.s.dirty() && !self.cx.sure {
				ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
				self.cx.leave = Some(Then::Quit);
				// the question is in the window, which may be out of sight
				if ctx.input(|i| i.viewport().minimized) == Some(true) {
					ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
				}
				ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
			} else {
				self.closing = true;
			}
		}
		if std::mem::take(&mut self.cx.quit) {
			ctx.send_viewport_cmd(egui::ViewportCommand::Close);
		}
	}
	fn dropped(&mut self, ctx: &egui::Context) {
		#[cfg(target_os = "macos")]
		if let Some(p) = finder::come_in(ctx).pop() {
			self.cx.leave = Some(Then::Run("file.open", json!({ "path": p })));
		}
		let l: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
		if l.is_empty() || editors::sequencer::dropped(&mut self.cx, &l, ctx.input(|i| i.pointer.latest_pos())) {
			return;
		}
		for p in l {
			let e = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
			if e == "svg" {
				self.cx.run("svg.import", json!({ "path": p }));
			} else if matches!(e.as_str(), "json" | "lottie") {
				self.cx.run("lottie.import", json!({ "path": p }));
			} else if e == "r3d" {
				self.cx.leave = Some(Then::Run("file.open", json!({ "path": p })));
			} else {
				// the same way an agent would import it
				let r = r3d_mcp::call(&mut self.cx.s, "file", json!({ "action": "import", "path": p }));
				if let Err(e) = r {
					self.cx.fail(format!("{e:#}"));
				}
			}
		}
	}
}

impl eframe::App for App {
	fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
		self.agents();
		self.close(ctx);
		let name = self.cx.s.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or(tr("untitled").into());
		let t = format!("{}{name} — {}", if self.cx.s.dirty() { "● " } else { "" }, r3d_core::APP_NAME);
		if t != self.title {
			ctx.send_viewport_cmd(egui::ViewportCommand::Title(t.clone()));
			self.title = t;
		}
		self.dropped(ctx);
	}
	fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
		self.frame(ui);
	}
	fn raw_input_hook(&mut self, _: &egui::Context, i: &mut egui::RawInput) {
		self.right.change(self.cx.prefs.alt_right, &mut i.events);
	}
	fn save(&mut self, s: &mut dyn eframe::Storage) {
		eframe::set_value(s, PREFS, &self.cx.prefs);
		let l: Vec<SavedSpace> = self.spaces.iter().map(|w| w.save()).collect();
		eframe::set_value(s, SPACES, &(self.at, l));
	}
}
