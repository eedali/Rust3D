//! The outline of a line with a width: two offset sides, joins and caps, as edges for the filler.
//! Widths may change from point to point; the sides are the common tangents of the circles round the points.
use r3d_core::glam::Vec2;
use r3d_core::{CapStyle, JoinStyle};
use std::f32::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dot {
	pub p: Vec2,
	pub r: f32,
}
#[derive(Clone, Copy, Debug)]
pub struct Style {
	pub start: CapStyle,
	pub end: CapStyle,
	pub join: JoinStyle,
	pub miter: f32,
	/// largest distance of a flattened arc from the circle
	pub tol: f32,
}

/// Points of an arc between two directions round `c`, the ends left out. `turn` is signed.
fn arc(c: Vec2, r: f32, from: Vec2, turn: f32, tol: f32, out: &mut Vec<Vec2>) {
	if r <= tol {
		return;
	}
	let step = 2.0 * (1.0 - tol / r).clamp(-1.0, 1.0).acos();
	let n = ((turn.abs() / step.max(0.05)).ceil() as usize).clamp(1, 256);
	if n < 2 {
		return;
	}
	let (s, k) = (turn / n as f32).sin_cos();
	let mut d = from;
	for _ in 1..n {
		d = Vec2::new(d.x * k - d.y * s, d.x * s + d.y * k);
		out.push(c + d * r);
	}
}
/// Direction from a segment's ends to its side: the normal, tilted when the width changes along it.
fn side(a: Dot, b: Dot, s: f32) -> Option<(Vec2, Vec2)> {
	let d = b.p - a.p;
	let l = d.length();
	if l < 1e-7 {
		return None;
	}
	let d = d / l;
	let n = Vec2::new(-d.y, d.x) * s;
	let k = (a.r - b.r) / l;
	// one circle holds the other: no common tangent
	if k.abs() >= 0.999 {
		return Some((n, d));
	}
	Some((n * (1.0 - k * k).sqrt() + d * k, d))
}

/// One side of the line, from the first point to the last. `s` is 1 for the left side, -1 for the right.
fn walk(v: &[Dot], closed: bool, s: f32, st: &Style, out: &mut Vec<Vec2>) {
	let n = v.len();
	let segs = if closed { n } else { n - 1 };
	let at = |i: usize| (v[i % n], v[(i + 1) % n]);
	let mut end = None;
	let mut prev = if closed { side(at(n - 1).0, at(n - 1).1, s) } else { None };
	for i in 0..segs {
		let (a, b) = at(i);
		let Some((m, d)) = side(a, b, s) else { continue };
		match prev {
			None => out.push(a.p + m * a.r),
			Some((pm, pd)) => join(a, (pm, pd), (m, d), s, st, out),
		}
		(prev, end) = (Some((m, d)), Some(b.p + m * b.r));
	}
	if !closed {
		out.extend(end);
	}
}
fn join(at: Dot, (m0, d0): (Vec2, Vec2), (m1, d1): (Vec2, Vec2), s: f32, st: &Style, out: &mut Vec<Vec2>) {
	let (c, r) = (at.p, at.r);
	let turn = d0.perp_dot(d1);
	let cos = m0.dot(m1);
	// gentle bend: one point serves both sides
	let gentle = if turn * s > 0.0 { 0.015 } else { (4.0 * st.tol / r.max(1e-6)).min(0.015) };
	if 1.0 - cos < gentle {
		let h = m0 + m1;
		out.push(c + h * (2.0 * r / h.length_squared()));
		return;
	}
	if turn * s > 0.0 {
		// inside of the bend: through the middle, so that the loop this makes lies within the line
		out.push(c + m0 * r);
		out.push(c);
		out.push(c + m1 * r);
		return;
	}
	out.push(c + m0 * r);
	match st.join {
		JoinStyle::Round => {
			let mut a = m0.perp_dot(m1).atan2(cos);
			// a turn right back could go either way: round the outside
			if a.abs() > PI - 1e-3 {
				a = -s * a.abs();
			}
			arc(c, r, m0, a, st.tol, out);
		}
		JoinStyle::Miter => {
			let h = m0 + m1;
			let l2 = h.length_squared();
			// length of the miter over the width is 1 / cos(half the angle between the normals)
			if l2 > 1e-9 && 2.0 / l2.sqrt() <= st.miter {
				out.push(c + h * (2.0 * r / l2));
			}
		}
		JoinStyle::Bevel => {}
	}
	out.push(c + m1 * r);
}

