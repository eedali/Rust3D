//! Lines of 3D things as strokes: outlines, sharp edges, borders of materials, and where surfaces go through each other.
//!
//! Edges of the meshes are gathered with what they are; on smooth surfaces the outline runs across the triangles, where
//! the normals turn away from the eye (Hertzmann and Zorin, "Illustrating smooth surfaces", 2000). The edges are joined
//! to long lines, and every one and a half pixels a ray to the eye tells whether that place is seen.
use super::Args;
use crate::eval::{Piece, layer_matrix};
use parking_lot::Mutex;
use r3d_core::commands::wild;
use r3d_core::glam::{Mat4, Vec2, Vec3, Vec4};
use r3d_core::{CameraKind, Collection, Domain, Id, Lens, Object, Stroke, attr};
use r3d_eval::{EvalScene, Evaluator, Options};
use r3d_geom::TriMesh;
use r3d_geom::bvh::{Hit, Tris};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock, OnceLock};

/// Pixels are those of a picture of this height.
const HEIGHT: f32 = 1080.0;
const STEP: f32 = 1.5;
const NONE: u32 = u32::MAX;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Kind {
	Contour,
	Cross,
	Border,
	Crease,
	Mark,
}
impl Kind {
	fn name(self) -> &'static str {
		match self {
			Kind::Contour => "contour",
			Kind::Cross => "intersection",
			Kind::Border => "border",
			Kind::Crease => "crease",
			Kind::Mark => "mark",
		}
	}
}
/// How much of a line is seen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Seen {
	Hidden,
	/// both sides are the same flat surface: an edge in the mesh, nothing to look at
	Flat,
	Yes,
	/// and beyond it is something else, or nothing
	Outline,
}

