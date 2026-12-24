//! Maths, colour and texture nodes on the processor: the same meaning as in shaders.
use super::{Args, Block, Elem, Field, Kind, Run, register};
use crate::shader::{MATH_OPS, VECTOR_OPS, sky_air, sky_gain, sky_table, udim_tiles};
use crate::tex::image::{Edge, Filter, Picture, map_equi, map_mirror, map_sphere, map_tube};
use crate::tex::{self, Cells, Feature, Metric, NoiseKind, Octaves, Wall, fr, safe_div};
use anyhow::Result;
use glam::{Mat3, Vec2, Vec3, Vec4};
use r3d_core::{Image, Node};
use std::sync::Arc;

pub fn float_op(op: usize) -> fn(f32, f32, f32) -> f32 {
	const LIST: [fn(f32, f32, f32) -> f32; 41] = [
		|a, b, _| a + b,
		|a, b, _| a - b,
		|a, b, _| a * b,
		|a, b, _| safe_div(a, b),
		|a, b, c| a * b + c,
		|a, b, _| power(a, b),
		|a, b, _| if a > 0.0 && b > 0.0 && b != 1.0 { a.ln() / b.ln() } else { 0.0 },
		|a, _, _| a.max(0.0).sqrt(),
		|a, _, _| if a > 0.0 { 1.0 / a.sqrt() } else { 0.0 },
		|a, _, _| a.abs(),
		|a, _, _| a.exp(),
		|a, b, _| a.min(b),
		|a, b, _| a.max(b),
		|a, b, _| (a < b) as u8 as f32,
		|a, b, _| (a > b) as u8 as f32,
		|a, _, _| sign(a),
		|a, b, c| ((a - b).abs() <= c.max(1e-5)) as u8 as f32,
		smooth_min,
		|a, b, c| -smooth_min(-a, -b, c),
		|a, _, _| (a + 0.5).floor(),
		|a, _, _| a.floor(),
		|a, _, _| a.ceil(),
		|a, _, _| a.trunc(),
		|a, _, _| fr(a),
		|a, b, _| a - b * safe_div(a, b).trunc(),
		|a, b, _| a - b * safe_div(a, b).floor(),
		|a, b, c| a - (b - c) * safe_div(a - c, b - c).floor(),
		|a, b, _| b * safe_div(a, b).floor(),
		|a, b, _| (fr(safe_div(a - b, 2.0 * b)) * 2.0 * b - b).abs(),
		|a, _, _| a.sin(),
		|a, _, _| a.cos(),
		|a, _, _| a.tan(),
		|a, _, _| a.clamp(-1.0, 1.0).asin(),
		|a, _, _| a.clamp(-1.0, 1.0).acos(),
		|a, _, _| a.atan(),
		|a, b, _| a.atan2(b),
		|a, _, _| a.sinh(),
		|a, _, _| a.cosh(),
		|a, _, _| a.tanh(),
		|a, _, _| a.to_radians(),
		|a, _, _| a.to_degrees(),
	];
	LIST[op]
}
pub fn sign(a: f32) -> f32 {
	if a == 0.0 { 0.0 } else { a.signum() }
}
fn power(a: f32, b: f32) -> f32 {
	if a > 0.0 {
		a.powf(b)
	} else if a < 0.0 && b == b.floor() {
		(-a).powf(b) * if fr(b * 0.5) < 0.25 { 1.0 } else { -1.0 }
	} else {
		0.0
	}
}
pub fn smooth_min(a: f32, b: f32, k: f32) -> f32 {
	if k <= 0.0 {
		return a.min(b);
	}
	let h = (k - (a - b).abs()).max(0.0) / k;
	a.min(b) - h * h * h * k * (1.0 / 6.0)
}
fn each(v: Vec3, f: impl Fn(f32) -> f32) -> Vec3 {
	Vec3::new(f(v.x), f(v.y), f(v.z))
}
fn each2(a: Vec3, b: Vec3, f: impl Fn(f32, f32) -> f32) -> Vec3 {
	Vec3::new(f(a.x, b.x), f(a.y, b.y), f(a.z, b.z))
}
pub fn div3(a: Vec3, b: Vec3) -> Vec3 {
	each2(a, b, safe_div)
}
/// The scalar functions that matter most as loops of their own, so that they become vector instructions.
fn math(op: usize, a: &Field, b: &Field, c: &Field) -> Field {
	match op {
		0 => a.zip(b, |a: f32, b: f32| a + b),
		1 => a.zip(b, |a: f32, b: f32| a - b),
		2 => a.zip(b, |a: f32, b: f32| a * b),
		3 => a.zip(b, |a: f32, b: f32| if b == 0.0 { 0.0 } else { a / b }),
		4 => Field::zip3(a, b, c, |a: f32, b: f32, c: f32| a * b + c),
		7 => a.map(|a: f32| a.max(0.0).sqrt()),
		9 => a.map(|a: f32| a.abs()),
		11 => a.zip(b, |a: f32, b: f32| a.min(b)),
		12 => a.zip(b, |a: f32, b: f32| a.max(b)),
		13 => a.zip(b, |a: f32, b: f32| (a < b) as u8 as f32),
		14 => a.zip(b, |a: f32, b: f32| (a > b) as u8 as f32),
		20 => a.map(|a: f32| a.floor()),
		23 => a.map(|a: f32| a - a.floor()),
		_ => {
			let f = float_op(op);
			Field::zip3(a, b, c, f)
		}
	}
}
fn find(list: &[&str], s: &str) -> usize {
	list.iter().position(|x| *x == s).unwrap_or(0)
}
fn dims(r: &mut Run, n: &Node) -> usize {
	match r.ps(n, "dimensions").as_str() {
		"1d" => 1,
		"2d" => 2,
		"4d" => 4,
		_ => 3,
	}
}
fn vector(r: &mut Run, n: &Node) -> Result<Field> {
	r.field_or(n, "Vector", Field::position, Kind::Vec)
}
fn colour(r: &mut Run, n: &Node, s: &str) -> Result<Field> {
	r.field(n, s, Kind::Color)
}
fn f(r: &mut Run, n: &Node, s: &str) -> Result<Field> {
	r.field(n, s, Kind::Float)
}
fn v(r: &mut Run, n: &Node, s: &str) -> Result<Field> {
	r.field(n, s, Kind::Vec)
}
/// Coordinates of any number of dimensions as four numbers, scaled; unused ones are 0.
fn point4(r: &mut Run, n: &Node, d: usize, scale: &Field) -> Result<Field> {
	let p = if d > 1 { vector(r, n)? } else { Vec3::ZERO.into() };
	let w = if d == 1 || d == 4 { f(r, n, "W")? } else { 0.0f32.into() };
	Ok(Field::zip3(&p, &w, scale, move |p: Vec3, w: f32, s: f32| match d {
		1 => Vec4::new(w * s, 0.0, 0.0, 0.0),
		2 => Vec4::new(p.x * s, p.y * s, 0.0, 0.0),
		3 => p.extend(0.0) * s,
		_ => p.extend(w) * s,
	}))
}
fn noise(r: &mut Run, n: &Node) -> Result<()> {
	let d = dims(r, n);
	let kind = NoiseKind::parse(&r.ps(n, "type"), r.pb(n, "normalize"));
	let w = if d == 1 || d == 4 { f(r, n, "W")? } else { 0.0f32.into() };
	let args = vec![vector(r, n)?, w, f(r, n, "Scale")?, f(r, n, "Detail")?, f(r, n, "Roughness")?, f(r, n, "Lacunarity")?, f(r, n, "Distortion")?, f(r, n, "Offset")?, f(r, n, "Gain")?];
	let make = move |c: usize| {
		let add = tex::hash::shift::<3>(if c == 0 { 0 } else { 2 + c }).map(|v| if c == 0 { 0.0 } else { v });
		Field::kernel(Kind::Float, args.clone(), move |a, o| {
			let out = &mut f32::block(o)[..a.n];
			let p = a.get::<Vec3>(0);
			let g: [&[f32]; 8] = std::array::from_fn(|i| a.get::<f32>(i + 1));
			let set = |i: usize| Octaves { detail: g[2][i], rough: g[3][i], lac: g[4][i], offset: g[6][i], gain: g[7][i] };
			if a.n > 0 && d == 3 && (2..9).all(|i| a.same(i)) {
				return tex::wide::fractal3(kind, p, g[1][0], add, g[5][0], &set(0), out);
			}
			for (i, o) in out.iter_mut().enumerate() {
				let (s, k, q, w, x) = (g[1][i], g[5][i], p[i], g[0][i], set(i));
				*o = match d {
					1 => tex::fractal(kind, tex::channel(tex::distort([w * s], k), c), &x),
					2 => tex::fractal(kind, tex::channel(tex::distort([q.x * s, q.y * s], k), c), &x),
					3 => tex::fractal(kind, tex::channel(tex::distort([q.x * s, q.y * s, q.z * s], k), c), &x),
					_ => tex::fractal(kind, tex::channel(tex::distort([q.x * s, q.y * s, q.z * s, w * s], k), c), &x),
				};
			}
		})
	};
	let fac = make(0);
	if r.used(n, "Color") {
		r.out(n, "Color", Field::zip3(&fac, &make(1), &make(2), |a: f32, b: f32, c: f32| Vec4::new(a, b, c, 1.0)));
	}
	r.out(n, "Fac", fac);
	Ok(())
}
fn voronoi(r: &mut Run, n: &Node) -> Result<()> {
	let d = dims(r, n);
	let scale = f(r, n, "Scale")?;
	let p = point4(r, n, d, &scale)?;
	let (feature, metric, unit) = (Feature::parse(&r.ps(n, "feature")), Metric::parse(&r.ps(n, "metric")), r.pb(n, "normalize"));
	let args: Vec<Field> = [Ok(p)].into_iter().chain(["Detail", "Roughness", "Lacunarity", "Smoothness", "Exponent", "Randomness"].iter().map(|s| f(r, n, s))).collect::<Result<_>>()?;
	let set = move |a: &Args, i: usize| {
		let g = |k: usize| a.get::<f32>(k)[i];
		Cells {
			feature,
			metric,
			random: g(6).clamp(0.0, 1.0),
			exponent: if metric == Metric::Minkowski { g(5).max(1e-3) } else { 1.0 },
			soft: if feature == Feature::Smooth { g(4).clamp(0.0, 1.0) * 0.5 } else { 0.0 },
			detail: g(1),
			rough: g(2),
			lac: g(3),
		}
	};
	let col = args.clone();
	// distance and place come out of one pass; the colour is asked for less often
	let dp = Field::kernel(Kind::Color, args.clone(), move |a, o| {
		let p = a.get::<Vec4>(0);
		for (i, o) in Vec4::block(o)[..a.n].iter_mut().enumerate() {
			let c = set(a, i);
			let x = tex::voronoi_dim(d, p[i], &c, unit);
			*o = Vec4::new(x.d, x.p.x, x.p.y, if d == 1 { x.p.x } else if d == 4 { x.p.w } else { x.p.z });
		}
	});
	let color = Field::kernel(Kind::Color, col, move |a, o| {
		let p = a.get::<Vec4>(0);
		for (i, o) in Vec4::block(o)[..a.n].iter_mut().enumerate() {
			*o = tex::voronoi_dim(d, p[i], &set(a, i), unit).c.extend(1.0);
		}
	});
	let dist = dp.map(|v: Vec4| v.x);
	r.out(n, "Distance", dist.clone());
	r.out(n, "Radius", dist);
	r.out(n, "Color", color);
	let place = if d == 4 {
		// three numbers of the place do not fit beside the distance: once more
		let mut a = args;
		a.push(scale.clone());
		Field::kernel(Kind::Vec, a, move |a, o| {
			let (p, s) = (a.get::<Vec4>(0), a.get::<f32>(7));
			for (i, o) in Vec3::block(o)[..a.n].iter_mut().enumerate() {
				*o = div3(tex::voronoi_dim(d, p[i], &set(a, i), unit).p.truncate(), Vec3::splat(s[i]));
			}
		})
	} else {
		dp.zip(&scale, move |v: Vec4, s: f32| if d == 1 { Vec3::ZERO } else { div3(Vec3::new(v.y, v.z, if d == 2 { 0.0 } else { v.w }), Vec3::splat(s)) })
	};
	r.out(n, "Position", place);
	r.out(n, "W", dp.zip(&scale, |v: Vec4, s: f32| safe_div(v.w, s)));
	Ok(())
}
fn mix_color(r: &mut Run, n: &Node) -> Result<()> {
	let (fac, a, b) = (f(r, n, "Fac")?, colour(r, n, "A")?, colour(r, n, "B")?);
	let mode = find(tex::BLENDS, &r.ps(n, "blend"));
	let (clamp, unit, part) = (r.pb(n, "clamp"), r.pb(n, "normalize"), r.pb(n, "clamp_factor"));
	r.out(
		n,
		"Result",
		Field::zip3(&fac, &a, &b, move |f: f32, a: Vec4, b: Vec4| {
			let f = if part { f.clamp(0.0, 1.0) } else { f };
			let (x, y) = (a.truncate(), b.truncate());
			let mut c = tex::blended(mode, x, y, f);
			if clamp {
				c = c.clamp(Vec3::ZERO, Vec3::ONE);
			}
			if unit {
				c = c.normalize_or_zero();
			}
			c.extend(a.w + (b.w - a.w) * if mode == 0 { f } else { 0.0 })
		}),
	);
	Ok(())
}
fn image(r: &mut Run, n: &Node) -> Result<()> {
	let id = match r.reference::<Image>(n, "Image")? {
		Some(i) => Some(i),
		None => r.id::<Image>(n, "image"),
	};
	let look = |i| r.doc.images.get(i).and_then(Picture::new);
	let Some(p) = id.and_then(look) else {
		r.warn(n, "no picture to look at");
		r.out(n, "Color", Vec4::new(1.0, 0.0, 1.0, 1.0));
		r.out(n, "Alpha", 1.0f32);
		return Ok(());
	};
	let tiles: Vec<(i32, Picture)> = udim_tiles(r.doc, id.unwrap()).into_iter().filter_map(|(k, i)| Some((k, look(i)?))).collect();
	let uv = r.field_or(n, "Vector", || Field::named(Kind::Vec, "uv"), Kind::Vec)?;
	let (filter, edge, proj, blend) = (Filter::parse(&r.ps(n, "interpolation")), Edge::parse(&r.ps(n, "extension")), r.ps(n, "projection"), r.pf(n, "box_blend"));
	let c = if proj == "box" {
		uv.zip(&Field::normal(), move |v: Vec3, m: Vec3| {
			let mut w = each(m.abs(), |x| x.powf(1.0 / blend.max(0.01)));
			w /= w.x + w.y + w.z;
			let flip = |x: f32, s: f32| if s >= 0.0 { x } else { -x };
			p.at(Vec2::new(flip(v.y, m.x), v.z), filter, edge) * w.x + p.at(Vec2::new(-flip(-v.x, m.y), v.z), filter, edge) * w.y + p.at(Vec2::new(flip(v.x, m.z), v.y), filter, edge) * w.z
		})
	} else {
		uv.map(move |v: Vec3| match proj.as_str() {
			"sphere" => p.at(map_sphere(v), filter, edge),
			"tube" => p.at(map_tube(v), filter, edge),
			_ if tiles.is_empty() => p.at(v.truncate(), filter, edge),
			_ => {
				let q = v.truncate();
				let k = 1001 + q.x.floor() as i32 + 10 * q.y.floor() as i32;
				tiles.iter().find(|t| t.0 == k).map(|t| &t.1).unwrap_or(&p).at(q - q.floor(), filter, Edge::Extend)
			}
		})
	};
	r.out(n, "Alpha", c.map(|c: Vec4| c.w));
	r.out(n, "Color", c);
	Ok(())
}
fn split3(r: &mut Run, n: &Node, x: &Field, names: [&str; 3]) {
	for (i, o) in names.iter().enumerate() {
		r.out(n, o, x.map(move |v: Vec3| v[i]));
	}
}
fn map_range(r: &mut Run, n: &Node) -> Result<()> {
	let mode = find(&["linear", "stepped", "smoothstep", "smootherstep"], &r.ps(n, "interpolation")) as u32;
	let clamp = r.pb(n, "clamp");
	let args: Vec<Field> = ["Value", "From Min", "From Max", "To Min", "To Max", "Steps"].iter().map(|s| f(r, n, s)).collect::<Result<_>>()?;
	r.out(
		n,
		"Result",
		Field::kernel(Kind::Float, args, move |a, o| {
			let c: [&[f32]; 6] = std::array::from_fn(|i| a.get::<f32>(i));
			for (i, o) in f32::block(o)[..a.n].iter_mut().enumerate() {
				*o = tex::map_range(c[0][i], c[1][i], c[2][i], c[3][i], c[4][i], c[5][i], mode, clamp);
			}
		}),
	);
	Ok(())
}
fn vector_math(r: &mut Run, n: &Node) -> Result<()> {
	let op = r.ps(n, "operation");
	let (a, b, c, s) = (v(r, n, "A")?, v(r, n, "B")?, v(r, n, "C")?, f(r, n, "Scale")?);
	let unit = |v: Vec3| v.normalize_or_zero();
	let two = |g: fn(Vec3, Vec3) -> Vec3| a.zip(&b, g);
	let one = |g: fn(Vec3) -> Vec3| a.map(g);
	let mut value: Field = 0.0f32.into();
	let e: Field = match op.as_str() {
		"subtract" => a.zip(&b, |a: Vec3, b: Vec3| a - b),
		"multiply" => a.zip(&b, |a: Vec3, b: Vec3| a * b),
		"divide" => two(div3),
		"multiply_add" => Field::zip3(&a, &b, &c, |a: Vec3, b: Vec3, c: Vec3| a * b + c),
		"cross" => two(|a, b| a.cross(b)),
		"project" => two(|a, b| if b == Vec3::ZERO { b } else { b * (a.dot(b) / b.dot(b)) }),
		"reflect" => a.zip(&b, move |a: Vec3, b: Vec3| a - 2.0 * a.dot(unit(b)) * unit(b)),
		"refract" => Field::zip3(&a, &b, &s, move |a: Vec3, b: Vec3, eta: f32| {
			let b = unit(b);
			let d = a.dot(b);
			let k = 1.0 - eta * eta * (1.0 - d * d);
			if k < 0.0 { Vec3::ZERO } else { a * eta - b * (eta * d + k.sqrt()) }
		}),
		"faceforward" => Field::zip3(&a, &b, &c, |a: Vec3, b: Vec3, c: Vec3| if c.dot(b) < 0.0 { a } else { -a }),
		"dot" | "distance" | "length" => {
			value = match op.as_str() {
				"dot" => a.zip(&b, |a: Vec3, b: Vec3| a.dot(b)),
				"distance" => a.zip(&b, |a: Vec3, b: Vec3| a.distance(b)),
				_ => a.map(|a: Vec3| a.length()),
			};
			Vec3::ZERO.into()
		}
		"scale" => a.zip(&s, |a: Vec3, s: f32| a * s),
		"normalize" => a.map(unit),
		"absolute" => one(|a| a.abs()),
		"power" => two(|a, b| each2(a, b, power)),
		"sign" => one(|a| each(a, sign)),
		"minimum" => two(|a, b| a.min(b)),
		"maximum" => two(|a, b| a.max(b)),
		"floor" => one(|a| a.floor()),
		"ceil" => one(|a| a.ceil()),
		"fraction" => one(|a| a - a.floor()),
		"modulo" => two(|a, b| a - b * each(div3(a, b), f32::trunc)),
		"wrap" => Field::zip3(&a, &b, &c, |a: Vec3, hi: Vec3, lo: Vec3| Vec3::from_array(std::array::from_fn(|i| if hi[i] == lo[i] { lo[i] } else { a[i] - (hi[i] - lo[i]) * ((a[i] - lo[i]) / (hi[i] - lo[i])).floor() }))),
		"snap" => two(|a, b| div3(a, b).floor() * b),
		"sine" => one(|a| each(a, f32::sin)),
		"cosine" => one(|a| each(a, f32::cos)),
		"tangent" => one(|a| each(a, f32::tan)),
		"round" => one(|a| a.round()),
		_ => a.zip(&b, |a: Vec3, b: Vec3| a + b),
	};
	debug_assert!(VECTOR_OPS.contains(&op.as_str()));
	r.out(n, "Vector", e);
	r.out(n, "Value", value);
	Ok(())
}
fn turn(v: Vec3, axis: Vec3, a: f32) -> Vec3 {
	let l = axis.length();
	if l == 0.0 {
		return v;
	}
	let k = axis / l;
	let c = a.cos();
	v * c + k.cross(v) * a.sin() + k * (k.dot(v) * (1.0 - c))
}

