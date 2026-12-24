//! New control points for curves: cutting ends off, other kinds of curves, round corners, finer steps.
use super::*;
use crate::spline::{ALIGNED, AUTO, BEZIER, CATMULL, Curves, FREE, NURBS, POLY, VECTOR};
use glam::{Quat, Vec3};
use r3d_core::Buf;
use r3d_nodes::field::{Col, Vals};
use std::ops::Range;

/// What there was.
struct Old {
	c: Curves,
	left: Buf<Vec3>,
	right: Buf<Vec3>,
	tl: Vals<i32>,
	tr: Vals<i32>,
	kind: Vals<i32>,
	cyclic: Vals<bool>,
	thirds: Vals<bool>,
}
impl Old {
	fn new(c: &Curves) -> Old {
		let c = c.settle();
		let handles = |n: &str| match c.point.get(n) {
			Some(Col::Vec(b)) => b.clone(),
			_ => c.positions.clone(),
		};
		Old { left: handles("handle_left"), right: handles("handle_right"), tl: c.of_point("handle_type_left"), tr: c.of_point("handle_type_right"), kind: c.of_curve("curve_type"), cyclic: c.of_curve("cyclic"), thirds: c.of_curve("nurbs_bezier"), c }
	}
	/// Place on the piece after a control point and the direction there: a third of the derivative.
	fn piece(&self, kind: i32, r: &Range<usize>, cyclic: bool, k: usize, t: f32) -> (Vec3, Vec3) {
		let (p, n) = (&self.c.positions, r.len());
		let (a, b) = (r.start + k % n, r.start + (k + 1) % n);
		let (q0, q3) = (p[a], p[b]);
		let (q1, q2) = match kind {
			BEZIER => (self.right[a], self.left[b]),
			CATMULL => {
				let (x, y) = self.slopes(r, cyclic, k);
				(q0 + x, q3 - y)
			}
			_ => (q0 + (q3 - q0) / 3.0, q3 + (q0 - q3) / 3.0),
		};
		let s = 1.0 - t;
		(q0 * (s * s * s) + q1 * (3.0 * s * s * t) + q2 * (3.0 * s * t * t) + q3 * (t * t * t), (q1 - q0) * (s * s) + (q2 - q1) * (2.0 * s * t) + (q3 - q2) * (t * t))
	}
	/// A third of the direction of a Catmull-Rom curve at both ends of a piece.
	fn slopes(&self, r: &Range<usize>, cyclic: bool, k: usize) -> (Vec3, Vec3) {
		let n = r.len() as isize;
		let at = |i: isize| self.c.positions[r.start + if cyclic { i.rem_euclid(n) } else { i.clamp(0, n - 1) } as usize];
		let k = k as isize;
		((at(k + 1) - at(k - 1)) / 6.0, (at(k + 2) - at(k)) / 6.0)
	}
}
/// Curves put together point by point.
struct Made {
	p: Vec<Vec3>,
	l: Vec<Vec3>,
	r: Vec<Vec3>,
	tl: Vec<i32>,
	tr: Vec<i32>,
	from: Mixer,
	sizes: Vec<u32>,
	kind: Vec<i32>,
	cyclic: Vec<bool>,
	thirds: Vec<bool>,
	begun: usize,
}
impl Made {
	fn new() -> Made {
		Made { from: Mixer::new(), p: vec![], l: vec![], r: vec![], tl: vec![], tr: vec![], sizes: vec![], kind: vec![], cyclic: vec![], thirds: vec![], begun: 0 }
	}
	fn point(&mut self, p: Vec3, [l, r]: [Vec3; 2], [tl, tr]: [i32; 2], from: &[(u32, f32)]) {
		self.p.push(p);
		self.l.push(l);
		self.r.push(r);
		self.tl.push(tl);
		self.tr.push(tr);
		self.from.push(from);
	}
	fn plain(&mut self, p: Vec3, from: &[(u32, f32)]) {
		self.point(p, [p; 2], [AUTO; 2], from);
	}
	fn same(&mut self, o: &Old, k: usize) {
		self.point(o.c.positions[k], [o.left[k], o.right[k]], [o.tl.at(k), o.tr.at(k)], &[(k as u32, 1.0)]);
	}
	fn end(&mut self, kind: i32, cyclic: bool, thirds: bool) {
		self.sizes.push((self.p.len() - self.begun) as u32);
		self.begun = self.p.len();
		self.kind.push(kind);
		self.cyclic.push(cyclic);
		self.thirds.push(thirds);
	}
	fn copy(&mut self, o: &Old, i: usize) {
		o.c.range(i).for_each(|k| self.same(o, k));
		self.end(o.kind.at(i), o.cyclic.at(i), o.thirds.at(i));
	}
	fn finish(self, c: &Curves) -> Curves {
		let mut o = Curves { offsets: offsets(self.sizes).into(), materials: c.materials.clone(), base: c.base.clone(), curve: c.curve.clone(), ..Default::default() };
		let bezier = self.kind.contains(&BEZIER);
		o.point = c.point.iter().filter(|a| !a.0.starts_with("handle_")).map(|(k, v)| (k.clone(), self.from.col(v))).collect();
		if bezier {
			o.point.insert("handle_left".into(), Col::Vec(self.l.into()));
			o.point.insert("handle_right".into(), Col::Vec(self.r.into()));
			o.point.insert("handle_type_left".into(), Col::Int(self.tl.into()));
			o.point.insert("handle_type_right".into(), Col::Int(self.tr.into()));
		}
		let mut put = |name: &str, needed: bool, v: Col| {
			if needed || o.curve.contains_key(name) {
				o.curve.insert(name.into(), v);
			}
		};
		put("curve_type", self.kind.iter().any(|k| *k != POLY), Col::Int(self.kind.into()));
		put("cyclic", self.cyclic.contains(&true), Col::Bool(self.cyclic.into()));
		put("nurbs_bezier", self.thirds.contains(&true), Col::Bool(self.thirds.into()));
		o.positions = self.p.into();
		o
	}
}

