//! Frames that several programs make together: on several graphics cards, or on several computers with one folder.
//!
//! Whoever begins a frame puts a note beside it (`f_0012.png.claim`), and takes it away when the picture is there. The
//! note is written anew every few seconds; one that stays the same for a minute belongs to a program that is gone, and
//! its frame is free again. No clocks are compared, and nobody has to be in charge.
use crate::{Output, Request};
use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use rustc_hash::FxHashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub struct Pace {
	/// between two signs of life
	pub beat: Duration,
	/// after so long without one a program is gone
	pub dead: Duration,
	/// between two looks at what others do
	pub look: Duration,
}
impl Default for Pace {
	fn default() -> Self {
		Pace { beat: Duration::from_secs(5), dead: Duration::from_secs(60), look: Duration::from_millis(500) }
	}
}
type Name = Arc<dyn Fn(i32) -> PathBuf + Send + Sync>;

/// Notes this program has put down.
struct Claims {
	name: Name,
	me: String,
	held: Mutex<FxHashMap<i32, PathBuf>>,
	/// what the notes of others said, and since when
	seen: Mutex<FxHashMap<i32, (String, Instant)>>,
	pace: Pace,
	over: AtomicBool,
	count: AtomicU32,
}
static NEXT: AtomicU32 = AtomicU32::new(0);
impl Claims {
	fn new(name: Name, pace: Pace) -> Arc<Claims> {
		let host = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "computer".into());
		let me = format!("{host} {} {}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
		let c = Arc::new(Claims { name, me, held: Default::default(), seen: Default::default(), pace, over: AtomicBool::new(false), count: AtomicU32::new(0) });
		let w = Arc::downgrade(&c);
		std::thread::spawn(move || {
			let mut last = Instant::now();
			loop {
				std::thread::sleep(pace.beat.min(Duration::from_millis(200)));
				let Some(c) = w.upgrade() else { return };
				if c.over.load(Ordering::Relaxed) {
					return;
				}
				if last.elapsed() >= pace.beat {
					last = Instant::now();
					let n = c.count.fetch_add(1, Ordering::Relaxed);
					for p in c.held.lock().values() {
						let _ = std::fs::write(p, format!("{} {n}", c.me));
					}
				}
			}
		});
		c
	}
	fn note(&self, frame: i32) -> PathBuf {
		let mut p = (self.name)(frame).into_os_string();
		p.push(".claim");
		p.into()
	}
	/// Whether the frame is ours now.
	fn take(&self, frame: i32) -> Result<bool> {
		let p = self.note(frame);
		if self.put(&p)? {
			self.held.lock().insert(frame, p);
			return Ok(true);
		}
		let Ok(text) = std::fs::read_to_string(&p) else { return Ok(false) };
		{
			let mut seen = self.seen.lock();
			let s = seen.entry(frame).or_insert_with(|| (text.clone(), Instant::now()));
			if s.0 != text {
				*s = (text, Instant::now());
				return Ok(false);
			}
			if s.1.elapsed() < self.pace.dead {
				return Ok(false);
			}
		}
		// only one of those who see that it is gone can move the note away
		let away = p.with_extension(format!("claim-{}", self.me.replace(' ', "-")));
		if std::fs::rename(&p, &away).is_err() {
			return Ok(false);
		}
		let same = std::fs::read_to_string(&away).is_ok_and(|t| self.seen.lock().get(&frame).is_some_and(|s| s.0 == t));
		if !same {
			// somebody else was faster and has begun already
			let _ = std::fs::rename(&away, &p);
			return Ok(false);
		}
		let _ = std::fs::remove_file(&away);
		self.seen.lock().remove(&frame);
		let got = self.put(&p)?;
		if got {
			log::warn!("frame {frame} was left behind by another program; it is made again");
			self.held.lock().insert(frame, p);
		}
		Ok(got)
	}
	fn put(&self, p: &Path) -> Result<bool> {
		if let Some(d) = p.parent() {
			std::fs::create_dir_all(d)?;
		}
		match std::fs::OpenOptions::new().write(true).create_new(true).open(p) {
			Ok(mut f) => {
				let _ = write!(f, "{}", self.me);
				Ok(true)
			}
			// Windows says no while a note is being taken away
			Err(e) if matches!(e.kind(), std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::PermissionDenied) && p.parent().is_some_and(|d| d.is_dir()) => Ok(false),
			Err(e) => Err(e).with_context(|| p.display().to_string()),
		}
	}
	fn give(&self, frame: i32) {
		if let Some(p) = self.held.lock().remove(&frame) {
			let _ = std::fs::remove_file(p);
		}
	}
}

