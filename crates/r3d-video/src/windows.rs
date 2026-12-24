//! Media Foundation. Every call into it is unsafe only because it is foreign; pointers never outlive the call.
#![allow(unsafe_code)]
use crate::{Codec, Frame, Info, Options, rate, yuv};
use anyhow::{Context, Result, anyhow, bail};
use std::path::Path;
use std::sync::OnceLock;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{GUID, HSTRING};

const SECOND: i64 = 10_000_000;
const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

fn start() -> Result<()> {
	static UP: OnceLock<Result<(), String>> = OnceLock::new();
	// SAFETY: plain start-up calls; a thread that already has another COM mode keeps it
	unsafe {
		let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
		UP.get_or_init(|| MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(|e| e.to_string())).clone().map_err(|e| anyhow!("Media Foundation: {e}"))
	}
}
fn attributes(n: u32) -> Result<IMFAttributes> {
	let mut a = None;
	// SAFETY: writes one interface pointer
	unsafe { MFCreateAttributes(&mut a, n)? };
	a.context("attributes")
}
fn pair(a: u32, b: u32) -> u64 {
	(a as u64) << 32 | b as u64
}
fn video_type(sub: &GUID, w: usize, h: usize, fps: (u32, u32)) -> Result<IMFMediaType> {
	// SAFETY: setters copy their values
	unsafe {
		let t = MFCreateMediaType()?;
		t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
		t.SetGUID(&MF_MT_SUBTYPE, sub)?;
		t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
		t.SetUINT64(&MF_MT_FRAME_SIZE, pair(w as u32, h as u32))?;
		t.SetUINT64(&MF_MT_FRAME_RATE, pair(fps.0, fps.1))?;
		t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
		t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
		t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
		t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
		t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
		Ok(t)
	}
}
fn sound_type(sub: &GUID, rate: u32, channels: u32, bits: u32) -> Result<IMFMediaType> {
	// SAFETY: setters copy their values
	unsafe {
		let t = MFCreateMediaType()?;
		t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
		t.SetGUID(&MF_MT_SUBTYPE, sub)?;
		t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
		t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels)?;
		t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, bits)?;
		Ok(t)
	}
}
fn sample(data: &[u8], at: i64, long: i64) -> Result<IMFSample> {
	// SAFETY: the buffer is as long as `data`, and is unlocked before anyone else sees it
	unsafe {
		let b = MFCreateMemoryBuffer(data.len() as u32)?;
		let mut p = std::ptr::null_mut();
		b.Lock(&mut p, None, None)?;
		std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
		b.Unlock()?;
		b.SetCurrentLength(data.len() as u32)?;
		let s = MFCreateSample()?;
		s.AddBuffer(&b)?;
		s.SetSampleTime(at)?;
		s.SetSampleDuration(long)?;
		Ok(s)
	}
}

