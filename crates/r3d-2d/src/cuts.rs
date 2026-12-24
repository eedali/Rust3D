//! Cutting paths: where lines cross, what an eraser touches, and the pieces that are left.
use crate::geo::{self, Path};
use r3d_core::glam::{Vec2, Vec3};

/// A place on a path: number of the segment and share of it.
pub type Spot = (usize, f32);
/// The path flattened, with the place on the path of every point.
pub struct Flat {
	pub p: Vec<Vec2>,
	pub at: Vec<Spot>,
	pub lo: Vec2,
	pub hi: Vec2,
}
impl Flat {
	pub fn new(q: &Path, tol: f32) -> Flat {
		let (mut p, mut at) = (Vec::new(), Vec::new());
		for i in 0..q.segs() {
			let (a, b) = q.seg(i);
			let n = if a.r == a.p && b.l == b.p { 1 } else { geo::cubic_steps(a.p, a.r, b.l, b.p, tol) };
			for k in 0..n {
				let t = k as f32 / n as f32;
				p.push(if k == 0 { a.p } else { geo::cubic(a.p, a.r, b.l, b.p, t) }.truncate());
				at.push((i, t));
			}
		}
		if let Some(k) = if q.closed { q.knots.first() } else { q.knots.last() } {
			p.push(k.p.truncate());
			at.push((q.segs().saturating_sub(1), 1.0));
		}
		let (lo, hi) = p.iter().fold((Vec2::MAX, Vec2::MIN), |b, p| (b.0.min(*p), b.1.max(*p)));
		Flat { p, at, lo, hi }
	}
	/// The place `t` of the way along flat piece `i`.
	pub fn spot(&self, i: usize, t: f32) -> Spot {
		let (a, b) = (self.at[i], self.at[i + 1]);
		if a.0 == b.0 { (a.0, a.1 + (b.1 - a.1) * t) } else { (a.0, a.1 + (1.0 - a.1) * t) }
	}
	/// Nearest place to a point, and how far it is.
	pub fn nearest(&self, q: Vec2) -> Option<(f32, Spot)> {
		if self.p.len() == 1 {
			return Some((self.p[0].distance(q), (0, 0.0)));
		}
		(0..self.p.len().saturating_sub(1)).map(|i| { let (d, t) = geo::seg_dist(q, self.p[i], self.p[i + 1]); (d, i, t) }).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(d, i, t)| (d, self.spot(i, t)))
	}
	pub fn meets(&self, o: &Flat) -> bool {
		self.lo.cmple(o.hi).all() && o.lo.cmple(self.hi).all()
	}
}
/// Places on `a` where `b` crosses it.
pub fn crossings(a: &Flat, b: &Flat) -> Vec<Spot> {
	let mut out = Vec::new();
	if !a.meets(b) {
		return out;
	}
	for i in 0..a.p.len().saturating_sub(1) {
		let (p, q) = (a.p[i], a.p[i + 1]);
		let (lo, hi) = (p.min(q), p.max(q));
		if lo.cmpgt(b.hi).any() || hi.cmplt(b.lo).any() {
			continue;
		}
		for w in b.p.windows(2) {
			if w[0].min(w[1]).cmple(hi).all()
				&& w[0].max(w[1]).cmpge(lo).all()
				&& let Some((t, _)) = geo::cross(p, q, w[0], w[1])
			{
				out.push(a.spot(i, t));
			}
		}
	}
	out
}
/// Places where a path crosses itself.
pub fn self_crossings(a: &Flat, closed: bool) -> Vec<Spot> {
	let n = a.p.len().saturating_sub(1);
	let mut out = Vec::new();
	for i in 0..n {
		for j in i + 2..n {
			if closed && i == 0 && j == n - 1 {
				continue;
			}
			if let Some((t, u)) = geo::cross(a.p[i], a.p[i + 1], a.p[j], a.p[j + 1]) {
				out.push(a.spot(i, t));
				out.push(a.spot(j, u));
			}
		}
	}
	out
}
/// Cut a path at these places. An open path gives one piece more than cuts; a closed one as many, opened. Pieces are in
/// order along the path, the first of a closed path starting at the first cut.
pub fn split(q: &Path, cuts: &[Spot]) -> Vec<Path> {
	let mut cuts: Vec<Spot> = cuts.iter().copied().filter(|c| c.0 < q.segs()).collect();
	cuts.sort_by(|a, b| (a.0 as f32 + a.1).total_cmp(&(b.0 as f32 + b.1)));
	cuts.dedup_by(|a, b| (a.0 as f32 + a.1 - b.0 as f32 - b.1).abs() < 1e-5);
	if !q.closed {
		cuts.retain(|c| (c.0 > 0 || c.1 > 1e-5) && (c.0 + 1 < q.segs() || c.1 < 1.0 - 1e-5));
	}
	if cuts.is_empty() {
		return vec![q.clone()];
	}
	let mut w = q.clone();
	// from the end, so that earlier places keep their numbers
	let mut marks = Vec::new();
	let mut last: Option<Spot> = None;
	for c in cuts.iter().rev() {
		let t = match last {
			// a second cut in the same segment, which is shorter now
			Some(l) if l.0 == c.0 => c.1 / l.1.max(1e-9),
			_ => c.1,
		};
		let at = if t <= 1e-5 {
			c.0
		} else if t >= 1.0 - 1e-5 {
			c.0 + 1
		} else {
			marks.iter_mut().for_each(|m: &mut usize| *m += 1);
			w.insert(c.0, t)
		};
		marks.push(at);
		last = Some(*c);
	}
	marks.reverse();
	let n = w.knots.len();
	if q.closed {
		marks.iter_mut().for_each(|m| *m %= n);
		marks.sort_unstable();
		marks.dedup();
		(0..marks.len())
			.map(|i| {
				let (a, b) = (marks[i], if i + 1 < marks.len() { marks[i + 1] } else { marks[0] + n });
				Path { knots: (a..=b).map(|k| w.knots[k % n].clone()).collect(), closed: false }
			})
			.map(tips)
			.collect()
	} else {
		marks.dedup();
		let mut out = Vec::new();
		let mut a = 0;
		for b in marks.into_iter().chain([n - 1]) {
			if b > a {
				out.push(tips(Path { knots: w.knots[a..=b].to_vec(), closed: false }));
			}
			a = b;
		}
		out
	}
}
/// Handles that stick out of the ends are of no use.
fn tips(mut p: Path) -> Path {
	if let Some(k) = p.knots.first_mut() {
		k.l = k.p;
	}
	if let Some(k) = p.knots.last_mut() {
		k.r = k.p;
	}
	p
}

