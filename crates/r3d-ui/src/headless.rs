//! The same window without a window: for tests, and for pictures of the interface.
use crate::{App, Start};
use anyhow::{Context as _, Result};
use egui::{Event, Modifiers, PointerButton, Pos2, Rect, Vec2};
use r3d_core::Registry;
use r3d_gpu::Gpu;
use r3d_gpu::wgpu;
use std::path::PathBuf;
use std::sync::Arc;

pub const LEFT: PointerButton = PointerButton::Primary;

pub struct Headless {
	pub(crate) app: App,
	ctx: egui::Context,
	size: Vec2,
	scale: f32,
	time: f64,
	pointer: Pos2,
	mods: Modifiers,
	out: Option<egui::FullOutput>,
	/// frames the card is still busy with
	sent: std::collections::VecDeque<wgpu::SubmissionIndex>,
	/// pictures the last frame was the last to show
	needless: Vec<egui::TextureId>,
	/// the window is told to close in the next frame
	shut: bool,
	gone: bool,
}
type Places = Arc<Vec<(String, Pos2)>>;
/// Editors note down here where things are on the screen, when somebody drives the window without seeing it.
pub(crate) fn note(ctx: &egui::Context, f: impl FnOnce() -> Vec<(String, Pos2)>) {
	let id = egui::Id::unique("places");
	if ctx.data(|d| d.get_temp::<Places>(id)).is_some() {
		ctx.data_mut(|d| d.insert_temp::<Places>(id, Arc::new(f())));
	}
}
#[derive(Debug)]
struct Dropped(PathBuf);
impl egui::DroppedFile for Dropped {
	fn path(&self) -> &std::path::Path {
		&self.0
	}
	fn bytes(&self) -> Result<Vec<u8>, String> {
		std::fs::read(&self.0).map_err(|e| e.to_string())
	}
}
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

