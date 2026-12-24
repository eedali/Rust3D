//! Taking away, joining and re-cutting what is there: delete, dissolve, merge, triangulate, tris to quads, repairs.
use super::{Ctx, Elem, edit, edit_flat, in_edit_mode, select, select_mode, some};
use crate::flat;
use crate::topo::{NIL, Src, Topo};
use anyhow::{Result, bail};
use glam::Vec3;
use r3d_core::{Domain, Drag, EarClip, NoParams, ReflectEnum, Registry, attr, newell};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value as Json, json};
use std::collections::BinaryHeap;

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Delete {
	/// The kind that is being selected
	#[default]
	Auto,
	Verts,
	Edges,
	Faces,
	/// Edges and faces, vertices stay
	EdgesFaces,
	/// Faces only, edges and vertices stay
	OnlyFaces,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Merge {
	#[default]
	Center,
	Cursor,
	/// Vertex that was selected first
	First,
	/// Vertex that was selected last
	Last,
	/// Every connected part for itself
	Collapse,
	/// Vertices that are near each other
	Distance,
}
params! {
	pub struct DeleteBy {
		/// What to delete
		kind: Delete,
	}
	pub struct Dissolve {
		/// Also remove vertices left with two edges
		use_verts: bool = true,
	}
	pub struct Limited {
		/// Degrees; flatter edges and straighter corners go
		angle: f32 = 5.0,
		/// Also thin out the border
		boundaries: bool,
		/// What always stays: any of normal, material, seam, sharp, uv
		delimit: Vec<String>,
	}
	pub struct MergeBy {
		/// Where the vertices go
		kind: Merge,
		/// For kind distance: how near they have to be
		distance: f32 = 0.0001,
	}
	pub struct Near {
		/// Vertices nearer than this become one
		distance: f32 = 0.0001,
		/// Also merge with vertices that are not selected
		unselected: bool,
	}
	pub struct Tris {
		/// beauty, fixed, fixed_alternate, shortest or longest diagonal
		quad_method: String = "beauty".into(),
		/// beauty or clip
		ngon_method: String = "beauty".into(),
		/// Only faces with at least this many corners
		min_vertices: u32 = 4,
	}
	pub struct ToQuads {
		/// Degrees between the two triangles
		face_threshold: f32 = 40.0,
		/// Degrees a corner may be off a right angle
		shape_threshold: f32 = 40.0,
		/// Never join across: any of uv, material, seam, sharp
		delimit: Vec<String>,
	}
	pub struct Turn {
		/// Counter-clockwise
		ccw: bool,
	}
	pub struct Small {
		/// Shorter edges and flatter triangles go
		threshold: f32 = 0.0001,
	}
	pub struct Loose {
		/// Vertices without edges
		verts: bool = true,
		/// Edges without faces
		edges: bool = true,
		/// Faces that touch no other
		faces: bool,
	}
	pub struct Holes {
		/// Largest number of edges round a hole; 0 = any
		sides: u32,
	}
	pub struct Planar {
		/// 1 = flat at once
		factor: f32 = 1.0,
		/// Rounds; neighbouring faces pull at each other
		repeat: u32 = 1,
	}
	pub struct Split {
		/// Degrees a face may be bent
		angle: f32 = 5.0,
	}
}

pub fn delete(t: &mut Topo, kind: Delete, mode: Elem) {
	let kind = match (kind, mode) {
		(Delete::Auto, Elem::Vert) => Delete::Verts,
		(Delete::Auto, Elem::Edge) => Delete::Edges,
		(Delete::Auto, Elem::Face) => Delete::Faces,
		(k, _) => k,
	};
	match kind {
		Delete::Verts | Delete::Auto => {

			t.sel_verts().into_iter().for_each(|v| t.kill_vert(v));

		}
		Delete::Edges => {
			let es = t.sel_edges();
			let vs: Vec<u32> = es.iter().flat_map(|&e| t.ev[e as usize]).collect();
			es.iter().for_each(|&e| t.kill_edge(e));
			vs.into_iter().for_each(|v| if t.v_ok(v) && t.valence(v) == 0 { t.kill_vert(v) });
		}
		Delete::Faces => {
			let f = t.sel_faces();
			t.drop_faces(&f);
		}
		Delete::EdgesFaces => {
			t.sel_edges().into_iter().for_each(|e| t.kill_edge(e));
			t.sel_faces().into_iter().for_each(|f| t.kill_face(f));
		}
		Delete::OnlyFaces => t.sel_faces().into_iter().for_each(|f| t.kill_face(f)),
	}
}

/// Make as few faces as possible of a connected group: one, unless it has holes or touches itself.
pub fn join_group(t: &mut Topo, group: Vec<u32>, out: &mut Vec<u32>) {
	if group.len() < 2 {
		out.extend(group);
		return;
	}
	if let Some(f) = t.join_faces(&group) {
		out.push(f);
		return;
	}
	// halves of something with a hole have none
	let c: Vec<Vec3> = group.iter().map(|&f| t.face_center(f)).collect();
	let (lo, hi) = c.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(*p), b.max(*p)));
	let d = hi - lo;
	let k = (0..3).max_by(|&a, &b| d[a].total_cmp(&d[b])).unwrap();
	let mut order: Vec<usize> = (0..group.len()).collect();
	order.sort_by(|&a, &b| c[a][k].total_cmp(&c[b][k]));
	let (a, b) = order.split_at(group.len() / 2);
	for half in [a, b] {
		let mut left: FxHashSet<u32> = half.iter().map(|&i| group[i]).collect();
		for &i in half {
			let f = group[i];
			if !left.remove(&f) {
				continue;
			}
			let mut part = vec![f];
			let mut j = 0;
			while j < part.len() {
				for e in t.face_edges(part[j]).to_vec() {
					for g in t.faces_of(e).collect::<Vec<_>>() {
						if left.remove(&g) {
							part.push(g);
						}
					}
				}
				j += 1;
			}
			join_group(t, part, out);
		}
	}
}