/// Sector of a (rounded) polygon round the origin: place in it, its number, half its width, how far it is turned.
pub fn sector(q: Vec2, sides: f32, soft: f32, unit: bool) -> (Vec2, f32, f32, f32) {
	use std::f32::consts::{PI, TAU};
	const STEEP: f32 = std::f32::consts::FRAC_PI_2 - 1e-4;
	let (s, b, r) = (sides.max(2.0), soft.clamp(0.0, 1.0), q.length());
	let th = q.y.atan2(q.x).rem_euclid(TAU);
	let a = TAU / s;
	let i = (th / a).floor();
	let (lo, hi) = (i * a, (i * a + a).min(TAU));
	let (mid, h) = ((lo + hi) * 0.5, ((hi - lo) * 0.5).max(1e-6));
	let f = th - mid;
	let g = f.abs();
	// a last sector that is narrower keeps its corners on the same circle
	let part = if hi - lo < a - 1e-5 && s > 2.0 { (PI / s).cos() / h.cos().max(1e-6) } else { 1.0 };
	let f0 = if b <= 0.0 { h } else { ((1.0 - b) * h.min(STEEP).tan()).atan() };
	let t0 = f0.min(STEEP).tan();
	let straight = g <= f0;
	let d = (1.0 - b) / h.cos().max(1e-6);
	let e = d * (h - g).sin();
	let l = r * part / if straight { 1.0 / g.cos().max(1e-6) } else { d * (h - g).cos() + (b * b - e * e).max(0.0).sqrt() };
	let flat = s == 2.0 && b <= 0.0;
	let x = if straight { g.min(STEEP).tan() } else { t0 + g - f0 };
	let wide = if flat { 0.0 } else { t0 + h - f0 };
	let p = match (unit, flat) {
		(true, true) => Vec2::new(r * f.sin() * 0.5 + 0.5, l),
		(true, _) => Vec2::new(f.signum() * x / (2.0 * wide).max(1e-9) + 0.5, l),
		(_, true) => Vec2::new(r * f.sin(), l - 1.0),
		_ => Vec2::new(f.signum() * if straight { l * x } else { l * t0 + g - f0 }, l - 1.0),
	};
	(p, i, wide, mid)
}

