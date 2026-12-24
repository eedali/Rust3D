//! Colour modifiers of strips, applied row by row. What works on each channel by itself becomes a table, and tables that
//! follow each other become one.
use super::defs::Of;
use super::tables::{to_display, to_linear};
use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use r3d_core::Modifier;
use r3d_core::glam::{DAffine2, DVec2, Mat3, Vec2, Vec3, Vec4, Vec4Swizzles};
use r3d_geom::curvemap;
use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

/// Values from 0 to 4: a screen ends at 1, light does not.
const SIZE: usize = 4096;
const TOP: f32 = 4.0;
type Table = Arc<Vec<f32>>;
fn table(f: impl Fn(f32) -> f32) -> Table {
	Arc::new((0..=SIZE + 1).map(|i| f(i as f32 / SIZE as f32 * TOP)).collect())
}
#[inline]
fn look(t: &[f32], v: f32) -> f32 {
	let x = v.clamp(0.0, TOP) * (SIZE as f32 / TOP);
	let i = x as usize;
	t[i] + (t[i + 1] - t[i]) * (x - i as f32)
}
pub enum Op {
	Tables([Table; 3]),
	Matrix(Mat3),
	/// tables over the hue: turn, saturation, value
	Hue(Box<[Vec<f32>; 3]>),
	Vibrance(f32),
	Cube(Arc<Cube>, f32),
	Key { u: f32, v: f32, near: f32, far: f32, spill: f32 },
	/// frame to picture (0 to 1), amount, radius, softness
	Vignette(DAffine2, f32, f32, f32),
	Shape { at: DAffine2, middle: Vec2, half: Vec2, turn: Vec2, round: f32, soft: f32, ellipse: bool, invert: bool, aspect: f32 },
	/// a picture of numbers as large as the frame: alpha times it
	Alpha(Arc<Vec<f32>>, bool),
	/// only where these numbers are high
	Within(Arc<Vec<f32>>, Vec<Op>),
}
fn same(f: impl Fn(f32) -> f32) -> Op {
	let t = table(f);
	Op::Tables([t.clone(), t.clone(), t])
}
fn each(f: impl Fn(usize, f32) -> f32) -> Op {
	Op::Tables([0, 1, 2].map(|c| table(|v| f(c, v))))
}
const LUMA: Vec3 = Vec3::new(0.2126, 0.7152, 0.0722);
/// Saturation as in the CSS filter specification.
pub fn saturate(s: f32, gain: f32) -> Op {
	let g = Mat3::from_cols(Vec3::splat(LUMA.x), Vec3::splat(LUMA.y), Vec3::splat(LUMA.z));
	Op::Matrix((g * (1.0 - s) + Mat3::IDENTITY * s) * gain)
}
/// The operation of a modifier. None: it is none of colour. `at` takes pixels of the frame to the picture of the strip,
/// 0 to 1 from the upper left corner.
pub fn op(m: &Modifier, at: DAffine2, aspect: f32, file: &dyn Fn(&str) -> PathBuf) -> Result<Option<Vec<Op>>> {
	let k = Of(m);
	let f = |n: &str| k.f(n) as f32;
	Ok(Some(match m.kind.as_str() {
		"bright_contrast" => {
			let (b, c) = (f("bright"), f("contrast"));
			let slope = if c > 0.0 { 1.0 / (1.0 - c.min(0.99)) } else { 1.0 + c };
			vec![same(|v| (v - 0.5) * slope + 0.5 + b)]
		}
		"exposure" => {
			let g = f("stops").exp2();
			vec![same(|v| to_display(to_linear(v) * g))]
		}
		"levels" => {
			let (a, b, g, c, d) = (f("black"), f("white"), 1.0 / f("gamma").max(0.01), f("out_black"), f("out_white"));
			vec![same(|v| c + ((v - a) / (b - a).max(1e-4)).max(0.0).powf(g) * (d - c))]
		}
		"color_balance" => {
			let s = f("strength");
			let v = |n: &str, zero: f32| { let v = k.v(n).vec4(); [v.x, v.y, v.z].map(|v| zero + (v - zero) * s) };
			if k.s("method") == "offset_power_slope" {
				// ASC colour decision list
				let (o, p, l) = (v("offset", 0.0), v("power", 1.0), v("slope", 1.0));
				vec![each(|c, x| (x * l[c] + o[c]).max(0.0).powf(p[c].max(0.01)))]
			} else {
				let (l, m, g) = (v("lift", 1.0), v("gamma", 1.0), v("gain", 1.0));
				vec![each(|c, x| ((x + (l[c] - 1.0) * (1.0 - x)) * g[c]).max(0.0).powf(1.0 / m[c].max(0.01)))]
			}
		}
		"curves" => {
			let p = |n: &str| curvemap::points(&k.v(n));
			let (all, own) = (p("curve"), [p("red_curve"), p("green_curve"), p("blue_curve")]);
			// beyond the curve light goes on as it was
			let at = |l: &[[f32; 2]], v: f32| curvemap::eval(l, v.min(1.0)) + (v - 1.0).max(0.0);
			vec![each(|c, v| at(&all, at(&own[c], v)))]
		}
		"hue_correct" => {
			let t = |n: &str, f: &dyn Fn(f32) -> f32| { let l = curvemap::points(&k.v(n)); (0..=360).map(|i| f(curvemap::eval(&l, i as f32 / 360.0) - 0.5)).collect::<Vec<f32>>() };
			vec![Op::Hue(Box::new([t("hue_curve", &|v| v), t("saturation_curve", &|v| 1.0 + v * 2.0), t("value_curve", &|v| 1.0 + v * 2.0)]))]
		}
		"hue_saturation" => {
			let (h, s, v) = (f("hue"), f("saturation"), f("value"));
			// a turn round the grey axis
			let (sn, cs) = h.sin_cos();
			let q = (1.0 - cs) / 3.0;
			let r = sn / 3f32.sqrt();
			let turn = Mat3::from_cols(Vec3::new(cs + q, q + r, q - r), Vec3::new(q - r, cs + q, q + r), Vec3::new(q + r, q - r, cs + q));
			let Op::Matrix(m) = saturate(s, v) else { unreachable!() };
			let mut l = vec![Op::Matrix(m * turn)];
			if f("vibrance") != 0.0 {
				l.push(Op::Vibrance(f("vibrance")));
			}
			l
		}
		"white_balance" => {
			let w = k.v("white").vec4();
			let w = Vec3::new(to_linear(w.x), to_linear(w.y), to_linear(w.z)).max(Vec3::splat(0.01));
			let (t, g) = (f("temperature") * 0.6, f("tint") * 0.4);
			let mut m = Vec3::splat(w.dot(LUMA)) / w * Vec3::new((t + g * 0.5).exp2(), (-g).exp2(), (g * 0.5 - t).exp2());
			// brightness stays
			m /= m.dot(LUMA);
			vec![each(|c, v| to_display(to_linear(v) * m[c]))]
		}
		"tone_map" => {
			let g = f("exposure").exp2();
			let w = f("white").max(0.1);
			let aces = k.s("curve_kind") == "aces";
			vec![same(|v| {
				let x = to_linear(v) * g;
				// E. Reinhard et al. 2002 with a white point; K. Narkowicz's fit of ACES
				to_display(if aces { (x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14) } else { x * (1.0 + x / (w * w)) / (1.0 + x) }.clamp(0.0, 1.0))
			})]
		}
		"lut" => {
			let p = k.s("file");
			if p.is_empty() {
				Vec::new()
			} else {
				vec![Op::Cube(cube(&file(&p))?, f("strength"))]
			}
		}
		"chroma_key" => {
			let c = k.v("color").vec4();
			let (u, v) = chroma(c.xyz());
			vec![Op::Key { u, v, near: f("tolerance"), far: f("tolerance") + f("softness").max(0.002), spill: f("spill") }]
		}
		"vignette" => vec![Op::Vignette(at, f("amount"), f("radius"), f("softness").max(0.01))],
		"mask" if k.s("shape") != "strip" => {
			let (sn, cs) = f("rotation").sin_cos();
			vec![Op::Shape { at, middle: k.v("center").vec2(), half: k.v("size").vec2() * 0.5, turn: Vec2::new(cs, sn), round: f("radius"), soft: f("feather"), ellipse: k.s("shape") == "ellipse", invert: k.b("invert"), aspect }]
		}
		_ => return Ok(None),
	}))
}
fn chroma(c: Vec3) -> (f32, f32) {
	let l = c.dot(LUMA);
	((c.z - l) / 1.8556, (c.x - l) / 1.5748)
}
/// Two tables in a row are one.
pub fn join(l: Vec<Op>) -> Vec<Op> {
	let mut out: Vec<Op> = Vec::new();
	for o in l {
		if let (Some(Op::Tables(a)), Op::Tables(b)) = (out.last_mut(), &o) {
			*a = [0, 1, 2].map(|c| Arc::new(a[c].iter().map(|v| look(&b[c], *v)).collect()));
		} else {
			out.push(o);
		}
	}
	out
}
fn smooth(a: f32, b: f32, x: f32) -> f32 {
	let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
	t * t * (3.0 - 2.0 * t)
}
/// Work on colours that are not multiplied by alpha.
#[inline]
fn straight(row: &mut [Vec4], f: impl Fn(Vec3) -> Vec3) {
	for p in row {
		if p.w >= 1.0 {
			*p = f(p.xyz()).max(Vec3::ZERO).extend(1.0);
		} else if p.w > 1e-5 {
			*p = (f(p.xyz() / p.w).max(Vec3::ZERO) * p.w).extend(p.w);
		}
	}
}
impl Op {
	/// May make something transparent.
	pub fn cuts(&self) -> bool {
		match self {
			Op::Key { .. } | Op::Shape { .. } | Op::Alpha(..) => true,
			Op::Within(_, l) => l.iter().any(Op::cuts),
			_ => false,
		}
	}
	pub fn run(&self, y: usize, row: &mut [Vec4]) {
		let w = row.len();
		match self {
			Op::Tables(t) => straight(row, |c| Vec3::new(look(&t[0], c.x), look(&t[1], c.y), look(&t[2], c.z))),
			Op::Matrix(m) => straight(row, |c| *m * c),
			Op::Vibrance(k) => straight(row, |c| {
				let l = c.dot(LUMA);
				let s = (c.max_element() - c.min_element()).clamp(0.0, 1.0);
				Vec3::splat(l) + (c - l) * (1.0 + k * (1.0 - s)).max(0.0)
			}),
			Op::Hue(t) => straight(row, |c| {
				let (mut h, mut s, mut v) = hsv(c);
				let x = h * 360.0;
				let (i, f) = ((x as usize).min(359), x.fract());
				let g = |t: &Vec<f32>| t[i] + (t[i + 1] - t[i]) * f;
				// a grey has no hue to go by
				v *= 1.0 + (g(&t[2]) - 1.0) * s.min(0.2) * 5.0;
				h += g(&t[0]);
				s = (s * g(&t[1])).clamp(0.0, 1.0);
				rgb(h.rem_euclid(1.0), s, v)
			}),
			Op::Cube(c, k) => straight(row, |v| v + (c.at(v) - v) * k),
			Op::Key { u, v, near, far, spill } => {
				let axis = Vec2::new(*u, *v);
				let n = axis.normalize_or_zero();
				for p in row {
					if p.w <= 1e-5 {
						continue;
					}
					let c = p.xyz() / p.w;
					let (a, b) = chroma(c);
					let q = Vec2::new(a, b);
					let k = smooth(*near, *far, q.distance(axis));
					// what still leans towards the screen's colour is pulled to grey
					let lean = q.dot(n).max(0.0) * spill;
					let r = q - n * lean;
					let l = c.dot(LUMA);
					let (r_, b_) = (l + r.y * 1.5748, l + r.x * 1.8556);
					let g_ = (l - r_ * LUMA.x - b_ * LUMA.z) / LUMA.y;
					*p = (Vec3::new(r_, g_, b_).max(Vec3::ZERO) * (p.w * k)).extend(p.w * k);
				}
			}
			Op::Vignette(at, amount, radius, soft) => {
				let (mut p, d) = walk(at, y);
				for c in row {
					// 1 in the middle of the borders
					let k = 1.0 - amount * smooth(*radius, radius + soft, ((p - 0.5) * 2.0).length() as f32);
					*c = (c.xyz() * k).extend(c.w);
					p += d;
				}
			}
			Op::Shape { at, middle, half, turn, round, soft, ellipse, invert, aspect } => {
				let (mut p, d) = walk(at, y);
				// measured in heights of the picture, so that a circle stays one when it is turned
				let s = Vec2::new(*aspect, 1.0);
				let h = (*half * s).max(Vec2::splat(1e-5));
				let one = d.length() as f32 * aspect;
				let soft = (soft * 0.5).max(one * 0.5);
				for c in row {
					let q = (Vec2::new(p.x as f32, 1.0 - p.y as f32) - *middle) * s;
					let q = Vec2::new(q.x * turn.x + q.y * turn.y, q.y * turn.x - q.x * turn.y);
					let out = if *ellipse {
						// distance to the rim, nearly: value over slope
						let e = q / h;
						let l = e.length();
						if l < 1e-6 { -h.min_element() } else { (l - 1.0) * l / (q / (h * h)).length() }
					} else {
						let r = round * h.min_element();
						let e = q.abs() - h + r;
						e.max(Vec2::ZERO).length() + e.max_element().min(0.0) - r
					};
					let k = 1.0 - smooth(-soft, soft, out);
					*c *= if *invert { 1.0 - k } else { k };
					p += d;
				}
			}
			Op::Alpha(m, invert) => row.iter_mut().zip(&m[y * w..]).for_each(|(c, k)| *c *= if *invert { 1.0 - k } else { *k }),
			Op::Within(m, l) => {
				let was = row.to_vec();
				l.iter().for_each(|o| o.run(y, row));
				row.iter_mut().zip(&was).zip(&m[y * w..]).for_each(|((c, a), k)| *c = *a + (*c - *a) * *k);
			}
		}
	}
}
fn walk(at: &DAffine2, y: usize) -> (DVec2, DVec2) {
	(at.transform_point2(DVec2::new(0.5, y as f64 + 0.5)), at.matrix2.x_axis)
}
fn hsv(c: Vec3) -> (f32, f32, f32) {
	let (hi, lo) = (c.max_element(), c.min_element());
	let d = hi - lo;
	if d < 1e-6 {
		return (0.0, 0.0, hi);
	}
	let h = if hi == c.x { ((c.y - c.z) / d).rem_euclid(6.0) } else if hi == c.y { (c.z - c.x) / d + 2.0 } else { (c.x - c.y) / d + 4.0 };
	(h / 6.0, d / hi, hi)
}
fn rgb(h: f32, s: f32, v: f32) -> Vec3 {
	let f = |n: f32| {
		let k = (n + h * 6.0).rem_euclid(6.0);
		v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
	};
	Vec3::new(f(5.0), f(3.0), f(1.0))
}