fn root(r: &mut [u32], mut i: u32) -> u32 {
	while r[i as usize] != i {
		r[i as usize] = r[r[i as usize] as usize];
		i = r[i as usize];
	}
	i
}
/// Does an edge have to stay?
pub fn delimiter<'a>(t: &'a Topo, by: &[String]) -> Result<Box<dyn Fn(&Topo, u32) -> bool + 'a>> {
	let has = |n: &str| by.iter().any(|x| x == n);
	if let Some(x) = by.iter().find(|x| !["normal", "material", "seam", "sharp", "uv"].contains(&x.as_str())) {
		bail!("cannot delimit by '{x}'; use normal, material, seam, sharp or uv");
	}
	let (normal, material, seam, sharp) = (has("normal"), has("material"), has("seam"), has("sharp"));
	let uv = if has("uv") { t.uv_names() } else { Vec::new() };
	Ok(Box::new(move |t: &Topo, e: u32| {
		(seam && t.bool(attr::SEAM, Domain::Edge, e))
			|| (sharp && t.bool(attr::SHARP_EDGE, Domain::Edge, e))
			|| t.pair(e).is_some_and(|(a, b)| {
				(normal && t.cv[a as usize] == t.cv[b as usize]) || (material && t.int(attr::MATERIAL, Domain::Face, t.cf[a as usize]) != t.int(attr::MATERIAL, Domain::Face, t.cf[b as usize]))
			})
			|| uv.iter().any(|m| select::uv_split(t, e, m))
	}))
}
/// Join faces that lie nearly in one plane, flattest edges first.
pub fn join_flat_where(t: &mut Topo, faces: &[u32], angle: f32, stay: &dyn Fn(&Topo, u32) -> bool) -> Vec<u32> {
	let mut on = vec![false; t.len(Domain::Face)];
	faces.iter().for_each(|&f| on[f as usize] = true);
	let cos = angle.cos();
	let mut es: Vec<u32> = faces.iter().flat_map(|&f| t.face_edges(f)).copied().collect();
	es.sort_unstable();
	es.dedup();
	let nor: FxHashMap<u32, Vec3> = faces.iter().map(|&f| (f, newell(t.face_verts(f).iter().map(|&v| t.co[v as usize])))).collect();
	let mut l: Vec<(f32, u32, u32)> = es
		.into_iter()
		.filter_map(|e| {
			let (a, b) = t.pair(e)?;
			let (f, g) = (t.cf[a as usize], t.cf[b as usize]);
			if f == g || !on[f as usize] || !on[g as usize] || t.cv[a as usize] == t.cv[b as usize] || stay(t, e) {
				return None;
			}
			let d = nor[&f].normalize_or_zero().dot(nor[&g].normalize_or_zero());
			(d >= cos).then_some((1.0 - d, f, g))
		})
		.collect();
	l.sort_by(|a, b| a.0.total_cmp(&b.0));
	let mut r: Vec<u32> = (0..t.len(Domain::Face) as u32).collect();
	let mut sum: Vec<Vec3> = vec![Vec3::ZERO; r.len()];
	faces.iter().for_each(|&f| sum[f as usize] = nor[&f]);
	for (_, f, g) in l {
		let (a, b) = (root(&mut r, f), root(&mut r, g));
		if a != b && sum[a as usize].normalize_or_zero().dot(sum[b as usize].normalize_or_zero()) >= cos {
			let (a, b) = (a.min(b), a.max(b));
			r[b as usize] = a;
			sum[a as usize] = sum[a as usize] + sum[b as usize];
		}
	}
	let mut groups: FxHashMap<u32, Vec<u32>> = Default::default();
	let mut order = Vec::new();
	for &f in faces {
		let k = root(&mut r, f);
		groups.entry(k).or_insert_with(|| {
			order.push(k);
			Vec::new()
		}).push(f);
	}
	let mut out = Vec::new();
	for k in order {
		join_group(t, groups.remove(&k).unwrap(), &mut out);
	}
	out
}
pub fn join_flat(t: &mut Topo, faces: &[u32], angle: f32) -> Vec<u32> {
	join_flat_where(t, faces, angle, &|_, _| false)
}
/// Remove flat edges, then vertices on straight lines.
pub fn limited(t: &mut Topo, faces: &[u32], verts: &[u32], angle: f32, boundaries: bool, stay: &dyn Fn(&Topo, u32) -> bool) {
	join_flat_where(t, faces, angle, stay);
	let cos = angle.cos();
	for &v in verts {
		if !t.v_ok(v) || t.valence(v) != 2 {
			continue;
		}
		let e: Vec<u32> = t.edges_of(v).collect();
		if e.iter().any(|&e| t.sides(e) < 2) && !boundaries {
			continue;
		}
		let d = [0, 1].map(|i| (t.co[t.other(e[i], v) as usize] - t.co[v as usize]).normalize_or_zero());
		if -d[0].dot(d[1]) >= cos && stay(t, e[0]) == stay(t, e[1]) {
			t.dissolve_two(v);
		}
	}
}

