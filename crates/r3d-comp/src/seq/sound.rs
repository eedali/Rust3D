//! Sound: files are read piece by piece in the background, long ones onto the disk; mixing, changes of speed with and
//! without a change of pitch, waveforms to draw.
use super::cut::{Cut, cut};
use super::speaker::Speakers;
use super::media::{self, FileId};
use super::time::Timing;
use anyhow::{Context, Result, anyhow};
use parking_lot::{Condvar, Mutex};
use r3d_core::{Document, FCurve, FadeCurve, Id, Scene, Strip};
use r3d_video::SoundReader;
use rustc_hash::FxHashMap;
use std::collections::VecDeque;
use std::f64::consts::PI;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

/// Left and right.
pub type Pair = [f32; 2];
/// Samples in a block.
const BLOCK: usize = 1 << 15;
/// Samples per entry of the finest waveform, and how many of them the next coarser one takes.
pub const FINE: usize = 256;
const COARSE: usize = 32;
/// So much of a file stays in memory; the rest goes to the disk.
const ROOM: usize = 48 << 20;

enum Block {
	Here(Arc<Vec<Pair>>),
	/// place in the file
	There(u64, usize),
}
#[derive(Default)]
struct Store {
	blocks: Vec<Block>,
	/// samples that can be read
	len: usize,
	done: bool,
	error: Option<String>,
	disk: Option<(File, PathBuf)>,
	/// blocks fetched back
	recent: VecDeque<(usize, Arc<Vec<Pair>>)>,
	fine: Vec<Pair>,
	coarse: Vec<Pair>,
}
impl Drop for Store {
	fn drop(&mut self) {
		if let Some((f, p)) = self.disk.take() {
			drop(f);
			let _ = std::fs::remove_file(p);
		}
	}
}
/// All the sound of a file, in two channels.
pub struct Track {
	pub rate: u32,
	/// as the file says; 0 = it does not
	claimed: f64,
	s: Mutex<Store>,
	more: Condvar,
}
impl Track {
	/// Samples that are ready, and whether that is all.
	pub fn len(&self) -> (usize, bool) {
		let s = self.s.lock();
		(s.len, s.done)
	}
	pub fn is_empty(&self) -> bool {
		self.len() == (0, true)
	}
	/// Waits until the end is known if the file does not tell.
	pub fn seconds(&self) -> f64 {
		if self.claimed > 0.0 {
			return self.claimed;
		}
		self.finish() as f64 / self.rate as f64
	}
	/// Wait for all of it; how many samples there are.
	pub fn finish(&self) -> usize {
		let mut s = self.s.lock();
		while !s.done {
			self.more.wait(&mut s);
		}
		s.len
	}
	pub fn error(&self) -> Option<String> {
		self.s.lock().error.clone()
	}
	fn memory(&self) -> usize {
		let s = self.s.lock();
		s.blocks.iter().filter(|b| matches!(b, Block::Here(_))).count() * BLOCK * 8 + s.fine.len() * 8
	}
	/// Samples from `at` on; silence before the beginning and after the end. `wait` for what is not read yet, or go on
	/// without it (and return false).
	pub fn read(&self, at: i64, out: &mut [Pair], wait: bool) -> bool {
		out.fill([0.0; 2]);
		let to = at + out.len() as i64;
		if to <= 0 {
			return true;
		}
		let mut s = self.s.lock();
		while wait && !s.done && (s.len as i64) < to {
			self.more.wait(&mut s);
		}
		let all = s.done || s.len as i64 >= to;
		let end = to.min(s.len as i64);
		let mut i = at.max(0);
		while i < end {
			let (b, o) = (i as usize / BLOCK, i as usize % BLOCK);
			let n = (BLOCK - o).min((end - i) as usize);
			let Some(v) = s.block(b) else { return false };
			out[(i - at) as usize..][..n].copy_from_slice(&v[o..o + n]);
			i += n as i64;
		}
		all
	}
	/// Lowest and highest value of every stretch between two sample positions, one entry per column of a drawing.
	/// Entries beyond what has been read are `None`.
	pub fn shape(&self, from: f64, per: f64, n: usize) -> Vec<Option<Pair>> {
		let s = self.s.lock();
		shape(&s.fine, &s.coarse, s.done, from, per, n)
	}
	fn fill(&self, mut r: SoundReader, room: usize) -> Result<()> {
		let c = r.channels.max(1) as usize;
		let mut now: Vec<Pair> = Vec::with_capacity(BLOCK);
		let mut kept = 0;
		let mut disk: Option<(File, PathBuf)> = None;
		let mut written = 0u64;
		loop {
			let more = r.next()?;
			let last = more.is_none();
			for f in more.iter().flat_map(|v| v.chunks_exact(c)) {
				now.push(match f {
					[m] => [*m; 2],
					[l, r] => [*l, *r],
					// front, middle, (deep,) back, as in ITU-R BS.775
					[l, r, m] => [l + m * 0.707, r + m * 0.707],
					[l, r, a, b] => [l + a * 0.707, r + b * 0.707],
					[l, r, m, .., a, b] => [l + (m + a) * 0.707, r + (m + b) * 0.707],
					_ => [0.0; 2],
				});
				if now.len() == BLOCK {
					self.push(&mut now, &mut kept, room, &mut disk, &mut written)?;
				}
			}
			if last {
				if !now.is_empty() {
					self.push(&mut now, &mut kept, room, &mut disk, &mut written)?;
				}
				return Ok(());
			}
		}
	}
	fn push(&self, now: &mut Vec<Pair>, kept: &mut usize, room: usize, disk: &mut Option<(File, PathBuf)>, written: &mut u64) -> Result<()> {
		let v = std::mem::replace(now, Vec::with_capacity(BLOCK));
		let peaks: Vec<Pair> = v.chunks(FINE).map(|c| c.iter().fold([f32::MAX, f32::MIN], |m, s| [m[0].min(s[0]).min(s[1]), m[1].max(s[0]).max(s[1])])).collect();
		let n = v.len();
		let b = if *kept + n * 8 <= room {
			*kept += n * 8;
			Block::Here(Arc::new(v))
		} else {
			if disk.is_none() {
				static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
				let p = std::env::temp_dir().join(format!("r3d-sound-{}-{}.f32", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
				let f = File::options().create(true).truncate(true).read(true).write(true).open(&p).context("a file for a long sound")?;
				*disk = Some((f.try_clone()?, p.clone()));
				self.s.lock().disk = Some((f, p));
			}
			let bytes: Vec<u8> = v.iter().flat_map(|p| { let (a, b) = (p[0].to_le_bytes(), p[1].to_le_bytes()); [a[0], a[1], a[2], a[3], b[0], b[1], b[2], b[3]] }).collect();
			// reading moves the same pointer: both only under the lock
			let s = self.s.lock();
			let f = &mut disk.as_mut().unwrap().0;
			f.seek(SeekFrom::Start(*written))?;
			f.write_all(&bytes).context("no room for a long sound in the temporary folder")?;
			drop(s);
			let at = *written;
			*written += bytes.len() as u64;
			Block::There(at, n)
		};
		let mut s = self.s.lock();
		s.blocks.push(b);
		s.len += n;
		s.coarse.extend(peaks.chunks(COARSE).map(|c| c.iter().fold([f32::MAX, f32::MIN], |m, s| [m[0].min(s[0]), m[1].max(s[1])])));
		s.fine.extend(peaks);
		self.more.notify_all();
		Ok(())
	}
}
impl Store {
	fn block(&mut self, i: usize) -> Option<Arc<Vec<Pair>>> {
		match self.blocks.get(i)? {
			Block::Here(v) => Some(v.clone()),
			Block::There(at, n) => {
				if let Some(b) = self.recent.iter().find(|b| b.0 == i) {
					return Some(b.1.clone());
				}
				let mut b = vec![0u8; n * 8];
				let f = &mut self.disk.as_mut()?.0;
				f.seek(SeekFrom::Start(*at)).ok()?;
				f.read_exact(&mut b).ok()?;
				let v = Arc::new(b.as_chunks::<8>().0.iter().map(|c| [f32::from_le_bytes([c[0], c[1], c[2], c[3]]), f32::from_le_bytes([c[4], c[5], c[6], c[7]])]).collect::<Vec<Pair>>());
				if self.recent.len() >= 24 {
					self.recent.pop_front();
				}
				self.recent.push_back((i, v.clone()));
				Some(v)
			}
		}
	}
}
fn shape(fine: &[Pair], coarse: &[Pair], done: bool, from: f64, per: f64, n: usize) -> Vec<Option<Pair>> {
	let (list, size) = if per.abs() >= (FINE * COARSE) as f64 * 1.5 { (coarse, (FINE * COARSE) as f64) } else { (fine, FINE as f64) };
	(0..n)
		.map(|i| {
			let a = (from + per * i as f64).min(from + per * (i + 1) as f64) / size;
			let b = (from + per * i as f64).max(from + per * (i + 1) as f64) / size;
			if b <= 0.0 {
				return Some([0.0; 2]);
			}
			let (a, b) = (a.floor().max(0.0) as usize, (b.ceil() as usize).max(1));
			if a >= list.len() {
				return done.then_some([0.0; 2]);
			}
			Some(list[a..b.min(list.len()).max(a + 1)].iter().fold([f32::MAX, f32::MIN], |m, v| [m[0].min(v[0]), m[1].max(v[1])]))
		})
		.collect()
}
type Tracks = Vec<(FileId, Arc<Track>)>;
/// What is left of sounds whose samples made room for others: samples per second, waveforms.
type Shape = (u32, Vec<Pair>, Vec<Pair>);
static SHAPES: LazyLock<Mutex<FxHashMap<FileId, Shape>>> = LazyLock::new(Default::default);
/// Lowest and highest value of `n` stretches, `per` seconds long, from `from` on. None = the file has to be opened first
/// (`track`), which takes a moment.
pub fn waveform(p: &Path, from: f64, per: f64, n: usize) -> Option<Vec<Option<Pair>>> {
	let id = media::file(p)?;
	let t = TRACKS.lock().iter().find(|t| t.0 == id).map(|t| t.1.clone());
	if let Some(t) = t {
		return Some(t.shape(from * t.rate as f64, per * t.rate as f64, n));
	}
	let l = SHAPES.lock();
	let (rate, fine, coarse) = l.get(&id)?;
	Some(shape(fine, coarse, true, from * *rate as f64, per * *rate as f64, n))
}
static TRACKS: LazyLock<Mutex<Tracks>> = LazyLock::new(Default::default);
/// The sound of a file. Comes back at once; the samples follow.
pub fn track(p: &Path) -> Result<Arc<Track>> {
	track_with(p, ROOM)
}
fn track_with(p: &Path, room: usize) -> Result<Arc<Track>> {
	let id = media::need(p)?;
	let mut l = TRACKS.lock();
	if let Some(i) = l.iter().position(|t| t.0 == id) {
		let t = l.remove(i);
		l.push(t.clone());
		return match t.1.error() {
			Some(e) => Err(anyhow!(e)),
			None => Ok(t.1),
		};
	}
	let r = SoundReader::open(p)?.with_context(|| format!("there is no sound in {}", p.display()))?;
	let t = Arc::new(Track { rate: r.rate.max(1), claimed: r.duration, s: Default::default(), more: Condvar::new() });
	let (me, path) = (t.clone(), p.to_path_buf());
	std::thread::Builder::new().name("sound".into()).spawn(move || {
		let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| me.fill(r, room))).unwrap_or_else(|_| Err(anyhow!("it is damaged")));
		let mut s = me.s.lock();
		s.done = true;
		s.error = r.err().map(|e| format!("sound of {}: {e:#}", path.display()));
		me.more.notify_all();
	})?;
	l.push((id, t.clone()));
	while l.len() > 1 && l.iter().map(|t| t.1.memory()).sum::<usize>() > 256 << 20 {
		let (id, t) = l.remove(0);
		let mut s = t.s.lock();
		if s.done && Arc::strong_count(&t) == 1 {
			SHAPES.lock().insert(id, (t.rate, std::mem::take(&mut s.fine), std::mem::take(&mut s.coarse)));
		}
	}
	Ok(t)
}
/// Forget all sounds.
pub fn close() {
	TRACKS.lock().clear();
	SHAPES.lock().clear();
}
/// Held by tests that forget all sounds: another one may just be playing its own.
#[cfg(test)]
pub(super) static ALONE: Mutex<()> = Mutex::new(());

