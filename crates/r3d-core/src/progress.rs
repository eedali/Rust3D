//! How far a long command is, for whoever waits for it, and the wish to stop it. There is one at a time per process;
//! commands run without anybody waiting tell it all the same.
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

static SHARE: AtomicU32 = AtomicU32::new(0);
static STOP: AtomicBool = AtomicBool::new(false);

/// From 0 to 1. False: somebody wants it to stop.
pub fn tell(share: f64) -> bool {
	SHARE.store((share as f32).clamp(0.0, 1.0).to_bits(), Relaxed);
	!STOP.load(Relaxed)
}
pub fn share() -> f32 {
	f32::from_bits(SHARE.load(Relaxed))
}
/// Somebody wants it to stop.
pub fn stopped() -> bool {
	STOP.load(Relaxed)
}
pub fn stop() {
	STOP.store(true, Relaxed);
}
/// Before the next one begins.
pub fn begin() {
	STOP.store(false, Relaxed);
	SHARE.store(0, Relaxed);
}
