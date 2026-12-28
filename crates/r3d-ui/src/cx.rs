//! What all editors share: the session, the card, the evaluated scene, running commands, playback, messages.
use crate::i18n::tr;
use crate::tool::Tool;
use anyhow::Result;
use r3d_core::{DataRef, Document, Id, Mode, Object, PropKind, Session, Undo, Value};
use r3d_eval::{EvalScene, Evaluator, Options};
use r3d_gpu::Gpu;
use r3d_render::view::Renderer;
use r3d_render::{RenderJob, Studio};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
	/// 0 = English, the others as in `i18n::LANGUAGES`
	pub language: Option<u8>,
	pub scale: f32,
	/// Orbit round the selection instead of the middle of the view
	pub orbit_selection: bool,
	pub zoom_to_mouse: bool,
	/// Left mouse with Alt turns the view, for mice without a middle button
	pub emulate_middle: bool,
	/// Right mouse with Alt is the middle button, in every editor
	pub alt_right: bool,
	pub autosave: bool,
	pub agents: bool,
	/// Keys land on whole frames when they are moved with the mouse
	pub snap_frames: bool,
	/// Sounds of the video editor while playing, and while the playhead is moved
	pub sound: bool,
	pub scrub: bool,
	pub brushes: crate::editors::brush::Brushes,
	/// Tools and colours for drawing
	pub draw: crate::sketch::Settings,
	pub recent: Vec<PathBuf>,
	/// Shortcuts changed by the user: command id to key
	pub keys: std::collections::BTreeMap<String, String>,
	/// Menu entries kept under Q: text, command, parameters
	pub favorites: Vec<[String; 3]>,
	/// Names of the editors as tabs even where one is alone, to move them with the mouse
	pub all_tabs: bool,
	/// The frame of the system round the window instead of our own
	pub system_title: bool,
	/// The card with the ways to begin, when the program starts without a file
	pub welcome: bool,
}
impl Default for Prefs {
	fn default() -> Self {
		Prefs { language: None, scale: 1.0, orbit_selection: true, zoom_to_mouse: true, emulate_middle: false, alt_right: false, autosave: true, agents: true, snap_frames: true, sound: true, scrub: true, brushes: Default::default(), draw: Default::default(), recent: Vec::new(), keys: Default::default(), favorites: Vec::new(), all_tabs: false, system_title: false, welcome: true }
	}
}