impl Headless {
	pub fn new(reg: Arc<Registry>, open: Option<PathBuf>, size: [f32; 2], scale: f32) -> Result<Headless> {
		crate::dialog::hush(Vec::new());
		let gpu = Gpu::shared()?;
		let ctx = egui::Context::default();
		let renderer = egui_wgpu::Renderer::new(&gpu.device, FORMAT, Default::default());
		let state = egui_wgpu::RenderState {
			adapter: gpu.adapter.clone(),
			available_adapters: Vec::new(),
			instance: gpu.instance.clone(),
			device: gpu.device.clone(),
			queue: gpu.queue.clone(),
			target_format: FORMAT,
			renderer: Arc::new(egui::mutex::RwLock::new(renderer)),
		};
		let mut app = App::new(&ctx, state, reg, gpu, Start { open, language: Some(0), ..Default::default() })?;
		app.cx.prefs.agents = false;
		app.cx.patient = true;
		app.cx.sure = true;
		ctx.data_mut(|d| d.insert_temp::<Places>(egui::Id::unique("places"), Arc::default()));
		let mut h = Headless { app, ctx, size: size.into(), scale, time: 0.0, pointer: Pos2::ZERO, mods: Modifiers::NONE, out: None, sent: Default::default(), needless: Vec::new(), shut: false, gone: false };
		h.frames(3);
		Ok(h)
	}
	/// Begin with the scene a new file has. The window does so by itself; here the document is empty at first.
	pub fn start_scene(&mut self) {
		self.app.cx.s.reset(r3d_core::commands::start_scene(), None);
		self.app.cx.file += 1;
		self.frames(3);
	}
	pub fn frame(&mut self, events: Vec<Event>) {
		self.next(events, Vec::new());
	}
	/// Files let go over a place of the window.
	pub fn drop_files(&mut self, l: &[PathBuf], at: Pos2) {
		self.point(at.x, at.y);
		self.next(Vec::new(), l.iter().map(|p| Arc::new(Dropped(p.clone())) as egui::DroppedFileHandle).collect());
		self.frames(3);
	}
	fn next(&mut self, events: Vec<Event>, dropped_files: Vec<egui::DroppedFileHandle>) {
		self.time += 1.0 / 60.0;
		let mut i = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)), time: Some(self.time), events, dropped_files, focused: true, max_texture_side: Some(8192), ..Default::default() };
		let shut = std::mem::take(&mut self.shut);
		let v = i.viewports.entry(i.viewport_id).or_default();
		v.native_pixels_per_point = Some(self.scale);
		v.events.extend(shut.then_some(egui::ViewportEvent::Close));
		let app = &mut self.app;
		app.agents();
		app.right.change(app.cx.prefs.alt_right, &mut i.events);
		let mut o = self.ctx.run_ui(i, |ui| {
			app.close(ui.ctx());
			app.dropped(ui.ctx());
			app.frame(ui);
		});
		// as the window library does it
		let said = |c| o.viewport_output.values().any(|v| v.commands.contains(&c));
		self.gone |= shut && !said(egui::ViewportCommand::CancelClose);
		self.shut = said(egui::ViewportCommand::Close);
		// pictures go to the card at once, as in a window; those of the frame before are not needed any longer
		{
			let cx = &self.app.cx;
			let mut r = cx.wgpu.renderer.write();
			std::mem::take(&mut self.needless).iter().for_each(|id| r.free_texture(id));
			for (id, l) in std::mem::take(&mut o.textures_delta.set) {
				l.iter().for_each(|d| r.update_texture(&cx.gpu.device, &cx.gpu.queue, id, d));
			}
			self.needless = std::mem::take(&mut o.textures_delta.free).into_iter().collect();
		}
		self.out = Some(o);
		// nothing is put on a screen here that would slow the frames down to what the card can do; without a limit, work and
		// memory for it pile up until neither is left
		let g = &self.app.cx.gpu;
		self.sent.push_back(g.queue.submit(None));
		if self.sent.len() > 3 {
			let _ = g.device.poll(wgpu::PollType::Wait { submission_index: self.sent.pop_front(), timeout: None });
		}
	}
	pub fn frames(&mut self, n: usize) {
		(0..n).for_each(|_| self.frame(Vec::new()));
	}
	pub fn workspace(&mut self, name: &str) -> bool {
		let Some(i) = self.app.spaces.iter().position(|s| s.name == name) else { return false };
		self.app.at = i;
		self.frames(2);
		true
	}
	/// Nothing but one editor in the window, with the settings it keeps.
	pub fn only(&mut self, kind: &str, state: serde_json::Value) {
		if self.app.spaces.len() > 1 && self.app.spaces.last().is_some_and(|l| crate::editors::LIST.iter().any(|e| e.id == l.name)) {
			self.app.spaces.pop();
		}
		self.app.spaces.push(crate::dock::alone(kind, &state));
		self.app.at = self.app.spaces.len() - 1;
		self.frames(2);
	}
	/// Shading of the 3D views: Wire, Solid, Material or Rendered; waits until a traced picture is clean.
	pub fn shading(&mut self, s: &str) {
		self.app.cx.shading = Some(s.into());
		self.frames(3);
		if s == "Material" || s == "Rendered" {
			let begin = std::time::Instant::now();
			while begin.elapsed().as_secs_f32() < 12.0 && !self.app.cx.traced {
				self.frame(Vec::new());
				std::thread::sleep(std::time::Duration::from_millis(5));
			}
			self.frames(3);
		}
		self.app.cx.shading = None;
	}
	/// Turn the wheel by so many notches, away from the hand when positive.
	pub fn wheel(&mut self, n: f32) {
		for _ in 0..n.abs() as usize {
			self.frame(vec![Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: Vec2::new(0.0, n.signum()), modifiers: self.mods, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown }]);
		}
	}
	/// Choose a tool of the shelf by its name: select, move, mesh.knife, measure ... or a brush where the mode has brushes.
	pub fn tool(&mut self, id: &str) {
		if let Some(k) = crate::editors::brush::kit(self.app.cx.s.mode) {
			return crate::editors::brush::choose(&mut self.app.cx, k, id);
		}
		self.app.cx.pick_tool = Some(id.into());
		self.frames(2);
		self.app.cx.pick_tool = None;
	}
	/// Show a tab of the properties: object, modifiers, data, material ...
	pub fn properties(&mut self, tab: &str) {
		self.app.cx.pick_tab = Some(tab.into());
		self.frames(3);
		self.app.cx.pick_tab = None;
	}
	/// Lengths and angles measured in the scene.
	pub fn rulers(&self) -> Vec<Vec<glam::Vec3>> {
		crate::editors::measure::rulers(&self.app.cx)
	}
	/// Settings of the 3D views by their names, such as {"face_normals": true, "stats": true}.
	pub fn overlays(&mut self, l: &serde_json::Value) {
		self.app.cx.overlays = Some(l.clone());
		self.frames(2);
		self.app.cx.overlays = None;
	}
	pub fn workspaces(&self) -> Vec<String> {
		self.app.spaces.iter().map(|s| s.name.clone()).collect()
	}
	pub fn point(&mut self, x: f32, y: f32) {
		self.pointer = Pos2::new(x, y);
		self.frame(vec![Event::PointerMoved(self.pointer)]);
	}
	pub fn pointer(&self) -> Pos2 {
		self.pointer
	}
	pub fn button(&mut self, button: PointerButton, pressed: bool) {
		self.frame(vec![Event::PointerButton { pos: self.pointer, button, pressed, modifiers: self.mods }]);
	}
	/// Along these points with Ctrl and the right button.
	pub fn lasso(&mut self, l: &[Pos2]) {
		self.hold(Modifiers::COMMAND | Modifiers::CTRL);
		self.point(l[0].x, l[0].y);
		self.button(PointerButton::Secondary, true);
		for w in l.windows(2) {
			(1..=4).map(|i| w[0] + (w[1] - w[0]) * (i as f32 / 4.0)).for_each(|p| self.point(p.x, p.y));
		}
		self.button(PointerButton::Secondary, false);
		self.hold(Modifiers::NONE);
		self.frames(2);
	}
	/// Every panel is open from now on.
	pub fn unfold(&mut self) {
		self.ctx.data_mut(|d| d.insert_temp(egui::Id::unique(crate::props::UNFOLDED), true));
	}
	pub fn click(&mut self, x: f32, y: f32) {
		self.point(x, y);
		self.button(PointerButton::Primary, true);
		self.button(PointerButton::Primary, false);
		self.frame(Vec::new());
	}
	/// Where a node (`Noise`) or a socket (`Noise.Scale`, outputs `Noise.>Fac`) is on the screen.
	pub fn place(&self, name: &str) -> Option<Pos2> {
		self.ctx.data(|d| d.get_temp::<Places>(egui::Id::unique("places")))?.iter().find(|p| p.0 == name).map(|p| p.1)
	}
	/// Middle of every place where a text is on the screen, from the back to the front.
	pub fn texts(&self, t: &str) -> Vec<Pos2> {
		fn find(s: &egui::Shape, t: &str, out: &mut Vec<Pos2>) {
			match s {
				egui::Shape::Vec(l) => l.iter().for_each(|s| find(s, t, out)),
				egui::Shape::Text(x) if x.galley.text().trim() == t => out.push(x.pos + x.galley.rect.center().to_vec2()),
				_ => {}
			}
		}
		let mut out = Vec::new();
		self.out.iter().flat_map(|o| &o.shapes).for_each(|s| find(&s.shape, t, &mut out));
		if out.is_empty() {
			// behind an icon
			let bare = |s: &str| s.trim_start_matches(|c: char| c.is_whitespace() || ('\u{e000}'..='\u{f8ff}').contains(&c)).trim_end().to_string();
			out.extend(self.words().iter().filter(|w| bare(&w.0) == t).map(|w| w.1.center()));
		}
		out
	}
	/// All that is written on the screen, from the back to the front.
	pub fn written(&self) -> Vec<String> {
		fn find(s: &egui::Shape, out: &mut Vec<String>) {
			match s {
				egui::Shape::Vec(l) => l.iter().for_each(|s| find(s, out)),
				egui::Shape::Text(x) => out.push(x.galley.text().into()),
				_ => {}
			}
		}
		let mut out = Vec::new();
		self.out.iter().flat_map(|o| &o.shapes).for_each(|s| find(&s.shape, &mut out));
		out
	}
	/// The one in front.
	pub fn text(&self, t: &str) -> Option<Pos2> {
		self.texts(t).pop()
	}
	/// Click on a text.
	pub fn click_text(&mut self, t: &str) -> bool {
		let Some(p) = self.text(t) else { return false };
		self.click(p.x, p.y);
		self.frames(2);
		true
	}

	/// "G", "Shift+A", "Esc" ...
	pub fn key(&mut self, k: &str) {
		let mut m = Modifiers::NONE;
		let mut name = k;
		while let Some((a, b)) = name.split_once('+').filter(|s| !s.1.is_empty()) {
			match a {
				"Ctrl" => (m.ctrl, m.command) = (true, true),
				"Shift" => m.shift = true,
				_ => m.alt = true,
			}
			name = b;
		}
		let Some((key, _, pad)) = crate::keys::parse(name) else { return };
		let ev = |pressed| Event::Key { key, physical_key: Some(if pad { crate::keys::PAD } else { key }), pressed, repeat: false, modifiers: m };
		self.mods = m;
		self.frame(vec![Event::ModifiersChanged(m)]);
		let mut l = vec![ev(true)];
		if name.chars().count() == 1 && !m.ctrl && !m.alt {
			l.push(Event::Text(if m.shift { name.to_uppercase() } else { name.to_lowercase() }));
		}
		self.frame(l);
		self.frame(vec![ev(false)]);
		self.mods = Modifiers::NONE;
		self.frame(vec![Event::ModifiersChanged(self.mods)]);
	}
	pub fn type_text(&mut self, t: &str) {
		self.frame(vec![Event::Text(t.into())]);
	}
	pub fn keys(&mut self, l: &[&str]) {
		l.iter().for_each(|k| self.key(k));
	}
	/// Bring the add-ons in from a folder of the user (`None`: the one of the person at this computer), as the window does
	/// when it opens.
	pub fn addons(&mut self, dir: Option<PathBuf>) {
		let c = self.ctx.clone();
		r3d_addon::start_in(&mut self.app.cx.s, dir.or_else(r3d_core::data_dir), r3d_addon::files::home(), Some(Arc::new(move || c.request_repaint())));
		self.settle();
	}
	/// Wait until all add-ons are read and all their panels have answered.
	pub fn settle(&mut self) {
		let begin = std::time::Instant::now();
		self.frames(2);
		while begin.elapsed().as_secs() < 60 && (self.app.cx.work.is_some() || r3d_addon::of(&self.app.cx.s).is_some_and(|h| h.busy())) {
			std::thread::sleep(std::time::Duration::from_millis(5));
			self.frame(Vec::new());
		}
		self.frames(3);
	}
	/// A long command runs beside the window right now.
	pub fn working(&self) -> bool {
		self.app.cx.work.is_some()
	}
	/// Let agents in, as the setting in the window does; the port they come through.
	pub fn agents(&mut self) -> Option<u16> {
		self.app.cx.prefs.agents = true;
		self.frame(Vec::new());
		self.app.bridge.as_ref().map(|b| b.port)
	}
	/// Ask about unsaved work, as the window does. Otherwise it may go here without a word.
	pub fn careful(&mut self) {
		self.app.cx.sure = false;
	}
	/// Press the X of the window.
	pub fn close(&mut self) {
		self.shut = true;
		self.frames(4);
	}
	/// The program has ended.
	pub fn gone(&self) -> bool {
		self.gone
	}
	/// Does a widget wait for keys?
	pub fn focused(&self) -> bool {
		self.ctx.memory(|m| m.focused().is_some())
	}
	/// What the next question for files gets as its answer; without one it is as good as cancelled.
	pub fn answer(&mut self, l: &[PathBuf]) {
		crate::dialog::hush(l.to_vec());
	}
	/// Titles of the dialogs that would have opened since the last call.
	pub fn asked(&mut self) -> Vec<String> {
		crate::dialog::asked()
	}
	/// Everything on the screen that can be clicked, from the back to the front, with the text that is written on it.
	pub fn buttons(&self) -> Vec<(egui::Id, Rect, String)> {
		let l: Vec<_> = self.ctx.viewport(|v| {
			let w = &v.prev_pass.widgets;
			w.layers().flat_map(|(_, l)| l.iter().filter(|w| w.enabled && w.sense.senses_click() && w.interact_rect.is_positive()).map(|w| (w.id, w.interact_rect)).collect::<Vec<_>>()).collect()
		});
		let words = self.words();
		l.into_iter().map(|(id, r)| (id, r, words.iter().filter(|w| r.contains(w.1.center())).map(|w| w.0.as_str()).collect::<Vec<_>>().join(" "))).collect()
	}
	/// All texts on the screen: what they say, where they lie, and the part of the window they are cut at.
	pub fn words(&self) -> Vec<(String, Rect, Rect)> {
		fn find(s: &egui::Shape, clip: Rect, out: &mut Vec<(String, Rect, Rect)>) {
			match s {
				egui::Shape::Vec(l) => l.iter().for_each(|s| find(s, clip, out)),
				egui::Shape::Text(x) if !x.galley.text().trim().is_empty() => out.push((x.galley.text().trim().into(), x.visual_bounding_rect(), clip)),
				_ => {}
			}
		}
		let mut out = Vec::new();
		self.out.iter().flat_map(|o| &o.shapes).for_each(|s| find(&s.shape, s.clip_rect, &mut out));
		out
	}
	/// Everything that was reported as gone wrong since the last call.
	pub fn errors(&mut self) -> Vec<String> {
		std::mem::take(&mut self.app.cx.failed)
	}
	/// The command that ran last and what it was given.
	pub fn last(&self) -> Option<(&'static str, serde_json::Value)> {
		self.app.cx.last.as_ref().map(|l| (l.id, l.params.clone()))
	}
	/// How long a simulation may keep the picture waiting, in milliseconds; 0 = until it is there. A real window waits 25.
	pub fn patience(&mut self, ms: u32) {
		self.app.cx.eval.patience.store(ms, std::sync::atomic::Ordering::Relaxed);
	}
	/// Is an older state of a simulation shown, because the right one is not there yet?
	pub fn late(&self) -> bool {
		self.app.cx.late.is_some()
	}
	pub fn session(&mut self) -> &mut r3d_core::Session {
		&mut self.app.cx.s
	}
	/// Middle of the biggest 3D view on the screen.
	pub fn view(&self) -> Option<Pos2> {
		self.app.cx.views.iter().map(|v| v.1).max_by(|a, b| a.area().total_cmp(&b.area())).map(|r| r.center())
	}
	/// The biggest 3D view on the screen.
	pub fn view_rect(&self) -> Option<Rect> {
		self.app.cx.views.iter().map(|v| v.1).max_by(|a, b| a.area().total_cmp(&b.area()))
	}
	/// Where a point of the world is on the screen, in the first 3D view.
	pub fn see(&self, p: glam::Vec3) -> Option<Pos2> {
		self.app.cx.eyes.first()?.at(p)
	}
	/// Middle of a widget that told its place, by its name.
	pub fn spot(&self, name: &str) -> Option<Pos2> {
		self.app.cx.spots.iter().find(|s| s.0 == name).map(|s| s.1.center())
	}
	/// Field of a parameter in the form that is open, for example of the last operation.
	pub fn field(&self, name: &str) -> Option<Pos2> {
		self.ctx.data(|d| d.get_temp::<Rect>(crate::props::field_id(name))).map(|r| r.center())
	}
	/// Where texture coordinates are on the screen, in the UV editor.
	pub fn sheet(&self, u: f32, v: f32) -> Option<Pos2> {
		self.app.cx.sheet.map(|(_, (o, k))| o + Vec2::new(u * k.x, -v * k.y))
	}
	/// Where a point of the active drawing is on the screen: on the canvas, or in the 3D view.
	pub fn paper(&self, p: glam::Vec2) -> Option<Pos2> {
		self.app.cx.sketch.pages.first()?.to(p.extend(0.0))
	}
	/// Wait for what is worked on in the background (as pictures and tests want it), or go on as the window does.
	pub fn patient(&mut self, on: bool) {
		self.app.cx.patient = on;
	}
	/// Tests make no noise.
	pub fn silent(&mut self) {
		self.app.cx.prefs.sound = false;
	}
	/// The editor the active drawing is shown in.
	pub fn page(&self) -> Option<Rect> {
		self.app.cx.sketch.pages.first().map(|p| p.rect)
	}
	/// Tools and colours for drawing.
	pub fn draw(&mut self) -> &mut crate::sketch::Settings {
		&mut self.app.cx.prefs.draw
	}
	/// Where frames and values lie in an editor with a time axis: timeline, dopesheet, graph, nla.
	pub fn plane(&self, kind: &str) -> Option<crate::flat::Plane> {
		self.app.cx.planes.iter().find(|p| p.0 == kind).map(|p| p.1)
	}
	/// Show an image in the image editor; where it lies on the screen then.
	pub fn image(&mut self, name: &str) -> Option<Rect> {
		self.app.cx.image = Some(name.into());
		self.show("image");
		self.app.cx.pictures.iter().find(|p| p.0 == name).map(|p| p.1)
	}
	/// Where a picture lies that some editor shows already.
	pub fn shown(&self, name: &str) -> Option<Rect> {
		self.app.cx.pictures.iter().find(|p| p.0 == name).map(|p| p.1)
	}
	/// Open the side panel of the 3D views with this tab: 0 item, 1 tool, 2 view.
	pub fn tab(&mut self, i: u8) {
		self.app.cx.tab = Some(i);
		self.frames(2);
		self.app.cx.tab = None;
	}
	/// The card a window begins with.
	pub fn greet(&mut self) {
		self.app.greet();
		self.frames(3);
	}
	/// Bring an editor to the front, or open it.
	pub fn show(&mut self, kind: &'static str) {
		self.app.cx.show_editor = Some(kind);
		self.frames(3);
	}
	/// Where an editor of this workspace can be taken hold of: its name or its tab.
	pub fn handle(&self, kind: &str) -> Option<Pos2> {
		let w = &self.app.spaces[self.app.at];
		let id = w.dock.iter_all_tabs().find(|t| t.1.kind == kind)?.1.id;
		crate::carry::handle_of(&self.ctx, id).map(|r| r.center())
	}
	/// The places of this workspace with their editors, as in `outliner+assets view3d | info`; windows stand after a line.
	pub fn places(&self) -> String {
		self.app.spaces[self.app.at].told()
	}
	/// Press, move in steps, let go.
	pub fn drag(&mut self, from: Pos2, to: Pos2, button: PointerButton) {
		self.carry(from, to, button);
		self.button(button, false);
		self.frames(2);
	}
	/// The same without letting go.
	pub fn carry(&mut self, from: Pos2, to: Pos2, button: PointerButton) {
		self.point(from.x, from.y);
		self.button(button, true);
		for i in 1..=6 {
			let p = from + (to - from) * (i as f32 / 6.0);
			self.point(p.x, p.y);
		}
	}
	/// Hold keys such as Shift while something else happens; nothing lets go.
	pub fn hold(&mut self, m: Modifiers) {
		self.mods = m;
		self.frame(vec![Event::ModifiersChanged(m)]);
	}
	/// Alt and the right button work as the middle one.
	pub fn alt_right(&mut self, on: bool) {
		self.app.cx.prefs.alt_right = on;
	}
	/// What the window shows, as RGB rows.
	pub fn picture(&mut self) -> Result<(usize, usize, Vec<u8>)> {
		self.frames(1);
		// the frame that counts begins after the last small picture is there
		while !crate::editors::brush::pictures_ready() {
			std::thread::sleep(std::time::Duration::from_millis(20));
		}
		self.frames(1);
		let o = self.out.take().context("nothing was drawn")?;
		let g = self.app.cx.gpu.clone();
		let (w, h) = ((self.size.x * self.scale) as u32, (self.size.y * self.scale) as u32);
		let jobs = self.ctx.tessellate(o.shapes, o.pixels_per_point);
		let t = g.device.create_texture(&wgpu::TextureDescriptor {
			label: Some("window"),
			size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
			mip_level_count: 1,
			sample_count: 1,
			dimension: wgpu::TextureDimension::D2,
			format: FORMAT,
			usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
			view_formats: &[],
		});
		let v = t.create_view(&Default::default());
		let screen = egui_wgpu::ScreenDescriptor { size_in_pixels: [w, h], pixels_per_point: o.pixels_per_point };
		let mut enc = g.device.create_command_encoder(&Default::default());
		let mut r = self.app.cx.wgpu.renderer.write();
		let extra = r.update_buffers(&g.device, &g.queue, &mut enc, &jobs, &screen);
		{
			let p = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
				label: Some("window"),
				color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &v, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })],
				..Default::default()
			});
			r.render(&mut p.forget_lifetime(), &jobs, &screen);
		}
		g.queue.submit(extra.into_iter().chain([enc.finish()]));
		drop(r);
		let px = g.read_texture(&t)?;
		Ok((w as usize, h as usize, px.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect()))
	}
}
