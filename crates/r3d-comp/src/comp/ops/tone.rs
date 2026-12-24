//! Nodes that need to know the whole picture first, and tables of colours.
use super::super::card::{Fmt, Tex};
use super::super::kinds::{Kind, passes, passes_with};
use super::super::nodes::{image, num, out, space_prop};
use super::super::run::{Exec, hash_all};
use super::super::hash_path;
use super::{like, onto};
use anyhow::{Context, Result};
use glam::Mat3;
use r3d_core::defs::{Def, PropDef, SocketDef as S};
use r3d_core::{DisplaySpace, Grade, GradeLook, ViewTransform};
use r3d_core::reflect::Reflect;
use r3d_render::color::{self, lut, view};
use std::sync::Arc;

/// Sums of the brightness, its logarithm and square, and smallest, largest and number, as two pictures of one pixel.
pub(super) fn facts(x: &mut Exec, t: &Arc<Tex>, channel: u32, plain: bool) -> Result<(Arc<Tex>, Arc<Tex>)> {
	let (mut a, mut b): (Arc<Tex>, Arc<Tex>) = (t.clone(), t.clone());
	let mut first = true;
	while first || a.w * a.h > 1 {
		let (w, h) = (a.w.div_ceil(8), a.h.div_ceil(8));
		let (c, d) = (x.tex(w, h, Fmt::Full)?, x.tex(w, h, Fmt::Full)?);
		x.run("cw_facts", &[first as u32 as f32, channel as f32, plain as u32 as f32], &[&a, &b], &[&c, &d])?;
		(a, b, first) = (c, d, false);
	}
	Ok((a, b))
}
fn mean_color(x: &mut Exec, t: &Arc<Tex>) -> Result<Arc<Tex>> {
	let mut a = t.clone();
	let mut first = true;
	while first || a.w * a.h > 1 {
		let c = x.tex(a.w.div_ceil(8), a.h.div_ceil(8), Fmt::Full)?;
		x.run("cw_mean_color", &[first as u32 as f32], &[&a], &[&c])?;
		(a, first) = (c, false);
	}
	Ok(a)
}

fn tonemap(x: &mut Exec, op: usize) -> Result<()> {
	let src = x.whole(op, "Image")?;
	let (a, b) = facts(x, &src, 0, false)?;
	let m = mean_color(x, &src)?;
	let n = |x: &mut Exec, s: &str| x.num(op, s);
	let nums = if x.ops[op].ps("type") == "photographic" { [0.0, n(x, "Key")?, n(x, "Balance")?, n(x, "Gamma")?, 0.0] } else { [1.0, n(x, "Intensity")?, n(x, "Contrast")?, n(x, "Light Adaptation")?, n(x, "Chromatic Adaptation")?] };
	let t = onto(x, "cw_tonemap", &nums, &[&src, &a, &b, &m], Fmt::Color)?;
	x.set(op, "Image", t);
	Ok(())
}
fn normalize(x: &mut Exec, op: usize) -> Result<()> {
	let src = x.whole(op, "Value")?;
	let (_, b) = facts(x, &src, 0, true)?;
	let t = onto(x, "cw_normalize", &[], &[&src, &b], Fmt::Num)?;
	x.set(op, "Value", t);
	Ok(())
}
fn levels(x: &mut Exec, op: usize) -> Result<()> {
	let src = x.whole(op, "Image")?;
	// (the first two are the same: a picture is as bright as its luminance)
	let ch = match x.ops[op].ps("channel").as_str() { "red" => 1, "green" => 2, "blue" => 3, "alpha" => 4, _ => 0 };
	let (a, b) = facts(x, &src, ch, false)?;
	let (m, d) = (x.tex(1, 1, Fmt::Num)?, x.tex(1, 1, Fmt::Num)?);
	x.run("cw_levels", &[], &[&a, &b], &[&m, &d])?;
	x.set(op, "Mean", m);
	x.set(op, "Standard Deviation", d);
	let (lo, hi) = (x.tex(1, 1, Fmt::Num)?, x.tex(1, 1, Fmt::Num)?);
	x.run("cw_ends", &[], &[&b], &[&lo, &hi])?;
	x.set(op, "Minimum", lo);
	x.set(op, "Maximum", hi);
	Ok(())
}