/// Only the part between two lengths. A closed curve that ends before it starts goes round past its first point.
pub fn trim(c: &Curves, pick: &dyn Fn(usize) -> bool, part: &dyn Fn(usize) -> (f32, f32)) -> Curves {
	let (o, e) = (Old::new(c), c.evaluated());
	let mut m = Made::new();
	for i in 0..c.curves() {
		let (r, er) = (c.range(i), e.range(i));
		if !pick(i) || r.is_empty() {
			m.copy(&o, i);
			continue;
		}
		let (total, cyclic, kind) = (e.total[i], o.cyclic.at(i), o.kind.at(i));
		let (a, b) = part(i);
		let (a, b) = (a.clamp(0.0, total), b.clamp(0.0, total));
		let round = cyclic && a > b;
		let b = if round { b } else { b.max(a) };
		if kind == NURBS || r.len() < 2 {
			// what is left of it can no longer be told by its control points
			let put = |m: &mut Made, (k, w): ([u32; 2], [f32; 2])| {
				let mut from = Vec::new();
				for (k, w) in k.iter().zip(w).filter(|x| x.1 != 0.0) {
					from.extend(e.src.row(*k as usize).iter().map(|(s, x)| (*s, x * w)));
				}
				m.plain(e.positions[k[0] as usize] * w[0] + e.positions[k[1] as usize] * w[1], &from);
			};
			put(&mut m, e.locate(i, a));
			let on = |k: &usize| if round { e.along[*k] > a } else { e.along[*k] > a && e.along[*k] < b };
			let first = er.clone().filter(on);
			let second = er.filter(|k| round && e.along[*k] < b);
			first.chain(second).for_each(|k| put(&mut m, ([k as u32; 2], [1.0, 0.0])));
			if b > a || round {
				put(&mut m, e.locate(i, b));
			}
			m.end(POLY, false, false);
			continue;
		}
		let n = r.len();
		// number of the control point before a length, and how much of the way to the next one
		let place = |l: f32| -> f32 {
			let (k, w) = e.locate(i, l);
			let k = k[0];
			let j = e.knots[r.clone()].partition_point(|x| *x <= k).max(1) - 1;
			let first = e.knots[r.start + j];
			let next = if j + 1 < n { e.knots[r.start + j + 1] } else { er.end as u32 };
			j as f32 + ((k - first) as f32 + w[1]) / (next - first).max(1) as f32
		};
		let (x, y) = (place(a), place(b) + if round { n as f32 } else { 0.0 });
		const NEAR: f32 = 1e-5;
		let mut stops = vec![x];
		stops.extend((0..=2 * n).map(|k| k as f32).filter(|k| *k > x + NEAR && *k < y - NEAR));
		if y > x + NEAR {
			stops.push(y);
		}
		let last = stops.len() - 1;
		// the piece a stop lies on as the end of what comes before, or as the start of what follows
		let at = |x: f32, before: bool| -> (usize, f32) {
			let k = (x + NEAR).floor();
			let t = (x - k).max(0.0);
			if (before || (!cyclic && k as usize + 1 >= n)) && t <= NEAR && k >= 1.0 { (k as usize - 1, 1.0) } else { (k as usize, if t <= NEAR { 0.0 } else { t }) }
		};
		for (s, x) in stops.iter().enumerate() {
			let (k, t) = at(*x, false);
			let (p, d) = o.piece(kind, &r, cyclic, k, t);
			let (kb, tb) = at(*x, true);
			let db = o.piece(kind, &r, cyclic, kb, tb).1;
			let start = if s == 0 { kb as f32 } else { stops[s - 1] };
			let (id, next) = (r.start + k % n, r.start + (k + 1) % n);
			// an end that is a control point keeps the handle that leads nowhere
			let whole = (t == 0.0 || t == 1.0).then_some(if t == 1.0 { next } else { id });
			let left = match whole {
				Some(w) if s == 0 => o.left[w],
				_ => p - db * (tb - (start - kb as f32).max(0.0)),
			};
			let right = match whole {
				Some(w) if s == last => o.right[w],
				_ => p + d * ((if s == last { k as f32 + 1.0 } else { stops[s + 1] }) - k as f32).min(1.0) - d * t,
			};
			let kinds = match whole {
				Some(w) => [o.tl.at(w), o.tr.at(w)].map(|k| if k == VECTOR { k } else { FREE }),
				None => [FREE; 2],
			};
			m.point(p, [left, right], kinds, &[(id as u32, 1.0 - t), (next as u32, t)]);
		}
		m.end(kind, false, false);
	}
	m.finish(c)
}

