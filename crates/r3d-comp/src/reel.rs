//! Films and numbered pictures as pictures on surfaces.
use crate::seq::media;
use anyhow::{Context, Result};
use r3d_core::file::Reels;
use r3d_core::{ColorSpace, Pixels};
use std::path::{Path, PathBuf};

/// Picture `k` of a row that starts with this file.
pub fn numbered(p: &Path, k: i32) -> PathBuf {
	let s = p.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
	let head = s.trim_end_matches(|c: char| c.is_ascii_digit());
	let digits = &s[head.len()..];
	let Ok(first) = digits.parse::<i64>() else { return p.into() };
	let ext = p.extension().and_then(|e| e.to_str()).unwrap_or_default();
	p.with_file_name(format!("{head}{:0w$}.{ext}", (first + k as i64).max(0), w = digits.len()))
}
pub fn is_film(p: &Path) -> bool {
	p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["mp4", "mov", "mkv", "avi", "webm", "m4v", "wmv"].contains(&e.to_lowercase().as_str()))
}
/// How many pictures there are.
pub fn count(p: &Path) -> Result<i32> {
	if is_film(p) {
		let i = media::info(p)?;
		return Ok(((i.duration * i.fps).round() as i32).max(1));
	}
	let n = (0..100_000).take_while(|k| numbered(p, *k).is_file()).count() as i32;
	(n > 0).then_some(n).with_context(|| format!("there is no {}", p.display()))
}
fn frame(p: &Path, k: i32, space: ColorSpace) -> Result<(i32, i32, Pixels)> {
	if !is_film(p) {
		return r3d_nodes::commands::load_pixels_as(&numbered(p, k), space);
	}
	let f = media::film(p, k as i64)?;
	Ok((f.width as i32, f.height as i32, Pixels::U8(f.to_rgb().as_chunks::<3>().0.iter().flat_map(|c| [c[0], c[1], c[2], 255]).collect::<Vec<u8>>().into())))
}
pub fn init() {
	r3d_core::file::register_reels(Reels { is_film, count, frame });
}
