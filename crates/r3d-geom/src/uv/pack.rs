//! Arrange islands in the unit square without overlap. Shapes are drawn into a bit grid, and for every row all places
//! are tested at once with shifted words.
use glam::Vec2;
use r3d_core::ReflectEnum;
use rayon::prelude::*;
use std::f32::consts::FRAC_PI_2;

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Turn {
	None,
	/// quarter turns
	Cardinal,
	/// lay the island straight, then quarter turns
	#[default]
	Any,
}
#[derive(Clone, Debug)]
pub struct Options {
	pub turn: Turn,
	/// change the size of the islands so that they fill the square
	pub scale: bool,
	/// gap between islands in units of the square
	pub margin: f32,
	/// treat islands as boxes
	pub boxes: bool,
	/// cells along a side, 0 = by the number of islands
	pub cells: usize,
	/// width of the room when its height is 1
	pub wide: f32,
}
impl Default for Options {
	fn default() -> Self {
		Options { turn: Turn::Any, scale: true, margin: 0.003, boxes: false, cells: 0, wide: 1.0 }
	}
}
/// `turn`, then `scale`, then `shift`.
#[derive(Clone, Copy, Debug)]
pub struct Place {
	pub turn: f32,
	pub scale: f32,
	pub shift: Vec2,
}
impl Place {
	pub fn apply(&self, p: Vec2) -> Vec2 {
		Vec2::from_angle(self.turn).rotate(p) * self.scale + self.shift
	}
}

pub fn hull(p: &mut Vec<Vec2>) -> Vec<Vec2> {
	p.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
	p.dedup();
	if p.len() < 3 {
		return p.clone();
	}
	let mut h: Vec<Vec2> = Vec::new();
	let half = |it: &mut dyn Iterator<Item = &Vec2>, h: &mut Vec<Vec2>| {
		let base = h.len();
		for q in it {
			while h.len() >= base + 2 && (h[h.len() - 1] - h[h.len() - 2]).perp_dot(*q - h[h.len() - 2]) <= 0.0 {
				h.pop();
			}
			h.push(*q);
		}
		h.pop();
	};
	half(&mut p.iter(), &mut h);
	half(&mut p.iter().rev(), &mut h);
	h
}
/// Turn that gives the box of least area, and of the two the one that lies along x.
pub fn straight(p: &[Vec2]) -> f32 {
	let h = hull(&mut p.to_vec());
	let mut best = (f32::MAX, 0.0, 0.0);
	for i in 0..h.len() {
		let d = h[(i + 1) % h.len()] - h[i];
		if d.length_squared() == 0.0 {
			continue;
		}
		let d = d.normalize();
		let (lo, hi) = h.iter().map(|q| Vec2::new(q.dot(d), q.dot(d.perp()))).fold((Vec2::MAX, Vec2::MIN), |(a, b), q| (a.min(q), b.max(q)));
		let s = hi - lo;
		let a = d.to_angle();
		// of nearly equal ones the smallest turn
		let small = |a: f32| (a - (a / FRAC_PI_2).round() * FRAC_PI_2).abs();
		if s.x * s.y < best.0 * 0.999 || s.x * s.y < best.0 * 1.001 && small(a) < small(best.1) {
			best = (s.x * s.y, a, 0.0);
		}
	}
	let a = -best.1;
	a - (a / FRAC_PI_2).round() * FRAC_PI_2
}

