//! Compositing: source over backdrop with the blend modes of the W3C Compositing and Blending specification, on
//! premultiplied colours.
use r3d_core::BlendMode;
use r3d_core::glam::{Vec3, Vec4, Vec4Swizzles};

#[inline(always)]
pub fn over(b: Vec4, s: Vec4) -> Vec4 {
	s + b * (1.0 - s.w)
}
fn lum(c: Vec3) -> f32 {
	c.dot(Vec3::new(0.3, 0.59, 0.11))
}
fn clip(c: Vec3) -> Vec3 {
	let (l, n, x) = (lum(c), c.min_element(), c.max_element());
	let mut c = c;
	if n < 0.0 {
		c = Vec3::splat(l) + (c - l) * (l / (l - n));
	}
	if x > 1.0 {
		c = Vec3::splat(l) + (c - l) * ((1.0 - l) / (x - l));
	}
	c
}
fn set_lum(c: Vec3, l: f32) -> Vec3 {
	clip(c + (l - lum(c)))
}
fn sat(c: Vec3) -> f32 {
	c.max_element() - c.min_element()
}
fn set_sat(c: Vec3, s: f32) -> Vec3 {
	let (n, x) = (c.min_element(), c.max_element());
	if x > n { (c - n) * (s / (x - n)) } else { Vec3::ZERO }
}
fn each(b: Vec3, s: Vec3, f: impl Fn(f32, f32) -> f32) -> Vec3 {
	Vec3::new(f(b.x, s.x), f(b.y, s.y), f(b.z, s.z))
}
/// B(backdrop, source) for plain colours.
pub fn mix(mode: BlendMode, b: Vec3, s: Vec3) -> Vec3 {
	use BlendMode::*;
	// modes made for 0..1 have no meaning for brighter light
	let hard = |b: f32, s: f32| if s <= 0.5 { b * 2.0 * s } else { b + (2.0 * s - 1.0) - b * (2.0 * s - 1.0) };
	let (cb, cs) = (b.clamp(Vec3::ZERO, Vec3::ONE), s.clamp(Vec3::ZERO, Vec3::ONE));
	match mode {
		Normal => s,
		Multiply => b * s,
		Add => b + s,
		Subtract => (b - s).max(Vec3::ZERO),
		Darken => b.min(s),
		Lighten => b.max(s),
		Difference => (b - s).abs(),
		Screen => cb + cs - cb * cs,
		Exclusion => cb + cs - cb * cs * 2.0,
		Overlay => each(cs, cb, hard),
		HardLight => each(cb, cs, hard),
		ColorDodge => each(cb, cs, |b, s| if b == 0.0 { 0.0 } else if s >= 1.0 { 1.0 } else { (b / (1.0 - s)).min(1.0) }),
		ColorBurn => each(cb, cs, |b, s| if b >= 1.0 { 1.0 } else if s <= 0.0 { 0.0 } else { 1.0 - ((1.0 - b) / s).min(1.0) }),
		SoftLight => each(cb, cs, |b, s| {
			if s <= 0.5 {
				b - (1.0 - 2.0 * s) * b * (1.0 - b)
			} else {
				let d = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
				b + (2.0 * s - 1.0) * (d - b)
			}
		}),
		Hue => set_lum(set_sat(cs, sat(cb)), lum(cb)),
		Saturation => set_lum(set_sat(cb, sat(cs)), lum(cb)),
		Color => set_lum(cs, lum(cb)),
		Luminosity => set_lum(cb, lum(cs)),
	}
}
#[inline]
pub fn plain(c: Vec4) -> Vec3 {
	if c.w > 1e-6 { c.xyz() / c.w } else { Vec3::ZERO }
}
/// Composite `s` over `b`: co = cs·αs·(1 − αb) + αs·αb·B(cb, cs) + (1 − αs)·αb·cb.
#[inline]
pub fn blend(mode: BlendMode, b: Vec4, s: Vec4) -> Vec4 {
	if mode == BlendMode::Normal || b.w <= 0.0 {
		return over(b, s);
	}
	if s.w <= 0.0 {
		return b;
	}
	let m = mix(mode, plain(b), plain(s));
	let c = s.xyz() * (1.0 - b.w) + m * (s.w * b.w) + b.xyz() * (1.0 - s.w);
	c.extend(s.w + b.w * (1.0 - s.w))
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn separable_modes_match_the_specification() {
		// opaque colours: the result is B itself
		let (b, s) = (Vec3::new(0.2, 0.5, 0.8), Vec3::new(0.6, 0.3, 0.9));
		let want = [
			(BlendMode::Multiply, [0.12, 0.15, 0.72]),
			(BlendMode::Screen, [0.68, 0.65, 0.98]),
			(BlendMode::Overlay, [0.24, 0.3, 0.96]),
			(BlendMode::Darken, [0.2, 0.3, 0.8]),
			(BlendMode::Lighten, [0.6, 0.5, 0.9]),
			(BlendMode::ColorDodge, [0.5, 0.5 / 0.7, 1.0]),
			(BlendMode::ColorBurn, [0.0, 0.0, 1.0 - 0.2 / 0.9]),
			(BlendMode::HardLight, [0.36, 0.3, 0.96]),
			(BlendMode::Difference, [0.4, 0.2, 0.1]),
			(BlendMode::Exclusion, [0.56, 0.5, 0.26]),
			(BlendMode::Add, [0.8, 0.8, 1.7]),
			(BlendMode::Subtract, [0.0, 0.2, 0.0]),
		];
		for (m, w) in want {
			let r = blend(m, b.extend(1.0), s.extend(1.0));
			assert!(r.xyz().abs_diff_eq(w.into(), 1e-5) && r.w == 1.0, "{m:?} {r}");
		}
		let d = |b: f32| if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
		let soft = [0.2 + 0.2 * (d(0.2) - 0.2), 0.5 - 0.4 * 0.25, 0.8 + 0.8 * (d(0.8) - 0.8)];
		assert!(mix(BlendMode::SoftLight, b, s).abs_diff_eq(soft.into(), 1e-5));
	}
	#[test]
	fn colour_modes_keep_their_part() {
		let (b, s) = (Vec3::new(0.2, 0.5, 0.8), Vec3::new(0.6, 0.3, 0.4));
		for m in [BlendMode::Hue, BlendMode::Saturation, BlendMode::Color] {
			assert!((lum(mix(m, b, s)) - lum(b)).abs() < 1e-5, "{m:?} keeps the lightness below");
		}
		let l = mix(BlendMode::Luminosity, b, s);
		assert!((lum(l) - lum(s)).abs() < 1e-5);
		assert!((sat(mix(BlendMode::Hue, Vec3::new(0.4, 0.5, 0.6), s)) - 0.2).abs() < 1e-5);
		assert_eq!(mix(BlendMode::Saturation, b, Vec3::splat(0.5)), Vec3::splat(lum(b)), "a grey source takes the colour away");
	}
	#[test]
	fn transparency_follows_the_formula() {
		let (b, s) = (Vec4::new(0.1, 0.2, 0.3, 0.5), Vec4::new(0.3, 0.1, 0.0, 0.4));
		let r = blend(BlendMode::Multiply, b, s);
		let (cb, cs) = (plain(b), plain(s));
		let want = cs * 0.4 * 0.5 + cb * cs * 0.4 * 0.5 + cb * 0.5 * 0.6;
		assert!(r.xyz().abs_diff_eq(want, 1e-6) && (r.w - 0.7).abs() < 1e-6);
		assert_eq!(blend(BlendMode::Screen, Vec4::ZERO, s), s);
	}
}
