//! Tables worked out on the processor: energy of rough lobes, pixel filters, and where an environment is bright.
use glam::{Vec2, Vec3};
use r3d_core::PixelFilter;
use rayon::prelude::*;
use std::f32::consts::PI;
use std::sync::LazyLock;

fn radical(mut i: u32) -> f32 {
	i = i.reverse_bits();
	(i >> 8) as f32 / 16777216.0
}
/// The cells of a table, by all cores. Not with rayon: a worker that waits here for a part of the table may be handed a task
/// that waits for the table.
fn all<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
	let f = &f;
	std::thread::scope(|s| {
		let l: Vec<_> = (0..8).map(|k| s.spawn(move || (n * k / 8..n * (k + 1) / 8).map(f).collect::<Vec<T>>())).collect();
		l.into_iter().flat_map(|t| t.join().unwrap()).collect()
	})
}
/// Share of light returned by a GGX lobe for (cosine, roughness), split into the part that takes the face-on colour and the
/// part that is white: 32 x 32 pairs.
pub static LOBES: LazyLock<Vec<f32>> = LazyLock::new(|| all(32 * 32, |i| lobe(((i % 32) as f32 / 31.0).max(0.02), (i / 32) as f32 / 31.0, 512, |c| (1.0 - c).powi(5))).into_flattened());
/// The white part once more for layers that follow the full rule of Fresnel: 32 cosines, 16 roughnesses, 16 roots of the
/// reflection face on.
pub static RISE: LazyLock<Vec<f32>> = LazyLock::new(|| {
	all(32 * 16 * 16, |i| {
		let q = (i / 512) as f32 / 15.0;
		let n = (1.0 + q.min(0.999)) / (1.0 - q.min(0.999));
		let rise = |c: f32| {
			if n < 1.0001 {
				return (1.0 - c).powi(5);
			}
			let g = (n * n - 1.0 + c * c).sqrt();
			let (a, b) = ((g - c) / (g + c), (c * (g + c) - 1.0) / (c * (g - c) + 1.0));
			((0.5 * a * a * (1.0 + b * b) - q * q) / (1.0 - (q * q).min(0.998))).clamp(0.0, 1.0)
		};
		lobe(((i % 32) as f32 / 31.0).max(0.02), (i / 32 % 16) as f32 / 15.0, 256, rise)[1]
	})
});
/// Averages over all directions: what a rough lobe returns, for the 32 roughnesses of `LOBES`; then `RISE` of a smooth layer,
/// for its 16 roots.
pub static MEANS: LazyLock<Vec<f32>> = LazyLock::new(|| {
	// the cells of a table and the cosine are both straight lines from step to step
	let mean = |f: &dyn Fn(usize) -> f32| (0..31).map(|i| { let (a, b) = (f(i), f(i + 1)); (0..8).map(|k| { let t = (k as f32 + 0.5) / 8.0; (a + (b - a) * t) * (i as f32 + t) / 31.0 / 31.0 / 4.0 }).sum::<f32>() }).sum::<f32>();
	let rough = (0..32).map(|r| mean(&|c| LOBES[(r * 32 + c) * 2] + LOBES[(r * 32 + c) * 2 + 1]));
	rough.chain((0..16).map(|q| mean(&|c| RISE[q * 512 + c]))).collect()
});
/// Sheen of upright fibres (Zeltner, Burley and Chiang 2022; their table, Apache-2.0): 32 cosines times 32 roughnesses of three numbers.
pub static FIBRES: &[u8] = include_bytes!("sheen.bin");
/// Light a GGX lobe returns for one cosine and roughness: the part that takes the colour face on, and the part that grows
/// towards the edge by `rise`.
fn lobe(c: f32, r: f32, n: u32, rise: impl Fn(f32) -> f32) -> [f32; 2] {
	let a = (r * r).max(0.0012);
	let w = Vec3::new((1.0 - c * c).sqrt(), 0.0, c);
	let (mut x, mut y) = (0.0f64, 0.0f64);
	for k in 0..n {
		let u = Vec2::new((k as f32 + 0.5) / n as f32, radical(k));
		let q = Vec3::new(w.x * a, w.y * a, w.z).normalize();
		let f = 2.0 * PI * u.x;
		let z = (1.0 - u.y) * (1.0 + q.z) - q.z;
		let s = (1.0 - z * z).clamp(0.0, 1.0).sqrt();
		let h = Vec3::new(s * f.cos(), s * f.sin(), z) + q;
		let m = Vec3::new(h.x * a, h.y * a, h.z.max(1e-6)).normalize();
		let l = m * (2.0 * w.dot(m)) - w;
		if l.z <= 0.0 {
			continue;
		}
		let lam = |v: Vec3| 0.5 * ((1.0 + a * a * (v.x * v.x + v.y * v.y) / (v.z * v.z).max(1e-9)).sqrt() - 1.0);
		let g = (1.0 + lam(w)) / (1.0 + lam(w) + lam(l));
		let fc = rise(w.dot(m).clamp(0.0, 1.0));
		x += (g * (1.0 - fc)) as f64;
		y += (g * fc) as f64;
	}
	[(x / n as f64) as f32, (y / n as f64) as f32]
}

