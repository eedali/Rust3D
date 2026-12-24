//! Simple shapes for collision: a solid cut into nearly convex parts, and the smallest box, ball and capsule round points.
//! The parts are found on a grid (in the manner of Mamou's volumetric hierarchical decomposition, 2016): the part with
//! the most empty room in its hull is cut in two where that helps most, afterwards hulls are joined again as long as
//! little is lost. The hulls themselves go through points of the real surface.
use crate::hull::hull;
use crate::voxel::Grid;
use anyhow::Result;
use glam::{DVec2, DVec3, Mat3, Vec3};
use rayon::prelude::*;

#[derive(Clone, Debug)]
pub struct Options {
	/// hulls at most
	pub parts: usize,
	/// empty room a hull may have, as a share of the hull of everything
	pub error: f32,
	/// cells of the grid
	pub cells: usize,
	/// corners of a hull at most
	pub verts: usize,
}
impl Default for Options {
	fn default() -> Self {
		Options { parts: 16, error: 0.01, cells: 200_000, verts: 64 }
	}
}

/// Volume inside closed triangles.
pub fn volume(p: &[Vec3], t: &[[u32; 3]]) -> f64 {
	let Some(o) = t.first().map(|t| p[t[0] as usize].as_dvec3()) else { return 0.0 };
	t.iter().map(|t| { let [a, b, c] = t.map(|v| p[v as usize].as_dvec3() - o); a.dot(b.cross(c)) }).sum::<f64>() / 6.0
}
/// Corners of the hull and its volume.
fn shell(p: &[Vec3]) -> (Vec<Vec3>, f64) {
	let Some(t) = hull(p) else { return (p.to_vec(), 0.0) };
	let mut used: Vec<u32> = t.iter().flatten().copied().collect();
	used.sort_unstable();
	used.dedup();
	(used.iter().map(|&v| p[v as usize]).collect(), volume(p, &t).max(0.0))
}