/// An edge between two triangles, or at the border of the mesh.
struct Edge {
	v: [u32; 2],
	t: [u32; 2],
	/// cosine of the angle between the two sides
	cos: f32,
	/// inside a polygon, between two materials, no crease in the shading
	inner: bool,
	border: bool,
	smooth: bool,
	sharp: bool,
	seam: bool,
}
/// What a mesh is made of, whoever looks at it.
struct Topo {
	/// one number for all vertices at the same place
	weld: Vec<u32>,
	edges: Vec<Edge>,
	/// directions at the corners; empty = flat
	normals: Vec<[Vec3; 3]>,
	face: Vec<Vec3>,
	cross: OnceLock<Vec<Cross>>,
}
/// The other way round from `r3d_geom::normals::oct`.
fn direction(q: u32) -> Vec3 {
	let f = |v: u32| (v as u16 as i16) as f32 / 32767.0;
	let (x, y) = (f(q & 0xffff), f(q >> 16));
	let z = 1.0 - x.abs() - y.abs();
	let t = (-z).max(0.0);
	Vec3::new(x - t.copysign(x), y - t.copysign(y), z).normalize_or(Vec3::Z)
}
impl Topo {
	fn new(m: &TriMesh) -> Topo {
		let mut at: FxHashMap<[u32; 3], u32> = FxHashMap::with_capacity_and_hasher(m.positions.len(), Default::default());
		// + 0.0: both zeros are one place
		let weld: Vec<u32> = m.positions.iter().enumerate().map(|(i, p)| *at.entry((*p + 0.0).to_array().map(f32::to_bits)).or_insert(i as u32)).collect();
		let face: Vec<Vec3> = m.indices.par_iter().map(|t| { let p = t.map(|i| m.positions[i as usize]); (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero() }).collect();
		let normals: Vec<[Vec3; 3]> = m.corner_normals().map(|n| n.par_iter().map(|t| t.map(direction)).collect()).unwrap_or_default();
		let mut sides: Vec<(u64, u32)> = m
			.indices
			.par_iter()
			.enumerate()
			.flat_map_iter(|(t, v)| {
				let v = v.map(|i| weld[i as usize]);
				(0..3).filter_map(move |k| {
					let (a, b) = (v[k], v[(k + 1) % 3]);
					(a != b).then(|| ((a.min(b) as u64) << 32 | a.max(b) as u64, (t * 3 + k) as u32))
				})
			})
			.collect();
		sides.par_sort_unstable();
		let marked = |name: &str| -> FxHashSet<u64> {
			let Some(on) = m.src.attrs.get(name).filter(|a| a.domain == Domain::Edge).and_then(|_| m.src.bools(name)) else { return Default::default() };
			m.src.edges.iter().zip(on.iter()).filter(|e| *e.1 != 0).filter_map(|(e, _)| {
				let [a, b] = e.map(|i| weld.get(i as usize).copied().unwrap_or(0));
				(a != b).then(|| (a.min(b) as u64) << 32 | a.max(b) as u64)
			}).collect()
		};
		let (sharp, seam) = (marked(attr::SHARP_EDGE), marked(attr::SEAM));
		let mut edges = Vec::with_capacity(sides.len() / 2);
		// the direction of a corner of a triangle that lies on a vertex
		let corner = |t: u32, v: u32| {
			let k = m.indices[t as usize].iter().position(|i| weld[*i as usize] == v).unwrap_or(0);
			normals.get(t as usize).map_or(face[t as usize], |n| n[k])
		};
		for g in sides.chunk_by(|a, b| a.0 == b.0) {
			let v = [(g[0].0 >> 32) as u32, g[0].0 as u32];
			let t = [g[0].1 / 3, g.get(1).map_or(NONE, |x| x.1 / 3)];
			let mut e = Edge { v, t, cos: -1.0, inner: false, border: false, smooth: false, sharp: sharp.contains(&g[0].0), seam: seam.contains(&g[0].0) };
			if t[1] != NONE {
				// neighbours run along their edge in opposite directions; otherwise one of them is inside out
				let way = |s: u32| { let (t, k) = ((s / 3) as usize, (s % 3) as usize); weld[m.indices[t][k] as usize] == v[0] };
				let turn = if way(g[0].1) == way(g[1].1) { -1.0 } else { 1.0 };
				e.cos = face[t[0] as usize].dot(face[t[1] as usize]) * turn;
				e.inner = g.len() == 2 && m.faces.get(t[0] as usize).is_some_and(|f| m.faces.get(t[1] as usize) == Some(f));
				e.border = m.slot(t[0] as usize) != m.slot(t[1] as usize);
				e.smooth = g.len() == 2 && turn > 0.0 && !normals.is_empty() && v.iter().all(|v| corner(t[0], *v).dot(corner(t[1], *v)) > 0.9999);
			}
			edges.push(e);
		}
		Topo { weld, edges, normals, face, cross: OnceLock::new() }
	}
}

/// All that can hide something, in the world.
struct Solid {
	tree: Tris,
	/// number of the thing and of its triangle
	of: Vec<(u32, u32)>,
	corners: Vec<[Vec3; 3]>,
	size: f32,
}
#[derive(Clone, Copy)]
struct Seg {
	p: [Vec3; 2],
	/// what lies at both ends: lines go on where two of these are the same
	k: [u64; 2],
	kind: Kind,
	thing: u32,
	/// vertices it lies between: two of an edge, three of a triangle
	own: [u32; 3],
	/// neither does what is nearer than this and turned as far from the eye (cosine) as the surface here
	near: f32,
	steep: f32,
}
struct Line {
	thing: u32,
	kind: Kind,
	seen: Seen,
	p: Vec<Vec3>,
	closed: bool,
	/// length in the picture
	px: f32,
}
/// What is asked for, as far as it changes where lines run.
#[derive(Clone, Hash, PartialEq)]
struct Wish {
	contour: bool,
	crease: Option<u32>,
	border: bool,
	cross: bool,
	marks: String,
	hidden: bool,
	things: Vec<bool>,
	hides: Vec<bool>,
}
struct Eye {
	vp: Mat4,
	at: Vec3,
	/// parallel views look along this
	along: Option<Vec3>,
	aspect: f32,
}
impl Eye {
	fn of(l: &Lens, aspect: f32) -> Eye {
		Eye { vp: l.projection(aspect) * l.view(), at: l.position(), along: (l.kind == CameraKind::Orthographic).then(|| -l.forward()), aspect }
	}
	fn clip(&self, p: Vec3) -> Vec4 {
		self.vp * p.extend(1.0)
	}
	fn px(&self, c: Vec4) -> Vec2 {
		Vec2::new(c.x * self.aspect, c.y) / c.w * HEIGHT * 0.5
	}
	/// From a point to the eye, and how far it is.
	fn ray(&self, p: Vec3) -> (Vec3, f32) {
		match self.along {
			Some(d) => (d, f32::MAX),
			None => {
				let d = self.at - p;
				let l = d.length();
				(d / l.max(1e-30), l)
			}
		}
	}
	/// The part of a line that is in the picture, with some margin.
	fn cut(&self, a: Vec4, b: Vec4) -> Option<(f32, f32)> {
		const M: f32 = 1.05;
		let (mut from, mut to) = (0.0f32, 1.0f32);
		for f in [|c: Vec4| c.w - c.z, |c: Vec4| c.w * M - c.x, |c: Vec4| c.w * M + c.x, |c: Vec4| c.w * M - c.y, |c: Vec4| c.w * M + c.y] {
			let (x, y) = (f(a), f(b));
			if x < 0.0 && y < 0.0 {
				return None;
			}
			if x < 0.0 {
				from = from.max(x / (x - y));
			} else if y < 0.0 {
				to = to.min(x / (x - y));
			}
		}
		(from < to).then_some((from, to))
	}
}
fn key(x: impl Hash) -> u64 {
	let mut h = FxHasher::default();
	x.hash(&mut h);
	h.finish()
}

struct Thing {
	mesh: Arc<TriMesh>,
	topo: Arc<Topo>,
	m: Mat4,
}

/// Lines of one thing.
fn edges_of(i: u32, x: &Thing, eye: &Eye, w: &Wish, out: &mut Vec<Seg>) {
	let (t, m) = (&*x.topo, &x.mesh);
	let inv = x.m.inverse();
	// the eye in the space of the mesh; normals can stay as they are then
	let look = |p: Vec3| match eye.along {
		Some(d) => inv.transform_vector3(d),
		None => inv.transform_point3(eye.at) - p,
	};
	let front: Vec<bool> = m.indices.par_iter().with_min_len(4096).zip(&t.face).map(|(v, n)| n.dot(look(m.positions[v[0] as usize])) > 0.0).collect();
	let at = |v: u32| x.m.transform_point3(m.positions[v as usize]);
	let angle = w.crease.map(|a| f32::from_bits(a).cos());
	let list: Vec<Seg> = t
		.edges
		.par_iter()
		.with_min_len(4096)
		.filter_map(|e| {
			let open = e.t[1] == NONE;
			let turned = !open && front[e.t[0] as usize] != front[e.t[1] as usize];
			let kind = if w.contour && (open || turned && !e.smooth) {
				Kind::Contour
			} else if w.border && e.border {
				Kind::Border
			} else if !e.inner && !open && angle.is_some_and(|a| e.cos < a) {
				Kind::Crease
			} else if (w.marks == "sharp" && e.sharp) || (w.marks == "seam" && e.seam) {
				Kind::Mark
			} else {
				return None;
			};
			Some(Seg { p: e.v.map(at), k: e.v.map(|v| key((i, v, kind))), kind, thing: i, own: [e.v[0], e.v[1], NONE], near: 0.0, steep: 0.0 })
		})
		.collect();
	out.extend(list);
	if !w.contour || t.normals.is_empty() {
		return;
	}
	// ---- smooth surfaces: between the corners that look at the eye and those that do not
	let list: Vec<Seg> = m
		.indices
		.par_iter()
		.zip(&t.normals)
		.with_min_len(4096)
		.filter_map(|(v, n)| {
			let g = [0, 1, 2].map(|k| { let g = n[k].dot(look(m.positions[v[k] as usize])); if g == 0.0 { 1e-20 } else { g } });
			if (g[0] > 0.0) == (g[1] > 0.0) && (g[1] > 0.0) == (g[2] > 0.0) {
				return None;
			}
			let mut p = [Vec3::ZERO; 2];
			let mut k = [0u64; 2];
			let mut n2 = 0;
			for a in 0..3 {
				let b = (a + 1) % 3;
				if (g[a] > 0.0) != (g[b] > 0.0) && n2 < 2 {
					// both triangles at the edge must come to the same place
					let (a, b) = if t.weld[v[a] as usize] < t.weld[v[b] as usize] { (a, b) } else { (b, a) };
					p[n2] = at(v[a]).lerp(at(v[b]), g[a] / (g[a] - g[b]));
					let bits = |v: Vec3| v.to_array().map(f32::to_bits);
					k[n2] = key((i, t.weld[v[a] as usize], t.weld[v[b] as usize], bits(n[a]), bits(n[b]), Kind::Contour));
					n2 += 1;
				}
			}
			let q = v.map(at);
			// how deep the triangle is along the view: that far the flat triangles can stand in front of the round surface
			let d = eye.ray(p[0]).0;
			let deep = (0..3).map(|k| (q[k] - q[(k + 1) % 3]).dot(d).abs()).fold(0.0, f32::max);
			let own = v.map(|v| t.weld[v as usize]);
			(n2 == 2 && p[0] != p[1]).then(|| Seg { p, k, kind: Kind::Contour, thing: i, own, near: deep * 2.0, steep: ((q[1] - q[0]).cross(q[2] - q[0]).normalize_or_zero().dot(d).abs() * 2.5).max(0.3) })
		})
		.collect();
	out.extend(list);
}
/// The line in which two triangles meet (Möller, "A fast triangle-triangle intersection test", 1997).
fn meet(a: &[Vec3; 3], b: &[Vec3; 3]) -> Option<[Vec3; 2]> {
	let part = |t: &[Vec3; 3], o: &[Vec3; 3]| -> Option<[Vec3; 2]> {
		let n = (o[1] - o[0]).cross(o[2] - o[0]).normalize_or_zero();
		let far = t.map(|p| n.dot(p - o[0]));
		let e = 1e-6 * t[0].distance(t[1]).max(t[1].distance(t[2]));
		// touching is not going through
		if n == Vec3::ZERO || far.iter().all(|d| *d > -e) || far.iter().all(|d| *d < e) {
			return None;
		}
		let mut out = [Vec3::ZERO; 2];
		let mut k = 0;
		for i in 0..3 {
			let j = (i + 1) % 3;
			if (far[i] > 0.0) != (far[j] > 0.0) && k < 2 {
				// the same edge gives the same point, whichever triangle it is taken from
				let (i, j) = if t[i].to_array() < t[j].to_array() { (i, j) } else { (j, i) };
				out[k] = t[i].lerp(t[j], far[i] / (far[i] - far[j]));
				k += 1;
			}
		}
		(k == 2).then_some(out)
	};
	let (x, y) = (part(a, b)?, part(b, a)?);
	let d = x[1] - x[0];
	let l = d.length_squared();
	if l < 1e-30 {
		return None;
	}
	let (u, v) = (d.dot(y[0] - x[0]) / l, d.dot(y[1] - x[0]) / l);
	let ((u, pu), (v, pv)) = if u < v { ((u, y[0]), (v, y[1])) } else { ((v, y[1]), (u, y[0])) };
	if v <= 0.0 || u >= 1.0 {
		return None;
	}
	Some([if u > 0.0 { pu } else { x[0] }, if v < 1.0 { pv } else { x[1] }])
}
/// Lines in which triangles meet: those that are asked for, with the partners that fit them.
fn meets(tree: &Tris, corners: &[[Vec3; 3]], ask: impl Fn(u32, Vec3, Vec3) -> bool + Sync, fits: impl Fn(u32, u32) -> bool + Sync) -> Vec<(u32, u32, [Vec3; 2])> {
	(0..corners.len() as u32)
		.into_par_iter()
		.with_min_len(256)
		.fold(Vec::new, |mut out, i| {
			let a = &corners[i as usize];
			let (lo, hi) = (a[0].min(a[1]).min(a[2]), a[0].max(a[1]).max(a[2]));
			if ask(i, lo, hi) {
				tree.in_box(lo, hi, |j| {
					if j > i && fits(i, j) && let Some(l) = meet(a, &corners[j as usize]) {
						out.push((i, j, l));
					}
				});
			}
			out
		})
		.reduce(Vec::new, |mut a, b| {
			a.extend(b);
			a
		})
}
/// Numbers for the ends of lines: those as good as in the same place are the same place.
struct Places {
	e: f32,
	seen: FxHashMap<[i64; 3], u32>,
}
impl Places {
	fn at(&mut self, p: Vec3) -> u32 {
		let q = p / self.e;
		for d in 0..8 {
			let c = [q.x.floor() as i64 + (d & 1), q.y.floor() as i64 + (d >> 1 & 1), q.z.floor() as i64 + (d >> 2)];
			if let Some(k) = self.seen.get(&c) {
				return *k;
			}
		}
		let n = self.seen.len() as u32;
		self.seen.insert([q.x, q.y, q.z].map(|v| v.round() as i64), n);
		n
	}
	fn ends(&mut self, l: Vec<(u32, u32, [Vec3; 2])>) -> Vec<Cross> {
		l.into_iter().map(|(a, b, p)| Cross { by: [a, b], k: p.map(|p| self.at(p)), p }).filter(|c| c.k[0] != c.k[1]).collect()
	}
}
/// Two triangles, and the line in which they meet.
struct Cross {
	by: [u32; 2],
	k: [u32; 2],
	p: [Vec3; 2],
}
/// Where a mesh goes through itself, in its own space.
fn itself(x: &Thing) -> &[Cross] {
	x.topo.cross.get_or_init(|| {
		let m = &x.mesh;
		let corners: Vec<[Vec3; 3]> = m.indices.iter().map(|t| t.map(|v| m.positions[v as usize])).collect();
		let own = |t: u32| m.indices[t as usize].map(|v| x.topo.weld[v as usize]);
		let size = corners.iter().flatten().fold((Vec3::MAX, Vec3::MIN), |b, p| (b.0.min(*p), b.1.max(*p)));
		let l = meets(&Tris::new(&corners), &corners, |_, _, _| true, |i, j| { let a = own(i); !own(j).iter().any(|v| a.contains(v)) });
		Places { e: (size.1 - size.0).length().max(1e-12) * 2e-5, seen: Default::default() }.ends(l)
	})
}
fn crossings(s: &Solid, things: &[Thing], w: &Wish) -> Vec<Seg> {
	// it lies on both surfaces
	let seg = |thing: u32, k: [u32; 2], p, of: u32| Seg { p, k: k.map(|k| key((k, of, Kind::Cross))), kind: Kind::Cross, thing, own: [NONE; 3], near: 0.0, steep: 0.0 };
	let mut out = Vec::new();
	for (i, x) in things.iter().enumerate().filter(|x| w.things[x.0]) {
		out.extend(itself(x).iter().map(|c| seg(i as u32, c.k, c.p.map(|p| x.m.transform_point3(p)), i as u32)));
	}
	// most things touch few others
	let boxes: Vec<(Vec3, Vec3)> = things.iter().map(|x| x.mesh.positions.iter().fold((Vec3::MAX, Vec3::MIN), |b, p| { let p = x.m.transform_point3(*p); (b.0.min(p), b.1.max(p)) })).collect();
	let over = |a: &(Vec3, Vec3), b: &(Vec3, Vec3)| a.0.cmple(b.1).all() && b.0.cmple(a.1).all();
	let next: Vec<Vec<usize>> = (0..things.len()).map(|i| (0..things.len()).filter(|j| *j != i && (w.things[i] || w.things[*j]) && over(&boxes[i], &boxes[*j])).collect()).collect();
	let of = |t: u32| s.of[t as usize].0;
	let l = meets(&s.tree, &s.corners, |i, lo, hi| next[of(i) as usize].iter().any(|n| over(&(lo, hi), &boxes[*n])), |i, j| { let (a, b) = (of(i), of(j)); a != b && (w.things[a as usize] || w.things[b as usize]) });
	out.extend(Places { e: s.size * 2e-5, seen: Default::default() }.ends(l).iter().map(|c| {
		let [a, b] = c.by.map(of);
		seg(if w.things[a as usize] { a } else { b }, c.k, c.p, NONE)
	}));
	out
}

/// Which lines go on from one to the next: numbers of the segments and whether they run backwards; closed or not.
fn chains(l: &[Seg]) -> Vec<(Vec<(u32, bool)>, bool)> {
	let mut ends: Vec<(u64, u32)> = l.iter().enumerate().flat_map(|(i, s)| [(s.k[0], i as u32 * 2), (s.k[1], i as u32 * 2 + 1)]).collect();
	ends.par_sort_unstable();
	let mut node = vec![(0u32, 0u32); l.len() * 2];
	let mut i = 0;
	while i < ends.len() {
		let n = ends[i..].iter().take_while(|e| e.0 == ends[i].0).count();
		ends[i..i + n].iter().for_each(|e| node[e.1 as usize] = (i as u32, n as u32));
		i += n;
	}
	let mut used = vec![false; l.len()];
	// direction out of a segment at one of its ends
	let out_of = |e: u32| { let s = &l[e as usize / 2]; (s.p[e as usize & 1] - s.p[1 - (e as usize & 1)]).normalize_or_zero() };
	let next = |e: u32, used: &[bool]| -> Option<u32> {
		let (at, n) = node[e as usize];
		let all = &ends[at as usize..(at + n) as usize];
		let d = out_of(e);
		all.iter().map(|x| x.1).filter(|x| *x / 2 != e / 2 && !used[*x as usize / 2]).map(|x| (x, -out_of(x).dot(d))).filter(|x| n == 2 || x.1 > 0.6).max_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0)
	};
	let mut out = Vec::new();
	// lines begin where there is not just one way on; what is left afterwards are rings
	for ring in [false, true] {
		for i in 0..l.len() as u32 {
			if used[i as usize] || !ring && (0..2).all(|k| node[(i * 2 + k) as usize].1 == 2) {
				continue;
			}
			used[i as usize] = true;
			let mut c = std::collections::VecDeque::from([(i, false)]);
			// on from its end, then back from its beginning
			let mut e = i * 2 + 1;
			while let Some(x) = next(e, &used) {
				used[x as usize / 2] = true;
				c.push_back((x / 2, x & 1 == 1));
				e = x ^ 1;
			}
			let last = e;
			e = i * 2;
			while let Some(x) = next(e, &used) {
				used[x as usize / 2] = true;
				c.push_front((x / 2, x & 1 == 0));
				e = x ^ 1;
			}
			let closed = c.len() > 2 && node[e as usize] == node[last as usize];
			out.push((c.into(), closed));
		}
	}
	out
}

