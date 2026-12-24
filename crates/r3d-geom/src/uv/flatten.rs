//! Lay a chart flat: by angles, conformally, or with the least stretch.
use super::chart::{Blocks, Chart, area2};
use crate::solve::Spd;
use crate::topo::NIL;
use glam::{DMat2, DVec2};
use r3d_core::ReflectEnum;
use rayon::prelude::*;
use std::f64::consts::{PI, TAU};

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Method {
	AngleBased,
	Conformal,
	#[default]
	MinimumStretch,
}

/// Angles of the triangles in space.
fn angles(c: &Chart) -> Vec<[f64; 3]> {
	c.flat
		.par_iter()
		.with_min_len(4096)
		.map(|&[l, x, y]| {
			let a = y.atan2(x);
			let b = y.atan2(l - x);
			[a, b, (PI - a - b).max(1e-9)]
		})
		.collect()
}

/// Least squares conformal map for given angles (Lévy et al. 2002; written with angles as in Sheffer & de Sturler 2001).
/// `x` holds the places of held vertices; fewer than two are not enough, then two far ones on the border are taken.
fn conformal(c: &Chart, ang: &[[f64; 3]], pins: &[Option<DVec2>]) -> Option<Vec<DVec2>> {
	let mut x: Vec<DVec2> = pins.iter().map(|p| p.unwrap_or_default()).collect();
	let mut held: Vec<bool> = pins.iter().map(|p| p.is_some()).collect();
	if held.iter().filter(|h| **h).count() < 2 {
		let mut l: Vec<u32> = c.borders().into_iter().max_by_key(|l| l.len()).unwrap_or_default();
		if l.len() < 2 {
			l = (0..c.n as u32).collect();
		}
		let far = |v: u32| *l.iter().max_by(|a, b| c.p[**a as usize].distance_squared(c.p[v as usize]).total_cmp(&c.p[**b as usize].distance_squared(c.p[v as usize]))).unwrap();
		let a = pins.iter().position(|p| p.is_some()).map_or_else(|| far(l[0]), |v| v as u32);
		let b = far(a);
		if a == b {
			return None;
		}
		held[b as usize] = true;
		x[b as usize] = x[a as usize] + DVec2::X * c.p[a as usize].distance(c.p[b as usize]).max(1e-12);
		held[a as usize] = true;
	}
	let sys = Blocks::new(c, &|v| held[v])?;
	let (mut diag, mut off) = (vec![[0.0; 3]; c.n], vec![[0.0; 4]; sys.edges.len()]);
	for (t, (v, a)) in c.tris.iter().zip(ang).enumerate() {
		// vertex 2 stands where vertex 1 is turned by angle 0 about vertex 0 and scaled
		let k = (0..3).max_by(|&i, &j| a[i].sin().total_cmp(&a[j].sin())).unwrap();
		let (i0, i1, i2) = ((k + 1) % 3, (k + 2) % 3, k);
		let (s0, s1, s2) = (a[i0].sin(), a[i1].sin(), a[i2].sin());
		let w = s2 / (s0 * s1).max(1e-9);
		let r = s1 / s2.max(1e-9);
		let z = DVec2::new(r * a[i0].cos(), r * a[i0].sin());
		// residual = P2 - P0 - z (P1 - P0) with complex z
		let mut q = [DVec2::ZERO; 3];
		(q[i0], q[i1], q[i2]) = (z - DVec2::X, -z, DVec2::X);
		for i in 0..3 {
			let d = &mut diag[v[i] as usize];
			let l = q[i].length_squared() * w;
			d[0] += l;
			d[2] += l;
			let j = (i + 1) % 3;
			// conj(qi) qj as a 2 x 2 matrix
			let (re, im) = (q[i].dot(q[j]) * w, q[i].perp_dot(q[j]) * w);
			sys.add(&mut off, t, i, v[i], [re, -im, im, re]);
		}
	}
	sys.solve(&diag, &off, &vec![DVec2::ZERO; c.n], &mut x).then_some(x)
}