/// Another kind of curve. Between Bézier, Catmull-Rom and NURBS curves the shape stays; straight pieces stay straight.
pub fn retype(c: &Curves, pick: &dyn Fn(usize) -> bool, to: i32) -> Curves {
	let o = Old::new(c);
	let mut m = Made::new();
	let (mut order, mut clamped) = (c.of_curve::<i32>("nurbs_order").buf(c.curves()).to_vec(), c.of_curve::<bool>("nurbs_endpoint").buf(c.curves()).to_vec());
	for i in 0..c.curves() {
		let (r, kind, cyclic) = (c.range(i), o.kind.at(i), o.cyclic.at(i));
		if !pick(i) || kind == to || r.len() < 2 {
			m.copy(&o, i);
			if pick(i) {
				m.kind[i] = to;
			}
			continue;
		}
		let n = r.len();
		let handles = |k: usize| -> [Vec3; 2] {
			let p = c.positions[r.start + k];
			match kind {
				BEZIER => [o.left[r.start + k], o.right[r.start + k]],
				CATMULL => {
					// at the ends the curve goes on the way it came
					let d = o.slopes(&r, cyclic, k).0;
					[p - d, p + d]
				}
				_ => {
					let to = |j: isize| -> Option<Vec3> {
						let j = k as isize + j;
						(cyclic || (j >= 0 && j < n as isize)).then(|| (c.positions[r.start + j.rem_euclid(n as isize) as usize] - p) / 3.0)
					};
					let (a, b) = (to(-1), to(1));
					[p + a.or(b.map(|b| -b)).unwrap_or_default(), p + b.or(a.map(|a| -a)).unwrap_or_default()]
				}
			}
		};
		match to {
			NURBS if kind == BEZIER || kind == CATMULL => {
				for k in 0..n {
					let from = [((r.start + k) as u32, 1.0)];
					let [a, b] = handles(k);
					[a, c.positions[r.start + k], b].iter().for_each(|p| m.plain(*p, &from));
				}
				(order[i], clamped[i]) = (4, false);
				m.end(NURBS, cyclic, true);
			}
			NURBS => {
				r.clone().for_each(|k| m.same(&o, k));
				(order[i], clamped[i]) = (4, !cyclic);
				m.end(NURBS, cyclic, false);
			}
			BEZIER if kind == NURBS && !o.thirds.at(i) && n > 3 => {
				// blossoms of a cubic B-spline (Ramshaw 1989): its Bézier points are its values with knots for arguments
				let ends = clamped[i] && !cyclic;
				let pieces = if cyclic { n } else { n - 3 };
				let knot = |j: usize| if ends { (j as f32 - 3.0).clamp(0.0, pieces as f32) } else { j as f32 - 3.0 };
				let blossom = |s: usize, u: [f32; 3]| -> Vec3 {
					let mut d: Vec<Vec3> = (0..4).map(|j| c.positions[r.start + (s + j) % n]).collect();
					for (l, u) in u.iter().enumerate() {
						for j in (l + 1..4).rev() {
							let (a, b) = (knot(s + j), knot(s + j + 3 - l));
							let t = (u - a) / (b - a);
							d[j] = d[j - 1] * (1.0 - t) + d[j] * t;
						}
					}
					d[3]
				};
				for k in 0..if cyclic { n } else { pieces + 1 } {
					let (last, u) = (!cyclic && k == pieces, k as f32);
					let (s, v) = if last { (k - 1, u - 1.0) } else { (k, u + 1.0) };
					let p = blossom(s, [u; 3]);
					let ahead = blossom(s, if last { [v, u, u] } else { [u, u, v] });
					let behind = if last {
						ahead
					} else if k > 0 || cyclic {
						let s = (k + n - 1) % n;
						blossom(s, [s as f32, s as f32 + 1.0, s as f32 + 1.0])
					} else {
						p * 2.0 - ahead
					};
					let from = if ends && (k == 0 || last) { if last { n - 1 } else { 0 } } else { (k + 1) % n };
					m.point(p, [behind, if last { p * 2.0 - ahead } else { ahead }], [ALIGNED; 2], &[((r.start + from) as u32, 1.0)]);
				}
				m.end(BEZIER, cyclic, false);
			}
			BEZIER if kind == NURBS && o.thirds.at(i) && n % 3 == 0 => {
				for k in (r.start + 1..r.end).step_by(3) {
					m.point(c.positions[k], [c.positions[k - 1], c.positions[k + 1]], [FREE; 2], &[(k as u32, 1.0)]);
				}
				m.end(BEZIER, cyclic, false);
			}
			BEZIER => {
				let t = if kind == CATMULL { ALIGNED } else { VECTOR };
				(0..n).for_each(|k| m.point(c.positions[r.start + k], handles(k), [t; 2], &[((r.start + k) as u32, 1.0)]));
				m.end(BEZIER, cyclic, false);
			}
			_ => {
				r.clone().for_each(|k| m.same(&o, k));
				m.end(to, cyclic, false);
			}
		}
	}
	let mut n = m.finish(c);
	if to == NURBS {
		n.curve.insert("nurbs_order".into(), Col::Int(order.into()));
		n.curve.insert("nurbs_endpoint".into(), Col::Bool(clamped.into()));
	}
	n
}

