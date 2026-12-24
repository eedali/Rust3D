//! The camera that took a film, and where its points lie, from nothing but the places of the points in the pictures.
//!
//! Two pictures far enough apart give a first camera and first points (essential matrix, or a homography for flat
//! scenes). More pictures are added where enough points are known already, more points where two cameras see them.
//! In between and at the end everything is moved a little until the points fall where they were seen (bundle adjustment
//! with the points eliminated first; B. Triggs et al., "Bundle adjustment, a modern synthesis", 2000).
use crate::linear::{eigen, homography, null, solve, svd, turn};
use glam::{DMat3, DVec2, DVec3};
use rayon::prelude::*;

/// What the lens does. Everything in pixels, from the top left; `k` bends lines by the 2nd, 4th and 6th power.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
	pub f: f64,
	pub c: DVec2,
	pub k: DVec3,
}
impl Glass {
	fn bend(&self, r: f64) -> f64 {
		1.0 + r * (self.k.x + r * (self.k.y + r * self.k.z))
	}
	/// A direction (x right, y down, z = 1) to a pixel.
	pub fn pixel(&self, d: DVec2) -> DVec2 {
		self.c + d * self.f * self.bend(d.length_squared())
	}
	/// And back.
	pub fn direction(&self, p: DVec2) -> DVec2 {
		let q = (p - self.c) / self.f;
		let mut d = q;
		for _ in 0..30 {
			let n = q / self.bend(d.length_squared()).max(0.1);
			let done = n.distance_squared(d) < 1e-24;
			d = n;
			if done {
				break;
			}
		}
		d
	}
}
/// World to camera: x right, y down, z forward.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eye {
	pub r: DMat3,
	pub t: DVec3,
}
impl Eye {
	const HOME: Eye = Eye { r: DMat3::IDENTITY, t: DVec3::ZERO };
	pub fn see(&self, p: DVec3) -> DVec3 {
		self.r * p + self.t
	}
	pub fn place(&self) -> DVec3 {
		-(self.r.transpose() * self.t)
	}
}
/// A point as it was seen: frame, pixel.
pub type Seen = (usize, DVec2);
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Free {
	pub focal: bool,
	pub center: bool,
	/// how many of the three numbers of the distortion
	pub bend: usize,
}
#[derive(Clone, Debug)]
pub struct Ask {
	/// for every track where it was seen, ordered by frame, and how much it counts
	pub tracks: Vec<(Vec<Seen>, f64)>,
	pub frames: usize,
	pub glass: Glass,
	pub free: Free,
	/// the camera only turned
	pub tripod: bool,
	/// try other focal lengths than the one given
	pub any_lens: bool,
	/// the two frames to begin with
	pub begin: Option<(usize, usize)>,
	/// leave out tracks that do not fit
	pub drop: bool,
}
#[derive(Clone, Debug)]
pub struct Found {
	pub glass: Glass,
	pub eyes: Vec<Option<Eye>>,
	/// directions for a camera on a tripod
	pub points: Vec<Option<DVec3>>,
	/// mean distances in pixels: all, by track, by frame
	pub error: f64,
	pub track_error: Vec<f64>,
	pub frame_error: Vec<f64>,
	pub begin: (usize, usize),
}

/// Everything that is moved together.
#[derive(Clone)]
struct World<'a> {
	ask: &'a Ask,
	glass: Glass,
	eyes: Vec<Option<Eye>>,
	points: Vec<Option<DVec3>>,
}
/// Where a point falls, and how that changes with the point as the camera sees it.
#[inline]
fn shine(g: &Glass, q: DVec3) -> Option<(DVec2, [DVec3; 2], DVec2)> {
	if q.z < 1e-9 {
		return None;
	}
	let i = 1.0 / q.z;
	let d = DVec2::new(q.x * i, q.y * i);
	let r = d.length_squared();
	let b = g.bend(r);
	let e = g.k.x + r * (2.0 * g.k.y + r * 3.0 * g.k.z);
	let (xx, xy, yy) = (g.f * (b + 2.0 * d.x * d.x * e), g.f * 2.0 * d.x * d.y * e, g.f * (b + 2.0 * d.y * d.y * e));
	let row = |a: f64, b: f64| DVec3::new(a * i, b * i, -(a * d.x + b * d.y) * i);
	Some((g.c + d * g.f * b, [row(xx, xy), row(xy, yy)], d))
}
/// Beyond this many pixels an error counts by its length, not by its square (Huber).
const SOFT: f64 = 1.5;
fn cost(e: f64) -> f64 {
	if e <= SOFT { e * e } else { SOFT * (2.0 * e - SOFT) }
}
fn weight(e: f64) -> f64 {
	if e <= SOFT { 1.0 } else { SOFT / e }
}
type M3 = DMat3;
struct Obs {
	eye: usize,
	/// by camera (turn, shift), by the lens, by the point
	a: [[f64; 6]; 2],
	k: [[f64; 6]; 2],
	b: [DVec3; 2],
	e: DVec2,
}

