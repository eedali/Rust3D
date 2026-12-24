//! Masks that grow, holes that are filled, noise and paint.
use super::super::card::{Fmt, Tex};
use super::super::kinds::{Kind, passes, passes_with, pixel_with};
use super::super::nodes::{fac, image, num, out, pick, relative};
use super::super::run::{Exec, far};
use super::blur::{EXTEND, gauss};
use super::{like, onto};
use anyhow::Result;
use r3d_core::defs::{Def, PropDef, SocketDef as S};
use r3d_nodes::shader::Ty;
use r3d_render::denoise;
use std::sync::Arc;

/// Distance to the line where a mask crosses one half, below 0 inside.
fn distance(x: &mut Exec, m: &Arc<Tex>) -> Result<Arc<Tex>> {
	let mut t = like(x, "cw_edge_points", &[], &[m], Fmt::Full)?;
	let mut s = m.w.max(m.h).next_power_of_two() / 2;
	while s >= 1 {
		t = like(x, "cw_jump", &[s as f32], &[&t], Fmt::Full)?;
		s /= 2;
	}
	// once more in small steps: the few points jumps miss
	t = like(x, "cw_jump", &[1.0], &[&t], Fmt::Full)?;
	like(x, "cw_distance", &[], &[&t, m], Fmt::Num)
}
/// Largest value in a square round every pixel, smallest for a radius below 0.
fn largest(x: &mut Exec, src: &Arc<Tex>, r: i32, f: Fmt) -> Result<Arc<Tex>> {
	let sign = if r < 0 { -1.0 } else { 1.0 };
	let r = r.abs();
	let mut t = src.clone();
	for d in [[1.0, 0.0], [0.0, 1.0]] {
		// nine places, then nine of those, and so on; the last step only as far as is left
		let (mut done, mut width) = (0, 1);
		while done < r {
			let left = r - done;
			let o: Vec<i32> = (1..=4).map(|k| (k * width).min(left)).collect();
			t = like(x, "cw_most", &[d[0], d[1], sign, o[0] as f32, o[1] as f32, o[2] as f32, o[3] as f32], &[&t], f)?;
			done += o[3];
			width = 2 * done + 1;
		}
	}
	Ok(t)
}
const FALLOFFS: [&str; 6] = ["smooth", "sphere", "root", "sharp", "linear", "inverse_square"];
/// A mask that spreads softly over `r` pixels, or shrinks for a radius below 0.
fn feather(x: &mut Exec, m: &Arc<Tex>, r: f32, falloff: u32) -> Result<Arc<Tex>> {
	if r.abs() < 1.0 {
		return Ok(m.clone());
	}
	let t = like(x, "cw_feather", &[1.0, 0.0, r, falloff as f32], &[m], Fmt::Num)?;
	like(x, "cw_feather", &[0.0, 1.0, r, falloff as f32], &[&t], Fmt::Num)
}
fn dilate(x: &mut Exec, op: usize) -> Result<()> {
	let m = x.pic(op, "Mask")?;
	let s = x.num(op, "Size")?;
	let s = x.px(op, s);
	let t = if m.w * m.h == 1 {
		m
	} else {
		match x.ops[op].ps("type").as_str() {
			"step" => largest(x, &m, s.round() as i32, Fmt::Num)?,
			"round" => {
				// circles added up are a larger circle
				let (mut t, mut left) = (m, s.abs());
				while left >= 1.0 {
					let r = left.min(24.0);
					t = like(x, "cw_round", &[r, s.signum()], &[&t], Fmt::Num)?;
					left -= r;
				}
				t
			}
			"feather" => {
				let k = pick(&FALLOFFS, &x.ops[op].ps("falloff"));
				feather(x, &m, s, k)?
			}
			_ => {
				let d = distance(x, &m)?;
				let soft = x.num(op, "Softness")?;
				let soft = x.px(op, soft).max(0.0);
				onto(x, "cw_grow", &[s, soft], &[&d], Fmt::Num)?
			}
		}
	};
	x.set(op, "Mask", t);
	Ok(())
}
fn signed(x: &mut Exec, op: usize) -> Result<()> {
	let m = x.whole(op, "Mask")?;
	let d = distance(x, &m)?;
	let k = 1.0 / x.px(op, 1.0).max(1e-6);
	let t = onto(x, "cw_times", &[k], &[&d], Fmt::Num)?;
	x.set(op, "SDF", t);
	Ok(())
}
fn double_edge(x: &mut Exec, op: usize) -> Result<()> {
	let (a, b) = (x.pic(op, "Inner Mask")?, x.pic(op, "Outer Mask")?);
	let (a, b) = if a.w * a.h == 1 || b.w * b.h == 1 { (x.whole(op, "Inner Mask")?, x.whole(op, "Outer Mask")?) } else { (a, b) };
	let (p, q) = (distance(x, &a)?, distance(x, &b)?);
	let t = onto(x, "cw_double_edge", &[], &[&p, &q], Fmt::Num)?;
	x.set(op, "Mask", t);
	Ok(())
}

