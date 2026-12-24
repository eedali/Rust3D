//! The edit as a film file.
use super::{Ctx, ahead, frame, heard, sound};
use anyhow::Result;
use r3d_core::Document;
use std::path::Path;

pub struct Options {
	/// first and last frame
	pub from: f64,
	pub to: f64,
	pub size: (usize, usize),
	pub quality: u32,
	pub hevc: bool,
	pub sound: bool,
}
impl Options {
	/// Films have an even number of pixels both ways.
	pub fn even(&self) -> (usize, usize) {
		(self.size.0.next_multiple_of(2), self.size.1.next_multiple_of(2))
	}
}
/// Write it; `on` hears how far it is, 0 to 1, and may stop it. Returns the number of pictures.
pub fn film(doc: &Document, path: &Path, o: &Options, ctx: &mut Ctx, on: &mut dyn FnMut(f64) -> bool) -> Result<usize> {
	let fps = doc.active_scene().fps;
	let (w, h) = o.even();
	let n = (o.to - o.from).floor() as usize + 1;
	let rate = 48000u32;
	let has = o.sound && heard_any(doc);
	let opts = r3d_video::Options { quality: o.quality, codec: if o.hevc { r3d_video::Codec::Hevc } else { r3d_video::Codec::H264 }, sound: has.then_some((rate, 2)), ..Default::default() };
	let mut out = r3d_video::Writer::create(path, w, h, fps, &opts)?;
	let mut mix = has.then(|| sound::Mixer::new(doc, doc.scene, rate, ctx.base));
	if let Some(m) = &mut mix {
		m.problems.drain(..).for_each(|p| super::note(&mut ctx.problems, p));
		m.seek(o.from);
	}
	let mut heard = 0usize;
	let mut v = Vec::new();
	for i in 0..n {
		let t = o.from + i as f64;
		ahead(doc, t + 1.0, 3, 1.0, (w, h), ctx.base, ctx.draft);
		let p = frame(doc, t, (w, h), ctx);
		out.frame(&p.rgb8())?;
		if let Some(m) = &mut mix {
			let to = ((i + 1) as f64 / fps * rate as f64).round() as usize;
			v.clear();
			v.resize(to - heard, [0.0f32; 2]);
			m.fill(&mut v);
			// louder than a file can hold is cut off
			v.iter_mut().flatten().for_each(|x| *x = x.clamp(-1.0, 1.0));
			out.sound(v.as_flattened())?;
			heard = to;
		}
		if !on((i + 1) as f64 / n as f64) {
			drop(out);
			let _ = std::fs::remove_file(path);
			anyhow::bail!("stopped");
		}
	}
	out.finish()?;
	Ok(n)
}
fn heard_any(doc: &Document) -> bool {
	heard(doc) || doc.active_scene().strips.iter().any(|s| !s.mute && s.kind == "sound")
}
