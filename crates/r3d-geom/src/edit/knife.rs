//! Cutting faces along lines drawn on them (knife) and with a plane (bisect).
use super::{edit, fill, in_edit_mode, select, some, v3};
use crate::topo::{NIL, Src, Topo};
use anyhow::bail;
use glam::{DVec3, Vec2, Vec3};
use r3d_core::{Domain, Drag, EarClip, Registry};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::json;

params! {
	pub struct Knife {
		/// Points on the surface in object space, cut one after the other
		points: Vec<[f32; 3]>,
		/// More lines like `points`, each on its own
		more: Vec<Vec<[f32; 3]>>,
		/// Cut back to the first point
		closed: bool,
		/// Points nearer than this to a vertex or an edge are put onto it
		snap: f32 = 1e-4,
		/// World direction of view the lines lie in; default: the normals of the surface
		direction: [f32; 3],
		/// World position of the eye the line is drawn from, for views in perspective; used instead of `direction`
		eye: Option<[f32; 3]>,
		/// Cut everything in the direction of view, not only the surface the points lie on
		cut_through: bool,
		/// Cut only the selected faces
		only_selected: bool,
	}
	pub struct Bisect {
		/// A point of the plane, in world space; default: the middle of the selection
		point: Option<[f32; 3]>,
		/// Normal of the plane, in world space
		normal: [f32; 3] = [0.0, 0.0, 1.0],
		/// Close the hole the cut leaves
		fill: bool,
		/// Remove the part the normal points away from
		clear_inner: bool,
		/// Remove the part the normal points to
		clear_outer: bool,
		/// Vertices nearer than this to the plane count as lying in it
		threshold: f32 = 1e-4,
	}
}

#[derive(Clone, Default)]
pub struct Options {
	pub closed: bool,
	pub snap: f32,
	/// in object space
	pub direction: Vec3,
	pub eye: Option<Vec3>,
	pub through: bool,
	pub only_selected: bool,
}
#[derive(Default)]
pub struct Made {
	pub edges: Vec<u32>,
	/// parts of the line that found no way over the surface
	pub lost: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Loc {
	V(u32),
	/// position from the first end
	E(u32, f32),
	F(u32),
}
#[derive(Clone, Copy, Debug)]
struct Stop {
	at: Loc,
	p: Vec3,
}

fn plane_axes(n: Vec3) -> impl Fn(Vec3) -> Vec2 {
	let (u, v) = n.any_orthonormal_pair();
	move |p: Vec3| Vec2::new(p.dot(u), p.dot(v))
}
pub fn in_polygon(p: Vec2, poly: &[Vec2]) -> bool {
	let mut on = false;
	for i in 0..poly.len() {
		let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
		if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
			on = !on;
		}
	}
	on
}
fn cross(a: Vec2, b: Vec2, p: Vec2, q: Vec2) -> bool {
	let s = |a: Vec2, b: Vec2, c: Vec2| (b - a).perp_dot(c - a);
	let (d1, d2, d3, d4) = (s(a, b, p), s(a, b, q), s(p, q, a), s(p, q, b));
	(d1 > 0.0) != (d2 > 0.0) && (d3 > 0.0) != (d4 > 0.0) && d1 != 0.0 && d2 != 0.0 && d3 != 0.0 && d4 != 0.0
}

