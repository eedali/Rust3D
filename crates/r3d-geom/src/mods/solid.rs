//! Solidify: sheets with a thickness.
use super::{at, def, factor, group, invert, len, remake, shift_material, weights};
use crate::edit::extrude::even_offset;
use crate::flat::{self, Build, Fans, Lists};
use crate::modifier::{ModCtx, register as reg};
use crate::normals;
use crate::topo::{NIL, behind};
use anyhow::Result;
use glam::{DMat3, DVec3, Vec3};
use r3d_core::defs::PropDef;
use r3d_core::{AttrData, Domain, Mesh, attr};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

/// The point nearest to the origin that lies at given distances along given normals, or comes closest to doing so.
fn meet(planes: &[(Vec3, f32)]) -> Vec3 {
	let mut l: Vec<(Vec3, f32)> = Vec::with_capacity(planes.len());
	for &(n, d) in planes {
		if n != Vec3::ZERO && !l.iter().any(|m| m.0.dot(n) > 0.99999 && (m.1 - d).abs() < 1e-9) {
			l.push((n, d));
		}
	}
	match l.len() {
		0 => Vec3::ZERO,
		1 => l[0].0 * l[0].1,
		_ => {
			let (mut a, mut b) = (DMat3::ZERO, DVec3::ZERO);
			for &(n, d) in &l {
				let n = n.as_dvec3();
				a += DMat3::from_cols(n * n.x, n * n.y, n * n.z);
				b += n * d as f64;
			}
			let x = ((a + DMat3::from_diagonal(DVec3::splat(l.len() as f64 * 1e-6))).inverse() * b).as_vec3();
			let most = l.iter().map(|x| x.1.abs()).fold(0.0, f32::max);
			x.clamp_length_max(most * 5.0)
		}
	}
}

struct Setup {
	/// distance of the outer and the inner layer along the normal
	out: f32,
	inn: f32,
	flip: bool,
	size: Vec<f32>,
	rim: bool,
	rim_only: bool,
	even: bool,
}

/// What a corner of the result was made for.
#[derive(Clone, Copy, PartialEq)]
enum Part {
	Outer,
	Inner,
	Rim,
}

/// Which way the surface goes when it gets thicker.
fn ways(m: &Mesh, s: &Setup) -> Vec<Vec3> {
	if !s.even {
		return normals::vertex_normals(m);
	}
	let (fans, cf, fnor) = (Fans::new(m), flat::corner_faces(m), normals::face_normals(m));
	(0..m.verts()).into_par_iter().with_min_len(1024).map(|v| even_offset(&fans.of(v).iter().map(|&c| fnor[cf[c as usize] as usize]).collect::<Vec<_>>())).collect()
}
/// Two whole layers. Their connectivity is known, nothing has to be looked up. None: something is loose.
fn layers(m: &Mesh, s: &Setup, dir: &[Vec3], sides: &[u8], kind: &mut Vec<Part>) -> Option<Mesh> {
	let mut used = vec![false; m.verts()];
	m.corner_verts.iter().for_each(|&v| used[v as usize] = true);
	if used.contains(&false) || sides.contains(&0) {
		return None;
	}
	let (nv, ne, nf, nc) = (m.verts() as u32, m.edges.len() as u32, m.faces() as u32, m.corners() as u32);
	let layer = |t: f32| m.positions.par_iter().zip(dir).zip(&s.size).map(move |((p, d), k)| *p + *d * t * *k);
	let mut pos: Vec<Vec3> = Vec::with_capacity(2 * nv as usize);
	pos.par_extend(layer(s.out));
	pos.par_extend(layer(s.inn));
	let rim = if s.rim { sides.iter().filter(|s| **s == 1).count() } else { 0 };
	/// Elements twice, the second time changed, and room for more.
	fn twice<T: Copy + Send + Sync>(l: &[T], more: usize, low: impl Fn(T) -> T + Sync) -> Vec<T> {
		let mut o = Vec::with_capacity(2 * l.len() + more);
		o.par_extend(l.par_iter().with_min_len(8192).copied().chain(l.par_iter().with_min_len(8192).map(|x| low(*x))));
		o
	}
	let count = |n: u32, more: usize| twice(&(0..n).collect::<Vec<_>>(), more, |i| i);
	let mut l = Lists { verts: count(nv, 0), edges: count(ne, rim), faces: count(nf, rim), corners: count(nc, 4 * rim) };
	let mut edges = twice(&m.edges, rim, |e| e.map(|v| v + nv));
	let mut off = m.face_offsets.to_vec();
	off.extend(m.face_offsets[1..].iter().map(|o| o + nc));
	// the inner faces run the other way round
	flat::by_faces(m, &mut l.corners[nc as usize..], |f, l| l.iter_mut().zip(behind(m.face_range(f))).for_each(|(l, c)| *l = c as u32));
	let mut cv = twice(&m.corner_verts, 4 * rim, |v| v);
	cv[nc as usize..].par_iter_mut().with_min_len(8192).zip(&l.corners[nc as usize..]).for_each(|(v, c)| *v = nv + m.corner_verts[*c as usize]);
	let mut ce = twice(&m.corner_edges, 4 * rim, |e| e);
	flat::by_faces(m, &mut ce[nc as usize..], |f, l| {
		let e = &m.corner_edges[m.face_range(f)];
		(0..l.len()).for_each(|i| l[i] = ne + e[l.len() - 1 - i]);
	});
	kind.resize(nf as usize, Part::Outer);
	kind.resize(2 * nf as usize, Part::Inner);
	if rim > 0 {
		let mut post = vec![NIL; nv as usize];
		for f in 0..nf {
			let r = m.face_range(f as usize);
			for c in r.clone().filter(|&c| sides[m.corner_edges[c] as usize] == 1) {
				let n = if c + 1 == r.end { r.start } else { c + 1 };
				let (p, q) = (m.corner_verts[c], m.corner_verts[n]);
				let mut up = |v: u32| {
					if post[v as usize] == NIL {
						post[v as usize] = edges.len() as u32;
						edges.push([v, v + nv]);
						l.edges.push(NIL);
					}
					post[v as usize]
				};
				let e = m.corner_edges[c];
				ce.extend([e, up(p), e + ne, up(q)]);
				cv.extend([q, p, p + nv, q + nv]);
				l.corners.extend([n as u32, c as u32, c as u32, n as u32]);
				l.faces.push(f);
				off.push(cv.len() as u32);
				kind.push(Part::Rim);
			}
		}
	}
	Some(l.mesh(m, pos, edges, off, cv, ce))
}