const NONE: u32 = u32::MAX;
/// Ways to cut: across the axes and halfway between two of them.
const WAYS: [[i32; 3]; 9] = [[1, 0, 0], [0, 1, 0], [0, 0, 1], [1, 1, 0], [1, -1, 0], [0, 1, 1], [0, 1, -1], [1, 0, 1], [-1, 0, 1]];
struct Part {
	/// nodes of the grid
	nodes: Vec<u32>,
	/// points on the surface and the node each belongs to
	points: Vec<(Vec3, u32)>,
	hull: Vec<Vec3>,
	size: f64,
	full: f64,
}
/// The points farthest out in some directions.
fn ends(dirs: &[Vec3], p: impl Iterator<Item = Vec3>) -> Vec<Vec3> {
	let mut far = vec![(f32::MIN, Vec3::ZERO, 0u32); dirs.len()];
	for (i, q) in p.enumerate() {
		for (r, d) in far.iter_mut().zip(dirs) {
			let v = q.dot(*d);
			if v > r.0 {
				*r = (v, q, i as u32);
			}
		}
	}
	far.retain(|f| f.0 > f32::MIN);
	far.sort_unstable_by_key(|f| f.2);
	far.dedup_by_key(|f| f.2);
	far.into_iter().map(|f| f.1).collect()
}
fn empty(p: &Part) -> f64 {
	(p.size - p.full).max(0.0)
}
struct Cells {
	dims: [usize; 3],
	origin: Vec3,
	step: f32,
	/// what is solid round every node, in cells; nothing for those that only touch the surface
	weight: Vec<f32>,
	dirs: Vec<Vec3>,
}
impl Cells {
	fn at(&self, n: u32) -> [usize; 3] {
		let n = n as usize;
		[n % self.dims[0], n / self.dims[0] % self.dims[1], n / self.dims[0] / self.dims[1]]
	}
	fn layer(&self, n: u32, a: usize) -> i32 {
		let (c, w) = (self.at(n), WAYS[a]);
		c[0] as i32 * w[0] + c[1] as i32 * w[1] + c[2] as i32 * w[2]
	}
	fn place(&self, n: u32) -> Vec3 {
		self.origin + Vec3::from(self.at(n).map(|x| x as f32)) * self.step
	}
	/// The whole hull instead of the one through a few directions.
	fn finish(&self, p: &mut Part) {
		let mut l: Vec<Vec3> = Vec::new();
		if p.points.len() > 2000
			&& p.size > 0.0
			&& let Some(t) = hull(&p.hull)
		{
			// most points lie well inside
			let planes: Vec<(Vec3, f32)> = t.iter().map(|t| { let [a, b, c] = t.map(|v| p.hull[v as usize]); let n = (b - a).cross(c - a).normalize_or_zero(); (n, n.dot(a) - self.step * 1e-3) }).collect();
			l.extend(p.points.iter().map(|q| q.0).filter(|q| planes.iter().any(|(n, d)| n.dot(*q) > *d)));
			l.extend(&p.hull);
		} else {
			l.extend(p.points.iter().map(|q| q.0));
		}
		(p.hull, p.size) = shell(&l);
	}
	fn part(&self, nodes: Vec<u32>, points: Vec<(Vec3, u32)>) -> Part {
		let (hull, size) = shell(&ends(&self.dirs, points.iter().map(|p| p.0)));
		let full = nodes.iter().map(|&n| self.weight[n as usize] as f64).sum::<f64>() * (self.step as f64).powi(3);
		Part { nodes, points, hull, size, full }
	}
	/// Pieces that hang together, corners included.
	/// `label` is room for a number per node, all of them NONE.
	fn loose(&self, nodes: Vec<u32>, points: Vec<(Vec3, u32)>, label: &mut [u32]) -> Vec<Part> {
		const TODO: u32 = NONE - 1;
		nodes.iter().for_each(|&n| label[n as usize] = TODO);
		let mut k = 0;
		let mut stack = Vec::new();
		for &s in &nodes {
			if label[s as usize] != TODO {
				continue;
			}
			label[s as usize] = k;
			stack.push(s);
			while let Some(n) = stack.pop() {
				let c = self.at(n);
				let r = |a: usize| c[a].saturating_sub(1)..=(c[a] + 1).min(self.dims[a] - 1);
				for z in r(2) {
					for y in r(1) {
						for x in r(0) {
							let q = x + self.dims[0] * (y + self.dims[1] * z);
							if label[q] == TODO {
								label[q] = k;
								stack.push(q as u32);
							}
						}
					}
				}
			}
			k += 1;
		}
		if k == 1 {
			nodes.iter().for_each(|&n| label[n as usize] = NONE);
			return vec![self.part(nodes, points)];
		}
		let mut out: Vec<(Vec<u32>, Vec<(Vec3, u32)>)> = (0..k).map(|_| Default::default()).collect();
		for &n in &nodes {
			out[label[n as usize] as usize].0.push(n);
		}
		for p in points {
			out[label[p.1 as usize] as usize].1.push(p);
		}
		nodes.iter().for_each(|&n| label[n as usize] = NONE);
		out.into_par_iter().map(|(n, p)| self.part(n, p)).collect()
	}
	/// Taken apart where it helps most.
	fn halve(&self, p: &Part, each: f64) -> Option<Vec<Part>> {
		// half of the directions is enough to compare
		let k = self.dirs.len() / 2 + 3;
		let cell = (self.step as f64).powi(3);
		let mut cost: Vec<(f64, usize, i32, f64)> = (0..WAYS.len())
			.into_par_iter()
			.flat_map_iter(|a| {
				let (lo, hi) = p.nodes.iter().map(|&n| self.layer(n, a)).fold((i32::MAX, i32::MIN), |(a, b), x| (a.min(x), b.max(x)));
				let w = (hi - lo + 1) as usize;
				let mut count = vec![0.0; w];
				p.nodes.iter().for_each(|&n| count[(self.layer(n, a) - lo) as usize] += self.weight[n as usize] as f64 * cell);
				// farthest point of every layer in every direction, then of everything before and after it
				let mut far = vec![(f32::MIN, NONE); w * k];
				for (i, (q, n)) in p.points.iter().enumerate() {
					let row = &mut far[(self.layer(*n, a) - lo) as usize * k..][..k];
					for (r, d) in row.iter_mut().zip(&self.dirs) {
						let v = q.dot(*d);
						if v > r.0 {
							*r = (v, i as u32);
						}
					}
				}
				let mut back = far.clone();
				for i in 1..w {
					for j in 0..k {
						if far[(i - 1) * k + j].0 > far[i * k + j].0 {
							far[i * k + j] = far[(i - 1) * k + j];
						}
						let b = w - 1 - i;
						if back[(b + 1) * k + j].0 > back[b * k + j].0 {
							back[b * k + j] = back[(b + 1) * k + j];
						}
					}
				}
				let size = |l: &[(f32, u32)]| {
					let mut l: Vec<u32> = l.iter().map(|x| x.1).filter(|x| *x != NONE).collect();
					l.sort_unstable();
					l.dedup();
					shell(&l.iter().map(|&i| p.points[i as usize].0).collect::<Vec<_>>()).1
				};
				let total: f64 = count.iter().sum();
				let mut left = 0.0;
				let sums: Vec<f64> = count.iter().map(|c| { left += c; left }).collect();
				// small cuts are better than large ones, straight ones nicer than slanted ones
				let long = Vec3::from(WAYS[a].map(|x| x as f32)).length() as f64;
				let wide = |i: usize| count[i].min(count[i + 1]) / self.step as f64 * long * total.cbrt() * 0.07 + if a > 2 { 0.01 * total } else { 0.0 };
				let cost = |i: usize| {
					let (v1, v2) = (sums[i], total - sums[i]);
					let empty = (size(&far[i * k..][..k]) - v1).max(0.0) + (size(&back[(i + 1) * k..][..k]) - v2).max(0.0);
					(empty + 0.1 * (v1 - v2).abs() + wide(i), i)
				};
				let every = (w / 14).max(1);
				let l: Vec<(f64, usize)> = (0..w.saturating_sub(1)).into_par_iter().filter(|i| i % every == every / 2).map(cost).collect();
				// the best one and another away from it, both looked at more closely
				let best = |far: usize| l.iter().filter(|c| c.1.abs_diff(far) > w / 8).min_by(|a, b| a.0.total_cmp(&b.0)).copied();
				let first = best(usize::MAX);
				let both: Vec<(f64, usize)> = [first, first.and_then(|f| best(f.1))].into_iter().flatten().collect();
				let fine: Vec<(f64, usize, i32, f64)> = both
					.into_par_iter()
					.map(|mut b| {
						let mut s = every;
						while s > 1 {
							s = s.div_ceil(2);
							let near = [b.1.checked_sub(s), Some(b.1 + s).filter(|i| i + 1 < w)].map(|i| i.map(cost));
							b = near.into_iter().flatten().fold(b, |a, b| if b.0 < a.0 { b } else { a });
						}
						(b.0, a, b.1 as i32 + lo, wide(b.1))
					})
					.collect();
				fine
			})
			.collect();
		// all straight ones and the best of the others
		cost.sort_by(|a, b| (a.1 > 2).cmp(&(b.1 > 2)).then(a.0.total_cmp(&b.0)));
		cost.truncate(cost.iter().filter(|c| c.1 < 3).count() + 4);
		// what falls apart is worth more than two hulls can tell
		let made: Vec<(f64, Vec<Part>)> = cost
			.into_par_iter()
			.map(|(_, a, l, wide)| {
				let q = self.cut(p, a, l, &mut vec![NONE; self.weight.len()]);
				let most = q.iter().map(|q| q.full).fold(0.0, f64::max);
				(q.iter().map(|q| empty(q) + each).sum::<f64>() + 0.1 * most + wide, q)
			})
			.collect();
		let mut l = made.into_iter().min_by(|a, b| a.0.total_cmp(&b.0))?.1;
		l.par_iter_mut().for_each(|p| self.finish(p));
		Some(l)
	}
	fn cut(&self, p: &Part, a: usize, layer: i32, label: &mut [u32]) -> Vec<Part> {
		let long = Vec3::from(WAYS[a].map(|x| x as f32));
		let (way, thick) = (long.normalize(), self.step / long.length());
		// between the two layers, or on a face of the solid that runs along there
		let lo = self.origin.dot(way) + layer as f32 * thick;
		let hi = lo + thick;
		let mut at: Vec<f32> = p.points.iter().map(|q| q.0.dot(way)).filter(|x| *x >= lo && *x <= hi).collect();
		at.sort_unstable_by(f32::total_cmp);
		let mut best = (at.len() / 5 + 8, (lo + hi) * 0.5);
		let mut i = 0;
		for j in 0..at.len() {
			while at[j] - at[i] > self.step * 1e-3 {
				i += 1;
			}
			if j - i > best.0 {
				best = (j - i, at[i]);
			}
		}
		let plane = best.1;
		// the cut itself belongs to both halves
		p.nodes.iter().for_each(|&n| label[n as usize] = 0);
		let stride = [1, self.dims[0], self.dims[0] * self.dims[1]];
		let near = |n: usize| (0..3).flat_map(move |u| [n - stride[u], n + stride[u]]);
		let on = |q: usize| label[q] != NONE;
		let mut wall = Vec::new();
		for n in p.nodes.iter().copied().filter(|&n| self.layer(n, a) == layer) {
			let inner = near(n as usize).all(on);
			for m in near(n as usize).filter(|&m| on(m) && self.layer(m as u32, a) > layer) {
				// only the rim of the cut can be a corner of a hull
				if !inner || !near(m).all(on) {
					let q = (self.place(n) + self.place(m as u32)) * 0.5;
					let q = q + way * (plane - q.dot(way));
					wall.extend([(q, n), (q, m as u32)]);
				}
			}
		}
		p.nodes.iter().for_each(|&n| label[n as usize] = NONE);
		let first = |n: u32| self.layer(n, a) <= layer;
		let (n1, n2) = p.nodes.iter().copied().partition(|n| first(*n));
		let (mut p1, mut p2): (Vec<_>, Vec<_>) = p.points.iter().copied().chain(wall).partition(|p| first(p.1));
		p1.iter_mut().for_each(|p| p.0 -= way * (p.0.dot(way) - plane).max(0.0));
		p2.iter_mut().for_each(|p| p.0 += way * (plane - p.0.dot(way)).max(0.0));
		let mut out = self.loose(n1, p1, label);
		out.extend(self.loose(n2, p2, label));
		out
	}
}

