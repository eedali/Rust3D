//! Bezier splines through drawn lines. P. J. Schneider, "An Algorithm for Automatically Fitting Digitized Curves",
//! Graphics Gems, 1990.
use super::bezier;
use glam::Vec3;
use r3d_core::{CurveHandle, CurvePoint};

/// Control points of a spline that stays within `err` of the line. Sharp bends stay sharp. `radii`: one for every point
/// of the line, or none.
pub fn fit(line: &[Vec3], radii: &[f32], err: f32) -> Vec<CurvePoint> {
	let mut p: Vec<(Vec3, usize)> = Vec::with_capacity(line.len());
	for (i, q) in line.iter().enumerate() {
		if p.last().is_none_or(|l| l.0.distance(*q) > err * 1e-3 + 1e-9) {
			p.push((*q, i));
		}
	}
	let radius = |i: usize| radii.get(i).copied().unwrap_or(1.0);
	if p.len() < 2 {
		return p.iter().map(|q| CurvePoint { co: q.0, left: q.0, right: q.0, radius: radius(q.1), ..Default::default() }).collect();
	}
	let q: Vec<Vec3> = p.iter().map(|p| p.0).collect();
	let mut len = vec![0.0];
	q.windows(2).for_each(|w| len.push(len.last().unwrap() + w[0].distance(w[1])));
	// direction over a stretch longer than the shaking of a hand
	let reach = (err * 3.0).min(len[len.len() - 1] * 0.25);
	let ahead = |i: usize| { let j = (i + 1..q.len()).find(|&j| len[j] - len[i] >= reach).unwrap_or(q.len() - 1); (q[j] - q[i]).normalize_or_zero() };
	let back = |i: usize| { let j = (0..i).rev().find(|&j| len[i] - len[j] >= reach).unwrap_or(0); (q[j] - q[i]).normalize_or_zero() };
	let bend = |i: usize| ahead(i).dot(-back(i));
	let mut cuts = vec![0];
	for i in 1..q.len() - 1 {
		// the sharpest place of a bend of more than 60 degrees
		if bend(i) < 0.5 && len[i] - len[*cuts.last().unwrap()] > reach && len[len.len() - 1] - len[i] > reach && (1..q.len() - 1).filter(|&j| j != i && (len[j] - len[i]).abs() < reach).all(|j| bend(j) > bend(i) || bend(j) == bend(i) && j > i) {
			cuts.push(i);
		}
	}
	cuts.push(q.len() - 1);
	let mut out: Vec<CurvePoint> = Vec::new();
	for w in cuts.windows(2) {
		let mut parts = Vec::new();
		piece(&q, w[0], w[1], ahead(w[0]), back(w[1]), err, &mut parts);
		for (k, (a, b, c)) in parts.into_iter().enumerate() {
			let smooth = k > 0;
			match out.last_mut() {
				Some(l) => {
					l.right = c[0];
					if smooth {
						(l.left_type, l.right_type) = (CurveHandle::Aligned, CurveHandle::Aligned);
					}
				}
				None => out.push(CurvePoint { co: q[a], left: q[a] * 2.0 - c[0], right: c[0], left_type: CurveHandle::Free, right_type: CurveHandle::Free, radius: radius(p[a].1), ..Default::default() }),
			}
			out.push(CurvePoint { co: q[b], left: c[1], right: q[b] * 2.0 - c[1], left_type: CurveHandle::Free, right_type: CurveHandle::Free, radius: radius(p[b].1), ..Default::default() });
		}
	}
	out
}

