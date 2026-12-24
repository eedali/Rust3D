//! Cutting edges and the faces between them: subdivide, loop cut, offset loops, connect; sliding of edges and vertices.
use super::extrude::mitre;
use super::{bevel, edit, in_edit_mode, knife, select, some, v3};
use crate::topo::{NIL, Src, Topo, polygon_weights};
use anyhow::{Result, bail};
use glam::{Vec2, Vec3};
use r3d_core::{AttrData, Domain, Drag, NoParams, Registry};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::json;

params! {
	pub struct Subdivide {
		/// New vertices on every edge
		cuts: u32 = 1,
		/// 1 = bulge the new points out as the surface curves, 0 = keep it flat
		smoothness: f32,
		/// Random displacement, as a share of the edge length
		fractal: f32,
		/// 1 = displace only along the normals
		along_normal: f32,
		/// Random seed
		seed: u64,
	}
	pub struct LoopCut {
		/// Edge the ring of faces runs through; default: every selected edge
		edge: Option<u32>,
		/// Number of loops
		cuts: u32 = 1,
		/// Shift towards one side, -1 to 1
		slide: f32,
		/// Keep the distance to the neighbouring loop constant instead of its share
		even: bool,
		/// Which neighbour `even` measures from
		flipped: bool,
		/// 1 = bulge the new points out as the surface curves
		smoothness: f32,
	}
	pub struct Offset {
		/// Distance of the new loops from the selected edges
		offset: f32 = 0.0,
		/// Stop before new edges cross each other
		clamp: bool = true,
	}
	pub struct EdgeSlide {
		/// -1 to 1: share of the way to the neighbouring edges on one or the other side
		factor: f32,
		/// Move all by the same distance
		even: bool,
		/// Do not go beyond the neighbours
		clamp: bool = true,
		/// Move UVs along, so that the texture stays where it is
		correct_uv: bool = true,
	}
	pub struct VertSlide {
		/// Share of the way to the neighbouring vertex
		factor: f32,
		/// World direction that picks the edge to slide along; default: towards the nearest vertex that is not selected
		direction: [f32; 3],
		/// Move all by the same distance
		even: bool,
		/// Do not go beyond the neighbours
		clamp: bool = true,
		/// Move UVs along, so that the texture stays where it is
		correct_uv: bool = true,
	}
}

#[derive(Clone, Copy, Default)]
pub struct Shape {
	pub smooth: f32,
	pub fractal: f32,
	pub along_normal: f32,
	pub seed: u64,
}
#[derive(Default)]
pub struct Made {
	pub verts: Vec<u32>,
	/// pieces of the old edges
	pub along: Vec<u32>,
	/// new edges inside the old faces
	pub across: Vec<u32>,
	pub faces: Vec<u32>,
}

/// A point of the pattern with its share in the corners of the old face.
#[derive(Clone, Copy)]
struct Pt {
	v: u32,
	w: [f32; 4],
}
struct Cell {
	n: usize,
	cs: [u32; 4],
	/// points on every side in face order with their position on it
	side: [Vec<(u32, f32)>; 4],
}
impl Cell {
	fn turned(&self, r: usize) -> Cell {
		let n = self.n;
		Cell { n, cs: std::array::from_fn(|i| if i < n { self.cs[(i + r) % n] } else { NIL }), side: std::array::from_fn(|i| if i < n { self.side[(i + r) % n].clone() } else { Vec::new() }) }
	}
	fn corner(&self, t: &Topo, i: usize) -> Pt {
		let mut w = [0.0; 4];
		w[i % self.n] = 1.0;
		Pt { v: t.cv[self.cs[i % self.n] as usize], w }
	}
	/// Point k of side i: 0 is its first corner, one beyond the cuts its second.
	fn on(&self, t: &Topo, i: usize, k: usize) -> Pt {
		let s = &self.side[i];
		if k == 0 {
			return self.corner(t, i);
		}
		let Some(&(v, x)) = s.get(k - 1) else { return self.corner(t, i + 1) };
		let mut w = [0.0; 4];
		w[i] = 1.0 - x;
		w[(i + 1) % self.n] = x;
		Pt { v, w }
	}
}