/// Distance from a point to a polyline.
pub fn away(line: &[Vec2], q: Vec2) -> f32 {
	if line.len() == 1 {
		return line[0].distance(q);
	}
	line.windows(2).map(|w| geo::seg_dist(q, w[0], w[1]).0).fold(f32::MAX, f32::min)
}
/// Where a path enters and leaves the reach of an eraser drawn along `line`: the cuts, and which pieces survive.
/// `radius` grows with the width of the line at every knot by `extra`.
pub fn erase(q: &Path, line: &[Vec2], radius: f32, tol: f32) -> Option<Vec<Path>> {
	let f = Flat::new(q, tol);
	let (lo, hi) = line.iter().fold((Vec2::MAX, Vec2::MIN), |b, p| (b.0.min(*p), b.1.max(*p)));
	if f.lo.cmpgt(hi + radius).any() || f.hi.cmplt(lo - radius).any() {
		return None;
	}
	if f.p.len() < 2 {
		return (away(line, f.p.first().copied()?) <= radius).then(Vec::new);
	}
	let mut cuts = Vec::new();
	let mut hit = false;
	for i in 0..f.p.len() - 1 {
		let (a, b) = (f.p[i], f.p[i + 1]);
		let len = a.distance(b);
		// walk so finely that a pass of the eraser cannot be missed
		let n = ((len / (radius * 0.5).max(tol)).ceil() as usize).clamp(1, 4096);
		let d = |t: f32| away(line, a.lerp(b, t)) - radius;
		let mut last = d(0.0);
		hit |= last <= 0.0;
		for k in 1..=n {
			let (t0, t1) = ((k - 1) as f32 / n as f32, k as f32 / n as f32);
			let now = d(t1);
			hit |= now <= 0.0;
			if (last <= 0.0) != (now <= 0.0) {
				let (mut x, mut y) = (t0, t1);
				for _ in 0..24 {
					let m = (x + y) * 0.5;
					if (d(m) <= 0.0) == (last <= 0.0) { x = m } else { y = m }
				}
				cuts.push(f.spot(i, (x + y) * 0.5));
			}
			last = now;
		}
	}
	if !hit {
		return None;
	}
	if cuts.is_empty() {
		return Some(Vec::new());
	}
	Some(
		split(q, &cuts)
			.into_iter()
			.filter(|p| {
				let g = Flat::new(p, tol);
				let len: f32 = g.p.windows(2).map(|w| w[0].distance(w[1])).sum();
				len > radius * 1e-3 && away(line, middle(&g.p, len * 0.5)) > radius
			})
			.collect(),
	)
}
fn middle(p: &[Vec2], mut at: f32) -> Vec2 {
	for w in p.windows(2) {
		let l = w[0].distance(w[1]);
		if at <= l && l > 0.0 {
			return w[0].lerp(w[1], at / l);
		}
		at -= l;
	}
	p[p.len() - 1]
}
/// The knots selected in a path as places to cut.
pub fn selected(q: &Path) -> Vec<Spot> {
	let n = q.segs();
	(0..q.knots.len()).filter(|i| q.knots[*i].sel).map(|i| if i < n { (i, 0.0) } else { (n.max(1) - 1, 1.0) }).collect()
}
pub fn point(q: &Path, s: Spot) -> Vec3 {
	let (a, b) = q.seg(s.0);
	geo::cubic(a.p, a.r, b.l, b.p, s.1)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::geo::Knot;
	fn line(p: &[(f32, f32)], closed: bool) -> Path {
		Path::new(p.iter().map(|p| Vec3::new(p.0, p.1, 0.0)), closed)
	}
	#[test]
	fn pieces_add_up() {
		let q = line(&[(0.0, 0.0), (4.0, 0.0), (4.0, 4.0)], false);
		let v = split(&q, &[(0, 0.25), (0, 0.75), (1, 0.5)]);
		assert_eq!(v.iter().map(|p| p.length()).collect::<Vec<_>>(), [1.0, 2.0, 3.0, 2.0]);
		assert_eq!(v[2].knots.len(), 3);
		let c = line(&[(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0)], true);
		let v = split(&c, &[(0, 0.5), (2, 0.5)]);
		assert_eq!(v.iter().map(|p| p.length()).collect::<Vec<_>>(), [8.0, 8.0]);
		let v = split(&c, &[(3, 1.0)]);
		assert_eq!((v.len(), v[0].length(), v[0].closed), (1, 16.0, false));
		// curves keep their form
		let b = Path { closed: false, knots: vec![Knot { r: Vec3::Y, ..Knot::new(Vec3::ZERO) }, Knot { l: Vec3::new(1.0, 1.0, 0.0), ..Knot::new(Vec3::X) }] };
		let v = split(&b, &[(0, 0.3), (0, 0.6)]);
		assert_eq!(v.len(), 3);
		assert!(point(&v[1], (0, 0.5)).distance(point(&b, (0, 0.45))) < 1e-5);
	}
	#[test]
	fn crossing_and_erasing() {
		let (a, b) = (line(&[(-1.0, 0.0), (1.0, 0.0)], false), line(&[(0.5, -1.0), (0.5, 1.0)], false));
		let c = crossings(&Flat::new(&a, 0.01), &Flat::new(&b, 0.01));
		assert!(c.len() == 1 && c[0].0 == 0 && (c[0].1 - 0.75).abs() < 1e-6);
		let eight = line(&[(-1.0, -1.0), (1.0, 1.0), (1.0, -1.0), (-1.0, 1.0)], true);
		assert_eq!(self_crossings(&Flat::new(&eight, 0.01), true).len(), 2);
		let left = erase(&a, &[Vec2::new(0.0, 0.05)], 0.2, 0.001).unwrap();
		assert_eq!(left.len(), 2);
		let half = (0.04f32 - 0.0025).sqrt();
		assert!((left[0].length() - (1.0 - half)).abs() < 1e-4);
		assert!(erase(&a, &[Vec2::new(0.0, 0.5)], 0.2, 0.001).is_none());
		assert!(erase(&a, &[Vec2::new(-2.0, 0.0), Vec2::new(2.0, 0.0)], 0.2, 0.001).unwrap().is_empty());
	}
}
