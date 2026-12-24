//! Pictures as the sequencer mixes them, and how they get into the frame: turned, scaled, cut, filtered row by row.
use r3d_core::StripFilter;
use r3d_core::glam::{DAffine2, DVec2, Vec4, Vec4Swizzles};
use r3d_video::{Frame, Tone};
use rayon::prelude::*;
use std::sync::Arc;

/// A picture as it is shown on a screen, rows from top to bottom.
#[derive(Clone, Debug)]
pub struct Picture {
	pub width: usize,
	pub height: usize,
	pub px: Pixels,
}
#[derive(Clone, Debug)]
pub enum Pixels {
	/// red, green, blue and alpha in 8 bits; colours are not multiplied by alpha
	Bytes(Arc<Vec<u8>>),
	/// colours multiplied by alpha, brighter than 1 where the source was
	Floats(Arc<Vec<Vec4>>),
	/// as films keep it
	Film(Arc<Frame>),
}
impl Picture {
	pub fn bytes(width: usize, height: usize, rgba: Vec<u8>) -> Picture {
		assert_eq!(rgba.len(), width * height * 4);
		Picture { width, height, px: Pixels::Bytes(Arc::new(rgba)) }
	}
	/// A picture without transparency.
	pub fn rgb(width: usize, height: usize, rgb: &[u8]) -> Picture {
		Picture::bytes(width, height, rgb.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect())
	}
	pub fn floats(width: usize, height: usize, px: Vec<Vec4>) -> Picture {
		assert_eq!(px.len(), width * height);
		Picture { width, height, px: Pixels::Floats(Arc::new(px)) }
	}
	pub fn film(f: Arc<Frame>) -> Picture {
		Picture { width: f.width, height: f.height, px: Pixels::Film(f) }
	}
	/// Straight colours with alpha, 8 bits.
	pub fn rgba8(&self) -> Arc<Vec<u8>> {
		match &self.px {
			Pixels::Bytes(b) => b.clone(),
			Pixels::Film(f) => Arc::new(f.to_rgb().as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect()),
			Pixels::Floats(v) => {
				let mut out = vec![0u8; v.len() * 4];
				out.par_chunks_mut(1 << 14).zip(v.par_chunks(1 << 12)).for_each(|(o, v)| o.as_chunks_mut::<4>().0.iter_mut().zip(v).for_each(|(o, c)| *o = byte4(*c)));
				Arc::new(out)
			}
		}
	}
	/// Without alpha, over black.
	pub fn rgb8(&self) -> Vec<u8> {
		match &self.px {
			Pixels::Bytes(b) => {
				let mut out = vec![0u8; self.width * self.height * 3];
				out.par_chunks_mut(self.width * 3).zip(b.par_chunks(self.width * 4)).for_each(|(o, r)| {
					for (o, c) in o.as_chunks_mut::<3>().0.iter_mut().zip(r.as_chunks::<4>().0) {
						*o = if c[3] == 255 { [c[0], c[1], c[2]] } else { [0, 1, 2].map(|k| ((c[k] as u32 * c[3] as u32 + 127) / 255) as u8) };
					}
				});
				out
			}
			Pixels::Film(f) => f.to_rgb(),
			Pixels::Floats(v) => v.par_iter().flat_map_iter(|c| [c.x, c.y, c.z].map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)).collect(),
		}
	}
	/// Colours multiplied by alpha.
	pub fn vec4(&self) -> Vec<Vec4> {
		let mut out = vec![Vec4::ZERO; self.width * self.height];
		out.par_chunks_mut(self.width.max(1)).enumerate().for_each(|(y, r)| self.row(y, 0, r));
		out
	}
	/// Nothing shines through.
	pub fn opaque(&self) -> bool {
		match &self.px {
			Pixels::Film(_) => true,
			Pixels::Bytes(b) => b.par_chunks(1 << 16).all(|c| c.as_chunks::<4>().0.iter().all(|p| p[3] == 255)),
			Pixels::Floats(b) => b.par_chunks(1 << 14).all(|c| c.iter().all(|p| p.w >= 1.0)),
		}
	}
	pub fn size_in_bytes(&self) -> usize {
		match &self.px {
			Pixels::Bytes(b) => b.len(),
			Pixels::Floats(b) => b.len() * 16,
			Pixels::Film(f) => f.bytes(),
		}
	}
	/// Pixels of row `y` from column `x` on, colours multiplied by alpha.
	pub fn row(&self, y: usize, x: usize, out: &mut [Vec4]) {
		let n = out.len();
		match &self.px {
			Pixels::Floats(v) => out.copy_from_slice(&v[y * self.width + x..][..n]),
			Pixels::Bytes(b) => {
				const K: f32 = 1.0 / 255.0;
				for (o, c) in out.iter_mut().zip(b[(y * self.width + x) * 4..][..n * 4].as_chunks::<4>().0) {
					let v = Vec4::new(c[0] as f32, c[1] as f32, c[2] as f32, 255.0) * K;
					*o = if c[3] == 255 { v } else { v * (c[3] as f32 * K) };
				}
			}
			Pixels::Film(f) => film_row(f, y, x, out),
		}
	}
	/// Averages of `n` by `n` pixels.
	pub fn reduced(&self, n: usize) -> Picture {
		if n <= 1 {
			return self.clone();
		}
		let (w, h) = (self.width.div_ceil(n), self.height.div_ceil(n));
		let mut px = vec![Vec4::ZERO; w * h];
		px.par_chunks_mut(w).enumerate().for_each_init(|| vec![Vec4::ZERO; self.width], |t, (y, r)| {
			let rows = y * n..((y + 1) * n).min(self.height);
			let k = 1.0 / rows.len() as f32;
			for j in rows {
				self.row(j, 0, t);
				r.iter_mut().zip(t.chunks(n)).for_each(|(o, c)| *o += c.iter().sum::<Vec4>() * (k / c.len() as f32));
			}
		});
		match &self.px {
			Pixels::Floats(_) => Picture::floats(w, h, px),
			_ => Picture::bytes(w, h, Arc::unwrap_or_clone(Picture::floats(w, h, px).rgba8())),
		}
	}
}
pub fn byte4(c: Vec4) -> [u8; 4] {
	let v = if c.w >= 1.0 { c } else if c.w > 1e-6 { (c.xyz() / c.w).extend(c.w) } else { Vec4::ZERO };
	let v = v.clamp(Vec4::ZERO, Vec4::ONE) * 255.0 + 0.5;
	[v.x as u8, v.y as u8, v.z as u8, v.w as u8]
}
fn film_row(f: &Frame, y: usize, x: usize, out: &mut [Vec4]) {
	let t: Tone = f.matrix.tone();
	let ch = f.height.div_ceil(2);
	let cw = f.width.div_ceil(2);
	let l = &f.y(y)[x..x + out.len()];
	// rows of colour lie between two rows of brightness
	let c0 = y / 2;
	let c1 = if y.is_multiple_of(2) { c0.saturating_sub(1) } else { (c0 + 1).min(ch - 1) };
	let (a, b) = (&f.uv(c0)[..cw * 2], &f.uv(c1)[..cw * 2]);
	let c = |i: usize| {
		let g = |k: usize| a[i * 2 + k] as f32 * 0.75 + b[i * 2 + k] as f32 * 0.25 - 128.0;
		(g(0), g(1))
	};
	let mut put = |j: usize, u: f32, v: f32| {
		let l = (l[j] as f32 - t.black) * t.y;
		out[j] = Vec4::new(l + v * t.r_v, l + u * t.g_u + v * t.g_v, l + u * t.b_u, 1.0).clamp(Vec4::ZERO, Vec4::ONE);
	};
	let n = l.len();
	let mut j = 0;
	if n > 0 && x % 2 == 1 {
		let (p, q) = (c(x / 2), c((x / 2 + 1).min(cw - 1)));
		put(0, (p.0 + q.0) * 0.5, (p.1 + q.1) * 0.5);
		j = 1;
	}
	if j >= n {
		return;
	}
	let mut p = c((x + j) / 2);
	while j < n {
		put(j, p.0, p.1);
		let q = c(((x + j) / 2 + 1).min(cw - 1));
		if j + 1 < n {
			put(j + 1, (p.0 + q.0) * 0.5, (p.1 + q.1) * 0.5);
		}
		p = q;
		j += 2;
	}
}

