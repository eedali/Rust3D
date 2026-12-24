//! Blurs. A wide Gauss is worked out on a smaller picture: the mean of blocks, the line kernel and the cubic B-spline that
//! brings it back all widen by a known amount, so the sum of the variances is exactly what was asked for.
use super::super::card::{Fmt, Tex};
use super::super::kinds::{Kind, passes, passes_with};
use super::super::nodes::{EDGES, image, out, pick, relative};
use super::super::run::{Exec, hash_all};
use super::{like, onto};
use anyhow::Result;
use r3d_core::defs::{Def, PropDef, SocketDef as S};
use std::sync::Arc;

pub(super) const EXTEND: u32 = 1;

fn edges() -> PropDef {
	PropDef { options: vec![("extend".into(), "Extend".into()), ("transparent".into(), "Transparent".into()), ("repeat".into(), "Repeat".into()), ("mirror".into(), "Mirror".into())], ..PropDef::new("edges", "extend") }.desc("What lies beyond the edge of the picture")
}
fn edge(x: &Exec, op: usize) -> u32 {
	pick(&EDGES, &x.ops[op].ps("edges"))
}

/// Weights of a filter as pairs of pixels that are read with one look: (weight of the middle, [(place, weight)]).
fn pairs(w: &[f32]) -> (f32, Vec<(f32, f32)>) {
	let total = w[0] + 2.0 * w[1..].iter().sum::<f32>();
	let k = 1.0 / total;
	let mut out = Vec::new();
	let mut i = 1;
	while i < w.len() {
		let (a, b) = (w[i], w.get(i + 1).copied().unwrap_or(0.0));
		// two weights of one sign share a look
		if a * b > 0.0 {
			out.push((i as f32 + b / (a + b), (a + b) * k));
			i += 2;
		} else {
			if a != 0.0 {
				out.push((i as f32, a * k));
			}
			i += 1;
		}
	}
	(w[0] * k, out)
}
pub(super) fn line(x: &mut Exec, src: &Tex, dir: [f32; 2], w: &[f32], edge: u32, f: Fmt) -> Result<Arc<Tex>> {
	let (c, p) = pairs(w);
	let mut n = vec![dir[0], dir[1], edge as f32, p.len() as f32, c];
	n.extend(p.iter().flat_map(|p| [p.0, p.1]));
	like(x, "cw_line", &n, &[src], f)
}
/// The same with a look for every weight: pixels along a diagonal have no light between them.
pub(super) fn steps(x: &mut Exec, src: &Tex, dir: [f32; 2], w: &[f32]) -> Result<Arc<Tex>> {
	let mut n = vec![dir[0], dir[1], 0.0, w.len() as f32 - 1.0, w[0]];
	n.extend(w.iter().enumerate().skip(1).flat_map(|(i, w)| [i as f32, *w]));
	like(x, "cw_line", &n, &[src], Fmt::Color)
}
fn gauss_weights(s: f32) -> Vec<f32> {
	(0..=(s * 3.6).ceil().max(1.0) as usize).map(|i| (-0.5 * (i as f32 / s.max(1e-3)).powi(2)).exp()).collect()
}
/// How many times a deviation can be halved with the rest still wide enough to hide the smaller pixels.
fn halves(s: f32) -> u32 {
	if s < 6.0 { 0 } else { ((s / 3.0).log2().floor() as u32).min(7) }
}
/// Deviation that is left for the line kernel on a picture `2^k` times smaller.
fn rest(s: f32, k: u32) -> f32 {
	let f = (1u32 << k) as f32;
	if k == 0 { s } else { ((s * s - (f * f - 1.0) / 12.0) / (f * f) - 1.0 / 3.0).max(0.0).sqrt() }
}
/// A picture `f` times smaller, and the way back. Where the last pixels go on beyond the edge there is one more of them all
/// round: the mean of a block is not what lies outside.
fn down(x: &mut Exec, src: &Tex, f: [u32; 2], edge: u32, fmt: Fmt) -> Result<Arc<Tex>> {
	let m = f.map(|f| (edge == EXTEND && f > 1) as u32);
	let d = x.tex(src.w.div_ceil(f[0]) + 2 * m[0], src.h.div_ceil(f[1]) + 2 * m[1], fmt)?;
	x.run("cw_down", &[f[0] as f32, f[1] as f32, (edge == 0) as u32 as f32, m[0] as f32, m[1] as f32], &[src], &[&d])?;
	Ok(d)
}
fn up(x: &mut Exec, t: &Tex, src: &Tex, f: [u32; 2], edge: u32, fmt: Fmt) -> Result<Arc<Tex>> {
	let m = f.map(|f| (edge == EXTEND && f > 1) as u32 as f32);
	let d = x.tex(src.w, src.h, fmt)?;
	x.run("cw_up", &[f[0] as f32, f[1] as f32, m[0], m[1]], &[t], &[&d])?;
	Ok(d)
}
/// Gauss with a deviation in pixels along each axis.
pub(super) fn gauss(x: &mut Exec, src: &Arc<Tex>, sx: f32, sy: f32, edge: u32, f: Fmt) -> Result<Arc<Tex>> {
	// round and mirrored pictures cannot be made smaller without a seam
	let (kx, ky) = if edge > 1 { (0, 0) } else { (halves(sx), halves(sy)) };
	let mut t = src.clone();
	let by = [1u32 << kx, 1u32 << ky];
	if kx + ky > 0 {
		t = down(x, src, by, edge, f)?;
	}
	for (s, k, dir) in [(sx, kx, [1.0, 0.0]), (sy, ky, [0.0, 1.0])] {
		let r = rest(s, k);
		if r > 0.05 {
			// far beyond any picture nothing changes any more
			t = line(x, &t, dir, &gauss_weights(r.min(200.0)), edge, f)?;
		}
	}
	if kx + ky > 0 {
		t = up(x, &t, src, by, edge, f)?;
	}
	Ok(t)
}