/// Put `cuts` vertices on edges, starting to count at the given end, and lay a pattern of new faces between them.
pub fn cut_edges(t: &mut Topo, list: &[(u32, u32)], cuts: usize, at: &dyn Fn(usize, usize) -> f32, shape: Shape) -> Made {
	let mut made = Made::default();
	let mut rows: FxHashMap<u32, (u32, Vec<(u32, f32)>)> = Default::default();
	let mut normal: FxHashMap<u32, Vec3> = Default::default();
	if shape.smooth != 0.0 || shape.fractal != 0.0 {
		for &(e, _) in list {
			for v in t.ev[e as usize] {
				normal.entry(v).or_insert_with(|| t.vert_normal(v));
			}
		}
	}
	let mut rng = crate::testing::Rng(shape.seed ^ 0x9e37_79b9);
	let mut jolt = |p: Vec3, n: Vec3, len: f32| if shape.fractal == 0.0 { p } else { p + rng.v3().lerp(n * rng.v3().x, shape.along_normal.clamp(0.0, 1.0)) * (len * shape.fractal) };
	for (k, &(e, from)) in list.iter().enumerate() {
		if rows.contains_key(&e) {
			continue;
		}
		let to = t.other(e, from);
		let (a, b) = (t.co[from as usize], t.co[to as usize]);
		let mut l = Vec::with_capacity(cuts);
		for i in 0..cuts {
			let x = at(k, i).clamp(0.0, 1.0);
			let v = t.lerp_vert(from, to, x);
			if let (Some(&na), Some(&nb)) = (normal.get(&from), normal.get(&to)) {
				// curved point-normal edges (Vlachos et al. 2001)
				let d = b - a;
				let (p1, p2) = (a + (d - na * d.dot(na)) / 3.0, b - (d - nb * d.dot(nb)) / 3.0);
				let y = 1.0 - x;
				let c = a * (y * y * y) + p1 * (3.0 * y * y * x) + p2 * (3.0 * y * x * x) + b * (x * x * x);
				let p = t.co[v as usize];
				let p = p + (c - p) * shape.smooth;
				t.set_co(v, jolt(p, (na + nb).normalize_or_zero(), d.length()));
			}
			t.vhide[v as usize] = 0;
			l.push((v, x));
			made.verts.push(v);
		}
		let mut last = from;
		for v in l.iter().map(|x| x.0).chain([to]) {
			let n = t.add_edge_like(last, v, e);
			t.esel[n as usize] = t.esel[e as usize];
			made.along.push(n);
			last = v;
		}
		rows.insert(e, (from, l));
	}
	let mark = t.ev.len() as u32;
	let mut faces: Vec<u32> = rows.keys().flat_map(|&e| t.faces_of(e)).collect();
	faces.sort_unstable();
	faces.dedup();
	let mut ring: Vec<Pt> = Vec::new();
	for f in faces {
		let cs: Vec<u32> = t.corners(f).collect();
		let m = cs.len();
		let side = |i: usize| -> Vec<(u32, f32)> {
			let Some((from, l)) = rows.get(&t.ce[cs[i] as usize]) else { return Vec::new() };
			if *from == t.cv[cs[i] as usize] { l.clone() } else { l.iter().rev().map(|x| (x.0, 1.0 - x.1)).collect() }
		};
		if m > 4 {
			let mut vs = Vec::new();
			let mut src = Vec::new();
			for i in 0..m {
				vs.push(t.cv[cs[i] as usize]);
				src.push(Src::Copy(cs[i]));
				for (v, x) in side(i) {
					vs.push(v);
					src.push(Src::Mix(cs[i], cs[(i + 1) % m], x));
				}
			}
			t.set_face(f, &vs, |i| src[i]);
			made.faces.push(f);
			continue;
		}
		let cell = Cell { n: m, cs: std::array::from_fn(|i| if i < m { cs[i] } else { NIL }), side: std::array::from_fn(|i| if i < m { side(i) } else { Vec::new() }) };
		let mask: usize = (0..m).filter(|&i| !cell.side[i].is_empty()).map(|i| 1 << i).sum();
		let canon: &[usize] = if m == 3 { &[1, 3, 7] } else { &[1, 3, 5, 7, 15] };
		// side i of the turned cell is side i + r of the face
		let turn = |r: usize| (0..m).filter(|&i| mask >> ((i + r) % m) & 1 == 1).map(|i| 1 << i).sum::<usize>();
		let r = (0..m).find(|&r| canon.contains(&turn(r))).unwrap();
		let cell = cell.turned(r);
		let kind = turn(r);
		let n = cuts;
		let mut out: Vec<[Option<Pt>; 4]> = Vec::new();
		let tri = |a: Pt, b: Pt, c: Pt| [Some(a), Some(b), Some(c), None];
		let quad = |a: Pt, b: Pt, c: Pt, d: Pt| [Some(a), Some(b), Some(c), Some(d)];
		// close the gap between a row of points and an uncut edge on its left
		let fan = |out: &mut Vec<[Option<Pt>; 4]>, row: &[Pt], first: Pt, last: Pt| {
			let k = row.len() - 1;
			for i in 0..k {
				if 2 * i + 1 == k {
					out.push(quad(row[i], row[i + 1], last, first));
				} else {
					out.push(tri(row[i], row[i + 1], if 2 * i < k { first } else { last }));
				}
				if 2 * (i + 1) == k {
					out.push(tri(row[i + 1], last, first));
				}
			}
		};
		if m == 3 {
			let on = |i: usize, k: usize| cell.on(t, i, k);
			match kind {
				1 => {
					let far = cell.corner(t, 2);
					(0..=n).for_each(|k| out.push(tri(on(0, k), on(0, k + 1), far)));
				}
				3 => {
					// both sides counted from the corner they share
					for k in 0..=n {
						let (a, b, c, d) = (on(0, n - k), on(0, n + 1 - k), on(1, k), on(1, k + 1));
						out.push(if k == 0 { tri(a, b, d) } else { quad(a, b, c, d) });
					}
				}
				_ => {
					let big = n + 1;
					let mut rows: Vec<Vec<Pt>> = Vec::new();
					let pos = |i: usize, k: usize, t: &Topo| t.co[cell.on(t, i, k).v as usize];
					for k in 0..=big {
						let mut row = vec![cell.on(t, 0, k)];
						for q in 1..k {
							if k == big {
								row.push(cell.on(t, 1, q));
								continue;
							}
							let w = [(big - k) as f32 / big as f32, (k - q) as f32 / big as f32, q as f32 / big as f32, 0.0];
							let s = k - q;
							let p = (pos(0, k, t).lerp(pos(2, big - k, t), q as f32 / k as f32) + pos(0, s, t).lerp(pos(1, big - s, t), q as f32 / (big - s) as f32) + pos(2, big - q, t).lerp(pos(1, q, t), s as f32 / (big - q) as f32)) / 3.0;
							row.push(inner(t, &cell, w, p, &mut made));
						}
						if k > 0 {
							row.push(cell.on(t, 2, big - k));
						}
						rows.push(row);
					}
					for k in 0..big {
						for q in 0..=k {
							out.push(tri(rows[k][q], rows[k + 1][q], rows[k + 1][q + 1]));
							if q < k {
								out.push(tri(rows[k][q], rows[k + 1][q + 1], rows[k][q + 1]));
							}
						}
					}
				}
			}
		} else {
			let along = |t: &Topo, i: usize, k: usize, x: f32| if cell.side[i].is_empty() { t.co[cell.corner(t, i).v as usize].lerp(t.co[cell.corner(t, i + 1).v as usize], x) } else { t.co[cell.on(t, i, k).v as usize] };
			// grid point: u along the first side, v along the second; both as steps and as shares
			let mut point = |t: &mut Topo, (i, u): (usize, f32), (j, v): (usize, f32)| {
				let big = n + 1;
				if j == 0 && !cell.side[0].is_empty() {
					return cell.on(t, 0, i);
				}
				if j == big && !cell.side[2].is_empty() {
					return cell.on(t, 2, big - i);
				}
				if i == 0 && !cell.side[3].is_empty() {
					return cell.on(t, 3, big - j);
				}
				if i == big {
					return cell.on(t, 1, j);
				}
				let (b, r, a, l) = (along(t, 0, i, u), along(t, 1, j, v), along(t, 2, big - i, 1.0 - u), along(t, 3, big - j, 1.0 - v));
				let c = |i: usize| t.co[cell.corner(t, i).v as usize];
				let w = [(1.0 - u) * (1.0 - v), u * (1.0 - v), u * v, (1.0 - u) * v];
				let flat: Vec3 = (0..4).map(|i| c(i) * w[i]).sum();
				let p = b * (1.0 - v) + a * v + l * (1.0 - u) + r * u - flat;
				inner(t, &cell, w, p, &mut made)
			};
			let share = |i: usize, k: usize| if k == 0 { 0.0 } else { cell.side[i].get(k - 1).map_or(1.0, |x| x.1) };
			let us: Vec<(usize, f32)> = (0..=n + 1).map(|k| (k, if cell.side[2].is_empty() { share(0, k) } else { (share(0, k) + 1.0 - share(2, n + 1 - k)) * 0.5 })).collect();
			let vs: Vec<(usize, f32)> = (0..=n + 1).map(|k| (k, if cell.side[1].is_empty() { 0.0 } else if cell.side[3].is_empty() { share(1, k) } else { (share(1, k) + 1.0 - share(3, n + 1 - k)) * 0.5 })).collect();
			let c = |i: usize| cell.corner(t, i);
			match kind {
				1 => {
					let row: Vec<Pt> = (0..=n + 1).map(|k| cell.on(t, 0, k)).collect();
					fan(&mut out, &row, c(3), c(2));
				}
				5 => (0..=n).for_each(|k| out.push(quad(cell.on(t, 0, k), cell.on(t, 0, k + 1), cell.on(t, 2, n - k), cell.on(t, 2, n + 1 - k)))),
				_ => {
					// 3: the first and second side; 7: all but the last; 15: all
					let ends = [c(0), c(2), c(3)];
					let (i0, j1) = match kind {
						3 => (1, n),
						7 => (1, n + 1),
						_ => (0, n + 1),
					};
					let grid: Vec<Vec<Pt>> = (i0..=n + 1).map(|i| (0..=j1).map(|j| point(t, us[i], vs[j])).collect()).collect();
					for a in grid.windows(2) {
						for j in 0..j1 {
							out.push(quad(a[0][j], a[1][j], a[1][j + 1], a[0][j + 1]));
						}
					}
					if i0 == 1 {
						fan(&mut out, &grid[0], ends[0], ends[2]);
					}
					if j1 == n {
						let top: Vec<Pt> = grid.iter().map(|r| r[n]).collect();
						fan(&mut out, &top, ends[2], ends[1]);
					}
				}
			}
		}
		let (sel, hide) = (t.fsel[f as usize], t.fhide[f as usize]);
		for q in out {
			ring.clear();
			ring.extend(q.into_iter().flatten());
			let vs: Vec<u32> = ring.iter().map(|p| p.v).collect();
			let Some(g) = t.add_face(&vs, f, |_| Src::Copy(cell.cs[0])) else { continue };
			for (c, p) in t.corners(g).zip(&ring) {
				let w: Vec<(u32, f32)> = (0..m).filter(|&i| p.w[i] != 0.0).map(|i| (cell.cs[i], p.w[i])).collect();
				t.mix(Domain::Corner, c, &w);
			}
			(t.fsel[g as usize], t.fhide[g as usize]) = (sel, hide);
			made.faces.push(g);
		}
		t.kill_face(f);
	}
	rows.keys().for_each(|&e| t.kill_edge(e));
	made.across = (mark..t.ev.len() as u32).filter(|&e| t.e_ok(e)).collect();
	made
}
fn inner(t: &mut Topo, cell: &Cell, w: [f32; 4], p: Vec3, made: &mut Made) -> Pt {
	let s: Vec<(u32, f32)> = (0..cell.n).filter(|&i| w[i] != 0.0).map(|i| (t.cv[cell.cs[i] as usize], w[i])).collect();
	let v = t.add_vert_from(p, &s);
	made.verts.push(v);
	Pt { v, w }
}

