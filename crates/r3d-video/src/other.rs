//! No film support outside Windows yet: write numbered pictures there.
use crate::{Frame, Info, Options};
use anyhow::{Result, bail};
use std::path::Path;

pub struct Writer;
impl Writer {
	pub fn create(_: &Path, _: usize, _: usize, _: f64, _: &Options) -> Result<Writer> {
		bail!("films can only be written on Windows; render numbered pictures instead")
	}
	pub fn with_steps(p: &Path, w: usize, h: usize, fps: f64, o: &Options, _: u32) -> Result<Writer> {
		Self::create(p, w, h, fps, o)
	}
	pub fn frame(&mut self, _: &[u8]) -> Result<()> {
		Ok(())
	}
	pub fn sound(&mut self, _: &[f32]) -> Result<()> {
		Ok(())
	}
	pub fn finish(self) -> Result<()> {
		Ok(())
	}
}
pub struct Reader {
	pub info: Info,
}
impl Reader {
	pub fn open(_: &Path) -> Result<Reader> {
		bail!("films can only be read on Windows; use numbered pictures instead")
	}
	pub fn next(&mut self) -> Result<Option<(f64, Vec<u8>)>> {
		Ok(None)
	}
	pub fn at(&mut self, _: f64) -> Result<Option<(f64, Vec<u8>)>> {
		Ok(None)
	}
	pub fn index(&self) -> Option<i64> {
		None
	}
	pub fn to(&mut self, _: i64, _: i64, _: &mut dyn FnMut(i64, Frame)) -> Result<bool> {
		Ok(false)
	}
	pub fn near(&mut self, _: f64) -> Result<Option<Frame>> {
		Ok(None)
	}
	pub fn end(_: &Path) -> Result<f64> {
		Ok(0.0)
	}
	pub fn sound(_: &Path) -> Result<Option<(u32, u32, Vec<f32>)>> {
		Ok(None)
	}
}
pub struct Sound {
	pub rate: u32,
	pub channels: u32,
	pub duration: f64,
}
impl Sound {
	pub fn open(_: &Path) -> Result<Option<Sound>> {
		bail!("this kind of sound file can only be read on Windows; use WAV, FLAC or Ogg")
	}
	#[allow(clippy::should_implement_trait)]
	pub fn next(&mut self) -> Result<Option<Vec<f32>>> {
		Ok(None)
	}
}
