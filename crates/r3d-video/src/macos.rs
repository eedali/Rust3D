//! AVFoundation. Every call into it is unsafe only because it is foreign. What the system cannot read (Matroska, WebM and the
//! like) goes to the program ffmpeg, if there is one.
#![allow(unsafe_code)]
use crate::{Codec, Frame, Info, Options, ffmpeg, rate, yuv};
use anyhow::{Context, Result, anyhow, bail};
use block2::RcBlock;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2_av_foundation::*;
use objc2_avf_audio::{AVEncoderBitRateKey, AVFormatIDKey, AVLinearPCMBitDepthKey, AVLinearPCMIsBigEndianKey, AVLinearPCMIsFloatKey, AVLinearPCMIsNonInterleaved, AVNumberOfChannelsKey, AVSampleRateKey};
use objc2_core_audio_types::{AudioStreamBasicDescription, kAudioFormatFlagIsFloat, kAudioFormatFlagIsPacked, kAudioFormatLinearPCM, kAudioFormatMPEG4AAC};
use objc2_core_foundation::{CFRetained, CFString, CGAffineTransform};
use objc2_core_media::*;
use objc2_core_video::*;
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSString, NSURL};
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

type Settings = Retained<NSDictionary<NSString, AnyObject>>;
#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
	static AVURLAssetReferenceRestrictionsKey: &'static NSString;
}
/// Names the system has had for long.
fn known<T: ?Sized>(k: Option<&'static T>) -> &'static T {
	k.expect("a name of AVFoundation")
}
fn settings(l: &[(&NSString, &AnyObject)]) -> Settings {
	let (k, v): (Vec<_>, Vec<_>) = l.iter().copied().unzip();
	NSDictionary::from_slices(&k, &v)
}
fn whole(v: u32) -> Retained<NSNumber> {
	NSNumber::new_u32(v)
}
/// The system throws where it is asked for what it does not have; here that is an error like others.
fn careful<T>(f: impl FnOnce() -> T) -> Result<T> {
	objc2::exception::catch(AssertUnwindSafe(f)).map_err(|e| anyhow!("{}", e.map_or("AVFoundation".into(), |e| e.to_string())))
}
fn said(e: Option<Retained<NSError>>) -> anyhow::Error {
	let Some(e) = e else { return anyhow!("AVFoundation gives no reason") };
	let why = e.localizedFailureReason().map_or(String::new(), |r| format!(" {r}"));
	anyhow!("{}{why} ({} {})", e.localizedDescription(), e.domain(), e.code())
}
fn url(p: &Path) -> Result<Retained<NSURL>> {
	NSURL::from_file_path(std::path::absolute(p)?).with_context(|| format!("{} is no name for a file", p.display()))
}
fn time(t: f64) -> CMTime {
	// SAFETY: plain numbers
	unsafe { CMTime::with_seconds(t, 1_000_000_000) }
}
fn seconds(t: CMTime) -> f64 {
	// SAFETY: plain numbers
	Some(unsafe { t.seconds() }).filter(|t| t.is_finite()).unwrap_or(0.0)
}
fn wrong(code: i32, what: &str) -> Result<()> {
	if code == 0 { Ok(()) } else { Err(anyhow!("{what}: error {code}")) }
}

// ---- writing
/// One stream on its way into a file.
struct Sink {
	to: Retained<AVAssetWriter>,
	input: Retained<AVAssetWriterInput>,
}
impl Sink {
	fn ready(&self) -> Result<()> {
		// SAFETY: a question
		while !unsafe { self.input.isReadyForMoreMediaData() } {
			self.rest()?;
		}
		Ok(())
	}
	/// A short wait, unless there is nothing to wait for.
	fn rest(&self) -> Result<()> {
		// SAFETY: questions
		unsafe {
			if self.to.status() != AVAssetWriterStatus::Writing {
				return Err(said(self.to.error()));
			}
		}
		std::thread::sleep(Duration::from_micros(200));
		Ok(())
	}
	fn took(&self, ok: bool) -> Result<()> {
		// SAFETY: a question
		if ok { Ok(()) } else { Err(said(unsafe { self.to.error() })) }
	}
}
fn begin(to: &AVAssetWriter, inputs: &[&AVAssetWriterInput]) -> Result<()> {
	// SAFETY: the writer has not started; it throws where an input does not fit
	careful(|| unsafe {
		inputs.iter().for_each(|i| to.addInput(i));
		let ok = to.startWriting();
		if ok {
			to.startSessionAtSourceTime(kCMTimeZero);
		}
		ok
	})?
	.then_some(())
	// SAFETY: a question
	.ok_or_else(|| said(unsafe { to.error() }))
}
fn file(p: &Path) -> Result<Retained<AVAssetWriter>> {
	// SAFETY: the name lives through the call
	unsafe { AVAssetWriter::assetWriterWithURL_fileType_error(&*url(p)?, known(AVFileTypeMPEG4)) }.map_err(|e| said(Some(e)))
}
fn end(to: &AVAssetWriter) -> Result<()> {
	let (done, wait) = std::sync::mpsc::channel();
	let told = RcBlock::new(move || _ = done.send(()));
	// SAFETY: all inputs are finished, and the block may be called from any thread
	careful(|| unsafe { to.finishWritingWithCompletionHandler(&told) })?;
	drop(told);
	_ = wait.recv();
	// SAFETY: questions
	unsafe { if to.status() == AVAssetWriterStatus::Completed { Ok(()) } else { Err(said(to.error())) } }
}

/// Writes a film picture by picture.
pub struct Writer {
	path: PathBuf,
	video: Sink,
	pictures: Retained<AVAssetWriterInputPixelBufferAdaptor>,
	/// A writer with two streams holds one up until the other has come as far, but here all the sound may come after all
	/// pictures. They wait apart and are put together at the end; the last name is that of the whole.
	parts: [PathBuf; 3],
	audio: Option<(Sink, CFRetained<CMFormatDescription>)>,
	sound: Option<(u32, u32)>,
	size: (usize, usize),
	fps: (u32, u32),
	frames: i64,
	heard: i64,
}
// SAFETY: writers may be used from any thread, one at a time
unsafe impl Send for Writer {}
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
		let n = COUNT.fetch_add(1, Ordering::Relaxed);
		let parts = ["video", "sound", "whole"].map(|s| dir.join(format!(".{name}.{}-{n}.{s}.mp4", std::process::id())));
		autoreleasepool(|_| match Self::begin(&parts[0], w, h, rate(fps), o, gop) {
			// what the chip does not take
			Err(_) if o.hardware => {
				_ = std::fs::remove_file(&parts[0]);
				Self::begin(&parts[0], w, h, rate(fps), &Options { hardware: false, ..o.clone() }, gop)
			}
			r => r,
		})
		.map(|(video, pictures)| Writer { path: path.into(), video, pictures, parts: parts.clone(), audio: None, sound: o.sound, size: (w, h), fps: rate(fps), frames: 0, heard: 0 })
		.with_context(|| {
			_ = std::fs::remove_file(&parts[0]);
			let hint = if w.max(h) > 4096 && o.codec == Codec::H264 { ": H.264 goes up to 4096 pixels, take HEVC" } else { "" };
			format!("film {} of {w} x {h}{hint}", path.display())
		})
	}
	fn begin(to: &Path, w: usize, h: usize, fps: (u32, u32), o: &Options, gop: u32) -> Result<(Sink, Retained<AVAssetWriterInputPixelBufferAdaptor>)> {
		let (ew, eh) = (w.next_multiple_of(2), h.next_multiple_of(2));
		let q = o.quality.clamp(1, 100) as f64;
		let to = file(to)?;
		// SAFETY: names of the system, and values that live as long as the calls
		unsafe {
			let (no, gop) = (NSNumber::new_bool(false), whole(gop.max(1)));
			// only the chips of Apple go by quality; the rest gets bits per pixel
			let (key, much) = if o.hardware && cfg!(target_arch = "aarch64") {
				// measured against x264 at the same setting
				(AVVideoQualityKey, NSNumber::new_f64(q * 0.0093))
			} else {
				(AVVideoAverageBitRateKey, NSNumber::new_f64(((ew * eh) as f64 * fps.0 as f64 / fps.1 as f64 * 0.02 * (q / 22.0).exp()).clamp(2e5, 2.4e8).round()))
			};
			let mut how: Vec<(&NSString, &AnyObject)> = vec![(known(key), &much), (known(AVVideoMaxKeyFrameIntervalKey), &gop), (known(AVVideoAllowFrameReorderingKey), &no)];
			if o.codec == Codec::H264 {
				how.push((known(AVVideoProfileLevelKey), known::<NSString>(AVVideoProfileLevelH264HighAutoLevel)));
			}
			let how = settings(&how);
			let colours = settings(&[
				(known(AVVideoColorPrimariesKey), known::<NSString>(AVVideoColorPrimaries_ITU_R_709_2)),
				(known(AVVideoTransferFunctionKey), known::<NSString>(AVVideoTransferFunction_ITU_R_709_2)),
				(known(AVVideoYCbCrMatrixKey), known::<NSString>(AVVideoYCbCrMatrix_ITU_R_709_2)),
			]);
			let chip = NSNumber::new_bool(o.hardware);
			let who = settings(&[(&NSString::from_str("EnableHardwareAcceleratedVideoEncoder"), &chip)]);
			let (nw, nh) = (whole(ew as u32), whole(eh as u32));
			let codec = known(if o.codec == Codec::Hevc { AVVideoCodecTypeHEVC } else { AVVideoCodecTypeH264 });
			let all = settings(&[
				(known(AVVideoCodecKey), codec),
				(known(AVVideoWidthKey), &nw),
				(known(AVVideoHeightKey), &nh),
				(known(AVVideoCompressionPropertiesKey), &how),
				(known(AVVideoColorPropertiesKey), &colours),
				(known(AVVideoEncoderSpecificationKey), &who),
			]);
			let kind = whole(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
			let from = settings(&[(name(kCVPixelBufferPixelFormatTypeKey), &kind), (name(kCVPixelBufferWidthKey), &nw), (name(kCVPixelBufferHeightKey), &nh)]);
			let (input, pictures) = careful(|| {
				let i = AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(known(AVMediaTypeVideo), Some(&all));
				i.setMediaTimeScale(clock(fps));
				let p = AVAssetWriterInputPixelBufferAdaptor::assetWriterInputPixelBufferAdaptorWithAssetWriterInput_sourcePixelBufferAttributes(&i, Some(&from));
				(i, p)
			})?;
			to.setMovieTimeScale(clock(fps));
			begin(&to, &[&input])?;
			Ok((Sink { to, input }, pictures))
		}
	}
	/// The next picture, RGB rows from the top.
	pub fn frame(&mut self, rgb: &[u8]) -> Result<()> {
		let (w, h) = self.size;
		if rgb.len() != w * h * 3 {
			bail!("a picture of {} bytes in a film of {w} x {h}", rgb.len());
		}
		let v = yuv::from_rgb(rgb, w, h, yuv::BT709);
		let (row, rows) = (w.next_multiple_of(2), h.next_multiple_of(2));
		autoreleasepool(|_| {
			self.video.ready()?;
			// SAFETY: the picture is locked while its rows are written, and each row is as long as what goes there
			unsafe {
				let pool = self.pictures.pixelBufferPool().context("no room for pictures")?;
				let mut b = std::ptr::null_mut();
				wrong(CVPixelBufferPool::create_pixel_buffer(None, &pool, NonNull::from(&mut b)), "a picture")?;
				let b = CFRetained::from_raw(NonNull::new(b).context("a picture")?);
				wrong(CVPixelBufferLockBaseAddress(&b, CVPixelBufferLockFlags(0)), "a picture")?;
				for (plane, from) in [&v[..row * rows], &v[row * rows..]].into_iter().enumerate() {
					let (to, step) = (CVPixelBufferGetBaseAddressOfPlane(&b, plane).cast::<u8>(), CVPixelBufferGetBytesPerRowOfPlane(&b, plane));
					for (j, r) in from.chunks_exact(row).enumerate() {
						std::ptr::copy_nonoverlapping(r.as_ptr(), to.add(j * step), row);
					}
				}
				CVPixelBufferUnlockBaseAddress(&b, CVPixelBufferLockFlags(0));
				for (k, v) in [(kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_709_2), (kCVImageBufferColorPrimariesKey, kCVImageBufferColorPrimaries_ITU_R_709_2), (kCVImageBufferTransferFunctionKey, kCVImageBufferTransferFunction_ITU_R_709_2)] {
					b.set_attachment(k, v, CVAttachmentMode::ShouldPropagate);
				}
				let at = CMTime::new(self.frames * self.fps.1 as i64, self.fps.0 as i32);
				let ok = careful(|| self.pictures.appendPixelBuffer_withPresentationTime(&b, at))?;
				self.video.took(ok)?;
			}
			self.frames += 1;
			Ok(())
		})
	}
	/// More sound, channels side by side.
	pub fn sound(&mut self, v: &[f32]) -> Result<()> {
		let (rate, channels) = self.sound.context("this film was made without sound")?;
		if v.is_empty() {
			return Ok(());
		}
		autoreleasepool(|_| {
			if self.audio.is_none() {
				self.audio = Some(listen(&self.parts[1], rate, channels).context("AAC takes 8000 to 48000 samples per second and 1 or 2 channels")?);
			}
			let (sink, what) = self.audio.as_ref().context("no sound")?;
			for c in v.chunks((rate * channels) as usize) {
				let n = c.len() / channels as usize;
				let c: Vec<f32> = c.iter().map(|s| s.clamp(-1.0, 1.0)).collect();
				let long = size_of_val(&c[..]);
				sink.ready()?;
				// SAFETY: the system makes room for `long` bytes, and copies as many
				unsafe {
					let mut b = std::ptr::null_mut();
					wrong(CMBlockBuffer::create_with_memory_block(None, std::ptr::null_mut(), long, None, std::ptr::null(), 0, long, kCMBlockBufferAssureMemoryNowFlag, NonNull::from(&mut b)), "sound")?;
					let b = CFRetained::from_raw(NonNull::new(b).context("sound")?);
					wrong(CMBlockBuffer::replace_data_bytes(NonNull::from(&c[..]).cast(), &b, 0, long), "sound")?;
					let mut s = std::ptr::null_mut();
					wrong(CMAudioSampleBufferCreateReadyWithPacketDescriptions(None, &b, what, n as _, CMTime::new(self.heard, rate as i32), std::ptr::null(), NonNull::from(&mut s)), "sound")?;
					let s = CFRetained::from_raw(NonNull::new(s).context("sound")?);
					let ok = careful(|| sink.input.appendSampleBuffer(&s))?;
					sink.took(ok)?;
				}
				self.heard += n as i64;
			}
			Ok(())
		})
	}
	pub fn finish(mut self) -> Result<()> {
		autoreleasepool(|_| {
			let close = |s: &Sink, at: CMTime| -> Result<()> {
				// SAFETY: nothing is added afterwards
				careful(|| unsafe {
					s.input.markAsFinished();
					s.to.endSessionAtSourceTime(at);
				})?;
				end(&s.to)
			};
			// SAFETY: plain numbers
			close(&self.video, unsafe { CMTime::new(self.frames * self.fps.1 as i64, self.fps.0 as i32) })?;
			let done = match (self.audio.take(), self.sound) {
				(Some((s, _)), Some((rate, _))) => {
					// SAFETY: plain numbers
					close(&s, unsafe { CMTime::new(self.heard, rate as i32) })?;
					join([&self.parts[0], &self.parts[1]], &self.parts[2], clock(self.fps))?;
					&self.parts[2]
				}
				_ => &self.parts[0],
			};
			std::fs::rename(done, &self.path).map_err(anyhow::Error::from)
		})
		.context("finishing the film")
	}
}
impl Drop for Writer {
	fn drop(&mut self) {
		for s in [Some(&self.video), self.audio.as_ref().map(|a| &a.0)].into_iter().flatten() {
			// SAFETY: does nothing where the file is complete
			_ = careful(|| unsafe { s.to.cancelWriting() });
		}
		for p in &self.parts {
			_ = std::fs::remove_file(p);
		}
	}
}
/// Parts of a second in which all pictures begin exactly, and small enough for the sound.
fn clock(fps: (u32, u32)) -> i32 {
	(fps.0 * 9000u32.div_ceil(fps.0)) as i32
}
fn name(k: &'static CFString) -> &'static NSString {
	k.as_ref()
}
fn listen(to: &Path, rate: u32, channels: u32) -> Result<(Sink, CFRetained<CMFormatDescription>)> {
	if !(1..=2).contains(&channels) {
		bail!("{channels} channels");
	}
	let to = file(to)?;
	// SAFETY: names of the system, and values that live as long as the calls
	unsafe {
		let (kind, r, c) = (whole(kAudioFormatMPEG4AAC), NSNumber::new_f64(rate as f64), whole(channels));
		// for one channel, or few samples, it takes no more
		let bits = whole((channels * 96_000).min(rate * channels * 2));
		let all = settings(&[(known(AVFormatIDKey), &kind), (known(AVSampleRateKey), &r), (known(AVNumberOfChannelsKey), &c), (known(AVEncoderBitRateKey), &bits)]);
		let input = careful(|| AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(known(AVMediaTypeAudio), Some(&all)))?;
		begin(&to, &[&input])?;
		let size = channels * 4;
		let mut a = AudioStreamBasicDescription { mSampleRate: rate as f64, mFormatID: kAudioFormatLinearPCM, mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked, mBytesPerPacket: size, mFramesPerPacket: 1, mBytesPerFrame: size, mChannelsPerFrame: channels, mBitsPerChannel: 32, mReserved: 0 };
		let mut d = std::ptr::null();
		wrong(CMAudioFormatDescriptionCreate(None, NonNull::from(&mut a), 0, std::ptr::null(), 0, std::ptr::null(), None, NonNull::from(&mut d)), "sound")?;
		let d = CFRetained::from_raw(NonNull::new(d.cast_mut()).context("sound")?);
		Ok((Sink { to, input }, d))
	}
}
/// Pictures and sound into one file, as they are.
fn join(from: [&Path; 2], to: &Path, clock: i32) -> Result<()> {
	let to = file(to)?;
	let mut l = Vec::new();
	// SAFETY: names of the system
	let kinds = unsafe { [known(AVMediaTypeVideo), known(AVMediaTypeAudio)] };
	for (p, kind) in from.into_iter().zip(kinds) {
		let a = asset(p)?;
		let t = tracks(&a, kind).firstObject().context("a part is empty")?;
		let s = Stream::new(&a, &t, None, None)?;
		// SAFETY: what comes out goes in, so it is described by the stream itself
		let input = unsafe {
			let d = description(&t).context("a part is empty")?;
			careful(|| AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings_sourceFormatHint(kind, None, Some(&d)))?
		};
		l.push((s, Sink { to: to.clone(), input }));
	}
	// SAFETY: before the start
	unsafe {
		l[0].1.input.setMediaTimeScale(clock);
		to.setMovieTimeScale(clock);
	}
	begin(&to, &[&l[0].1.input, &l[1].1.input])?;
	while !l.is_empty() {
		let mut any = false;
		let mut i = 0;
		while i < l.len() {
			let (s, sink) = &l[i];
			// SAFETY: a question
			if !unsafe { sink.input.isReadyForMoreMediaData() } {
				i += 1;
				continue;
			}
			any = true;
			match s.next()? {
				Some(b) => {
					// SAFETY: as above
					let ok = careful(|| unsafe { sink.input.appendSampleBuffer(&b) })?;
					sink.took(ok)?;
					i += 1;
				}
				None => {
					// SAFETY: nothing is added afterwards
					unsafe { sink.input.markAsFinished() };
					l.remove(i);
				}
			}
		}
		if !any {
			l[0].1.rest()?;
		}
	}
	end(&to)
}

// ---- reading
fn asset(p: &Path) -> Result<Retained<AVURLAsset>> {
	std::fs::metadata(p).with_context(|| format!("{} cannot be read", p.display()))?;
	let yes = NSNumber::new_bool(true);
	// a file must not fetch anything from elsewhere
	let all = whole(0xffff);
	// SAFETY: names of the system, and values that live as long as the call
	unsafe { Ok(AVURLAsset::URLAssetWithURL_options(&*url(p)?, Some(&settings(&[(AVURLAssetPreferPreciseDurationAndTimingKey, &yes), (AVURLAssetReferenceRestrictionsKey, &all)])))) }
}
#[allow(deprecated)]
fn tracks(a: &AVAsset, kind: &AVMediaType) -> Retained<NSArray<AVAssetTrack>> {
	// SAFETY: waits until the file is looked through
	unsafe { a.tracksWithMediaType(kind) }
}
#[allow(deprecated)]
fn description(t: &AVAssetTrack) -> Option<Retained<CMFormatDescription>> {
	// SAFETY: that is what the list holds
	unsafe { t.formatDescriptions().firstObject().map(|d| Retained::cast_unchecked(d)) }
}
/// Begin and end of a stream.
#[allow(deprecated)]
fn range(t: &AVAssetTrack) -> (f64, f64) {
	// SAFETY: questions to a file that is open
	unsafe {
		let r = t.timeRange();
		let mut from = seconds(r.start);
		// the stream may be there before its first piece
		if t.canProvideSampleCursors() {
			let own = t.samplePresentationTimeForTrackTime(r.start);
			from += t.makeSampleCursorWithPresentationTimeStamp(own).map_or(0.0, |c| seconds(c.presentationTimeStamp()) - seconds(own)).max(0.0);
		}
		(from, seconds(r.end()))
	}
}
#[allow(deprecated)]
fn length(a: &AVAsset) -> f64 {
	// SAFETY: plain numbers
	seconds(unsafe { a.duration() })
}
/// Sound of a stream as the file names it: samples per second and channels.
fn heard(d: &CMFormatDescription) -> Option<(u32, u32)> {
	// SAFETY: null or a value that lives as long as the description
	let a = unsafe { CMAudioFormatDescriptionGetStreamBasicDescription(d).as_ref()? };
	Some((a.mSampleRate as u32, a.mChannelsPerFrame)).filter(|s| s.0 > 0 && s.1 > 0)
}
fn unreadable(p: &Path) -> String {
	format!("{} is no film this computer can read", p.display())
}

/// Pieces of one stream on their way.
struct Stream {
	from: Retained<AVAssetReader>,
	out: Retained<AVAssetReaderTrackOutput>,
}
impl Stream {
	/// Without settings the pieces come as they are in the file.
	fn new(a: &AVAsset, t: &AVAssetTrack, how: Option<&NSDictionary<NSString, AnyObject>>, at: Option<f64>) -> Result<Stream> {
		// SAFETY: all of it before the start; it throws where the settings do not fit
		unsafe {
			let from = AVAssetReader::assetReaderWithAsset_error(a).map_err(|e| said(Some(e)))?;
			let out = careful(|| {
				let o = AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(t, how);
				o.setAlwaysCopiesSampleData(false);
				from.addOutput(&o);
				if let Some(t) = at {
					from.setTimeRange(CMTimeRange::new(time(t), kCMTimePositiveInfinity));
				}
				o
			})?;
			if !careful(|| from.startReading())? {
				return Err(said(from.error()));
			}
			Ok(Stream { from, out })
		}
	}
	fn next(&self) -> Result<Option<Retained<CMSampleBuffer>>> {
		// SAFETY: it has started
		unsafe {
			match careful(|| self.out.copyNextSampleBuffer())? {
				None if self.from.status() == AVAssetReaderStatus::Failed => Err(said(self.from.error())),
				b => Ok(b),
			}
		}
	}
}
impl Drop for Stream {
	fn drop(&mut self) {
		// SAFETY: may be called at any time after the start
		unsafe { self.from.cancelReading() };
	}
}

/// A film the system reads.
struct Film {
	asset: Retained<AVURLAsset>,
	track: Retained<AVAssetTrack>,
	info: Info,
	stream: Option<Stream>,
	/// as it is in the file, before it is turned
	coded: (usize, usize),
	/// where x and y of the file go: telephones write lying pictures and how to turn them
	turn: [i8; 4],
	/// time of the first picture, and where the last one ends
	range: (f64, f64),
	/// time of the picture read last
	last: f64,
	/// where the stream was entered
	entered: f64,
}
impl Film {
	fn open(path: &Path) -> Result<Film> {
		let asset = asset(path)?;
		// SAFETY: questions to a file that is open
		unsafe {
			let all = tracks(&asset, known(AVMediaTypeVideo));
			let sound = tracks(&asset, known(AVMediaTypeAudio)).firstObject();
			let Some(track) = all.firstObject() else {
				bail!("{}", if sound.is_some() { "there is no picture in this file".into() } else { unreadable(path) });
			};
			let d = description(&track).context("there is no picture in this file")?;
			#[allow(deprecated)]
			let (can, m, mean, least) = (track.isDecodable(), track.preferredTransform(), track.nominalFrameRate() as f64, track.minFrameDuration());
			if !can {
				bail!(unreadable(path));
			}
			let size = CMVideoFormatDescriptionGetDimensions(&d);
			let coded = (size.width.max(0) as usize, size.height.max(0) as usize);
			let turn = turn(m);
			let (width, height) = if turn[0] == 0 { (coded.1, coded.0) } else { coded };
			// the mean of a few pictures is a little off
			let exact = if least.value > 0 { least.timescale as f64 / least.value as f64 } else { 0.0 };
			let fps = if mean <= 0.0 { if exact > 0.0 { exact } else { 30.0 } } else if (mean / exact - 1.0).abs() < 0.01 { exact } else { mean };
			let r = range(&track);
			// pictures begin a little after the sound in files that are cut or sent
			let zero = sound.as_ref().map_or(r.0, |s| range(s).0.min(r.0));
			let begin = if (r.0 - zero) * fps < 1.5 { r.0 } else { zero };
			let info = Info { width, height, fps, duration: length(&asset), sound: sound.and_then(|s| heard(&*description(&s)?)) };
			Ok(Film { asset, track, info, stream: None, coded, turn, range: (begin, r.1), last: -1.0, entered: 0.0 })
		}
	}
	/// Pictures come from time `t` on.
	fn jump(&mut self, t: f64) -> Result<()> {
		(self.stream, self.last, self.entered) = (None, -1.0, t.max(0.0));
		let kind = whole(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
		// SAFETY: a name of the system
		let how = settings(&[(name(unsafe { kCVPixelBufferPixelFormatTypeKey }), &kind)]);
		self.stream = Some(Stream::new(&self.asset, &self.track, Some(&how), (t > 0.0).then_some(t + self.range.0))?);
		Ok(())
	}
	fn sample(&mut self) -> Result<Option<(f64, CFRetained<CVImageBuffer>)>> {
		if self.stream.is_none() {
			self.jump(0.0)?;
		}
		let Some(s) = &self.stream else { return Ok(None) };
		loop {
			let b = match s.next() {
				Ok(Some(b)) => b,
				Ok(None) => return Ok(None),
				// a damaged film ends where it is damaged; one that shows nothing at all is a mistake
				Err(_) if self.last >= 0.0 => return Ok(None),
				Err(e) => return Err(e),
			};
			// SAFETY: questions to a piece that is complete
			unsafe {
				let Some(p) = b.image_buffer() else { continue };
				let mut t = (seconds(b.presentation_time_stamp()) - self.range.0).max(0.0);
				// the picture that is shown where the stream was entered says it begins there
				if self.last < 0.0 && self.entered > 0.0 && t < self.entered + 1e-6 {
					let fps = self.info.fps.max(1.0);
					t = self.begin(t + 1e-6, false).unwrap_or(((t * fps + 0.01).floor() / fps).max(0.0));
				}
				self.last = t;
				return Ok(Some((self.last, p)));
			}
		}
	}
	fn frame(&self, p: &CVImageBuffer) -> Result<Frame> {
		let (w, h) = self.coded;
		if CVPixelBufferGetPlaneCount(p) != 2 || CVPixelBufferGetWidth(p) < w || CVPixelBufferGetHeight(p) < h {
			bail!("a picture of {} x {} for {w} x {h}", CVPixelBufferGetWidth(p), CVPixelBufferGetHeight(p));
		}
		// SAFETY: the rows are read while the picture is locked
		unsafe {
			let old = p.attachment(kCVImageBufferYCbCrMatrixKey, std::ptr::null_mut()).and_then(|m| m.downcast::<CFString>().ok());
			let matrix = match old {
				Some(m) if *m == *kCVImageBufferYCbCrMatrix_ITU_R_601_4 || *m == *kCVImageBufferYCbCrMatrix_SMPTE_240M_1995 => yuv::BT601,
				None if h < 720 => yuv::BT601,
				_ => yuv::BT709,
			};
			wrong(CVPixelBufferLockBaseAddress(p, CVPixelBufferLockFlags::ReadOnly), "a picture")?;
			let plane = |i| {
				let row = CVPixelBufferGetBytesPerRowOfPlane(p, i);
				(std::slice::from_raw_parts(CVPixelBufferGetBaseAddressOfPlane(p, i).cast::<u8>(), row * CVPixelBufferGetHeightOfPlane(p, i)), row)
			};
			let ((y, row), (uv, other)) = (plane(0), plane(1));
			let f = if self.turn == [1, 0, 0, 1] && row == other {
				Frame::new(y, uv, row, w, h, matrix)
			} else {
				let (wide, high) = (self.info.width, self.info.height);
				let to = wide.next_multiple_of(2);
				let y = turned::<1>(y, row, (w, h), self.turn, (to, high));
				let uv = turned::<2>(uv, other, (w.div_ceil(2), h.div_ceil(2)), self.turn, (to / 2, high.div_ceil(2)));
				Frame::new(&y, &uv, to, wide, high, matrix)
			};
			CVPixelBufferUnlockBaseAddress(p, CVPixelBufferLockFlags::ReadOnly);
			Ok(f)
		}
	}
	/// The last picture of all, for places behind the end.
	fn tail(&mut self) -> Result<Option<(f64, CFRetained<CVImageBuffer>)>> {
		let long = self.range.1 - self.range.0;
		for back in [1.0, 10.0, f64::MAX] {
			self.jump((long - back).max(0.0))?;
			let mut best = None;
			while let Some(s) = self.sample()? {
				best = Some(s);
			}
			if best.is_some() || back >= long {
				return Ok(best);
			}
		}
		Ok(None)
	}
	fn at(&mut self, t: f64) -> Result<Option<(f64, Frame)>> {
		let step = 1.0 / self.info.fps.max(1.0);
		let t = t.clamp(0.0, (self.info.duration - step * 0.5).max(0.0));
		// going on is quicker than jumping
		if self.last < 0.0 || t < self.last + step * 0.25 || t > self.last + 1.0 {
			self.jump(t - step * 0.75)?;
		}
		let mut best = None;
		while let Some((at, p)) = self.sample()? {
			let enough = at + step * 0.75 > t;
			best = Some((at, p));
			if enough {
				break;
			}
		}
		if best.is_none() {
			best = self.tail()?;
		}
		best.map(|(t, p)| Ok((t, self.frame(&p)?))).transpose()
	}
	fn to(&mut self, n: i64, from: i64, seen: &mut dyn FnMut(i64, Frame)) -> Result<bool> {
		let fps = self.info.fps.max(1.0);
		// going on is quicker than jumping
		if self.index().is_none_or(|i| i >= n || (n - i) as f64 > fps * 1.5) {
			self.jump((from.min(n) as f64 - 0.25) / fps)?;
		}
		let (mut late, mut any) = (None, false);
		while let Some((at, p)) = self.sample()? {
			let i = (at * fps).round() as i64;
			if i < n && i < from {
				late = Some((at, p));
				continue;
			}
			(late, any) = (None, true);
			seen(i.min(n), self.frame(&p)?);
			if i >= n {
				return Ok(true);
			}
		}
		if late.is_none() && !any {
			late = self.tail()?;
		}
		if let Some((at, p)) = late {
			seen((at * fps).round() as i64, self.frame(&p)?);
		}
		Ok(false)
	}
	fn index(&self) -> Option<i64> {
		(self.last >= 0.0).then(|| (self.last * self.info.fps).round() as i64)
	}
	/// When the picture shown at `t` begins, or the nearest one before it that needs no other. None where the file does not tell.
	fn begin(&self, t: f64, whole: bool) -> Option<f64> {
		// SAFETY: the place is moved only here
		#[allow(deprecated)]
		unsafe {
			if !self.track.canProvideSampleCursors() {
				return None;
			}
			// the clock of the stream may be another than that of the film
			let own = self.track.samplePresentationTimeForTrackTime(time(t + self.range.0));
			let c = self.track.makeSampleCursorWithPresentationTimeStamp(own)?;
			while whole && !c.currentSampleSyncInfo().sampleIsFullSync.as_bool() {
				if c.stepInDecodeOrderByCount(-1) == 0 {
					return None;
				}
			}
			Some((t + seconds(c.presentationTimeStamp()) - seconds(own)).clamp(0.0, t.max(0.0)))
		}
	}
	fn near(&mut self, t: f64) -> Result<Option<Frame>> {
		let t = t.clamp(0.0, (self.range.1 - self.range.0 - 0.5 / self.info.fps).max(0.0));
		self.jump(self.begin(t, true).unwrap_or(t))?;
		let mut s = self.sample()?;
		if s.is_none() {
			s = self.tail()?;
		}
		let f = s.map(|s| self.frame(&s.1)).transpose();
		// nothing follows it
		(self.stream, self.last) = (None, -1.0);
		f
	}
}
/// Which way x and y go: a quarter turn has no part of x in x.
fn turn(m: CGAffineTransform) -> [i8; 4] {
	let s = |v: f64| if v.abs() < 0.5 { 0 } else { v.signum() as i8 };
	match [m.a, m.b, m.c, m.d].map(s) {
		t @ ([_, 0, 0, _] | [0, _, _, 0]) if t.iter().filter(|v| **v != 0).count() == 2 => t,
		_ => [1, 0, 0, 1],
	}
}
/// A plane of `N` bytes per place, turned; what lies outside repeats the edge.
fn turned<const N: usize>(from: &[u8], row: usize, (w, h): (usize, usize), t: [i8; 4], (wide, high): (usize, usize)) -> Vec<u8> {
	let mut out = Vec::with_capacity(wide * high * N);
	let place = |v: usize, n: usize, s: i8| if s < 0 { n - 1 - v.min(n - 1) } else { v.min(n - 1) };
	for j in 0..high {
		for i in 0..wide {
			let (x, y) = if t[0] == 0 { (place(j, w, t[1]), place(i, h, t[2])) } else { (place(i, w, t[0]), place(j, h, t[3])) };
			out.extend_from_slice(&from[y * row + x * N..][..N]);
		}
	}
	out
}

enum Pictures {
	System(Box<Film>),
	Other(Box<ffmpeg::Reader>),
}
/// Reads pictures of a film at any time.
pub struct Reader {
	pub info: Info,
	from: Pictures,
}
// SAFETY: readers may be used from any thread, one at a time
unsafe impl Send for Reader {}
/// What the system cannot read, ffmpeg may. Without it the word of the system counts.
fn either<T>(path: &Path, system: Result<T>, other: impl FnOnce(&Path) -> Result<T>) -> Result<T> {
	match system {
		Err(e) if path.is_file() && ffmpeg::there() => other(path).map_err(|_| e),
		Err(e) if path.is_file() => Err(anyhow!("{e:#}; the program ffmpeg may read it, once it is installed")),
		r => r,
	}
}
impl Reader {
	pub fn open(path: &Path) -> Result<Reader> {
		let film = autoreleasepool(|_| Film::open(path)).map(|f| Reader { info: f.info, from: Pictures::System(Box::new(f)) });
		either(path, film, |p| ffmpeg::Reader::open(p).map(|r| Reader { info: r.info, from: Pictures::Other(Box::new(r)) }))
	}
	/// The next picture and its time in seconds.
	#[allow(clippy::should_implement_trait)]
	pub fn next(&mut self) -> Result<Option<(f64, Vec<u8>)>> {
		match &mut self.from {
			Pictures::System(f) => autoreleasepool(|_| f.sample()?.map(|(t, p)| Ok((t, f.frame(&p)?.to_rgb()))).transpose()),
			Pictures::Other(r) => r.next(),
		}
	}
	/// The picture shown at a time.
	pub fn at(&mut self, t: f64) -> Result<Option<(f64, Vec<u8>)>> {
		match &mut self.from {
			Pictures::System(f) => autoreleasepool(|_| Ok(f.at(t)?.map(|(t, f)| (t, f.to_rgb())))),
			Pictures::Other(r) => r.at(t),
		}
	}
	/// Number of the picture read last.
	pub fn index(&self) -> Option<i64> {
		match &self.from {
			Pictures::System(f) => f.index(),
			Pictures::Other(r) => r.index(),
		}
	}
	/// Read on, or jump, to picture `n`. `seen` gets it, and those on the way from number `from` on. False when the film
	/// ends before it; the last picture was seen then.
	pub fn to(&mut self, n: i64, from: i64, seen: &mut dyn FnMut(i64, Frame)) -> Result<bool> {
		match &mut self.from {
			Pictures::System(f) => autoreleasepool(|_| f.to(n, from, seen)),
			Pictures::Other(r) => r.to(n, from, seen),
		}
	}
	/// The nearest picture before a time that can be reached at once, for small previews.
	pub fn near(&mut self, t: f64) -> Result<Option<Frame>> {
		match &mut self.from {
			Pictures::System(f) => autoreleasepool(|_| f.near(t)),
			Pictures::Other(r) => r.near(t),
		}
	}
	/// Seconds until the last picture vanishes. The sound of a film, and so the film as a whole, is often a little longer.
	/// Nothing is decoded.
	pub fn end(path: &Path) -> Result<f64> {
		either(path, autoreleasepool(|_| Film::open(path)).map(|f| f.range.1 - f.range.0), ffmpeg::Reader::end)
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

/// Sound the system reads.
struct Tone {
	stream: Stream,
	/// the first piece says what the others are like
	first: Option<Retained<CMSampleBuffer>>,
	/// when the film begins, and the sound ends
	zero: f64,
	end: f64,
	/// samples per channel so far
	heard: i64,
}
enum Sounds {
	System(Tone),
	Other(ffmpeg::Sound),
}
/// Reads the sound of a film or a sound file piece by piece.
pub struct Sound {
	from: Sounds,
	pub rate: u32,
	pub channels: u32,
	/// seconds, as the file claims
	pub duration: f64,
}
// SAFETY: readers may be used from any thread, one at a time
unsafe impl Send for Sound {}
impl Sound {
	pub fn open(path: &Path) -> Result<Option<Sound>> {
		either(path, autoreleasepool(|_| Self::system(path)), |p| Ok(ffmpeg::Sound::open(p)?.map(|s| Sound { rate: s.rate, channels: s.channels, duration: s.duration, from: Sounds::Other(s) })))
	}
	fn system(path: &Path) -> Result<Option<Sound>> {
		let a = asset(path)?;
		// SAFETY: names of the system, and values that live as long as the calls
		unsafe {
			let film = tracks(&a, known(AVMediaTypeVideo)).firstObject();
			let Some(t) = tracks(&a, known(AVMediaTypeAudio)).firstObject() else {
				return if film.is_some() { Ok(None) } else { Err(anyhow!(unreadable(path))) };
			};
			let (kind, bits, yes, no) = (whole(kAudioFormatLinearPCM), whole(32), NSNumber::new_bool(true), NSNumber::new_bool(false));
			let how = settings(&[(known(AVFormatIDKey), &kind), (known(AVLinearPCMBitDepthKey), &bits), (known(AVLinearPCMIsFloatKey), &yes), (known(AVLinearPCMIsBigEndianKey), &no), (known(AVLinearPCMIsNonInterleaved), &no)]);
			let stream = Stream::new(&a, &t, Some(&how), None)?;
			let first = stream.next()?;
			let like = match &first {
				Some(b) => b.format_description().and_then(|d| heard(&d)),
				None => description(&t).and_then(|d| heard(&d)),
			};
			let Some((rate, channels)) = like else { return Ok(None) };
			let (r, end) = range(&t);
			let zero = film.map_or(r.min(0.0), |f| range(&f).0.min(r));
			Ok(Some(Sound { from: Sounds::System(Tone { stream, first, zero, end, heard: 0 }), rate, channels, duration: length(&a) }))
		}
	}
	/// More samples, channels side by side; None at the end.
	#[allow(clippy::should_implement_trait)]
	pub fn next(&mut self) -> Result<Option<Vec<f32>>> {
		let s = match &mut self.from {
			Sounds::Other(s) => return s.next(),
			Sounds::System(s) => s,
		};
		let (rate, channels) = (self.rate as i64, self.channels as usize);
		autoreleasepool(|_| {
			loop {
				let Some(b) = (match s.first.take() {
					Some(b) => Some(b),
					None => s.stream.next()?,
				}) else {
					return Ok(None);
				};
				// SAFETY: there is room for as many bytes as the piece has
				let (at, mut v) = unsafe {
					let Some(d) = b.data_buffer() else { continue };
					let mut v = vec![0f32; d.data_length() / 4];
					if v.is_empty() {
						continue;
					}
					wrong(d.copy_data_bytes(0, v.len() * 4, NonNull::from(&mut v[..]).cast()), "sound")?;
					(((seconds(b.presentation_time_stamp()) - s.zero) * rate as f64).round() as i64, v)
				};
				// now and then what the decoder still had in it comes behind the end
				let last = ((s.end - s.zero) * rate as f64).round() as i64;
				v.truncate((last - at).max(0) as usize * channels);
				let n = (v.len() / channels) as i64;
				if n == 0 {
					continue;
				}
				// a sound that begins later than its film, or has a hole, gets silence there; one that begins earlier is cut
				if at > s.heard + if s.heard == 0 { 0 } else { rate / 50 } {
					let quiet = at - s.heard;
					v.splice(0..0, std::iter::repeat_n(0.0, quiet as usize * channels));
					s.heard = at;
				} else if at < 0 && s.heard == 0 {
					v.drain(..((-at).min(n) as usize * channels));
				}
				s.heard += n.min(n + at.min(0));
				if !v.is_empty() {
					return Ok(Some(v));
				}
			}
		})
	}
}