// ---- between samples
const HALF: usize = 12;
const FINER: usize = 512;
/// Kaiser windowed sinc (J. O. Smith, "Digital Audio Resampling").
static KERNEL: LazyLock<Vec<f32>> = LazyLock::new(|| {
	let bessel = |x: f64| {
		let (mut s, mut t) = (1.0, 1.0);
		for k in 1..32 {
			t *= (x / 2.0 / k as f64).powi(2);
			s += t;
		}
		s
	};
	let beta = 9.0;
	(0..=HALF * FINER + 1)
		.map(|i| {
			let x = i as f64 / FINER as f64;
			let w = (1.0 - (x / HALF as f64).powi(2)).max(0.0).sqrt();
			(if i == 0 { 1.0 } else { (PI * x).sin() / (PI * x) } * bessel(beta * w) / bessel(beta)) as f32
		})
		.collect()
});
/// `out[i]` = the sound at sample position `from + i * step`.
pub(super) fn grab(t: &Track, from: f64, step: f64, out: &mut [Pair], wait: bool, room: &mut Vec<Pair>) -> bool {
	let n = out.len();
	if n == 0 {
		return true;
	}
	if (step - 1.0).abs() < 1e-7 {
		// half a sample is nothing to hear, a filter is
		return t.read(from.round() as i64, out, wait);
	}
	let wide = step.abs().max(1.0);
	let reach = (HALF as f64 * wide).min(4096.0);
	let (a, b) = (from.min(from + step * (n - 1) as f64), from.max(from + step * (n - 1) as f64));
	let first = (a - reach).floor() as i64;
	room.clear();
	room.resize(((b + reach).ceil() as i64 - first + 1) as usize, [0.0; 2]);
	let ok = t.read(first, room, wait);
	let k = 1.0 / wide;
	for (i, o) in out.iter_mut().enumerate() {
		let p = from + step * i as f64 - first as f64;
		let (lo, hi) = (((p - reach).ceil().max(0.0)) as usize, ((p + reach).floor() as usize).min(room.len() - 1));
		let (mut s, mut w) = ([0.0f32; 2], 0.0f32);
		for (j, v) in room[lo..=hi].iter().enumerate() {
			let d = ((lo + j) as f64 - p).abs() * k * FINER as f64;
			let d0 = d as usize;
			let f = d as f32 - d0 as f32;
			let g = KERNEL.get(d0 + 1).map_or(0.0, |b| KERNEL[d0] + (b - KERNEL[d0]) * f);
			s[0] += v[0] * g;
			s[1] += v[1] * g;
			w += g;
		}
		*o = [s[0] / w, s[1] / w];
	}
	ok
}