struct Mask {
	/// runs of cells per row
	rows: Vec<Vec<(u32, u32)>>,
	/// the same, grown by the margin; its origin lies `grow` cells to the lower left
	wide: Vec<Vec<(u32, u32)>>,
	/// rows of `wide`, the longest first: they fail soonest
	order: Vec<u32>,
	w: usize,
	h: usize,
	turn: f32,
	lo: Vec2,
}
fn runs(mut l: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
	l.sort_unstable();
	let mut o: Vec<(u32, u32)> = Vec::new();
	for (a, b) in l {
		match o.last_mut() {
			Some(x) if x.1 >= a => x.1 = x.1.max(b),
			_ => o.push((a, b)),
		}
	}
	o
}
/// The masks of an island for its turns, which are quarters of a circle apart. `k`: cells per unit.
fn draw(tris: &[[Vec2; 3]], turns: &[f32], k: f32, grow: usize, boxes: bool) -> Vec<Mask> {
	let (mut rows, mut w, mut lo) = cells(tris, turns[0], k, boxes);
	let mut out = Vec::new();
	for (i, &turn) in turns.iter().enumerate() {
		if i > 0 {
			// x becomes y, and y counts down along x
			let h = rows.len();
			let across = h.div_ceil(64);
			let mut bits = vec![0u64; across * w];
			for (y, r) in rows.iter().enumerate() {
				let x = h - 1 - y;
				for a in r.iter().flat_map(|r| r.0..r.1) {
					bits[a as usize * across + x / 64] |= 1 << (x % 64);
				}
			}
			rows = bits.chunks_exact(across).map(|b| stretches(b, h)).collect();
			lo = Vec2::new(-(lo.y + h as f32 / k), lo.x);
			w = h;
		}
		out.push(mask(rows.clone(), w, turn, lo, grow));
	}
	out
}
/// Runs of set bits.
fn stretches(b: &[u64], w: usize) -> Vec<(u32, u32)> {
	// from the first set bit to the next one that is not
	let next = |mut x: usize, flip: u64| {
		while x < w {
			let v = (b[x / 64] ^ flip) >> (x % 64);
			if v != 0 {
				return (x + v.trailing_zeros() as usize).min(w);
			}
			x = (x / 64 + 1) * 64;
		}
		w
	};
	let mut out = Vec::new();
	let mut x = next(0, 0);
	while x < w {
		let e = next(x, !0);
		out.push((x as u32, e as u32));
		x = next(e, 0);
	}
	out
}
/// Every cell a triangle touches: runs per row, the width and the lower left corner.
#[allow(clippy::type_complexity)]
fn cells(tris: &[[Vec2; 3]], turn: f32, k: f32, boxes: bool) -> (Vec<Vec<(u32, u32)>>, usize, Vec2) {
	let r = Vec2::from_angle(turn);
	let (lo, hi) = tris.iter().flatten().map(|p| r.rotate(*p)).fold((Vec2::MAX, Vec2::MIN), |(a, b), p| (a.min(p), b.max(p)));
	let size = ((hi - lo) * k).max(Vec2::ZERO);
	let (w, h) = ((size.x.ceil() as usize).max(1), (size.y.ceil() as usize).max(1));
	let mut rows: Vec<Vec<(u32, u32)>> = vec![Vec::new(); h];
	// many small triangles go into a picture of bits first
	let across = w.div_ceil(64);
	let mut bits = if !boxes && tris.len() > 2000 && across * h < 1 << 21 { vec![0u64; across * h] } else { Vec::new() };
	if boxes {
		rows.iter_mut().for_each(|r| r.push((0, w as u32)));
	} else {
		let dots = !bits.is_empty();
		let mut mark = |rows: &mut Vec<Vec<(u32, u32)>>, y: usize, x0: f32, x1: f32| {
			let s = (x0.floor().max(0.0) as u32).min(w as u32 - 1);
			let e = (x1.ceil() as u32).clamp(s + 1, w as u32);
			if dots {
				fill(&mut bits[y * across..(y + 1) * across], s as usize, e as usize);
			} else {
				rows[y].push((s, e));
			}
		};
		for t in tris {
			let p = t.map(|p| (r.rotate(p) - lo) * k);
			let (y0, y1) = (p[0].y.min(p[1].y).min(p[2].y), p[0].y.max(p[1].y).max(p[2].y));
			let first = y0.floor().max(0.0) as usize;
			if (y1.ceil() as usize).clamp(1, h) == first + 1 {
				mark(&mut rows, first, p[0].x.min(p[1].x).min(p[2].x), p[0].x.max(p[1].x).max(p[2].x));
				continue;
			}
			for y in (y0.floor().max(0.0) as usize)..(y1.ceil() as usize).clamp(1, h) {
				let (a, b) = (y as f32, y as f32 + 1.0);
				let (mut x0, mut x1) = (f32::MAX, f32::MIN);
				let mut put = |x: f32| (x0, x1) = (x0.min(x), x1.max(x));
				for i in 0..3 {
					let (p, q) = (p[i], p[(i + 1) % 3]);
					if p.y >= a && p.y <= b {
						put(p.x);
					}
					for l in [a, b] {
						if (p.y < l) != (q.y < l) {
							put(p.x + (q.x - p.x) * (l - p.y) / (q.y - p.y));
						}
					}
				}
				if x0 <= x1 {
					mark(&mut rows, y, x0, x1);
				}
			}
		}
	}
	for (r, b) in rows.iter_mut().zip(bits.chunks_exact(across)) {
		*r = stretches(b, w);
	}
	(rows.into_iter().map(runs).collect(), w, lo)
}
fn mask(rows: Vec<Vec<(u32, u32)>>, w: usize, turn: f32, lo: Vec2, grow: usize) -> Mask {
	let h = rows.len();
	let g = grow as i64;
	let wide: Vec<_> = (0..h as i64 + 2 * g)
		.map(|y| {
			let mut l = Vec::new();
			for d in -g..=g {
				let s = y - g + d;
				if s >= 0 && s < h as i64 {
					// round corners
					let e = ((g * g - d * d) as f64).sqrt().ceil() as u32;
					l.extend(rows[s as usize].iter().map(|&(a, b)| (a + grow as u32 - e, b + grow as u32 + e)));
				}
			}
			runs(l)
		})
		.collect();
	let len = |y: u32| wide[y as usize].iter().map(|r| r.1 - r.0).sum::<u32>();
	let mut order: Vec<u32> = (0..wide.len() as u32).filter(|&y| len(y) > 0).collect();
	order.sort_by_key(|&y| std::cmp::Reverse(len(y)));
	// far apart rows find obstacles sooner than neighbours do
	let n = order.len();
	let step = (n / 7).max(1);
	let order = (0..step).flat_map(|s| (s..n).step_by(step)).map(|i| order[i]).collect();
	Mask { rows, wide, order, w, h, turn, lo }
}