/// Nearest place on the surface, put onto a vertex or an edge when it is close to one.
fn locate(t: &Topo, faces: &[u32], p: Vec3, snap: f32) -> Option<Stop> {
	let near = |f: u32| {
		let vs = t.face_verts(f);
		let q = |i: u32| t.co[vs[i as usize] as usize];
		let mut best = (f32::MAX, p);
		EarClip::default().run(vs.iter().map(|&v| t.co[v as usize]), |c| {
			let (x, _) = crate::bvh::closest_on_triangle(p, c.map(q));
			let d = x.distance_squared(p);
			if d < best.0 {
				best = (d, x);
			}
		});
		(best.0, best.1, f)
	};
	let (_, x, f) = faces.par_iter().map(|&f| near(f)).min_by(|a, b| a.0.total_cmp(&b.0))?;
	let v = t.face_verts(f).iter().copied().min_by(|&a, &b| t.co[a as usize].distance_squared(x).total_cmp(&t.co[b as usize].distance_squared(x)))?;
	if t.co[v as usize].distance(x) <= snap {
		return Some(Stop { at: Loc::V(v), p: t.co[v as usize] });
	}
	for &e in t.face_edges(f) {
		let (a, d) = (t.co[t.ev[e as usize][0] as usize], select::edge_vec(t, e));
		let s = ((x - a).dot(d) / d.length_squared().max(1e-30)).clamp(0.0, 1.0);
		if (a + d * s).distance(x) <= snap {
			return Some(Stop { at: Loc::E(e, s), p: a + d * s });
		}
	}
	Some(Stop { at: Loc::F(f), p: x })
}
fn faces_at(t: &Topo, l: Loc) -> Vec<u32> {
	match l {
		Loc::V(v) => t.corners_at(v).map(|c| t.cf[c as usize]).collect(),
		Loc::E(e, _) => t.faces_of(e).collect(),
		Loc::F(f) => vec![f],
	}
}
/// Where a plane through `o` meets the outline of a face, apart from the place `from`.
fn exits(t: &Topo, f: u32, from: Loc, o: Vec3, n: Vec3, eps: f32) -> Vec<Stop> {
	let mut out = Vec::new();
	for c in t.corners(f) {
		let (e, a, b) = (t.ce[c as usize], t.cv[c as usize], t.cv[t.next(c) as usize]);
		let (pa, pb) = (t.co[a as usize], t.co[b as usize]);
		let (da, db) = ((pa - o).dot(n), (pb - o).dot(n));
		if da.abs() <= eps {
			if from != Loc::V(a) {
				out.push(Stop { at: Loc::V(a), p: pa });
			}
		} else if db.abs() > eps && (da > 0.0) != (db > 0.0) && !matches!(from, Loc::E(x, _) if x == e) {
			let s = da / (da - db);
			let p = pa.lerp(pb, s);
			out.push(Stop { at: Loc::E(e, if t.ev[e as usize][0] == a { s } else { 1.0 - s }), p });
		}
	}
	out
}
/// Follow the surface from one place to another inside the plane through both that holds `up`.
fn trace(t: &Topo, a: Stop, b: Stop, up: Vec3, snap: f32, ok: &dyn Fn(u32) -> bool) -> (Vec<(u32, Stop, Stop)>, bool) {
	let d = b.p - a.p;
	let n = d.cross(up).normalize_or_zero();
	let mut out = Vec::new();
	if n == Vec3::ZERO {
		return (out, a.at == b.at);
	}
	let goal: FxHashSet<u32> = faces_at(t, b.at).into_iter().collect();
	let mut cur = a;
	let mut last = NIL;
	let mut seen: FxHashSet<(u32, u32)> = Default::default();
	for _ in 0..t.ev.len() + 8 {
		let near: Vec<u32> = faces_at(t, cur.at).into_iter().filter(|&f| f != last && ok(f)).collect();
		if let Some(&f) = near.iter().find(|f| goal.contains(f)) {
			out.push((f, cur, b));
			return (out, true);
		}
		if cur.at == b.at {
			return (out, true);
		}
		let mut best: Option<(f32, u32, Stop)> = None;
		for f in near {
			let e = exits(t, f, cur.at, a.p, n, snap.min(d.length() * 1e-3) * 0.5);
			let ahead = |s: &Stop| (s.p - cur.p).dot(d);
			let next = if last == NIL { e.into_iter().max_by(|x, y| ahead(x).total_cmp(&ahead(y))) } else { e.into_iter().min_by(|x, y| x.p.distance_squared(cur.p).total_cmp(&y.p.distance_squared(cur.p))) };
			if let Some(s) = next {
				let k = (s.p - cur.p).normalize_or_zero().dot(d);
				if best.is_none_or(|b| k > b.0) {
					best = Some((k, f, s));
				}
			}
		}
		let Some((k, f, s)) = best else { break };
		let key = match s.at {
			Loc::V(v) => (0, v),
			Loc::E(e, _) => (1, e),
			Loc::F(f) => (2, f),
		};
		if last == NIL && k <= 0.0 || !seen.insert(key) {
			break;
		}
		out.push((f, cur, s));
		(cur, last) = (s, f);
	}
	(out, false)
}
/// Lines through everything seen in a direction, or from an eye.
fn through(t: &Topo, faces: &[u32], a: Vec3, b: Vec3, dir: Vec3, eye: Option<Vec3>, snap: f32) -> Vec<(u32, Stop, Stop)> {
	let dir = eye.map_or(dir, |e| ((a + b) * 0.5 - e).normalize_or(dir));
	// places as they are seen: without their depth. An eye shrinks what is far, so there everything is brought to the
	// depth of the first point
	let depth = eye.map_or(1.0, |e| (a - e).dot(dir).max(1e-9));
	let seen = |p: Vec3| match eye {
		Some(e) => { let v = p - e; let k = v.dot(dir); (k > depth * 1e-6).then(|| v * (depth / k)) }
		None => Some(p - dir * p.dot(dir)),
	};
	let (Some(a2), Some(b2)) = (seen(a), seen(b)) else { return Vec::new() };
	let d = b2 - a2;
	let (len, d) = (d.length(), d.normalize_or_zero());
	let n = d.cross(dir).normalize_or_zero();
	if n == Vec3::ZERO {
		return Vec::new();
	}
	faces
		.par_iter()
		.flat_map_iter(|&f| {
			let mut l: Vec<(f32, Stop)> = exits(t, f, Loc::F(f), a, n, snap * 0.5).into_iter().filter_map(|s| Some(((seen(s.p)? - a2).dot(d), s))).filter(|x| x.0 >= -snap && x.0 <= len + snap).collect();
			let nor = t.face_normal(f);
			let o = t.face_center(f);
			let k = nor.dot(dir);
			let poly: Vec<Vec3> = t.face_verts(f).iter().map(|&v| t.co[v as usize]).collect();
			let flat = plane_axes(nor);
			let flat_poly: Vec<Vec2> = poly.iter().map(|p| flat(*p)).collect();
			// seen from the side the face is a line that is crossed at one point: cut it along the view
			if k.abs() < 1e-6 && eye.is_none() {
				if nor.cross(n).length() < 1e-4 {
					return Vec::new().into_iter();
				}
				l.sort_by(|x, y| x.1.p.dot(dir).total_cmp(&y.1.p.dot(dir)));
				return l.windows(2).filter(|w| in_polygon(flat((w[0].1.p + w[1].1.p) * 0.5), &flat_poly)).map(|w| (f, w[0].1, w[1].1)).collect::<Vec<_>>().into_iter();
			}
			// ends of the line inside the face
			for (p, s) in [(a, 0.0), (b, len)] {
				let way = eye.map_or(dir, |e| (p - e).normalize_or(dir));
				let q = p + way * ((o - p).dot(nor) / way.dot(nor));
				if q.is_finite() && seen(q).is_some() && in_polygon(flat(q), &flat_poly) && l.iter().all(|x| (x.0 - s).abs() > snap) {
					l.push((s, Stop { at: Loc::F(f), p: q }));
				}
			}
			l.sort_by(|x, y| x.0.total_cmp(&y.0));
			let mut out = Vec::new();
			for w in l.windows(2) {
				if in_polygon(flat((w[0].1.p + w[1].1.p) * 0.5), &flat_poly) {
					out.push((f, w[0].1, w[1].1));
				}
			}
			out.into_iter()
		})
		.collect()
}

/// Cut faces along lines over the surface.
pub fn cut(t: &mut Topo, lines: &[Vec<Vec3>], o: &Options) -> Made {
	let faces: Vec<u32> = t.faces().filter(|&f| t.fhide[f as usize] == 0 && (!o.only_selected || t.fsel[f as usize] != 0)).collect();
	let snap = o.snap.max(1e-7);
	let mut made = Made::default();
	let mut segs: Vec<(u32, Stop, Stop)> = Vec::new();
	for points in lines {
		let mut pts = points.to_vec();
		if o.closed && points.len() > 2 {
			pts.push(points[0]);
		}
		if o.through {
			for w in pts.windows(2) {
				segs.extend(through(t, &faces, w[0], w[1], o.direction.normalize_or(Vec3::Z), o.eye, snap));
			}
			continue;
		}
		let stops: Vec<Stop> = pts.iter().filter_map(|&p| locate(t, &faces, p, snap)).collect();
		let allowed: Option<FxHashSet<u32>> = o.only_selected.then(|| faces.iter().copied().collect());
		let ok = |f: u32| t.fhide[f as usize] == 0 && allowed.as_ref().is_none_or(|a| a.contains(&f));
		for w in stops.windows(2) {
			let nor = |s: Stop| faces_at(t, s.at).iter().map(|&f| t.face_normal(f)).sum::<Vec3>().normalize_or_zero();
			let up = o.eye.map(|e| (w[0].p + w[1].p) * 0.5 - e).unwrap_or(if o.direction != Vec3::ZERO { o.direction } else { nor(w[0]) + nor(w[1]) });
			let (l, done) = trace(t, w[0], w[1], up, snap, &ok);
			segs.extend(l);
			made.lost += !done as usize;
		}
	}
	made.edges = apply(t, segs, snap);
	made
}