fn dissolve_verts(t: &mut Topo, vs: &[u32]) -> usize {
	let mut n = 0;
	for &v in vs {
		if !t.v_ok(v) {
			continue;
		}
		let mut fs: Vec<u32> = t.corners_at(v).map(|c| t.cf[c as usize]).collect();
		fs.sort_unstable();
		fs.dedup();
		if fs.is_empty() {
			if t.valence(v) != 2 || !t.dissolve_two(v) {
				t.kill_vert(v);
			}
			n += 1;
			continue;
		}
		if fs.len() > 1 && t.join_faces(&fs).is_none() {
			continue;
		}
		if t.v_ok(v) && !t.dissolve_two(v) {
			// a triangle without one of its corners is nothing
			if t.valence(v) == 2 && t.corners_at(v).all(|c| t.size(t.cf[c as usize]) == 3) {
				t.kill_vert(v);
			} else {
				continue;
			}
		}
		n += 1;
	}
	n
}
fn dissolve_edges(t: &mut Topo, es: &[u32], verts: bool) -> usize {
	let mut n = 0;
	let vs: Vec<u32> = es.iter().flat_map(|&e| t.ev[e as usize]).collect();
	for &e in es {
		if !t.e_ok(e) {
			n += 1;
			continue;
		}
		let Some((a, b)) = t.pair(e) else { continue };
		let (f, g) = (t.cf[a as usize], t.cf[b as usize]);
		n += (f != g && t.join_faces(&[f, g]).is_some()) as usize;
	}
	if verts {
		let mut once = FxHashSet::default();
		for v in vs {
			if once.insert(v) && t.v_ok(v) && t.valence(v) == 2 && t.corners_at(v).next().is_some() {
				t.dissolve_two(v);
			}
		}
	}
	n
}
fn dissolve_faces(t: &mut Topo, fs: &[u32], verts: bool) -> usize {
	let vs: Vec<u32> = if verts { fs.iter().flat_map(|&f| t.face_verts(f).to_vec()).collect() } else { Vec::new() };
	let mut seen = vec![true; t.len(Domain::Face)];
	fs.iter().for_each(|&f| seen[f as usize] = false);
	let mut out = Vec::new();
	for &f in fs {
		if !seen[f as usize] {
			let g = t.flood(f, &mut seen, &|_| false);
			join_group(t, g, &mut out);
		}
	}
	for v in vs {
		if t.v_ok(v) && t.valence(v) == 2 {
			t.dissolve_two(v);
		}
	}
	out.iter().for_each(|&f| t.select_face(f));
	fs.len() - out.len()
}

/// Weld connected groups of the selected vertices, each to its middle.
pub fn collapse(t: &mut Topo, es: &[u32]) -> usize {
	let mut id: FxHashMap<u32, u32> = Default::default();
	fn find(id: &mut FxHashMap<u32, u32>, v: u32) -> u32 {
		let p = *id.entry(v).or_insert(v);
		if p == v {
			return v;
		}
		let r = find(id, p);
		id.insert(v, r);
		r
	}
	for &e in es {
		let [a, b] = t.ev[e as usize];
		let (a, b) = (find(&mut id, a), find(&mut id, b));
		id.insert(a.max(b), a.min(b));
	}
	let mut groups: FxHashMap<u32, Vec<u32>> = Default::default();
	let mut vs: Vec<u32> = id.keys().copied().collect();
	vs.sort_unstable();
	for &v in &vs {
		let r = find(&mut id, v);
		groups.entry(r).or_default().push(v);
	}
	let mut n = 0;
	for v in vs {
		if let Some(g) = groups.remove(&v) {
			let c = g.iter().map(|&v| t.co[v as usize]).sum::<Vec3>() / g.len() as f32;
			g[1..].iter().for_each(|&x| t.weld(x, g[0]));
			if t.v_ok(g[0]) {
				t.set_co(g[0], c);
			}
			n += g.len() - 1;
		}
	}
	n
}

fn merge(t: &mut Topo, c: &Ctx, a: &MergeBy) -> Result<usize> {
	let vs = t.sel_verts();
	some(&vs, "vertex")?;
	if a.kind == Merge::Collapse {
		let e = t.sel_edges();
		some(&e, "edge")?;
		return Ok(collapse(t, &e));
	}
	let order = select::picked(t, Elem::Vert);
	let mean = vs.iter().map(|&v| t.co[v as usize]).sum::<Vec3>() / vs.len() as f32;
	let (to, p) = match a.kind {
		Merge::Cursor => (vs[0], c.cursor),
		Merge::First | Merge::Last => {
			let Some(&v) = (if a.kind == Merge::First { order.first() } else { order.last() }) else { bail!("no vertex was selected on its own; use kind center") };
			(v, t.co[v as usize])
		}
		_ => (vs[0], mean),
	};
	for &v in &vs {
		t.weld(v, to);
	}
	t.set_co(to, p);
	t.clear_selection();
	t.vsel[to as usize] = 1;
	Ok(vs.len() - 1)
}

/// The shorter diagonal is not always the better one: 0 or 1 for the diagonal from corner 0 or 1.
pub fn diagonal(p: [Vec3; 4], how: &str) -> usize {
	let [a, b, c, d] = p;
	let (ac, bd) = (a.distance(c), b.distance(d));
	match how {
		"fixed" => 0,
		"fixed_alternate" => 1,
		"shortest" => (ac > bd) as usize,
		"longest" => (ac < bd) as usize,
		_ => {
			// both triangles as full as they can be, and none turned over
			let n = (c - a).cross(d - b);
			let full = |a: Vec3, b: Vec3, c: Vec3| {
				let k = (b - a).cross(c - a);
				let s = a.distance_squared(b) + b.distance_squared(c) + c.distance_squared(a);
				k.length() * k.dot(n).signum() / s.max(1e-30)
			};
			(full(a, b, c).min(full(a, c, d)) < full(a, b, d).min(full(b, c, d)) - 1e-6) as usize
		}
	}
}
/// Cut faces into triangles. Returns all of them.
pub fn triangulate(t: &mut Topo, faces: &[u32], quad: &str, ngon: &str) -> Vec<u32> {
	let mut out = Vec::with_capacity(faces.len() * 2);
	let mut ear = EarClip::default();
	for &f in faces {
		let n = t.size(f);
		if n < 4 {
			out.push(f);
			continue;
		}
		let cs: Vec<u32> = t.corners(f).collect();
		let vs = t.face_verts(f).to_vec();
		let mut l: Vec<[u32; 3]> = Vec::with_capacity(n - 2);
		if n == 4 {
			let k = diagonal([0, 1, 2, 3].map(|i| t.co[vs[i] as usize]), quad);
			l.extend(if k == 0 { [[0, 1, 2], [0, 2, 3]] } else { [[1, 2, 3], [1, 3, 0]] });
		} else {
			ear.run(vs.iter().map(|&v| t.co[v as usize]), |x| l.push(x));
		}
		let first = out.len();
		let (sel, hide) = (t.fsel[f as usize], t.fhide[f as usize]);
		for x in l {
			if let Some(g) = t.add_face(&x.map(|i| vs[i as usize]), f, |i| Src::Copy(cs[x[i] as usize])) {
				(t.fsel[g as usize], t.fhide[g as usize]) = (sel, hide);
				out.push(g);
			}
		}
		t.kill_face(f);
		if n > 4 && ngon != "clip" {
			let own = out[first..].to_vec();
			beautify(t, &own);
		}
	}
	for &f in &out {
		if t.fsel[f as usize] != 0 {
			t.select_face(f);
		}
	}
	out
}

