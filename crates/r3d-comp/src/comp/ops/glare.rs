//! Light that spreads in the lens and in the eye.
use super::super::card::{Fmt, Tex};
use super::super::kinds::passes;
use super::super::nodes::{image, input, out, pick};
use super::super::run::{Exec, hash_all};
use super::blur::{EXTEND, Form, fold, gauss, steps};
use super::{like, onto};
use anyhow::Result;
use r3d_core::defs::{Def, PropDef, SocketDef as S};
use std::sync::Arc;

const QUALITY: [&str; 3] = ["high", "medium", "low"];
const TYPES: [&str; 7] = ["bloom", "fog_glow", "streaks", "simple_star", "ghosts", "sun_beams", "kernel"];

/// Smaller and smaller, then back up with every size on the way. What a size counts depends on how large it is in the picture
/// and not on pixels; sizes finer than a pixel give their share to the finest there is.
fn bloom(x: &mut Exec, src: &Arc<Tex>, size: f32) -> Result<Arc<Tex>> {
	// halvings of a picture 1080 high: how far the light reaches, and where pixels of this picture lie on that scale
	let reach = (size.clamp(0.0, 1.0) * 360.0).log2().max(1.0);
	let at = (x.i.rect[2].min(x.i.rect[3]) / 1080.0).log2();
	let weight = |i: i32| {
		let r = i as f32 - at;
		0.72f32.powf(r) * (reach - r).clamp(0.0, 1.0) * (r + 1.0).clamp(0.0, 1.0)
	};
	let steps = ((reach + at).ceil() as i32).clamp(1, (src.w.min(src.h).max(2) as f32).log2() as i32);
	let mut w: Vec<f32> = (0..steps).map(weight).collect();
	w[0] += (1..12).map(|i| weight(-i)).sum::<f32>();
	// a picture too small for the largest sizes
	*w.last_mut().unwrap() += (steps..steps + 12).map(weight).sum::<f32>();
	let total: f32 = w.iter().sum();
	let mut l: Vec<Arc<Tex>> = Vec::new();
	let mut t = src.clone();
	for _ in 0..steps {
		let d = x.tex(t.w.div_ceil(2), t.h.div_ceil(2), Fmt::Color)?;
		x.run("cw_bloom_down", &[0.0], &[&t], &[&d])?;
		l.push(d.clone());
		t = d;
	}
	let mut k = w[steps as usize - 1] / total;
	for i in (0..steps as usize - 1).rev() {
		let d = x.tex(l[i].w, l[i].h, Fmt::Color)?;
		x.run("cw_bloom_up", &[k, 1.0, w[i] / total], &[&t, &l[i]], &[&d])?;
		(t, k) = (d, 1.0);
	}
	let d = x.tex(src.w, src.h, Fmt::Color)?;
	x.run("cw_up_soft", &[], &[&t], &[&d])?;
	if k == 1.0 { Ok(d) } else { like(x, "cw_sum", &[k, 0.0], &[&d, &d], Fmt::Color) }
}
/// The same, but every size counts alike and there are as many as fit into a share of the picture: it depends on the pixels,
/// as in the reference (seen from outside: a single bright pixel is exactly this, down with thirteen looks and up with a tent).
fn bloom_even(x: &mut Exec, src: &Arc<Tex>, size: f32) -> Result<Arc<Tex>> {
	let n = (src.w.min(src.h) as f32 * size.clamp(0.0, 1.0)).max(1.0).log2().floor().max(1.0) as usize;
	let mut l = vec![src.clone()];
	while l.len() < n {
		let t = &l[l.len() - 1];
		let d = x.tex((t.w / 2).max(1), (t.h / 2).max(1), Fmt::Color)?;
		x.run("cw_bloom_down", &[0.0], &[t], &[&d])?;
		l.push(d);
	}
	let mut t = l.pop().unwrap();
	while let Some(b) = l.pop() {
		let d = x.tex(b.w, b.h, Fmt::Color)?;
		x.run("cw_bloom_up", &[1.0, 0.5, 1.0], &[&t, &b], &[&d])?;
		t = d;
	}
	like(x, "cw_gain", &[1.0 / n as f32; 3], &[&t], Fmt::Color)
}
/// Rays in steps of whole pixels: every pass takes four looks, four times as far apart as before.
fn streaks_even(x: &mut Exec, src: &Arc<Tex>, angles: &[f32], fade: f32, passes: i32, colors: f32) -> Result<Arc<Tex>> {
	let mut sum: Option<Arc<Tex>> = None;
	for a in angles {
		let mut t = src.clone();
		for p in 0..passes {
			let k = if p == 0 { 1.0 / (8 * passes) as f32 } else { 1.0 };
			t = like(x, "cw_streak_even", &[a.cos(), -a.sin(), fade, colors.powi(p + 1), k, 4f32.powi(p)], &[&t], Fmt::Color)?;
		}
		sum = Some(match sum {
			None => t,
			Some(s) => like(x, "cw_sum", &[1.0, 1.0], &[&s, &t], Fmt::Color)?,
		});
	}
	Ok(sum.unwrap())
}
/// Two lines through every bright pixel: each pass hands on a part to the neighbours 1, 2, 3 ... pixels away, there and back.
/// That is a kernel along a line, so it is worked out once.
fn star_even(x: &mut Exec, src: &Arc<Tex>, diagonal: bool, fade: f32, passes: i32) -> Result<Arc<Tex>> {
	const N: usize = 600;
	let f = fade.clamp(0.0, 0.999);
	let mut k = vec![0.0f64; 2 * N + 1];
	k[N] = 1.0;
	for s in 1..=passes as usize {
		let mut one = |i: usize| k[i] = k[i] * (1.0 - f as f64) + (k[i - s] + k[i + s]) * f as f64 * 0.5;
		(s..=2 * N - s).for_each(&mut one);
		(s..=2 * N - s).rev().for_each(&mut one);
	}
	let w: Vec<f32> = k[N..].iter().map(|v| *v as f32).collect();
	let n = w.iter().rposition(|v| *v > 1e-6).unwrap_or(0) + 1;
	let (a, b) = if diagonal { ([1.0, 1.0], [1.0, -1.0]) } else { ([1.0, 0.0], [0.0, 1.0]) };
	let (a, b) = (steps(x, src, a, &w[..n])?, steps(x, src, b, &w[..n])?);
	like(x, "cw_sum", &[1.0, 1.0], &[&a, &b], Fmt::Color)
}
/// Rays from every bright point: four looks, then four times as far, and so on.
fn streaks(x: &mut Exec, src: &Arc<Tex>, angles: &[f32], fade: f32, reach: f32, colors: f32) -> Result<Arc<Tex>> {
	// long rays need no small pixels
	let small = x.tex(src.w.div_ceil(2), src.h.div_ceil(2), Fmt::Color)?;
	x.run("cw_down", &[2.0, 2.0, 0.0, 0.0, 0.0], &[src], &[&small])?;
	let mut sum: Option<Arc<Tex>> = None;
	let passes = (reach.max(4.0) / 2.0).log(4.0).ceil().clamp(1.0, 6.0) as i32;
	for a in angles {
		let mut t = small.clone();
		for p in 0..passes {
			let b = 4f32.powi(p) * (reach / 2.0) / 4f32.powi(passes);
			let b = b.max(if p == 0 { 1.0 } else { 0.0 });
			// a ray is down to a share of itself at its end, whatever the size of the picture
			let f = fade.clamp(0.01, 1.0).powf(b * 4.0 / (reach / 2.0));
			t = like(x, "cw_streak", &[a.cos() * b, -a.sin() * b, f, if p == 0 { colors } else { 0.0 }], &[&t], Fmt::Color)?;
		}
		sum = Some(match sum {
			None => t,
			Some(s) => like(x, "cw_sum", &[1.0, 1.0], &[&s, &t], Fmt::Color)?,
		});
	}
	let s = sum.unwrap();
	let k = angles.len() as f32;
	let d = x.tex(src.w, src.h, Fmt::Color)?;
	let one = like(x, "cw_sum", &[1.0 / k.sqrt(), 0.0], &[&s, &s], Fmt::Color)?;
	x.run("cw_up_soft", &[], &[&one], &[&d])?;
	Ok(d)
}
/// Light of a point in the eye (Spencer, Shirley, Zimmerman and Greenberg 1995, "Physically-Based Glare Effects"), daylight eye,
/// with the angles of a picture `pixels` wide that fills 60 degrees.
fn scatter(r: f32, pixels: f32) -> f32 {
	let t = r * 60.0 / pixels;
	// the first and sharpest part is the picture itself
	let f1 = 20.91 / (t + 0.02).powi(3);
	let f2 = 72.37 / (t + 0.02).powi(2);
	0.478 * f1 + 0.138 * f2
}
fn fog(x: &mut Exec, src: &Arc<Tex>, size: f32) -> Result<Arc<Tex>> {
	let w = x.i.rect[2];
	let r = (size.clamp(0.0, 1.0) * 0.5 * w).max(6.0);
	fold(x, src, r, hash_all(&("fog", r.to_bits(), w.to_bits())), true, &|f| {
		let n = (r / f).ceil() as usize * 2 + 1;
		let end = r / f;
		Form::new(n, |a, b| {
			// the mean over the pixel where the light is strongest
			let m = if a.abs() + b.abs() < 3.0 { 6 } else { 1 };
			let mut s = 0.0;
			for i in 0..m * m {
				let (u, v) = (a + ((i % m) as f32 + 0.5) / m as f32 - 0.5, b + ((i / m) as f32 + 0.5) / m as f32 - 0.5);
				let l = u.hypot(v);
				s += scatter(l * f, w) * (1.0 - (l / end).powi(2)).max(0.0);
			}
			[s / (m * m) as f32; 3]
		})
	})
}
/// The whole formula of Spencer and others, with the angles of a view that gets narrower with the size: 180 degrees for 0, 10 for 1.
fn fog_even(x: &mut Exec, src: &Arc<Tex>, size: f32) -> Result<Arc<Tex>> {
	let long = src.w.max(src.h) as f32;
	let step = (180.0 - 170.0 * size.clamp(0.0, 1.0).cbrt()) / long;
	let at = move |r: f32| { let t = r * step; 0.384 * 2.61e6 * (-(t / 0.02).powi(2)).exp() + 0.478 * 20.91 / (t + 0.02).powi(3) + 0.138 * 72.37 / (t + 0.02).powi(2) };
	let r = (long * 0.5).max(6.0);
	// the middle is most of it, and stays as sharp as it is
	let n = r.ceil() as i32;
	let around: f64 = (-n..=n).flat_map(|j| (-n..=n).map(move |i| (i, j))).filter(|q| *q != (0, 0)).map(|(i, j)| (i as f32).hypot(j as f32)).filter(|l| *l <= r).map(|l| at(l) as f64).sum();
	let mid = at(0.0) as f64 / (at(0.0) as f64 + around);
	let t = fold(x, src, r, hash_all(&("fog_even", r.to_bits(), step.to_bits())), true, &|f| Form::new((r / f).ceil() as usize * 2 + 1, |a, b| { let l = a.hypot(b) * f; [if l == 0.0 || l > r { 0.0 } else { at(l) }; 3] }))?;
	like(x, "cw_sum", &[mid as f32, 1.0 - mid as f32], &[src, &t], Fmt::Color)
}
pub(super) fn rays(x: &mut Exec, src: &Arc<Tex>, at: [f32; 2], length: f32, fade: f32) -> Result<Arc<Tex>> {
	let r = x.i.rect;
	let p = [(r[0] + r[2] * at[0]) / 2.0, (r[1] + r[3] * (1.0 - at[1])) / 2.0];
	let mut t = x.tex(src.w.div_ceil(2), src.h.div_ceil(2), Fmt::Color)?;
	x.run("cw_down", &[2.0, 2.0, 0.0, 0.0, 0.0], &[src], &[&t])?;
	let most = r[2].hypot(r[3]) / 2.0;
	for part in [1.0 / 64.0, 1.0 / 8.0, 1.0] {
		t = like(x, "cw_rays", &[p[0], p[1], part, fade.clamp(0.001, 1.0), most, length.clamp(0.0, 1.0)], &[&t], Fmt::Color)?;
	}
	let d = x.tex(src.w, src.h, Fmt::Color)?;
	x.run("cw_up_soft", &[], &[&t], &[&d])?;
	Ok(d)
}

