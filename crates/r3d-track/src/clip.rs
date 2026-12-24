//! Films and numbered pictures as brightness, one picture after the other. They are read ahead while the last one is
//! looked at.
use crate::gray::{Gray, Levels};
use anyhow::{Context, Result, bail};
use r3d_core::file::{Reels, place, reels};
use r3d_core::{ColorSpace, Document, Image, ImageSource, Pixels};
use r3d_video::{Frame, Reader};
use rayon::prelude::*;
use std::path::PathBuf;
use std::sync::mpsc::{SyncSender, sync_channel};

#[derive(Clone)]
pub struct Clip {
	pub path: PathBuf,
	pub film: bool,
	reels: Reels,
	space: ColorSpace,
	pub w: usize,
	pub h: usize,
	pub count: i32,
	/// pictures per second, when the file says so
	pub fps: Option<f64>,
}
/// How many sizes of a picture are kept: enough to find something 200 pixels away.
const LEVELS: usize = 5;
fn from_film(f: &Frame) -> Gray {
	let t = f.matrix.tone();
	let table: Vec<f32> = (0..256).map(|v| (v as f32 - t.black) * t.y).collect();
	let mut v = vec![0.0; f.width * f.height];
	v.par_chunks_mut(f.width).enumerate().for_each(|(y, r)| r.iter_mut().zip(f.y(y)).for_each(|(o, b)| *o = table[*b as usize]));
	Gray { w: f.width, h: f.height, v }
}
pub fn from_pixels(w: usize, h: usize, p: &Pixels) -> Option<Gray> {
	let luma = |r: f32, g: f32, b: f32| r * 0.2126 + g * 0.7152 + b * 0.0722;
	match p {
		Pixels::U8(b) if b.len() >= w * h * 4 => Some(Gray::new(w, h, |x, y| { let k = (y * w + x) * 4; luma(b[k] as f32, b[k + 1] as f32, b[k + 2] as f32) / 255.0 })),
		// evenly spaced for the eye, so dark places have corners too
		Pixels::F32(b) if b.len() >= w * h * 4 => Some(Gray::new(w, h, |x, y| { let k = (y * w + x) * 4; luma(b[k], b[k + 1], b[k + 2]).max(0.0).powf(1.0 / 2.2) })),
		_ => None,
	}
}
impl Clip {
	pub fn of(d: &Document, i: &Image) -> Result<Clip> {
		if !matches!(i.source, ImageSource::Movie | ImageSource::Sequence) {
			bail!("'{}' is a single picture; open a film, or numbered pictures with \"sequence\": true (image.open)", i.name);
		}
		let reels = reels().context("films cannot be read here")?;
		let path = place(d, &i.path);
		if !path.is_file() {
			bail!("there is no {}", path.display());
		}
		Clip::open(path, reels, i.color_space)
	}
	pub fn file(path: PathBuf) -> Result<Clip> {
		Clip::open(path, reels().context("films cannot be read here")?, ColorSpace::Srgb)
	}
	fn open(path: PathBuf, reels: Reels, space: ColorSpace) -> Result<Clip> {
		let film = (reels.is_film)(&path);
		let count = (reels.count)(&path)?;
		let (w, h, fps) = if film {
			let r = Reader::open(&path)?;
			(r.info.width, r.info.height, Some(r.info.fps))
		} else {
			let (w, h, _) = (reels.frame)(&path, 0, space)?;
			(w as usize, h as usize, None)
		};
		if w < 16 || h < 16 {
			bail!("{} is only {w} x {h} pixels", path.display());
		}
		Ok(Clip { path, film, reels, space, w, h, count, fps })
	}
	/// Give pictures by number, from 1, to `f` in this order, until it says false.
	pub fn each(&self, frames: &[i32], f: &mut dyn FnMut(i32, Levels) -> Result<bool>) -> Result<()> {
		std::thread::scope(|s| {
			let (tx, rx) = sync_channel::<Result<(i32, Levels)>>(3);
			let t = std::thread::Builder::new().name("clip".into()).spawn_scoped(s, move || {
				if let Err(e) = self.read(frames, &tx) {
					let _ = tx.send(Err(e));
				}
			})?;
			let mut end = Ok(());
			for r in &rx {
				match r.and_then(|(n, l)| f(n, l)) {
					Ok(true) => {}
					Ok(false) => break,
					Err(e) => {
						end = Err(e);
						break;
					}
				}
			}
			// whoever reads ahead sees that nobody listens any more
			drop(rx);
			let _ = t.join();
			end
		})
	}
	fn read(&self, frames: &[i32], tx: &SyncSender<Result<(i32, Levels)>>) -> Result<()> {
		let give = |n: i32, g: Gray| {
			if (g.w, g.h) != (self.w, self.h) {
				bail!("picture {n} is {} x {} and not {} x {} as the others", g.w, g.h, self.w, self.h);
			}
			Ok(tx.send(Ok((n, Levels::new(g, LEVELS)))).is_ok())
		};
		if !self.film {
			for l in frames.chunks(6) {
				let l: Vec<(i32, Result<Gray>)> = l.par_iter().map(|n| {
					let r = (self.reels.frame)(&self.path, n - 1, self.space).and_then(|(w, h, p)| from_pixels(w as usize, h as usize, &p).context("a picture without pixels"));
					(*n, r)
				}).collect();
				for (n, g) in l {
					if !give(n, g?)? {
						return Ok(());
					}
				}
			}
			return Ok(());
		}
		let mut r = Reader::open(&self.path)?;
		// backwards a film is read in pieces that run forwards
		let back = frames.windows(2).any(|w| w[1] < w[0]);
		for l in frames.chunks(if back { 12 } else { 1 << 20 }) {
			let mut l = l.to_vec();
			let mut kept = Vec::new();
			l.sort_unstable();
			for n in &l {
				let mut g = None;
				let more = r.to(*n as i64 - 1, *n as i64 - 1, &mut |_, f| g = Some(from_film(&f)))?;
				let Some(g) = g else { return Ok(()) };
				if back {
					kept.push((*n, g));
				} else if !give(*n, g)? {
					return Ok(());
				}
				if !more && !back {
					return Ok(());
				}
			}
			for (n, g) in kept.into_iter().rev() {
				if !give(n, g)? {
					return Ok(());
				}
			}
		}
		Ok(())
	}
}
