//! Films in and out: MP4 with H.264 or HEVC and AAC sound. On Windows through what the system has built in (Media
//! Foundation) and on macOS (AVFoundation), elsewhere through the program ffmpeg; on the graphics card where that is possible.
mod sound;
mod yuv;
#[cfg(windows)]
#[path = "windows.rs"]
mod imp;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod imp;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "other.rs"]
mod imp;
/// For what the system does not read. Nothing is written with it there.
#[cfg(target_os = "macos")]
#[path = "other.rs"]
#[allow(dead_code)]
mod ffmpeg;

pub use imp::{Reader, Writer};
pub use sound::{SoundReader, write_wav};
pub use yuv::{Frame, Matrix, Tone};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Codec {
	#[default]
	H264,
	Hevc,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Options {
	pub codec: Codec,
	/// 1 to 100; 90 is hard to tell from the original
	pub quality: u32,
	/// encode on the graphics card
	pub hardware: bool,
	/// samples per second and channels of the sound; None = silent
	pub sound: Option<(u32, u32)>,
}
impl Default for Options {
	fn default() -> Self {
		Options { codec: Codec::H264, quality: 90, hardware: true, sound: None }
	}
}
/// What is in a film.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Info {
	pub width: usize,
	pub height: usize,
	pub fps: f64,
	/// seconds
	pub duration: f64,
	/// samples per second and channels
	pub sound: Option<(u32, u32)>,
}
/// Frames per second as a fraction: 29.97 is 30000/1001.
pub fn rate(fps: f64) -> (u32, u32) {
	let r = fps.round();
	if (fps - r).abs() < 1e-3 {
		(r.max(1.0) as u32, 1)
	} else if (fps - r * 1000.0 / 1001.0).abs() < 5e-3 {
		(r as u32 * 1000, 1001)
	} else {
		((fps * 1000.0).round().max(1.0) as u32, 1000)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn rates() {
		assert_eq!(rate(30.0), (30, 1));
		assert_eq!(rate(29.97), (30000, 1001));
		assert_eq!(rate(23.976), (24000, 1001));
		assert_eq!(rate(12.5), (12500, 1000));
	}
}