/// Segments from point `a` to point `b`: their ends and the two handles between.
fn piece(q: &[Vec3], a: usize, b: usize, t1: Vec3, t2: Vec3, err: f32, out: &mut Vec<(usize, usize, [Vec3; 2])>) {
	let (p0, p3) = (q[a], q[b]);
	let third = p0.distance(p3) / 3.0;
	if b - a < 2 {
		return out.push((a, b, [p0 + t1 * third, p3 + t2 * third]));
	}
	// parameters by length
	let mut u = vec![0.0f32];
	(a + 1..=b).for_each(|i| u.push(u.last().unwrap() + q[i].distance(q[i - 1])));
	let total = u[u.len() - 1];
	u.iter_mut().for_each(|x| *x /= total);
	let mut worst = (f32::MAX, (a + b) / 2);
	for round in 0..5 {
		let h = handles(&q[a..=b], &u, t1, t2, third);
		worst = (0.0, (a + b) / 2);
		for (i, x) in u.iter().enumerate() {
			let d = bezier(p0, h[0], h[1], p3, *x).distance(q[a + i]);
			if d > worst.0 {
				worst = (d, a + i);
			}
		}
		if worst.0 <= err {
			return out.push((a, b, h));
		}
		if worst.0 > err * 6.0 && round == 0 {
			break;
		}
		// Newton's method moves every parameter to the nearest place on the curve
		for (i, x) in u.iter_mut().enumerate() {
			let c = [p0, h[0], h[1], p3];
			let d1 = [c[1] - c[0], c[2] - c[1], c[3] - c[2]].map(|v| v * 3.0);
			let d2 = [d1[1] - d1[0], d1[2] - d1[1]].map(|v| v * 2.0);
			let s = 1.0 - *x;
			let v = bezier(p0, h[0], h[1], p3, *x) - q[a + i];
			let g = d1[0] * (s * s) + d1[1] * (2.0 * s * *x) + d1[2] * (*x * *x);
			let k = g.dot(g) + v.dot(d2[0] * s + d2[1] * *x);
			if k.abs() > 1e-12 {
				*x = (*x - v.dot(g) / k).clamp(0.0, 1.0);
			}
		}
	}
	let m = worst.1.clamp(a + 1, b - 1);
	let t = (q[m - 1] - q[m + 1]).normalize_or((q[a] - q[b]).normalize_or_zero());
	piece(q, a, m, t1, t, err, out);
	piece(q, m, b, -t, t2, err, out);
}
/// Lengths of the handles by least squares.
fn handles(q: &[Vec3], u: &[f32], t1: Vec3, t2: Vec3, third: f32) -> [Vec3; 2] {
	let (p0, p3) = (q[0], q[q.len() - 1]);
	let (mut c, mut x) = ([[0.0f32; 2]; 2], [0.0f32; 2]);
	for (p, &t) in q.iter().zip(u) {
		let s = 1.0 - t;
		let (b0, b1, b2, b3) = (s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t);
		let (a1, a2) = (t1 * b1, t2 * b2);
		c[0][0] += a1.dot(a1);
		c[0][1] += a1.dot(a2);
		c[1][1] += a2.dot(a2);
		let d = *p - p0 * (b0 + b1) - p3 * (b2 + b3);
		x[0] += a1.dot(d);
		x[1] += a2.dot(d);
	}
	let det = c[0][0] * c[1][1] - c[0][1] * c[0][1];
	let (l, r) = if det.abs() > 1e-12 { ((x[0] * c[1][1] - x[1] * c[0][1]) / det, (c[0][0] * x[1] - c[0][1] * x[0]) / det) } else { (0.0, 0.0) };
	let least = third * 3e-3;
	if l < least || r < least { [p0 + t1 * third, p3 + t2 * third] } else { [p0 + t1 * l, p3 + t2 * r] }
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn few_points_near_the_line() {
		let line: Vec<Vec3> = (0..400).map(|i| i as f32 * 0.02).map(|t| Vec3::new(t, t.sin() + (t * 91.0).sin() * 0.002, 0.3 * (t * 0.5).cos())).collect();
		let p = fit(&line, &[], 0.01);
		assert!((3..24).contains(&p.len()), "{}", p.len());
		let mut c: Vec<Vec3> = Vec::new();
		p.windows(2).for_each(|w| c.extend((0..60).map(|i| bezier(w[0].co, w[0].right, w[1].left, w[1].co, i as f32 / 59.0))));
		assert!(line.iter().all(|q| c.iter().any(|x| x.distance(*q) < 0.03)));
		// a corner stays one, and thickness comes along
		let line: Vec<Vec3> = (0..=50).map(|i| Vec3::new(i as f32 * 0.02, 0.0, 0.0)).chain((1..=50).map(|i| Vec3::new(1.0, i as f32 * 0.02, 0.0))).collect();
		let r: Vec<f32> = (0..=100).map(|i| i as f32).collect();
		let p = fit(&line, &r, 0.01);
		assert!(p.len() == 3 && p[1].co.distance(Vec3::X) < 1e-4 && p[1].radius == 50.0 && p[2].radius == 100.0, "{p:?}");
		assert_eq!(fit(&[Vec3::ONE], &[], 0.1).len(), 1);
	}
}
