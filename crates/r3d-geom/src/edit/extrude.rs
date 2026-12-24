//! New geometry out of the selection: extrude, inset, duplicate, split, rip, separate.
use super::{Ctx, edit, in_edit_mode, select, some, v3};
use crate::flat;
use crate::topo::{NIL, Src, Topo};
use anyhow::{Result, bail};
use glam::{Mat3, Vec3};
use r3d_core::{Domain, Drag, NoParams, ReflectEnum, Registry, attr};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value as Json, json};

/// The displacement that keeps a distance of one to every plane with these normals, or comes closest to it.
pub fn even_offset(normals: &[Vec3]) -> Vec3 {
	let mut d: Vec<Vec3> = Vec::with_capacity(4);
	for &n in normals {
		if n != Vec3::ZERO && !d.iter().any(|m| m.dot(n) > 0.99999) {
			d.push(n);
		}
	}
	let mean = |d: &[Vec3]| {
		let m = d.iter().sum::<Vec3>().normalize_or(d[0]);
		m / (d.iter().map(|n| n.dot(m)).sum::<f32>() / d.len() as f32).max(0.1)
	};
	match d.len() {
		0 => Vec3::ZERO,
		1 => d[0],
		2 => {
			let k = 1.0 + d[0].dot(d[1]);
			if k < 0.02 { mean(&d) } else { (d[0] + d[1]) / k }
		}
		_ => {
			let mut a = Mat3::ZERO;
			let mut b = Vec3::ZERO;
			for n in &d {
				a += Mat3::from_cols(*n * n.x, *n * n.y, *n * n.z);
				b += *n;
			}
			// directions the planes say nothing about follow the mean normal
			let e = d.len() as f32 * 1e-4;
			let x = (a + Mat3::from_diagonal(Vec3::splat(e))).inverse() * (b + mean(&d) * e);
			if x.is_finite() { x.clamp_length_max(10.0) } else { mean(&d) }
		}
	}
}

/// Lift faces off their place: walls grow where the region ends. Vertices are left where they are. Returns those now
/// carrying the region, and the walls. A sheet with nothing around it keeps a turned copy as its bottom.
pub fn lift_faces(t: &mut Topo, sel: &[u32]) -> (Vec<u32>, Vec<u32>) {
	let mut on = vec![false; t.len(Domain::Face)];
	sel.iter().for_each(|&f| on[f as usize] = true);
	let count = |t: &Topo, e: u32| {
		let (mut s, mut n) = (0, 0);
		t.faces_of(e).for_each(|f| {
			n += 1;
			s += on[f as usize] as u32;
		});
		(s, n)
	};
	let mut dup: FxHashMap<u32, u32> = Default::default();
	let mut walls = Vec::new();
	let mut bottom = Vec::new();
	let mut seen: Vec<bool> = on.iter().map(|x| !x).collect();
	for &f in sel {
		if seen[f as usize] {
			continue;
		}
		let region = t.flood(f, &mut seen, &|_| false);
		let edges: Vec<(u32, u32)> = region.iter().flat_map(|&f| t.corners(f)).map(|c| (c, t.ce[c as usize])).collect();
		let alone = edges.iter().all(|&(_, e)| count(t, e).0 == count(t, e).1) && edges.iter().any(|&(_, e)| count(t, e) == (1, 1));
		for &(c, e) in &edges {
			let (s, n) = count(t, e);
			if s == 1 {
				walls.push(c);
			}
			if s < n || n == 1 || alone {
				for v in t.ev[e as usize] {
					dup.insert(v, NIL);
				}
			}
		}
		if alone {
			bottom.extend(region);
		}
	}
	// vertices that something else hangs on stay behind as well
	for &f in sel {
		for &v in t.face_verts(f) {
			if !dup.contains_key(&v) && t.edges_of(v).any(|e| t.faces_of(e).any(|f| !on[f as usize]) || t.sides(e) == 0) {
				dup.insert(v, NIL);
			}
		}
	}
	let mut keys: Vec<u32> = dup.keys().copied().collect();
	keys.sort_unstable();
	for v in keys {
		let n = t.dup_vert(v);
		dup.insert(v, n);
	}
	let old: Vec<u32> = sel.iter().flat_map(|&f| t.face_edges(f).to_vec()).collect();
	for &f in &bottom {
		let c = t.behind(f);
		let v: Vec<u32> = c.iter().map(|&c| t.cv[c as usize]).collect();
		t.add_face(&v, f, |i| Src::Copy(c[i]));
	}
	let ends: Vec<(u32, u32, u32, u32)> = walls.iter().map(|&c| (t.cv[c as usize], t.cv[t.next(c) as usize], c, t.next(c))).collect();
	for &f in sel {
		t.remap_face(f, |v| dup.get(&v).copied().unwrap_or(v));
	}
	let mut out = Vec::with_capacity(ends.len());
	for (a, b, c, n) in ends {
		let f = t.cf[c as usize];
		out.extend(t.add_face(&[a, b, dup[&b], dup[&a]], f, |i| Src::Copy([c, n, n, c][i])));
	}
	t.drop_loose(old);
	let mut top: Vec<u32> = sel.iter().flat_map(|&f| t.face_verts(f).to_vec()).collect();
	top.sort_unstable();
	top.dedup();
	(top, out)
}