/// Both layers over the same vertices: fast, for surfaces that know their outside.
fn simple(m: &Mesh, s: &Setup, kind: &mut Vec<Part>) -> Mesh {
	let dir = ways(m, s);
	let mut sides = vec![0u8; m.edges.len()];
	m.corner_edges.iter().for_each(|&e| sides[e as usize] = sides[e as usize].saturating_add(1));
	if !s.rim_only && let Some(r) = layers(m, s, &dir, &sides, kind) {
		return r;
	}
	let fans = Fans::new(m);
	let mut b = Build { pos: (0..m.verts()).map(|v| m.positions[v] + dir[v] * s.out * s.size[v]).collect(), verts: (0..m.verts() as u32).collect(), ..Default::default() };
	let mut low = vec![NIL; m.verts()];
	let on_rim: Vec<bool> = {
		let mut l = vec![false; m.verts()];
		m.edges.iter().zip(&sides).filter(|x| *x.1 == 1).for_each(|(e, _)| e.iter().for_each(|&v| l[v as usize] = true));
		l
	};
	for v in 0..m.verts() {
		if !fans.of(v).is_empty() && (!s.rim_only || on_rim[v]) {
			low[v] = b.vert(m.positions[v] + dir[v] * s.inn * s.size[v], v as u32);
		}
	}
	let all: Vec<u32> = (0..m.corners() as u32).collect();
	for f in 0..m.faces() {
		b.face(m.face_verts(f), &all[m.face_range(f)], f as u32);
	}
	kind.resize(m.faces(), Part::Outer);
	if !s.rim_only {
		let (mut v, mut c) = (Vec::new(), Vec::new());
		for f in 0..m.faces() {
			v.clear();
			c.clear();
			c.extend(behind(m.face_range(f)).map(|c| c as u32));
			v.extend(c.iter().map(|&c| low[m.corner_verts[c as usize] as usize]));
			b.face(&v, &c, f as u32);
		}
		kind.resize(2 * m.faces(), Part::Inner);
	}
	for (e, &[p, q]) in m.edges.iter().enumerate() {
		b.edges.push(([p, q], e as u32));
		if !s.rim_only && low[p as usize] != NIL && low[q as usize] != NIL {
			b.edges.push(([low[p as usize], low[q as usize]], e as u32));
		}
	}
	if s.rim {
		for f in 0..m.faces() {
			let r = m.face_range(f);
			for c in r.clone().filter(|&c| sides[m.corner_edges[c] as usize] == 1) {
				let n = if c + 1 == r.end { r.start } else { c + 1 };
				let (p, q) = (m.corner_verts[c], m.corner_verts[n]);
				b.face(&[q, p, low[p as usize], low[q as usize]], &[n as u32, c as u32, c as u32, n as u32], f as u32);
				kind.push(Part::Rim);
			}
		}
	}
	b.finish(m)
}