/// Put vertices onto all places the line passes and cut the faces between them.
fn apply(t: &mut Topo, segs: Vec<(u32, Stop, Stop)>, snap: f32) -> Vec<u32> {
	let mut on_edge: FxHashMap<u32, Vec<(f32, u32)>> = Default::default();
	let mut in_face: FxHashMap<u32, Vec<(Vec3, u32)>> = Default::default();
	let mut lines: FxHashMap<u32, Vec<[u32; 2]>> = Default::default();
	let mut order = Vec::new();
	for (f, a, b) in segs {
		// along an edge there is nothing to cut
		let edge = |s: Stop, e: u32| match s.at {
			Loc::V(v) => t.ev[e as usize].contains(&v),
			Loc::E(x, _) => x == e,
			Loc::F(_) => false,
		};
		let dull = t.face_edges(f).iter().any(|&e| edge(a, e) && edge(b, e));
		let v = [a, b].map(|s| match s.at {
			Loc::V(v) => v,
			Loc::E(e, x) => {
				let len = select::edge_vec(t, e).length();
				let l = on_edge.entry(e).or_default();
				l.iter().find(|y| (y.0 - x).abs() * len <= snap).map(|y| y.1).unwrap_or_else(|| {
					let [p, q] = t.ev[e as usize];
					let v = t.add_vert_from(s.p, &[(p, 1.0 - x), (q, x)]);
					l.push((x, v));
					v
				})
			}
			Loc::F(f) => {
				let l = in_face.entry(f).or_default();
				l.iter().find(|y| y.0.distance(s.p) <= snap).map(|y| y.1).unwrap_or_else(|| {
					let w: Vec<(u32, f32)> = t.face_weights(f, s.p).into_iter().map(|(c, w)| (t.cv[c as usize], w)).collect();
					let v = t.add_vert_from(s.p, &w);
					l.push((s.p, v));
					v
				})
			}
		});
		if v[0] != v[1] && !dull {
			let l = lines.entry(f).or_insert_with(|| {
				order.push(f);
				Vec::new()
			});
			if !l.iter().any(|x| *x == v || *x == [v[1], v[0]]) {
				l.push(v);
			}
		}
	}
	let mut es: Vec<(u32, Vec<(f32, u32)>)> = on_edge.into_iter().collect();
	es.sort_by_key(|x| x.0);
	for (e, mut l) in es {
		l.sort_by(|a, b| a.0.total_cmp(&b.0));
		let b = t.ev[e as usize][1];
		let mut e = e;
		for (_, v) in l {
			t.split_edge_at(e, v);
			e = t.find_edge(v, b).unwrap();
		}
	}
	let mut out: FxHashSet<u32> = Default::default();
	let loose: Vec<u32> = in_face.values().flatten().map(|x| x.1).collect();
	for f in order {
		let mut l = lines.remove(&f).unwrap();
		uncross(t, f, &mut l, snap);
		cut_face(t, f, &l, &mut out);
	}
	for v in loose {
		if t.corners_at(v).next().is_none() {
			t.kill_vert(v);
		}
	}
	let mut out: Vec<u32> = out.into_iter().filter(|&e| t.e_ok(e)).collect();
	out.sort_unstable();
	out
}
/// Lines inside a face that cross get a common vertex.
fn uncross(t: &mut Topo, f: u32, l: &mut Vec<[u32; 2]>, snap: f32) {
	let flat = plane_axes(t.face_normal(f));
	let mut i = 0;
	while i < l.len() {
		let mut j = 0;
		while j < i {
			let ([a, b], [c, d]) = (l[i], l[j]);
			let p = |v: u32| flat(t.co[v as usize]);
			// an end that lies on the other line divides it
			let lies = |v: u32, x: u32, y: u32| {
				let (o, d) = (p(x), p(y) - p(x));
				let k = (p(v) - o).dot(d) / d.length_squared().max(1e-30);
				v != x && v != y && k > 0.0 && k < 1.0 && (o + d * k).distance(p(v)) <= snap
			};
			if let Some(v) = [a, b].into_iter().find(|&v| lies(v, c, d)) {
				l[j] = [c, v];
				l.push([v, d]);
			} else if let Some(v) = [c, d].into_iter().find(|&v| lies(v, a, b)) {
				l[i] = [a, v];
				l.push([v, b]);
			} else if a != c && a != d && b != c && b != d && cross(p(a), p(b), p(c), p(d)) {
				let (r, s) = (p(b) - p(a), p(d) - p(c));
				let k = (p(c) - p(a)).perp_dot(s) / r.perp_dot(s);
				let at = t.co[a as usize].lerp(t.co[b as usize], k);
				let near = [a, b, c, d].into_iter().find(|&v| t.co[v as usize].distance(at) <= snap);
				let v = near.unwrap_or_else(|| {
					let w: Vec<(u32, f32)> = t.face_weights(f, at).into_iter().map(|(c, w)| (t.cv[c as usize], w)).collect();
					t.add_vert_from(at, &w)
				});
				l[i] = [a, v];
				l[j] = [c, v];
				l.push([v, b]);
				l.push([v, d]);
			}
			j += 1;
		}
		l.retain(|x| x[0] != x[1]);
		i += 1;
	}
}

