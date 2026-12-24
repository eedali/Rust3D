//! Moving what is there: transform with proportional editing and mirroring, and the shaping tools. Works on the packed
//! arrays, because these commands run on every mouse move.
use super::{Ctx, attrs, edit_flat, in_edit_mode, some, v3};
use crate::bvh::Points;
use crate::flat;
use crate::normals;
use crate::relax::{self, Links};
use crate::topo::{NIL, Topo};
use anyhow::{Result, bail};
use glam::{Mat3, Mat4, Vec3};
use r3d_core::{AttrData, Delta, Drag, Mesh, Registry, attr, newell};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use serde_json::{Value as Json, json};
use std::collections::BinaryHeap;

params! {
	/// Proportional editing. What is left out comes from the tool settings of the scene.
	pub struct Soft {
		/// Also move what is near, less with distance
		proportional: Option<bool>,
		/// smooth, sphere, root, inverse_square, sharp, linear, constant or random
		falloff: Option<String>,
		/// Reach in world units
		size: Option<f32>,
		/// Measure along edges, so that only connected parts follow
		connected: Option<bool>,
		/// Do the same on the other side of the local axes x, y, z
		mirror: Option<[bool; 3]>,
	}
	pub struct Transform {
		#[serde(flatten)]
		delta: Delta,
		/// median, bounds, cursor, individual or active; default: the pivot setting
		pivot: Option<String>,
		/// Round movement to this step, 0 = off
		snap: f32,
		/// Move UVs along, so that the texture stays where it is
		correct_uv: bool,
		#[serde(flatten)]
		soft: Soft,
	}
	pub struct ShrinkFatten {
		/// Distance along the normals
		offset: f32,
		/// Keep the thickness even where faces meet at an angle
		even: bool,
		#[serde(flatten)]
		soft: Soft,
	}
	pub struct PushPull {
		/// Distance away from the middle
		offset: f32,
		/// Middle in world space; default: the pivot setting
		center: Option<[f32; 3]>,
		#[serde(flatten)]
		soft: Soft,
	}
	pub struct Factor {
		/// 0 = nothing, 1 = fully
		factor: f32 = 1.0,
		/// Middle in world space; default: the pivot setting
		center: Option<[f32; 3]>,
		#[serde(flatten)]
		soft: Soft,
	}
	pub struct Shear {
		/// Degrees
		angle: f32,
		/// Direction things move in: x, y or z
		axis: String = "x".into(),
		/// Direction in which the movement grows: x, y or z
		axis_ortho: String = "z".into(),
		/// global, local, normal or cursor
		orientation: String,
		/// Point that stays, in world space; default: the pivot setting
		center: Option<[f32; 3]>,
		#[serde(flatten)]
		soft: Soft,
	}
	pub struct Bend {
		/// Degrees over the whole length
		angle: f32 = 0.0,
		/// Direction that is bent: x, y or z
		axis: String = "x".into(),
		/// Axis to bend about: x, y or z
		about: String = "z".into(),
		/// Point that stays, in world space; default: the pivot setting
		center: Option<[f32; 3]>,
	}
	pub struct Warp {
		/// Degrees the width of the selection is wrapped round
		warp_angle: f32 = 360.0,
		/// Degrees to turn the result by
		offset_angle: f32,
		/// Middle of the circle in world space; default: the 3D cursor
		center: Option<[f32; 3]>,
	}
	pub struct Randomize {
		/// Largest distance
		offset: f32 = 0.1,
		/// Share of the distance that is the same for all
		uniform: f32,
		/// 1 = only along the normals
		normal: f32,
		/// Random seed
		seed: u64,
	}
	pub struct Smooth {
		/// How far towards the neighbours
		factor: f32 = 0.5,
		/// Number of rounds
		repeat: u32 = 1,
		/// Smooth along x
		xaxis: bool = true,
		/// Smooth along y
		yaxis: bool = true,
		/// Smooth along z
		zaxis: bool = true,
	}
	pub struct Laplacian {
		/// Strength; 1 smooths over about one edge length
		lambda_factor: f32 = 1.0,
		/// Strength along open borders
		lambda_border: f32,
		/// Number of rounds
		repeat: u32 = 1,
		/// Scale back to the old volume when everything is selected
		preserve_volume: bool = true,
		/// Smooth along x
		xaxis: bool = true,
		/// Smooth along y
		yaxis: bool = true,
		/// Smooth along z
		zaxis: bool = true,
	}
	pub struct Flatten {
		/// auto (the plane that fits best), x, y, z or normal (mean normal of the selection)
		axis: String = "auto".into(),
		/// 1 = fully flat
		factor: f32 = 1.0,
	}
	pub struct Circle {
		/// 1 = fully round
		factor: f32 = 1.0,
		/// Radius, 0 = the mean distance
		radius: f32,
		/// Flatten into one plane
		flatten: bool = true,
		/// Equal steps between vertices
		regular: bool = true,
	}
	pub struct Straighten {
		/// 1 = fully straight
		factor: f32 = 1.0,
		/// Equal steps between vertices
		even: bool,
	}
}

/// Share of the movement at a distance: `d` is 1 in the middle and 0 at the edge.
pub fn falloff(name: &str, d: f32, rnd: f32) -> f32 {
	let d = d.clamp(0.0, 1.0);
	match name {
		"sphere" => (2.0 * d - d * d).max(0.0).sqrt(),
		"root" => d.sqrt(),
		"inverse_square" => d * (2.0 - d),
		"sharp" => d * d,
		"linear" => d,
		"constant" => 1.0,
		"random" => d * rnd,
		_ => d * d * (3.0 - 2.0 * d),
	}
}

