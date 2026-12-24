//! Sound files piece by piece: WAV, Ogg Vorbis and FLAC everywhere, all else through the operating system.
use crate::imp;
use anyhow::{Context, Result, bail};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

enum From {
	Wav(Wav),
	Ogg(Box<lewton::inside_ogg::OggStreamReader<BufReader<File>>>),
	Flac(Box<claxon::FlacReader<File>>, f32, Vec<i32>),
	System(imp::Sound),
}
/// The sound of a film or a sound file.
pub struct SoundReader {
	pub rate: u32,
	pub channels: u32,
	/// seconds, as the file claims; 0 when it does not say
	pub duration: f64,
	from: From,
}
impl SoundReader {
	/// None when the file holds no sound.
	pub fn open(path: &Path) -> Result<Option<SoundReader>> {
		let mut head = [0u8; 12];
		let mut f = File::open(path).with_context(|| format!("{} cannot be read", path.display()))?;
		let n = f.read(&mut head)?;
		drop(f);
		let what = || format!("{} is damaged", path.display());
		Ok(Some(match &head[..n] {
			[b'R', b'I', b'F', b'F', .., b'W', b'A', b'V', b'E'] => {
				let w = Wav::open(path).with_context(what)?;
				SoundReader { rate: w.rate, channels: w.channels, duration: w.left as f64 / (w.size * w.channels as usize) as f64 / w.rate as f64, from: From::Wav(w) }
			}
			[b'O', b'g', b'g', b'S', ..] => {
				let r = lewton::inside_ogg::OggStreamReader::new(BufReader::new(File::open(path)?)).with_context(what)?;
				let long = lewton_length(path, r.ident_hdr.audio_sample_rate).unwrap_or(0.0);
				SoundReader { rate: r.ident_hdr.audio_sample_rate, channels: r.ident_hdr.audio_channels as u32, duration: long, from: From::Ogg(Box::new(r)) }
			}
			[b'f', b'L', b'a', b'C', ..] => {
				let r = claxon::FlacReader::open(path).with_context(what)?;
				let i = r.streaminfo();
				SoundReader { rate: i.sample_rate, channels: i.channels, duration: i.samples.unwrap_or(0) as f64 / i.sample_rate as f64, from: From::Flac(Box::new(r), 1.0 / (1u64 << (i.bits_per_sample - 1)) as f32, Vec::new()) }
			}
			_ => match imp::Sound::open(path)? {
				Some(s) => SoundReader { rate: s.rate, channels: s.channels, duration: s.duration, from: From::System(s) },
				None => return Ok(None),
			},
		}))
	}
	/// More samples, channels side by side; None at the end.
	#[allow(clippy::should_implement_trait)]
	pub fn next(&mut self) -> Result<Option<Vec<f32>>> {
		match &mut self.from {
			From::Wav(w) => w.next(),
			From::System(s) => s.next(),
			From::Ogg(r) => Ok(r.read_dec_packet_generic::<lewton::samples::InterleavedSamples<f32>>()?.map(|p| p.samples)),
			From::Flac(r, k, buf) => match r.blocks().read_next_or_eof(std::mem::take(buf))? {
				Some(b) => {
					let (n, c) = (b.duration(), b.channels());
					let v = (0..n).flat_map(|i| (0..c).map(move |c| (i, c))).map(|(i, c)| b.sample(c, i) as f32 * *k).collect();
					*buf = b.into_buffer();
					Ok(Some(v))
				}
				None => Ok(None),
			},
		}
	}
}
/// Seconds of an Ogg file: the last page says how many samples came before its end.
fn lewton_length(path: &Path, rate: u32) -> Option<f64> {
	let mut f = File::open(path).ok()?;
	let n = f.metadata().ok()?.len();
	f.seek(SeekFrom::Start(n.saturating_sub(70_000))).ok()?;
	let mut b = Vec::new();
	f.read_to_end(&mut b).ok()?;
	let i = b.windows(4).rposition(|w| w == b"OggS")?;
	let g = i64::from_le_bytes(b.get(i + 6..i + 14)?.try_into().ok()?);
	(g > 0).then(|| g as f64 / rate.max(1) as f64)
}