/// Cut one face along lines between vertices on its outline and inside it.
fn cut_face(t: &mut Topo, f: u32, lines: &[[u32; 2]], out: &mut FxHashSet<u32>) {
	let mut near: FxHashMap<u32, Vec<u32>> = Default::default();
	for &[a, b] in lines {
		near.entry(a).or_default().push(b);
		near.entry(b).or_default().push(a);
	}
	let mut pieces = vec![f];
	let rim: FxHashSet<u32> = t.face_verts(f).iter().copied().collect();
	// ends that hang inside the face cut nothing
	let mut dead: Vec<u32> = near.keys().copied().filter(|v| !rim.contains(v) && near[v].len() == 1).collect();
	while let Some(v) = dead.pop() {
		for o in near.remove(&v).unwrap_or_default() {
			if let Some(l) = near.get_mut(&o) {
				l.retain(|&x| x != v);
				if l.len() == 1 && !rim.contains(&o) {
					dead.push(o);
				}
			}
		}
	}
	let mut left: Vec<[u32; 2]> = lines.iter().copied().filter(|[a, b]| near.get(a).is_some_and(|l| l.contains(b))).collect();
	let holds = |t: &Topo, p: u32, v: u32| t.corners(p).find(|&c| t.cv[c as usize] == v);
	loop {
		// a way from the outline of a piece back to it
		let on: FxHashSet<u32> = pieces.iter().flat_map(|&p| t.face_verts(p).to_vec()).collect();
		let start = left.iter().find_map(|&[a, b]| if on.contains(&a) { Some([a, b]) } else if on.contains(&b) { Some([b, a]) } else { None });
		let Some([a, _]) = start else { break };
		// shortest way over the lines that are left, breadth first
		let mut from: FxHashMap<u32, u32> = [(a, a)].into_iter().collect();
		let mut queue = vec![a];
		let mut k = 0;
		let mut end = None;
		'walk: while k < queue.len() {
			let v = queue[k];
			k += 1;
			for l in &left {
				let n = if l[0] == v { l[1] } else if l[1] == v { l[0] } else { continue };
				if from.contains_key(&n) {
					continue;
				}
				from.insert(n, v);
				if on.contains(&n) {
					end = Some(n);
					break 'walk;
				}
				queue.push(n);
			}
		}
		let Some(end) = end else {
			// a loop that hangs on one point: a further line to the outline holds it
			let inner: Vec<u32> = queue[1..].to_vec();
			let p = pieces[piece_with(t, &pieces, inner.first().map_or(Vec3::ZERO, |&v| t.co[v as usize]))];
			let flat = plane_axes(t.face_normal(p));
			let q = |v: u32| flat(t.co[v as usize]);
			let rim = t.face_verts(p).to_vec();
			let clear = |x: u32, y: u32| !left.iter().any(|l| cross(q(x), q(y), q(l[0]), q(l[1]))) && !(0..rim.len()).any(|i| cross(q(x), q(y), q(rim[i]), q(rim[(i + 1) % rim.len()])));
			let best = inner.iter().flat_map(|&x| rim.iter().map(move |&y| (x, y))).filter(|&(x, y)| y != a && clear(x, y)).min_by(|l, r| q(l.0).distance(q(l.1)).total_cmp(&q(r.0).distance(q(r.1))));
			match best {
				Some((x, y)) => left.push([x, y]),
				None => left.retain(|l| !from.contains_key(&l[0])),
			}
			continue;
		};
		let mut path = vec![end];
		while *path.last().unwrap() != a {
			path.push(from[path.last().unwrap()]);
		}
		path.reverse();
		let used = |l: &[u32; 2], path: &[u32]| path.windows(2).any(|w| *w == [l[0], l[1]] || *w == [l[1], l[0]]);
		left.retain(|l| !used(l, &path));
		let mid = (t.co[path[0] as usize] + t.co[path[1] as usize]) * 0.5;
		let fits: Vec<(usize, u32, u32)> = (0..pieces.len()).filter_map(|i| Some((i, holds(t, pieces[i], a)?, holds(t, pieces[i], end)?))).collect();
		let inside = |i: usize| {
			let flat = plane_axes(t.face_normal(pieces[i]));
			in_polygon(flat(mid), &t.face_verts(pieces[i]).iter().map(|&v| flat(t.co[v as usize])).collect::<Vec<_>>())
		};
		let Some(&(_, ca, cb)) = fits.iter().find(|x| inside(x.0)).or(fits.first()) else { continue };
		if let Some(g) = split_path(t, ca, cb, &path[1..path.len() - 1]) {
			pieces.push(g);
			for w in path.windows(2) {
				out.extend(t.find_edge(w[0], w[1]));
			}
		}
	}
	// what is left are closed loops that touch nothing
	while let Some([a, b]) = left.pop() {
		let mut ring = vec![a, b];
		while let Some(k) = left.iter().position(|l| l.contains(ring.last().unwrap())) {
			let l = left.swap_remove(k);
			let n = if l[0] == *ring.last().unwrap() { l[1] } else { l[0] };
			if n == a {
				break;
			}
			ring.push(n);
		}
		if ring.len() < 3 {
			continue;
		}
		let i = piece_with(t, &pieces, t.co[a as usize]);
		if let Some((g, inside)) = punch(t, pieces[i], &ring) {
			pieces.extend([g, inside]);
			for i in 0..ring.len() {
				out.extend(t.find_edge(ring[i], ring[(i + 1) % ring.len()]));
			}
		}
	}
}