/// Turn edges between triangles until none can be turned into a fuller pair (Lawson flips).
pub fn beautify(t: &mut Topo, faces: &[u32]) -> usize {
	let mut on: FxHashSet<u32> = faces.iter().copied().filter(|&f| t.size(f) == 3).collect();
	let mut es: Vec<u32> = on.iter().flat_map(|&f| t.face_edges(f).to_vec()).collect();
	es.sort_unstable();
	es.dedup();
	let mut n = 0;
	let limit = es.len() * 20 + 100;
	while let Some(e) = es.pop() {
		if !t.e_ok(e) || n > limit {
			continue;
		}
		let Some((a, b)) = t.pair(e) else { continue };
		let (f, g) = (t.cf[a as usize], t.cf[b as usize]);
		if f == g || !on.contains(&f) || !on.contains(&g) || t.cv[a as usize] == t.cv[b as usize] || t.size(f) != 3 || t.size(g) != 3 {
			continue;
		}
		let (x, y) = (t.cv[t.prev(a) as usize], t.cv[t.prev(b) as usize]);
		let (u, v) = (t.cv[a as usize], t.cv[b as usize]);
		let p = [u, y, v, x].map(|i| t.co[i as usize]);
		// u and v are joined now; are y and x better, and is the quad convex?
		let m = (p[2] - p[0]).cross(p[3] - p[1]);
		let turn = |a: Vec3, b: Vec3, c: Vec3| (b - a).cross(c - b).dot(m) > 1e-9 * m.length_squared();
		if x == y || !(turn(p[3], p[0], p[1]) && turn(p[1], p[2], p[3])) || t.find_edge(x, y).is_some() || diagonal(p, "beauty") == 0 {
			continue;
		}
		if t.face_normal(f).dot(t.face_normal(g)) < 0.5 {
			continue;
		}
		if let Some(k) = turn_edge(t, e, x, y) {
			for f in t.faces_of(k).collect::<Vec<_>>() {
				on.insert(f);
				es.extend(t.face_edges(f).iter().filter(|&&x| x != k));
			}
			n += 1;
		}
	}
	n
}

/// Replace the edge between two faces by one between two other vertices of them.
fn turn_edge(t: &mut Topo, e: u32, x: u32, y: u32) -> Option<u32> {
	let (a, b) = t.pair(e)?;
	let (f, g) = (t.cf[a as usize], t.cf[b as usize]);
	if t.find_edge(x, y).is_some() || f == g {
		return None;
	}
	let sel = t.fsel[f as usize] & t.fsel[g as usize];
	let j = t.join_faces(&[f, g])?;
	t.fsel[j as usize] = sel;
	let c = |t: &Topo, v: u32| t.corners(j).find(|&c| t.cv[c as usize] == v);
	let (cx, cy) = (c(t, x)?, c(t, y)?);
	t.split_face(cx, cy).map(|r| r.1)
}

/// Join pairs of triangles into quads, best looking pairs first.
pub fn to_quads(t: &mut Topo, faces: &[u32], bend: f32, shape: f32, stay: &dyn Fn(&Topo, u32) -> bool) -> usize {
	let on: FxHashSet<u32> = faces.iter().copied().filter(|&f| t.size(f) == 3).collect();
	let mut es: Vec<u32> = on.iter().flat_map(|&f| t.face_edges(f).to_vec()).collect();
	es.sort_unstable();
	es.dedup();
	let mut l: Vec<(f32, u32)> = es
		.into_iter()
		.filter_map(|e| {
			let (a, b) = t.pair(e)?;
			let (f, g) = (t.cf[a as usize], t.cf[b as usize]);
			if f == g || !on.contains(&f) || !on.contains(&g) || t.cv[a as usize] == t.cv[b as usize] || stay(t, e) {
				return None;
			}
			let turn = t.bend(e).unwrap_or(9.0).abs();
			if turn > bend + 1e-4 {
				return None;
			}
			let q = [t.cv[a as usize], t.cv[t.prev(b) as usize], t.cv[b as usize], t.cv[t.prev(a) as usize]].map(|v| t.co[v as usize]);
			let n = newell(q.iter().copied());
			let mut worst = 0.0f32;
			let mut sum = 0.0;
			for i in 0..4 {
				let (u, v) = (q[(i + 3) % 4] - q[i], q[(i + 1) % 4] - q[i]);
				if v.cross(u).dot(n) <= 0.0 {
					return None;
				}
				let off = (u.angle_between(v) - std::f32::consts::FRAC_PI_2).abs();
				worst = worst.max(off);
				sum += off;
			}
			(worst <= shape + 1e-4).then_some((worst + sum * 0.25 + turn, e))
		})
		.collect();
	l.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
	let mut n = 0;
	for (_, e) in l {
		if !t.e_ok(e) {
			continue;
		}
		let Some((a, b)) = t.pair(e) else { continue };
		let (f, g) = (t.cf[a as usize], t.cf[b as usize]);
		if t.size(f) == 3 && t.size(g) == 3 {
			let sel = t.fsel[f as usize] & t.fsel[g as usize];
			if let Some(j) = t.join_faces(&[f, g]) {
				t.fsel[j as usize] = sel;
				n += 1;
			}
		}
	}
	n
}

