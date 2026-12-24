//! Between light and what a screen shows (sRGB), exactly and quickly.
use r3d_core::glam::{Vec3, Vec4, Vec4Swizzles};
use std::sync::LazyLock;

pub fn to_display(c: f32) -> f32 {
	if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}
pub fn to_linear(c: f32) -> f32 {
	if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}
const N: usize = 2048;
/// over the square root of light, so that dark values have enough entries
static SHOW: LazyLock<Vec<f32>> = LazyLock::new(|| (0..=N + 1).map(|i| to_display((i as f32 / N as f32).powi(2))).collect());
#[inline]
fn quick(v: f32) -> f32 {
	if v >= 1.0 {
		return to_display(v);
	}
	let x = v.max(0.0).sqrt() * N as f32;
	let i = x as usize;
	SHOW[i] + (SHOW[i + 1] - SHOW[i]) * (x - i as f32)
}
/// Premultiplied light to a premultiplied colour as it is shown.
#[inline]
pub fn show(c: Vec4) -> Vec4 {
	if c.w <= 0.0 {
		return Vec4::ZERO;
	}
	let v = if c.w >= 1.0 { c.xyz() } else { c.xyz() / c.w };
	let v = Vec3::new(quick(v.x), quick(v.y), quick(v.z));
	if c.w >= 1.0 { v.extend(c.w) } else { (v * c.w).extend(c.w) }
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn quick_is_exact_enough() {
		for i in 0..=1000 {
			let v = i as f32 / 1000.0;
			assert!((quick(v) - to_display(v)).abs() < 1e-3, "{v}");
			assert!((to_linear(to_display(v)) - v).abs() < 1e-5);
		}
	}
}
