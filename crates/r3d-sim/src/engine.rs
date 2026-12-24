//! Who works out which state when.
//!
//! Every simulation is a job: the rigid bodies of a scene together, and each simulating modifier. A job has one state per
//! frame. States are kept under a number that stands for everything they were made from (see `sum`), so an edit starts a new
//! row of states and undoing it finds the old one again. One thread works them out, in order, on threads of its own;
//! everybody else waits for the frame he needs - or, in a window, shows the last one that is there. Asking for frame 80
//! first works out 1 to 80; asking for 20 afterwards reads it.
//!
//! Evaluators reach this through `r3d_eval::Live`: rigid bodies replace world matrices, modifiers get the number of
//! their state as a hidden parameter. That way every picture, export and shutter moment sees the state of its own time.
use crate::bake;
use crate::frame::Frame;
use crate::sum::{self, Sum};
use anyhow::{Result, anyhow, bail};
use glam::{Mat4, Vec3};
use parking_lot::{Condvar, Mutex, RwLock};
use r3d_core::defs::{self, Def, DefKind};
use r3d_core::{Document, Id, Modifier, Object, PropMap, Value};
use r3d_eval::{Evaluator, Options, StateCtx, World};
use r3d_geom::modifier::Geometry;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

/// Rigid bodies first: whatever comes later may read what comes earlier at the same frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Job {
	World,
	Modifier { object: Id<Object>, index: u32 },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
	pub job: Job,
	pub render: bool,
	pub sum: u64,
}

/// A simulation at its newest frame. Stepping the same state with the same input gives the same bits.
pub trait Solver: Send {
	fn step(&mut self, s: &Step) -> Result<()>;
	fn show(&self) -> Frame;
	fn copy(&self) -> Box<dyn Solver>;
	fn bytes(&self) -> usize;
}
pub struct Kind {
	pub id: &'static str,
	/// the state at the first frame
	pub make: fn(&Step) -> Result<Box<dyn Solver>>,
	/// objects that are read beside the own stack
	pub reads: fn(&Document, Id<Object>, &Modifier) -> Vec<Id<Object>>,
	/// settings that only change how a state is shown: frames stay when they change
	pub looks: &'static [&'static str],
}
static KINDS: LazyLock<RwLock<FxHashMap<&'static str, Arc<Kind>>>> = LazyLock::new(Default::default);
pub fn register_kind(k: Kind) {
	KINDS.write().insert(k.id, Arc::new(k));
}
pub fn physics_mod(m: &Modifier) -> Option<Arc<Kind>> {
	KINDS.read().get(m.kind.as_str()).cloned()
}
pub fn on(m: &Modifier, render: bool) -> bool {
	if render { m.show_render } else { m.show_viewport }
}

// ---- scene settings
pub fn world_def() -> Arc<Def> {
	defs::def(DefKind::Physics, "world").expect("r3d_sim::init has run")
}
pub fn world_f(doc: &Document, n: &str) -> f32 {
	world_def().get(&doc.active_scene().simulation, n).f32()
}
pub fn world_i(doc: &Document, n: &str) -> i64 {
	let v = world_def().get(&doc.active_scene().simulation, n).as_i64().unwrap_or(0);
	if n == "frame_start" && v == 0 { doc.active_scene().frame_start as i64 } else { v }
}
/// First and last frame of a job; the last one holds.
fn range(doc: &Document, job: Job) -> (i32, i32) {
	let (mut a, mut b) = (world_i(doc, "frame_start") as i32, world_i(doc, "frame_end") as i32);
	if let Job::Modifier { object, index } = job
		&& let Some(m) = doc.objects.get(object).and_then(|o| o.modifiers.get(index as usize))
	{
		let g = |n: &str| m.params.get(n).and_then(|v| v.as_i64()).unwrap_or(0) as i32;
		if g("frame_start") != 0 {
			a = g("frame_start");
		}
		if g("frame_end") != 0 {
			b = g("frame_end");
		}
	}
	(a, if b == 0 || b < a { i32::MAX } else { b })
}
pub fn first_frame(doc: &Document, job: Job) -> i32 {
	range(doc, job).0
}
/// Folder of baked frames of a job, as written in the document.
pub fn baked(doc: &Document, job: Job) -> String {
	let m = match job {
		Job::World => doc.active_scene().simulation.get("bake"),
		Job::Modifier { object, index } => doc.objects.get(object).and_then(|o| o.modifiers.get(index as usize)).and_then(|m| m.params.get("bake")),
	};
	m.and_then(|v| v.as_str()).unwrap_or_default().to_string()
}
pub fn job_name(doc: &Document, job: Job) -> String {
	match job {
		Job::World => "Rigid bodies".into(),
		Job::Modifier { object, index } => doc.objects.get(object).map(|o| format!("{} / {}", o.name, o.modifiers.get(index as usize).map_or("", |m| &m.name))).unwrap_or_default(),
	}
}