/// Hulls of nearly convex parts, as the points of their corners.
pub fn split(p: &[Vec3], tris: &[[u32; 3]], o: &Options) -> Result<Vec<Vec<Vec3>>> {
	let mut seen: Vec<u32> = tris.iter().flatten().copied().collect();
	seen.par_sort_unstable();
	seen.dedup();
	let used: Vec<Vec3> = seen.iter().map(|&v| p[v as usize]).collect();
	let (all, whole) = shell(&used);
	if o.parts < 2 || whole <= 0.0 {
		return Ok(vec![fewer(&all, o.verts)]);
	}
	let (lo, hi) = used.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(*p), b.max(*p)));
	let big = (hi - lo).max_element();
	let e = (hi - lo).max(Vec3::splat(big * 0.01));
	let step = (e.x * e.y * e.z / o.cells.clamp(1000, 20_000_000) as f32).cbrt().clamp(big / 400.0, big / 12.0);
	let g = Grid::new(p, tris, step, 2)?;
	let [nx, ny, _] = g.dims;
	// the surface in points no farther apart than a cell
	let mut on = used;
	on.par_extend(tris.par_iter().flat_map_iter(|t| {
		let [a, b, c] = t.map(|v| p[v as usize]);
		let n = (a.distance(b).max(b.distance(c)).max(c.distance(a)) / step).ceil().clamp(1.0, 800.0) as usize;
		(0..if n > 1 { n + 1 } else { 0 }).flat_map(move |i| (0..=n - i).map(move |j| a + (b - a) * (i as f32 / n as f32) + (c - a) * (j as f32 / n as f32)))
	}));
	let owner = |q: Vec3| -> (u32, bool) {
		let f = (q - g.origin) / step;
		let c = f.floor();
		let mut best = (f32::MAX, NONE);
		for i in 0..8 {
			let d = c + Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32);
			let n = g.node(d.x as usize, d.y as usize, d.z as usize);
			if g.inside[n] != 0 && d.distance_squared(f) < best.0 {
				best = (d.distance_squared(f), n as u32);
			}
		}
		if best.1 != NONE {
			return (best.1, true);
		}
		// thin walls and sheets have no inside
		let d = f.round();
		(g.node(d.x as usize, d.y as usize, d.z as usize) as u32, false)
	};
	let points: Vec<(Vec3, u32, bool)> = on.par_iter().with_min_len(1024).map(|&q| { let o = owner(q); (q, o.0, o.1) }).collect();
	let mut thin: Vec<u32> = points.iter().filter(|p| !p.2).map(|p| p.1).collect();
	thin.par_sort_unstable();
	thin.dedup();
	let mut nodes: Vec<u32> = (0..(nx * ny * g.dims[2]) as u32).filter(|&n| g.inside[n as usize] != 0).collect();
	nodes.extend(thin);
	let mut dirs = vec![Vec3::X, Vec3::Y, Vec3::Z, -Vec3::X, -Vec3::Y, -Vec3::Z];
	let ball = |i: i32| {
		let z = 1.0 - (2 * i + 1) as f32 / 66.0;
		let (s, c) = (i as f32 * 2.399_963).sin_cos();
		Vec3::new(c, s, 0.0) * (1.0 - z * z).sqrt() + Vec3::Z * z
	};
	dirs.extend((0..33).map(|i| ball(2 * i)).chain((0..33).map(|i| ball(2 * i + 1))));
	// how far the solid reaches round a node along the three axes
	let stride = [1, nx, nx * ny];
	let mut weight: Vec<f32> = (0..g.inside.len())
		.into_par_iter()
		.with_min_len(4096)
		.map(|n| {
			if g.inside[n] == 0 {
				return 0.0;
			}
			let c = [n % nx, n / nx % ny, n / nx / ny];
			(0..3)
				.map(|a| {
					let mut d = c;
					d[a] -= 1;
					let before = if g.inside[n - stride[a]] != 0 { 0.5 } else { 1.0 - g.crossing(a, d).0 };
					before + if g.inside[n + stride[a]] != 0 { 0.5 } else { g.crossing(a, c).0 }
				})
				.product()
		})
		.collect();
	let (sum, real) = (weight.iter().map(|w| *w as f64).sum::<f64>() * (step as f64).powi(3), volume(p, tris));
	if (sum / real - 1.0).abs() < 0.1 {
		weight.iter_mut().for_each(|w| *w *= (real / sum) as f32);
	}
	let cells = Cells { dims: g.dims, origin: g.origin, step, weight, dirs };
	drop(g);
	let mut parts = cells.loose(nodes, points.into_iter().map(|p| (p.0, p.1)).collect(), &mut vec![NONE; nx * ny * cells.dims[2]]);
	parts.par_iter_mut().for_each(|p| cells.finish(p));
	let limit = o.error.max(1e-4) as f64 * whole;
	let most = o.parts * 2 + 8;
	let mut done: Vec<Part> = Vec::new();
	let mut straight: Option<Vec<(Vec<Vec3>, f64)>> = None;
	while parts.len() + done.len() < most {
		if parts.len() + done.len() <= o.parts {
			straight = Some(parts.iter().chain(&done).map(|p| (p.hull.clone(), p.size)).collect());
		}
		let Some(i) = (0..parts.len()).max_by(|&a, &b| empty(&parts[a]).total_cmp(&empty(&parts[b]))) else { break };
		// finer than what is asked for, so that joining has a choice
		if empty(&parts[i]) <= limit * 0.5 {
			break;
		}
		let p = parts.swap_remove(i);
		match cells.halve(&p, limit * 0.1) {
			Some(l) => parts.extend(l),
			None => done.push(p),
		}
	}
	parts.extend(done);
	parts.retain(|p| !p.hull.is_empty());
	let forced = parts.len() > o.parts;
	let mut l = join(parts.into_iter().map(|p| (p.hull, p.size, p.full)).collect(), o.parts, limit, &cells.dirs);
	// joining under pressure is greedy; stopping early is sometimes better
	let sum = |l: &[(Vec<Vec3>, f64)]| l.iter().map(|p| p.1).sum::<f64>();
	if let Some(s) = straight.filter(|s| forced && sum(s) < sum(&l) * 0.98) {
		l = s;
	}
	Ok(l.into_par_iter().map(|p| fewer(&p.0, o.verts)).collect())
}

