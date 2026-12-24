//! Paint bucket for vector lines: find the area round a point that lines enclose, and give its outline back as exact
//! points on those lines. A grid decides what belongs to the area; its edge is then moved onto the lines, so the size of
//! the cells matters only for the smallest gaps and corners.
use crate::boolean;
use crate::geo::{self, Path};
use anyhow::{Result, bail};
use r3d_core::JoinStyle;
use r3d_core::glam::{IVec2, Vec2, Vec3};
use rustc_hash::FxHashMap;

#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
	/// widest opening that still counts as closed
	pub gap: f32,
	/// size of a cell, 0 = by the size of the drawing
	pub cell: f32,
	pub expand: f32,
	/// also fill what lies inside
	pub solid: bool,
}

struct Grid {
	w: i32,
	h: i32,
	lo: Vec2,
	cell: f32,
	/// number of a segment + 1 where lines pass
	wall: Vec<u32>,
	segs: Vec<(Vec2, Vec2)>,
}
impl Grid {
	fn at(&self, p: Vec2) -> IVec2 {
		((p - self.lo) / self.cell).floor().as_ivec2()
	}
	fn i(&self, c: IVec2) -> usize {
		(c.y * self.w + c.x) as usize
	}
	fn has(&self, c: IVec2) -> bool {
		c.x >= 0 && c.y >= 0 && c.x < self.w && c.y < self.h
	}
	/// All cells a segment touches (Amanatides and Woo 1987).
	fn draw(&mut self, a: Vec2, b: Vec2) {
		self.segs.push((a, b));
		let id = self.segs.len() as u32;
		let (mut c, end) = (self.at(a), self.at(b));
		let d = b - a;
		let step = IVec2::new(if d.x < 0.0 { -1 } else { 1 }, if d.y < 0.0 { -1 } else { 1 });
		let edge = |c: i32, s: i32, lo: f32, from: f32, d: f32| if d == 0.0 { f32::INFINITY } else { (lo + (c + (s > 0) as i32) as f32 * self.cell - from) / d };
		let mut t = Vec2::new(edge(c.x, step.x, self.lo.x, a.x, d.x), edge(c.y, step.y, self.lo.y, a.y, d.y));
		let dt = (Vec2::splat(self.cell) / d).abs();
		for _ in 0..(c - end).abs().element_sum() + 1 {
			if self.has(c) {
				let i = self.i(c);
				self.wall[i] = id;
			}
			if c == end {
				break;
			}
			if t.x < t.y {
				c.x += step.x;
				t.x += dt.x;
			} else {
				c.y += step.y;
				t.y += dt.y;
			}
		}
		if self.has(end) {
			let i = self.i(end);
			self.wall[i] = id;
		}
	}
	/// Cells reached from `from` without crossing what `shut` says; None when they run out of the picture.
	fn flood(&self, from: IVec2, shut: &dyn Fn(usize) -> bool) -> Option<Vec<bool>> {
		let mut on = vec![false; self.wall.len()];
		let mut stack = vec![from];
		while let Some(c) = stack.pop() {
			let row = c.y * self.w;
			let free = |x: i32, on: &[bool]| { let i = (row + x) as usize; !on[i] && !shut(i) };
			if !free(c.x, &on) {
				continue;
			}
			let (mut a, mut b) = (c.x, c.x);
			while a > 0 && free(a - 1, &on) {
				a -= 1;
			}
			while b + 1 < self.w && free(b + 1, &on) {
				b += 1;
			}
			if a == 0 || b + 1 == self.w || c.y == 0 || c.y + 1 == self.h {
				return None;
			}
			on[(row + a) as usize..=(row + b) as usize].fill(true);
			for y in [c.y - 1, c.y + 1] {
				let r = y * self.w;
				let mut open = false;
				for x in a..=b {
					let i = (r + x) as usize;
					let f = !on[i] && !shut(i);
					if f && !open {
						stack.push(IVec2::new(x, y));
					}
					open = f;
				}
			}
		}
		Some(on)
	}
	/// Free cell at or near a point.
	fn seed(&self, p: Vec2, shut: &dyn Fn(usize) -> bool) -> Option<IVec2> {
		let c = self.at(p);
		(0i32..=4).flat_map(|r| (-r..=r).flat_map(move |y| (-r..=r).map(move |x| IVec2::new(x, y))).filter(move |d| d.abs().max_element() == r)).map(|d| c + d).find(|c| self.has(*c) && !shut(self.i(*c)))
	}
	fn grow(&self, on: &mut [bool], times: usize, free: &dyn Fn(usize) -> bool) {
		let mut edge: Vec<usize> = (0..on.len()).filter(|i| on[*i]).collect();
		for _ in 0..times {
			let mut next = Vec::new();
			for i in edge {
				let c = IVec2::new(i as i32 % self.w, i as i32 / self.w);
				for y in -1..=1 {
					for x in -1..=1 {
						let q = c + IVec2::new(x, y);
						if self.has(q) {
							let j = self.i(q);
							if !on[j] && free(j) {
								on[j] = true;
								next.push(j);
							}
						}
					}
				}
			}
			edge = next;
		}
	}
}

