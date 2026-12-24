//! Rendering as commands: single frames, sequences in the background, pictures of the viewport. The window, the command
//! line and agents all come through here.
use crate::view::{self, Input, Look, Marks, Orbit, Overlay, Renderer, View};
use crate::ink::{self, Ink};
use crate::share::Queue;
use crate::{Event, Job, Output, Request, Tracer, edit, film, job, picture};
use anyhow::{Context, Result, anyhow, bail};
use glam::Vec3;
use parking_lot::Mutex;
use r3d_core::{CameraKind, Document, Engine, FileFormat, Id, Lens, NoParams, Object, Registry, Session};
use r3d_eval::{EvalScene, Evaluator, Options};
use r3d_gpu::Gpu;
use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value as Json, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// A finished picture in memory, 8 bits per channel.
pub struct Picture {
	pub width: usize,
	pub height: usize,
	pub rgb: Arc<Vec<u8>>,
}
#[derive(Default)]
pub struct Progress {
	pub total: usize,
	pub done: Vec<(i32, Option<PathBuf>)>,
	pub frame: i32,
	pub samples: (u32, u32),
	pub picture: Option<Arc<Picture>>,
	pub error: Option<String>,
	pub finished: bool,
	pub seconds: f64,
	/// what the last frame took
	pub times: crate::Times,
	/// what the pictures lack, every problem once
	pub problems: Vec<String>,
}
/// Problems that are not known yet; a picture with thousands of them is as good as one with fifty.
pub fn note(l: &mut Vec<String>, new: &[String]) {
	for p in new {
		if l.len() < 50 && !l.contains(p) {
			l.push(p.clone());
		}
	}
}
/// Frames being rendered on a thread of their own, from a copy of the document.
pub struct RenderJob {
	pub id: u32,
	pub name: String,
	pub begin: Instant,
	pub progress: Mutex<Progress>,
	stop: AtomicBool,
}
impl RenderJob {
	pub fn stop(&self) {
		self.stop.store(true, Ordering::Relaxed);
	}
	pub fn stopped(&self) -> bool {
		self.stop.load(Ordering::Relaxed)
	}
	/// How much of other work is done, 0 to 1.
	pub fn tell(&self, part: f32) {
		self.progress.lock().samples = ((part.clamp(0.0, 1.0) * 100.0) as u32, 100);
	}
	pub fn status(&self) -> Json {
		let p = self.progress.lock();
		json!({
			"job": self.id, "name": self.name, "frames": p.total, "done": p.done.len(), "frame": p.frame, "samples": [p.samples.0, p.samples.1],
			"finished": p.finished, "error": p.error, "seconds": if p.finished { p.seconds } else { self.begin.elapsed().as_secs_f64() },
			"last_file": p.done.last().and_then(|d| d.1.as_ref()).map(|p| p.display().to_string()), "problems": p.problems,
		})
	}
}