/// The line two triangles have in common; None when they only touch or lie in one plane.
fn common(x: &[DVec3; 3], y: &[DVec3; 3], eps: f64) -> Option<[DVec3; 2]> {
	let mut l: Vec<DVec3> = Vec::with_capacity(4);
	for (a, b) in [(x, y), (y, x)] {
		let n = (b[1] - b[0]).cross(b[2] - b[0]).try_normalize()?;
		let d = a.map(|p| { let d = n.dot(p - b[0]); if d.abs() < eps { 0.0 } else { d } });
		if d.iter().all(|d| *d == 0.0) || d.iter().all(|d| *d > 0.0) || d.iter().all(|d| *d < 0.0) {
			return None;
		}
		let inside = |p: DVec3| (0..3).all(|i| { let e = b[(i + 1) % 3] - b[i]; e.cross(p - b[i]).dot(n) >= -eps * e.length() });
		for i in 0..3 {
			let j = (i + 1) % 3;
			let p = if d[i] == 0.0 { a[i] } else if d[i] * d[j] < 0.0 { a[i] + (a[j] - a[i]) * (d[i] / (d[i] - d[j])) } else { continue };
			if inside(p) {
				l.push(p);
			}
		}
	}
	let (mut best, mut far) = (None, eps);
	for i in 0..l.len() {
		for j in 0..i {
			if l[i].distance(l[j]) > far {
				(best, far) = (Some([l[j], l[i]]), l[i].distance(l[j]));
			}
		}
	}
	best
}
/// Cut two sets of faces along the lines where they run through each other. Neither has to be closed; a line that ends
/// inside a face cuts nothing there. Returns the new edges.
pub fn run_through(t: &mut Topo, a: &[u32], b: &[u32], snap: f32) -> Vec<u32> {
	let tris = |l: &[u32]| -> Vec<(u32, [Vec3; 3])> {
		let mut out = Vec::new();
		for &f in l {
			let vs = t.face_verts(f);
			EarClip::default().run(vs.iter().map(|&v| t.co[v as usize]), |c| out.push((f, c.map(|i| t.co[vs[i as usize] as usize]))));
		}
		out
	};
	let (x, y) = (tris(a), tris(b));
	let tree = crate::bvh::Tris::new(&y.iter().map(|t| t.1).collect::<Vec<_>>());
	let eps = snap as f64 * 0.1;
	let mut found: Vec<((u32, u32), [DVec3; 2])> = x
		.par_iter()
		.flat_map_iter(|(f, p)| {
			let mut out = Vec::new();
			let pad = Vec3::splat(snap);
			tree.in_box(p[0].min(p[1]).min(p[2]) - pad, p[0].max(p[1]).max(p[2]) + pad, |k| {
				let (g, q) = &y[k as usize];
				out.extend(common(&p.map(|v| v.as_dvec3()), &q.map(|v| v.as_dvec3()), eps).map(|s| ((*f, *g), s)));
			});
			out
		})
		.collect();
	found.sort_by_key(|s| s.0);
	let flat = |f: u32| { let (n, o) = (t.face_normal(f), t.co[t.face_verts(f)[0] as usize]); t.face_verts(f).iter().all(|&v| (t.co[v as usize] - o).dot(n).abs() <= snap) };
	let mut segs = Vec::new();
	for l in found.chunk_by(|a, b| a.0 == b.0) {
		let (f, g) = l[0].0;
		let mut lines: Vec<[DVec3; 2]> = l.iter().map(|x| x.1).collect();
		if lines.len() > 1 && flat(f) && flat(g) {
			// triangles of flat faces share one line
			let o = lines[0][0];
			let far = lines.iter().max_by(|a, b| a[0].distance(a[1]).total_cmp(&b[0].distance(b[1]))).unwrap();
			let d = (far[1] - far[0]).normalize();
			let mut spans: Vec<[f64; 2]> = lines.iter().map(|l| { let k = l.map(|p| (p - o).dot(d)); [k[0].min(k[1]), k[0].max(k[1])] }).collect();
			spans.sort_by(|a, b| a[0].total_cmp(&b[0]));
			let mut whole: Vec<[f64; 2]> = Vec::new();
			for s in spans {
				match whole.last_mut().filter(|w| s[0] <= w[1] + snap as f64) {
					Some(w) => w[1] = w[1].max(s[1]),
					None => whole.push(s),
				}
			}
			lines = whole.into_iter().map(|s| s.map(|k| o + d * k)).collect();
		}
		for s in lines {
			for f in [f, g] {
				let stop = |p: DVec3| locate(t, &[f], p.as_vec3(), snap);
				if let (Some(a), Some(b)) = (stop(s[0]), stop(s[1])) {
					segs.push((f, a, b));
				}
			}
		}
	}
	apply(t, segs, snap)
}
pub fn piece_with(t: &Topo, pieces: &[u32], p: Vec3) -> usize {
	(0..pieces.len())
		.find(|&i| {
			let flat = plane_axes(t.face_normal(pieces[i]));
			in_polygon(flat(p), &t.face_verts(pieces[i]).iter().map(|&v| flat(t.co[v as usize])).collect::<Vec<_>>())
		})
		.unwrap_or(0)
}

/// Cut a face from corner to corner by way of vertices inside it. The new face is the one from `b` to `a`.
pub fn split_path(t: &mut Topo, a: u32, b: u32, inner: &[u32]) -> Option<u32> {
	if inner.is_empty() {
		return t.split_face(a, b).map(|x| x.0);
	}
	let f = t.cf[a as usize];
	let walk = |from: u32, to: u32| {
		let mut l = vec![from];
		while *l.last().unwrap() != to {
			l.push(t.next(*l.last().unwrap()));
		}
		l
	};
	let (p, q) = (walk(a, b), walk(b, a));
	let w: FxHashMap<u32, Vec<(u32, f32)>> = inner.iter().map(|&v| (v, t.face_weights(f, t.co[v as usize]))).collect();
	let mut vs: Vec<u32> = p.iter().map(|&c| t.cv[c as usize]).collect();
	vs.extend(inner.iter().rev());
	let mut us: Vec<u32> = q.iter().map(|&c| t.cv[c as usize]).collect();
	us.extend(inner);
	let g = t.add_face(&us, f, |i| Src::Copy(q[i.min(q.len() - 1)]))?;
	(t.fsel[g as usize], t.fhide[g as usize]) = (t.fsel[f as usize], t.fhide[f as usize]);
	if !t.set_face(f, &vs, |i| Src::Copy(p[i.min(p.len() - 1)])) {
		t.kill_face(g);
		return None;
	}
	for c in t.corners(f).chain(t.corners(g)) {
		if let Some(w) = w.get(&t.cv[c as usize]) {
			t.mix(Domain::Corner, c, w);
		}
	}
	Some(g)
}