/// Another speed at the same pitch: overlapping pieces, each put where it goes on most smoothly from the one before
/// (WSOLA, W. Verhelst and S. Roelands 1993).
struct Stretch {
	hop: usize,
	/// the second half of the last piece, already faded
	tail: Vec<Pair>,
	/// where the last piece would go on
	goes_on: Option<f64>,
	ready: VecDeque<Pair>,
	/// position in the strip of the first ready sample
	at: i64,
}
impl Stretch {
	fn new(rate: u32) -> Stretch {
		let hop = (rate as usize / 80).next_multiple_of(2);
		Stretch { hop, tail: vec![[0.0; 2]; hop], goes_on: None, ready: VecDeque::new(), at: 0 }
	}
	/// Samples `from..` of the strip; `place` tells the sample position in the source, `q` its samples per sample.
	fn read(&mut self, t: &Track, from: i64, out: &mut [Pair], q: f64, place: &dyn Fn(i64) -> f64, wait: bool, room: &mut Vec<Pair>) -> bool {
		if from < self.at || from > self.at + self.ready.len() as i64 {
			let h = self.hop as i64;
			// one piece earlier, so that there is something to fade from
			*self = Stretch { hop: self.hop, tail: vec![[0.0; 2]; self.hop], goes_on: None, ready: VecDeque::new(), at: from.div_euclid(h) * h - h };
		}
		let mut ok = true;
		while self.at + (self.ready.len() as i64) < from + out.len() as i64 {
			ok &= self.piece(t, q, place, wait, room);
		}
		let skip = (from - self.at) as usize;
		self.ready.drain(..skip);
		self.at = from;
		out.iter_mut().for_each(|o| *o = self.ready.pop_front().unwrap());
		self.at += out.len() as i64;
		ok
	}
	fn piece(&mut self, t: &Track, q: f64, place: &dyn Fn(i64) -> f64, wait: bool, room: &mut Vec<Pair>) -> bool {
		let h = self.hop;
		let begin = self.at + self.ready.len() as i64;
		let want = place(begin);
		let reach = h / 2;
		let mut v = vec![[0.0; 2]; h * 2 + reach * 2];
		let ok = grab(t, want - reach as f64 * q, q, &mut v, wait, room);
		let mut shift = reach;
		if let Some(g) = self.goes_on {
			let mut a = vec![[0.0; 2]; h];
			grab(t, g, q, &mut a, wait, room);
			let mono = |v: &[Pair]| -> Vec<f32> { v.iter().map(|p| p[0] + p[1]).collect() };
			let (a, b) = (mono(&a), mono(&v));
			let like = |o: usize, step: usize| {
				let (mut s, mut e) = (0.0f32, 1e-9f32);
				for i in (0..h).step_by(step) {
					s += a[i] * b[o + i];
					e += b[o + i] * b[o + i];
				}
				s / e.sqrt()
			};
			// roughly first, then every sample
			let best = |l: &mut dyn Iterator<Item = usize>, step: usize| l.map(|o| (o, like(o, step))).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap().0;
			let r = best(&mut (0..=reach * 2).step_by(6), 4);
			shift = best(&mut (r.saturating_sub(6)..=(r + 6).min(reach * 2)), 1);
		}
		let p = &v[shift..shift + h * 2];
		let first = self.goes_on.is_none();
		for i in 0..h {
			let up = (0.5 - 0.5 * (PI * (i as f64 + 0.5) / h as f64).cos()) as f32;
			let up = if first { 1.0 } else { up };
			self.ready.push_back([self.tail[i][0] + p[i][0] * up, self.tail[i][1] + p[i][1] * up]);
			let down = (0.5 + 0.5 * (PI * (i as f64 + 0.5) / h as f64).cos()) as f32;
			self.tail[i] = [p[h + i][0] * down, p[h + i][1] * down];
		}
		self.goes_on = Some(want + (shift as f64 - reach as f64 + h as f64) * q);
		ok
	}
}