/// The command that ran last, for changing its parameters afterwards.
pub struct LastOp {
	pub id: &'static str,
	pub params: Json,
	/// number of undo steps before it ran
	pub steps: usize,
	pub before: (Document, Mode),
	pub stamp: u64,
}
struct Play {
	begin: Instant,
	from: f64,
	/// frames per second, negative = backwards
	fps: f64,
	shown: u32,
	since: Instant,
	rate: f32,
	/// somebody moved the playhead
	jumped: bool,
	/// the frame that is heard, when there is sound
	heard: Option<f64>,
}
/// Parameters being asked for before a command runs.
pub struct Ask {
	pub id: &'static str,
	pub params: Json,
}
/// What takes the place of the document, or ends the program.
pub enum Then {
	Quit,
	/// as a person starts it: files are chosen first
	Invoke(&'static str, Json),
	Run(&'static str, Json),
	/// one of the start page
	New(usize),
}
/// An editor moves something and has the mouse and the keys.
pub struct Held {
	/// it was drawn in this frame
	pub alive: bool,
	/// to go back to if nobody can finish it
	pub before: (Document, Mode),
}
/// A command on a copy of the file; the window shows how far it is and waits.
pub struct Work {
	pub label: &'static str,
	id: &'static str,
	params: Json,
	thread: std::thread::JoinHandle<(Session, Result<Json>)>,
	pub since: Instant,
	/// parameters that did work: they come back when these ones do not
	instead: Option<LastOp>,
	asked: By,
}
/// Who wants to know what came of it.
enum By {
	Person,
	/// A request of an agent; the result is the whole answer
	Agent(std::sync::mpsc::SyncSender<Option<Json>>),
	/// The script editor, which looks into `Cx::answer`
	Script,
}
struct Pending {
	label: String,
	before: (Document, Mode),
	paths: Vec<String>,
	/// commands run by fields, for the log: the last call of each
	calls: Vec<(String, Json)>,
}

pub struct Cx {
	pub s: Session,
	/// what the Viewer of the compositor shows, for all editors that show it
	pub viewer: crate::editors::image::Viewer,
	pub gpu: Arc<Gpu>,
	pub wgpu: egui_wgpu::RenderState,
	/// textures of the interface nobody shows any more
	pub gone: crate::shown::Gone,
	pub ctx: egui::Context,
	pub eval: Arc<Evaluator>,
	/// the pass of the interface in which `scene` had to show an older state of a simulation
	pub late: Option<u64>,
	pub draw: Renderer,
	pub prefs: Prefs,
	pub tool: Option<Tool>,
	/// the tool of an editor with a time axis
	pub flat: Option<crate::flat::Flat>,
	/// a brush stroke, or a setting of the brush that is being changed with the mouse
	pub stroke: Option<crate::editors::brush::Stroke>,
	pub dial: Option<crate::editors::brush::Dial>,
	/// an editor took care of them in this frame
	pub brushing: bool,
	/// where the brush would touch the surface
	pub hover: Option<crate::editors::brush::Hover>,
	/// a tool for one stroke, then the brush again
	pub once: Option<&'static str>,
	/// the brushes are shown at this place of an editor, to choose from
	pub picker: Option<(egui::Id, egui::Pos2)>,
	/// where the clone brush copies from
	pub clone_from: Option<[f32; 3]>,
	/// what is painted on in the image editor: parameters of paint.stroke
	pub flat_target: Json,
	/// tools of drawings: on the canvas and in the 3D view
	pub sketch: crate::sketch::State,
	/// where the picture of the camera is, in the view that is drawn right now and looks through it
	pub frame: Option<egui::Rect>,
	/// nobody waits at the window: pictures are finished before they are shown
	pub patient: bool,
	/// the editor whose menus are drawn right now, if it runs commands its own way
	pub area: Option<egui::Id>,
	/// what such an editor was asked to run
	pub asked: Option<(egui::Id, &'static str, Option<Json>)>,
	/// a list to choose from, at the pointer
	pub choices: Option<crate::menus::Choices>,
	/// a button ended or cancelled something: it means nothing else until it comes up
	pub muted: bool,
	pub last: Option<LastOp>,
	/// the one before, when `last` is gone or only chose something: what Shift+R does again
	pub repeat: Option<(&'static str, Json)>,
	pub ask: Option<Ask>,
	/// waits until somebody has said what becomes of unsaved work
	pub leave: Option<Then>,
	/// unsaved work may go: somebody said so, or nobody is there who could
	pub sure: bool,
	pub toasts: Vec<(Instant, bool, String)>,
	/// what went wrong, for whoever drives the window without looking at it
	pub failed: Vec<String>,
	/// 3D views on the screen in this frame
	pub views: Vec<(u64, egui::Rect)>,
	/// what these views see
	pub eyes: Vec<crate::pick::Vp>,
	/// editors with a time axis on the screen: kind, where frames and values lie
	pub planes: Vec<(&'static str, crate::flat::Plane)>,
	/// pictures in image editors on the screen: name, where they lie
	pub pictures: Vec<(String, egui::Rect)>,
	/// what the mouse and keys do right now; shown at the bottom
	pub hint: String,
	/// kind of the editor the pointer is over, or was over last
	pub under: &'static str,
	pub palette: Option<crate::menus::Palette>,
	/// editor kind to bring to the front
	pub show_editor: Option<&'static str>,
	/// show the card with the ways to begin
	pub greet: bool,
	/// key presses of this frame that nobody has used yet
	pub presses: Vec<crate::keys::Press>,
	/// a tool to start in the view that was used last
	pub start: Option<crate::tool::Start>,
	/// counts the files that were opened or begun: views frame each of them once
	pub file: u64,
	/// the view under the pointer, or the one it was over last
	pub view: u64,
	/// menu to open at the pointer: menu path
	pub popup: Option<(String, egui::Pos2)>,
	/// the editor it belongs to, if that runs commands its own way
	pub popup_area: Option<egui::Id>,
	/// an editor is in the middle of moving something
	pub held: Option<Held>,
	/// map on the screen: its editor, where 0, 0 lies and how long a unit is
	pub sheet: Option<(egui::Id, (egui::Pos2, glam::Vec2))>,
	/// where some widgets are, by a name, for whoever drives the window without looking at it
	pub spots: Vec<(String, egui::Rect)>,
	/// keys pressed while such a menu is open
	pub menu_keys: Vec<crate::keys::Press>,
	/// what was chosen in it last time: menu, entry
	pub taken: Vec<(String, usize)>,
	/// a key a menu entry stands for: the view gets it as if it was pressed
	pub send: Option<&'static str>,
	/// a tool that is more than one command driven by the mouse
	pub modal: Option<Box<dyn crate::modal::Modal>>,
	/// what the meshes and curves being edited show in the view that is drawn right now
	pub show: crate::editors::overlays::Show,
	/// tool chosen in the shelf of that view
	pub shelf: String,
	/// handle of a curve point that was taken hold of last: spline, point, the right one
	pub grip: Option<(usize, usize, bool)>,
	/// only these are shown, and what is added from the given slot on
	pub local: Option<(Vec<Id<Object>>, usize)>,
	/// F9: the settings of the last command fold out, or away
	pub unfold: Option<bool>,
	pub unfolded: bool,
	/// objects made here that were not edited yet
	pub fresh: Vec<Id<Object>>,
	/// the 3D text being typed: cursor and other end of the selection, as numbers of characters
	pub caret: Option<(Id<r3d_core::Curve>, usize, usize)>,
	pub job: Option<Arc<RenderJob>>,
	/// sounds of the edit
	follow: r3d_comp::seq::play::Follow,
	/// where the playhead was one frame ago
	scrubbed: Option<f64>,
	pub quit: bool,
	/// image the image editor should show
	pub image: Option<String>,
	/// tab the side panels of 3D views should show
	pub tab: Option<u8>,
	/// while an editor that finishes commands itself is drawn: the commands it was asked for
	pub own: Option<Vec<(&'static str, Json)>>,
	/// shading every 3D view should take on
	pub shading: Option<String>,
	/// tool the shelf of the 3D views should change to, tab the properties should show
	pub pick_tool: Option<String>,
	pub pick_tab: Option<String>,
	/// a part of the inspector somebody wants to see now
	pub turn_to: Option<&'static str>,
	/// settings every 3D view should take on, by their names
	pub overlays: Option<Json>,
	/// the traced view shows its final, clean picture
	pub traced: bool,
	/// a long command that runs beside the window
	pub work: Option<Work>,
	/// what came of the script that ran beside the window
	pub answer: Option<Result<Json>>,
	/// frame, render jobs and project add-ons were told about last
	pub(crate) told: crate::addons::Told,
	play: Option<Play>,
	scene: Option<((u64, Mode), f64, Arc<EvalScene>)>,
	bare: Option<((u64, Mode), f64, Arc<EvalScene>)>,
	pending: Option<Pending>,
	/// set by the bridge when a request came in
	pub wake: Arc<std::sync::atomic::AtomicBool>,
}

impl Cx {
	pub fn new(mut s: Session, gpu: Arc<Gpu>, wgpu: egui_wgpu::RenderState, ctx: egui::Context, prefs: Prefs) -> Result<Cx> {
		let eval = Arc::new(Evaluator::new());
		// the views move meshes on bones on the graphics card
		eval.card.store(true, Relaxed);
		s.set_ext(Studio::with(gpu.clone(), eval.clone()));
		s.ext::<r3d_paint::bake::Bakes>().window = true;
		s.ext::<Studio>().window = true;
		let draw = Renderer::new(gpu.clone())?;
		Ok(Cx {
			s,
			viewer: Default::default(),
			gpu,
			wgpu,
			gone: Default::default(),
			ctx,
			eval,
			draw,
			prefs,
			tool: None,
			flat: None,
			stroke: None,
			dial: None,
			sketch: Default::default(),
			frame: None,
			patient: false,
			brushing: false,
			hover: None,
			once: None,
			picker: None,
			clone_from: None,
			flat_target: Json::Null,
			area: None,
			asked: None,
			choices: None,
			muted: false,
			last: None,
			repeat: None,
			ask: None,
			leave: None,
			sure: false,
			toasts: Vec::new(),
			failed: Vec::new(),
			views: Vec::new(),
			eyes: Vec::new(),
			planes: Vec::new(),
			pictures: Vec::new(),
			hint: String::new(),
			under: "view3d",
			palette: None,
			show_editor: None,
			greet: false,
			presses: Vec::new(),
			start: None,
			file: 0,
			view: 0,
			popup: None,
			popup_area: None,
			spots: Vec::new(),
			held: None,
			sheet: None,
			menu_keys: Vec::new(),
			taken: Vec::new(),
			send: None,
			modal: None,
			show: Default::default(),
			shelf: String::new(),
			grip: None,
			fresh: Vec::new(),
			local: None,
			unfold: None,
			unfolded: false,
			caret: None,
			job: None,
			follow: Default::default(),
			scrubbed: None,
			quit: false,
			image: None,
			tab: None,
			own: None,
			shading: None,
			pick_tool: None,
			pick_tab: None,
			turn_to: None,
			overlays: None,
			traced: false,
			work: None,
			answer: None,
			told: Default::default(),
			play: None,
			scene: None,
			bare: None,
			late: None,
			pending: None,
			wake: Default::default(),
		})
	}

	// ---- messages
	pub fn say(&mut self, m: impl Into<String>) {
		self.toasts.push((Instant::now(), false, m.into()));
	}
	pub fn fail(&mut self, e: impl std::fmt::Display) {
		let m = e.to_string();
		let shown = crate::i18n::message(&m);
		if self.toasts.last().is_none_or(|t| t.2 != shown || t.0.elapsed().as_secs() > 2) {
			self.failed.push(m);
			let extra = self.failed.len().saturating_sub(100);
			self.failed.drain(..extra);
			self.toasts.push((Instant::now(), true, shown));
		}
	}

	pub fn spot(&mut self, name: &str, r: egui::Rect) {
		self.spots.push((name.into(), r));
	}

	// ---- keys
	/// Use up a key press of this frame.
	pub fn press(&mut self, k: &str) -> bool {
		let i = self.presses.iter().position(|p| crate::keys::is(p, k));
		i.map(|i| self.presses.remove(i)).is_some()
	}
	/// Shortcuts of commands, for the contexts an editor stands for.
	pub fn shortcuts(&mut self, contexts: &[&str]) {
		let reg = self.s.reg.clone();
		for p in std::mem::take(&mut self.presses) {
			let own = self.prefs.keys.iter().find(|(id, k)| crate::keys::is(&p, k) && reg.get(id).is_some()).and_then(|(id, _)| reg.get(id)).map(|c| c.id);
			match own.or_else(|| crate::keys::find(&reg, &p, contexts, &|c| !crate::menus::foreign(self, c))) {
				Some(id) => self.invoke(id),
				None => self.presses.push(p),
			}
		}
	}

	// ---- commands
	/// Run a command with these parameters. Problems become a message.
	pub fn run(&mut self, id: &str, params: Json) -> Option<Json> {
		self.commit();
		let reg = self.s.reg.clone();
		if let Some(c) = reg.get(id).filter(|c| (c.slow || !c.addon.is_empty()) && !self.patient) {
			let quick = !c.addon.is_empty() || c.category() == "addon";
			self.later(c, params);
			return if quick { self.soon() } else { None };
		}
		let (steps, before) = (self.s.history().0.len(), self.s.snapshot());
		let r = self.s.run(id, params.clone());
		match r {
			Ok(v) => {
				if matches!(id, "file.new" | "file.open" | "file.recover") {
					self.file += 1;
					self.local = None;
					self.fresh.clear();
				}
				if id.starts_with("object.add_") && self.s.mode == Mode::Object {
					self.fresh.extend(self.active());
				}
				if let Some(c) = reg.get(id)
					&& c.undo == Undo::Step
					&& self.s.history().0.len() > steps
				{
					self.let_go();
					self.last = Some(LastOp { id: c.id, params, steps, before, stamp: self.s.doc.stamp() });
				}
				self.ctx.request_repaint();
				Some(v)
			}
			Err(e) => {
				self.fail(format!("{e:#}"));
				None
			}
		}
	}
	/// Run a long command on a copy of the file, so that the window goes on. `finish_work` takes the result in.
	fn later(&mut self, c: &r3d_core::Command, params: Json) {
		let (id, p) = (c.id, params.clone());
		self.beside(c.label, c.id, params, By::Person, move |s| s.run(id, p));
	}
	/// A request of an agent that leads to commands of add-ons: they may take long, or hang.
	pub fn work_for(&mut self, p: r3d_mcp::Pending) {
		let q = p.request;
		self.beside(tr("Agent"), "", Json::Null, By::Agent(p.reply), move |s| Ok(r3d_mcp::answer(s, &q).unwrap_or(Json::Null)));
	}
	pub fn work_script(&mut self, text: String) {
		self.beside(tr("Script"), "", Json::Null, By::Script, move |s| r3d_mcp::call(s, "script_run", json!({ "script": text })).map(Json::Array));
	}
	fn beside(&mut self, label: &'static str, id: &'static str, params: Json, asked: By, f: impl FnOnce(&mut Session) -> Result<Json> + Send + 'static) {
		if self.work.is_some() {
			return;
		}
		self.play(false, false);
		let mut s = Session::new(self.s.reg.clone());
		(s.doc, s.mode, s.path) = (self.s.doc.clone(), self.s.mode, self.s.path.clone());
		if !self.s.dirty() {
			s.mark_saved();
		}
		r3d_addon::share(&self.s, &mut s);
		let ctx = self.ctx.clone();
		r3d_core::progress::begin();
		let t = std::thread::Builder::new().name("command".into()).spawn(move || {
			let r = f(&mut s);
			ctx.request_repaint();
			(s, r)
		});
		match t {
			Ok(thread) => self.work = Some(Work { label, id, params, thread, since: Instant::now(), instead: None, asked }),
			Err(e) => self.fail(e),
		}
	}
	/// Most commands of add-ons are done before anybody could see that they run beside the window.
	fn soon(&mut self) -> Option<Json> {
		let begin = Instant::now();
		while begin.elapsed().as_millis() < 150 && self.work.as_ref().is_some_and(|w| !w.thread.is_finished()) {
			std::thread::sleep(std::time::Duration::from_micros(500));
		}
		self.finish_work()
	}
	/// Take in what a long command has made, once it is there.
	pub fn finish_work(&mut self) -> Option<Json> {
		if self.work.as_ref().is_none_or(|w| !w.thread.is_finished()) {
			return None;
		}
		let w = self.work.take().unwrap();
		// a wish to stop it was meant for this one
		r3d_core::progress::begin();
		self.ctx.request_repaint();
		let Ok((mut s, r)) = w.thread.join() else {
			self.fail(format!("{}: {}", w.label, tr("internal error")));
			return None;
		};
		self.s.log.append(&mut s.log);
		if let Err(e) = &r
			&& !matches!(w.asked, By::Script)
		{
			self.fail(format!("{e:#}"));
			if let Some(l) = w.instead {
				self.s.rewind(l.steps, l.before);
				self.run(l.id, l.params);
			}
			return None;
		}
		if r.is_ok() {
			let id = w.id;
			let step = self.s.reg.get(id).is_none_or(|c| c.undo == Undo::Step);
			// agents and scripts name their steps
			let label = s.history().0.last().filter(|_| id.is_empty()).cloned().unwrap_or(w.label.into());
			let saved = !s.dirty();
			if s.opened > 0 {
				self.s.reset(s.doc, s.path);
				self.s.mode = s.mode;
				self.file += 1;
				self.fresh.clear();
			} else {
				let (steps, before) = (self.s.history().0.len(), self.s.snapshot());
				(self.s.doc, self.s.mode, self.s.path) = (s.doc, s.mode, s.path);
				if step {
					self.s.commit(&label, before.clone());
				}
				if self.s.history().0.len() > steps && !id.is_empty() {
					self.last = Some(LastOp { id, params: w.params, steps, before, stamp: self.s.doc.stamp() });
				}
			}
			if saved {
				self.s.mark_saved();
			}
			// what it had to say is worth reading after a long wait
			if let Some(n) = r.as_ref().ok().and_then(|r| r.get("notes").or(r["solution"].get("notes")).cloned()).and_then(|n| n.as_array().cloned()) {
				n.iter().filter_map(Json::as_str).for_each(|n| self.say(n));
			}
		}
		match w.asked {
			By::Person => r.ok(),
			By::Agent(to) => {
				self.last = None;
				let _ = to.send(r.ok().filter(|r| !r.is_null()));
				None
			}
			By::Script => {
				self.answer = Some(r);
				None
			}
		}
	}
	/// Several commands as one step: a list of {id, params}.
	pub fn batch(&mut self, label: &str, l: Vec<Json>) {
		self.commit();
		let l = l.into_iter().map(|c| (c["id"].as_str().unwrap_or("").to_string(), c["params"].clone())).collect();
		if let Err(e) = self.s.batch(label, l) {
			self.fail(format!("{e:#}"));
		}
		self.ctx.request_repaint();
	}
	/// Run a command the way a person starts it: ask for what is missing, let the mouse drive what can be driven.
	pub fn invoke(&mut self, id: &str) {
		self.invoke_with(id, json!({}));
	}
	/// The same with some parameters fixed.
	pub fn invoke_with(&mut self, id: &str, mut given: Json) {
		let reg = self.s.reg.clone();
		let Some(c) = reg.get(id) else { return self.fail(format!("{id}?")) };
		if let Err(e) = c.available(&self.s) {
			return self.fail(e);
		}
		if let Some(a) = self.area {
			self.asked = Some((a, c.id, given.as_object().is_some_and(|g| !g.is_empty()).then_some(given)));
			return;
		}
		if crate::sketch::owns(self, c.id) {
			self.asked = Some((crate::sketch::area(), c.id, None));
			return;
		}
		if let Some(l) = &mut self.own {
			return l.push((c.id, given));
		}
		match c.id {
			"file.new" | "file.open" | "file.recover" | "file.import_json" if self.s.dirty() && !self.sure => {
				self.leave = Some(Then::Invoke(c.id, given));
				return;
			}
			"render.still" => return self.render(vec![self.time().round() as i32]),
			_ => {}
		}
		// new things stand at the 3D cursor
		if (c.id.starts_with("object.add") || c.id == "armature.create" || !c.addon.is_empty() && c.menu.starts_with("Add")) && c.schema["properties"].get("location").is_some() && given.get("location").is_none() {
			let mut p = Cx::map(&given);
			p.insert("location".into(), json!(self.s.doc.active_scene().cursor.location));
			given = Json::Object(p);
		}
		if let Some(p) = crate::menus::file_params(self, c) {
			let Some(p) = p else { return };
			let open = matches!(c.id, "file.open" | "file.save");
			let path = p["path"].as_str().map(PathBuf::from);
			if self.run(c.id, p).is_some() && open {
				let path = path.or(self.s.path.clone());
				if let Some(p) = path {
					self.prefs.recent.retain(|x| *x != p);
					self.prefs.recent.insert(0, p);
					self.prefs.recent.truncate(12);
				}
				if c.id == "file.save" {
					self.say(tr("Saved"));
				}
			}
			return;
		}
		let flat = ["anim.", "nla.", "marker.", "strip."].iter().any(|p| c.id.starts_with(p));
		if crate::modal::with_mouse(c) && !flat && self.view != 0 && self.tool.is_none() {
			self.start = Some(crate::tool::Start { params: given, ..crate::tool::Start::new(crate::tool::What::Command(c.id)) });
			return;
		}
		let need = c.schema["required"].as_array().is_some_and(|r| r.iter().any(|r| given.get(r.as_str().unwrap_or("")).is_none()));
		if need || flat && c.drag.is_some() {
			self.ask = Some(Ask { id: c.id, params: given });
		} else {
			self.run(c.id, given);
		}
	}
	/// Take the last command back and run it with other parameters.
	pub fn redo_last(&mut self, params: Json) {
		let Some(l) = self.last.take() else { return };
		self.s.rewind(l.steps, l.before.clone());
		let done = self.run(l.id, params.clone()).is_some();
		if let Some(w) = &mut self.work {
			w.instead = Some(l);
		} else if !done {
			// a value that does not work: keep what was there
			self.s.rewind(l.steps, l.before);
			self.run(l.id, l.params);
		}
	}

	// ---- direct edits from panels
	/// A tool has the mouse and the keys.
	pub fn busy(&self) -> bool {
		self.work.is_some() || self.tool.is_some() || self.modal.is_some() || self.flat.is_some() || self.stroke.is_some() || self.dial.is_some() || self.held.is_some() || self.sketch.busy()
	}
	/// Remember the state before a series of small edits; it becomes one undo step when the mouse lets go.
	pub fn begin(&mut self, label: &str) {
		if self.pending.is_none() {
			self.pending = Some(Pending { label: label.into(), before: self.s.snapshot(), paths: Vec::new(), calls: Vec::new() });
		}
	}
	pub fn commit(&mut self) {
		if let Some(p) = self.pending.take() {
			self.s.commit(&p.label, p.before);
			for p in p.paths {
				let v = self.s.doc.get_json(&p).unwrap_or(Json::Null);
				self.s.log.push(r3d_core::session::Logged { id: "prop.set".into(), params: json!({ "path": p, "value": v }), error: None });
			}
			for (id, params) in p.calls {
				self.s.log.push(r3d_core::session::Logged { id, params, error: None });
			}
		}
	}
	/// Drop the step that was begun, after the document was put back.
	pub fn forget(&mut self) {
		self.pending = None;
	}
	/// Run a command from a field that is being dragged: all calls until the mouse lets go are one step.
	pub fn live(&mut self, label: &str, id: &str, params: Json) -> bool {
		self.begin(label);
		if let Err(e) = self.s.quiet(id, params.clone()) {
			self.fail(format!("{e:#}"));
			return false;
		}
		if let Some(p) = &mut self.pending {
			p.calls.retain(|c| c.0 != id || c.1.as_object().map(|o| o.keys().collect::<Vec<_>>()) != params.as_object().map(|o| o.keys().collect()));
			p.calls.push((id.into(), params));
		}
		self.ctx.request_repaint();
		true
	}
	/// The same for commands that must begin from what was there before the first call: moving a strip to a place it
	/// reaches in steps, for example.
	pub fn live_anew(&mut self, label: &str, id: &str, params: Json) -> bool {
		if let Some(p) = &self.pending {
			let before = p.before.clone();
			self.s.restore(before);
		}
		self.live(label, id, params)
	}
	/// Set a property from a widget. An animated one gets a key where the playhead is.
	pub fn set(&mut self, path: &str, v: &Value) {
		self.begin("Change Value");
		let keyed = self.curve_of(path).is_some();
		match self.s.doc.set_value(path, v) {
			Ok(()) => {
				if keyed || self.s.doc.active_scene().tools.auto_keyframe && self.can_key(path) {
					self.key(path);
				}
				if let Some(p) = &mut self.pending
					&& !p.paths.iter().any(|x| x == path)
				{
					p.paths.push(path.into());
				}
			}
			Err(e) => self.fail(e),
		}
	}
	/// Key at the present frame with the present value, without a step of its own.
	pub fn key(&mut self, path: &str) {
		let f = self.time();
		if self.s.reg.get("anim.insert_key").is_some()
			&& let Err(e) = self.s.quiet("anim.insert_key", json!({ "paths": [path], "frame": f }))
		{
			self.fail(format!("{e:#}"));
		}
	}
	fn can_key(&self, path: &str) -> bool {
		self.s.doc.prop(path).is_ok_and(|p| matches!(p.kind(), PropKind::Bool | PropKind::Int | PropKind::Float | PropKind::Vec(_) | PropKind::Quat | PropKind::Enum(_))) && !path.starts_with("scene/tools")
	}
	/// How a property is moved: by a curve (true when a key sits at this frame), or by a driver.
	pub fn curve_of(&self, path: &str) -> Option<Motion> {
		let (r, p) = self.s.doc.resolve(path).ok()?;
		self.motion_of(r, &p.join("/"))
	}
	pub fn motion_of(&self, r: DataRef, p: &str) -> Option<Motion> {
		let a = self.s.doc.anim(r)?;
		if a.is_empty() {
			return None;
		}
		let on = |q: &str| q == p || (q.len() > p.len() && q.starts_with(p) && q.as_bytes()[p.len()] == b'/' && q[p.len() + 1..].parse::<u8>().is_ok());
		if a.drivers.iter().any(|d| on(&d.path)) {
			return Some(Motion::Driven);
		}
		let f = self.time();
		let act = self.s.doc.actions.get(a.action)?;
		let mut l = act.curves.iter().filter(|c| on(&c.path)).peekable();
		l.peek()?;
		Some(if l.any(|c| c.keys.iter().any(|k| (k.frame - f).abs() < 0.01)) { Motion::Keyed } else { Motion::Animated })
	}

	// ---- time
	/// The frame that is shown: of the scene, or of the playback.
	pub fn time(&self) -> f64 {
		let s = self.s.doc.active_scene();
		let Some(p) = &self.play else { return s.frame };
		let (a, b) = self.range();
		let n = (b - a + 1).max(1) as f64;
		let t = p.from + (p.begin.elapsed().as_secs_f64() * p.fps).trunc();
		a as f64 + (t - a as f64).rem_euclid(n)
	}
	pub fn range(&self) -> (i32, i32) {
		let s = self.s.doc.active_scene();
		if s.use_preview_range { (s.preview_start, s.preview_end) } else { (s.frame_start, s.frame_end.max(s.frame_start)) }
	}
	pub fn playing(&self) -> bool {
		self.play.is_some()
	}
	/// Pictures per second reached while playing.
	pub fn rate(&self) -> Option<f32> {
		self.play.as_ref().map(|p| p.rate)
	}
	pub fn play(&mut self, on: bool, backwards: bool) {
		let t = self.time();
		if self.play.take().is_some() {
			self.go(t);
		}
		if on {
			let fps = self.s.doc.active_scene().fps * if backwards { -1.0 } else { 1.0 };
			self.play = Some(Play { begin: Instant::now(), from: t, fps, shown: 0, since: Instant::now(), rate: fps.abs() as f32, jumped: false, heard: None });
		}
	}
	/// Let the sound go with the playhead, and the playhead with what is heard. Once per frame.
	pub fn listen(&mut self) {
		if self.patient {
			return;
		}
		let on = self.prefs.sound;
		let now = self.time();
		let (a, b) = self.range();
		let forwards = on && self.play.as_ref().is_some_and(|p| p.fps > 0.0);
		let frame = self.play.as_ref().filter(|p| !p.jumped).and_then(|p| p.heard).unwrap_or(now);
		let dragged = on && self.prefs.scrub && self.play.is_none() && self.scrubbed.is_some_and(|f| f != now) && self.ctx.input(|i| i.pointer.any_down());
		self.scrubbed = Some(now);
		let base = r3d_comp::seq::play::base(&self.s.path);
		let heard = self.follow.update(&self.s.doc, base.as_deref(), frame, forwards, Some((a as f64, b as f64 + 1.0)), dragged);
		if let Some(p) = &mut self.play {
			(p.jumped, p.heard) = (false, heard);
			if let Some(f) = heard {
				// the clock of the sound card is the one that counts
				let part = f - f.floor();
				p.from = f.floor();
				p.begin = Instant::now().checked_sub(std::time::Duration::from_secs_f64((part / p.fps).max(0.0))).unwrap_or_else(Instant::now);
			}
		}
	}
	/// Move the playhead. Not an edit: a saved project stays saved.
	pub fn go(&mut self, f: f64) {
		if let Some(p) = &mut self.play {
			(p.begin, p.from, p.jumped) = (Instant::now(), f, true);
		}
		if self.s.doc.active_scene().frame != f {
			let clean = !self.s.dirty();
			self.s.doc.active_scene_mut().frame = f;
			if clean {
				self.s.mark_saved();
			}
			if let Some(l) = &mut self.last
				&& self.s.doc.stamp() != l.stamp
			{
				self.let_go();
			}
		}
	}
	/// The settings of the last command mean nothing any more, but it can be done again.
	fn let_go(&mut self) {
		if let Some(l) = self.last.take().filter(|l| !l.id.contains(".select")) {
			self.repeat = Some((l.id, l.params));
		}
	}

	// ---- the scene as it looks now
	pub fn set_local(&mut self, l: Option<Vec<Id<Object>>>) {
		self.local = l.map(|l| (l, self.s.doc.objects.capacity()));
		self.scene = None;
	}
	pub fn scene(&mut self) -> Arc<EvalScene> {
		let (stamp, t) = (self.s.doc.stamp(), self.time());
		let pass = self.ctx.cumulative_pass_nr();
		match &self.scene {
			Some((a, b, s)) if *a == (stamp, self.s.mode) && *b == t && self.late.is_none_or(|p| p == pass) => s.clone(),
			_ => {
				// what hangs on an armature stands still while its bones are being built
				let rest = self.active().and_then(|o| self.s.doc.objects.get(o)?.data_id::<r3d_core::Armature>()).filter(|_| self.s.mode == Mode::Edit).filter(|a| !self.s.doc.armatures.get(*a).is_some_and(|a| a.rest_position));
				let mut doc = std::borrow::Cow::Borrowed(&self.s.doc);
				if let Some(a) = rest.and_then(|a| doc.to_mut().armatures.get_mut(a)) {
					a.rest_position = true;
				}
				// modifiers that do not want to be seen while the mesh is edited
				if let Some(o) = self.active().filter(|o| self.s.mode == Mode::Edit && self.s.doc.objects.get(*o).is_some_and(|o| o.modifiers.iter().any(|m| m.show_viewport && !m.show_edit)))
					&& let Some(o) = doc.to_mut().objects.get_mut(o)
				{
					o.modifiers.iter_mut().for_each(|m| m.show_viewport &= m.show_edit);
				}
				if matches!(self.s.mode, Mode::Sculpt | Mode::VertexPaint) {
					crate::editors::brush::shown(self, doc.to_mut());
				}
				if let Some((l, from)) = &self.local {
					let d = doc.to_mut();
					for id in d.objects.ids().into_iter().filter(|i| (i.idx as usize) < *from && !l.contains(i)) {
						if !d.objects.get(id).unwrap().hide_viewport {
							d.objects.get_mut(id).unwrap().hide_viewport = true;
						}
					}
				}
				let s = Arc::new(self.eval.scene(&doc, &Options { time: t, render: false, aspect: self.aspect(), camera: Id::NONE }));
				// a simulation that is not there yet: show what there is, and look again soon
				self.late = self.eval.late.swap(false, Relaxed).then_some(pass);
				self.scene = Some(((stamp, self.s.mode), t, s.clone()));
				if self.late.is_some() {
					self.ctx.request_repaint_after(std::time::Duration::from_millis(30));
				}
				s
			}
		}
	}
	/// Everything at its place at the present time, but without surfaces: enough for a page of paper, and quick.
	pub fn placed(&mut self) -> Arc<EvalScene> {
		let k = ((self.s.doc.stamp(), self.s.mode), self.time());
		for s in [&self.scene, &self.bare].into_iter().flatten() {
			if (s.0, s.1) == k {
				return s.2.clone();
			}
		}
		let doc = self.eval.at(&self.s.doc, k.1);
		let world = r3d_eval::World::new(&doc);
		let camera = r3d_eval::lens(&doc, &world, r3d_eval::camera_at(&doc, k.1), self.aspect());
		let s = Arc::new(EvalScene { doc, time: k.1, world, instances: Vec::new(), lights: Vec::new(), camera, errors: Vec::new() });
		self.bare = Some((k.0, k.1, s.clone()));
		s
	}
	/// Work everything out anew, although nothing was changed.
	pub fn again(&mut self) {
		self.eval.clear();
		self.scene = None;
	}
	/// What `scene` returned last, without evaluating anew.
	pub fn last_scene(&self) -> Option<Arc<EvalScene>> {
		self.scene.as_ref().map(|s| s.2.clone())
	}
	pub fn aspect(&self) -> f32 {
		let r = &self.s.doc.active_scene().render;
		r.width as f32 / r.height.max(1) as f32
	}
	pub fn active(&self) -> Option<Id<Object>> {
		self.s.doc.active()
	}
	/// Path of an object: `objects/Cube`.
	pub fn path(&self, r: impl Into<DataRef>) -> String {
		self.s.doc.path_of(r.into())
	}

	// ---- rendering
	pub fn render(&mut self, frames: Vec<i32>) {
		self.commit();
		let one = frames.len() == 1;
		let mut rq = r3d_render::studio::request(&self.s, frames, "");
		if one {
			rq.output = r3d_render::Output::Nowhere;
			rq.frames = vec![self.time().round() as i32];
		}
		let doc = self.s.doc.clone();
		match self.s.ext::<Studio>().start(doc, rq, tr("Render")) {
			Ok(j) => {
				self.job = Some(j);
				self.show_editor = Some("image");
			}
			Err(e) => self.fail(format!("{e:#}")),
		}
	}

	/// Once per frame, after all editors.
	pub fn end_frame(&mut self) {
		self.area = None;
		// its editor is gone: nobody could finish it
		if let Some(t) = self.flat.take_if(|t| !std::mem::take(&mut t.alive)) {
			t.cancel(self);
		}
		if let Some(h) = self.held.take_if(|h| !std::mem::take(&mut h.alive)) {
			self.s.restore(h.before);
		}
		crate::editors::brush::watch(self);
		if self.muted && !self.ctx.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
			self.muted = false;
		}
		if self.pending.is_some() && !self.ctx.input(|i| i.pointer.any_down()) && !self.ctx.text_edit_focused() {
			self.commit();
		}
		if let Some(p) = &mut self.play {
			p.shown += 1;
			if p.since.elapsed().as_secs_f32() > 0.5 {
				p.rate = p.shown as f32 / p.since.elapsed().as_secs_f32();
				(p.shown, p.since) = (0, Instant::now());
			}
			self.ctx.request_repaint();
		}
		crate::editors::paint_panels::finish_bakes(self);
		if self.s.ext::<Studio>().running().next().is_some() {
			self.ctx.request_repaint_after(std::time::Duration::from_millis(60));
		}
		if self.last.as_ref().is_some_and(|l| l.stamp != self.s.doc.stamp()) {
			self.let_go();
		}
		if !self.busy() && crate::editors::physics::tend(self) {
			self.ctx.request_repaint_after(std::time::Duration::from_millis(100));
		}
		if self.prefs.autosave && !self.busy() && !self.sketch.typing() && self.pending.is_none() {
			self.s.autosave();
		}
	}
	/// Parameters of a command as a map.
	pub fn map(v: &Json) -> Map<String, Json> {
		v.as_object().cloned().unwrap_or_default()
	}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
	Animated,
	Keyed,
	Driven,
}