/// Closed outlines of a line. `out` gets the points, `ends` where each outline stops.
pub fn outline(v: &[Dot], closed: bool, st: &Style, out: &mut Vec<Vec2>, ends: &mut Vec<usize>) {
	let n = v.len();
	if n == 0 {
		return;
	}
	let single = n == 1 || v.iter().all(|d| d.p.distance_squared(v[0].p) < 1e-12);
	if single {
		let r = v.iter().fold(0.0f32, |m, d| m.max(d.r));
		let c = v[0].p;
		match st.start {
			CapStyle::Butt if n > 1 || r <= 0.0 => return,
			CapStyle::Square => out.extend([Vec2::new(-r, -r), Vec2::new(r, -r), Vec2::new(r, r), Vec2::new(-r, r)].map(|d| c + d)),
			_ => {
				out.push(c + Vec2::X * r);
				arc(c, r, Vec2::X, 2.0 * PI, st.tol.min(r * 0.25), out);
			}
		}
		ends.push(out.len());
		return;
	}
	if closed && n > 2 {
		walk(v, true, 1.0, st, out);
		ends.push(out.len());
		let a = out.len();
		walk(v, true, -1.0, st, out);
		out[a..].reverse();
		ends.push(out.len());
		return;
	}
	let first = out.len();
	walk(v, false, 1.0, st, out);
	if out.len() == first {
		// steps too small to have a direction
		let big = v.iter().copied().max_by(|a, b| a.r.total_cmp(&b.r)).unwrap();
		return outline(&[big], false, st, out, ends);
	}
	let last = v[n - 1];
	let from = out[out.len() - 1] - last.p;
	let a = out.len();
	walk(v, false, -1.0, st, out);
	out[a..].reverse();
	let to = out[a] - last.p;
	let start_from = out[out.len() - 1] - v[0].p;
	let start_to = out[first] - v[0].p;
	let mut cap = Vec::new();
	ending(last, from, to, st.end, st.tol, &mut cap);
	let k = cap.len();
	ending(v[0], start_from, start_to, st.start, st.tol, &mut cap);
	out.extend_from_slice(&cap[k..]);
	out.splice(a..a, cap[..k].iter().copied());
	ends.push(out.len());
}
/// Points between the two corners of an end; the line's left side comes in at `from`.
fn ending(at: Dot, from: Vec2, to: Vec2, cap: CapStyle, tol: f32, out: &mut Vec<Vec2>) {
	let r = at.r;
	if r <= 0.0 {
		return;
	}
	match cap {
		CapStyle::Butt => {}
		CapStyle::Square => {
			let across = (to - from).normalize_or_zero();
			let ahead = Vec2::new(-across.y, across.x) * r;
			out.push(at.p + from + ahead);
			out.push(at.p + to + ahead);
		}
		CapStyle::Round => {
			let (f, t) = (from / r, to / r);
			// always round the front: clockwise from the left side to the right one
			let mut a = f.perp_dot(t).atan2(f.dot(t));
			if a > 0.0 {
				a -= 2.0 * PI;
			}
			arc(at.p, r, f, a, tol, out);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	fn area(v: &[Dot], closed: bool, st: Style) -> f32 {
		let (mut out, mut ends) = (Vec::new(), Vec::new());
		outline(v, closed, &st, &mut out, &mut ends);
		let k = 20.0;
		let mut c = crate::raster::cover::Cover::new(400, 600);
		let mut a = 0;
		for e in ends {
			for i in a..e {
				let (p, q) = (out[i] * k + Vec2::new(80.0, 300.0), out[if i + 1 == e { a } else { i + 1 }] * k + Vec2::new(80.0, 300.0));
				c.edge(p.x, p.y, q.x, q.y);
			}
			a = e;
		}
		let mut s = 0.0;
		c.sweep(0, 600, r3d_core::FillRule::NonZero, |_, _, n, v| {
			s += match v {
				crate::raster::cover::Span::Each(c) => c[..n].iter().sum::<f32>(),
				crate::raster::cover::Span::Same(c) => c * n as f32,
			}
		});
		s / (k * k)
	}
	fn st(cap: CapStyle, join: JoinStyle) -> Style {
		Style { start: cap, end: cap, join, miter: 4.0, tol: 0.001 }
	}
	fn dot(x: f32, y: f32, r: f32) -> Dot {
		Dot { p: Vec2::new(x, y), r }
	}
	#[test]
	fn caps_have_their_area() {
		let l = [dot(0.0, 0.0, 1.0), dot(10.0, 0.0, 1.0)];
		assert!((area(&l, false, st(CapStyle::Butt, JoinStyle::Round)) - 20.0).abs() < 1e-3);
		assert!((area(&l, false, st(CapStyle::Square, JoinStyle::Round)) - 24.0).abs() < 1e-3);
		assert!((area(&l, false, st(CapStyle::Round, JoinStyle::Round)) - (20.0 + PI)).abs() < 0.01);
		assert!((area(&l[..1], false, st(CapStyle::Round, JoinStyle::Round)) - PI).abs() < 0.01);
	}
	#[test]
	fn joins_have_their_area() {
		let sq = [dot(0.0, 0.0, 0.5), dot(10.0, 0.0, 0.5), dot(10.0, 10.0, 0.5), dot(0.0, 10.0, 0.5)];
		assert!((area(&sq, true, st(CapStyle::Butt, JoinStyle::Miter)) - 40.0).abs() < 1e-2);
		for s in [1.0, -1.0] {
			let l = [dot(0.0, 0.0, 1.0), dot(10.0, 0.0, 1.0), dot(10.0, 10.0 * s, 1.0)];
			let miter = area(&l, false, st(CapStyle::Butt, JoinStyle::Miter));
			let bevel = area(&l, false, st(CapStyle::Butt, JoinStyle::Bevel));
			let round = area(&l, false, st(CapStyle::Butt, JoinStyle::Round));
			assert!((miter - bevel - 0.5).abs() < 1e-3, "{miter} {bevel}");
			assert!((round - bevel - (PI / 4.0 - 0.5)).abs() < 0.01, "{round} {bevel}");
		}
	}
	#[test]
	fn tapered_line_is_the_hull_of_two_circles() {
		let (r0, r1, l) = (3.0f32, 1.0f32, 10.0f32);
		let got = area(&[dot(0.0, 0.0, r0), dot(l, 0.0, r1)], false, st(CapStyle::Round, JoinStyle::Round));
		let k = ((r0 - r1) / l).asin();
		let want = (l * l - (r0 - r1).powi(2)).sqrt() * (r0 + r1) + r0 * r0 * (PI / 2.0 + k) + r1 * r1 * (PI / 2.0 - k);
		assert!((got - want).abs() < 0.02, "{got} {want}");
	}
}
