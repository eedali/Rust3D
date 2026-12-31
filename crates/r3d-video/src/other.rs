//! Films outside Windows: the programs `ffmpeg` and `ffprobe` (5.1 or newer), which the person installs. They run beside this one;
//! pictures go through pipes as NV12, sound as numbers. Nothing of them is built in.
use crate::{Codec, Frame, Info, Options, rate, yuv};
use anyhow::{Context, Result, anyhow, bail};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, LazyLock};
use std::thread::JoinHandle;

fn missing(e: std::io::Error) -> anyhow::Error {
	if e.kind() == ErrorKind::NotFound {
		return anyhow!("films and this kind of sound need the program ffmpeg; install it, or use numbered pictures and WAV, FLAC or Ogg");
	}
	anyhow!("ffmpeg: {e}")
}
/// Where `ffmpeg` or `ffprobe` is. A program opened from the Finder gets a short PATH without the folders of Homebrew and MacPorts,
/// so on macOS the usual ones are looked through after it.
fn program(name: &str) -> PathBuf {
	if !cfg!(target_os = "macos") {
		return name.into();
	}
	let path = std::env::var_os("PATH").unwrap_or_default();
	find(name, std::env::split_paths(&path).chain(["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"].map(PathBuf::from)))
}
/// The first folder that has it, or the name alone.
fn find(name: &str, mut folders: impl Iterator<Item = PathBuf>) -> PathBuf {
	folders.find_map(|d| Some(d.join(name)).filter(|p| p.is_file())).unwrap_or_else(|| name.into())
}
/// Has the person installed it?
#[cfg(target_os = "macos")]
pub fn there() -> bool {
	static THERE: LazyLock<bool> = LazyLock::new(|| ["ffmpeg", "ffprobe"].iter().all(|p| Command::new(program(p)).arg("-version").stdin(Stdio::null()).output().is_ok_and(|o| o.status.success())));
	*THERE
}
/// A name that is a file and nothing else, whatever is in it.
fn file(p: &Path) -> Result<std::ffi::OsString> {
	let mut s = std::ffi::OsString::from("file:");
	s.push(std::path::absolute(p)?);
	Ok(s)
}
fn ffmpeg(level: &str) -> Command {
	let mut c = Command::new(program("ffmpeg"));
	c.args(["-hide_banner", "-nostdin", "-nostats", "-y", "-loglevel", level]);
	c
}
/// Reads a file, and only files: a list of parts must not fetch anything from elsewhere.
fn source(c: &mut Command, p: &Path) -> Result<()> {
	c.args(["-protocol_whitelist", "file,pipe,crypto,data", "-i"]).arg(file(p)?);
	Ok(())
}

/// A program at work. It ends with this value.
struct Run {
	child: Child,
	listen: Option<JoinHandle<()>>,
	said: Arc<Mutex<Vec<String>>>,
}
impl Run {
	/// `times` gets the time of every picture that is on its way.
	fn new(mut c: Command, times: Option<Sender<f64>>) -> Result<Run> {
		let mut child = c.stderr(Stdio::piped()).spawn().map_err(missing)?;
		let err = child.stderr.take().context("ffmpeg: no messages")?;
		let said = Arc::new(Mutex::new(Vec::new()));
		let to = said.clone();
		let listen = std::thread::spawn(move || {
			let mut base = 0.0;
			let mut r = BufReader::new(err);
			let mut l = Vec::new();
			while r.read_until(b'\n', &mut l).is_ok_and(|n| n > 0) {
				let s = String::from_utf8_lossy(&l).trim().to_string();
				l.clear();
				if let Some((_, s)) = s.split_once("showinfo").filter(|_| times.is_some()) {
					if let Some((a, b)) = s.split_once("config in time_base:").and_then(|x| x.1.split(',').next()?.trim().split_once('/')) {
						base = a.parse().unwrap_or(0.0) / b.parse().unwrap_or(1.0f64).max(1.0);
					} else if let Some(t) = s.split_once(" pts:").and_then(|x| x.1.split_whitespace().next()?.parse::<f64>().ok())
						&& let Some(to) = &times
					{
						_ = to.send(t * base);
					}
				} else if !s.is_empty() {
					let mut l = to.lock();
					if l.len() > 20 {
						l.remove(0);
					}
					l.push(s);
				}
			}
		});
		Ok(Run { child, listen: Some(listen), said })
	}
	fn feed(&mut self, b: &[u8]) -> Result<()> {
		let r = self.child.stdin.as_mut().context("ffmpeg has ended")?.write_all(b);
		if r.is_err() {
			self.end()?;
			bail!("ffmpeg has ended");
		}
		Ok(())
	}
	/// Wait until it is done with what it got.
	fn end(&mut self) -> Result<()> {
		drop(self.child.stdin.take());
		let s = self.child.wait()?;
		if let Some(l) = self.listen.take() {
			_ = l.join();
		}
		if !s.success() {
			bail!("ffmpeg: {}", self.said.lock().last().map_or_else(|| s.to_string(), Clone::clone));
		}
		Ok(())
	}
}
impl Drop for Run {
	fn drop(&mut self) {
		_ = self.child.kill();
		_ = self.child.wait();
	}
}

