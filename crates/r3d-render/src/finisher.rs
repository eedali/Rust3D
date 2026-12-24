//! A place for whoever works on finished light before the film is developed: the compositor puts itself here.
use crate::tracer::Layers;
use anyhow::Result;
use parking_lot::RwLock;
use r3d_core::{Document, Lens};
use r3d_gpu::Gpu;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A frame that has been traced and cleaned.
pub struct Shot<'a> {
	pub gpu: &'a Arc<Gpu>,
	/// as it was at this frame
	pub doc: &'a Document,
	pub frame: i32,
	/// light multiplied by the cover, three numbers per pixel
	pub light: &'a [f32],
	/// everything else, with the light as it came from the samples
	pub layers: &'a Layers,
	/// pixels of the whole picture, and where this part of it begins
	pub size: (u32, u32),
	pub at: (u32, u32),
	pub lens: Option<Lens>,
	/// the folder that `//` stands for
	pub root: Option<&'a Path>,
	/// further files may be written
	pub files: bool,
}
#[derive(Default)]
pub struct Finished {
	/// the new light, three numbers per pixel; None leaves the picture as it was
	pub light: Option<Vec<f32>>,
	pub alpha: Option<Vec<f32>>,
	/// files written beside the picture
	pub files: Vec<PathBuf>,
	pub problems: Vec<String>,
}
pub trait Finisher: Send + Sync {
	/// Passes the scene needs for it, or None when there is nothing to do.
	fn passes(&self, doc: &Document) -> Option<Vec<String>>;
	/// Several frames may come at the same time.
	fn finish(&self, shot: &Shot) -> Result<Finished>;
}
static FINISHER: RwLock<Option<Arc<dyn Finisher>>> = RwLock::new(None);
/// The last one that was registered is the one that is asked.
pub fn register_finisher(f: Arc<dyn Finisher>) {
	*FINISHER.write() = Some(f);
}
pub fn finisher() -> Option<Arc<dyn Finisher>> {
	FINISHER.read().clone()
}