/// Round corners between the control points. Bézier curves get handles, so that one piece per corner is enough for them.
pub fn fillet(c: &Curves, radius: &[f32], count: &[i32], limit_radius: bool, bezier: bool) -> Curves {
	let o = Old::new(c);
	let mut m = Made::new();
	for i in 0..c.curves() {
		let r = c.range(i);
		let (n, s0, cyclic, round) = (r.len(), m.p.len(), o.cyclic.at(i), o.kind.at(i) == BEZIER);
		// directions to both sides, the angle, and how much of the edges an arc takes
		let corner = |k: usize| {
			let id = r.start + k;
			let q = c.positions[id];
			if n < 3 || radius[id] <= 0.0 || (!cyclic && (k == 0 || k + 1 == n)) {
				return None;
			}
			let (u, v) = (c.positions[r.start + (k + n - 1) % n] - q, c.positions[r.start + (k + 1) % n] - q);
			if u.length() < 1e-9 || v.length() < 1e-9 {
				return None;
			}
			let (u, v) = (u.normalize(), v.normalize());
			let turn = std::f32::consts::PI - u.angle_between(v);
			(1e-3..std::f32::consts::PI - 1.6e-3).contains(&turn).then(|| (u, v, turn, radius[id] * (turn * 0.5).tan()))
		};
		let corners: Vec<_> = (0..n).map(corner).collect();
		let wide = |k: usize| corners[k].map_or(0.0, |c| c.3);
		// two arcs that need more than the edge between them share it by their size
		let fits = |a: usize, b: usize| {
			let l = c.positions[r.start + a].distance(c.positions[r.start + b]);
			(l / (wide(a) + wide(b)).max(1e-9)).min(1.0)
		};
		for k in 0..n {
			let id = r.start + k;
			let q = c.positions[id];
			let Some((u, v, turn, mut d)) = corners[k] else {
				m.same(&o, id);
				continue;
			};
			let half = (turn * 0.5).tan();
			if limit_radius {
				d *= fits((k + n - 1) % n, k).min(fits(k, (k + 1) % n));
			}
			let rad = d / half;
			let centre = q + (u + v).normalize() * (rad / (turn * 0.5).cos());
			let (from, axis) = (q + u * d - centre, (u * d - (centre - q)).cross(v * d - (centre - q)).normalize_or(Vec3::Z));
			let pieces = if bezier { 1 } else { count[id].max(1) };
			let h = 4.0 / 3.0 * (turn * 0.25).tan() * rad;
			for j in 0..=pieces {
				let p = centre + Quat::from_axis_angle(axis, turn * j as f32 / pieces as f32) * from;
				let (hands, kinds) = if !bezier { ([p; 2], [VECTOR; 2]) } else if j == 0 { ([p, p - u * h], [VECTOR, ALIGNED]) } else { ([p - v * h, p], [ALIGNED, VECTOR]) };
				m.point(p, hands, kinds, &[(id as u32, 1.0)]);
			}
		}
		// straight handles reach a third of the way to the next point
		let len = m.p.len() - s0;
		if round && bezier && len > 1 {
			// arcs go on in the direction in which they are reached, also where they overlap
			for k in 0..len {
				let (me, prev, next) = (s0 + k, s0 + (k + len - 1) % len, s0 + (k + 1) % len);
				let p = m.p[me];
				if m.tr[me] == ALIGNED && let Some(d) = (p - m.p[prev]).try_normalize() {
					m.r[me] = p + d * m.r[me].distance(p);
				}
				if m.tl[me] == ALIGNED && let Some(d) = (p - m.p[next]).try_normalize() {
					m.l[me] = p + d * m.l[me].distance(p);
				}
			}
		}
		if round && len > 1 {
			for k in 0..len {
				let (prev, next) = ((k > 0 || cyclic).then_some(s0 + (k + len - 1) % len), (k + 1 < len || cyclic).then_some(s0 + (k + 1) % len));
				let p = m.p[s0 + k];
				if let (VECTOR, Some(q)) = (m.tl[s0 + k], prev) {
					m.l[s0 + k] = p + (m.p[q] - p) / 3.0;
				}
				if let (VECTOR, Some(q)) = (m.tr[s0 + k], next) {
					m.r[s0 + k] = p + (m.p[q] - p) / 3.0;
				}
			}
		}
		m.end(o.kind.at(i), cyclic, o.thirds.at(i));
	}
	m.finish(c)
}

