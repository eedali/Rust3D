//! Curves drawn by hand from 0 to 1, for falloffs and profiles: points kept as a flat list of numbers x, y, x, y ...
use r3d_core::Value;
use r3d_core::defs::PropDef;

/// A setting that holds such a curve; the interface shows it as one.
pub fn prop(name: &str) -> PropDef {
	PropDef::new(name, value(&[[0.0, 0.0], [1.0, 1.0]])).desc("Points as pairs of numbers x, y from 0 to 1")
}
pub fn value(l: &[[f32; 2]]) -> Value {
	Value::List(l.iter().flatten().map(|v| Value::Float(((*v as f64) * 1e4).round() / 1e4)).collect())
}
pub fn points(v: &Value) -> Vec<[f32; 2]> {
	let Value::List(l) = v else { return Vec::new() };
	let n: Vec<f32> = l.iter().filter_map(|v| v.as_f64()).map(|v| v as f32).collect();
	n.as_chunks::<2>().0.to_vec()
}
/// Height at x. Between the points the curve is smooth and never swings beyond them (Fritsch and Carlson 1980).
pub fn eval(l: &[[f32; 2]], x: f32) -> f32 {
	let Some(first) = l.first() else { return x };
	let last = l.last().unwrap();
	if x <= first[0] {
		return first[1];
	}
	if x >= last[0] {
		return last[1];
	}
	let k = l.partition_point(|p| p[0] <= x).clamp(1, l.len() - 1);
	let rise = |i: usize| { let (a, b) = (l[i], l[i + 1]); (b[1] - a[1]) / (b[0] - a[0]).max(1e-6) };
	// slope at a point: none at peaks, else the mean that keeps the curve between its points
	let slope = |i: usize| match i {
		0 => rise(0),
		i if i + 1 == l.len() => rise(i - 1),
		i => { let (a, b) = (rise(i - 1), rise(i)); if a * b <= 0.0 { 0.0 } else { 2.0 * a * b / (a + b) } }
	};
	let (a, b) = (l[k - 1], l[k]);
	let h = (b[0] - a[0]).max(1e-6);
	let t = ((x - a[0]) / h).clamp(0.0, 1.0);
	let (u, v) = (t * t * (3.0 - 2.0 * t), t * (1.0 - t));
	a[1] + (b[1] - a[1]) * u + h * (slope(k - 1) * v * (1.0 - t) - slope(k) * v * t)
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn goes_through_its_points_and_not_beyond() {
		let l = [[0.0, 0.2], [0.3, 0.2], [0.5, 1.0], [1.0, 0.0]];
		for p in l {
			assert!((eval(&l, p[0]) - p[1]).abs() < 1e-6);
		}
		for i in 0..=100 {
			let y = eval(&l, i as f32 / 100.0);
			assert!((0.0..=1.0).contains(&y), "{i}: {y}");
		}
		assert_eq!(eval(&[[0.0, 0.0], [1.0, 1.0]], 0.25), 0.25);
		assert_eq!(points(&value(&l)), l);
	}
}