/// Join hulls while that costs next to nothing, or there are too many of them.
fn join(l: Vec<(Vec<Vec3>, f64, f64)>, most: usize, limit: f64, dirs: &[Vec3]) -> Vec<(Vec<Vec3>, f64)> {
	struct Body {
		hull: Vec<Vec3>,
		size: f64,
		full: f64,
		/// enough of the corners to compare, and what they enclose
		few: Vec<Vec3>,
		rough: f64,
		mid: Vec3,
	}
	let body = |hull: Vec<Vec3>, size: f64, full: f64| {
		let few = ends(dirs, hull.iter().copied());
		let rough = shell(&few).1;
		let mid = few.iter().sum::<Vec3>() / few.len().max(1) as f32;
		Some(Body { hull, size, full, few, rough, mid })
	};
	let mut l: Vec<Option<Body>> = l.into_par_iter().map(|(h, s, f)| body(h, s, f)).collect();
	// what the hulls grow by, and the empty room afterwards
	let cost = |a: &Body, b: &Body| {
		let s = shell(&ends(dirs, a.few.iter().chain(&b.few).copied())).1;
		let grow = s - a.rough - b.rough;
		(grow, (grow + a.size + b.size - a.full - b.full).max(0.0))
	};
	let pairs = |l: &[Option<Body>], i: usize, below: bool| -> Vec<(usize, usize, (f64, f64))> {
		let a = l[i].as_ref().unwrap();
		let mut near: Vec<(f32, usize)> = l.iter().enumerate().filter(|x| x.0 < i || !below && x.0 != i).filter_map(|(j, b)| Some((b.as_ref()?.mid.distance_squared(a.mid), j))).collect();
		near.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
		near.truncate(16);
		near.into_par_iter().map(|(_, j)| (i, j, cost(a, l[j].as_ref().unwrap()))).collect()
	};
	let mut open: Vec<(usize, usize, (f64, f64))> = (0..l.len()).into_par_iter().flat_map_iter(|i| pairs(&l, i, true)).collect();
	let mut n = l.len();
	while n > 1 {
		let free = open.iter().filter(|x| x.2.1 <= limit).min_by(|a, b| a.2.0.total_cmp(&b.2.0));
		let Some(&(i, j, _)) = free.or_else(|| if n > most { open.iter().min_by(|a, b| a.2.0.total_cmp(&b.2.0)) } else { None }) else { break };
		let (a, b) = (l[i].take().unwrap(), l[j].take().unwrap());
		let (h, s) = shell(&[a.hull, b.hull].concat());
		l.push(body(h, s, a.full + b.full));
		n -= 1;
		open.retain(|x| ![x.0, x.1].iter().any(|k| *k == i || *k == j));
		open.extend(pairs(&l, l.len() - 1, false));
	}
	l.into_iter().flatten().map(|x| (x.hull, x.size)).collect()
}