/// Straight pieces that close openings: from loose ends to the nearest line and to the nearest other end.
fn bridges(lines: &[(Vec<Vec2>, bool)], gap: f32) -> Vec<(Vec2, Vec2)> {
	let mut hash: FxHashMap<IVec2, Vec<(u32, u32)>> = FxHashMap::default();
	let key = |p: Vec2| (p / gap).floor().as_ivec2();
	let n = |l: &(Vec<Vec2>, bool)| if l.1 { l.0.len() } else { l.0.len().saturating_sub(1) };
	for (li, l) in lines.iter().enumerate() {
		for i in 0..n(l) {
			let (a, b) = (l.0[i], l.0[(i + 1) % l.0.len()]);
			let (lo, hi) = (key(a.min(b)), key(a.max(b)));
			for y in lo.y..=hi.y {
				for x in lo.x..=hi.x {
					hash.entry(IVec2::new(x, y)).or_default().push((li as u32, i as u32));
				}
			}
		}
	}
	let ends: Vec<(usize, bool, Vec2)> = lines.iter().enumerate().filter(|(_, l)| !l.1 && !l.0.is_empty()).flat_map(|(i, l)| [(i, false, l.0[0]), (i, true, l.0[l.0.len() - 1])]).collect();
	let mut out = Vec::new();
	for (li, last, p) in &ends {
		let own = &lines[*li].0;
		let mut best: Option<(f32, Vec2)> = None;
		let k = key(*p);
		for y in -1..=1 {
			for x in -1..=1 {
				for (lj, i) in hash.get(&(k + IVec2::new(x, y))).into_iter().flatten() {
					let l = &lines[*lj as usize];
					let (a, b) = (l.0[*i as usize], l.0[(*i as usize + 1) % l.0.len()]);
					if *lj as usize == *li {
						// the line's own neighbourhood does not count
						let away: f32 = if *last { own[*i as usize + 1..].windows(2).map(|w| w[0].distance(w[1])).sum() } else { own[..=*i as usize].windows(2).map(|w| w[0].distance(w[1])).sum() };
						if away < gap * 2.0 {
							continue;
						}
					}
					let (d, t) = geo::seg_dist(*p, a, b);
					if d <= gap && best.is_none_or(|b| d < b.0) {
						best = Some((d, a.lerp(b, t)));
					}
				}
			}
		}
		if let Some((d, q)) = best
			&& d > 0.0
		{
			out.push((*p, q));
		}
		let other = ends.iter().filter(|e| (e.0, e.1) != (*li, *last)).map(|e| (e.2.distance(*p), e.2)).min_by(|a, b| a.0.total_cmp(&b.0));
		if let Some((d, q)) = other
			&& d > 0.0 && d <= gap
		{
			out.push((*p, q));
		}
	}
	out
}