/// Cut edges into equal pieces and select what came out of the selection.
pub fn subdivide(t: &mut Topo, edges: &[u32], cuts: usize, shape: Shape) -> Made {
	let l: Vec<(u32, u32)> = edges.iter().map(|&e| (e, t.ev[e as usize][0])).collect();
	cut_edges(t, &l, cuts, &|_, i| (i + 1) as f32 / (cuts + 1) as f32, shape)
}

/// Edges met when crossing quads from side to side, each with the end that lies on the same side as `from`.
pub fn ring_from(t: &Topo, e: u32, from: u32) -> Vec<(u32, u32)> {
	let mut out = vec![(e, from)];
	let mut seen: FxHashSet<u32> = [e].into_iter().collect();
	let mut i = 0;
	while i < out.len() {
		let (e, from) = out[i];
		i += 1;
		if t.sides(e) > 2 {
			continue;
		}
		let cs: Vec<u32> = t.corners_of(e).collect();
		for c in cs {
			let Some(o) = t.across(c) else { continue };
			let x = t.ce[o as usize];
			if t.fhide[t.cf[c as usize] as usize] == 0 && seen.insert(x) {
				out.push((x, if t.cv[c as usize] == from { t.cv[t.next(o) as usize] } else { t.cv[o as usize] }));
			}
		}
	}
	out
}