/// The hull with few corners: those that stand out most stay.
pub fn fewer(p: &[Vec3], most: usize) -> Vec<Vec3> {
	let most = most.max(4);
	let (p, _) = shell(p);
	if p.len() <= most {
		return p;
	}
	let ends = |d: Vec3| (0..p.len()).max_by(|&a, &b| p[a].dot(d).total_cmp(&p[b].dot(d))).unwrap();
	let mut on: Vec<usize> = [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z].map(ends).to_vec();
	on.sort_unstable();
	on.dedup();
	on.truncate(most);
	loop {
		let q: Vec<Vec3> = on.iter().map(|&i| p[i]).collect();
		let Some(t) = hull(&q) else { return p.into_iter().take(most).collect() };
		if on.len() >= most {
			return q;
		}
		let planes: Vec<(Vec3, f32)> = t.iter().map(|t| { let [a, b, c] = t.map(|v| q[v as usize]); let n = (b - a).cross(c - a).normalize_or_zero(); (n, n.dot(a)) }).collect();
		let mut out: Vec<(f32, usize, usize)> = p.iter().enumerate().map(|(i, x)| planes.iter().enumerate().map(|(f, (n, d))| (n.dot(*x) - d, i, f)).fold((f32::MIN, i, 0), |a, b| if b.0 > a.0 { b } else { a })).collect();
		out.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
		let top = out[0].0;
		let was = on.len();
		// several at once when they stand over different faces
		let mut taken = Vec::new();
		for (d, i, f) in out {
			if on.len() >= most || d < top * 0.5 || d <= 0.0 {
				break;
			}
			if !on.contains(&i) && !taken.contains(&f) {
				on.push(i);
				taken.push(f);
			}
		}
		if on.len() == was {
			return q;
		}
	}
}

