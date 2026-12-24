//! The little linear algebra that is needed: eigenvectors of small matrices, homographies, large symmetric systems.
use faer::Side;
use faer::linalg::solvers::Solve;
use glam::{DMat3, DVec2, DVec3};

/// Eigenvalues and eigenvectors of a symmetric matrix, smallest first (Jacobi rotations).
pub fn eigen<const N: usize>(mut a: [[f64; N]; N]) -> ([f64; N], [[f64; N]; N]) {
	let mut v = [[0.0; N]; N];
	(0..N).for_each(|i| v[i][i] = 1.0);
	for _ in 0..64 {
		let off: f64 = (0..N).flat_map(|i| (0..i).map(move |j| (i, j))).map(|(i, j)| a[i][j] * a[i][j]).sum();
		let on: f64 = (0..N).map(|i| a[i][i] * a[i][i]).sum();
		if off <= 1e-30 * on.max(1e-300) {
			break;
		}
		for p in 0..N {
			for q in p + 1..N {
				if a[p][q] == 0.0 {
					continue;
				}
				let t = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
				let t = t.signum() / (t.abs() + (t * t + 1.0).sqrt());
				let t = if t == 0.0 { 1.0 } else { t };
				let c = 1.0 / (t * t + 1.0).sqrt();
				let s = t * c;
				for r in &mut a {
					let (x, y) = (r[p], r[q]);
					(r[p], r[q]) = (c * x - s * y, s * x + c * y);
				}
				for k in 0..N {
					let (x, y) = (a[p][k], a[q][k]);
					(a[p][k], a[q][k]) = (c * x - s * y, s * x + c * y);
				}
				for r in &mut v {
					let (x, y) = (r[p], r[q]);
					(r[p], r[q]) = (c * x - s * y, s * x + c * y);
				}
			}
		}
	}
	let mut order: Vec<usize> = (0..N).collect();
	order.sort_by(|i, j| a[*i][*i].total_cmp(&a[*j][*j]));
	let values = std::array::from_fn(|i| a[order[i]][order[i]]);
	let vectors = std::array::from_fn(|i| std::array::from_fn(|k| v[k][order[i]]));
	(values, vectors)
}
/// The unit vector the rows are closest to being at right angles with.
pub fn null<const N: usize>(rows: impl Iterator<Item = [f64; N]>) -> [f64; N] {
	let mut a = [[0.0; N]; N];
	for r in rows {
		for i in 0..N {
			for j in 0..N {
				a[i][j] += r[i] * r[j];
			}
		}
	}
	eigen(a).1[0]
}
/// `m = u * diagonal(s) * v^T`, largest first; both are rotations, so the last value may be negative.
pub fn svd(m: DMat3) -> (DMat3, DVec3, DMat3) {
	let a = (m.transpose() * m).to_cols_array_2d();
	let (_, e) = eigen(a);
	let (v0, v1) = (DVec3::from(e[2]), DVec3::from(e[1]));
	let v = DMat3::from_cols(v0, v1, v0.cross(v1));
	let b = m * v;
	let u0 = b.x_axis.normalize_or(DVec3::X);
	let u1 = (b.y_axis - u0 * u0.dot(b.y_axis)).normalize_or(u0.any_orthonormal_vector());
	let u = DMat3::from_cols(u0, u1, u0.cross(u1));
	(u, DVec3::new(u.x_axis.dot(b.x_axis), u.y_axis.dot(b.y_axis), u.z_axis.dot(b.z_axis)), v)
}
/// Moves points to the middle and gives them a sensible size, which keeps the numbers of what follows in one range.
pub fn tidy(p: impl Iterator<Item = DVec2> + Clone) -> DMat3 {
	let n = p.clone().count().max(1) as f64;
	let c = p.clone().sum::<DVec2>() / n;
	let r = p.map(|x| x.distance(c)).sum::<f64>() / n;
	let k = if r > 1e-12 { std::f64::consts::SQRT_2 / r } else { 1.0 };
	DMat3::from_cols(DVec3::X * k, DVec3::Y * k, DVec3::new(-c.x * k, -c.y * k, 1.0))
}
/// The homography that takes the first of every pair to the second; four pairs or more.
pub fn homography(l: &[(DVec2, DVec2)]) -> Option<DMat3> {
	if l.len() < 4 {
		return None;
	}
	let (ta, tb) = (tidy(l.iter().map(|x| x.0)), tidy(l.iter().map(|x| x.1)));
	let h = null(l.iter().flat_map(|(a, b)| {
		let (a, b) = (ta.transform_point2(*a), tb.transform_point2(*b));
		[[a.x, a.y, 1.0, 0.0, 0.0, 0.0, -b.x * a.x, -b.x * a.y, -b.x], [0.0, 0.0, 0.0, a.x, a.y, 1.0, -b.y * a.x, -b.y * a.y, -b.y]]
	}));
	let m = tb.inverse() * DMat3::from_cols_array(&h).transpose() * ta;
	let k = m.determinant();
	(k.is_finite() && k.abs() > 1e-300).then(|| m * k.abs().cbrt().recip())
}
/// Where a homography takes a point.
pub fn through(h: &DMat3, p: DVec2) -> DVec2 {
	let q = *h * p.extend(1.0);
	q.truncate() / q.z
}
/// Rotation by a vector: its length is the angle.
pub fn turn(w: DVec3) -> DMat3 {
	let a = w.length();
	if a < 1e-12 { DMat3::IDENTITY + skew(w) } else { DMat3::from_axis_angle(w / a, a) }
}
fn skew(w: DVec3) -> DMat3 {
	DMat3::from_cols(DVec3::new(0.0, w.z, -w.y), DVec3::new(-w.z, 0.0, w.x), DVec3::new(w.y, -w.x, 0.0))
}
/// Solve `a x = b` for a symmetric positive `a` of `n` rows, column by column. None when it is not positive.
pub fn solve(a: &[f64], b: &[f64]) -> Option<Vec<f64>> {
	let n = b.len();
	let a = faer::MatRef::from_column_major_slice(a, n, n);
	let l = a.llt(Side::Lower).ok()?;
	let x = l.solve(faer::ColRef::from_slice(b));
	let v: Vec<f64> = (0..n).map(|i| x[i]).collect();
	v.iter().all(|x| x.is_finite()).then_some(v)
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn small_matrices() {
		let m = DMat3::from_cols(DVec3::new(2.0, 0.3, -1.0), DVec3::new(0.1, -1.5, 0.7), DVec3::new(0.4, 0.9, 1.1));
		let (u, s, v) = svd(m);
		let back = u * DMat3::from_diagonal(s) * v.transpose();
		assert!((back - m).to_cols_array().iter().all(|x| x.abs() < 1e-12), "{back}");
		assert!((u.determinant() - 1.0).abs() < 1e-12 && (v.determinant() - 1.0).abs() < 1e-12 && s.x >= s.y && s.y >= s.z.abs());
		let h = DMat3::from_cols(DVec3::new(1.1, 0.1, 0.02), DVec3::new(-0.2, 0.9, -0.03), DVec3::new(3.0, -2.0, 1.0));
		let l: Vec<_> = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (0.3, 0.6)].map(DVec2::from).map(|p| (p, through(&h, p))).to_vec();
		let g = homography(&l).unwrap();
		assert!(l.iter().all(|(a, b)| through(&g, *a).distance(*b) < 1e-9));
		let x = solve(&[4.0, 1.0, 1.0, 3.0], &[1.0, 2.0]).unwrap();
		assert!((x[0] - 1.0 / 11.0).abs() < 1e-12 && (x[1] - 7.0 / 11.0).abs() < 1e-12);
		assert!(solve(&[1.0, 2.0, 2.0, 1.0], &[1.0, 1.0]).is_none());
		let w = DVec3::new(0.3, -0.2, 0.9);
		assert!((turn(w) * w - w).length() < 1e-12 && (turn(w).transpose() * turn(-w).inverse() - DMat3::IDENTITY).to_cols_array().iter().all(|x| x.abs() < 1e-9));
	}
}
