//! Eight samples of 3D noise at a time: plain loops over lanes, which the compiler turns into AVX2.
use super::hash::{NOISE_SPAN, near, shift};
use super::{NoiseKind, Octaves, fractal, mix};

pub const LANES: usize = 8;
pub type F8 = [f32; LANES];
type U8 = [u32; LANES];

/// Jenkins' hash of three words, then the gradient it stands for.
#[inline(always)]
fn corner(i: &U8, j: &U8, k: &U8, x: &F8, y: &F8, z: &F8) -> F8 {
	const S: u32 = 0xdeadbeefu32.wrapping_add((3 << 2) + 13);
	let (mut a, mut b, mut c) = ([0; LANES], [0; LANES], [0; LANES]);
	for l in 0..LANES {
		a[l] = i[l].wrapping_add(S);
		b[l] = j[l].wrapping_add(S);
		c[l] = k[l].wrapping_add(S);
	}
	let step = |x: &mut U8, y: &U8, r: u32| {
		for l in 0..LANES {
			x[l] = (x[l] ^ y[l]).wrapping_sub(y[l].rotate_left(r));
		}
	};
	step(&mut c, &b, 14);
	step(&mut a, &c, 11);
	step(&mut b, &a, 25);
	step(&mut c, &b, 16);
	step(&mut a, &c, 4);
	step(&mut b, &a, 14);
	step(&mut c, &b, 24);
	let mut r = [0.0; LANES];
	for l in 0..LANES {
		let h = c[l] & 15;
		let u = if h < 8 { x[l] } else { y[l] };
		let v = if h & 13 == 12 { x[l] } else { z[l] };
		let v = if h < 4 { y[l] } else { v };
		r[l] = f32::from_bits(u.to_bits() ^ (h << 31)) + f32::from_bits(v.to_bits() ^ ((h >> 1) << 31));
	}
	r
}
#[inline(always)]
fn mix8(a: &F8, b: &F8, t: &F8) -> F8 {
	let mut r = [0.0; LANES];
	for i in 0..LANES {
		r[i] = a[i] + (b[i] - a[i]) * t[i];
	}
	r
}
#[inline(always)]
fn split(p: &F8) -> (U8, U8, F8, F8, F8) {
	let (mut a, mut b, mut f, mut g, mut u) = ([0; LANES], [0; LANES], [0.0; LANES], [0.0; LANES], [0.0; LANES]);
	// the usual case has no far places, and the remainder is slow
	let p = if p.iter().all(|x| x.abs() < 100000.0) { *p } else { p.map(near) };
	for i in 0..LANES {
		let c = p[i].floor();
		f[i] = p[i] - c;
		g[i] = f[i] - 1.0;
		u[i] = f[i] * f[i] * f[i] * (f[i] * (f[i] * 6.0 - 15.0) + 10.0);
		a[i] = c as i32 as u32;
		b[i] = a[i].wrapping_add(1);
	}
	(a, b, f, g, u)
}
/// Same numbers as `perlin::<3>`.
#[inline]
pub fn perlin3(x: &F8, y: &F8, z: &F8) -> F8 {
	let (x0, x1, fx, gx, ux) = split(x);
	let (y0, y1, fy, gy, uy) = split(y);
	let (z0, z1, fz, gz, uz) = split(z);
	let row = |j: &U8, k: &U8, y: &F8, z: &F8| mix8(&corner(&x0, j, k, &fx, y, z), &corner(&x1, j, k, &gx, y, z), &ux);
	let a = mix8(&row(&y0, &z0, &fy, &fz), &row(&y1, &z0, &gy, &fz), &uy);
	let b = mix8(&row(&y0, &z1, &fy, &gz), &row(&y1, &z1, &gy, &gz), &uy);
	mix8(&a, &b, &uz).map(|v| v * NOISE_SPAN[2])
}
/// Fractal noise for many points with the same settings; `add` shifts them all.
pub fn fractal3(kind: NoiseKind, p: &[glam::Vec3], scale: f32, add: [f32; 3], distortion: f32, o: &Octaves, out: &mut [f32]) {
	let whole = matches!(kind, NoiseKind::Fbm | NoiseKind::Raw);
	let (n, rough) = (o.detail.clamp(0.0, 15.0), o.rough.max(0.0));
	let t = n - n.floor();
	let off: [[f32; 3]; 3] = std::array::from_fn(shift::<3>);
	let mut at = 0;
	while at < p.len() {
		let m = (p.len() - at).min(LANES);
		let (mut x, mut y, mut z) = ([0.0; LANES], [0.0; LANES], [0.0; LANES]);
		for i in 0..m {
			let q = p[at + i] * scale;
			(x[i], y[i], z[i]) = (q.x, q.y, q.z);
		}
		let moved = |v: &F8, o: f32| v.map(|v| v + o);
		if distortion != 0.0 {
			let bend = |o: &[f32; 3]| perlin3(&moved(&x, o[0]), &moved(&y, o[1]), &moved(&z, o[2]));
			let (a, b, c) = (bend(&off[0]), bend(&off[1]), bend(&off[2]));
			for i in 0..LANES {
				x[i] += distortion * a[i];
				y[i] += distortion * b[i];
				z[i] += distortion * c[i];
			}
		}
		if add != [0.0; 3] {
			(x, y, z) = (moved(&x, add[0]), moved(&y, add[1]), moved(&z, add[2]));
		}
		if whole {
			let (mut f, mut a, mut tot, mut sum) = (1.0, 1.0, 0.0, [0.0; LANES]);
			let layer = |f: f32| perlin3(&x.map(|v| v * f), &y.map(|v| v * f), &z.map(|v| v * f));
			for _ in 0..=n as i32 {
				let v = layer(f);
				for l in 0..LANES {
					sum[l] += v[l] * a;
				}
				tot += a;
				a *= rough;
				f *= o.lac;
			}
			let more = if t == 0.0 { [0.0; LANES] } else { layer(f) };
			for i in 0..m {
				let more = more[i] * a;
				out[at + i] = if kind == NoiseKind::Raw {
					sum[i] + t * more
				} else {
					let v = 0.5 * sum[i] / tot + 0.5;
					if t == 0.0 { v } else { mix(v, 0.5 * (sum[i] + more) / (tot + a) + 0.5, t) }
				};
			}
		} else {
			for i in 0..m {
				out[at + i] = fractal(kind, [x[i], y[i], z[i]], o);
			}
		}
		at += m;
	}
}