/// Axes, middle and half sides of a small box round the points: one side lies on a face of the hull, a second on one of
/// its edges.
pub fn small_box(p: &[Vec3]) -> (Mat3, Vec3, Vec3) {
	let few = fewer(p, 96);
	let extent = |m: &Mat3, p: &[Vec3]| p.iter().map(|q| m.transpose() * *q).fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(p), b.max(p)));
	let mut best = (Mat3::IDENTITY, { let (a, b) = extent(&Mat3::IDENTITY, p); let d = b - a; (d.x as f64 * d.y as f64 * d.z as f64, (d.x + d.y + d.z) as f64) });
	if let Some(t) = hull(&few) {
		let found: Vec<(Mat3, (f64, f64))> = t
			.par_iter()
			.map(|t| {
				let [a, b, c] = t.map(|v| few[v as usize]);
				let n = (b - a).cross(c - a).normalize_or_zero();
				let mut best = (Mat3::IDENTITY, (f64::MAX, f64::MAX));
				// a side of the best rectangle lies on an edge of the outline seen from here
				let (x, y) = n.any_orthonormal_pair();
				let flat: Vec<DVec2> = few.iter().map(|p| DVec2::new(p.dot(x) as f64, p.dot(y) as f64)).collect();
				let rim = outline(&flat);
				for i in 0..rim.len() {
					let d = (flat[rim[(i + 1) % rim.len()]] - flat[rim[i]]).normalize_or_zero();
					let u = (x * d.x as f32 + y * d.y as f32).normalize_or_zero();
					if u == Vec3::ZERO || n == Vec3::ZERO {
						continue;
					}
					let m = Mat3::from_cols(u, n.cross(u), n);
					let (a, b) = extent(&m, &few);
					let d = (b - a).as_dvec3();
					let s = (d.x * d.y * d.z, d.x + d.y + d.z);
					if s < best.1 {
						best = (m, s);
					}
				}
				best
			})
			.collect();
		for f in found {
			// straight along the axes unless turning is worth it
			if f.1.0 < best.1.0 * 0.999 || f.1.0 <= best.1.0 && f.1.1 < best.1.1 * 0.999 {
				best = f;
			}
		}
	}
	let (a, b) = extent(&best.0, p);
	(best.0, best.0 * ((a + b) * 0.5), (b - a) * 0.5)
}
/// Corners of the hull in the plane, counterclockwise (Andrew 1979).
fn outline(p: &[DVec2]) -> Vec<usize> {
	let mut l: Vec<usize> = (0..p.len()).collect();
	l.sort_unstable_by(|&a, &b| p[a].x.total_cmp(&p[b].x).then(p[a].y.total_cmp(&p[b].y)));
	let mut h: Vec<usize> = Vec::new();
	for pass in 0..2 {
		let base = h.len();
		for &i in &l {
			while h.len() >= base + 2 && (p[h[h.len() - 1]] - p[h[h.len() - 2]]).perp_dot(p[i] - p[h[h.len() - 2]]) <= 0.0 {
				h.pop();
			}
			h.push(i);
		}
		h.pop();
		if pass == 0 {
			l.reverse();
		}
	}
	h
}

