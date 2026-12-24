//! RGB to NV12 and back: BT.709 or BT.601, video range, chroma sited to the left as H.264 assumes.
use rayon::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix {
	kr: f32,
	kb: f32,
	full: bool,
}
pub const BT709: Matrix = Matrix { kr: 0.2126, kb: 0.0722, full: false };
pub const BT601: Matrix = Matrix { kr: 0.299, kb: 0.114, full: false };
impl Matrix {
	pub fn full(self, full: bool) -> Matrix {
		Matrix { full, ..self }
	}
	/// How to get colours of 0 to 1.
	pub fn tone(&self) -> Tone {
		let (o, ys, cs) = self.range();
		let kg = 1.0 - self.kr - self.kb;
		let (sy, sc) = (1.0 / ys, 1.0 / cs);
		Tone { black: o, y: sy, r_v: 2.0 * (1.0 - self.kr) * sc, g_u: -2.0 * (1.0 - self.kb) * self.kb / kg * sc, g_v: -2.0 * (1.0 - self.kr) * self.kr / kg * sc, b_u: 2.0 * (1.0 - self.kb) * sc }
	}
	/// offset and size of luma, size of chroma
	fn range(&self) -> (f32, f32, f32) {
		if self.full { (0.0, 255.0, 255.0) } else { (16.0, 219.0, 224.0) }
	}
}

/// red = (Y - black) * y + (V - 128) * r_v, and so on: colours from the bytes of a film.
#[derive(Clone, Copy, Debug)]
pub struct Tone {
	pub black: f32,
	pub y: f32,
	pub r_v: f32,
	pub g_u: f32,
	pub g_v: f32,
	pub b_u: f32,
}
/// A picture as films keep it (NV12): brightness for every pixel, colour for every four.
#[derive(Clone, Debug)]
pub struct Frame {
	pub width: usize,
	pub height: usize,
	/// bytes per row, brightness and colour alike
	pub stride: usize,
	pub matrix: Matrix,
	data: Vec<u8>,
}
impl Frame {
	pub fn new(y: &[u8], uv: &[u8], row: usize, width: usize, height: usize, matrix: Matrix) -> Frame {
		let stride = width.next_multiple_of(2);
		let mut data = Vec::with_capacity(stride * (height + height.div_ceil(2)));
		for (p, n) in [(y, height), (uv, height.div_ceil(2))] {
			p.chunks(row).take(n).for_each(|r| data.extend_from_slice(&r[..stride]));
		}
		Frame { width, height, stride, matrix, data }
	}
	pub fn from_rgb(rgb: &[u8], width: usize, height: usize) -> Frame {
		let d = from_rgb(rgb, width, height, BT709);
		let (w, h) = (width.next_multiple_of(2), height.next_multiple_of(2));
		Frame::new(&d[..w * h], &d[w * h..], w, width, height, BT709)
	}
	pub fn y(&self, row: usize) -> &[u8] {
		&self.data[row * self.stride..][..self.width]
	}
	/// Blue and red side by side, one pair for two pixels.
	pub fn uv(&self, row: usize) -> &[u8] {
		&self.data[(self.height + row) * self.stride..][..self.stride]
	}
	pub fn bytes(&self) -> usize {
		self.data.len()
	}
	pub fn to_rgb(&self) -> Vec<u8> {
		let (y, uv) = self.data.split_at(self.height * self.stride);
		to_rgb(y, uv, self.stride, self.width, self.height, self.matrix)
	}
}

