//! Moving, turning and scaling. Several in a row become one matrix, down to the pixels of the file, so that the picture is
//! looked at only once and stays as sharp as it was.
use super::super::card::Tex;
use super::super::flat::In;
use super::super::kinds::passes;
use super::super::nodes::{EDGES, SAMPLING, image, out, pick, relative};
use super::super::run::Exec;
use super::input::{fit, lay, pixels, sampling};
use anyhow::Result;
use glam::{DMat3, DVec2};
use r3d_core::defs::{Def, PropDef, SocketDef as S};
use std::sync::Arc;

const KINDS: [&str; 5] = ["translate", "rotate", "scale", "flip", "transform"];

/// What a node does to the places of the canvas.
fn matrix(x: &mut Exec, op: usize) -> Result<DMat3> {
	let r = x.i.rect.map(|v| v as f64);
	let mid = DVec2::new(r[0] + r[2] * 0.5, r[1] + r[3] * 0.5);
	let about = |m: DMat3| DMat3::from_translation(mid) * m * DMat3::from_translation(-mid);
	// the user's y points up
	let turn = |a: f64| about(DMat3::from_angle(-a));
	let kind = x.ops[op].kind().to_string();
	let step = |x: &mut Exec| -> Result<DMat3> {
		let (a, b) = (x.num(op, "X")? as f64, x.num(op, "Y")? as f64);
		let u = if x.ops[op].ps("unit") == "share" { [r[2], r[3]] } else { [x.px(op, 1.0) as f64; 2] };
		Ok(DMat3::from_translation(DVec2::new(a * u[0], -b * u[1])))
	};
	Ok(match kind.as_str() {
		"translate" => step(x)?,
		"rotate" => turn(x.num(op, "Angle")? as f64),
		"flip" => {
			let a = x.ops[op].ps("axis");
			about(DMat3::from_scale(DVec2::new(if a != "y" { -1.0 } else { 1.0 }, if a != "x" { -1.0 } else { 1.0 })))
		}
		"scale" => {
			let (a, b) = (x.num(op, "X")? as f64, x.num(op, "Y")? as f64);
			about(DMat3::from_scale(DVec2::new(a, b)))
		}
		_ => {
			let (a, s) = (x.num(op, "Angle")? as f64, x.num(op, "Scale")? as f64);
			step(x)? * turn(a) * about(DMat3::from_scale(DVec2::splat(s)))
		}
	})
}

/// The picture an operation moves, still in its place, and the matrix of everything from there on.
fn chain(x: &mut Exec, op: usize) -> Result<(Arc<Tex>, DMat3)> {
	let m = matrix(x, op)?;
	if let In::From(i, o) = x.ops[op].input("Image").clone() {
		// another one before it, as long as its edges are left alone and it is the same everywhere
		if KINDS.contains(&x.ops[i].kind()) && x.ops[i].ps("edges") == "transparent" && !["X", "Y", "Angle", "Scale"].iter().any(|s| x.varies(i, s)) {
			let (t, n) = chain(x, i)?;
			return Ok((t, m * n));
		}
		if x.ops[i].kind() == "image" && o == "Image" && x.ops[i].ps("edges") == "transparent" {
			let layer = x.ops[i].ps("layer");
			if let Some((t, how)) = pixels(x, i, &layer)?
				&& t.w * t.h > 1
			{
				let f = fit(x, &how, t.w, t.h);
				return Ok((t, m * f));
			}
		}
	}
	Ok((x.pic(op, "Image")?, m))
}
fn place(x: &mut Exec, op: usize) -> Result<()> {
	let (t, m) = chain(x, op)?;
	let edge = pick(&EDGES, &x.ops[op].ps("edges"));
	let t = if t.w * t.h == 1 && edge == 1 {
		t
	} else if t.w * t.h == 1 {
		// one colour everywhere has the canvas as its edge
		let t = x.whole(op, "Image")?;
		lay(x, &t, m, edge, 1)?
	} else {
		let how = sampling(x, op);
		lay(x, &t, m, edge, how)?
	};
	x.set(op, "Image", t);
	Ok(())
}

pub(super) fn register() {
	let look = || [PropDef::choice("interpolation", &SAMPLING), PropDef::choice("edges", &EDGES).desc("What lies beyond the edge of the picture")];
	let unit = || PropDef::choice("unit", &["pixels", "share"]).desc("Pixels, or shares of the frame");
	passes(Def::new("translate", "Translate", "transform").props([unit()]).props(look()).props([relative()]).inputs([image("Image"), S::float("X", 0.0), S::float("Y", 0.0)]).outputs([out("Image")]), place);
	passes(Def::new("rotate", "Rotate", "transform").props(look()).inputs([image("Image"), S::float("Angle", 0.0)]).outputs([out("Image")]), place);
	passes(Def::new("scale", "Scale", "transform").props(look()).inputs([image("Image"), S::float("X", 1.0), S::float("Y", 1.0)]).outputs([out("Image")]), place);
	passes(Def::new("flip", "Flip", "transform").props([PropDef::choice("axis", &["x", "y", "xy"])]).props(look()).inputs([image("Image")]).outputs([out("Image")]), place);
	passes(
		Def::new("transform", "Transform", "transform").desc("Scale, turn and move at once").props([unit()]).props(look()).props([relative()]).inputs([image("Image"), S::float("X", 0.0), S::float("Y", 0.0), S::float("Angle", 0.0), S::float("Scale", 1.0)]).outputs([out("Image")]),
		place,
	);
}