fn glare(x: &mut Exec, op: usize) -> Result<()> {
	let src = x.pic(op, "Image")?;
	let src = if src.w * src.h == 1 { x.whole(op, "Image")? } else { src };
	let kind = x.ops[op].ps("type");
	let n = |x: &mut Exec, s: &str| x.num(op, s);
	let (threshold, soft, most, strength, sat, size) = (n(x, "Threshold")?, n(x, "Smoothness")?, n(x, "Maximum")?, n(x, "Strength")?, n(x, "Saturation")?, n(x, "Size")?);
	let tint = x.one(op, "Tint")?;
	// The reference counts in pixels, of a smaller picture when that is good enough
	let even = x.ops[op].ps("measure") == "pixels";
	let mut from = src.clone();
	let small = if even { [1.0, 2.0, 4.0][pick(&QUALITY, &x.ops[op].ps("quality")) as usize] } else { 1.0 };
	if small > 1.0 {
		from = x.tex(src.w.div_ceil(small as u32), src.h.div_ceil(small as u32), Fmt::Color)?;
		x.run("cw_down", &[small, small, 0.0, 0.0, 0.0], &[&src], &[&from])?;
	}
	let bright = like(x, "cw_bright", &[threshold.max(0.0), soft.clamp(0.0, 1.0), most.max(0.0)], &[&from], Fmt::Color)?;
	let r = x.i.rect;
	let light = match kind.as_str() {
		"bloom" if even => bloom_even(x, &bright, size)?,
		"fog_glow" if even => fog_even(x, &bright, size)?,
		"streaks" if even => {
			let (n, turn, fade, colors) = (n(x, "Streaks")?.clamp(1.0, 16.0) as usize, n(x, "Angle")?, n(x, "Fade")?, n(x, "Color Modulation")?);
			let passes = x.num(op, "Iterations")?.clamp(1.0, 4.0) as i32;
			let a: Vec<f32> = (0..n).map(|i| turn + std::f32::consts::TAU * i as f32 / n as f32).collect();
			streaks_even(x, &bright, &a, fade.clamp(0.0, 1.0), passes, colors.clamp(0.0, 1.0))?
		}
		"simple_star" if even => {
			let (turn, fade, passes) = (n(x, "Angle")?, n(x, "Fade")?, n(x, "Iterations")?.clamp(2.0, 8.0) as i32 - 1);
			star_even(x, &bright, (2.0 * turn).sin().abs() > 0.5, fade, passes)?
		}
		"sun_beams" if even => {
			let at = [(r[0] + r[2] * n(x, "Sun X")?) / small, (r[1] + r[3] * (1.0 - n(x, "Sun Y")?)) / small];
			let far = size.clamp(0.0, 1.0) * r[2].hypot(r[3]) / small;
			like(x, "cw_rays_even", &[at[0], at[1], far, 256.0], &[&bright], Fmt::Color)?
		}
		"fog_glow" => fog(x, &bright, size)?,
		"streaks" | "simple_star" => {
			// (a star without an angle stands on its corners)
			let (count, turn, fade, colors) = if kind == "streaks" { (n(x, "Streaks")?.clamp(1.0, 16.0) as usize, n(x, "Angle")?, n(x, "Fade")?, n(x, "Color Modulation")?) } else { (4, if n(x, "Angle")? != 0.0 { n(x, "Angle")? } else { std::f32::consts::FRAC_PI_4 }, n(x, "Fade")?, 0.0) };
			let a: Vec<f32> = (0..count).map(|i| turn + std::f32::consts::TAU * i as f32 / count as f32).collect();
			streaks(x, &bright, &a, 1.0 - fade.clamp(0.0, 0.99), size * r[2] * 0.6, colors)?
		}
		"ghosts" => {
			let (count, colors) = (n(x, "Iterations")?.clamp(1.0, 8.0), n(x, "Color Modulation")?);
			let s = size * r[2] * 0.02;
			let soft = gauss(x, &bright, s, s, EXTEND, Fmt::Color)?;
			let z = x.i.size;
			onto(x, "cw_ghosts", &[count, colors, (r[0] + r[2] * 0.5) / z.0 as f32, (r[1] + r[3] * 0.5) / z.1 as f32], &[&soft], Fmt::Color)?
		}
		"sun_beams" => {
			let at = [n(x, "Sun X")?, n(x, "Sun Y")?];
			let fade = n(x, "Fade")?;
			rays(x, &bright, at, size, 1.0 - fade.clamp(0.0, 0.999))?
		}
		"kernel" => {
			// the light of a point as the user drew it
			let k = x.pic(op, "Kernel")?;
			let key = hash_all(&(x.ops[op].key, "kernel"));
			let px = x.read(&k)?;
			let (w, h) = (k.w as usize, k.h as usize);
			let s = w.min(h) as f32 * 0.5;
			let rad = (size * r[2] * 0.5).max(1.0);
			fold(x, &bright, rad, key, true, &|f| {
				let q = rad / f;
				Form::new(q.ceil() as usize * 2 + 1, |a, b| {
					let (u, v) = (a / q, b / q);
					if u.abs() > 1.0 || v.abs() > 1.0 {
						return [0.0; 3];
					}
					let p = px[((v * s + h as f32 * 0.5) as usize).min(h - 1) * w + ((u * s + w as f32 * 0.5) as usize).min(w - 1)];
					[p[0].max(0.0), p[1].max(0.0), p[2].max(0.0)]
				})
			})?
		}
		_ => bloom(x, &bright, size)?,
	};
	let add = [1.0, strength.max(0.0), tint[0], tint[1], tint[2], sat.max(0.0)];
	let t = onto(x, "cw_add", &add, &[&src, &light], Fmt::Color)?;
	let only = onto(x, "cw_add", &[0.0, add[1], add[2], add[3], add[4], add[5]], &[&src, &light], Fmt::Color)?;
	x.set(op, "Image", t);
	x.set(op, "Glare", only);
	let bright = if small > 1.0 { onto(x, "cw_up_soft", &[], &[&bright], Fmt::Color)? } else { bright };
	x.set(op, "Highlights", bright);
	Ok(())
}
fn sun_beams(x: &mut Exec, op: usize) -> Result<()> {
	let src = x.pic(op, "Image")?;
	let (a, b, l) = (x.num(op, "X")?, x.num(op, "Y")?, x.num(op, "Length")?);
	let t = rays(x, &src, [a, b], l, 1.0)?;
	x.set(op, "Image", t);
	Ok(())
}

