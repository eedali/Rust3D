//! Autodesk FBX, written from what the format says about itself and what other programs accept.
mod file;
mod read;
mod write;
pub use read::read;
pub use write::write;

/// Ticks of the clock of the format in a second.
pub const TICKS: f64 = 46_186_158_000.0;
