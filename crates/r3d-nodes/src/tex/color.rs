//! Colour spaces, blending and the maths behind colour nodes.
use super::{fr, mix, smoothstep};
use glam::{Vec3, Vec4};

pub fn lum(c: Vec3) -> f32 {
	c.dot(Vec3::new(0.2126, 0.7152, 0.0722))
}
fn wheel(h: f32) -> Vec3 {
	let k = |o: f32| ((fr(h + o) * 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0);
	Vec3::new(k(0.0), k(2.0 / 3.0), k(1.0 / 3.0))
}
fn hue(c: Vec3, mx: f32, d: f32) -> f32 {
	if d <= 0.0 {
		return 0.0;
	}
	let h = if mx == c.x {
		(c.y - c.z) / d
	} else if mx == c.y {
		2.0 + (c.z - c.x) / d
	} else {
		4.0 + (c.x - c.y) / d
	};
	fr(h / 6.0)
}
pub fn rgb_hsv(c: Vec3) -> Vec3 {
	let (mx, mn) = (c.max_element(), c.min_element());
	Vec3::new(hue(c, mx, mx - mn), if mx > 0.0 { (mx - mn) / mx } else { 0.0 }, mx)
}
pub fn hsv_rgb(c: Vec3) -> Vec3 {
	(Vec3::ONE * (1.0 - c.y) + wheel(c.x) * c.y) * c.z
}
pub fn rgb_hsl(c: Vec3) -> Vec3 {
	let (mx, mn) = (c.max_element(), c.min_element());
	let (l, d) = ((mx + mn) * 0.5, mx - mn);
	let k = if l <= 0.5 { mx + mn } else { 2.0 - mx - mn };
	Vec3::new(hue(c, mx, d), if d > 0.0 { d / if k.abs() < 1e-6 { 1e-6 } else { k } } else { 0.0 }, l.min(1.0))
}
pub fn hsl_rgb(c: Vec3) -> Vec3 {
	(wheel(c.x) - 0.5) * (1.0 - (2.0 * c.z - 1.0).abs()) * c.y + c.z
}
pub fn hue_sat(c: Vec3, h: f32, s: f32, v: f32, f: f32) -> Vec3 {
	let q = rgb_hsv(c);
	c.lerp(hsv_rgb(Vec3::new(fr(q.x + h + 0.5), (q.y * s).clamp(0.0, 1.0), q.z * v)).max(Vec3::ZERO), f)
}
/// 0 the near way round, 1 the far way, 2 clockwise, 3 counter-clockwise.
pub fn hue_mix(a: f32, b: f32, t: f32, way: u32) -> f32 {
	let mut d = b - a;
	match way {
		0 => d -= d.round_ties_even(),
		1 => {
			d -= d.round_ties_even();
			d -= if d == 0.0 { 1.0 } else { d.signum() };
		}
		2 => d = fr(d) - 1.0,
		_ => d = fr(d),
	}
	fr(a + d * t + 1.0)
}
pub const BLENDS: &[&str] = &[
	"mix", "darken", "multiply", "burn", "lighten", "screen", "dodge", "add", "overlay", "soft_light", "linear_light", "difference", "exclusion", "subtract", "divide", "hue", "saturation", "color", "value", "color_burn", "color_dodge",
];
/// The blend modes of the Mix node with their factor.
pub fn blended(mode: usize, a: Vec3, b: Vec3, f: f32) -> Vec3 {
	let one = |g: fn(f32, f32, f32) -> f32| Vec3::new(g(a.x, b.x, f), g(a.y, b.y, f), g(a.z, b.z, f));
	match BLENDS.get(mode) {
		Some(&"color_burn") => one(burn),
		Some(&"color_dodge") => one(dodge),
		_ => a * (1.0 - f) + blend(mode, a, b) * f,
	}
}
/// Burn and dodge that let the factor weaken the second colour, not the result.
fn burn(a: f32, b: f32, f: f32) -> f32 {
	let t = 1.0 - f + f * b;
	if t <= 0.0 { 0.0 } else { (1.0 - (1.0 - a) / t).clamp(0.0, 1.0) }
}
fn dodge(a: f32, b: f32, f: f32) -> f32 {
	let t = 1.0 - f * b;
	if a == 0.0 { 0.0 } else if t <= 0.0 { 1.0 } else { (a / t).min(1.0) }
}
/// The blend modes of the Mix node, before the factor.
pub fn blend(mode: usize, a: Vec3, b: Vec3) -> Vec3 {
	let (o, e) = (Vec3::ONE, Vec3::splat(1e-6));
	let (hs, hv) = (|c| rgb_hsv(c), |x, y, z| hsv_rgb(Vec3::new(x, y, z)));
	match mode {
		1 => a.min(b),
		2 => a * b,
		3 => (o - (o - a) / b.max(e)).max(Vec3::ZERO),
		4 => a.max(b),
		5 => o - (o - a) * (o - b),
		6 => (a / (o - b).max(e)).min(o),
		7 => a + b,
		8 => Vec3::select(a.cmplt(Vec3::splat(0.5)), 2.0 * a * b, o - 2.0 * (o - a) * (o - b)),
		9 => (o - a) * b * a + a * (o - (o - b) * (o - a)),
		10 => a + 2.0 * b - 1.0,
		11 => (a - b).abs(),
		12 => a + b - 2.0 * a * b,
		13 => a - b,
		14 => a / b.max(e),
		15 => {
			let (p, q) = (hs(a), hs(b));
			if q.y == 0.0 { a } else { hv(q.x, p.y, p.z) }
		}
		16 => {
			let p = hs(a);
			if p.y == 0.0 { a } else { hv(p.x, hs(b).y, p.z) }
		}
		17 => {
			let q = hs(b);
			if q.y == 0.0 { a } else { hv(q.x, q.y, hs(a).z) }
		}
		18 => {
			let p = hs(a);
			hv(p.x, p.y, hs(b).z)
		}
		_ => b,
	}
}
fn xyz(x: f32, y: f32, z: f32) -> Vec3 {
	Vec3::new(3.2404542 * x - 1.5371385 * y - 0.4985314 * z, -0.969266 * x + 1.8760108 * y + 0.041556 * z, 0.0556434 * x - 0.2040259 * y + 1.0572252 * z).max(Vec3::ZERO)
}
/// Colour of a glowing body, luminance 1 (Kang et al. 2002).
pub fn blackbody(q: f32) -> Vec3 {
	let t = 1000.0 / q.clamp(1667.0, 25000.0);
	let x = if q < 4000.0 { -0.2661239 * t * t * t - 0.2343589 * t * t + 0.8776956 * t + 0.17991 } else { -3.0258469 * t * t * t + 2.1070379 * t * t + 0.2226347 * t + 0.24039 };
	let y = if q < 2222.0 {
		-1.1063814 * x * x * x - 1.3481102 * x * x + 2.18555832 * x - 0.20219683
	} else if q < 4000.0 {
		-0.9549476 * x * x * x - 1.37418593 * x * x + 2.09137015 * x - 0.16748867
	} else {
		3.081758 * x * x * x - 5.8733867 * x * x + 3.75112997 * x - 0.37001483
	};
	let c = xyz(x / y, 1.0, (1.0 - x - y) / y);
	c / lum(c)
}
/// Colour of light of one wavelength in nanometres (Wyman, Sloan and Shirley 2013).
pub fn wavelength(w: f32) -> Vec3 {
	let lobe = |m: f32, a: f32, b: f32| (-0.5 * ((w - m) * if w < m { a } else { b }).powi(2)).exp();
	let x = 1.056 * lobe(599.8, 0.0264, 0.0323) + 0.362 * lobe(442.0, 0.0624, 0.0374) - 0.065 * lobe(501.1, 0.049, 0.0382);
	let y = 0.821 * lobe(568.8, 0.0213, 0.0247) + 0.286 * lobe(530.9, 0.0613, 0.0322);
	let z = 1.217 * lobe(437.0, 0.0845, 0.0278) + 0.681 * lobe(459.0, 0.0385, 0.0725);
	xyz(x, y, z) * 0.4
}
pub fn srgb_to_linear(c: Vec3) -> Vec3 {
	Vec3::from(c.to_array().map(|v| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }))
}
/// Between stops of a ramp, through four of them.
pub(super) fn ramp_cubic(a: Vec4, b: Vec4, c: Vec4, d: Vec4, t: f32, spline: bool) -> Vec4 {
	let (t2, t3) = (t * t, t * t * t);
	if spline {
		return (a * (1.0 - 3.0 * t + 3.0 * t2 - t3) + b * (4.0 - 6.0 * t2 + 3.0 * t3) + c * (1.0 + 3.0 * t + 3.0 * t2 - 3.0 * t3) + d * t3) / 6.0;
	}
	let k = 0.71;
	a * (-k * t3 + 2.0 * k * t2 - k * t) + b * ((2.0 - k) * t3 + (k - 3.0) * t2 + 1.0) + c * ((k - 2.0) * t3 + (3.0 - 2.0 * k) * t2 + k * t) + d * (k * t3 - k * t2)
}
/// Map Range: 0 linear, 1 stepped, 2 smoothstep, 3 smootherstep.
pub fn map_range(x: f32, a: f32, b: f32, c: f32, d: f32, steps: f32, mode: u32, clamp: bool) -> f32 {
	let t = super::safe_div(x - a, b - a);
	let e = match mode {
		1 => super::safe_div((t * (steps + 1.0)).floor(), steps),
		2 => smoothstep(0.0, 1.0, t),
		3 => {
			let t = t.clamp(0.0, 1.0);
			t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
		}
		_ => t,
	};
	let r = c + e * (d - c);
	if clamp && mode < 2 { r.max(c.min(d)).min(c.max(d)) } else { r }
}
pub fn lerp4(a: Vec4, b: Vec4, t: f32) -> Vec4 {
	Vec4::from(std::array::from_fn(|i| mix(a[i], b[i], t)))
}