/// Angles that fit together in the plane and are as near as possible to those in space: angle based flattening
/// (Sheffer & de Sturler 2001) with the linear constraints of Zayer, Lévy & Seidel 2007, repeated until they hold.
fn flat_angles(c: &Chart) -> Option<Vec<[f64; 3]>> {
	let mut rim = vec![false; c.n];
	c.borders().iter().flatten().for_each(|&v| rim[v as usize] = true);
	let mut used = vec![false; c.n];
	c.tris.iter().flatten().for_each(|&v| used[v as usize] = true);
	let mut n = 0;
	let idx: Vec<u32> = (0..c.n).map(|v| if rim[v] || !used[v] { NIL } else { n += 1; n - 1 }).collect();
	let raw = angles(c);
	if n == 0 {
		return Some(raw);
	}
	// around an inner vertex the angles are spread to a full turn
	let mut sum = vec![0.0; c.n];
	c.tris.iter().zip(&raw).for_each(|(t, a)| (0..3).for_each(|i| sum[t[i] as usize] += a[i]));
	let want: Vec<[f64; 3]> = c.tris.iter().zip(&raw).map(|(t, a)| [0, 1, 2].map(|i| if idx[t[i] as usize] == NIL { a[i] } else { a[i] * TAU / sum[t[i] as usize] })).collect();
	let mut at = Vec::with_capacity(c.tris.len() * 21);
	for t in &c.tris {
		let r = rows(t, &idx);
		for i in 0..6 {
			for j in 0..=i {
				if r[i] != NIL && r[j] != NIL {
					at.push([r[i], r[j]]);
				}
			}
		}
	}
	at.extend((0..2 * n).map(|i| [i, i]));
	let sys = Spd::new(2 * n as usize, 2, &at)?;
	let mut cur = want.clone();
	for _ in 0..6 {
		let part: Vec<([f64; 21], [f64; 6], [f64; 3], f64)> = c
			.tris
			.par_iter()
			.with_min_len(2048)
			.enumerate()
			.map(|(t, _)| {
				let (a, b) = (cur[t], want[t]);
				let w = b.map(|b| b * b);
				let ct = a.map(|a| 1.0 / a.tan());
				let ls = a.map(|a| a.sin().ln());
				let mut k = [[0.0; 3]; 6];
				let mut rhs = [0.0; 6];
				for i in 0..3 {
					let (x, y) = ((i + 1) % 3, (i + 2) % 3);
					k[i][i] = 1.0;
					(k[3 + i][x], k[3 + i][y]) = (ct[x], -ct[y]);
					let d = [0, 1, 2].map(|j| a[j] - b[j]);
					// constraint value now, minus the linear part taken from the start
					rhs[i] = d[i] - a[i];
					rhs[3 + i] = ct[x] * d[x] - ct[y] * d[y] - (ls[x] - ls[y]);
				}
				// the sum of the triangle is eliminated on the spot
				let s = w[0] + w[1] + w[2];
				let tr = PI - (b[0] + b[1] + b[2]);
				let kw = k.map(|r| [r[0] * w[0], r[1] * w[1], r[2] * w[2]]);
				let ks = kw.map(|r| r[0] + r[1] + r[2]);
				let mut m = [0.0; 21];
				let mut q = 0;
				for i in 0..6 {
					for j in 0..=i {
						m[q] = kw[i][0] * k[j][0] + kw[i][1] * k[j][1] + kw[i][2] * k[j][2] - ks[i] * ks[j] / s;
						q += 1;
					}
					rhs[i] -= ks[i] * tr / s;
				}
				(m, rhs, w, tr)
			})
			.collect();
		let mut v = Vec::with_capacity(at.len());
		let mut b = vec![0.0; 2 * n as usize];
		(0..n as usize).for_each(|i| b[2 * i] = TAU);
		for (t, (m, rhs, ..)) in c.tris.iter().zip(&part) {
			let r = rows(t, &idx);
			let mut q = 0;
			for i in 0..6 {
				for &j in r.iter().take(i + 1) {
					if r[i] != NIL && j != NIL {
						v.push(m[q]);
					}
					q += 1;
				}
				if r[i] != NIL {
					b[r[i] as usize] += rhs[i];
				}
			}
		}
		v.extend((0..2 * n).map(|_| 1e-10));
		sys.factor(&v)?.solve(&mut b);
		let mut most = 0.0f64;
		for (t, tri) in c.tris.iter().enumerate() {
			let r = rows(tri, &idx);
			let y = |i: usize| if r[i] == NIL { 0.0 } else { b[r[i] as usize] };
			let (w, tr) = (part[t].2, part[t].3);
			let ct = cur[t].map(|a| 1.0 / a.tan());
			let g = [0, 1, 2].map(|j| {
				// column of the constraints: own sum, and the two wheels this angle takes part in
				let (p, q) = ((j + 2) % 3, (j + 1) % 3);
				y(j) + ct[j] * y(3 + p) - ct[j] * y(3 + q)
			});
			let mu = (tr - (0..3).map(|j| w[j] * g[j]).sum::<f64>()) / (w[0] + w[1] + w[2]);
			for j in 0..3 {
				let a = (want[t][j] + w[j] * (g[j] + mu)).clamp(0.005, PI - 0.005);
				most = most.max((a - cur[t][j]).abs());
				cur[t][j] = a;
			}
		}
		if !most.is_finite() {
			return None;
		}
		if most < 1e-4 {
			break;
		}
	}
	Some(cur)
}
fn rows(t: &[u32; 3], idx: &[u32]) -> [u32; 6] {
	let i = t.map(|v| idx[v as usize]);
	std::array::from_fn(|j| if i[j % 3] == NIL { NIL } else { i[j % 3] * 2 + j as u32 / 3 })
}