// ---- writing
/// An encoder: what comes before the input, and what after it.
type Encoder = (Vec<String>, Vec<String>);
fn words(s: &str) -> Vec<String> {
	s.split_whitespace().map(Into::into).collect()
}
/// All that may be there, the best first.
fn encoders(codec: Codec, hardware: bool, q: u32, rate: u64) -> Vec<Encoder> {
	// 90 is hard to tell from the original, 50 still fine to look at
	let crf = (51.0 - q as f64 * 0.39).round() as u32;
	let (n, x, tag) = if codec == Codec::Hevc { ("hevc", "libx265", "-tag:v hvc1") } else { ("h264", "libx264", "-profile:v high") };
	let mut l = Vec::new();
	if hardware {
		l.push((Vec::new(), words(&format!("-c:v {n}_nvenc -preset p5 -rc vbr -cq {crf} -b:v 0 {tag}"))));
		l.push((words("-vaapi_device /dev/dri/renderD128"), words(&format!("-vf format=nv12,hwupload -c:v {n}_vaapi -rc_mode CQP -qp {crf} {tag}"))));
	}
	let quiet = if codec == Codec::Hevc { "-x265-params log-level=error" } else { "" };
	l.push((Vec::new(), words(&format!("-pix_fmt yuv420p -c:v {x} -preset fast -crf {crf} {quiet} {tag}"))));
	if codec == Codec::H264 {
		// what some systems have instead, for the patents
		l.push((Vec::new(), words(&format!("-pix_fmt yuv420p -c:v libopenh264 -b:v {rate}"))));
	}
	l
}
fn pictures(c: &mut Command, w: usize, h: usize, fps: (u32, u32)) {
	const COLOURS: [&str; 8] = ["-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"];
	c.args(["-f", "rawvideo", "-pix_fmt", "nv12", "-video_size", &format!("{w}x{h}"), "-framerate", &format!("{}/{}", fps.0, fps.1)]).args(COLOURS).args(["-i", "pipe:0"]).args(COLOURS);
}
/// The first encoder that takes pictures of this size. Asked once: cards refuse some sizes, and some are named but not there.
fn encoder(codec: Codec, hardware: bool, w: usize, h: usize, q: u32, rate: u64) -> Result<Encoder> {
	static KNOWN: LazyLock<Mutex<HashMap<(bool, bool, usize, usize), usize>>> = LazyLock::new(Default::default);
	let l = encoders(codec, hardware, q, rate);
	let k = (codec == Codec::Hevc, hardware, w, h);
	if let Some(i) = KNOWN.lock().get(&k) {
		return Ok(l[*i].clone());
	}
	let mut why = anyhow!("no encoder");
	for (i, e) in l.iter().enumerate() {
		let mut c = ffmpeg("error");
		c.args(&e.0);
		pictures(&mut c, w, h, (25, 1));
		c.args(&e.1).args(["-f", "null", "-"]).stdin(Stdio::piped()).stdout(Stdio::null());
		let mut r = Run::new(c, None)?;
		match r.feed(&vec![128; w * h * 3 / 2]).and_then(|()| r.end()) {
			Ok(()) => {
				KNOWN.lock().insert(k, i);
				return Ok(e.clone());
			}
			Err(e) => why = e,
		}
	}
	Err(why)
}