/// Offsets with the density of a filter, for 256 even steps from 0 to 1, in units of the radius.
pub fn filter(k: PixelFilter) -> Vec<f32> {
	let f = |x: f64| -> f64 {
		match k {
			PixelFilter::Tent => 1.0 - x.abs(),
			PixelFilter::Box => 1.0,
			PixelFilter::Gaussian => (-8.0 * x * x).exp(),
			PixelFilter::BlackmanHarris => {
				let a = std::f64::consts::PI * (x + 1.0);
				0.35875 - 0.48829 * a.cos() + 0.14128 * (2.0 * a).cos() - 0.01168 * (3.0 * a).cos()
			}
		}
	};
	let n = 4096;
	let mut sum = vec![0.0f64; n + 1];
	for i in 0..n {
		sum[i + 1] = sum[i] + f((i as f64 + 0.5) / n as f64 * 2.0 - 1.0).max(0.0);
	}
	let t = sum[n];
	(0..256)
		.map(|i| {
			let u = i as f64 / 255.0 * t;
			let k = sum.partition_point(|s| *s < u).clamp(1, n);
			let d = (sum[k] - sum[k - 1]).max(1e-12);
			(((k - 1) as f64 + (u - sum[k - 1]) / d) / n as f64 * 2.0 - 1.0) as f32
		})
		.collect()
}

pub struct EnvTable {
	/// rows of `w + 1` running sums over the whole picture
	pub cdf: Vec<f32>,
	pub w: u32,
	pub h: u32,
	/// mean radiance over the sphere
	pub mean: Vec3,
}
/// Brightness of a latitude-longitude picture as a table for picking directions: running sums along each row, `w` + 1 of
/// them, then one over the rows.
pub fn environment(px: &[[f32; 4]], w: usize, h: usize) -> EnvTable {
	let (tw, th) = (w.min(2048), h.min(1024));
	let light = |x: usize, y: usize| {
		let p = px[y * w + x];
		(0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]).max(0.0)
	};
	let rows: Vec<(Vec<f64>, [f64; 3])> = (0..th)
		.into_par_iter()
		.map(|y| {
			let (y0, y1) = (y * h / th, ((y + 1) * h / th).max(y * h / th + 1));
			let s = ((y as f64 + 0.5) / th as f64 * std::f64::consts::PI).sin();
			let (mut sum, mut line, mut l) = ([0.0; 3], vec![0f32; w], vec![0f64; tw]);
			for v in y0..y1 {
				// looked up between its pixels, a bright one shines into its neighbours: what a cell holds then
				let (a, b) = (v.saturating_sub(1), (v + 1).min(h - 1));
				line.iter_mut().enumerate().for_each(|(u, o)| *o = 0.75 * light(u, v) + 0.125 * (light(u, a) + light(u, b)));
				for u in 0..w {
					l[u * tw / w] += (0.75 * line[u] + 0.125 * (line[if u == 0 { w - 1 } else { u - 1 }] + line[if u + 1 == w { 0 } else { u + 1 }])) as f64;
					let p = px[v * w + u];
					(0..3).for_each(|k| sum[k] += p[k] as f64 * s);
				}
			}
			l.iter_mut().for_each(|l| *l *= s / (y1 - y0) as f64 * tw as f64 / w as f64);
			(l, sum)
		})
		.collect();
	let mean = rows.iter().fold([0.0; 3], |a, r| [a[0] + r.1[0], a[1] + r.1[1], a[2] + r.1[2]]);
	let norm = std::f64::consts::FRAC_PI_2 / (w * h) as f64;
	let total: f64 = rows.iter().flat_map(|r| &r.0).sum::<f64>();
	// no direction is ever ruled out
	let floor = (total / (tw * th) as f64 * 0.02).max(1e-12);
	let all = total + floor * (tw * th) as f64;
	let mut cdf = Vec::with_capacity((tw + 1) * th + th + 1);
	let mut down = vec![0f32];
	let mut run = 0.0;
	for (r, _) in &rows {
		let own = r.iter().sum::<f64>() + floor * tw as f64;
		let mut along = 0.0;
		cdf.push(0.0);
		for l in r {
			along += l + floor;
			cdf.push((along / own) as f32);
		}
		run += own;
		down.push((run / all) as f32);
	}
	cdf.append(&mut down);
	EnvTable { cdf, w: tw as u32, h: th as u32, mean: Vec3::new((mean[0] * norm) as f32, (mean[1] * norm) as f32, (mean[2] * norm) as f32) }
}
