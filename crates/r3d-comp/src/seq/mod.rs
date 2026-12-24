//! The video sequencer: `frame` gives the picture of an edit at a time, `sound` what is heard, `film` writes both to a
//! file, `commands` is everything a person or an agent can do with strips.
pub mod commands;
pub mod cut;
pub mod defs;
pub mod edit;
pub mod film;
pub mod grade;
pub mod listen;
pub mod media;
pub mod pic;
pub mod play;
pub mod render;
pub mod sound;
pub mod time;

mod compose;
mod speaker;
mod tables;
mod text;

pub use commands::register;
pub use compose::{Ctx, Outline, Shot, ahead, frame, frame_of, mark, no_scenes, numbered, outline, picture_of, place, size_of, wants};
pub use defs::init;
pub use pic::{Picture, Pixels};
pub use sound::{Mixer, sound};

use anyhow::{Result, bail};
use compose::encode;
use defs::{choice, number};
use parking_lot::RwLock;
use r3d_core::{Document, Strip};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Renders the pictures of scene strips.
pub type SceneMaker = dyn Fn(&Shot) -> Result<Picture> + Send + Sync;
static SCENES: RwLock<Option<Arc<SceneMaker>>> = RwLock::new(None);
/// Commands that make pictures of an edit get scenes from here. The renderer sets it once.
pub fn set_scenes(f: Arc<SceneMaker>) {
	*SCENES.write() = Some(f);
}
pub fn scenes() -> Arc<SceneMaker> {
	SCENES.read().clone().unwrap_or_else(|| Arc::new(no_scenes))
}

/// A problem that is not known yet.
fn note(l: &mut Vec<String>, p: String) {
	if l.len() < 50 && !l.contains(&p) {
		l.push(p);
	}
}
/// The file a sound strip plays.
fn sound_file(p: &str, base: Option<&Path>) -> Result<PathBuf> {
	if p.is_empty() {
		bail!("it has no file");
	}
	Ok(place(base, p))
}
fn sound_path(doc: &Document, s: &Strip, base: Option<&Path>) -> Result<PathBuf> {
	let p = match doc.get(s.sound) {
		Some(d) if s.path.is_empty() => &d.path,
		_ => &s.path,
	};
	sound_file(p, base)
}
/// Whether pictures of the active scene come from its sequencer.
pub fn used(doc: &Document) -> bool {
	let s = doc.active_scene();
	s.render.use_sequencer && s.strips.iter().any(|s| !s.mute && s.kind != "sound")
}
/// Whether the active scene has sounds.
pub fn heard(doc: &Document) -> bool {
	let s = doc.active_scene();
	speaker::any(doc) || s.render.use_sequencer && s.strips.iter().any(|s| !s.mute && (s.kind == "sound" || s.kind == "scene"))
}
/// Let go of all files and forget everything that was made from them.
pub fn close() {
	compose::close();
	sound::close();
	media::close();
}