/// More control points on the way. The shape stays, but that of NURBS curves follows their points closer.
pub fn subdivide(c: &Curves, cuts: &[i32]) -> Curves {
	let o = Old::new(c);
	let mut m = Made::new();
	for i in 0..c.curves() {
		let (r, kind, cyclic) = (c.range(i), o.kind.at(i), o.cyclic.at(i));
		let n = r.len();
		let parts = |k: usize| if n < 2 || (!cyclic && k + 1 == n) { 1 } else { cuts[r.start + k].max(0) as usize + 1 };
		for k in 0..n {
			let (a, b) = (r.start + k, r.start + (k + 1) % n);
			let last = !cyclic && k + 1 == n;
			let count = parts(k);
			for j in 0..count {
				let t = j as f32 / count as f32;
				let (p, d) = if last { (c.positions[a], Vec3::ZERO) } else { o.piece(kind, &r, cyclic, k, t) };
				let h = 1.0 / count as f32;
				let left = if j > 0 {
					p - d * h
				} else if k > 0 || cyclic {
					// what comes in got shorter too
					p + (o.left[a] - p) / parts((k + n - 1) % n) as f32
				} else {
					o.left[a]
				};
				let kinds = if count == 1 && j == 0 { [o.tl.at(a), o.tr.at(a)] } else { [FREE; 2] };
				m.point(p, [left, if last { o.right[a] } else { p + d * h }], kinds.map(|k| if k == AUTO { FREE } else { k }), &[(a as u32, 1.0 - t), (b as u32, t)]);
			}
		}
		m.end(kind, cyclic, o.thirds.at(i));
	}
	m.finish(c)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn curve(kind: i32, cyclic: bool) -> Curves {
		let p = [(0.0, 0.0, 0.0), (1.0, 0.2, 0.1), (1.5, 1.0, 0.4), (2.5, 0.8, 0.0), (3.0, 1.5, 0.3)].map(|(x, y, z)| Vec3::new(x, y, z));
		let mut c = Curves::line(p.to_vec(), cyclic);
		c.curve.insert("curve_type".into(), Col::Int(vec![kind].into()));
		c.curve.insert("resolution".into(), Col::Int(vec![4].into()));
		c
	}
	fn near(a: &Curves, b: &Curves, e: f32) {
		let (a, b) = (a.evaluated(), b.evaluated());
		assert_eq!(a.positions.len(), b.positions.len());
		a.positions.iter().zip(b.positions.iter()).for_each(|(p, q)| assert!(p.distance(*q) < e, "{p} {q}"));
	}
	#[test]
	fn other_kinds_keep_the_shape() {
		for cyclic in [false, true] {
			for (a, b) in [(BEZIER, NURBS), (CATMULL, BEZIER), (CATMULL, NURBS)] {
				let c = curve(a, cyclic);
				let d = retype(&c, &|_| true, b);
				near(&c, &d, 1e-5);
				assert_eq!(d.positions.len(), if b == NURBS { 15 } else { 5 });
				near(&c, &retype(&d, &|_| true, BEZIER), 1e-5);
			}
			let mut c = curve(NURBS, cyclic);
			c.curve.insert("nurbs_endpoint".into(), Col::Bool(vec![!cyclic].into()));
			near(&c, &retype(&c, &|_| true, BEZIER), 1e-5);
		}
	}
	#[test]
	fn a_part_of_a_curve_lies_on_it() {
		for kind in [POLY, BEZIER, NURBS] {
			for (cyclic, a, b) in [(false, 0.2, 0.7), (true, 0.2, 0.7), (true, 0.7, 0.2), (false, 0.7, 0.2), (true, 0.0, 1.0)] {
				let c = curve(kind, cyclic);
				let l = c.evaluated().total[0];
				let d = trim(&c, &|_| true, &|_| (a * l, b * l));
				let want = if b > a { b - a } else if cyclic { 1.0 + b - a } else { 0.0 } * l;
				assert!((d.evaluated().total[0] - want).abs() < 0.03 * l, "{kind} {cyclic} {a} {b}: {} {want}", d.evaluated().total[0]);
				assert!(!d.of_curve::<bool>("cyclic").at(0));
			}
		}
		let c = trim(&curve(BEZIER, false), &|_| true, &|_| (0.0, 9.0));
		near(&c, &curve(BEZIER, false), 1e-5);
	}
	#[test]
	fn corners_are_rounded() {
		let mut c = Curves::line(vec![Vec3::ZERO, Vec3::X, Vec3::new(1.0, 1.0, 0.0), Vec3::Y], true);
		let f = fillet(&c, &[0.25; 4], &[8; 4], true, false);
		assert_eq!(f.positions.len(), 36);
		let want = 4.0 * 0.5 + std::f32::consts::TAU * 0.25;
		assert!((f.evaluated().total[0] - want).abs() < 0.01, "{}", f.evaluated().total[0]);
		c.curve.insert("curve_type".into(), Col::Int(vec![BEZIER].into()));
		let b = fillet(&c, &[0.25; 4], &[8; 4], true, true);
		assert_eq!(b.positions.len(), 8);
		assert!((b.evaluated().total[0] - want).abs() < 0.01, "{}", b.evaluated().total[0]);
		// arcs that are too large for an edge share it by their size
		let c = Curves::line(vec![Vec3::ZERO, Vec3::X, Vec3::new(1.0, 1.0, 0.0), Vec3::new(3.0, 1.0, 0.0)], false);
		let f = fillet(&c, &[0.0, 0.5, 1.5, 0.0], &[1; 4], true, false);
		assert!(f.positions[1].distance(Vec3::new(0.75, 0.0, 0.0)) < 1e-5 && f.positions[3].distance(Vec3::new(1.0, 0.25, 0.0)) < 1e-5, "{:?}", f.positions);
	}
	#[test]
	fn cuts_keep_the_shape() {
		let mut c = Curves::line(vec![Vec3::X, Vec3::Y, Vec3::NEG_X, Vec3::NEG_Y], true);
		c.curve.insert("curve_type".into(), Col::Int(vec![BEZIER].into()));
		let s = subdivide(&c, &[1, 0, 2, 3]);
		assert_eq!(s.positions.len(), 10);
		assert!(s.evaluated().positions.iter().all(|p| (p.length() - 1.0).abs() < 2e-3));
	}
}