// ---- effects on sound
/// R. Bristow-Johnson, "Cookbook formulae for audio EQ biquad filter coefficients".
#[derive(Clone, Copy, Default)]
pub struct Biquad {
	b: [f64; 3],
	a: [f64; 2],
	s: [[f64; 2]; 2],
}
impl Biquad {
	/// The two filters of ITU-R BS.1770 for any rate (B. De Man, "Evaluation of implementations of the EBU R128
	/// loudness measurement").
	fn weigh(&mut self, shelf: bool, rate: u32) {
		let (f, q) = if shelf { (1681.974450955533, 0.7071752369554196) } else { (38.13547087602444, 0.5003270373238773) };
		let k = (PI * f / rate as f64).tan();
		let a0 = 1.0 + k / q + k * k;
		self.a = [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0];
		self.b = if shelf {
			let h = 10f64.powf(3.999843853973347 / 20.0);
			let m = h.powf(0.4996667741545416);
			[(h + m * k / q + k * k) / a0, 2.0 * (k * k - h) / a0, (h - m * k / q + k * k) / a0]
		} else {
			[1.0, -2.0, 1.0]
		};
	}
	fn set(&mut self, kind: &str, rate: u32, hz: f64, q: f64, db: f64) {
		let w = 2.0 * PI * (hz.clamp(10.0, rate as f64 * 0.49)) / rate as f64;
		let (sn, cs) = w.sin_cos();
		let al = sn / (2.0 * q.max(0.05));
		let g = 10f64.powf(db / 40.0);
		let r = 2.0 * g.sqrt() * al;
		let (b, a) = match kind {
			"low_pass" => ([(1.0 - cs) / 2.0, 1.0 - cs, (1.0 - cs) / 2.0], [1.0 + al, -2.0 * cs, 1.0 - al]),
			"high_pass" => ([(1.0 + cs) / 2.0, -(1.0 + cs), (1.0 + cs) / 2.0], [1.0 + al, -2.0 * cs, 1.0 - al]),
			"low_shelf" => (
				[g * ((g + 1.0) - (g - 1.0) * cs + r), 2.0 * g * ((g - 1.0) - (g + 1.0) * cs), g * ((g + 1.0) - (g - 1.0) * cs - r)],
				[(g + 1.0) + (g - 1.0) * cs + r, -2.0 * ((g - 1.0) + (g + 1.0) * cs), (g + 1.0) + (g - 1.0) * cs - r],
			),
			"high_shelf" => (
				[g * ((g + 1.0) + (g - 1.0) * cs + r), -2.0 * g * ((g - 1.0) + (g + 1.0) * cs), g * ((g + 1.0) + (g - 1.0) * cs - r)],
				[(g + 1.0) - (g - 1.0) * cs + r, 2.0 * ((g - 1.0) - (g + 1.0) * cs), (g + 1.0) - (g - 1.0) * cs - r],
			),
			_ => ([1.0 + al * g, -2.0 * cs, 1.0 - al * g], [1.0 + al / g, -2.0 * cs, 1.0 - al / g]),
		};
		self.b = b.map(|v| v / a[0]);
		self.a = [a[1] / a[0], a[2] / a[0]];
	}
	pub fn run(&mut self, v: &mut [Pair]) {
		for p in v {
			for c in 0..2 {
				let x = p[c] as f64;
				let y = self.b[0] * x + self.s[c][0];
				self.s[c][0] = self.b[1] * x - self.a[0] * y + self.s[c][1];
				self.s[c][1] = self.b[2] * x - self.a[1] * y;
				p[c] = y as f32;
			}
		}
	}
}
/// low_pass, high_pass, or the filters loudness is measured with: k_shelf, k_high.
pub fn biquad(kind: &str, rate: u32, hz: f64) -> Biquad {
	let mut b = Biquad::default();
	match kind {
		"k_shelf" | "k_high" => b.weigh(kind == "k_shelf", rate),
		_ => b.set(kind, rate, hz, 0.707, 0.0),
	}
	b
}
#[derive(Default)]
struct Fx {
	bands: [Biquad; 3],
	/// loudness the compressor follows, in dB
	level: f64,
	line: VecDeque<Pair>,
}
fn knob(m: &r3d_core::Modifier, n: &str) -> f64 {
	super::number(r3d_core::DefKind::StripModifier, &m.kind, &m.params, n)
}
impl Fx {
	fn run(&mut self, m: &r3d_core::Modifier, rate: u32, v: &mut [Pair]) {
		let k = |n: &str| knob(m, n);
		match m.kind.as_str() {
			"equalizer" => {
				for (i, (kind, n)) in [("low_shelf", "low"), ("peak", "mid"), ("high_shelf", "high")].into_iter().enumerate() {
					let db = k(n);
					if db.abs() > 0.01 {
						self.bands[i].set(kind, rate, k(&format!("{n}_frequency")), if i == 1 { k("mid_width").recip() } else { 0.707 }, db);
						self.bands[i].run(v);
					}
				}
			}
			"sound_filter" => {
				for (i, (kind, n, off)) in [("high_pass", "above", 20.0), ("low_pass", "below", 20000.0)].into_iter().enumerate() {
					let hz = k(n);
					if (hz - off) * (if i == 0 { 1.0 } else { -1.0 }) > 0.5 {
						self.bands[i].set(kind, rate, hz, 0.707, 0.0);
						self.bands[i].run(v);
					}
				}
			}
			"compressor" => {
				let (th, ratio, up) = (k("threshold"), k("ratio").max(1.0), 10f64.powf(k("gain") / 20.0));
				let pace = |ms: f64| (-1.0 / (ms.max(0.01) * 0.001 * rate as f64)).exp();
				let (fast, slow) = (pace(k("attack")), pace(k("release")));
				for p in v {
					let db = 20.0 * (p[0].abs().max(p[1].abs()) as f64).max(1e-6).log10();
					// how much too loud it is, followed quickly upwards and slowly downwards
					let over = (db - th).max(0.0);
					let c = if over > self.level { fast } else { slow };
					self.level = over + (self.level - over) * c;
					let g = (10f64.powf(-self.level * (1.0 - 1.0 / ratio) / 20.0) * up) as f32;
					*p = [p[0] * g, p[1] * g];
				}
			}
			"echo" => {
				let n = ((k("delay") * rate as f64) as usize).clamp(1, rate as usize * 10);
				self.line.resize(n, [0.0; 2]);
				let (back, mix) = (k("feedback").clamp(0.0, 0.98) as f32, k("mix") as f32);
				for p in v {
					let e = self.line.pop_front().unwrap();
					self.line.push_back([p[0] + e[0] * back, p[1] + e[1] * back]);
					*p = [p[0] + e[0] * mix, p[1] + e[1] * mix];
				}
			}
			_ => {}
		}
	}
}

