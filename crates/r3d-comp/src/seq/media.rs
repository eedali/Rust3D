//! Pictures from files: films, stills, numbered pictures. Everything read stays in memory for a while, a film is read
//! ahead by threads of their own, and heavy films may have small copies (proxies) for working with them.
use super::pic::Picture;
use anyhow::{Context, Result, anyhow, bail};
use parking_lot::{Condvar, Mutex};
use r3d_core::glam::Vec4;
use r3d_video::{Frame, Reader, SoundReader};
use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Instant, UNIX_EPOCH};

/// Bytes that films, stills and finished pictures may hold in memory.
static LIMIT: AtomicUsize = AtomicUsize::new(768 << 20);
/// Give the sequencer so much memory for pictures.
pub fn set_memory(megabytes: usize) {
	LIMIT.store(megabytes.max(64) << 20, Ordering::Relaxed);
}

pub fn limit() -> usize {
	LIMIT.load(Ordering::Relaxed)
}

/// A file and its state: a new number when it is written again.
pub type FileId = u64;
type Seen = (Instant, Option<FileId>);
static FILES: LazyLock<Mutex<FxHashMap<PathBuf, Seen>>> = LazyLock::new(Default::default);
/// None when there is no such file. Asked from the disk once a second at most.
pub fn file(p: &Path) -> Option<FileId> {
	let mut l = FILES.lock();
	if let Some((t, id)) = l.get(p)
		&& t.elapsed().as_millis() < 1000
	{
		return *id;
	}
	let id = std::fs::metadata(p).ok().filter(|m| m.is_file()).map(|m| {
		let mut h = FxHasher::default();
		(p, m.len(), m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos())).hash(&mut h);
		h.finish()
	});
	if l.len() > 100_000 {
		l.clear();
	}
	l.insert(p.into(), (Instant::now(), id));
	id
}
/// Look at the disk again: something was written.
pub fn refresh() {
	FILES.lock().clear();
}
pub fn need(p: &Path) -> Result<FileId> {
	file(p).ok_or_else(|| anyhow!("the file {} is missing", p.display()))
}

/// Finished things by a number that says what they were made from, the ones longest unused go first.
pub struct Cache<K, V> {
	map: FxHashMap<K, (V, usize, u64)>,
	bytes: usize,
	tick: u64,
}
impl<K: Hash + Eq + Clone, V: Clone> Default for Cache<K, V> {
	fn default() -> Self {
		Cache { map: FxHashMap::default(), bytes: 0, tick: 0 }
	}
}
impl<K: Hash + Eq + Clone, V: Clone> Cache<K, V> {
	pub fn get(&mut self, k: &K) -> Option<V> {
		self.tick += 1;
		let e = self.map.get_mut(k)?;
		e.2 = self.tick;
		Some(e.0.clone())
	}
	pub fn has(&self, k: &K) -> bool {
		self.map.contains_key(k)
	}
	pub fn put(&mut self, k: K, v: V, bytes: usize, limit: usize) {
		self.tick += 1;
		self.bytes += bytes;
		if let Some(o) = self.map.insert(k, (v, bytes, self.tick)) {
			self.bytes -= o.1;
		}
		while self.bytes > limit && self.map.len() > 1 {
			let old = self.map.iter().min_by_key(|e| e.1.2).map(|e| e.0.clone()).unwrap();
			self.bytes -= self.map.remove(&old).unwrap().1;
		}
	}
	pub fn clear(&mut self) {
		self.map.clear();
		self.bytes = 0;
	}
	pub fn bytes(&self) -> usize {
		self.bytes
	}
}

/// What is in a file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
	pub width: usize,
	pub height: usize,
	/// pictures per second; 0 = it does not move
	pub fps: f64,
	/// seconds of the pictures, or of the sound when there are none
	pub duration: f64,
	/// seconds of the sound
	pub heard: f64,
	/// samples per second and channels
	pub sound: Option<(u32, u32)>,
}
const STILLS: &[&str] = &["png", "jpg", "jpeg", "webp", "tga", "bmp", "hdr", "tif", "tiff", "exr"];
const SOUNDS: &[&str] = &["wav", "mp3", "ogg", "oga", "flac", "aac", "m4a", "wma", "aif", "aiff"];
fn ending(p: &Path) -> String {
	p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}