/// Middle and radius of the smallest ball (Bădoiu & Clarkson 2003): the middle creeps towards the farthest point.
pub fn small_ball(p: &[Vec3]) -> (Vec3, f32) {
	let (p, _) = shell(p);
	if p.is_empty() {
		return (Vec3::ZERO, 0.0);
	}
	let far = |c: DVec3| p.iter().map(|q| (q.as_dvec3().distance_squared(c), q.as_dvec3())).fold((-1.0, DVec3::ZERO), |a, b| if b.0 > a.0 { b } else { a });
	let mut c = p.iter().map(|p| p.as_dvec3()).sum::<DVec3>() / p.len() as f64;
	let mut best = (far(c).0, c);
	for i in 1..=2000 {
		c += (far(c).1 - c) / (i + 1) as f64;
		let r = far(c).0;
		if r < best.0 {
			best = (r, c);
		}
	}
	(best.1.as_vec3(), best.0.sqrt() as f32)
}
/// Ends of the core and radius of a small capsule.
pub fn small_capsule(p: &[Vec3]) -> (Vec3, Vec3, f32) {
	let (m, _, _) = small_box(p);
	let (p, _) = shell(p);
	let try_axis = |a: usize| {
		let (ax, u, v) = (m.col(a), m.col((a + 1) % 3), m.col((a + 2) % 3));
		let (c, r) = small_ball(&p.iter().map(|q| Vec3::new(q.dot(u), q.dot(v), 0.0)).collect::<Vec<_>>());
		// the round ends reach over points near the axis
		let (mut lo, mut hi) = (f32::MAX, f32::MIN);
		for q in &p {
			let d2 = (q.dot(u) - c.x).powi(2) + (q.dot(v) - c.y).powi(2);
			let h = (r * r - d2).max(0.0).sqrt();
			(lo, hi) = (lo.min(q.dot(ax) + h), hi.max(q.dot(ax) - h));
		}
		if lo > hi {
			(lo, hi) = ((lo + hi) * 0.5, (lo + hi) * 0.5);
		}
		let at = |t: f32| u * c.x + v * c.y + ax * t;
		let size = (hi - lo) * r * r + 4.0 / 3.0 * r * r * r;
		(size, (at(lo), at(hi), r * (1.0 + 1e-6)))
	};
	(0..3).map(try_axis).min_by(|a, b| a.0.total_cmp(&b.0)).unwrap().1
}

