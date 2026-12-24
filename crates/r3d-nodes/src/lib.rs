//! Node graphs with a meaning: shader graphs become WGSL here, value graphs run on the processor as fields, and commands
//! edit graphs of every kind. Geometry graphs live above, in r3d-geonodes.
pub mod commands;
pub mod field;
pub mod graph;
pub mod shader;
pub mod tex;

pub use commands::register;

/// Register every node definition. Safe to call more than once.
pub fn init() {
	static ONCE: std::sync::Once = std::sync::Once::new();
	ONCE.call_once(|| {
		graph::init();
		shader::init();
		field::init();
	});
}
