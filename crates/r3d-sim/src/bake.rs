//! Baked simulations: one file per frame in a folder, and a note of what they are.
use crate::frame::Frame;
use anyhow::{Context, Result, bail};
use r3d_core::Document;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const EXT: &str = "r3dsim";
const NOTE: &str = "bake.json";
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Note {
	pub what: String,
	pub kind: String,
	pub fps: f64,
}
#[derive(Clone, Debug)]
pub struct Folder {
	pub path: PathBuf,
	pub frames: Vec<i32>,
}
/// `//name` is next to the project.
pub fn full(doc: &Document, p: &str) -> PathBuf {
	match p.strip_prefix("//") {
		Some(r) => doc.dir.as_ref().map(|d| d.join(r)).unwrap_or_else(|| PathBuf::from(r)),
		None => PathBuf::from(p),
	}
}
pub fn file(dir: &Path, frame: i32) -> PathBuf {
	dir.join(format!("{frame:06}.{EXT}"))
}
/// Plain enough for every file system.
pub fn safe(name: &str) -> String {
	let s: String = name.chars().map(|c| if c.is_alphanumeric() || "-_ ".contains(c) { c } else { '_' }).collect();
	s.trim().to_string()
}
impl Folder {
	pub fn open(p: &Path) -> Result<Folder> {
		let mut frames: Vec<i32> = std::fs::read_dir(p)
			.with_context(|| format!("the baked frames are gone: {}", p.display()))?
			.flatten()
			.filter(|e| e.path().extension().is_some_and(|x| x == EXT))
			.filter_map(|e| e.path().file_stem()?.to_str()?.parse().ok())
			.collect();
		frames.sort();
		if frames.is_empty() {
			bail!("no baked frames in {}", p.display());
		}
		Ok(Folder { path: p.to_path_buf(), frames })
	}
	/// The frame, or the nearest one before it: a bake that ends holds its last frame.
	pub fn load(&self, frame: i32) -> Result<Frame> {
		let i = self.frames.partition_point(|f| *f <= frame).max(1) - 1;
		Frame::load(&file(&self.path, self.frames[i]))
	}
	pub fn begin(p: &Path, n: &Note) -> Result<()> {
		wipe(p)?;
		std::fs::create_dir_all(p).with_context(|| format!("cannot make {}", p.display()))?;
		std::fs::write(p.join(NOTE), serde_json::to_string_pretty(n)?)?;
		Ok(())
	}
}
/// Delete what a bake wrote, and the folder when nothing else is in it.
pub fn wipe(p: &Path) -> Result<usize> {
	let mut n = 0;
	let Ok(l) = std::fs::read_dir(p) else { return Ok(0) };
	for e in l.flatten() {
		let f = e.path();
		if f.extension().is_some_and(|x| x == EXT || x == "part") || f.file_name().is_some_and(|x| x == NOTE) {
			std::fs::remove_file(&f)?;
			n += 1;
		}
	}
	let _ = std::fs::remove_dir(p);
	Ok(n)
}