/// Grow a strip of faces from edges. Returns the new edges and vertices.
pub fn lift_edges(t: &mut Topo, edges: &[u32]) -> (Vec<u32>, Vec<u32>) {
	let mut dup: FxHashMap<u32, u32> = Default::default();
	let mut out = Vec::new();
	for &e in edges {
		let [mut a, mut b] = t.ev[e as usize];
		let c = t.corners_of(e).next();
		// run against the neighbour, so that both look to the same side
		if let Some(c) = c {
			(b, a) = (t.cv[c as usize], t.cv[t.next(c) as usize]);
		}
		let n = [a, b].map(|v| match dup.get(&v) {
			Some(&n) => n,
			None => {
				let n = t.dup_vert(v);
				dup.insert(v, n);
				n
			}
		});
		let k = t.add_edge_like(n[0], n[1], e);
		out.push(k);
		match c {
			Some(c) => {
				let (f, d) = (t.cf[c as usize], t.next(c));
				t.add_face(&[a, b, n[1], n[0]], f, |i| Src::Copy([d, c, c, d][i]));
			}
			None => {
				t.add_face(&[a, b, n[1], n[0]], NIL, |_| Src::None);
			}
		}
	}
	let mut v: Vec<u32> = dup.into_values().collect();
	v.sort_unstable();
	(out, v)
}

fn move_all(t: &mut Topo, verts: &[u32], by: impl Fn(u32) -> Vec3) {
	for &v in verts {
		t.set_co(v, t.co[v as usize] + by(v));
	}
	let f: Vec<u32> = verts.iter().flat_map(|&v| t.corners_at(v).map(|c| t.cf[c as usize]).collect::<Vec<_>>()).collect();
	t.drop_normals(f);
}
/// Even displacement of every vertex of a set of faces, from the normals of those faces alone.
pub fn shell(t: &Topo, faces: &[u32], even: bool) -> FxHashMap<u32, Vec3> {
	let mut at: FxHashMap<u32, Vec<(Vec3, f32)>> = Default::default();
	for &f in faces {
		let n = t.face_normal(f);
		for c in t.corners(f) {
			at.entry(t.cv[c as usize]).or_default().push((n, t.angle(c)));
		}
	}
	at.into_iter()
		.map(|(v, l)| {
			let d = if even { even_offset(&l.iter().map(|x| x.0).collect::<Vec<_>>()) } else { l.iter().map(|x| x.0 * x.1).sum::<Vec3>().normalize_or_zero() };
			(v, d)
		})
		.collect()
}
fn select_top(t: &mut Topo, f: &[u32], e: &[u32], v: &[u32]) {
	t.clear_selection();
	select::forget_order(t);
	f.iter().for_each(|&f| t.select_face(f));
	e.iter().for_each(|&e| t.select_edge(e));
	v.iter().for_each(|&v| t.vsel[v as usize] = 1);
}