const TYPES: [&str; 9] = ["gauss", "flat", "tent", "quad", "cubic", "catrom", "mitch", "fast_gauss", "disc"];
/// Filters by their usual formulas (Mitchell and Netravali 1988 for the cubic ones), cut off at the radius, which is 1 here.
/// The wide ones are a little narrower than the radius, so that what is cut off is next to nothing.
fn weight(kind: &str, t: f32) -> f32 {
	if t > 1.0 + 1e-5 {
		return 0.0;
	}
	let x = t * 1.6;
	let cubic = |b: f32, c: f32| {
		if x < 1.0 {
			((12.0 - 9.0 * b - 6.0 * c) * x.powi(3) + (-18.0 + 12.0 * b + 6.0 * c) * x * x + 6.0 - 2.0 * b) / 6.0
		} else if x < 2.0 {
			((-b - 6.0 * c) * x.powi(3) + (6.0 * b + 30.0 * c) * x * x + (-12.0 * b - 48.0 * c) * x + 8.0 * b + 24.0 * c) / 6.0
		} else {
			0.0
		}
	};
	match kind {
		"flat" => 1.0,
		"tent" => (1.0 - t).max(0.0),
		"quad" => if x < 0.5 { 0.75 - x * x } else { 0.5 * (1.5 - x).max(0.0).powi(2) },
		"cubic" => cubic(1.0, 0.0),
		"catrom" => cubic(0.0, 0.5),
		"mitch" => cubic(1.0 / 3.0, 1.0 / 3.0),
		_ => (-4.5 * t * t).exp(),
	}
}
/// A filter of any shape with a radius along each axis.
fn shaped(x: &mut Exec, src: &Arc<Tex>, kind: &str, rx: f32, ry: f32, edge: u32) -> Result<Arc<Tex>> {
	if kind == "fast_gauss" {
		return gauss(x, src, rx / 3.0, ry / 3.0, edge, Fmt::Color);
	}
	let mut t = src.clone();
	let small = |r: f32| if edge > 1 { 0 } else { (r / 64.0).max(1.0).log2().ceil() as u32 };
	let (fx, fy) = (1u32 << small(rx), 1u32 << small(ry));
	if fx * fy > 1 {
		t = down(x, src, [fx, fy], edge, Fmt::Color)?;
	}
	for (r, dir) in [(rx / fx as f32, [1.0, 0.0]), (ry / fy as f32, [0.0, 1.0])] {
		if r < 0.01 {
			continue;
		}
		// a box counts the part of the last pixel it covers
		let r = if kind == "flat" { r + 0.5 / if dir[0] > 0.0 { fx } else { fy } as f32 - 0.5 } else { r };
		let w: Vec<f32> = if kind == "flat" { (0..=(r + 0.5).ceil() as usize).map(|i| (r + 0.5 - (i as f32 - 0.5)).clamp(0.0, 1.0)).collect() } else { (0..=r.ceil() as usize).map(|i| weight(kind, i as f32 / r)).collect() };
		t = line(x, &t, dir, &w, edge, Fmt::Color)?;
	}
	if fx * fy > 1 {
		t = up(x, &t, src, [fx, fy], edge, Fmt::Color)?;
	}
	Ok(t)
}

