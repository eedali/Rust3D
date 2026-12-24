//! Random numbers for places. They are chosen so that a texture has its spots where the reference has them: Bob Jenkins'
//! lookup3 (public domain), the PCG hashes of Jarzynski and Olano (Hash Functions for GPU Rendering, JCGT 9(3), 2020)
//! and the gradients of Open Shading Language's noise (BSD-3-Clause, see NOTICE). What feeds them was found by measuring
//! the program from outside; tests/data holds values of it.

pub use r3d_core::random::{jenkins, unit};

/// A number from 0 to 1 that belongs to a few numbers; equal bits give equal results.
#[inline(always)]
pub fn white<const N: usize>(p: [f32; N]) -> f32 {
	unit(jenkins(p.map(f32::to_bits)))
}
/// Value (first number) and colour of the White Noise texture in `d` dimensions; unused coordinates are 0.
pub fn white3(d: usize, p: [f32; 4]) -> [f32; 3] {
	let [x, y, z, w] = p;
	match d {
		1 => [white([x]), white([x, 1.0]), white([x, 2.0])],
		2 => [white([x, y]), white([x, y, 1.0]), white([x, y, 2.0])],
		3 => [white([x, y, z]), white([x, y, z, 1.0]), white([x, y, z, 2.0])],
		_ => [white([x, y, z, w]), white([z, x, w, y]), white([w, z, y, x])],
	}
}
/// The shift of the hash keeps the sign, unlike the printed one.
#[inline(always)]
fn fold(x: u32) -> u32 {
	x ^ ((x as i32) >> 16) as u32
}
const M: u32 = 1664525;
#[inline(always)]
fn lcg(x: i32) -> u32 {
	(x as u32).wrapping_mul(M).wrapping_add(1013904223)
}
#[inline(always)]
fn half(x: u32) -> f32 {
	(x & 0x7fff_ffff) as f32 * (1.0 / 2147483648.0)
}
#[inline(always)]
fn mad(a: u32, b: u32, c: u32) -> u32 {
	a.wrapping_add(b.wrapping_mul(c))
}
#[inline(always)]
pub fn pcg2(p: [i32; 2]) -> [f32; 2] {
	let [mut x, mut y] = p.map(lcg);
	x = mad(x, y, M);
	y = mad(y, x, M);
	(x, y) = (fold(x), fold(y));
	x = mad(x, y, M);
	y = mad(y, x, M);
	[half(x), half(y)]
}
#[inline(always)]
pub fn pcg3(p: [i32; 3]) -> [f32; 3] {
	let [mut x, mut y, mut z] = p.map(lcg);
	x = mad(x, y, z);
	y = mad(y, z, x);
	z = mad(z, x, y);
	(x, y, z) = (fold(x), fold(y), fold(z));
	x = mad(x, y, z);
	y = mad(y, z, x);
	z = mad(z, x, y);
	[half(x), half(y), half(z)]
}
#[inline(always)]
pub fn pcg4(p: [i32; 4]) -> [f32; 4] {
	let [mut x, mut y, mut z, mut w] = p.map(lcg);
	x = mad(x, y, w);
	y = mad(y, z, x);
	z = mad(z, x, y);
	w = mad(w, y, z);
	(x, y, z, w) = (fold(x), fold(y), fold(z), fold(w));
	x = mad(x, y, w);
	y = mad(y, z, x);
	z = mad(z, x, y);
	w = mad(w, y, z);
	[half(x), half(y), half(z), half(w)]
}
/// Place of the point in a Voronoi cell, 0 to 1 on every axis. Unused axes are 0.
#[inline(always)]
pub fn cell_point<const D: usize>(c: [i32; 4]) -> [f32; 4] {
	match D {
		1 => [white([c[0] as f32]), 0.0, 0.0, 0.0],
		2 => {
			let [x, y] = pcg2([c[0], c[1]]);
			[x, y, 0.0, 0.0]
		}
		3 => {
			let [x, y, z] = pcg3([c[0], c[1], c[2]]);
			[x, y, z, 0.0]
		}
		_ => pcg4(c),
	}
}
pub fn cell_color<const D: usize>(c: [i32; 4]) -> glam::Vec3 {
	match D {
		1 => white3(1, [c[0] as f32, 0.0, 0.0, 0.0]).into(),
		4 => glam::Vec4::from(pcg4(c)).truncate(),
		_ => pcg3([c[0], c[1], c[2]]).into(),
	}
}
#[inline(always)]
fn flip(x: f32, h: u32, bit: u32) -> f32 {
	f32::from_bits(x.to_bits() ^ ((h >> bit) << 31))
}
/// One of a few directions, times the way from the corner of the cell.
#[inline(always)]
pub fn grad<const D: usize>(h: u32, p: [f32; D]) -> f32 {
	match D {
		1 => flip(1.0 + (h & 7) as f32, h, 3) * p[0],
		2 => {
			let (x, y) = if h & 7 < 4 { (p[0], p[1]) } else { (p[1], p[0]) };
			flip(x, h, 0) + flip(2.0 * y, h, 1)
		}
		3 => {
			let h = h & 15;
			let u = if h < 8 { p[0] } else { p[1] };
			let v = if h < 4 { p[1] } else if h == 12 || h == 14 { p[0] } else { p[2] };
			flip(u, h, 0) + flip(v, h, 1)
		}
		_ => {
			let h = h & 31;
			let u = if h < 24 { p[0] } else { p[1] };
			let v = if h < 16 { p[1] } else { p[2] };
			let s = if h < 8 { p[2] } else { p[3] };
			flip(u, h, 0) + flip(v, h, 1) + flip(s, h, 2)
		}
	}
}
/// Brings gradient noise of each dimension to about -1..1.
pub const NOISE_SPAN: [f32; 4] = [0.25, 0.6616, 0.982, 0.8344];
/// Far from the origin noise repeats, before the numbers get too coarse for it.
#[inline(always)]
pub fn near(x: f32) -> f32 {
	x % 100000.0 + if x.abs() >= 1e6 { 0.5 } else { 0.0 }
}
/// Shift of the coordinates for one more noise of the same texture: 0.. bend the axes, D and D + 1 make green and blue.
pub fn shift<const D: usize>(seed: usize) -> [f32; D] {
	std::array::from_fn(|k| 100.0 + 100.0 * if D == 1 { white([seed as f32]) } else { white([seed as f32, k as f32]) })
}
/// The classic integer noise, 0 to 1: tint of a brick.
pub fn whole(n: i32) -> f32 {
	let n = (n as u32).wrapping_add(1013) & 0x7fff_ffff;
	let n = (n >> 13) ^ n;
	let k = n.wrapping_mul(n.wrapping_mul(n).wrapping_mul(60493).wrapping_add(19990303)).wrapping_add(1376312589);
	half(k)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn words_are_mixed_as_printed() {
		// the values the Hash Value node of the reference gives for a text and a number
		let text = |s: &str| s.bytes().fold(0u32, |h, c| h.wrapping_mul(37).wrapping_add(c as u32));
		assert_eq!([text("a"), text("ab"), text("hello world")], [0x61, 0xe67, 0xd56144c]);
		assert!(shift::<4>(5).iter().chain(&shift::<1>(0)).all(|v| (100.0..=200.0).contains(v)));
	}
}