/// Set the bits from a up to b.
fn fill(row: &mut [u64], a: usize, b: usize) {
	for w in a / 64..=(b - 1) / 64 {
		let lo = if w == a / 64 { !0u64 << (a % 64) } else { !0 };
		let hi = if w == (b - 1) / 64 { !0u64 >> (63 - (b - 1) % 64) } else { !0 };
		row[w] |= lo & hi;
	}
}

/// Append to a row what `Grid::rows` says.
fn levels(row: &mut Vec<u64>, words: usize) {
	for k in 0..(words * 64).ilog2() {
		let from = row.len() - words - 1;
		let (w, s) = ((1usize << k) / 64, (1usize << k) % 64);
		for i in 0..=words {
			let at = |j: usize| if j <= words { row[from + j] } else { 0 };
			let v = at(i) | if s == 0 { at(i + w) } else { at(i + w) >> s | at(i + w + 1) << (64 - s) };
			row.push(v);
		}
	}
}

struct Grid {
	words: usize,
	/// taken cells, then in each further part of a row whether one of the 2, 4, 8 ... cells from there on is taken;
	/// every part ends with an empty word. No words: the row is empty
	rows: Vec<Vec<u64>>,
	/// height of the room that holds everything so far
	used: usize,
	wide: f32,
}
impl Grid {
	fn new(side: usize, wide: f32) -> Grid {
		let words = ((side as f32 * wide) as usize).div_ceil(64) + 1;
		Grid { words, rows: vec![Vec::new(); side], used: 0, wide }
	}
	fn across(&self, x: usize) -> usize {
		(x as f32 / self.wide).ceil() as usize
	}
	fn put(&mut self, m: &Mask, x: usize, y: usize, grow: usize) {
		for (i, r) in m.rows.iter().enumerate() {
			let row = &mut self.rows[y + grow + i];
			row.resize(self.words + 1, 0);
			for &(a, b) in r {
				fill(row, a as usize + x + grow, b as usize + x + grow);
			}
			row.truncate(self.words + 1);
			levels(row, self.words);
		}
		self.used = self.used.max(self.across(x + m.w)).max(y + m.h);
	}
	/// Lowest cost place: the square everything needs, then the lowest one.
	fn find(&self, m: &Mask, grow: usize, limit: usize) -> Option<(usize, usize, usize)> {
		let mut best: Option<(usize, usize, usize)> = None;
		let side = self.rows.len();
		let mut blocked = vec![0u64; self.words];
		for y in 0..side.saturating_sub(m.wide.len() - 1) {
			let need = y + m.h;
			if best.is_some_and(|b| need.max(self.used) >= b.0) || need > limit {
				break;
			}
			// columns that would make the square larger than what is known are out from the start
			let most = ((best.map_or(limit, |b| b.0 - 1) as f32 * self.wide) as usize).min(self.words * 64 - 2 * grow - 64);
			if most < m.w {
				break;
			}
			let cols = most - m.w + 1;
			let words = cols.div_ceil(64);
			blocked[..words].fill(0);
			if !cols.is_multiple_of(64) {
				blocked[words - 1] = !0 << (cols % 64);
			}
			let mut open = true;
			'rows: for &r in &m.order {
				let row = &self.rows[y + r as usize];
				if row.is_empty() {
					continue;
				}
				for &(a, b) in &m.wide[r as usize] {
					// whether a cell of a .. b is taken: two overlapping stretches of a power of two tell
					let k = (b - a).ilog2();
					let part = &row[k as usize * (self.words + 1)..][..self.words + 1];
					let far = |by: usize| (&part[(by / 64).min(self.words)..], by % 64);
					let ((p, s), (q, t)) = (far(a as usize), far(b as usize - (1 << k)));
					let mut all = !0u64;
					let get = |p: &[u64], i: usize, s: usize| match (p.get(i), p.get(i + 1)) {
						(Some(a), Some(b)) => a >> s | (b << 1) << (63 - s),
						(Some(a), None) => a >> s,
						_ => 0,
					};
					for (i, b) in blocked[..words].iter_mut().enumerate() {
						*b |= get(p, i, s) | get(q, i, t);
						all &= *b;
					}
					if all == !0 {
						open = false;
						break 'rows;
					}
				}
			}
			if !open {
				continue;
			}
			let x = blocked[..words].iter().enumerate().find(|w| *w.1 != !0).map(|(i, w)| i * 64 + w.trailing_ones() as usize).unwrap();
			let cost = need.max(self.across(x + m.w)).max(self.used);
			if cost <= limit && best.is_none_or(|b| cost < b.0) {
				best = Some((cost, x, y));
				if cost <= self.used {
					break;
				}
			}
		}
		best
	}
}
fn turns(o: &Options, tris: &[[Vec2; 3]]) -> Vec<f32> {
	let p: Vec<Vec2> = tris.iter().flatten().copied().collect();
	match o.turn {
		Turn::None => vec![0.0],
		Turn::Cardinal => vec![0.0, FRAC_PI_2, 2.0 * FRAC_PI_2, 3.0 * FRAC_PI_2],
		Turn::Any => {
			let a = straight(&p);
			vec![a, a + FRAC_PI_2, a + 2.0 * FRAC_PI_2, a + 3.0 * FRAC_PI_2]
		}
	}
}
fn area(t: &[[Vec2; 3]]) -> f32 {
	t.iter().map(|t| ((t[1] - t[0]).perp_dot(t[2] - t[0]) * 0.5).abs()).sum()
}

