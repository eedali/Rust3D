//! Curves: flattening, arc length, simplification, fitting, intersections. Works on the strokes of a drawing.
use r3d_core::glam::{Mat4, Vec2, Vec3, Vec4, Vec4Swizzles};
use r3d_core::{Buf, Stroke};
use std::collections::BTreeMap;
use std::ops::Range;

/// Point ranges of the contours of a stroke.
pub fn contours(s: &Stroke) -> impl Iterator<Item = Range<usize>> + '_ {
	let n = s.points.len();
	let k = s.contours.len();
	let mut a = 0;
	(0..=k).filter_map(move |i| {
		let b = if i == k { n } else { (s.contours[i] as usize).clamp(a, n) };
		let r = a..b;
		a = b;
		(!r.is_empty()).then_some(r)
	})
}

/// A polyline with everything that varies along it. Empty lists stand for "the same everywhere".
#[derive(Clone, Copy, Default)]
pub struct LineRef<'a> {
	pub p: &'a [Vec3],
	/// share of the stroke width
	pub w: &'a [f32],
	pub a: &'a [f32],
	pub c: &'a [Vec4],
	pub closed: bool,
}
#[derive(Clone, Default, Debug)]
pub struct Line {
	pub p: Vec<Vec3>,
	pub w: Vec<f32>,
	pub a: Vec<f32>,
	pub c: Vec<Vec4>,
	pub closed: bool,
}
impl Line {
	pub fn new(p: Vec<Vec3>, closed: bool) -> Line {
		Line { p, closed, ..Default::default() }
	}
	pub fn view(&self) -> LineRef<'_> {
		LineRef { p: &self.p, w: &self.w, a: &self.a, c: &self.c, closed: self.closed }
	}
	pub fn clear(&mut self) {
		self.p.clear();
		self.w.clear();
		self.a.clear();
		self.c.clear();
	}
	fn push(&mut self, l: &LineRef, i: usize, j: usize, t: f32) {
		self.p.push(l.p[i].lerp(l.p[j], t));
		if !l.w.is_empty() {
			self.w.push(l.w[i] + (l.w[j] - l.w[i]) * t);
		}
		if !l.a.is_empty() {
			self.a.push(l.a[i] + (l.a[j] - l.a[i]) * t);
		}
		if !l.c.is_empty() {
			self.c.push(l.c[i].lerp(l.c[j], t));
		}
	}
}
impl LineRef<'_> {
	pub fn segs(&self) -> usize {
		if self.closed { self.p.len() } else { self.p.len().saturating_sub(1) }
	}
	pub fn width(&self, i: usize) -> f32 {
		self.w.get(i).copied().unwrap_or(1.0)
	}
	pub fn length(&self) -> f32 {
		let n = self.p.len();
		(0..self.segs()).map(|i| self.p[i].distance(self.p[(i + 1) % n])).sum()
	}
	/// Distance along the line at every point, plus the total.
	pub fn distances(&self) -> Vec<f32> {
		let n = self.p.len();
		let mut out = Vec::with_capacity(n + 1);
		let mut d = 0.0;
		out.push(0.0);
		for i in 0..self.segs() {
			d += self.p[i].distance(self.p[(i + 1) % n]);
			out.push(d);
		}
		out
	}
	/// Part of the line between two distances; an open line. `d` comes from `distances`.
	pub fn cut(&self, d: &[f32], from: f32, to: f32) -> Line {
		let n = self.p.len();
		let mut out = Line::default();
		if n < 2 || to < from {
			return out;
		}
		let place = |x: f32| {
			let i = d.partition_point(|v| *v <= x).clamp(1, d.len() - 1);
			let len = d[i] - d[i - 1];
			(i - 1, if len > 0.0 { ((x - d[i - 1]) / len).clamp(0.0, 1.0) } else { 0.0 })
		};
		let ((i, t), (j, u)) = (place(from), place(to));
		out.push(self, i, (i + 1) % n, t);
		for k in i + 1..=j {
			if d[k] > from && d[k] < to {
				out.push(self, k % n, k % n, 0.0);
			}
		}
		out.push(self, j, (j + 1) % n, u);
		out
	}
	/// Position and direction at a distance along the line.
	pub fn at(&self, d: &[f32], x: f32) -> (Vec3, Vec3) {
		let n = self.p.len();
		if n == 0 {
			return (Vec3::ZERO, Vec3::X);
		}
		if n == 1 {
			return (self.p[0], Vec3::X);
		}
		let i = d.partition_point(|v| *v <= x).clamp(1, d.len() - 1);
		let (a, b) = (self.p[i - 1], self.p[i % n]);
		let len = d[i] - d[i - 1];
		(a.lerp(b, if len > 0.0 { (x - d[i - 1]) / len } else { 0.0 }), (b - a).normalize_or(Vec3::X))
	}
	pub fn to_line(&self) -> Line {
		Line { p: self.p.to_vec(), w: self.w.to_vec(), a: self.a.to_vec(), c: self.c.to_vec(), closed: self.closed }
	}
}

