//! A place for the video editor: when a scene has strips, its pictures and what is heard come from there.
use anyhow::Result;
use glam::Vec4;
use parking_lot::RwLock;
use r3d_core::{Document, Id, Object, Scene};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

/// A picture of a scene that an edit wants.
pub struct SceneShot<'a> {
	pub doc: &'a Document,
	pub scene: Id<Scene>,
	pub time: f64,
	/// `Id::NONE` = the camera of the scene
	pub camera: Id<Object>,
	pub size: (u32, u32),
	/// leave out the world
	pub transparent: bool,
	/// for looking at while somebody works, not for a film
	pub quick: bool,
}
/// 8 bits per channel with alpha; colours are not multiplied by it.
pub struct Frame {
	pub width: usize,
	pub height: usize,
	pub rgba: Vec<u8>,
}
/// One moment of the edit of the active scene.
pub struct Cut<'a> {
	pub doc: &'a Document,
	pub time: f64,
	pub size: (u32, u32),
	/// the folder that `//` stands for
	pub root: Option<&'a Path>,
	pub transparent: bool,
	/// more than 8 bits are of use
	pub deep: bool,
}
pub enum Shown {
	/// red, green, blue
	Bytes(Vec<u8>),
	/// colours as they are shown, multiplied by the alpha beside them
	Numbers(Vec<Vec4>),
}
pub trait Editor: Send + Sync {
	/// Pictures of the active scene come from its strips.
	fn used(&self, doc: &Document) -> bool;
	/// The active scene has something to hear.
	fn heard(&self, doc: &Document) -> bool;
	/// `scene` renders what scene strips show. Also returns what could not be shown.
	fn frame(&self, cut: &Cut, scene: &mut dyn FnMut(&SceneShot) -> Result<Frame>) -> Result<(Shown, Vec<String>)>;
	/// Two channels side by side, and what could not be played.
	fn sound(&self, doc: &Document, range: Range<f64>, rate: u32, root: Option<&Path>) -> (Vec<f32>, Vec<String>);
}
static EDITOR: RwLock<Option<Arc<dyn Editor>>> = RwLock::new(None);
/// The last one that was registered is the one that is asked.
pub fn register_editor(e: Arc<dyn Editor>) {
	*EDITOR.write() = Some(e);
}
pub fn editor() -> Option<Arc<dyn Editor>> {
	EDITOR.read().clone()
}