/// Cut a closed loop of vertices out of the inside of a face. The outside becomes two faces, held together by two edges
/// from the loop to the outline. Returns the second of them and the inside.
pub fn punch(t: &mut Topo, f: u32, ring: &[u32]) -> Option<(u32, u32)> {
	let nor = t.face_normal(f);
	let flat = plane_axes(nor);
	let mut ring = ring.to_vec();
	if r3d_core::newell(ring.iter().map(|&v| t.co[v as usize])).dot(nor) < 0.0 {
		ring.reverse();
	}
	let cs: Vec<u32> = t.corners(f).collect();
	let rim: Vec<Vec2> = cs.iter().map(|&c| flat(t.co[t.cv[c as usize] as usize])).collect();
	let hole: Vec<Vec2> = ring.iter().map(|&v| flat(t.co[v as usize])).collect();
	let (n, m) = (rim.len(), hole.len());
	let clear = |h: usize, b: usize| {
		let (p, q) = (hole[h], rim[b]);
		!(0..n).any(|i| cross(p, q, rim[i], rim[(i + 1) % n])) && !(0..m).any(|i| cross(p, q, hole[i], hole[(i + 1) % m]))
	};
	let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
	for h in 0..m {
		let mut l: Vec<(f32, usize, usize)> = (0..n).map(|b| (hole[h].distance_squared(rim[b]), h, b)).collect();
		l.sort_by(|a, b| a.0.total_cmp(&b.0));
		pairs.extend(if n * m > 1 << 16 { &l[..l.len().min(16)] } else { &l[..] });
	}
	pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
	let &(_, h1, b1) = pairs.iter().find(|x| clear(x.1, x.2))?;
	// the second one far from the first, as short as can be
	let round = |a: usize, b: usize, n: usize| ((a + n - b) % n).min((b + n - a) % n) as f32 / n as f32;
	let size = rim.iter().fold(0.0f32, |s, p| s.max(p.distance(rim[0]))).max(1e-20);
	let cost = |x: &(f32, usize, usize)| x.0.sqrt() / size - 0.5 * round(x.1, h1, m) - 0.5 * round(x.2, b1, n);
	let mut second: Vec<(f32, usize, usize)> = pairs.iter().copied().filter(|x| x.1 != h1 && x.2 != b1).collect();
	second.sort_by(|a, b| cost(a).total_cmp(&cost(b)));
	let &(_, h2, b2) = second.iter().find(|x| clear(x.1, x.2) && !cross(hole[x.1], rim[x.2], hole[h1], rim[b1]))?;
	let w: FxHashMap<u32, Vec<(u32, f32)>> = ring.iter().map(|&v| (v, t.face_weights(f, t.co[v as usize]))).collect();
	let part = |from: usize, to: usize, start: usize, end: usize| {
		let mut l: Vec<(u32, u32)> = Vec::new();
		let mut i = from;
		loop {
			l.push((t.cv[cs[i] as usize], cs[i]));
			if i == to {
				break;
			}
			i = (i + 1) % n;
		}
		let mut j = start;
		loop {
			l.push((ring[j], cs[from]));
			if j == end {
				break;
			}
			j = (j + m - 1) % m;
		}
		l
	};
	let (p, q) = (part(b1, b2, h2, h1), part(b2, b1, h1, h2));
	let (sel, hide) = (t.fsel[f as usize], t.fhide[f as usize]);
	let make = |t: &mut Topo, l: &[(u32, u32)]| {
		let g = t.add_face(&l.iter().map(|x| x.0).collect::<Vec<_>>(), f, |i| Src::Copy(l[i].1))?;
		(t.fsel[g as usize], t.fhide[g as usize]) = (sel, hide);
		Some(g)
	};
	let g = make(t, &q)?;
	let inside = make(t, &ring.iter().map(|&v| (v, cs[0])).collect::<Vec<_>>())?;
	t.set_face(f, &p.iter().map(|x| x.0).collect::<Vec<_>>(), |i| Src::Copy(p[i].1));
	for f in [f, g, inside] {
		for c in t.corners(f) {
			if let Some(w) = w.get(&t.cv[c as usize]) {
				t.mix(Domain::Corner, c, w);
			}
		}
	}
	Some((g, inside))
}

/// Cut faces where a number given for every vertex passes zero. `n`: normal of the plane when it is one. Returns all pieces.
fn split_on(t: &mut Topo, hit: &[u32], dist: &mut FxHashMap<u32, f32>, n: Option<Vec3>) -> Vec<u32> {
	let mut es: Vec<u32> = hit.iter().flat_map(|&f| t.face_edges(f).to_vec()).collect();
	es.sort_unstable();
	es.dedup();
	for e in es {
		let [a, b] = t.ev[e as usize];
		let (da, db) = (dist[&a], dist[&b]);
		if da * db < 0.0 {
			let v = t.split_edge(e, da / (da - db));
			dist.insert(v, 0.0);
		}
	}
	let mut all = Vec::with_capacity(hit.len() * 2);
	for &f in hit {
		let on: Vec<u32> = t.corners(f).filter(|&c| dist[&t.cv[c as usize]] == 0.0).map(|c| t.cv[c as usize]).collect();
		let mut pieces = vec![f];
		if on.len() >= 2 {
			let nor = t.face_normal(f);
			let mut l = on;
			let along = match n {
				Some(n) => n.cross(nor),
				None => {
					let o = t.co[l[0] as usize];
					l[1..].iter().map(|&v| t.co[v as usize] - o).max_by(|a, b| a.length_squared().total_cmp(&b.length_squared())).unwrap()
				}
			}
			.normalize_or(nor.any_orthonormal_vector());
			l.sort_by(|a, b| t.co[*a as usize].dot(along).total_cmp(&t.co[*b as usize].dot(along)));
			let flat = plane_axes(nor);
			let poly: Vec<Vec2> = t.face_verts(f).iter().map(|&v| flat(t.co[v as usize])).collect();
			let simple = l.len() == 2;
			for w in l.windows(2) {
				if !simple && !in_polygon(flat((t.co[w[0] as usize] + t.co[w[1] as usize]) * 0.5), &poly) {
					continue;
				}
				let find = |t: &Topo, p: u32| {
					let c = |v: u32| t.corners(p).find(|&c| t.cv[c as usize] == v);
					Some((c(w[0])?, c(w[1])?))
				};
				if let Some((a, b)) = pieces.iter().find_map(|&p| find(t, p)) {
					pieces.extend(t.split_face(a, b).map(|x| x.0));
				}
			}
		}
		all.extend(pieces);
	}
	all
}

/// Keep only what lies where the numbers, one per vertex, are positive; faces in between are cut.
pub fn cut_field(t: &mut Topo, faces: &[u32], d: Vec<f32>) {
	let hit: Vec<u32> = faces.iter().copied().filter(|&f| t.face_verts(f).iter().any(|&v| d[v as usize] > 0.0) && t.face_verts(f).iter().any(|&v| d[v as usize] < 0.0)).collect();
	let mut dist: FxHashMap<u32, f32> = d.iter().enumerate().map(|(v, d)| (v as u32, *d)).collect();
	split_on(t, &hit, &mut dist, None);
	let gone: Vec<u32> = t.faces().filter(|&f| {
		let l = t.face_verts(f).iter().map(|v| dist[v]);
		l.clone().fold(0.0f32, |a, b| if b.abs() > a.abs() { b } else { a }) <= 0.0
	}).collect();
	t.drop_faces(&gone);
	for v in t.verts().collect::<Vec<_>>() {
		if dist[&v] < 0.0 {
			t.kill_vert(v);
		}
	}
}