pub fn cubic(a: Vec3, b: Vec3, c: Vec3, d: Vec3, t: f32) -> Vec3 {
	let u = 1.0 - t;
	a * (u * u * u) + b * (3.0 * u * u * t) + c * (3.0 * u * t * t) + d * (t * t * t)
}
/// Pieces a cubic needs to stay within `tol` (Wang's formula).
pub fn cubic_steps(a: Vec3, b: Vec3, c: Vec3, d: Vec3, tol: f32) -> usize {
	let m = (a - b * 2.0 + c).length().max((b - c * 2.0 + d).length());
	if m <= tol * 1e-3 {
		return 1;
	}
	((0.75 * m / tol.max(1e-12)).sqrt().ceil()).clamp(1.0, 512.0) as usize
}
/// Split a cubic at t: the two inner handles of either half and the point between.
pub fn cubic_split(a: Vec3, b: Vec3, c: Vec3, d: Vec3, t: f32) -> (Vec3, Vec3, Vec3, Vec3, Vec3) {
	let (ab, bc, cd) = (a.lerp(b, t), b.lerp(c, t), c.lerp(d, t));
	let (l, r) = (ab.lerp(bc, t), bc.lerp(cd, t));
	(ab, l, l.lerp(r, t), r, cd)
}

fn sub<T>(v: &Buf<T>, r: Range<usize>, n: usize) -> &[T] {
	if v.len() == n { &v[r] } else { &[] }
}
/// Walk the contours of a stroke as polylines, curves bent to within `tol`. Straight strokes are handed out as stored.
pub fn each_line(s: &Stroke, tol: f32, f: &mut dyn FnMut(LineRef)) {
	let n = s.points.len();
	let curved = s.handles.len() == n && n > 1;
	let mut buf = Line::default();
	for r in contours(s) {
		let l = LineRef { p: &s.points[r.clone()], w: sub(&s.pressure, r.clone(), n), a: sub(&s.opacity, r.clone(), n), c: sub(&s.colors, r.clone(), n), closed: s.cyclic };
		if !curved || l.p.len() < 2 {
			f(l);
			continue;
		}
		buf.clear();
		buf.closed = s.cyclic;
		let k = l.p.len();
		let h = &s.handles[r];
		for i in 0..l.segs() {
			let j = (i + 1) % k;
			let (a, d) = (l.p[i], l.p[j]);
			let (b, c) = (Vec3::new(h[i][3], h[i][4], h[i][5]), Vec3::new(h[j][0], h[j][1], h[j][2]));
			let m = cubic_steps(a, b, c, d, tol);
			for q in 0..m {
				let t = q as f32 / m as f32;
				buf.push(&l, i, j, t);
				if q > 0 {
					*buf.p.last_mut().unwrap() = cubic(a, b, c, d, t);
				}
			}
		}
		if !s.cyclic {
			buf.push(&l, k - 1, k - 1, 0.0);
		}
		f(buf.view());
	}
}
pub fn lines(s: &Stroke, tol: f32) -> Vec<Line> {
	let mut out = Vec::new();
	each_line(s, tol, &mut |l| out.push(l.to_line()));
	out
}

/// Box round a stroke's points and handles (the curve lies inside), without its width.
pub fn bounds(s: &Stroke) -> Option<(Vec3, Vec3)> {
	let mut it = s.points.iter().copied();
	let a = it.next()?;
	let mut b = it.fold((a, a), |b, p| (b.0.min(p), b.1.max(p)));
	if s.handles.len() == s.points.len() {
		for h in &s.handles {
			for q in [Vec3::new(h[0], h[1], h[2]), Vec3::new(h[3], h[4], h[5])] {
				b = (b.0.min(q), b.1.max(q));
			}
		}
	}
	b.0.is_finite().then_some(b).filter(|b| b.1.is_finite())
}
/// Tight box: the curve itself, not its handles.
pub fn tight(s: &Stroke) -> Option<(Vec3, Vec3)> {
	if s.handles.len() != s.points.len() {
		return bounds(s);
	}
	let (a, b) = bounds(s)?;
	let mut out: Option<(Vec3, Vec3)> = None;
	each_line(s, (b - a).length().max(1e-6) * 2e-4, &mut |l| {
		for p in l.p {
			out = Some(out.map_or((*p, *p), |o| (o.0.min(*p), o.1.max(*p))));
		}
	});
	out
}

// ---- editable form

