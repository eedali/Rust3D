//! Following a point from one picture to another: a rough look over the area where it may be, then Gauss-Newton steps on
//! the difference of the brightness, with the slopes of both pictures (S. Benhimane and E. Malis, "Homography-based 2D
//! visual tracking and servoing", 2007). Brightness and contrast may change.
use crate::gray::{Gray, Levels, down, up};
use glam::{Mat2, Vec2};
use r3d_core::TrackModel;

/// Where the point is, and how its surroundings are turned and stretched.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
	pub at: Vec2,
	pub shape: Mat2,
}
/// Brightness in the surroundings, without mean and with length one, and weights that fall towards the edge.
struct Patch {
	n: i32,
	step: f32,
	v: Vec<f32>,
	w: Vec<f32>,
	/// slopes along the axes of the patch, in the same units
	d: Vec<Vec2>,
}
const NONE: f32 = -2.0;
fn weights(n: i32) -> Vec<f32> {
	let s = n as f32 * 0.7 + 0.5;
	let mut w: Vec<f32> = (-n..=n).flat_map(|y| (-n..=n).map(move |x| (-((x * x + y * y) as f32) / (2.0 * s * s)).exp())).collect();
	let sum: f32 = w.iter().sum();
	w.iter_mut().for_each(|w| *w /= sum);
	w
}
/// Read a patch; false when it is flat.
fn read(g: &Gray, p: &Pose, n: i32, step: f32, w: &[f32], v: &mut Vec<f32>) -> bool {
	v.clear();
	v.extend((-n..=n).flat_map(|y| (-n..=n).map(move |x| g.at(p.at + p.shape * Vec2::new(x as f32, y as f32) * step))));
	let mean: f32 = v.iter().zip(w).map(|(v, w)| v * w).sum();
	let len = v.iter().zip(w).map(|(v, w)| (v - mean) * (v - mean) * w).sum::<f32>().sqrt();
	if len < 1e-4 {
		return false;
	}
	v.iter_mut().for_each(|x| *x = (*x - mean) / len);
	true
}
fn slopes(v: &[f32], n: i32) -> Vec<Vec2> {
	let k = (n * 2 + 1) as usize;
	let at = |x: usize, y: usize| v[y * k + x];
	(0..k * k)
		.map(|i| {
			let (x, y) = (i % k, i / k);
			let d = |a: f32, b: f32, w: usize| (b - a) / w as f32;
			let (x0, x1, y0, y1) = (x.saturating_sub(1), (x + 1).min(k - 1), y.saturating_sub(1), (y + 1).min(k - 1));
			Vec2::new(d(at(x0, y), at(x1, y), x1 - x0), d(at(x, y0), at(x, y1), y1 - y0))
		})
		.collect()
}
fn alike(a: &[f32], b: &[f32], w: &[f32]) -> f32 {
	a.iter().zip(b).zip(w).map(|((a, b), w)| a * b * w).sum()
}
impl Patch {
	fn new(g: &Gray, p: &Pose, half: f32) -> Option<Patch> {
		// samples a pixel apart, but not more than makes sense
		let n = (half.round() as i32).clamp(2, 24);
		let step = half / n as f32;
		let (w, mut v) = (weights(n), Vec::new());
		read(g, p, n, step, &w, &mut v).then(|| Patch { n, step, d: slopes(&v, n), v, w })
	}
	/// Look at whole pixels round a place; the best one and how alike it is. First every other pixel with a quarter of
	/// the patch, then the best of them and their neighbours with all of it.
	fn seek(&self, g: &Gray, from: &Pose, reach: f32) -> (Vec2, f32) {
		let r = reach.ceil() as i32;
		let k = self.n * 2 + 1;
		// where every point of the patch lies between the pixels is the same for all steps of whole pixels
		let spot = |i: i32| {
			let p = from.at + from.shape * Vec2::new((i % k - self.n) as f32, (i / k - self.n) as f32) * self.step;
			let c = p.floor();
			let f = p - c;
			(c.x as i32, c.y as i32, [(1.0 - f.x) * (1.0 - f.y), f.x * (1.0 - f.y), (1.0 - f.x) * f.y, f.x * f.y])
		};
		let all: Vec<i32> = (0..k * k).collect();
		let few: Vec<i32> = all.iter().copied().filter(|i| (i % k) % 2 == self.n % 2 && (i / k) % 2 == self.n % 2).collect();
		let take = |l: &[i32]| {
			let v: Vec<_> = l.iter().map(|i| spot(*i)).collect();
			let sum: f32 = l.iter().map(|i| self.w[*i as usize]).sum();
			let w: Vec<f32> = l.iter().map(|i| self.w[*i as usize] / sum).collect();
			let mean: f32 = l.iter().zip(&w).map(|(i, w)| self.v[*i as usize] * w).sum();
			let len = l.iter().zip(&w).map(|(i, w)| (self.v[*i as usize] - mean).powi(2) * w).sum::<f32>().sqrt().max(1e-6);
			// likeness is a sum of the picture times this
			let t: Vec<f32> = l.iter().zip(&w).map(|(i, w)| (self.v[*i as usize] - mean) / len * w).collect();
			let (x, y) = ((v.iter().map(|v| v.0).min().unwrap(), v.iter().map(|v| v.0).max().unwrap()), (v.iter().map(|v| v.1).min().unwrap(), v.iter().map(|v| v.1).max().unwrap()));
			(v, w, t, x, y)
		};
		let (gw, gh) = (g.w as i32, g.h as i32);
		let score = |(v, w, t, x, y): &(Vec<(i32, i32, [f32; 4])>, Vec<f32>, Vec<f32>, (i32, i32), (i32, i32)), dx: i32, dy: i32| {
			let inside = x.0 + dx >= 0 && y.0 + dy >= 0 && x.1 + dx < gw - 1 && y.1 + dy < gh - 1;
			let (mut m, mut q, mut c) = (0.0f32, 0.0f32, 0.0f32);
			for ((p, w), t) in v.iter().zip(w).zip(t) {
				let (mut i, mut j) = (p.0 + dx, p.1 + dy);
				if !inside {
					(i, j) = (i.clamp(0, gw - 2), j.clamp(0, gh - 2));
				}
				let o = (j * gw + i) as usize;
				let (a, b) = (&g.v[o..o + 2], &g.v[o + g.w..o + g.w + 2]);
				let f = a[0] * p.2[0] + a[1] * p.2[1] + b[0] * p.2[2] + b[1] * p.2[3];
				m += f * w;
				q += f * f * w;
				c += f * t;
			}
			let len = (q - m * m).max(0.0).sqrt();
			// of two that are as good the nearer one
			if len < 1e-4 { NONE } else { c / len - (dx * dx + dy * dy) as f32 / (r * r + 1) as f32 * 0.02 }
		};
		let holds = |dx: i32, dy: i32| g.holds(from.at + Vec2::new(dx as f32, dy as f32));
		const KEEP: usize = 5;
		let mut top = [(NONE, 0, 0); KEEP];
		let rough = take(if self.n >= 4 { &few } else { &all });
		let step = if r >= 4 { 2 } else { 1 };
		let mut y = -(r / step) * step;
		while y <= r {
			let mut x = -(r / step) * step;
			while x <= r {
				if holds(x, y) {
					let s = score(&rough, x, y);
					if s > top[KEEP - 1].0 {
						let i = top.iter().position(|t| s > t.0).unwrap();
						top[i..].rotate_right(1);
						top[i] = (s, x, y);
					}
				}
				x += step;
			}
			y += step;
		}
		let fine = take(&all);
		let mut best = (NONE, 0, 0);
		for (_, x, y) in top.into_iter().filter(|t| t.0 > NONE) {
			for j in y - step + 1..=y + step - 1 {
				for i in x - step + 1..=x + step - 1 {
					if holds(i, j) {
						let s = score(&fine, i, j);
						if s > best.0 {
							best = (s, i, j);
						}
					}
				}
			}
		}
		(from.at + Vec2::new(best.1 as f32, best.2 as f32), best.0)
	}
	/// To a fraction of a pixel.
	fn refine(&self, g: &Gray, p: &Pose, model: TrackModel, steps: usize) -> (Pose, f32) {
		let mut p = *p;
		let mut v = Vec::with_capacity(self.v.len());
		let score = |p: &Pose, v: &mut Vec<f32>| if read(g, p, self.n, self.step, &self.w, v) { alike(&self.v, v, &self.w) } else { NONE };
		let mut now = score(&p, &mut v);
		let n = self.n;
		let mut damp = 1e-3f32;
		for _ in 0..steps {
			if now == NONE {
				break;
			}
			let d = slopes(&v, n);
			let (mut a, mut b) = ([[0.0f32; 6]; 6], [0.0f32; 6]);
			let k = match model {
				TrackModel::Location => 2,
				TrackModel::LocationRotation | TrackModel::LocationScale => 3,
				TrackModel::LocationRotationScale => 4,
				TrackModel::Affine => 6,
			};
			for (i, ((t, x), w)) in self.v.iter().zip(&v).zip(&self.w).enumerate() {
				let (x0, y0) = ((i as i32 % (2 * n + 1) - n) as f32, (i as i32 / (2 * n + 1) - n) as f32);
				// the mean of both slopes takes one step where one of them alone takes two
				let s = (self.d[i] + d[i]) * 0.5;
				let (grow, spin) = (s.x * x0 + s.y * y0, s.y * x0 - s.x * y0);
				let j = match model {
					TrackModel::Location => [s.x, s.y, 0.0, 0.0, 0.0, 0.0],
					TrackModel::LocationRotation => [s.x, s.y, spin, 0.0, 0.0, 0.0],
					TrackModel::LocationScale => [s.x, s.y, grow, 0.0, 0.0, 0.0],
					TrackModel::LocationRotationScale => [s.x, s.y, grow, spin, 0.0, 0.0],
					TrackModel::Affine => [s.x, s.y, s.x * x0, s.x * y0, s.y * x0, s.y * y0],
				};
				let e = t - x;
				for q in 0..k {
					for r in 0..=q {
						a[q][r] += j[q] * j[r] * w;
					}
					b[q] += j[q] * e * w;
				}
			}
			let Some(q) = small(&a, &b, k, damp) else { break };
			// in the axes of the patch, so it works for turned ones too
			let m = match model {
				TrackModel::Location => Mat2::IDENTITY,
				TrackModel::LocationRotation => Mat2::from_angle(q[2]),
				TrackModel::LocationScale => Mat2::from_diagonal(Vec2::splat(1.0 + q[2])),
				TrackModel::LocationRotationScale => Mat2::from_cols(Vec2::new(1.0 + q[2], q[3]), Vec2::new(-q[3], 1.0 + q[2])),
				TrackModel::Affine => Mat2::from_cols(Vec2::new(1.0 + q[2], q[4]), Vec2::new(q[3], 1.0 + q[5])),
			};
			let next = Pose { at: p.at + p.shape * Vec2::new(q[0], q[1]) * self.step, shape: p.shape * m };
			let s = score(&next, &mut v);
			if s >= now {
				let moved = next.at.distance(p.at);
				(p, now, damp) = (next, s, (damp * 0.1).max(1e-6));
				if moved < 1e-3 {
					break;
				}
			} else {
				damp *= 20.0;
				if damp > 1e3 {
					break;
				}
				now = score(&p, &mut v);
			}
		}
		(p, now)
	}
}
/// Cholesky for a few unknowns; the diagonal is raised by a share of itself.
fn small(a: &[[f32; 6]; 6], b: &[f32; 6], n: usize, damp: f32) -> Option<[f32; 6]> {
	let mut l = [[0.0f64; 6]; 6];
	for i in 0..n {
		for j in 0..=i {
			let mut s = a[i][j] as f64 * if i == j { 1.0 + damp as f64 } else { 1.0 };
			(0..j).for_each(|k| s -= l[i][k] * l[j][k]);
			if i == j {
				if s <= 1e-12 {
					return None;
				}
				l[i][i] = s.sqrt();
			} else {
				l[i][j] = s / l[j][j];
			}
		}
	}
	let mut y = [0.0f64; 6];
	for i in 0..n {
		y[i] = (b[i] as f64 - (0..i).map(|k| l[i][k] * y[k]).sum::<f64>()) / l[i][i];
	}
	for i in (0..n).rev() {
		y[i] = (y[i] - (i + 1..n).map(|k| l[k][i] * y[k]).sum::<f64>()) / l[i][i];
	}
	Some(y.map(|v| v as f32))
}