/// Every hole filled from its edges, soft where it is wide.
fn filled(x: &mut Exec, src: &Arc<Tex>) -> Result<Arc<Tex>> {
	let mut l = vec![src.clone()];
	while l.last().unwrap().w.max(l.last().unwrap().h) > 1 {
		let t = l.last().unwrap().clone();
		let d = x.tex(t.w.div_ceil(2), t.h.div_ceil(2), Fmt::Full)?;
		x.run("cw_pull", &[], &[&t], &[&d])?;
		l.push(d);
	}
	let mut t = l.pop().unwrap();
	while let Some(f) = l.pop() {
		t = like(x, "cw_push", &[], &[&f, &t], Fmt::Full)?;
	}
	Ok(t)
}
fn inpaint(x: &mut Exec, op: usize) -> Result<()> {
	let src = x.pic(op, "Image")?;
	let s = x.num(op, "Size")?;
	let s = x.px(op, s);
	let t = if src.w * src.h == 1 || s <= 0.0 {
		src
	} else {
		let f = filled(x, &src)?;
		let m = like(x, "cw_opaque", &[], &[&src], Fmt::Num)?;
		let d = distance(x, &m)?;
		onto(x, "cw_inpaint", &[s], &[&src, &f, &d], Fmt::Color)?
	};
	x.set(op, "Image", t);
	Ok(())
}

fn kuwahara(x: &mut Exec, op: usize) -> Result<()> {
	let src = x.pic(op, "Image")?;
	let s = x.num(op, "Size")?;
	let r = x.px(op, s);
	let t = if src.w * src.h == 1 || r < 0.75 {
		src
	} else if x.ops[op].ps("type") == "classic" {
		let r = r.round();
		onto(x, "cw_kuwahara", &[r, (r / 14.0).ceil().max(1.0)], &[&src], Fmt::Color)?
	} else {
		let soft = x.num(op, "Uniformity")?;
		let (sharp, stretch) = (x.num(op, "Sharpness")?, x.num(op, "Eccentricity")?);
		let t = onto(x, "cw_tensor", &[], &[&src], Fmt::Full)?;
		let s = x.px(op, soft).max(0.5);
		let t = gauss(x, &t, s, s, EXTEND, Fmt::Full)?;
		onto(x, "cw_painted", &[r, 2.0 + 14.0 * sharp.clamp(0.0, 1.0), stretch.clamp(0.0, 2.0), (r / 10.0).ceil().max(1.0)], &[&src, &t], Fmt::Color)?
	};
	x.set(op, "Image", t);
	Ok(())
}

fn clean(x: &mut Exec, op: usize) -> Result<()> {
	let src = x.whole(op, "Image")?;
	let v = x.read(&src)?;
	let three = |v: &[[f32; 4]]| -> Vec<f32> { v.iter().flat_map(|p| [p[0], p[1], p[2]]).collect() };
	let guide = |x: &mut Exec, s: &str| -> Result<Vec<f32>> {
		if !x.varies(op, s) {
			return Ok(Vec::new());
		}
		let t = x.pic(op, s)?;
		Ok(three(&x.read(&t)?))
	};
	let (mut albedo, mut normal) = (guide(x, "Albedo")?, guide(x, "Normal")?);
	// one helps only with the other
	let n = v.len() * 3;
	if albedo.is_empty() != normal.is_empty() {
		x.note(op, "Albedo and Normal help only together");
		(albedo, normal) = (Vec::new(), Vec::new());
	}
	if albedo.is_empty() {
		(albedo, normal) = (vec![1.0; n], vec![0.0; n]);
	}
	let hdr = x.ops[op].pb("hdr");
	let mut c = three(&v);
	if !hdr {
		c.iter_mut().for_each(|v| *v = v.clamp(0.0, 1.0));
	}
	let clean = denoise::lend(false)?.run(src.w as usize, src.h as usize, &c, &albedo, &normal)?;
	let px: Vec<[f32; 4]> = clean.as_chunks::<3>().0.iter().zip(&v).map(|(c, v)| [c[0], c[1], c[2], v[3]]).collect();
	let t = x.tex(src.w, src.h, Fmt::Full)?;
	x.write(&t, bytemuck::cast_slice(&px));
	x.set(op, "Image", t);
	Ok(())
}