/// A point of a path with its handles and all that hangs on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Knot {
	pub p: Vec3,
	pub l: Vec3,
	pub r: Vec3,
	pub w: f32,
	pub a: f32,
	pub c: Vec4,
	/// weights, in the order of the stroke's groups
	pub g: Vec<f32>,
	pub sel: bool,
}
impl Knot {
	pub fn new(p: Vec3) -> Knot {
		Knot { p, l: p, r: p, w: 1.0, a: 1.0, c: Vec4::ZERO, g: Vec::new(), sel: false }
	}
	/// Everything but the handles, part of the way to another.
	pub fn mix(&self, o: &Knot, t: f32) -> Knot {
		let p = self.p.lerp(o.p, t);
		let g = if self.g.len() == o.g.len() { self.g.iter().zip(&o.g).map(|(a, b)| a + (b - a) * t).collect() } else { self.g.clone() };
		Knot { p, l: p, r: p, w: self.w + (o.w - self.w) * t, a: self.a + (o.a - self.a) * t, c: self.c.lerp(o.c, t), g, sel: self.sel && o.sel }
	}
	pub fn shift(&mut self, d: Vec3) {
		self.p += d;
		self.l += d;
		self.r += d;
	}
	pub fn map(&mut self, f: impl Fn(Vec3) -> Vec3) {
		(self.p, self.l, self.r) = (f(self.p), f(self.l), f(self.r));
	}
	fn curved(&self) -> bool {
		self.l != self.p || self.r != self.p
	}
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path {
	pub knots: Vec<Knot>,
	pub closed: bool,
}
/// What the numbers in the knots stand for, so that a stroke gets back only what it had.
#[derive(Clone, Copy, Default)]
struct Has {
	w: bool,
	a: bool,
	c: bool,
	sel: bool,
}
impl Path {
	pub fn new(p: impl IntoIterator<Item = Vec3>, closed: bool) -> Path {
		Path { knots: p.into_iter().map(Knot::new).collect(), closed }
	}
	pub fn segs(&self) -> usize {
		if self.closed { self.knots.len() } else { self.knots.len().saturating_sub(1) }
	}
	pub fn curved(&self) -> bool {
		self.knots.iter().any(Knot::curved)
	}
	pub fn seg(&self, i: usize) -> (&Knot, &Knot) {
		(&self.knots[i], &self.knots[(i + 1) % self.knots.len()])
	}
	pub fn points(&self) -> Vec<Vec3> {
		self.knots.iter().map(|k| k.p).collect()
	}
	pub fn reverse(&mut self) {
		self.knots.reverse();
		self.knots.iter_mut().for_each(|k| std::mem::swap(&mut k.l, &mut k.r));
	}
	/// As a polyline bent to within `tol`, attributes carried along.
	pub fn flat(&self, tol: f32) -> Path {
		if !self.curved() {
			return self.clone();
		}
		let mut out = Vec::new();
		for i in 0..self.segs() {
			let (a, b) = self.seg(i);
			let n = cubic_steps(a.p, a.r, b.l, b.p, tol);
			for q in 0..n {
				let t = q as f32 / n as f32;
				let mut k = a.mix(b, t);
				k.p = cubic(a.p, a.r, b.l, b.p, t);
				(k.l, k.r) = (k.p, k.p);
				k.sel = a.sel && b.sel;
				out.push(k);
			}
		}
		if !self.closed && let Some(k) = self.knots.last() {
			let mut k = k.clone();
			(k.l, k.r) = (k.p, k.p);
			out.push(k);
		}
		Path { knots: out, closed: self.closed }
	}
	pub fn length(&self) -> f32 {
		(0..self.segs()).map(|i| self.seg(i)).map(|(a, b)| a.p.distance(b.p)).sum()
	}
	/// Put a knot into segment `i` at `t` without changing the shape. Returns its number.
	pub fn insert(&mut self, i: usize, t: f32) -> usize {
		let j = (i + 1) % self.knots.len();
		let (a, b) = (self.knots[i].clone(), self.knots[j].clone());
		let mut k = a.mix(&b, t);
		if a.r != a.p || b.l != b.p {
			let (ar, kl, kp, kr, bl) = cubic_split(a.p, a.r, b.l, b.p, t);
			(k.l, k.p, k.r) = (kl, kp, kr);
			self.knots[i].r = ar;
			self.knots[j].l = bl;
		}
		self.knots.insert(i + 1, k);
		i + 1
	}
	/// Points an even `step` apart on the polyline; both ends stay.
	pub fn resample(&self, step: f32) -> Path {
		let n = self.knots.len();
		let len = self.length();
		if n < 2 || len <= 0.0 || !step.is_finite() || step <= 0.0 {
			return self.clone();
		}
		let count = ((len / step).round().max(if self.closed { 3.0 } else { 1.0 }) as usize).min(1_000_000);
		self.spread(count)
	}
	/// `count` even pieces.
	pub fn spread(&self, count: usize) -> Path {
		let len = self.length();
		let count = count.max(1);
		if self.knots.len() < 2 || len <= 0.0 {
			return self.clone();
		}
		let mut out = Vec::with_capacity(count + 1);
		let (mut i, mut done) = (0, 0.0);
		let last = self.segs() - 1;
		let mut l = self.seg(0).0.p.distance(self.seg(0).1.p);
		for k in 0..if self.closed { count } else { count + 1 } {
			let want = len * k as f32 / count as f32;
			while done + l < want && i < last {
				done += l;
				i += 1;
				l = self.seg(i).0.p.distance(self.seg(i).1.p);
			}
			let (a, b) = self.seg(i);
			out.push(a.mix(b, if l > 0.0 { ((want - done) / l).clamp(0.0, 1.0) } else { 0.0 }));
		}
		Path { knots: out, closed: self.closed }
	}
	/// Laplacian smoothing of the chosen parts; ends of an open path stay.
	pub fn smooth(&mut self, factor: f32, times: usize, pos: bool, width: bool, alpha: bool) {
		let n = self.knots.len();
		if n < 3 {
			return;
		}
		for _ in 0..times {
			let old: Vec<(Vec3, f32, f32)> = self.knots.iter().map(|k| (k.p, k.w, k.a)).collect();
			let ends = if self.closed { 0..n } else { 1..n - 1 };
			for i in ends {
				let (a, b, c) = (old[(i + n - 1) % n], old[i], old[(i + 1) % n]);
				let k = &mut self.knots[i];
				if pos {
					let d = (a.0 * 0.25 + b.0 * 0.5 + c.0 * 0.25 - b.0) * factor;
					k.shift(d);
				}
				if width {
					k.w += (a.1 * 0.25 + b.1 * 0.5 + c.1 * 0.25 - b.1) * factor;
				}
				if alpha {
					k.a += (a.2 * 0.25 + b.2 * 0.5 + c.2 * 0.25 - b.2) * factor;
				}
			}
		}
	}
	/// Handles that make a smooth curve through the points (Catmull-Rom).
	pub fn auto_handles(&mut self) {
		let n = self.knots.len();
		for i in 0..n {
			let p = self.knots[i].p;
			let prev = if i > 0 { Some(i - 1) } else { self.closed.then_some(n - 1) }.map(|j| self.knots[j].p);
			let next = if i + 1 < n { Some(i + 1) } else { self.closed.then_some(0) }.map(|j| self.knots[j].p);
			let dir = match (prev, next) {
				(Some(a), Some(b)) => (b - a).normalize_or_zero(),
				(Some(a), None) => (p - a).normalize_or_zero(),
				(None, Some(b)) => (b - p).normalize_or_zero(),
				_ => Vec3::ZERO,
			};
			self.knots[i].l = p - dir * prev.map_or(0.0, |a| a.distance(p) / 3.0);
			self.knots[i].r = p + dir * next.map_or(0.0, |b| b.distance(p) / 3.0);
		}
	}
}

/// The stroke as editable paths.
pub fn paths(s: &Stroke) -> Vec<Path> {
	let n = s.points.len();
	let curved = s.handles.len() == n;
	let groups: Vec<&Buf<f32>> = s.groups.values().filter(|g| g.len() == n).collect();
	contours(s)
		.map(|r| Path {
			closed: s.cyclic,
			knots: r
				.map(|i| {
					let p = s.points[i];
					let (l, h) = if curved { (Vec3::new(s.handles[i][0], s.handles[i][1], s.handles[i][2]), Vec3::new(s.handles[i][3], s.handles[i][4], s.handles[i][5])) } else { (p, p) };
					Knot {
						p,
						l,
						r: h,
						w: if s.pressure.len() == n { s.pressure[i] } else { 1.0 },
						a: if s.opacity.len() == n { s.opacity[i] } else { 1.0 },
						c: if s.colors.len() == n { s.colors[i] } else { Vec4::ZERO },
						g: groups.iter().map(|g| g[i]).collect(),
						sel: s.point_selected.get(i).is_some_and(|x| *x != 0),
					}
				})
				.collect(),
		})
		.collect()
}
/// Put paths back. Colours, pressure and opacity are stored only when the stroke had them or they vary.
pub fn set_paths(s: &mut Stroke, list: &[Path]) {
	let n = s.points.len();
	let all = || list.iter().flat_map(|p| &p.knots);
	let has = Has {
		w: (s.pressure.len() == n && n > 0) || all().any(|k| k.w != 1.0),
		a: (s.opacity.len() == n && n > 0) || all().any(|k| k.a != 1.0),
		c: (s.colors.len() == n && n > 0) || all().any(|k| k.c != Vec4::ZERO),
		sel: all().any(|k| k.sel),
	};
	let groups: Vec<String> = s.groups.iter().filter(|g| g.1.len() == n && n > 0).map(|g| g.0.clone()).collect();
	if !groups.is_empty() && all().all(|k| k.g.len() == groups.len()) {
		let new: BTreeMap<String, Buf<f32>> = groups.into_iter().enumerate().map(|(j, name)| (name, all().map(|k| k.g[j]).collect())).collect();
		s.groups = new;
	} else {
		s.groups.clear();
	}
	s.handles = if all().any(Knot::curved) { all().map(|k| [k.l.x, k.l.y, k.l.z, k.r.x, k.r.y, k.r.z]).collect() } else { Buf::default() };
	s.pressure = if has.w { all().map(|k| k.w).collect() } else { Buf::default() };
	s.opacity = if has.a { all().map(|k| k.a).collect() } else { Buf::default() };
	s.colors = if has.c { all().map(|k| k.c).collect() } else { Buf::default() };
	s.point_selected = if has.sel { all().map(|k| k.sel as u8).collect() } else { Buf::default() };
	s.points = all().map(|k| k.p).collect();
	let mut at = 0u32;
	s.contours = list
		.iter()
		.filter(|p| !p.knots.is_empty())
		.map(|p| {
			let a = at;
			at += p.knots.len() as u32;
			a
		})
		.skip(1)
		.collect();
	if let Some(p) = list.first() {
		s.cyclic = p.closed;
	}
}
/// Move all points and handles through a function.
pub fn map_points(s: &mut Stroke, f: impl Fn(Vec3) -> Vec3) {
	s.points = s.points.iter().map(|p| f(*p)).collect();
	if !s.handles.is_empty() {
		s.handles = s
			.handles
			.iter()
			.map(|h| {
				let (a, b) = (f(Vec3::new(h[0], h[1], h[2])), f(Vec3::new(h[3], h[4], h[5])));
				[a.x, a.y, a.z, b.x, b.y, b.z]
			})
			.collect();
	}
}
/// Mean scale of a matrix in the drawing plane: what line widths grow by.
pub fn plane_scale(m: &Mat4) -> f32 {
	m.x_axis.truncate().cross(m.y_axis.truncate()).length().sqrt()
}

// ---- simplification and fitting

/// Points to keep so that nothing moves by more than `tol` (Ramer, Douglas and Peucker). Pressure counts as width `w`.
pub fn simplify(p: &[Vec3], w: &[f32], tol: f32) -> Vec<usize> {
	let n = p.len();
	if n < 3 {
		return (0..n).collect();
	}
	let q = |i: usize| p[i].extend(w.get(i).copied().unwrap_or(0.0));
	let mut keep = vec![false; n];
	(keep[0], keep[n - 1]) = (true, true);
	let mut stack = vec![(0, n - 1)];
	while let Some((a, b)) = stack.pop() {
		if b <= a + 1 {
			continue;
		}
		let (pa, d) = (q(a), q(b) - q(a));
		let l2 = d.length_squared();
		let (mut far, mut at) = (-1.0, a);
		for i in a + 1..b {
			let v = q(i) - pa;
			let t = if l2 > 0.0 { (v.dot(d) / l2).clamp(0.0, 1.0) } else { 0.0 };
			let e = (v - d * t).length_squared();
			if e > far {
				(far, at) = (e, i);
			}
		}
		if far > tol * tol {
			keep[at] = true;
			stack.push((a, at));
			stack.push((at, b));
		}
	}
	(0..n).filter(|i| keep[*i]).collect()
}

/// Cubics through a list of points to within `tol`: P. Schneider, "An Algorithm for Automatically Fitting Digitized
/// Curves", Graphics Gems, 1990. Corners sharper than `corner` radians stay corners. Returns knots with handles and the
/// number of the point each one stands on.
pub fn fit(p: &[Vec3], closed: bool, tol: f32, corner: f32) -> Vec<(usize, Vec3, Vec3, Vec3)> {
	// doubled points have no direction
	let mut idx: Vec<usize> = Vec::with_capacity(p.len());
	for i in 0..p.len() {
		if idx.last().is_none_or(|j| p[*j].distance_squared(p[i]) > 1e-14) {
			idx.push(i);
		}
	}
	if closed && idx.len() > 1 && p[idx[0]].distance_squared(p[*idx.last().unwrap()]) <= 1e-14 {
		idx.pop();
	}
	let n = idx.len();
	if n < 2 || (closed && n < 3) {
		return idx.iter().map(|&i| (i, p[i], p[i], p[i])).collect();
	}
	let at = |i: usize| p[idx[i % n]];
	let turn = |i: usize| {
		let (a, b) = ((at(i) - at(i + n - 1)).normalize_or_zero(), (at(i + 1) - at(i)).normalize_or_zero());
		a.dot(b).clamp(-1.0, 1.0).acos()
	};
	let mut breaks: Vec<usize> = Vec::new();
	if closed {
		breaks.extend((0..n).filter(|&i| turn(i) > corner));
		if breaks.is_empty() {
			breaks.push(0);
		}
		let first = breaks[0];
		breaks.push(first + n);
	} else {
		breaks.push(0);
		breaks.extend((1..n - 1).filter(|&i| turn(i) > corner));
		breaks.push(n - 1);
	}
	let smooth_loop = closed && breaks.len() == 2 && turn(breaks[0]) <= corner;
	let mut segs: Vec<([Vec3; 4], usize, usize)> = Vec::new();
	for w in breaks.windows(2) {
		let pts: Vec<Vec3> = (w[0]..=w[1]).map(at).collect();
		let m = pts.len();
		let (mut t0, mut t1) = (end_tangent(&pts, false), end_tangent(&pts, true));
		if smooth_loop {
			let t = (at(w[0] + 1) - at(w[0] + n - 1)).normalize_or(t0);
			(t0, t1) = (t, -t);
		}
		fit_part(&pts, 0, m - 1, t0, t1, tol, w[0], &mut segs, 0);
	}
	let mut out: Vec<(usize, Vec3, Vec3, Vec3)> = Vec::with_capacity(segs.len() + 1);
	for (b, i, j) in &segs {
		match out.last_mut() {
			Some(l) => l.3 = b[1],
			None => out.push((idx[i % n], b[0], b[0], b[1])),
		}
		out.push((idx[j % n], b[3], b[2], b[3]));
	}
	if closed && out.len() > 1 {
		let last = out.pop().unwrap();
		out[0].2 = last.2;
	}
	out
}
/// Direction of a line at its end: that of the parabola closest to the first points. A plain chord would lean into bends.
fn end_tangent(p: &[Vec3], end: bool) -> Vec3 {
	let n = p.len();
	let k = (n / 8).clamp(2, 6).min(n - 1);
	let at = |i: usize| if end { p[n - 1 - i] } else { p[i] };
	let (o, mut len) = (at(0), 0.0);
	let (mut s2, mut s3, mut s4, mut x1, mut x2) = (0.0, 0.0, 0.0, Vec3::ZERO, Vec3::ZERO);
	for i in 1..=k {
		len += at(i).distance(at(i - 1));
		let d = at(i) - o;
		(s2, s3, s4) = (s2 + len * len, s3 + len * len * len, s4 + len * len * len * len);
		(x1, x2) = (x1 + d * len, x2 + d * len * len);
	}
	let chord = (at(k) - o).normalize_or((at(1) - o).normalize_or_zero());
	let det = s2 * s4 - s3 * s3;
	if k < 2 || det <= 1e-4 * s2 * s4 {
		return chord;
	}
	let t = (x1 * s4 - x2 * s3).normalize_or(chord);
	// a shaky start must not send the curve sideways
	if t.dot(chord) > 0.7 { t } else { chord }
}
fn fit_part(p: &[Vec3], a: usize, b: usize, t0: Vec3, t1: Vec3, tol: f32, base: usize, out: &mut Vec<([Vec3; 4], usize, usize)>, depth: u32) {
	let dist = p[a].distance(p[b]);
	if b - a == 1 {
		out.push(([p[a], p[a] + t0 * dist / 3.0, p[b] + t1 * dist / 3.0, p[b]], base + a, base + b));
		return;
	}
	let mut u: Vec<f32> = Vec::with_capacity(b - a + 1);
	u.push(0.0);
	for i in a + 1..=b {
		u.push(u[u.len() - 1] + p[i].distance(p[i - 1]));
	}
	let l = u[u.len() - 1].max(1e-20);
	u.iter_mut().for_each(|x| *x /= l);
	let error = |c: &[Vec3; 4], u: &[f32]| {
		let (mut e, mut at) = (0.0f32, (a + b) / 2);
		for i in a + 1..b {
			let d = cubic(c[0], c[1], c[2], c[3], u[i - a]).distance_squared(p[i]);
			if d > e {
				(e, at) = (d, i);
			}
		}
		(e, at)
	};
	let mut c = generate(p, a, b, &u, t0, t1);
	let (mut e, mut at) = error(&c, &u);
	if e > tol * tol && e < tol * tol * 16.0 {
		for _ in 0..4 {
			reparam(&c, p, a, &mut u);
			c = generate(p, a, b, &u, t0, t1);
			(e, at) = error(&c, &u);
			if e <= tol * tol {
				break;
			}
		}
	}
	if e <= tol * tol || depth > 60 {
		out.push((c, base + a, base + b));
		return;
	}
	let at = at.clamp(a + 1, b - 1);
	let t = (p[at - 1] - p[at + 1]).normalize_or((p[at - 1] - p[at]).normalize_or(-t0));
	fit_part(p, a, at, t0, t, tol, base, out, depth + 1);
	fit_part(p, at, b, -t, t1, tol, base, out, depth + 1);
}
fn generate(p: &[Vec3], a: usize, b: usize, u: &[f32], t0: Vec3, t1: Vec3) -> [Vec3; 4] {
	let (first, last) = (p[a], p[b]);
	let (mut c00, mut c01, mut c11, mut x0, mut x1) = (0f64, 0f64, 0f64, 0f64, 0f64);
	for i in a..=b {
		let t = u[i - a];
		let s = 1.0 - t;
		let (b0, b1, b2, b3) = (s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t);
		let (v0, v1) = (t0 * b1, t1 * b2);
		c00 += v0.dot(v0) as f64;
		c01 += v0.dot(v1) as f64;
		c11 += v1.dot(v1) as f64;
		let d = p[i] - (first * (b0 + b1) + last * (b2 + b3));
		x0 += v0.dot(d) as f64;
		x1 += v1.dot(d) as f64;
	}
	let det = c00 * c11 - c01 * c01;
	let (mut l0, mut l1) = if det.abs() > 1e-12 { ((x0 * c11 - x1 * c01) / det, (c00 * x1 - c01 * x0) / det) } else { (0.0, 0.0) };
	let d = first.distance(last) as f64;
	if l0 < 1e-6 * d || l1 < 1e-6 * d || !(l0 + l1).is_finite() || l0 > 100.0 * d + 1.0 || l1 > 100.0 * d + 1.0 {
		(l0, l1) = (d / 3.0, d / 3.0);
	}
	[first, first + t0 * l0 as f32, last + t1 * l1 as f32, last]
}
/// One Newton step for every parameter towards its nearest point.
fn reparam(c: &[Vec3; 4], p: &[Vec3], a: usize, u: &mut [f32]) {
	let (d0, d1, d2) = ((c[1] - c[0]) * 3.0, (c[2] - c[1]) * 3.0, (c[3] - c[2]) * 3.0);
	let (e0, e1) = ((d1 - d0) * 2.0, (d2 - d1) * 2.0);
	for (i, t) in u.iter_mut().enumerate() {
		let s = 1.0 - *t;
		let q = cubic(c[0], c[1], c[2], c[3], *t) - p[a + i];
		let q1 = d0 * (s * s) + d1 * (2.0 * s * *t) + d2 * (*t * *t);
		let q2 = e0 * s + e1 * *t;
		let den = q1.dot(q1) + q.dot(q2);
		if den.abs() > 1e-20 {
			*t = (*t - q.dot(q1) / den).clamp(0.0, 1.0);
		}
	}
}
/// Replace the points of a path by a fitted curve.
pub fn fit_path(p: &Path, tol: f32, corner: f32) -> Path {
	let flat = p.flat(tol * 0.25);
	let pts = flat.points();
	let knots = fit(&pts, p.closed, tol, corner)
		.into_iter()
		.map(|(i, q, l, r)| Knot { p: q, l, r, ..flat.knots[i].clone() })
		.collect();
	Path { knots, closed: p.closed }
}

// ---- plane geometry

pub fn area(p: &[Vec2]) -> f32 {
	let n = p.len();
	(0..n).map(|i| (p[i] - p[0]).perp_dot(p[(i + 1) % n] - p[0])).sum::<f32>() * 0.5
}
pub fn winding(poly: &[Vec2], q: Vec2) -> i32 {
	let n = poly.len();
	let mut w = 0;
	for i in 0..n {
		let (a, b) = (poly[i], poly[(i + 1) % n]);
		if (a.y <= q.y) != (b.y <= q.y) {
			let side = (b - a).perp_dot(q - a);
			if a.y <= q.y && side > 0.0 {
				w += 1;
			} else if a.y > q.y && side < 0.0 {
				w -= 1;
			}
		}
	}
	w
}
pub fn inside(s: &Stroke, polys: &[Vec<Vec2>], q: Vec2) -> bool {
	let w: i32 = polys.iter().map(|p| winding(p, q)).sum();
	if s.fill_rule == r3d_core::FillRule::EvenOdd { polys.iter().map(|p| winding(p, q).abs()).sum::<i32>() % 2 != 0 } else { w != 0 }
}
pub fn seg_dist(p: Vec2, a: Vec2, b: Vec2) -> (f32, f32) {
	let d = b - a;
	let l = d.length_squared();
	let t = if l > 0.0 { ((p - a).dot(d) / l).clamp(0.0, 1.0) } else { 0.0 };
	(p.distance(a + d * t), t)
}
/// Where two segments cross, as shares of both.
pub fn cross(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> Option<(f32, f32)> {
	let (r, s) = (b - a, d - c);
	let den = r.perp_dot(s);
	if den.abs() <= 1e-12 * (r.length() * s.length()).max(1e-20) {
		return None;
	}
	let q = c - a;
	let (t, u) = (q.perp_dot(s) / den, q.perp_dot(r) / den);
	((0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u)).then_some((t, u))
}

/// Three dimensions of a value that varies smoothly at random, in -1..1.
pub fn noise3(x: f32, seed: u32) -> Vec3 {
	Vec3::new(noise(x, seed), noise(x, seed ^ 0x5bd1_e995), noise(x, seed ^ 0x1b87_3593))
}
/// Value noise in -1..1 with a new value at every whole number.
pub fn noise(x: f32, seed: u32) -> f32 {
	let i = x.floor();
	let f = x - i;
	let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
	let h = |k: i32| rand(k as u32, seed) * 2.0 - 1.0;
	h(i as i32) * (1.0 - u) + h(i as i32 + 1) * u
}
/// Even random number in 0..1 from two whole numbers.
pub fn rand(i: u32, seed: u32) -> f32 {
	let mut x = (i as u64 | (seed as u64) << 32).wrapping_add(0x9e37_79b9_7f4a_7c15);
	x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
	x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
	((x ^ (x >> 31)) >> 40) as f32 / (1u64 << 24) as f32
}
pub fn project(m: &Mat4, p: Vec3) -> Vec4 {
	*m * p.extend(1.0)
}
#[allow(dead_code)]
fn _swizzle(v: Vec4) -> Vec3 {
	v.xyz()
}

#[cfg(test)]
mod tests {
	use super::*;
	fn circle(n: usize, r: f32) -> Vec<Vec3> {
		(0..n).map(|i| (i as f32 / n as f32 * std::f32::consts::TAU).sin_cos()).map(|(s, c)| Vec3::new(c * r, s * r, 0.0)).collect()
	}
	#[test]
	fn fitted_circle_is_a_circle() {
		let p = circle(200, 2.0);
		let k = fit(&p, true, 0.005, 1.0);
		assert!((3..=8).contains(&k.len()), "{} knots", k.len());
		let mut s = Stroke { cyclic: true, ..Default::default() };
		set_paths(&mut s, &[Path { closed: true, knots: k.iter().map(|k| Knot { l: k.2, r: k.3, ..Knot::new(k.1) }).collect() }]);
		each_line(&s, 0.001, &mut |l| {
			for q in l.p {
				assert!((q.length() - 2.0).abs() < 0.01, "{q}");
			}
		});
	}
	#[test]
	fn corners_survive_fitting() {
		let mut p = Vec::new();
		for (a, b) in [(Vec3::ZERO, Vec3::X), (Vec3::X, Vec3::new(1.0, 1.0, 0.0))] {
			p.extend((0..20).map(|i| a.lerp(b, i as f32 / 20.0)));
		}
		p.push(Vec3::new(1.0, 1.0, 0.0));
		let k = fit(&p, false, 0.001, 0.8);
		assert_eq!(k.len(), 3);
		assert!(k[1].1.distance(Vec3::X) < 1e-6);
	}
	#[test]
	fn simplify_and_resample() {
		let p: Vec<Vec3> = (0..=100).map(|i| Vec3::new(i as f32 * 0.1, 0.0, 0.0)).collect();
		assert_eq!(simplify(&p, &[], 1e-4), [0, 100]);
		let q = Path::new(p, false).resample(0.5);
		assert_eq!(q.knots.len(), 21);
		assert!((q.knots[7].p.x - 3.5).abs() < 1e-4);
	}
	#[test]
	fn cuts_and_splits() {
		let l = Line::new(vec![Vec3::ZERO, Vec3::X, Vec3::new(1.0, 1.0, 0.0)], false);
		let c = l.view().cut(&l.view().distances(), 0.5, 1.5);
		assert_eq!(c.p, [Vec3::new(0.5, 0.0, 0.0), Vec3::X, Vec3::new(1.0, 0.5, 0.0)]);
		let mut p = Path { knots: vec![Knot { r: Vec3::Y, ..Knot::new(Vec3::ZERO) }, Knot { l: Vec3::new(1.0, 1.0, 0.0), ..Knot::new(Vec3::X) }], closed: false };
		let before = cubic(Vec3::ZERO, Vec3::Y, Vec3::new(1.0, 1.0, 0.0), Vec3::X, 0.15);
		p.insert(0, 0.3);
		let (a, b) = p.seg(0);
		assert!(cubic(a.p, a.r, b.l, b.p, 0.5).distance(before) < 1e-6);
	}
	#[test]
	fn winding_of_a_square() {
		let q = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y];
		assert_eq!((winding(&q, Vec2::splat(0.5)), winding(&q, Vec2::splat(1.5)), area(&q)), (1, 0, 1.0));
	}
}