/// Points of a table as a picture, rows of `w`.
pub(crate) fn table(x: &mut Exec, w: usize, v: &[[f32; 4]]) -> Result<Arc<Tex>> {
	let h = v.len().div_ceil(w);
	let t = x.tex(w as u32, h as u32, Fmt::Full)?;
	let mut p = v.to_vec();
	p.resize(w * h, [0.0; 4]);
	x.write(&t, bytemuck::cast_slice(&p));
	Ok(t)
}
fn apply_lut(x: &mut Exec, op: usize) -> Result<()> {
	let src = x.pic(op, "Image")?;
	let file = x.ops[op].ps("file");
	let k = x.num(op, "Fac")?;
	if file.is_empty() || k <= 0.0 {
		x.set(op, "Image", src);
		return Ok(());
	}
	let l = lut::load(&x.i.path(&file))?;
	let rows = |v: &[glam::Vec3]| -> Vec<[f32; 4]> { v.iter().map(|c| [c.x, c.y, c.z, 1.0]).collect() };
	let n = l.size;
	let id = Arc::as_ptr(&l) as usize;
	let cube = x.kept(hash_all(&("cube", id, &file, n)), |x| if n > 0 { table(x, n * n, &rows(&l.cube)) } else { table(x, 1, &[[0.0; 4]]) })?;
	let line = x.kept(hash_all(&("line", id, &file, l.line.len())), |x| if l.line.is_empty() { table(x, 1, &[[0.0; 4]]) } else { table(x, 1024, &rows(&l.line)) })?;
	let mut nums = vec![n as f32, l.line.len() as f32];
	for v in [l.range.0, l.range.1, l.line_range.0, l.line_range.1] {
		nums.extend(v.to_array());
	}
	let space = |x: &Exec, p: &str| {
		let s = x.ops[op].ps(p);
		color::space(&s).with_context(|| format!("no colour space '{s}'"))
	};
	nums.push(k.min(1.0));
	let (from, to) = (space(x, "from")?, space(x, "to")?);
	for (s, a, b) in [(from, color::Gamut::Rec709, from.gamut), (to, to.gamut, color::Gamut::Rec709)] {
		nums.push(s.curve as u32 as f32);
		nums.extend(if a == b { Mat3::IDENTITY } else { color::narrow(color::matrix(a, b)) }.to_cols_array());
	}
	let t = onto(x, "cw_lut", &nums, &[&src, &cube, &line], Fmt::Color)?;
	x.set(op, "Image", t);
	Ok(())
}
/// The settings of a View node as a grade.
fn grade(x: &Exec, op: usize) -> Grade {
	let o = &x.ops[op];
	let mut g = Grade { grain: 0.0, ..Default::default() };
	for (k, s) in [("view", "view"), ("look", "look"), ("display", "display")] {
		let v = o.param(s);
		if let Some(p) = g.child_mut(k) {
			let _ = p.assign(&v);
		}
	}
	(g.peak, g.vignette) = (o.pf("peak"), 0.0);
	g
}
fn view_node(x: &mut Exec, op: usize) -> Result<()> {
	let src = x.pic(op, "Image")?;
	let g = if x.ops[op].pb("scene") { x.i.doc.scenes.get(x.i.scene).map(|s| s.grade.clone()).unwrap_or_default() } else { grade(x, op) };
	let e = x.num(op, "Exposure")?;
	let light = x.ops[op].pb("as_light");
	let t = x.kept(hash_all(&("view", &g)), |x| table(x, 1024, &view::table(&g)))?;
	let t = like(x, "cw_view", &[e.exp2(), light as u32 as f32], &[&src, &t], Fmt::Color)?;
	x.set(op, "Image", t);
	Ok(())
}
fn options<T: Reflect + Default>() -> Vec<(String, String)> {
	match T::default().kind() {
		r3d_core::PropKind::Enum(o) => o,
		_ => Vec::new(),
	}
}