/// Border on a circle, everything else at the weighted mean of its neighbours: never folds (Tutte 1963, Floater 1997).
fn circle(c: &Chart, even: bool) -> Option<Vec<DVec2>> {
	let mut l = c.borders();
	l.sort_by(|a, b| {
		let len = |l: &Vec<u32>| (0..l.len()).map(|i| c.p[l[i] as usize].distance(c.p[l[(i + 1) % l.len()] as usize])).sum::<f64>();
		len(b).total_cmp(&len(a))
	});
	let rim = l.first()?.clone();
	if rim.len() < 3 {
		return None;
	}
	let r = (c.total() / PI).sqrt();
	let len: Vec<f64> = (0..rim.len()).map(|i| if even { 1.0 } else { c.p[rim[i] as usize].distance(c.p[rim[(i + 1) % rim.len()] as usize]).max(1e-9) }).collect();
	let total: f64 = len.iter().sum();
	// holes get a vertex in the middle that holds them open
	let n = c.n + l.len() - 1;
	let mut x = vec![DVec2::ZERO; n];
	let mut held = vec![false; n];
	let mut at = 0.0;
	for (&v, d) in rim.iter().zip(&len) {
		x[v as usize] = DVec2::from_angle(TAU * at / total) * r;
		held[v as usize] = true;
		at += d;
	}
	let mut k = 0;
	let idx: Vec<u32> = held.iter().map(|h| if *h { NIL } else { k += 1; k - 1 }).collect();
	let (edges, te) = c.edges();
	let mut w = vec![0.0; edges.len()];
	for (t, e) in te.iter().enumerate() {
		let a = angles_of(&c.flat[t]);
		(0..3).for_each(|i| w[e[i] as usize] += 0.5 / a[(i + 2) % 3].tan());
	}
	let mut list: Vec<([u32; 2], f64)> = edges.iter().zip(&w).map(|(e, w)| (*e, if even { 1.0 } else { w.clamp(0.05, 20.0) })).collect();
	for (i, h) in l.iter().enumerate().skip(1) {
		list.extend(h.iter().map(|&v| ([v, (c.n + i - 1) as u32], 1.0)));
	}
	let (mut at, mut v) = (Vec::with_capacity(list.len() + n), Vec::with_capacity(list.len() + n));
	let mut diag = vec![0.0; k as usize];
	let mut b = vec![0.0; 2 * k as usize];
	for (e, w) in &list {
		let [i, j] = e.map(|v| idx[v as usize]);
		for (p, q, o) in [(i, j, e[1]), (j, i, e[0])] {
			if p != NIL {
				diag[p as usize] += w;
				if q == NIL {
					b[p as usize] += x[o as usize].x * w;
					b[(k + p) as usize] += x[o as usize].y * w;
				}
			}
		}
		if i != NIL && j != NIL {
			at.push([i, j]);
			v.push(-w);
		}
	}
	if k > 0 {
		at.extend((0..k).map(|i| [i, i]));
		v.extend(diag.iter().map(|d| d.max(1e-12)));
		Spd::new(k as usize, 1, &at)?.factor(&v)?.solve(&mut b);
	}
	idx.iter().enumerate().filter(|i| *i.1 != NIL).for_each(|(v, &i)| x[v] = DVec2::new(b[i as usize], b[(k + i) as usize]));
	x.truncate(c.n);
	Some(x)
}
fn angles_of(&[l, x, y]: &[f64; 3]) -> [f64; 3] {
	let (a, b) = (y.atan2(x), y.atan2(l - x));
	[a, b, (PI - a - b).max(1e-9)]
}