/// One place for every island.
pub fn pack(list: &[Vec<[Vec2; 3]>], o: &Options) -> Vec<Place> {
	if list.is_empty() {
		return Vec::new();
	}
	if list.len() > 3000 {
		return shelves(list, o);
	}
	let n = if o.cells > 0 { o.cells } else { (512.0 * (list.len() as f32 / 40.0).sqrt().clamp(1.0, 4.0)) as usize };
	let ang: Vec<Vec<f32>> = list.par_iter().map(|t| turns(o, t)).collect();
	let size: Vec<Vec2> = list.iter().zip(&ang).map(|(t, a)| { let r = Vec2::from_angle(a[0]); let (lo, hi) = t.iter().flatten().map(|p| r.rotate(*p)).fold((Vec2::MAX, Vec2::MIN), |(a, b), p| (a.min(p), b.max(p))); hi - lo }).collect();
	let total: f32 = list.iter().zip(&size).map(|(t, s)| if o.boxes { s.x * s.y } else { area(t).max(s.x * s.y * 0.05) }).sum();
	let long = size.iter().map(|s| s.max_element()).fold(0.0, f32::max);
	if total <= 0.0 && long <= 0.0 {
		return vec![Place { turn: 0.0, scale: 1.0, shift: Vec2::splat(0.5) }; list.len()];
	}
	let wide = o.wide.clamp(0.01, 100.0);
	let mut side = (total / 0.75 / wide).sqrt().max(long * 0.8 / wide.max(1.0)).max(1e-12);
		let mut best: Option<(f32, Vec<Place>)> = None;
	let rounds = if o.scale { 3 } else { 1 };
	let fine = n;
	for round in 0..rounds {
		// a coarse picture is enough to learn the size
		let coarse = |r: usize| r == 0 && rounds > 1 && list.len() < 400;
		let n = if coarse(round) { fine / 2 } else { fine };
		if round > 0 && coarse(round - 1) {
			best = None;
		}
		let grow = ((o.margin * n as f32).ceil() as usize).min(n / 4);
		// without scaling the margin is meant for a square of size 1
		let k = if o.scale { n as f32 / side } else { (n as f32 / side.max(1.0)).max(n as f32 * 0.05) };
		let masks: Vec<Vec<Mask>> = list.par_iter().zip(&ang).map(|(t, a)| draw(t, a, k, grow, o.boxes)).collect();
		let cells = |i: usize| masks[i][0].rows.iter().flatten().map(|r| (r.1 - r.0) as usize).sum::<usize>();
		let keys: [Box<dyn Fn(usize) -> usize + Sync>; 3] = [Box::new(|i| masks[i][0].w.max(masks[i][0].h)), Box::new(cells), Box::new(|i| masks[i][0].w + masks[i][0].h)];
		let tries = if list.len() > 400 { 1 } else { 3 };
		let mut orders: Vec<Vec<usize>> = Vec::new();
		for key in &keys[..tries] {
			let mut order: Vec<usize> = (0..list.len()).collect();
			order.sort_by_cached_key(|&i| std::cmp::Reverse(key(i)));
			if !orders.contains(&order) {
				orders.push(order);
			}
		}
		let got: Vec<(usize, Vec<Place>)> = orders
			.par_iter()
			.map(|order| {
				let need: usize = masks.iter().map(|m| m[0].w.max(m[0].h) + 2 * grow).max().unwrap();
				let mut g = Grid::new((n * 2).max((need as f32 * 2.0 / wide.min(1.0)) as usize) + 2 * grow + 64, wide);
				let mut out = vec![Place { turn: 0.0, scale: 1.0, shift: Vec2::ZERO }; list.len()];
				for &i in order {
					let limit = g.rows.len() - 2 * grow - 1;
					let hit = masks[i].par_iter().enumerate().filter_map(|(j, m)| g.find(m, grow, limit).map(|b| (b.0, b.2, b.1, j))).min();
					let (_, y, x, j) = match hit {
						Some(h) => h,
						None => {
							// no room left: a larger grid
							let add = g.rows.len();
							let old = std::mem::replace(&mut g, Grid::new(0, wide));
							g.words = old.words * 2;
							g.used = old.used;
							g.rows = vec![Vec::new(); add * 2];
							for (o, r) in old.rows.iter().zip(&mut g.rows).filter(|x| !x.0.is_empty()) {
								r.extend_from_slice(&o[..old.words]);
								r.resize(g.words + 1, 0);
								levels(r, g.words);
							}
							let limit = g.rows.len() - 2 * grow - 1;
							masks[i].iter().enumerate().filter_map(|(j, m)| g.find(m, grow, limit).map(|b| (b.0, b.2, b.1, j))).min().unwrap_or((0, 0, 0, 0))
						}
					};
					let m = &masks[i][j];
					g.put(m, x, y, grow);
					// half a margin towards the border of the square
					let half = grow as f32 * 0.5;
					out[i] = Place { turn: m.turn, scale: k, shift: Vec2::new(x as f32, y as f32) + half - m.lo * k };
				}
				(g.used, out)
			})
			.collect();
		let (used, places) = got.into_iter().min_by_key(|g| g.0).unwrap();
		let full = used as f32 + grow as f32;
		let f = if o.scale { 1.0 / full } else { 1.0 / k };
		let places: Vec<Place> = places.iter().map(|p| Place { turn: p.turn, scale: p.scale * f, shift: p.shift * f }).collect();
		let gain = places[0].scale;
		if best.as_ref().is_none_or(|b| gain > b.0) {
			best = Some((gain, places));
		}
		let ratio = full / n as f32;
		if n == fine && (ratio - 1.0).abs() < 0.03 {
			break;
		}
		side *= ratio;
	}
	best.unwrap().1
}

