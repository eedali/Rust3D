//! Renders frames one after another with every stage overlapped: while the card traces a frame, the one before it is
//! denoised and the ones before that are developed and written.
use crate::denoise::{self, Lent};
use crate::finisher::{self, Finisher, Shot};
use crate::tracer::{Job, Layers, Tracer};
use crate::ink::{self, Ink};
use crate::passes::Wish;
use crate::share::Queue;
use crate::{film, picture};
use anyhow::{Context, Result, anyhow, bail};
use r3d_core::{Document, Engine, FileFormat, Grade, Lens};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use std::time::Instant;

/// Where frames go.
#[derive(Clone)]
pub enum Output {
	/// a file per frame
	Files(Arc<dyn Fn(i32) -> PathBuf + Send + Sync>, FileFormat),
	/// raw layers for another darkroom; the name has no extension
	Raw(Arc<dyn Fn(i32) -> PathBuf + Send + Sync>),
	/// one film of all frames
	Film(PathBuf, Arc<FilmOptions>),
	/// only the callback sees the pictures
	Nowhere,
}
#[derive(Clone, Debug)]
pub struct FilmOptions {
	pub fps: f64,
	pub quality: u32,
	pub hevc: bool,
	/// samples per second, channels, samples side by side
	pub sound: Option<(u32, u32, Vec<f32>)>,
}
/// Collects finished frames into a film when that is what was asked for.
#[derive(Default)]
pub struct Film {
	to: Option<r3d_video::Writer>,
	frames: usize,
	/// numbers of the sound that are in the film already
	heard: usize,
}
impl Film {
	pub fn add(&mut self, out: &Output, d: &mut Done) -> Result<()> {
		let Output::Film(p, o) = out else { return Ok(()) };
		let rgb = d.rgb.clone().context("no picture")?;
		if self.to.is_none() {
			let opts = r3d_video::Options { codec: if o.hevc { r3d_video::Codec::Hevc } else { r3d_video::Codec::H264 }, quality: o.quality, hardware: true, sound: o.sound.as_ref().map(|s| (s.0, s.1)) };
			self.to = Some(r3d_video::Writer::create(p, d.width, d.height, o.fps, &opts)?);
		}
		let w = self.to.as_mut().unwrap();
		w.frame(&rgb)?;
		self.frames += 1;
		// pictures and sound side by side: one that runs ahead would have to wait for the other
		if let Some((rate, n, v)) = &o.sound {
			let to = ((self.frames as f64 / o.fps * *rate as f64).round() as usize * *n as usize).min(v.len());
			if to > self.heard {
				w.sound(&v[self.heard..to])?;
				self.heard = to;
			}
		}
		d.path = Some(p.clone());
		Ok(())
	}
	pub fn finish(self) -> Result<()> {
		self.to.map_or(Ok(()), |w| w.finish())
	}
}
#[derive(Clone)]
pub struct Request {
	pub doc: Document,
	pub frames: Vec<i32>,
	pub size: Option<(u32, u32)>,
	pub samples: Option<u32>,
	pub output: Output,
	/// hand the finished pictures to the callback as well as to files
	pub keep: bool,
	/// others may be at work on the same frames, see [`crate::share`]
	pub share: bool,
	/// the folder that `//` stands for
	pub root: Option<PathBuf>,
	/// the exact moment, for a single picture between two frames
	pub time: Option<f64>,
}
impl Request {
	/// The denoiser opens itself in the background while the scene is prepared.
	pub fn ahead(&self) {
		let wish = &self.doc.active_scene().render;
		if wish.denoise && wish.engine != Engine::Solid && !self.frames.is_empty() && !matches!(self.output, Output::Raw(_)) {
			let mut job = Job::of(&self.doc, 0.0);
			(job.width, job.height) = self.size.unwrap_or((job.width, job.height));
			job.cut(wish);
			let [.., w, h] = job.region();
			// larger ones may be traced in parts
			denoise::ahead(wish.engine == Engine::Realtime, (w as u64 * h as u64 <= 1 << 23).then_some((w, h)));
		}
	}
}
/// What one frame took, in milliseconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct Times {
	/// evaluating and uploading
	pub prepare: f64,
	/// from the first sample to the last, as the card saw it
	pub trace: f64,
	pub denoise: f64,
	/// the compositor
	pub compose: f64,
	pub develop: f64,
	pub write: f64,
}
pub struct Done {
	pub frame: i32,
	pub times: Times,
	pub path: Option<PathBuf>,
	pub width: usize,
	pub height: usize,
	/// the picture as shown, 8 bits per channel
	pub rgb: Option<Arc<Vec<u8>>>,
	/// share of the pixel that is covered, where the picture was asked for with a clear background
	pub alpha: Option<Vec<f32>>,
	/// since the job began
	pub seconds: f64,
	/// what could not be worked out, such as a modifier that failed: the picture lacks it
	pub problems: Vec<String>,
}
pub enum Event<'a> {
	Samples { frame: i32, done: u32, total: u32 },
	Frame(&'a Done),
}
struct Traced {
	frame: i32,
	layers: Layers,
	/// denoised already, tile by tile
	clean: Option<Vec<f32>>,
	grade: Grade,
	denoise: bool,
	transparent: bool,
	quality: i32,
	samples: u32,
	times: Times,
	ink: Option<Ink>,
	graph: Option<Graph>,
	problems: Vec<String>,
}
/// What the compositor needs to know of a frame.
struct Graph {
	by: Arc<dyn Finisher>,
	gpu: Arc<r3d_gpu::Gpu>,
	doc: Document,
	lens: Option<Lens>,
	size: (u32, u32),
	at: (u32, u32),
	root: Option<PathBuf>,
}