impl World<'_> {
	fn total(&self) -> f64 {
		self.ask.tracks.par_iter().zip(&self.points).with_min_len(8).map(|((l, w), p)| {
			let Some(p) = p else { return 0.0 };
			l.iter().filter_map(|(f, u)| self.eyes[*f].as_ref().map(|e| shine(&self.glass, e.see(*p)).map_or(1e4, |s| cost(s.0.distance(*u))))).sum::<f64>() * w
		}).sum()
	}
	/// Move everything that is there until it fits.
	fn adjust(&mut self, free: Option<Free>, rounds: usize) -> f64 {
		// cameras by number, in the order of the unknowns
		let on: Vec<usize> = (0..self.eyes.len()).filter(|i| self.eyes[*i].is_some()).collect();
		let mut place = vec![usize::MAX; self.eyes.len()];
		on.iter().enumerate().for_each(|(i, f)| place[*f] = i);
		let still = self.ask.tripod;
		let c = if still { 3 } else { 6 };
		// numbers of the lens that may change
		let glass: Vec<usize> = free.map_or_else(Vec::new, |f| [(f.focal, 0), (f.center, 1), (f.center, 2), (f.bend > 0, 3), (f.bend > 1, 4), (f.bend > 2, 5)].into_iter().filter(|x| x.0).map(|x| x.1).collect());
		let (m, n) = (on.len() * c, on.len() * c + glass.len());
		let ids: Vec<usize> = (0..self.points.len()).filter(|i| self.points[*i].is_some()).collect();
		let mut now = self.total();
		let mut damp = 1e-4f64;
		let mut rise = 2.0;
		for _ in 0..rounds {
			// ---- slopes, by point
			let rows: Vec<(Vec<Obs>, f64)> = ids.par_iter().with_min_len(8).map(|&i| {
				let p = self.points[i].unwrap();
				let (l, w) = &self.ask.tracks[i];
				let v = l.iter().filter_map(|(f, u)| {
					let e = self.eyes[*f].as_ref()?;
					let rp = e.r * p;
					let (s, j, d) = shine(&self.glass, rp + e.t)?;
					let off = *u - s;
					let k = (weight(off.length()) * w).sqrt();
					let r = d.length_squared();
					let b = self.glass.bend(r);
					// turning is about the camera, after its rotation
					let by = |g: DVec3| { let q = rp.cross(g) * k; [q.x, q.y, q.z, g.x * k, g.y * k, g.z * k] };
					let lens = |x: f64, axis: usize| [x * b * k, if axis == 0 { k } else { 0.0 }, if axis == 1 { k } else { 0.0 }, self.glass.f * x * r * k, self.glass.f * x * r * r * k, self.glass.f * x * r * r * r * k];
					let t = e.r.transpose();
					Some(Obs { eye: place[*f], a: [by(j[0]), by(j[1])], k: [lens(d.x, 0), lens(d.y, 1)], b: [t * j[0] * k, t * j[1] * k], e: off * k })
				}).collect();
				(v, *w)
			}).collect();
			// ---- by camera: which observations
			let mut by_eye: Vec<Vec<(u32, u32)>> = vec![Vec::new(); on.len()];
			for (i, (v, _)) in rows.iter().enumerate() {
				v.iter().enumerate().for_each(|(k, o)| by_eye[o.eye].push((i as u32, k as u32)));
			}
			let mut better = false;
			let mut small_step = false;
			for _ in 0..12 {
				// ---- points: their own part, inverted
				let pts: Vec<(M3, DVec3)> = rows.par_iter().with_min_len(16).map(|(v, _)| {
					let (mut h, mut g) = (M3::ZERO, DVec3::ZERO);
					for o in v {
						for r in 0..2 {
							h += M3::from_cols(o.b[r] * o.b[r].x, o.b[r] * o.b[r].y, o.b[r] * o.b[r].z);
							g += o.b[r] * o.e[r];
						}
					}
					let floor = (h.x_axis.x + h.y_axis.y + h.z_axis.z) * 1e-9 + 1e-12;
					let d = DVec3::new(h.x_axis.x, h.y_axis.y, h.z_axis.z) * damp + floor;
					((h + M3::from_diagonal(d)).inverse(), g)
				}).collect();
				// ---- the lens: what it shares with every point
				let g = glass.len();
				let shared: Vec<Vec<DVec3>> = if g == 0 { Vec::new() } else {
					rows.par_iter().with_min_len(16).map(|(v, _)| glass.iter().map(|x| v.iter().map(|o| o.b[0] * o.k[0][*x] + o.b[1] * o.k[1][*x]).sum()).collect()).collect()
				};
				// ---- cameras against cameras: every camera fills its own columns
				let mut s = vec![0.0f64; n * n];
				let mut rhs = vec![0.0f64; n];
				let (head, tail) = s.split_at_mut(m * n);
				let (rh, rt) = rhs.split_at_mut(m);
				head.par_chunks_mut(c * n).zip(rh.par_chunks_mut(c)).enumerate().for_each(|(i, (s, rhs))| {
					let mut diag = [0.0; 6];
					for (p, k) in &by_eye[i] {
						let v = &rows[*p as usize].0;
						let o = &v[*k as usize];
						let (h, gp) = &pts[*p as usize];
						// this camera with this point, times the inverse of the point
						let w: [DVec3; 6] = std::array::from_fn(|x| *h * (o.b[0] * o.a[0][x] + o.b[1] * o.a[1][x]));
						for x in 0..c {
							let col = &mut s[x * n..(x + 1) * n];
							rhs[x] += o.a[0][x] * o.e.x + o.a[1][x] * o.e.y - w[x].dot(*gp);
							diag[x] += o.a[0][x] * o.a[0][x] + o.a[1][x] * o.a[1][x];
							for y in 0..c {
								col[i * c + y] += o.a[0][x] * o.a[0][y] + o.a[1][x] * o.a[1][y];
							}
							for q in v.iter().filter(|q| q.eye >= i) {
								let (b0, b1) = (w[x].dot(q.b[0]), w[x].dot(q.b[1]));
								let col = &mut col[q.eye * c..q.eye * c + c];
								for (y, col) in col.iter_mut().enumerate() {
									*col -= q.a[0][y] * b0 + q.a[1][y] * b1;
								}
							}
							for (y, z) in glass.iter().enumerate() {
								col[m + y] += o.a[0][x] * o.k[0][*z] + o.a[1][x] * o.k[1][*z] - w[x].dot(shared[*p as usize][y]);
							}
						}
					}
					for x in 0..c {
						s[x * n + i * c + x] += diag[x] * damp + 1e-9;
					}
				});
				for (x, z) in glass.iter().enumerate() {
					let col = &mut tail[x * n..(x + 1) * n];
					let mut d = 0.0;
					for ((v, _), (sh, (h, gp))) in rows.iter().zip(shared.iter().zip(&pts)) {
						let w = *h * sh[x];
						rt[x] -= w.dot(*gp);
						for o in v {
							rt[x] += o.k[0][*z] * o.e.x + o.k[1][*z] * o.e.y;
							d += o.k[0][*z] * o.k[0][*z] + o.k[1][*z] * o.k[1][*z];
							for (y, q) in glass.iter().enumerate().skip(x) {
								col[m + y] += o.k[0][*z] * o.k[0][*q] + o.k[1][*z] * o.k[1][*q];
							}
						}
						for y in x..g {
							col[m + y] -= w.dot(sh[y]);
						}
					}
					col[m + x] += d * damp + 1e-12;
				}
				let step = solve(&s, &rhs);
				if let Some(d) = step {
					let mut next = self.clone();
					for (i, f) in on.iter().enumerate() {
						let v = &d[i * c..i * c + c];
						let e = next.eyes[*f].as_mut().unwrap();
						e.r = tidy_turn(turn(DVec3::new(v[0], v[1], v[2])) * e.r);
						if !still {
							e.t += DVec3::new(v[3], v[4], v[5]);
						}
					}
					let mut k = [next.glass.f, next.glass.c.x, next.glass.c.y, next.glass.k.x, next.glass.k.y, next.glass.k.z];
					glass.iter().enumerate().for_each(|(x, z)| k[*z] += d[m + x]);
					next.glass = Glass { f: k[0], c: DVec2::new(k[1], k[2]), k: DVec3::new(k[3], k[4], k[5]) };
					for ((id, (v, _)), (h, gp)) in ids.iter().zip(&rows).zip(&pts) {
						let mut g = *gp;
						for o in v {
							let a = &d[o.eye * c..o.eye * c + c];
							let mut u = [0.0; 2];
							for (r, u) in u.iter_mut().enumerate() {
								*u = (0..c).map(|x| o.a[r][x] * a[x]).sum::<f64>() + glass.iter().enumerate().map(|(x, z)| o.k[r][*z] * d[m + x]).sum::<f64>();
							}
							g -= o.b[0] * u[0] + o.b[1] * u[1];
						}
						let p = next.points[*id].as_mut().unwrap();
						*p += *h * g;
						if still {
							*p = p.normalize_or(DVec3::Z);
						}
					}
					let t = if next.glass.f > 1.0 { next.total() } else { f64::MAX };
					if t < now {
						small_step = now - t < now * 1e-7;
						(*self, now) = (next, t);
						damp = (damp * 0.2).max(1e-12);
						rise = 2.0;
						better = true;
						break;
					}
				}
				damp *= rise;
				rise *= 2.0;
				if damp > 1e8 {
					break;
				}
			}
			if !better || small_step || now < 1e-14 {
				break;
			}
		}
		now
	}
	/// Points that at least two cameras see from different sides.
	fn triangulate(&mut self) {
		let all: Vec<Option<DVec3>> = self.ask.tracks.par_iter().zip(&self.points).map(|((l, w), p)| {
			if p.is_some() || *w <= 0.0 {
				return *p;
			}
			let v: Vec<(&Eye, DVec2)> = l.iter().filter_map(|(f, u)| self.eyes[*f].as_ref().map(|e| (e, *u))).collect();
			spot(&self.glass, &v)
		}).collect();
		self.points = all;
	}
	fn known(&self, f: usize) -> Vec<(DVec3, DVec2, f64)> {
		self.ask.tracks.iter().zip(&self.points).filter_map(|((l, w), p)| { let p = (*p)?; let i = l.binary_search_by_key(&f, |x| x.0).ok()?; Some((p, l[i].1, *w)) }).collect()
	}
	/// Mean error of every track and every frame, in pixels.
	fn errors(&self) -> (f64, Vec<f64>, Vec<f64>) {
		let mut tr = vec![(0.0, 0usize); self.points.len()];
		let mut fr = vec![(0.0, 0usize); self.eyes.len()];
		for (i, p) in self.points.iter().enumerate() {
			let Some(p) = p else { continue };
			for (f, u) in &self.ask.tracks[i].0 {
				let Some(e) = &self.eyes[*f] else { continue };
				let d = shine(&self.glass, e.see(*p)).map_or(1e3, |s| s.0.distance(*u));
				tr[i] = (tr[i].0 + d, tr[i].1 + 1);
				fr[*f] = (fr[*f].0 + d, fr[*f].1 + 1);
			}
		}
		let mean = |l: &[(f64, usize)]| { let (s, n) = l.iter().fold((0.0, 0), |a, b| (a.0 + b.0, a.1 + b.1)); s / n.max(1) as f64 };
		let each = |l: Vec<(f64, usize)>| l.into_iter().map(|x| x.0 / x.1.max(1) as f64).collect();
		(mean(&tr), each(tr), each(fr))
	}
}
/// Rounding errors add up over many small turns.
fn tidy_turn(r: DMat3) -> DMat3 {
	let x = r.x_axis.normalize();
	let y = (r.y_axis - x * x.dot(r.y_axis)).normalize();
	DMat3::from_cols(x, y, x.cross(y))
}
/// The place of a point from the cameras that see it. None when they look almost along the same line.
fn spot(g: &Glass, v: &[(&Eye, DVec2)]) -> Option<DVec3> {
	if v.len() < 2 {
		return None;
	}
	let rays: Vec<(DVec3, DVec3)> = v.iter().map(|(e, u)| (e.place(), (e.r.transpose() * g.direction(*u).extend(1.0)).normalize())).collect();
	let wide = rays.iter().skip(1).map(|r| r.1.dot(rays[0].1)).fold(1.0, f64::min).min(rays.iter().map(|r| r.1.dot(rays[rays.len() - 1].1)).fold(1.0, f64::min));
	// the same directions in space, but another place of the camera: less than a degree tells nothing about the distance
	if wide > 0.99985 {
		return None;
	}
	// nearest point to all rays
	let (mut a, mut b) = (DMat3::ZERO, DVec3::ZERO);
	for (o, d) in &rays {
		let m = DMat3::IDENTITY - DMat3::from_cols(*d * d.x, *d * d.y, *d * d.z);
		a += m;
		b += m * *o;
	}
	let mut p = a.inverse() * b;
	if !p.is_finite() {
		return None;
	}
	let fault = |p: DVec3| v.iter().map(|(e, u)| shine(g, e.see(p)).map_or(1e4, |s| cost(s.0.distance(*u)))).sum::<f64>();
	let mut now = fault(p);
	let mut damp = 1e-3;
	for _ in 0..20 {
		let (mut h, mut r) = (DMat3::ZERO, DVec3::ZERO);
		for (e, u) in v {
			let Some((s, j, _)) = shine(g, e.see(p)) else { continue };
			let off = *u - s;
			let w = weight(off.length());
			for k in 0..2 {
				let q = e.r.transpose() * j[k];
				h += DMat3::from_cols(q * q.x, q * q.y, q * q.z) * w;
				r += q * off[k] * w;
			}
		}
		let d = DVec3::new(h.x_axis.x, h.y_axis.y, h.z_axis.z) * damp;
		let n = p + (h + DMat3::from_diagonal(d)).inverse() * r;
		let t = if n.is_finite() { fault(n) } else { f64::MAX };
		if t < now {
			let end = now - t < now * 1e-9;
			(p, now, damp) = (n, t, damp * 0.2);
			if end {
				break;
			}
		} else {
			damp *= 10.0;
			if damp > 1e6 {
				break;
			}
		}
	}
	(v.iter().all(|(e, _)| e.see(p).z > 0.0) && (now / v.len() as f64) < 100.0).then_some(p)
}
/// Turn and move a camera until known points fall where they were seen. Mean cost of a point.
fn stand(g: &Glass, e: &Eye, l: &[(DVec3, DVec2, f64)], still: bool) -> (Eye, f64) {
	let fault = |e: &Eye| l.iter().map(|(p, u, w)| shine(g, e.see(*p)).map_or(1e4, |s| cost(s.0.distance(*u))) * w).sum::<f64>();
	let (mut e, mut now, mut damp) = (*e, fault(e), 1e-3f64);
	let n = if still { 3 } else { 6 };
	for _ in 0..60 {
		let (mut a, mut b) = (vec![0.0; n * n], vec![0.0; n]);
		for (p, u, w) in l {
			let rp = e.r * *p;
			let Some((s, j, _)) = shine(g, rp + e.t) else { continue };
			let off = *u - s;
			let w = weight(off.length()) * w;
			for k in 0..2 {
				let t = rp.cross(j[k]);
				let q = [t.x, t.y, t.z, j[k].x, j[k].y, j[k].z];
				for x in 0..n {
					(0..n).for_each(|y| a[x * n + y] += q[x] * q[y] * w);
					b[x] += q[x] * off[k] * w;
				}
			}
		}
		(0..n).for_each(|i| a[i * n + i] += a[i * n + i] * damp + 1e-12);
		let next = solve(&a, &b).map(|d| Eye { r: tidy_turn(turn(DVec3::new(d[0], d[1], d[2])) * e.r), t: if still { e.t } else { e.t + DVec3::new(d[3], d[4], d[5]) } });
		let t = next.as_ref().map_or(f64::MAX, fault);
		if t < now {
			let end = now - t < now * 1e-9;
			(e, now, damp) = (next.unwrap(), t, damp * 0.2);
			if end {
				break;
			}
		} else {
			damp *= 8.0;
			if damp > 1e8 {
				break;
			}
		}
	}
	(e, now / l.iter().map(|x| x.2).sum::<f64>().max(1e-9))
}
/// A camera from six or more known points without knowing where to begin.
fn stand_anywhere(g: &Glass, l: &[(DVec3, DVec2, f64)]) -> Option<Eye> {
	if l.len() < 6 {
		return None;
	}
	let c = l.iter().map(|x| x.0).sum::<DVec3>() / l.len() as f64;
	let k = l.iter().map(|x| x.0.distance(c)).sum::<f64>() / l.len() as f64;
	let v = null(l.iter().flat_map(|(p, u, _)| {
		let (p, d) = ((*p - c) / k, g.direction(*u));
		[[p.x, p.y, p.z, 1.0, 0.0, 0.0, 0.0, 0.0, -d.x * p.x, -d.x * p.y, -d.x * p.z, -d.x], [0.0, 0.0, 0.0, 0.0, p.x, p.y, p.z, 1.0, -d.y * p.x, -d.y * p.y, -d.y * p.z, -d.y]]
	}));
	let m = DMat3::from_cols(DVec3::new(v[0], v[4], v[8]), DVec3::new(v[1], v[5], v[9]), DVec3::new(v[2], v[6], v[10]));
	let t = DVec3::new(v[3], v[7], v[11]);
	let s = m.determinant().signum();
	let (u, d, w) = svd(m * s);
	let r = u * w.transpose();
	let t = t * s / ((d.x + d.y + d.z) / 3.0);
	Some(Eye { r, t: t * k - r * c })
}
/// Random numbers, the same ones every time.
struct Dice(u64);
impl Dice {
	fn roll(&mut self, n: usize) -> usize {
		self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
		((self.0 >> 33) as usize) % n
	}
}
/// Possible second cameras for directions seen from two places; the first one is at home.
fn pairs(l: &[(DVec2, DVec2)], px: f64) -> Vec<Eye> {
	let mut out = Vec::new();
	// ---- essential matrix from eight at a time, the one most agree with
	let fault = |e: &DMat3, a: DVec2, b: DVec2| {
		let (x, y) = (*e * a.extend(1.0), e.transpose() * b.extend(1.0));
		let s = b.extend(1.0).dot(x);
		s.abs() / (x.x * x.x + x.y * x.y + y.x * y.x + y.y * y.y).sqrt().max(1e-300)
	};
	let eight = |p: &mut dyn Iterator<Item = (DVec2, DVec2)>| {
		let v = null(p.map(|(a, b)| [b.x * a.x, b.x * a.y, b.x, b.y * a.x, b.y * a.y, b.y, a.x, a.y, 1.0]));
		let (u, _, w) = svd(DMat3::from_cols_array(&v).transpose());
		u * DMat3::from_diagonal(DVec3::new(1.0, 1.0, 0.0)) * w.transpose()
	};
	if l.len() >= 8 {
		let mut dice = Dice(7);
		let limit = 1.5 * px;
		let mut best = (0usize, DMat3::ZERO);
		for _ in 0..300 {
			let mut pick: Vec<usize> = Vec::with_capacity(8);
			while pick.len() < 8 {
				let k = dice.roll(l.len());
				if !pick.contains(&k) {
					pick.push(k);
				}
			}
			let e = eight(&mut pick.iter().map(|k| l[*k]));
			let n = l.iter().filter(|(a, b)| fault(&e, *a, *b) < limit).count();
			if n > best.0 {
				best = (n, e);
			}
			if n == l.len() && l.len() == 8 {
				break;
			}
		}
		let mut e = best.1;
		for _ in 0..3 {
			let good: Vec<_> = l.iter().copied().filter(|(a, b)| fault(&e, *a, *b) < limit).collect();
			if good.len() < 8 {
				break;
			}
			e = eight(&mut good.into_iter());
		}
		let (u, _, w) = svd(e);
		let q = DMat3::from_cols(DVec3::Y, -DVec3::X, DVec3::Z);
		for r in [u * q * w.transpose(), u * q.transpose() * w.transpose()] {
			for t in [u.z_axis, -u.z_axis] {
				out.push(Eye { r, t });
			}
		}
	}
	// ---- a flat scene (Y. Ma et al., "An invitation to 3-D vision", 5.3)
	if let Some(h) = homography(l) {
		let (_, mid, _) = svd(h);
		let mut h = h * mid.y.abs().max(1e-12).recip();
		let (a, b) = l[0];
		if b.extend(1.0).dot(h * a.extend(1.0)) < 0.0 {
			h *= -1.0;
		}
		let (s, v) = eigen((h.transpose() * h).to_cols_array_2d());
		let (s1, s3) = (s[2], s[0]);
		if s1 - s3 > 1e-9 {
			let (v1, v2, v3) = (DVec3::from(v[2]), DVec3::from(v[1]), DVec3::from(v[0]));
			let (x, y) = ((1.0 - s3).max(0.0).sqrt(), (s1 - 1.0).max(0.0).sqrt());
			let d = (s1 - s3).sqrt();
			for u in [(v1 * x + v3 * y) / d, (v1 * x - v3 * y) / d] {
				let n = v2.cross(u);
				let a = DMat3::from_cols(v2, u, n);
				let b = DMat3::from_cols(h * v2, h * u, (h * v2).cross(h * u));
				let r = tidy_turn(b * a.transpose());
				let t = (h - r) * n;
				for (t, _) in [(t, n), (-t, -n)] {
					if t.length() > 1e-9 {
						out.push(Eye { r, t: t.normalize() });
					}
				}
			}
		}
	}
	out
}
/// The turn that takes directions to directions (Kabsch).
fn rotation(l: impl Iterator<Item = (DVec3, DVec3)>) -> DMat3 {
	let mut m = DMat3::ZERO;
	for (a, b) in l {
		m += DMat3::from_cols(b * a.x, b * a.y, b * a.z);
	}
	let (u, _, v) = svd(m);
	u * v.transpose()
}
fn both(ask: &Ask, a: usize, b: usize) -> Vec<(usize, DVec2, DVec2)> {
	ask.tracks.iter().enumerate().filter(|t| t.1.1 > 0.0).filter_map(|(i, (l, _))| Some((i, l[l.binary_search_by_key(&a, |x| x.0).ok()?].1, l[l.binary_search_by_key(&b, |x| x.0).ok()?].1))).collect()
}
/// Pairs of frames that show the depth of the scene best: many points in common, and much that no turn explains.
fn starts(ask: &Ask, g: &Glass, most: usize) -> Vec<(usize, usize)> {
	let count: Vec<usize> = { let mut c = vec![0; ask.frames]; ask.tracks.iter().filter(|t| t.1 > 0.0).flat_map(|t| &t.0).for_each(|s| c[s.0] += 1); c };
	let good: Vec<usize> = (0..ask.frames).filter(|f| count[*f] >= 7).collect();
	if good.len() < 2 {
		return Vec::new();
	}
	let n = good.len().min(20);
	let some: Vec<usize> = (0..n).map(|i| good[i * (good.len() - 1) / (n - 1).max(1)]).collect();
	let list: Vec<(usize, usize)> = (0..n).flat_map(|i| (i + 1..n).map(move |j| (i, j))).map(|(i, j)| (some[i], some[j])).filter(|x| x.0 != x.1).collect();
	let mut l: Vec<(f64, (usize, usize))> = list.into_par_iter().filter_map(|(a, b)| {
		let c = both(ask, a, b);
		if c.len() < 7 {
			return None;
		}
		let d: Vec<(DVec3, DVec3)> = c.iter().map(|x| (g.direction(x.1).extend(1.0).normalize(), g.direction(x.2).extend(1.0).normalize())).collect();
		let r = rotation(d.iter().copied());
		let mut off: Vec<f64> = d.iter().map(|(a, b)| (r * *a).angle_between(*b)).collect();
		off.sort_by(f64::total_cmp);
		let depth = off[off.len() * 3 / 4];
		// twelve degrees are plenty; with few points in common everything rests on them
		Some((depth / (depth + 0.05) * (c.len() as f64).min(60.0).sqrt(), (a, b)))
	}).collect();
	l.sort_by(|a, b| b.0.total_cmp(&a.0));
	// not the same thing over and over
	let mut out: Vec<(usize, usize)> = Vec::new();
	let near = (ask.frames / 12).max(1);
	for (_, p) in l {
		if out.iter().all(|q| q.0.abs_diff(p.0) + q.1.abs_diff(p.1) > near) {
			out.push(p);
			if out.len() >= most {
				break;
			}
		}
	}
	out
}
fn begin<'a>(ask: &'a Ask, g: Glass, a: usize, b: usize) -> Option<World<'a>> {
	let c = both(ask, a, b);
	let l: Vec<(DVec2, DVec2)> = c.iter().map(|x| (g.direction(x.1), g.direction(x.2))).collect();
	if l.len() < 7 {
		return None;
	}
	let mut best: Option<(f64, World)> = None;
	for e in pairs(&l, 1.0 / g.f) {
		let mut w = World { ask, glass: g, eyes: vec![None; ask.frames], points: vec![None; ask.tracks.len()] };
		(w.eyes[a], w.eyes[b]) = (Some(Eye::HOME), Some(e));
		w.triangulate();
		let n = w.points.iter().flatten().count();
		if n < 7 || n * 2 < l.len() {
			continue;
		}
		w.adjust(None, 12);
		// what is behind a camera does not count, and what is missing counts as bad
		let t = w.total() + (l.len() - n) as f64 * 50.0;
		if best.as_ref().is_none_or(|b| t < b.0) {
			best = Some((t, w));
		}
	}
	best.map(|b| b.1)
}
/// Bring in one frame after the other, those with the most known points first.
fn grow(w: &mut World, frames: &[usize]) {
	let mut size = w.eyes.iter().flatten().count();
	let mut tried = vec![0usize; w.eyes.len()];
	loop {
		let next = frames.iter().copied().filter(|f| w.eyes[*f].is_none()).map(|f| (w.known(f), f)).filter(|(k, f)| k.len() >= 5 && k.len() > tried[*f]).max_by_key(|(k, f)| {
			// neighbours of what is known are easy
			let near = w.eyes.iter().enumerate().filter(|e| e.1.is_some()).map(|e| e.0.abs_diff(*f)).min().unwrap_or(0);
			(k.len().min(40), usize::MAX - near)
		});
		let Some((k, f)) = next else { break };
		tried[f] = k.len();
		let mut near: Vec<usize> = (0..w.eyes.len()).filter(|i| w.eyes[*i].is_some()).collect();
		near.sort_by_key(|i| i.abs_diff(f));
		let mut best: Option<(Eye, f64)> = None;
		let ways = near.iter().take(2).map(|i| w.eyes[*i].unwrap()).chain(stand_anywhere(&w.glass, &k));
		for e in ways.collect::<Vec<_>>() {
			let x = stand(&w.glass, &e, &k, w.ask.tripod);
			let fine = x.1 < 4.0;
			if best.as_ref().is_none_or(|b| x.1 < b.1) {
				best = Some(x);
			}
			if fine {
				break;
			}
		}
		let Some((e, _)) = best.filter(|b| b.1 < 60.0) else { continue };
		w.eyes[f] = Some(e);
		w.triangulate();
		let n = w.eyes.iter().flatten().count();
		if n > size + size / 2 {
			w.adjust(None, 8);
			size = n;
		}
	}
	w.triangulate();
}
fn on_tripod<'a>(ask: &'a Ask, g: Glass, frames: &[usize]) -> World<'a> {
	let mut w = World { ask, glass: g, eyes: vec![None; ask.frames], points: vec![None; ask.tracks.len()] };
	let Some(first) = frames.iter().copied().max_by_key(|f| ask.tracks.iter().filter(|t| t.1 > 0.0 && t.0.binary_search_by_key(f, |x| x.0).is_ok()).count()) else { return w };
	w.eyes[first] = Some(Eye::HOME);
	let learn = |w: &mut World, f: usize| {
		let e = w.eyes[f].unwrap();
		for (i, (l, k)) in ask.tracks.iter().enumerate().filter(|t| t.1.1 > 0.0) {
			if let (None, true, Ok(x)) = (w.points[i], *k > 0.0, l.binary_search_by_key(&f, |x| x.0)) {
				w.points[i] = Some((e.r.transpose() * g.direction(l[x].1).extend(1.0)).normalize());
			}
		}
	};
	learn(&mut w, first);
	loop {
		let next = frames.iter().copied().filter(|f| w.eyes[*f].is_none()).map(|f| (w.known(f), f)).filter(|x| x.0.len() >= 3).max_by_key(|x| x.0.len());
		let Some((k, f)) = next else { break };
		let r = rotation(k.iter().map(|(p, u, _)| (*p, g.direction(*u).extend(1.0).normalize())));
		w.eyes[f] = Some(stand(&g, &Eye { r, t: DVec3::ZERO }, &k, true).0);
		learn(&mut w, f);
	}
	w
}