// ---- kernels of any form
/// A kernel as numbers, an odd number of pixels in both directions, channel sums of 1.
#[derive(Clone)]
pub(super) struct Form {
	pub n: usize,
	pub v: Vec<[f32; 3]>,
	pub colored: bool,
}
impl Form {
	pub fn new(n: usize, f: impl Fn(f32, f32) -> [f32; 3] + Sync) -> Form {
		use rayon::prelude::*;
		let r = (n / 2) as f32;
		let mut v: Vec<[f32; 3]> = (0..n * n).into_par_iter().map(|i| f((i % n) as f32 - r, (i / n) as f32 - r)).collect();
		let mut s = [0.0f64; 3];
		for p in &v {
			for k in 0..3 {
				s[k] += p[k] as f64;
			}
		}
		let colored = v.iter().any(|p| (p[0] - p[1]).abs().max((p[2] - p[1]).abs()) > 1e-4 * p[1].abs().max(1e-6));
		for p in &mut v {
			for k in 0..3 {
				p[k] = if s[k] > 0.0 { (p[k] as f64 / s[k]) as f32 } else { 0.0 };
			}
		}
		Form { n, v, colored }
	}
}
/// The opening of a lens as a kernel of a radius in pixels.
pub(super) fn opening(r: f32, blades: f32, turn: f32, round: f32, cover: f32, shift: f32) -> Form {
	let n = (r.ceil() as usize + 1) * 2 + 1;
	let blade = move |x: f32, y: f32| {
		let l = x.hypot(y);
		if blades < 3.0 {
			return (l <= 1.0 && l >= cover) as u32 as f32;
		}
		let k = std::f32::consts::TAU / blades;
		let a = x.atan2(y) - turn;
		let b = a - k * (a / k).floor() - k * 0.5;
		let edge = (k * 0.5).cos() / b.cos() * (1.0 - round) + round;
		(l <= edge && l >= cover * edge) as u32 as f32
	};
	Form::new(n, move |x, y| {
		const S: i32 = 8;
		let mut s = [0.0f32; 3];
		// as in the shader of the Bokeh Image node
		let d = shift.abs().min(0.999);
		let part = [1.0 - if shift > 0.0 { d } else { 0.0 }, 1.0 - d * 0.5, 1.0 - if shift < 0.0 { d } else { 0.0 }];
		for j in 0..S {
			for i in 0..S {
				let (px, py) = ((x + (i as f32 + 0.5) / S as f32 - 0.5) / r, -(y + (j as f32 + 0.5) / S as f32 - 0.5) / r);
				for (k, z) in part.into_iter().enumerate() {
					s[k] += blade(px / z, py / z);
				}
				if d == 0.0 {
					(s[0], s[2]) = (s[1], s[1]);
				}
			}
		}
		s
	})
}
fn upload(x: &mut Exec, n: usize, v: &[[f32; 4]]) -> Result<Arc<Tex>> {
	let t = x.tex(n as u32, n as u32, Fmt::Full)?;
	x.write(&t, bytemuck::cast_slice(v));
	Ok(t)
}
const LONGEST: u32 = 2048;
/// A picture folded with a kernel: by hand when it is small, else by the way of the frequencies. `form` gives the kernel for a
/// picture so many times smaller than the canvas.
pub(super) fn fold(x: &mut Exec, src: &Arc<Tex>, radius: f32, key: u64, zero: bool, form: &dyn Fn(f32) -> Form) -> Result<Arc<Tex>> {
	if radius <= 5.0 {
		let f = form(1.0);
		let k = x.kept(hash_all(&(key, "small")), |x| {
			let v: Vec<[f32; 4]> = f.v.iter().map(|p| [p[0], p[1], p[2], (p[0] + p[1] + p[2]) / 3.0]).collect();
			upload(x, f.n, &v)
		})?;
		return like(x, "cw_direct", &[zero as u32 as f32], &[src, &k], Fmt::Color);
	}
	// so small that picture and kernel fit into the longest line
	let mut f = 1u32;
	while src.w.max(src.h).div_ceil(f) + 2 * (radius / f as f32).ceil() as u32 + 4 > LONGEST {
		f *= 2;
	}
	let small = if f > 1 {
		let d = x.tex(src.w.div_ceil(f), src.h.div_ceil(f), Fmt::Full)?;
		x.run("cw_down", &[f as f32, f as f32, zero as u32 as f32, 0.0, 0.0], &[src], &[&d])?;
		d
	} else {
		src.clone()
	};
	let margin = (radius / f as f32).ceil() as u32 + 2;
	let side = |n: u32| (n + 2 * margin).next_power_of_two().clamp(256, LONGEST);
	let (w, h) = (side(small.w), side(small.h));
	let form = form(f as f32);
	let twist = |n: u32, sign: f32, scale: f32| -> Vec<f32> {
		let mut v = vec![sign, scale, 0.0, 0.0];
		v.extend((0..n / 2).flat_map(|k| {
			let a = -std::f64::consts::TAU * k as f64 / n as f64;
			[a.cos() as f32, a.sin() as f32]
		}));
		v
	};
	let name = |p: &str, n: u32| format!("{p}#N = {n}u#LOG = {}u", n.trailing_zeros());
	// the spectrum of the kernel, one per channel when it is coloured
	let mut spectra = Vec::new();
	for ch in 0..if form.colored { 3 } else { 1 } {
		let k = hash_all(&(key, w, h, f, ch, "spectrum"));
		spectra.push(x.kept(k, |x| {
			let v: Vec<[f32; 4]> = form.v.iter().map(|p| [p[0], p[1], p[2], 0.0]).collect();
			let k = upload(x, form.n, &v)?;
			let a = x.tex(w, h, Fmt::Full)?;
			x.run("cw_kernel_pad", &[if form.colored { ch as f32 } else { 1.0 }], &[&k], &[&a])?;
			let b = x.tex(w, h, Fmt::Full)?;
			x.run_with(&name("cw_fft_rows", w), &twist(w, 1.0, 1.0), &[&a], &[], &[&b], Some([h, 1]))?;
			let c = x.tex(w, h, Fmt::Full)?;
			x.run_with(&name("cw_fft_columns", h), &twist(h, 1.0, 1.0), &[&b], &[], &[&c], Some([w, 1]))?;
			Ok(c)
		})?);
	}
	let a = x.tex(w, h, Fmt::Full)?;
	x.run("cw_pad", &[margin as f32, zero as u32 as f32], &[&small], &[&a])?;
	let b = x.tex(w, h, Fmt::Full)?;
	x.run_with(&name("cw_fft_rows", w), &twist(w, 1.0, 1.0), &[&a], &[], &[&b], Some([h, 1]))?;
	drop(a);
	let mut done = Vec::new();
	for s in &spectra {
		let c = x.tex(w, h, Fmt::Full)?;
		x.run_with(&name("cw_fft_through", h), &twist(h, 1.0, 1.0), &[&b, s], &[], &[&c], Some([w, 1]))?;
		let d = x.tex(w, h, Fmt::Full)?;
		x.run_with(&name("cw_fft_rows", w), &twist(w, -1.0, 1.0 / w as f32), &[&c], &[], &[&d], Some([h, 1]))?;
		let e = x.tex(small.w, small.h, Fmt::Full)?;
		x.run("cw_cut", &[], &[&d], &[&e])?;
		done.push(e);
	}
	let all = if done.len() == 3 { like(x, "cw_channels", &[], &[&done[0], &done[1], &done[2]], Fmt::Full)? } else { done.pop().unwrap() };
	let d = x.tex(src.w, src.h, Fmt::Color)?;
	x.run("cw_up_sharp", &[f as f32], &[&all], &[&d])?;
	Ok(d)
}