/// Loops of border edges, each running so that a face on it fits in.
pub fn holes(t: &Topo) -> Vec<Vec<u32>> {
	let mut seen: FxHashSet<u32> = Default::default();
	let mut out = Vec::new();
	for e in t.edges() {
		if t.sides(e) != 1 || seen.contains(&e) {
			continue;
		}
		let start = t.corners_of(e).next().unwrap();
		let mut c = start;
		let mut l = Vec::new();
		// the hole runs against its faces: from the end of this edge back to its start, then on round that vertex
		let whole = loop {
			if !seen.insert(t.ce[c as usize]) || l.len() > t.ev.len() {
				break false;
			}
			l.push(t.cv[t.next(c) as usize]);
			let mut p = t.prev(c);
			let mut turns = 0;
			while let Some((a, b)) = t.pair(t.ce[p as usize]) {
				let o = if a == p { b } else { a };
				// the other face starts here at the shared edge when both agree about the outside
				p = if t.cv[o as usize] == t.cv[c as usize] { t.prev(o) } else { NIL };
				turns += 1;
				if p == NIL || turns > 10_000 {
					break;
				}
			}
			if p == NIL || t.sides(t.ce[p as usize]) != 1 {
				break false;
			}
			c = p;
			if c == start {
				break true;
			}
		};
		if whole && l.len() > 2 {
			out.push(l);
		}
	}
	out
}
pub fn fill_holes(t: &mut Topo, sides: usize, only: &dyn Fn(&Topo, &[u32]) -> bool) -> Vec<u32> {
	let mut out = Vec::new();
	for h in holes(t) {
		if (sides == 0 || h.len() <= sides) && only(t, &h) {
			let src: Vec<Src> = h.iter().map(|&v| t.corners_at(v).next().map_or(Src::None, Src::Copy)).collect();
			let like = t.find_edge(h[0], h[1]).and_then(|e| t.faces_of(e).next()).unwrap_or(NIL);
			if let Some(f) = t.add_face(&h, like, |i| src[i]) {
				out.push(f);
			}
		}
	}
	out
}

pub fn degenerate(t: &mut Topo, faces: &[u32], edges: &[u32], th: f32) -> usize {
	let short: Vec<u32> = edges.iter().copied().filter(|&e| t.e_ok(e) && select::edge_vec(t, e).length() <= th).collect();
	let mut n = collapse(t, &short);
	// a triangle without height is a vertex lying on an edge
	for _ in 0..4 {
		let mut again = false;
		for &f in faces {
			if !t.f_ok(f) || t.size(f) != 3 {
				continue;
			}
			let c = t.corners(f).max_by(|&a, &b| t.dir(a).length().total_cmp(&t.dir(b).length())).unwrap();
			let (e, len) = (t.ce[c as usize], t.dir(c).length());
			let area = newell(t.face_verts(f).iter().map(|&v| t.co[v as usize])).length();
			if area > th * len {
				continue;
			}
			let v = t.cv[t.prev(c) as usize];
			t.kill_face(f);
			if t.faces_of(e).any(|g| t.face_verts(g).contains(&v)) {
				if t.sides(e) == 0 {
					t.kill_edge(e);
				}
			} else {
				t.split_edge_at(e, v);
			}
			n += 1;
			again = true;
		}
		if !again {
			break;
		}
	}
	n
}