pub fn mean(l: impl Iterator<Item = Vec3>) -> Vec3 {
	let (s, n) = l.fold((glam::DVec3::ZERO, 0), |(s, n), p| (s + p.as_dvec3(), n + 1));
	(s / n.max(1) as f64).as_vec3()
}
/// Pivot point in object space.
pub fn pivot(t: &Topo, c: &Ctx, name: &str, vs: &[u32]) -> Vec3 {
	match name {
		"cursor" => c.cursor,
		"active" => super::select::active_point(t).unwrap_or_else(|| mean(vs.iter().map(|&v| t.co[v as usize]))),
		"bounds" => middle(vs.iter().map(|&v| t.co[v as usize])),
		_ => mean(vs.iter().map(|&v| t.co[v as usize])),
	}
}
fn middle(l: impl Iterator<Item = Vec3>) -> Vec3 {
	let (a, b) = l.fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(p), b.max(p)));
	(a + b) * 0.5
}

pub fn selected(m: &Mesh) -> Vec<u32> {
	m.bools(attr::SEL_VERT).map(|b| b.iter().enumerate().filter(|x| *x.1 != 0).map(|x| x.0 as u32).collect()).unwrap_or_default()
}
fn active(m: &Mesh) -> Option<Vec3> {
	let last = |n: &str| m.ints(n).and_then(|b| b.iter().enumerate().filter(|x| *x.1 > 0).max_by_key(|x| *x.1).map(|x| x.0));
	let p = |v: u32| m.positions[v as usize];
	last(super::select::ORDER_VERT)
		.map(|v| p(v as u32))
		.or_else(|| last(super::select::ORDER_EDGE).map(|e| (p(m.edges[e][0]) + p(m.edges[e][1])) * 0.5))
		.or_else(|| last(super::select::ORDER_FACE).map(|f| mean(m.face_verts(f).iter().map(|&v| p(v)))))
}
/// Pivot in world space.
fn center(m: &Mesh, c: &Ctx, name: &str, vs: &[u32]) -> Vec3 {
	let w = |v: &u32| c.world.transform_point3(m.positions[*v as usize]);
	match name {
		"cursor" => c.world.transform_point3(c.cursor),
		"active" => active(m).map_or_else(|| mean(vs.iter().map(w)), |p| c.world.transform_point3(p)),
		"bounds" => middle(vs.iter().map(w)),
		_ => mean(vs.iter().map(w)),
	}
}
/// Directions for a named orientation, as columns in world space.
fn axes(m: &Mesh, c: &Ctx, name: &str) -> Result<Mat3> {
	let w = Mat3::from_mat4(c.world);
	Ok(match if name.is_empty() { c.tools.orientation.as_str() } else { name } {
		"local" | "gimbal" => Mat3::from_cols(w.x_axis.normalize_or(Vec3::X), w.y_axis.normalize_or(Vec3::Y), w.z_axis.normalize_or(Vec3::Z)),
		"cursor" => c.cursor_turn,
		"normal" => {
			let t = Topo::new(m);
			let (n, x) = super::selection_frame(&t);
			let z = (w.inverse().transpose() * n).normalize_or(Vec3::Z);
			let x = (w * x - z * z.dot(w * x)).normalize_or(z.any_orthonormal_vector());
			Mat3::from_cols(x, z.cross(x), z)
		}
		"global" | "view" | "parent" => Mat3::IDENTITY,
		o => bail!("unknown orientation '{o}'; use global, local, normal or cursor"),
	})
}

/// A vertex with its share in the change and the selected vertex it follows.
type Share = (u32, f32, u32);

fn shares(m: &Mesh, c: &Ctx, vs: &[u32], o: &Soft) -> Vec<Share> {
	let t = &c.tools;
	let size = o.size.unwrap_or(t.proportional_size);
	if !o.proportional.unwrap_or(t.proportional) || size <= 0.0 {
		return vs.iter().map(|&v| (v, 1.0, v)).collect();
	}
	let kind = o.falloff.as_deref().unwrap_or(&t.proportional_falloff);
	let hide = m.bools(attr::HIDE_VERT);
	let open = |v: usize| hide.is_none_or(|h| h[v] == 0);
	let w = |v: u32| c.world.transform_point3(m.positions[v as usize]);
	let share = |v: u32, d: f32| {
		let mut r = crate::testing::Rng(v as u64 * 7919);
		falloff(kind, 1.0 - d / size, r.f())
	};
	if o.connected.unwrap_or(t.proportional_connected) {
		// shortest ways along edges from the selection
		let l = Links::new(m.verts(), &m.edges);
		let mut best = vec![(f32::MAX, NIL); m.verts()];
		#[derive(PartialEq)]
		struct Item(f32, u32);
		impl Eq for Item {}
		impl PartialOrd for Item {
			fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
				Some(self.cmp(o))
			}
		}
		impl Ord for Item {
			fn cmp(&self, o: &Self) -> std::cmp::Ordering {
				o.0.total_cmp(&self.0)
			}
		}
		let mut heap = BinaryHeap::new();
		for &v in vs {
			best[v as usize] = (0.0, v);
			heap.push(Item(0.0, v));
		}
		while let Some(Item(d, v)) = heap.pop() {
			if d > best[v as usize].0 {
				continue;
			}
			for &n in l.of(v as usize) {
				let k = d + w(v).distance(w(n));
				if k < best[n as usize].0 && k <= size && open(n as usize) {
					best[n as usize] = (k, best[v as usize].1);
					heap.push(Item(k, n));
				}
			}
		}
		return best.iter().enumerate().filter(|x| x.1.1 != NIL).map(|(v, &(d, s))| (v as u32, if d == 0.0 { 1.0 } else { share(v as u32, d) }, s)).collect();
	}
	let p: Vec<Vec3> = vs.iter().map(|&v| w(v)).collect();
	let near = Points::new(&p);
	(0..m.verts() as u32)
		.into_par_iter()
		.filter(|&v| open(v as usize))
		.filter_map(|v| {
			let (i, d) = near.nearest(w(v), size)?;
			Some((v, if d == 0.0 { 1.0 } else { share(v, d) }, vs[i as usize]))
		})
		.collect()
}