/// Name of a frame: `#` marks become digits, otherwise four digits are added.
pub fn frame_name(pattern: &str, frame: i32, ext: &str) -> PathBuf {
	let stem = if has_ending(pattern, ext) { &pattern[..pattern.len() - ext.len() - 1] } else { pattern };
	let stem = match (stem.find('#'), stem.rfind('#')) {
		(Some(a), Some(b)) => format!("{}{frame:0w$}{}", &stem[..a], &stem[b + 1..], w = b - a + 1),
		_ => format!("{stem}{frame:04}"),
	};
	format!("{stem}.{ext}").into()
}
/// `ext` is without the point.
pub fn has_ending(name: &str, ext: &str) -> bool {
	Path::new(name).extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

/// Render everything in `r`. Stops cleanly when `stop` is set.
pub fn render(tracer: &mut Tracer, r: &Request, on: &(dyn Fn(Event) + Sync), stop: &AtomicBool) -> Result<Vec<(i32, Times)>> {
	let begin = Instant::now();
	let fast = r.doc.active_scene().render.engine == Engine::Realtime;
	let doc = &if fast { crate::live::realtime(&r.doc) } else { r.doc.clone() };
	let keep = r.keep || matches!(r.output, Output::Nowhere | Output::Film(..));
	let out = &r.output;
	// what a file can hold decides which extra pictures are made
	let layered = matches!(out, Output::Files(_, FileFormat::ExrMultilayer));
	let ink = ink::wanted(doc, true) && !matches!(out, Output::Raw(_));
	let mut list = if layered { doc.active_scene().render.passes.clone() } else { Vec::new() };
	let graph = finisher::finisher().filter(|_| !matches!(out, Output::Raw(_))).and_then(|f| f.passes(doc).map(|l| (f, l)));
	if let Some((_, l)) = &graph {
		list.extend(l.iter().cloned());
	}
	let graph = graph.map(|g| g.0);
	let passes = Wish::new(&list, ink)?;
	let queue = &Queue::new(r)?;
	r.ahead();
	std::thread::scope(|s| {
		let (to_clean, from_trace) = sync_channel::<Traced>(1);
		let (to_file, from_clean) = sync_channel::<std::thread::ScopedJoinHandle<Result<Done>>>(3);
		// ---- denoise, one frame at a time
		let clean = s.spawn(move || -> Result<()> {
			let mut dn: Option<Lent> = None;
			for mut t in from_trace {
				let t0 = Instant::now();
				let mut clean = t.clean.take();
				if clean.is_none() && t.denoise && !matches!(out, Output::Raw(_)) {
					let d = match &mut dn {
						Some(d) => d,
						None => dn.insert(denoise::lend(fast)?),
					};
					clean = Some(d.run(t.layers.width, t.layers.height, &t.layers.color, &t.layers.albedo, &t.layers.normal)?);
				}
				t.times.denoise = t0.elapsed().as_secs_f64() * 1e3;
				// ---- develop and write, a few side by side
				let h = s.spawn(move || finish(t, clean, out, keep, begin));
				if to_file.send(h).is_err() {
					break;
				}
			}
			Ok(())
		});
		let last = s.spawn(move || -> Result<Vec<(i32, Times)>> {
			let mut v = Vec::new();
			let mut film = Film::default();
			for h in from_clean {
				let mut d = h.join().map_err(|_| anyhow!("writing a frame failed"))??;
				film.add(out, &mut d)?;
				queue.done(d.frame);
				on(Event::Frame(&d));
				v.push((d.frame, d.times));
			}
			film.finish()?;
			Ok(v)
		});
		let gpu = tracer.gpu.clone();
		let work = (|| -> Result<()> {
			// a frame is read back while the next one is already being traced
			let mut waiting: Option<(crate::tracer::PendingLayers, Box<dyn FnOnce(Layers, f64) -> Traced>)> = None;
			let mut mark = Instant::now();
			loop {
				let frame = match queue.next()? {
					Some(f) => f,
					None => {
						// our last frame goes out before we wait for others
						if let Some((p, f)) = waiting.take() {
							let l = p.wait(&gpu)?;
							to_clean.send(f(l, mark.elapsed().as_secs_f64() * 1e3)).map_err(|_| anyhow!("the darkroom stopped"))?;
							mark = Instant::now();
						}
						match queue.wait(stop)? {
							Some(f) => f,
							None => break,
						}
					}
				};
				if stop.load(Ordering::Relaxed) {
					bail!("stopped");
				}
				let t0 = Instant::now();
				let time = r.time.unwrap_or(frame as f64);
				let mut job = Job::of(doc, time);
				if let Some((w, h)) = r.size {
					(job.width, job.height) = (w, h);
				}
				job.samples = r.samples.unwrap_or(job.samples);
				let wish = &doc.active_scene().render;
				job.cut(wish);
				job.passes = passes.clone();
				let whole = job.crop.filter(|_| !wish.crop_to_region).map(|c| (job.width as usize, job.height as usize, c[0] as usize, c[1] as usize));
				let [_, _, rw, rh] = job.region();
				let room = tracer.room(passes.as_ref());
				if rw as u64 * rh as u64 > room {
					// ---- too large for the card: part after part
					if let Some((p, f)) = waiting.take() {
						to_clean.send(f(p.wait(&gpu)?, mark.elapsed().as_secs_f64() * 1e3)).map_err(|_| anyhow!("the darkroom stopped"))?;
					}
					let quiet = wish.denoise && !matches!(out, Output::Raw(_));
					let l = job.tiles(room.min(1 << 24), if quiet { 64 } else { 0 });
					let [ox, oy, ..] = if whole.is_some() { [0; 4] } else { job.region() };
					let (tw, th) = if whole.is_some() { (job.width as usize, job.height as usize) } else { (rw as usize, rh as usize) };
					let count = l.len() as u32;
					let mut all: Option<(Layers, Option<Vec<f32>>)> = None;
					let mut look = None;
					for (k, (trace, part)) in l.into_iter().enumerate() {
						let mut ses = tracer.start(doc, Job { crop: Some(trace), ..job.clone() })?;
						let total = ses.job.samples;
						tracer.run_with(&mut ses, &mut |done| {
							on(Event::Samples { frame, done: (k as u32 * total + done) / count, total });
							!stop.load(Ordering::Relaxed)
						}, &mut || Ok(()))?;
						let l = tracer.read(&ses)?.wait(&gpu)?;
						let part = part.map(|v| v as usize);
						let at = (trace[0] as usize + part[0] - ox as usize, trace[1] as usize + part[1] - oy as usize);
						let (sum, clean) = all.get_or_insert_with(|| (l.room(tw, th), quiet.then(|| vec![0.0; tw * th * 3])));
						if let Some(c) = clean {
							let px = denoise::lend(fast)?.run(l.width, l.height, &l.color, &l.albedo, &l.normal)?;
							crate::tracer::paste(&px, l.width, part, c, tw, at, 3);
						}
						sum.paste(&l, part, at);
						look = Some(ses);
					}
					let (ses, (layers, clean)) = (look.context("an empty picture")?, all.context("an empty picture")?);
					let mut t = traced(frame, time, &ses, &gpu, &graph, ink, r.root.as_ref(), [ox, oy]);
					(t.layers, t.clean) = (layers, clean);
					t.times.trace = t0.elapsed().as_secs_f64() * 1e3;
					mark = Instant::now();
					to_clean.send(t).map_err(|_| anyhow!("the darkroom stopped"))?;
					continue;
				}
				let mut ses = tracer.start(doc, job)?;
				let prepare = t0.elapsed().as_secs_f64() * 1e3;
				let total = ses.job.samples;
				tracer.run_with(&mut ses, &mut |done| {
					on(Event::Samples { frame, done, total });
					!stop.load(Ordering::Relaxed)
				}, &mut || {
					// the first batches of this frame are queued: the last frame must be complete by now
					if let Some((p, f)) = waiting.take() {
						let l = p.wait(&gpu)?;
						let ms = mark.elapsed().as_secs_f64() * 1e3;
						mark = Instant::now();
						to_clean.send(f(l, ms)).map_err(|_| anyhow!("the darkroom stopped"))?;
					}
					Ok(())
				})?;
				let part = ses.job.region();
				let mut t = traced(frame, time, &ses, &gpu, &graph, ink, r.root.as_ref(), if whole.is_some() { [0, 0] } else { [part[0], part[1]] });
				t.times.prepare = prepare;
				waiting = Some((tracer.read(&ses)?, Box::new(move |layers, trace| {
					t.layers = if let Some((w, h, x, y)) = whole { layers.within(w, h, x, y) } else { layers };
					t.times.trace = trace;
					t
				})));
			}
			Ok(())
		})();
		drop(to_clean);
		// the first failure explains the later ones
		let c = clean.join().map_err(|_| anyhow!("denoising failed"))?;
		let l = last.join().map_err(|_| anyhow!("writing failed"))?;
		c?;
		let l = l?;
		work?;
		Ok(l)
	})
}

/// A traced frame with everything the darkroom needs, before its pictures are there. `at`: where its corner lies.
#[allow(clippy::too_many_arguments)]
fn traced(frame: i32, time: f64, ses: &crate::tracer::Session, gpu: &Arc<r3d_gpu::Gpu>, graph: &Option<Arc<dyn Finisher>>, ink: bool, root: Option<&PathBuf>, at: [u32; 2]) -> Traced {
	let doc = &ses.scene.doc;
	let scene = doc.active_scene();
	let rs = &scene.render;
	Traced {
		frame,
		layers: Layers::default(),
		clean: None,
		grade: scene.grade.clone(),
		denoise: rs.denoise,
		transparent: rs.transparent,
		quality: rs.quality,
		samples: ses.job.samples,
		times: Times::default(),
		ink: ses.scene.camera.filter(|_| ink).map(|lens| Ink { doc: doc.clone(), lens, time, size: (ses.job.width as usize, ses.job.height as usize), at: (at[0] as usize, at[1] as usize), screen: false, render: true }),
		graph: graph.clone().map(|by| Graph { by, gpu: gpu.clone(), doc: doc.clone(), lens: ses.scene.camera, size: (ses.job.width, ses.job.height), at: (at[0], at[1]), root: root.cloned() }),
		problems: ses.stage.errors.clone(),
	}
}
fn finish(mut t: Traced, mut clean: Option<Vec<f32>>, out: &Output, keep: bool, begin: Instant) -> Result<Done> {
	let (w, h) = (t.layers.width, t.layers.height);
	if let Some(g) = t.graph.take() {
		let t0 = Instant::now();
		let f = g.by.finish(&Shot { gpu: &g.gpu, doc: &g.doc, frame: t.frame, light: clean.as_deref().unwrap_or(&t.layers.color), layers: &t.layers, size: g.size, at: g.at, lens: g.lens, root: g.root.as_deref(), files: !matches!(out, Output::Nowhere) })?;
		if f.light.is_some() {
			clean = f.light;
		}
		if let Some(a) = f.alpha {
			t.layers.alpha = a;
		}
		t.problems.extend(f.problems);
		t.times.compose = t0.elapsed().as_secs_f64() * 1e3;
	}
	let done = |t: &Traced, path, rgb| Done { frame: t.frame, times: t.times, path, width: w, height: h, rgb, alpha: (keep && t.transparent).then(|| t.layers.alpha.clone()), seconds: begin.elapsed().as_secs_f64(), problems: t.problems.clone() };
	let ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;
	match out {
		Output::Raw(name) => {
			let p = name(t.frame);
			let t0 = Instant::now();
			picture::raw(&p, &t.layers, t.samples, t.frame as i64)?;
			t.times.write = ms(t0);
			Ok(done(&t, Some(p), None))
		}
		Output::Files(name, f @ (FileFormat::Exr | FileFormat::ExrMultilayer)) => {
			let p = name(t.frame);
			let t0 = Instant::now();
			// scene light with the drawings beside it: they are not part of the light
			let drawn = t.ink.as_ref().map(|i| {
				let mut px = vec![glam::Vec4::ZERO; w * h];
				i.over(w, h, t.layers.depth.as_deref(), &mut px);
				px
			});
			picture::exr(&p, &t.layers, clean.as_deref(), drawn.as_deref(), *f == FileFormat::ExrMultilayer)?;
			t.times.write = ms(t0);
			let rgb = keep.then(|| {
				let mut d = film::develop(clean.as_deref().unwrap_or(&t.layers.color), w, h, &t.grade, t.frame as i64);
				if let Some(i) = &t.ink {
					i.on_screen(w, h, t.layers.depth.as_deref(), &mut d.rgb, None);
				}
				Arc::new(d.bytes())
			});
			Ok(done(&t, Some(p), rgb))
		}
		_ => {
			let t0 = Instant::now();
			let mut d = film::develop(clean.as_deref().unwrap_or(&t.layers.color), w, h, &t.grade, t.frame as i64);
			if let Some(i) = &t.ink {
				let Layers { depth, alpha, .. } = &mut t.layers;
				i.on_screen(w, h, depth.as_deref(), &mut d.rgb, t.transparent.then_some(alpha));
			}
			t.times.develop = ms(t0);
			let t0 = Instant::now();
			let mut path = None;
			if let Output::Files(name, f) = out {
				let p = name(t.frame);
				picture::save(&p, &mut d, t.transparent.then_some(&t.layers.alpha), *f, t.quality).with_context(|| format!("frame {}", t.frame))?;
				path = Some(p);
			}
			t.times.write = ms(t0);
			let rgb = keep.then(|| Arc::new(d.bytes()));
			Ok(done(&t, path, rgb))
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn names() {
		assert_eq!(frame_name("out/f_", 7, "png"), PathBuf::from("out/f_0007.png"));
		assert_eq!(frame_name("out/shot_###_x", 12, "exr"), PathBuf::from("out/shot_012_x.exr"));
		assert_eq!(frame_name("out/", 3, "png"), PathBuf::from("out/0003.png"));
		assert_eq!(frame_name("out/a.PNG", 3, "png"), PathBuf::from("out/a0003.png"));
		assert_eq!(frame_name("out/v1.5_##.png", 3, "png"), PathBuf::from("out/v1.5_03.png"));
		assert_eq!(frame_name("out/v1.5", 3, "png"), PathBuf::from("out/v1.50003.png"));
	}
}
