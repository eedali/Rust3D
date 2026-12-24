//! Add-ons: Python files that give the program commands, menu entries, shortcuts, panels and handlers of events.
//!
//! One Python process runs all of them; it is started when something needs it. What an add-on brings is remembered by the
//! hash of its files, so its commands are there at once when the program begins. Those of a project run only after the
//! person has allowed them. A command of an add-on works on the session it was started in: what it asks for comes back
//! through the pipe and is answered there, by the same code that answers agents.
mod commands;
pub mod files;
mod python;

use anyhow::{Context, Result, anyhow, bail};
pub use commands::register;
pub use files::{Addon, Manifest, PanelInfo, Place, Settings};
use parking_lot::{Mutex, ReentrantMutex};
use python::Process;
use r3d_core::session::Logged;
use r3d_core::{DataKind, Document, Mode, Registry, Session, Undo, lasting, progress};
use serde_json::{Value as Json, json};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// Seconds a panel and the reading of a file may take.
const PANEL: f64 = 5.0;
const READ: f64 = 60.0;
/// How long Python may take to give up by itself before it is ended.
const GRACE: Duration = Duration::from_millis(1000);

/// The add-ons of the program, as a service of a session.
#[derive(Clone)]
pub struct Addons {
	pub host: Arc<Host>,
	/// the state of the list this session has taken in
	at: u64,
}
#[derive(Default)]
struct State {
	settings: Settings,
	list: Vec<Addon>,
	/// folder of the project that is open
	project: Option<PathBuf>,
}
/// What a panel shows, for one state of the project.
#[derive(Clone, Default)]
pub struct Shown {
	at: Option<(u64, Mode, String)>,
	asked: bool,
	/// it took too long: not asked again before its file has changed
	dead: bool,
	pub items: Arc<Vec<Json>>,
	pub error: Option<String>,
}
struct PanelJob {
	key: String,
	title: String,
	at: (u64, Mode, String),
	doc: Document,
	path: Option<PathBuf>,
	reg: Arc<Registry>,
}
enum Job {
	Look,
	Panel(Box<PanelJob>),
}
type Wake = Arc<dyn Fn() + Send + Sync>;

pub struct Host {
	/// the folder of the person for this program, and the folder `python` that came with it
	dir: Option<PathBuf>,
	home: Option<PathBuf>,
	state: Mutex<State>,
	known: Mutex<Option<files::Known>>,
	/// whoever looks through the folders
	looking: Mutex<()>,
	python: ReentrantMutex<RefCell<Option<Arc<Process>>>>,
	/// goes up with every change of the list
	changed: AtomicU64,
	/// what add-ons have printed, and what went wrong
	lines: Mutex<VecDeque<Logged>>,
	/// the same as long as it is not in the log of a session
	news: Mutex<Vec<Logged>>,
	/// the window: reads files beside itself and hears of events later
	wake: Mutex<Option<Wake>>,
	worker: Mutex<Option<Sender<Job>>>,
	/// jobs it has not done yet
	jobs: AtomicU64,
	shown: Mutex<HashMap<(String, String), Shown>>,
	events: Mutex<Vec<(String, Json)>>,
	/// handlers are at work: what they do is no event
	telling: AtomicBool,
}