/// Write new positions (object space), with the mirrored side, shape keys, stale normals and automatic merging.
fn place(m: &mut Mesh, c: &Ctx, mut to: Vec<(u32, Vec3)>, mirror: Option<[bool; 3]>) -> usize {
	let on = mirror.unwrap_or([c.tools.mirror_x, c.tools.mirror_y, c.tools.mirror_z]);
	for k in 0..3 {
		if !on[k] {
			continue;
		}
		let tree = Points::new(&m.positions);
		let tol = tree.size() * 1e-4 + 1e-6;
		let mut mine = vec![false; m.verts()];
		to.iter().for_each(|x| mine[x.0 as usize] = true);
		let extra: Vec<(u32, Vec3)> = to
			.par_iter()
			.filter_map(|&(v, p)| {
				let mut q = m.positions[v as usize];
				q[k] = -q[k];
				let (o, _) = tree.nearest(q, tol)?;
				let mut p = p;
				p[k] = -p[k];
				(!mine[o as usize]).then_some((o, p))
			})
			.collect();
		// what lies in the middle stays there
		to.iter_mut().for_each(|x| if m.positions[x.0 as usize][k].abs() < tol { x.1[k] = 0.0 });
		to.extend(extra);
	}
	let old: Vec<Vec3> = if m.shape_keys.is_empty() { Vec::new() } else { to.iter().map(|x| m.positions[x.0 as usize]).collect() };
	for k in &mut m.shape_keys {
		let p = k.positions.make_mut();
		to.iter().zip(&old).for_each(|(&(v, q), o)| p[v as usize] += q - *o);
	}
	let p = m.positions.make_mut();
	to.iter().for_each(|&(v, q)| p[v as usize] = q);
	if m.attrs.contains_key(attr::NORMAL) {
		let mut hit = vec![false; m.verts()];
		to.iter().for_each(|x| hit[x.0 as usize] = true);
		let mut stale = vec![false; m.corners()];
		for f in 0..m.faces() {
			if m.face_verts(f).iter().any(|&v| hit[v as usize]) {
				stale[m.face_range(f)].fill(true);
			}
		}
		if let Some(AttrData::Vec3(b)) = m.attrs.get_mut(attr::NORMAL).map(|a| &mut a.data) {
			b.make_mut().iter_mut().zip(&stale).for_each(|(n, s)| if *s { *n = Vec3::ZERO });
		}
		normals::complete(m);
	}
	let n = to.len();
	if c.tools.auto_merge && c.tools.merge_distance > 0.0 {
		let mut mine = vec![false; m.verts()];
		to.iter().for_each(|x| mine[x.0 as usize] = true);
		let tree = Points::new(&m.positions);
		let mut map: Vec<u32> = (0..m.verts() as u32).collect();
		for x in &to {
			if let Some((o, _)) = tree.nearest_where(m.positions[x.0 as usize], c.tools.merge_distance, |i| !mine[i as usize]) {
				map[x.0 as usize] = o;
			}
		}
		if map.iter().enumerate().any(|(i, v)| i as u32 != *v) {
			// the vertex that is hit is selected afterwards, so that the movement can go on
			if let Some(AttrData::Bool(b)) = m.attrs.get_mut(attr::SEL_VERT).map(|a| &mut a.data) {
				let b = b.make_mut();
				map.iter().enumerate().for_each(|(i, &v)| if i as u32 != v { b[v as usize] = 1 });
			}
			*m = flat::weld(m, &map);
		}
	}
	n
}

/// Number of the selected part every vertex belongs to, by selected faces and edges.
fn parts(m: &Mesh, vs: &[u32]) -> FxHashMap<u32, u32> {
	let mut r: Vec<u32> = (0..m.verts() as u32).collect();
	fn find(r: &mut [u32], mut i: u32) -> u32 {
		while r[i as usize] != i {
			r[i as usize] = r[r[i as usize] as usize];
			i = r[i as usize];
		}
		i
	}
	if let Some(b) = m.bools(attr::SEL_EDGE) {
		for (e, _) in m.edges.iter().zip(b.iter()).filter(|x| *x.1 != 0) {
			let (a, b) = (find(&mut r, e[0]), find(&mut r, e[1]));
			r[a.max(b) as usize] = a.min(b);
		}
	}
	vs.iter().map(|&v| (v, find(&mut r, v))).collect()
}

