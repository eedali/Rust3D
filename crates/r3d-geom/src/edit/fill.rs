//! New faces between things that are there: fill, bridge, grid fill, spin, screw, hull, symmetry, poke.
use super::{Ctx, edit, extrude, in_edit_mode, knife, select, some, v3};
use crate::topo::{NIL, Src, Topo};
use anyhow::{Result, bail};
use glam::{Mat3, Mat4, Quat, Vec2, Vec3};
use r3d_core::{AttrData, Domain, Drag, NoParams, ReflectEnum, Registry, attr, newell};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value as Json, json};

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Between {
	/// Straight from one loop to the other
	#[default]
	Linear,
	/// Leave both loops at a right angle to their plane
	Path,
	/// Go on in the direction of the surface around
	Surface,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Loops {
	/// Every loop with the next one
	#[default]
	Open,
	/// The last one with the first as well
	Closed,
	/// First with second, third with fourth
	Pairs,
}
params! {
	pub struct Fill {
		/// Keep one polygon instead of triangles where there is no hole
		ngon: bool,
	}
	pub struct Bridge {
		/// Loops of edges to put between
		cuts: u32,
		/// Turn the second loop by this many vertices
		twist: i32,
		/// How several loops are connected
		connect: Loops,
		/// Course of the faces between the loops
		interpolation: Between,
		/// Strength of the curve for path and surface
		smoothness: f32 = 1.0,
		/// Widen (above 0) or narrow the middle
		profile_factor: f32,
		/// Weld the loops together instead of building faces
		merge: bool,
		/// 0 = on the first loop, 1 = on the second
		merge_factor: f32 = 0.5,
	}
	pub struct GridFill {
		/// Columns; 0 = as square as possible
		span: u32,
		/// Turn the grid by this many vertices
		offset: i32,
	}
	pub struct Spin {
		/// Number of copies along the way
		steps: u32 = 12,
		/// Degrees
		angle: f32 = 90.0,
		/// Axis to turn about, in world space
		axis: [f32; 3] = [0.0, 0.0, 1.0],
		/// Point on the axis in world space; default: the 3D cursor
		center: Option<[f32; 3]>,
		/// Movement along the way, in world units
		translate: [f32; 3],
		/// Separate copies instead of connected faces
		duplicate: bool,
		/// Weld the end to the start after a full turn
		auto_merge: bool = true,
	}
	pub struct Screw {
		/// Number of turns
		turns: f32 = 1.0,
		/// Copies in one turn
		steps: u32 = 12,
		/// Movement along the axis in one turn
		pitch: f32 = 1.0,
		/// Axis to turn about, in world space
		axis: [f32; 3] = [0.0, 0.0, 1.0],
		/// Point on the axis in world space; default: the 3D cursor
		center: Option<[f32; 3]>,
	}
	pub struct Hull {
		/// Join faces that lie in one plane
		join: bool = true,
		/// Remove the selected parts inside
		delete_unused: bool = true,
	}
	pub struct Symmetrize {
		/// Side to keep and copy: -x, +x, -y, +y, -z or +z, in object space
		direction: String = "-x".into(),
		/// Vertices nearer than this to the middle are put onto it
		threshold: f32 = 1e-4,
	}
	pub struct Mirror {
		/// x, y or z
		axis: String = "x".into(),
		/// global, local, normal or cursor
		orientation: String,
		/// Place of the mirror in world space; default: the pivot setting
		center: Option<[f32; 3]>,
	}
	pub struct Poke {
		/// Move the new points along the normals
		offset: f32,
		/// Offset as a share of the size of the face
		offset_relative: bool,
		/// weighted, median or bounds
		center: String = "weighted".into(),
	}
}

/// A corner at the vertex to take attributes from.
fn near_corner(t: &Topo, v: u32) -> Src {
	t.corners_at(v).next().map_or(Src::None, Src::Copy)
}
fn add_like(t: &mut Topo, vs: &[u32], like: u32) -> Option<u32> {
	let src: Vec<Src> = vs.iter().map(|&v| near_corner(t, v)).collect();
	let f = t.add_face(vs, like, |i| src[i])?;
	t.fhide[f as usize] = 0;
	Some(f)
}

/// Close loops lying in one plane. Loops inside others become holes. `n` tells where the faces look.
pub fn fill_loops(t: &mut Topo, loops: &[Vec<u32>], n: Vec3, like: u32) -> Vec<u32> {
	let n = n.normalize_or(Vec3::Z);
	let (u, v) = n.any_orthonormal_pair();
	let flat = |t: &Topo, l: &[u32]| l.iter().map(|&i| Vec2::new(t.co[i as usize].dot(u), t.co[i as usize].dot(v))).collect::<Vec<Vec2>>();
	let polys: Vec<Vec<Vec2>> = loops.iter().map(|l| flat(t, l)).collect();
	let boxes: Vec<(Vec2, Vec2)> = polys.iter().map(|p| p.iter().fold((Vec2::MAX, Vec2::MIN), |b, x| (b.0.min(*x), b.1.max(*x)))).collect();
	let holds = |a: usize, b: usize| {
		let p = polys[b][0];
		a != b && p.cmpge(boxes[a].0).all() && p.cmple(boxes[a].1).all() && boxes[b].0.cmpge(boxes[a].0).all() && boxes[b].1.cmple(boxes[a].1).all() && knife::in_polygon(p, &polys[a])
	};
	let outer: Vec<Vec<usize>> = (0..loops.len()).map(|b| (0..loops.len()).filter(|&a| holds(a, b)).collect()).collect();
	let mut out = Vec::new();
	for i in 0..loops.len() {
		if outer[i].len() % 2 == 1 {
			continue;
		}
		let mut l = loops[i].clone();
		if newell(l.iter().map(|&v| t.co[v as usize])).dot(n) < 0.0 {
			l.reverse();
		}
		let holes: Vec<usize> = (0..loops.len()).filter(|&h| outer[h].len() == outer[i].len() + 1 && outer[h].contains(&i)).collect();
		let Some(f) = add_like(t, &l, like) else { continue };
		let mut pieces = vec![f];
		let mut bad = false;
		for &h in &holes {
			let at = knife::piece_with(t, &pieces, t.co[loops[h][0] as usize]);
			match knife::punch(t, pieces[at], &loops[h]) {
				Some((g, inside)) => {
					pieces.push(g);
					t.kill_face(inside);
				}
				None => bad = true,
			}
		}
		if bad {
			// no room for two straight connections: triangles always fit
			let es: Vec<u32> = pieces.iter().flat_map(|&p| t.face_edges(p).to_vec()).collect();
			pieces.iter().for_each(|&p| t.kill_face(p));
			let rim: FxHashSet<u32> = [i].iter().chain(&holes).flat_map(|&k| (0..loops[k].len()).filter_map(|j| t.find_edge(loops[k][j], loops[k][(j + 1) % loops[k].len()])).collect::<Vec<_>>()).collect();
			es.into_iter().filter(|e| !rim.contains(e)).for_each(|e| if t.e_ok(e) && t.sides(e) == 0 { t.kill_edge(e) });
			pieces = triangles(t, &[&[i][..], &holes].concat().iter().map(|&k| loops[k].clone()).collect::<Vec<_>>(), n, like);
		}
		out.extend(pieces);
	}
	out
}
/// Triangles for an outline with holes.
fn triangles(t: &mut Topo, loops: &[Vec<u32>], n: Vec3, like: u32) -> Vec<u32> {
	let (u, v) = n.any_orthonormal_pair();
	let ids: Vec<u32> = loops.concat();
	let mut k = 0;
	let polys: Vec<Vec<(f64, f64)>> = loops.iter().map(|l| l.iter().map(|&i| (t.co[i as usize].dot(u) as f64, t.co[i as usize].dot(v) as f64)).collect()).collect();
	let sets: Vec<Vec<manifold_rust::types::PolyVert>> = polys
		.iter()
		.enumerate()
		.map(|(i, p)| {
			let area: f64 = (0..p.len()).map(|j| { let (a, b) = (p[j], p[(j + 1) % p.len()]); a.0 * b.1 - a.1 * b.0 }).sum();
			let mut l: Vec<_> = p.iter().map(|q| { k += 1; manifold_rust::types::PolyVert { pos: manifold_rust::linalg::Vec2::new(q.0, q.1), idx: k - 1 } }).collect();
			if (area > 0.0) != (i == 0) {
				l.reverse();
			}
			l
		})
		.collect();
	manifold_rust::polygon::triangulate_idx(&sets, 0.0, false).into_iter().filter_map(|x| add_like(t, &[ids[x.x as usize], ids[x.y as usize], ids[x.z as usize]], like)).collect()
}

/// Turn a loop so that a face on it looks the same way as the faces around.
fn orient(t: &Topo, l: &mut [u32]) -> u32 {
	let (mut same, mut like) = (0i32, NIL);
	for i in 0..l.len() {
		let (a, b) = (l[i], l[(i + 1) % l.len()]);
		if let Some(e) = t.find_edge(a, b) {
			for c in t.corners_of(e) {
				same += if t.cv[c as usize] == a { 1 } else { -1 };
				like = t.cf[c as usize];
			}
		}
	}
	let n = newell(l.iter().map(|&v| t.co[v as usize]));
	if same > 0 || (same == 0 && n.dot(Vec3::new(0.01, -0.1, 1.0)) < 0.0) {
		l.reverse();
	}
	like
}

/// Join pieces of outline end to end, always going on at the nearest free end.
fn link(t: &Topo, mut parts: Vec<Vec<u32>>) -> Vec<u32> {
	let p = |v: u32| t.co[v as usize];
	parts.sort_by_key(|x| x.len());
	let mut l = parts.pop().unwrap_or_default();
	if parts.iter().all(|x| x.len() == 1) && l.len() == 1 {
		// single points: go round their middle
		let mut v: Vec<u32> = l.into_iter().chain(parts.concat()).collect();
		let o = v.iter().map(|&i| p(i)).sum::<Vec3>() / v.len() as f32;
		let mut n = v.iter().map(|&i| t.vert_normal(i)).sum::<Vec3>().normalize_or_zero();
		let far = v.iter().map(|&i| p(i) - o).fold(Vec3::ZERO, |a, b| if b.length() > a.length() { b } else { a });
		let own = v.iter().map(|&i| far.cross(p(i) - o)).fold(Vec3::ZERO, |a, b| if b.length() > a.length() { b } else { a }).normalize_or(Vec3::Z);
		if n.dot(own).abs() < 0.5 {
			n = own;
		}
		let y = n.cross(far).normalize_or_zero();
		let x = y.cross(n);
		v.sort_by(|&a, &b| {
			let k = |i: u32| (p(i) - o).dot(y).atan2((p(i) - o).dot(x));
			k(a).total_cmp(&k(b))
		});
		return v;
	}
	while !parts.is_empty() {
		let end = p(*l.last().unwrap());
		let start = p(l[0]);
		// the way that is short on both sides wins, which keeps a quad from crossing itself
		let cost = |x: &[u32], turn: bool| {
			let (a, b) = if turn { (x[x.len() - 1], x[0]) } else { (x[0], x[x.len() - 1]) };
			p(a).distance(end) + if parts.len() == 1 { p(b).distance(start) } else { 0.0 }
		};
		let (i, turn) = (0..parts.len()).flat_map(|i| [(i, false), (i, true)]).min_by(|a, b| cost(&parts[a.0], a.1).total_cmp(&cost(&parts[b.0], b.1))).unwrap();
		let mut x = parts.swap_remove(i);
		if turn {
			x.reverse();
		}
		l.extend(x);
	}
	l
}

/// What F does: a face or an edge out of the selected elements.
fn make(t: &mut Topo) -> Result<Json> {
	let (fs, es, vs) = (t.sel_faces(), t.sel_edges(), t.sel_verts());
	some(&vs, "vertex")?;
	let mut new: Vec<u32> = Vec::new();
	let mut wire = Vec::new();
	let covered: FxHashSet<u32> = fs.iter().flat_map(|&f| t.face_verts(f).to_vec()).collect();
	if fs.len() > 1 && vs.iter().all(|v| covered.contains(v)) {
		// a region becomes one face
		let mut seen = vec![true; t.len(Domain::Face)];
		fs.iter().for_each(|&f| seen[f as usize] = false);
		for &f in &fs {
			if !seen[f as usize] {
				let g = t.flood(f, &mut seen, &|_| false);
				new.extend(t.join_faces(&g));
			}
		}
		if new.is_empty() {
			bail!("the selected faces do not form a region without holes");
		}
	} else if vs.len() == 1 {
		let v = vs[0];
		let b: Vec<u32> = t.edges_of(v).filter(|&e| t.sides(e) < 2).collect();
		let [a, c] = b[..] else { bail!("one vertex makes a face only at a corner of a border; select two or more") };
		let (p, q) = (t.other(a, v), t.other(c, v));
		let n = t.add_vert_from(t.co[p as usize] + t.co[q as usize] - t.co[v as usize], &[(p, 0.5), (q, 0.5)]);
		let mut l = vec![p, v, q, n];
		let like = orient(t, &mut l);
		new.extend(add_like(t, &l, like));
		wire.push(n);
	} else if vs.len() == 2 {
		let e = t.find_edge(vs[0], vs[1]);
		if let Some(e) = e {
			// go on with a strip: the neighbours along the border close the face
			let beside = |v: u32, not: u32| {
				let l: Vec<u32> = t.edges_of(v).filter(|&x| x != e && t.sides(x) == 1).map(|x| t.other(x, v)).filter(|&o| o != not).collect();
				if l.len() == 1 { Some(l[0]) } else { None }
			};
			let (Some(a), Some(b)) = (beside(vs[0], vs[1]), beside(vs[1], vs[0])) else { bail!("the edge is there already; select more to make a face") };
			let mut l = vec![a, vs[0], vs[1], b];
			l.dedup();
			let like = orient(t, &mut l);
			new.extend(add_like(t, &l, like));
		} else {
			let e = t.add_edge(vs[0], vs[1]);
			t.select_edge(e);
			return Ok(json!({ "new_edges": 1 }));
		}
	} else {
		let mut ch = t.chains(&es);
		let ends: FxHashSet<u32> = ch.iter().flat_map(|c| c.verts.clone()).collect();
		if !ch.is_empty() && ch.iter().all(|c| c.closed) && vs.iter().all(|v| ends.contains(v)) {
			for c in &mut ch {
				let like = orient(t, &mut c.verts);
				if t.find_face(&c.verts).is_none() {
					new.extend(add_like(t, &c.verts, like));
				}
			}
		} else {
			let parts: Vec<Vec<u32>> = ch.into_iter().map(|c| c.verts).chain(vs.iter().filter(|v| !ends.contains(v)).map(|&v| vec![v])).collect();
			let mut l = link(t, parts);
			let mut once = FxHashSet::default();
			l.retain(|v| once.insert(*v));
			let like = orient(t, &mut l);
			if t.find_face(&l).is_none() {
				new.extend(add_like(t, &l, like));
			}
		}
		if new.is_empty() {
			bail!("that face is there already");
		}
	}
	t.clear_selection();
	new.iter().for_each(|&f| t.select_face(f));
	wire.iter().for_each(|&v| t.vsel[v as usize] = 1);
	Ok(json!({ "new_faces": new.len() }))
}

/// Edge loops in the selection; borders of selected faces when faces are selected.
fn loops(t: &mut Topo) -> Result<Vec<crate::topo::Chain>> {
	let fs = t.sel_faces();
	let on: FxHashSet<u32> = fs.iter().copied().collect();
	let es: Vec<u32> = t.sel_edges().into_iter().filter(|&e| on.is_empty() || !t.faces_of(e).any(|f| on.contains(&f)) || t.faces_of(e).any(|f| !on.contains(&f)) || t.sides(e) == 1).collect();
	let ch = t.chains(&es);
	if ch.len() < 2 {
		bail!("select at least two separate edge loops");
	}
	// selected faces make way for the bridge, but a piece that hangs on nothing else closes its end
	let mut seen: FxHashSet<u32> = FxHashSet::default();
	let mut gone: Vec<u32> = Vec::new();
	for &f in &fs {
		if !seen.insert(f) {
			continue;
		}
		let (mut piece, mut k, mut held) = (vec![f], 0, false);
		while k < piece.len() {
			for &e in &t.face_edges(piece[k]).to_vec() {
				for o in t.faces_of(e) {
					if !on.contains(&o) {
						held = true;
					} else if seen.insert(o) {
						piece.push(o);
					}
				}
			}
			k += 1;
		}
		if held {
			gone.extend(piece);
		}
	}
	let stays: FxHashSet<u32> = ch.iter().flat_map(|c| c.edges.iter().copied()).collect();
	let mut loose: Vec<u32> = gone.iter().flat_map(|&f| t.face_edges(f).to_vec()).filter(|e| !stays.contains(e)).collect();
	loose.sort_unstable();
	loose.dedup();
	gone.iter().for_each(|&f| t.kill_face(f));
	t.drop_loose(loose);
	Ok(ch)
}

/// +1 when faces on the loop run along it, -1 against it.
fn runs(t: &Topo, v: &[u32], closed: bool) -> i32 {
	(0..v.len() - !closed as usize).filter_map(|i| t.find_edge(v[i], v[(i + 1) % v.len()]).map(|e| t.corners_of(e).map(|c| if t.cv[c as usize] == v[i] { 1 } else { -1 }).sum::<i32>())).sum::<i32>().signum()
}

/// Faces between two loops. Returns them.
pub fn bridge(t: &mut Topo, a: &[u32], b: &[u32], closed: bool, o: &Bridge) -> Vec<u32> {
	let (mut a, mut b) = (a.to_vec(), b.to_vec());
	let p = |t: &Topo, v: u32| t.co[v as usize];
	let (n, m) = (a.len(), b.len());
	let normal = |t: &Topo, l: &[u32]| newell(l.iter().map(|&v| t.co[v as usize])).normalize_or_zero();
	let ra = runs(t, &a, closed);
	if ra < 0 {
		a.reverse();
	}
	let rb = runs(t, &b, closed);
	if rb > 0 {
		b.reverse();
	}
	// place of the second loop where the connections are shortest
	let cost = |b: &[u32], off: usize| {
		let k = n.min(256);
		(0..k)
			.map(|i| {
				let u = i as f32 / k as f32;
				let (x, y) = ((u * n as f32) as usize, (u * m as f32) as usize);
				p(t, a[x]).distance_squared(p(t, b[(y + off) % m]))
			})
			.sum::<f32>()
	};
	let free = ra == 0 || rb == 0;
	if closed {
		let best = |b: &[u32]| (0..m).map(|k| (cost(b, k), k)).min_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
		let mut x = best(&b);
		if free {
			let mut r = b.clone();
			r.reverse();
			let y = best(&r);
			if y.0 < x.0 {
				(x, b) = (y, r);
			}
		}
		b.rotate_left((x.1 as i64 + o.twist as i64).rem_euclid(m as i64) as usize);
	} else {
		let far = |b: &[u32]| p(t, a[0]).distance(p(t, b[0])) + p(t, a[n - 1]).distance(p(t, b[m - 1]));
		let mut r = b.clone();
		r.reverse();
		if free && far(&r) < far(&b) || !free && far(&r) < far(&b) * 0.5 {
			b = r;
		}
	}
	if ra == 0 && rb == 0 && closed {
		// nothing around tells the outside: look away from the middle
		let (ca, cb) = (a.iter().map(|&v| p(t, v)).sum::<Vec3>() / n as f32, b.iter().map(|&v| p(t, v)).sum::<Vec3>() / m as f32);
		if normal(t, &a).dot(cb - ca) > 0.0 {
			a.reverse();
			b.reverse();
			a.rotate_right(1);
			b.rotate_right(1);
		}
	}
	if o.merge && n == m {
		for (&x, &y) in a.iter().zip(&b) {
			if x != y {
				let q = p(t, x).lerp(p(t, y), o.merge_factor);
				t.weld(y, x);
				t.set_co(x, q);
			}
		}
		return a.iter().flat_map(|&v| t.corners_at(v).map(|c| t.cf[c as usize]).collect::<Vec<_>>()).collect();
	}
	let like = [&a, &b].into_iter().find_map(|l| t.find_edge(l[0], l[1]).and_then(|e| t.faces_of(e).next())).unwrap_or(NIL);
	let cuts = o.cuts.min(1000) as usize;
	// point of a loop at a share of its vertices, as two vertices and a weight
	let spot = |l: &[u32], u: f32| {
		let k = l.len() - !closed as usize;
		let x = u * k as f32;
		let i = (x as usize).min(k - 1);
		(l[i], l[(i + 1) % l.len()], x - i as f32)
	};
	let mut rings = vec![a.clone()];
	if cuts > 0 {
		let count = n.max(m);
		let share = |i: usize| i as f32 / (count - !closed as usize) as f32;
		// direction in which each loop is left
		let leave = |t: &Topo, l: &[u32], towards: Vec3, out: f32| -> Vec<Vec3> {
			// off the surface the loop lies in, so that two faces side by side get a handle and not a tunnel; when nothing
			// tells its outside, or the way leads straight through the body, towards the other loop
			let nor = normal(t, l) * if out == 0.0 { 1.0 } else { out };
			let nor = if nor.dot(towards.normalize_or_zero()) < if out == 0.0 { 0.0 } else { -0.4 } { -nor } else { nor };
			(0..count)
				.map(|i| {
					let (x, _, _) = spot(l, share(i));
					if o.interpolation == Between::Path {
						return nor;
					}
					// away from the faces around
					let d: Vec3 = t.edges_of(x).filter(|&e| !l.contains(&t.other(e, x))).map(|e| (t.co[x as usize] - t.co[t.other(e, x) as usize]).normalize_or_zero()).sum();
					d.normalize_or(nor)
				})
				.collect()
		};
		let at = |t: &Topo, l: &[u32], i: usize| {
			let (x, y, w) = spot(l, share(i));
			p(t, x).lerp(p(t, y), w)
		};
		let (ca, cb) = (a.iter().map(|&v| p(t, v)).sum::<Vec3>() / n as f32, b.iter().map(|&v| p(t, v)).sum::<Vec3>() / m as f32);
		let (da, db) = if o.interpolation == Between::Linear { (Vec::new(), Vec::new()) } else { (leave(t, &a, cb - ca, if ra == 0 { 0.0 } else { -1.0 }), leave(t, &b, ca - cb, if rb == 0 { 0.0 } else { 1.0 })) };
		for k in 1..=cuts {
			let s = k as f32 / (cuts + 1) as f32;
			let mut q: Vec<Vec3> = (0..count)
				.map(|i| {
					let (x, y) = (at(t, &a, i), at(t, &b, i));
					if da.is_empty() {
						return x.lerp(y, s);
					}
					let r = x.distance(y) * o.smoothness * 0.5;
					let c = 1.0 - s;
					x * (c * c * c) + (x + da[i] * r) * (3.0 * c * c * s) + (y + db[i] * r) * (3.0 * c * s * s) + y * (s * s * s)
				})
				.collect();
			if o.profile_factor != 0.0 {
				let c = q.iter().sum::<Vec3>() / count as f32;
				let g = 1.0 + o.profile_factor * (s * std::f32::consts::PI).sin();
				q.iter_mut().for_each(|x| *x = c + (*x - c) * g);
			}
			let ring = (0..count)
				.map(|i| {
					let ((x, y, w), (x2, y2, w2)) = (spot(&a, share(i)), spot(&b, share(i)));
					t.add_vert_from(q[i], &[(x, (1.0 - w) * (1.0 - s)), (y, w * (1.0 - s)), (x2, (1.0 - w2) * s), (y2, w2 * s)])
				})
				.collect();
			rings.push(ring);
		}
	}
	rings.push(b);
	let mut out = Vec::new();
	for w in rings.windows(2) {
		let (a, b) = (&w[0], &w[1]);
		let (ka, kb) = (a.len() - !closed as usize, b.len() - !closed as usize);
		let (mut i, mut j) = (0, 0);
		while i < ka || j < kb {
			let (x, y) = (a[i % a.len()], b[j % b.len()]);
			let (nx, ny) = (a[(i + 1) % a.len()], b[(j + 1) % b.len()]);
			let (ui, uj) = ((i + 1) as f32 / ka as f32, (j + 1) as f32 / kb as f32);
			let l = if i < ka && j < kb && (ka == kb || (ui - uj).abs() < 1e-6) {
				(i, j) = (i + 1, j + 1);
				vec![nx, x, y, ny]
			} else if j >= kb || (i < ka && ui < uj) {
				i += 1;
				vec![nx, x, y]
			} else {
				j += 1;
				vec![x, y, ny]
			};
			let mut l = l;
			l.dedup();
			if l.first() == l.last() {
				l.pop();
			}
			out.extend(add_like(t, &l, like));
		}
	}
	out
}

fn bridge_all(t: &mut Topo, o: &Bridge) -> Result<Json> {
	let mut ch = loops(t)?;
	let closed = ch.iter().filter(|c| c.closed).count();
	if closed != 0 && closed != ch.len() {
		bail!("open and closed edge loops cannot be bridged together");
	}
	// neighbours follow each other
	let c = |l: &crate::topo::Chain| l.verts.iter().map(|&v| t.co[v as usize]).sum::<Vec3>() / l.verts.len() as f32;
	let mut list = vec![ch.remove(0)];
	while !ch.is_empty() {
		let e = c(list.last().unwrap());
		let i = (0..ch.len()).min_by(|&a, &b| c(&ch[a]).distance(e).total_cmp(&c(&ch[b]).distance(e))).unwrap();
		list.push(ch.remove(i));
	}
	if o.merge && list.iter().any(|l| l.verts.len() != list[0].verts.len()) {
		bail!("only loops with the same number of vertices can be merged");
	}
	let k = list.len();
	let pairs: Vec<(usize, usize)> = match o.connect {
		Loops::Open => (0..k - 1).map(|i| (i, i + 1)).collect(),
		Loops::Closed => (0..if k > 2 { k } else { 1 }).map(|i| (i, (i + 1) % k)).collect(),
		Loops::Pairs => (0..k / 2).map(|i| (2 * i, 2 * i + 1)).collect(),
	};
	let mut new = Vec::new();
	for (i, j) in pairs {
		let all = |t: &Topo, l: &[u32]| l.iter().all(|&v| t.v_ok(v));
		if all(t, &list[i].verts) && all(t, &list[j].verts) {
			new.extend(bridge(t, &list[i].verts, &list[j].verts, closed > 0, o));
		}
	}
	new.retain(|&f| t.f_ok(f));
	if new.is_empty() {
		bail!("the loops are connected already");
	}
	t.clear_selection();
	select::forget_order(t);
	if !o.merge {
		new.iter().for_each(|&f| t.select_face(f));
	} else {
		list.iter().flat_map(|l| &l.verts).for_each(|&v| if t.v_ok(v) { t.vsel[v as usize] = 1 });
		t.select_from_verts();
	}
	Ok(json!({ "new_faces": if o.merge { 0 } else { new.len() } }))
}

/// Quads that fill a closed loop; the inside is a smooth surface through the outline (Coons patch).
pub fn grid_fill(t: &mut Topo, l: &[u32], o: &GridFill) -> Result<Vec<u32>> {
	let n = l.len();
	if n < 4 || n % 2 == 1 {
		bail!("grid fill needs an even number of vertices, this loop has {n}");
	}
	let mut l = l.to_vec();
	let like = orient(t, &mut l);
	let p = |t: &Topo, v: u32| t.co[v as usize];
	let half = n / 2;
	let span = if o.span == 0 { (half / 2).max(1) } else { (o.span as usize).clamp(1, half - 1) };
	// corners go where the outline bends most
	let bend: Vec<f32> = (0..n).map(|i| (p(t, l[(i + n - 1) % n]) - p(t, l[i])).normalize_or_zero().dot((p(t, l[(i + 1) % n]) - p(t, l[i])).normalize_or_zero())).collect();
	let best = (0..half).map(|k| ([k, k + span, k + half, k + half + span].iter().map(|&i| bend[i % n]).sum::<f32>(), k)).fold((-9.0, 0), |a, b| if b.0 > a.0 + 1e-4 { b } else { a }).1;
	l.rotate_left((best as i64 + o.offset as i64).rem_euclid(n as i64) as usize);
	let rows = half - span;
	let mut g = vec![vec![NIL; rows + 1]; span + 1];
	for i in 0..=span {
		g[i][0] = l[i];
		g[i][rows] = l[(half + span - i) % n];
	}
	for j in 0..=rows {
		g[span][j] = l[span + j];
		g[0][j] = l[(n - j) % n];
	}
	for i in 1..span {
		for j in 1..rows {
			let (u, v) = (i as f32 / span as f32, j as f32 / rows as f32);
			let s = [(g[i][0], 1.0 - v), (g[i][rows], v), (g[0][j], 1.0 - u), (g[span][j], u), (g[0][0], -(1.0 - u) * (1.0 - v)), (g[span][0], -u * (1.0 - v)), (g[span][rows], -u * v), (g[0][rows], -(1.0 - u) * v)];
			let q = s.iter().map(|&(x, w)| p(t, x) * w).sum();
			g[i][j] = t.add_vert_from(q, &[(g[i][0], (1.0 - v) * 0.5), (g[i][rows], v * 0.5), (g[0][j], (1.0 - u) * 0.5), (g[span][j], u * 0.5)]);
		}
	}
	let mut out = Vec::new();
	for i in 0..span {
		for j in 0..rows {
			out.extend(add_like(t, &[g[i][j], g[i + 1][j], g[i + 1][j + 1], g[i][j + 1]], like));
		}
	}
	Ok(out)
}

fn spin(t: &mut Topo, c: &Ctx, steps: u32, step: Mat4, full: bool, dup: bool) -> Result<Json> {
	some(&t.sel_verts(), "vertex")?;
	let m = c.world.inverse() * step * c.world;
	let steps = steps.clamp(1, 100_000);
	let start: Vec<(u32, Vec3)> = t.sel_verts().iter().map(|&v| (v, t.co[v as usize])).collect();
	let wire = t.sel_faces().is_empty();
	let first = t.len(Domain::Face) as u32;
	for i in 0..steps {
		let last = full && i + 1 == steps;
		if dup {
			if last {
				break;
			}
			extrude::duplicate(t);
		} else {
			extrude::extrude(t, c, &extrude::Extrude::default())?;
		}
		for v in t.sel_verts() {
			t.set_co(v, m.transform_point3(t.co[v as usize]));
			t.map_keys(v, |p| p);
		}
	}
	if full && !dup {
		let end = t.sel_verts();
		let p: Vec<Vec3> = start.iter().map(|x| x.1).collect();
		let near = crate::bvh::Points::new(&p);
		let caps = t.sel_faces();
		if !wire {
			// both ends of a closed ring have no cap
			let on: FxHashSet<u32> = start.iter().map(|x| x.0).collect();
			let mut gone = caps;
			gone.extend(t.faces().filter(|&f| t.face_verts(f).iter().all(|v| on.contains(v))));
			t.drop_faces(&gone);
		}
		let faces: Vec<u32> = (first..t.len(Domain::Face) as u32).filter(|&f| t.f_ok(f)).collect();
		for v in end {
			if t.v_ok(v)
				&& let Some((i, _)) = near.nearest(t.co[v as usize], near.size() * 1e-4 + 1e-5)
			{
				let o = start[i as usize].0;
				if t.v_ok(o) {
					t.weld(v, o);
				}
			}
		}
		if !wire {
			super::attrs::recalc(t, &faces, false);
		}
	}
	Ok(Json::Null)
}
fn axis_step(c: &Ctx, axis: [f32; 3], center: Option<[f32; 3]>, angle: f32, by: Vec3) -> Mat4 {
	let o = center.map_or_else(|| c.world.transform_point3(c.cursor), v3);
	Mat4::from_translation(o + by) * Mat4::from_quat(Quat::from_axis_angle(v3(axis).normalize_or(Vec3::Z), angle)) * Mat4::from_translation(-o)
}

/// Mirror a part of the mesh to the other side of a coordinate plane. Vertices on it are shared.
fn copy_mirrored(t: &mut Topo, faces: &[u32], edges: &[u32], verts: &[u32], axis: usize, eps: f32) {
	let mut flip = Vec3::ONE;
	flip[axis] = -1.0;
	let mut map: FxHashMap<u32, u32> = Default::default();
	let groups = t.group_attrs();
	// a face comes with all of its corners, also with one that a cut left a hair beyond the plane
	let mut seen: FxHashSet<u32> = Default::default();
	let ends = edges.iter().flat_map(|&e| t.ev[e as usize]).chain(faces.iter().flat_map(|&f| t.face_verts(f).iter().copied()));
	let verts: Vec<u32> = verts.iter().copied().chain(ends).filter(|v| seen.insert(*v)).collect();
	for v in verts {
		let p = t.co[v as usize];
		if p[axis].abs() <= eps {
			let mut q = p;
			q[axis] = 0.0;
			t.set_co(v, q);
			map.insert(v, v);
			continue;
		}
		let n = t.dup_vert(v);
		t.co[n as usize] = p * flip;
		t.map_keys(n, |p| p * flip);
		for g in &groups {
			let o = mirror_name(g);
			if o != *g && t.attr_ref(&o, Domain::Vertex).is_some() {
				let w = t.float(&o, Domain::Vertex, v);
				t.set_float(g, Domain::Vertex, n, w);
			}
		}
		map.insert(v, n);
	}
	for &e in edges {
		let [a, b] = t.ev[e as usize].map(|v| map[&v]);
		let n = t.add_edge_like(a, b, e);
		t.esel[n as usize] = 1;
	}
	for &f in faces {
		let cs = t.behind(f);
		let vs: Vec<u32> = cs.iter().map(|&c| map[&t.cv[c as usize]]).collect();
		if vs.iter().zip(&cs).all(|(v, c)| *v == t.cv[*c as usize]) {
			continue;
		}
		if let Some(n) = t.add_face(&vs, f, |i| Src::Copy(cs[i])) {
			let r = t.corners(n);
			if t.attr_ref(attr::NORMAL, Domain::Corner).is_some()
				&& let AttrData::Vec3(b) = t.attr(attr::NORMAL, Domain::Corner, AttrData::Vec3(Default::default()))
			{
				b.make_mut()[r.start as usize..r.end as usize].iter_mut().for_each(|x| *x *= flip);
			}
			t.select_face(n);
		}
	}
}
/// The name of the same thing on the other side: Arm.L and Arm.R, left_foot and right_foot.
pub fn mirror_name(n: &str) -> String {
	let b = n.as_bytes();
	let sep = |c: u8| matches!(c, b'.' | b'_' | b'-' | b' ' | b':');
	let turn = |c: u8| match c {
		b'L' => 'R',
		b'R' => 'L',
		b'l' => 'r',
		_ => 'l',
	};
	// a number at the end does not count
	let end = n.rfind('.').filter(|&i| i + 1 < n.len() && b[i + 1..].iter().all(u8::is_ascii_digit)).unwrap_or(n.len());
	if end >= 2 && sep(b[end - 2]) && matches!(b[end - 1], b'L' | b'R' | b'l' | b'r') {
		return format!("{}{}{}", &n[..end - 1], turn(b[end - 1]), &n[end..]);
	}
	let start = n.find(':').map_or(0, |i| i + 1);
	if b.len() >= start + 2 && matches!(b[start], b'L' | b'R' | b'l' | b'r') && sep(b[start + 1]) {
		return format!("{}{}{}", &n[..start], turn(b[start]), &n[start + 1..]);
	}
	for (l, r) in [("left", "right"), ("Left", "Right"), ("LEFT", "RIGHT")] {
		for (x, y) in [(l, r), (r, l)] {
			if let Some(i) = n.find(x) {
				return format!("{}{y}{}", &n[..i], &n[i + x.len()..]);
			}
		}
	}
	n.into()
}

pub fn poke(t: &mut Topo, faces: &[u32], offset: f32, relative: bool, center: &str) -> Vec<u32> {
	let mut out = Vec::new();
	for &f in faces {
		let vs = t.face_verts(f).to_vec();
		let cs: Vec<u32> = t.corners(f).collect();
		let k = vs.len();
		let q: Vec<Vec3> = vs.iter().map(|&v| t.co[v as usize]).collect();
		let c = match center {
			"median" => q.iter().sum::<Vec3>() / k as f32,
			"bounds" => (q.iter().fold(Vec3::MAX, |a, b| a.min(*b)) + q.iter().fold(Vec3::MIN, |a, b| a.max(*b))) * 0.5,
			_ => {
				let l: Vec<f32> = (0..k).map(|i| q[i].distance(q[(i + 1) % k])).collect();
				(0..k).map(|i| (q[i] + q[(i + 1) % k]) * 0.5 * l[i]).sum::<Vec3>() / l.iter().sum::<f32>().max(1e-20)
			}
		};
		let w = t.face_weights(f, c);
		let size = if relative { q.iter().map(|p| p.distance(c)).sum::<f32>() / k as f32 } else { 1.0 };
		let p = c + t.face_normal(f) * (offset * size);
		let v = t.add_vert_from(p, &w.iter().map(|&(c, x)| (t.cv[c as usize], x)).collect::<Vec<_>>());
		let sel = t.fsel[f as usize];
		for i in 0..k {
			let (a, b) = (cs[i], cs[(i + 1) % k]);
			if let Some(g) = t.add_face(&[vs[i], vs[(i + 1) % k], v], f, |j| Src::Copy([a, b, a][j])) {
				let c = t.corners(g).start + 2;
				t.mix(Domain::Corner, c, &w);
				t.fsel[g as usize] = sel;
				out.push(g);
			}
		}
		t.kill_face(f);
	}
	out
}

pub fn register(r: &mut Registry) {
	r.add::<NoParams, _, _>("mesh.make_face", "New Edge/Face", "Make an edge or a face from the selected elements; several faces of a region become one.", |s, _| edit(s, |t, _| make(t))).keys(&["edit:F"]).menu("Mesh/Vertex").poll(in_edit_mode);
	r.add::<Fill, _, _>("mesh.fill", "Fill", "Fill the selected edge loops; loops inside others become holes.", |s, a| {
		edit(s, |t, _| {
			let es: Vec<u32> = t.sel_edges().into_iter().filter(|&e| t.sides(e) < 2).collect();
			let l: Vec<Vec<u32>> = t.chains(&es).into_iter().filter(|c| c.closed && c.verts.len() > 2).map(|c| c.verts).collect();
			if l.is_empty() {
				bail!("select closed loops of border edges");
			}
			let big = l.iter().max_by(|a, b| newell(a.iter().map(|&v| t.co[v as usize])).length().total_cmp(&newell(b.iter().map(|&v| t.co[v as usize])).length())).unwrap();
			let mut o = big.clone();
			let like = orient(t, &mut o);
			let n = newell(o.iter().map(|&v| t.co[v as usize]));
			let mut f = fill_loops(t, &l, n, like);
			if !a.ngon {
				f = super::clean::triangulate(t, &f, "beauty", "beauty");
				super::clean::beautify(t, &f);
			}
			t.clear_selection();
			f.iter().for_each(|&f| t.select_face(f));
			Ok(json!({ "new_faces": f.len() }))
		})
	})
	.keys(&["edit:Alt+F"])
	.menu("Mesh/Face")
	.poll(in_edit_mode);
	r.add::<Bridge, _, _>("mesh.bridge", "Bridge Edge Loops", "Connect selected edge loops, or the borders of selected faces, with new faces.", |s, a| edit(s, |t, _| bridge_all(t, &a))).menu("Mesh/Edge").wheel("cuts").poll(in_edit_mode);
	r.add::<GridFill, _, _>("mesh.grid_fill", "Grid Fill", "Fill a closed edge loop with a grid of quads.", |s, a| {
		edit(s, |t, _| {
			let es: Vec<u32> = t.sel_edges().into_iter().filter(|&e| t.sides(e) < 2).collect();
			let ch = t.chains(&es);
			let mut l: Vec<u32> = match &ch[..] {
				[c] if c.closed => c.verts.clone(),
				[c] => c.verts.clone(),
				[a, b] if !a.closed && !b.closed => link(t, vec![a.verts.clone(), b.verts.clone()]),
				_ => bail!("select one closed loop of border edges, or two opposite rows"),
			};
			l.dedup();
			let f = grid_fill(t, &l, &a)?;
			t.clear_selection();
			f.iter().for_each(|&f| t.select_face(f));
			Ok(json!({ "new_faces": f.len() }))
		})
	})
	.menu("Mesh/Face")
	.wheel("offset")
	.poll(in_edit_mode);
	r.add::<Spin, _, _>("mesh.spin", "Spin", "Extrude or copy the selection round an axis.", |s, a| {
		edit(s, |t, c| {
			let k = a.steps.max(1) as f32;
			let full = a.auto_merge && ((a.angle.abs() - 360.0).abs() < 1e-3) && v3(a.translate) == Vec3::ZERO;
			spin(t, c, a.steps, axis_step(c, a.axis, a.center, a.angle.to_radians() / k, v3(a.translate) / k), full, a.duplicate)
		})
	})
	.menu("Mesh/Extrude")
	.drag(Drag::Angle("angle"))
	.wheel("steps")
	.poll(in_edit_mode);
	r.add::<Screw, _, _>("mesh.screw", "Screw", "Extrude the selection round an axis and along it.", |s, a| {
		edit(s, |t, c| {
			let n = ((a.steps.max(1) as f32 * a.turns.abs()).round() as u32).max(1);
			let turn = std::f32::consts::TAU / a.steps.max(1) as f32 * a.turns.signum();
			let by = v3(a.axis).normalize_or(Vec3::Z) * (a.pitch / a.steps.max(1) as f32);
			spin(t, c, n, axis_step(c, a.axis, a.center, turn, by), false, false)
		})
	})
	.menu("Mesh/Extrude")
	.poll(in_edit_mode);
	r.add::<Hull, _, _>("mesh.convex_hull", "Convex Hull", "Wrap the selected vertices in the smallest convex shape.", |s, a| {
		edit(s, |t, _| {
			let vs = t.sel_verts();
			some(&vs, "vertex")?;
			let p: Vec<Vec3> = vs.iter().map(|&v| t.co[v as usize]).collect();
			let Some(h) = crate::hull::hull(&p) else { bail!("the selected vertices lie on one line") };
			let used: FxHashSet<u32> = h.iter().flatten().map(|&i| vs[i as usize]).collect();
			let old = t.sel_faces();
			let like = old.first().copied().unwrap_or(NIL);
			let edges = t.sel_edges();
			old.iter().for_each(|&f| t.kill_face(f));
			let new: Vec<u32> = h.iter().filter_map(|x| add_like(t, &x.map(|i| vs[i as usize]), like)).collect();
			if a.delete_unused {
				edges.iter().for_each(|&e| if t.e_ok(e) && t.sides(e) == 0 { t.kill_edge(e) });
				vs.iter().for_each(|&v| if !used.contains(&v) && t.corners_at(v).next().is_none() { t.kill_vert(v) });
			}
			let f = if a.join { super::clean::join_flat(t, &new, 0.01) } else { new };
			t.clear_selection();
			f.iter().for_each(|&f| t.select_face(f));
			Ok(json!({ "new_faces": f.len() }))
		})
	})
	.menu("Mesh")
	.poll(in_edit_mode);
	r.add::<Symmetrize, _, _>("mesh.symmetrize", "Symmetrize", "Replace one half of the selected part by the mirrored other half.", |s, a| {
		let near = a.threshold.max(0.0);
		edit(s, |t, _| {
			some(&t.sel_verts(), "vertex")?;
			let d = a.direction.trim();
			let axis = super::attrs::axis(d.trim_start_matches(['+', '-']))?;
			let mut n = Vec3::ZERO;
			n[axis] = if d.starts_with('-') { -1.0 } else { 1.0 };
			let f = t.sel_faces();
			let first = t.len(Domain::Face) as u32;
			knife::cut_away(t, &f, Vec3::ZERO, n, near, [false, true], false);
			let side = |t: &Topo, v: u32| t.co[v as usize].dot(n) >= -near;
			for v in t.sel_verts() {
				if !side(t, v) && t.corners_at(v).next().is_none() {
					t.kill_vert(v);
				}
			}
			let fs: Vec<u32> = f.into_iter().chain(first..t.len(Domain::Face) as u32).filter(|&f| t.f_ok(f)).collect();
			fs.iter().for_each(|&f| t.select_face(f));
			let vs: Vec<u32> = t.sel_verts().into_iter().filter(|&v| side(t, v)).collect();
			let on: FxHashSet<u32> = vs.iter().copied().collect();
			let es: Vec<u32> = t.sel_edges().into_iter().filter(|&e| t.ev[e as usize].iter().all(|v| on.contains(v))).collect();
			copy_mirrored(t, &fs, &es, &vs, axis, near);
			select::forget_order(t);
			Ok(Json::Null)
		})
	})
	.menu("Mesh")
	.poll(in_edit_mode);
	r.add::<Mirror, _, _>("mesh.mirror", "Mirror", "Turn the selection into its mirror image.", |s, a| {
		edit(s, |t, c| {
			let vs = t.sel_verts();
			some(&vs, "vertex")?;
			let ax = c.axes(if a.orientation.is_empty() { &c.tools.orientation } else { &a.orientation }, t)?;
			let mut k = Vec3::ONE;
			k[super::attrs::axis(&a.axis)?] = -1.0;
			let m = ax * Mat3::from_diagonal(k) * ax.inverse();
			let o = a.center.map_or_else(|| super::deform::pivot(t, c, &c.tools.pivot, &vs), |p| c.world.inverse().transform_point3(v3(p)));
			for &v in &vs {
				t.set_co(v, o + m * (t.co[v as usize] - o));
			}
			let f = t.sel_faces();
			f.iter().for_each(|&f| t.flip_face(f));
			t.drop_normals(f.to_vec());
			Ok(Json::Null)
		})
	})
	.keys(&["edit:Ctrl+M"])
	.menu("Mesh")
	.poll(in_edit_mode);
	r.add::<Poke, _, _>("mesh.poke", "Poke Faces", "Put a vertex into every selected face and connect it with the corners.", |s, a| {
		edit(s, |t, _| {
			let f = t.sel_faces();
			some(&f, "face")?;
			let new = poke(t, &f, a.offset, a.offset_relative, &a.center);
			new.iter().for_each(|&f| t.select_face(f));
			Ok(json!({ "new_faces": new.len() }))
		})
	})
	.menu("Mesh/Face")
	.drag(Drag::Length("offset"))
	.poll(in_edit_mode);
}

#[cfg(test)]
mod tests {
	use super::mirror_name;
	use crate::{prim, testing::*};
	use glam::Vec3;
	use serde_json::json;
	#[test]
	fn closing_things() {
		let mut s = session(&prim::circle(1.0, 12, false));
		run(&mut s, "mesh.make_face", json!({}));
		assert!(mesh(&s).faces() == 1);
		// a ring of two circles
		let two = crate::flat::join(&[(&prim::circle(1.0, 24, false), glam::Mat4::IDENTITY), (&prim::circle(0.5, 7, false), glam::Mat4::IDENTITY)]);
		let want = area(&mesh(&{ let mut s = session(&prim::circle(1.0, 24, false)); run(&mut s, "mesh.make_face", json!({})); s })) - area(&mesh(&{ let mut s = session(&prim::circle(0.5, 7, false)); run(&mut s, "mesh.make_face", json!({})); s }));
		for ngon in [false, true] {
			let mut s = session(&two);
			run(&mut s, "mesh.fill", json!({ "ngon": ngon }));
			let m = mesh(&s);
			assert!((area(&m) - want).abs() < 1e-5 && euler(&m) == 0, "{ngon} {} {want}", area(&m));
		}
		let mut s = session(&prim::circle(1.0, 16, false));
		run(&mut s, "mesh.grid_fill", json!({}));
		let m = mesh(&s);
		assert!(m.faces() == 16 && euler(&m) == 1 && m.verts() == 25);
		// a strip goes on along the border
		let mut s = session(&prim::plane(2.0));
		run(&mut s, "mesh.select", json!({ "verts": [0] }));
		run(&mut s, "mesh.make_face", json!({}));
		assert_eq!(mesh(&s).faces(), 2);
	}
	#[test]
	fn tubes_between_loops() {
		// two rings above each other, both turning directions and different counts
		for (n, m) in [(8, 8), (12, 7), (5, 20)] {
			for flip in [false, true] {
				let mut up = prim::circle(1.0, m, false);
				if flip {
					up.positions.make_mut().iter_mut().for_each(|p| p.y = -p.y);
				}
				let two = crate::flat::join(&[(&prim::circle(1.0, n, false), glam::Mat4::IDENTITY), (&up, glam::Mat4::from_translation(Vec3::Z * 2.0))]);
				for p in [json!({}), json!({ "cuts": 3, "interpolation": "path", "profile_factor": 0.3 }), json!({ "cuts": 2 })] {
					let mut s = session(&two);
					run(&mut s, "mesh.bridge", p.clone());
					let m = mesh(&s);
					assert_eq!(euler(&m), 0, "{p}");
					for f in 0..m.faces() {
						let c = m.face_verts(f).iter().map(|&v| m.positions[v as usize]).sum::<Vec3>();
						assert!(m.face_normal(f).dot(Vec3::new(c.x, c.y, 0.0)) > 0.0, "{p} {f}");
					}
				}
			}
		}
		// two free faces close the ends; two at the border of a sheet make way
		let two = crate::flat::join(&[(&prim::plane(1.0), glam::Mat4::IDENTITY), (&prim::plane(1.0), glam::Mat4::from_translation(Vec3::Z * 2.0))]);
		let mut s = session(&two);
		run(&mut s, "mesh.bridge", json!({}));
		assert_eq!((mesh(&s).verts(), mesh(&s).edges.len(), mesh(&s).faces()), (8, 12, 6));
		let mut s = session(&prim::grid(1.0, 4, 4));
		run(&mut s, "mesh.face_mode", json!({}));
		run(&mut s, "mesh.select", json!({ "faces": [0, 10] }));
		run(&mut s, "mesh.bridge", json!({}));
		assert_eq!((mesh(&s).verts(), mesh(&s).edges.len(), mesh(&s).faces()), (25, 44, 18));
		// a hole through a box
		let mut s = session(&prim::cube(2.0));
		run(&mut s, "mesh.inset", json!({ "thickness": 0.5, "individual": true }));
		let m = mesh(&s);
		let caps: Vec<usize> = (0..m.faces()).filter(|&f| m.face_normal(f).z.abs() > 0.9 && m.face_verts(f).iter().all(|&v| m.positions[v as usize].x.abs() < 0.6 && m.positions[v as usize].y.abs() < 0.6)).collect();
		assert_eq!(caps.len(), 2);
		run(&mut s, "mesh.face_mode", json!({}));
		run(&mut s, "mesh.select", json!({ "faces": caps }));
		run(&mut s, "mesh.bridge", json!({ "cuts": 1 }));
		let m = mesh(&s);
		assert!(closed(&m) && euler(&m) == 0 && (volume(&m) - 6.0).abs() < 1e-5, "{}", volume(&m));
	}
	#[test]
	fn a_handle_stands_out() {
		for (kind, out) in [("path", 0.2), ("surface", 0.0)] {
			let mut s = session(&prim::cube(2.0));
			run(&mut s, "mesh.subdivide", json!({ "cuts": 4 }));
			let m = mesh(&s);
			let mid = |f: usize| m.face_verts(f).iter().map(|&v| m.positions[v as usize]).sum::<Vec3>() / 4.0;
			let two: Vec<usize> = (0..m.faces()).filter(|&f| { let c = mid(f); c.x > 0.99 && c.y.abs() < 0.01 && (c.z.abs() - 0.8).abs() < 0.01 }).collect();
			assert_eq!(two.len(), 2);
			run(&mut s, "mesh.face_mode", json!({}));
			run(&mut s, "mesh.select", json!({ "faces": two }));
			run(&mut s, "mesh.bridge", json!({ "cuts": 5, "interpolation": kind }));
			let m = mesh(&s);
			let far = m.positions.iter().fold(0f32, |a, p| a.max(p.x));
			assert!(closed(&m) && euler(&m) == 0 && far >= 1.0 + out, "{kind} {far}");
			assert!(kind == "surface" || volume(&m) > 8.05, "{}", volume(&m));
		}
	}
	#[test]
	fn turning() {
		let line = r3d_core::Mesh::from_faces("L", vec![Vec3::new(1.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 1.0)], &[] as &[[u32; 3]]);
		let mut line = line;
		line.rebuild_edges(&[[0, 1]]);
		let mut s = session(&line);
		run(&mut s, "mesh.spin", json!({ "steps": 32, "angle": 360, "center": [0, 0, 0] }));
		let m = mesh(&s);
		assert!(m.faces() == 32 && m.verts() == 64 && euler(&m) == 0);
		let mut s = session(&line);
		run(&mut s, "mesh.screw", json!({ "turns": 2, "steps": 16, "pitch": 1.5, "center": [0, 0, 0] }));
		assert_eq!(mesh(&s).faces(), 32);
		// a face round an axis makes a ring
		let q = r3d_core::Mesh::from_faces("Q", vec![Vec3::new(2.0, 0.0, 0.0), Vec3::new(3.0, 0.0, 0.0), Vec3::new(3.0, 0.0, 1.0), Vec3::new(2.0, 0.0, 1.0)], &[[0, 1, 2, 3]]);
		let mut s = session(&q);
		run(&mut s, "mesh.spin", json!({ "steps": 64, "angle": 360, "center": [0, 0, 0] }));
		let m = mesh(&s);
		assert!(closed(&m) && euler(&m) == 0 && (volume(&m) - 5.0 * std::f64::consts::PI).abs() < 0.05, "{}", volume(&m));
	}
	#[test]
	fn both_sides_alike() {
		for d in ["-x", "+x", "+y", "-z"] {
			let mut s = session(&zoo()[9]);
			run(&mut s, "mesh.symmetrize", json!({ "direction": d }));
			let m = mesh(&s);
			assert!(closed(&m), "{d}");
			let axis = ["x", "y", "z"].iter().position(|a| d.ends_with(a)).unwrap();
			let l = crate::bvh::Points::new(&m.positions);
			for p in m.positions.iter() {
				let mut q = *p;
				q[axis] = -q[axis];
				assert!(l.nearest(q, 1e-4).is_some());
			}
		}
		let mut s = session(&zoo()[0]);
		let v = volume(&mesh(&s));
		run(&mut s, "mesh.mirror", json!({ "axis": "x" }));
		assert!((volume(&mesh(&s)) - v).abs() < 1e-4);
		for (a, b) in [("Arm.L", "Arm.R"), ("arm_l.001", "arm_r.001"), ("LeftHand", "RightHand"), ("group:R_foot", "group:L_foot"), ("Spine", "Spine")] {
			assert_eq!(mirror_name(a), b);
			assert_eq!(mirror_name(b), a);
		}
	}
	#[test]
	fn anything_can_be_filled() {
		for m in zoo() {
			for (seed, ratio) in [(1, 0.1), (2, 0.4), (3, 1.0)] {
				for mode in ["mesh.vertex_mode", "mesh.edge_mode", "mesh.face_mode"] {
					for (id, p) in [("mesh.make_face", json!({})), ("mesh.fill", json!({})), ("mesh.bridge", json!({ "cuts": 1, "interpolation": "surface" })), ("mesh.bridge", json!({ "merge": true })), ("mesh.grid_fill", json!({})), ("mesh.spin", json!({ "steps": 3 })), ("mesh.spin", json!({ "steps": 4, "duplicate": true })), ("mesh.convex_hull", json!({})), ("mesh.symmetrize", json!({})), ("mesh.mirror", json!({ "axis": "y" })), ("mesh.poke", json!({ "offset": 0.1 }))] {
						let mut s = session(&m);
						run(&mut s, mode, json!({}));
						run(&mut s, "mesh.select_random", json!({ "ratio": ratio, "seed": seed }));
						let before = mesh(&s);
						if try_run(&mut s, id, p) && id == "mesh.poke" {
							assert_eq!(euler(&before), euler(&mesh(&s)));
						}
					}
				}
			}
		}
	}
}