pub(super) fn register() {
	let on = |k: &str| format!("type={k}");
	passes(
		Def::new("glare", "Glare", "filter")
			.desc("Bloom, stars, haze and reflections of the lens round bright things")
			.props([
				PropDef::choice("type", &TYPES).desc("Fog glow is how the eye scatters light; kernel takes the light of a point from a picture"),
				PropDef::choice("measure", &["frame", "pixels"]).label("Size By").desc("Frame: the light looks the same however large the picture is. Pixels: it reaches so many pixels").show_if("type=bloom|fog_glow|streaks|simple_star|sun_beams"),
				PropDef::choice("quality", &QUALITY).desc("Work on a picture a half or a quarter as large").show_if("measure=pixels"),
			])
			.inputs([
				image("Image"),
				S::float("Threshold", 1.0).min(0.0).desc("Only what is brighter shines"),
				S::factor("Smoothness", 0.1),
				S::float("Maximum", 0.0).min(0.0).desc("Brightest light that counts, 0 = no limit"),
				S::float("Strength", 1.0).min(0.0),
				S::float("Saturation", 1.0).range(0.0, 2.0),
				S::color("Tint", [1.0; 3]),
				S::factor("Size", 0.5).desc("How far the light reaches, as a share of the picture"),
				S::int("Streaks", 4).range(1.0, 16.0).show_if("type=streaks"),
				S::float("Angle", 0.0).show_if("type=streaks|simple_star"),
				S::int("Iterations", 4).range(1.0, 8.0).show_if("type=streaks|simple_star|ghosts").desc("How many reflections; how long rays are when they are counted in pixels"),
				S::factor("Fade", 0.9).show_if("type=streaks|simple_star|sun_beams"),
				S::factor("Color Modulation", 0.25).show_if("type=streaks|ghosts"),
				S::float("Sun X", 0.5).show_if(&on("sun_beams")),
				S::float("Sun Y", 0.8).show_if(&on("sun_beams")),
				input("Kernel").show_if(&on("kernel")),
			])
			.outputs([out("Image"), out("Glare"), out("Highlights")]),
		glare,
	);
	passes(Def::new("sun_beams", "Sun Beams", "filter").desc("The picture drawn out towards a light").inputs([image("Image"), S::float("X", 0.5), S::float("Y", 0.5), S::factor("Length", 0.3)]).outputs([out("Image")]), sun_beams);
}