// ---- documents
/// A document that simulations run on, and what is known about it.
pub struct Base {
	stamp: u64,
	pub doc: Document,
	/// animated values taken at one fixed time, so that a playhead that moved changes nothing
	pub still: Document,
	pub jobs: Vec<Job>,
	pub world: bool,
	same: bool,
	sums: Mutex<FxHashMap<(Job, bool), u64>>,
	loops: Mutex<FxHashMap<(Job, Job), bool>>,
}
static BASES: Mutex<Vec<Arc<Base>>> = Mutex::new(Vec::new());
static ANY: Mutex<Vec<(u64, bool)>> = Mutex::new(Vec::new());

/// Is there anything to simulate? Asked for every frame of every document, so the answer is remembered.
pub fn any(doc: &Document) -> bool {
	let k = doc.objects.stamp() ^ (doc.scene.idx as u64) << 48;
	let mut l = ANY.lock();
	if let Some(x) = l.iter().find(|x| x.0 == k) {
		return x.1;
	}
	let kinds = KINDS.read();
	let is = |o: &Object| o.physics.iter().any(|p| p.kind == "rigid_body") || o.modifiers.iter().any(|m| kinds.contains_key(m.kind.as_str()));
	let yes = doc.objects.iter().any(|(_, o)| is(o));
	if l.len() >= 16 {
		l.remove(0);
	}
	l.push((k, yes));
	yes
}
impl Base {
	pub fn of(eval: &Evaluator, doc: &Document) -> Option<Arc<Base>> {
		if !any(doc) {
			return None;
		}
		// all of it but the scenes, of which only a few fields matter: the playhead lives there
		let mut h = Sum::default();
		for (_, k) in r3d_core::DataKind::ALL.iter().map(|k| (k.1, arena(doc, k.0))) {
			h.u(k);
		}
		let s = doc.active_scene();
		h.v(s.gravity);
		h.u(s.fps.to_bits());
		h.u(s.frame_start as u64);
		h.u(doc.scene.idx as u64);
		h.s(&format!("{:?}{:?}", s.simulation, s.anim));
		let stamp = h.done();
		if let Some(b) = BASES.lock().iter().find(|b| b.stamp == stamp) {
			return Some(b.clone());
		}
		let still = eval.animated(doc, s.frame_start as f64);
		let list = doc.scene_objects(doc.scene);
		let mut jobs = Vec::new();
		let mut world = false;
		for id in list {
			let o = doc.objects.get(id).unwrap();
			world |= o.physics.iter().any(|p| p.kind == "rigid_body" && p.show_viewport);
			jobs.extend(o.modifiers.iter().enumerate().filter(|(_, m)| (m.show_viewport || m.show_render) && physics_mod(m).is_some()).map(|(i, _)| Job::Modifier { object: id, index: i as u32 }));
		}
		if world {
			jobs.push(Job::World);
		}
		jobs.sort();
		let same = sum::same_for_render(doc);
		let mut d = doc.clone();
		d.live = Default::default();
		let b = Arc::new(Base { stamp, doc: d, still, jobs, world, same, sums: Mutex::default(), loops: Mutex::default() });
		let mut l = BASES.lock();
		if l.len() >= 6 {
			l.remove(0);
		}
		l.push(b.clone());
		Some(b)
	}
	pub fn sum(&self, job: Job, render: bool) -> u64 {
		if let Some(s) = self.sums.lock().get(&(job, render)) {
			return *s;
		}
		let s = sum::of(self, job, render);
		self.sums.lock().insert((job, render), s);
		s
	}
	pub fn key(&self, job: Job, render: bool) -> Key {
		let render = render && !self.same && job != Job::World;
		Key { job, render, sum: self.sum(job, render) }
	}
	/// Does `a` need `b`, directly or through others?
	fn needs(&self, a: Job, b: Job) -> bool {
		if let Some(x) = self.loops.lock().get(&(a, b)) {
			return *x;
		}
		let mut seen = FxHashSet::default();
		let mut todo = vec![a];
		let mut yes = false;
		while let Some(Job::Modifier { object, index }) = todo.pop() {
			let Some(m) = self.still.objects.get(object).and_then(|o| o.modifiers.get(index as usize)) else { continue };
			let Some(k) = physics_mod(m) else { continue };
			for o in (k.reads)(&self.still, object, m) {
				for j in self.jobs.iter().filter(|j| matches!(j, Job::Modifier { object, .. } if *object == o)) {
					yes |= *j == b;
					if seen.insert(*j) {
						todo.push(*j);
					}
				}
			}
		}
		self.loops.lock().insert((a, b), yes);
		yes
	}
}
fn arena(doc: &Document, k: r3d_core::DataKind) -> u64 {
	use r3d_core::DataKind::*;
	match k {
		Scene => 0,
		Collection => doc.collections.stamp(),
		Object => doc.objects.stamp(),
		Mesh => doc.meshes.stamp(),
		Curve => doc.curves.stamp(),
		Light => doc.lights.stamp(),
		Camera => doc.cameras.stamp(),
		Material => doc.materials.stamp(),
		World => doc.worlds.stamp(),
		Image => doc.images.stamp(),
		NodeGroup => doc.node_groups.stamp(),
		Action => doc.actions.stamp(),
		Armature => doc.armatures.stamp(),
		Lattice => doc.lattices.stamp(),
		Drawing => doc.drawings.stamp(),
		Volume => doc.volumes.stamp(),
		Text => doc.texts.stamp(),
		Font => doc.fonts.stamp(),
		Sound => doc.sounds.stamp(),
		Hair => doc.hairs.stamp(),
	}
}