/// The change with only a share of its strength.
pub fn weaker(d: &Delta, w: f32, center: Vec3) -> Mat4 {
	if w == 1.0 {
		return d.matrix(center);
	}
	let k = |v: [f32; 3]| v.map(|x| x * w);
	Delta { translate: d.translate.map(k), rotate: d.rotate.map(k), angle: d.angle * w, scale: d.scale.map(|s| s.map(|x| 1.0 + (x - 1.0) * w)), ..d.clone() }.matrix(center)
}

fn transform(m: &mut Mesh, c: &Ctx, a: &Transform) -> Result<Json> {
	let vs = selected(m);
	some(&vs, "vertex")?;
	let mut d = a.delta.clone();
	if a.snap > 0.0 {
		d.translate = d.translate.map(|t| t.map(|x| (x / a.snap).round() * a.snap));
		let step = c.tools.snap_angle.to_degrees();
		if step > 0.0 {
			d.angle = (d.angle / step).round() * step;
			d.rotate = d.rotate.map(|t| t.map(|x| (x / step).round() * step));
		}
	}
	let name = a.pivot.as_deref().unwrap_or(&c.tools.pivot);
	let l = shares(m, c, &vs, &a.soft);
	let inv = c.world.inverse();
	let p = &m.positions;
	let to: Vec<(u32, Vec3)> = if name == "individual" && d.center.is_none() {
		let part = parts(m, &vs);
		let mut mid: FxHashMap<u32, (glam::DVec3, f64)> = Default::default();
		for v in &vs {
			let e = mid.entry(part[v]).or_default();
			e.0 += c.world.transform_point3(p[*v as usize]).as_dvec3();
			e.1 += 1.0;
		}
		l.par_iter()
			.map(|&(v, w, s)| {
				let (o, n) = mid[&part[&s]];
				(v, (inv * weaker(&d, w, (o / n).as_vec3()) * c.world).transform_point3(p[v as usize]))
			})
			.collect()
	} else {
		let o = center(m, c, name, &vs);
		let full = inv * d.matrix(o) * c.world;
		l.par_iter().with_min_len(4096).map(|&(v, w, _)| (v, if w == 1.0 { full } else { inv * weaker(&d, w, o) * c.world }.transform_point3(p[v as usize]))).collect()
	};
	if a.correct_uv && m.uvs().is_some() {
		let mut t = Topo::new(m);
		super::cut::follow_uv(&mut t, &to);
		let sel = m.attrs.clone();
		let mut n = t.finish();
		for (k, a) in sel {
			n.attrs.entry(k).or_insert(a);
		}
		m.attrs = n.attrs;
	}
	let n = place(m, c, to, a.soft.mirror);
	Ok(json!({ "moved": n }))
}

/// Run a change given in world space on the selection, with proportional editing.
fn shape(m: &mut Mesh, c: &Ctx, soft: &Soft, f: impl Fn(Vec3, f32, u32) -> Vec3 + Sync) -> Result<Json> {
	let vs = selected(m);
	some(&vs, "vertex")?;
	let l = shares(m, c, &vs, soft);
	let inv = c.world.inverse();
	let to = l.par_iter().with_min_len(2048).map(|&(v, w, _)| (v, inv.transform_point3(f(c.world.transform_point3(m.positions[v as usize]), w, v)))).collect();
	Ok(json!({ "moved": place(m, c, to, soft.mirror) }))
}

/// Normal of the plane that lies closest to the points, by its covariance.
pub fn best_plane(p: &[Vec3]) -> (Vec3, Vec3) {
	let c = mean(p.iter().copied());
	let mut m = glam::DMat3::ZERO;
	for q in p {
		let d = (*q - c).as_dvec3();
		m += glam::DMat3::from_cols(d * d.x, d * d.y, d * d.z);
	}
	// smallest eigenvector: power iteration on trace - M, squared a few times
	let tr = m.x_axis.x + m.y_axis.y + m.z_axis.z;
	let mut k = glam::DMat3::from_diagonal(glam::DVec3::splat(tr * 1.0000001)) - m;
	for _ in 0..24 {
		k = k * k;
		let s = k.to_cols_array().iter().fold(0.0f64, |a, b| a.max(b.abs()));
		if s <= 0.0 {
			return (c, Vec3::Z);
		}
		k *= 1.0 / s;
	}
	let n = [k.x_axis, k.y_axis, k.z_axis].into_iter().max_by(|a, b| a.length_squared().total_cmp(&b.length_squared())).unwrap();
	(c, n.normalize_or(glam::DVec3::Z).as_vec3())
}

fn flatten(m: &mut Mesh, c: &Ctx, a: &Flatten) -> Result<Json> {
	let vs = selected(m);
	some(&vs, "vertex")?;
	let p: Vec<Vec3> = vs.iter().map(|&v| m.positions[v as usize]).collect();
	let (o, mut n) = best_plane(&p);
	match a.axis.as_str() {
		"auto" => {}
		"normal" => {
			let sel = m.bools(attr::SEL_FACE);
			let s: Vec3 = (0..m.faces()).filter(|&f| sel.is_some_and(|b| b[f] != 0)).map(|f| newell(m.face_verts(f).iter().map(|&v| m.positions[v as usize]))).sum();
			n = s.normalize_or(n);
		}
		x => {
			n = Vec3::ZERO;
			n[attrs::axis(x)?] = 1.0;
		}
	}
	let to = vs.iter().zip(&p).map(|(&v, p)| (v, *p - n * n.dot(*p - o) * a.factor)).collect();
	Ok(json!({ "moved": place(m, c, to, None) }))
}