/// Bring the add-ons of the person and of the project into a session. With `wake` the session belongs to a window: it calls
/// `tend` once per frame, and `wake` tells it to do so.
pub fn start(s: &mut Session, wake: Option<Wake>) {
	start_in(s, r3d_core::data_dir(), files::home(), wake);
}
pub fn start_in(s: &mut Session, dir: Option<PathBuf>, home: Option<PathBuf>, wake: Option<Wake>) {
	r3d_core::session::register_event_hook(|s, name| {
		if let Some(a) = s.ext_opt::<Addons>() {
			a.host.clone().happened(s, name);
		}
	});
	let settings = dir.as_ref().map(|d| files::read::<Settings>(&d.join("addons.json"))).unwrap_or_default();
	let host = Arc::new(Host {
		dir,
		home,
		state: Mutex::new(State { settings, list: Vec::new(), project: project(s) }),
		known: Default::default(),
		looking: Default::default(),
		python: Default::default(),
		changed: AtomicU64::new(1),
		lines: Default::default(),
		news: Default::default(),
		wake: Mutex::new(wake),
		worker: Default::default(),
		jobs: Default::default(),
		shown: Default::default(),
		events: Default::default(),
		telling: Default::default(),
	});
	s.set_ext(Addons { host: host.clone(), at: 0 });
	if host.any() {
		host.take_in(s);
	}
}
/// The same add-ons for a session that works on a copy of the project.
pub fn share(from: &Session, to: &mut Session) {
	if let Some(a) = from.ext_opt::<Addons>() {
		to.set_ext(a.clone());
	}
}
pub fn of(s: &Session) -> Option<Arc<Host>> {
	s.ext_opt::<Addons>().map(|a| a.host.clone())
}
/// Once per frame of a window: takes in what was read meanwhile. True when the list has changed.
pub fn tend(s: &mut Session) -> bool {
	let Some((host, at)) = s.ext_opt::<Addons>().map(|a| (a.host.clone(), a.at)) else { return false };
	s.log.append(&mut host.news.lock());
	let new = at != host.changed.load(Relaxed);
	if new {
		host.install(s);
	}
	new
}
/// An event handlers wait for in a window: parameters for the command `addon.event`.
pub fn event(s: &Session) -> Option<Json> {
	let mut l = s.ext_opt::<Addons>()?.host.events.lock();
	(!l.is_empty()).then(|| l.remove(0)).map(|(event, info)| json!({ "event": event, "info": info }))
}
/// Does a request name a command of an add-on, or one that reads their files? A window runs such things beside itself.
pub fn meant(reg: &Registry, q: &Json) -> bool {
	fn any(q: &Json, f: &dyn Fn(&str) -> bool) -> bool {
		match q {
			Json::String(t) => f(t),
			Json::Array(l) => l.iter().any(|x| any(x, f)),
			Json::Object(o) => o.values().any(|x| any(x, f)),
			_ => false,
		}
	}
	let ids: Vec<&str> = reg.iter().filter(|c| !c.addon.is_empty() || matches!(c.id, "addon.enable" | "addon.allow" | "addon.reload" | "addon.new" | "addon.python" | "addon.list" | "addon.event")).map(|c| c.id).collect();
	any(q, &|t| ids.iter().any(|i| t.contains(i)))
}
fn project(s: &Session) -> Option<PathBuf> {
	s.path.as_ref()?.parent().map(|p| if p.as_os_str().is_empty() { PathBuf::from(".") } else { p.into() }).and_then(|p| std::path::absolute(p).ok())
}