/// Writes a film picture by picture.
pub struct Writer {
	path: PathBuf,
	video: Run,
	/// where pictures and sound wait until both are complete; without sound the pictures are the film
	parts: Option<[PathBuf; 2]>,
	audio: Option<Run>,
	sound: Option<(u32, u32)>,
	size: (usize, usize),
}
impl Writer {
	pub fn create(path: &Path, w: usize, h: usize, fps: f64, o: &Options) -> Result<Writer> {
		let r = rate(fps);
		Self::with_steps(path, w, h, fps, o, 2 * r.0 / r.1)
	}
	/// A film that can be entered at every `gop`th picture: small numbers make large files that jump quickly.
	pub fn with_steps(path: &Path, w: usize, h: usize, fps: f64, o: &Options, gop: u32) -> Result<Writer> {
		static COUNT: AtomicU32 = AtomicU32::new(0);
		let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
		std::fs::create_dir_all(dir)?;
		let name = path.file_name().context("a film needs a name")?.to_string_lossy();
		let part = |s: &str| dir.join(format!(".{name}.{}-{}.{s}", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
		let parts = o.sound.is_some().then(|| [part("video"), part("sound")]);
		let video = Self::begin(parts.as_ref().map_or(path, |p| &p[0]), w, h, fps, o, gop).with_context(|| format!("film {} of {w} x {h}", path.display()))?;
		Ok(Writer { path: path.into(), video, parts, audio: None, sound: o.sound, size: (w, h) })
	}
	fn begin(to: &Path, w: usize, h: usize, fps: f64, o: &Options, gop: u32) -> Result<Run> {
		let fps = rate(fps);
		let (ew, eh) = (w.next_multiple_of(2), h.next_multiple_of(2));
		let q = o.quality.clamp(1, 100);
		// bits per pixel for encoders without a setting for quality
		let bits = ((ew * eh) as f64 * fps.0 as f64 / fps.1 as f64 * 0.02 * (q as f64 / 22.0).exp()).clamp(2e5, 2.4e8);
		let e = encoder(o.codec, o.hardware, ew, eh, q, bits as u64)?;
		let mut c = ffmpeg("error");
		c.args(&e.0);
		pictures(&mut c, ew, eh, fps);
		c.args(&e.1).args(["-bf", "0", "-g", &gop.max(1).to_string(), "-f", "mp4"]).arg(file(to)?).stdin(Stdio::piped()).stdout(Stdio::null());
		Run::new(c, None)
	}
	/// The next picture, RGB rows from the top.
	pub fn frame(&mut self, rgb: &[u8]) -> Result<()> {
		let (w, h) = self.size;
		if rgb.len() != w * h * 3 {
			bail!("a picture of {} bytes in a film of {w} x {h}", rgb.len());
		}
		self.video.feed(&yuv::from_rgb(rgb, w, h, yuv::BT709))
	}
	/// More sound, channels side by side.
	pub fn sound(&mut self, v: &[f32]) -> Result<()> {
		let ((rate, channels), Some(parts)) = (self.sound.context("this film was made without sound")?, &self.parts) else { return Ok(()) };
		if v.is_empty() {
			return Ok(());
		}
		// a program of its own: one that waits for sound would hold up the pictures, and the other way round
		let a = match &mut self.audio {
			Some(a) => a,
			None => {
				let mut c = ffmpeg("error");
				c.args(["-f", "f32le", "-ar", &rate.to_string(), "-ac", &channels.to_string(), "-i", "pipe:0", "-c:a", "aac", "-b:a", "192k", "-f", "mp4"]).arg(file(&parts[1])?);
				c.stdin(Stdio::piped()).stdout(Stdio::null());
				self.audio.insert(Run::new(c, None)?)
			}
		};
		let b: Vec<u8> = v.iter().flat_map(|s| s.clamp(-1.0, 1.0).to_le_bytes()).collect();
		a.feed(&b)
	}
	pub fn finish(mut self) -> Result<()> {
		let mut end = || -> Result<()> {
			self.video.end()?;
			let Some([v, a]) = &self.parts else { return Ok(()) };
			let Some(s) = &mut self.audio else { return Ok(std::fs::rename(v, &self.path)?) };
			s.end()?;
			let mut c = ffmpeg("error");
			source(&mut c, v)?;
			source(&mut c, a)?;
			c.args(["-map", "0:v", "-map", "1:a", "-c", "copy", "-f", "mp4"]).arg(file(&self.path)?).stdin(Stdio::null()).stdout(Stdio::null());
			Run::new(c, None)?.end()
		};
		end().context("finishing the film")
	}
}
impl Drop for Writer {
	fn drop(&mut self) {
		for p in self.parts.iter().flatten() {
			_ = std::fs::remove_file(p);
		}
	}
}

// ---- what is in a file
/// The streams of a file, each with its properties, and the properties of the whole.
#[derive(Default)]
struct Probe {
	streams: Vec<HashMap<String, String>>,
	format: HashMap<String, String>,
}
fn number(m: &HashMap<String, String>, k: &str) -> Option<f64> {
	let s = m.get(k)?;
	let v = match s.split_once('/') {
		Some((a, b)) => a.parse::<f64>().ok()? / b.parse::<f64>().ok()?,
		None => s.parse().ok()?,
	};
	v.is_finite().then_some(v)
}
fn ffprobe(p: &Path, args: &[&str]) -> Result<String> {
	let o = Command::new(program("ffprobe")).args(["-v", "error", "-protocol_whitelist", "file,crypto,data"]).args(args).arg(file(p)?).stdin(Stdio::null()).output().map_err(missing)?;
	if !o.status.success() {
		let e = String::from_utf8_lossy(&o.stderr);
		return Err(anyhow!("{}", e.lines().last().unwrap_or("ffprobe")).context(format!("{} is no film this computer can read", p.display())));
	}
	Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}
fn probe(p: &Path) -> Result<Probe> {
	let what = "stream=codec_type,width,height,pix_fmt,color_space,avg_frame_rate,r_frame_rate,sample_rate,channels,start_time:stream_disposition=attached_pic:stream_side_data=rotation:format=format_name,duration,start_time";
	let mut r = Probe::default();
	for l in ffprobe(p, &["-show_entries", what, "-of", "flat"])?.lines() {
		let Some((k, v)) = l.split_once('=') else { continue };
		let v = v.trim_matches('"').to_string();
		if let Some(k) = k.strip_prefix("format.") {
			r.format.insert(k.into(), v);
		} else if let Some((i, k)) = k.strip_prefix("streams.stream.").and_then(|k| k.split_once('.')) {
			let i: usize = i.parse().unwrap_or(0);
			if r.streams.len() <= i {
				r.streams.resize_with(i + 1, Default::default);
			}
			// `side_data_list.side_data.0.rotation` and the like
			r.streams[i].insert(k.rsplit('.').next().unwrap_or(k).into(), v);
		}
	}
	Ok(r)
}
impl Probe {
	/// Number of the first stream of a kind. The cover of a song is no film.
	fn first(&self, kind: &str) -> Option<usize> {
		self.streams.iter().position(|s| s.get("codec_type").is_some_and(|k| k == kind) && s.get("attached_pic").is_none_or(|a| a != "1"))
	}
	fn video(&self) -> Result<usize> {
		self.first("video").context("there is no picture in this file")
	}
	fn start(&self) -> f64 {
		number(&self.format, "start_time").unwrap_or(0.0)
	}
	fn fps(&self, i: usize) -> f64 {
		let g = |k| number(&self.streams[i], k).filter(|f| *f > 0.0);
		match (g("avg_frame_rate"), g("r_frame_rate")) {
			// the mean of a few pictures is a little off
			(Some(a), Some(r)) if (a / r - 1.0).abs() < 0.01 => r,
			(Some(a), _) => a,
			(None, r) => r.unwrap_or(30.0),
		}
	}
	/// When the first picture is there. Files that are cut or sent begin at any time, pictures a little after the sound.
	fn begin(&self, i: usize) -> f64 {
		let a = self.start();
		number(&self.streams[i], "start_time").filter(|v| (v - a).abs() * self.fps(i) < 1.5).unwrap_or(a)
	}
	fn sound(&self) -> Option<(u32, u32)> {
		let s = &self.streams[self.first("audio")?];
		Some((number(s, "sample_rate")? as u32, number(s, "channels")? as u32)).filter(|s| s.0 > 0 && s.1 > 0)
	}
}

// ---- reading
/// Pictures on their way, and their times.
struct Stream {
	out: ChildStdout,
	times: Receiver<f64>,
	run: Run,
}
/// Reads pictures of a film at any time.
pub struct Reader {
	path: PathBuf,
	pub info: Info,
	stream: Option<Stream>,
	index: usize,
	rgb: bool,
	/// has no list of places where it can be entered
	loose: bool,
	/// time the file calls its beginning, and that of the first picture
	begin: (f64, f64),
	matrix: yuv::Matrix,
	/// time of the picture read last
	last: f64,
}
impl Reader {
	pub fn open(path: &Path) -> Result<Reader> {
		let p = probe(path)?;
		let i = p.video()?;
		let s = &p.streams[i];
		let size = |k| number(s, k).filter(|v| *v > 0.0).map(|v| v as usize).context("there is no picture in this file");
		let (mut width, mut height) = (size("width")?, size("height")?);
		// telephones write lying pictures and how to turn them
		if number(s, "rotation").is_some_and(|r| (r.abs() - 90.0).abs() < 1.0 || (r.abs() - 270.0).abs() < 1.0) {
			(width, height) = (height, width);
		}
		let rgb = s.get("pix_fmt").is_some_and(|f| ["rgb", "bgr", "gbr", "argb", "abgr", "0rgb", "0bgr", "pal8", "x2rgb", "x2bgr"].iter().any(|k| f.starts_with(k)));
		let matrix = match s.get("color_space").map_or("", String::as_str) {
			_ if rgb => yuv::BT709,
			"bt470bg" | "smpte170m" | "fcc" => yuv::BT601,
			"" | "unknown" | "unspecified" | "reserved" if height < 720 => yuv::BT601,
			_ => yuv::BT709,
		};
		let info = Info { width, height, fps: p.fps(i), duration: number(&p.format, "duration").unwrap_or(0.0), sound: p.sound() };
		Ok(Reader { path: path.into(), info, stream: None, index: i, rgb, loose: p.format.get("format_name").is_some_and(|f| f.starts_with("mpeg")), begin: (p.start(), p.begin(i)), matrix, last: -1.0 })
	}
	fn size(&self) -> (usize, usize) {
		(self.info.width.next_multiple_of(2), self.info.height.next_multiple_of(2))
	}
	/// Pictures come from time `t` on; with `one` a single one, the nearest before it that needs no other.
	fn jump(&mut self, t: f64, one: bool) -> Result<()> {
		(self.stream, self.last) = (None, -1.0);
		let mut c = ffmpeg("info");
		// more of them have to be filled before the first picture is out
		let n = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
		c.args(["-copyts", "-threads", &n.to_string()]);
		if one {
			c.args(["-noaccurate_seek", "-skip_frame", "nokey"]);
		}
		let mut t = t + self.begin.1 - self.begin.0;
		let mut cut = String::new();
		if self.loose && !one && t > 0.0 {
			// it would begin in the middle, and show nothing until a picture comes that needs no other
			cut = format!("trim=start={:.6},", t + self.begin.0);
			t -= 10.0;
		}
		if t > 0.0 {
			c.args(["-ss", &format!("{t:.6}")]);
		}
		source(&mut c, &self.path)?;
		let (w, h) = self.size();
		let to = if self.rgb { ":out_color_matrix=bt709" } else { "" };
		c.args(["-map", &format!("0:{}", self.index), "-vf", &format!("{cut}scale={w}:{h}:out_range=tv{to},format=nv12,showinfo=checksum=0"), "-fps_mode", "passthrough"]);
		if one {
			c.args(["-frames:v", "1"]);
		}
		c.args(["-f", "rawvideo", "pipe:1"]).stdin(Stdio::null()).stdout(Stdio::piped());
		let (to, times) = channel();
		let mut run = Run::new(c, Some(to))?;
		let out = run.child.stdout.take().context("ffmpeg: no pictures")?;
		self.stream = Some(Stream { out, times, run });
		Ok(())
	}
	fn sample(&mut self) -> Result<Option<(f64, Vec<u8>)>> {
		let (w, h) = self.size();
		if self.stream.is_none() {
			self.jump(0.0, false)?;
		}
		let Some(s) = &mut self.stream else { return Ok(None) };
		let mut b = Vec::with_capacity(w * h * 3 / 2);
		(&mut s.out).take((w * h * 3 / 2) as u64).read_to_end(&mut b)?;
		if b.len() < w * h * 3 / 2 {
			// a damaged film ends where it is damaged; one that shows nothing at all is a mistake
			if let Err(e) = s.run.end()
				&& self.last < 0.0
			{
				return Err(e.context(format!("{} is no film this computer can read", self.path.display())));
			}
			return Ok(None);
		}
		let step = 1.0 / self.info.fps;
		self.last = s.times.recv().map_or(self.last.max(-step) + step, |t| (t - self.begin.1).max(0.0));
		Ok(Some((self.last, b)))
	}
	fn picture(&self, b: &[u8]) -> Vec<u8> {
		let (w, h) = self.size();
		yuv::to_rgb(&b[..w * h], &b[w * h..], w, self.info.width, self.info.height, self.matrix)
	}
	fn frame(&self, b: &[u8]) -> Frame {
		let (w, h) = self.size();
		Frame::new(&b[..w * h], &b[w * h..], w, self.info.width, self.info.height, self.matrix)
	}
	/// The last picture of all, for places behind the end.
	fn tail(&mut self) -> Result<Option<(f64, Vec<u8>)>> {
		for back in [1.0, 10.0, f64::MAX] {
			self.jump((self.info.duration - back).max(0.0), false)?;
			let mut best = None;
			while let Some(s) = self.sample()? {
				best = Some(s);
			}
			if best.is_some() || back >= self.info.duration {
				return Ok(best);
			}
		}
		Ok(None)
	}
	/// The next picture and its time in seconds.
	#[allow(clippy::should_implement_trait)]
	pub fn next(&mut self) -> Result<Option<(f64, Vec<u8>)>> {
		Ok(self.sample()?.map(|(t, b)| (t, self.picture(&b))))
	}
	/// The picture shown at a time.
	pub fn at(&mut self, t: f64) -> Result<Option<(f64, Vec<u8>)>> {
		let step = 1.0 / self.info.fps.max(1.0);
		let t = t.clamp(0.0, (self.info.duration - step * 0.5).max(0.0));
		// going on is quicker than jumping
		if self.last < 0.0 || t < self.last + step * 0.25 || t > self.last + 1.0 {
			self.jump(t - step * 0.75, false)?;
		}
		let mut best = None;
		while let Some((at, b)) = self.sample()? {
			let enough = at + step * 0.75 > t;
			best = Some((at, b));
			if enough {
				break;
			}
		}
		if best.is_none() {
			best = self.tail()?;
		}
		Ok(best.map(|(t, b)| (t, self.picture(&b))))
	}
	/// Number of the picture read last.
	pub fn index(&self) -> Option<i64> {
		(self.last >= 0.0).then(|| (self.last * self.info.fps).round() as i64)
	}
	/// Read on, or jump, to picture `n`. `seen` gets it, and those on the way from number `from` on. False when the film
	/// ends before it; the last picture was seen then.
	pub fn to(&mut self, n: i64, from: i64, seen: &mut dyn FnMut(i64, Frame)) -> Result<bool> {
		let fps = self.info.fps.max(1.0);
		// going on is quicker than jumping
		if self.index().is_none_or(|i| i >= n || (n - i) as f64 > fps * 1.5) {
			self.jump((from.min(n) as f64 - 0.25) / fps, false)?;
		}
		let (mut late, mut any) = (None, false);
		while let Some((at, b)) = self.sample()? {
			let i = (at * fps).round() as i64;
			if i < n && i < from {
				late = Some((at, b));
				continue;
			}
			(late, any) = (None, true);
			seen(i.min(n), self.frame(&b));
			if i >= n {
				return Ok(true);
			}
		}
		if late.is_none() && !any {
			late = self.tail()?;
		}
		if let Some((at, b)) = late {
			seen((at * fps).round() as i64, self.frame(&b));
		}
		Ok(false)
	}
	/// The nearest picture before a time that can be reached at once, for small previews.
	pub fn near(&mut self, t: f64) -> Result<Option<Frame>> {
		self.jump(if self.loose { t - 1.0 } else { t }, true)?;
		let mut s = self.sample()?;
		if s.is_none() && self.loose {
			self.jump(t, false)?;
			s = self.sample()?;
		}
		if s.is_none() {
			s = self.tail()?;
		}
		// nothing follows it
		(self.stream, self.last) = (None, -1.0);
		Ok(s.map(|s| self.frame(&s.1)))
	}
	/// Seconds until the last picture vanishes. The sound of a film, and so the film as a whole, is often a little longer.
	/// Nothing is decoded.
	pub fn end(path: &Path) -> Result<f64> {
		let p = probe(path)?;
		let i = p.video()?;
		let long = p.start() + number(&p.format, "duration").unwrap_or(0.0);
		let which = i.to_string();
		// some files cannot be entered so late: from the beginning then
		for from in [Some((long - 0.5).max(0.0)), None] {
			let place = from.map(|f| format!("{f:.3}%"));
			let mut a = vec!["-select_streams", &which, "-show_entries", "packet=pts_time", "-of", "csv=p=0"];
			if let Some(p) = &place {
				a.extend(["-read_intervals", p]);
			}
			let t = ffprobe(path, &a)?.lines().filter_map(|l| l.trim_matches(',').parse::<f64>().ok()).fold(f64::MIN, f64::max);
			if t > f64::MIN {
				return Ok((t - p.begin(i)).max(0.0) + 1.0 / p.fps(i));
			}
		}
		Ok(0.0)
	}
	/// All the sound of a file (films, and MP3, WAV, AAC, FLAC): samples per second, channels, samples side by side.
	pub fn sound(path: &Path) -> Result<Option<(u32, u32, Vec<f32>)>> {
		let Some(mut s) = Sound::open(path)? else { return Ok(None) };
		let mut out = Vec::new();
		while let Some(v) = s.next()? {
			out.extend(v);
		}
		Ok(Some((s.rate, s.channels, out)))
	}
}

/// Reads the sound of a film or a sound file piece by piece.
pub struct Sound {
	run: Run,
	out: ChildStdout,
	pub rate: u32,
	pub channels: u32,
	/// seconds, as the file claims
	pub duration: f64,
	any: bool,
}
impl Sound {
	pub fn open(path: &Path) -> Result<Option<Sound>> {
		let p = probe(path)?;
		let (Some(i), Some((rate, channels))) = (p.first("audio"), p.sound()) else { return Ok(None) };
		let mut c = ffmpeg("error");
		source(&mut c, path)?;
		// a sound that begins later than its film gets silence in front, one that begins earlier is cut
		c.args(["-map", &format!("0:{i}"), "-af", "aresample=async=1:first_pts=0", "-ar", &rate.to_string(), "-ac", &channels.to_string(), "-f", "f32le", "pipe:1"]);
		c.stdin(Stdio::null()).stdout(Stdio::piped());
		let mut run = Run::new(c, None)?;
		let out = run.child.stdout.take().context("ffmpeg: no sound")?;
		Ok(Some(Sound { run, out, rate, channels, duration: number(&p.format, "duration").unwrap_or(0.0), any: false }))
	}
	/// More samples, channels side by side; None at the end.
	#[allow(clippy::should_implement_trait)]
	pub fn next(&mut self) -> Result<Option<Vec<f32>>> {
		let block = 4 * self.channels as usize;
		let mut b = Vec::with_capacity(8192 * block);
		(&mut self.out).take((8192 * block) as u64).read_to_end(&mut b)?;
		b.truncate(b.len() / block * block);
		if b.is_empty() {
			let r = self.run.end();
			return if self.any { Ok(None) } else { r.map(|()| None) };
		}
		self.any = true;
		Ok(Some(b.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect()))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn a_program_is_found_beside_the_path() {
		let d = std::env::temp_dir().join(format!("r3d-find-{}", std::process::id()));
		let (a, b, c) = (d.join("a"), d.join("b"), d.join("c"));
		// a folder of that name is no program
		std::fs::create_dir_all(a.join("ffmpeg")).unwrap();
		for x in [&b, &c] {
			std::fs::create_dir_all(x).unwrap();
			std::fs::write(x.join("ffmpeg"), "").unwrap();
		}
		assert_eq!(find("ffmpeg", [a.clone(), b.clone(), c].into_iter()), b.join("ffmpeg"));
		assert_eq!(find("ffmpeg", [a].into_iter()), PathBuf::from("ffmpeg"));
		std::fs::remove_dir_all(d).unwrap();
	}
}