fn loop_cut(t: &mut Topo, a: &LoopCut) -> Result<serde_json::Value> {
	let start: Vec<u32> = match a.edge {
		Some(e) if !t.e_ok(e) => bail!("there is no edge {e}; the mesh has {}", t.ev.len()),
		Some(e) => vec![e],
		None => some(&t.sel_edges(), "edge")?.to_vec(),
	};
	let n = a.cuts.clamp(1, 1000) as usize;
	let mut done: FxHashSet<u32> = Default::default();
	let mut list = Vec::new();
	let mut base = Vec::new();
	for e in start {
		if done.contains(&e) {
			continue;
		}
		let r = ring_from(t, e, t.ev[e as usize][0]);
		let len = select::edge_vec(t, e).length();
		for x in r {
			if done.insert(x.0) {
				list.push(x);
				base.push((len, select::edge_vec(t, x.0).length()));
			}
		}
	}
	let at = |k: usize, i: usize| {
		let x = (i as f32 + 1.0 + a.slide.clamp(-1.0, 1.0)) / (n + 1) as f32;
		let (l, m) = base[k];
		if !a.even || m <= 0.0 {
			x
		} else if a.flipped {
			1.0 - ((1.0 - x) * l / m).min(1.0)
		} else {
			(x * l / m).min(1.0)
		}
	};
	let made = cut_edges(t, &list, n, &at, Shape { smooth: a.smoothness, ..Default::default() });
	select::forget_order(t);
	t.clear_selection();
	made.across.iter().for_each(|&e| t.select_edge(e));
	if made.across.is_empty() {
		made.verts.iter().for_each(|&v| t.vsel[v as usize] = 1);
	}
	t.select_faces_from_edges();
	Ok(json!({ "new_vertices": made.verts.len(), "new_edges": made.across.len() }))
}