/// A blur whose width is a picture: 0 is sharp, `one` the widest.
fn varying(x: &mut Exec, src: &Arc<Tex>, size: &Tex, one: f32, most: f32, make: &mut dyn FnMut(&mut Exec, f32) -> Result<Arc<Tex>>) -> Result<Arc<Tex>> {
	let mut s = vec![0.0f32];
	let mut n = (most / 0.7).max(1.0).log2().ceil().clamp(1.0, 6.0) as i32;
	while n > 0 {
		n -= 1;
		s.push(most / (1 << n) as f32);
	}
	let mut t = Vec::new();
	for v in &s[1..] {
		t.push(make(x, *v)?);
	}
	let mut nums = vec![most, s.len() as f32];
	nums.extend(&s);
	nums.push(1.0 / one);
	let mut all: Vec<&Tex> = vec![src, size];
	all.extend((0..6).map(|i| &**t.get(i).unwrap_or(&t[t.len() - 1])));
	like(x, "cw_stack", &nums, &all, Fmt::Color)
}

/// Largest number of a picture.
fn top(x: &mut Exec, t: &Arc<Tex>) -> Result<f32> {
	let (_, b) = super::tone::facts(x, t, 0, true)?;
	x.flush()?;
	Ok(x.read(&b)?.first().map_or(0.0, |p| p[1]).max(0.0))
}
fn any(x: &mut Exec, src: &Arc<Tex>, kind: &str, rx: f32, ry: f32, edge: u32) -> Result<Arc<Tex>> {
	if kind != "disc" {
		return shaped(x, src, kind, rx, ry, edge);
	}
	let r = rx.max(ry);
	fold(x, src, r, hash_all(&("disc", r.to_bits())), edge == 0, &|f| opening(r / f, 0.0, 0.0, 1.0, 0.0, 0.0))
}
fn blur(x: &mut Exec, op: usize) -> Result<()> {
	let src = x.pic(op, "Image")?;
	let kind = x.ops[op].ps("type");
	let e = edge(x, op);
	// a picture may say the radius itself
	if let Some(s) = ["X", "Y"].into_iter().find(|s| x.varies(op, s))
		&& src.w * src.h > 1
	{
		let size = x.pic(op, s)?;
		let one = top(x, &size)?;
		let k = x.num(op, "Size")?.max(0.0);
		let r = x.px(op, one) * k;
		let t = if r < 0.05 { src } else { varying(x, &src, &size, one, r / 3.0, &mut |x, v| any(x, &src, &kind, v * 3.0, v * 3.0, e))? };
		x.set(op, "Image", t);
		return Ok(());
	}
	let k = if x.varies(op, "Size") { 1.0 } else { x.num(op, "Size")?.max(0.0) };
	let (a, b) = (x.num(op, "X")?, x.num(op, "Y")?);
	let (rx, ry) = (x.px(op, a.max(0.0)) * k, x.px(op, b.max(0.0)) * k);
	let t = if rx.max(ry) < 0.05 || src.w * src.h == 1 {
		src
	} else if x.varies(op, "Size") {
		let size = x.pic(op, "Size")?;
		let most = rx.max(ry) / 3.0;
		let s = src.clone();
		varying(x, &src, &size, 1.0, most, &mut |x, v| any(x, &s, &kind, rx * v / most, ry * v / most, e))?
	} else if x.ops[op].pb("round") && !matches!(kind.as_str(), "gauss" | "fast_gauss" | "disc") {
		// the filter goes by the distance and not by both axes
		let one = rx.max(ry);
		fold(x, &src, one, hash_all(&("round", &kind, rx.to_bits(), ry.to_bits())), e == 0, &|f| {
			let (a, b) = ((rx / f).max(1e-3), (ry / f).max(1e-3));
			Form::new((one / f).ceil() as usize * 2 + 1, |x, y| [weight(&kind, (x / a).hypot(y / b)); 3])
		})?
	} else {
		any(x, &src, &kind, rx, ry, e)?
	};
	x.set(op, "Image", t);
	Ok(())
}