params! {
	pub struct Extrude {
		/// Move the new part by this, world axes
		translate: [f32; 3],
		/// Move it along the mean normal of the selection by this distance as well
		offset: f32,
		/// What to extrude when more than one thing is selected: auto, faces, edges, verts
		kind: String = "auto".into(),
	}
}
params! {
	struct ByNormal {
		/// Distance along the normals
		offset: f32,
		/// Same thickness everywhere, also round corners
		even: bool = true,
	}
}
params! {
	struct Inset {
		/// Width of the new border
		thickness: f32 = 0.0,
		/// Raise the inside along its normal
		depth: f32,
		/// Every face for itself instead of the whole region
		individual: bool,
		/// Grow outwards instead
		outset: bool,
		/// Same width at every corner
		even: bool = true,
		/// Widths as shares of the lengths of the edges
		relative: bool,
		/// Also inset open edges of the mesh
		boundary: bool = true,
		/// Interpolate UVs and colours instead of keeping those of the corners
		interpolate: bool = true,
		/// Select the new border instead of the inside
		select_outer: bool,
	}
}
params! {
	struct Move {
		/// Move the new part by this, world axes
		translate: [f32; 3],
	}
}
params! {
	struct Rip {
		/// Move the ripped side by this, world axes
		translate: [f32; 3],
		/// Close the gap with faces
		fill: bool,
	}
}
params! {
	struct EdgeSplit {
		/// edges: faces come apart along the selected edges. verts: every face on a selected vertex gets its own
		kind: String = "edges".into(),
	}
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SeparateBy {
	#[default]
	Selected,
	Material,
	Loose,
}
params! {
	struct Separate {
		/// selected, material or loose
		by: SeparateBy,
	}
}

pub fn extrude(t: &mut Topo, c: &Ctx, a: &Extrude) -> Result<Json> {
	let (fs, es, vs) = (t.sel_faces(), t.sel_edges(), t.sel_verts());
	some(&vs, "vertex")?;
	let (n, _) = super::selection_frame(t);
	let by = c.vec(v3(a.translate)) + n * a.offset;
	let kind = match a.kind.as_str() {
		"auto" | "" => if !fs.is_empty() { "faces" } else if !es.is_empty() { "edges" } else { "verts" },
		k => k,
	};
	let mut top = (Vec::new(), Vec::new(), Vec::new());
	let mut moved = Vec::new();
	match kind {
		"faces" => {
			some(&fs, "face")?;
			let inside: FxHashSet<u32> = fs.iter().flat_map(|&f| t.face_edges(f).to_vec()).collect();
			let loose: Vec<u32> = es.into_iter().filter(|e| !inside.contains(e)).collect();
			moved = lift_faces(t, &fs).0;
			if !loose.is_empty() {
				let (e, v) = lift_edges(t, &loose);
				moved.extend(v);
				top.1 = e;
			}
			top.0 = fs;
		}
		"edges" => {
			some(&es, "edge")?;
			let ends: FxHashSet<u32> = es.iter().flat_map(|&e| t.ev[e as usize]).collect();
			let (e, v) = lift_edges(t, &es);
			moved.extend(v);
			top.1 = e;
			for v in vs.into_iter().filter(|v| !ends.contains(v)) {
				let n = t.dup_vert(v);
				t.add_edge(v, n);
				moved.push(n);
				top.2.push(n);
			}
		}
		"verts" => {
			for v in vs {
				let n = t.dup_vert(v);
				t.add_edge(v, n);
				moved.push(n);
			}
			top.2 = moved.clone();
		}
		k => bail!("cannot extrude '{k}'; use auto, faces, edges or verts"),
	}
	move_all(t, &moved, |_| by);
	select_top(t, &top.0, &top.1, &top.2);
	let n = Mat3::from_mat4(c.world).inverse().transpose() * n;
	Ok(json!({ "normal": n.normalize_or_zero().to_array() }))
}

fn extrude_faces(t: &mut Topo, faces: &[u32], offset: f32) {
	for &f in faces {
		let n = t.face_normal(f) * offset;
		let cs: Vec<u32> = t.corners(f).collect();
		let old: Vec<u32> = cs.iter().map(|&c| t.cv[c as usize]).collect();
		let edges = t.face_edges(f).to_vec();
		let new: Vec<u32> = old.iter().map(|&v| t.dup_vert(v)).collect();
		t.remap_face(f, |v| new[old.iter().position(|&o| o == v).unwrap()]);
		for i in 0..old.len() {
			let j = (i + 1) % old.len();
			t.add_face(&[old[i], old[j], new[j], new[i]], f, |k| Src::Copy([cs[i], cs[j], cs[j], cs[i]][k]));
		}
		t.drop_loose(edges);
		move_all(t, &new, |_| n);
	}
}

/// Where the corner of a polygon goes when its two edges move inwards by `a` (the edge that arrives) and `b`.
pub fn mitre(n: Vec3, arrive: Vec3, leave: Vec3, a: f32, b: f32, even: bool) -> Vec3 {
	let (p, q) = (n.cross(arrive.normalize_or_zero()), n.cross(leave.normalize_or_zero()));
	let k = 1.0 + p.dot(q);
	if !even || k < 1e-3 {
		return (p + q).normalize_or(p) * (a + b) * 0.5;
	}
	if (a - b).abs() < 1e-9 {
		return (p + q) * (a / k);
	}
	// point at distance a from one line and b from the other
	let s = p.cross(q).dot(n);
	if s.abs() < 1e-4 {
		return p * a.min(b);
	}
	(leave.normalize_or_zero() * a - arrive.normalize_or_zero() * b) / s
}

fn inset_faces(t: &mut Topo, faces: &[u32], a: &Inset) -> Vec<u32> {
	let mut rim = Vec::new();
	for &f in faces {
		let n = t.face_normal(f);
		let cs: Vec<u32> = t.corners(f).collect();
		let k = cs.len();
		let old: Vec<u32> = cs.iter().map(|&c| t.cv[c as usize]).collect();
		let dir: Vec<Vec3> = cs.iter().map(|&c| t.dir(c)).collect();
		let wide = if a.outset { -a.thickness } else { a.thickness };
		let w: Vec<f32> = cs.iter().map(|&c| if !a.boundary && t.is_boundary(t.ce[c as usize]) { 0.0 } else if a.relative { wide * t.dir(c).length() } else { wide }).collect();
		let to: Vec<Vec3> = (0..k).map(|i| { let h = (i + k - 1) % k; t.co[old[i] as usize] + mitre(n, dir[h], dir[i], w[h], w[i], a.even) }).collect();
		let mix: Vec<Vec<(u32, f32)>> = if a.interpolate { to.iter().map(|&p| t.face_weights(f, p)).collect() } else { Vec::new() };
		let new: Vec<u32> = (0..k).map(|i| t.add_vert_from(to[i] + n * a.depth, &[(old[i], 1.0)])).collect();
		let edges = t.face_edges(f).to_vec();
		for i in 0..k {
			let j = (i + 1) % k;
			t.add_edge_like(new[i], new[j], NIL);
			if let Some(g) = t.add_face(&[old[i], old[j], new[j], new[i]], f, |x| Src::Copy([cs[i], cs[j], cs[j], cs[i]][x])) {
				if a.interpolate {
					let r = t.corners(g);
					t.mix(Domain::Corner, r.start + 2, &mix[j]);
					t.mix(Domain::Corner, r.start + 3, &mix[i]);
				}
				rim.push(g);
			}
		}
		t.set_face(f, &new, |i| Src::Copy(cs[i]));
		if a.interpolate {
			let r = t.corners(f);
			for i in 0..k {
				t.mix(Domain::Corner, r.start + i as u32, &mix[i]);
			}
		}
		t.drop_loose(edges);
	}
	rim
}

fn inset_region(t: &mut Topo, faces: &[u32], a: &Inset) -> Vec<u32> {
	let mut on = vec![false; t.len(Domain::Face)];
	faces.iter().for_each(|&f| on[f as usize] = true);
	// corners along the outline of the region
	let border: Vec<u32> = faces
		.iter()
		.flat_map(|&f| t.corners(f))
		.filter(|&c| {
			let e = t.ce[c as usize];
			let s = t.faces_of(e).filter(|&f| on[f as usize]).count();
			s == 1 && (a.boundary || t.sides(e) > 1)
		})
		.collect();
	let depth = if a.depth != 0.0 { shell(t, faces, a.even) } else { Default::default() };
	let edge_set: FxHashSet<u32> = border.iter().map(|&c| t.ce[c as usize]).collect();
	// at every outline vertex: one new vertex per fan of selected faces between two outline edges
	let mut goes: FxHashMap<u32, (Vec3, u32)> = Default::default();
	let mut remap: FxHashMap<u32, u32> = Default::default();
	let wide = if a.outset { -a.thickness } else { a.thickness };
	let width = |t: &Topo, c: u32| if a.relative { wide * t.dir(c).length() } else { wide };
	let mut data = Vec::new();
	for &c in &border {
		// from the outgoing outline edge, turn through the fan to the arriving one
		let v = t.cv[c as usize];
		let mut fan = vec![c];
		let mut k = c;
		let arrive = loop {
			let p = t.prev(k);
			let e = t.ce[p as usize];
			if edge_set.contains(&e) {
				break Some(p);
			}
			let Some(o) = t.corners_of(e).find(|&o| t.cf[o as usize] != t.cf[k as usize] && on[t.cf[o as usize] as usize]) else { break None };
			let o = if t.cv[o as usize] == v { o } else { t.next(o) };
			if fan.contains(&o) {
				break None;
			}
			fan.push(o);
			k = o;
		};
		let n = fan.iter().map(|&c| t.face_normal(t.cf[c as usize]) * t.angle(c)).sum::<Vec3>().normalize_or(t.face_normal(t.cf[c as usize]));
		let d = match arrive {
			Some(p) => mitre(n, t.dir(p), t.dir(c), width(t, p), width(t, c), a.even),
			// the outline ends at the border of the mesh: slide along that border
			None => {
				let last = *fan.last().unwrap();
				let s = -t.dir(t.prev(last));
				let s = s.normalize_or_zero();
				let sin = s.cross(t.dir(c).normalize_or_zero()).length().max(0.1);
				s * width(t, c) / sin
			}
		};
		data.push((v, fan, d));
	}
	let mut blend: FxHashMap<u32, Vec<(u32, f32)>> = Default::default();
	for (v, fan, d) in data {
		// attributes at the new place, from the face it falls into
		let p = t.co[v as usize] + d;
		let f = *fan.iter().map(|c| &t.cf[*c as usize]).min_by(|x, y| dist_to_face(t, **x, p).total_cmp(&dist_to_face(t, **y, p))).unwrap();
		let mix = if a.interpolate { t.face_weights(f, p) } else { Vec::new() };
		let n = t.add_vert_from(p, &[(v, 1.0)]);
		for &c in &fan {
			remap.insert(c, n);
		}
		goes.insert(n, (d, v));
		if a.interpolate {
			for &c in &fan {
				// UV islands stay whole: only corners that agree with the source face are blended from it
				if t.cf[c as usize] == f || fan.iter().all(|&x| same_uv(t, x, c)) {
					blend.insert(c, mix.clone());
				}
			}
		}
	}
	// ends of outline runs on an open border that belong to no outgoing outline corner
	for &c in &border {
		let n = t.next(c);
		if remap.contains_key(&n) {
			continue;
		}
		let v = t.cv[n as usize];
		let mut fan = vec![n];
		let mut k = n;
		while let Some(o) = t.corners_of(t.ce[k as usize]).find(|&o| t.cf[o as usize] != t.cf[k as usize] && on[t.cf[o as usize] as usize]) {
			let o = if t.cv[o as usize] == v { o } else { t.next(o) };
			if fan.contains(&o) || remap.contains_key(&o) {
				break;
			}
			fan.push(o);
			k = o;
		}
		let s = t.dir(k).normalize_or_zero();
		let sin = s.cross(t.dir(c).normalize_or_zero()).length().max(0.1);
		let x = t.add_vert_from(t.co[v as usize] + s * width(t, c) / sin, &[(v, 1.0)]);
		fan.iter().for_each(|&c| {
			remap.insert(c, x);
		});
	}
	let ends: Vec<[u32; 4]> = border.iter().map(|&c| [t.cv[c as usize], t.cv[t.next(c) as usize], c, t.next(c)]).collect();
	let old: Vec<u32> = faces.iter().flat_map(|&f| t.face_edges(f).to_vec()).collect();
	for &f in faces {
		let cs: Vec<u32> = t.corners(f).collect();
		if !cs.iter().any(|c| remap.contains_key(c)) {
			continue;
		}
		let vs: Vec<u32> = cs.iter().map(|c| remap.get(c).copied().unwrap_or(t.cv[*c as usize])).collect();
		for i in 0..cs.len() {
			let e = t.ce[cs[i] as usize];
			t.add_edge_like(vs[i], vs[(i + 1) % cs.len()], if edge_set.contains(&e) { NIL } else { e });
		}
		t.set_face(f, &vs, |i| Src::Copy(cs[i]));
		let r = t.corners(f);
		for (i, c) in cs.iter().enumerate() {
			if let Some(m) = blend.get(c) {
				t.mix(Domain::Corner, r.start + i as u32, m);
			}
		}
	}
	let mut rim = Vec::new();
	for [va, vb, ca, cb] in ends {
		let (Some(&na), Some(&nb)) = (remap.get(&ca), remap.get(&cb)) else { continue };
		let f = t.cf[ca as usize];
		let Some(g) = t.add_face(&[va, vb, nb, na], f, |i| Src::Copy([ca, cb, cb, ca][i])) else { continue };
		for (i, c) in [(2, cb), (3, ca)] {
			if let Some(m) = blend.get(&c) {
				t.mix(Domain::Corner, t.corners(g).start + i, m);
			}
		}
		rim.push(g);
	}
	t.drop_loose(old);
	if a.depth != 0.0 {
		let mut vs: Vec<u32> = faces.iter().flat_map(|&f| t.face_verts(f).to_vec()).collect();
		vs.sort_unstable();
		vs.dedup();
		for v in vs {
			let from = goes.get(&v).map_or(v, |g| g.1);
			if let Some(d) = depth.get(&from) {
				t.set_co(v, t.co[v as usize] + *d * a.depth);
			}
		}
	}
	rim
}
fn same_uv(t: &Topo, a: u32, b: u32) -> bool {
	t.uv_names().iter().all(|n| t.uv(n, a).abs_diff_eq(t.uv(n, b), 1e-5))
}
fn dist_to_face(t: &Topo, f: u32, p: Vec3) -> f32 {
	let v = t.face_verts(f);
	(1..v.len() - 1).map(|i| crate::bvh::closest_on_triangle(p, [t.co[v[0] as usize], t.co[v[i] as usize], t.co[v[i + 1] as usize]]).0.distance(p)).fold(f32::MAX, f32::min)
}

/// Copy the selected part; the copy becomes the selection. Returns the new vertices.
pub fn duplicate(t: &mut Topo) -> Vec<u32> {
	let (fs, es, vs) = (t.sel_faces(), t.sel_edges(), t.sel_verts());
	let mut map: FxHashMap<u32, u32> = Default::default();
	let mut out = Vec::with_capacity(vs.len());
	let mut extra: Vec<u32> = es.iter().flat_map(|&e| t.ev[e as usize]).chain(fs.iter().flat_map(|&f| t.face_verts(f).to_vec())).collect();
	extra.extend(vs);
	extra.sort_unstable();
	extra.dedup();
	for v in extra {
		let n = t.dup_vert(v);
		map.insert(v, n);
		out.push(n);
	}
	let ne: Vec<u32> = es.iter().map(|&e| { let [a, b] = t.ev[e as usize]; t.add_edge_like(map[&a], map[&b], e) }).collect();
	let nf: Vec<u32> = fs.iter().filter_map(|&f| copy_face(t, f, &map)).collect();
	select_top(t, &nf, &ne, &out);
	out
}
fn copy_face(t: &mut Topo, f: u32, map: &FxHashMap<u32, u32>) -> Option<u32> {
	let cs: Vec<u32> = t.corners(f).collect();
	let v: Vec<u32> = cs.iter().map(|&c| map[&t.cv[c as usize]]).collect();
	for i in 0..v.len() {
		t.add_edge_like(v[i], v[(i + 1) % v.len()], t.ce[cs[i] as usize]);
	}
	t.add_face(&v, f, |i| Src::Copy(cs[i]))
}

/// Give every group of faces round a vertex that no uncut edge connects its own vertex. The first group keeps the old
/// one. Returns the new vertices with a corner of their group.
pub fn split_fans(t: &mut Topo, v: u32, cut: &dyn Fn(u32) -> bool) -> Vec<(u32, u32)> {
	let all: Vec<u32> = t.corners_at(v).collect();
	let mut seen: FxHashSet<u32> = Default::default();
	let mut fans: Vec<Vec<u32>> = Vec::new();
	for &c in &all {
		if !seen.insert(c) {
			continue;
		}
		let mut fan = vec![c];
		let mut i = 0;
		while i < fan.len() {
			for e in [t.ce[fan[i] as usize], t.ce[t.prev(fan[i]) as usize]] {
				if cut(e) {
					continue;
				}
				for k in t.corners_of(e) {
					let o = if t.cv[k as usize] == v { k } else { t.next(k) };
					if seen.insert(o) {
						fan.push(o);
					}
				}
			}
			i += 1;
		}
		fans.push(fan);
	}
	let mut out = Vec::new();
	for fan in fans.into_iter().skip(1) {
		let n = t.dup_vert(v);
		let mut first = NIL;
		for c in fan {
			let f = t.cf[c as usize];
			t.remap_face(f, |x| if x == v { n } else { x });
			first = f;
		}
		out.push((n, first));
	}
	out
}

/// Pull faces apart along edges. Returns pairs of old and new vertices.
pub fn split_edges(t: &mut Topo, edges: &[u32]) -> Vec<(u32, u32)> {
	let mut key: FxHashSet<[u32; 2]> = Default::default();
	let mut root: FxHashMap<u32, u32> = Default::default();
	let id = |root: &FxHashMap<u32, u32>, v: u32| root.get(&v).copied().unwrap_or(v);
	let mut vs: Vec<u32> = Vec::new();
	for &e in edges {
		let [a, b] = t.ev[e as usize];
		key.insert([a.min(b), a.max(b)]);
		vs.extend([a, b]);
	}
	vs.sort_unstable();
	vs.dedup();
	let mut out = Vec::new();
	for v in vs {
		// edges are known by the vertices they had before any splitting
		let near: Vec<(u32, bool)> = t.edges_of(v).map(|e| { let [a, b] = t.ev[e as usize].map(|x| id(&root, x)); (e, key.contains(&[a.min(b), a.max(b)])) }).collect();
		let cut = |e: u32| near.iter().any(|x| x.0 == e && x.1);
		for (n, _) in split_fans(t, v, &cut) {
			root.insert(n, v);
			out.push((v, n));
		}
		t.drop_loose(near.iter().filter(|x| x.1).map(|x| x.0).collect::<Vec<_>>());
	}
	out
}

fn rip(t: &mut Topo, c: &Ctx, a: &Rip) -> Result<Json> {
	let by = c.vec(v3(a.translate));
	let mut es: Vec<u32> = t.sel_edges().into_iter().filter(|&e| t.sides(e) > 1).collect();
	if es.is_empty() {
		// single vertices open along the edge nearest to the movement and the one that runs on from it
		for v in t.sel_verts() {
			let near: Vec<u32> = t.edges_of(v).filter(|&e| t.sides(e) > 1).collect();
			let dir = |e: u32| (t.co[t.other(e, v) as usize] - t.co[v as usize]).normalize_or_zero();
			let side = by.cross(t.vert_normal(v)).normalize_or(near.first().map_or(Vec3::X, |&e| dir(e)));
			let Some(&e) = near.iter().max_by(|a, b| dir(**a).dot(side).total_cmp(&dir(**b).dot(side))) else { continue };
			es.push(e);
			let on_border = t.edges_of(v).any(|e| t.sides(e) == 1);
			if !on_border {
				let o = t.loop_step(e, v).or_else(|| near.iter().copied().filter(|&x| x != e).min_by(|a, b| dir(*a).dot(dir(e)).total_cmp(&dir(*b).dot(dir(e)))));
				es.extend(o);
			}
		}
	}
	some(&es, "edge or vertex inside a surface")?;
	es.sort_unstable();
	es.dedup();
	let single = t.sel_edges().is_empty();
	let only: Option<FxHashSet<u32>> = single.then(|| t.sel_verts().into_iter().collect());
	let before: Vec<[u32; 2]> = es.iter().map(|&e| t.ev[e as usize]).collect();
	let mut pairs = split_edges(t, &es);
	if let Some(o) = &only {
		pairs.retain(|p| o.contains(&p.0));
	}
	if pairs.is_empty() {
		bail!("the selected edges do not cut the surface; take a path of at least two edges or one that ends at a border");
	}
	// of the two sides, the one lying towards the movement goes along
	let center = |t: &Topo, v: u32| {
		let l: Vec<Vec3> = t.corners_at(v).map(|c| t.face_center(t.cf[c as usize])).collect();
		l.iter().sum::<Vec3>() / l.len().max(1) as f32
	};
	let score: f32 = pairs.iter().map(|&(o, n)| (center(t, n) - center(t, o)).dot(by)).sum();
	let side: Vec<u32> = pairs.iter().map(|p| if score >= 0.0 { p.1 } else { p.0 }).collect();
	let other: FxHashMap<u32, u32> = pairs.iter().copied().collect();
	if a.fill {
		for [p, q] in before {
			let (n, m) = (other.get(&p).copied().unwrap_or(p), other.get(&q).copied().unwrap_or(q));
			let mut l = vec![p, q, m, n];
			l.dedup();
			if l.first() == l.last() {
				l.pop();
			}
			if l.len() < 3 {
				continue;
			}
			// look the same way as the faces beside
			let beside = t.find_edge(p, q).and_then(|e| t.corners_of(e).next());
			if let Some(c) = beside {
				if t.cv[c as usize] == p {
					l.reverse();
				}
				let f = t.cf[c as usize];
				t.add_face(&l, f, |_| Src::Copy(c));
			}
		}
	}
	move_all(t, &side, |_| by);
	select_top(t, &[], &[], &side);
	t.select_from_verts();
	Ok(json!({ "ripped": pairs.len() }))
}

pub fn register(r: &mut Registry) {
	r.add::<Extrude, _, _>("mesh.extrude", "Extrude", "Extrude the selected faces as one region, or the selected edges or vertices. The new part stays selected. Returns its normal in world space.", |s, a| edit(s, |t, c| extrude(t, c, &a)))
		.keys(&["edit:E"])
		.menu("Mesh/Extrude")
		.drag(Drag::Vector("translate"))
		.poll(in_edit_mode);
	r.add::<ByNormal, _, _>("mesh.extrude_normals", "Extrude Along Normals", "Extrude the selected faces and push every vertex along its own normal.", |s, a| {
		edit(s, |t, _| {
			let f = t.sel_faces();
			some(&f, "face")?;
			let by = shell(t, &f, a.even);
			let mut old: FxHashMap<u32, u32> = Default::default();
			let before: Vec<Vec<u32>> = f.iter().map(|&f| t.face_verts(f).to_vec()).collect();
			let (top, _) = lift_faces(t, &f);
			f.iter().zip(before).for_each(|(&f, b)| t.face_verts(f).iter().zip(b).for_each(|(&n, o)| { old.insert(n, o); }));
			move_all(t, &top, |v| by[&old[&v]] * a.offset);
			select_top(t, &f, &[], &[]);
			Ok(Json::Null)
		})
	})
	.menu("Mesh/Extrude")
	.drag(Drag::Length("offset"))
	.poll(in_edit_mode);
	r.add::<ByNormal, _, _>("mesh.extrude_faces", "Extrude Individual Faces", "Extrude every selected face for itself, along its own normal.", |s, a| {
		edit(s, |t, _| {
			let f = t.sel_faces();
			some(&f, "face")?;
			extrude_faces(t, &f, a.offset);
			select_top(t, &f, &[], &[]);
			Ok(Json::Null)
		})
	})
	.menu("Mesh/Extrude")
	.drag(Drag::Length("offset"))
	.poll(in_edit_mode);
	for (id, label, kind) in [("mesh.extrude_edges", "Extrude Edges", "edges"), ("mesh.extrude_verts", "Extrude Vertices", "verts")] {
		r.add::<Move, _, _>(id, label, "Extrude only the selected edges or vertices, also where whole faces are selected.", move |s, a| edit(s, |t, c| extrude(t, c, &Extrude { translate: a.translate, kind: kind.into(), ..Default::default() })))
			.menu("Mesh/Extrude")
			.drag(Drag::Vector("translate"))
			.poll(in_edit_mode);
	}
	r.add::<Inset, _, _>("mesh.inset", "Inset Faces", "Put a border inside the selected region or inside every face.", |s, a| {
		edit(s, |t, _| {
			let f = t.sel_faces();
			some(&f, "face")?;
			let rim = if a.individual { inset_faces(t, &f, &a) } else { inset_region(t, &f, &a) };
			t.drop_normals(rim.iter().chain(&f).copied().collect::<Vec<_>>());
			select_top(t, if a.select_outer { &rim } else { &f }, &[], &[]);
			Ok(json!({ "border_faces": rim.len() }))
		})
	})
	.keys(&["edit:I"])
	.menu("Mesh/Face")
	.drag(Drag::Length("thickness"))
	.poll(in_edit_mode);
	r.add::<Move, _, _>("mesh.duplicate", "Duplicate", "Copy the selected part of the mesh and select the copy.", |s, a| {
		edit(s, |t, c| {
			some(&t.sel_verts(), "vertex")?;
			let v = duplicate(t);
			let by = c.vec(v3(a.translate));
			v.iter().for_each(|&v| t.set_co(v, t.co[v as usize] + by));
			Ok(Json::Null)
		})
	})
	.keys(&["edit:Shift+D"])
	.menu("Mesh")
	.drag(Drag::Vector("translate"))
	.poll(in_edit_mode);
	r.add::<NoParams, _, _>("mesh.split", "Split", "Detach the selected part; it stays in place.", |s, _| {
		edit(s, |t, _| {
			let (f, e, v) = (t.sel_faces(), t.sel_edges(), t.sel_verts());
			some(&v, "vertex")?;
			duplicate(t);
			f.iter().for_each(|&f| t.kill_face(f));
			t.drop_loose(e);
			v.into_iter().for_each(|v| if t.valence(v) == 0 { t.kill_vert(v) });
			Ok(Json::Null)
		})
	})
	.keys(&["edit:Y"])
	.menu("Mesh/Split")
	.poll(in_edit_mode);
	r.add::<EdgeSplit, _, _>("mesh.edge_split", "Faces by Edges", "Pull faces apart along the selected edges, or at the selected vertices.", |s, a| {
		edit(s, |t, _| {
			let e: Vec<u32> = match a.kind.as_str() {
				"verts" => t.sel_verts().iter().flat_map(|&v| t.edges_of(v).collect::<Vec<_>>()).collect(),
				_ => t.sel_edges(),
			};
			some(&e, "edge")?;
			let first = t.ev.len();
			let pairs = if a.kind == "verts" { t.sel_verts().into_iter().flat_map(|v| split_fans(t, v, &|_| true).into_iter().map(move |x| (v, x.0))).collect() } else { split_edges(t, &e) };
			t.drop_loose(e);
			// both sides stay selected
			pairs.iter().for_each(|&(o, n)| t.vsel[n as usize] = t.vsel[o as usize]);
			for e in first..t.ev.len() {
				t.esel[e] = (t.e_ok(e as u32) && t.ev[e].iter().all(|&v| t.vsel[v as usize] != 0)) as u8;
			}
			Ok(json!({ "new_vertices": pairs.len() }))
		})
	})
	.menu("Mesh/Split")
	.poll(in_edit_mode);
	r.add::<Rip, _, _>("mesh.rip", "Rip Region", "Tear the surface open along the selected edges or at the selected vertices and move one side.", |s, a| edit(s, |t, c| rip(t, c, &a))).keys(&["edit:V"]).menu("Mesh/Split").drag(Drag::Vector("translate")).poll(in_edit_mode);
	r.add::<Move, _, _>("mesh.rip_fill", "Rip Vertices and Fill", "Tear the surface open and close the gap with new faces.", |s, a| edit(s, |t, c| rip(t, c, &Rip { translate: a.translate, fill: true }))).keys(&["edit:Alt+V"]).menu("Mesh/Split").drag(Drag::Vector("translate")).poll(in_edit_mode);
	r.add::<Separate, _, _>("mesh.separate", "Separate", "Make new objects out of the selected part, of every material or of every loose piece.", |s, a| {
		let (o, id) = s.active_mesh()?;
		let m = s.doc.meshes.get(id).unwrap().clone();
		let names = separate(&m, a.by)?;
		let mut it = names.into_iter();
		*s.doc.meshes.get_mut(id).unwrap() = it.next().unwrap();
		let new: Vec<_> = it.map(|m| super::sibling(s, o, m)).collect();
		Ok(json!({ "objects": new.iter().map(|o| &s.doc.objects.get(*o).unwrap().name).collect::<Vec<_>>() }))
	})
	.keys(&["edit:P"])
	.menu("Mesh")
	.poll(in_edit_mode);
}

/// The mesh in parts; the first one stays with the object.
pub fn separate(m: &r3d_core::Mesh, by: SeparateBy) -> Result<Vec<r3d_core::Mesh>> {
	let mut l = match by {
		SeparateBy::Loose => flat::loose_parts(m),
		SeparateBy::Material => {
			let mut g: std::collections::BTreeMap<usize, Vec<u32>> = Default::default();
			(0..m.faces()).for_each(|f| g.entry(m.material_of(f)).or_default().push(f as u32));
			let mut out: Vec<_> = g.into_iter().map(|(s, f)| {
				let mut p = flat::part(m, &f, &[], &[]);
				if let Some(&x) = m.materials.get(s) {
					p.materials = vec![x];
					p.attrs.remove(attr::MATERIAL);
				}
				p
			}).collect();
			if out.is_empty() {
				out.push(m.clone());
			}
			out
		}
		SeparateBy::Selected => {
			let on = |n: &str, k: usize| m.bools(n).map_or(vec![false; k], |b| b.iter().map(|x| *x != 0).collect::<Vec<_>>());
			let (v, e, f) = (on(attr::SEL_VERT, m.verts()), on(attr::SEL_EDGE, m.edges.len()), on(attr::SEL_FACE, m.faces()));
			if !v.contains(&true) {
				bail!("nothing is selected");
			}
			let list = |x: &[bool], want: bool| (0..x.len() as u32).filter(|&i| x[i as usize] == want).collect::<Vec<_>>();
			// a loose edge or vertex goes over only when no face is left behind on it
			let mut used = vec![false; m.edges.len()];
			(0..m.faces()).filter(|&f| !f_on(&f, m)).for_each(|x| m.face_range(x).for_each(|c| used[m.corner_edges[c] as usize] = true));
			fn f_on(f: &usize, m: &r3d_core::Mesh) -> bool {
				m.bools(attr::SEL_FACE).is_some_and(|b| b[*f] != 0)
			}
			let go_e: Vec<u32> = list(&e, true);
			let stay_e: Vec<u32> = (0..m.edges.len() as u32).filter(|&i| !e[i as usize] || used[i as usize]).collect();
			let mut busy = vec![false; m.verts()];
			stay_e.iter().for_each(|&i| m.edges[i as usize].iter().for_each(|&v| busy[v as usize] = true));
			let stay_v: Vec<u32> = (0..m.verts() as u32).filter(|&i| !v[i as usize] || busy[i as usize]).collect();
			flat::parts(m, vec![(list(&f, false), stay_e, stay_v), (list(&f, true), go_e, list(&v, true))])
		}
	};
	if l.len() < 2 && by != SeparateBy::Selected {
		bail!("the mesh is one piece already");
	}
	for p in l.iter_mut().skip(1) {
		p.attrs.retain(|n, _| !n.starts_with(".select"));
	}
	Ok(l)
}
#[cfg(test)]
mod tests {
	use crate::{prim, testing::*};
	use serde_json::json;
	#[test]
	fn boxes_grow_by_the_right_amount() {
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "mesh.face_mode", json!({}));
		run(&mut s, "mesh.select_facing", json!({ "direction": [0, 0, 1] }));
		let r = run(&mut s, "mesh.extrude", json!({ "translate": [0, 0, 1.5] }));
		assert_eq!(r["normal"], json!([0.0, 0.0, 1.0]));
		let m = mesh(&s);
		assert!((volume(&m) - 14.0).abs() < 1e-5 && closed(&m) && euler(&m) == 2);
		assert_eq!((m.verts(), m.faces()), (12, 10));
		run(&mut s, "mesh.inset", json!({ "thickness": 0.5, "depth": -1.0 }));
		let m = mesh(&s);
		assert!((volume(&m) - 14.0 + 1.0 * (1.0 + 4.0 + 2.0) / 3.0 ).abs() < 1e-4, "{}", volume(&m));
		assert!(closed(&m));
		// a sheet becomes a closed box
		let mut s = session(&prim::plane(2.0));
		run(&mut s, "mesh.extrude", json!({ "offset": 0.5 }));
		let m = mesh(&s);
		assert!(closed(&m) && (volume(&m) - 2.0).abs() < 1e-6, "{}", volume(&m));
		// thickness is even round a cube
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "mesh.extrude_normals", json!({ "offset": 0.25 }));
		assert!((volume(&mesh(&s)) - 2.5f64.powi(3)).abs() < 1e-3, "{}", volume(&mesh(&s)));
	}
	#[test]
	fn insets_have_the_width_asked_for() {
		let mut s = session(&prim::grid(4.0, 4, 4));
		run(&mut s, "mesh.inset", json!({ "thickness": 0.25 }));
		let m = mesh(&s);
		let inner: f64 = (0..m.faces()).filter(|&f| m.bools(".select_face").unwrap()[f] != 0).map(|f| r3d_core::newell(m.face_verts(f).iter().map(|&v| m.positions[v as usize])).length() as f64 * 0.5).sum();
		assert!((inner - 3.5 * 3.5).abs() < 1e-4 && (area(&m) - 16.0).abs() < 1e-4, "{inner}");
		// the UVs still lie where the points lie
		for (c, uv) in m.uvs().unwrap().iter().enumerate() {
			let p = m.positions[m.corner_verts[c] as usize].truncate() / 4.0 + 0.5;
			let inside = m.bools(".select_vert").unwrap()[m.corner_verts[c] as usize] != 0;
			assert!(!inside || p.distance(*uv) < 0.07, "{p} {uv}");
		}
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "mesh.inset", json!({ "thickness": 0.5, "individual": true }));
		let m = mesh(&s);
		assert!(closed(&m) && (volume(&m) - 8.0).abs() < 1e-5 && m.faces() == 30);
	}
	#[test]
	fn every_tool_leaves_a_whole_mesh() {
		let mut n = 0;
		for m in zoo() {
			for (seed, ratio) in [(1, 0.2), (2, 0.6), (3, 1.0)] {
				for mode in ["mesh.vertex_mode", "mesh.edge_mode", "mesh.face_mode"] {
					for (id, p) in [
						("mesh.extrude", json!({ "translate": [0.1, 0.2, 0.3] })),
						("mesh.extrude_normals", json!({ "offset": 0.1 })),
						("mesh.extrude_faces", json!({ "offset": 0.1 })),
						("mesh.extrude_edges", json!({ "translate": [0.1, 0.2, 0.3] })),
						("mesh.extrude_verts", json!({ "translate": [0.1, 0.2, 0.3] })),
						("mesh.inset", json!({ "thickness": 0.05, "depth": 0.02 })),
						("mesh.inset", json!({ "thickness": 0.05, "boundary": false })),
						("mesh.inset", json!({ "thickness": 0.05, "individual": true, "relative": true })),
						("mesh.duplicate", json!({})),
						("mesh.split", json!({})),
						("mesh.edge_split", json!({})),
						("mesh.edge_split", json!({ "kind": "verts" })),
						("mesh.rip", json!({ "translate": [0.1, 0, 0] })),
						("mesh.rip_fill", json!({ "translate": [0, 0.1, 0] })),
						("mesh.separate", json!({})),
						("mesh.separate", json!({ "by": "material" })),
						("mesh.separate", json!({ "by": "loose" })),
					] {
						let mut s = session(&m);
						run(&mut s, mode, json!({}));
						run(&mut s, "mesh.select_random", json!({ "ratio": ratio, "seed": seed }));
						n += try_run(&mut s, id, p) as u32;
						if id == "mesh.split" || id == "mesh.edge_split" || id == "mesh.separate" {
							let a: f64 = s.doc.meshes.iter().map(|m| area(m.1)).sum();
							assert!((a - area(&m)).abs() < 1e-4 * a.max(1.0), "{id} {}: {a} {}", m.name, area(&m));
						}
					}
				}
			}
		}
		assert!(n > 800, "{n}");
	}
}