/// A stretch of a line that looks the same all along.
struct Run {
	seen: Seen,
	p: Vec<Vec3>,
	px: f32,
}
fn look(s: &Seg, solid: &Solid, things: &[Thing], eye: &Eye, w: &Wish, outline: bool) -> Vec<Run> {
	let c = s.p.map(|p| eye.clip(p));
	let Some((from, to)) = eye.cut(c[0], c[1]) else { return Vec::new() };
	let (ca, cb) = (c[0].lerp(c[1], from), c[0].lerp(c[1], to));
	let px = eye.px(ca).distance(eye.px(cb));
	// even steps in the picture are not even in space
	let at = |k: f32| { let t = k * ca.w / ((1.0 - k) * cb.w + k * ca.w); s.p[0].lerp(s.p[1], from + (to - from) * t) };
	let clear = |p: Vec3| {
		let (d, far) = eye.ray(p);
		let near = solid.size * 2e-6 + if far < 1e30 { far * 2e-5 } else { 0.0 };
		solid.tree.ray_where(p, d, far * 0.99999, |k, n| {
			let (thing, t) = solid.of[k as usize];
			if !w.hides[thing as usize] {
				return false;
			}
			let q = &solid.corners[k as usize];
			let dist = n.dot(q[0] - p) / n.dot(d);
			if dist < near {
				return false;
			}
			if thing != s.thing || s.kind == Kind::Cross {
				return true;
			}
			let x = &things[thing as usize];
			let v = x.mesh.indices[t as usize].map(|v| x.topo.weld[v as usize]);
			let shared = v.iter().filter(|v| s.own.contains(v)).count();
			if s.own[2] == NONE {
				// the triangles at an edge do not hide it
				return shared < 2;
			}
			// a smooth outline is not that of the flat triangles: those round it may lie before it
			shared < 3 && (n.normalize_or_zero().dot(d).abs() > s.steep || dist > s.near && shared == 0)
		}).is_none()
	};
	// what lies on both sides of the line, two pixels and a half away
	let sides = |p: Vec3| {
		let d = eye.ray(p).0;
		let side = d.cross(s.p[1] - s.p[0]).normalize_or_zero() * (2.5 * eye.clip(p).w * 2.0 / HEIGHT / eye.vp.row(1).truncate().length().max(1e-9));
		[side, -side].map(|x| {
			let q = p + x;
			let (o, dir) = match eye.along {
				Some(d) => (q + d * solid.size * 2.0, -d),
				None => (eye.at, (q - eye.at).normalize_or_zero()),
			};
			solid.tree.ray_where(o, dir, f32::MAX, |k, _| { let t = solid.of[k as usize].0; t == s.thing || w.hides[t as usize] }).filter(|h| solid.of[h.tri as usize].0 == s.thing)
		})
	};
	let hard = matches!(s.kind, Kind::Contour | Kind::Crease) && s.own[2] == NONE;
	let state = |k: f32| {
		let p = at(k);
		if !clear(p) {
			return Seen::Hidden;
		}
		if !hard && !(outline && s.kind == Kind::Contour) {
			return Seen::Yes;
		}
		match sides(p) {
			[Some(a), Some(b)] => {
				let turn = |h: &Hit| { let t = &solid.corners[h.tri as usize]; (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero() };
				let (na, nb) = (turn(&a), turn(&b));
				let off = |n: Vec3| n.dot(p - a.point).abs().max(n.dot(p - b.point).abs());
				if hard && na.dot(nb).abs() > 0.9995 && off(na) < a.point.distance(b.point) * 0.03 { Seen::Flat } else { Seen::Yes }
			}
			_ if s.kind == Kind::Contour => Seen::Outline,
			_ => Seen::Yes,
		}
	};
	let n = (px / STEP).ceil().clamp(1.0, 4096.0) as usize;
	let list: Vec<Seen> = (0..n).map(|i| state((i as f32 + 0.5) / n as f32)).collect();
	let mut out: Vec<Run> = Vec::new();
	let mut begin = 0.0f32;
	for i in 0..n {
		if i + 1 < n && list[i + 1] == list[i] {
			continue;
		}
		let end = if i + 1 == n {
			1.0
		} else {
			// where exactly it goes behind something
			let (mut a, mut b) = ((i as f32 + 0.5) / n as f32, (i as f32 + 1.5) / n as f32);
			for _ in 0..4 {
				let m = (a + b) * 0.5;
				if state(m) == list[i] { a = m } else { b = m }
			}
			(a + b) * 0.5
		};
		out.push(Run { seen: list[i], p: vec![at(begin), at(end)], px: (end - begin) * px });
		begin = end;
	}
	out
}
fn joined(l: Vec<Run>) -> Vec<Run> {
	let mut out: Vec<Run> = Vec::new();
	for r in l {
		match out.last_mut() {
			Some(o) if o.seen == r.seen => {
				o.p.extend(&r.p[1..]);
				o.px += r.px;
			}
			_ => out.push(r),
		}
	}
	out
}
/// Points that change nothing are left out: none lies farther than this from the line, in pixels.
fn thin(p: Vec<Vec3>, eye: &Eye) -> Vec<Vec3> {
	const FAR: f32 = 0.12;
	if p.len() < 3 {
		return p;
	}
	let q: Vec<Vec2> = p.iter().map(|p| eye.px(eye.clip(*p))).collect();
	let mut keep = vec![false; p.len()];
	(keep[0], keep[p.len() - 1]) = (true, true);
	let mut stack = vec![(0, p.len() - 1)];
	while let Some((a, b)) = stack.pop() {
		if b < a + 2 {
			continue;
		}
		let d = q[b] - q[a];
		let l = d.length_squared();
		let off = |x: Vec2| if l > 0.0 { let t = ((x - q[a]).dot(d) / l).clamp(0.0, 1.0); (q[a] + d * t).distance(x) } else { x.distance(q[a]) };
		let (m, far) = (a + 1..b).map(|i| (i, off(q[i]))).max_by(|x, y| x.1.total_cmp(&y.1)).unwrap();
		if far > FAR {
			keep[m] = true;
			stack.extend([(a, m), (m, b)]);
		}
	}
	p.into_iter().zip(keep).filter(|x| x.1).map(|x| x.0).collect()
}

fn work(things: &[Thing], solid: &Solid, cross: &[Seg], eye: &Eye, w: &Wish, outline: bool) -> Vec<Line> {
	let mut segs = Vec::new();
	for (i, x) in things.iter().enumerate().filter(|x| w.things[x.0]) {
		edges_of(i as u32, x, eye, w, &mut segs);
	}
	segs.extend(cross);
	let runs: Vec<Vec<Run>> = segs.par_iter().with_min_len(64).map(|s| look(s, solid, things, eye, w, outline)).collect();
	// what is not in the picture ends a line
	let kept: Vec<usize> = (0..segs.len()).filter(|i| !runs[*i].is_empty()).collect();
	let segs: Vec<Seg> = kept.iter().map(|i| segs[*i]).collect();
	let mut runs: Vec<Vec<Run>> = {
		let mut r: Vec<Option<Vec<Run>>> = runs.into_iter().map(Some).collect();
		kept.iter().map(|i| r[*i].take().unwrap()).collect()
	};
	let list: Vec<_> = chains(&segs).into_iter().map(|(c, closed)| {
		let first = segs[c[0].0 as usize];
		let l: Vec<Run> = c.into_iter().flat_map(|(i, back)| {
			let mut l = std::mem::take(&mut runs[i as usize]);
			if back {
				l.reverse();
				l.iter_mut().for_each(|r| r.p.reverse());
			}
			l
		}).collect();
		(first, l, closed)
	}).collect();
	list.into_par_iter()
		.flat_map_iter(|(s, l, mut closed)| {
			let mut l = joined(l);
			if closed && l.len() > 1 {
				// begin a ring where it changes
				if l[0].seen == l[l.len() - 1].seen {
					let first = l.remove(0);
					l.push(first);
					l = joined(l);
				}
				closed = l.len() == 1;
			}
			// a flicker of a pixel or two is not a change
			while l.len() > 1 {
				let Some(i) = (0..l.len()).filter(|i| l[*i].px < 3.0).min_by(|a, b| l[*a].px.total_cmp(&l[*b].px)) else { break };
				l[i].seen = match (i.checked_sub(1).map(|i| &l[i]), l.get(i + 1)) {
					(Some(a), Some(b)) => if a.px > b.px { a.seen } else { b.seen },
					(Some(a), None) | (None, Some(a)) => a.seen,
					_ => break,
				};
				l = joined(l);
			}
			l.into_iter().map(|r| Line { thing: s.thing, kind: s.kind, seen: r.seen, closed, px: r.px, p: thin(r.p, eye) }).collect::<Vec<_>>()
		})
		.collect()
}

type Memory<T> = LazyLock<Mutex<Vec<(u64, Arc<T>)>>>;
/// The value of a key: a remembered one, or a new one in place of the oldest.
fn recall<T>(m: &Memory<T>, k: u64, room: usize, make: impl FnOnce() -> T) -> Arc<T> {
	if let Some(x) = m.lock().iter().find(|x| x.0 == k) {
		return x.1.clone();
	}
	// others may work meanwhile: nothing is locked while threads wait for each other
	let x = Arc::new(make());
	let mut l = m.lock();
	if l.len() >= room {
		l.remove(0);
	}
	l.push((k, x.clone()));
	x
}
static EVAL: LazyLock<Evaluator> = LazyLock::new(Evaluator::new);
static TOPO: LazyLock<Mutex<FxHashMap<u64, Arc<Topo>>>> = LazyLock::new(Default::default);
static SOLID: Memory<Solid> = LazyLock::new(Default::default);
static CROSS: Memory<Vec<Seg>> = LazyLock::new(Default::default);
static LINES: Memory<Vec<Line>> = LazyLock::new(Default::default);

fn below(a: &Args, o: Id<Object>, root: Id<Object>) -> bool {
	let mut o = o;
	for _ in 0..256 {
		if o == root {
			return true;
		}
		match a.c.doc.objects.get(o) {
			Some(x) if x.parent != Id::NONE => o = x.parent,
			_ => return false,
		}
	}
	false
}
/// The modifier: lines of the scene as the camera sees them now, beside what is there already.
pub(super) fn line_art(a: &Args, v: &mut Vec<Piece>) {
	let doc = a.c.doc;
	let r = &doc.active_scene().render;
	let aspect = r.width.max(1) as f32 / r.height.max(1) as f32;
	// drawings are neither drawn nor in the way; the document is already animated
	let mut d = doc.clone();
	d.drawings = Default::default();
	let e = EVAL.evaluate(d, &Options { time: a.c.time, render: a.c.render, aspect, camera: Id::NONE });
	let Some(lens) = e.camera.filter(|l| l.kind != CameraKind::Panoramic) else { return };
	let eye = Eye::of(&lens, aspect);
	let list: Vec<_> = e.instances.iter().filter(|i| i.volume.is_none() && !i.mesh.indices.is_empty()).collect();
	// ---- who is drawn, and who hides what is behind
	let (names, glass) = (a.s("objects"), a.s("see_through"));
	let is = |l: &str, o: Id<Object>| l.split(',').any(|n| doc.objects.get(o).is_some_and(|o| wild(n.trim(), &o.name)));
	let of: Option<FxHashSet<Id<Object>>> = a.value("collection").as_ref().and_then(|r| r.id::<Collection>()).map(|c| doc.collection_tree(c).into_iter().filter_map(|c| doc.collections.get(c)).flat_map(|c| c.objects.clone()).collect());
	let one = a.object("object");
	let drawn = |i: &r3d_eval::Instance| {
		(names.is_empty() || is(&names, i.object) || is(&names, i.root))
			&& of.as_ref().is_none_or(|l| l.contains(&i.object) || l.contains(&i.root))
			&& one.is_none_or(|o| below(a, i.object, o) || below(a, i.root, o))
	};
	let hidden = a.s("show") == "hidden";
	let w = Wish {
		contour: a.b("contour"),
		crease: a.b("crease").then(|| a.f("angle").to_bits()),
		border: a.b("border"),
		cross: a.b("intersections"),
		marks: a.s("marks"),
		hidden,
		things: list.iter().map(|i| drawn(i)).collect(),
		hides: list.iter().map(|i| glass.is_empty() || !is(&glass, i.object) && !is(&glass, i.root)).collect(),
	};
	if !w.things.iter().any(|x| *x) {
		return;
	}
	let bits = |m: &Mat4| m.to_cols_array().map(f32::to_bits);
	let scene = key(list.iter().map(|i| (i.mesh.key, bits(&i.matrix))).collect::<Vec<_>>());
	let outline = a.f("outline") != 1.0;
	let k = key((scene, bits(&eye.vp), &w, outline));
	let found = recall(&LINES, k, 16, || {
		let things = things(&list);
		let solid = recall(&SOLID, scene, 2, || {
			let corners: Vec<[Vec3; 3]> = things.par_iter().flat_map(|x| x.mesh.indices.par_iter().map(|t| t.map(|v| x.m.transform_point3(x.mesh.positions[v as usize])))).collect();
			let of = things.iter().enumerate().flat_map(|(i, x)| (0..x.mesh.indices.len() as u32).map(move |t| (i as u32, t))).collect();
			let b = corners.iter().flatten().fold((Vec3::MAX, Vec3::MIN), |b, p| (b.0.min(*p), b.1.max(*p)));
			Solid { tree: Tris::new(&corners), of, corners, size: (b.1 - b.0).length().max(1e-9) }
		});
		// these do not change with the view
		let cross = if w.cross { recall(&CROSS, key((scene, &w.things)), 4, || crossings(&solid, &things, &w)) } else { Default::default() };
		work(&things, &solid, &cross, &eye, &w, outline)
	});
	strokes(a, &e, &list, &found, &eye, v);
}
fn things(list: &[&r3d_eval::Instance]) -> Vec<Thing> {
	let l = list
		.par_iter()
		.map(|i| {
			let old = TOPO.lock().get(&i.mesh.key).cloned();
			let topo = old.unwrap_or_else(|| Arc::new(Topo::new(&i.mesh)));
			TOPO.lock().insert(i.mesh.key, topo.clone());
			Thing { mesh: i.mesh.clone(), topo, m: i.matrix }
		})
		.collect();
	let now: FxHashSet<u64> = list.iter().map(|i| i.mesh.key).collect();
	let mut t = TOPO.lock();
	if t.len() > now.len() * 2 + 64 {
		t.retain(|k, _| now.contains(k));
	}
	l
}
fn strokes(a: &Args, e: &EvalScene, list: &[&r3d_eval::Instance], found: &[Line], eye: &Eye, v: &mut Vec<Piece>) {
	let here = if a.c.object == Id::NONE { Mat4::IDENTITY } else { a.c.matrix(a.c.object) };
	let home = (here * layer_matrix(a.c, a.layer)).inverse();
	// widths are lengths in the space of the layer
	let k = home.determinant().abs().cbrt();
	let unit = 2.0 / HEIGHT / eye.vp.row(1).truncate().length().max(1e-9) * k;
	let (width, inner, outer, least) = (a.f("width"), a.f("inner"), a.f("outline"), a.f("shortest"));
	let (color, from, dash) = (a.color("color"), a.s("color_from"), a.f("dash"));
	let hidden = a.s("show") == "hidden";
	let n = v.len() as u32;
	let l: Vec<Piece> = found
		.par_iter()
		.enumerate()
		.filter(|(_, l)| (l.seen == Seen::Hidden) == hidden && l.seen != Seen::Flat && l.px >= least && l.p.len() > 1)
		.map(|(i, l)| {
			let x = list[l.thing as usize];
			let o = e.doc.objects.get(x.object);
			let px = width * if l.kind != Kind::Contour { inner } else if l.seen == Seen::Outline { outer } else { 1.0 };
			// as wide in the picture wherever it is
			let far: Vec<f32> = l.p.iter().map(|p| eye.clip(*p).w * unit * px).collect();
			let wide = far.iter().fold(0.0f32, |a, b| a.max(*b)).max(1e-12);
			let mut p: Vec<Vec3> = l.p.iter().map(|p| home.transform_point3(*p)).collect();
			let mut w: Vec<f32> = far.iter().map(|f| f / wide).collect();
			if l.closed && p.first().zip(p.last()).is_some_and(|(a, b)| a.distance(*b) < wide * 0.01) {
				p.pop();
				w.pop();
			}
			let c = match from.as_str() {
				"object" => o.map(|o| o.color),
				"material" => x.materials.first().copied().flatten().and_then(|m| e.doc.materials.get(m)).map(|m| m.viewport_color),
				_ => None,
			};
			let mid = far[far.len() / 2] / px.max(1e-6);
			let s = Stroke {
				name: format!("{} {}", o.map_or("", |o| o.name.as_str()), l.kind.name()),
				points: p.into(),
				pressure: w.into(),
				cyclic: l.closed,
				width: wide,
				stroke_color: c.map_or(color, |c| c.truncate().extend(color.w)),
				dash: if dash > 0.0 { vec![dash * mid, dash * mid * 0.7] } else { Vec::new() },
				fill: false,
				stroke: true,
				..Default::default()
			};
			Piece::new(s, n + i as u32)
		})
		.collect();
	v.extend(l);
}