fn bokeh_blur(x: &mut Exec, op: usize) -> Result<()> {
	let src = x.pic(op, "Image")?;
	let zero = edge(x, op) == 0;
	let own = x.varies(op, "Radius") && src.w * src.h > 1;
	let v = !own && x.varies(op, "Size");
	let s = if v { 1.0 } else { x.num(op, "Size")?.max(0.0) };
	let m = if own {
		let t = x.pic(op, "Radius")?;
		top(x, &t)?
	} else {
		x.num(op, "Radius")?
	};
	let r = x.px(op, m.max(0.0)) * s;
	if r < 0.3 || src.w * src.h == 1 {
		x.set(op, "Image", src);
		return Ok(());
	}
	// the opening: from a Bokeh Image node as it is, from any other picture by looking at it
	let (key, form): (u64, Box<dyn Fn(f32) -> Form>) = match x.ops[op].input("Bokeh").clone() {
		super::super::flat::In::From(i, _) if x.ops[i].kind() == "bokeh_image" => {
			let p = super::input::blades(x, i)?;
			(hash_all(&("bokeh", p.map(f32::to_bits))), Box::new(move |r| opening(r, p[0], p[1], p[2], p[3], p[4])))
		}
		super::super::flat::In::From(i, _) => {
			let k = x.ops[i].key;
			let t = x.pic(op, "Bokeh")?;
			x.flush()?;
			let px = x.read(&t)?;
			let (w, h) = (t.w as usize, t.h as usize);
			let square = w.min(h) as f32 * 0.5;
			(k, Box::new(move |r| {
				Form::new((r.ceil() as usize + 1) * 2 + 1, |a, b| {
					let mut s = [0.0; 3];
					for i in 0..16 {
						let (u, v) = ((a + (i % 4) as f32 * 0.25 - 0.375) / r, (b + (i / 4) as f32 * 0.25 - 0.375) / r);
						if u.abs() < 1.0 && v.abs() < 1.0 {
							let p = px[((v * square + h as f32 * 0.5) as usize).min(h - 1) * w + ((u * square + w as f32 * 0.5) as usize).min(w - 1)];
							for k in 0..3 {
								s[k] += p[k].max(0.0);
							}
						}
					}
					s
				})
			}))
		}
		_ => (1, Box::new(|r| opening(r, 0.0, 0.0, 1.0, 0.0, 0.0))),
	};
	let mut make = |x: &mut Exec, r: f32| {
		let k = hash_all(&(key, r.to_bits()));
		fold(x, &src, r, k, zero, &|f| form(r / f))
	};
	let t = if v || own {
		let size = x.pic(op, if own { "Radius" } else { "Size" })?;
		let s = src.clone();
		varying(x, &s, &size, if own { m } else { 1.0 }, r, &mut make)?
	} else {
		make(x, r)?
	};
	let t = if x.varies(op, "Bounding Box") {
		let b = x.pic(op, "Bounding Box")?;
		onto(x, "cw_mask_mix", &[1.0], &[&src, &t, &b], Fmt::Color)?
	} else {
		t
	};
	x.set(op, "Image", t);
	Ok(())
}

