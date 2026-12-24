//! Finished pictures and sounds put together: the compositor (`comp`) and the video sequencer (`seq`).
pub mod comp;
pub mod reel;
pub mod seq;

use r3d_core::Registry;

/// Definitions of nodes, strips and their modifiers. Safe to call again.
pub fn init() {
	comp::init();
	reel::init();
	seq::init();
}
/// strip.*, comp.*
pub fn register(r: &mut Registry) {
	init();
	comp::register(r);
	seq::register(r);
}