pub fn is_still(p: &Path) -> bool {
	STILLS.contains(&ending(p).as_str())
}
pub fn is_sound(p: &Path) -> bool {
	SOUNDS.contains(&ending(p).as_str())
}
static INFOS: LazyLock<Mutex<FxHashMap<FileId, Result<Info, String>>>> = LazyLock::new(Default::default);
pub fn info(p: &Path) -> Result<Info> {
	let id = need(p)?;
	if let Some(i) = INFOS.lock().get(&id) {
		return i.clone().map_err(|e| anyhow!(e));
	}
	let look = || -> Result<Info> {
		if is_still(p) {
			let (width, height) = still_size(p)?;
			return Ok(Info { width, height, ..Default::default() });
		}
		if !is_sound(p) && let Ok(r) = Reader::open(p) {
			let i = r.info;
			let end = Reader::end(p).ok().filter(|e| *e > 0.0).unwrap_or(i.duration);
			return Ok(Info { width: i.width, height: i.height, fps: i.fps, duration: end, heard: i.duration, sound: i.sound });
		}
		let s = SoundReader::open(p)?.with_context(|| format!("{} has neither pictures nor sound", p.display()))?;
		let mut long = s.duration;
		if long <= 0.0 {
			long = super::sound::track(p)?.seconds();
		}
		Ok(Info { duration: long, heard: long, sound: Some((s.rate, s.channels)), ..Default::default() })
	};
	let r = look();
	INFOS.lock().insert(id, r.as_ref().map(Clone::clone).map_err(|e| format!("{e:#}")));
	r
}

// ---- stills
/// Side of the squares whose averages are kept, and the picture.
type Still = (Picture, bool);
static PICTURES: LazyLock<Mutex<Cache<(FileId, usize), Still>>> = LazyLock::new(Default::default);
fn still_size(p: &Path) -> Result<(usize, usize)> {
	if ending(p) == "exr" {
		let m = exr::meta::MetaData::read_from_file(p, false).map_err(|e| anyhow!("{}: {e}", p.display()))?;
		let s = m.headers.first().context("an empty EXR file")?.layer_size;
		return Ok((s.0, s.1));
	}
	use image::ImageDecoder;
	let mut d = image::ImageReader::open(p)?.with_guessed_format()?.into_decoder().with_context(|| p.display().to_string())?;
	let (w, h) = d.dimensions();
	let turned = matches!(d.orientation(), Ok(o) if o.to_exif() >= 5);
	Ok(if turned { (h as usize, w as usize) } else { (w as usize, h as usize) })
}
fn decode(p: &Path) -> Result<Picture> {
	if ending(p) == "exr" {
		let r = exr::prelude::read_first_rgba_layer_from_file(
			p,
			|s, _| (s.0, vec![Vec4::ZERO; s.0 * s.1]),
			|(w, v): &mut (usize, Vec<Vec4>), at, (r, g, b, a): (f32, f32, f32, f32)| v[at.1 * *w + at.0] = Vec4::new(r, g, b, a),
		)
		.map_err(|e| anyhow!("{}: {e}", p.display()))?;
		let s = r.layer_data.size;
		let mut px = r.layer_data.channel_data.pixels.1;
		// scene light to what a screen shows
		px.iter_mut().for_each(|c| *c = super::encode(*c));
		return Ok(Picture::floats(s.0, s.1, px));
	}
	use image::ImageDecoder;
	let mut d = image::ImageReader::open(p)?.with_guessed_format()?.into_decoder().with_context(|| p.display().to_string())?;
	let o = d.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
	let mut i = image::DynamicImage::from_decoder(d).with_context(|| format!("{} cannot be read", p.display()))?;
	i.apply_orientation(o);
	let (w, h) = (i.width() as usize, i.height() as usize);
	Ok(match i {
		image::DynamicImage::ImageRgb32F(_) | image::DynamicImage::ImageRgba32F(_) => Picture::floats(w, h, i.into_rgba32f().pixels().map(|p| super::encode(Vec4::from_array(p.0))).collect()),
		image::DynamicImage::ImageRgb16(_) | image::DynamicImage::ImageRgba16(_) | image::DynamicImage::ImageLuma16(_) | image::DynamicImage::ImageLumaA16(_) => {
			Picture::floats(w, h, i.into_rgba16().pixels().map(|p| { let v = Vec4::from_array(p.0.map(|v| v as f32 / 65535.0)); (v.truncate() * v.w).extend(v.w) }).collect())
		}
		_ => Picture::bytes(w, h, i.into_rgba8().into_raw()),
	})
}
/// A still, made smaller by a whole number when that is enough. Tells whether nothing shines through.
pub fn still(p: &Path, reduce: usize) -> Result<Still> {
	let id = need(p)?;
	let reduce = reduce.max(1);
	if let Some(s) = PICTURES.lock().get(&(id, reduce)) {
		return Ok(s);
	}
	let whole = PICTURES.lock().get(&(id, 1));
	let whole = match whole {
		Some(s) => s.0,
		None => decode(p)?,
	};
	let s = whole.reduced(reduce);
	let r = (s.clone(), s.opaque());
	PICTURES.lock().put((id, reduce), r.clone(), s.size_in_bytes(), LIMIT.load(Ordering::Relaxed) / 3);
	Ok(r)
}