/// New edges between selected vertices that share a face.
pub fn connect(t: &mut Topo, vs: &[u32]) -> Vec<u32> {
	let on: FxHashSet<u32> = vs.iter().copied().collect();
	let mut fs: Vec<u32> = vs.iter().flat_map(|&v| t.corners_at(v).map(|c| t.cf[c as usize]).collect::<Vec<_>>()).collect();
	fs.sort_unstable();
	fs.dedup();
	let mut out = Vec::new();
	for f in fs {
		let mut left = f;
		// cut off one piece after the other
		'next: loop {
			let hit: Vec<u32> = t.corners(left).filter(|&c| on.contains(&t.cv[c as usize])).collect();
			if hit.len() < 2 {
				break;
			}
			for i in 0..hit.len() {
				let (a, b) = (hit[i], hit[(i + 1) % hit.len()]);
				if a == b || t.next(a) == b || t.next(b) == a {
					continue;
				}
				let end = t.cv[b as usize];
				let start = t.cv[a as usize];
				if let Some((g, e)) = t.split_face(a, b) {
					out.push(e);
					// the side with the other selected corners goes on
					let more = |t: &Topo, f: u32| t.corners(f).filter(|&c| on.contains(&t.cv[c as usize]) && t.cv[c as usize] != end && t.cv[c as usize] != start).count();
					left = if more(t, g) > 0 { g } else { left };
					continue 'next;
				}
			}
			break;
		}
	}
	out
}

/// Give the corners of vertices about to move the UVs of the place they move to.
pub fn follow_uv(t: &mut Topo, moves: &[(u32, Vec3)]) {
	let maps = t.uv_names();
	if maps.is_empty() {
		return;
	}
	let mut set: Vec<(usize, u32, Vec2)> = Vec::new();
	for &(v, p) in moves {
		let cs: Vec<u32> = t.corners_at(v).collect();
		// the face the new place lies in, with the shares of its corners
		let inside: Vec<(u32, Vec<(u32, f32)>)> = cs
			.iter()
			.map(|&c| {
				let f = t.cf[c as usize];
				let poly: Vec<Vec3> = t.face_verts(f).iter().map(|&v| t.co[v as usize]).collect();
				let w = polygon_weights(p, &poly);
				let q: Vec3 = poly.iter().zip(&w).map(|(p, w)| *p * *w).sum();
				let (n, size) = (t.face_normal(f), poly[0].distance(t.face_center(f)).max(1e-9));
				let off = p - n * n.dot(p - poly[0]);
				let ok = w.iter().all(|w| *w > -1e-3) && q.distance(off) < size * 1e-2 && n.dot(p - poly[0]).abs() < size * 0.2;
				(c, if ok { t.corners(f).zip(w).collect() } else { Vec::new() })
			})
			.collect();
		for (m, name) in maps.iter().enumerate() {
			for &c in &cs {
				let uv = t.uv(name, c);
				let own = inside.iter().find(|x| x.0 == c && !x.1.is_empty());
				if let Some((_, w)) = own.or_else(|| inside.iter().find(|x| !x.1.is_empty() && t.uv(name, x.0).abs_diff_eq(uv, 1e-5))) {
					set.push((m, c, w.iter().map(|&(k, w)| t.uv(name, k) * w).sum()));
				}
			}
		}
	}
	for (m, name) in maps.iter().enumerate() {
		if let AttrData::Vec2(b) = t.attr(name, Domain::Corner, AttrData::Vec2(Default::default())) {
			let b = b.make_mut();
			set.iter().filter(|x| x.0 == m).for_each(|x| b[x.1 as usize] = x.2);
		}
	}
}
fn slide(t: &mut Topo, moves: Vec<(u32, Vec3)>, uv: bool) -> usize {
	if uv {
		follow_uv(t, &moves);
	}
	moves.iter().for_each(|&(v, p)| t.set_co(v, p));
	moves.len()
}

/// Where a chain of edges can slide at one of its vertices: mean of the edges on its left. The chain comes in over
/// `from` and goes on to `to`; NIL at its ends.
fn left_of(t: &Topo, v: u32, from: u32, to: u32) -> Option<Vec3> {
	let run = |a: u32, b: u32| t.find_edge(a, b).and_then(|e| t.corners_of(e).find(|&c| t.cv[c as usize] == a));
	let dir = |e: u32| t.co[t.other(e, v) as usize] - t.co[v as usize];
	if from == NIL {
		let c = run(v, to)?;
		return Some(dir(t.ce[t.prev(c) as usize]));
	}
	let mut c = t.next(run(from, v)?);
	if to == NIL {
		return Some(dir(t.ce[c as usize]));
	}
	let (mut sum, mut n) = (Vec3::ZERO, 0);
	while t.cv[t.next(c) as usize] != to && n < 100 {
		sum += dir(t.ce[c as usize]);
		n += 1;
		let (a, b) = t.pair(t.ce[c as usize])?;
		c = t.next(if a == c { b } else { a });
		if t.cv[c as usize] != v {
			return None;
		}
	}
	if n > 0 {
		return Some(sum / n as f32);
	}
	let nor = t.face_normal(t.cf[c as usize]);
	let (p, a, b) = (t.co[v as usize], t.co[from as usize], t.co[to as usize]);
	Some(mitre(nor, p - a, b - p, 1.0, 1.0, true) * (p.distance(a) + p.distance(b)) * 0.5)
}