impl Host {
	// ---- which there are
	/// Nothing is switched on and the project has none: then nothing is looked at.
	fn any(&self) -> bool {
		let s = self.state.lock();
		!s.settings.enabled.is_empty() || !s.list.is_empty() || s.project.as_ref().is_some_and(|p| p.join("addons").is_dir())
	}
	/// The user's folder for add-ons.
	pub fn folder(&self) -> Option<PathBuf> {
		self.dir.as_ref().map(|d| d.join("addons"))
	}
	pub fn list(&self) -> Vec<Addon> {
		self.state.lock().list.clone()
	}
	/// Another number whenever the list is another one.
	pub fn version(&self) -> u64 {
		self.changed.load(Relaxed)
	}
	pub fn settings(&self) -> Settings {
		self.state.lock().settings.clone()
	}
	/// The Python that runs, if it does.
	pub fn python(&self) -> Option<String> {
		// whoever talks to it has it for long
		let p = self.python.try_lock()?;
		let p = p.try_borrow().ok()?;
		p.as_ref().map(|p| p.about.clone())
	}
	pub fn lines(&self) -> Vec<Logged> {
		self.lines.lock().iter().cloned().collect()
	}
	/// Change what is remembered; another window may have changed it as well.
	fn decide(&self, f: impl FnOnce(&mut Settings)) -> Result<()> {
		let file = self.dir.as_ref().context("there is no folder to remember this in")?.join("addons.json");
		let mut s = files::read::<Settings>(&file);
		f(&mut s);
		files::write(&file, &s)?;
		self.state.lock().settings = s;
		Ok(())
	}
	/// Look through the folders. What is off is only listed, never read.
	pub fn scan(&self) {
		let _one = self.looking.lock();
		let (settings, project, old) = {
			let s = self.state.lock();
			(s.settings.clone(), s.project.clone(), s.list.clone())
		};
		let mut l: Vec<Addon> = Vec::new();
		let dirs = [(Place::User, self.folder()), (Place::Shipped, self.home.as_ref().map(|h| h.join("addons"))), (Place::Project, project.map(|p| p.join("addons")))];
		for (place, dir) in dirs.into_iter().filter_map(|(p, d)| Some((p, d?))) {
			for (name, path) in files::find(&dir, place) {
				// one of the user takes the place of a shipped one with the same name
				if place == Place::Shipped && l.iter().any(|a| a.name == name) {
					continue;
				}
				let mut a = Addon { name, place, path, on: false, hash: String::new(), sign: 0, manifest: None, error: String::new(), trace: String::new(), notes: Vec::new() };
				a.on = place != Place::Project && settings.enabled.contains(&a.name);
				if a.on || place == Place::Project {
					let was = old.iter().find(|o| o.path == a.path && !o.hash.is_empty());
					a.sign = files::sign(&a.path);
					match was.filter(|w| w.sign == a.sign) {
						Some(w) => a.hash.clone_from(&w.hash),
						None => match files::hash(&a.path) {
							Ok(h) => a.hash = h,
							Err(e) => a.error = format!("{e:#}"),
						},
					}
					a.on |= !a.hash.is_empty() && settings.allowed.contains(&a.hash);
					if let Some(w) = was.filter(|w| w.hash == a.hash && a.on) {
						(a.manifest, a.error, a.trace, a.notes) = (w.manifest.clone(), w.error.clone(), w.trace.clone(), w.notes.clone());
					}
					if a.on && a.manifest.is_none() && a.error.is_empty() {
						a.manifest = self.remembered(&a.hash);
					}
				}
				l.push(a);
			}
		}
		l.sort_by(|a, b| (std::cmp::Reverse(a.place), &a.name).cmp(&(std::cmp::Reverse(b.place), &b.name)));
		let same = |a: &Addon, b: &Addon| (&a.path, a.on, &a.hash, &a.error, a.manifest.is_some()) == (&b.path, b.on, &b.hash, &b.error, b.manifest.is_some());
		let new = l.len() != old.len() || !l.iter().zip(&old).all(|(a, b)| same(a, b));
		{
			// what was read while this looked around
			let mut st = self.state.lock();
			for a in l.iter_mut().filter(|a| a.on && a.manifest.is_none() && a.error.is_empty()) {
				if let Some(o) = st.list.iter_mut().find(|o| o.path == a.path && o.hash == a.hash) {
					(a.manifest, a.error, a.trace) = (o.manifest.take(), std::mem::take(&mut o.error), std::mem::take(&mut o.trace));
				}
			}
			st.list = l;
		}
		if new {
			self.changed.fetch_add(1, Relaxed);
		}
	}
	fn known<R>(&self, f: impl FnOnce(&mut files::Known) -> R) -> R {
		let mut k = self.known.lock();
		let k = k.get_or_insert_with(|| {
			// another version of what reads them may understand them in another way
			let part = |n: &str| self.home.as_ref().and_then(|h| h.join("r3d").join(n).metadata().ok()).map(|m| (m.len(), m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis())));
			let made_by = format!("{} {:?}", r3d_core::VERSION, ["addon.py", "_host.py"].map(part));
			let k: files::Known = self.dir.as_ref().map(|d| files::read(&d.join("addons-known.json"))).unwrap_or_default();
			if k.made_by == made_by { k } else { files::Known { made_by, ..Default::default() } }
		});
		f(k)
	}
	fn remembered(&self, hash: &str) -> Option<Arc<Manifest>> {
		self.known(|k| k.list.get(hash).cloned())
	}
	/// Read the files of those that are on and not known yet.
	fn read(&self, mut s: Option<&mut Session>) {
		let l: Vec<Addon> = self.state.lock().list.iter().filter(|a| a.on && a.manifest.is_none() && a.error.is_empty()).cloned().collect();
		if l.is_empty() {
			return;
		}
		for a in &l {
			let r = self.with_python(s.is_none(), |p| self.load(p, a, s.as_deref_mut()));
			let mut st = self.state.lock();
			let Some(x) = st.list.iter_mut().find(|x| x.path == a.path && x.hash == a.hash) else { continue };
			match r {
				Ok(m) => {
					let m = Arc::new(m);
					x.manifest = Some(m.clone());
					self.known(|k| k.list.insert(a.hash.clone(), m));
				}
				Err(e) => {
					x.error = format!("{e:#}");
					x.trace = e.downcast_ref::<Raised>().map(|r| r.trace.clone()).unwrap_or_default();
				}
			}
		}
		self.changed.fetch_add(1, Relaxed);
		// only what is there now is worth keeping
		let now: Vec<String> = self.state.lock().list.iter().map(|a| a.hash.clone()).collect();
		let keep = self.known(|k| {
			if k.list.len() > 200 {
				k.list.retain(|h, _| now.contains(h));
			}
			k.clone()
		});
		if let Some(d) = &self.dir
			&& let Err(e) = files::write(&d.join("addons-known.json"), &keep)
		{
			log::debug!("add-ons: {e:#}");
		}
	}
	/// Have Python running with everything read, so that the first command does not wait for it.
	fn warm(&self) {
		let l: Vec<Addon> = self.list().into_iter().filter(|a| a.on && a.manifest.is_some()).collect();
		if !l.is_empty() {
			let r = self.with_python(true, |p| l.iter().try_for_each(|a| self.fresh(p, a, None)));
			r.unwrap_or_else(|e| log::debug!("add-ons: {e:#}"));
		}
	}
	/// Read an add-on, or all, again, whatever is known about them.
	fn forget(&self, key: Option<&str>) {
		let mut s = self.state.lock();
		for a in s.list.iter_mut().filter(|a| key.is_none_or(|k| a.key() == k)) {
			(a.sign, a.manifest, a.error, a.trace) = (0, None, String::new(), String::new());
			self.known(|k| k.list.remove(&a.hash));
			a.hash.clear();
		}
	}
	/// Scan, read, and give the session the commands.
	fn take_in(self: &Arc<Self>, s: &mut Session) {
		self.scan();
		if self.wake.lock().is_none() {
			self.read(Some(s));
		} else if self.list().iter().any(|a| a.on || a.place == Place::Project) {
			self.ask(Job::Look);
		}
		self.install(s);
	}
	/// The commands of all that run, instead of those the session had.
	fn install(self: &Arc<Self>, s: &mut Session) {
		let at = self.changed.load(Relaxed);
		let mut l = self.list();
		l.sort_by_key(|a| a.place);
		let made = l.iter().filter(|a| a.on).flat_map(|a| a.manifest.iter().flat_map(|m| &m.commands).map(|c| self.command(a, c))).collect();
		let (reg, taken) = s.reg.with_addons(made);
		{
			let mut st = self.state.lock();
			st.list.iter_mut().for_each(|a| a.notes.clear());
			for c in &taken {
				let owner = reg.get(c.id).map_or("", |o| o.addon);
				if let Some(a) = st.list.iter_mut().find(|a| a.key() == c.addon) {
					a.notes.push(if owner.is_empty() { format!("The program has a command '{}' of its own; call this one something else", c.id) } else { format!("The add-on '{owner}' has a command '{}' too; only one of them can be used", c.id) });
				}
			}
			for c in reg.iter().filter(|c| !c.addon.is_empty()) {
				for k in &c.keys {
					if let Some(o) = reg.iter().find(|o| o.addon.is_empty() && o.keys.contains(k))
						&& let Some(a) = st.list.iter_mut().find(|a| a.key() == c.addon)
					{
						a.notes.push(format!("'{k}' now starts '{}' and not '{}'", c.label, o.label));
					}
				}
			}
		}
		s.reg = Arc::new(reg);
		if let Some(a) = s.ext_mut::<Addons>() {
			a.at = at;
		}
	}
	fn command(self: &Arc<Self>, a: &Addon, i: &files::CommandInfo) -> r3d_core::Command {
		let (host, key, id, limit, undo) = (self.clone(), a.key(), i.id.clone(), i.limit, i.undo);
		let mut c = r3d_core::Command::new(lasting(&i.id), lasting(&i.label), lasting(&i.doc), i.schema.clone(), move |s, p| host.run(s, &key, &id, p, limit, undo));
		c.keys = i.keys.iter().map(|k| lasting(k)).collect();
		(c.menu, c.addon, c.slow) = (lasting(&i.menu), lasting(&a.key()), i.slow);
		if !i.undo {
			c.undo = Undo::None;
		}
		let needs = i.needs.clone();
		c.poll(move |s| needs.iter().try_for_each(|n| need(s, n)))
	}

	// ---- talking to Python
	fn run(self: &Arc<Self>, s: &mut Session, key: &str, id: &str, p: Json, limit: f64, undo: bool) -> Result<Json> {
		let changed = self.state.lock().list.iter().find(|a| a.key() == key).is_none_or(|a| a.sign != files::sign(&a.path));
		if changed {
			// its file is another one than it was when its commands were made
			self.scan();
			self.read(Some(s));
			self.install(s);
		}
		self.talk(s, key, json!({ "do": "run", "name": id, "params": p }), limit, undo)
	}
	/// Something for an add-on to do with this session.
	fn talk(&self, s: &mut Session, key: &str, q: Json, limit: f64, undo: bool) -> Result<Json> {
		let a = self.state.lock().list.iter().find(|a| a.key() == key).cloned().ok_or_else(|| anyhow!("the add-on '{key}' is gone"))?;
		if !a.on {
			bail!("the add-on '{key}' may not run{}", if a.place == Place::Project { "; look at it and allow it with addon.allow" } else { "; switch it on with addon.enable" });
		}
		if !a.error.is_empty() {
			bail!("{key}: {}", a.error);
		}
		self.with_python(false, |p| {
			self.fresh(p, &a, Some(s))?;
			self.exchange(p, Some(s), &a, q, limit, undo)
		})
	}
	/// Have Python for as long as `f` takes. Commands can lead to other commands of add-ons, so the same thread may come twice.
	/// `quiet`: nobody waits, nobody can stop it.
	fn with_python<R>(&self, quiet: bool, f: impl FnOnce(&Process) -> Result<R>) -> Result<R> {
		let stop = || !quiet && progress::stopped();
		let slot = loop {
			match self.python.try_lock_for(Duration::from_millis(40)) {
				Some(l) => break l,
				None if stop() => bail!("stopped"),
				None => {}
			}
		};
		let now = slot.borrow().clone();
		let p = match now {
			Some(p) => p,
			None => {
				let home = self.home.as_ref().context("the folder 'python' that belongs to the program is missing; put it beside the program")?;
				let p = Arc::new(python::start(home, &self.settings().python, &stop)?);
				*slot.borrow_mut() = Some(p.clone());
				p
			}
		};
		let r = f(&p);
		if let Some(e) = r.as_ref().err().and_then(|e| e.downcast_ref::<Ended>()) {
			// the next one begins with a new process
			p.kill(&e.0);
			slot.replace(None);
		}
		r
	}
	/// Go on with another Python.
	fn restart(&self) {
		self.python.lock().replace(None);
	}
	fn try_python(&self) -> Result<Json> {
		self.with_python(false, |p| Ok(json!({ "python": p.about })))
	}
	/// The add-on in Python is the one in its file.
	fn fresh(&self, p: &Process, a: &Addon, s: Option<&mut Session>) -> Result<()> {
		if p.loaded.lock().get(&a.key()) != Some(&a.hash) {
			self.load(p, a, s)?;
		}
		Ok(())
	}
	fn load(&self, p: &Process, a: &Addon, s: Option<&mut Session>) -> Result<Manifest> {
		let m = self.exchange(p, s, a, json!({ "do": "load", "path": a.path }), READ, true)?;
		p.loaded.lock().insert(a.key(), a.hash.clone());
		serde_json::from_value(m).context("what the add-on says about itself")
	}
	/// Send one request and answer what comes back until it is done. `limit`: seconds of Python's own time.
	fn exchange(&self, p: &Process, mut s: Option<&mut Session>, a: &Addon, mut q: Json, limit: f64, undo: bool) -> Result<Json> {
		let n = p.number();
		(q["call"], q["addon"]) = (n.into(), a.key().into());
		let quiet = s.is_none() || q["do"] == "panel";
		let what = q["name"].as_str().unwrap_or(&a.name).to_string();
		let ended = |e: anyhow::Error| anyhow!(Ended(format!("{what}: {e:#}")));
		p.send(&q).map_err(ended)?;
		let mut spent = Duration::ZERO;
		let mut over: Option<(Instant, String)> = None;
		loop {
			let t = Instant::now();
			let m = p.next(Duration::from_millis(40)).map_err(ended)?;
			spent += t.elapsed();
			if over.is_none() {
				let why = if !quiet && progress::stopped() {
					"stopped".into()
				} else if spent.as_secs_f64() > limit {
					let help = if q["do"] == "run" { "; if it needs more time, say slow=True or limit=... in @r3d.command" } else { "" };
					format!("it took longer than {limit:.0} seconds and was stopped{help}")
				} else {
					String::new()
				};
				if !why.is_empty() {
					p.stop(n);
					over = Some((Instant::now(), format!("{what}: {why}")));
				}
			}
			let Some(m) = m else {
				if let Some((t, why)) = &over
					&& t.elapsed() > GRACE
				{
					bail!(Ended(why.clone()));
				}
				continue;
			};
			if let Some(t) = m["print"].as_str() {
				self.print(s.as_deref_mut(), t, None);
			} else if m["done"] == n {
				let Some(e) = m["error"].as_str() else { return Ok(m["result"].clone()) };
				if let Some((_, why)) = over {
					bail!(Late(why));
				}
				let trace = m["trace"].as_str().unwrap_or("").trim_end().to_string();
				// how it came to it, for the author
				self.print(s.as_deref_mut(), e, Some(trace.clone()).filter(|t| !t.is_empty()));
				bail!(Raised { text: e.into(), trace });
			} else if m.get("ask").is_some() {
				let r = match (&over, &mut s) {
					(Some(_), _) => Err(anyhow!("stopped")),
					(None, Some(s)) => ask(s, &m, undo),
					(None, None) => Err(anyhow!("there is no project to work on while an add-on is read")),
				};
				let r = match r {
					Ok(r) => json!({ "answer": m["ask"], "result": r }),
					Err(e) => json!({ "answer": m["ask"], "error": format!("{e:#}") }),
				};
				p.send(&r).map_err(ended)?;
			}
		}
	}
	fn print(&self, s: Option<&mut Session>, text: &str, trace: Option<String>) {
		let l = Logged { id: "print".into(), params: text.into(), error: trace };
		let mut k = self.lines.lock();
		k.push_back(l.clone());
		if k.len() > 500 {
			k.pop_front();
		}
		match s {
			Some(s) => s.log.push(l),
			None => self.news.lock().push(l),
		}
	}

	// ---- events
	fn happened(self: Arc<Self>, s: &mut Session, name: &str) {
		if self.telling.load(Relaxed) {
			return;
		}
		if matches!(name, "load" | "save") {
			let p = project(s);
			let moved = std::mem::replace(&mut self.state.lock().project, p.clone()) != p;
			if moved && self.any() {
				self.take_in(s);
			}
		}
		if !self.list().iter().any(|a| a.on && a.manifest.as_ref().is_some_and(|m| m.events.iter().any(|e| e == name))) {
			return;
		}
		let info = json!({ "file": s.path, "frame": s.doc.active_scene().frame });
		if self.wake.lock().is_some() {
			let mut l = self.events.lock();
			l.retain(|e| e.0 != name);
			l.push((name.into(), info));
		} else {
			let _ = self.tell(s, name, info);
		}
	}
	/// Call the handlers of an event, all of them, also when one fails.
	fn tell(&self, s: &mut Session, name: &str, info: Json) -> Result<u32> {
		if self.telling.swap(true, Relaxed) {
			return Ok(0);
		}
		let l: Vec<String> = self.list().iter().filter(|a| a.on && a.manifest.as_ref().is_some_and(|m| m.events.iter().any(|e| e == name))).map(Addon::key).collect();
		let mut wrong = Vec::new();
		let n = l.len() as u32;
		for key in l {
			if let Err(e) = self.talk(s, &key, json!({ "do": "event", "name": name, "info": info }), 60.0, false) {
				wrong.push(format!("{key}, on {name}: {e:#}"));
			}
		}
		self.telling.store(false, Relaxed);
		if wrong.is_empty() { Ok(n) } else { bail!("{}", wrong.join("; ")) }
	}

	// ---- for the window
	fn ask(self: &Arc<Self>, j: Job) {
		let mut w = self.worker.lock();
		let tx = w.get_or_insert_with(|| {
			let (tx, rx) = channel::<Job>();
			let host = Arc::downgrade(self);
			let made = std::thread::Builder::new().name("add-ons".into()).spawn(move || {
				loop {
					let j = rx.recv_timeout(Duration::from_secs(1));
					let Some(host) = host.upgrade() else { return };
					let before = host.changed.load(Relaxed);
					match j {
						Ok(Job::Panel(j)) => host.draw(*j),
						Ok(Job::Look) => {
							host.scan();
							host.read(None);
							host.warm();
						}
						Err(RecvTimeoutError::Timeout) => {
							// somebody is writing an add-on: take in every version
							let old = host.list().iter().any(|a| (a.on || a.place == Place::Project) && a.sign != files::sign(&a.path));
							if !old {
								continue;
							}
							host.jobs.fetch_add(1, Relaxed);
							host.scan();
							host.read(None);
						}
						Err(RecvTimeoutError::Disconnected) => return,
					}
					host.jobs.fetch_sub(1, Relaxed);
					let wake = host.wake.lock().clone();
					if let Some(w) = wake.filter(|_| before != host.changed.load(Relaxed) || !host.news.lock().is_empty()) {
						w();
					}
				}
			});
			if let Err(e) = made {
				log::warn!("add-ons: {e}");
			}
			tx
		});
		self.jobs.fetch_add(1, Relaxed);
		if tx.send(j).is_err() {
			self.jobs.fetch_sub(1, Relaxed);
		}
	}
	/// Look through the folders soon, beside the window.
	pub fn look(self: &Arc<Self>) {
		self.ask(Job::Look);
	}
	/// Panels of an editor: key of the add-on and what it said about the panel.
	pub fn panels(&self, s: &Session, editor: &str) -> Vec<(String, PanelInfo)> {
		let st = self.state.lock();
		let on = st.list.iter().filter(|a| a.on).filter_map(|a| Some((a, a.manifest.as_ref()?)));
		on.flat_map(|(a, m)| m.panels.iter().filter(|p| p.editor == editor && p.needs.iter().all(|n| need(s, n).is_ok())).map(move |p| (a.key(), p.clone()))).collect()
	}
	/// What a panel shows. When the project has changed since, the add-on is asked again and the last answer returned.
	pub fn panel(self: &Arc<Self>, s: &Session, key: &str, title: &str) -> Shown {
		let hash = self.state.lock().list.iter().find(|a| a.key() == key).map(|a| a.hash.clone()).unwrap_or_default();
		let now = (s.doc.stamp(), s.mode, hash);
		let mut l = self.shown.lock();
		let x = l.entry((key.into(), title.into())).or_default();
		let dead = x.dead && x.at.as_ref().is_some_and(|a| a.2 == now.2);
		if !x.asked && !dead && x.at.as_ref() != Some(&now) {
			x.asked = true;
			let j = PanelJob { key: key.into(), title: title.into(), at: now, doc: s.doc.clone(), path: s.path.clone(), reg: s.reg.clone() };
			self.ask(Job::Panel(Box::new(j)));
		}
		x.clone()
	}
	/// Something is being read or drawn beside the window.
	pub fn busy(&self) -> bool {
		self.jobs.load(Relaxed) > 0
	}
	fn draw(&self, j: PanelJob) {
		// a session of its own, so that a panel can look at everything and change nothing
		let mut s = Session::new(j.reg);
		(s.doc, s.mode, s.path) = (j.doc, j.at.1, j.path);
		let a = self.state.lock().list.iter().find(|a| a.key() == j.key && a.on).cloned();
		let r = a.context("the add-on is gone").and_then(|a| {
			self.with_python(true, |p| {
				self.fresh(p, &a, None)?;
				self.exchange(p, Some(&mut s), &a, json!({ "do": "panel", "name": j.title }), PANEL, true)
			})
		});
		self.news.lock().append(&mut s.log.into_iter().filter(|l| l.id == "print").collect());
		{
			let mut l = self.shown.lock();
			let x = l.entry((j.key, j.title)).or_default();
			(x.asked, x.at) = (false, Some(j.at));
			x.dead = r.as_ref().is_err_and(|e| e.is::<Ended>() || e.is::<Late>());
			match r {
				Ok(Json::Array(v)) => (x.items, x.error) = (Arc::new(v), None),
				Ok(_) => {}
				Err(e) => x.error = Some(format!("{e:#}")),
			}
		}
		let wake = self.wake.lock().clone();
		if let Some(w) = wake {
			w();
		}
	}
}

