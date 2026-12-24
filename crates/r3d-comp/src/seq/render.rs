//! The edit as the renderer sees it, and the renderer as scene strips see it.
use super::{Ctx, Picture, Shot, ahead, frame, heard, set_scenes, sound, used};
use anyhow::Result;
use parking_lot::Mutex;
use r3d_core::Document;
use r3d_render::edit::{self, Cut, Editor, Frame, SceneShot, Shown};
use r3d_render::studio::Engines;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

struct Strips;
impl Editor for Strips {
	fn used(&self, doc: &Document) -> bool {
		used(doc)
	}
	fn heard(&self, doc: &Document) -> bool {
		heard(doc)
	}
	fn frame(&self, c: &Cut, scene: &mut dyn FnMut(&SceneShot) -> Result<Frame>) -> Result<(Shown, Vec<String>)> {
		let size = (c.size.0 as usize, c.size.1 as usize);
		let mut make = |s: &Shot| scene(&wanted(s)).map(|f| Picture::bytes(f.width, f.height, f.rgba));
		let mut x = Ctx { transparent: c.transparent, deep: c.deep, ..Ctx::new(c.root, &mut make) };
		// films are read while this picture is put together
		ahead(c.doc, c.time + 1.0, 3, 1.0, size, c.root, false);
		let p = frame(c.doc, c.time, size, &mut x);
		Ok((if c.deep { Shown::Numbers(p.vec4()) } else { Shown::Bytes(p.rgb8()) }, x.problems))
	}
	fn sound(&self, doc: &Document, range: Range<f64>, rate: u32, root: Option<&Path>) -> (Vec<f32>, Vec<String>) {
		sound::pour(sound::Mixer::of_scene(doc, rate, root), range)
	}
}
fn wanted<'a>(s: &Shot<'a>) -> SceneShot<'a> {
	SceneShot { doc: s.doc, scene: s.scene, time: s.time, camera: s.camera, size: (s.width as u32, s.height as u32), transparent: s.transparent, quick: s.quick }
}
/// Let renders ask for edits, and edits for scenes.
pub fn attach() {
	edit::register_editor(Arc::new(Strips));
	static KEPT: Mutex<Option<Engines>> = Mutex::new(None);
	set_scenes(Arc::new(|s| {
		let mut k = KEPT.lock();
		let e = match &mut *k {
			Some(e) => e,
			None => k.insert(Engines::new(r3d_render::Gpu::shared()?, Default::default())),
		};
		let (f, _) = e.scene(&wanted(s), None, None, &|_| {}, &AtomicBool::new(false))?;
		Ok(Picture::bytes(f.width, f.height, f.rgba))
	}));
}
