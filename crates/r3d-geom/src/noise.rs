//! Textures without an image, and reading images.
use glam::{Vec2, Vec3, Vec4};
use r3d_core::{ColorSpace, Image, Pixels};

fn hash(x: i32, y: i32, z: i32, k: u32) -> u32 {
	let mut h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ (z as u32).wrapping_mul(0xcb1a_b31f) ^ k.wrapping_mul(0x9e37_79b9);
	h = (h ^ (h >> 16)).wrapping_mul(0x7feb_352d);
	h = (h ^ (h >> 15)).wrapping_mul(0x846c_a68b);
	h ^ (h >> 16)
}
/// Gradient noise (Perlin 2002), about -1 to 1.
pub fn perlin(p: Vec3) -> f32 {
	let f = p.floor();
	let i = f.as_ivec3();
	let d = p - f;
	let s = d * d * d * (d * (d * 6.0 - 15.0) + 10.0);
	let g = |x: i32, y: i32, z: i32| {
		let h = hash(i.x + x, i.y + y, i.z + z, 0) & 15;
		let q = d - Vec3::new(x as f32, y as f32, z as f32);
		let u = if h < 8 { q.x } else { q.y };
		let v = if h < 4 { q.y } else if h == 12 || h == 14 { q.x } else { q.z };
		(if h & 1 == 0 { u } else { -u }) + if h & 2 == 0 { v } else { -v }
	};
	let l = |a: f32, b: f32, t: f32| a + (b - a) * t;
	let x = |y, z| l(g(0, y, z), g(1, y, z), s.x);
	l(l(x(0, 0), x(1, 0), s.y), l(x(0, 1), x(1, 1), s.y), s.z)
}
/// Octaves of noise, each half as large and half as strong.
pub fn clouds(p: Vec3, depth: u32) -> f32 {
	let (mut v, mut a, mut sum, mut q) = (0.0, 1.0, 0.0, p);
	for _ in 0..=depth.min(16) {
		v += perlin(q) * a;
		sum += a;
		a *= 0.5;
		q = q * 2.0 + Vec3::new(17.3, 5.1, 9.7);
	}
	v / sum
}
/// Distance to the nearest of randomly placed points (Worley 1996), 0 to about 1.
pub fn cells(p: Vec3) -> f32 {
	let i = p.floor().as_ivec3();
	let mut best = f32::MAX;
	for x in -1..2 {
		for y in -1..2 {
			for z in -1..2 {
				let c = [i.x + x, i.y + y, i.z + z];
				let r = |k| hash(c[0], c[1], c[2], k) as f32 / u32::MAX as f32;
				let q = Vec3::new(c[0] as f32 + r(1), c[1] as f32 + r(2), c[2] as f32 + r(3));
				best = best.min(q.distance_squared(p));
			}
		}
	}
	best.sqrt()
}

/// Colour of an image at a texture coordinate, repeated and filtered between pixels.
pub fn sample(m: &Image, uv: Vec2) -> Vec4 {
	let (w, h) = (m.width.max(0) as usize, m.height.max(0) as usize);
	if w == 0 || h == 0 {
		return m.generated_color;
	}
	let at = |x: i64, y: i64| -> Vec4 {
		let (x, y) = (x.rem_euclid(w as i64) as usize, y.rem_euclid(h as i64) as usize);
		// the first row is the top
		let i = 4 * (x + w * (h - 1 - y));
		match &m.pixels {
			Pixels::U8(b) if b.len() >= i + 4 => {
				let f = |k: usize| b[i + k] as f32 / 255.0;
				let s = |v: f32| if m.color_space == ColorSpace::Srgb { if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } } else { v };
				Vec4::new(s(f(0)), s(f(1)), s(f(2)), f(3))
			}
			Pixels::F32(b) if b.len() >= i + 4 => Vec4::new(b[i], b[i + 1], b[i + 2], b[i + 3]),
			_ => m.generated_color,
		}
	};
	let p = uv * Vec2::new(w as f32, h as f32) - 0.5;
	let f = p.floor();
	let (d, x, y) = (p - f, f.x as i64, f.y as i64);
	at(x, y).lerp(at(x + 1, y), d.x).lerp(at(x, y + 1).lerp(at(x + 1, y + 1), d.x), d.y)
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn textures_are_smooth_and_centred() {
		let mut r = crate::testing::Rng(1);
		let (mut sum, mut most) = (0.0, 0.0f32);
		for _ in 0..4000 {
			let p = r.v3() * 40.0;
			let v = clouds(p, 3);
			sum += v;
			most = most.max(v.abs());
			assert!((perlin(p) - perlin(p + Vec3::X * 1e-3)).abs() < 5e-3 && (cells(p) - cells(p + Vec3::X * 1e-3)).abs() < 2e-3);
		}
		assert!((sum / 4000.0).abs() < 0.03 && most > 0.3 && most <= 1.0);
		let m = Image { width: 2, height: 1, pixels: Pixels::F32(vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 1.0].into()), ..Default::default() };
		assert!(sample(&m, Vec2::new(0.25, 0.5)).x == 0.0 && sample(&m, Vec2::new(0.75, 0.5)).x == 1.0 && (sample(&m, Vec2::splat(0.5)).x - 0.5).abs() < 1e-6);
	}
}