// ---- films
struct Slot {
	file: FileId,
	/// away while somebody reads
	reader: Option<Reader>,
	/// where it is, or will be when it comes back
	at: i64,
	/// pictures after this one up to `at` are what it brings back
	from: i64,
	used: u64,
}
#[derive(Default)]
struct Films {
	frames: Cache<(FileId, i64), Arc<Frame>>,
	slots: Vec<Slot>,
	/// number of the last picture, once the end was reached
	last: FxHashMap<FileId, i64>,
	bad: FxHashMap<FileId, String>,
	tick: u64,
}
static FILMS: LazyLock<Mutex<Films>> = LazyLock::new(Default::default);
static BACK: Condvar = Condvar::new();
const READERS: usize = 8;

/// Pictures before the wanted one that are kept.
const BEFORE: i64 = 12;
/// Picture `n` of a film; the nearest one at its ends.
pub fn film(p: &Path, n: i64) -> Result<Arc<Frame>> {
	let id = need(p)?;
	let mut n = n.max(0);
	let mut l = FILMS.lock();
	let (mut reader, slot) = loop {
		if let Some(e) = l.bad.get(&id) {
			bail!("{e}");
		}
		if let Some(e) = l.last.get(&id) {
			n = n.min(*e);
		}
		if let Some(f) = l.frames.get(&(id, n)) {
			return Ok(f);
		}
		// somebody comes by there, or will be just before it
		if l.slots.iter().any(|s| s.file == id && s.reader.is_none() && n > s.from && n - s.at < 24) {
			BACK.wait(&mut l);
			continue;
		}
		l.tick += 1;
		let t = l.tick;
		let near = l.slots.iter().enumerate().filter(|(_, s)| s.file == id && s.reader.is_some()).min_by_key(|(_, s)| if s.at <= n { n - s.at } else { 1 << 30 }).map(|(i, s)| (i, s.at <= n && n - s.at < 60));
		match near {
			Some((i, close)) if close || l.slots.iter().filter(|s| s.file == id).count() >= 3 || l.slots.len() >= READERS => {
				let s = &mut l.slots[i];
				(s.from, s.at, s.used) = (if close { s.at.max(n - BEFORE - 1) } else { n - BEFORE - 1 }, n, t);
				break (s.reader.take(), t);
			}
			_ => {}
		}
		if l.slots.len() >= READERS {
			match l.slots.iter().enumerate().filter(|(_, s)| s.reader.is_some()).min_by_key(|(_, s)| s.used).map(|x| x.0) {
				Some(i) => drop(l.slots.remove(i)),
				None => {
					BACK.wait(&mut l);
					continue;
				}
			}
		}
		l.slots.push(Slot { file: id, reader: None, from: n - BEFORE - 1, at: n, used: t });
		break (None, t);
	};
	drop(l);
	let mut got = Vec::new();
	let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<bool> {
		let r = match &mut reader {
			Some(r) => r,
			None => reader.insert(Reader::open(p)?),
		};
		// those just before are wanted next when somebody goes backwards
		r.to(n, n - BEFORE, &mut |i, f| got.push((i, Arc::new(f))))
	}))
	.unwrap_or_else(|_| Err(anyhow!("{} cannot be read", p.display())));
	let mut l = FILMS.lock();
	let i = l.slots.iter().position(|s| s.used == slot && s.file == id && s.reader.is_none());
	let out = match run {
		Ok(whole) => {
			let limit = LIMIT.load(Ordering::Relaxed) * 2 / 3;
			let end = got.last().map(|g| g.0);
			for (i, f) in &got {
				l.frames.put((id, *i), f.clone(), f.bytes(), limit);
			}
			if !whole {
				match end {
					Some(e) => _ = l.last.insert(id, e),
					None => _ = l.bad.insert(id, format!("{} has no pictures", p.display())),
				}
			}
			if let Some(i) = i {
				l.slots[i].reader = reader;
				l.slots[i].at = end.unwrap_or(n);
			}
			got.pop().map(|g| g.1).ok_or_else(|| anyhow!("{} has no picture {n}", p.display()))
		}
		Err(e) => {
			if let Some(i) = i {
				l.slots.remove(i);
			}
			l.bad.insert(id, format!("{e:#}"));
			Err(e)
		}
	};
	BACK.notify_all();
	out
}
fn has_film(p: &Path, n: i64) -> bool {
	file(p).is_none_or(|id| {
		let l = FILMS.lock();
		l.bad.contains_key(&id) || l.frames.has(&(id, l.last.get(&id).map_or(n, |e| n.min(*e)).max(0)))
	})
}
/// Let go of all files, so that they can be written or deleted.
pub fn close() {
	let mut l = FILMS.lock();
	while l.slots.iter().any(|s| s.reader.is_none()) {
		BACK.wait(&mut l);
	}
	*l = Films::default();
	drop(l);
	close_thumb();
	PICTURES.lock().clear();
	INFOS.lock().clear();
	refresh();
}
/// Bytes of pictures in memory: films, stills.
pub fn memory() -> (usize, usize) {
	(FILMS.lock().frames.bytes(), PICTURES.lock().bytes())
}