fn edge_slide(t: &mut Topo, a: &EdgeSlide) -> Result<usize> {
	let es = t.sel_edges();
	some(&es, "edge")?;
	let chains = t.chains(&es);
	let mut rail: Vec<(u32, Option<Vec3>, Option<Vec3>)> = Vec::new();
	let mut first: Option<Vec3> = None;
	for ch in &chains {
		let n = ch.verts.len();
		let mut here = Vec::new();
		for (i, &v) in ch.verts.iter().enumerate() {
			if !ch.closed && (i == 0 || i == n - 1) && t.edges_of(v).filter(|&e| t.esel[e as usize] != 0).count() > 2 {
				continue;
			}
			let from = if i > 0 { ch.verts[i - 1] } else if ch.closed { ch.verts[n - 1] } else { NIL };
			let to = if i + 1 < n { ch.verts[i + 1] } else if ch.closed { ch.verts[0] } else { NIL };
			here.push((v, left_of(t, v, from, to), left_of(t, v, to, from)));
		}
		let side: Vec3 = here.iter().map(|x| x.1.unwrap_or(Vec3::ZERO) - x.2.unwrap_or(Vec3::ZERO)).sum();
		if first.is_some_and(|f| f.dot(side) < 0.0) {
			here.iter_mut().for_each(|x| std::mem::swap(&mut x.1, &mut x.2));
		}
		first = first.or(Some(side));
		rail.extend(here);
	}
	let f = if a.clamp { a.factor.clamp(-1.0, 1.0) } else { a.factor };
	let go = |x: &(u32, Option<Vec3>, Option<Vec3>)| if f >= 0.0 { x.1.or(x.2.map(|d| -d)) } else { x.2.or(x.1.map(|d| -d)) };
	let short = rail.iter().filter_map(go).map(|d| d.length()).fold(f32::MAX, f32::min);
	let moves: Vec<(u32, Vec3)> = rail
		.iter()
		.filter_map(|x| {
			let d = go(x)?;
			// nothing on that side: a border does not leave the surface
			if a.clamp && if f >= 0.0 { x.1.is_none() } else { x.2.is_none() } {
				return None;
			}
			let d = if a.even { d.normalize_or_zero() * short } else { d };
			Some((x.0, t.co[x.0 as usize] + d * f.abs()))
		})
		.collect();
	Ok(slide(t, moves, a.correct_uv))
}

