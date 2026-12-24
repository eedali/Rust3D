//! Booleans. Solids are cut by the manifold-rust library (triangles, exact predicates); what comes back is put together
//! again: triangles of one old face become polygons, and attributes are interpolated on the face they lie on.
use super::{def, object, other_mesh, remake, solid};
use crate::edit::clean;
use crate::flat::{self, Build};
use crate::modifier::{ModCtx, register as reg};
use crate::topo::{NIL, Topo, mix_from, polygon_weights};
use anyhow::{Result, anyhow, bail};
use glam::{DVec3, Mat4, Vec3};
use manifold_rust::manifold::Manifold;
use parking_lot::Mutex;
use manifold_rust::types::{BooleanEngine, Error, MeshGLP, OpType};
use r3d_core::defs::PropDef;
use r3d_core::{AttrData, Buf, Collection, DataKind, Domain, Id, Mesh, ReflectEnum, attr};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Op {
	#[default]
	Difference,
	Union,
	Intersect,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Options {
	/// rational arithmetic throughout: slower, and at home with input that meets itself
	pub exact: bool,
	/// do not even look whether a solid touches or crosses itself
	pub fast: bool,
	/// parts of one mesh may overlap: unite them first
	pub own: bool,
}
/// Edge flag of the result: here faces of different meshes meet.
pub const CUT: &str = ".cut";

type Gl = MeshGLP<f64, u32>;

/// A mesh that was cut before, ready for the next cut: in an animation it is the cutter that moves. The arrays are kept,
/// so their addresses belong to nobody else.
struct Known {
	at: Buf<Vec3>,
	verts: Buf<u32>,
	offsets: Buf<u32>,
	solid: Option<(Manifold, bool)>,
}
static KNOWN: Mutex<Vec<Known>> = Mutex::new(Vec::new());
/// Triangles that are kept at most.
const KEEP: usize = 2_000_000;

fn body_of(m: &Mesh) -> Option<(Manifold, bool)> {
	if m.faces() < 500 {
		return import(m, &|f| f);
	}
	let same = |k: &Known| k.at.same(&m.positions) && k.verts.same(&m.corner_verts) && k.offsets.same(&m.face_offsets);
	if let Some(k) = KNOWN.lock().iter().find(|k| same(k)) {
		return k.solid.clone();
	}
	let solid = import(m, &|f| f);
	let mut l = KNOWN.lock();
	let size = |k: &Known| k.verts.len();
	if m.corner_verts.len() < KEEP {
		while l.len() > 31 || l.iter().map(size).sum::<usize>() + m.corner_verts.len() > KEEP {
			l.remove(0);
		}
		l.push(Known { at: m.positions.clone(), verts: m.corner_verts.clone(), offsets: m.face_offsets.clone(), solid: solid.clone() });
	}
	solid
}

fn signed_volume(m: &Mesh, t: &[[u32; 3]]) -> f64 {
	let o = m.positions.first().copied().unwrap_or_default().as_dvec3();
	t.par_iter()
		.with_min_len(4096)
		.map(|t| {
			let [a, b, c] = t.map(|c| m.positions[m.corner_verts[c as usize] as usize].as_dvec3() - o);
			a.dot(b.cross(c)) / 6.0
		})
		.sum()
}

/// None when the mesh does not enclose anything. The flag tells that it was inside out.
fn import(m: &Mesh, face_id: &(dyn Fn(u32) -> u32 + Sync)) -> Option<(Manifold, bool)> {
	let (tris, faces) = m.tris();
	if tris.is_empty() {
		return None;
	}
	let turned = signed_volume(m, &tris) < 0.0;
	let size = m.bounds().map_or(1.0, |(a, b)| (b - a).max_element().max(a.abs().max_element()).max(b.abs().max_element()));
	let mut g = Gl {
		num_prop: 3,
		vert_properties: m.positions.iter().flat_map(|p| p.as_dvec3().to_array()).collect(),
		tri_verts: tris.iter().flat_map(|t| if turned { [t[0], t[2], t[1]] } else { *t }).map(|c| m.corner_verts[c as usize]).collect(),
		face_id: faces.iter().map(|&f| face_id(f)).collect(),
		// positions are single precision, whatever comes after
		tolerance: size as f64 * 2e-7,
		..Default::default()
	};
	let good = |x: Manifold| (x.status() == Error::NoError && !x.is_empty()).then_some(x);
	if let Some(x) = good(Manifold::from_mesh_glp(&g)) {
		return Some((x, turned));
	}
	// vertices that lie on each other hold the surface together
	for d in [0.0, size * 1e-6] {
		let map = flat::near_map(&m.positions, d, None);
		let l = map.iter().enumerate().filter(|(i, t)| *i as u32 != **t);
		(g.merge_from_vert, g.merge_to_vert) = l.map(|(i, t)| (i as u32, *t)).unzip();
		if g.merge_from_vert.is_empty() {
			continue;
		}
		if let Some(x) = good(Manifold::from_mesh_glp(&g)) {
			return Some((x, turned));
		}
	}
	let whole = manifold_rust::types::MeshGL64 {
		num_prop: 3,
		vert_properties: g.vert_properties,
		tri_verts: g.tri_verts.iter().map(|x| *x as u64).collect(),
		face_id: g.face_id.iter().map(|x| *x as u64).collect(),
		merge_from_vert: g.merge_from_vert.iter().map(|x| *x as u64).collect(),
		merge_to_vert: g.merge_to_vert.iter().map(|x| *x as u64).collect(),
		tolerance: g.tolerance,
		..Default::default()
	};
	good(Manifold::from_mesh_gl64_robust(&whole)).map(|x| (x, turned))
}

fn unite_all(mut l: Vec<Manifold>, e: BooleanEngine) -> Manifold {
	while l.len() > 1 {
		l = l.par_chunks(2).map(|p| if p.len() == 2 { p[0].boolean_with_engine(&p[1], OpType::Add, e) } else { p[0].clone() }).collect();
	}
	l.pop().unwrap_or_else(Manifold::empty)
}

/// Cut `a` with other meshes, all in the space of `a`.
pub fn boolean(a: &Mesh, others: &[Mesh], op: Op, o: &Options) -> Result<Mesh> {
	let others: Vec<&Mesh> = others.iter().filter(|m| m.faces() > 0).collect();
	if others.is_empty() || a.faces() == 0 {
		return Ok(match op {
			Op::Intersect => Mesh { positions: Default::default(), edges: Default::default(), face_offsets: vec![0].into(), corner_verts: Default::default(), corner_edges: Default::default(), attrs: Default::default(), ..a.clone() },
			Op::Union if a.faces() == 0 && !others.is_empty() => flat::join(&others.iter().map(|m| (*m, Mat4::IDENTITY)).collect::<Vec<_>>()),
			_ => a.clone(),
		});
	}
	let engine = if o.exact { BooleanEngine::Robust } else if o.fast { BooleanEngine::Exact } else { BooleanEngine::Auto };
	let make = |m: &Mesh, first: u32| -> Option<(Manifold, bool)> {
		if !o.own {
			return import(m, &|f| f + first);
		}
		// parts of a mesh, each with the numbers of its faces
		let (id, n) = flat::islands(m);
		if n < 2 {
			return import(m, &|f| f + first).map(|(x, t)| (x.boolean_with_engine(&Manifold::empty(), OpType::Add, BooleanEngine::Robust), t));
		}
		let mut groups = vec![Vec::new(); n];
		(0..m.faces()).for_each(|f| groups[id[m.face_verts(f)[0] as usize] as usize].push(f as u32));
		let l: Option<Vec<(Manifold, bool)>> = groups.par_iter().filter(|g| !g.is_empty()).map(|g| import(&flat::part(m, g, &[], &[]), &|f| g[f as usize] + first)).collect();
		let l = l?;
		let t = l[0].1;
		Some((unite_all(l.into_iter().map(|x| x.0).collect(), engine), t))
	};
	let solids = |l: &[&Mesh]| -> Vec<Option<(Manifold, bool)>> {
		let first = l.iter().scan(a.faces() as u32, |n, m| Some(std::mem::replace(n, *n + m.faces() as u32))).collect::<Vec<_>>();
		l.par_iter().zip(&first).map(|(m, f)| make(m, *f)).collect()
	};
	let (mut cutters, body) = rayon::join(|| solids(&others), || if o.own { make(a, 0) } else { body_of(a) });
	// holes of the cutters are closed when that makes them solids
	let fixed: Vec<Option<Mesh>> = others
		.iter()
		.zip(&cutters)
		.map(|(m, s)| {
			if s.is_some() {
				return Ok(None);
			}
			let mut t = Topo::new(m);
			clean::fill_holes(&mut t, 0, &|_, _| true);
			let m2 = t.finish();
			let (tr, _) = m2.tris();
			let size = m2.bounds().map_or(0.0, |(a, b)| (b - a).max_element()) as f64;
			if signed_volume(&m2, &tr).abs() > size.powi(3) * 1e-9 && import(&m2, &|f| f).is_some() { Ok(Some(m2)) } else { Err(anyhow!("'{}' is not closed: fill its holes (mesh.fill_holes) or give it a thickness (solidify)", m.name)) }
		})
		.collect::<Result<_>>()?;
	let others: Vec<&Mesh> = others.iter().zip(&fixed).map(|(m, f)| f.as_ref().unwrap_or(m)).collect();
	if fixed.iter().any(|f| f.is_some()) {
		cutters = solids(&others);
	}
	let cutters: Vec<Manifold> = cutters.into_iter().zip(&others).map(|(c, m)| Ok(c.ok_or_else(|| anyhow!("'{}' does not enclose anything", m.name))?.0)).collect::<Result<_>>()?;
	let mut all: Vec<(&Mesh, Mat4)> = vec![(a, Mat4::IDENTITY)];
	all.extend(others.iter().map(|m| (*m, Mat4::IDENTITY)));
	let src = flat::join(&all);
	let none = src.faces() as u32;
	let (body, turned, sheet) = match body {
		Some((m, t)) => (m, t, false),
		None => {
			// an open surface: cut a thin plate and keep its upper side
			let size = a.bounds().map_or(1.0, |(a, b)| (b - a).max_element());
			let p = solid::plate(a, size * 1e-4);
			let k = a.faces() as u32;
			match import(&p, &|f| if f < k { f } else { none }) {
				Some((m, _)) => (m, false, true),
				None => bail!("the surface is not closed, and it is too tangled to be cut as a sheet"),
			}
		}
	};
	let run = |x: &Manifold, y: &Manifold, op: OpType| {
		let r = x.boolean_with_engine(y, op, engine);
		if r.status() == Error::NoError { Ok(r) } else { Err(anyhow!("the meshes could not be cut: {}", r.status().to_str())) }
	};
	let r = match op {
		Op::Intersect => {
			let mut r = body;
			for c in &cutters {
				r = run(&r, c, OpType::Intersect)?;
			}
			r
		}
		Op::Union if !sheet => run(&body, &unite_all(cutters, engine), OpType::Add)?,
		_ => run(&body, &unite_all(cutters, engine), OpType::Subtract)?,
	};
	let g: Gl = r.get_mesh_glp(-1);
	let keep = if sheet { a.faces() as u32 } else { none };
	let mut out = assemble(&src, &g, keep, a.faces() as u32, op == Op::Difference);
	if turned {
		r3d_core::commands::flip_faces(&mut out);
	}
	if sheet && op == Op::Union {
		let mut l = vec![(&out, Mat4::IDENTITY)];
		l.extend(others.iter().map(|m| (*m, Mat4::IDENTITY)));
		out = flat::join(&l);
	}
	out.name = a.name.clone();
	Ok(out)
}

/// Polygons out of the triangles that lie on the same old face.
fn assemble(src: &Mesh, g: &Gl, keep: u32, own: u32, flipped: bool) -> Mesh {
	let nt = g.tri_verts.len() / 3;
	let np = g.num_prop as usize;
	let pos: Vec<Vec3> = g.vert_properties.chunks_exact(np).map(|p| DVec3::new(p[0], p[1], p[2]).as_vec3()).collect();
	// vertices that count as one
	let mut same: Vec<u32> = (0..pos.len() as u32).collect();
	g.merge_from_vert.iter().zip(&g.merge_to_vert).for_each(|(a, b)| same[*a as usize] = *b);
	let tri = |t: usize| [0, 1, 2].map(|i| same[g.tri_verts[3 * t + i] as usize]);
	let (at, by) = flat::buckets(keep as usize + 1, nt, |t| g.face_id[t].min(keep));
	/// what one old face turns into
	#[derive(Default)]
	struct Piece {
		/// polygons, one after the other
		verts: Vec<u32>,
		size: Vec<u32>,
		/// old corner, or a number of `mix` beyond `NIL / 2`
		corners: Vec<u32>,
		mix: Vec<Vec<(u32, f32)>>,
	}
	/// what a number of old faces turn into, one after the other
	#[derive(Default)]
	struct Part {
		all: Piece,
		faces: Vec<u32>,
		/// polygons that are triangles round a hole, face by face
		open: Vec<(usize, usize)>,
		/// sides that lie on an old edge: corner, the next one of the polygon, the edge
		edges: Vec<[u32; 3]>,
	}
	const MANY: usize = 1024;
	let parts: Vec<Part> = (0..(keep as usize).div_ceil(MANY))
		.into_par_iter()
		.map(|part| {
			let mut out = Part::default();
			let mut p = Piece::default();
			let mut sides: Vec<[u32; 2]> = Vec::new();
			for f in part * MANY..((part + 1) * MANY).min(keep as usize) {
				let l = &by[at[f] as usize..at[f + 1] as usize];
				if l.is_empty() {
					continue;
				}
				p.verts.clear();
				p.size.clear();
				p.corners.clear();
				p.mix.clear();
				sides.clear();
				let mut holes = false;
				for &t in l {
					let v = tri(t as usize);
					if v[0] != v[1] && v[1] != v[2] && v[2] != v[0] {
						sides.extend([[v[0], v[1]], [v[1], v[2]], [v[2], v[0]]]);
					}
				}
				let inner = |s: &[[u32; 2]], e: [u32; 2]| s.contains(&[e[1], e[0]]);
				let big = sides.len() > 48;
				let set: rustc_hash::FxHashSet<[u32; 2]> = if big { sides.iter().copied().collect() } else { Default::default() };
				let mut rim: Vec<[u32; 2]> = sides.iter().copied().filter(|e| if big { !set.contains(&[e[1], e[0]]) } else { !inner(&sides, *e) }).collect();
				// follow the outline
				let mut simple = true;
				if rim.len() > 32 {
					rim.sort_unstable();
					simple = rim.windows(2).all(|w| w[0][0] != w[1][0]);
					let next: FxHashMap<u32, u32> = rim.iter().map(|e| (e[0], e[1])).collect();
					let mut left: rustc_hash::FxHashSet<u32> = rim.iter().map(|e| e[0]).collect();
					while simple && let Some(&[s, _]) = rim.iter().find(|e| left.contains(&e[0])) {
						let k = p.verts.len();
						let mut v = s;
						while left.remove(&v) {
							p.verts.push(v);
							match next.get(&v) {
								Some(&n) => v = n,
								None => simple = false,
							}
						}
						simple &= v == s;
						p.size.push((p.verts.len() - k) as u32);
					}
				} else {
					while simple && let Some([s, mut v]) = rim.pop() {
						let k = p.verts.len();
						p.verts.push(s);
						while v != s {
							p.verts.push(v);
							let mut hits = rim.iter().enumerate().filter(|e| e.1[0] == v).map(|e| e.0);
							let Some(i) = hits.next() else {
								simple = false;
								break;
							};
							if hits.next().is_some() {
								simple = false;
								break;
							}
							v = rim.swap_remove(i)[1];
						}
						p.size.push((p.verts.len() - k) as u32);
					}
				}
				simple &= p.size.iter().all(|s| *s > 2);
				if simple && p.size.len() > 1 {
					// several outlines: apart from each other, or holes?
					let n = l.iter().map(|&t| { let [a, b, c] = tri(t as usize).map(|v| pos[v as usize]); (b - a).cross(c - a) }).sum::<Vec3>();
					let mut k = 0;
					for s in &p.size {
						let q = &p.verts[k..k + *s as usize];
						simple &= r3d_core::newell(q.iter().map(|&v| pos[v as usize])).dot(n) > 0.0;
						k += *s as usize;
					}
				}
				if !simple {
					p.verts.clear();
					p.size.clear();
					holes = true;
					for t in sides.as_chunks::<3>().0 {
						p.verts.extend(t.iter().map(|e| e[0]));
						p.size.push(3);
					}
				}
				let r = src.face_range(f);
				let q: Vec<Vec3> = src.face_verts(f).iter().map(|&v| src.positions[v as usize]).collect();
				for &v in &p.verts {
					let x = pos[v as usize];
					p.corners.push(match q.iter().position(|q| *q == x) {
						Some(i) => (r.start + i) as u32,
						None => {
							p.mix.push(polygon_weights(x, &q).iter().enumerate().filter(|w| w.1.abs() > 1e-5).map(|(i, w)| ((r.start + i) as u32, *w)).collect());
							NIL - p.mix.len() as u32
						}
					});
				}
				if !holes {
					// begin where the old face did, so that quads are cut into the same triangles
					let mut k = 0;
					for s in p.size.iter().map(|s| *s as usize) {
						let (v, c) = (&mut p.verts[k..k + s], &mut p.corners[k..k + s]);
						let i = (0..s).min_by_key(|i| c[*i]).unwrap_or(0);
						v.rotate_left(i);
						c.rotate_left(i);
						k += s;
					}
				}
			// sides that lie on an old edge
			let c0 = out.all.verts.len();
			let along = |c: u32| -> [u32; 2] {
				// corners of the face between which this one lies
				if c < NIL / 2 {
					[c, NIL]
				} else {
					let m = &p.mix[(NIL - 1 - c) as usize];
					if m.len() == 2 { [m[0].0, m[1].0] } else { [NIL, NIL] }
				}
			};
			let mut k = 0;
			for s in &p.size {
				let n = *s as usize;
				for i in 0..n {
					// both ends of an old side are still there
					let (c, d) = (p.corners[k + i], p.corners[k + (i + 1) % n]);
					if c < NIL / 2 && d == (if c as usize + 1 == r.end { r.start as u32 } else { c + 1 }) {
						out.edges.push([(c0 + k + i) as u32, (c0 + k + (i + 1) % n) as u32, src.corner_edges[c as usize]]);
						continue;
					}
					let (x, y) = (along(p.corners[k + i]), along(p.corners[k + (i + 1) % n]));
					if x[0] == NIL || y[0] == NIL {
						continue;
					}
					let touches = |s: [u32; 2], c: u32, d: u32| s[0] == c && (s[1] == NIL || s[1] == d) || s[0] == d && (s[1] == NIL || s[1] == c) || s[1] == c && s[0] == d;
					let e = [x, y].iter().flatten().filter(|c| **c != NIL).flat_map(|&c| [c, if c as usize == r.start { r.end as u32 - 1 } else { c - 1 }]).find(|&c| {
						let d = if c as usize + 1 == r.end { r.start as u32 } else { c + 1 };
						touches(x, c, d) && touches(y, c, d)
					});
					if let Some(c) = e {
						out.edges.push([(c0 + k + i) as u32, (c0 + k + (i + 1) % n) as u32, src.corner_edges[c as usize]]);
					}
				}
				k += n;
			}
				if holes {
					out.open.push((out.faces.len(), out.faces.len() + p.size.len()));
				}
				let m0 = out.all.mix.len() as u32;
				out.faces.extend(std::iter::repeat_n(f as u32, p.size.len()));
				out.all.verts.extend_from_slice(&p.verts);
				out.all.size.extend_from_slice(&p.size);
				out.all.corners.extend(p.corners.iter().map(|&c| if c < NIL / 2 { c } else { c - m0 }));
				out.all.mix.append(&mut p.mix);
			}
			out
		})
		.collect();
	let (nf, nc) = parts.iter().fold((0, 0), |n, p| (n.0 + p.faces.len(), n.1 + p.all.verts.len()));
	let mut b = Build { off: Vec::with_capacity(nf + 1), cv: Vec::with_capacity(nc), corners: Vec::with_capacity(nc), faces: Vec::with_capacity(nf), ..Default::default() };
	b.off.push(0);
	let mut id = vec![NIL; pos.len()];
	let mut vmix: Vec<(u32, Vec<(u32, f32)>)> = Vec::new();
	let mut cmix: Vec<(u32, Vec<(u32, f32)>)> = Vec::new();
	let mut open: Vec<(usize, usize)> = Vec::new();
	for Part { all, faces, open: holes, edges } in parts {
		let (f0, c0) = (b.faces.len(), b.cv.len());
		for (&v, &c) in all.verts.iter().zip(&all.corners) {
			let direct = c < NIL / 2;
			if id[v as usize] == NIL {
				id[v as usize] = b.pos.len() as u32;
				b.pos.push(pos[v as usize]);
				b.verts.push(if direct { src.corner_verts[c as usize] } else { NIL });
				if !direct {
					vmix.push((id[v as usize], all.mix[(NIL - 1 - c) as usize].iter().map(|&(c, w)| (src.corner_verts[c as usize], w)).collect()));
				}
			}
			b.cv.push(id[v as usize]);
			b.corners.push(if direct { c } else { NIL });
		}
		b.edges.extend(edges.iter().map(|e| ([b.cv[c0 + e[0] as usize], b.cv[c0 + e[1] as usize]], e[2])));
		let mut n = c0 as u32;
		b.off.extend(all.size.iter().map(|s| {
			n += s;
			n
		}));
		b.faces.extend_from_slice(&faces);
		open.extend(holes.iter().map(|o| (o.0 + f0, o.1 + f0)));
		cmix.extend(all.corners.iter().enumerate().filter(|c| *c.1 >= NIL / 2).map(|(i, c)| ((c0 + i) as u32, all.mix[(NIL - 1 - *c) as usize].clone())));
	}
	let origin: Vec<u8> = b.faces.iter().map(|f| (*f >= own) as u8).collect();
	let mut m = b.finish(src);
	for (n, a) in &mut m.attrs {
		let Some(old) = src.attrs.get(n) else { continue };
		match a.domain {
			Domain::Corner => mix_from(&mut a.data, &old.data, &cmix),
			Domain::Vertex => mix_from(&mut a.data, &old.data, &vmix),
			_ => {}
		}
	}
	if let Some(AttrData::Vec3(n)) = m.attrs.get_mut(attr::NORMAL).map(|a| &mut a.data) {
		let n = n.make_mut();
		for f in 0..m.face_offsets.len() - 1 {
			for c in m.face_offsets[f] as usize..m.face_offsets[f + 1] as usize {
				n[c] = if flipped && origin[f] != 0 { -n[c] } else { n[c] }.normalize_or_zero();
			}
		}
	}
	let mut cut = vec![0u8; m.edges.len()];
	for f in 0..m.faces() {
		m.face_range(f).for_each(|c| cut[m.corner_edges[c] as usize] |= 1 << origin[f]);
	}
	if cut.contains(&3) {
		m.set_attr(CUT, Domain::Edge, AttrData::Bool(cut.iter().map(|c| (*c == 3) as u8).collect()));
	}
	if !open.is_empty() {
		// faces with holes: as few polygons as possible
		let mut t = Topo::new(&m);
		for (a, b) in open {
			clean::join_group(&mut t, (a as u32..b as u32).collect(), &mut Vec::new());
		}
		m = t.finish();
	}
	m
}

fn operands(c: &ModCtx) -> Result<Vec<Mesh>> {
	if c.s("operand_type") == "collection" {
		let id: Option<Id<Collection>> = c.value("collection").as_ref().and_then(|r| r.id());
		let id = id.ok_or_else(|| anyhow!("no collection is set"))?;
		let mut l = Vec::new();
		for k in c.doc.collection_tree(id) {
			for &o in &c.doc.collections.get(k).unwrap().objects {
				if o != c.object {
					l.extend(other_mesh(c, o));
				}
			}
		}
		return Ok(l);
	}
	let Some(o) = c.object_param("object") else { return Ok(Vec::new()) };
	Ok(other_mesh(c, o).into_iter().collect())
}

pub(super) fn register() {
	reg(
		def("boolean", "Boolean", "generate", "Cut, unite or intersect with other solids", [
			PropDef::choice("operation", &["difference", "union", "intersect"]),
			PropDef::choice("operand_type", &["object", "collection"]),
			object("object").show_if("operand_type=object"),
			PropDef::reference("collection", DataKind::Collection).show_if("operand_type=collection"),
			PropDef::choice("solver", &["manifold", "exact", "fast"]).desc("Exact is slower and also takes solids that touch or cross themselves; fast does not look whether they do"),
			PropDef::new("use_self", false).desc("Parts of one mesh may overlap each other"),
		]),
		|c, g| {
			let l = operands(c)?;
			let op = match c.s("operation").as_str() {
				"union" => Op::Union,
				"intersect" => Op::Intersect,
				_ => Op::Difference,
			};
			if l.is_empty() {
				return Ok(g);
			}
			remake(g, |m| {
				*m = boolean(m, &l, op, &Options { exact: c.s("solver") == "exact", fast: c.s("solver") == "fast", own: c.b("use_self") })?;
				m.attrs.remove(CUT);
				Ok(())
			})
		},
	);
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::modifier::transform_mesh;
	use crate::{prim, testing::*};
	use glam::Quat;
	fn sound(m: &Mesh, what: &str) {
		m.check().unwrap_or_else(|e| panic!("{what}: {e}"));
		let mut n = vec![0i32; m.edges.len()];
		for f in 0..m.faces() {
			for c in m.face_range(f) {
				let e = m.corner_edges[c] as usize;
				n[e] += if m.edges[e][0] == m.corner_verts[c] { 1 } else { -1 };
			}
		}
		assert!(n.iter().all(|x| *x == 0), "{what}: not closed");
	}
	#[test]
	fn two_cubes() {
		let a = decorate(prim::cube(2.0), 1);
		let mut b = prim::cube(2.0);
		transform_mesh(&mut b, Mat4::from_translation(Vec3::ONE));
		for (op, v) in [(Op::Difference, 7.0), (Op::Union, 15.0), (Op::Intersect, 1.0)] {
			let m = boolean(&a, &[b.clone()], op, &Options::default()).unwrap();
			sound(&m, "cubes");
			assert!((volume(&m) - v).abs() < 1e-5 && euler(&m) == 2, "{op:?} {}", volume(&m));
			// polygons, not triangles
			assert_eq!(m.faces(), if op == Op::Intersect { 6 } else if op == Op::Union { 12 } else { 9 });
			assert_eq!(m.bools(CUT).unwrap().iter().filter(|x| **x != 0).count(), 6);
			// texture coordinates of the old sides go on over the cut
			let (uv, old) = (m.uvs().unwrap(), a.uvs().unwrap());
			let on = |p: Vec3, f: usize| a.face_verts(f).iter().zip(a.face_range(f)).map(|(&v, c)| (a.positions[v as usize], old[c])).find(|x| x.0 == p).map(|x| x.1);
			for f in 0..m.faces() {
				for c in m.face_range(f) {
					let p = m.positions[m.corner_verts[c] as usize];
					if let Some(k) = (0..6).find(|&k| a.face_normal(k).dot(m.face_normal(f)) > 0.99) && let Some(u) = on(p, k) && p.min_element() == -1.0 {
						assert!(uv[c].distance(u) < 1e-6);
					}
				}
			}
		}
		// a hole through a side: the plate keeps polygons with a ring of corners
		let mut c = prim::cone(0.4, 0.4, 5.0, 24, true);
		transform_mesh(&mut c, Mat4::from_translation(Vec3::new(0.1, 0.2, 0.0)));
		let m = boolean(&a, &[c.clone()], Op::Difference, &Options::default()).unwrap();
		sound(&m, "hole");
		assert!(euler(&m) == 0 && m.faces() == 24 + 4 + 2 * 2, "{}", m.faces());
		let part = volume(&c) * 2.0 / 5.0;
		assert!((volume(&m) - 8.0 + part).abs() < 1e-4);
	}
	#[test]
	fn random_solids() {
		let mut r = Rng(4);
		let solids = [prim::cube(1.6), prim::uv_sphere(1.0, 16, 12), prim::torus(0.8, 0.3, 20, 10), prim::cone(1.0, 0.0, 2.0, 9, true), prim::cone(0.7, 0.7, 2.0, 12, true), crate::subdiv::catmull_clark(&noisy(prim::cube(2.0), 0.4, 5), 2, &Default::default())];
		for round in 0..60 {
			let mut pick = |k: usize| {
				let mut m = decorate(solids[r.below(solids.len())].clone(), round + k as u64);
				let q = Quat::from_axis_angle(r.v3().normalize_or(Vec3::Z), r.f() * 6.0);
				// every third pair lies exactly on the grid, so faces fall together
				let t = if round % 3 == 0 { Mat4::from_translation((r.v3() * 2.0).round() * 0.4) } else { Mat4::from_scale_rotation_translation(Vec3::ONE + r.v3() * 0.3, q, r.v3() * 0.6) };
				transform_mesh(&mut m, t);
				m
			};
			let (a, b) = (pick(0), pick(1));
			let o = Options { exact: round % 10 == 9, ..Default::default() };
			let go = |op| {
				let m = boolean(&a, std::slice::from_ref(&b), op, &o).unwrap();
				sound(&m, &format!("round {round} {op:?} {} {}", a.name, b.name));
				volume(&m)
			};
			let (va, vb, i) = (volume(&a), volume(&b), go(Op::Intersect));
			let (d, u) = (go(Op::Difference), go(Op::Union));
			// (what is left of a bent quad is one polygon, not cut along the line the quad was cut along)
			assert!((d - (va - i)).abs() < 3e-3 && (u - (va + vb - i)).abs() < 3e-3, "round {round}: {va} {vb} {i} {d} {u}");
		}
	}
	#[test]
	fn unusual_input() {
		// a sheet is cut like cloth
		let g = decorate(prim::grid(4.0, 8, 8), 2);
		let ball = prim::uv_sphere(1.0, 64, 32);
		for (op, want) in [(Op::Difference, 16.0 - std::f64::consts::PI), (Op::Intersect, std::f64::consts::PI)] {
			let m = boolean(&g, std::slice::from_ref(&ball), op, &Options::default()).unwrap();
			m.check().unwrap();
			assert!((area(&m) - want).abs() < 0.02, "{op:?} {}", area(&m));
			assert!(m.positions.iter().all(|p| p.z.abs() < 1e-5));
		}
		// a cutter without its lid is closed first; one that cannot be closed says so
		let mut open = prim::cone(0.5, 0.5, 4.0, 12, false);
		open.name = "Pipe".into();
		let c = prim::cube(2.0);
		let m = boolean(&c, &[open.clone()], Op::Difference, &Options::default()).unwrap();
		sound(&m, "pipe");
		assert_eq!(euler(&m), 0);
		let e = boolean(&c, &[prim::plane(4.0)], Op::Difference, &Options::default()).unwrap_err();
		assert!(format!("{e}").contains("solidify"));
		// inside out stays inside out, split edges do not matter
		let mut inv = c.clone();
		r3d_core::commands::flip_faces(&mut inv);
		assert!(volume(&boolean(&inv, std::slice::from_ref(&ball), Op::Intersect, &Options::default()).unwrap()) < -3.0);
		let mut t = Topo::new(&c);
		let e: Vec<u32> = t.edges().collect();
		crate::edit::extrude::split_edges(&mut t, &e);
		let split = t.finish();
		assert_eq!(split.verts(), 24);
		let v = volume(&boolean(&split, &[open.clone()], Op::Difference, &Options::default()).unwrap());
		assert!((v - (8.0 - volume(&{ let mut t = Topo::new(&open); clean::fill_holes(&mut t, 0, &|_, _| true); t.finish() }) * 0.5)).abs() < 1e-4);
		// two overlapping cubes in one mesh
		let two = flat::join(&[(&c, Mat4::IDENTITY), (&c, Mat4::from_translation(Vec3::ONE))]);
		let mut far = prim::cube(1.0);
		transform_mesh(&mut far, Mat4::from_translation(Vec3::X * 9.0));
		let m = boolean(&two, &[far], Op::Union, &Options { own: true, ..Default::default() }).unwrap();
		sound(&m, "own");
		assert!((volume(&m) - 16.0).abs() < 1e-4, "{}", volume(&m));
	}
}