/// Travels with an evaluated document: where it came from, and who asks.
struct Source {
	base: Arc<Base>,
	time: f64,
	/// a window that does not want to wait any longer than this
	until: Option<Instant>,
	/// set while a simulation looks at the scene
	run: Option<Arc<Run>>,
}
/// The working thread: what it is busy with, from the outside in.
struct Run {
	eval: Evaluator,
	busy: Mutex<Vec<Key>>,
	scenes: Mutex<Vec<(u64, i32, bool, Arc<Scene>)>>,
	ask: Mutex<Option<Ask>>,
}
#[derive(Clone)]
struct Ask {
	base: Arc<Base>,
	key: Key,
	frame: i32,
	/// 0 = somebody waits; else the window that will ask again
	window: usize,
	ticket: u64,
	stop: Option<Arc<AtomicBool>>,
}

/// The scene at a whole frame, as simulations see it.
pub struct Scene {
	pub doc: Document,
	pub world: World,
	pub frame: i32,
}
/// All a solver may look at.
pub struct Step<'a> {
	pub scene: &'a Scene,
	pub job: Job,
	pub frame: i32,
	pub start: i32,
	/// seconds of simulated time between two frames
	pub dt: f32,
	render: bool,
	eval: &'a Evaluator,
}
impl Step<'_> {
	pub fn doc(&self) -> &Document {
		&self.scene.doc
	}
	pub fn object(&self) -> Id<Object> {
		match self.job {
			Job::Modifier { object, .. } => object,
			_ => Id::NONE,
		}
	}
	pub fn matrix(&self, o: Id<Object>) -> Mat4 {
		self.scene.world.matrix(o)
	}
	fn options(&self) -> Options {
		Options { time: self.frame as f64, render: self.render, aspect: 1.0, camera: Id::NONE }
	}
	pub fn modifier(&self) -> &Modifier {
		match self.job {
			Job::Modifier { object, index } => &self.scene.doc.objects.get(object).unwrap().modifiers[index as usize],
			_ => unreachable!("only modifiers have settings of their own"),
		}
	}
	pub fn set(&self) -> Set<'_> {
		let m = self.modifier();
		Set { def: defs::def(DefKind::Modifier, &m.kind).expect("a kind has a definition"), params: &m.params }
	}
	/// Geometry of another object, in its own space.
	pub fn geometry(&self, o: Id<Object>) -> Option<Arc<Geometry>> {
		self.eval.geometry(&self.scene.doc, &self.scene.world, o, &self.options())
	}
	/// What comes out of the stack before this modifier, in object space.
	pub fn input(&self) -> Arc<Geometry> {
		let Job::Modifier { object, index } = self.job else { return Default::default() };
		let mut d = self.scene.doc.clone();
		d.objects.get_mut(object).unwrap().modifiers.truncate(index as usize);
		self.eval.geometry(&d, &self.scene.world, object, &self.options()).unwrap_or_default()
	}
	pub fn gravity(&self) -> Vec3 {
		self.scene.doc.active_scene().gravity
	}
}
/// Settings of a modifier or a physics entry, defaults filled in.
#[derive(Clone)]
pub struct Set<'a> {
	pub def: Arc<Def>,
	pub params: &'a PropMap,
}
impl<'a> Set<'a> {
	pub fn physics(m: &'a Modifier) -> Option<Set<'a>> {
		Some(Set { def: defs::def(DefKind::Physics, &m.kind)?, params: &m.params })
	}
	pub fn value(&self, n: &str) -> Value {
		self.def.get(self.params, n)
	}
	pub fn f(&self, n: &str) -> f32 {
		self.value(n).f32()
	}
	pub fn i(&self, n: &str) -> i64 {
		self.value(n).as_i64().unwrap_or(0)
	}
	pub fn b(&self, n: &str) -> bool {
		self.value(n).as_bool().unwrap_or(false)
	}
	pub fn s(&self, n: &str) -> String {
		self.value(n).as_str().unwrap_or_default().to_string()
	}
	pub fn v3(&self, n: &str) -> Vec3 {
		self.value(n).vec3()
	}
	pub fn r<T: r3d_core::Datablock>(&self, n: &str) -> Option<Id<T>> {
		self.value(n).as_ref()?.id::<T>()
	}
}

// ---- the store
struct Track {
	base: Arc<Base>,
	range: (i32, i32),
	frames: BTreeMap<i32, Arc<Frame>>,
	/// the newest state; taken out while it is worked on
	solver: Option<(i32, Box<dyn Solver>)>,
	/// older states to go on from
	marks: BTreeMap<i32, Box<dyn Solver>>,
	gap: i32,
	used: u64,
	error: Option<String>,
	bake: Option<bake::Folder>,
	/// seconds spent, frames made
	spent: (f64, u32),
}
impl Track {
	fn bytes(&self) -> usize {
		self.frames.values().map(|f| f.bytes()).sum::<usize>() + self.marks.values().map(|s| s.bytes()).sum::<usize>() + self.solver.as_ref().map_or(0, |s| s.1.bytes())
	}
}
#[derive(Default)]
struct State {
	tracks: FxHashMap<Key, Track>,
	bytes: usize,
	clock: u64,
	wait: Vec<Ask>,
	windows: FxHashMap<usize, Ask>,
	started: bool,
}
pub struct Engine {
	state: Mutex<State>,
	wake: Condvar,
	done: Condvar,
	pool: RwLock<Arc<rayon::ThreadPool>>,
}
static ENGINE: LazyLock<Engine> = LazyLock::new(|| Engine { state: Mutex::default(), wake: Condvar::new(), done: Condvar::new(), pool: RwLock::new(pool(0)) });
fn pool(n: usize) -> Arc<rayon::ThreadPool> {
	Arc::new(rayon::ThreadPoolBuilder::new().num_threads(n).thread_name(|i| format!("sim {i}")).build().expect("threads"))
}

/// Two neighbouring frames and the way between them.
#[derive(Clone, Default)]
pub struct View {
	pub a: Option<Arc<Frame>>,
	pub b: Option<Arc<Frame>>,
	pub k: f32,
	pub error: Option<String>,
	/// which frames they are
	pub at: (i32, i32),
}

/// Where a job stands, for panels, the time line and `sim.status`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
	pub name: String,
	pub kind: String,
	pub start: i32,
	pub end: Option<i32>,
	/// stretches of frames that are there
	pub have: Vec<(i32, i32)>,
	pub bytes: usize,
	pub baked: String,
	pub error: Option<String>,
	pub ms_per_frame: f32,
	pub busy: bool,
}

