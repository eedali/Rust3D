//! Sound while the timeline plays or is scrubbed. A thread mixes a little ahead into a ring, the sound card empties it,
//! and what the card has played is the clock the pictures follow.
use super::sound::{Mixer, Pair};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use parking_lot::{Condvar, Mutex};
use r3d_core::{Document, FCurve, Id, Scene, Shared, Strip, StripChannel};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

/// Pairs of samples that fit into the ring: more than a second.
const ROOM: usize = 1 << 16;
/// Seconds that are mixed ahead.
const AHEAD: f64 = 0.25;
/// Seconds after which a new place is heard: what the card has already taken cannot be changed.
const SOON: f64 = 0.02;

/// One thread writes, one reads; every sample is a word of its own, so nobody waits for anybody.
struct Ring {
	v: Vec<AtomicU64>,
	/// samples taken and written since the beginning
	taken: AtomicUsize,
	written: AtomicUsize,
}
impl Ring {
	fn new() -> Ring {
		Ring { v: (0..ROOM).map(|_| AtomicU64::new(0)).collect(), taken: AtomicUsize::new(0), written: AtomicUsize::new(0) }
	}
	fn put(&self, at: usize, v: &[Pair]) {
		for (i, p) in v.iter().enumerate() {
			self.v[(at + i) % ROOM].store((p[0].to_bits() as u64) << 32 | p[1].to_bits() as u64, Ordering::Relaxed);
		}
		self.written.store(at + v.len(), Ordering::Release);
	}
	/// As many as there are; the rest stays silent.
	fn take(&self, out: &mut [Pair]) -> usize {
		let at = self.taken.load(Ordering::Relaxed);
		let n = self.written.load(Ordering::Acquire).saturating_sub(at).min(out.len());
		for (i, o) in out[..n].iter_mut().enumerate() {
			let b = self.v[(at + i) % ROOM].load(Ordering::Relaxed);
			*o = [f32::from_bits((b >> 32) as u32), f32::from_bits(b as u32)];
		}
		out[n..].fill([0.0; 2]);
		self.taken.store(at + n, Ordering::Release);
		n
	}
}
/// What the worker is to do next.
enum Job {
	/// play from a frame on, round and round between two frames if given
	Play { mixer: Box<Mixer>, frame: f64, turn: Option<(f64, f64)> },
	/// the edit has changed: go on with this one
	Change(Box<Mixer>),
	/// a short piece
	Bit { mixer: Box<Mixer>, frame: f64 },
	Stop,
}
#[derive(Default)]
struct Inbox {
	job: Option<Job>,
	/// samples per second of the card, 0 = there is none
	rate: u32,
	/// a thread is there
	up: bool,
	/// (sample, frame) from which on everything runs evenly, for the time that is heard
	marks: Vec<(usize, f64)>,
	fps: f64,
	playing: bool,
	tried: Option<Instant>,
}
struct Player {
	ring: Ring,
	inbox: Mutex<Inbox>,
	news: Condvar,
	/// when the card took samples last, how many there were then, how much later they are heard
	clock: Mutex<Option<(Instant, usize, f64)>>,
	peak: [AtomicU32; 2],
}
static PLAYER: LazyLock<Arc<Player>> = LazyLock::new(|| Arc::new(Player { ring: Ring::new(), inbox: Default::default(), news: Condvar::new(), clock: Mutex::new(None), peak: Default::default() }));

