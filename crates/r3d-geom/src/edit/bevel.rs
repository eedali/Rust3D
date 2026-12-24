//! Bevel of edges and vertices. Every touched vertex is planned on its own: walking round it, faces between two bevelled
//! edges share one new point; the points and the rounded profiles between them outline a patch that closes the corner.
use super::extrude::mitre;
use super::{edit, in_edit_mode, select, some};
use crate::topo::{NIL, Src, Topo};
use anyhow::{Result, bail};
use glam::{Vec2, Vec3};
use parking_lot::Mutex;
use r3d_core::{AttrData, Domain, Drag, ReflectEnum, Registry, attr};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::json;
use std::sync::{Arc, LazyLock};

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Width {
	/// Distance from the edge to the new edges, on the faces
	#[default]
	Offset,
	/// Width of the bevel itself
	Width,
	/// Distance from the old edge to the bevel
	Depth,
	/// Share of the neighbouring edges in percent
	Percent,
	/// Distance along the neighbouring edges
	Absolute,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Affect {
	#[default]
	Edges,
	Vertices,
}
params! {
	pub struct Bevel {
		/// Size of the bevel; see offset_type
		offset: f32 = 0.0,
		/// offset, width, depth, percent (0 to 100) or absolute
		offset_type: Width,
		/// Number of rows; more than one makes it round
		segments: u32 = 1,
		/// Shape of a round bevel: 0.5 = arc, 0.25 = flat, 1 = the old corner, 0 = hollow
		profile: f32 = 0.5,
		/// An own outline instead: points from [0, 0] (where the bevel begins) to [1, 1] (where it ends); [0, 1] is the old corner
		custom_profile: Vec<[f32; 2]>,
		/// edges or vertices
		affect: Affect,
		/// Stop before new edges cross each other
		clamp_overlap: bool = true,
		/// Material slot for the new faces, -1 = that of their neighbours
		#[schemars(range(max = 999))]
		material: i32 = -1,
		/// Mark the outlines as seams
		mark_seam: bool,
		/// Mark the outlines as sharp
		mark_sharp: bool,
		/// Keep the shading of the large faces flat and let only the bevel be smooth
		harden_normals: bool,
	}
}

/// Edges and corners round a vertex, counter-clockwise seen from outside. `corners[i]` lies between edge i and the next.
struct Ring {
	edges: Vec<u32>,
	corners: Vec<u32>,
	closed: bool,
}
fn ring(t: &Topo, v: u32) -> Option<Ring> {
	let n: Vec<u32> = t.edges_of(v).filter(|&e| t.sides(e) > 0).collect();
	if n.iter().any(|&e| t.sides(e) > 2 || t.pair(e).is_some_and(|(a, b)| t.cv[a as usize] == t.cv[b as usize])) {
		return None;
	}
	// outgoing corner on every edge; a border edge without one ends the walk
	let out = |e: u32| t.corners_of(e).find(|&c| t.cv[c as usize] == v);
	let start = n.iter().copied().find(|&e| t.sides(e) == 1 && out(e).is_some()).or(n.first().copied())?;
	let mut r = Ring { edges: vec![start], corners: Vec::new(), closed: false };
	let mut e = start;
	while let Some(c) = out(e) {
		r.corners.push(c);
		e = t.ce[t.prev(c) as usize];
		if e == start {
			r.closed = true;
			break;
		}
		if r.edges.len() > n.len() {
			return None;
		}
		r.edges.push(e);
	}
	(r.edges.len() == n.len()).then_some(r)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Item {
	Bp(usize),
	Old,
	/// inner points of a side, in its direction or against it
	Arc(usize, bool),
}
struct Side {
	/// place in the ring of the bevelled edge, or of the corner for a bevelled vertex
	at: usize,
	from: usize,
	to: usize,
	/// where the profile points when it is square
	control: Vec3,
	/// away from the patch
	out: Vec3,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fill {
	None,
	Patch,
	/// one polygon from the points, with the old vertex when it stays
	Poly,
}
struct Plan {
	v: u32,
	ring: Ring,
	/// displacements at full width
	bp: Vec<Vec3>,
	/// what the corner of every face becomes, in the order of the face
	items: Vec<Vec<Item>>,
	sides: Vec<Side>,
	fill: Fill,
	keep: bool,
	/// both bevelled edges use the first side
	shared: bool,
}

fn away(t: &Topo, e: u32, v: u32) -> Vec3 {
	(t.co[t.other(e, v) as usize] - t.co[v as usize]).normalize_or_zero()
}

fn plan_edges(t: &Topo, v: u32, width: &FxHashMap<u32, f32>, absolute: bool) -> Option<Plan> {
	let ring = ring(t, v)?;
	let n = ring.edges.len();
	let dir: Vec<Vec3> = ring.edges.iter().map(|&e| away(t, e, v)).collect();
	let w: Vec<Option<f32>> = ring.edges.iter().map(|e| width.get(e).copied()).collect();
	let bev: Vec<usize> = (0..n).filter(|&i| w[i].is_some()).collect();
	let k = bev.len();
	let nor = |c: usize| t.face_normal(t.cf[ring.corners[c] as usize]);
	let mut items = vec![vec![Item::Old]; ring.corners.len()];
	let mut bp = Vec::new();
	let mut keep = false;
	// a point on edge `u` that lies `o` away from the line of a bevelled edge
	let slide = |b: usize, u: usize| -> Option<Vec3> {
		let sin = dir[b].cross(dir[u]).length();
		if absolute {
			return Some(dir[u] * w[b].unwrap());
		}
		(sin > 0.35 || (dir[b].dot(dir[u]) > 0.0 && sin > 0.02)).then(|| dir[u] * (w[b].unwrap() / sin))
	};
	let mut sides: Vec<Side> = Vec::new();
	let ends = |bp: &mut Vec<Vec3>, b: usize, u: usize, corner: usize, after: bool| -> (usize, bool) {
		let on = slide(b, u);
		let d = on.unwrap_or_else(|| {
			// the neighbour runs on straight: step to the side instead
			let n = nor(corner).cross(dir[b]);
			(if after { n } else { -n }) * w[b].unwrap()
		});
		bp.push(d);
		(bp.len() - 1, on.is_some())
	};
	let between = |bp: &mut Vec<Vec3>, i: usize, j: usize| -> usize {
		// one point for everything between two bevelled edges
		let m = (j + n - i) % n;
		let m = if m == 0 { n } else { m };
		let d = if m == 1 {
			mitre(nor(i), -dir[j], dir[i], w[j].unwrap(), w[i].unwrap(), true)
		} else {
			let u = (i + m / 2) % n;
			match (slide(i, u), slide(j, u)) {
				(Some(a), Some(b)) => (a + b) * 0.5,
				(Some(a), None) | (None, Some(a)) => a,
				_ => dir[u] * w[i].unwrap(),
			}
		};
		bp.push(d);
		bp.len() - 1
	};
	let side = |at: usize, from: usize, to: usize| Side { at, from, to, control: Vec3::ZERO, out: dir[at] };
	if ring.closed && k == 1 {
		// turn the ring so that the bevelled edge comes first
		let b = bev[0];
		let m = n - 1;
		let (a, a_on) = if m == 1 { ends(&mut bp, b, b, b, true) } else { ends(&mut bp, b, (b + 1) % n, b, true) };
		let last = (b + m) % n;
		let (z, z_on) = if m == 1 { ends(&mut bp, b, b, last, false) } else { ends(&mut bp, b, last, last, false) };
		let (a_on, z_on) = (a_on && m > 1, z_on && m > 1);
		sides.push(side(b, z, a));
		if a_on && z_on && m == 2 {
			items[b] = vec![Item::Bp(a)];
			items[last] = vec![Item::Bp(z)];
			items[(b + 1) % n] = vec![Item::Bp(z), Item::Arc(0, false), Item::Bp(a)];
		} else {
			keep = true;
			items[b] = if a_on { vec![Item::Bp(a)] } else { vec![Item::Old, Item::Bp(a)] };
			items[last] = if z_on { vec![Item::Bp(z)] } else { vec![Item::Bp(z), Item::Old] };
			if a_on {
				items[(b + 1) % n].push(Item::Bp(a));
			}
			if z_on {
				items[(b + m - 1) % n].insert(0, Item::Bp(z));
			}
		}
	} else if ring.closed {
		let s: Vec<usize> = (0..k).map(|x| between(&mut bp, bev[x], bev[(x + 1) % k])).collect();
		for x in 0..k {
			let mut c = bev[x];
			while c != bev[(x + 1) % k] {
				items[c] = vec![Item::Bp(s[x])];
				c = (c + 1) % n;
			}
			sides.push(side(bev[x], s[(x + k - 1) % k], s[x]));
		}
	} else {
		let (first, last) = (bev[0], bev[k - 1]);
		let (z, z_on) = ends(&mut bp, first, first - 1, first - 1, false);
		items[first - 1] = if z_on { vec![Item::Bp(z)] } else { vec![Item::Bp(z), Item::Old] };
		keep |= !z_on || first > 1;
		if z_on && first > 1 {
			items[first - 2].insert(0, Item::Bp(z));
		}
		let mut s = vec![z];
		for x in 0..k - 1 {
			let b = between(&mut bp, bev[x], bev[x + 1]);
			(bev[x]..bev[x + 1]).for_each(|c| items[c] = vec![Item::Bp(b)]);
			s.push(b);
		}
		let (a, a_on) = ends(&mut bp, last, last + 1, last, true);
		items[last] = if a_on { vec![Item::Bp(a)] } else { vec![Item::Old, Item::Bp(a)] };
		keep |= !a_on || last + 2 < n;
		if a_on && last + 2 < n {
			items[last + 1].push(Item::Bp(a));
		}
		s.push(a);
		(0..k).for_each(|x| sides.push(side(bev[x], s[x], s[x + 1])));
	}
	let shared = ring.closed && k == 2;
	for s in &mut sides {
		if !shared {
			let m = (bp[s.from] + bp[s.to]) * 0.5;
			s.control = dir[s.at] * m.dot(dir[s.at]);
		}
	}
	let fill = if ring.closed && !keep { if k > 2 { Fill::Patch } else { Fill::None } } else if keep || k > 1 { Fill::Poly } else { Fill::None };
	Some(Plan { v, ring, bp, items, sides, fill, keep, shared })
}

fn plan_vert(t: &Topo, v: u32, w: f32, kind: Width) -> Option<Plan> {
	let ring = ring(t, v)?;
	let n = ring.edges.len();
	if n < 2 {
		return None;
	}
	let len = |e: u32| t.co[t.other(e, v) as usize].distance(t.co[v as usize]);
	let dir: Vec<Vec3> = ring.edges.iter().map(|&e| away(t, e, v)).collect();
	let mean = dir.iter().sum::<Vec3>() / n as f32;
	let nor = t.vert_normal(v);
	let depth = dir.iter().map(|d| -d.dot(nor)).sum::<f32>() / n as f32;
	let bp: Vec<Vec3> = (0..n)
		.map(|i| {
			dir[i]
				* match kind {
					Width::Percent => w * 0.01 * len(ring.edges[i]),
					Width::Depth => w / depth.abs().max(0.05),
					Width::Width => w / (dir[i] - mean).length().max(0.05) * 0.5,
					_ => w,
				}
		})
		.collect();
	let mut items = Vec::new();
	let mut sides = Vec::new();
	for c in 0..ring.corners.len() {
		let j = (c + 1) % n;
		items.push(vec![Item::Bp(j), Item::Arc(c, true), Item::Bp(c)]);
		let chord = bp[j] - bp[c];
		let m = bp[j] + bp[c];
		let out = (m - chord * (m.dot(chord) / chord.length_squared().max(1e-20))).normalize_or_zero();
		sides.push(Side { at: c, from: c, to: j, control: Vec3::ZERO, out });
	}
	let fill = if !ring.closed { if n > 2 { Fill::Poly } else { Fill::None } } else if n > 2 { Fill::Patch } else { Fill::Poly };
	Some(Plan { v, ring, bp, items, sides, fill, keep: false, shared: false })
}

/// Points of an own outline in steps of equal length; its corners are kept while there are enough points.
fn custom_points(n: usize, l: &[[f32; 2]]) -> Vec<[f32; 2]> {
	let mut l: Vec<Vec2> = l.iter().map(|p| Vec2::from(*p)).collect();
	if l[0] != Vec2::ZERO {
		l.insert(0, Vec2::ZERO);
	}
	if *l.last().unwrap() != Vec2::ONE {
		l.push(Vec2::ONE);
	}
	let mut len = vec![0.0f32];
	l.windows(2).for_each(|w| len.push(len.last().unwrap() + w[0].distance(w[1])));
	let all = *len.last().unwrap();
	let mut out: Vec<Vec2> = (0..=n)
		.map(|i| {
			let want = all * i as f32 / n as f32;
			let k = len.partition_point(|x| *x < want).clamp(1, l.len() - 1);
			l[k - 1].lerp(l[k], ((want - len[k - 1]) / (len[k] - len[k - 1]).max(1e-20)).clamp(0.0, 1.0))
		})
		.collect();
	if n + 1 >= l.len() {
		let mut last = 0;
		for k in 1..l.len() - 1 {
			let i = ((len[k] / all * n as f32).round() as usize).clamp(last + 1, n - (l.len() - 1 - k));
			out[i] = l[k];
			last = i;
		}
	}
	out.into_iter().map(|p| [1.0 - p.x, p.y]).collect()
}
fn outline(n: usize, p: &Bevel) -> Vec<[f32; 2]> {
	if p.custom_profile.len() < 2 || n < 2 { profile_points(n, p.profile) } else { custom_points(n, &p.custom_profile) }
}
/// Points of the profile: shares of the two legs of the corner. `profile` is the square of the middle point's distance.
fn profile_points(n: usize, profile: f32) -> Vec<[f32; 2]> {
	let p = profile as f64;
	if n < 2 {
		return vec![[1.0, 0.0], [0.0, 1.0]];
	}
	if (p - 0.5).abs() < 1e-6 {
		return (0..=n).map(|i| (std::f64::consts::FRAC_PI_2 * i as f64 / n as f64).sin_cos()).map(|(s, c)| [c as f32, s as f32]).collect();
	}
	if p >= 0.999 || p <= 0.001 {
		// along the legs, bending in the middle
		return (0..=n)
			.map(|i| {
				let t = 2.0 * i as f32 / n as f32;
				let q = if t <= 1.0 { [1.0, t] } else { [2.0 - t, 1.0] };
				if p > 0.5 { q } else { [1.0 - q[1], 1.0 - q[0]] }
			})
			.collect();
	}
	// x^r + y^r = 1 with x = y = sqrt(p) in the middle, walked in steps of equal length
	let r = -std::f64::consts::LN_2 / p.sqrt().ln();
	let at = |a: f64| {
		let (s, c) = a.sin_cos();
		let l = (c.abs().powf(r) + s.abs().powf(r)).powf(-1.0 / r);
		[c * l, s * l]
	};
	const M: usize = 2048;
	let pts: Vec<[f64; 2]> = (0..=M).map(|i| at(std::f64::consts::FRAC_PI_2 * i as f64 / M as f64)).collect();
	let mut len = vec![0.0];
	for w in pts.windows(2) {
		len.push(len.last().unwrap() + (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]));
	}
	(0..=n)
		.map(|i| {
			let want = len[M] * i as f64 / n as f64;
			let k = len.partition_point(|l| *l < want).clamp(1, M);
			let t = ((want - len[k - 1]) / (len[k] - len[k - 1]).max(1e-30)).clamp(0.0, 1.0);
			[(pts[k - 1][0] + (pts[k][0] - pts[k - 1][0]) * t) as f32, (pts[k - 1][1] + (pts[k][1] - pts[k - 1][1]) * t) as f32]
		})
		.collect()
}

/// Quads that close a hole with `k` sides of `n` pieces each. Points are grouped by the corner of the hole they are
/// nearest to: (corner, steps along the side that starts there, steps back along the side that ends there).
struct Patch {
	points: Vec<(u32, u32, u32)>,
	/// index of point `c` of side `s` is `rim[s * n + c]`
	rim: Vec<u32>,
	faces: Vec<Vec<u32>>,
	inner: Vec<u32>,
	/// inner points from the rim points and the points one step outside of them: `inner.len()` rows of `2 k n`
	weights: Vec<f32>,
}
fn patch(k: usize, n: usize) -> Arc<Patch> {
	static CACHE: LazyLock<Mutex<FxHashMap<(usize, usize), Arc<Patch>>>> = LazyLock::new(Default::default);
	if let Some(p) = CACHE.lock().get(&(k, n)) {
		return p.clone();
	}
	let p = Arc::new(make_patch(k, n));
	CACHE.lock().insert((k, n), p.clone());
	p
}
fn make_patch(k: usize, n: usize) -> Patch {
	let (h, even) = (n / 2, n.is_multiple_of(2));
	let mut id: FxHashMap<(u32, u32, u32), u32> = Default::default();
	let mut points = Vec::new();
	let mut node = |s: usize, a: usize, b: usize| {
		let (s, a, b) = if even && a == h && b == h {
			(0, h, h)
		} else if even && a == h {
			((s + 1) % k, b, h)
		} else {
			(s % k, a, b)
		};
		let key = (s as u32, a as u32, b as u32);
		*id.entry(key).or_insert_with(|| {
			points.push(key);
			points.len() as u32 - 1
		})
	};
	let mut rim = Vec::with_capacity(k * n);
	for s in 0..k {
		for c in 0..n {
			rim.push(if c <= h { node(s, c, 0) } else { node(s + 1, 0, n - c) });
		}
	}
	let mut faces: Vec<Vec<u32>> = Vec::new();
	for s in 0..k {
		for a in 0..h {
			for b in 0..h {
				faces.push(vec![node(s, a, b), node(s, a + 1, b), node(s, a + 1, b + 1), node(s, a, b + 1)]);
			}
		}
		if !even {
			for b in 0..h {
				faces.push(vec![node(s, h, b), node(s + 1, b, h), node(s + 1, b + 1, h), node(s, h, b + 1)]);
			}
		}
	}
	if !even {
		faces.push((0..k).map(|s| node(s, h, h)).collect());
	}
	let on_rim: FxHashSet<u32> = rim.iter().copied().collect();
	let inner: Vec<u32> = (0..points.len() as u32).filter(|i| !on_rim.contains(i)).collect();
	let mut p = Patch { points, rim, faces, inner, weights: Vec::new() };
	if n <= 40 {
		p.weights = smooth_weights(&p, k * n);
	}
	p
}
/// The smoothest surface that leaves the rim in the direction of its outside neighbours: least squares of the Laplacian
/// at all points, solved once per kind of patch.
fn smooth_weights(p: &Patch, m: usize) -> Vec<f32> {
	let total = p.points.len();
	let mut near: Vec<FxHashSet<u32>> = vec![Default::default(); total];
	for f in &p.faces {
		for i in 0..f.len() {
			let (a, b) = (f[i], f[(i + 1) % f.len()]);
			near[a as usize].insert(b);
			near[b as usize].insert(a);
		}
	}
	// columns: inner points, then rim points, then the points outside of them
	let q = p.inner.len();
	let mut col = vec![0; total];
	p.inner.iter().enumerate().for_each(|(i, &x)| col[x as usize] = i);
	p.rim.iter().enumerate().for_each(|(i, &x)| col[x as usize] = q + i);
	let n = m / p.points.iter().map(|x| x.0).max().map_or(1, |x| x as usize + 1).max(1);
	let mut rows: Vec<Vec<(usize, f64)>> = Vec::new();
	for i in 0..total {
		let c = col[i];
		let corner = c >= q && (c - q).is_multiple_of(n);
		if corner {
			continue;
		}
		let mut r: Vec<(usize, f64)> = near[i].iter().map(|&j| (col[j as usize], 1.0)).collect();
		if c >= q {
			r.push((c + m, 1.0));
		}
		let k = r.len() as f64;
		r.iter_mut().for_each(|x| x.1 /= k);
		r.push((c, -1.0));
		rows.push(r);
	}
	let mut a = vec![0.0f64; q * q];
	let mut b = vec![0.0f64; q * 2 * m];
	for r in &rows {
		for &(i, x) in r.iter().filter(|x| x.0 < q) {
			for &(j, y) in r {
				if j < q { a[i * q + j] += x * y } else { b[i * 2 * m + j - q] -= x * y }
			}
		}
	}
	// Cholesky
	for i in 0..q {
		for j in 0..=i {
			let s: f64 = (0..j).map(|k| a[i * q + k] * a[j * q + k]).sum();
			a[i * q + j] = if i == j { (a[i * q + i] - s).max(1e-12).sqrt() } else { (a[i * q + j] - s) / a[j * q + j] };
		}
	}
	for c in 0..2 * m {
		for i in 0..q {
			let s: f64 = (0..i).map(|k| a[i * q + k] * b[k * 2 * m + c]).sum();
			b[i * 2 * m + c] = (b[i * 2 * m + c] - s) / a[i * q + i];
		}
		for i in (0..q).rev() {
			let s: f64 = (i + 1..q).map(|k| a[k * q + i] * b[k * 2 * m + c]).sum();
			b[i * 2 * m + c] = (b[i * 2 * m + c] - s) / a[i * q + i];
		}
	}
	b.into_iter().map(|x| x as f32).collect()
}

/// A round corner of three sides is part of a ball when the corner is square, and near one otherwise.
fn ball_point(n: usize, at: (u32, u32, u32), r: f32, o: Vec3, bp: &[Vec3], rim: &[Vec<Vec3>]) -> Vec3 {
	let k = bp.len();
	let (s, a, b) = (at.0 as usize, at.1 as f32, at.2 as f32);
	let tan = |x: f32| (std::f32::consts::FRAC_PI_2 * x / n as f32).tan();
	let mut l = vec![0.0f32; k];
	l[s] = 1.0;
	l[(s + 1) % k] = tan(a);
	l[(s + k - 1) % k] = tan(b);
	let ball = |l: &[f32]| {
		let len = l.iter().map(|x| x.powf(r)).sum::<f32>().powf(1.0 / r);
		o + l.iter().zip(bp).map(|(c, p)| (*p - o) * (c / len)).sum::<Vec3>()
	};
	let sum: f32 = l.iter().sum();
	// what the real sides differ by, spread over the inside
	let (mut d, mut ws) = (Vec3::ZERO, 0.0);
	for i in 0..k {
		let (x, y) = (l[i], l[(i + 1) % k]);
		let far = (sum - x - y) / sum;
		if x + y <= 0.0 {
			continue;
		}
		let t = y.atan2(x) / std::f32::consts::FRAC_PI_2;
		let j = ((t * n as f32) as usize).min(n - 1);
		let off = |j: usize| {
			let (s, c) = (std::f32::consts::FRAC_PI_2 * j as f32 / n as f32).sin_cos();
			let mut e = vec![0.0; k];
			(e[i], e[(i + 1) % k]) = (c.max(0.0), s);
			rim[i][j] - ball(&e)
		};
		let w = 1.0 / (far * far + 1e-6);
		d += off(j).lerp(off(j + 1), t * n as f32 - j as f32) * w * (1.0 - far);
		ws += w;
	}
	ball(&l) + d / ws
}

pub struct Made {
	/// strips and corner patches
	pub faces: Vec<u32>,
	/// strips only: face, and the old face beside it when it is an outer one
	pub strips: Vec<u32>,
	pub used_offset: f32,
}

/// Bevel edges, each with its own share of the width.
pub fn bevel_edges(t: &mut Topo, edges: &[(u32, f32)], p: &Bevel) -> Result<Made> {
	let l = layout(t, edges, p)?;
	let scale = l.scale;
	Ok(build(t, l, p, scale, false))
}
/// What is going to happen at every vertex.
pub struct Layout {
	plans: Vec<Plan>,
	edges: Vec<u32>,
	/// how much of the width there is room for
	pub scale: f32,
}
/// Meshes that are bevelled together as if they were one: with the room there is in all of them.
pub fn bevel_parts(parts: Vec<(Topo, Vec<(u32, f32)>)>, p: &Bevel) -> Vec<Topo> {
	let l: Vec<_> = parts.into_par_iter().map(|(t, e)| { let l = layout(&t, &e, p).ok(); (t, l) }).collect();
	let scale = l.iter().filter_map(|x| Some(x.1.as_ref()?.scale)).fold(1.0, f32::min);
	l.into_par_iter()
		.map(|(mut t, l)| {
			if let Some(l) = l {
				build(&mut t, l, p, scale, false);
			}
			t
		})
		.collect()
}
fn layout(t: &Topo, edges: &[(u32, f32)], p: &Bevel) -> Result<Layout> {
	let mut list: Vec<(u32, f32)> = edges.iter().copied().filter(|&(e, w)| w > 0.0 && t.pair(e).is_some_and(|(a, b)| t.cv[a as usize] != t.cv[b as usize])).collect();
	let whole = |t: &Topo, v: u32| ring(t, v).is_some();
	list.retain(|&(e, _)| t.ev[e as usize].iter().all(|&v| whole(t, v)));
	if list.is_empty() {
		bail!("none of the edges lies between two faces");
	}
	let width: FxHashMap<u32, f32> = list
		.par_iter()
		.map(|&(e, w)| {
			let half = t.bend(e).unwrap_or(0.0).abs() * 0.5;
			let w = w * match p.offset_type {
				Width::Offset | Width::Absolute => p.offset,
				Width::Width => p.offset * 0.5 / half.cos().max(0.05),
				Width::Depth => p.offset / half.sin().max(0.05),
				Width::Percent => {
					let near = t.corners_of(e).flat_map(|c| [t.next(c), t.prev(c)]).map(|c| t.dir(c)).map(|d| d.cross(select::edge_vec(t, e).normalize_or_zero()).length()).fold(f32::MAX, f32::min);
					p.offset * 0.01 * near
				}
			};
			(e, w)
		})
		.collect::<Vec<_>>()
		.into_iter()
		.collect();
	let mut vs: Vec<u32> = list.iter().flat_map(|&(e, _)| t.ev[e as usize]).collect();
	vs.sort_unstable();
	vs.dedup();
	let absolute = p.offset_type == Width::Absolute;
	let plans: Vec<Plan> = vs.par_iter().filter_map(|&v| plan_edges(t, v, &width, absolute)).collect();
	Ok(Layout { scale: room(t, &plans, p), plans, edges: list.iter().map(|x| x.0).collect() })
}
/// Cut off vertices, each with its own share of the width.
pub fn bevel_verts(t: &mut Topo, verts: &[(u32, f32)], p: &Bevel) -> Result<Made> {
	let plans: Vec<Plan> = verts.par_iter().filter_map(|&(v, w)| plan_vert(t, v, w * p.offset, p.offset_type)).collect();
	let wires: Vec<(u32, f32)> = verts.iter().copied().filter(|&(v, _)| t.valence(v) == 2 && t.edges_of(v).all(|e| t.sides(e) == 0)).collect();
	if plans.is_empty() && wires.is_empty() {
		bail!("none of the vertices can be cut off");
	}
	let l = Layout { scale: room(t, &plans, p), plans, edges: Vec::new() };
	let scale = l.scale;
	let made = build(t, l, p, scale, true);
	// a bend of loose edges becomes an arc
	let prof = outline(p.segments.max(1) as usize, p);
	for (v, w) in wires {
		let es: Vec<u32> = t.edges_of(v).collect();
		let ends = [t.other(es[0], v), t.other(es[1], v)];
		let o = t.co[v as usize];
		let w = (w * p.offset).min(if p.clamp_overlap { ends.map(|x| t.co[x as usize].distance(o)).into_iter().fold(f32::MAX, f32::min) * 0.5 } else { f32::MAX });
		let leg = ends.map(|x| (t.co[x as usize] - o).normalize_or_zero() * w);
		let mut last = ends[0];
		for [x, y] in &prof {
			let n = t.add_vert_from(o + leg[0] * (1.0 - y) + leg[1] * (1.0 - x), &[(v, 1.0)]);
			t.add_edge_like(last, n, es[0]);
			t.vsel[n as usize] = 1;
			last = n;
		}
		t.add_edge_like(last, ends[1], es[1]);
		t.kill_vert(v);
	}
	Ok(made)
}

/// How much of the width fits between the vertices.
fn room(t: &Topo, plans: &[Plan], p: &Bevel) -> f32 {
	let mut scale = 1.0f32;
	if !p.clamp_overlap {
		return scale;
	}
	// displacement of the first and last point of every planned face corner
	let mut moves: FxHashMap<u32, [Vec3; 2]> = Default::default();
	for q in plans {
		let d = |i: &Item| if let Item::Bp(b) = i { q.bp[*b] } else { Vec3::ZERO };
		for (c, it) in q.ring.corners.iter().zip(&q.items) {
			moves.insert(*c, [d(&it[0]), d(&it[it.len() - 1])]);
		}
	}
	for (&c, m) in &moves {
		for (c, x) in [(c, None), (t.prev(c), Some(m))] {
			let n = t.next(c);
			let a = if x.is_some() { moves.get(&c).map_or(Vec3::ZERO, |m| m[1]) } else { m[1] };
			let b = x.map_or_else(|| moves.get(&n).map_or(Vec3::ZERO, |m| m[0]), |m| m[0]);
			let d = t.dir(c);
			let l = d.length();
			let eat = (a - b).dot(d / l.max(1e-20));
			if eat > 0.0 {
				scale = scale.min(l / eat);
			}
		}
	}
	scale
}

fn build(t: &mut Topo, l: Layout, p: &Bevel, scale: f32, verts: bool) -> Made {
	let Layout { plans, edges, .. } = l;
	let n = p.segments.clamp(1, 1000) as usize;
	let prof = outline(n, p);
	let r = -std::f32::consts::LN_2 / p.profile.clamp(0.01, 0.99).sqrt().ln();
	let mut seams: Vec<(u32, [bool; 2], u32)> = edges.iter().map(|&e| (e, [t.bool(attr::SEAM, Domain::Edge, e), t.bool(attr::SHARP_EDGE, Domain::Edge, e)], NIL)).collect();
	// positions first, on all cores; then the arrays are written in one go
	struct Spot {
		bp: Vec<Vec3>,
		sides: Vec<Vec<Vec3>>,
		inner: Vec<Vec3>,
	}
	let spots: Vec<Spot> = plans
		.par_iter()
		.map(|q| {
			let o = t.co[q.v as usize];
			let bp: Vec<Vec3> = q.bp.iter().map(|d| o + *d * scale).collect();
			let mut mids = Vec::new();
			let sides: Vec<Vec<Vec3>> = q
				.sides
				.iter()
				.map(|s| {
					let (a, b, c) = (bp[s.from], bp[s.to], o + s.control * scale);
					let m = a + b - c;
					mids.push(m);
					(0..=n).map(|i| m + (a - m) * prof[i][0] + (b - m) * prof[i][1]).collect()
				})
				.collect();
			let mut inner = Vec::new();
			let k = sides.len();
			if q.fill == Fill::Patch && n > 1 {
				let pa = patch(k, n);
				if (k == 3 && !verts) || pa.weights.is_empty() {
					let mid = mids.iter().sum::<Vec3>() / k as f32;
					// side s starts at the point before edge s
					let start: Vec<Vec3> = q.sides.iter().map(|s| bp[s.from]).collect();
					inner = pa.inner.iter().map(|&i| ball_point(n, pa.points[i as usize], r, mid, &start, &sides)).collect();
				} else {
					let m = k * n;
					let mut known: Vec<Vec3> = Vec::with_capacity(2 * m);
					sides.iter().for_each(|s| known.extend(&s[..n]));
					for (s, x) in sides.iter().zip(&q.sides) {
						let step = s.windows(2).map(|w| w[0].distance(w[1])).sum::<f32>() / n as f32;
						known.extend(s[..n].iter().map(|p| *p + x.out * step));
					}
					inner = pa.weights.chunks_exact(2 * m).map(|w| w.iter().zip(&known).map(|(w, p)| *p * *w).sum()).collect();
				}
			}
			Spot { bp, sides, inner }
		})
		.collect();

	let mut faces: Vec<u32> = Vec::new();
	let mut strips = Vec::new();
	// profile of every bevelled edge at both ends, from the side of the face it runs along to the other
	let mut rows: FxHashMap<(u32, u32), Vec<u32>> = Default::default();
	let mut corner_new: FxHashMap<u32, Vec<u32>> = Default::default();
	let mut dead: Vec<u32> = Vec::new();
	let mut blend: FxHashMap<(u32, u32), Vec<(u32, f32)>> = Default::default();
	let mut patches: Vec<(Vec<u32>, u32)> = Vec::new();
	for (q, s) in plans.iter().zip(&spots) {
		let make = |t: &mut Topo, p: Vec3| t.add_vert_from(p, &[(q.v, 1.0)]);
		let bp: Vec<u32> = s.bp.iter().map(|&x| make(t, x)).collect();
		let mut sides: Vec<Vec<u32>> = Vec::new();
		for (i, x) in q.sides.iter().enumerate() {
			if q.shared && i == 1 {
				let r = sides[0].iter().rev().copied().collect();
				sides.push(r);
				continue;
			}
			let mut l = vec![bp[x.from]];
			s.sides[i][1..n].iter().for_each(|&x| l.push(make(t, x)));
			l.push(bp[x.to]);
			sides.push(l);
		}
		if !verts {
			for (x, l) in q.sides.iter().zip(&sides) {
				rows.insert((q.ring.edges[x.at], q.v), l.iter().rev().copied().collect());
			}
		}
		for (c, it) in q.ring.corners.iter().zip(&q.items) {
			let mut l = Vec::new();
			let f = t.cf[*c as usize];
			for i in it {
				match *i {
					Item::Bp(b) => {
						l.push(bp[b]);
						blend.insert((f, bp[b]), t.face_weights(f, s.bp[b]));
					}
					Item::Old => {
						l.push(q.v);
						blend.insert((f, q.v), vec![(*c, 1.0)]);
					}
					Item::Arc(x, back) => {
						let inner = &sides[x][1..n];
						let go: Vec<u32> = if back { inner.iter().rev().copied().collect() } else { inner.to_vec() };
						for v in go {
							blend.insert((f, v), t.face_weights(f, t.co[v as usize]));
							l.push(v);
						}
					}
				}
			}
			corner_new.insert(*c, l);
		}
		// faces that close the corner; built after the old ones are gone
		let like = |i: usize| q.ring.corners[i % q.ring.corners.len()];
		match q.fill {
			Fill::None => {}
			Fill::Patch if n > 1 => {
				let pa = patch(sides.len(), n);
				let mut ids = vec![NIL; pa.points.len()];
				for (i, &x) in pa.rim.iter().enumerate() {
					ids[x as usize] = sides[i / n][i % n];
				}
				for (&x, &p) in pa.inner.iter().zip(&s.inner) {
					ids[x as usize] = make(t, p);
				}
				let near = (pa.faces.len() / sides.len()).max(1);
				for (i, f) in pa.faces.iter().enumerate() {
					let c = (i / near).min(sides.len() - 1);
					// corner `c` of the hole lies in the faces before edge `c`
					let at = q.sides[c].at;
					let at = if verts { at } else { (at + q.ring.corners.len() - 1) % q.ring.corners.len() };
					patches.push((f.iter().map(|&x| ids[x as usize]).collect(), like(at)));
				}
			}
			_ => {
				let mut l: Vec<u32> = Vec::new();
				for x in &sides {
					l.extend(&x[..n]);
				}
				if !q.ring.closed || q.keep {
					l.push(*sides.last().unwrap().last().unwrap());
				}
				let c = like(q.sides[0].at);
				if q.keep && n > 1 {
					for w in l.windows(2) {
						patches.push((vec![w[0], w[1], q.v], c));
					}
				} else {
					if q.keep {
						l.push(q.v);
					}
					if l.len() > 2 {
						patches.push((l, c));
					}
				}
			}
		}
		if !q.keep {
			dead.push(q.v);
		}
	}
	// strips along the edges
	struct Strip {
		e: usize,
		v: [u32; 2],
		c: [u32; 2],
	}
	let mut run: Vec<Strip> = Vec::new();
	for (i, x) in seams.iter().enumerate() {
		let (a, b) = t.pair(x.0).unwrap();
		run.push(Strip { e: i, v: [t.cv[a as usize], t.cv[b as usize]], c: [a, b] });
	}
	let old_edges: Vec<u32> = plans.iter().flat_map(|q| q.ring.edges.iter().copied()).collect();
	// the old faces around
	let mut touched: Vec<u32> = corner_new.keys().map(|&c| t.cf[c as usize]).collect();
	touched.sort_unstable();
	touched.dedup();
	let old_corner: FxHashMap<(u32, u32), u32> = corner_new.keys().map(|&c| ((t.cf[c as usize], t.cv[c as usize]), c)).collect();
	let mix = |t: &mut Topo, c: u32, from: u32| {
		if let Some(m) = blend.get(&(from, t.cv[c as usize])) {
			t.mix(Domain::Corner, c, m);
		}
	};
	let mut poor = Vec::new();
	for &f in &touched {
		let mut vs = Vec::new();
		let mut src = Vec::new();
		let cs: Vec<u32> = t.corners(f).collect();
		for &c in &cs {
			match corner_new.get(&c) {
				Some(l) => {
					vs.extend(l);
					src.extend(l.iter().map(|_| Src::Copy(c)));
				}
				None => {
					vs.push(t.cv[c as usize]);
					src.push(Src::Copy(c));
				}
			}
		}
		// keep what untouched edges carried
		for (i, &c) in cs.iter().enumerate() {
			let d = cs[(i + 1) % cs.len()];
			let a = corner_new.get(&c).map_or(t.cv[c as usize], |l| *l.last().unwrap());
			let b = corner_new.get(&d).map_or(t.cv[d as usize], |l| l[0]);
			let e = t.ce[c as usize];
			if a != b && !rows.contains_key(&(e, t.cv[c as usize])) {
				t.add_edge_like(a, b, e);
			}
		}
		if t.set_face(f, &vs, |i| src[i]) {
			for c in t.corners(f) {
				mix(t, c, f);
			}
		} else {
			poor.push(f);
		}
	}
	poor.iter().for_each(|&f| t.kill_face(f));
	for s in &run {
		let e = seams[s.e].0;
		let (Some(p0), Some(p1)) = (rows.get(&(e, s.v[0])), rows.get(&(e, s.v[1]))) else { continue };
		let f = s.c.map(|c| t.cf[c as usize]);
		// the row at the far end was seen from the other side
		let p1: Vec<u32> = p1.iter().rev().copied().collect();
		let middle = |f: u32, v: u32| old_corner.get(&(f, v)).copied();
		for j in 0..n {
			let near = if 2 * j < n { 0 } else { 1 };
			let q = [(p1[j], s.v[1], j), (p0[j], s.v[0], j), (p0[j + 1], s.v[0], j + 1), (p1[j + 1], s.v[1], j + 1)];
			let mut vs: Vec<u32> = q.iter().map(|x| x.0).collect();
			vs.dedup();
			let Some(g) = t.add_face(&vs, f[near], |_| Src::Copy(s.c[near])) else { continue };
			for (i, c) in t.corners(g).enumerate() {
				let Some(&(_, v, j)) = q.iter().find(|x| x.0 == vs[i]) else { continue };
				// from the new point on the near face to the old edge, which lies in the middle
				let d = prof[j][0] - prof[j][1];
				let w = if near == 0 { 1.0 - d } else { 1.0 + d };
				let rim = if v == s.v[0] { p0[near * n] } else { p1[near * n] };
				let (Some(m), Some(o)) = (blend.get(&(f[near], rim)), middle(f[near], v)) else { continue };
				let mut m: Vec<(u32, f32)> = m.iter().map(|x| (x.0, x.1 * (1.0 - w))).collect();
				m.push((o, w));
				t.mix(Domain::Corner, c, &m);
			}
			strips.push(g);
			faces.push(g);
		}
		if let Some(x) = t.find_edge(p0[n / 2], p1[n / 2]) {
			seams[s.e].2 = x;
		}
		for j in [0, n] {
			if let Some(x) = t.find_edge(p0[j], p1[j]) {
				if p.mark_seam {
					t.set_bool(attr::SEAM, Domain::Edge, x, true);
				}
				if p.mark_sharp {
					t.set_bool(attr::SHARP_EDGE, Domain::Edge, x, true);
				}
			}
		}
	}
	for (l, c) in patches {
		let f = t.cf[c as usize];
		let Some(g) = t.add_face(&l, f, |_| Src::Copy(c)) else { continue };
		for k in t.corners(g) {
			mix(t, k, f);
		}
		faces.push(g);
	}
	for (_, on, e) in seams.iter().filter(|x| x.2 != NIL) {
		if on[0] {
			t.set_bool(attr::SEAM, Domain::Edge, *e, true);
		}
		if on[1] && !p.mark_sharp && n == 1 {
			t.set_bool(attr::SHARP_EDGE, Domain::Edge, *e, true);
		}
	}
	let mut old_edges = old_edges;
	old_edges.sort_unstable();
	old_edges.dedup();
	t.drop_loose(old_edges);
	dead.into_iter().for_each(|v| {
		if t.v_ok(v) && t.valence(v) == 0 {
			t.kill_vert(v);
		}
	});
	t.drop_normals(touched.iter().chain(&faces).copied().filter(|&f| t.f_ok(f)).collect::<Vec<_>>());
	if p.material >= 0 {
		faces.iter().for_each(|&f| t.set_int(attr::MATERIAL, Domain::Face, f, p.material));
	}
	if p.harden_normals {
		harden(t, &touched, &faces);
	}
	Made { faces, strips, used_offset: p.offset * scale }
}

/// Normals of the large faces stay flat; the bevel between them takes up the turn.
fn harden(t: &mut Topo, old: &[u32], new: &[u32]) {
	let old: Vec<u32> = old.iter().copied().filter(|&f| t.f_ok(f)).collect();
	let fresh: FxHashSet<u32> = new.iter().copied().collect();
	let flat: FxHashMap<u32, Vec3> = old.iter().map(|&f| (f, t.face_normal(f))).collect();
	let mut set: Vec<(u32, Vec3)> = Vec::new();
	for (&f, &n) in &flat {
		t.corners(f).for_each(|c| set.push((c, n)));
	}
	for &f in new {
		for c in t.corners(f) {
			let v = t.cv[c as usize];
			// the rim of the bevel looks where the face beside it looks
			let side = t.corners_at(v).map(|c| t.cf[c as usize]).filter(|f| !fresh.contains(f)).filter_map(|f| flat.get(&f)).copied();
			let sum: Vec3 = side.sum();
			let n = if sum != Vec3::ZERO { sum.normalize_or_zero() } else { t.vert_normal(v) };
			set.push((c, n));
		}
	}
	if t.attr_ref(attr::NORMAL, Domain::Corner).is_none() {
		t.attr(attr::NORMAL, Domain::Corner, AttrData::Vec3(Default::default()));
	}
	if let AttrData::Vec3(b) = t.attr(attr::NORMAL, Domain::Corner, AttrData::Vec3(Default::default())) {
		let b = b.make_mut();
		set.into_iter().for_each(|(c, n)| b[c as usize] = n);
	}
}

pub fn register(r: &mut Registry) {
	let run = |s: &mut r3d_core::Session, a: Bevel| {
		edit(s, |t, _| {
			let made = if a.affect == Affect::Edges {
				let e = t.sel_edges();
				some(&e, "edge")?;
				bevel_edges(t, &e.iter().map(|&e| (e, 1.0)).collect::<Vec<_>>(), &a)?
			} else {
				let v = t.sel_verts();
				some(&v, "vertex")?;
				bevel_verts(t, &v.iter().map(|&v| (v, 1.0)).collect::<Vec<_>>(), &a)?
			};
			let wire = t.vsel.clone();
			t.clear_selection();
			select::forget_order(t);
			made.faces.iter().for_each(|&f| t.select_face(f));
			if made.faces.is_empty() {
				t.vsel = wire;
				t.select_from_verts();
			}
			Ok(json!({ "new_faces": made.faces.len(), "offset": made.used_offset }))
		})
	};
	r.add::<Bevel, _, _>("mesh.bevel", "Bevel Edges", "Cut the selected edges off, flat or rounded; where several meet, the corner is closed smoothly.", run).keys(&["edit:Ctrl+B"]).menu("Mesh/Edge").drag(Drag::Length("offset")).wheel("segments").poll(in_edit_mode);
	r.add::<Bevel, _, _>("mesh.bevel_verts", "Bevel Vertices", "Cut the selected vertices off, flat or rounded.", move |s, a| run(s, Bevel { affect: Affect::Vertices, ..a })).keys(&["edit:Shift+Ctrl+B"]).menu("Mesh/Vertex").drag(Drag::Length("offset")).wheel("segments").poll(in_edit_mode);
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{prim, testing::*};
	fn at(m: &r3d_core::Mesh, p: Json) -> r3d_core::Mesh {
		let mut s = session(m);
		run(&mut s, "mesh.bevel", p);
		mesh(&s)
	}
	use serde_json::Value as Json;
	#[test]
	fn an_own_outline() {
		// one step: the cube loses a block along every edge, and all points lie on the lines of the steps
		let m = at(&prim::cube(2.0), json!({ "offset": 0.2, "segments": 2, "custom_profile": [[0, 0], [1, 0], [1, 1]] }));
		assert!(m.positions.iter().all(|p| p.abs().max_element() <= 1.0 + 1e-6));
		let l = outline(4, &Bevel { custom_profile: vec![[0.0, 0.0], [0.0, 0.5], [0.5, 0.5], [0.5, 1.0], [1.0, 1.0]], ..Default::default() });
		assert_eq!(l, [[1.0, 0.0], [1.0, 0.5], [0.5, 0.5], [0.5, 1.0], [0.0, 1.0]]);
		let l = outline(3, &Bevel { custom_profile: vec![[0.0, 0.0], [1.0, 1.0]], ..Default::default() });
		assert!((l[1][0] - 2.0 / 3.0).abs() < 1e-6 && (l[1][1] - 1.0 / 3.0).abs() < 1e-6, "{l:?}");
	}
	#[test]
	fn a_rounded_cube_is_as_large_as_it_should_be() {
		let w = 0.3f64;
		// flat: twelve prisms and what is left of the corners
		let m = at(&prim::cube(2.0), json!({ "offset": w }));
		assert!(closed(&m) && euler(&m) == 2 && m.faces() == 6 + 12 + 8);
		// box minus prisms along edges, corners counted: inner box + 6 slabs + 12 prisms + 8 tetrahedra
		let i = 2.0 - 2.0 * w;
		let want = i.powi(3) + 6.0 * i * i * w + 12.0 * i * w * w * 0.5 + 8.0 * w.powi(3) / 6.0;
		assert!((volume(&m) - want).abs() < 1e-4, "{} {want}", volume(&m));
		for n in [2, 3, 8, 25] {
			let m = at(&prim::cube(2.0), json!({ "offset": w, "segments": n }));
			assert!(closed(&m) && euler(&m) == 2, "{n}");
			// corners lie on balls
			let c = 1.0 - w as f32;
			for p in m.positions.iter() {
				let d = (p.abs() - c).max(Vec3::ZERO).length();
				assert!((d - w as f32).abs() < 1e-4 || d < 1e-5, "{n} {p} {d}");
			}
			if n == 25 {
				let round = i.powi(3) + 6.0 * i * i * w + 3.0 * std::f64::consts::PI * w * w * i + 4.0 / 3.0 * std::f64::consts::PI * w.powi(3);
				assert!((volume(&m) - round).abs() < 2e-3, "{} {round}", volume(&m));
			}
		}
	}
	#[test]
	fn widths_mean_what_they_say() {
		let one = |p: Json| {
			let mut s = session(&prim::cube(2.0));
			run(&mut s, "mesh.edge_mode", json!({}));
			run(&mut s, "mesh.select", json!({ "edges": [0] }));
			run(&mut s, "mesh.bevel", p);
			mesh(&s)
		};
		let m = one(json!({ "offset": 0.4 }));
		assert!(closed(&m) && m.faces() == 7 && (volume(&m) - 8.0 + 0.16).abs() < 1e-5, "{}", volume(&m));
		let m = one(json!({ "offset": 0.4, "offset_type": "width" }));
		assert!((volume(&m) - 8.0 + 0.4 * 0.4 / 2.0).abs() < 1e-4, "{}", volume(&m));
		let m = one(json!({ "offset": 0.4, "offset_type": "depth" }));
		assert!((volume(&m) - 8.0 + 0.32 * 2.0 / 2.0).abs() < 1e-1, "{}", volume(&m));
		let m = one(json!({ "offset": 25, "offset_type": "percent" }));
		assert!((volume(&m) - 8.0 + 0.25).abs() < 1e-4, "{}", volume(&m));
		// never beyond the other side
		let m = one(json!({ "offset": 50.0 }));
		assert!(volume(&m) >= 4.0 - 1e-3 && m.positions.iter().all(|p| p.abs().max_element() <= 1.0001));
		// an arc touches the two faces
		let m = one(json!({ "offset": 1.0, "segments": 32 }));
		assert!((volume(&m) - (6.0 + std::f64::consts::PI / 2.0)).abs() < 2e-3, "{}", volume(&m));
	}
	#[test]
	fn loops_get_rows_and_uvs_stay() {
		let g = prim::grid(4.0, 4, 4);
		let mut s = session(&g);
		run(&mut s, "mesh.edge_mode", json!({}));
		// a line through the middle, border to border
		let m = mesh(&s);
		let line: Vec<usize> = (0..m.edges.len()).filter(|&e| m.edges[e].iter().all(|&v| m.positions[v as usize].x == 0.0)).collect();
		run(&mut s, "mesh.select", json!({ "edges": line }));
		run(&mut s, "mesh.bevel", json!({ "offset": 0.25, "segments": 3 }));
		let m = mesh(&s);
		assert_eq!(m.faces(), 16 + 12);
		assert!((area(&m) - 16.0).abs() < 1e-4);
		for (c, uv) in m.uvs().unwrap().iter().enumerate() {
			let p = m.positions[m.corner_verts[c] as usize].truncate() / 4.0 + 0.5;
			assert!(p.distance(*uv) < 1e-3, "{p} {uv}");
		}
	}
	#[test]
	fn cut_corners() {
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "mesh.bevel_verts", json!({ "offset": 1.0 }));
		// a cuboctahedron, apart from the points that met
		let m = mesh(&s);
		assert!((volume(&m) - 20.0 / 3.0).abs() < 1e-3 && closed(&m), "{}", volume(&m));
		let mut s = session(&prim::plane(2.0));
		run(&mut s, "mesh.bevel_verts", json!({ "offset": 1.0, "segments": 24 }));
		assert!((area(&mesh(&s)) - std::f64::consts::PI).abs() < 0.01, "{}", area(&mesh(&s)));
	}
	#[test]
	fn anything_can_be_bevelled() {
		let mut n = 0;
		for m in zoo() {
			for (seed, ratio) in [(1, 0.15), (2, 0.5), (3, 1.0)] {
				for mode in ["mesh.edge_mode", "mesh.face_mode"] {
					for id in ["mesh.bevel", "mesh.bevel_verts"] {
						for p in [json!({ "offset": 0.03 }), json!({ "offset": 0.05, "segments": 2, "profile": 0.7 }), json!({ "offset": 0.02, "segments": 5, "harden_normals": true, "mark_seam": true }), json!({ "offset": 9.0, "segments": 3, "offset_type": "absolute" })] {
							let mut s = session(&m);
							run(&mut s, mode, json!({}));
							run(&mut s, "mesh.select_random", json!({ "ratio": ratio, "seed": seed }));
							let before = mesh(&s);
							if try_run(&mut s, id, p.clone()) {
								n += 1;
								let a = mesh(&s);
								assert_eq!(closed(&before), closed(&a), "{id} {p} {} {mode} {seed}", m.name);
								if closed(&a) {
									assert_eq!(euler(&before), euler(&a), "{id} {p} {} {mode} {seed}", m.name);
								}
							}
						}
					}
				}
			}
		}
		assert!(n > 400, "{n}");
	}
}
