//! Pictures as brightness, in smaller and smaller copies, and the places in them that are easy to find again.
use glam::Vec2;
use rayon::prelude::*;

#[derive(Clone, Default)]
pub struct Gray {
	pub w: usize,
	pub h: usize,
	pub v: Vec<f32>,
}
impl Gray {
	pub fn new(w: usize, h: usize, f: impl Fn(usize, usize) -> f32 + Sync) -> Gray {
		let mut v = vec![0.0; w * h];
		v.par_chunks_mut(w.max(1)).enumerate().for_each(|(y, r)| r.iter_mut().enumerate().for_each(|(x, o)| *o = f(x, y)));
		Gray { w, h, v }
	}
	/// The middle of the first pixel is at 0, 0.
	#[inline]
	pub fn at(&self, p: Vec2) -> f32 {
		let x = p.x.clamp(0.0, self.w as f32 - 1.001);
		let y = p.y.clamp(0.0, self.h as f32 - 1.001);
		let (i, j) = (x as usize, y as usize);
		let (u, w) = (x - i as f32, y - j as f32);
		let k = j * self.w + i;
		let (a, b) = (self.v[k] + (self.v[k + 1] - self.v[k]) * u, self.v[k + self.w] + (self.v[k + self.w + 1] - self.v[k + self.w]) * u);
		a + (b - a) * w
	}
	pub fn holds(&self, p: Vec2) -> bool {
		p.x >= 0.0 && p.y >= 0.0 && p.x <= self.w as f32 - 1.0 && p.y <= self.h as f32 - 1.0
	}
	/// Half the size; every new pixel is a soft mean of sixteen.
	fn half(&self) -> Gray {
		let (w, h) = ((self.w / 2).max(2), (self.h / 2).max(2));
		let px = |x: i64, y: i64| self.v[y.clamp(0, self.h as i64 - 1) as usize * self.w + x.clamp(0, self.w as i64 - 1) as usize];
		let k = [0.125f32, 0.375, 0.375, 0.125];
		Gray::new(w, h, |x, y| {
			let (x, y) = (x as i64 * 2 - 1, y as i64 * 2 - 1);
			(0..4).map(|j| k[j as usize] * (0..4).map(|i| k[i as usize] * px(x + i, y + j)).sum::<f32>()).sum()
		})
	}
}
/// A picture and its halves. Level `l` has its pixel `p` where the first has `(p + 0.5) * 2^l - 0.5`.
#[derive(Clone, Default)]
pub struct Levels(pub Vec<Gray>);
impl Levels {
	pub fn new(g: Gray, most: usize) -> Levels {
		let mut l = vec![g];
		while l.len() < most && l[l.len() - 1].w.min(l[l.len() - 1].h) > 48 {
			l.push(l[l.len() - 1].half());
		}
		Levels(l)
	}
	pub fn size(&self) -> Vec2 {
		Vec2::new(self.0[0].w as f32, self.0[0].h as f32)
	}
}
pub fn down(p: Vec2, level: usize) -> Vec2 {
	(p + 0.5) / (1 << level) as f32 - 0.5
}
pub fn up(p: Vec2, level: usize) -> Vec2 {
	(p + 0.5) * (1 << level) as f32 - 0.5
}