fn keying(x: &mut Exec, op: usize) -> Result<()> {
	let src = x.whole(op, "Image")?;
	let key = x.one(op, "Key Color")?;
	let n = |x: &mut Exec, s: &str| x.num(op, s);
	let l = |x: &mut Exec, s: &str| -> Result<f32> {
		let v = x.num(op, s)?;
		Ok(x.px(op, v))
	};
	// the strongest channel of the key says which screen it is
	let ch = if key[1] >= key[0] && key[1] >= key[2] { 1.0 } else if key[2] >= key[0] { 2.0 } else { 0.0 };
	let pre = l(x, "Blur Before")?;
	let calm = if pre > 0.0 {
		let b = gauss(x, &src, pre / 3.0, pre / 3.0, EXTEND, Fmt::Color)?;
		onto(x, "cw_chroma_blur", &[], &[&src, &b], Fmt::Color)?
	} else {
		src.clone()
	};
	let (garbage, core) = (x.pic(op, "Garbage Matte")?, x.pic(op, "Core Matte")?);
	let nums = [key[0], key[1], key[2], ch, n(x, "Screen Balance")?.clamp(0.0, 1.0), n(x, "Black Level")?, n(x, "White Level")?];
	let mut m = onto(x, "cw_key", &nums, &[&calm, &garbage, &core], Fmt::Num)?;
	let reach = l(x, "Edge Search Size")?.round().clamp(1.0, 12.0);
	let near = n(x, "Edge Tolerance")?;
	let edges = onto(x, "cw_near_edge", &[reach, near], &[&m], Fmt::Num)?;
	let (grow, soft, soften) = (l(x, "Dilate")?, l(x, "Blur After")?, l(x, "Feather")?);
	if grow.round() != 0.0 {
		m = largest(x, &m, grow.round() as i32, Fmt::Num)?;
	}
	if soft > 0.0 {
		m = gauss(x, &m, soft / 3.0, soft / 3.0, EXTEND, Fmt::Num)?;
	}
	if soften != 0.0 {
		m = feather(x, &m, soften, 0)?;
	}
	let (spill, bal) = (n(x, "Despill")?.max(0.0), n(x, "Despill Balance")?.clamp(0.0, 1.0));
	let t = onto(x, "cw_unspill", &[0.0, 0.0, 0.0, ch, spill, bal], &[&src, &m], Fmt::Color)?;
	x.set(op, "Image", t);
	x.set(op, "Matte", m);
	x.set(op, "Edges", edges);
	Ok(())
}