// ---- reading ahead
/// Something a picture of the edit needs from the disk.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Want {
	Film(PathBuf, i64),
	Still(PathBuf, usize),
}
impl Want {
	pub fn here(&self) -> bool {
		match self {
			Want::Film(p, n) => has_film(p, *n),
			Want::Still(p, k) => file(p).is_none_or(|id| PICTURES.lock().has(&(id, *k))),
		}
	}
	/// Errors come again when the picture is made.
	pub fn load(&self) {
		match self {
			Want::Film(p, n) => _ = film(p, *n),
			Want::Still(p, k) => _ = still(p, *k),
		}
	}
}
/// Read all of them, side by side.
pub fn load_all(l: &[Want]) {
	let mut seen = FxHashSet::default();
	let l: Vec<&Want> = l.iter().filter(|w| !w.here() && seen.insert(*w)).collect();
	match l.len() {
		0 => {}
		1 => l[0].load(),
		_ => std::thread::scope(|s| {
			for c in l.chunks(l.len().div_ceil(6)) {
				s.spawn(move || c.iter().for_each(|w| w.load()));
			}
		}),
	}
}
static QUEUE: LazyLock<Mutex<VecDeque<Want>>> = LazyLock::new(Default::default);
static MORE: Condvar = Condvar::new();
/// Read these in the background, the first ones first. What was asked before and is not under way is forgotten.
pub fn prefetch(l: Vec<Want>) {
	static UP: std::sync::Once = std::sync::Once::new();
	UP.call_once(|| {
		for _ in 0..3 {
			let _ = std::thread::Builder::new().name("films".into()).spawn(|| loop {
				let mut q = QUEUE.lock();
				let Some(w) = q.pop_front() else {
					MORE.wait(&mut q);
					continue;
				};
				drop(q);
				if !w.here() {
					w.load();
				}
			});
		}
	});
	*QUEUE.lock() = l.into();
	MORE.notify_all();
}