/// Every side of every face is a sheet of its own; round an edge, sides that look at each other are joined. This works
/// for any number of faces on an edge and any orientation.
fn complex(m: &Mesh, s: &Setup, kind: &mut Vec<Part>) -> Mesh {
	let mut b = Build::default();
	let fnor = normals::face_normals(m);
	let cf = flat::corner_faces(m);
	let (at, by) = flat::buckets(m.edges.len(), m.corners(), |c| m.corner_edges[c]);
	let next = |c: usize| { let r = m.face_range(cf[c] as usize); if c + 1 == r.end { r.start } else { c + 1 } };
	// node 2c + 0 is the front of corner c, 2c + 1 its back
	let mut pairs: Vec<(u32, u32)> = Vec::with_capacity(m.corners() * 2);
	let mut open = Vec::new();
	for (e, &[p, q]) in m.edges.iter().enumerate() {
		let l = &by[at[e] as usize..at[e + 1] as usize];
		if l.len() == 1 {
			open.push(l[0] as usize);
		}
		if l.len() < 2 {
			continue;
		}
		let d = (m.positions[q as usize] - m.positions[p as usize]).normalize_or(Vec3::Z);
		let x = d.any_orthonormal_vector();
		let y = d.cross(x);
		let mut l: Vec<(f32, usize, bool)> = l
			.iter()
			.map(|&c| {
				let along = m.corner_verts[c as usize] == p;
				let u = fnor[cf[c as usize] as usize].cross(if along { d } else { -d });
				(u.dot(y).atan2(u.dot(x)), c as usize, along)
			})
			.collect();
		l.sort_by(|a, b| a.0.total_cmp(&b.0));
		for i in 0..l.len() {
			let (a, b) = (l[i], l[(i + 1) % l.len()]);
			// corner of a face at the end p or q, on the side looking onwards round the edge
			let node = |x: (f32, usize, bool), at_p: bool, onwards: bool| {
				let c = if x.2 == at_p { x.1 } else { next(x.1) };
				2 * c as u32 + (x.2 != onwards) as u32
			};
			for at_p in [true, false] {
				pairs.push((node(a, at_p, true), node(b, at_p, false)));
			}
		}
	}
	let root = super::unite(2 * m.corners(), pairs.into_iter());
	let mut planes: Vec<Vec<(Vec3, f32)>> = Vec::new();
	let mut id = vec![NIL; 2 * m.corners()];
	for i in 0..root.len() {
		let (r, c) = (root[i] as usize, i / 2);
		if id[r] == NIL {
			id[r] = b.vert(m.positions[m.corner_verts[c] as usize], m.corner_verts[c]);
			planes.push(Vec::new());
		}
		id[i] = id[r];
		let n = fnor[cf[c] as usize];
		planes[id[i] as usize].push(if i % 2 == 0 { (n, s.out) } else { (-n, -s.inn) });
	}
	let move_by: Vec<Vec3> = planes
		.par_iter()
		.map(|l| {
			if s.even {
				meet(l)
			} else {
				let n = l.iter().map(|x| x.0).sum::<Vec3>().normalize_or_zero();
				n * l.iter().map(|x| x.1).sum::<f32>() / l.len() as f32
			}
		})
		.collect();
	for (v, d) in move_by.iter().enumerate() {
		b.pos[v] += *d * s.size[b.verts[v] as usize];
	}
	for side in 0..2 {
		if side == 1 && s.rim_only {
			break;
		}
		for f in 0..m.faces() {
			let mut c: Vec<u32> = m.face_range(f).map(|c| c as u32).collect();
			if side == 1 {
				c[1..].reverse();
			}
			let v: Vec<u32> = c.iter().map(|&c| id[2 * c as usize + side]).collect();
			b.face(&v, &c, f as u32);
			for c in m.face_range(f) {
				b.edges.push(([id[2 * c + side], id[2 * next(c) + side]], m.corner_edges[c]));
			}
			kind.push(if side == 0 { Part::Outer } else { Part::Inner });
		}
	}
	if s.rim {
		// where more than two borders meet at a vertex, a gap in the shape of a polygon stays
		let mut gaps: FxHashMap<u32, (u32, u32)> = Default::default();
		for c in open {
			let n = next(c);
			let mut q = vec![(id[2 * n], n as u32), (id[2 * c], c as u32), (id[2 * c + 1], c as u32), (id[2 * n + 1], n as u32)];
			for (x, y) in [(2, 1), (0, 3)] {
				if q[x].0 != q[y].0 {
					gaps.insert(q[x].0, (q[y].0, q[x].1));
				}
			}
			q.dedup_by_key(|x| x.0);
			if q[0].0 == q[q.len() - 1].0 {
				q.pop();
			}
			if q.len() > 2 {
				let (v, c2): (Vec<u32>, Vec<u32>) = q.into_iter().unzip();
				b.face(&v, &c2, cf[c]);
				kind.push(Part::Rim);
			}
		}
		let mut starts: Vec<u32> = gaps.keys().copied().collect();
		starts.sort_unstable();
		for s in starts {
			let (mut v, mut c) = (Vec::new(), Vec::new());
			let mut at = s;
			while let Some((n, k)) = gaps.remove(&at) {
				v.push(at);
				c.push(k);
				at = n;
			}
			if at == s && v.len() > 2 {
				b.face(&v, &c, cf[c[0] as usize]);
				kind.push(Part::Rim);
			}
		}
	}
	b.finish(m)
}

