//! The random numbers of things, chosen so that a scene from a .blend file shows the same colours, sizes and
//! picks (measured from outside).

/// Bob Jenkins' lookup3 for one to five words, or more.
#[inline(always)]
pub fn jenkins<const N: usize>(k: [u32; N]) -> u32 {
	let s = 0xdeadbeefu32.wrapping_add((N as u32) << 2).wrapping_add(13);
	let (mut a, mut b, mut c) = (s, s, s);
	let mut i = 0;
	while N - i > 3 {
		(a, b, c) = (a.wrapping_add(k[i]), b.wrapping_add(k[i + 1]), c.wrapping_add(k[i + 2]));
		let step = |x: u32, y: u32, z: u32, r: u32| (x.wrapping_sub(z) ^ z.rotate_left(r), z.wrapping_add(y));
		(a, c) = step(a, b, c, 4);
		(b, a) = step(b, c, a, 6);
		(c, b) = step(c, a, b, 8);
		(a, c) = step(a, b, c, 16);
		(b, a) = step(b, c, a, 19);
		(c, b) = step(c, a, b, 4);
		i += 3;
	}
	let left = N - i;
	if left > 2 {
		c = c.wrapping_add(k[i + 2]);
	}
	if left > 1 {
		b = b.wrapping_add(k[i + 1]);
	}
	if left > 0 {
		a = a.wrapping_add(k[i]);
	}
	let step = |x: u32, y: u32, r: u32| (x ^ y).wrapping_sub(y.rotate_left(r));
	c = step(c, b, 14);
	a = step(a, c, 11);
	b = step(b, a, 25);
	c = step(c, b, 16);
	a = step(a, c, 4);
	b = step(b, a, 14);
	step(c, b, 24)
}
/// All bits of a hash as a number from 0 to 1.
#[inline(always)]
pub fn unit(h: u32) -> f32 {
	h as f32 * (1.0 / 4294967296.0)
}
/// A name as a number.
pub fn of_name(s: &str) -> u32 {
	s.bytes().fold(0, |h, c| h.wrapping_mul(37).wrapping_add(c as u32))
}
/// The number of an object that is there once: Object Info, Random.
pub fn of_object(name: &str) -> f32 {
	unit(jenkins([of_name(name), 0]))
}
/// The number of a copy of `name`: `way` are the numbers of the copy on every level, the innermost first; `by` is the
/// object at the start of it all.
pub fn of_copy(name: &str, by: &str, way: impl Iterator<Item = u32>) -> f32 {
	let h = way.fold(of_name(name), |h, i| jenkins([h, i]));
	unit(if name == by { h } else { h ^ jenkins([of_name(by), 0]) })
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn numbers_of_the_reference() {
		let near = |a: f32, b: f32| assert!((a - b).abs() < 1e-4, "{a}, not {b}");
		near(of_object("Cube.001"), 0.9427);
		near(of_copy("Src", "P1", [0, 1].into_iter()), 0.4775);
		near(of_copy("P4", "P4", [0, 107].into_iter()), 0.1672);
		near(of_copy("VC", "VP", [2].into_iter()), 0.3307);
	}
}