/// Points of a flat set, moved apart so that they enclose something.
pub fn thicken(p: Vec<Vec3>, by: f32) -> Vec<Vec3> {
	let Some(t) = hull(&p) else { return p };
	let big = p.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(*p), b.max(*p)));
	let big = (big.1 - big.0).max_element();
	let n = t.iter().map(|t| { let [a, b, c] = t.map(|v| p[v as usize]); (b - a).cross(c - a) }).fold(Vec3::ZERO, |a, b| if b.length_squared() > a.length_squared() { b } else { a }).normalize_or_zero();
	let (lo, hi) = p.iter().map(|q| q.dot(n)).fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(x), b.max(x)));
	if hi - lo >= by.min(big * 1e-4) || by <= 0.0 {
		return p;
	}
	p.iter().flat_map(|q| [*q + n * (by * 0.5), *q - n * (by * 0.5)]).collect()
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{mods, prim, testing::*, voxel};
	use r3d_core::Mesh;
	fn cut(m: &Mesh, o: &Options) -> Vec<Vec<Vec3>> {
		split(&m.positions, &voxel::vert_tris(m).0, o).unwrap()
	}
	fn sum(l: &[Vec<Vec3>]) -> f64 {
		l.iter().map(|p| shell(p).1).sum()
	}
	fn covered(m: &Mesh, l: &[Vec<Vec3>], by: f32) {
		let t: Vec<_> = l.iter().filter_map(|p| Some((p, hull(p)?))).collect();
		for q in m.positions.iter() {
			let out = t.iter().map(|(p, t)| t.iter().map(|t| { let [a, b, c] = t.map(|v| p[v as usize]); (b - a).cross(c - a).normalize_or_zero().dot(*q - a) }).fold(f32::MIN, f32::max)).fold(f32::MAX, f32::min);
			assert!(out < by, "{q} sticks out by {out}");
		}
	}
	fn unite(a: &Mesh, b: Mesh) -> Mesh {
		mods::boolean::boolean(a, &[b], mods::boolean::Op::Union, &mods::boolean::Options::default()).unwrap()
	}
	fn block(lo: [f32; 3], hi: [f32; 3]) -> Mesh {
		let (lo, hi) = (Vec3::from(lo), Vec3::from(hi));
		let mut m = prim::cube(1.0);
		m.positions.make_mut().iter_mut().for_each(|p| *p = (*p + 0.5) * (hi - lo) + lo);
		m
	}
	#[test]
	fn convex_things_stay_whole() {
		for (m, v) in [(prim::cube(2.0), 8.0), (prim::uv_sphere(1.0, 32, 16), 4.1), (prim::cone(1.0, 1.0, 2.0, 24, true), 6.2)] {
			let l = cut(&m, &Options { verts: 255, ..Default::default() });
			assert_eq!(l.len(), 1);
			assert!((sum(&l) / v - 1.0).abs() < 0.06, "{}", sum(&l));
		}
		// far fewer corners, still nearly the same body
		let l = cut(&prim::uv_sphere(1.0, 64, 32), &Options { verts: 32, ..Default::default() });
		assert!(l[0].len() == 32 && sum(&l) > 3.2, "{} {}", l[0].len(), sum(&l));
	}
	#[test]
	fn corners_are_taken_apart() {
		let m = unite(&block([0.0; 3], [3.0, 1.0, 1.0]), block([0.0; 3], [1.0, 1.0, 4.0]));
		let l = cut(&m, &Options::default());
		assert_eq!(l.len(), 2);
		assert!((sum(&l) - 6.0).abs() < 0.1, "{}", sum(&l));
		covered(&m, &l, 0.03);
		// a table: a top and four legs
		let mut m = block([0.0, 0.0, 2.0], [4.0, 3.0, 2.3]);
		for (x, y) in [(0.0, 0.0), (3.7, 0.0), (0.0, 2.7), (3.7, 2.7)] {
			m = unite(&m, block([x, y, 0.0], [x + 0.3, y + 0.3, 2.1]));
		}
		let l = cut(&m, &Options { error: 0.002, ..Default::default() });
		assert_eq!(l.len(), 5, "{}", sum(&l));
		assert!((sum(&l) - 4.32).abs() < 0.15, "{}", sum(&l));
		covered(&m, &l, 0.05);
		// three loose balls
		let mut p = Vec::new();
		let mut t = Vec::new();
		let ball = prim::uv_sphere(1.0, 16, 8);
		for i in 0..3 {
			let base = p.len() as u32;
			p.extend(ball.positions.iter().map(|q| *q + Vec3::X * 3.0 * i as f32));
			t.extend(voxel::vert_tris(&ball).0.iter().map(|t| t.map(|v| v + base)));
		}
		assert_eq!(split(&p, &t, &Options::default()).unwrap().len(), 3);
		assert_eq!(split(&p, &t, &Options { parts: 2, ..Default::default() }).unwrap().len(), 2);
	}
	#[test]
	fn rings_bowls_and_sheets() {
		let m = prim::torus(1.0, 0.25, 48, 16);
		let mut last = f64::MAX;
		for parts in [4, 8, 16] {
			let l = cut(&m, &Options { parts, ..Default::default() });
			assert!(l.len() <= parts);
			assert!(sum(&l) < last, "{parts}: {} {last}", sum(&l));
			last = sum(&l);
			covered(&m, &l, 0.06);
		}
		assert!(last < 1.234 * 1.25, "{last}");
		for m in zoo() {
			let l = cut(&m, &Options { cells: 20_000, ..Default::default() });
			assert!(l.len() <= 16 && l.iter().all(|p| p.len() <= 64));
			if m.faces() > 0 && l.iter().any(|p| shell(p).1 > 0.0) {
				let used: Mesh = crate::flat::part(&m, &(0..m.faces() as u32).collect::<Vec<_>>(), &[], &[]);
				let (a, b) = used.bounds().unwrap();
				covered(&used, &l, (b - a).max_element() * 0.09);
			}
		}
		assert_eq!(cut(&prim::grid(2.0, 4, 4), &Options::default()).len(), 1);
		let t = thicken(cut(&prim::grid(2.0, 4, 4), &Options::default()).remove(0), 0.1);
		assert!((shell(&t).1 - 0.4).abs() < 1e-4);
	}
	#[test]
	fn small_bounds() {
		let mut r = Rng(3);
		for _ in 0..20 {
			let turn = glam::Quat::from_euler(glam::EulerRot::XYZ, r.f() * 6.0, r.f() * 6.0, r.f() * 6.0);
			let (h, at) = (Vec3::new(1.0, 2.0, 3.0), r.v3() * 5.0);
			let p: Vec<Vec3> = (0..500).map(|i| at + turn * (if i < 8 { Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32) * 2.0 - 1.0 } else { r.v3() } * h)).collect();
			let (m, c, half) = small_box(&p);
			assert!((half.x * half.y * half.z - 6.0).abs() < 0.01 && c.distance(at) < 1e-3, "{half}");
			assert!((m.determinant() - 1.0).abs() < 1e-3);
			let (c, rad) = small_ball(&p);
			assert!((rad - h.length()).abs() < 0.02 && p.iter().all(|q| q.distance(c) <= rad * 1.00001), "{rad}");
			let rod: Vec<Vec3> = (0..3000).map(|_| at + turn * (r.v3().normalize_or_zero() * 0.5 + Vec3::Z * if r.f() < 0.5 { 2.0 } else { -2.0 })).collect();
			let (a, b, rad) = small_capsule(&rod);
			assert!((rad - 0.5).abs() < 0.03 && (a.distance(b) - 4.0).abs() < 0.1, "{rad} {}", a.distance(b));
		}
	}
}