// ---- mixing
/// A step inwards: the strip that holds the next one.
struct Hold {
	start: f64,
	timing: Timing,
	origin: f64,
}
enum Source {
	Track(Arc<Track>),
	/// the sequencer of another scene, and its first frame
	Scene(Box<Mixer>, f64),
	Nothing,
}
struct Voice {
	strip: usize,
	/// samples it can be heard, counted from frame 0 of the scene
	range: Range<i64>,
	chain: Vec<Hold>,
	timing: Timing,
	source: Source,
	volume: Option<FCurve>,
	pan: Option<FCurve>,
	/// loudness of its channels
	level: f32,
	stretch: Option<Stretch>,
	fx: Vec<Fx>,
	moving_fx: bool,
	next: i64,
	/// beginning and length of the strip, in frames
	own: (f64, f64),
	fps: f64,
}
/// Mixes the sounds of a scene from any moment on.
pub struct Mixer {
	cut: Arc<Cut>,
	pub rate: u32,
	fps: f64,
	voices: Vec<Voice>,
	/// objects of the 3D scene that are heard
	space: Option<Box<Speakers>>,
	/// next sample, counted from frame 0
	pos: i64,
	master: (f32, Option<FCurve>),
	/// for files that are not read yet: wait, or leave a gap
	pub wait: bool,
	pub problems: Vec<String>,
	tmp: Vec<Pair>,
	room: Vec<Pair>,
}
/// Samples worked on at once. Volumes change evenly within them.
const STEP: i64 = 256;
fn fade_curve(c: FadeCurve, t: f64) -> f64 {
	match c {
		FadeCurve::Linear => t,
		FadeCurve::Smooth => t * t * (3.0 - 2.0 * t),
		FadeCurve::ConstantPower => (t * PI * 0.5).sin(),
	}
}
/// How much of a strip is there, `x` frames after its beginning.
pub fn fade(s: &Strip, x: f64) -> f64 {
	let mut k = 1.0;
	if s.fade_in > 0.0 && x < s.fade_in {
		k *= fade_curve(s.fade_curve, (x / s.fade_in).clamp(0.0, 1.0));
	}
	let left = s.length - x;
	if s.fade_out > 0.0 && left < s.fade_out {
		k *= fade_curve(s.fade_curve, (left / s.fade_out).clamp(0.0, 1.0));
	}
	k
}
impl Mixer {
	/// `base` = folder of the project file. Strips whose file cannot be read are named in `problems`.
	pub fn new(doc: &Document, scene: Id<Scene>, rate: u32, base: Option<&Path>) -> Mixer {
		Self::deep(doc, scene, rate, base, 0)
	}
	/// What the active scene is heard like when it is played or rendered: without its strips if the sequencer is switched off.
	pub fn of_scene(doc: &Document, rate: u32, base: Option<&Path>) -> Mixer {
		Self::with(doc, doc.scene, rate, base, 0, doc.active_scene().render.use_sequencer)
	}
	fn deep(doc: &Document, scene: Id<Scene>, rate: u32, base: Option<&Path>, depth: usize) -> Mixer {
		Self::with(doc, scene, rate, base, depth, true)
	}
	/// `edit`: with the strips of the scene, not only its speakers.
	fn with(doc: &Document, scene: Id<Scene>, rate: u32, base: Option<&Path>, depth: usize, edit: bool) -> Mixer {
		let c = cut(doc, scene);
		let sc = doc.get(scene);
		let fps = sc.map_or(24.0, |s| s.fps.max(0.01));
		let mut m = Mixer { rate, fps, voices: Vec::new(), space: None, pos: 0, master: (sc.map_or(1.0, |s| s.volume), c.own.get("volume").cloned()), wait: true, problems: Vec::new(), tmp: Vec::new(), room: Vec::new(), cut: c.clone() };
		let sample = |f: f64| (f * rate as f64 / fps).round() as i64;
		m.space = Speakers::new(doc, scene, base, &mut m.problems).map(Box::new);
		'strips: for (i, s) in c.strips.iter().enumerate().filter(|_| edit) {
			let speaks = matches!(s.kind.as_str(), "sound" | "scene");
			if !speaks || s.mute || c.channel(s.channel).is_some_and(|h| h.mute) {
				continue;
			}
			let mut level = c.channel(s.channel).map_or(1.0, |h| h.volume);
			let mut chain = Vec::new();
			let (mut up, mut seen) = (s.meta.as_str(), 0);
			while !up.is_empty() {
				let Some(j) = c.find(up).filter(|_| seen < 64) else { continue 'strips };
				let h = &c.strips[j];
				if h.mute || c.channel(h.channel).is_some_and(|h| h.mute) {
					continue 'strips;
				}
				level *= h.volume * c.channel(h.channel).map_or(1.0, |h| h.volume);
				chain.insert(0, Hold { start: h.start, timing: c.timing(j).clone(), origin: super::number(r3d_core::DefKind::Strip, "meta", &h.params, "origin") });
				(up, seen) = (h.meta.as_str(), seen + 1);
			}
			let source = if s.kind == "scene" {
				if s.scene == scene || depth > 4 || doc.get(s.scene).is_none() {
					continue;
				}
				// a scene filmed by its camera is heard through its speakers
				let inner = Mixer::with(doc, s.scene, rate, base, depth + 1, super::choice(s, "input") == "sequencer");
				if inner.silent() {
					continue;
				}
				for p in &inner.problems {
					super::note(&mut m.problems, p.clone());
				}
				Source::Scene(Box::new(inner), doc.get(s.scene).unwrap().frame_start as f64)
			} else {
				match super::sound_path(doc, s, base).and_then(|p| track(&p)) {
					Ok(t) => Source::Track(t),
					Err(e) => {
						super::note(&mut m.problems, format!("{}: {e:#}", s.name));
						continue;
					}
				}
			};
			// what is inside of a meta strip may run at another speed: only the outermost one lies on the timeline
			let outer = &c.strips[c.outermost(i)];
			let (a, b) = (outer.start, outer.end());
			let own = c.curves(i);
			let find = |n: &str| own.iter().find(|k| k.0.len() == 1 && k.0[0] == n).map(|k| k.1.clone());
			m.voices.push(Voice {
				strip: i,
				range: sample(a)..sample(b),
				chain,
				timing: c.timing(i).clone(),
				source,
				volume: find("volume"),
				pan: find("pan"),
				level,
				stretch: None,
				fx: s.modifiers.iter().map(|_| Fx::default()).collect(),
				moving_fx: own.iter().any(|k| k.0[0] == "modifiers"),
				next: i64::MIN,
				own: (s.start, s.length),
				fps,
			});
		}
		m
	}
	/// Frames per second of the scene.
	pub fn fps(&self) -> f64 {
		self.fps
	}
	pub fn silent(&self) -> bool {
		self.voices.is_empty() && self.space.is_none()
	}
	/// Go to a frame of the scene.
	pub fn seek(&mut self, frame: f64) {
		self.pos = (frame * self.rate as f64 / self.fps).round() as i64;
	}
	/// Frame of the scene the next sample belongs to.
	pub fn frame(&self) -> f64 {
		self.pos as f64 * self.fps / self.rate as f64
	}
	/// The next samples. False when some were not there yet.
	pub fn fill(&mut self, out: &mut [Pair]) -> bool {
		out.fill([0.0; 2]);
		let (mut i, mut ok) = (0, true);
		while i < out.len() {
			// always the same steps, however long the pieces are that somebody asks for
			let n = ((STEP - self.pos.rem_euclid(STEP)) as usize).min(out.len() - i);
			ok &= self.step(&mut out[i..i + n]);
			i += n;
		}
		ok
	}
	fn step(&mut self, out: &mut [Pair]) -> bool {
		let (a, n) = (self.pos, out.len() as i64);
		self.pos += n;
		let per = self.fps / self.rate as f64;
		let mut ok = true;
		for v in &mut self.voices {
			let (from, to) = (v.range.start.max(a), v.range.end.min(a + n));
			if from >= to {
				continue;
			}
			// effects remember: after a jump they hear a little of what was before
			if v.next != from && !v.fx.is_empty() {
				v.fx.iter_mut().for_each(|f| *f = Fx::default());
				let back = (self.rate as i64 / 5).min(from - v.range.start) / STEP * STEP;
				let mut t = vec![[0.0; 2]; STEP as usize];
				for k in 0..back / STEP {
					v.sound(&self.cut, from - back + k * STEP, &mut t, per, self.rate, self.wait, &mut self.room);
				}
			}
			v.next = to;
			let mut tmp = std::mem::take(&mut self.tmp);
			tmp.clear();
			tmp.resize((to - from) as usize, [0.0; 2]);
			ok &= v.sound(&self.cut, from, &mut tmp, per, self.rate, self.wait, &mut self.room);
			let (g0, g1) = (v.gain(&self.cut, from as f64 * per), v.gain(&self.cut, to as f64 * per));
			let s = &self.cut.strips[v.strip];
			let fades = s.fade_in > 0.0 || s.fade_out > 0.0;
			let o = &mut out[(from - a) as usize..(to - a) as usize];
			for (i, (o, x)) in o.iter_mut().zip(&tmp).enumerate() {
				let k = i as f32 / (to - from) as f32;
				let f = if fades { fade(s, v.local((from + i as i64) as f64 * per)) as f32 } else { 1.0 };
				o[0] += x[0] * (g0[0] + (g1[0] - g0[0]) * k) * f;
				o[1] += x[1] * (g0[1] + (g1[1] - g0[1]) * k) * f;
			}
			self.tmp = tmp;
		}
		if let Some(s) = &mut self.space {
			ok &= s.add(a, out, self.rate, self.wait, &mut self.room);
		}
		if let Some(c) = &self.master.1 {
			let (g0, g1) = (r3d_anim::curve::eval(c, a as f64 * per) as f32, r3d_anim::curve::eval(c, (a + n) as f64 * per) as f32);
			out.iter_mut().enumerate().for_each(|(i, o)| { let g = g0 + (g1 - g0) * i as f32 / n as f32; *o = [o[0] * g, o[1] * g] });
		} else if self.master.0 != 1.0 {
			out.iter_mut().for_each(|o| *o = [o[0] * self.master.0, o[1] * self.master.0]);
		}
		ok
	}
}
impl Voice {
	/// Frames after the beginning of the strip at a frame of the scene.
	fn local(&self, t: f64) -> f64 {
		self.chain.iter().fold(t, |t, h| h.origin + h.timing.at(t - h.start)) - self.own.0
	}
	/// What the strip sounds like from sample `from` on, before its volume.
	fn sound(&mut self, c: &Cut, from: i64, out: &mut [Pair], per: f64, rate: u32, wait: bool, room: &mut Vec<Pair>) -> bool {
		let s = &c.strips[self.strip];
		let n = out.len() as i64;
		let (x0, x1) = (self.local(from as f64 * per), self.local((from + n) as f64 * per));
		let mut ok = true;
		let mut source = std::mem::replace(&mut self.source, Source::Nothing);
		match &mut source {
			Source::Track(t) => {
				let q = t.rate as f64 / rate as f64;
				let place = |x: f64| (self.timing.at(x) / self.fps - s.delay as f64) * t.rate as f64;
				let p = place(x0);
				let step = (place(x1) - p) / n as f64;
				if step.abs() < 1e-5 {
					// a still picture makes no sound
					out.fill([0.0; 2]);
				} else if s.keep_pitch && step > 0.0 && (step / q - 1.0).abs() > 1e-3 {
					let begin = self.range.start;
					let mut z = self.stretch.take().unwrap_or_else(|| Stretch::new(rate));
					ok = z.read(t, from - begin, out, q, &|i| place(self.local((begin + i) as f64 * per)), wait, room);
					self.stretch = Some(z);
				} else {
					ok = grab(t, p + 1e-4, step, out, wait, room);
				}
			}
			Source::Scene(m, first) => {
				let f = |x: f64| *first + self.timing.at(x) / self.fps * m.fps;
				let (a, b) = (f(x0), f(x1));
				let pace = (b - a) * m.rate as f64 / m.fps / n as f64;
				if (pace - 1.0).abs() < 1e-3 {
					let p = (a * m.rate as f64 / m.fps + 1e-4).round() as i64;
					if (p - m.pos).abs() > 1 {
						m.pos = p;
					}
					m.wait = wait;
					ok = m.fill(out);
				} else {
					out.fill([0.0; 2]);
				}
			}
			Source::Nothing => {}
		}
		self.source = source;
		if !self.chain.is_empty() && (x0.min(x1) < 0.0 || x0.max(x1) > self.own.1) {
			for (i, o) in out.iter_mut().enumerate() {
				let x = x0 + (x1 - x0) * i as f64 / n as f64;
				if x < 0.0 || x >= self.own.1 {
					*o = [0.0; 2];
				}
			}
		}
		if !self.fx.is_empty() {
			let now = if self.moving_fx { Some(c.strip(self.strip, from as f64 * per)) } else { None };
			let list = now.as_ref().map_or(&s.modifiers, |s| &s.modifiers);
			for (f, m) in self.fx.iter_mut().zip(list).filter(|m| m.1.show_render) {
				f.run(m, rate, out);
			}
		}
		ok
	}
	fn gain(&self, c: &Cut, t: f64) -> Pair {
		let s = &c.strips[self.strip];
		let v = self.volume.as_ref().map_or(s.volume, |c| r3d_anim::curve::eval(c, t) as f32).max(0.0) * self.level;
		let p = self.pan.as_ref().map_or(s.pan, |c| r3d_anim::curve::eval(c, t) as f32).clamp(-1.0, 1.0);
		[v * (1.0 - p).min(1.0), v * (1.0 + p).min(1.0)]
	}
}
/// All samples of a range of frames, left and right side by side.
pub fn sound(doc: &Document, range: Range<f64>, rate: u32, base: Option<&Path>) -> (Vec<f32>, Vec<String>) {
	pour(Mixer::new(doc, doc.scene, rate, base), range)
}
/// Everything a mixer has to say from one frame to another.
pub fn pour(mut m: Mixer, range: Range<f64>) -> (Vec<f32>, Vec<String>) {
	let rate = m.rate;
	m.seek(range.start);
	let n = ((range.end * rate as f64 / m.fps).round() as i64 - m.pos).max(0) as usize;
	let mut v = vec![[0.0; 2]; n];
	m.fill(&mut v);
	(v.into_iter().flatten().collect(), m.problems)
}