pub fn flipped(c: &Chart, x: &[DVec2]) -> usize {
	c.tris.par_iter().with_min_len(8192).filter(|t| area2(x, t) <= 0.0).count()
}
/// Matrix that takes the flat triangle to its place in the map.
fn jacobian(f: &[f64; 3], t: &[u32; 3], x: &[DVec2]) -> DMat2 {
	let [a, b, c] = t.map(|v| x[v as usize]);
	let (u, v) = (b - a, c - a);
	let col = u / f[0];
	DMat2::from_cols(col, (v - col * f[1]) / f[2])
}
/// Symmetric Dirichlet energy: 4 for a rotation, without limit where the triangle collapses.
fn energy(c: &Chart, x: &[DVec2]) -> f64 {
	c.tris
		.par_iter()
		.with_min_len(4096)
		.enumerate()
		.map(|(i, t)| {
			let j = jacobian(&c.flat[i], t, x);
			let d = j.determinant();
			let q = j.x_axis.length_squared() + j.y_axis.length_squared();
			if d <= 0.0 { f64::INFINITY } else { c.area[i] * q * (1.0 + 1.0 / (d * d)) }
		})
		.sum()
}
/// Longest step along `d` before a triangle turns over (Smith & Schaefer 2015).
fn longest(c: &Chart, x: &[DVec2], d: &[DVec2]) -> f64 {
	c.tris
		.par_iter()
		.with_min_len(4096)
		.map(|t| {
			let [a, b, q] = t.map(|v| x[v as usize]);
			let [e, f, g] = t.map(|v| d[v as usize]);
			let (u, v, du, dv) = (b - a, q - a, f - e, g - e);
			// area (u + s du) x (v + s dv) = 0
			let (k0, k1, k2) = (u.perp_dot(v), u.perp_dot(dv) + du.perp_dot(v), du.perp_dot(dv));
			let r = if k2.abs() < 1e-14 * (k1.abs() + k0.abs()) {
				if k1 < 0.0 { -k0 / k1 } else { f64::INFINITY }
			} else {
				let h = k1 * k1 - 4.0 * k0 * k2;
				if h < 0.0 {
					f64::INFINITY
				} else {
					let q = -0.5 * (k1 + k1.signum() * h.sqrt());
					let (r1, r2) = (q / k2, if q != 0.0 { k0 / q } else { f64::INFINITY });
					[r1, r2].into_iter().filter(|r| *r > 0.0).fold(f64::INFINITY, f64::min)
				}
			};
			if r.is_nan() { 0.0 } else { r }
		})
		.reduce(|| f64::INFINITY, f64::min)
}