/// Which source pixels make a pixel of the frame, along one axis.
struct Axis {
	/// first pixel of the frame, and one past the last
	range: (usize, usize),
	first: Vec<u32>,
	/// weights, `n` for each pixel
	n: usize,
	w: Vec<f32>,
	/// share of the pixel that the picture covers
	cover: Vec<f32>,
}
fn cubic(x: f64) -> f64 {
	// Keys 1981 with a = -1/2
	let x = x.abs();
	if x < 1.0 {
		(1.5 * x - 2.5) * x * x + 1.0
	} else if x < 2.0 {
		((-0.5 * x + 2.5) * x - 4.0) * x + 2.0
	} else {
		0.0
	}
}
impl Axis {
	/// Pixel `i` of `size` takes its colour from `i' * scale + shift` in the source, of which `lo..hi` is there.
	fn new(size: usize, scale: f64, shift: f64, lo: f64, hi: f64, filter: StripFilter) -> Axis {
		// ends in the frame
		let (a, b) = ((lo - shift) / scale, (hi - shift) / scale);
		let (a, b) = (a.min(b), a.max(b));
		let snap = |v: f64| if (v - v.round()).abs() < 1e-3 { v.round() } else { v };
		let (a, b) = (snap(a), snap(b));
		let from = a.floor().clamp(0.0, size as f64) as usize;
		let to = b.ceil().clamp(from as f64, size as f64) as usize;
		let k = scale.abs();
		let (reach, f): (f64, &dyn Fn(f64) -> f64) = match filter {
			StripFilter::Nearest => (0.0, &|_| 1.0),
			StripFilter::Cubic => (2.0 * k.max(1.0), &cubic),
			_ => (k.max(1.0), &|x: f64| (1.0 - x.abs()).max(0.0)),
		};
		let n = if reach == 0.0 { 1 } else { (reach * 2.0).ceil() as usize + 1 };
		let (first_px, last_px) = (lo.floor() as i64, (hi.ceil() as i64 - 1).max(lo.floor() as i64));
		let n = n.min((last_px - first_px + 1) as usize);
		let mut o = Axis { range: (from, to), first: Vec::with_capacity(to - from), n, w: Vec::with_capacity((to - from) * n), cover: Vec::with_capacity(to - from) };
		for i in from..to {
			o.cover.push(((i as f64 + 1.0).min(b) - (i as f64).max(a)).clamp(0.0, 1.0) as f32);
			// the middle of what is covered: a border pixel must not look past the end
			let c = (i as f64 + 0.5) * scale + shift;
			if reach == 0.0 {
				o.first.push((c.floor() as i64).clamp(first_px, last_px) as u32);
				o.w.push(1.0);
				continue;
			}
			let begin = ((c - reach).floor() as i64).clamp(first_px, (last_px + 1 - n as i64).max(first_px));
			let mut w = vec![0.0f64; n];
			for j in (c - reach).floor() as i64..=(c + reach).floor() as i64 {
				// pixels beyond the border repeat it
				let at = j.clamp(first_px, last_px) - begin;
				w[at.clamp(0, n as i64 - 1) as usize] += f((j as f64 + 0.5 - c) / (reach / if matches!(filter, StripFilter::Cubic) { 2.0 } else { 1.0 }));
			}
			let s: f64 = w.iter().sum();
			o.first.push(begin as u32);
			o.w.extend(w.iter().map(|v| (v / s) as f32));
		}
		o
	}
}