/// Work it out. `on` hears how far it is, from 0 to 1.
pub fn camera(ask: &Ask, on: &(dyn Fn(f64) + Sync)) -> Result<Found, String> {
	let used = ask.tracks.iter().filter(|t| t.1 > 0.0 && t.0.len() > 1).count();
	if used < if ask.tripod { 3 } else { 8 } {
		return Err(format!("{used} tracks are too few; the camera needs at least {}, seen in the same pictures", if ask.tripod { 3 } else { 8 }));
	}
	let count = |f: usize| ask.tracks.iter().filter(|t| t.1 > 0.0 && t.0.binary_search_by_key(&f, |x| x.0).is_ok()).count();
	let good: Vec<usize> = (0..ask.frames).filter(|f| count(*f) >= if ask.tripod { 2 } else { 5 }).collect();
	// a part of the frames tells as much as all of them
	const MANY: usize = 90;
	let some = |n: usize| -> Vec<usize> { let n = n.min(good.len()); let mut v: Vec<usize> = (0..n).map(|i| good[i * (good.len() - 1) / (n - 1).max(1)]).collect(); v.dedup(); v };
	let lenses: Vec<Glass> = if ask.any_lens { [1.0, 0.6, 1.6, 2.6].iter().map(|k| Glass { f: ask.glass.f * k, ..ask.glass }).collect() } else { vec![ask.glass] };
	// ---- a rough answer from every beginning; the best one goes on
	let free = Free { bend: ask.free.bend.min(1), ..ask.free };
	let any = free.focal || free.bend > 0 || free.center;
	let few = some(24);
	let ways: Vec<(Glass, Option<(usize, usize)>)> = lenses.iter().flat_map(|g| {
		let s = if ask.tripod { vec![None] } else if let Some(b) = ask.begin { vec![Some(b)] } else { starts(ask, g, if lenses.len() > 1 { 3 } else { 6 }).into_iter().map(Some).collect() };
		s.into_iter().map(|b| (*g, b))
	}).collect();
	if ways.is_empty() {
		return Err("no two pictures have at least 7 tracks in common; follow points through more pictures".into());
	}
	let done = std::sync::atomic::AtomicUsize::new(0);
	let tries: Vec<(f64, World, (usize, usize))> = ways.par_iter().filter_map(|(g, b)| {
		let mut w = match b {
			None => on_tripod(ask, *g, &few),
			Some((a, b)) => {
				let mut w = begin(ask, *g, *a, *b)?;
				grow(&mut w, &few);
				w
			}
		};
		w.adjust(None, 10);
		if any {
			// first the lens alone with everything else, its distortion after that
			w.adjust(Some(Free { bend: 0, center: false, ..free }), 15);
			w.adjust(Some(free), 10);
		}
		on(0.6 * (1 + done.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) as f64 / ways.len() as f64);
		let (e, _, _) = w.errors();
		// much that is left out makes a small error worthless
		let (n, m) = (w.points.iter().flatten().count(), w.eyes.iter().flatten().count());
		let whole = (n as f64 / used as f64).min(1.0) * (m as f64 / few.len() as f64).min(1.0);
		(n > 0 && w.glass.f.is_finite()).then_some(((e + 0.05) / whole.max(1e-3).powi(2), w, b.unwrap_or_default()))
	}).collect();
	let Some((_, mut w, from)) = tries.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)) else {
		return Err("the points do not fit any camera; either the camera did not move from its place (then say so: tripod), or the tracks jump".into());
	};
	// ---- more pictures, then all of them
	let full = |w: &mut World, rounds: usize| if any { w.adjust(Some(ask.free), rounds) } else { w.adjust(None, rounds) };
	let bring = |w: &mut World, l: &[usize]| if ask.tripod {
		for f in l.iter().copied() {
			if w.eyes[f].is_none() {
				let k = w.known(f);
				if k.len() >= 2 {
					let r = rotation(k.iter().map(|(p, u, _)| (*p, w.glass.direction(*u).extend(1.0).normalize())));
					w.eyes[f] = Some(stand(&w.glass, &Eye { r, t: DVec3::ZERO }, &k, true).0);
				}
			}
		}
		for (i, (l, k)) in ask.tracks.iter().enumerate() {
			if w.points[i].is_none() && *k > 0.0 && let Some((f, u)) = l.iter().find(|x| w.eyes[x.0].is_some()) {
				w.points[i] = Some((w.eyes[*f].unwrap().r.transpose() * w.glass.direction(*u).extend(1.0)).normalize());
			}
		}
	} else {
		grow(w, l)
	};
	bring(&mut w, &some(MANY));
	full(&mut w, 30);
	on(0.75);
	let mut left_out = vec![false; ask.tracks.len()];
	if ask.drop {
		for _ in 0..3 {
			let (_, t, _) = w.errors();
			let mut v: Vec<f64> = (0..t.len()).filter(|i| w.points[*i].is_some()).map(|i| t[i]).collect();
			v.sort_by(f64::total_cmp);
			let limit = (v.get(v.len() / 2).copied().unwrap_or(0.0) * 4.0).max(1.0);
			let bad: Vec<usize> = (0..t.len()).filter(|i| w.points[*i].is_some() && t[*i] > limit).collect();
			if bad.is_empty() || v.len() - bad.len() < 8 {
				break;
			}
			bad.iter().for_each(|i| (w.points[*i], left_out[*i]) = (None, true));
			full(&mut w, 15);
		}
	}
	on(0.85);
	let less: Vec<(Vec<Seen>, f64)>;
	let mut own;
	if left_out.iter().any(|x| *x) {
		less = ask.tracks.iter().zip(&left_out).map(|((l, k), o)| (l.clone(), if *o { 0.0 } else { *k })).collect();
		own = Ask { tracks: less, ..ask.clone() };
	} else {
		own = ask.clone();
	}
	own.any_lens = false;
	let mut w = World { ask: &own, glass: w.glass, eyes: w.eyes, points: w.points };
	if good.len() > MANY {
		let rest: Vec<usize> = good.iter().copied().filter(|f| w.eyes[*f].is_none()).collect();
		// every frame by itself from the points that are known now
		let near = |w: &World, f: usize| (1..w.eyes.len()).flat_map(|d| [f.checked_sub(d), Some(f + d)]).flatten().find_map(|i| w.eyes.get(i).copied().flatten());
		let l: Vec<(usize, Eye)> = rest.par_iter().filter_map(|f| {
			let k = w.known(*f);
			let e = near(&w, *f)?;
			(k.len() >= if ask.tripod { 2 } else { 4 }).then(|| (*f, stand(&w.glass, &e, &k, ask.tripod).0))
		}).collect();
		l.into_iter().for_each(|(f, e)| w.eyes[f] = Some(e));
		w.triangulate();
		if good.len() <= 400 {
			full(&mut w, 8);
		} else {
			// points and cameras in turns: the points have learnt from ninety frames already
			for f in 0..w.eyes.len() {
				if let Some(e) = w.eyes[f] {
					let k = w.known(f);
					if k.len() >= 4 {
						w.eyes[f] = Some(stand(&w.glass, &e, &k, ask.tripod).0);
					}
				}
			}
		}
	} else {
		bring(&mut w, &good);
		full(&mut w, 30);
	}
	on(1.0);
	// what was left out still has an error to show
	for i in 0..left_out.len() {
		if left_out[i] {
			let v: Vec<(&Eye, DVec2)> = ask.tracks[i].0.iter().filter_map(|(f, u)| w.eyes[*f].as_ref().map(|e| (e, *u))).collect();
			w.points[i] = if ask.tripod { None } else { spot(&w.glass, &v) };
		}
	}
	let (_, mut track_error, _) = w.errors();
	for i in 0..left_out.len() {
		if left_out[i] {
			if w.points[i].is_none() {
				track_error[i] = 1e3;
			}
			w.points[i] = None;
		}
	}
	let (error, _, frame_error) = w.errors();
	if w.points.iter().flatten().count() < 3 || !error.is_finite() {
		return Err("no camera fits these tracks".into());
	}
	Ok(Found { glass: w.glass, eyes: w.eyes.clone(), points: w.points.clone(), error, track_error, frame_error, begin: from })
}
