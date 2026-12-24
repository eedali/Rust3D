//! How much of every pixel a shape covers, computed from the exact areas under its edges.
//!
//! Every edge adds its signed area to the pixels it passes and to the one after; summing along a row then gives the
//! winding number times coverage (the signed-area accumulation of R. Levien's font-rs and S. Barrett's stb_truetype).
//! Rows are kept in blocks of 16 pixels with a bit for "an edge was here", so long insides and empty stretches cost nothing.
use r3d_core::FillRule;

pub const BLOCK: usize = 16;

/// Accumulates one horizontal band of the picture.
pub struct Cover {
	w: usize,
	h: usize,
	stride: usize,
	words: usize,
	acc: Vec<f32>,
	hit: Vec<u64>,
}
/// A stretch of a row: coverage per pixel, or one value for all of it.
pub enum Span<'a> {
	Each(&'a [f32; BLOCK]),
	Same(f32),
}

impl Cover {
	pub fn new(w: usize, h: usize) -> Cover {
		let stride = (w + 2).next_multiple_of(BLOCK);
		let words = (stride / BLOCK).div_ceil(64);
		Cover { w, h, stride, words, acc: vec![0.0; stride * h], hit: vec![0; words * h] }
	}
	/// Add an edge; coordinates in pixels from the top left corner of the band.
	#[inline]
	pub fn edge(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
		if y0 == y1 {
			return;
		}
		let (dir, mut x0, mut y0, mut x1, mut y1) = if y0 < y1 { (1.0, x0, y0, x1, y1) } else { (-1.0, x1, y1, x0, y0) };
		let (w, h) = (self.w as f32, self.h as f32);
		if y1 <= 0.0 || y0 >= h {
			return;
		}
		let slope = (x1 - x0) / (y1 - y0);
		if y0 < 0.0 {
			x0 -= y0 * slope;
			y0 = 0.0;
		}
		if y1 > h {
			x1 = x0 + (h - y0) * slope;
			y1 = h;
		}
		// what lies left of the picture still counts, squeezed onto its border; what lies right does not matter
		if x0 >= 0.0 && x1 >= 0.0 && x0 <= w && x1 <= w {
			self.inner(dir, x0, y0, x1, y1);
			return;
		}
		if x0 >= w && x1 >= w {
			return;
		}
		if x0 <= 0.0 && x1 <= 0.0 {
			self.inner(dir, 0.0, y0, 0.0, y1);
			return;
		}
		let mut cuts = [y0, y1, y1, y1];
		let mut n = 1;
		for b in if slope > 0.0 { [0.0, w] } else { [w, 0.0] } {
			let y = y0 + (b - x0) / slope;
			if y > cuts[n - 1] && y < y1 {
				cuts[n] = y;
				n += 1;
			}
		}
		cuts[n] = y1;
		for i in 0..n {
			let (a, b) = (cuts[i], cuts[i + 1]);
			let (xa, xb) = ((x0 + (a - y0) * slope).clamp(0.0, w), (x0 + (b - y0) * slope).clamp(0.0, w));
			if (xa + xb) * 0.5 < w && b > a {
				self.inner(dir, xa, a, xb, b);
			}
		}
	}
	fn inner(&mut self, dir: f32, x0: f32, y0: f32, x1: f32, y1: f32) {
		let slope = (x1 - x0) / (y1 - y0);
		let w = self.w as f32;
		let mut x = x0;
		let first = y0 as usize;
		let last = (y1.ceil() as usize).min(self.h);
		for y in first..last {
			let dy = y1.min((y + 1) as f32) - y0.max(y as f32);
			let next = (x + slope * dy).clamp(0.0, w);
			let d = dy * dir;
			let (a, b) = if x < next { (x, next) } else { (next, x) };
			let i = a as usize;
			let row = &mut self.acc[y * self.stride..(y + 1) * self.stride];
			let fa = a - i as f32;
			let end = (b.ceil() as usize).max(i + 1);
			if end == i + 1 {
				// within one pixel
				let m = d * ((x + next) * 0.5 - i as f32);
				row[i] += d - m;
				row[i + 1] += m;
			} else {
				let s = 1.0 / (b - a);
				let r = 1.0 - fa;
				let a0 = 0.5 * s * r * r;
				let fb = b - (end - 1) as f32;
				let am = 0.5 * s * fb * fb;
				row[i] += d * a0;
				if end == i + 2 {
					row[i + 1] += d * (1.0 - a0 - am);
				} else {
					let a1 = s * (1.5 - fa);
					row[i + 1] += d * (a1 - a0);
					for v in &mut row[i + 2..end - 1] {
						*v += d * s;
					}
					let a2 = a1 + (end - i - 3) as f32 * s;
					row[end - 1] += d * (1.0 - a2 - am);
				}
				row[end] += d * am;
			}
			let hit = &mut self.hit[y * self.words..(y + 1) * self.words];
			let (p, q) = (i / BLOCK, end / BLOCK);
			hit[p / 64] |= 1 << (p % 64);
			if q != p {
				for k in p + 1..=q {
					hit[k / 64] |= 1 << (k % 64);
				}
			}
			x = next;
		}
	}
	/// Hand out what was gathered in rows `y0..y1` and start afresh. `f(row, first pixel, length, coverage)`.
	pub fn sweep(&mut self, y0: usize, y1: usize, rule: FillRule, mut f: impl FnMut(usize, usize, usize, Span)) {
		match rule {
			FillRule::NonZero => self.run(y0, y1, |s| s.abs().min(1.0), &mut f),
			FillRule::EvenOdd => self.run(
				y0,
				y1,
				|s| {
					let t = s.abs() * 0.5;
					let t = (t - t.floor()) * 2.0;
					if t > 1.0 { 2.0 - t } else { t }
				},
				&mut f,
			),
		}
	}
	#[inline(always)]
	fn run(&mut self, y0: usize, y1: usize, rule: impl Fn(f32) -> f32 + Copy, f: &mut impl FnMut(usize, usize, usize, Span)) {
		const NONE: f32 = 1.0 / 2048.0;
		for y in y0..y1.min(self.h) {
			let hit = &mut self.hit[y * self.words..(y + 1) * self.words];
			if hit.iter().all(|h| *h == 0) {
				continue;
			}
			let row = &mut self.acc[y * self.stride..(y + 1) * self.stride];
			let mut sum = 0.0f32;
			let mut at = 0;
			for (wi, word) in hit.iter_mut().enumerate() {
				let mut bits = std::mem::take(word);
				while bits != 0 {
					let b = wi * 64 + bits.trailing_zeros() as usize;
					bits &= bits - 1;
					let x = b * BLOCK;
					if x > at {
						let c = rule(sum);
						if c > NONE && at < self.w {
							f(y, at, x.min(self.w) - at, Span::Same(if c > 1.0 - NONE { 1.0 } else { c }));
						}
					}
					let cells: &mut [f32; BLOCK] = (&mut row[x..x + BLOCK]).try_into().unwrap();
					let mut cov = [0f32; BLOCK];
					for i in 0..BLOCK {
						sum += cells[i];
						cov[i] = sum;
					}
					*cells = [0.0; BLOCK];
					for c in &mut cov {
						*c = rule(*c);
					}
					if x < self.w {
						f(y, x, BLOCK.min(self.w - x), Span::Each(&cov));
					}
					at = x + BLOCK;
				}
			}
			// a shape that goes on past the right border
			let c = rule(sum);
			if at < self.w && c > NONE {
				f(y, at, self.w - at, Span::Same(if c > 1.0 - NONE { 1.0 } else { c }));
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use r3d_core::glam::Vec2;
	fn picture(w: usize, h: usize, polys: &[Vec<Vec2>], rule: FillRule) -> Vec<f32> {
		let mut c = Cover::new(w, h);
		for p in polys {
			for i in 0..p.len() {
				let (a, b) = (p[i], p[(i + 1) % p.len()]);
				c.edge(a.x, a.y, b.x, b.y);
			}
		}
		let mut out = vec![0.0; w * h];
		c.sweep(0, h, rule, |y, x, n, s| {
			for i in 0..n {
				out[y * w + x + i] = match &s {
					Span::Each(c) => c[i],
					Span::Same(v) => *v,
				}
			}
		});
		out
	}
	#[test]
	fn exact_areas() {
		// a rectangle on fractions of pixels
		let r = |x0: f32, y0: f32, x1: f32, y1: f32| vec![Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)];
		let p = picture(40, 9, &[r(2.25, 1.5, 33.5, 7.25)], FillRule::NonZero);
		assert!((p.iter().sum::<f32>() - 31.25 * 5.75).abs() < 1e-3);
		assert!((p[40 + 2] - 0.75 * 0.5).abs() < 1e-6 && (p[7 * 40 + 33] - 0.5 * 0.25).abs() < 1e-6 && (p[4 * 40 + 20] - 1.0).abs() < 1e-6);
		// a hole by either rule
		for rule in [FillRule::NonZero, FillRule::EvenOdd] {
			let mut hole = r(10.5, 3.0, 20.5, 6.0);
			hole.reverse();
			let p = picture(40, 9, &[r(2.25, 1.5, 33.5, 7.25), hole], rule);
			assert!((p.iter().sum::<f32>() - (31.25 * 5.75 - 30.0)).abs() < 1e-3);
		}
		// overlap: one fills it, the other cuts it out
		let two = [r(2.0, 2.0, 12.0, 6.0), r(8.0, 2.0, 18.0, 6.0)];
		assert!((picture(40, 9, &two, FillRule::NonZero).iter().sum::<f32>() - 64.0).abs() < 1e-3);
		assert!((picture(40, 9, &two, FillRule::EvenOdd).iter().sum::<f32>() - 48.0).abs() < 1e-3);
	}
	#[test]
	fn slanted_and_clipped() {
		// triangles of any place and size, clipped by the picture, against the area of the clipped polygon
		let mut seed = 1u32;
		let mut rnd = |a: f32, b: f32| {
			seed = seed.wrapping_add(1);
			a + (b - a) * crate::geo::rand(seed, 7)
		};
		for _ in 0..400 {
			let t: Vec<Vec2> = (0..3).map(|_| Vec2::new(rnd(-30.0, 90.0), rnd(-20.0, 50.0))).collect();
			let p = picture(60, 30, std::slice::from_ref(&t), FillRule::NonZero);
			let mut c = t.clone();
			for (n, d) in [(Vec2::X, 0.0), (Vec2::NEG_X, -60.0), (Vec2::Y, 0.0), (Vec2::NEG_Y, -30.0)] {
				let q = std::mem::take(&mut c);
				for i in 0..q.len() {
					let (a, b) = (q[i], q[(i + 1) % q.len()]);
					let (da, db) = (a.dot(n) - d, b.dot(n) - d);
					if da >= 0.0 {
						c.push(a);
					}
					if (da > 0.0) != (db > 0.0) && da != db {
						c.push(a.lerp(b, da / (da - db)));
					}
				}
			}
			let want = if c.is_empty() { 0.0 } else { crate::geo::area(&c).abs() };
			let got: f32 = p.iter().sum();
			assert!((got - want).abs() < 0.02 + want * 1e-3, "{got} {want} {t:?}");
			assert!(p.iter().all(|v| (0.0..=1.0).contains(v)));
		}
	}
}