enum Way {
	/// pixel for pixel, moved by whole pixels
	Same { dx: i64, dy: i64 },
	Straight { x: Axis, y: Axis },
	Turned { px: Vec<Vec4>, w: usize, h: usize, inv: DAffine2, cubic: bool, nearest: bool },
}
/// A picture in its place in the frame.
pub struct Placed {
	pic: Picture,
	way: Way,
	/// visible part of the source: left, top, right, bottom
	part: [f64; 4],
	/// rows and columns of the frame it touches
	rows: (usize, usize),
	cols: (usize, usize),
	/// frame to source
	pub inv: DAffine2,
	/// nothing below can be seen
	pub covers: bool,
}
/// What a thread keeps between rows.
#[derive(Default)]
pub struct Rows {
	list: Vec<(usize, usize, Vec<Vec4>)>,
	next: usize,
	sum: Vec<Vec4>,
}
impl Placed {
	/// `m` takes pixels of the source to pixels of a frame of `w` by `h`, corners at whole numbers.
	pub fn new(pic: Picture, m: DAffine2, part: [f64; 4], filter: StripFilter, opaque: bool, w: usize, h: usize) -> Placed {
		let part = [part[0].max(0.0), part[1].max(0.0), part[2].min(pic.width as f64), part[3].min(pic.height as f64)];
		let empty = part[2] - part[0] < 1e-6 || part[3] - part[1] < 1e-6 || m.matrix2.determinant().abs() < 1e-9;
		if empty {
			return Placed { pic, way: Way::Same { dx: 0, dy: 0 }, part, rows: (0, 0), cols: (0, 0), inv: DAffine2::IDENTITY, covers: false };
		}
		let inv = m.inverse();
		let a = m.matrix2;
		let straight = a.x_axis.y.abs() < 1e-9 && a.y_axis.x.abs() < 1e-9;
		let near = |v: f64| (v - v.round()).abs() < 1e-3;
		let whole = part.iter().all(|v| near(*v));
		if straight && whole && (a.x_axis.x - 1.0).abs() < 1e-6 && (a.y_axis.y - 1.0).abs() < 1e-6 && near(m.translation.x) && near(m.translation.y) {
			let (dx, dy) = (m.translation.x.round() as i64, m.translation.y.round() as i64);
			let c = |v: f64, d: i64, n: usize| (v.round() as i64 + d).clamp(0, n as i64) as usize;
			let (cols, rows) = ((c(part[0], dx, w), c(part[2], dx, w)), (c(part[1], dy, h), c(part[3], dy, h)));
			let covers = opaque && cols == (0, w) && rows == (0, h);
			return Placed { pic, way: Way::Same { dx, dy }, part, rows, cols, inv, covers };
		}
		if straight {
			let x = Axis::new(w, inv.matrix2.x_axis.x, inv.translation.x, part[0], part[2], filter);
			let y = Axis::new(h, inv.matrix2.y_axis.y, inv.translation.y, part[1], part[3], filter);
			let full = |a: &Axis, n: usize| a.range == (0, n) && a.cover.first() >= Some(&1.0) && a.cover.last() >= Some(&1.0);
			let covers = opaque && full(&x, w) && full(&y, h);
			return Placed { rows: y.range, cols: x.range, pic, way: Way::Straight { x, y }, part, inv, covers };
		}
		// shrink first: a turned picture is looked up point by point
		let k = (inv.matrix2.x_axis.length().min(inv.matrix2.y_axis.length())).floor().max(1.0) as usize;
		let small = pic.reduced(k);
		let q = DAffine2::from_scale(DVec2::splat(1.0 / k as f64)) * inv;
		let corners = [(part[0], part[1]), (part[2], part[1]), (part[0], part[3]), (part[2], part[3])].map(|(x, y)| m.transform_point2(DVec2::new(x, y)));
		let span = |f: &dyn Fn(&DVec2) -> f64, n: usize| {
			let (a, b) = corners.iter().map(f).fold((f64::MAX, f64::MIN), |a, v| (a.0.min(v), a.1.max(v)));
			((a.floor() - 1.0).clamp(0.0, n as f64) as usize, (b.ceil() + 1.0).clamp(0.0, n as f64) as usize)
		};
		let (cols, rows) = (span(&|c| c.x, w), span(&|c| c.y, h));
		let part_in = |x: f64, y: f64| { let p = inv.transform_point2(DVec2::new(x, y)); p.x >= part[0] + 1.0 && p.x <= part[2] - 1.0 && p.y >= part[1] + 1.0 && p.y <= part[3] - 1.0 };
		let covers = opaque && [(0.0, 0.0), (w as f64, 0.0), (0.0, h as f64), (w as f64, h as f64)].iter().all(|c| part_in(c.0, c.1));
		Placed { way: Way::Turned { px: small.vec4(), w: small.width, h: small.height, inv: q, cubic: filter == StripFilter::Cubic, nearest: filter == StripFilter::Nearest }, pic, part, rows, cols, inv, covers }
	}
	/// Is it the frame itself, pixel for pixel?
	pub fn plain(&self) -> Option<&Picture> {
		(self.covers && matches!(self.way, Way::Same { dx: 0, dy: 0 }) && self.pic.width == self.cols.1 && self.pic.height == self.rows.1).then_some(&self.pic)
	}
	pub fn rows(&self) -> (usize, usize) {
		self.rows
	}
	/// Row `y` of the frame, clear where the picture is not. Gives the columns that were written.
	pub fn row(&self, y: usize, out: &mut [Vec4], keep: &mut Rows) -> (usize, usize) {
		out.fill(Vec4::ZERO);
		let (a, b) = self.cols;
		if y < self.rows.0 || y >= self.rows.1 || a >= b {
			return (0, 0);
		}
		match &self.way {
			Way::Same { dx, dy } => self.pic.row((y as i64 - dy) as usize, (a as i64 - dx) as usize, &mut out[a..b]),
			Way::Straight { x: ax, y: ay } => {
				let i = y - ay.range.0;
				// columns of the source that are needed
				let lo = ax.first.iter().min().copied().unwrap_or(0) as usize;
				let hi = ax.first.iter().max().copied().unwrap_or(0) as usize + ax.n;
				let me = self as *const Placed as usize;
				let mut sum = std::mem::take(&mut keep.sum);
				sum.clear();
				let first = ay.first[i] as usize;
				let ws = &ay.w[i * ay.n..(i + 1) * ay.n];
				let room = (ay.n + 1).max(4);
				for (k, w) in ws.iter().enumerate().filter(|w| *w.1 != 0.0) {
					let r = keep.get(me, first + k, room, |t| {
						t.resize(hi - lo, Vec4::ZERO);
						self.pic.row(first + k, lo, t);
					});
					if sum.is_empty() {
						sum.extend(r.iter().map(|c| *c * *w));
					} else {
						sum.iter_mut().zip(r).for_each(|(s, c)| *s += *c * *w);
					}
				}
				let cover = ay.cover[i];
				let cols = out[a..b].iter_mut().zip(&ax.first).zip(&ax.cover);
				if ax.n == 1 {
					cols.for_each(|((o, f), c)| *o = sum[*f as usize - lo] * (*c * cover));
				} else {
					for (((o, f), c), w) in cols.zip(ax.w.chunks_exact(ax.n)) {
						let s = &sum[*f as usize - lo..][..ax.n];
						let mut v = Vec4::ZERO;
						for (s, w) in s.iter().zip(w) {
							v += *s * *w;
						}
						*o = v * (*c * cover);
					}
				}
				keep.sum = sum;
			}
			Way::Turned { px, w, h, inv, cubic: smooth, nearest } => {
				let step = inv.matrix2.x_axis;
				let mut p = inv.transform_point2(DVec2::new(a as f64 + 0.5, y as f64 + 0.5));
				let real = self.inv.matrix2.x_axis;
				let mut q = self.inv.transform_point2(DVec2::new(a as f64 + 0.5, y as f64 + 0.5));
				// pixels of the frame per pixel of the source, for soft edges
				let (ex, ey) = (1.0 / (self.inv.matrix2.row(0).length()).max(1e-9), 1.0 / (self.inv.matrix2.row(1).length()).max(1e-9));
				let g = |x: i64, y: i64| px[y.clamp(0, *h as i64 - 1) as usize * w + x.clamp(0, *w as i64 - 1) as usize];
				for o in &mut out[a..b] {
					let edge = |v: f64| (v + 0.5).clamp(0.0, 1.0);
					let c = edge((q.x - self.part[0]) * ex) * edge((self.part[2] - q.x) * ex) * edge((q.y - self.part[1]) * ey) * edge((self.part[3] - q.y) * ey);
					if c > 0.0 {
						*o = if *nearest {
							g(p.x.floor() as i64, p.y.floor() as i64)
						} else {
							let (fx, fy) = ((p.x - 0.5).floor(), (p.y - 0.5).floor());
							let (tx, ty) = (p.x - 0.5 - fx, p.y - 0.5 - fy);
							let (ix, iy) = (fx as i64, fy as i64);
							if *smooth {
								let mut s = Vec4::ZERO;
								for j in -1..=2 {
									let wy = cubic(j as f64 - ty);
									for i in -1..=2 {
										s += g(ix + i, iy + j) * (cubic(i as f64 - tx) * wy) as f32;
									}
								}
								s.max(Vec4::ZERO)
							} else {
								let (tx, ty) = (tx as f32, ty as f32);
								g(ix, iy).lerp(g(ix + 1, iy), tx).lerp(g(ix, iy + 1).lerp(g(ix + 1, iy + 1), tx), ty)
							}
						} * c as f32;
					}
					p += step;
					q += real;
				}
			}
		}
		(a, b)
	}
}
impl Rows {
	fn get(&mut self, who: usize, y: usize, room: usize, make: impl FnOnce(&mut Vec<Vec4>)) -> &[Vec4] {
		if let Some(i) = self.list.iter().position(|r| (r.0, r.1) == (who, y)) {
			return &self.list[i].2;
		}
		let room = room.max(self.list.len());
		let i = if self.list.len() < room {
			self.list.push((0, 0, Vec::new()));
			self.list.len() - 1
		} else {
			self.next = (self.next + 1) % self.list.len();
			self.next
		};
		let r = &mut self.list[i];
		(r.0, r.1) = (who, y);
		make(&mut r.2);
		&self.list[i].2
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	fn checker(w: usize, h: usize) -> Picture {
		Picture::bytes(w, h, (0..w * h).flat_map(|i| [(i % w * 7) as u8, (i / w * 5) as u8, 90, 255]).collect())
	}
	fn all(p: &Placed, w: usize, h: usize) -> Vec<Vec4> {
		let mut o = vec![Vec4::ZERO; w * h];
		let mut k = Rows::default();
		o.chunks_mut(w).enumerate().for_each(|(y, r)| {
			p.row(y, r, &mut k);
		});
		o
	}
	#[test]
	fn film_rows_are_those_of_the_converter() {
		let (w, h) = (37, 21);
		let rgb: Vec<u8> = (0..w * h).flat_map(|i| [(i % w * 6) as u8, (i / w * 11) as u8, ((i * 3) % 200) as u8]).collect();
		let f = Arc::new(Frame::from_rgb(&rgb, w, h));
		let want = f.to_rgb();
		let p = Picture::film(f);
		assert_eq!(p.rgb8(), want);
		let v = p.vec4();
		for (a, b) in v.iter().zip(want.as_chunks::<3>().0) {
			let c = byte4(*a);
			assert!((0..3).all(|k| c[k].abs_diff(b[k]) <= 1), "{c:?} {b:?}");
		}
		// from any column on
		for x in 0..6 {
			let mut r = vec![Vec4::ZERO; w - x];
			p.row(4, x, &mut r);
			assert_eq!(r, v[4 * w + x..5 * w]);
		}
	}
	#[test]
	fn moved_by_whole_pixels_nothing_changes() {
		let p = checker(16, 9);
		let v = p.vec4();
		let q = Placed::new(p, DAffine2::from_translation(DVec2::new(3.0, -2.0)), [0.0, 0.0, 16.0, 9.0], StripFilter::Auto, true, 16, 9);
		let o = all(&q, 16, 9);
		assert!(!q.covers);
		assert_eq!(o[3], v[2 * 16]);
		assert_eq!(o[2], Vec4::ZERO);
		assert_eq!(o[8 * 16 + 5], Vec4::ZERO);
	}
	#[test]
	fn halves_are_averages_and_doubles_keep_the_border() {
		let p = checker(16, 8);
		let v = p.vec4();
		let q = Placed::new(p.clone(), DAffine2::from_scale(DVec2::splat(2.0)), [0.0, 0.0, 16.0, 8.0], StripFilter::Nearest, true, 32, 16);
		let o = all(&q, 32, 16);
		assert!(q.covers);
		assert!((0..32 * 16).all(|i| o[i] == v[i / 32 / 2 * 16 + i % 32 / 2]));
		let q = Placed::new(p.clone(), DAffine2::from_scale(DVec2::splat(2.0)), [0.0, 0.0, 16.0, 8.0], StripFilter::Auto, true, 32, 16);
		let o = all(&q, 32, 16);
		assert!(o.iter().all(|c| c.w > 0.9999), "no dark rim");
		assert_eq!(byte4(o[0]), byte4(v[0]));
		// an even picture stays even at any size
		let flat = Picture::bytes(40, 30, [50, 100, 150, 255].repeat(1200));
		for s in [0.1, 0.33, 0.5, 0.77, 1.9] {
			for f in [StripFilter::Auto, StripFilter::Cubic, StripFilter::Nearest] {
				let q = Placed::new(flat.clone(), DAffine2::from_scale(DVec2::splat(s)), [0.0, 0.0, 40.0, 30.0], f, true, 4, 3);
				assert!(all(&q, 4, 3).iter().all(|c| byte4(*c) == [50, 100, 150, 255]), "{s} {f:?}");
			}
		}
	}
	#[test]
	fn turned_by_a_right_angle() {
		let p = checker(9, 9);
		let v = p.vec4();
		let m = DAffine2::from_translation(DVec2::splat(4.5)) * DAffine2::from_angle(std::f64::consts::FRAC_PI_2) * DAffine2::from_translation(DVec2::splat(-4.5));
		// a hair more, so that it is not taken for a straight one
		let q = Placed::new(p, m, [0.0, 0.0, 9.0, 9.0], StripFilter::Auto, true, 9, 9);
		let o = all(&q, 9, 9);
		for y in 1..8 {
			for x in 1..8 {
				assert!((o[y * 9 + x] - v[(8 - x) * 9 + y]).abs().max_element() < 1e-3, "{x} {y}");
			}
		}
	}
	#[test]
	fn crops_and_parts_of_pixels() {
		let p = Picture::bytes(10, 10, [255, 255, 255, 255].repeat(100));
		let q = Placed::new(p, DAffine2::from_translation(DVec2::new(0.25, 0.0)), [2.0, 0.0, 6.0, 10.0], StripFilter::Auto, true, 10, 10);
		let mut o = vec![Vec4::ZERO; 10];
		q.row(5, &mut o, &mut Rows::default());
		let a: Vec<f32> = o.iter().map(|c| (c.w * 100.0).round() / 100.0).collect();
		assert_eq!(a, [0.0, 0.0, 0.75, 1.0, 1.0, 1.0, 0.25, 0.0, 0.0, 0.0]);
	}
}