fn to_circle(m: &mut Mesh, c: &Ctx, a: &Circle) -> Result<Json> {
	let t = Topo::new(m);
	let on = t.sel_faces();
	// the border of selected faces, or the selected edges themselves
	let es: Vec<u32> = t.sel_edges().into_iter().filter(|&e| on.is_empty() || t.faces_of(e).filter(|&f| t.fsel[f as usize] != 0).count() == 1).collect();
	let ch: Vec<Vec<u32>> = t.chains(&es).into_iter().filter(|x| x.closed).map(|x| x.verts).collect();
	some(&ch, "closed edge loop or region of faces")?;
	let mut to = Vec::new();
	for l in &ch {
		let p: Vec<Vec3> = l.iter().map(|&v| m.positions[v as usize]).collect();
		let (o, mut n) = best_plane(&p);
		if newell(p.iter().copied()).dot(n) < 0.0 {
			n = -n;
		}
		let flat = |q: Vec3| q - n * n.dot(q - o);
		let r = if a.radius > 0.0 { a.radius } else { p.iter().map(|&q| flat(q).distance(o)).sum::<f32>() / p.len() as f32 };
		let x = (flat(p[0]) - o).normalize_or(n.any_orthonormal_vector());
		let y = n.cross(x);
		let k = p.len() as f32;
		let ang = |q: Vec3| (q - o).dot(y).atan2((q - o).dot(x));
		// turn so that the vertices move as little as possible
		let (mut s, mut cc) = (0.0f32, 0.0f32);
		for (i, &q) in p.iter().enumerate() {
			let d = ang(q) - i as f32 / k * std::f32::consts::TAU;
			s += d.sin();
			cc += d.cos();
		}
		let base = s.atan2(cc);
		for (i, &v) in l.iter().enumerate() {
			let w = if a.regular { base + i as f32 / k * std::f32::consts::TAU } else { ang(p[i]) };
			let mut q = o + (x * w.cos() + y * w.sin()) * r;
			if !a.flatten {
				q += n * n.dot(p[i] - o);
			}
			to.push((v, p[i].lerp(q, a.factor)));
		}
	}
	Ok(json!({ "circles": ch.len(), "moved": place(m, c, to, None) }))
}

fn straighten(m: &mut Mesh, c: &Ctx, a: &Straighten, space: bool) -> Result<Json> {
	let t = Topo::new(m);
	let es = t.sel_edges();
	some(&es, "edge")?;
	let mut to = Vec::new();
	for ch in t.chains(&es) {
		if ch.closed && !space {
			continue;
		}
		let mut l = ch.verts.clone();
		if ch.closed {
			l.push(l[0]);
		}
		let p: Vec<Vec3> = l.iter().map(|&v| m.positions[v as usize]).collect();
		let mut len = vec![0.0];
		p.windows(2).for_each(|w| len.push(len.last().unwrap() + w[0].distance(w[1])));
		let all = *len.last().unwrap();
		let k = l.len() - 1;
		for i in 1..k {
			let share = if a.even || space { i as f32 / k as f32 } else { len[i] / all.max(1e-20) };
			let q = if space {
				let j = len.partition_point(|x| *x <= share * all).clamp(1, k);
				p[j - 1].lerp(p[j], (share * all - len[j - 1]) / (len[j] - len[j - 1]).max(1e-20))
			} else {
				p[0].lerp(p[k], share)
			};
			to.push((l[i], p[i].lerp(q, a.factor)));
		}
	}
	Ok(json!({ "moved": place(m, c, to, None) }))
}

/// Displacement per vertex that moves its faces by one.
pub fn even_normals(m: &Mesh, vs: &[u32]) -> Vec<Vec3> {
	let mut id = vec![NIL; m.verts()];
	vs.iter().enumerate().for_each(|(i, &v)| id[v as usize] = i as u32);
	let sel = m.bools(attr::SEL_FACE).filter(|b| b.iter().any(|x| *x != 0));
	let mut l: Vec<Vec<Vec3>> = vec![Vec::new(); vs.len()];
	for f in 0..m.faces() {
		if sel.is_some_and(|b| b[f] == 0) || !m.face_verts(f).iter().any(|&v| id[v as usize] != NIL) {
			continue;
		}
		let n = m.face_normal(f);
		m.face_verts(f).iter().filter(|&&v| id[v as usize] != NIL).for_each(|&v| l[id[v as usize] as usize].push(n));
	}
	l.iter().map(|n| super::extrude::even_offset(n)).collect()
}

