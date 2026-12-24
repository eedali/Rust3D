//! Fewer triangles for the distance, an order the graphics card likes, and shapes for collision.
use crate::flat::{self, Build};
use crate::topo::NIL;
use glam::{Vec2, Vec3};
use meshopt::{SimplifyOptions, SimplifyVertex, VertexDataAdapter};
use r3d_core::{AttrData, Domain, Mesh, attr};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

#[derive(Clone, Default)]
pub struct Reduce<'a> {
	/// triangles to keep
	pub triangles: usize,
	/// largest error as a share of the size; 0 = any
	pub error: f32,
	/// borders of open sheets stay where they are
	pub lock_border: bool,
	/// vertices that may not move
	pub lock: Option<&'a [bool]>,
	/// small separate parts may go
	pub prune: bool,
	/// how much texture coordinates count beside the shape
	pub uv_weight: f32,
}

/// Collapse edges in the order of the damage they do (quadrics, Garland & Heckbert 1997, by meshoptimizer). Seams of the
/// texture, borders of materials and of smooth shading stay in place. Returns the triangles and the error relative to
/// the size.
pub fn reduce(m: &Mesh, o: &Reduce) -> (Mesh, f32) {
	let (tris, faces) = m.tris();
	if tris.is_empty() || tris.len() <= o.triangles {
		return (crate::mods::generate::triangulate(m, "shortest", "clip", 4, false), 0.0);
	}
	// corners that are alike in everything become one vertex; where they differ there is a seam
	let uv = m.uvs();
	let mat = m.ints(attr::MATERIAL);
	let flat_face = m.bools(attr::SHARP_FACE);
	let seam = m.bools(attr::SHARP_EDGE).filter(|b| b.iter().any(|x| *x != 0));
	// corners on both sides of a sharp edge must not be mixed up: number the fans between sharp edges
	let fan = seam.map(|s| fans(m, |e| s[e] != 0));
	let mut id: FxHashMap<(u32, [u32; 2], i32, u32), u32> = FxHashMap::with_capacity_and_hasher(m.verts() * 2, Default::default());
	let mut rep: Vec<u32> = Vec::with_capacity(m.verts() * 2);
	let mut idx: Vec<u32> = Vec::with_capacity(tris.len() * 3);
	for (t, &f) in tris.iter().zip(&faces) {
		let kind = mat.map_or(0, |b| b[f as usize]) * 2 + flat_face.map_or(0, |b| b[f as usize] as i32);
		for &c in t {
			let u = uv.map_or(Vec2::ZERO, |b| b[c as usize]);
			let k = (m.corner_verts[c as usize], [u.x.to_bits(), u.y.to_bits()], kind, fan.as_ref().map_or(0, |f| f[c as usize]));
			idx.push(*id.entry(k).or_insert_with(|| {
				rep.push(c);
				rep.len() as u32 - 1
			}));
		}
	}
	let mut pos: Vec<[f32; 3]> = rep.iter().map(|&c| m.positions[m.corner_verts[c as usize] as usize].to_array()).collect();
	let w = if uv.is_some() { [o.uv_weight; 2] } else { [0.0; 2] };
	let mut at: Vec<f32> = rep.iter().flat_map(|&c| uv.map_or([0.0; 2], |b| b[c as usize].to_array())).collect();
	let lock: Option<Vec<SimplifyVertex>> = o.lock.map(|l| rep.iter().map(|&c| if l[m.corner_verts[c as usize] as usize] { SimplifyVertex::Lock } else { SimplifyVertex::None }).collect());
	let mut opt = SimplifyOptions::None;
	if o.lock_border {
		opt |= SimplifyOptions::LockBorder;
	}
	if o.prune {
		opt |= SimplifyOptions::Prune;
	}
	let mut err = 0.0;
	let limit = if o.error > 0.0 { o.error } else { 1e9 };
	let n = meshopt::simplify_with_update(&mut idx, &mut pos, &mut at, &w, 8, lock.as_deref(), o.triangles.max(1) * 3, limit, opt, Some(&mut err));
	idx.truncate(n);
	// wedges of one vertex are one vertex again
	let mut b = Build::default();
	let mut vid: FxHashMap<(u32, [u32; 3]), u32> = Default::default();
	let mut uvs = Vec::with_capacity(n);
	let cf = flat::corner_faces(m);
	for t in idx.as_chunks::<3>().0 {
		let c = [0, 1, 2].map(|i| rep[t[i] as usize]);
		let v = [0, 1, 2].map(|i| {
			let p = pos[t[i] as usize];
			let old = m.corner_verts[c[i] as usize];
			*vid.entry((old, p.map(|x| (x + 0.0).to_bits()))).or_insert_with(|| {
				b.pos.push(p.into());
				b.verts.push(old);
				b.pos.len() as u32 - 1
			})
		});
		if v[0] != v[1] && v[1] != v[2] && v[2] != v[0] {
			b.face(&v, &c, cf[c[0] as usize]);
			uvs.extend(t.iter().map(|&i| Vec2::new(at[2 * i as usize], at[2 * i as usize + 1])));
		}
	}
	// flags of edges that are still there
	let marked: Vec<&AttrData> = m.attrs.values().filter(|a| a.domain == Domain::Edge).map(|a| &a.data).collect();
	if !marked.is_empty() {
		let mut old: FxHashMap<[u32; 2], u32> = FxHashMap::with_capacity_and_hasher(m.edges.len(), Default::default());
		m.edges.iter().enumerate().for_each(|(i, e)| {
			old.insert([e[0].min(e[1]), e[0].max(e[1])], i as u32);
		});
		for f in 0..b.faces.len() {
			for k in 0..3 {
				let (x, y) = (b.cv[3 * f + k], b.cv[3 * f + (k + 1) % 3]);
				let (p, q) = (b.verts[x as usize], b.verts[y as usize]);
				if let Some(&e) = old.get(&[p.min(q), p.max(q)]) {
					b.edges.push(([x, y], e));
				}
			}
		}
	}
	let mut out = b.finish(m);
	if uv.is_some() && o.uv_weight > 0.0 {
		let name = if m.active_uv.is_empty() { attr::UV.to_string() } else { m.active_uv.clone() };
		out.set_attr(&name, Domain::Corner, AttrData::Vec2(uvs.into()));
	}
	out.attrs.remove(attr::NORMAL);
	(tidy(&out), err)
}