/// Writes a film picture by picture.
pub struct Writer {
	sink: IMFSinkWriter,
	video: u32,
	audio: Option<(u32, u32, u32)>,
	size: (usize, usize),
	fps: (u32, u32),
	frames: i64,
	heard: i64,
}
// SAFETY: the sink writer may be used from any thread, one at a time
unsafe impl Send for Writer {}
impl Writer {
	pub fn create(path: &Path, w: usize, h: usize, fps: f64, o: &Options) -> Result<Writer> {
		let r = rate(fps);
		Self::with_steps(path, w, h, fps, o, 2 * r.0 / r.1)
	}
	/// A film that can be entered at every `gop`th picture: small numbers make large files that jump quickly.
	pub fn with_steps(path: &Path, w: usize, h: usize, fps: f64, o: &Options, gop: u32) -> Result<Writer> {
		start()?;
		if let Some(d) = path.parent() {
			std::fs::create_dir_all(d)?;
		}
		match Self::begin(path, w, h, fps, o, gop) {
			// older cards take only some sizes
			Err(_) if o.hardware => Self::begin(path, w, h, fps, &Options { hardware: false, ..o.clone() }, gop),
			r => r,
		}
		.with_context(|| {
			let hint = if w.min(h) < 64 { ": every side needs 64 pixels or more" } else if w.max(h) > 4096 && o.codec == Codec::H264 { ": H.264 goes up to 4096 pixels, take HEVC" } else { "" };
			format!("film {} of {w} x {h}{hint}", path.display())
		})
	}
	fn begin(path: &Path, w: usize, h: usize, fps: f64, o: &Options, gop: u32) -> Result<Writer> {
		let fps = rate(fps);
		let (ew, eh) = (w.next_multiple_of(2), h.next_multiple_of(2));
		// SAFETY: foreign calls with values that live as long as the call
		unsafe {
			let a = attributes(3)?;
			a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, o.hardware as u32)?;
			a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
			a.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
			let name = std::path::absolute(path)?;
			let sink = MFCreateSinkWriterFromURL(&HSTRING::from(name.as_os_str()), None, &a)?;
			let out = video_type(if o.codec == Codec::Hevc { &MFVideoFormat_HEVC } else { &MFVideoFormat_H264 }, ew, eh, fps)?;
			let q = o.quality.clamp(1, 100);
			// bits per pixel for encoders that ignore the quality setting
			let bpp = 0.02 * (q as f64 / 22.0).exp();
			out.SetUINT32(&MF_MT_AVG_BITRATE, ((ew * eh) as f64 * fps.0 as f64 / fps.1 as f64 * bpp).clamp(2e5, 2.4e8) as u32)?;
			if o.codec == Codec::H264 {
				out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
			}
			let video = sink.AddStream(&out)?;
			let input = video_type(&MFVideoFormat_NV12, ew, eh, fps)?;
			input.SetUINT32(&MF_MT_DEFAULT_STRIDE, ew as u32)?;
			let e = attributes(5)?;
			e.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0)?;
			e.SetUINT32(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_Quality.0 as u32)?;
			e.SetUINT32(&CODECAPI_AVEncCommonQuality, q)?;
			e.SetUINT32(&CODECAPI_AVEncMPVGOPSize, gop.max(1))?;
			sink.SetInputMediaType(video, &input, &e)?;
			let mut audio = None;
			if let Some((rate, channels)) = o.sound {
				let t = sound_type(&MFAudioFormat_AAC, rate, channels, 16)?;
				t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 24000)?;
				let i = sink.AddStream(&t).context("AAC takes 44100 or 48000 samples per second and 1, 2 or 6 channels")?;
				let t = sound_type(&MFAudioFormat_PCM, rate, channels, 16)?;
				t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, channels * 2)?;
				t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, rate * channels * 2)?;
				sink.SetInputMediaType(i, &t, None)?;
				audio = Some((i, rate, channels));
			}
			sink.BeginWriting()?;
			Ok(Writer { sink, video, audio, size: (w, h), fps, frames: 0, heard: 0 })
		}
	}
	/// The next picture, RGB rows from the top.
	pub fn frame(&mut self, rgb: &[u8]) -> Result<()> {
		let (w, h) = self.size;
		if rgb.len() != w * h * 3 {
			bail!("a picture of {} bytes in a film of {w} x {h}", rgb.len());
		}
		let time = |i: i64| (i as i128 * SECOND as i128 * self.fps.1 as i128 / self.fps.0 as i128) as i64;
		let (a, b) = (time(self.frames), time(self.frames + 1));
		let s = sample(&yuv::from_rgb(rgb, w, h, yuv::BT709), a, b - a)?;
		// SAFETY: the sample belongs to the sink from here on
		unsafe { self.sink.WriteSample(self.video, &s)? };
		self.frames += 1;
		Ok(())
	}
	/// More sound, channels side by side.
	pub fn sound(&mut self, v: &[f32]) -> Result<()> {
		let (i, rate, channels) = self.audio.context("this film was made without sound")?;
		// a second at a time: the sink keeps picture and sound together in the file
		for c in v.chunks((rate * channels) as usize) {
			let pcm: Vec<u8> = c.iter().flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes()).collect();
			let n = (c.len() / channels as usize) as i64;
			let time = |k: i64| k * SECOND / rate as i64;
			let s = sample(&pcm, time(self.heard), time(self.heard + n) - time(self.heard))?;
			// SAFETY: as above
			unsafe { self.sink.WriteSample(i, &s)? };
			self.heard += n;
		}
		Ok(())
	}
	pub fn finish(self) -> Result<()> {
		// SAFETY: ends the file; the writer is gone afterwards
		unsafe { self.sink.Finalize() }.context("finishing the film")
	}
}

