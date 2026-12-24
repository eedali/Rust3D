//! One picture of a film for an editor. It is read beside the window; while the film plays, a few pictures ahead.
use super::image::texture_of;
use crate::cx::Cx;
use egui::{ColorImage, TextureHandle, TextureId, TextureOptions};
use parking_lot::{Condvar, Mutex};
use r3d_core::file::{place, reels};
use r3d_core::{ColorSpace, Image, ImageSource};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Films and numbered pictures.
pub fn is_film(i: &Image) -> bool {
	matches!(i.source, ImageSource::Movie | ImageSource::Sequence)
}
#[derive(Clone, PartialEq, Debug)]
struct Clip {
	path: PathBuf,
	space: ColorSpace,
}
#[derive(Clone, PartialEq)]
struct Want {
	clip: Clip,
	/// numbers from 0, the one wanted now first
	frames: Vec<i32>,
}
#[derive(Clone)]
struct Made {
	clip: Clip,
	frame: i32,
	image: Result<Arc<ColorImage>, String>,
}
#[derive(Default)]
struct Desk {
	want: Option<Want>,
	made: Vec<Made>,
	up: bool,
}
type Shared = Arc<(Mutex<Desk>, Condvar)>;

fn read(c: &Clip, n: i32) -> Result<Arc<ColorImage>, String> {
	let r = reels().ok_or("films cannot be read here")?;
	let (w, h, px) = (r.frame)(&c.path, n, c.space).map_err(|e| format!("{e:#}"))?;
	texture_of(&Image { width: w, height: h, pixels: px, color_space: c.space, ..Default::default() }).map(Arc::new).ok_or("The image has no pixels".into())
}
fn work(desk: Shared, ctx: egui::Context) {
	loop {
		let mut d = desk.0.lock();
		let next = d.want.as_ref().and_then(|w| w.frames.iter().find(|f| !d.made.iter().any(|m| m.frame == **f && m.clip == w.clip)).map(|f| (w.clip.clone(), *f)));
		let Some((clip, frame)) = next else {
			// the editor is gone
			if desk.1.wait_for(&mut d, Duration::from_secs(2)).timed_out() && Arc::strong_count(&desk) == 1 {
				return;
			}
			continue;
		};
		drop(d);
		let image = std::panic::catch_unwind(|| read(&clip, frame)).unwrap_or_else(|_| Err("internal error".into()));
		let mut d = desk.0.lock();
		if d.made.len() >= 8 {
			d.made.remove(0);
		}
		d.made.push(Made { clip, frame, image });
		drop(d);
		ctx.request_repaint();
	}
}
/// What an editor shows of a film.
#[derive(Default)]
pub struct Film {
	desk: Shared,
	tex: Option<TextureHandle>,
	/// what it shows: the film, the picture
	have: Option<(Clip, i32)>,
	pub image: Option<Arc<ColorImage>>,
	pub error: Option<String>,
}
impl Film {
	/// The picture of this moment, or the last one until it is there: texture, width, height.
	pub fn show(&mut self, cx: &Cx, i: &Image) -> Option<(TextureId, usize, usize)> {
		let clip = Clip { path: place(&cx.s.doc, &i.path), space: i.color_space };
		let n = i.frame_count.max(1);
		let number = |t: f64| {
			let k = (t + 0.5).floor() as i32 - i.frame_start;
			if i.cyclic { k.rem_euclid(n) } else { k.clamp(0, n - 1) }
		};
		let now = number(cx.time());
		if self.have.as_ref().is_some_and(|h| h.0 != clip) {
			(self.have, self.tex, self.image) = (None, None, None);
		}
		if self.have.as_ref().is_none_or(|h| h.1 != now) {
			let got = if cx.patient {
				Some(Made { image: read(&clip, now), clip: clip.clone(), frame: now })
			} else {
				let mut d = self.desk.0.lock();
				let frames: Vec<i32> = if cx.playing() { (0..4).map(|k| number(cx.time() + k as f64)).collect() } else { vec![now] };
				let want = Want { clip: clip.clone(), frames };
				if d.want.as_ref() != Some(&want) {
					d.made.retain(|m| m.clip == clip && want.frames.contains(&m.frame));
					d.want = Some(want);
					if !d.up {
						let (desk, ctx) = (self.desk.clone(), cx.ctx.clone());
						d.up = std::thread::Builder::new().name("film".into()).spawn(move || work(desk, ctx)).is_ok();
					}
					self.desk.1.notify_one();
				}
				d.made.iter().find(|m| m.clip == clip && m.frame == now).cloned()
			};
			if let Some(m) = got {
				self.have = Some((m.clip, m.frame));
				self.error = m.image.as_ref().err().cloned();
				if let Ok(image) = m.image {
					self.image = Some(image.clone());
					let o = TextureOptions { magnification: egui::TextureFilter::Nearest, minification: egui::TextureFilter::Linear, mipmap_mode: None, ..Default::default() };
					match &mut self.tex {
						Some(t) => t.set(image, o),
						None => self.tex = Some(cx.ctx.load_texture("film", image, o)),
					}
				}
			}
		}
		self.tex.as_ref().map(|t| (t.id(), t.resolution()[0], t.resolution()[1]))
	}
}