/// A table of colours, `.cube` files as Adobe describes them.
pub struct Cube {
	n: usize,
	three: bool,
	lo: Vec3,
	hi: Vec3,
	v: Vec<Vec3>,
}
impl Cube {
	fn parse(t: &str) -> Result<Cube> {
		let mut c = Cube { n: 0, three: true, lo: Vec3::ZERO, hi: Vec3::ONE, v: Vec::new() };
		for l in t.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
			let (k, r) = l.split_once(char::is_whitespace).unwrap_or((l, ""));
			let nums = |s: &str| -> Vec<f32> { s.split_whitespace().filter_map(|x| x.parse().ok()).collect() };
			match k {
				"LUT_3D_SIZE" => (c.n, c.three) = (r.trim().parse().context("LUT_3D_SIZE")?, true),
				"LUT_1D_SIZE" => (c.n, c.three) = (r.trim().parse().context("LUT_1D_SIZE")?, false),
				"DOMAIN_MIN" | "DOMAIN_MAX" => {
					if let [x, y, z] = nums(r)[..] {
						*(if k == "DOMAIN_MIN" { &mut c.lo } else { &mut c.hi }) = Vec3::new(x, y, z);
					}
				}
				_ => if let [x, y, z] = nums(l)[..] {
					c.v.push(Vec3::new(x, y, z));
				},
			}
		}
		let want = if c.three { c.n.pow(3) } else { c.n };
		if c.n < 2 || c.v.len() != want {
			bail!("no table of colours: {} entries instead of {want}", c.v.len());
		}
		Ok(c)
	}
	fn at(&self, c: Vec3) -> Vec3 {
		let n = self.n;
		let q = ((c - self.lo) / (self.hi - self.lo)).clamp(Vec3::ZERO, Vec3::ONE) * (n - 1) as f32;
		let i = q.floor().min(Vec3::splat((n - 2) as f32));
		let f = q - i;
		let (x, y, z) = (i.x as usize, i.y as usize, i.z as usize);
		if !self.three {
			let g = |i: usize, f: f32, k: usize| self.v[i][k] + (self.v[i + 1][k] - self.v[i][k]) * f;
			return Vec3::new(g(x, f.x, 0), g(y, f.y, 1), g(z, f.z, 2));
		}
		let g = |a: usize, b: usize, c: usize| self.v[((z + c) * n + y + b) * n + x + a];
		let e = |c: usize| g(0, 0, c).lerp(g(1, 0, c), f.x).lerp(g(0, 1, c).lerp(g(1, 1, c), f.x), f.y);
		e(0).lerp(e(1), f.z)
	}
}
fn cube(p: &Path) -> Result<Arc<Cube>> {
	static CUBES: LazyLock<Mutex<FxHashMap<u64, Arc<Cube>>>> = LazyLock::new(Default::default);
	let id = super::media::need(p)?;
	if let Some(c) = CUBES.lock().get(&id) {
		return Ok(c.clone());
	}
	let c = Arc::new(Cube::parse(&std::fs::read_to_string(p)?).with_context(|| p.display().to_string())?);
	CUBES.lock().insert(id, c.clone());
	Ok(c)
}