/// A plate under a surface: its faces come first and stay where they are.
pub(super) fn plate(m: &Mesh, t: f32) -> Mesh {
	let s = Setup { out: 0.0, inn: -t, flip: false, size: vec![1.0; m.verts()], rim: true, rim_only: false, even: false };
	let mut kind = Vec::new();
	let mut sides = vec![0i32; m.edges.len()];
	(0..m.corners()).for_each(|c| sides[m.corner_edges[c] as usize] += if m.edges[m.corner_edges[c] as usize][0] == m.corner_verts[c] { 1 } else { 100 });
	if sides.iter().all(|s| matches!(s, 0 | 1 | 100 | 101)) { simple(m, &s, &mut kind) } else { complex(m, &s, &mut kind) }
}

fn solidify(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let t = c.f("thickness");
	let o = c.f("offset");
	let (out, inn) = (t * (o + 1.0) * 0.5, t * (o - 1.0) * 0.5);
	let turned = out < inn;
	let (out, inn) = if turned { (inn, out) } else { (out, inn) };
	let w = weights(c, m, "vertex_group", "invert_vertex_group");
	let low = c.f("thickness_vertex_group");
	let mut size: Vec<f32> = (0..m.verts()).map(|v| low + (1.0 - low) * at(&w, v)).collect();
	let clamp = c.f("thickness_clamp");
	if clamp > 0.0 {
		// no thicker than the shortest edge allows
		let mut near = vec![f32::MAX; m.verts()];
		for e in m.edges.iter() {
			let l = m.positions[e[0] as usize].distance(m.positions[e[1] as usize]);
			e.iter().for_each(|&v| near[v as usize] = near[v as usize].min(l));
		}
		size.iter_mut().zip(&near).for_each(|(s, l)| *s = s.min(l * clamp / t.abs().max(1e-20)));
	}
	let rim_only = c.b("use_rim_only");
	let s = Setup { out, inn, flip: c.b("use_flip_normals"), size, rim: c.b("use_rim") || rim_only, rim_only, even: c.b("use_even_offset") };
	let mut kind = Vec::new();
	let mut r = if c.s("solidify_mode") == "non_manifold" { complex(m, &s, &mut kind) } else { simple(m, &s, &mut kind) };
	r.attrs.remove(attr::NORMAL);
	let (mi, mr) = (c.i("material_offset") as i32, c.i("material_offset_rim") as i32);
	if mi != 0 || mr != 0 {
		let mut l = r.ints(attr::MATERIAL).map_or_else(|| vec![0; r.faces()], |b| b.to_vec());
		let (fi, fr) = (shift_material(m, mi), shift_material(m, mr));
		l.iter_mut().zip(&kind).for_each(|(x, k)| *x = match k { Part::Outer => *x, Part::Inner => fi(*x), Part::Rim => fr(*x) });
		r.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(l.into()));
	}
	let cr = ["edge_crease_outer", "edge_crease_inner", "edge_crease_rim"].map(|n| c.f(n));
	if cr.iter().any(|x| *x > 0.0) {
		// edges between the rim and a layer, and those across the rim
		let mut l = r.floats(attr::CREASE).map_or_else(|| vec![0.0; r.edges.len()], |b| b.to_vec());
		for f in (0..r.faces()).filter(|&f| kind[f] == Part::Rim) {
			for (i, c) in r.face_range(f).enumerate() {
				let e = &mut l[r.corner_edges[c] as usize];
				*e = e.max(cr[[0, 2, 1, 2].get(i).copied().unwrap_or(2)]);
			}
		}
		r.set_attr(attr::CREASE, Domain::Edge, AttrData::F32(l.into()));
	}
	if s.flip {
		r3d_core::commands::flip_faces(&mut r);
	}
	*m = r;
	Ok(())
}

