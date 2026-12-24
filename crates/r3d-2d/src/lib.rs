//! Drawings: hand-drawn animation, vector shapes, text, SVG, 2D rigs, callouts and motion graphics.
//!
//! `eval` turns a drawing at a time into painted pieces; `paint` makes pictures of them, `mesh` surfaces, `svg` and
//! `lottie` files. `commands` is everything a user or an agent can do.
pub mod boolean;
pub mod callout;
pub mod commands;
pub mod cuts;
pub mod eval;
pub mod fill;
pub mod geo;
pub mod keys;
pub mod lottie;
pub mod mesh;
pub mod modify;
pub mod motion;
pub mod paint;
pub mod pen;
pub mod raster;
pub mod rig;
pub mod shape;
pub mod svg;
pub mod text;
pub mod tween;

pub use commands::register;
pub use paint::{Canvas, Options, has_screen, paint, paint_drawing, paint_over, paint_screen, paint_stroke};
pub use raster::{Depth, DepthKind, Picture, View};

use r3d_core::DataKind;
use r3d_core::defs::{self, DefKind};

/// Definitions of shapes, modifiers, effects and brushes, and the way from drawings to surfaces. Safe to call again.
pub fn init() {
	static ONCE: std::sync::Once = std::sync::Once::new();
	ONCE.call_once(|| {
		raster::effects::register();
		for d in shape::definitions() {
			defs::register(DefKind::Shape, (*d).clone());
		}
		for d in modify::definitions() {
			r3d_geom::modifier::register((*d).clone(), mesh::on_object);
		}
		for d in pen::definitions() {
			defs::register(DefKind::Brush, d);
		}
		r3d_eval::register_converter_at(DataKind::Drawing, mesh::convert);
	});
}