/// Reads pictures of a film at any time.
pub struct Reader {
	src: IMFSourceReader,
	pub info: Info,
	/// bytes per row and rows of the picture in memory
	coded: (usize, usize),
	matrix: yuv::Matrix,
	/// time of the picture read last
	last: f64,
}
// SAFETY: the source reader may be used from any thread, one at a time
unsafe impl Send for Reader {}
fn open(path: &Path) -> Result<IMFSourceReader> {
	start()?;
	let a = attributes(2)?;
	// SAFETY: foreign calls with values that live as long as the call
	unsafe {
		a.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
		a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
		let name = std::path::absolute(path)?;
		let r = MFCreateSourceReaderFromURL(&HSTRING::from(name.as_os_str()), &a).with_context(|| format!("{} is no film this computer can read", path.display()))?;
		r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
		Ok(r)
	}
}
impl Reader {
	pub fn open(path: &Path) -> Result<Reader> {
		let src = open(path)?;
		// SAFETY: as above
		unsafe {
			src.SetStreamSelection(VIDEO, true).context("there is no picture in this file")?;
			let native = src.GetNativeMediaType(VIDEO, 0)?;
			let full = native.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE).is_ok_and(|v| v == MFNominalRange_0_255.0 as u32);
			let t = MFCreateMediaType()?;
			t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
			t.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
			src.SetCurrentMediaType(VIDEO, None, &t)?;
			let t = src.GetCurrentMediaType(VIDEO)?;
			let s = t.GetUINT64(&MF_MT_FRAME_SIZE)?;
			let coded = ((s >> 32) as usize, s as u32 as usize);
			let mut show = coded;
			let mut b = [0u8; size_of::<MFVideoArea>()];
			if t.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut b, None).is_ok() {
				let a: MFVideoArea = std::ptr::read_unaligned(b.as_ptr().cast());
				show = (a.Area.cx as usize, a.Area.cy as usize);
			}
			let r = t.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(pair(30, 1));
			let matrix = match t.GetUINT32(&MF_MT_YUV_MATRIX).or(native.GetUINT32(&MF_MT_YUV_MATRIX)) {
				Ok(m) if m == MFVideoTransferMatrix_BT601.0 as u32 => yuv::BT601,
				Ok(_) => yuv::BT709,
				Err(_) if coded.1 < 720 => yuv::BT601,
				Err(_) => yuv::BT709,
			};
			let long = src.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION).ok().and_then(|v| u64::try_from(&v).ok()).unwrap_or(0);
			let sound = src.GetNativeMediaType(AUDIO, 0).ok().and_then(|a| Some((a.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).ok()?, a.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).ok()?)));
			let info = Info { width: show.0, height: show.1, fps: (r >> 32) as f64 / (r as u32).max(1) as f64, duration: long as f64 / SECOND as f64, sound };
			let stride = t.GetUINT32(&MF_MT_DEFAULT_STRIDE).map_or(coded.0, |s| (s as i32).unsigned_abs() as usize).max(coded.0);
			Ok(Reader { src, info, coded: (stride, coded.1), matrix: matrix.full(full), last: -1.0 })
		}
	}
	fn sample(&mut self) -> Result<Option<(f64, IMFSample)>> {
		loop {
			let (mut flags, mut at, mut s) = (0u32, 0i64, None);
			// SAFETY: all three are written before the call returns
			unsafe { self.src.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut at), Some(&mut s))? };
			if let Some(s) = s {
				self.last = at as f64 / SECOND as f64;
				return Ok(Some((self.last, s)));
			}
			if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
				return Ok(None);
			}
		}
	}
	fn picture(&self, s: &IMFSample) -> Result<Vec<u8>> {
		self.planes(s, |y, uv, row| yuv::to_rgb(y, uv, row, self.info.width, self.info.height, self.matrix))
	}
	fn frame(&self, s: &IMFSample) -> Result<Frame> {
		let (w, h) = (self.info.width, self.info.height);
		self.planes(s, |y, uv, row| Frame::new(y, uv, row, w, h, self.matrix))
	}
	/// Brightness and colour of a picture as the decoder left them, and the length of their rows.
	fn planes<T>(&self, s: &IMFSample, f: impl FnOnce(&[u8], &[u8], usize) -> T) -> Result<T> {
		// SAFETY: the slice is read before the buffer is unlocked
		unsafe {
			let b = s.ConvertToContiguousBuffer()?;
			let (mut p, mut n) = (std::ptr::null_mut(), 0u32);
			b.Lock(&mut p, None, Some(&mut n))?;
			let v = std::slice::from_raw_parts(p, n as usize);
			let (w, h) = self.coded;
			// decoders work in blocks: rows may be longer, and more of them, than the picture has
			let luma = v.len() * 2 / 3;
			let r = if let Some(row) = [w, w.next_multiple_of(16), w.next_multiple_of(32), w.next_multiple_of(64), w.next_multiple_of(128)].into_iter().find(|r| luma % r == 0 && luma / r >= h && luma / r < h + 128) {
				Ok(f(v, &v[luma..], row))
			} else {
				Err(anyhow!("a picture of {n} bytes for {w} x {h}"))
			};
			b.Unlock()?;
			r
		}
	}
	/// The next picture and its time in seconds.
	#[allow(clippy::should_implement_trait)]
	pub fn next(&mut self) -> Result<Option<(f64, Vec<u8>)>> {
		match self.sample()? {
			Some((t, s)) => Ok(Some((t, self.picture(&s)?))),
			None => Ok(None),
		}
	}
	/// The picture shown at a time.
	pub fn at(&mut self, t: f64) -> Result<Option<(f64, Vec<u8>)>> {
		let step = 1.0 / self.info.fps.max(1.0);
		let t = t.clamp(0.0, (self.info.duration - step * 0.5).max(0.0));
		// going on is quicker than jumping
		if self.last < 0.0 || t < self.last || t > self.last + 1.0 {
			let v = PROPVARIANT::from((t * SECOND as f64) as i64);
			// SAFETY: the value lives through the call
			unsafe { self.src.SetCurrentPosition(&GUID::zeroed(), &v)? };
		}
		let mut best = None;
		while let Some((at, s)) = self.sample()? {
			let enough = at + step * 0.75 > t;
			best = Some((at, s));
			if enough {
				break;
			}
		}
		match best {
			Some((at, s)) => Ok(Some((at, self.picture(&s)?))),
			None => Ok(None),
		}
	}
	/// Number of the picture read last.
	pub fn index(&self) -> Option<i64> {
		(self.last >= 0.0).then(|| (self.last * self.info.fps).round() as i64)
	}
	fn jump(&mut self, t: f64) -> Result<()> {
		let v = PROPVARIANT::from((t.max(0.0) * SECOND as f64) as i64);
		// SAFETY: the value lives through the call
		unsafe { self.src.SetCurrentPosition(&GUID::zeroed(), &v)? };
		self.last = -1.0;
		Ok(())
	}
	/// Read on, or jump, to picture `n`. `seen` gets it, and those on the way from number `from` on. False when the film
	/// ends before it; the last picture was seen then.
	pub fn to(&mut self, n: i64, from: i64, seen: &mut dyn FnMut(i64, Frame)) -> Result<bool> {
		let fps = self.info.fps.max(1.0);
		// going on is quicker than jumping
		if self.index().is_none_or(|i| i >= n || (n - i) as f64 > fps * 1.5) {
			self.jump((n as f64 + 0.25) / fps)?;
		}
		let mut late = None;
		while let Some((at, s)) = self.sample()? {
			let i = (at * fps).round() as i64;
			if i >= n || i >= from {
				seen(i.min(n), self.frame(&s)?);
			} else {
				late = Some(s);
				continue;
			}
			if i >= n {
				return Ok(true);
			}
			late = None;
		}
		if let Some(s) = late {
			let i = self.index().unwrap_or(0);
			seen(i, self.frame(&s)?);
		}
		Ok(false)
	}
	/// The nearest picture before a time that can be reached at once, for small previews.
	pub fn near(&mut self, t: f64) -> Result<Option<Frame>> {
		self.jump(t)?;
		match self.sample()? {
			Some((_, s)) => Ok(Some(self.frame(&s)?)),
			None => Ok(None),
		}
	}
	/// Seconds until the last picture vanishes. The sound of a film, and so the film as a whole, is often a little longer.
	/// Nothing is decoded.
	pub fn end(path: &Path) -> Result<f64> {
		let src = open(path)?;
		// SAFETY: as above
		unsafe {
			src.SetStreamSelection(VIDEO, true).context("there is no picture in this file")?;
			let native = src.GetNativeMediaType(VIDEO, 0)?;
			let r = native.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(pair(30, 1));
			let step = SECOND as f64 * (r as u32).max(1) as f64 / ((r >> 32) as f64).max(1.0);
			let long = src.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION).ok().and_then(|v| u64::try_from(&v).ok()).unwrap_or(0);
			let mut end = 0.0f64;
			// some files cannot be entered so late: from the beginning then
			for from in [(long as f64 - SECOND as f64 * 0.5).max(0.0), 0.0] {
				src.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(from as i64))?;
				loop {
					let (mut flags, mut at, mut s) = (0u32, 0i64, None);
					src.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut at), Some(&mut s))?;
					if s.is_some() {
						end = end.max(at as f64 + step);
					} else if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
						break;
					}
				}
				if end > 0.0 {
					break;
				}
			}
			Ok(end / SECOND as f64)
		}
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
	src: IMFSourceReader,
	pub rate: u32,
	pub channels: u32,
	/// seconds, as the file claims
	pub duration: f64,
	begun: bool,
}
// SAFETY: the source reader may be used from any thread, one at a time
unsafe impl Send for Sound {}
impl Sound {
	pub fn open(path: &Path) -> Result<Option<Sound>> {
		let src = open(path)?;
		// SAFETY: as above
		unsafe {
			if src.SetStreamSelection(AUDIO, true).is_err() {
				return Ok(None);
			}
			let t = MFCreateMediaType()?;
			t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
			t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
			src.SetCurrentMediaType(AUDIO, None, &t)?;
			let t = src.GetCurrentMediaType(AUDIO)?;
			let (rate, channels) = (t.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?, t.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?.max(1));
			let long = src.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION).ok().and_then(|v| u64::try_from(&v).ok()).unwrap_or(0);
			Ok(Some(Sound { src, rate, channels, duration: long as f64 / SECOND as f64, begun: false }))
		}
	}
	/// More samples, channels side by side; None at the end.
	#[allow(clippy::should_implement_trait)]
	pub fn next(&mut self) -> Result<Option<Vec<f32>>> {
		// SAFETY: as above
		unsafe {
			loop {
				let (mut flags, mut at, mut s) = (0u32, 0i64, None);
				self.src.ReadSample(AUDIO, 0, None, Some(&mut flags), Some(&mut at), Some(&mut s))?;
				if let Some(s) = s {
					let mut out = Vec::new();
					let b = s.ConvertToContiguousBuffer()?;
					let (mut p, mut n) = (std::ptr::null_mut(), 0u32);
					b.Lock(&mut p, None, Some(&mut n))?;
					out.extend(std::slice::from_raw_parts(p, n as usize).as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)));
					b.Unlock()?;
					if !std::mem::replace(&mut self.begun, true) && at != 0 {
						// a sound that begins later than its film, or was cut in the middle of a block
						let n = (at.unsigned_abs() as f64 / SECOND as f64 * self.rate as f64).round() as usize * self.channels as usize;
						if at > 0 {
							out.splice(0..0, std::iter::repeat_n(0.0, n));
						} else {
							out.drain(..n.min(out.len()));
						}
					}
					return Ok(Some(out));
				}
				if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
					return Ok(None);
				}
			}
		}
	}
}