pub(super) fn register() {
	passes(
		Def::new("tonemap", "Tone Map", "color")
			.desc("Bright and dark light into the range of a screen, by the light of the whole picture")
			.props([PropDef::choice("type", &["photoreceptor", "photographic"]).desc("Reinhard and Devlin 2005, or Reinhard and others 2002")])
			.inputs([
				image("Image"),
				S::float("Key", 0.18).range(0.0, 5.0).desc("What the middle of the light becomes").show_if("type=photographic"),
				S::float("Balance", 1.0).min(0.0).show_if("type=photographic"),
				S::float("Gamma", 1.0).range(0.001, 3.0).show_if("type=photographic"),
				S::float("Intensity", 0.0).range(-8.0, 8.0).show_if("type=photoreceptor"),
				S::factor("Contrast", 0.0).desc("0 = by the picture").show_if("type=photoreceptor"),
				S::factor("Light Adaptation", 0.0).desc("0 by the whole picture, 1 by every pixel").show_if("type=photoreceptor"),
				S::factor("Chromatic Adaptation", 0.0).desc("0 by the brightness, 1 every channel for itself").show_if("type=photoreceptor"),
			])
			.outputs([out("Image")]),
		tonemap,
	);
	passes(Def::new("normalize", "Normalize", "converter").desc("The smallest number to 0, the largest to 1").inputs([S::float("Value", 1.0)]).outputs([num("Value")]), normalize);
	passes(Def::new("levels", "Levels", "converter").desc("Mean and spread of the picture").props([PropDef::choice("channel", &["combined", "luminance", "red", "green", "blue", "alpha"])]).inputs([image("Image")]).outputs([num("Mean"), num("Standard Deviation"), num("Minimum"), num("Maximum")]), levels);
	passes_with(
		Def::new("lut", "LUT", "color")
			.desc("A table of colours from a .cube file")
			.props([PropDef::new("file", "").desc("// is next to the project"), space_prop("from", "srgb").label("Table takes").desc("How the table wants its numbers"), space_prop("to", "srgb").label("Table gives")])
			.inputs([S::factor("Fac", 1.0), image("Image")])
			.outputs([out("Image")]),
		Kind { outside: Some(|n, i, h| hash_path(&i.path(n.params.get("file").and_then(r3d_core::Value::as_str).unwrap_or_default()), h)), ..Default::default() },
		apply_lut,
	);
	let list = |name: &str, o: Vec<(String, String)>| {
		let first = o.first().map(|o| o.0.clone()).unwrap_or_default();
		PropDef { options: o, ..PropDef::new(name, first.as_str()) }
	};
	passes_with(
		Def::new("view_transform", "View", "color")
			.desc("The way to the screen inside the graph: ACES, AgX, Filmic and others")
			.props([
				PropDef::new("scene", false).label("As the scene").desc("View, look and screen of the scene"),
				list("view", options::<ViewTransform>()).show_if("scene=false"),
				list("look", options::<GradeLook>()).show_if("scene=false"),
				list("display", options::<DisplaySpace>()).show_if("scene=false"),
				PropDef::new("peak", 1000.0).desc("Brightest light of an HDR screen in candela per square metre").show_if("scene=false"),
				PropDef::new("as_light", false).desc("Turn the numbers of the screen back into light, to go on working with them"),
			])
			.inputs([image("Image"), S::float("Exposure", 0.0)])
			.outputs([out("Image")]),
		Kind {
			outside: Some(|_, i, h| {
				if let Some(s) = i.doc.scenes.get(i.scene) {
					super::super::flat::hash_of(&s.grade, h);
				}
			}),
			..Default::default()
		},
		view_node,
	);
}