/// Mixes: writes ahead of the card.
struct Work {
	mixer: Option<Box<Mixer>>,
	turn: Option<(f64, f64)>,
	/// samples of a short piece that are left
	bit: usize,
}
impl Player {
	fn job(self: &Arc<Self>, j: Job) {
		self.inbox.lock().job = Some(j);
		self.news.notify_all();
	}
	/// Samples per second, after opening the card if need be.
	fn wake(self: &Arc<Self>) -> Option<u32> {
		let mut b = self.inbox.lock();
		if b.up {
			return (b.rate > 0).then_some(b.rate);
		}
		// without a card do not ask every frame
		if b.tried.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
			return None;
		}
		b.tried = Some(Instant::now());
		b.up = true;
		let me = self.clone();
		if std::thread::Builder::new().name("play".into()).spawn(move || me.run()).is_err() {
			b.up = false;
			return None;
		}
		while b.up && b.rate == 0 {
			if self.news.wait_for(&mut b, Duration::from_secs(2)).timed_out() {
				break;
			}
		}
		(b.rate > 0).then_some(b.rate)
	}
	/// Take from the ring as the card does.
	fn give(&self, out: &mut [Pair], late: f64) {
		self.ring.take(out);
		*self.clock.lock() = Some((Instant::now(), self.ring.taken.load(Ordering::Relaxed), late));
		for c in 0..2 {
			let m = out.iter().fold(0.0f32, |m, p| m.max(p[c].abs()));
			let was = f32::from_bits(self.peak[c].load(Ordering::Relaxed));
			self.peak[c].store(m.max(was * 0.9).to_bits(), Ordering::Relaxed);
		}
	}
	fn stream(self: &Arc<Self>, broken: Arc<AtomicUsize>) -> Option<(cpal::Stream, u32)> {
		let d = cpal::default_host().default_output_device()?;
		let c = d.default_output_config().ok()?;
		let (rate, n) = (c.sample_rate(), c.channels() as usize);
		fn open<T: SizedSample + FromSample<f32>>(p: &Arc<Player>, d: &cpal::Device, c: &cpal::StreamConfig, n: usize, broken: Arc<AtomicUsize>) -> Option<cpal::Stream> {
			let p = p.clone();
			let mut t: Vec<Pair> = Vec::new();
			let give = move |out: &mut [T], i: &cpal::OutputCallbackInfo| {
				let s = i.timestamp();
				let late = s.playback.duration_since(&s.callback).map_or(0.0, |d| d.as_secs_f64());
				t.resize(out.len() / n, [0.0; 2]);
				p.give(&mut t, late);
				for (o, v) in out.chunks_mut(n).zip(&t) {
					let v = v.map(|v| v.clamp(-1.0, 1.0));
					if n == 1 {
						o[0] = T::from_sample((v[0] + v[1]) * 0.5);
						continue;
					}
					o.iter_mut().enumerate().for_each(|(k, o)| *o = T::from_sample(v.get(k).copied().unwrap_or(0.0)));
				}
			};
			d.build_output_stream(c, give, move |e| { log::warn!("sound: {e}"); broken.store(1, Ordering::Relaxed) }, None).ok()
		}
		let k = c.config();
		use cpal::SampleFormat::*;
		let s = match c.sample_format() {
			F32 => open::<f32>(self, &d, &k, n, broken),
			F64 => open::<f64>(self, &d, &k, n, broken),
			I16 => open::<i16>(self, &d, &k, n, broken),
			I32 => open::<i32>(self, &d, &k, n, broken),
			U16 => open::<u16>(self, &d, &k, n, broken),
			U8 => open::<u8>(self, &d, &k, n, broken),
			_ => None,
		}?;
		s.play().ok()?;
		Some((s, rate))
	}
	fn run(self: Arc<Self>) {
		let broken = Arc::new(AtomicUsize::new(0));
		let s = self.stream(broken.clone());
		let Some((stream, rate)) = s else {
			let mut b = self.inbox.lock();
			(b.up, b.rate) = (false, 0);
			self.news.notify_all();
			return;
		};
		self.inbox.lock().rate = rate;
		self.news.notify_all();
		let mut w = Work { mixer: None, turn: None, bit: 0 };
		let mut idle = Instant::now();
		loop {
			let mut b = self.inbox.lock();
			let busy = w.mixer.is_some();
			if b.job.is_none() {
				self.news.wait_for(&mut b, Duration::from_millis(if busy { 15 } else { 200 }));
			}
			let job = b.job.take();
			drop(b);
			if let Some(j) = job {
				self.begin(&mut w, j, rate);
				idle = Instant::now();
			}
			self.ahead(&mut w, rate);
			// let go of the card when nobody needs it, so that the computer can sleep
			if w.mixer.is_some() {
				idle = Instant::now();
			}
			if idle.elapsed() > Duration::from_secs(20) || broken.load(Ordering::Relaxed) != 0 {
				let mut b = self.inbox.lock();
				if b.job.is_some() && broken.load(Ordering::Relaxed) == 0 {
					continue;
				}
				(b.up, b.rate, b.playing) = (false, 0, false);
				b.tried = None;
				b.marks.clear();
				*self.clock.lock() = None;
				break;
			}
		}
		drop(stream);
	}
	/// Where new sound begins: behind what the card has taken or is about to.
	fn soon(&self, rate: u32) -> usize {
		(self.ring.taken.load(Ordering::Acquire) + (SOON * rate as f64) as usize).min(self.ring.written.load(Ordering::Relaxed)).max(self.ring.taken.load(Ordering::Acquire))
	}
	fn frame_at(marks: &[(usize, f64)], sample: f64, fps: f64, rate: u32) -> Option<f64> {
		let m = marks.iter().rev().find(|m| m.0 as f64 <= sample).or(marks.first())?;
		Some(m.1 + (sample - m.0 as f64).max(0.0) * fps / rate as f64)
	}
	fn begin(&self, w: &mut Work, j: Job, rate: u32) {
		let at = self.soon(rate);
		match j {
			Job::Play { mut mixer, frame, turn } => {
				mixer.wait = false;
				mixer.seek(frame);
				let mut b = self.inbox.lock();
				(b.marks, b.fps, b.playing) = (vec![(at, frame)], mixer.fps(), true);
				drop(b);
				self.ring.written.store(at, Ordering::Release);
				*w = Work { mixer: Some(mixer), turn, bit: 0 };
				self.soften(w, at, rate);
			}
			Job::Change(mut m) => {
				if w.mixer.is_none() || w.bit > 0 {
					return;
				}
				m.wait = false;
				let mut b = self.inbox.lock();
				if let Some(f) = Self::frame_at(&b.marks, at as f64, b.fps, rate) {
					m.seek(f);
					b.fps = m.fps();
					b.marks.retain(|m| m.0 <= at);
					b.marks.push((at, f));
				}
				drop(b);
				self.ring.written.store(at, Ordering::Release);
				w.mixer = Some(m);
			}
			Job::Bit { mut mixer, frame } => {
				mixer.wait = false;
				mixer.seek(frame);
				self.ring.written.store(at, Ordering::Release);
				self.inbox.lock().playing = false;
				let n = (rate as f64 / mixer.fps().max(1.0) * 1.5).max(rate as f64 * 0.06) as usize;
				let mut v = vec![[0.0; 2]; n];
				mixer.fill(&mut v);
				let edge = (rate as usize / 200).min(n / 2);
				for i in 0..edge {
					let k = i as f32 / edge as f32;
					v[i] = v[i].map(|x| x * k);
					v[n - 1 - i] = v[n - 1 - i].map(|x| x * k);
				}
				self.ring.put(at, &v);
				*w = Work { mixer: None, turn: None, bit: 0 };
			}
			Job::Stop => {
				// fade what is on its way
				let n = rate as usize / 200;
				let to = self.ring.written.load(Ordering::Relaxed).min(at + n);
				let v: Vec<Pair> = (at..to)
					.map(|i| {
						let b = self.ring.v[i % ROOM].load(Ordering::Relaxed);
						let k = (to - i) as f32 / n as f32;
						[f32::from_bits((b >> 32) as u32) * k, f32::from_bits(b as u32) * k]
					})
					.collect();
				self.ring.put(at, &v);
				let mut b = self.inbox.lock();
				b.playing = false;
				b.marks.clear();
				*w = Work { mixer: None, turn: None, bit: 0 };
			}
		}
	}
	/// Begin without a click.
	fn soften(&self, w: &mut Work, at: usize, rate: u32) {
		let Some(m) = &mut w.mixer else { return };
		let n = rate as usize / 200;
		let mut v = vec![[0.0; 2]; n];
		m.fill(&mut v);
		v.iter_mut().enumerate().for_each(|(i, p)| *p = p.map(|x| x * i as f32 / n as f32));
		self.ring.put(at, &v);
	}
	fn ahead(&self, w: &mut Work, rate: u32) {
		let Some(m) = &mut w.mixer else { return };
		let want = self.ring.taken.load(Ordering::Acquire) + (AHEAD * rate as f64) as usize;
		let mut at = self.ring.written.load(Ordering::Relaxed).max(self.ring.taken.load(Ordering::Acquire));
		let mut v = [[0.0; 2]; 512];
		while at < want {
			let mut n = v.len();
			if let Some((a, z)) = w.turn {
				let left = ((z - m.frame()) * rate as f64 / m.fps()).round();
				if left < 1.0 {
					m.seek(a);
					self.inbox.lock().marks.push((at, a));
					continue;
				}
				n = n.min(left as usize);
			}
			m.fill(&mut v[..n]);
			self.ring.put(at, &v[..n]);
			at += n;
		}
		let mut b = self.inbox.lock();
		let done = self.ring.taken.load(Ordering::Relaxed);
		// keep the one that is being heard
		while b.marks.len() > 1 && b.marks[1].0 + rate as usize / 2 < done {
			b.marks.remove(0);
		}
	}
	fn position(&self) -> Option<f64> {
		let b = self.inbox.lock();
		if !b.playing || b.rate == 0 {
			return None;
		}
		let c = *self.clock.lock();
		let (t, taken, late) = c?;
		// the card takes pieces: between them the clock of the computer goes on, but not beyond what there is
		let gone = t.elapsed().as_secs_f64().min(0.1);
		let heard = taken as f64 + (gone - late.min(0.5)) * b.rate as f64;
		Self::frame_at(&b.marks, heard.min(self.ring.written.load(Ordering::Relaxed) as f64), b.fps, b.rate)
	}
}