/// Collapsing can lay two triangles on each other; such pairs enclose nothing and go.
fn tidy(m: &Mesh) -> Mesh {
	let mut seen: FxHashMap<[u32; 3], u32> = Default::default();
	let mut drop = vec![false; m.faces()];
	let mut any = false;
	for f in 0..m.faces() {
		let mut k: [u32; 3] = m.face_verts(f)[..3].try_into().unwrap();
		k.sort_unstable();
		if let Some(o) = seen.insert(k, f as u32) {
			(drop[f], drop[o as usize]) = (true, true);
			any = true;
		}
	}
	if !any {
		return m.clone();
	}
	flat::part(m, &(0..m.faces() as u32).filter(|f| !drop[*f as usize]).collect::<Vec<_>>(), &[], &[])
}

/// Number per corner that is the same for corners of a vertex with no stopping edge between them.
pub fn fans(m: &Mesh, stop: impl Fn(usize) -> bool) -> Vec<u32> {
	let mut pairs = Vec::new();
	let (at, by) = flat::buckets(m.edges.len(), m.corners(), |c| m.corner_edges[c]);
	let cf = flat::corner_faces(m);
	let next = |c: u32| { let r = m.face_range(cf[c as usize] as usize); if c as usize + 1 == r.end { r.start as u32 } else { c + 1 } };
	for e in 0..m.edges.len() {
		let l = &by[at[e] as usize..at[e + 1] as usize];
		if l.len() != 2 || stop(e) {
			continue;
		}
		let (a, b) = (l[0], l[1]);
		if m.corner_verts[a as usize] == m.corner_verts[b as usize] {
			pairs.extend([(a, b), (next(a), next(b))]);
		} else {
			pairs.extend([(a, next(b)), (next(a), b)]);
		}
	}
	crate::mods::unite(m.corners(), pairs.into_iter())
}