/// Cut faces with a plane. Returns the edges lying in it.
pub fn bisect(t: &mut Topo, faces: &[u32], o: Vec3, n: Vec3, eps: f32) -> Vec<u32> {
	let mut dist: FxHashMap<u32, f32> = Default::default();
	let side = |t: &Topo, v: u32| {
		let d = (t.co[v as usize] - o).dot(n);
		if d.abs() <= eps { 0.0 } else { d }
	};
	let hit: Vec<u32> = faces
		.par_iter()
		.copied()
		.filter(|&f| {
			let (mut a, mut b) = (0, 0);
			for &v in t.face_verts(f) {
				let d = side(t, v);
				a += (d >= 0.0) as usize;
				b += (d <= 0.0) as usize;
			}
			// touching with an edge counts, lying in the plane does not
			a > 0 && b > 0 && (a + b != 2 * t.size(f))
		})
		.collect();
	for &f in &hit {
		t.face_verts(f).iter().for_each(|&v| {
			dist.insert(v, side(t, v));
		});
	}
	let all = split_on(t, &hit, &mut dist, Some(n));
	let mut out = Vec::new();
	for f in all {
		for c in t.corners(f) {
			let e = t.ce[c as usize];
			if t.ev[e as usize].iter().all(|v| dist.get(v) == Some(&0.0)) {
				out.push(e);
			}
		}
	}
	out.sort_unstable();
	out.dedup();
	out
}

/// Remove what lies on one side of a plane, closing the hole if wanted. `keep` is the side to keep, as the sign of the
/// distance. Returns new faces.
pub fn cut_away(t: &mut Topo, faces: &[u32], o: Vec3, n: Vec3, eps: f32, keep: [bool; 2], fill: bool) -> (Vec<u32>, Vec<u32>) {
	let first_new = t.len(Domain::Face) as u32;
	let mut edges = bisect(t, faces, o, n, eps);
	let mut mine = vec![false; t.len(Domain::Face)];
	faces.iter().for_each(|&f| mine[f as usize] = true);
	mine[first_new as usize..].fill(true);
	let on: Vec<u32> = (0..mine.len() as u32).filter(|&f| mine[f as usize] && t.f_ok(f)).collect();
	let gone: Vec<u32> = on
		.par_iter()
		.copied()
		.filter(|&f| {
			// the vertex furthest from the plane tells the side
			let d = t.face_verts(f).iter().map(|&v| (t.co[v as usize] - o).dot(n)).fold(0.0f32, |a, b| if b.abs() > a.abs() { b } else { a });
			!keep[(d > 0.0) as usize] && d.abs() > eps
		})
		.collect();
	let some_edges: Vec<u32> = edges.clone();
	let mut old: Vec<u32> = gone.iter().flat_map(|&f| t.face_edges(f).to_vec()).collect();
	gone.iter().for_each(|&f| t.kill_face(f));
	old.sort_unstable();
	old.dedup();
	let stay: FxHashSet<u32> = if fill { some_edges.into_iter().collect() } else { Default::default() };
	t.drop_loose(old.into_iter().filter(|e| !stay.contains(e)));
	edges.retain(|&e| t.e_ok(e));
	let mut new = Vec::new();
	if fill {
		let open: Vec<u32> = edges.iter().copied().filter(|&e| keep == [true, true] || t.sides(e) == 1).collect();
		let loops: Vec<Vec<u32>> = t.chains(&open).into_iter().filter(|c| c.closed && c.verts.len() > 2).map(|c| c.verts).collect();
		let like = open.first().and_then(|&e| t.faces_of(e).next()).unwrap_or(NIL);
		new = fill::fill_loops(t, &loops, if keep[1] && !keep[0] { -n } else { n }, like);
		t.drop_loose(edges.clone());
		edges.retain(|&e| t.e_ok(e));
	}
	(edges, new)
}

pub fn register(r: &mut Registry) {
	r.add::<Knife, _, _>("mesh.knife", "Knife", "Cut the faces along a line of points on the surface. New edges are selected; line ends inside a face cut nothing.", |s, a| {
		edit(s, |t, c| {
			let lines: Vec<Vec<Vec3>> = std::iter::once(&a.points).chain(&a.more).filter(|l| l.len() > 1).map(|l| l.iter().map(|&p| v3(p)).collect()).collect();
			if lines.is_empty() {
				bail!("the knife needs at least two points on the surface, in object space");
			}
			let made = cut(t, &lines, &Options { closed: a.closed, snap: a.snap, direction: c.vec(v3(a.direction)).normalize_or_zero(), eye: a.eye.map(|e| c.world.inverse().transform_point3(v3(e))), through: a.cut_through, only_selected: a.only_selected });
			if made.edges.is_empty() {
				bail!("the line cuts no face; its points have to lie on the surface and cross at least one edge or form a closed loop");
			}
			t.clear_selection();
			select::forget_order(t);
			made.edges.iter().for_each(|&e| t.select_edge(e));
			t.select_faces_from_edges();
			Ok(json!({ "new_edges": made.edges.len(), "lost_segments": made.lost }))
		})
	})
	.keys(&["edit:K"])
	.menu("Mesh")
	.poll(in_edit_mode);
	r.add::<Bisect, _, _>("mesh.bisect", "Bisect", "Cut the selected faces with a plane; one side can be removed and the hole closed.", |s, a| {
		edit(s, |t, c| {
			let f = t.sel_faces();
			some(&f, "face")?;
			let n = c.world.transpose().transform_vector3(v3(a.normal)).normalize_or_zero();
			if n == Vec3::ZERO {
				bail!("the normal of the plane must not be zero");
			}
			let o = a.point.map_or_else(|| { let v = t.sel_verts(); v.iter().map(|&v| t.co[v as usize]).sum::<Vec3>() / v.len() as f32 }, |p| c.world.inverse().transform_point3(v3(p)));
			let (e, new) = cut_away(t, &f, o, n, a.threshold, [!a.clear_inner, !a.clear_outer], a.fill);
			t.clear_selection();
			select::forget_order(t);
			e.iter().for_each(|&e| t.select_edge(e));
			t.select_faces_from_edges();
			new.iter().for_each(|&f| t.select_face(f));
			Ok(json!({ "cut_edges": e.len(), "new_faces": new.len() }))
		})
	})
	.menu("Mesh")
	.drag(Drag::Point("point"))
	.poll(in_edit_mode);
}