/// Every point of light becomes a picture: its pixels round the middle of the frame are the kernel.
fn convolve(x: &mut Exec, op: usize) -> Result<()> {
	let src = x.pic(op, "Image")?;
	if src.w * src.h == 1 {
		x.set(op, "Image", src);
		return Ok(());
	}
	let k = x.whole(op, "Kernel")?;
	let (key, even) = (hash_all(&(x.ops[op].key, "convolve")), x.ops[op].pb("normalize"));
	x.flush()?;
	let px = x.read(&k)?;
	let (w, h) = (k.w as i32, k.h as i32);
	let (cx, cy) = (w / 2, h / 2);
	// only as far as there is anything
	let r = (0..w * h).filter(|i| px[*i as usize][..3].iter().any(|v| *v != 0.0)).map(|i| (i % w - cx).abs().max((i / w - cy).abs())).max();
	let Some(r) = r else {
		x.set(op, "Image", src);
		return Ok(());
	};
	let at = |a: i32, b: i32| if a.abs() > r || b.abs() > r || a + cx < 0 || b + cy < 0 || a + cx >= w || b + cy >= h { [0.0; 4] } else { px[((b + cy) * w + a + cx) as usize] };
	let sum = (0..w * h).fold([0.0f64; 3], |s, i| std::array::from_fn(|k| s[k] + px[i as usize][k] as f64));
	let t = fold(x, &src, r as f32, key, edge(x, op) == 0, &|f| {
		let n = f.round().max(1.0) as i32;
		Form::new((r / n + 1) as usize * 2 + 1, |a, b| {
			let mut s = [0.0; 3];
			for j in 0..n {
				for i in 0..n {
					let p = at(a as i32 * n + i - n / 2, b as i32 * n + j - n / 2);
					for k in 0..3 {
						s[k] += p[k];
					}
				}
			}
			s
		})
	})?;
	// (the kernel itself always sums to one)
	let t = if even { t } else { like(x, "cw_gain", &sum.map(|v| v as f32), &[&t], Fmt::Color)? };
	x.set(op, "Image", t);
	Ok(())
}
fn directional(x: &mut Exec, op: usize) -> Result<()> {
	let src = x.pic(op, "Image")?;
	let n = |x: &mut Exec, s: &str| x.num(op, s);
	let (cx, cy, d, a, spin, zoom) = (n(x, "Center X")?, n(x, "Center Y")?, n(x, "Distance")?, n(x, "Angle")?, n(x, "Spin")?, n(x, "Zoom")?);
	let r = x.i.rect;
	let d = x.px(op, d);
	let nums = [r[0] + r[2] * cx, r[1] + r[3] * (1.0 - cy), a.cos() * d, -a.sin() * d, -spin, zoom, edge(x, op) as f32, x.ops[op].pb("centered") as u32 as f32];
	let t = onto(x, "cw_along", &nums, &[&src], Fmt::Color)?;
	x.set(op, "Image", t);
	Ok(())
}
fn bilateral(x: &mut Exec, op: usize) -> Result<()> {
	let src = x.pic(op, "Image")?;
	let by = if x.varies(op, "Determinator") { x.pic(op, "Determinator")? } else { src.clone() };
	let (s, c) = (x.num(op, "Size")?, x.num(op, "Threshold")?);
	let r = x.px(op, s).max(0.0);
	let hard = x.ops[op].ps("weights") == "hard";
	let t = if r < 0.5 { src } else { onto(x, "cw_bilateral", &[r, c.max(1e-4), if hard { 1.0 } else { (r / 9.0).max(1.0) }, hard as u8 as f32], &[&src, &by], Fmt::Color)? };
	x.set(op, "Image", t);
	Ok(())
}