pub(super) fn register() {
	reg(
		def("solidify", "Solidify", "generate", "Give sheets a thickness", [
			PropDef::choice("solidify_mode", &["extrude", "non_manifold"]).desc("Simple is fast; complex also handles edges with more than two faces and faces that look different ways"),
			len("thickness", 0.01),
			PropDef::new("offset", -1.0).range(-1.0, 1.0).desc("-1 grows inwards, 1 outwards, 0 to both sides"),
			PropDef::new("use_even_offset", false).desc("Keep the thickness at corners"),
			PropDef::new("use_rim", true).desc("Close the gap along open borders"),
			PropDef::new("use_rim_only", false).desc("Only the rim, no second layer"),
			PropDef::new("use_flip_normals", false),
			PropDef::new("thickness_clamp", 0.0).range(0.0, 2.0).desc("No thicker than this share of the shortest edge; 0 = off"),
			group(),
			invert(),
			factor("thickness_vertex_group", 0.0).desc("Thickness where the group has no weight"),
			PropDef::new("material_offset", 0).desc("Slots further for the inner layer"),
			PropDef::new("material_offset_rim", 0).desc("Slots further for the rim"),
			factor("edge_crease_inner", 0.0),
			factor("edge_crease_outer", 0.0),
			factor("edge_crease_rim", 0.0),
		]),
		|c, g| remake(g, |m| solidify(c, m)),
	);
}

#[cfg(test)]
mod tests {
	use super::super::tests::with;
	use crate::{prim, testing::*};
	use serde_json::json;
	#[test]
	fn sheets_become_solids() {
		for mode in ["extrude", "non_manifold"] {
			let m = with(&prim::grid(2.0, 4, 4), "solidify", json!({ "solidify_mode": mode, "thickness": 0.5 }));
			assert!(closed(&m) && euler(&m) == 2 && (volume(&m) - 2.0).abs() < 1e-4, "{mode} {}", volume(&m));
			assert!((m.bounds().unwrap().0.z + 0.5).abs() < 1e-6 && m.bounds().unwrap().1.z.abs() < 1e-6);
			let m = with(&prim::grid(2.0, 4, 4), "solidify", json!({ "solidify_mode": mode, "thickness": -0.5 }));
			assert!(closed(&m) && (volume(&m) - 2.0).abs() < 1e-4 && (m.bounds().unwrap().1.z - 0.5).abs() < 1e-6);
			// a hollow cube with walls of the same thickness everywhere
			let m = with(&prim::cube(2.0), "solidify", json!({ "solidify_mode": mode, "thickness": 0.25, "use_even_offset": true }));
			assert!(closed(&m) && (volume(&m) - (8.0 - 1.5f64.powi(3))).abs() < 1e-3, "{mode} {}", volume(&m));
			let m = with(&prim::cube(2.0), "solidify", json!({ "solidify_mode": mode, "thickness": 0.25, "offset": 1.0, "use_even_offset": true }));
			assert!((volume(&m) - (2.5f64.powi(3) - 8.0)).abs() < 1e-2, "{mode} {}", volume(&m));
		}
	}
	#[test]
	fn three_walls_on_an_edge() {
		// a T of plates: every wall as thick as the others, and no holes
		let m = zoo().pop().unwrap();
		let s = with(&m, "solidify", json!({ "solidify_mode": "non_manifold", "thickness": 0.1, "offset": 0.0, "use_even_offset": true }));
		assert!(closed(&s), "{}", euler(&s));
		assert!((volume(&s) - area(&m) * 0.1).abs() < 0.02, "{} {}", volume(&s), area(&m) * 0.1);
	}
}