// ---- small previews
/// The film small pictures were taken from last. Not kept by threads: one that ends together with the program would close
/// it when Media Foundation has stopped already, and wait for ever.
static OPEN: Mutex<Option<(FileId, Reader)>> = Mutex::new(None);
/// Let go of the film that small pictures are taken from.
pub fn close_thumb() {
	*OPEN.lock() = None;
}
static THUMBS: LazyLock<Mutex<Cache<(FileId, i64), Picture>>> = LazyLock::new(Default::default);
/// Quarter seconds: thumbnails need not be exact.
pub fn step(p: &Path, t: f64) -> i64 {
	if is_still(p) { 0 } else { (t * 4.0).floor().max(0.0) as i64 }
}
/// A small picture of a file near a time, `None` if it has not been made yet.
pub fn thumb_here(p: &Path, t: f64) -> Option<Picture> {
	THUMBS.lock().get(&(file(p)?, step(p, t)))
}
/// Make a small picture, 72 pixels high.
pub fn thumb(p: &Path, t: f64) -> Result<Picture> {
	let k = (need(p)?, step(p, t));
	if let Some(t) = THUMBS.lock().get(&k) {
		return Ok(t);
	}
	let big = if is_still(p) {
		let i = info(p)?;
		still(p, (i.height / 144).max(1))?.0
	} else {
		let old = OPEN.lock().take().filter(|o| o.0 == k.0);
		let mut r = old.map_or_else(|| Reader::open(p), |o| Ok(o.1))?;
		let f = r.near(k.1 as f64 / 4.0)?;
		*OPEN.lock() = Some((k.0, r));
		Picture::film(Arc::new(f.with_context(|| format!("{} has no picture at {t:.1} s", p.display()))?))
	};
	let s = big.reduced((big.height / 72).max(1));
	let s = Picture { px: super::pic::Pixels::Bytes(s.rgba8()), ..s };
	THUMBS.lock().put(k, s.clone(), s.size_in_bytes(), 64 << 20);
	Ok(s)
}