/// The frames of a request, one after another.
pub struct Queue {
	left: Mutex<Vec<i32>>,
	claims: Option<Arc<Claims>>,
	/// frames that others made
	others: AtomicU32,
}
impl Queue {
	pub fn new(r: &Request) -> Result<Queue> {
		Self::with(r, Pace::default())
	}
	pub fn with(r: &Request, pace: Pace) -> Result<Queue> {
		let claims = match &r.output {
			Output::Files(name, _) if r.share => Some(Claims::new(name.clone(), pace)),
			Output::Film(..) if r.share => bail!("a film cannot be shared: let the programs make pictures and put them together afterwards"),
			_ => None,
		};
		let mut left = r.frames.clone();
		left.reverse();
		Ok(Queue { left: Mutex::new(left), claims, others: AtomicU32::new(0) })
	}
	/// The next frame to make. None: there is none, or others are making the last ones; see `wait`.
	pub fn next(&self) -> Result<Option<i32>> {
		let mut left = self.left.lock();
		let Some(c) = &self.claims else { return Ok(left.pop()) };
		let mut i = left.len();
		while i > 0 {
			i -= 1;
			let f = left[i];
			let there = || (c.name)(f).exists();
			if there() && !c.note(f).exists() {
				left.remove(i);
				self.others.fetch_add(1, Ordering::Relaxed);
			} else if c.take(f)? {
				left.remove(i);
				// between the two looks somebody may have finished it
				if there() {
					c.give(f);
					self.others.fetch_add(1, Ordering::Relaxed);
					continue;
				}
				return Ok(Some(f));
			}
		}
		Ok(None)
	}
	/// The next frame, or None when all of them are there. Waits for what others make: one of them may be left behind.
	pub fn wait(&self, stop: &AtomicBool) -> Result<Option<i32>> {
		loop {
			if let Some(f) = self.next()? {
				return Ok(Some(f));
			}
			if self.left.lock().is_empty() {
				return Ok(None);
			}
			if stop.load(Ordering::Relaxed) {
				bail!("stopped");
			}
			std::thread::sleep(self.claims.as_ref().map_or(Duration::ZERO, |c| c.pace.look));
		}
	}
	/// The picture of a frame is there.
	pub fn done(&self, frame: i32) {
		if let Some(c) = &self.claims {
			c.give(frame);
		}
	}
	pub fn by_others(&self) -> u32 {
		self.others.load(Ordering::Relaxed)
	}
}
impl Drop for Queue {
	fn drop(&mut self) {
		if let Some(c) = &self.claims {
			c.over.store(true, Ordering::Relaxed);
			c.held.lock().drain().for_each(|(_, p)| {
				let _ = std::fs::remove_file(p);
			});
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use r3d_core::{Document, FileFormat};
	const FAST: Pace = Pace { beat: Duration::from_millis(20), dead: Duration::from_millis(600), look: Duration::from_millis(10) };

	fn request(d: &Path, n: i32) -> Request {
		let d = d.to_path_buf();
		let out = Output::Files(Arc::new(move |i| d.join(format!("f_{i:04}.png"))), FileFormat::Png);
		Request { doc: Document::new(), frames: (0..n).collect(), size: None, samples: None, output: out, keep: false, share: true, root: None, time: None }
	}
	fn folder(n: &str) -> PathBuf {
		let d = std::env::temp_dir().join(format!("r3d-share-{n}-{}", std::process::id()));
		let _ = std::fs::remove_dir_all(&d);
		std::fs::create_dir_all(&d).unwrap();
		d
	}
	/// Several workers make every frame once, and all of them know when the row is complete.
	#[test]
	fn every_frame_is_made_once() {
		let d = folder("once");
		std::fs::write(d.join("f_0003.png"), "old").unwrap();
		let made = Mutex::new(Vec::new());
		std::thread::scope(|s| {
			for k in 0..5 {
				let (d, made) = (&d, &made);
				s.spawn(move || {
					let r = request(d, 40);
					let q = Queue::with(&r, FAST).unwrap();
					let mut mine = 0;
					while let Some(f) = q.wait(&AtomicBool::new(false)).unwrap() {
						std::thread::sleep(Duration::from_millis(2 + (f as u64 * 7 + k) % 5));
						let p = d.join(format!("f_{f:04}.png"));
						assert!(!p.exists(), "{f} is there already");
						std::fs::write(p, "new").unwrap();
						made.lock().push(f);
						q.done(f);
						mine += 1;
					}
					assert_eq!(mine + q.by_others(), 40);
					assert!((0..40).all(|f| d.join(format!("f_{f:04}.png")).exists()));
				});
			}
		});
		let mut l = made.into_inner();
		l.sort();
		assert_eq!(l, (0..40).filter(|f| *f != 3).collect::<Vec<_>>());
		assert_eq!(std::fs::read_dir(&d).unwrap().count(), 40);
		std::fs::remove_dir_all(d).unwrap();
	}
	/// What a program that is gone had begun is made by another; one that is stopped gives its frames back at once.
	#[test]
	fn frames_of_the_dead_are_free() {
		let d = folder("dead");
		std::fs::write(d.join("f_0001.png.claim"), "elsewhere 1 0").unwrap();
		let r = request(&d, 3);
		let stopped = Queue::with(&r, FAST).unwrap();
		assert_eq!(stopped.next().unwrap(), Some(0));
		let q = Queue::with(&r, FAST).unwrap();
		assert_eq!(q.next().unwrap(), Some(2));
		assert_eq!(q.next().unwrap(), None);
		drop(stopped);
		let stop = AtomicBool::new(false);
		assert_eq!(q.wait(&stop).unwrap(), Some(0));
		let t = Instant::now();
		assert_eq!(q.wait(&stop).unwrap(), Some(1));
		assert!(t.elapsed() > Duration::from_millis(200));
		assert_eq!(q.wait(&stop).unwrap(), None);
		drop(q);
		assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
		std::fs::remove_dir_all(d).unwrap();
	}
}