pub(super) fn register() {
	passes(
		Def::new("dilate_erode", "Dilate/Erode", "matte")
			.desc("Makes a mask larger or smaller")
			.props([
				PropDef::choice("type", &["distance", "step", "feather", "round"]).desc("Distance moves the line where the mask is one half, step takes the largest value in a square and round in a circle, feather spreads the edge"),
				PropDef::choice("falloff", &FALLOFFS).show_if("type=feather"),
				relative(),
			])
			.inputs([S::factor("Mask", 0.0), S::float("Size", 0.0).desc("Below 0 it becomes smaller"), S::float("Softness", 0.0).min(0.0).show_if("type=distance")])
			.outputs([num("Mask")]),
		dilate,
	);
	passes(Def::new("mask_to_sdf", "Mask to SDF", "matte").desc("How far it is to the edge of a mask in pixels, below 0 inside").props([relative()]).inputs([S::factor("Mask", 0.0)]).outputs([num("SDF")]), signed);
	passes(Def::new("double_edge_mask", "Double Edge Mask", "matte").desc("Soft from an inner mask to an outer one").inputs([S::factor("Inner Mask", 0.8), S::factor("Outer Mask", 0.8)]).outputs([num("Mask")]), double_edge);
	passes(Def::new("inpaint", "Inpaint", "filter").desc("Grows the picture into its holes").props([relative()]).inputs([image("Image"), S::float("Size", 20.0).min(0.0).desc("How far")]).outputs([out("Image")]), inpaint);
	pixel_with(
		Def::new("despeckle", "Despeckle", "filter").desc("Takes out single pixels that differ from those round them").inputs([fac(), image("Image"), S::factor("Color Threshold", 0.5), S::factor("Neighbor Threshold", 0.5).desc("Share of the neighbours that must differ")]).outputs([out("Image")]),
		Kind { far: &["Image"], ..Default::default() },
		|c, n| {
			let (t, f, a, b) = (far(c, n, "Image")?, c.f(n, "Fac")?, c.f(n, "Color Threshold")?, c.f(n, "Neighbor Threshold")?);
			let v = c.fresh("d");
			c.line(&format!("var {v} = vec4f(0.); {{ let p = vec2i((*{}).P.xy); let c = dot1({t}, p); var s = vec4f(0.); var u = vec4f(0.); var n = 0.; for (var i = 0; i < 9; i++) {{ if (i == 4) {{ continue; }} let w = select(.70710678, 1., i % 2 == 1); let q = dot1({t}, p + vec2i(i % 3 - 1, i / 3 - 1)); s += q * w; if (any(abs(q.rgb * w - c.rgb) > vec3f({a}))) {{ n += w; u += q * w; }} }} s /= 6.8284271; {v} = select(c, mix(c, u / max(n, 1e-6), {f}), n / 6.8284271 > {b} && any(abs(s.rgb - c.rgb) > vec3f({a}))); }}", c.sh));
			c.out(n, "Image", Ty::Rgba, &v);
			Ok(())
		},
	);
	passes(
		Def::new("kuwahara", "Kuwahara", "filter").desc("Like painted: flat strokes, sharp edges").props([PropDef::choice("type", &["anisotropic", "classic"]).desc("Anisotropic: strokes follow the forms"), relative()]).inputs([image("Image"), S::float("Size", 6.0).min(0.0), S::float("Uniformity", 4.0).min(0.0).desc("How far the direction of strokes is even").show_if("type=anisotropic"), S::factor("Sharpness", 0.5).show_if("type=anisotropic"), S::float("Eccentricity", 1.0).range(0.0, 2.0).desc("How long strokes get").show_if("type=anisotropic")]).outputs([out("Image")]),
		kuwahara,
	);
	passes_with(
		Def::new("denoise", "Denoise", "filter").desc("Takes the noise of samples out (Open Image Denoise)").props([PropDef::new("hdr", true).label("HDR").desc("Light above 1 is meant")]).inputs([image("Image"), S::vector("Normal", [0.0; 3]).desc("Passes that help to find edges"), S::color("Albedo", [1.0; 3])]).outputs([out("Image")]),
		Kind::default(),
		clean,
	);
	passes(
		Def::new("keying", "Keying", "matte")
			.desc("A whole key for blue and green screens: matte, clean edges, and the light of the screen taken back")
			.props([relative()])
			.inputs([
				image("Image"),
				S::color("Key Color", [0.05, 0.6, 0.1]),
				S::float("Blur Before", 0.0).min(0.0).desc("Smooths the colours but not the brightness: against blocks of compressed films"),
				S::factor("Screen Balance", 0.5).desc("Whether the weaker or the stronger of the other channels counts"),
				S::factor("Despill", 1.0),
				S::factor("Despill Balance", 0.5),
				S::float("Edge Search Size", 3.0).range(1.0, 12.0),
				S::factor("Edge Tolerance", 0.1),
				S::factor("Black Level", 0.0),
				S::factor("White Level", 1.0),
				S::factor("Garbage Matte", 0.0).desc("What goes in any case"),
				S::factor("Core Matte", 0.0).desc("What stays in any case"),
				S::float("Blur After", 0.0).min(0.0),
				S::float("Dilate", 0.0),
				S::float("Feather", 0.0),
			])
			.outputs([out("Image"), num("Matte"), num("Edges")]),
		keying,
	);
}