/// Outline of the area round `at`, holes included. `lines` are polylines, closed or not.
pub fn pour(lines: &[(Vec<Vec2>, bool)], at: Vec2, o: &Options) -> Result<Vec<Path>> {
	let all = || lines.iter().flat_map(|l| &l.0).filter(|p| p.is_finite());
	let (lo, hi) = all().fold((Vec2::MAX, Vec2::MIN), |b, p| (b.0.min(*p), b.1.max(*p)));
	if lo.x > hi.x || !at.is_finite() || at.cmplt(lo).any() || at.cmpgt(hi).any() {
		bail!("no lines surround this point");
	}
	let size = (hi - lo).max_element().max(1e-6);
	// at most 4000 cells across
	let cell = (if o.cell > 0.0 { o.cell } else { size / 1500.0 }).max(size / 4000.0);
	let rim = 3.0 + (o.gap * 0.5 / cell).min(500.0);
	let lo = lo - rim * cell;
	let dims = ((hi - lo) / cell + rim).ceil().as_ivec2() + 1;
	let mut g = Grid { w: dims.x, h: dims.y, lo, cell, wall: vec![0; (dims.x * dims.y) as usize], segs: Vec::new() };
	for (p, closed) in lines {
		for w in p.windows(2) {
			g.draw(w[0], w[1]);
		}
		if *closed && p.len() > 2 {
			g.draw(p[p.len() - 1], p[0]);
		}
	}
	let try_ = |g: &Grid, shut: &dyn Fn(usize) -> bool| g.seed(at, shut).and_then(|c| g.flood(c, shut));
	let mut on = try_(&g, &|i| g.wall[i] != 0);
	if on.is_none() && o.gap > 0.0 {
		for (a, b) in bridges(lines, o.gap) {
			g.draw(a, b);
		}
		on = try_(&g, &|i| g.wall[i] != 0);
		if on.is_none() {
			// openings without loose ends: flood only where a disc as wide as the gap fits, then grow back
			let r = (o.gap * 0.5 / cell).ceil() as usize;
			let mut thick: Vec<bool> = g.wall.iter().map(|w| *w != 0).collect();
			g.grow(&mut thick, r, &|_| true);
			on = try_(&g, &|i| thick[i]);
			if let Some(m) = &mut on {
				g.grow(m, r, &|i| g.wall[i] == 0);
			}
		}
	}
	let Some(mut on) = on else {
		bail!("the area is not closed; raise `gap` to the width of the opening");
	};
	// into the lines, so that lines inside the area vanish
	g.grow(&mut on, 1, &|i| g.wall[i] != 0);
	g.grow(&mut on, 1, &|_| true);
	if o.solid {
		let out = g.flood_out(&on);
		on.iter_mut().zip(out).for_each(|(a, b)| *a = !b);
	}
	let mut found: Vec<Vec<Vec2>> = Vec::new();
	for c in loops(&on, g.w, g.h) {
		if geo::area(&c).abs() < 12.0 {
			continue;
		}
		let c = onto(&g, &c);
		if c.len() > 2 {
			found.push(c);
		}
	}
	if found.is_empty() {
		bail!("the area is too small; choose a finer precision");
	}
	if o.expand != 0.0 {
		found = boolean::offset(&boolean::clean(&found, r3d_core::FillRule::NonZero), o.expand, JoinStyle::Round, 4.0, cell * 0.1);
		if found.is_empty() {
			bail!("nothing is left of the area after shrinking it");
		}
	}
	Ok(boolean::to_paths(&found, 0.0, 0.0))
}
impl Grid {
	/// What lies outside of a region.
	fn flood_out(&self, on: &[bool]) -> Vec<bool> {
		let mut out = vec![false; on.len()];
		let mut stack: Vec<IVec2> = (0..self.w).flat_map(|x| [IVec2::new(x, 0), IVec2::new(x, self.h - 1)]).chain((0..self.h).flat_map(|y| [IVec2::new(0, y), IVec2::new(self.w - 1, y)])).collect();
		while let Some(c) = stack.pop() {
			if !self.has(c) {
				continue;
			}
			let i = self.i(c);
			if out[i] || on[i] {
				continue;
			}
			out[i] = true;
			stack.extend([IVec2::X, IVec2::NEG_X, IVec2::Y, IVec2::NEG_Y].map(|d| c + d));
		}
		out
	}
}
/// Move a traced edge onto the lines next to it.
fn onto(g: &Grid, c: &[Vec2]) -> Vec<Vec2> {
	let mut snapped: Vec<(Vec2, u32)> = Vec::with_capacity(c.len());
	for q in c {
		let p = g.lo + *q * g.cell;
		let k = q.floor().as_ivec2();
		let mut best = (f32::MAX, p, 0);
		for y in -3..=3 {
			for x in -3..=3 {
				let j = k + IVec2::new(x, y);
				if !g.has(j) {
					continue;
				}
				let id = g.wall[g.i(j)];
				if id != 0 && id != best.2 {
					let (a, b) = g.segs[id as usize - 1];
					let (d, t) = geo::seg_dist(p, a, b);
					if d < best.0 {
						best = (d, a.lerp(b, t), id);
					}
				}
			}
		}
		if best.0 > g.cell * 3.0 {
			best = (0.0, p, 0);
		}
		if snapped.last().is_none_or(|l| l.0.distance_squared(best.1) > 1e-12 || l.1 != best.2) {
			snapped.push((best.1, best.2));
		}
	}
	let n = snapped.len();
	let mut out: Vec<Vec2> = Vec::with_capacity(n);
	for i in 0..n {
		let ((p, a), (q, b)) = (snapped[i], snapped[(i + 1) % n]);
		out.push(p);
		if a != b && a != 0 && b != 0 {
			// where one line hands over to the next there is a corner
			let ((a0, a1), (b0, b1)) = (g.segs[a as usize - 1], g.segs[b as usize - 1]);
			let (u, v) = (a1 - a0, b1 - b0);
			let den = u.perp_dot(v);
			if den.abs() > 1e-3 * u.length() * v.length() {
				let x = a0 + u * ((b0 - a0).perp_dot(v) / den);
				if x.distance(p) < g.cell * 4.0 && x.distance(q) < g.cell * 4.0 {
					out.push(x);
				}
			}
		}
	}
	// runs on one straight line need only their ends
	let mut line: Vec<Vec3> = out.iter().map(|p| p.extend(0.0)).collect();
	if line.is_empty() {
		return out;
	}
	line.push(line[0]);
	let mut keep = geo::simplify(&line, &[], g.cell * 0.05);
	keep.pop();
	keep.into_iter().map(|i| out[i]).collect()
}