pub fn register(r: &mut Registry) {
	r.add::<DeleteBy, _, _>("mesh.delete", "Delete", "Delete the selected vertices, edges or faces.", |s, a| {
		edit(s, |t, c| {
			some(&t.sel_verts(), "vertex")?;
			delete(t, a.kind, select_mode(&c.tools));
			select::forget_order(t);
			Ok(Json::Null)
		})
	})
	.keys(&["edit:X", "edit:Delete"])
	.menu("Mesh/Delete")
	.poll(in_edit_mode);
	r.add::<Dissolve, _, _>("mesh.dissolve", "Dissolve", "Remove the selected elements and let the faces around grow together.", |s, a| {
		edit(s, |t, c| {
			let n = match select_mode(&c.tools) {
				Elem::Vert => { let v = t.sel_verts(); dissolve_verts(t, some(&v, "vertex")?) }
				Elem::Edge => { let e = t.sel_edges(); dissolve_edges(t, some(&e, "edge")?, a.use_verts) }
				Elem::Face => { let f = t.sel_faces(); dissolve_faces(t, some(&f, "face")?, a.use_verts) }
			};
			Ok(json!({ "dissolved": n }))
		})
	})
	.keys(&["edit:Ctrl+X"])
	.menu("Mesh/Delete")
	.poll(in_edit_mode);
	for (id, label, kind) in [("mesh.dissolve_verts", "Dissolve Vertices", 0), ("mesh.dissolve_edges", "Dissolve Edges", 1), ("mesh.dissolve_faces", "Dissolve Faces", 2)] {
		r.add::<Dissolve, _, _>(id, label, "Remove these elements and let the faces around grow together.", move |s, a| {
			edit(s, |t, _| {
				let n = match kind {
					0 => { let v = t.sel_verts(); dissolve_verts(t, some(&v, "vertex")?) }
					1 => { let e = t.sel_edges(); dissolve_edges(t, some(&e, "edge")?, a.use_verts) }
					_ => { let f = t.sel_faces(); dissolve_faces(t, some(&f, "face")?, a.use_verts) }
				};
				Ok(json!({ "dissolved": n }))
			})
		})
		.menu("Mesh/Delete")
		.poll(in_edit_mode);
	}
	r.add::<Limited, _, _>("mesh.dissolve_limited", "Limited Dissolve", "Join selected faces that lie nearly in one plane and remove vertices on straight lines.", |s, a| {
		edit(s, |t, _| {
			let (f, v) = (t.sel_faces(), t.sel_verts());
			some(&f, "face")?;
			let look = t.clone();
			let stay = delimiter(&look, &a.delimit)?;
			let before = t.faces().count();
			limited(t, &f, &v, a.angle.to_radians(), a.boundaries, &*stay);
			Ok(json!({ "faces_removed": before - t.faces().count() }))
		})
	})
	.menu("Mesh/Delete")
	.drag(Drag::Angle("angle"))
	.poll(in_edit_mode);
	r.add::<NoParams, _, _>("mesh.collapse", "Collapse Edges & Faces", "Shrink every connected part of the selection to a point.", |s, _| {
		edit(s, |t, _| {
			let e = t.sel_edges();
			some(&e, "edge")?;
			Ok(json!({ "removed": collapse(t, &e) }))
		})
	})
	.menu("Mesh/Delete")
	.poll(in_edit_mode);
	r.add::<MergeBy, _, _>("mesh.merge", "Merge", "Make one vertex out of the selected ones.", |s, a| {
		if a.kind == Merge::Distance {
			return by_distance(s, a.distance, false);
		}
		edit(s, |t, c| Ok(json!({ "removed": merge(t, c, &a)? })))
	})
	.keys(&["edit:M"])
	.menu("Mesh/Merge")
	.poll(in_edit_mode);
	r.add::<Near, _, _>("mesh.merge_by_distance", "Merge by Distance", "Make one vertex out of selected vertices that lie close together.", |s, a| by_distance(s, a.distance, a.unselected)).menu("Mesh/Merge").drag(Drag::Length("distance")).poll(in_edit_mode);
	r.add::<Tris, _, _>("mesh.triangulate", "Triangulate Faces", "Cut the selected faces into triangles.", |s, a| {
		edit(s, |t, _| {
			let f: Vec<u32> = t.sel_faces().into_iter().filter(|&f| t.size(f) >= a.min_vertices as usize).collect();
			some(&t.sel_faces(), "face")?;
			let n = triangulate(t, &f, &a.quad_method, &a.ngon_method);

			Ok(json!({ "triangles": n.len() }))
		})
	})
	.keys(&["edit:Ctrl+T"])
	.menu("Mesh/Face")
	.poll(in_edit_mode);
	r.add::<ToQuads, _, _>("mesh.tris_to_quads", "Tris to Quads", "Join pairs of selected triangles that make a good quad.", |s, a| {
		edit(s, |t, _| {
			let f = t.sel_faces();
			some(&f, "face")?;
			let look = t.clone();
			let stay = delimiter(&look, &a.delimit)?;
			Ok(json!({ "quads": to_quads(t, &f, a.face_threshold.to_radians(), a.shape_threshold.to_radians(), &*stay) }))
		})
	})
	.keys(&["edit:Alt+J"])
	.menu("Mesh/Face")
	.poll(in_edit_mode);
	r.add::<Turn, _, _>("mesh.edge_rotate", "Rotate Edge", "Turn the selected edges inside the two faces beside them; between triangles this flips the edge.", |s, a| {
		edit(s, |t, _| {
			let es = t.sel_edges();
			some(&es, "edge")?;
			let mut new = Vec::new();
			for e in es {
				let Some((p, q)) = (if t.e_ok(e) { t.pair(e) } else { None }) else { continue };
				let step = |c: u32| if a.ccw { t.prev(c) } else { t.next(t.next(c)) };
				let (x, y) = (t.cv[step(p) as usize], t.cv[step(q) as usize]);
				new.extend(turn_edge(t, e, x, y));
			}
			if new.is_empty() {
				bail!("none of the selected edges can turn; each needs two faces and room for the new edge");
			}
			t.clear_selection();
			new.iter().for_each(|&e| if t.e_ok(e) { t.select_edge(e) });
			Ok(json!({ "turned": new.len() }))
		})
	})
	.menu("Mesh/Edge")
	.poll(in_edit_mode);
	r.add::<NoParams, _, _>("mesh.beautify", "Beautify Faces", "Turn edges between selected triangles so that the triangles become fuller.", |s, _| {
		edit(s, |t, _| {
			let f = t.sel_faces();
			some(&f, "face")?;
			Ok(json!({ "turned": beautify(t, &f) }))
		})
	})
	.menu("Mesh/Face")
	.poll(in_edit_mode);
	let m = "Mesh/Clean Up";
	r.add::<Small, _, _>("mesh.dissolve_degenerate", "Degenerate Dissolve", "Remove edges without length and faces without area.", |s, a| {
		edit(s, |t, _| {
			let (f, e) = (t.sel_faces(), t.sel_edges());
			Ok(json!({ "removed": degenerate(t, &f, &e, a.threshold) }))
		})
	})
	.menu(m)
	.poll(in_edit_mode);
	r.add::<Loose, _, _>("mesh.delete_loose", "Delete Loose", "Delete selected vertices without edges, edges without faces and, if wanted, faces without neighbours.", |s, a| {
		edit(s, |t, _| {
			let mut n = [0; 3];
			if a.faces {
				let f: Vec<u32> = t.sel_faces().into_iter().filter(|&f| t.face_edges(f).iter().all(|&e| t.sides(e) == 1)).collect();
				n[2] = f.len();
				t.drop_faces(&f);
			}
			if a.edges {
				let e: Vec<u32> = t.sel_edges().into_iter().filter(|&e| t.sides(e) == 0).collect();
				n[1] = e.len();
				e.iter().for_each(|&e| t.kill_edge(e));
			}
			if a.verts {
				let v: Vec<u32> = t.sel_verts().into_iter().filter(|&v| t.valence(v) == 0).collect();
				n[0] = v.len();
				v.iter().for_each(|&v| t.kill_vert(v));
			}
			Ok(json!({ "removed": n }))
		})
	})
	.menu(m)
	.poll(in_edit_mode);
	r.add::<Holes, _, _>("mesh.fill_holes", "Fill Holes", "Close holes whose border is selected.", |s, a| {
		edit(s, |t, _| {
			let f = fill_holes(t, a.sides as usize, &|t, h| h.iter().all(|&v| t.vsel[v as usize] != 0));
			f.iter().for_each(|&f| t.select_face(f));
			Ok(json!({ "new_faces": f.len() }))
		})
	})
	.menu(m)
	.poll(in_edit_mode);
	r.add::<Planar, _, _>("mesh.make_planar", "Make Planar Faces", "Flatten every selected face.", |s, a| {
		edit(s, |t, _| {
			let f = t.sel_faces();
			some(&f, "face")?;
			for _ in 0..a.repeat.min(10_000) {
				let mut sum: FxHashMap<u32, (Vec3, f32)> = Default::default();
				for &f in &f {
					let (n, c) = (t.face_normal(f), t.face_center(f));
					for &v in t.face_verts(f) {
						let e = sum.entry(v).or_default();
						e.0 -= n * n.dot(t.co[v as usize] - c);
						e.1 += 1.0;
					}
				}
				for (v, (d, n)) in sum {
					t.set_co(v, t.co[v as usize] + d * (a.factor / n));
				}
			}
			Ok(Json::Null)
		})
	})
	.menu(m)
	.drag(Drag::Factor("factor"))
	.poll(in_edit_mode);
	r.add::<Split, _, _>("mesh.split_nonplanar", "Split Non-Planar Faces", "Triangulate selected faces that are bent.", |s, a| {
		edit(s, |t, _| {
			let lim = (a.angle.to_radians() * 0.5).cos();
			let f: Vec<u32> = t
				.sel_faces()
				.into_iter()
				.filter(|&f| {
					let n = t.face_normal(f);
					t.size(f) > 3 && t.corners(f).any(|c| { let d = t.dir(t.prev(c)).cross(t.dir(c)); d != Vec3::ZERO && d.dot(n).abs() < lim * d.length() })
				})
				.collect();
			let n = triangulate(t, &f, "beauty", "beauty");
			Ok(json!({ "split": f.len(), "triangles": n.len() }))
		})
	})
	.menu(m)
	.poll(in_edit_mode);
	r.add::<NoParams, _, _>("mesh.split_concave", "Split Concave Faces", "Cut selected faces into convex ones.", |s, _| {
		edit(s, |t, _| {
			let f: Vec<u32> = t.sel_faces().into_iter().filter(|&f| !convex(t, f)).collect();
			for &f in &f {
				let tris = triangulate(t, &[f], "beauty", "beauty");
				merge_convex(t, tris);
			}
			Ok(json!({ "split": f.len() }))
		})
	})
	.menu(m)
	.poll(in_edit_mode);
}
fn convex(t: &Topo, f: u32) -> bool {
	let n = t.face_normal(f);
	t.corners(f).all(|c| t.dir(t.prev(c)).cross(t.dir(c)).dot(n) >= -1e-6 * t.dir(c).length_squared())
}
/// Drop inner diagonals as long as all pieces stay convex (Hertel and Mehlhorn 1983).
fn merge_convex(t: &mut Topo, tris: Vec<u32>) {
	let on: FxHashSet<u32> = tris.iter().copied().collect();
	let mut es: BinaryHeap<(u32, u32)> = tris.iter().flat_map(|&f| t.face_edges(f).to_vec()).map(|e| ((select::edge_vec(t, e).length() * 1e6) as u32, e)).collect();
	while let Some((_, e)) = es.pop() {
		let Some((a, b)) = (if t.e_ok(e) { t.pair(e) } else { None }) else { continue };
		let (f, g) = (t.cf[a as usize], t.cf[b as usize]);
		if f == g || !on.contains(&f) || !on.contains(&g) {
			continue;
		}
		let n = t.face_normal(f) + t.face_normal(g);
		let ok = |x: u32, y: u32| t.dir(t.prev(x)).cross(t.dir(t.next(y))).dot(n) >= 0.0;
		if ok(a, b) && ok(b, a) {
			t.join_faces(&[f, g]);
		}
	}
}