#[cfg(test)]
mod tests {
	use super::*;
	use r3d_core::Value;
	fn on(kind: &str, set: &[(&str, Value)], c: [f32; 4]) -> Vec4 {
		super::super::init();
		let m = Modifier { kind: kind.into(), params: set.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(), ..Default::default() };
		let l = join(op(&m, DAffine2::from_scale(DVec2::splat(0.1)), 1.0, &|p| p.into()).unwrap().unwrap());
		let mut r = [Vec4::from_array(c)];
		l.iter().for_each(|o| o.run(5, &mut r));
		r[0]
	}
	fn near(a: Vec4, b: [f32; 4]) {
		assert!(a.abs_diff_eq(b.into(), 2e-3), "{a} {b:?}");
	}
	#[test]
	fn neutral_settings_change_nothing() {
		let c = [0.2, 0.55, 0.9, 1.0];
		for k in ["bright_contrast", "exposure", "levels", "color_balance", "curves", "hue_correct", "hue_saturation", "white_balance"] {
			near(on(k, &[], c), c);
		}
		// half transparent colours are taken apart and put together again
		near(on("exposure", &[], [0.1, 0.2, 0.3, 0.5]), [0.1, 0.2, 0.3, 0.5]);
	}
	#[test]
	fn known_values() {
		near(on("bright_contrast", &[("bright", 0.1.into()), ("contrast", 0.5.into())], [0.6, 0.5, 0.4, 1.0]), [0.8, 0.6, 0.4, 1.0]);
		near(on("levels", &[("black", 0.2.into()), ("white", 0.7.into())], [0.2, 0.45, 0.7, 1.0]), [0.0, 0.5, 1.0, 1.0]);
		// one stop on a linear value of 0.2140 (0.5 on the screen)
		near(on("exposure", &[("stops", 1.0.into())], [0.5, 0.0, 0.0, 1.0]), [0.6858, 0.0, 0.0, 1.0]);
		near(on("color_balance", &[("gain", Vec4::new(0.5, 1.0, 2.0, 1.0).into())], [0.4, 0.4, 0.4, 1.0]), [0.2, 0.4, 0.8, 1.0]);
		// a third of a turn: red becomes green
		near(on("hue_saturation", &[("hue", (std::f64::consts::TAU / 3.0).into())], [1.0, 0.0, 0.0, 1.0]), [0.0, 1.0, 0.0, 1.0]);
		near(on("hue_saturation", &[("saturation", 0.0.into())], [1.0, 0.0, 0.0, 1.0]), [0.2126, 0.2126, 0.2126, 1.0]);
		let g = on("white_balance", &[("white", Vec4::new(0.9, 0.8, 0.6, 1.0).into())], [0.9, 0.8, 0.6, 1.0]);
		assert!((g.x - g.y).abs() < 2e-3 && (g.y - g.z).abs() < 2e-3, "{g}");
	}
	#[test]
	fn green_goes_and_red_stays() {
		assert!(on("chroma_key", &[], [0.0, 0.85, 0.15, 1.0]).w < 1e-3);
		near(on("chroma_key", &[], [0.8, 0.2, 0.1, 1.0]), [0.8, 0.2, 0.1, 1.0]);
	}
	#[test]
	fn cubes() {
		let mut t = String::from("TITLE \"x\"\nLUT_3D_SIZE 2\n");
		for i in 0..8 {
			// swaps red and blue
			t += &format!("{} {} {}\n", i >> 2 & 1, i >> 1 & 1, i & 1);
		}
		let c = Cube::parse(&t).unwrap();
		assert!(c.at(Vec3::new(0.2, 0.5, 0.9)).abs_diff_eq(Vec3::new(0.9, 0.5, 0.2), 1e-6));
		assert!(Cube::parse("LUT_3D_SIZE 3\n0 0 0").is_err());
	}
}