/// What the lens of the camera does: sharp distance, and the radius of a point infinitely far as a share of the width.
fn lens(x: &mut Exec, op: usize) -> (f32, f32) {
	let own = x.ops[op].pf("fstop");
	let d = x.i.doc;
	let mm = d.scenes.get(x.i.scene).and_then(|s| d.objects.get(s.camera)).and_then(|o| d.cameras.get(o.data_id::<r3d_core::Camera>()?)).map(|c| (c.lens, c.dof.fstop));
	let (l, (mm, stop)) = match (x.i.lens, mm) {
		(Some(l), mm) => (l, mm.unwrap_or((50.0, 2.8))),
		_ => {
			x.note(op, "there is no camera: distance 10, 50 mm, f/2.8 are used");
			return (10.0, 0.05 / 2.8 * 0.5 / (0.72 * 10.0));
		}
	};
	// the lens as it is in the render, unless depth of field is off there or another stop is wanted
	let r = if own > 0.0 || l.aperture <= 0.0 { mm * 1e-3 / (2.0 * if own > 0.0 { own } else { stop }.max(0.01)) } else { l.aperture };
	(l.focus, r / (2.0 * l.tan * l.focus).max(1e-9))
}
fn defocus(x: &mut Exec, op: usize) -> Result<()> {
	let src = x.pic(op, "Image")?;
	let most = x.ops[op].pf("max_blur");
	let most = x.px(op, most).clamp(1.0, 256.0);
	let nums = if x.ops[op].pb("use_depth") {
		let (focus, share) = lens(x, op);
		[0.0, focus, share * x.i.rect[2], most]
	} else {
		let k = x.ops[op].pf("scale");
		[1.0, 0.0, x.px(op, k), most]
	};
	let z = x.pic(op, "Depth")?;
	let (a, b) = (x.canvas(Fmt::Color)?, x.canvas(Fmt::Num)?);
	x.run("cw_coc", &nums, &[&src, &z], &[&a, &b])?;
	let (tw, th) = (src.w.div_ceil(16), src.h.div_ceil(16));
	let t = x.tex(tw, th, Fmt::Full)?;
	x.run("cw_tiles", &[0.0], &[&b], &[&t])?;
	let u = x.tex(tw, th, Fmt::Full)?;
	x.run("cw_tiles", &[1.0, (most / 16.0).ceil() + 1.0], &[&t], &[&u])?;
	let o = &x.ops[op];
	let looks = if x.i.precise { 700.0 } else { [64.0, 160.0, 400.0][pick(&["low", "medium", "high"], &o.ps("quality")) as usize] };
	let nums = [looks, o.pi("blades") as f32, o.pf("rotation"), o.pf("roundness").clamp(0.0, 1.0)];
	let t = onto(x, "cw_defocus", &nums, &[&a, &b, &u], Fmt::Color)?;
	x.set(op, "Image", t);
	Ok(())
}
fn vector_blur(x: &mut Exec, op: usize) -> Result<()> {
	let src = x.pic(op, "Image")?;
	if !x.varies(op, "Speed") {
		x.set(op, "Image", src);
		return Ok(());
	}
	let (v, z) = (x.pic(op, "Speed")?, x.pic(op, "Depth")?);
	let shutter = x.num(op, "Shutter")?;
	let most = x.ops[op].pf("max_blur");
	let most = if most > 0.0 { x.px(op, most) } else { x.i.rect[2] * 0.1 }.clamp(1.0, 480.0);
	// speeds count in pixels of the finished picture, forward and back
	let k = shutter * x.i.rect[2] / x.i.full.0.max(1) as f32;
	let a = onto(x, "cw_velocity", &[k, most * 0.5], &[&v, &z], Fmt::Full)?;
	let (tw, th) = (src.w.div_ceil(16), src.h.div_ceil(16));
	let t = x.tex(tw, th, Fmt::Full)?;
	x.run("cw_fastest", &[0.0, 0.0], &[&a], &[&t])?;
	let u = x.tex(tw, th, Fmt::Full)?;
	x.run("cw_fastest", &[1.0, (most / 32.0).ceil().clamp(1.0, 8.0)], &[&t], &[&u])?;
	let n = x.ops[op].pi("samples") as f32;
	let t = onto(x, "cw_motion", &[n], &[&src, &a, &u], Fmt::Color)?;
	x.set(op, "Image", t);
	Ok(())
}

