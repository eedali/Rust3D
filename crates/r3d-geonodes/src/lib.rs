//! Geometry nodes: graphs that make and change meshes, curves, points, volumes and instances. They run as the `nodes`
//! modifier or as a tool; values inside are fields (see `r3d_nodes::field`).
pub mod bvh;
pub mod cols;
pub mod commands;
pub mod geo;
pub mod library;
pub mod modifier;
pub mod nodes;
pub mod spline;
mod watch;

pub use commands::register;
pub use geo::{At, Geo, Instances, On, Points, Shape, Source};
pub use spline::Curves;

/// Register the nodes and the modifier. Safe to call more than once.
pub fn init() {
	static ONCE: std::sync::Once = std::sync::Once::new();
	ONCE.call_once(|| {
		r3d_nodes::init();
		r3d_geom::init();
		nodes::init();
		modifier::init();
	});
}