pub fn register(r: &mut Registry) {
	r.add::<Subdivide, _, _>("mesh.subdivide", "Subdivide", "Cut the selected edges into equal pieces and the faces between them into a grid.", |s, a| {
		edit(s, |t, _| {
			let e = t.sel_edges();
			some(&e, "edge")?;
			let made = subdivide(t, &e, a.cuts.clamp(1, 100) as usize, Shape { smooth: a.smoothness, fractal: a.fractal, along_normal: a.along_normal, seed: a.seed });
			made.faces.iter().for_each(|&f| if t.f_ok(f) && t.fsel[f as usize] != 0 { t.select_face(f) });
			made.along.iter().for_each(|&e| t.select_edge(e));
			Ok(json!({ "new_vertices": made.verts.len() }))
		})
	})
	.menu("Mesh/Edge")
	.wheel("cuts")
	.poll(in_edit_mode);
	r.add::<LoopCut, _, _>("mesh.loop_cut", "Loop Cut and Slide", "Cut new edge loops across a ring of quads. The ring is found from one edge that will be cut.", |s, a| edit(s, |t, _| loop_cut(t, &a))).keys(&["edit:Ctrl+R"]).menu("Mesh/Edge").drag(Drag::Factor("slide")).wheel("cuts").poll(in_edit_mode);
	r.add::<Offset, _, _>("mesh.offset_edge_loops", "Offset Edge Loops", "Add an edge loop on both sides of the selected edges.", |s, a| {
		edit(s, |t, _| {
			let e = t.sel_edges();
			some(&e, "edge")?;
			let old: FxHashSet<u32> = t.sel_verts().into_iter().collect();
			let made = bevel::bevel_edges(t, &e.iter().map(|&e| (e, 1.0)).collect::<Vec<_>>(), &bevel::Bevel { offset: a.offset, segments: 2, profile: 1.0, clamp_overlap: a.clamp, ..Default::default() })?;
			t.clear_selection();
			select::forget_order(t);
			let mut rim: Vec<u32> = made.strips.iter().flat_map(|&f| t.corners(f)).filter(|&c| t.corners_of(t.ce[c as usize]).any(|k| !made.faces.contains(&t.cf[k as usize]))).map(|c| t.ce[c as usize]).collect();
			rim.retain(|&e| t.ev[e as usize].iter().all(|v| !old.contains(v)));
			rim.iter().for_each(|&e| t.select_edge(e));
			t.select_faces_from_edges();
			Ok(json!({ "offset": made.used_offset, "new_faces": made.faces.len() }))
		})
	})
	.keys(&["edit:Shift+Ctrl+R"])
	.menu("Mesh/Edge")
	.drag(Drag::Length("offset"))
	.poll(in_edit_mode);
	r.add::<NoParams, _, _>("mesh.connect", "Connect Vertex Path", "Cut faces between the selected vertices they share; two vertices further apart are joined by a cut over the surface.", |s, _| {
		edit(s, |t, _| {
			let v = t.sel_verts();
			some(&v, "vertex")?;
			let mut e = connect(t, &v);
			if e.is_empty() && v.len() == 2 && t.find_edge(v[0], v[1]).is_none() {
				e = knife::cut(t, &[vec![t.co[v[0] as usize], t.co[v[1] as usize]]], &knife::Options { snap: 1e-5, ..Default::default() }).edges;
			}
			if e.is_empty() {
				bail!("no face has two of the selected vertices that are not neighbours yet");
			}
			e.iter().for_each(|&e| t.select_edge(e));
			Ok(json!({ "new_edges": e.len() }))
		})
	})
	.keys(&["edit:J"])
	.menu("Mesh/Vertex")
	.poll(in_edit_mode);
	r.add::<EdgeSlide, _, _>("mesh.edge_slide", "Edge Slide", "Slide the selected edges over the faces beside them.", |s, a| edit(s, |t, _| Ok(json!({ "moved": edge_slide(t, &a)? })))).menu("Mesh/Edge").drag(Drag::Factor("factor")).poll(in_edit_mode);
	r.add::<VertSlide, _, _>("mesh.vert_slide", "Vertex Slide", "Slide the selected vertices along one of their edges.", |s, a| {
		edit(s, |t, c| {
			let vs = t.sel_verts();
			some(&vs, "vertex")?;
			let d = c.vec(v3(a.direction)).normalize_or_zero();
			let f = if a.clamp { a.factor.clamp(-1.0, 1.0) } else { a.factor };
			let way = |v: u32| {
				let e = t.edges_of(v).filter(|&e| t.ehide[e as usize] == 0).map(|e| (t.other(e, v), t.co[t.other(e, v) as usize] - t.co[v as usize]));
				if d == Vec3::ZERO { e.min_by(|a, b| (t.vsel[a.0 as usize], a.1.length()).partial_cmp(&(t.vsel[b.0 as usize], b.1.length())).unwrap()) } else { e.max_by(|a, b| a.1.normalize_or_zero().dot(d).total_cmp(&b.1.normalize_or_zero().dot(d))) }
			};
			let ways: Vec<(u32, Vec3)> = vs.iter().filter_map(|&v| way(v).map(|w| (v, w.1))).collect();
			let short = ways.iter().map(|w| w.1.length()).fold(f32::MAX, f32::min);
			let moves = ways.into_iter().map(|(v, w)| (v, t.co[v as usize] + if a.even { w.normalize_or_zero() * short } else { w } * f)).collect();
			Ok(json!({ "moved": slide(t, moves, a.correct_uv) }))
		})
	})
	.keys(&["edit:Shift+V"])
	.menu("Mesh/Vertex")
	.drag(Drag::Factor("factor"))
	.poll(in_edit_mode);
}