pub fn register(r: &mut Registry) {
	let m = "Mesh/Transform";
	r.add::<Transform, _, _>("mesh.transform", "Transform", "Move, turn and scale the selection in world space, with proportional editing and mirroring as set in the tool settings.", |s, a| edit_flat(s, |m, c| transform(m, c, &a))).menu(m).poll(in_edit_mode);
	r.add::<ShrinkFatten, _, _>("mesh.shrink_fatten", "Shrink/Fatten", "Move the selected vertices along their normals.", |s, a| {
		edit_flat(s, |m, c| {
			let vs = selected(m);
			some(&vs, "vertex")?;
			let l = shares(m, c, &vs, &a.soft);
			let to = if a.even {
				let all: Vec<u32> = l.iter().map(|x| x.0).collect();
				let n = even_normals(m, &all);
				l.iter().zip(n).map(|(&(v, w, _), n)| (v, m.positions[v as usize] + n * (a.offset * w))).collect()
			} else {
				let n = normals::vertex_normals(m);
				l.iter().map(|&(v, w, _)| (v, m.positions[v as usize] + n[v as usize] * (a.offset * w))).collect()
			};
			Ok(json!({ "moved": place(m, c, to, a.soft.mirror) }))
		})
	})
	.keys(&["edit:Alt+S"])
	.menu(m)
	.drag(Drag::Length("offset"))
	.poll(in_edit_mode);
	r.add::<PushPull, _, _>("mesh.push_pull", "Push/Pull", "Move the selected vertices away from the middle, all by the same distance.", |s, a| {
		edit_flat(s, |m, c| {
			let o = a.center.map_or_else(|| center(m, c, &c.tools.pivot, &selected(m)), v3);
			shape(m, c, &a.soft, |p, w, _| p + (p - o).normalize_or_zero() * (a.offset * w))
		})
	})
	.menu(m)
	.drag(Drag::Length("offset"))
	.poll(in_edit_mode);
	r.add::<Factor, _, _>("mesh.to_sphere", "To Sphere", "Move the selected vertices onto a ball with their mean radius.", |s, a| {
		edit_flat(s, |m, c| {
			let vs = selected(m);
			let o = a.center.map_or_else(|| center(m, c, &c.tools.pivot, &vs), v3);
			let r = vs.iter().map(|&v| c.world.transform_point3(m.positions[v as usize]).distance(o)).sum::<f32>() / vs.len().max(1) as f32;
			shape(m, c, &a.soft, |p, w, _| p.lerp(o + (p - o).normalize_or(Vec3::Z) * r, a.factor * w))
		})
	})
	.keys(&["edit:Shift+Alt+S"])
	.menu(m)
	.drag(Drag::Factor("factor"))
	.poll(in_edit_mode);
	r.add::<Shear, _, _>("mesh.shear", "Shear", "Slant the selection.", |s, a| {
		edit_flat(s, |m, c| {
			let ax = axes(m, c, &a.orientation)?;
			let (x, z) = (ax.col(attrs::axis(&a.axis)?), ax.col(attrs::axis(&a.axis_ortho)?));
			let o = a.center.map_or_else(|| center(m, c, &c.tools.pivot, &selected(m)), v3);
			let k = a.angle.clamp(-89.9, 89.9).to_radians().tan();
			shape(m, c, &a.soft, |p, w, _| p + x * ((p - o).dot(z) * k * w))
		})
	})
	.keys(&["edit:Shift+Ctrl+Alt+S"])
	.menu(m)
	.drag(Drag::Angle("angle"))
	.poll(in_edit_mode);
	r.add::<Bend, _, _>("mesh.bend", "Bend", "Bend the selection into an arc.", |s, a| {
		edit_flat(s, |m, c| {
			let (x, z) = (attrs::axis(&a.axis)?, attrs::axis(&a.about)?);
			if x == z {
				bail!("the axis that is bent and the one it is bent about must differ");
			}
			let y = 3 - x - z;
			let o = a.center.map_or_else(|| center(m, c, &c.tools.pivot, &selected(m)), v3);
			let vs = selected(m);
			let (lo, hi) = vs.iter().map(|&v| c.world.transform_point3(m.positions[v as usize])[x]).fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p), b.max(p)));
			let k = a.angle.to_radians() / (hi - lo).max(1e-20);
			shape(m, c, &Soft { proportional: Some(false), ..Default::default() }, |p, _, _| {
				if k.abs() < 1e-9 {
					return p;
				}
				let (s, h) = ((p[x] - o[x]) * k, p[y] - o[y] - 1.0 / k);
				let mut q = p;
				q[x] = o[x] - h * s.sin();
				q[y] = o[y] + 1.0 / k + h * s.cos();
				q
			})
		})
	})
	.keys(&["edit:Shift+W"])
	.menu(m)
	.drag(Drag::Angle("angle"))
	.poll(in_edit_mode);
	r.add::<Warp, _, _>("mesh.warp", "Warp", "Wrap the selection round a point: its width along X becomes an angle.", |s, a| {
		edit_flat(s, |m, c| {
			let vs = selected(m);
			let o = a.center.map_or_else(|| c.world.transform_point3(c.cursor), v3);
			let (lo, hi) = vs.iter().map(|&v| c.world.transform_point3(m.positions[v as usize]).x).fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p), b.max(p)));
			let (k, off) = (a.warp_angle.to_radians() / (hi - lo).max(1e-20), a.offset_angle.to_radians());
			shape(m, c, &Soft { proportional: Some(false), ..Default::default() }, |p, _, _| {
				let w = (p.x - (lo + hi) * 0.5) * k + off;
				let r = p.y - o.y;
				Vec3::new(o.x + w.sin() * r, o.y + w.cos() * r, p.z)
			})
		})
	})
	.menu(m)
	.drag(Drag::Angle("warp_angle"))
	.poll(in_edit_mode);
	r.add::<Randomize, _, _>("mesh.randomize", "Randomize", "Move the selected vertices by chance.", |s, a| {
		edit_flat(s, |m, c| {
			let n = normals::vertex_normals(m);
			let nm = Mat3::from_mat4(c.world).inverse().transpose();
			shape(m, c, &Soft { proportional: Some(false), ..Default::default() }, |p, _, v| {
				let mut r = crate::testing::Rng(a.seed.wrapping_mul(0x9e37) ^ (v as u64) << 20);
				let d = r.v3().normalize_or(Vec3::Z);
				let len = a.offset * (a.uniform + (1.0 - a.uniform) * r.f());
				p + d.lerp((nm * n[v as usize]).normalize_or_zero() * (r.f() * 2.0 - 1.0).signum(), a.normal.clamp(0.0, 1.0)) * len
			})
		})
	})
	.menu(m)
	.drag(Drag::Length("offset"))
	.poll(in_edit_mode);
	r.add::<Smooth, _, _>("mesh.smooth", "Smooth Vertices", "Move the selected vertices towards the middle of their neighbours.", |s, a| {
		edit_flat(s, |m, c| {
			let vs = selected(m);
			some(&vs, "vertex")?;
			let mut on = vec![0.0f32; m.verts()];
			vs.iter().for_each(|&v| on[v as usize] = a.factor);
			let mut p = m.positions.to_vec();
			relax::smooth(&mut p, &Links::new(m.verts(), &m.edges), &|v| on[v], Vec3::from([a.xaxis, a.yaxis, a.zaxis].map(|x| x as u8 as f32)), a.repeat.min(10_000));
			Ok(json!({ "moved": place(m, c, vs.iter().map(|&v| (v, p[v as usize])).collect(), None) }))
		})
	})
	.menu("Mesh/Vertex")
	.drag(Drag::Factor("factor"))
	.wheel("repeat")
	.poll(in_edit_mode);
	r.add::<Laplacian, _, _>("mesh.laplacian_smooth", "Laplacian Smooth Vertices", "Smooth the selection by curvature: noise goes, the shape stays.", |s, a| {
		edit_flat(s, |m, c| {
			let vs = selected(m);
			some(&vs, "vertex")?;
			let mut on = vec![0.0f32; m.verts()];
			vs.iter().for_each(|&v| on[v as usize] = 1.0);
			let all = vs.len() == m.verts();
			let w = |v: usize| on[v];
			let mut p = m.positions.to_vec();
			let ok = relax::flow(m, &mut p, &relax::Flow { lambda: a.lambda_factor, border: a.lambda_border, repeat: a.repeat.min(1000), keep_volume: a.preserve_volume, axes: Vec3::from([a.xaxis, a.yaxis, a.zaxis].map(|x| x as u8 as f32)), weight: if all { None } else { Some(&w) } });
			if !ok {
				bail!("the mesh is too broken for this kind of smoothing; try mesh.smooth or merge vertices by distance first");
			}
			Ok(json!({ "moved": place(m, c, vs.iter().map(|&v| (v, p[v as usize])).collect(), None) }))
		})
	})
	.menu("Mesh/Vertex")
	.drag(Drag::Factor("lambda_factor"))
	.poll(in_edit_mode);
	r.add::<Flatten, _, _>("mesh.flatten", "Flatten", "Move the selected vertices into one plane.", |s, a| edit_flat(s, |m, c| flatten(m, c, &a))).menu(m).drag(Drag::Factor("factor")).poll(in_edit_mode);
	r.add::<Circle, _, _>("mesh.to_circle", "To Circle", "Make circles out of the selected edge loops, or of the borders of selected faces.", |s, a| edit_flat(s, |m, c| to_circle(m, c, &a))).menu(m).drag(Drag::Factor("factor")).poll(in_edit_mode);
	r.add::<Straighten, _, _>("mesh.straighten", "Straighten", "Put every selected row of edges onto the line between its ends.", |s, a| edit_flat(s, |m, c| straighten(m, c, &a, false))).menu(m).drag(Drag::Factor("factor")).poll(in_edit_mode);
	r.add::<Straighten, _, _>("mesh.space_evenly", "Space Evenly", "Spread the vertices of every selected row of edges evenly along it.", |s, a| edit_flat(s, |m, c| straighten(m, c, &a, true))).menu(m).drag(Drag::Factor("factor")).poll(in_edit_mode);
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{prim, testing::*};
	#[test]
	fn moving_and_turning() {
		let mut s = session(&zoo()[0]);
		let o = s.active_mesh().unwrap().0;
		s.doc.objects.get_mut(o).unwrap().scale = Vec3::splat(2.0);
		run(&mut s, "mesh.transform", json!({ "translate": [2, 0, 0] }));
		let m = mesh(&s);
		assert!((m.bounds().unwrap().0 - Vec3::new(0.0, -1.0, -1.0)).length() < 1e-5);
		// shape keys went along
		assert!((m.shape_keys[1].positions[0] - m.positions[0] - Vec3::Z).length() < 1e-5);
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "mesh.transform", json!({ "axis": [0, 0, 1], "angle": 45, "scale": [1, 1, 0.5] }));
		assert!((volume(&mesh(&s)) - 4.0).abs() < 1e-5 && (mesh(&s).bounds().unwrap().1.x - 2f32.sqrt()).abs() < 1e-5);
		// every face shrinks for itself
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "mesh.edge_split", json!({}));
		run(&mut s, "mesh.transform", json!({ "scale": [0.5, 0.5, 0.5], "pivot": "individual" }));
		assert!((area(&mesh(&s)) - 6.0).abs() < 1e-5 && (mesh(&s).bounds().unwrap().1.x - 1.0).abs() < 1e-5);
	}
	#[test]
	fn soft_and_mirrored() {
		let g = prim::grid(2.0, 10, 10);
		let mid = (0..g.verts()).find(|&v| g.positions[v].length() < 1e-5).unwrap();
		for connected in [false, true] {
			for f in ["smooth", "sphere", "root", "inverse_square", "sharp", "linear", "constant", "random"] {
				let mut s = session(&g);
				run(&mut s, "mesh.select", json!({ "verts": [mid] }));
				let r = run(&mut s, "mesh.transform", json!({ "translate": [0, 0, 1], "proportional": true, "size": 0.5, "falloff": f, "connected": connected }));
				let m = mesh(&s);
				assert!(m.positions[mid].z == 1.0 && r["moved"].as_u64().unwrap() > 8 && m.positions[0].z == 0.0, "{f} {r}");
				assert!(m.positions.iter().all(|p| p.z >= 0.0 && p.z <= 1.0));
			}
		}
		let c = prim::cube(2.0);
		let mut s = session(&c);
		run(&mut s, "mesh.select", json!({ "verts": [(0..8).find(|&v| c.positions[v] == Vec3::ONE).unwrap()] }));
		s.doc.active_scene_mut().tools.mirror_x = true;
		assert_eq!(run(&mut s, "mesh.transform", json!({ "translate": [0.5, 0, 0] }))["moved"], 2);
		let b = mesh(&s).bounds().unwrap();
		assert_eq!((b.0.x, b.1.x), (-1.5, 1.5));
		// what meets grows together
		let mut s = session(&prim::cube(2.0));
		s.doc.active_scene_mut().tools.auto_merge = true;
		let top: Vec<usize> = (0..8).filter(|&v| c.positions[v].z > 0.0).collect();
		run(&mut s, "mesh.select", json!({ "verts": top }));
		run(&mut s, "mesh.transform", json!({ "translate": [0, 0, -2] }));
		assert_eq!(mesh(&s).verts(), 4);
	}
	#[test]
	fn shapes() {
		let mut s = session(&crate::subdiv::catmull_clark(&prim::cube(2.0), 3, &crate::subdiv::Options { smooth: false, ..Default::default() }));
		run(&mut s, "mesh.to_sphere", json!({}));
		let r = mesh(&s).positions[0].length();
		assert!(mesh(&s).positions.iter().all(|p| (p.length() - r).abs() < 1e-5));
		run(&mut s, "mesh.shrink_fatten", json!({ "offset": 0.5 }));
		assert!(mesh(&s).positions.iter().all(|p| (p.length() - r - 0.5).abs() < 0.02));
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "mesh.shrink_fatten", json!({ "offset": 0.5, "even": true }));
		assert!((volume(&mesh(&s)) - 27.0).abs() < 1e-4);
		run(&mut s, "mesh.shear", json!({ "angle": 45 }));
		assert!((volume(&mesh(&s)) - 27.0).abs() < 1e-4 && (mesh(&s).bounds().unwrap().1.x - 3.0).abs() < 1e-4);
		// a long bar becomes a closed ring
		let mut bar = prim::grid(2.0, 64, 1);
		bar.positions.make_mut().iter_mut().for_each(|p| *p = Vec3::new(p.x * std::f32::consts::PI, 0.0, p.y));
		let mut s = session(&bar);
		run(&mut s, "mesh.bend", json!({ "angle": 360 }));
		let q = mesh(&s).positions;
		let ends: Vec<Vec3> = (0..bar.verts()).filter(|&v| bar.positions[v].x.abs() > 3.1 && bar.positions[v].z > 0.0).map(|v| q[v]).collect();
		assert!(ends[0].distance(ends[1]) < 1e-3, "{ends:?}");
		let mut s = session(&prim::circle(1.0, 16, false));
		run(&mut s, "mesh.randomize", json!({ "offset": 0.2 }));
		run(&mut s, "mesh.to_circle", json!({ "radius": 2.0 }));
		let m = mesh(&s);
		let c = mean(m.positions.iter().copied());
		assert!(m.positions.iter().all(|p| (p.distance(c) - 2.0).abs() < 1e-4));
		let (_, n) = best_plane(&[Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::X + Vec3::Y * 0.3]);
		assert!(n.z.abs() > 0.99999);
	}
	#[test]
	fn all_shapes_on_all_meshes() {
		for m in zoo() {
			for (id, p) in [
				("mesh.transform", json!({ "rotate": [10, 20, 30], "proportional": true, "size": 0.4, "mirror": [true, false, false], "correct_uv": true })),
				("mesh.transform", json!({ "translate": [0.13, 0, 0], "snap": 0.1 })),
				("mesh.push_pull", json!({ "offset": 0.1 })),
				("mesh.warp", json!({ "warp_angle": 90 })),
				("mesh.bend", json!({ "angle": 45 })),
				("mesh.randomize", json!({ "normal": 0.5 })),
				("mesh.smooth", json!({ "repeat": 5 })),
				("mesh.laplacian_smooth", json!({ "repeat": 2, "lambda_border": 0.5 })),
				("mesh.flatten", json!({})),
				("mesh.flatten", json!({ "axis": "normal" })),
				("mesh.straighten", json!({})),
				("mesh.space_evenly", json!({})),
				("mesh.to_circle", json!({})),
			] {
				let mut s = session(&m);
				run(&mut s, "mesh.select_random", json!({ "ratio": 0.5 }));
				let before = mesh(&s);
				if try_run(&mut s, id, p.clone()) {
					let a = mesh(&s);
					assert_eq!((a.verts(), a.faces()), (before.verts(), before.faces()));
					assert!(a.positions.iter().all(|p| p.is_finite()), "{id} {p} {}", m.name);
					assert!(a.attrs.len() == before.attrs.len(), "{id} {p}");
				}
			}
		}
	}
}