/// What sound depends on; the same strips and curves sound the same.
#[derive(Clone)]
struct Heard {
	scene: Id<Scene>,
	strips: Shared<Strip>,
	channels: Vec<StripChannel>,
	volume: f32,
	curves: Vec<(String, Shared<r3d_core::Keyframe>)>,
	fps: f64,
	scenes: u64,
	speakers: u64,
}
fn state(doc: &Document) -> Heard {
	let s = doc.active_scene();
	let own = |c: &FCurve| c.path == "volume" || c.path.starts_with("strips/");
	let curves = doc.actions.get(s.anim.action).map(|a| a.curves.iter().filter(|c| own(c)).map(|c| (c.path.clone(), c.keys.clone())).collect()).unwrap_or_default();
	let scenes = if s.strips.iter().any(|x| x.kind == "scene") { doc.scenes.stamp() } else { 0 };
	Heard { scene: doc.scene, strips: s.strips.clone(), channels: s.channels.clone(), volume: s.volume, curves, fps: s.fps, scenes, speakers: super::speaker::stamp(doc) }
}
impl PartialEq for Heard {
	fn eq(&self, o: &Heard) -> bool {
		let loud = |s: &Strip| s.kind == "sound" || s.kind == "scene" || s.kind == "meta";
		// animated pictures write new lists all the time: look at sounds only
		let same = self.strips.same(&o.strips) || {
			let (mut a, mut b) = (self.strips.iter().filter(|s| loud(s)), o.strips.iter().filter(|s| loud(s)));
			loop {
				match (a.next(), b.next()) {
					(None, None) => break true,
					(Some(a), Some(b)) if a == b => {}
					_ => break false,
				}
			}
		};
		same && self.scene == o.scene && self.channels == o.channels && self.volume == o.volume && self.fps == o.fps && self.scenes == o.scenes && self.speakers == o.speakers && self.curves.len() == o.curves.len() && self.curves.iter().zip(&o.curves).all(|(a, b)| a.0 == b.0 && a.1.same(&b.1))
	}
}
/// Lets the sound go with the playhead of a window.
#[derive(Default)]
pub struct Follow {
	was: Option<Heard>,
	playing: bool,
	turn: Option<(f64, f64)>,
	/// the frame a short piece was played for
	bit: Option<f64>,
	/// where it should be now
	last: f64,
	looked: Option<Instant>,
}
impl Follow {
	/// Call this once for every picture of the window. `frame` = where the playhead is; `turn` = playing goes round
	/// between these frames; `scrub` = the playhead is being dragged. Returns the frame that is heard, which is where the
	/// playhead should be.
	pub fn update(&mut self, doc: &Document, base: Option<&Path>, frame: f64, playing: bool, turn: Option<(f64, f64)>, scrub: bool) -> Option<f64> {
		let p = &*PLAYER;
		let mixer = |rate: u32| Box::new(Mixer::of_scene(doc, rate, base));
		if !playing {
			if std::mem::take(&mut self.playing) {
				p.job(Job::Stop);
				self.bit = Some(frame);
			}
			if scrub && self.bit != Some(frame) && super::heard(doc) {
				self.bit = Some(frame);
				if let Some(r) = p.wake() {
					p.job(Job::Bit { mixer: mixer(r), frame });
				}
			}
			return None;
		}
		if !super::heard(doc) {
			if std::mem::take(&mut self.playing) {
				p.job(Job::Stop);
			}
			return None;
		}
		let new = || Some(state(doc));
		if !self.playing || self.turn != turn {
			let r = p.wake()?;
			(self.was, self.playing, self.turn, self.last) = (new(), true, turn, frame);
			self.looked = Some(Instant::now());
			p.inbox.lock().marks.clear();
			p.job(Job::Play { mixer: mixer(r), frame, turn });
			return Some(frame);
		}
		let r = p.wake()?;
		// somebody jumped to another place
		if (frame - self.last).abs() > 1e-6 && (frame.floor() - self.last.floor()).abs() > 1.0 {
			self.last = frame;
			p.inbox.lock().marks.clear();
			p.job(Job::Play { mixer: mixer(r), frame, turn });
			return Some(frame);
		}
		if self.looked.is_none_or(|t| t.elapsed() > Duration::from_millis(60)) {
			self.looked = Some(Instant::now());
			let s = new();
			if s != self.was {
				self.was = s;
				p.job(Job::Change(mixer(r)));
			}
		}
		// the job may not have been taken yet: stay where it began
		let f = p.position().unwrap_or(self.last);
		self.last = f;
		Some(f)
	}
}
/// Highest values of the last moments, left and right, for a meter.
pub fn level() -> Pair {
	[0, 1].map(|c| f32::from_bits(PLAYER.peak[c].load(Ordering::Relaxed)))
}
/// Folder of a project file.
pub fn base(p: &Option<PathBuf>) -> Option<PathBuf> {
	p.as_deref().and_then(Path::parent).map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
	use super::*;
	/// The worker without a sound card.
	#[test]
	fn plays_goes_round_and_jumps() {
		let _alone = super::super::sound::ALONE.lock();
		crate::seq::init();
		let dir = std::env::temp_dir().join(format!("r3d-play-{}", std::process::id()));
		std::fs::create_dir_all(&dir).unwrap();
		let f = dir.join("ramp.wav");
		let n = 96000;
		r3d_video::write_wav(&f, 48000, 1, &(0..n).map(|i| i as f32 / n as f32).collect::<Vec<_>>(), 32).unwrap();
		super::super::sound::track(&f).unwrap().finish();
		let mut doc = Document::new();
		doc.active_scene_mut().fps = 24.0;
		let s = Strip { name: "r".into(), kind: "sound".into(), path: f.to_string_lossy().into(), start: 0.0, length: 48.0, ..Default::default() };
		doc.active_scene_mut().strips = vec![s].into();
		let p = Player { ring: Ring::new(), inbox: Default::default(), news: Condvar::new(), clock: Mutex::new(None), peak: Default::default() };
		p.inbox.lock().rate = 48000;
		let mut w = Work { mixer: None, turn: None, bit: 0 };
		let new = || Box::new(Mixer::new(&doc, doc.scene, 48000, None));
		// from frame 10 to 16 and round
		p.begin(&mut w, Job::Play { mixer: new(), frame: 10.0, turn: Some((10.0, 16.0)) }, 48000);
		let mut got = Vec::new();
		let mut v = vec![[0.0; 2]; 480];
		for _ in 0..60 {
			p.ahead(&mut w, 48000);
			p.give(&mut v, 0.0);
			got.extend_from_slice(&v);
		}
		for (i, p) in got.iter().enumerate().skip(240) {
			let want = (20000 + i % 12000) as f32 / n as f32;
			assert!((p[0] - want).abs() < 1e-4, "{i}: {} {want}", p[0]);
		}
		// 28800 samples are two turns and 4800 more: frame 12.4
		let f = p.position().unwrap();
		assert!((f - 12.4).abs() < 0.3, "{f}");
		// another place is heard after 20 ms at the latest
		p.begin(&mut w, Job::Play { mixer: new(), frame: 30.0, turn: None }, 48000);
		p.ahead(&mut w, 48000);
		(0..4).for_each(|_| p.give(&mut v, 0.0));
		let want = (60000 + 4 * 480 - 960) as f32 / n as f32;
		assert!((v[479][0] - want).abs() < 1e-3, "{} {want}", v[479][0]);
		// louder from now on, at the same place
		doc.active_scene_mut().volume = 0.5;
		p.begin(&mut w, Job::Change(Box::new(Mixer::new(&doc, doc.scene, 48000, None))), 48000);
		p.ahead(&mut w, 48000);
		(0..4).for_each(|_| p.give(&mut v, 0.0));
		assert!((v[479][0] - (want + 1920.0 / n as f32) * 0.5).abs() < 1e-3);
		p.begin(&mut w, Job::Stop, 48000);
		(0..4).for_each(|_| p.give(&mut v, 0.0));
		assert_eq!(v[479], [0.0; 2]);
		assert_eq!(p.position(), None);
		super::super::sound::close();
		let _ = std::fs::remove_dir_all(dir);
	}
}