#[cfg(test)]
mod tests {
	use crate::{prim, testing::*};
	use serde_json::json;
	#[test]
	fn a_grid_of_pieces() {
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "mesh.subdivide", json!({ "cuts": 4 }));
		let m = mesh(&s);
		assert!(m.faces() == 150 && closed(&m) && (volume(&m) - 8.0).abs() < 1e-4);
		assert!(m.bools(r3d_core::attr::SEL_FACE).unwrap().iter().all(|x| *x == 1));
		// smooth pieces of a cube come close to a ball
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "mesh.subdivide", json!({ "cuts": 5, "smoothness": 1.0 }));
		let v = volume(&mesh(&s));
		assert!(v > 14.0 && v < 21.7, "{v}");
		let mut s = session(&prim::ico_sphere(1.0, 1));
		run(&mut s, "mesh.subdivide", json!({ "cuts": 3 }));
		let m = mesh(&s);
		assert!(m.faces() == prim::ico_sphere(1.0, 1).faces() * 16 && closed(&m));
	}
	#[test]
	fn every_choice_of_edges_has_a_pattern() {
		for base in [prim::plane(2.0), prim::circle(1.0, 3, true), prim::circle(1.0, 6, true)] {
			let m = decorate(base, 1);
			for mask in 1..1usize << m.edges.len() {
				for cuts in [1, 2, 3, 4] {
					let mut s = session(&m);
					run(&mut s, "mesh.edge_mode", json!({}));
					let l: Vec<usize> = (0..m.edges.len()).filter(|i| mask >> i & 1 == 1).collect();
					run(&mut s, "mesh.select", json!({ "edges": l }));
					run(&mut s, "mesh.subdivide", json!({ "cuts": cuts }));
					let a = mesh(&s);
					assert!((area(&a) - area(&m)).abs() < 1e-4, "{mask} {cuts} {} {}", area(&a), area(&m));
					assert_eq!(euler(&a), 1);
					for f in 0..a.faces() {
						assert!(a.face_normal(f).z > 0.99);
					}
					for (c, uv) in a.uvs().unwrap().iter().enumerate() {
						let p = a.positions[a.corner_verts[c] as usize].truncate();
						let q = m.uvs().unwrap()[0] - m.positions[m.corner_verts[0] as usize].truncate() * 0.5;
						assert!((p * 0.5 + q).distance(*uv) < 1e-4);
					}
				}
			}
		}
	}
	#[test]
	fn loops_run_round() {
		let t = prim::torus(1.0, 0.3, 16, 8);
		for e in 0..4 {
			let mut s = session(&t);
			let r = run(&mut s, "mesh.loop_cut", json!({ "edge": e, "cuts": 3, "slide": 0.4 }));
			let m = mesh(&s);
			assert!(closed(&m) && euler(&m) == 0);
			assert!(r["new_edges"] == 48 || r["new_edges"] == 24, "{r}");
			assert_eq!(m.faces(), 128 + r["new_edges"].as_u64().unwrap() as usize);
		}
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "mesh.loop_cut", json!({ "edge": 0, "slide": 1.0, "even": true }));
		assert!((volume(&mesh(&s)) - 8.0).abs() < 1e-5);
	}
	#[test]
	fn sliding_stays_on_the_surface() {
		let g = decorate(prim::grid(2.0, 4, 4), 3);
		let mut s = session(&g);
		run(&mut s, "mesh.edge_mode", json!({}));
		let line: Vec<usize> = (0..g.edges.len()).filter(|&e| g.edges[e].iter().all(|&v| g.positions[v as usize].x == 0.0)).collect();
		run(&mut s, "mesh.select", json!({ "edges": line }));
		assert_eq!(run(&mut s, "mesh.edge_slide", json!({ "factor": 0.5 }))["moved"], 5);
		let m = mesh(&s);
		assert!((area(&m) - 4.0).abs() < 1e-5 && m.positions.iter().filter(|p| p.x.abs() == 0.25).count() == 5);
		for (c, uv) in m.uvs().unwrap().iter().enumerate() {
			assert!((m.positions[m.corner_verts[c] as usize].truncate() * 0.5 + 0.5).distance(*uv) < 1e-4);
		}
		run(&mut s, "mesh.offset_edge_loops", json!({ "offset": 0.05 }));
		assert!((area(&mesh(&s)) - 4.0).abs() < 1e-4 && mesh(&s).faces() == 24);
		run(&mut s, "mesh.vert_slide", json!({ "factor": 0.5, "direction": [0, 1, 0] }));
	}
	#[test]
	fn joining_vertices() {
		let mut s = session(&prim::circle(1.0, 8, true));
		run(&mut s, "mesh.select", json!({ "verts": [0, 2, 4, 6] }));
		run(&mut s, "mesh.connect", json!({}));
		assert_eq!(mesh(&s).faces(), 5);
		let g = prim::grid(2.0, 6, 6);
		let mut s = session(&g);
		let far: Vec<usize> = (0..g.verts()).filter(|&v| g.positions[v].x == -1.0 && g.positions[v].y == -1.0 || g.positions[v].x == 1.0 && g.positions[v].y > 0.3 && g.positions[v].y < 0.4).collect();
		assert_eq!(far.len(), 2);
		run(&mut s, "mesh.select", json!({ "verts": far }));
		run(&mut s, "mesh.connect", json!({}));
		let m = mesh(&s);
		assert!(m.faces() > 40 && (area(&m) - 4.0).abs() < 1e-5);
	}
	#[test]
	fn cuts_leave_any_mesh_whole() {
		for m in zoo() {
			for (seed, ratio) in [(1, 0.2), (2, 0.6), (3, 1.0)] {
				for (id, p) in [("mesh.subdivide", json!({ "cuts": 2, "smoothness": 0.5, "fractal": 0.05 })), ("mesh.loop_cut", json!({ "cuts": 2 })), ("mesh.offset_edge_loops", json!({ "offset": 0.02 })), ("mesh.connect", json!({})), ("mesh.edge_slide", json!({ "factor": -0.3 })), ("mesh.edge_slide", json!({ "factor": 0.4, "even": true })), ("mesh.vert_slide", json!({ "factor": 0.2 }))] {
					let mut s = session(&m);
					run(&mut s, "mesh.edge_mode", json!({}));
					run(&mut s, "mesh.select_random", json!({ "ratio": ratio, "seed": seed }));
					let before = mesh(&s);
					if try_run(&mut s, id, p) {
						let a = mesh(&s);
						assert_eq!(closed(&before), closed(&a), "{id} {}", m.name);
						assert!(!closed(&a) || euler(&before) == euler(&a), "{id} {}", m.name);
					}
				}
			}
		}
	}
}