/// What went wrong in the code of an add-on.
#[derive(Debug)]
struct Raised {
	text: String,
	trace: String,
}
/// The process is of no use any more.
#[derive(Debug)]
struct Ended(String);
/// It was told to stop, and did.
#[derive(Debug)]
struct Late(String);
impl std::fmt::Display for Raised {
	fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
		f.write_str(&self.text)
	}
}
impl std::fmt::Display for Ended {
	fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
		f.write_str(&self.0)
	}
}
impl std::fmt::Display for Late {
	fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
		f.write_str(&self.0)
	}
}
impl std::error::Error for Late {}
impl std::error::Error for Raised {}
impl std::error::Error for Ended {}

/// Does this hold for the session?
fn need(s: &Session, n: &str) -> Result<(), String> {
	if let Some(m) = n.strip_suffix("_mode") {
		return if s.mode.as_str().eq_ignore_ascii_case(m) { Ok(()) } else { Err(format!("this works in {m} mode")) };
	}
	let active = || s.doc.active().and_then(|a| s.doc.objects.get(a));
	match n {
		"selection" if s.doc.selected().is_empty() => Err("nothing is selected".into()),
		"selection" => Ok(()),
		_ if active().is_none() => Err("no active object".into()),
		"active" => Ok(()),
		_ => {
			let kind = [("mesh", DataKind::Mesh), ("curve", DataKind::Curve), ("armature", DataKind::Armature), ("camera", DataKind::Camera), ("light", DataKind::Light)].iter().find(|k| k.0 == n).map(|k| k.1);
			if active().and_then(|o| o.data).map(|d| d.kind) == kind { Ok(()) } else { Err(format!("the active object is not a {n}")) }
		}
	}
}
/// Answer what an add-on asks for, on the session its command runs in.
fn ask(s: &mut Session, m: &Json, undo: bool) -> Result<Json> {
	let (method, p) = (m["method"].as_str().unwrap_or(""), &m["params"]);
	if method == "progress" {
		return Ok(progress::tell(p["share"].as_f64().unwrap_or(0.0)).into());
	}
	let id = if method == "run" { &p["id"] } else { &p["arguments"]["id"] }.as_str().unwrap_or("");
	let (tool, action) = (p["name"].as_str().unwrap_or(""), p["arguments"]["action"].as_str().unwrap_or(""));
	if matches!(id, "edit.undo" | "edit.redo") || method != "run" && tool == "undo" {
		bail!("a command cannot undo: it is a part of the step itself");
	}
	if undo && (matches!(id, "file.new" | "file.open" | "file.recover") || method != "run" && tool == "file" && action == "open") {
		bail!("a command that opens another file has to say undo=False");
	}
	let a = r3d_mcp::answer(s, &json!({ "id": 1, "method": method, "params": p })).unwrap_or(Json::Null);
	match a["error"]["message"].as_str() {
		Some(e) => bail!("{e}"),
		None => Ok(a["result"].clone()),
	}
}