fn by_distance(s: &mut r3d_core::Session, dist: f32, unselected: bool) -> Result<Json> {
	edit_flat(s, |m, _| {
		let Some(sel) = m.bools(attr::SEL_VERT) else { bail!("select at least one vertex") };
		let sel: Vec<bool> = sel.iter().map(|x| *x != 0).collect();
		let map = if unselected {
			let near = crate::bvh::Points::new(&m.positions);
			let mut map = flat::near_map(&m.positions, dist, Some(&sel));
			for v in 0..map.len() {
				if sel[v]
					&& map[v] == v as u32
					&& let Some((o, _)) = near.nearest_where(m.positions[v], dist, |i| !sel[i as usize])
				{
					map[v] = o;
				}
			}
			(0..map.len()).map(|v| map[map[v] as usize]).collect()
		} else {
			flat::near_map(&m.positions, dist, Some(&sel))
		};
		let n = map.iter().enumerate().filter(|(i, v)| *i as u32 != **v).count();
		let mut out = flat::weld(m, &map);
		// welded vertices lose their picking order
		for a in [select::ORDER_VERT, select::ORDER_EDGE, select::ORDER_FACE] {
			out.attrs.remove(a);
		}
		*m = out;

		Ok(json!({ "removed": n }))
	})
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{prim, testing::*};
	#[test]
	fn away_with_it() {
		let g = prim::grid(2.0, 4, 4);
		let mid = (0..25).find(|&v| g.positions[v] == Vec3::ZERO).unwrap();
		let one = |id: &str, p: Json| {
			let mut s = session(&g);
			run(&mut s, "mesh.select", json!({ "verts": [mid] }));
			run(&mut s, id, p);
			mesh(&s)
		};
		assert_eq!((one("mesh.delete", json!({})).faces(), one("mesh.delete", json!({})).verts()), (12, 24));
		let d = one("mesh.dissolve", json!({}));
		assert!(d.faces() == 13 && (area(&d) - 4.0).abs() < 1e-6 && d.verts() == 24);
		let all = |id: &str, p: Json, m: &r3d_core::Mesh| {
			let mut s = session(m);
			run(&mut s, "mesh.face_mode", json!({}));
			run(&mut s, id, p);
			mesh(&s)
		};
		assert_eq!(all("mesh.dissolve", json!({}), &g).faces(), 1);
		assert_eq!(all("mesh.delete", json!({ "kind": "only_faces" }), &g).edges.len(), 40);
		assert_eq!(all("mesh.delete", json!({ "kind": "edges_faces" }), &g).verts(), 25);
		assert_eq!(all("mesh.delete", json!({}), &g).verts(), 0);
		assert_eq!(all("mesh.collapse", json!({}), &g).verts(), 1);
		// a finely cut cube is a cube again
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "mesh.subdivide", json!({ "cuts": 6 }));
		run(&mut s, "mesh.dissolve_limited", json!({}));
		let m = mesh(&s);
		assert!(m.faces() == 6 && m.verts() == 8 && closed(&m) && (volume(&m) - 8.0).abs() < 1e-5, "{} {}", m.faces(), m.verts());
	}
	#[test]
	fn triangles_and_back() {
		for m in [prim::torus(1.0, 0.3, 20, 10), prim::cube(2.0)] {
			let mut s = session(&m);
			run(&mut s, "mesh.triangulate", json!({}));
			assert_eq!(mesh(&s).faces(), m.faces() * 2);
			run(&mut s, "mesh.tris_to_quads", json!({}));
			assert!(mesh(&s).faces() == m.faces() && closed(&mesh(&s)));
		}
		let star: Vec<Vec3> = (0..14).map(|i| { let a = i as f32 / 14.0 * std::f32::consts::TAU; Vec3::new(a.cos(), a.sin(), 0.0) * if i % 2 == 0 { 1.0 } else { 0.4 } }).collect();
		let star = r3d_core::Mesh::from_faces("Star", star, &[(0..14).collect::<Vec<u32>>()]);
		for id in ["mesh.triangulate", "mesh.split_concave"] {
			let mut s = session(&star);
			run(&mut s, id, json!({}));
			assert!((area(&mesh(&s)) - area(&star)).abs() < 1e-5 && mesh(&s).faces() > 6);
		}
	}
	#[test]
	fn merging() {
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "mesh.edge_split", json!({}));
		assert_eq!(mesh(&s).verts(), 24);
		assert_eq!(run(&mut s, "mesh.merge_by_distance", json!({}))["removed"], 16);
		assert!(closed(&mesh(&s)));
		run(&mut s, "mesh.merge", json!({ "kind": "center" }));
		assert_eq!((mesh(&s).verts(), mesh(&s).faces()), (1, 0));
		// holes
		let mut c = prim::uv_sphere(1.0, 16, 8);
		c.name.clear();
		let mut s = session(&c);
		run(&mut s, "mesh.face_mode", json!({}));
		run(&mut s, "mesh.select", json!({ "faces": [20, 21, 60] }));
		run(&mut s, "mesh.delete", json!({}));
		assert!(!closed(&mesh(&s)));
		run(&mut s, "mesh.select_all", json!({}));
		assert_eq!(run(&mut s, "mesh.fill_holes", json!({}))["new_faces"], 2);
		assert!(closed(&mesh(&s)) && euler(&mesh(&s)) == 2);
	}
	#[test]
	fn repairs() {
		// a vertex on an edge with a flat triangle between
		let m = r3d_core::Mesh::from_faces("T", vec![Vec3::ZERO, Vec3::X * 2.0, Vec3::new(1.0, 1.0, 0.0), Vec3::X, Vec3::new(1.0, -1.0, 0.0)], &[vec![0, 1, 2], vec![0, 3, 1], vec![0, 4, 3], vec![4, 1, 3]]);
		let mut s = session(&m);
		assert_eq!(run(&mut s, "mesh.dissolve_degenerate", json!({}))["removed"], 1);
		assert!(mesh(&s).faces() == 3 && (area(&mesh(&s)) - 2.0).abs() < 1e-6);
		let mut bent = prim::plane(2.0);
		bent.positions.make_mut()[0].z = 0.5;
		let mut s = session(&bent);
		run(&mut s, "mesh.make_planar", json!({}));
		let p = mesh(&s).positions;
		assert!((p[0] - p[1]).cross(p[2] - p[1]).normalize().dot(p[3] - p[1]).abs() < 1e-5);
		let mut s = session(&bent);
		assert_eq!(run(&mut s, "mesh.split_nonplanar", json!({}))["split"], 1);
	}
	#[test]
	fn nothing_breaks() {
		for m in zoo() {
			for (seed, ratio) in [(1, 0.1), (2, 0.4), (3, 1.0)] {
				for mode in ["mesh.vertex_mode", "mesh.edge_mode", "mesh.face_mode"] {
					for (id, p) in [
						("mesh.delete", json!({})),
						("mesh.delete", json!({ "kind": "edges" })),
						("mesh.dissolve", json!({})),
						("mesh.dissolve_verts", json!({})),
						("mesh.dissolve_edges", json!({})),
						("mesh.dissolve_faces", json!({})),
						("mesh.dissolve_limited", json!({ "angle": 30, "delimit": ["seam", "uv"], "boundaries": true })),
						("mesh.collapse", json!({})),
						("mesh.merge", json!({})),
						("mesh.merge", json!({ "kind": "collapse" })),
						("mesh.merge_by_distance", json!({ "distance": 0.3, "unselected": true })),
						("mesh.triangulate", json!({})),
						("mesh.tris_to_quads", json!({})),
						("mesh.edge_rotate", json!({})),
						("mesh.edge_rotate", json!({ "ccw": true })),
						("mesh.beautify", json!({})),
						("mesh.dissolve_degenerate", json!({ "threshold": 0.1 })),
						("mesh.delete_loose", json!({ "faces": true })),
						("mesh.fill_holes", json!({})),
						("mesh.make_planar", json!({ "repeat": 3 })),
						("mesh.split_nonplanar", json!({})),
						("mesh.split_concave", json!({})),
					] {
						let mut s = session(&m);
						run(&mut s, mode, json!({}));
						run(&mut s, "mesh.select_random", json!({ "ratio": ratio, "seed": seed }));
						let before = mesh(&s);
						if try_run(&mut s, id, p) && ["mesh.triangulate", "mesh.edge_rotate", "mesh.beautify", "mesh.tris_to_quads"].contains(&id) {
							assert_eq!(euler(&before), euler(&mesh(&s)), "{id} {}", m.name);
							assert_eq!(closed(&before), closed(&mesh(&s)), "{id} {}", m.name);
						}
					}
				}
			}
		}
	}
}