struct Wav {
	f: BufReader<File>,
	rate: u32,
	channels: u32,
	float: bool,
	/// bytes of one number
	size: usize,
	left: u64,
}
impl Wav {
	fn open(path: &Path) -> Result<Wav> {
		let mut f = BufReader::with_capacity(1 << 16, File::open(path)?);
		let end = f.get_ref().metadata()?.len();
		f.seek(SeekFrom::Start(12))?;
		let mut fmt = None;
		loop {
			let mut h = [0u8; 8];
			f.read_exact(&mut h).context("no sound in it")?;
			let n = u32::from_le_bytes([h[4], h[5], h[6], h[7]]) as u64;
			if &h[..4] == b"fmt " {
				let mut b = vec![0u8; n.min(1 << 12) as usize];
				f.read_exact(&mut b)?;
				if b.len() < 16 {
					bail!("no format");
				}
				let w = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
				// the longer header hides the real format in an identifier
				let kind = if w(0) == 0xfffe && b.len() >= 26 { w(24) } else { w(0) };
				fmt = Some((kind, w(2), u32::from_le_bytes([b[4], b[5], b[6], b[7]]), w(14) as usize / 8));
				f.seek_relative((n & 1) as i64)?;
			} else if &h[..4] == b"data" {
				let (kind, channels, rate, size) = fmt.context("no format")?;
				if !matches!((kind, size), (1, 1..=4) | (3, 4 | 8)) || channels == 0 || rate == 0 {
					bail!("a WAV file of kind {kind} with {} bits is not supported; use 16, 24 or 32 bits", size * 8);
				}
				// programs that write while they record leave the length open
				let rest = end.saturating_sub(f.stream_position()?);
				return Ok(Wav { f, rate, channels: channels as u32, float: kind == 3, size, left: if n == 0 || n > rest { rest } else { n } });
			} else {
				f.seek_relative((n + (n & 1)) as i64)?;
			}
		}
	}
	fn next(&mut self) -> Result<Option<Vec<f32>>> {
		let block = self.size * self.channels as usize;
		let n = self.left.min((8192 * block) as u64) as usize / block * block;
		if n == 0 {
			return Ok(None);
		}
		let mut b = vec![0u8; n];
		self.f.read_exact(&mut b)?;
		self.left -= n as u64;
		Ok(Some(match (self.float, self.size) {
			(true, 8) => b.as_chunks::<8>().0.iter().map(|c| f64::from_le_bytes(*c) as f32).collect(),
			(true, _) => b.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect(),
			(_, 1) => b.iter().map(|v| (*v as f32 - 128.0) / 128.0).collect(),
			(_, 2) => b.as_chunks::<2>().0.iter().map(|c| i16::from_le_bytes(*c) as f32 / 32768.0).collect(),
			(_, 3) => b.as_chunks::<3>().0.iter().map(|c| (i32::from_le_bytes([0, c[0], c[1], c[2]]) >> 8) as f32 / 8_388_608.0).collect(),
			_ => b.as_chunks::<4>().0.iter().map(|c| i32::from_le_bytes(*c) as f32 / 2_147_483_648.0).collect(),
		}))
	}
}
/// A WAV file. `bits`: 16, 24, or 32 for numbers with a point, which nothing is cut off from.
pub fn write_wav(path: &Path, rate: u32, channels: u32, samples: &[f32], bits: u32) -> Result<()> {
	if let Some(d) = path.parent() {
		std::fs::create_dir_all(d)?;
	}
	let bytes = (bits / 8) as usize;
	let long = (samples.len() * bytes) as u32;
	let mut f = BufWriter::with_capacity(1 << 20, File::create(path).with_context(|| path.display().to_string())?);
	f.write_all(b"RIFF")?;
	f.write_all(&(36 + long).to_le_bytes())?;
	f.write_all(b"WAVEfmt ")?;
	f.write_all(&16u32.to_le_bytes())?;
	f.write_all(&(if bits == 32 { 3u16 } else { 1 }).to_le_bytes())?;
	f.write_all(&(channels as u16).to_le_bytes())?;
	f.write_all(&rate.to_le_bytes())?;
	f.write_all(&(rate * channels * bytes as u32).to_le_bytes())?;
	f.write_all(&((channels as usize * bytes) as u16).to_le_bytes())?;
	f.write_all(&(bits as u16).to_le_bytes())?;
	f.write_all(b"data")?;
	f.write_all(&long.to_le_bytes())?;
	for s in samples {
		match bits {
			16 => f.write_all(&((s * 32768.0).round().clamp(-32768.0, 32767.0) as i16).to_le_bytes())?,
			24 => f.write_all(&((s * 8_388_608.0).round().clamp(-8_388_608.0, 8_388_607.0) as i32).to_le_bytes()[..3])?,
			32 => f.write_all(&s.to_le_bytes())?,
			_ => bail!("{bits} bits: 16, 24 or 32"),
		}
	}
	f.flush()?;
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn wav_there_and_back() {
		let d = std::env::temp_dir().join(format!("r3d-wav-{}", std::process::id()));
		let v: Vec<f32> = (0..20_001 * 2).map(|i| (i as f32 * 0.013).sin() * 0.9).collect();
		for (bits, off) in [(16, 1.6e-5), (24, 1.2e-7), (32, 0.0)] {
			let p = d.join(format!("{bits}.wav"));
			write_wav(&p, 44100, 2, &v, bits).unwrap();
			let mut r = SoundReader::open(&p).unwrap().unwrap();
			assert_eq!((r.rate, r.channels), (44100, 2));
			assert!((r.duration - 20001.0 / 44100.0).abs() < 1e-9);
			let mut b = Vec::new();
			while let Some(x) = r.next().unwrap() {
				b.extend(x);
			}
			assert_eq!(b.len(), v.len());
			let worst = v.iter().zip(&b).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
			assert!(worst <= off, "{bits} bits: {worst}");
		}
		let _ = std::fs::remove_dir_all(&d);
	}
	#[test]
	fn no_sound_is_said() {
		let p = std::env::temp_dir().join(format!("r3d-none-{}.wav", std::process::id()));
		std::fs::write(&p, b"RIFF\x04\0\0\0WAVE").unwrap();
		assert!(SoundReader::open(&p).is_err());
		let _ = std::fs::remove_file(&p);
	}
}