/// How a point looks, in all sizes that are needed to find it again.
pub struct Look {
	levels: Vec<(Patch, TrackModel)>,
	half: f32,
}
impl Look {
	/// None when there is nothing to see.
	pub fn new(from: &Levels, at: &Pose, half: f32, model: TrackModel) -> Option<Look> {
		// the level on which the square is still large enough to be recognised
		let top = (0..from.0.len()).rev().find(|l| half / (1 << l) as f32 >= 4.0 || *l == 0)?;
		let levels = (0..=top).map(|l| {
			let k = half / (1 << l) as f32;
			// turning and growing are only seen well in the larger pictures
			Some((Patch::new(&from.0[l], &Pose { at: down(at.at, l), shape: at.shape }, k.max(3.0))?, if l == 0 || k >= 6.0 { model } else { TrackModel::Location }))
		}).collect::<Option<Vec<_>>>()?;
		Some(Look { levels, half })
	}
	/// Find it in another picture. `guess` is where it should be, `reach` how far from there it may be, in pixels.
	/// Returns the place and how alike it is, from 0 to 1.
	pub fn find(&self, to: &Levels, guess: &Pose, reach: f32, least: f32) -> Option<(Pose, f32)> {
		let top = self.levels.len().min(to.0.len()) - 1;
		let mut p = *guess;
		let mut s = NONE;
		for l in (0..=top).rev() {
			let k = (1 << l) as f32;
			let (t, model) = &self.levels[l];
			let mut q = Pose { at: down(p.at, l), shape: p.shape };
			if l == top && reach > 0.0 {
				(q.at, s) = t.seek(&to.0[l], &q, (reach / k).max(1.0));
				if s == NONE {
					return None;
				}
			}
			if l == 0 {
				// first only the place, then everything
				q = t.refine(&to.0[l], &q, TrackModel::Location, 8).0;
			}
			(q, s) = t.refine(&to.0[l], &q, *model, if l == 0 { 24 } else { 8 });
			if s == NONE {
				return None;
			}
			p = Pose { at: up(q.at, l), shape: q.shape };
		}
		let grown = (p.shape.determinant() / guess.shape.determinant()).abs();
		(s >= least && p.at.distance(guess.at) <= reach.max(self.half * 0.5) * 1.5 + 2.0 && to.0[0].holds(p.at) && (0.4..2.5).contains(&grown)).then_some((p, s))
	}
}