// ---- proxies
/// Where things live that can be made again.
pub fn cache_folder() -> PathBuf {
	cache_among(|n| std::env::var_os(n).filter(|x| !x.is_empty()).map(PathBuf::from))
}
/// The folder for temporary files is the last choice: many systems keep it in memory and empty it when they start.
fn cache_among(v: impl Fn(&str) -> Option<PathBuf>) -> PathBuf {
	v("LOCALAPPDATA").or_else(|| v("XDG_CACHE_HOME")).or_else(|| v("HOME").map(|h| h.join(".cache"))).unwrap_or_else(std::env::temp_dir).join("Rust3D").join("cache")
}
#[cfg(test)]
#[test]
fn what_can_be_made_again_outlives_a_restart() {
	let with = |l: &'static [(&str, &str)]| cache_among(|n| l.iter().find(|x| x.0 == n).map(|x| x.1.into()));
	assert_eq!(with(&[("HOME", "/home/a")]), Path::new("/home/a/.cache/Rust3D/cache"));
	assert_eq!(with(&[("HOME", "/home/a"), ("XDG_CACHE_HOME", "/big")]), Path::new("/big/Rust3D/cache"));
	assert_eq!(with(&[("HOME", "/home/a"), ("LOCALAPPDATA", "/local")]), Path::new("/local/Rust3D/cache"));
	assert_eq!(with(&[]), std::env::temp_dir().join("Rust3D").join("cache"));
}
static PROXIES: Mutex<Option<PathBuf>> = Mutex::new(None);
/// Keep small copies of films in another folder.
pub fn set_proxy_folder(p: Option<PathBuf>) {
	*PROXIES.lock() = p;
}
pub fn proxy_path(id: FileId, height: usize) -> PathBuf {
	PROXIES.lock().clone().unwrap_or_else(|| cache_folder().join("proxies")).join(format!("{id:016x}_{height}.mp4"))
}
/// Heights of small copies, those looked for first first.
const SIZES: [usize; 4] = [540, 360, 270, 720];
/// The small copy of a film, if it was made.
pub fn proxy(p: &Path) -> Option<PathBuf> {
	let id = file(p)?;
	SIZES.into_iter().map(|h| proxy_path(id, h)).find(|p| file(p).is_some())
}
/// Write a small copy of a film that can be entered at every few frames. Goes on while `on` says so.
pub fn make_proxy(p: &Path, height: usize, on: &dyn Fn(f64) -> bool) -> Result<PathBuf> {
	let id = need(p)?;
	let height = SIZES.into_iter().min_by_key(|h| h.abs_diff(height)).unwrap();
	let to = proxy_path(id, height);
	if to.exists() {
		return Ok(to);
	}
	let i = info(p)?;
	if i.fps <= 0.0 {
		bail!("{} is not a film", p.display());
	}
	let h = height.min(i.height).next_multiple_of(2);
	let w = (i.width * h / i.height.max(1)).next_multiple_of(2).max(64);
	let mut r = Reader::open(p)?;
	let part = to.with_extension("part.mp4");
	let o = r3d_video::Options { quality: 75, ..Default::default() };
	let mut out = r3d_video::Writer::with_steps(&part, w, h, i.fps, &o, 6)?;
	let total = (i.duration * i.fps).round().max(1.0);
	let mut n = 0i64;
	let mut stopped = false;
	loop {
		let mut f = None;
		let more = r.to(n, n, &mut |_, x| f = Some(x))?;
		let Some(f) = f.filter(|_| more) else { break };
		let m = r3d_core::glam::DAffine2::from_scale(r3d_core::glam::DVec2::new(w as f64 / i.width as f64, h as f64 / i.height as f64));
		let q = super::pic::Placed::new(Picture::film(Arc::new(f)), m, [0.0, 0.0, i.width as f64, i.height as f64], Default::default(), true, w, h);
		out.frame(&super::compose::rows(w, h, |y, r, k| _ = q.row(y, r, k)).rgb8())?;
		n += 1;
		if !on(n as f64 / total) {
			stopped = true;
			break;
		}
	}
	out.finish()?;
	if stopped || n == 0 {
		let _ = std::fs::remove_file(&part);
		bail!("no proxy was made of {}", p.display());
	}
	std::fs::rename(&part, &to)?;
	refresh();
	Ok(to)
}

/// What waits, and how far the one at work is.
struct Later {
	list: VecDeque<(PathBuf, usize)>,
	now: Option<(PathBuf, f64)>,
	stop: bool,
}
static LATER: Mutex<Later> = Mutex::new(Later { list: VecDeque::new(), now: None, stop: false });
/// Make small copies one after the other in the background.
pub fn make_later(l: Vec<PathBuf>, height: usize) {
	let mut q = LATER.lock();
	q.stop = false;
	q.list.extend(l.into_iter().map(|p| (p, height)));
	if q.now.is_some() || q.list.is_empty() {
		return;
	}
	q.now = Some(Default::default());
	drop(q);
	let work = || loop {
		let (p, h) = {
			let mut q = LATER.lock();
			let Some(n) = q.list.pop_front() else {
				q.now = None;
				return;
			};
			q.now = Some((n.0.clone(), 0.0));
			n
		};
		let on = |f: f64| {
			let mut q = LATER.lock();
			q.now = Some((p.clone(), f));
			!q.stop
		};
		if let Err(e) = make_proxy(&p, h, &on) {
			log::warn!("{e:#}");
		}
	};
	if std::thread::Builder::new().name("proxies".into()).spawn(work).is_err() {
		LATER.lock().now = None;
	}
}
/// The film a small copy is being made of, how far it is, and how many more wait.
pub fn making() -> Option<(PathBuf, f64, usize)> {
	let q = LATER.lock();
	q.now.as_ref().map(|n| (n.0.clone(), n.1, q.list.len()))
}
pub fn stop_making() {
	let mut q = LATER.lock();
	q.list.clear();
	q.stop = true;
}