/// Least stretch without folds: scalable locally injective mappings (Rabinovich, Poranne, Panozzo, Sorkine-Hornung 2017).
/// `x` must not have turned triangles. Returns the mean energy, 4 being perfect.
pub fn slim(c: &Chart, x: &mut Vec<DVec2>, held: &[bool], steps: u32) -> f64 {
	let total = c.total();
	let Some(sys) = Blocks::new(c, &|v| held[v]) else { return f64::INFINITY };
	let mut e = energy(c, x);
	if !e.is_finite() {
		return e;
	}
	if !held.iter().any(|h| *h) {
		// the size at which the two halves of the energy are even
		let (a, b) = c.tris.iter().enumerate().fold((0.0, 0.0), |(a, b), (i, t)| {
			let j = jacobian(&c.flat[i], t, x);
			let (d, q) = (j.determinant(), j.x_axis.length_squared() + j.y_axis.length_squared());
			(a + c.area[i] * q, b + c.area[i] * q / (d * d))
		});
		let k = (b / a).powf(0.25);
		x.iter_mut().for_each(|p| *p *= k);
		e = energy(c, x);
	}
	let (mut diag, mut off) = (vec![[0.0; 3]; c.n], vec![[0.0; 4]; sys.edges.len()]);
	let mut rhs = vec![DVec2::ZERO; c.n];
	let near = 1e-4 / (c.n as f64 * total);
	for _ in 0..steps {
		diag.iter_mut().for_each(|d| *d = [near, 0.0, near]);
		off.iter_mut().for_each(|o| *o = [0.0; 4]);
		rhs.iter_mut().zip(x.iter()).for_each(|(r, x)| *r = *x * near);
		let part: Vec<([f64; 3], [f64; 6], [DVec2; 3])> = c
			.tris
			.par_iter()
			.with_min_len(2048)
			.enumerate()
			.map(|(i, t)| {
				let f = &c.flat[i];
				let j = jacobian(f, t, x);
				// singular values and rotations of a 2 x 2 matrix in closed form
				let (p, q) = (DVec2::new(j.x_axis.x + j.y_axis.y, j.x_axis.y - j.y_axis.x) * 0.5, DVec2::new(j.x_axis.x - j.y_axis.y, j.x_axis.y + j.y_axis.x) * 0.5);
				let (h, g) = (p.length(), q.length());
				let (s1, s2) = (h + g, (h - g).max(1e-9));
				let r = if h > 0.0 { p / h } else { DVec2::X };
				let rot = DMat2::from_cols(r, r.perp());
				let half = if g > 1e-300 { 0.5 * (q.to_angle() + p.to_angle()) } else { 0.0 };
				let u = DVec2::from_angle(half);
				let k = |s: f64| if (s - 1.0).abs() < 1e-6 { 4.0 } else { (s - 1.0 / (s * s * s)) / (s - 1.0) };
				let (w1, w2) = (k(s1), k(s2));
				// square of the weight matrix
				let m = [w1 * u.x * u.x + w2 * u.y * u.y, (w1 - w2) * u.x * u.y, w1 * u.y * u.y + w2 * u.x * u.x];
				// gradients of the three hat functions
				let gb = DVec2::new(1.0 / f[0], -f[1] / (f[0] * f[2]));
				let gc = DVec2::new(0.0, 1.0 / f[2]);
				let ga = -gb - gc;
				let gr = [ga, gb, gc];
				let a = c.area[i] / total;
				let mm = m.map(|m| m * a);
				let kk = [ga.dot(ga), gb.dot(gb), gc.dot(gc), ga.dot(gb), gb.dot(gc), gc.dot(ga)];
				let b = gr.map(|g| {
					let y = rot * g;
					DVec2::new(mm[0] * y.x + mm[1] * y.y, mm[1] * y.x + mm[2] * y.y)
				});
				(mm, kk, b)
			})
			.collect();
		for (i, (t, (m, k, b))) in c.tris.iter().zip(&part).enumerate() {
			for j in 0..3 {
				let v = t[j] as usize;
				(0..3).for_each(|q| diag[v][q] += m[q] * k[j]);
				rhs[v] += b[j];
				let s = k[3 + j];
				let o = &mut off[sys.te[i][j] as usize];
				// the block is symmetric, so the direction of the edge does not matter
				o[0] += m[0] * s;
				o[1] += m[1] * s;
				o[2] += m[1] * s;
				o[3] += m[2] * s;
			}
		}
		let mut y = x.clone();
		if !sys.solve(&diag, &off, &rhs, &mut y) {
			break;
		}
		let d: Vec<DVec2> = y.iter().zip(x.iter()).map(|(a, b)| *a - *b).collect();
		let mut s = (longest(c, x, &d) * 0.8).min(1.0);
		let mut done = true;
		for _ in 0..12 {
			let q: Vec<DVec2> = x.iter().zip(&d).map(|(x, d)| *x + *d * s).collect();
			let n = energy(c, &q);
			if n < e {
				done = (e - n) < e * 1e-4;
				*x = q;
				e = n;
				break;
			}
			s *= 0.5;
		}
		if done {
			break;
		}
	}
	e / total
}