/// How far the whole picture has moved from `a` to `b`, roughly and in full pixels: the shift with which the small copies
/// are most alike. Up to an eighth of the width.
pub fn drift(a: &Levels, b: &Levels) -> Vec2 {
	let Some(l) = (0..a.0.len().min(b.0.len())).find(|l| a.0[*l].w <= 160).or(a.0.len().min(b.0.len()).checked_sub(1)) else { return Vec2::ZERO };
	let (p, q) = (&a.0[l], &b.0[l]);
	let (w, h) = (p.w as i32, p.h as i32);
	let r = (w / 8).max(1);
	let score = |dx: i32, dy: i32| {
		let (x0, x1, y0, y1) = (0.max(-dx), w.min(w - dx), 0.max(-dy), h.min(h - dy));
		let mut s = [0.0f64; 5];
		for y in y0..y1 {
			let u = &p.v[(y * w + x0) as usize..(y * w + x1) as usize];
			let v = &q.v[((y + dy) * w + x0 + dx) as usize..((y + dy) * w + x1 + dx) as usize];
			let mut t = [0.0f32; 5];
			for (u, v) in u.iter().zip(v) {
				t = [t[0] + u, t[1] + v, t[2] + u * u, t[3] + v * v, t[4] + u * v];
			}
			(0..5).for_each(|i| s[i] += t[i] as f64);
		}
		let n = ((x1 - x0) * (y1 - y0)).max(1) as f64;
		let d = ((s[2] - s[0] * s[0] / n) * (s[3] - s[1] * s[1] / n)).max(0.0).sqrt();
		if d < 1e-9 { 0.0 } else { (s[4] - s[0] * s[1] / n) / d }
	};
	let v = (-r..=r).into_par_iter().flat_map_iter(|y| (-r..=r).map(move |x| (x, y))).map(|(x, y)| (score(x, y), x, y)).reduce(|| (-2.0, 0, 0), |a, b| if b.0 > a.0 || (b.0 == a.0 && (b.1, b.2) < (a.1, a.2)) { b } else { a });
	let (s, x, y) = v;
	let mid = |a: f64, c: f64| { let d = a - 2.0 * s + c; if d < 0.0 { ((a - c) / d * 0.5).clamp(-0.5, 0.5) as f32 } else { 0.0 } };
	(Vec2::new(x as f32, y as f32) + Vec2::new(mid(score(x - 1, y), score(x + 1, y)), mid(score(x, y - 1), score(x, y + 1)))) * (1 << l) as f32
}
/// Corners: places whose surroundings change in every direction (Shi and Tomasi, "Good features to track", 1994), the
/// strongest first, none closer to another one than `apart`. `least` is a share of the strongest.
pub fn corners(g: &Gray, margin: usize, apart: f32, least: f32, most: usize, taken: &[Vec2]) -> Vec<(Vec2, f32)> {
	const R: usize = 3;
	let (w, h) = (g.w, g.h);
	let edge = margin.max(R + 2);
	if w <= edge * 2 || h <= edge * 2 {
		return Vec::new();
	}
	// products of the slopes, summed over a window: first along the rows, then down the columns
	let mut s = vec![[0.0f32; 3]; w * h];
	s.par_chunks_mut(w).enumerate().filter(|r| r.0 > 0 && r.0 < h - 1).for_each(|(y, r)| {
		for (x, o) in r.iter_mut().enumerate().take(w - 1).skip(1) {
			let k = y * w + x;
			let (dx, dy) = (g.v[k + 1] - g.v[k - 1], g.v[k + w] - g.v[k - w]);
			*o = [dx * dx, dx * dy, dy * dy];
		}
	});
	let add = |a: [f32; 3], b: [f32; 3]| [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
	let mut t = vec![[0.0f32; 3]; w * h];
	t.par_chunks_mut(w).enumerate().for_each(|(y, r)| (R..w - R).for_each(|x| r[x] = s[y * w + x - R..=y * w + x + R].iter().fold([0.0; 3], |a, b| add(a, *b))));
	let score = Gray::new(w, h, |x, y| {
		if x < edge || y < edge || x >= w - edge || y >= h - edge {
			return 0.0;
		}
		let [a, b, c] = (y - R..=y + R).fold([0.0; 3], |s, y| add(s, t[y * w + x]));
		(a + c) * 0.5 - (((a - c) * 0.5).powi(2) + b * b).sqrt()
	});
	let top = score.v.par_iter().copied().reduce(|| 0.0, f32::max);
	if top <= 1e-9 {
		return Vec::new();
	}
	let mut l: Vec<(f32, usize)> = (edge..h - edge)
		.into_par_iter()
		.flat_map_iter(|y| {
			let score = &score;
			(edge..w - edge).filter_map(move |x| {
				let k = y * w + x;
				let v = score.v[k];
				let peak = v > top * least && [k - w - 1, k - w, k - w + 1, k - 1].iter().all(|n| score.v[*n] < v) && [k + 1, k + w - 1, k + w, k + w + 1].iter().all(|n| score.v[*n] <= v);
				peak.then_some((v, k))
			})
		})
		.collect();
	l.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
	// a grid of cells as large as the distance
	let cell = apart.max(1.0);
	let (cw, ch) = ((w as f32 / cell) as usize + 1, (h as f32 / cell) as usize + 1);
	let mut grid: Vec<Vec<Vec2>> = vec![Vec::new(); cw * ch];
	let place = |p: Vec2| ((p.x / cell) as usize, (p.y / cell) as usize);
	for p in taken.iter().filter(|p| g.holds(**p)) {
		let (i, j) = place(*p);
		grid[j * cw + i].push(*p);
	}
	let mut out = Vec::new();
	for (v, k) in l {
		let p = Vec2::new((k % w) as f32, (k / w) as f32);
		let (i, j) = place(p);
		let near = (j.saturating_sub(1)..=(j + 1).min(ch - 1)).any(|j| (i.saturating_sub(1)..=(i + 1).min(cw - 1)).any(|i| grid[j * cw + i].iter().any(|q| q.distance(p) < apart)));
		if !near {
			// between the pixels: the top of a parabola
			let mid = |a: f32, b: f32, c: f32| { let d = a - 2.0 * b + c; if d < 0.0 { ((a - c) / d * 0.5).clamp(-0.5, 0.5) } else { 0.0 } };
			let q = p + Vec2::new(mid(score.v[k - 1], v, score.v[k + 1]), mid(score.v[k - w], v, score.v[k + w]));
			grid[j * cw + i].push(p);
			out.push((q, v / top));
			if out.len() >= most {
				break;
			}
		}
	}
	out
}