/// Put triangles, then vertices, into the order in which a graphics card draws them fastest.
pub fn optimize(m: &Mesh) -> Mesh {
	let (tris, faces) = m.tris();
	if tris.is_empty() {
		return m.clone();
	}
	let idx: Vec<u32> = tris.iter().flat_map(|t| t.map(|c| m.corner_verts[c as usize])).collect();
	let bytes: Vec<u8> = m.positions.iter().flat_map(|p| p.to_array()).flat_map(f32::to_ne_bytes).collect();
	let mut best = meshopt::optimize_vertex_cache(&idx, m.verts());
	if let Ok(a) = VertexDataAdapter::new(&bytes, 12, 0) {
		meshopt::optimize_overdraw_in_place(&mut best, &a, 1.05);
	}
	// polygons go where their first triangle goes
	let key = |t: [u32; 3]| { let k = (0..3).min_by_key(|&i| t[i]).unwrap(); [t[k], t[(k + 1) % 3], t[(k + 2) % 3]] };
	let mut where_is: FxHashMap<[u32; 3], Vec<u32>> = Default::default();
	for (t, &f) in idx.as_chunks::<3>().0.iter().zip(&faces) {
		where_is.entry(key([t[0], t[1], t[2]])).or_default().push(f);
	}
	let mut seen = vec![false; m.faces()];
	let mut order = Vec::with_capacity(m.faces());
	for t in best.as_chunks::<3>().0 {
		if let Some(f) = where_is.get_mut(&key([t[0], t[1], t[2]])).and_then(|l| l.pop())
			&& !std::mem::replace(&mut seen[f as usize], true)
		{
			order.push(f);
		}
	}
	order.extend((0..m.faces() as u32).filter(|f| !seen[*f as usize]));
	let mut id = vec![NIL; m.verts()];
	let mut verts = Vec::with_capacity(m.verts());
	let mut put = |v: u32, verts: &mut Vec<u32>| {
		if id[v as usize] == NIL {
			id[v as usize] = verts.len() as u32;
			verts.push(v);
		}
	};
	for &f in &order {
		m.face_verts(f as usize).iter().for_each(|&v| put(v, &mut verts));
	}
	(0..m.verts() as u32).for_each(|v| put(v, &mut verts));
	let mut b = Build { pos: verts.iter().map(|&v| m.positions[v as usize]).collect(), verts, ..Default::default() };
	let all: Vec<u32> = (0..m.corners() as u32).collect();
	for &f in &order {
		b.face(&m.face_verts(f as usize).iter().map(|&v| id[v as usize]).collect::<Vec<_>>(), &all[m.face_range(f as usize)], f);
	}
	b.edges = m.edges.iter().enumerate().map(|(i, e)| (e.map(|v| id[v as usize]), i as u32)).collect();
	let mut out = b.finish(m);
	out.shape_keys = m.shape_keys.iter().map(|k| r3d_core::ShapeKey { positions: { let mut p = vec![Vec3::ZERO; m.verts()]; (0..m.verts()).for_each(|v| p[id[v] as usize] = k.positions[v]); p.into() }, ..k.clone() }).collect();
	out
}

/// Vertices loaded per triangle with a small cache: 0.5 is perfect, 3 the worst.
pub fn cache_misses(m: &Mesh) -> f32 {
	let (t, _) = m.tris();
	let idx: Vec<u32> = t.iter().flat_map(|t| t.map(|c| m.corner_verts[c as usize])).collect();
	meshopt::analyze_vertex_cache(&idx, m.verts(), 16, 0, 0).acmr
}

/// Farthest distance of points on `b` from the surface of `a`.
pub fn distance(a: &Mesh, b: &Mesh) -> f32 {
	let (t, _, _) = crate::bvh::Tris::of(a);
	b.positions.par_iter().filter_map(|p| Some(t.nearest(*p, f32::MAX)?.point.distance(*p))).reduce(|| 0.0, f32::max)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{prim, testing::*};
	#[test]
	fn fewer_triangles_same_shape() {
		let mut m = decorate(prim::uv_sphere(1.0, 128, 64), 1);
		m.attrs.remove(attr::MATERIAL);
		let n = m.triangles();
		for k in [2, 8, 32] {
			if k == 32 {
				// the poles of the texture hold on to their triangles
				m.attrs.remove(attr::UV);
			}
			let (r, _) = reduce(&m, &Reduce { triangles: n / k, uv_weight: 0.1, ..Default::default() });
			r.check().unwrap();
			assert!(r.faces() <= n / k + 2 && r.faces() > n / k / 2, "{k}: {}", r.faces());
			assert!((volume(&r) / volume(&m) - 1.0).abs() < 0.002 * k as f64, "{k} {}", volume(&r));
			assert_eq!(euler(&r), 2, "{k}");
			assert!(distance(&m, &r) < 0.004 * k as f32, "{}", distance(&m, &r));
		}
		for m in zoo() {
			let (r, _) = reduce(&m, &Reduce { triangles: m.triangles() / 2, ..Default::default() });
			r.check().unwrap();
			assert!(r.attrs.contains_key("group:G") || r.verts() == 0);
		}
		let g = prim::grid(2.0, 40, 40);
		let (r, _) = reduce(&g, &Reduce { triangles: 2, ..Default::default() });
		assert!(r.faces() < 30 && (area(&r) - 4.0).abs() < 1e-3, "{}", r.faces());
	}
	#[test]
	fn a_better_order_is_the_same_mesh() {
		for m in zoo() {
			let o = optimize(&m);
			o.check().unwrap();
			assert_eq!((o.verts(), o.edges.len(), o.faces()), (m.verts(), m.edges.len(), m.faces()));
			assert!((area(&o) - area(&m)).abs() < 1e-3);
		}
		let g = prim::uv_sphere(1.0, 200, 100);
		let (a, b) = (cache_misses(&g), cache_misses(&optimize(&g)));
		assert!(b < a * 0.8 && b < 0.8, "{a} {b}");
	}
}