/// `w` and `h` of the picture; the result is for the next even size, edges repeated.
pub fn from_rgb(rgb: &[u8], w: usize, h: usize, m: Matrix) -> Vec<u8> {
	let (ew, eh) = (w.next_multiple_of(2), h.next_multiple_of(2));
	let mut out = vec![0u8; ew * eh * 3 / 2];
	let (y, uv) = out.split_at_mut(ew * eh);
	let (o, ys, cs) = m.range();
	let kg = 1.0 - m.kr - m.kb;
	let (fr, fg, fb) = (m.kr * ys / 255.0, kg * ys / 255.0, m.kb * ys / 255.0);
	y.par_chunks_mut(ew).enumerate().for_each(|(j, row)| {
		let src = &rgb[j.min(h - 1) * w * 3..][..w * 3];
		for (d, p) in row.iter_mut().zip(src.as_chunks::<3>().0) {
			*d = (o + p[0] as f32 * fr + p[1] as f32 * fg + p[2] as f32 * fb + 0.5) as u8;
		}
		if ew > w {
			row[w] = row[w - 1];
		}
	});
	let (cb, cr) = (cs / 255.0 / (2.0 * (1.0 - m.kb)), cs / 255.0 / (2.0 * (1.0 - m.kr)));
	uv.par_chunks_mut(ew).enumerate().for_each(|(j, row)| {
		let a = &rgb[(j * 2).min(h - 1) * w * 3..][..w * 3];
		let b = &rgb[(j * 2 + 1).min(h - 1) * w * 3..][..w * 3];
		let sum = |x: usize, k: usize| a[x * 3 + k] as f32 + b[x * 3 + k] as f32;
		for (i, d) in row.as_chunks_mut::<2>().0.iter_mut().enumerate() {
			let x = (i * 2).min(w - 1);
			let (l, r) = (x.saturating_sub(1), (x + 1).min(w - 1));
			let c = [0, 1, 2].map(|k| (sum(l, k) + 2.0 * sum(x, k) + sum(r, k)) * 0.125);
			let g = m.kr * c[0] + kg * c[1] + m.kb * c[2];
			d[0] = (128.5 + (c[2] - g) * cb).clamp(0.0, 255.0) as u8;
			d[1] = (128.5 + (c[0] - g) * cr).clamp(0.0, 255.0) as u8;
		}
	});
	out
}
/// `y` and `uv` planes with their row length in bytes.
pub fn to_rgb(y: &[u8], uv: &[u8], stride: usize, w: usize, h: usize, m: Matrix) -> Vec<u8> {
	let (o, ys, cs) = m.range();
	let kg = 1.0 - m.kr - m.kb;
	let (sy, sc) = (255.0 / ys, 255.0 / cs);
	let (r_v, b_u) = (2.0 * (1.0 - m.kr) * sc, 2.0 * (1.0 - m.kb) * sc);
	let (g_u, g_v) = (-2.0 * (1.0 - m.kb) * m.kb / kg * sc, -2.0 * (1.0 - m.kr) * m.kr / kg * sc);
	let mut out = vec![0u8; w * h * 3];
	let ch = h.div_ceil(2);
	let cw = w.div_ceil(2);
	out.par_chunks_mut(w * 3).enumerate().for_each(|(j, row)| {
		let ly = &y[j * stride..][..w];
		// rows of chroma lie between two rows of luma
		let c0 = j / 2;
		let c1 = if j % 2 == 0 { c0.saturating_sub(1) } else { (c0 + 1).min(ch - 1) };
		let (a, b) = (&uv[c0 * stride..][..cw * 2], &uv[c1 * stride..][..cw * 2]);
		let c = |i: usize, k: usize| a[i * 2 + k] as f32 * 0.75 + b[i * 2 + k] as f32 * 0.25 - 128.0;
		for (x, d) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
			let i = x / 2;
			let (mut u, mut v) = (c(i, 0), c(i, 1));
			if x % 2 == 1 {
				let n = (i + 1).min(cw - 1);
				u = (u + c(n, 0)) * 0.5;
				v = (v + c(n, 1)) * 0.5;
			}
			let l = (ly[x] as f32 - o) * sy;
			d[0] = (l + v * r_v + 0.5).clamp(0.0, 255.0) as u8;
			d[1] = (l + u * g_u + v * g_v + 0.5).clamp(0.0, 255.0) as u8;
			d[2] = (l + u * b_u + 0.5).clamp(0.0, 255.0) as u8;
		}
	});
	out
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn there_and_back() {
		let (w, h) = (65, 33);
		let rgb: Vec<u8> = (0..w * h).flat_map(|i| { let (x, y) = (i % w, i / w); [(x * 3) as u8, (y * 7) as u8, (200 - x) as u8] }).collect();
		for m in [BT709, BT601, BT709.full(true)] {
			let n = from_rgb(&rgb, w, h, m);
			assert_eq!(n.len(), 66 * 34 * 3 / 2);
			let b = to_rgb(&n[..66 * 34], &n[66 * 34..], 66, w, h, m);
			let worst = rgb.iter().zip(&b).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
			assert!(worst <= 6, "{worst}");
		}
	}
	#[test]
	fn known_colours() {
		// BT.709 video range: white 235, black 16, red (63, 102, 240)
		let n = from_rgb(&[255, 255, 255, 255, 255, 255, 0, 0, 0, 0, 0, 0], 4, 1, BT709);
		assert_eq!((n[0], n[3]), (235, 16));
		let n = from_rgb(&[255, 0, 0].repeat(4), 2, 2, BT709);
		assert_eq!((n[0], n[4], n[5]), (63, 102, 240));
	}
}