pub(super) fn register() {
	let size = || S::factor("Size", 1.0).desc("A share of the width: a picture blurs every place by its own");
	passes(
		Def::new("blur", "Blur", "blur").desc("Softens the picture").props([PropDef::choice("type", &TYPES).desc("Gauss: the radius holds three deviations. Disc: like a lens out of focus"), PropDef::new("round", false).desc("By the distance instead of along both axes; a Gauss is round anyway").show_if("type=flat|tent|quad|cubic|catrom|mitch"), edges(), relative()]).inputs([image("Image"), S::float("X", 20.0).min(0.0).desc("Radius across"), S::float("Y", 20.0).min(0.0).desc("Radius up and down"), size()]).outputs([out("Image")]),
		blur,
	);
	passes(
		Def::new("bokeh_blur", "Bokeh Blur", "blur").desc("Every point of light becomes the opening of the lens").props([edges(), relative()]).inputs([image("Image"), S::color("Bokeh", [1.0; 3]).desc("From a Bokeh Image node, or any picture"), S::float("Radius", 20.0).min(0.0), size(), S::factor("Bounding Box", 1.0).desc("Where to blur")]).outputs([out("Image")]),
		bokeh_blur,
	);
	passes(
		Def::new("convolve", "Convolve", "blur").desc("Every point of light becomes a small picture that lies in the middle of the frame").props([PropDef::new("normalize", true).desc("The light stays as much as it was"), edges()]).inputs([image("Image"), super::super::nodes::input("Kernel")]).outputs([out("Image")]),
		convolve,
	);
	passes(
		Def::new("directional_blur", "Directional Blur", "blur")
			.desc("The mean along a way: a push, a turn, a zoom or all of them")
			.props([PropDef::new("centered", false).desc("To both sides instead of one"), edges(), relative()])
			.inputs([image("Image"), S::factor("Center X", 0.5), S::factor("Center Y", 0.5), S::float("Distance", 0.0), S::float("Angle", 0.0), S::float("Spin", 0.0).desc("Turn round the middle"), S::float("Zoom", 0.0).desc("Growth, as a power of e")])
			.outputs([out("Image")]),
		directional,
	);
	passes(
		Def::new("bilateral_blur", "Bilateral Blur", "blur").desc("Smooths what is alike and leaves edges").props([PropDef::choice("weights", &["smooth", "hard"]).desc("Smooth: what is near and alike counts more. Hard: a square, in which all counts the same that differs by less than the threshold"), relative()]).inputs([image("Image"), S::color("Determinator", [1.0; 3]).desc("The picture that says what is alike; the picture itself without it"), S::float("Size", 8.0).min(0.0), S::float("Threshold", 0.1).min(0.0).desc("How different alike things may be")]).outputs([out("Image")]),
		bilateral,
	);
	passes_with(
		Def::new("defocus", "Defocus", "blur")
			.desc("Depth of field after the render, from the distance of things and the lens of the camera")
			.props([
				PropDef::new("use_depth", true).desc("Work the blur out from distances; off = the number is the radius itself"),
				PropDef::new("fstop", 0.0).min(0.0).label("F-Stop").desc("0 = that of the camera").show_if("use_depth=true"),
				PropDef::new("scale", 1.0).desc("Factor for the radius").show_if("use_depth=false"),
				PropDef::new("max_blur", 48.0).range(1.0, 256.0).desc("Largest radius"),
				PropDef::new("blades", 0i64).range(0.0, 16.0).desc("Blades of the lens, 0 = round"),
				PropDef::new("rotation", 0.0).unit("angle"),
				PropDef::new("roundness", 0.0).range(0.0, 1.0),
				PropDef::choice("quality", &["medium", "low", "high"]),
				relative(),
			])
			.inputs([image("Image"), S::float("Depth", 1e10)])
			.outputs([out("Image")]),
		// the lens lies in the document, not in the tree
		Kind { outside: Some(|_, i, h| super::super::flat::hash_of(&i.lens, h)), ..Default::default() },
		defocus,
	);
	passes(
		Def::new("vector_blur", "Vector Blur", "blur").desc("Motion blur after the render, from the motion pass").props([PropDef::new("samples", 32i64).range(4.0, 128.0), PropDef::new("max_blur", 0.0).min(0.0).desc("Longest way, 0 = a tenth of the width"), relative()]).inputs([image("Image"), S::vector("Speed", [0.0; 3]).desc("The motion pass"), S::float("Depth", 1.0), S::float("Shutter", 0.5).range(0.0, 2.0).desc("How long it is open, in frames")]).outputs([out("Image")]),
		vector_blur,
	);
}