/// Lay the chart flat. Pinned vertices keep their coordinates.
pub fn flatten(c: &Chart, method: Method, steps: u32, pins: &[Option<DVec2>]) -> Option<Vec<DVec2>> {
	if c.tris.is_empty() {
		return None;
	}
	if c.n == 3 && pins.iter().all(|p| p.is_none()) {
		let f = c.flat[0];
		let mut x = vec![DVec2::ZERO; 3];
		(x[c.tris[0][1] as usize], x[c.tris[0][2] as usize]) = (DVec2::new(f[0], 0.0), DVec2::new(f[1], f[2]));
		return Some(x);
	}
	let pinned = pins.iter().filter(|p| p.is_some()).count();
	let ang = if method == Method::AngleBased { flat_angles(c).unwrap_or_else(|| angles(c)) } else { angles(c) };
	let mut x = conformal(c, &ang, pins);
	if let Some(x) = &mut x
		&& pinned < 2
	{
		// same area as in space
		let a: f64 = c.tris.iter().map(|t| area2(x, t)).sum();
		if a.abs() > 1e-300 {
			let o = pins.iter().flatten().next().copied().unwrap_or(x[0]);
			let k = (c.total() / a.abs()).sqrt();
			x.iter_mut().for_each(|p| *p = o + (*p - o) * k);
		}
	}
	if method != Method::MinimumStretch {
		return x.or_else(|| circle(c, true));
	}
	let held: Vec<bool> = pins.iter().map(|p| p.is_some() && pinned > 1).collect();
	// the scale the pins ask for
	let mut c2;
	let mut c = c;
	if pinned > 1 {
		if let Some(x) = &x {
			let a: f64 = c.tris.iter().map(|t| area2(x, t).abs()).sum();
			let k = (a / c.total()).sqrt().max(1e-12);
			c2 = Chart { n: c.n, tris: c.tris.clone(), p: c.p.clone(), flat: c.flat.iter().map(|f| f.map(|v| v * k)).collect(), area: c.area.iter().map(|a| a * k * k).collect(), face: Vec::new() };
			c2.area.iter_mut().for_each(|a| *a = a.max(1e-300));
			c = &c2;
		}
		let x = x?;
		if flipped(c, &x) > 0 {
			return Some(x);
		}
		let mut y = x.clone();
		slim(c, &mut y, &held, steps);
		return Some(y);
	}
	let good = x.take().filter(|x| x.iter().all(|p| p.is_finite()) && flipped(c, x) == 0);
	let fresh = good.is_none();
	let mut x = match good {
		Some(x) => x,
		None => {
			let a = circle(c, false).filter(|x| flipped(c, x) == 0);
			match a.or_else(|| circle(c, true)) {
				Some(x) => x,
				None => return conformal(c, &ang, pins),
			}
		}
	};
	if flipped(c, &x) > 0 {
		// numbers too small to tell the sides apart: better a folded map than none
		return conformal(c, &ang, pins).or(Some(x));
	}
	slim(c, &mut x, &held, if fresh { steps * 3 } else { steps });
	if let Some(p) = pins.iter().position(|p| p.is_some()) {
		let d = pins[p].unwrap() - x[p];
		x.iter_mut().for_each(|x| *x += d);
	}
	Some(x)
}