#[cfg(test)]
mod tests {
	use crate::{prim, testing::*};
	use serde_json::json;
	#[test]
	fn lines_on_a_sheet() {
		let g = prim::grid(2.0, 4, 4);
		let cut = |p: serde_json::Value, closed: bool| {
			let mut s = session(&g);
			let r = run(&mut s, "mesh.knife", json!({ "points": p, "closed": closed }));
			let m = mesh(&s);
			assert!((area(&m) - 4.0).abs() < 1e-5 && euler(&m) == 1, "{r} {} {}", area(&m), euler(&m));
			(m.faces(), r)
		};
		// straight across, on slanted lines, over vertices
		assert_eq!(cut(json!([[-1, 0.1, 0], [1, 0.1, 0]]), false).0, 20);
		assert_eq!(cut(json!([[-1, -1, 0], [1, 1, 0]]), false).0, 20);
		assert_eq!(cut(json!([[-1, 0, 0], [1, 0.3, 0]]), false).0, 20);
		// a corner inside a face; a loose end
		assert_eq!(cut(json!([[-1, 0.1, 0], [-0.8, 0.3, 0], [-0.5, 0.2, 0]]), false).0, 17);
		assert_eq!(cut(json!([[-1, 0.1, 0], [0.1, 0.2, 0]]), false).0, 18);
		// a hole inside one face, and one over many
		let (n, r) = cut(json!([[0.1, 0.1, 0], [0.3, 0.12, 0], [0.2, 0.4, 0]]), true);
		assert!(n == 18 && r["new_edges"] == 3, "{n} {r}");
		cut(json!([[-0.6, -0.7, 0], [0.7, -0.6, 0], [0.8, 0.7, 0], [-0.7, 0.6, 0]]), true);
		// a line that crosses itself
		cut(json!([[-1, 0.1, 0], [-0.55, 0.4, 0], [-0.8, 0.45, 0], [-0.7, 0, 0]]), false);
	}
	#[test]
	fn through_everything() {
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "mesh.knife", json!({ "points": [[-3, 0.2, 1], [3, 0.4, 1]], "direction": [0, 0, -1], "cut_through": true }));
		let m = mesh(&s);
		assert!(m.faces() == 10 && closed(&m) && euler(&m) == 2, "all round: {}", m.faces());
		// over the edge of a cube along its surface
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "mesh.knife", json!({ "points": [[-1, 0.2, 1], [1, 0.2, 1], [1, 0.4, -1]] }));
		let m = mesh(&s);
		assert!(m.faces() == 8 && closed(&m) && (volume(&m) - 8.0).abs() < 1e-5);
	}
	#[test]
	fn seen_from_an_eye() {
		// a triangle drawn on the screen goes through both sides, smaller in front
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "mesh.knife", json!({ "points": [[-0.5, -0.5, 1], [0.5, -0.5, 1], [0, 0.5, 1], [-0.5, -0.5, 1]], "eye": [0, 0, 4], "cut_through": true }));
		let m = mesh(&s);
		assert!(closed(&m) && (volume(&m) - 8.0).abs() < 1e-5 && m.verts() == 14, "{} {}", m.verts(), m.faces());
		let low = m.positions.iter().filter(|p| p.z < 0.0 && p.x.abs() < 0.99).map(|p| p.y).fold(f32::MAX, f32::min);
		assert!((low + 0.5 * 5.0 / 3.0).abs() < 1e-4, "{low}");
		// a second line that ends on the first
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "mesh.knife", json!({ "points": [[-1, 0, 1], [1, 0, 1]], "more": [[[0.2, 0, 1], [0.2, 1, 1]]] }));
		assert_eq!(mesh(&s).faces(), 8);
	}
	#[test]
	fn half_a_shape() {
		for (m, n) in [(prim::cube(2.0), [0.0, 0.0, 1.0]), (prim::uv_sphere(1.0, 24, 16), [0.3, 0.2, 0.9]), (prim::torus(1.0, 0.3, 24, 12), [1.0, 0.1, 0.0])] {
			let mut s = session(&m);
			run(&mut s, "mesh.bisect", json!({ "point": [0, 0, 0], "normal": n, "clear_outer": true, "fill": true }));
			let a = mesh(&s);
			assert!(closed(&a) && (volume(&a) - volume(&m) / 2.0).abs() < 1e-3, "{} {} {}", m.name, volume(&a), volume(&m));
		}
		// a ring: the hole of the torus stays open
		let m = prim::torus(1.0, 0.3, 24, 12);
		let mut s = session(&m);
		let r = run(&mut s, "mesh.bisect", json!({ "point": [0, 0, 0.05], "normal": [0, 0, 1], "clear_inner": true, "fill": true }));
		let a = mesh(&s);
		assert!(closed(&a) && euler(&a) == 0 && r["new_faces"] == 2, "{} {r}", euler(&a));
	}
	#[test]
	fn planes_through_anything() {
		for m in zoo() {
			let mut rng = Rng(9);
			for i in 0..6 {
				let p = json!({ "point": rng.v3() * 0.4, "normal": rng.v3(), "clear_inner": i % 3 == 1, "clear_outer": i % 3 == 2, "fill": i > 2 });
				let mut s = session(&m);
				let before = mesh(&s);
				if try_run(&mut s, "mesh.bisect", p.clone()) && i < 3 && i % 3 == 0 {
					assert!((area(&before) - area(&mesh(&s))).abs() < 0.02 * area(&before), "{} {} {}", m.name, area(&before), area(&mesh(&s)));
					assert_eq!(closed(&before), closed(&mesh(&s)));
				}
			}
			for k in 0..6 {
				let d = rng.v3();
				let p: Vec<_> = (0..4).map(|_| rng.v3()).collect();
				let mut s = session(&m);
				let before = mesh(&s);
				if try_run(&mut s, "mesh.knife", json!({ "points": p, "closed": k % 2 == 0, "direction": d, "cut_through": k > 2 })) {
					let a = mesh(&s);
					assert_eq!(closed(&before), closed(&a), "{} {k}", m.name);
					assert!(!closed(&a) || euler(&before) == euler(&a), "{} {k}", m.name);
				}
			}
		}
	}
}