const STOPPED: &str = "stopped";

impl Engine {
	pub fn get() -> &'static Engine {
		&ENGINE
	}
	/// Number of threads that simulations use, 0 = all. The result does not depend on it.
	pub fn threads(&self, n: usize) {
		*self.pool.write() = pool(n);
	}
	/// Forget everything that was worked out.
	pub fn clear(&self) {
		let mut s = self.state.lock();
		s.tracks.retain(|_, t| t.solver.is_none() && t.frames.is_empty() && t.error.is_none() && t.spent.1 == 0);
		s.bytes = s.tracks.values().map(Track::bytes).sum();
	}
	pub fn forget(&self, k: Key) {
		let mut s = self.state.lock();
		s.tracks.remove(&k);
		s.bytes = s.tracks.values().map(Track::bytes).sum();
	}
	pub fn status(&self, base: &Base) -> Vec<Status> {
		let s = self.state.lock();
		base.jobs
			.iter()
			.map(|j| {
				let k = base.key(*j, false);
				let (a, b) = range(&base.doc, *j);
				let kind = match j {
					Job::World => "rigid_body".to_string(),
					Job::Modifier { object, index } => base.doc.objects.get(*object).unwrap().modifiers[*index as usize].kind.clone(),
				};
				let mut r = Status { name: job_name(&base.doc, *j), kind, start: a, end: (b != i32::MAX).then_some(b), baked: baked(&base.doc, *j), ..Default::default() };
				if let Some(t) = s.tracks.get(&k) {
					let have: Vec<i32> = match &t.bake {
						Some(f) => f.frames.clone(),
						None => t.frames.keys().copied().collect(),
					};
					for f in have {
						match r.have.last_mut() {
							Some(l) if l.1 + 1 == f => l.1 = f,
							_ => r.have.push((f, f)),
						}
					}
					r.bytes = t.bytes();
					r.error = t.error.clone();
					r.ms_per_frame = if t.spent.1 > 0 { (t.spent.0 * 1000.0 / t.spent.1 as f64) as f32 } else { 0.0 };
				}
				r.busy = s.windows.values().chain(&s.wait).any(|a| a.key == k);
				r
			})
			.collect()
	}

	/// A single frame, waiting until it is there.
	pub fn frame(&self, base: &Arc<Base>, key: Key, frame: i32, stop: Option<Arc<AtomicBool>>) -> Result<Arc<Frame>> {
		let (a, b) = range(&base.doc, key.job);
		let v = self.look(base, key, frame.clamp(a, b), None, 0, stop)?;
		v.1.ok_or_else(|| anyhow!(STOPPED))
	}
	/// The state at any time. `late` is set when the right one was not ready.
	fn view(&self, src: &Source, key: Key, window: usize, late: &AtomicBool) -> View {
		let (first, last) = range(&src.base.doc, key.job);
		let t = src.time.clamp(first as f64, last as f64);
		let (a, b) = (t.floor() as i32, t.ceil() as i32);
		let mut v = View { k: (t - a as f64) as f32, at: (a, b), ..Default::default() };
		let get = |f: i32| match &src.run {
			Some(run) => self.inner(run, &src.base, key, f).map(|x| (f, Some(x))),
			None => self.look(&src.base, key, f, src.until, window, None),
		};
		match get(b) {
			Ok((n, x)) => {
				if n != b || x.is_none() {
					late.store(true, Relaxed);
				}
				(v.at, v.a) = ((n, n), x);
				if n == b && b != a {
					match get(a) {
						Ok((m, y)) if m == a => (v.at, v.b, v.a) = ((a, b), v.a.take(), y),
						_ => {}
					}
				}
				if v.at.0 == v.at.1 {
					v.k = 0.0;
				}
			}
			Err(e) => v.error = Some(format!("{e:#}")),
		}
		v
	}
	/// Look a frame up, and ask for it when it is not there. With a limit the newest one before it may come back.
	fn look(&self, base: &Arc<Base>, key: Key, frame: i32, until: Option<Instant>, window: usize, stop: Option<Arc<AtomicBool>>) -> Result<(i32, Option<Arc<Frame>>)> {
		let mut s = self.state.lock();
		if !s.started {
			s.started = true;
			std::thread::Builder::new().name("simulation".into()).spawn(|| Engine::get().drive()).expect("a thread");
		}
		let id = if until.is_some() { window } else { 0 };
		let mut ticket = 0;
		loop {
			s.clock += 1;
			let now = s.clock;
			if let Some(t) = s.tracks.get_mut(&key) {
				t.used = now;
				if let Some(f) = t.frames.get(&frame) {
					let f = f.clone();
					if id != 0 && s.windows.get(&id).is_some_and(|a| a.key == key && a.frame <= frame) {
						s.windows.remove(&id);
					}
					return Ok((frame, Some(f)));
				}
				if let Some(e) = &t.error {
					bail!("{e}");
				}
			}
			if stop.as_ref().is_some_and(|x| x.load(Relaxed)) {
				bail!(STOPPED);
			}
			// not asked yet; or it was there and went again before we looked, because somebody threw everything away
			let asked = ticket != 0 && if id == 0 { s.wait.iter().any(|a| a.ticket == ticket) } else { s.windows.get(&id).is_some_and(|a| a.ticket == ticket) };
			if !asked {
				ticket = now;
				let ask = Ask { base: base.clone(), key, frame, window: id, ticket, stop: stop.clone() };
				if id == 0 {
					s.wait.push(ask);
				} else {
					s.windows.insert(id, ask);
				}
				self.wake.notify_all();
			}
			match until {
				None => {
					self.done.wait_for(&mut s, Duration::from_millis(200));
				}
				Some(u) => {
					let out = Instant::now() >= u || self.done.wait_until(&mut s, u).timed_out();
					if out && !s.tracks.get(&key).is_some_and(|t| t.frames.contains_key(&frame)) {
						let near = s.tracks.get(&key).and_then(|t| t.frames.range(..frame).next_back().or_else(|| t.frames.iter().next()).map(|(f, x)| (*f, x.clone())));
						return Ok(near.map_or((frame, None), |(f, x)| (f, Some(x))));
					}
				}
			}
		}
	}

	// ---- the working thread
	fn drive(&'static self) {
		let run = Arc::new(Run { eval: Evaluator::new(), busy: Mutex::default(), scenes: Mutex::default(), ask: Mutex::default() });
		loop {
			let ask = {
				let mut s = self.state.lock();
				loop {
					s.wait.retain(|a| !a.stop.as_ref().is_some_and(|x| x.load(Relaxed)));
					if let Some(a) = s.wait.first().or_else(|| s.windows.values().min_by_key(|a| a.window)) {
						break a.clone();
					}
					if self.wake.wait_for(&mut s, Duration::from_secs(20)).timed_out() {
						// nothing to do for a while: let go of what the last scene held
						drop(s);
						run.scenes.lock().clear();
						run.eval.clear();
						s = self.state.lock();
					}
				}
			};
			*run.ask.lock() = Some(ask.clone());
			let pool = self.pool.read().clone();
			let r = pool.install(|| self.inner(&run, &ask.base, ask.key, ask.frame));
			run.busy.lock().clear();
			let mut s = self.state.lock();
			let stopped = matches!(&r, Err(e) if e.to_string() == STOPPED);
			if let Err(e) = r
				&& !stopped
			{
				let t = self.track(&mut s, &ask.base, ask.key);
				t.error.get_or_insert_with(|| format!("{e:#}"));
			}
			if ask.window == 0 {
				if !stopped || ask.stop.is_some_and(|x| x.load(Relaxed)) {
					s.wait.retain(|a| a.ticket != ask.ticket);
				}
			} else if !stopped && s.windows.get(&ask.window).is_some_and(|a| a.key == ask.key && a.frame == ask.frame) {
				s.windows.remove(&ask.window);
			}
			drop(s);
			self.done.notify_all();
		}
	}
	/// Nobody wants the present work any more, or somebody cannot wait. Only asked between two frames of the outermost job:
	/// a job that others wait for has to finish, or they would go on without it.
	fn stop(&self, run: &Run) -> bool {
		if run.busy.lock().len() > 1 {
			return false;
		}
		let a = run.ask.lock();
		let Some(a) = &*a else { return false };
		if a.stop.as_ref().is_some_and(|x| x.load(Relaxed)) {
			return true;
		}
		if a.window == 0 {
			return false;
		}
		let s = self.state.lock();
		!s.wait.is_empty() || !s.windows.get(&a.window).is_some_and(|w| w.key == a.key && w.frame >= a.frame)
	}
	fn track<'a>(&self, s: &'a mut State, base: &Arc<Base>, key: Key) -> &'a mut Track {
		s.clock += 1;
		let now = s.clock;
		let t = s.tracks.entry(key).or_insert_with(|| {
			let range = range(&base.doc, key.job);
			Track { base: base.clone(), range, frames: BTreeMap::new(), solver: None, marks: BTreeMap::new(), gap: 8, used: 0, error: None, bake: None, spent: (0.0, 0) }
		});
		t.used = now;
		t
	}
	/// A frame, asked for by the working thread itself.
	fn inner(&self, run: &Arc<Run>, base: &Arc<Base>, key: Key, frame: i32) -> Result<Arc<Frame>> {
		let (first, last) = range(&base.doc, key.job);
		let mut frame = frame.clamp(first, last);
		let busy = run.busy.lock().clone();
		if busy.contains(&key) {
			// a circle: the one that waits for us shows where it was a frame ago
			let s = self.state.lock();
			return s.tracks.get(&key).and_then(|t| t.frames.range(..frame).next_back().or_else(|| t.frames.iter().next()).map(|f| f.1.clone())).ok_or_else(|| anyhow!("two simulations need each other's first frame"));
		}
		if let Some(me) = busy.last()
			&& key.job > me.job && base.needs(key.job, me.job)
		{
			// each needs the other: the order of the jobs decides who is a frame behind, not who asks first
			frame = (frame - 1).max(first);
		}
		if let Some(f) = self.state.lock().tracks.get(&key).and_then(|t| t.frames.get(&frame)) {
			return Ok(f.clone());
		}
		run.busy.lock().push(key);
		let r = self.advance(run, base, key, frame);
		run.busy.lock().pop();
		r
	}
	fn advance(&self, run: &Arc<Run>, base: &Arc<Base>, key: Key, to: i32) -> Result<Arc<Frame>> {
		let (first, _) = range(&base.doc, key.job);
		let folder = baked(&base.doc, key.job);
		if !folder.is_empty() {
			let f = bake::Folder::open(&bake::full(&base.doc, &folder))?;
			let x = Arc::new(f.load(to)?);
			let mut s = self.state.lock();
			let t = self.track(&mut s, base, key);
			t.bake = Some(f);
			let n = x.bytes();
			t.frames.insert(to, x.clone());
			s.bytes += n;
			self.shrink(&mut s, base, key, to);
			return Ok(x);
		}
		let mut have = {
			let mut s = self.state.lock();
			let t = self.track(&mut s, base, key);
			if let Some(e) = &t.error {
				bail!("{e}");
			}
			let mark = t.marks.range(..=to).next_back().map(|(f, _)| *f);
			match t.solver.take() {
				Some(x) if x.0 <= to && mark.is_none_or(|m| m <= x.0) => Some(x),
				other => {
					if let Some((f, x)) = other {
						t.marks.entry(f).or_insert(x);
					}
					mark.map(|m| (m, t.marks[&m].copy()))
				}
			}
		};
		loop {
			let at = have.as_ref().map_or(first, |h| (h.0 + 1).min(to));
			let shown = have.as_ref().is_some_and(|h| h.0 >= to);
			if !shown && self.stop(run) {
				let mut s = self.state.lock();
				self.track(&mut s, base, key).solver = have;
				bail!(STOPPED);
			}
			let clock = Instant::now();
			let r = if shown {
				Ok(have.take().unwrap())
			} else {
				std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<(i32, Box<dyn Solver>)> {
					let scene = self.scene(run, base, at, key)?;
					let dt = (world_f(&scene.doc, "speed") as f64 / scene.doc.active_scene().fps.max(0.01)) as f32;
					let step = Step { scene: &scene, job: key.job, frame: at, start: first, dt, render: key.render, eval: &run.eval };
					match have.take() {
						Some((_, mut x)) => {
							x.step(&step)?;
							Ok((at, x))
						}
						None => Ok((at, match key.job {
							Job::World => crate::rigid::make(&step)?,
							_ => (physics_mod(step.modifier()).ok_or_else(|| anyhow!("no such simulation"))?.make)(&step)?,
						})),
					}
				}))
				.unwrap_or_else(|p| Err(anyhow!("internal error: {}", p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default())))
			};
			let (f, x) = match r {
				Ok(x) => x,
				Err(e) => {
					let mut s = self.state.lock();
					self.track(&mut s, base, key).error = Some(format!("frame {at}: {e:#}"));
					return Err(e);
				}
			};
			let frame = Arc::new(x.show());
			let gap = self.state.lock().tracks.get(&key).map_or(8, |t| t.gap);
			let copy = (!shown && f > first && (f - first) % gap == 0).then(|| x.copy());
			let mut s = self.state.lock();
			let t = self.track(&mut s, base, key);
			t.spent.0 += clock.elapsed().as_secs_f64();
			t.spent.1 += 1;
			let new = !t.frames.contains_key(&f);
			let n = frame.bytes();
			t.frames.insert(f, frame.clone());
			let mut more = if new { n } else { 0 };
			if let Some(c) = copy {
				more += c.bytes();
				t.marks.insert(f, c);
				if t.marks.len() > 8 {
					// half as many, twice as far apart: any frame can be reached again in reasonable time
					t.gap *= 2;
					let (gap, first) = (t.gap, t.range.0);
					t.marks.retain(|f, _| (f - first) % gap == 0);
				}
			}
			s.bytes += more;
			if f >= to {
				self.track(&mut s, base, key).solver = Some((f, x));
				self.shrink(&mut s, base, key, f);
				drop(s);
				self.done.notify_all();
				return Ok(frame);
			}
			self.shrink(&mut s, base, key, f);
			drop(s);
			self.done.notify_all();
			have = Some((f, x));
		}
	}
	/// Keep to the memory limit: the rows nobody looked at for longest go first, then the oldest frames of this one.
	fn shrink(&self, s: &mut State, base: &Base, key: Key, at: i32) {
		let limit = (world_i(&base.doc, "memory").max(16) as usize) << 20;
		if s.bytes <= limit {
			return;
		}
		s.bytes = s.tracks.values().map(Track::bytes).sum();
		while s.bytes > limit {
			// rows of the present document may be in use this very moment (the rigid bodies a cloth falls on)
			let old = s.tracks.iter().filter(|(_, t)| t.base.stamp != base.stamp).min_by_key(|(_, t)| t.used).map(|(k, _)| *k);
			if let Some(k) = old.filter(|k| *k != key) {
				s.bytes -= s.tracks.remove(&k).unwrap().bytes();
				continue;
			}
			// the largest row of this document gives up its first frames; its newest ones stay
			let big = s.tracks.iter_mut().filter(|(_, t)| t.frames.len() > 3).max_by_key(|(_, t)| t.frames.values().map(|f| f.bytes()).sum::<usize>());
			let Some((k, t)) = big else {
				// frames alone are not enough: the older states to go on from
				let mut freed = 0;
				for t in s.tracks.values_mut() {
					if let Some((_, x)) = t.marks.pop_first() {
						freed += x.bytes();
					}
				}
				if freed == 0 {
					return;
				}
				s.bytes -= freed.min(s.bytes);
				continue;
			};
			let keep = if *k == key { at } else { i32::MIN };
			let f = t.frames.keys().copied().find(|f| *f != keep).unwrap();
			s.bytes -= t.frames.remove(&f).unwrap().bytes();
		}
	}
	/// The scene at a frame, for a job. Rigid bodies do not see other simulations; everything else sees them.
	fn scene(&self, run: &Arc<Run>, base: &Arc<Base>, frame: i32, key: Key) -> Result<Arc<Scene>> {
		let placed = key.job != Job::World && base.world;
		if let Some(s) = run.scenes.lock().iter().find(|s| s.0 == base.stamp && s.1 == frame && s.2 == placed) {
			return Ok(s.3.clone());
		}
		let mut doc = run.eval.animated(&base.doc, frame as f64);
		doc.live = Default::default();
		if placed {
			let f = self.inner(run, base, base.key(Job::World, false), frame)?;
			let v = View { a: Some(f), ..Default::default() };
			doc.live.placed = Some(Arc::new(crate::rigid::matrices(&doc, &v)));
		}
		if key.job != Job::World {
			doc.live.source = Some(Arc::new(Source { base: base.clone(), time: frame as f64, until: None, run: Some(run.clone()) }));
		} else {
			doc.live.source = Some(Arc::new(Nothing));
		}
		let world = World::new(&doc);
		let s = Arc::new(Scene { doc, world, frame });
		let mut l = run.scenes.lock();
		if l.len() >= 3 {
			l.remove(0);
		}
		l.push((base.stamp, frame, placed, s.clone()));
		Ok(s)
	}
}
/// Marks a scene in which modifiers do not simulate.
struct Nothing;