/// Rows of boxes, the highest first: for thousands of small pieces.
fn shelves(list: &[Vec<[Vec2; 3]>], o: &Options) -> Vec<Place> {
	let boxes: Vec<(f32, Vec2, Vec2)> = list
		.par_iter()
		.map(|t| {
			let a = if o.turn == Turn::Any { straight(&t.iter().flatten().copied().collect::<Vec<_>>()) } else { 0.0 };
			let of = |a: f32| {
				let r = Vec2::from_angle(a);
				let (lo, hi) = t.iter().flatten().map(|p| r.rotate(*p)).fold((Vec2::MAX, Vec2::MIN), |(a, b), p| (a.min(p), b.max(p)));
				(a, lo, hi - lo)
			};
			let b = of(a);
			if o.turn != Turn::None && b.2.y > b.2.x { of(a + FRAC_PI_2) } else { b }
		})
		.collect();
	let wide = o.wide.clamp(0.01, 100.0);
	let mut order: Vec<usize> = (0..list.len()).collect();
	order.sort_by(|a, b| boxes[*b].2.y.total_cmp(&boxes[*a].2.y));
	// side of the square in island units; the margin grows with it
	let run = |side: f32, out: Option<&mut Vec<Vec2>>| -> f32 {
		let m = o.margin * if o.scale { side } else { 1.0 };
		let (mut x, mut y, mut high) = (0.0f32, 0.0f32, 0.0f32);
		let mut pos = Vec::new();
		for &i in &order {
			let s = boxes[i].2;
			if x > 0.0 && x + s.x + m > side * wide {
				y += high + m;
				(x, high) = (0.0, 0.0);
			}
			if out.is_some() {
				pos.push((i, Vec2::new(x + m * 0.5, y + m * 0.5)));
			}
			x += s.x + m;
			high = high.max(s.y);
		}
		if let Some(o) = out {
			pos.iter().for_each(|(i, p)| o[*i] = *p);
		}
		y + high + m
	};
	let total: f32 = boxes.iter().map(|b| b.2.x * b.2.y).sum();
	let mut lo = (total / wide).sqrt().max(boxes.iter().map(|b| b.2.x).fold(1e-12, f32::max) / wide);
	let mut hi = lo * 2.0;
	while run(hi, None) > hi && hi < lo * 1e6 {
		hi *= 2.0;
	}
	for _ in 0..24 {
		let mid = (lo + hi) * 0.5;
		if run(mid, None) <= mid { hi = mid } else { lo = mid }
	}
	let mut pos = vec![Vec2::ZERO; list.len()];
	run(hi, Some(&mut pos));
	let k = if o.scale { 1.0 / hi } else { 1.0 };
	boxes.iter().zip(&pos).map(|(b, p)| Place { turn: b.0, scale: k, shift: (*p - b.1) * k }).collect()
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::testing::Rng;
	fn shapes(r: &mut Rng, n: usize) -> Vec<Vec<[Vec2; 3]>> {
		(0..n)
			.map(|i| {
				let s = 0.1 + r.f() * r.f();
				let o = Vec2::new(r.f(), r.f()) * 10.0;
				let k = 3 + r.below(9);
				let p: Vec<Vec2> = (0..k).map(|j| Vec2::from_angle(j as f32 / k as f32 * std::f32::consts::TAU + 0.3) * s * if i % 3 == 0 { 0.4 + r.f() * 0.6 } else { 1.0 }).collect();
				(0..k).map(|j| [o, o + p[j], o + p[(j + 1) % k]]).collect()
			})
			.collect()
	}
	#[test]
	fn nothing_overlaps() {
		let mut r = Rng(4);
		for (n, turn, boxes) in [(1, Turn::Any, false), (7, Turn::None, false), (60, Turn::Any, false), (60, Turn::Cardinal, true), (500, Turn::Any, false), (4000, Turn::Any, false)] {
			let l = shapes(&mut r, n);
			let margin = if n > 1000 { 0.001 } else { 0.004 };
			let p = pack(&l, &Options { turn, boxes, margin, ..Default::default() });
			// draw them all into a fine grid
			let side = 2000usize;
			let mut g = vec![0u32; side * side];
			let mut fill = 0.0;
			for (i, (t, p)) in l.iter().zip(&p).enumerate() {
				for t in t {
					let q = t.map(|v| p.apply(v));
					assert!(q.iter().all(|q| q.min_element() > -1e-4 && q.max_element() < 1.0001), "{n} {q:?}");
					fill += ((q[1] - q[0]).perp_dot(q[2] - q[0]) * 0.5).abs();
					for a in 0..12 {
						for b in 0..12 - a {
							let w = (a as f32 / 11.0, b as f32 / 11.0);
							let s = (q[0] + (q[1] - q[0]) * w.0 + (q[2] - q[0]) * w.1) * side as f32;
							let c = &mut g[(s.y as usize).min(side - 1) * side + (s.x as usize).min(side - 1)];
							assert!(*c == 0 || *c == i as u32 + 1, "{n}: {} meets {i}", *c - 1);
							*c = i as u32 + 1;
						}
					}
				}
			}
			assert!(p.iter().all(|x| (x.scale / p[0].scale - 1.0).abs() < 1e-5));
			println!("{n} islands fill {fill}");
			assert!(fill > if n == 1 || boxes { 0.4 } else { 0.5 }, "{n}: {fill}");
		}
	}
}