pub fn init() {
	register("value", |r, n| {
		let v = r.pf(n, "value");
		r.out(n, "Value", v);
		Ok(())
	});
	register("rgb", |r, n| {
		let v = r.param(n, "color").vec4();
		r.out(n, "Color", v);
		Ok(())
	});
	register("math", |r, n| {
		let op = find(MATH_OPS, &r.ps(n, "operation"));
		let (a, b, c) = (f(r, n, "A")?, f(r, n, "B")?, f(r, n, "C")?);
		let e = math(op, &a, &b, &c);
		let e = if r.pb(n, "clamp") { e.map(|x: f32| x.clamp(0.0, 1.0)) } else { e };
		r.out(n, "Value", e);
		Ok(())
	});
	register("vector_math", vector_math);
	register("mix", mix_color);
	register("mix_float", |r, n| {
		let (t, a, b, k) = (f(r, n, "Fac")?, f(r, n, "A")?, f(r, n, "B")?, r.pb(n, "clamp_factor"));
		r.out(n, "Result", Field::zip3(&t, &a, &b, move |t: f32, a: f32, b: f32| tex::mix(a, b, if k { t.clamp(0.0, 1.0) } else { t })));
		Ok(())
	});
	register("mix_vector", |r, n| {
		let t = if r.ps(n, "factor_mode") == "uniform" { f(r, n, "Fac")?.to(Kind::Vec) } else { v(r, n, "Factor")? };
		let (a, b, k) = (v(r, n, "A")?, v(r, n, "B")?, r.pb(n, "clamp_factor"));
		r.out(n, "Result", Field::zip3(&t, &a, &b, move |t: Vec3, a: Vec3, b: Vec3| {
			let t = if k { t.clamp(Vec3::ZERO, Vec3::ONE) } else { t };
			a * (1.0 - t) + b * t
		}));
		Ok(())
	});
	register("mapping", |r, n| {
		let p = vector(r, n)?;
		let (l, e, s) = (v(r, n, "Location")?, v(r, n, "Rotation")?, v(r, n, "Scale")?);
		let kind = find(&["point", "texture", "vector", "normal"], &r.ps(n, "type"));
		r.out(
			n,
			"Vector",
			Field::kernel(Kind::Vec, vec![p, l, e.map(|e: Vec3| super::euler(e)), s], move |a, o| {
				let (p, l, q, s) = (a.get::<Vec3>(0), a.get::<Vec3>(1), a.get::<glam::Quat>(2), a.get::<Vec3>(3));
				let fixed = a.same(2) && a.n > 0;
				let m = if fixed { Mat3::from_quat(q[0]) } else { Mat3::IDENTITY };
				for (i, o) in Vec3::block(o)[..a.n].iter_mut().enumerate() {
					let m = if fixed { m } else { Mat3::from_quat(q[i]) };
					*o = match kind {
						1 => m.transpose() * (p[i] - l[i]) / s[i],
						2 => m * (p[i] * s[i]),
						3 => (m * (p[i] / s[i])).normalize_or_zero(),
						_ => m * (p[i] * s[i]) + l[i],
					};
				}
			}),
		);
		Ok(())
	});
	register("vector_rotate", |r, n| {
		let (p, c) = (v(r, n, "Vector")?, v(r, n, "Center")?);
		let inv = r.pb(n, "invert");
		let kind = r.ps(n, "type");
		let e = if kind == "euler" {
			let e = v(r, n, "Rotation")?;
			Field::zip3(&p, &c, &e, move |p: Vec3, c: Vec3, e: Vec3| {
				let q = super::euler(e);
				(if inv { q.inverse() } else { q }) * (p - c) + c
			})
		} else {
			let axis: Field = match kind.as_str() {
				"x" => Vec3::X.into(),
				"y" => Vec3::Y.into(),
				"z" => Vec3::Z.into(),
				_ => v(r, n, "Axis")?,
			};
			let a = f(r, n, "Angle")?;
			let d = p.zip(&c, |p: Vec3, c: Vec3| p - c);
			Field::zip3(&d, &axis, &a, move |d: Vec3, k: Vec3, a: f32| turn(d, k, if inv { -a } else { a })).zip(&c, |d: Vec3, c: Vec3| d + c)
		};
		r.out(n, "Vector", e);
		Ok(())
	});
	register("normal", |r, n| {
		let d = r.param(n, "direction").vec3().normalize_or(Vec3::Z);
		let m = r.field_or(n, "Normal", Field::normal, Kind::Vec)?;
		r.out(n, "Normal", d);
		r.out(n, "Dot", m.map(move |m: Vec3| m.normalize_or_zero().dot(d)));
		Ok(())
	});
	register("map_range", map_range);
	register("map_range_vector", |r, n| {
		let mode = find(&["linear", "stepped", "smoothstep", "smootherstep"], &r.ps(n, "interpolation")) as u32;
		let clamp = r.pb(n, "clamp");
		let args: Vec<Field> = ["Vector", "From Min", "From Max", "To Min", "To Max", "Steps"].iter().map(|s| v(r, n, s)).collect::<Result<_>>()?;
		r.out(
			n,
			"Vector",
			Field::kernel(Kind::Vec, args, move |a, o| {
				let c: [&[Vec3]; 6] = std::array::from_fn(|i| a.get::<Vec3>(i));
				for (i, o) in Vec3::block(o)[..a.n].iter_mut().enumerate() {
					*o = Vec3::from_array(std::array::from_fn(|k| tex::map_range(c[0][i][k], c[1][i][k], c[2][i][k], c[3][i][k], c[4][i][k], c[5][i][k], mode, clamp)));
				}
			}),
		);
		Ok(())
	});
	register("clamp", |r, n| {
		let range = r.ps(n, "type") == "range";
		let (x, a, b) = (f(r, n, "Value")?, f(r, n, "Min")?, f(r, n, "Max")?);
		r.out(n, "Result", Field::zip3(&x, &a, &b, move |x: f32, a: f32, b: f32| if range { x.max(a.min(b)).min(a.max(b)) } else { x.max(a).min(b) }));
		Ok(())
	});
	register("separate_xyz", |r, n| {
		let x = v(r, n, "Vector")?;
		split3(r, n, &x, ["X", "Y", "Z"]);
		Ok(())
	});
	register("combine_xyz", |r, n| {
		let (a, b, c) = (f(r, n, "X")?, f(r, n, "Y")?, f(r, n, "Z")?);
		r.out(n, "Vector", Field::zip3(&a, &b, &c, Vec3::new));
		Ok(())
	});
	register("separate_color", |r, n| {
		let mode = r.ps(n, "mode");
		let x = colour(r, n, "Color")?;
		let y = x.map(move |c: Vec4| match mode.as_str() {
			"hsv" => tex::rgb_hsv(c.truncate()),
			"hsl" => tex::rgb_hsl(c.truncate()),
			_ => c.truncate(),
		});
		split3(r, n, &y, ["Red", "Green", "Blue"]);
		r.out(n, "Alpha", x.map(|c: Vec4| c.w));
		Ok(())
	});
	register("combine_color", |r, n| {
		let mode = r.ps(n, "mode");
		let (a, b, c, w) = (f(r, n, "Red")?, f(r, n, "Green")?, f(r, n, "Blue")?, f(r, n, "Alpha")?);
		let rgb = Field::zip3(&a, &b, &c, move |a: f32, b: f32, c: f32| {
			let x = Vec3::new(a, b, c);
			match mode.as_str() {
				"hsv" => tex::hsv_rgb(x),
				"hsl" => tex::hsl_rgb(x),
				_ => x,
			}
		});
		r.out(n, "Color", rgb.zip(&w, |c: Vec3, w: f32| c.extend(w)));
		Ok(())
	});
	register("radial_tiling", |r, n| {
		let unit = r.pb(n, "normalize");
		let (p, s, b) = (v(r, n, "Vector")?, f(r, n, "Sides")?, f(r, n, "Roundness")?);
		let q = Field::zip3(&p, &s, &b, move |p: Vec3, s: f32, b: f32| {
			let t = sector(p.truncate(), s, b, unit);
			Vec4::new(t.0.x, t.0.y, t.1, t.2)
		});
		r.out(n, "Segment Coordinates", q.map(|q: Vec4| Vec3::new(q.x, q.y, 0.0)));
		r.out(n, "Segment ID", q.map(|q: Vec4| q.z));
		r.out(n, "Segment Width", q.map(|q: Vec4| q.w));
		r.out(n, "Segment Rotation", p.zip(&s, |p: Vec3, s: f32| sector(p.truncate(), s, 0.0, false).3));
		Ok(())
	});
	register("rgb_curves", |r, n| {
		let c = ["combined", "red", "green", "blue"].map(|k| tex::Curve::new(&r.param(n, k), 0.0, 1.0));
		let c = Arc::new(c);
		let (t, x, e) = (f(r, n, "Fac")?, colour(r, n, "Color")?, r.pb(n, "extend"));
		r.out(n, "Color", t.zip(&x, move |t: f32, x: Vec4| {
			let y = Vec3::from_array(std::array::from_fn(|i| c[i + 1].at(c[0].at(x[i], e), e)));
			(x.truncate() * (1.0 - t) + y * t).extend(x.w)
		}));
		Ok(())
	});
	register("float_curve", |r, n| {
		let c = Arc::new(tex::Curve::new(&r.param(n, "curve"), 0.0, 1.0));
		let (t, x, e) = (f(r, n, "Fac")?, f(r, n, "Value")?, r.pb(n, "extend"));
		r.out(n, "Value", t.zip(&x, move |t: f32, x: f32| tex::mix(x, c.at(x, e), t)));
		Ok(())
	});
	register("vector_curves", |r, n| {
		let c = Arc::new(["x", "y", "z"].map(|k| tex::Curve::new(&r.param(n, k), -1.0, 1.0)));
		let (t, x, e) = (f(r, n, "Fac")?, v(r, n, "Vector")?, r.pb(n, "extend"));
		r.out(n, "Vector", t.zip(&x, move |t: f32, x: Vec3| x * (1.0 - t) + Vec3::from_array(std::array::from_fn(|i| c[i].at(x[i], e))) * t));
		Ok(())
	});
	register("color_ramp", |r, n| {
		let c = Arc::new(tex::Ramp::new(&r.param(n, "stops"), &r.ps(n, "interpolation"), &r.ps(n, "mode"), &r.ps(n, "hue")));
		let e = f(r, n, "Fac")?.map(move |x: f32| c.at(x));
		r.out(n, "Alpha", e.map(|c: Vec4| c.w));
		r.out(n, "Color", e);
		Ok(())
	});
	register("hue_saturation", |r, n| {
		let a: Vec<Field> = [colour(r, n, "Color")].into_iter().chain(["Hue", "Saturation", "Value", "Fac"].iter().map(|s| f(r, n, s))).collect::<Result<_>>()?;
		r.out(
			n,
			"Color",
			Field::kernel(Kind::Color, a, |a, o| {
				let c = a.get::<Vec4>(0);
				let k: [&[f32]; 4] = std::array::from_fn(|i| a.get::<f32>(i + 1));
				for (i, o) in Vec4::block(o)[..a.n].iter_mut().enumerate() {
					*o = tex::hue_sat(c[i].truncate(), k[0][i], k[1][i], k[2][i], k[3][i]).extend(c[i].w);
				}
			}),
		);
		Ok(())
	});
	register("bright_contrast", |r, n| {
		let (x, b, k) = (colour(r, n, "Color")?, f(r, n, "Bright")?, f(r, n, "Contrast")?);
		r.out(n, "Color", Field::zip3(&x, &b, &k, |x: Vec4, b: f32, k: f32| (x.truncate() * (1.0 + k) + (b - k * 0.5)).max(Vec3::ZERO).extend(x.w)));
		Ok(())
	});
	register("gamma", |r, n| {
		let (x, g) = (colour(r, n, "Color")?, f(r, n, "Gamma")?);
		r.out(n, "Color", x.zip(&g, |x: Vec4, g: f32| each(x.truncate(), |v| v.max(0.0).powf(g)).extend(x.w)));
		Ok(())
	});
	register("invert", |r, n| {
		let (t, x) = (f(r, n, "Fac")?, colour(r, n, "Color")?);
		r.out(n, "Color", t.zip(&x, |t: f32, x: Vec4| {
			let c = x.truncate();
			(c * (1.0 - t) + (1.0 - c) * t).extend(x.w)
		}));
		Ok(())
	});
	register("blackbody", |r, n| {
		let t = f(r, n, "Temperature")?;
		r.out(n, "Color", t.map(|t: f32| tex::blackbody(t).extend(1.0)));
		Ok(())
	});
	register("wavelength", |r, n| {
		let t = f(r, n, "Wavelength")?;
		r.out(n, "Color", t.map(|t: f32| tex::wavelength(t).extend(1.0)));
		Ok(())
	});
	register("rgb_to_bw", |r, n| {
		let x = colour(r, n, "Color")?;
		r.out(n, "Val", x.map(|c: Vec4| tex::lum(c.truncate())));
		Ok(())
	});

	// ---- textures
	register("tex_noise", noise);
	register("tex_voronoi", voronoi);
	register("tex_image", image);
	register("tex_environment", |r, n| {
		let Some(p) = r.id::<Image>(n, "image").and_then(|i| r.doc.images.get(i)).and_then(Picture::new) else {
			r.warn(n, "no picture to look at");
			r.out(n, "Color", Vec4::new(1.0, 0.0, 1.0, 1.0));
			return Ok(());
		};
		let (f, ball) = (Filter::parse(&r.ps(n, "interpolation")), r.ps(n, "projection") == "mirror_ball");
		let c = vector(r, n)?.map(move |d: Vec3| p.at(if ball { map_mirror(d) } else { map_equi(d) }, f, Edge::Repeat).truncate().extend(1.0));
		r.out(n, "Color", c);
		Ok(())
	});
	register("tex_wave", |r, n| {
		let (rings, dir) = (r.ps(n, "type") == "rings", find(&["x", "y", "z", "diagonal"], &r.ps(n, "direction")));
		let profile = find(&["sine", "saw", "triangle"], &r.ps(n, "profile")) as u32;
		let s = f(r, n, "Scale")?;
		let p = vector(r, n)?.zip(&s, |p: Vec3, s: f32| p * s);
		let (k, ph) = (f(r, n, "Distortion")?, f(r, n, "Phase Offset")?);
		let (d, ds, ro) = (f(r, n, "Detail")?, f(r, n, "Detail Scale")?, f(r, n, "Detail Roughness")?);
		let bent = if k.fixed_as::<f32>() == Some(0.0) {
			0.0f32.into()
		} else {
			let e = Field::kernel(Kind::Float, vec![p.clone(), d, ds, ro], |a, o| {
				let (p, d, s, r) = (a.get::<Vec3>(0), a.get::<f32>(1), a.get::<f32>(2), a.get::<f32>(3));
				for (i, o) in f32::block(o)[..a.n].iter_mut().enumerate() {
					*o = tex::fractal(NoiseKind::Fbm, (p[i] * s[i]).to_array(), &Octaves { detail: d[i], rough: r[i], lac: 2.0, offset: 0.0, gain: 1.0 }) * 2.0 - 1.0;
				}
			});
			k.zip(&e, |k: f32, e: f32| k * e)
		};
		let x = Field::zip3(&p, &ph, &bent, move |p: Vec3, ph: f32, b: f32| {
			let e = match (rings, dir) {
				(false, 1) => p.y * 20.0,
				(false, 2) => p.z * 20.0,
				(false, 3) => (p.x + p.y + p.z) * 10.0,
				(false, _) => p.x * 20.0,
				(true, 1) => Vec2::new(p.x, p.z).length() * 20.0,
				(true, 2) => p.truncate().length() * 20.0,
				(true, 3) => p.length() * 20.0,
				(true, _) => Vec2::new(p.y, p.z).length() * 20.0,
			};
			tex::wave_shape(e + ph + b, profile)
		});
		r.out(n, "Color", x.to(Kind::Color));
		r.out(n, "Fac", x);
		Ok(())
	});
	register("tex_magic", |r, n| {
		let depth = r.pi(n, "depth").clamp(0, 10) as i32;
		let (p, s, d) = (vector(r, n)?, f(r, n, "Scale")?, f(r, n, "Distortion")?);
		let x = Field::zip3(&p, &s, &d, move |p: Vec3, s: f32, d: f32| tex::magic(p * s, depth, d));
		r.out(n, "Fac", x.map(|c: Vec3| (c.x + c.y + c.z) / 3.0));
		r.out(n, "Color", x.to(Kind::Color));
		Ok(())
	});
	register("tex_gradient", |r, n| {
		let k = find(&tex::GRADIENTS, &r.ps(n, "type")) as u32;
		let x = vector(r, n)?.map(move |p: Vec3| tex::gradient(p, k));
		r.out(n, "Color", x.to(Kind::Color));
		r.out(n, "Fac", x);
		Ok(())
	});
	register("tex_checker", |r, n| {
		let (p, s, a, b) = (vector(r, n)?, f(r, n, "Scale")?, colour(r, n, "Color 1")?, colour(r, n, "Color 2")?);
		let turned = r.pb(n, "second_first");
		let k = p.zip(&s, move |p: Vec3, s: f32| tex::checker(p * s) != turned);
		r.out(n, "Fac", k.to(Kind::Float));
		r.out(n, "Color", Field::select(&k, &b, &a));
		Ok(())
	});
	register("tex_brick", |r, n| {
		let (offset, every, squash, squash_every) = (r.pf(n, "offset"), r.pi(n, "offset_frequency") as i32, r.pf(n, "squash"), r.pi(n, "squash_frequency") as i32);
		let mut a = vec![vector(r, n)?];
		for s in ["Scale", "Mortar Size", "Mortar Smooth", "Bias", "Brick Width", "Row Height"] {
			a.push(f(r, n, s)?);
		}
		for s in ["Color 1", "Color 2", "Mortar"] {
			a.push(colour(r, n, s)?);
		}
		let run = move |a: &Args, i: usize| {
			let g = |k: usize| a.get::<f32>(k)[i];
			tex::brick(a.get::<Vec3>(0)[i] * g(1), &Wall { offset, every, squash, squash_every, mortar: g(2), smooth: g(3), bias: g(4), width: g(5).max(1e-4), height: g(6).max(1e-4) })
		};
		r.out(n, "Fac", Field::kernel(Kind::Float, a.clone(), move |a, o: &mut Block| f32::block(o)[..a.n].iter_mut().enumerate().for_each(|(i, o)| *o = run(a, i).1)));
		r.out(
			n,
			"Color",
			Field::kernel(Kind::Color, a, move |a, o| {
				let c = [a.get::<Vec4>(7), a.get::<Vec4>(8), a.get::<Vec4>(9)];
				for (i, o) in Vec4::block(o)[..a.n].iter_mut().enumerate() {
					let (t, m) = run(a, i);
					*o = tex::lerp4(tex::lerp4(c[0][i], c[1][i], t), c[2][i], m);
				}
			}),
		);
		Ok(())
	});
	register("tex_white_noise", |r, n| {
		let d = dims(r, n);
		let p = point4(r, n, d, &1.0f32.into())?;
		r.out(n, "Value", p.map(move |p: Vec4| tex::hash::white3(d, p.to_array())[0]));
		r.out(n, "Color", p.map(move |p: Vec4| {
			let h = tex::hash::white3(d, p.to_array());
			Vec4::new(h[0], h[1], h[2], 1.0)
		}));
		Ok(())
	});
	register("tex_gabor", |r, n| {
		let three = r.ps(n, "dimensions") == "3d";
		let dir = if three { v(r, n, "Direction")? } else { f(r, n, "Orientation")?.to(Kind::Vec) };
		let a = vec![vector(r, n)?, f(r, n, "Scale")?, f(r, n, "Frequency")?, f(r, n, "Anisotropy")?, dir];
		let x = Field::kernel(Kind::Vec, a, move |a, o| {
			let (p, s, q, k, d) = (a.get::<Vec3>(0), a.get::<f32>(1), a.get::<f32>(2), a.get::<f32>(3), a.get::<Vec3>(4));
			for (i, o) in Vec3::block(o)[..a.n].iter_mut().enumerate() {
				let iso = 1.0 - k[i].clamp(0.0, 1.0);
				let g = if three { tex::gabor3(p[i] * s[i], q[i], iso, d[i]) } else { tex::gabor2(p[i].truncate() * s[i], q[i], iso, d[i].x) };
				*o = g.extend(0.0);
			}
		});
		r.out(n, "Value", x.map(|g: Vec3| g.y * 0.5 + 0.5));
		r.out(n, "Phase", x.map(|g: Vec3| g.y.atan2(g.x) / std::f32::consts::TAU + 0.5));
		r.out(n, "Intensity", x.map(|g: Vec3| g.length()));
		Ok(())
	});
	register("tex_sky", |r, n| {
		let disk = if r.pb(n, "sun_disk") { r.pf(n, "sun_intensity") } else { 0.0 };
		let mut k = sky_table(r.pf(n, "sun_elevation"), r.pf(n, "sun_rotation"), r.pf(n, "turbidity"), disk, r.pf(n, "sun_size"));
		let model = r.ps(n, "model");
		let v = vector(r, n)?;
		let x = if let Some(a) = sky_air(&model, |p| r.pf(n, p)) {
			let k = tex::air::table(&a, r.pf(n, "sun_rotation"), disk, r.pf(n, "sun_size"));
			v.map(move |d: Vec3| tex::air::look(d, &k).extend(1.0))
		} else if let Some(g) = sky_gain(&model) {
			k[24..27].copy_from_slice(&g);
			v.map(move |d: Vec3| tex::sky_plain(d, &k).extend(1.0))
		} else {
			v.map(move |d: Vec3| tex::sky(d, &k).extend(1.0))
		};
		r.out(n, "Color", x);
		Ok(())
	});

	// ---- what a surface graph asks about its place, for baking and displacement
	register("tex_coord", |r, n| {
		let p = Field::position();
		r.out(n, "Generated", Field::fetch(Kind::Vec, "generated", |s| s.named("generated").unwrap_or_else(|| super::evaluate(s, &[&Field::position().map(|p: Vec3| p * 0.5 + 0.5)]).pop().unwrap())));
		r.out(n, "Object", p.clone());
		r.out(n, "Pattern", p);
		r.out(n, "Normal", Field::normal());
		r.out(n, "UV", Field::named(Kind::Vec, "uv"));
		Ok(())
	});
	register("geometry", |r, n| {
		r.out(n, "Position", Field::position());
		r.out(n, "Normal", Field::normal());
		r.out(n, "True Normal", Field::normal());
		r.out(n, "Incoming", Field::normal());
		r.out(n, "Random Per Island", Field::named(Kind::Float, "island_random"));
		Ok(())
	});
	register("uv_map", |r, n| {
		let a = r.ps(n, "name");
		r.out(n, "UV", Field::named(Kind::Vec, if a.is_empty() { "uv" } else { &a }));
		Ok(())
	});
	register("attribute", |r, n| {
		let a = r.ps(n, "name");
		let c = Field::named(Kind::Color, &a);
		r.out(n, "Vector", Field::named(Kind::Vec, &a));
		r.out(n, "Fac", Field::named(Kind::Float, &a));
		r.out(n, "Alpha", c.map(|c: Vec4| c.w));
		r.out(n, "Color", c);
		Ok(())
	});
	register("vertex_color", |r, n| {
		let a = r.ps(n, "name");
		let c = Field::named(Kind::Color, &a);
		r.out(n, "Alpha", c.map(|c: Vec4| c.w));
		r.out(n, "Color", c);
		Ok(())
	});
	register("displacement", |r, n| {
		let (h, m, k) = (f(r, n, "Height")?, f(r, n, "Midlevel")?, f(r, n, "Scale")?);
		let nn = r.field_or(n, "Normal", Field::normal, Kind::Vec)?;
		let h = Field::zip3(&h, &m, &k, |h: f32, m: f32, k: f32| (h - m) * k);
		r.out(n, "Displacement", nn.zip(&h, |n: Vec3, h: f32| n * h));
		Ok(())
	});
	register("vector_displacement", |r, n| {
		let (x, m, k) = (v(r, n, "Vector")?, f(r, n, "Midlevel")?, f(r, n, "Scale")?);
		let d = Field::zip3(&x, &m, &k, |v: Vec3, m: f32, k: f32| (v - m) * k);
		let e = if r.ps(n, "space") == "tangent" {
			Field::zip3(&d, &Field::normal(), &Field::named(Kind::Vec, "tangent"), |d: Vec3, n: Vec3, t: Vec3| {
				let t = if t == Vec3::ZERO { n.any_orthonormal_vector() } else { t };
				t * d.x + n * d.y + n.cross(t) * d.z
			})
		} else {
			d
		};
		r.out(n, "Displacement", e);
		Ok(())
	});
}