// ---- the way to the evaluator
/// What the modifiers of the last evaluations will ask for.
static SHOWN: Mutex<(BTreeMap<u64, (i64, usize)>, Option<FxHashMap<i64, Arc<View>>>, u64, usize)> = Mutex::new((BTreeMap::new(), None, 0, 0));
fn show(h: i64, v: View) {
	let bytes = v.a.iter().chain(&v.b).map(|f| f.bytes()).sum::<usize>();
	let mut s = SHOWN.lock();
	let s = &mut *s;
	let map = s.1.get_or_insert_default();
	if map.insert(h, Arc::new(v)).is_none() {
		s.2 += 1;
		s.0.insert(s.2, (h, bytes));
		s.3 += bytes;
	}
	while s.0.len() > 24 && (s.3 > 512 << 20 || s.0.len() > 20_000) {
		let (_, (h, b)) = s.0.pop_first().unwrap();
		map.remove(&h);
		s.3 -= b;
	}
}
/// The state a modifier shows. None when it is evaluated outside of a scene.
pub fn shown(params: &PropMap) -> Option<Arc<View>> {
	let h = params.get(r3d_eval::STATE)?.as_i64()?;
	SHOWN.lock().1.as_ref()?.get(&h).cloned()
}

fn at(eval: &Evaluator, base: &Document, d: &mut Document, t: f64) {
	d.live = Default::default();
	let Some(b) = Base::of(eval, base) else { return };
	let patience = eval.patience.load(Relaxed);
	let until = (patience > 0).then(|| Instant::now() + Duration::from_millis(patience as u64));
	let src = Source { base: b, time: t, until, run: None };
	if src.base.world {
		let v = Engine::get().view(&src, src.base.key(Job::World, false), window(eval, Job::World), &eval.late);
		if v.a.is_some() {
			d.live.placed = Some(Arc::new(crate::rigid::matrices(d, &v)));
		}
	}
	d.live.source = Some(Arc::new(src));
}
/// A window asks for several jobs at once; each has its own place in the queue.
fn window(eval: &Evaluator, j: Job) -> usize {
	let j = match j {
		Job::World => 1,
		Job::Modifier { object, index } => 2 + (object.idx as usize) * 64 + index as usize,
	};
	(std::ptr::from_ref(eval) as usize).wrapping_mul(0x9e37_79b9_7f4a_7c15).wrapping_add(j) | 1 << 63
}
fn state(c: &StateCtx) -> Option<i64> {
	let m = c.doc.objects.get(c.object)?.modifiers.get(c.index)?;
	if m.kind == "ocean" {
		let mut h = Sum::default();
		h.u(c.options.time.to_bits());
		return Some(h.done() as i64);
	}
	physics_mod(m)?;
	let given = c.doc.live.source.clone();
	if given.as_ref().is_some_and(|g| g.is::<Nothing>()) {
		return None;
	}
	let src = match given.and_then(|g| g.downcast::<Source>().ok()) {
		Some(s) => s,
		// a document that did not come through `Evaluator::at`
		None => Arc::new(Source { base: Base::of(c.eval, c.doc)?, time: c.options.time, until: None, run: None }),
	};
	let job = Job::Modifier { object: c.object, index: c.index as u32 };
	let key = src.base.key(job, c.options.render);
	let v = Engine::get().view(&src, key, window(c.eval, job), &c.eval.late);
	let mut h = Sum::default();
	h.u(key.sum);
	h.u(v.at.0 as u64);
	h.u(v.at.1 as u64);
	h.f(v.k);
	h.u(v.a.is_some() as u64);
	h.s(v.error.as_deref().unwrap_or_default());
	h.m(c.world.matrix(c.object));
	h.u(c.options.time.to_bits());
	let h = h.done() as i64;
	show(h, v);
	Some(h)
}
pub fn init() {
	r3d_eval::register_live(r3d_eval::Live { at, state, moves: |d| any(d) || crate::ocean::any(d) });
}