/// Edges of a region on a grid as loops through the middles of the cell sides: outsides counter-clockwise, holes clockwise.
pub fn loops(on: &[bool], w: i32, h: i32) -> Vec<Vec<Vec2>> {
	let is = |x: i32, y: i32| x >= 0 && y >= 0 && x < w && y < h && on[(y * w + x) as usize];
	let mut seen = vec![false; on.len()];
	let mut out = Vec::new();
	for sy in 0..h {
		for sx in 0..w {
			if !is(sx, sy) || is(sx, sy - 1) || seen[(sy * w + sx) as usize] {
				continue;
			}
			// the region is on the left hand
			let (mut x, mut y, mut d) = (sx, sy, 0);
			let mut l = Vec::new();
			loop {
				if d == 0 {
					let i = (y * w + x) as usize;
					if seen[i] {
						break;
					}
					seen[i] = true;
				}
				let (dx, dy) = [(1, 0), (0, 1), (-1, 0), (0, -1)][d];
				l.push(Vec2::new(x as f32 + dx as f32 * 0.5, y as f32 + dy as f32 * 0.5));
				(x, y) = (x + dx, y + dy);
				let (left, right) = match d {
					0 => (is(x, y), is(x, y - 1)),
					1 => (is(x - 1, y), is(x, y)),
					2 => (is(x - 1, y - 1), is(x - 1, y)),
					_ => (is(x, y - 1), is(x - 1, y - 1)),
				};
				if !left {
					d = (d + 1) % 4;
				} else if right {
					d = (d + 3) % 4;
				}
			}
			out.push(l);
		}
	}
	out
}
/// Smooth outlines of the marked pixels of a picture, in pixels, y down.
pub fn outlines(on: &[bool], w: usize, h: usize, ignore: usize, tol: f32) -> Vec<Path> {
	use rayon::prelude::*;
	loops(on, w as i32, h as i32)
		.into_par_iter()
		.filter(|l| geo::area(l).abs() >= ignore as f32)
		.map(|l| {
			let mut p = Path::new(l.into_iter().map(|p| p.extend(0.0)), true);
			p.smooth(1.0, 2, true, false, false);
			if p.knots.len() < 8 { p } else { geo::fit_path(&p, tol, 1.0) }
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;
	fn total(p: &[Path]) -> f32 {
		p.iter().map(|p| geo::area(&p.points().iter().map(|p| p.truncate()).collect::<Vec<_>>())).sum()
	}
	fn square(s: f32) -> Vec<Vec2> {
		[(-s, -s), (s, -s), (s, s), (-s, s)].map(Vec2::from).to_vec()
	}
	#[test]
	fn a_square_comes_back_exactly() {
		let p = pour(&[(square(1.0), true)], Vec2::splat(0.3), &Options::default()).unwrap();
		assert_eq!((p.len(), p[0].knots.len()), (1, 4), "{p:?}");
		assert!((total(&p) - 4.0).abs() < 1e-4);
	}
	#[test]
	fn islands_and_loose_lines() {
		let ring: Vec<Vec2> = (0..100).map(|i| Vec2::from_angle(i as f32 * 0.0628318) * 0.5).collect();
		let lines = [(square(1.0), true), (ring.clone(), true), (vec![Vec2::new(-0.9, 0.0), Vec2::new(-0.6, 0.2)], false)];
		let p = pour(&lines, Vec2::new(0.8, 0.8), &Options::default()).unwrap();
		assert_eq!(p.len(), 2);
		let hole = geo::area(&ring);
		assert!((total(&p) - (4.0 - hole)).abs() < 2e-3, "{}", total(&p));
		let p = pour(&lines, Vec2::new(0.8, 0.8), &Options { solid: true, ..Default::default() }).unwrap();
		assert!((total(&p) - 4.0).abs() < 1e-4 && p.len() == 1);
		let p = pour(&lines, Vec2::ZERO, &Options { expand: 0.1, ..Default::default() }).unwrap();
		assert!((total(&p) - 0.36 * std::f32::consts::PI).abs() < 5e-3, "{}", total(&p));
	}
	#[test]
	fn gaps_close() {
		// a square whose last side stops short, and lines that cross at the corners
		let open = [(vec![Vec2::new(-1.0, 0.9), Vec2::new(-1.0, -1.0), Vec2::new(1.0, -1.0), Vec2::ONE, Vec2::new(-0.95, 1.0)], false)];
		assert!(pour(&open, Vec2::ZERO, &Options::default()).unwrap_err().to_string().contains("gap"));
		let p = pour(&open, Vec2::ZERO, &Options { gap: 0.15, ..Default::default() }).unwrap();
		assert!((total(&p) - 4.0).abs() < 0.01, "{}", total(&p));
		// two half circles that do not touch: no ends face each other within reach on the sides
		let half = |s: f32| -> Vec<Vec2> { (0..=60).map(|i| Vec2::from_angle(i as f32 / 60.0 * std::f32::consts::PI) * Vec2::new(1.0, s) + Vec2::new(0.0, 0.03 * s)).collect() };
		let p = pour(&[(half(1.0), false), (half(-1.0), false)], Vec2::ZERO, &Options { gap: 0.1, ..Default::default() }).unwrap();
		assert!((total(&p) - std::f32::consts::PI - 0.12).abs() < 0.02, "{}", total(&p));
		assert!(pour(&open, Vec2::splat(9.0), &Options::default()).is_err());
	}
	#[test]
	fn pictures_become_outlines() {
		let (w, h) = (64, 64);
		let on: Vec<bool> = (0..w * h).map(|i| { let r = Vec2::new((i % w) as f32 + 0.5 - 32.0, (i / w) as f32 + 0.5 - 32.0).length(); r < 24.0 && r > 10.0 }).collect();
		let p = outlines(&on, w, h, 4, 0.8);
		assert_eq!(p.len(), 2);
		assert!(p[0].knots.len() < 20, "{}", p[0].knots.len());
		let a: f32 = p.iter().map(|p| geo::area(&p.flat(0.05).points().iter().map(|p| p.truncate()).collect::<Vec<_>>())).sum();
		assert!((a - std::f32::consts::PI * (576.0 - 100.0)).abs() < 40.0, "{a}");
	}
}
