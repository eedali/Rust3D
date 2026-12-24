//! Nodes with passes of their own.
mod blur;
mod exr;
mod follow;
mod glare;
mod input;
mod place;
mod shape;
mod tone;

use super::card::{Fmt, Tex};
use super::run::Exec;
use anyhow::Result;
use r3d_nodes::shader;
use std::sync::Arc;

pub use exr::{layers, write as write_exr};
pub use input::PASSES;
pub(crate) use follow::commands as track_commands;
pub(crate) use tone::table;

pub(super) fn register_all() {
	shader::add_library(include_str!("ops.wgsl"));
	shader::add_library(&format!("\n//@ c_show:\nfn show_at(i: u32) -> vec4f {{ let w = textureDimensions(t1).x; return textureLoad(t1, vec2u(i % w, i / w), 0); }}\n{}\n", r3d_render::color::view::wgsl()));
	input::register();
	place::register();
	follow::register();
	blur::register();
	glare::register();
	shape::register();
	tone::register();
}

/// Run a piece from pictures of the canvas into a new one of the same size.
fn onto(x: &mut Exec, piece: &str, nums: &[f32], src: &[&Tex], f: Fmt) -> Result<Arc<Tex>> {
	let d = x.canvas(f)?;
	x.run(piece, nums, src, &[&d])?;
	Ok(d)
}
/// The same with the size of the first picture.
fn like(x: &mut Exec, piece: &str, nums: &[f32], src: &[&Tex], f: Fmt) -> Result<Arc<Tex>> {
	let d = x.tex(src[0].w, src[0].h, f)?;
	x.run(piece, nums, src, &[&d])?;
	Ok(d)
}