/// Kept in the session: everything that draws.
pub struct Studio {
	gpu: Option<Arc<Gpu>>,
	pub eval: Arc<Evaluator>,
	draw: Option<(Renderer, View)>,
	tracer: Option<Tracer>,
	/// for pictures of things that are not in the scene, with results of its own
	portraits: Option<Tracer>,
	/// what the last job in the background used, for the next one
	spare: Arc<Mutex<Option<Engines>>>,
	pub jobs: Vec<Arc<RenderJob>>,
	/// a person sits in front of it: what takes long goes on in the background
	pub window: bool,
	next: u32,
}
impl Default for Studio {
	fn default() -> Self {
		Studio { gpu: None, eval: Arc::new(Evaluator::new()), draw: None, tracer: None, portraits: None, spare: Default::default(), jobs: Vec::new(), window: false, next: 0 }
	}
}
impl Studio {
	/// Use a device and an evaluator the window already has.
	pub fn with(gpu: Arc<Gpu>, eval: Arc<Evaluator>) -> Studio {
		gpu.share();
		Studio { gpu: Some(gpu), eval, ..Default::default() }
	}
	pub fn gpu(&mut self) -> Result<Arc<Gpu>> {
		match &self.gpu {
			Some(g) => Ok(g.clone()),
			None => Ok(self.gpu.insert(Gpu::shared()?).clone()),
		}
	}
	pub fn tracer(&mut self) -> Result<&mut Tracer> {
		if self.tracer.is_none() {
			let gpu = self.gpu()?;
			self.tracer = Some(Tracer::new(gpu, self.eval.clone())?);
		}
		Ok(self.tracer.as_mut().unwrap())
	}
	pub fn portraits(&mut self) -> Result<&mut Tracer> {
		if self.portraits.is_none() {
			let gpu = self.gpu()?;
			self.portraits = Some(Tracer::new(gpu, Arc::new(Evaluator::new()))?);
		}
		Ok(self.portraits.as_mut().unwrap())
	}
	/// Jobs that are at work now.
	pub fn running(&self) -> impl Iterator<Item = &Arc<RenderJob>> {
		self.jobs.iter().filter(|j| !j.progress.lock().finished)
	}
	/// Other work that takes its time, such as a bake: seen, asked and stopped like a render.
	pub fn work(&mut self, name: &str, f: impl FnOnce(&RenderJob) -> Result<()> + Send + 'static) -> Result<Arc<RenderJob>> {
		self.thread(name, 1, move |me| {
			f(me)?;
			me.progress.lock().done.push((0, None));
			Ok(())
		})
	}
	fn thread(&mut self, name: &str, total: usize, f: impl FnOnce(&RenderJob) -> Result<()> + Send + 'static) -> Result<Arc<RenderJob>> {
		self.next += 1;
		let j = Arc::new(RenderJob { id: self.next, name: name.into(), begin: Instant::now(), progress: Mutex::new(Progress { total, ..Default::default() }), stop: AtomicBool::new(false) });
		self.jobs.push(j.clone());
		if self.jobs.len() > 20 {
			self.jobs.remove(0);
		}
		let me = j.clone();
		std::thread::Builder::new().name("render".into()).spawn(move || {
			let e = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&me))).unwrap_or_else(|_| Err(anyhow!("internal error while rendering")));
			let mut p = me.progress.lock();
			p.error = e.err().map(|e| format!("{e:#}"));
			p.finished = true;
			p.seconds = me.begin.elapsed().as_secs_f64();
		})?;
		Ok(j)
	}
	/// Start frames in the background.
	pub fn start(&mut self, doc: Document, mut r: Request, name: &str) -> Result<Arc<RenderJob>> {
		let gpu = self.gpu()?;
		r.keep = true;
		r.doc = doc;
		let spare = self.spare.clone();
		self.thread(name, r.frames.len(), move |me| {
			let on = |e: Event| match e {
				Event::Samples { frame, done, total } => {
					let mut p = me.progress.lock();
					(p.frame, p.samples) = (frame, (done, total));
				}
				Event::Frame(d) => {
					let mut p = me.progress.lock();
					p.done.push((d.frame, d.path.clone()));
					p.times = d.times;
					note(&mut p.problems, &d.problems);
					if let Some(rgb) = &d.rgb {
						p.picture = Some(Arc::new(Picture { width: d.width, height: d.height, rgb: rgb.clone() }));
					}
				}
			};
			// what the last render built on the card serves this one, too
			let kept = spare.lock().take();
			let mut e = kept.unwrap_or_else(|| Engines::new(gpu, Arc::new(Evaluator::new())));
			let done = e.run(r, &on, &me.stop);
			*spare.lock() = Some(e);
			done
		})
	}
	/// Frames of a request, here and now.
	pub fn run(&mut self, r: Request, on: &(dyn Fn(Event) + Sync), stop: &AtomicBool) -> Result<()> {
		r.ahead();
		let mut e = Engines { gpu: self.gpu()?, eval: self.eval.clone(), tracer: self.tracer.take(), draw: None };
		let done = e.run(r, on, stop);
		self.tracer = e.tracer;
		done
	}
}
/// What makes final pictures: built when it is first needed, and kept for the next one.
pub struct Engines {
	gpu: Arc<Gpu>,
	eval: Arc<Evaluator>,
	tracer: Option<Tracer>,
	draw: Option<Renderer>,
}
impl Engines {
	pub fn new(gpu: Arc<Gpu>, eval: Arc<Evaluator>) -> Engines {
		Engines { gpu, eval, tracer: None, draw: None }
	}
	/// All frames of a request: from the edit when the scene has one, else from its camera.
	pub fn run(&mut self, mut r: Request, on: &(dyn Fn(Event) + Sync), stop: &AtomicBool) -> Result<()> {
		fits(&r)?;
		let edit = edit::editor();
		let silent = edit.as_ref().map(|e| voice(&**e, &mut r)).unwrap_or_default();
		let on = |e: Event| match e {
			Event::Frame(d) if !silent.is_empty() => on(Event::Frame(&job::Done { problems: d.problems.iter().chain(&silent).cloned().collect(), rgb: d.rgb.clone(), path: d.path.clone(), alpha: None, ..*d })),
			e => on(e),
		};
		match edit.filter(|e| e.used(&r.doc)) {
			Some(e) => self.cut(&*e, &r, &on, stop),
			None => self.shoot(&r, &on, stop),
		}
	}
	fn shoot(&mut self, r: &Request, on: &(dyn Fn(Event) + Sync), stop: &AtomicBool) -> Result<()> {
		if traced(&r.doc, &self.gpu) {
			if self.tracer.is_none() {
				self.tracer = Some(Tracer::new(self.gpu.clone(), self.eval.clone())?);
			}
			job::render(self.tracer.as_mut().unwrap(), r, on, stop)?;
			return Ok(());
		}
		if self.draw.is_none() {
			self.draw = Some(Renderer::new(self.gpu.clone())?);
		}
		let mut film = job::Film::default();
		let queue = Queue::new(r)?;
		while let Some(f) = queue.wait(stop)? {
			if stop.load(Ordering::Relaxed) {
				film.finish()?;
				bail!("stopped");
			}
			let mut p = quick(self.draw.as_mut().unwrap(), &self.eval, r, f)?;
			film.add(&r.output, &mut p)?;
			queue.done(f);
			on(Event::Frame(&p));
		}
		film.finish()
	}
	/// The pictures of an edit.
	fn cut(&mut self, e: &dyn edit::Editor, r: &Request, on: &(dyn Fn(Event) + Sync), stop: &AtomicBool) -> Result<()> {
		let begin = Instant::now();
		let set = &r.doc.active_scene().render;
		let whole = Job::of(&r.doc, 0.0);
		let mut size = r.size.unwrap_or((whole.width, whole.height));
		if matches!(r.output, Output::Film(..)) {
			// films have an even number of pixels both ways
			size = (size.0.next_multiple_of(2), size.1.next_multiple_of(2));
		}
		let (w, h) = (size.0 as usize, size.1 as usize);
		let format = match &r.output {
			Output::Files(_, f) => Some(*f),
			_ => None,
		};
		let light = matches!(format, Some(FileFormat::Exr | FileFormat::ExrMultilayer));
		let clear = set.transparent && (light || matches!(format, Some(FileFormat::Png | FileFormat::Png16)));
		let mut film = job::Film::default();
		let queue = Queue::new(r)?;
		while let Some(frame) = queue.wait(stop)? {
			if stop.load(Ordering::Relaxed) {
				film.finish()?;
				bail!("stopped");
			}
			let t0 = Instant::now();
			let heard = |e: Event| if let Event::Samples { done, total, .. } = e { on(Event::Samples { frame, done, total }) };
			let shot = edit::Cut { doc: &r.doc, time: r.time.unwrap_or(frame as f64), size, root: r.root.as_deref(), transparent: clear, deep: clear || light || format == Some(FileFormat::Png16) };
			let mut missing = Vec::new();
			let (shown, problems) = e.frame(&shot, &mut |s| {
				let (f, p) = self.scene(s, r.samples, r.root.clone(), &heard, stop)?;
				note(&mut missing, &p);
				Ok(f)
			})?;
			note(&mut missing, &problems);
			let mut times = crate::Times { trace: t0.elapsed().as_secs_f64() * 1e3, ..Default::default() };
			let t0 = Instant::now();
			let mut d = job::Done { frame, times, path: None, width: w, height: h, rgb: None, alpha: None, seconds: 0.0, problems: missing };
			let (rgb, bytes, alpha) = match shown {
				edit::Shown::Bytes(b) => (b.iter().map(|b| *b as f32 / 255.0).collect::<Vec<_>>(), Some(b), None),
				edit::Shown::Numbers(v) => (v.iter().flat_map(|c| [c.x, c.y, c.z]).collect(), None, clear.then(|| v.iter().map(|c| c.w).collect::<Vec<f32>>())),
			};
			if let Output::Files(name, f) = &r.output {
				let p = name(frame);
				if light {
					// files of light hold what a screen would show, without the curve of the screen
					let color = rgb.iter().map(|v| linear(*v)).collect();
					let l = crate::Layers { width: w, height: h, color, albedo: vec![], normal: vec![], alpha: alpha.clone().unwrap_or_else(|| vec![1.0; w * h]), depth: None, more: vec![] };
					picture::exr(&p, &l, None, None, false)?;
				} else {
					picture::save(&p, &mut film::plain(rgb.clone(), w, h), alpha.as_deref(), *f, set.quality).with_context(|| format!("frame {frame}"))?;
				}
				d.path = Some(p);
			}
			d.rgb = Some(Arc::new(bytes.unwrap_or_else(|| film::plain(rgb, w, h).bytes())));
			film.add(&r.output, &mut d)?;
			queue.done(frame);
			times.write = t0.elapsed().as_secs_f64() * 1e3;
			(d.times, d.seconds) = (times, begin.elapsed().as_secs_f64());
			on(Event::Frame(&d));
		}
		film.finish()
	}
	/// One picture of a scene as its camera sees it, for an edit. Also returns what is missing in it.
	pub fn scene(&mut self, s: &edit::SceneShot, samples: Option<u32>, root: Option<PathBuf>, on: &(dyn Fn(Event) + Sync), stop: &AtomicBool) -> Result<(edit::Frame, Vec<String>)> {
		let mut doc = s.doc.clone();
		doc.scene = s.scene;
		let sc = doc.active_scene_mut();
		if s.camera != Id::NONE {
			sc.camera = s.camera;
			sc.markers.clear();
		}
		let r = &mut sc.render;
		(r.use_sequencer, r.transparent, r.use_region) = (false, s.transparent, false);
		let mut samples = samples;
		if s.quick {
			if r.engine == Engine::PathTracer {
				r.engine = Engine::Realtime;
			}
			(samples, r.denoise, r.motion_blur) = (Some(8), true, false);
		}
		let got = Mutex::new(None);
		let rq = Request { doc, frames: vec![s.time.floor() as i32], size: Some(s.size), samples, output: Output::Nowhere, keep: true, share: false, root, time: Some(s.time) };
		self.shoot(&rq, &|e| match e {
			Event::Frame(d) => *got.lock() = Some((d.width, d.height, d.rgb.clone(), d.alpha.clone(), d.problems.clone())),
			e => on(e),
		}, stop)?;
		let (width, height, rgb, alpha, problems) = got.into_inner().context("the scene gave no picture")?;
		let rgb = rgb.context("the scene gave no picture")?;
		let rgba = match alpha {
			// colours stand beside their cover, not multiplied by it
			Some(a) => rgb.as_chunks::<3>().0.iter().zip(&a).flat_map(|(c, a)| {
				let k = if *a > 1e-4 { 1.0 / a.min(1.0) } else { 0.0 };
				let c = c.map(|v| (v as f32 * k + 0.5).min(255.0) as u8);
				[c[0], c[1], c[2], (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8]
			}).collect(),
			None => rgb.as_chunks::<3>().0.iter().flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
		};
		Ok((edit::Frame { width, height, rgba }, problems))
	}
}
fn linear(v: f32) -> f32 {
	if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}
/// Give a film the sound of its frames. Returns what could not be played.
fn voice(e: &dyn edit::Editor, r: &mut Request) -> Vec<String> {
	const RATE: u32 = 48000;
	let Output::Film(_, o) = &mut r.output else { return vec![] };
	let (Some(from), Some(to)) = (r.frames.first(), r.frames.last()) else { return vec![] };
	let step = r.frames.get(1).map_or(1, |b| b - from);
	if o.sound.is_some() || !e.heard(&r.doc) || step < 1 || r.frames.windows(2).any(|w| w[1] - w[0] != step) {
		return vec![];
	}
	let (v, problems) = e.sound(&r.doc, *from as f64..(to + step) as f64, RATE, r.root.as_deref());
	let v = v.into_iter().map(|v| v.clamp(-1.0, 1.0)).collect();
	Arc::make_mut(o).sound = Some((RATE, 2, v));
	problems
}
/// Whether the path tracer makes the final picture. Cards without ray tracing hardware show the viewport for the realtime engine.
fn traced(doc: &Document, gpu: &Gpu) -> bool {
	match doc.active_scene().render.engine {
		Engine::PathTracer => true,
		Engine::Realtime => gpu.ray,
		Engine::Solid => false,
	}
}
/// Problems of a scene with the names of the objects.
pub fn troubles(s: &EvalScene) -> Vec<String> {
	s.errors.iter().map(|(o, e)| format!("{}: {e}", s.doc.objects.get(*o).map_or("?", |o| o.name.as_str()))).collect()
}
/// A frame of the workbench engine: the viewport without its aids.
fn quick(d: &mut Renderer, ev: &Evaluator, r: &Request, frame: i32) -> Result<job::Done> {
	let t0 = Instant::now();
	let time = r.time.unwrap_or(frame as f64);
	let j = Job::of(&r.doc, time);
	let size = r.size.unwrap_or((j.width, j.height));
	let s = ev.scene(&r.doc, &Options { time, render: true, aspect: size.0 as f32 / size.1 as f32, camera: Id::NONE });
	let lens = s.camera.context("the scene has no camera")?;
	let look = Look { grid: 0.0, outline: false, ao: 1.0, ..Default::default() };
	let mut v = d.view(size);
	d.draw_all(&mut v, &Input { scene: &s, stamp: 1, lens, size, look: &look, overlay: &Overlay::default(), edit: None, film: None, hidden: &FxHashSet::default(), behind: None })?;
	let mut rgb: Vec<u8> = d.image(&v)?.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
	let clear = r.keep && s.doc.active_scene().render.transparent;
	let mut alpha = None;
	if clear || ink::wanted(&s.doc, true) {
		let q = d.probe(&v, 0, 0, size.0, size.1, 0)?;
		if clear {
			let a: Vec<f32> = q.ids.iter().map(|i| (*i != 0) as u32 as f32).collect();
			rgb.as_chunks_mut::<3>().0.iter_mut().zip(&a).filter(|x| *x.1 == 0.0).for_each(|x| *x.0 = [0; 3]);
			alpha = Some(a);
		}
		let far: Vec<f32> = q.ids.iter().zip(&q.points).map(|(i, p)| if *i == 0 { f32::INFINITY } else { (*p - lens.position()).dot(lens.forward()) }).collect();
		draw_on(&mut rgb, size, Ink { doc: s.doc.clone(), lens, time, size: (size.0 as usize, size.1 as usize), at: (0, 0), screen: false, render: true }, Some(&far));
	}
	let path = match &r.output {
		Output::Files(name, f) => {
			let p = name(frame);
			save_rgb(&p, size.0 as usize, size.1 as usize, &rgb, *f)?;
			Some(p)
		}
		_ => None,
	};
	Ok(job::Done { frame, times: Default::default(), path, width: size.0 as usize, height: size.1 as usize, rgb: Some(Arc::new(rgb)), alpha, seconds: t0.elapsed().as_secs_f64(), problems: troubles(&s) })
}
pub fn save_rgb(p: &Path, w: usize, h: usize, rgb: &[u8], f: FileFormat) -> Result<()> {
	if f == FileFormat::Png {
		return picture::png(p, w, h, png::ColorType::Rgb, png::BitDepth::Eight, rgb);
	}
	picture::whole(p, |p| Ok(image::save_buffer(p, rgb, w as u32, h as u32, image::ExtendedColorType::Rgb8)?))
}
/// Drawings on a finished picture of 8 bits.
fn draw_on(rgb: &mut Vec<u8>, size: (u32, u32), ink: Ink, depth: Option<&[f32]>) {
	let mut v: Vec<f32> = rgb.iter().map(|b| *b as f32 / 255.0).collect();
	ink.on_screen(size.0 as usize, size.1 as usize, depth, &mut v, None);
	*rgb = v.into_iter().map(|v| (v * 255.0 + 0.5) as u8).collect();
}
pub(crate) fn format_of(p: &str, or: FileFormat) -> FileFormat {
	match p.rsplit('.').next().map(|e| e.to_lowercase()).as_deref() {
		Some("png") => if or == FileFormat::Png16 { or } else { FileFormat::Png },
		Some("jpg" | "jpeg") => FileFormat::Jpeg,
		Some("webp") => FileFormat::Webp,
		Some("mp4") => FileFormat::Mp4,
		Some("exr") => if or == FileFormat::ExrMultilayer { or } else { FileFormat::Exr },
		_ => or,
	}
}

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Still {
	/// File to write; the ending picks the format (png, jpg, webp, exr). Empty: a file in the temp folder.
	path: String,
	/// Default: the present frame
	frame: Option<f64>,
	/// Default: the size in scene/render
	width: Option<u32>,
	height: Option<u32>,
	/// Samples per pixel. Default: scene/render/samples
	samples: Option<u32>,
	/// Camera object. Default: the scene camera
	camera: String,
	denoise: Option<bool>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Frames {
	/// `1-250`, `1,5,9` or `1-250:2`. Empty: the range of the scene.
	frames: String,
	/// Folder or file pattern, `//render/shot_####`. Empty: scene/render/output
	output: String,
	width: Option<u32>,
	height: Option<u32>,
	samples: Option<u32>,
	/// Wait until everything is rendered
	wait: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct JobArg {
	/// Number of the job. Default: the latest
	job: Option<u32>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct Shot {
	/// front, back, left, right, top, bottom, iso, camera, or empty for a three-quarter view
	pub view: String,
	/// Degrees round the scene, 0 = from the front (-Y), counter-clockwise
	pub azimuth: Option<f32>,
	/// Degrees above the horizon
	pub elevation: Option<f32>,
	/// Frame these objects. Empty: everything
	pub objects: Vec<String>,
	/// Look at this point instead
	pub target: Option<[f32; 3]>,
	/// Distance to the target; default: everything fits
	pub distance: Option<f32>,
	pub ortho: bool,
	pub width: Option<u32>,
	pub height: Option<u32>,
	/// solid, wire, xray, material, rendered
	pub shading: String,
	/// Samples for `rendered` (32)
	pub samples: Option<u32>,
	pub frame: Option<f64>,
	/// Grid, lights, cameras, outlines
	pub overlays: Option<bool>,
	/// File to write (png). Empty: a file in the temp folder.
	pub path: String,
}

/// A picture there is no memory for is refused: the program would go down with everything in it.
fn fits(r: &Request) -> Result<()> {
	let set = &r.doc.active_scene().render;
	let mut j = Job::of(&r.doc, 0.0);
	(j.width, j.height) = r.size.unwrap_or((j.width, j.height));
	j.cut(set);
	let [_, _, w, h] = if set.crop_to_region { j.region() } else { [0, 0, j.width, j.height] };
	// (16384 x 9216 pixels took 86 bytes each)
	let need = (w as usize).saturating_mul(h as usize).saturating_mul(64);
	let mut v = Vec::<u8>::new();
	if need > 1 << 32 && std::hint::black_box(&mut v).try_reserve_exact(need).is_err() {
		bail!("a picture of {w} x {h} pixels takes about {} GB of memory, more than there is", need >> 30);
	}
	Ok(())
}
fn temp(name: &str, ext: &str) -> PathBuf {
	std::env::temp_dir().join("rust3d").join(format!("{name}-{}.{ext}", std::process::id()))
}
/// Frame list as typed by people.
pub fn frames(s: &str) -> Result<Vec<i32>> {
	let mut out = Vec::new();
	for p in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
		let (range, step) = p.split_once(':').map_or((p, 1), |(a, b)| (a, b.parse().unwrap_or(1)));
		// a minus in front belongs to the number
		let cut = range.char_indices().skip(1).find(|c| c.1 == '-').map(|c| c.0);
		let n = |s: &str| s.trim().parse::<i32>().with_context(|| format!("frames '{p}'"));
		match cut {
			Some(i) => out.extend((n(&range[..i])?..=n(&range[i + 1..])?).step_by(step.max(1))),
			None => out.push(n(range)?),
		}
	}
	Ok(out)
}

/// The free view a picture is taken from.
fn stand(s: &Session, scene: &EvalScene, a: &Shot, aspect: f32) -> Result<Lens> {
	if a.view == "camera" {
		return scene.camera.context("the scene has no camera");
	}
	let mut o = Orbit { ortho: a.ortho, ..Default::default() };
	if !a.view.is_empty() && !o.preset(&a.view) {
		bail!("view '{}': front, back, left, right, top, bottom, iso or camera", a.view);
	}
	if a.azimuth.is_some() || a.elevation.is_some() {
		o.look(a.azimuth.unwrap_or(-37.0).to_radians(), a.elevation.unwrap_or(27.0).to_radians());
	}
	let ids: Vec<Id<Object>> = a.objects.iter().map(|n| s.object(n)).collect::<Result<_>>()?;
	let pick = |i: Id<Object>| ids.contains(&i);
	let b = view::nav::bounds(scene, if ids.is_empty() { None } else { Some(&pick) }).unwrap_or((Vec3::splat(-1.0), Vec3::splat(1.0)));
	o.frame(b, aspect);
	if let Some(t) = a.target {
		o.center = t.into();
	}
	if let Some(d) = a.distance {
		o.distance = d.max(1e-5);
	}
	Ok(o.lens())
}

/// Take a picture of the scene from anywhere; returns the pixels.
pub fn shoot(s: &mut Session, a: &Shot) -> Result<Picture> {
	// a window shares its evaluator and does not wait for simulations; a picture does
	let eval = s.ext::<Studio>().eval.clone();
	let patience = eval.patience.swap(0, Ordering::Relaxed);
	let p = take(s, a);
	eval.patience.store(patience, Ordering::Relaxed);
	p
}
fn take(s: &mut Session, a: &Shot) -> Result<Picture> {
	let time = a.frame.unwrap_or(s.doc.active_scene().frame);
	let (w, h) = (a.width.unwrap_or(960).clamp(16, 8192), a.height.unwrap_or(540).clamp(16, 8192));
	let aspect = w as f32 / h as f32;
	let doc = rooted(s);
	let st = s.ext::<Studio>();
	let (gpu, eval) = (st.gpu()?, st.eval.clone());
	let scene = eval.scene(&doc, &Options { time, render: false, aspect, camera: Id::NONE });
	let lens = stand(s, &scene, a, aspect)?;
	// what is pinned to the screen belongs to the view of the camera
	let ink = (a.view == "camera" && ink::wanted(&scene.doc, false)).then(|| Ink { doc: scene.doc.clone(), lens, time, size: (w as usize, h as usize), at: (0, 0), screen: true, render: false });
	let st = s.ext::<Studio>();
	if a.shading == "rendered" {
		let r = &doc.active_scene().render;
		let j = Job { width: w, height: h, samples: a.samples.unwrap_or(32), lens: Some(lens), ..Job::of(&doc, time) };
		let denoise = r.denoise;
		let mut p = developed(st.tracer()?, &gpu, &doc, j, denoise)?;
		if let Some(i) = ink {
			draw_on(Arc::make_mut(&mut p.rgb), (w, h), i, None);
		}
		return Ok(p);
	}
	let on = a.overlays.unwrap_or(true);
	let dist = (lens.position() - view::nav::bounds(&scene, None).map_or(Vec3::ZERO, |b| (b.0 + b.1) * 0.5)).length().max(1e-4);
	let mut look = Look { grid: if on { grid_size(lens.tan * if lens.kind == CameraKind::Orthographic { 1.0 } else { dist }) } else { 0.0 }, outline: on, ..Default::default() };
	match a.shading.as_str() {
		"" | "solid" | "material" => {}
		"wire" => look.wireframe = true,
		"xray" => look.xray = 0.5,
		x => bail!("shading '{x}': solid, wire, xray, material or rendered"),
	}
	if lens.kind == CameraKind::Orthographic {
		let f = lens.forward().abs();
		look.plane = if f.y > 0.999 { 1 } else if f.x > 0.999 { 2 } else { 0 };
	}
	let hidden = FxHashSet::default();
	let mut o = Overlay::default();
	if on {
		let c = |v: Vec3| view::rgba((v.x * 255.0) as u8, (v.y * 255.0) as u8, (v.z * 255.0) as u8, 255);
		let through = if a.view == "camera" { r3d_eval::camera_at(&doc, time) } else { Id::NONE };
		view::marks::draw(&Marks { scene: &scene, view: lens.matrix, hidden: &hidden, through, select: c(look.select), active: c(look.active), unit: lens.tan * if lens.kind == CameraKind::Orthographic { 0.2 } else { dist * 0.2 }, origins: true, parents: false, cursor: false }, &mut o);
	}
	if st.draw.is_none() {
		let d = Renderer::new(gpu)?;
		let v = d.view((w, h));
		st.draw = Some((d, v));
	}
	let (d, v) = st.draw.as_mut().unwrap();
	st.next += 1;
	let behind = (a.view == "camera").then(|| view::Behind::of(&scene.doc, r3d_eval::camera_at(&doc, time), [0.0, 0.0, 1.0, 1.0])).flatten();
	d.draw_all(v, &Input { scene: &scene, stamp: st.next as u64, lens, size: (w, h), look: &look, overlay: &o, edit: None, film: None, hidden: &hidden, behind })?;
	let mut rgb = d.image(v)?.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
	if let Some(i) = ink {
		draw_on(&mut rgb, (w, h), i, None);
	}
	Ok(Picture { width: w as usize, height: h as usize, rgb: Arc::new(rgb) })
}
/// Trace a picture and develop it as the scene says.
pub(crate) fn developed(t: &mut Tracer, gpu: &Gpu, doc: &Document, j: Job, denoise: bool) -> Result<Picture> {
	let time = j.frame;
	let mut ses = t.start(doc, j)?;
	t.run(&mut ses, &|| false)?;
	let l = t.read(&ses)?.wait(gpu)?;
	let c = match denoise.then(|| crate::denoise::lend(false)?.run(l.width, l.height, &l.color, &l.albedo, &l.normal)) {
		Some(Ok(c)) => c,
		Some(Err(e)) => {
			log::warn!("the noise is left in: {e:#}");
			l.color
		}
		None => l.color,
	};
	let rgb = film::develop(&c, l.width, l.height, &ses.scene.doc.active_scene().grade, time as i64).bytes();
	Ok(Picture { width: l.width, height: l.height, rgb: Arc::new(rgb) })
}
/// Grid cells that suit a view `half` units wide to one side: a power of ten.
pub fn grid_size(half: f32) -> f32 {
	10f32.powf((half.max(1e-6) / 9.0).log10().round())
}

/// The document with its table of colours by its full path.
fn rooted(s: &Session) -> Document {
	let mut d = s.doc.clone();
	let g = &d.active_scene().grade;
	if g.lut.starts_with("//") {
		let p = s.abs_path(&g.lut).to_string_lossy().into_owned();
		d.active_scene_mut().grade.lut = p;
	}
	d
}
fn home(s: &Session) -> Option<PathBuf> {
	s.path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf)
}
/// A request from the settings of the scene.
pub fn request(s: &Session, list: Vec<i32>, output: &str) -> Request {
	let r = &s.doc.active_scene().render;
	let pattern = s.abs_path(if output.is_empty() { &r.output } else { output }).to_string_lossy().into_owned();
	let folder = output.is_empty() && r.output.ends_with('/') || output.ends_with('/');
	let pattern = if folder && !pattern.ends_with(['/', '\\']) { pattern + "/" } else { pattern };
	let f = format_of(&pattern, r.format);
	let ext = picture::extension(f);
	if f == FileFormat::Mp4 {
		let sc = s.doc.active_scene();
		let mut p = pattern.replace('#', "");
		if p.ends_with(['/', '\\']) {
			p += &sc.name;
		}
		if !p.to_lowercase().ends_with(".mp4") {
			p = p.trim_end_matches(['_', '-', '.']).to_string() + ".mp4";
		}
		let o = job::FilmOptions { fps: sc.fps / sc.frame_step.max(1) as f64, quality: r.video_quality.clamp(1, 100) as u32, hevc: false, sound: None };
		return Request { doc: rooted(s), frames: list, size: None, samples: None, output: Output::Film(p.into(), Arc::new(o)), keep: false, share: r.share, root: home(s), time: None };
	}
	// one picture may be called just so
	let one = list.len() == 1 && !pattern.contains('#') && job::has_ending(&pattern, ext);
	let name = move |i: i32| if one { PathBuf::from(&pattern) } else { job::frame_name(&pattern, i, ext) };
	let list = if r.skip_existing && !r.share { list.into_iter().filter(|i| !name(*i).exists()).collect() } else { list };
	Request { doc: rooted(s), frames: list, size: None, samples: None, output: Output::Files(Arc::new(name), f), keep: false, share: r.share, root: home(s), time: None }
}
fn find(s: &mut Session, a: &JobArg) -> Result<Arc<RenderJob>> {
	let st = s.ext::<Studio>();
	match a.job {
		Some(i) => st.jobs.iter().find(|j| j.id == i).cloned().with_context(|| format!("no render job {i}")),
		None => st.jobs.last().cloned().context("nothing has been rendered yet"),
	}
}

pub fn register(r: &mut Registry) {
	crate::portrait::register(r);
	r.add::<Still, _, _>("render.still", "Render Image", "Render one frame and wait for it: the scene as its camera sees it, or its edit when there are strips and scene/render/use_sequencer is on. Returns the file, its size and the time it took.", |s, a| {
		let t0 = Instant::now();
		let f = a.frame.unwrap_or(s.doc.active_scene().frame);
		let mut doc = rooted(s);
		if !a.camera.is_empty() {
			let c = s.object(&a.camera)?;
			let sc = doc.active_scene_mut();
			sc.camera = c;
			sc.markers.clear();
			// whoever names a camera wants its picture, not the edit
			sc.render.use_sequencer = false;
		}
		if let Some(d) = a.denoise {
			doc.active_scene_mut().render.denoise = d;
		}
		let j = Job::of(&doc, f);
		let size = (a.width.unwrap_or(j.width), a.height.unwrap_or(j.height));
		let path = if a.path.is_empty() { temp("render", "png") } else { s.abs_path(&a.path) };
		let fmt = format_of(&path.to_string_lossy(), doc.active_scene().render.format);
		let out = path.clone();
		let rq = Request { doc, frames: vec![f.round() as i32], size: Some(size), samples: a.samples, output: Output::Files(Arc::new(move |_| out.clone()), fmt), keep: false, share: false, root: home(s), time: Some(f) };
		let problems = Mutex::new(Vec::new());
		let on = |e: Event| if let Event::Frame(d) = e { note(&mut problems.lock(), &d.problems) };
		s.ext::<Studio>().run(rq, &on, &AtomicBool::new(false))?;
		s.event("render_done");
		Ok(json!({ "path": path.display().to_string(), "width": size.0, "height": size.1, "seconds": t0.elapsed().as_secs_f64(), "problems": problems.into_inner() }))
	})
	.no_undo()
	.keys(&["F12"])
	.menu("Render");
	r.add::<Frames, _, _>("render.animation", "Render Animation", "Render frames to files or to a film with sound in the background: the scene, or its edit when there are strips and scene/render/use_sequencer is on. Returns a job; ask render.status how far it is.", |s, a| {
		let sc = s.doc.active_scene();
		let list = if a.frames.is_empty() {
			let (b, e) = if sc.use_preview_range { (sc.preview_start, sc.preview_end) } else { (sc.frame_start, sc.frame_end) };
			(b..=e).step_by(sc.frame_step.max(1) as usize).collect()
		} else {
			frames(&a.frames)?
		};
		let mut rq = request(s, list, &a.output);
		let j = Job::of(&s.doc, 0.0);
		rq.size = Some((a.width.unwrap_or(j.width), a.height.unwrap_or(j.height)));
		rq.samples = a.samples;
		let doc = s.doc.clone();
		let job = s.ext::<Studio>().start(doc, rq, "Animation")?;
		if a.wait {
			while !job.progress.lock().finished {
				std::thread::sleep(std::time::Duration::from_millis(20));
			}
			if let Some(e) = &job.progress.lock().error {
				bail!("{e}");
			}
		}
		Ok(job.status())
	})
	.no_undo()
	.keys(&["Ctrl+F12"])
	.menu("Render");
	r.add::<JobArg, _, _>("render.status", "Render Status", "How far a render job is, and where its last file went.", |s, a| Ok(find(s, &a)?.status())).no_undo();
	r.add::<JobArg, _, _>("render.stop", "Stop Rendering", "Stop a render job after the present samples. Finished frames stay.", |s, a| {
		find(s, &a)?.stop();
		Ok(())
	})
	.no_undo()
	.menu("Render");
	r.add::<Shot, _, _>("view.picture", "Take a Picture", "Look at the scene from anywhere, quickly: solid, wire, or path traced. The picture is written to a file.", |s, a| {
		let p = shoot(s, &a)?;
		let path = if a.path.is_empty() { temp("view", "png") } else { s.abs_path(&a.path) };
		save_rgb(&path, p.width, p.height, &p.rgb, format_of(&path.to_string_lossy(), FileFormat::Png))?;
		Ok(json!({ "path": path.display().to_string(), "width": p.width, "height": p.height }))
	})
	.no_undo();
	r.add::<NoParams, _, _>("render.devices", "Graphics Card", "Name and abilities of the graphics card in use, and the names of all. The environment variable R3D_GPU picks another by its number or name.", |s, _| {
		let g = s.ext::<Studio>().gpu()?;
		let all: Vec<String> = Gpu::cards().into_iter().map(|c| c.name).collect();
		Ok(json!({ "all": all, "name": g.info.name, "backend": format!("{:?}", g.info.backend), "driver": g.info.driver_info, "ray_tracing": g.ray, "bindless": g.bindless }))
	})
	.no_undo();
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_picture_without_room_is_refused() {
		let of = |size| Request { doc: Document::new(), frames: vec![1], size: Some(size), samples: None, output: Output::Nowhere, keep: true, share: false, root: None, time: None };
		assert!(fits(&of((u32::MAX, u32::MAX))).unwrap_err().to_string().contains("memory"));
		fits(&of((1920, 1080))).unwrap();
	}
}
