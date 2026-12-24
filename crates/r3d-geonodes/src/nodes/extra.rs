//! Smaller nodes of all families.
use super::mesh_edit::{islands, weld};
use super::*;
use glam::{DMat3, DVec3, Mat3, Mat4, Quat, Vec2, Vec3};
use parking_lot::{Mutex, RwLock};
use r3d_core::{AttrData, Buf, DataKind, Domain, Mesh, attr};
use r3d_nodes::field::Col;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

fn string(name: &str) -> S {
	S::new(name, K::String, "")
}
/// One part of a geometry by name, and the geometry without it.
fn component(g: &Geo, what: &str) -> (Geo, Geo) {
	let (mut one, mut rest) = (Geo { name: g.name.clone(), ..Default::default() }, g.clone());
	match what {
		"mesh" => one.mesh = rest.mesh.take(),
		"points" => one.points = rest.points.take(),
		"instances" => one.inst = rest.inst.take(),
		"volume" => one.volume = rest.volume.take(),
		"curve" => one.curves = rest.curves.take(),
		_ => {}
	}
	(one, rest)
}
/// Rename attributes everywhere. `to` gives the new name.
fn rename(g: &Geo, over: bool, to: &dyn Fn(&str) -> Option<String>) -> (Geo, usize) {
	let mut count = 0;
	let mut out = g.deep(&mut |g| {
		let mut g = g.clone();
		for d in [Dom::Point, Dom::Edge, Dom::Face, Dom::Corner, Dom::Curve, Dom::Instance] {
			for at in g.places(d) {
				for name in at.names() {
					let Some(new) = to(&name).filter(|x| *x != name && !x.is_empty()) else { continue };
					if at.has(&new) && !over {
						continue;
					}
					if let Some(c) = at.stored(&name) {
						g = g.store(at.on, &new, c.col(r3d_nodes::field::Space::len(&at)));
						count += 1;
					}
				}
			}
		}
		g
	});
	if count > 0 {
		out = out.strip(&|k| to(k).is_some_and(|x| x != k && !x.is_empty()));
	}
	(out, count)
}

/// Directions in which the u of a map grows, per corner. Corners of a vertex that share a place in the map share it; the
/// exact ones also have to share the normal and the way round, and lie at a right angle to it.
fn uv_tangents(m: &Shape, uv: &[Vec2], fast: bool) -> Vec<Vec3> {
	let mut sum: FxHashMap<(u32, bool, [i32; 5]), Vec3> = FxHashMap::default();
	let n = m.corner_normals();
	let mirrored = |c: usize| (uv[m.next(c)] - uv[c]).perp_dot(uv[m.prev(c)] - uv[c]) < 0.0;
	let key = |c: usize| {
		let q = if fast { Vec3::ZERO } else { n[c] };
		(m.corner_verts[c], !fast && mirrored(c), [uv[c].x * 65536.0, uv[c].y * 65536.0, q.x * 4096.0, q.y * 4096.0, q.z * 4096.0].map(|x| x.round() as i32))
	};
	for f in 0..m.faces() {
		let r = m.face_range(f);
		for c in r.clone() {
			let (a, b) = (m.prev(c), m.next(c));
			let p = |c: usize| m.positions[m.corner_verts[c] as usize];
			let (e1, e2, d1, d2) = (p(b) - p(c), p(a) - p(c), uv[b] - uv[c], uv[a] - uv[c]);
			let det = d1.x * d2.y - d1.y * d2.x;
			if det.abs() < 1e-20 {
				continue;
			}
			let t = e1 * d2.y - e2 * d1.y;
			*sum.entry(key(c)).or_default() += if fast { t / det } else { (t * det.signum()).normalize_or_zero() * e1.angle_between(e2) };
		}
	}
	par(m.corners(), |c| {
		let t = sum.get(&key(c)).copied().unwrap_or_default();
		if fast {
			return t.normalize_or_zero();
		}
		(t - n[c] * n[c].dot(t)).normalize_or(n[c].any_orthonormal_vector())
	})
}

/// Singular values: M = U S V^T, largest first. Eigenvectors of M^T M by rotations (Jacobi).
pub fn svd(m: Mat3) -> (Mat3, Vec3, Mat3) {
	let a = m.as_dmat3();
	let mut s = a.transpose() * a;
	let mut v = DMat3::IDENTITY;
	for _ in 0..12 {
		for (p, q) in [(0, 1), (0, 2), (1, 2)] {
			let x = s.col(q)[p];
			if x.abs() < 1e-300 {
				continue;
			}
			let th = (s.col(q)[q] - s.col(p)[p]) / (2.0 * x);
			let t = th.signum() / (th.abs() + (th * th + 1.0).sqrt());
			let c = 1.0 / (t * t + 1.0).sqrt();
			let mut r = DMat3::IDENTITY;
			r.col_mut(p)[p] = c;
			r.col_mut(q)[q] = c;
			r.col_mut(q)[p] = t * c;
			r.col_mut(p)[q] = -t * c;
			s = r.transpose() * s * r;
			v *= r;
		}
	}
	let mut l: Vec<(f64, DVec3)> = (0..3).map(|i| (s.col(i)[i].max(0.0).sqrt(), v.col(i))).collect();
	l.sort_by(|a, b| b.0.total_cmp(&a.0));
	let mut u = [DVec3::ZERO; 3];
	for i in 0..3 {
		let mut x = if l[i].0 > 1e-12 * l[0].0.max(1e-300) { a * l[i].1 / l[i].0 } else { DVec3::ZERO };
		for y in &u[..i] {
			x -= *y * y.dot(x);
		}
		u[i] = if x.length() > 1e-9 {
			x.normalize()
		} else if i == 2 {
			u[0].cross(u[1])
		} else if i == 1 {
			u[0].any_orthonormal_vector()
		} else {
			DVec3::X
		};
	}
	(DMat3::from_cols(u[0], u[1], u[2]).as_mat3(), Vec3::new(l[0].0 as f32, l[1].0 as f32, l[2].0 as f32), DMat3::from_cols(l[0].1, l[1].1, l[2].1).as_mat3())
}

// ---- files
pub type Loader = fn(&str) -> Result<Geo>;
static LOADERS: RwLock<Vec<(&'static str, Loader)>> = RwLock::new(Vec::new());
/// Teach the import nodes a kind of file: "obj", "ply", "stl", "vdb".
pub fn register_loader(kind: &'static str, f: Loader) {
	LOADERS.write().push((kind, f));
}
/// What an import node of that kind makes of the file.
pub fn load(kind: &str, path: &str) -> Result<Geo> {
	let f = LOADERS.read().iter().find(|l| l.0 == kind).map(|l| l.1).ok_or_else(|| anyhow!("this program cannot read {kind} files here"))?;
	loaded(kind, path, f)
}
/// Files read once, as long as they stay the same: the last ones asked for, so that a long numbered sequence does not pile up.
fn loaded(kind: &str, path: &str, f: impl FnOnce(&str) -> Result<Geo>) -> Result<Geo> {
	const MOST: usize = 16;
	type Seen = Vec<((String, String), Option<std::time::SystemTime>, Geo)>;
	static KEPT: std::sync::LazyLock<Mutex<Seen>> = std::sync::LazyLock::new(Default::default);
	let when = std::fs::metadata(path).map_err(|e| anyhow!("{path}: {e}"))?.modified().ok();
	let k = (kind.to_string(), path.to_string());
	let mut kept = KEPT.lock();
	let old = kept.iter().position(|e| e.0 == k).map(|i| kept.remove(i)).filter(|e| e.1 == when);
	let g = match old {
		Some(e) => e.2,
		None => {
			drop(kept);
			let g = f(path)?;
			kept = KEPT.lock();
			g
		}
	};
	kept.push((k, when, g.clone()));
	let over = kept.len().saturating_sub(MOST);
	kept.drain(..over);
	Ok(g)
}
/// A table of numbers: the first line has the names, every other line becomes a point.
pub fn table(text: &str, by: char) -> Points {
	let row = |l: &str| -> Vec<String> {
		let (mut out, mut cur, mut quoted) = (Vec::new(), String::new(), false);
		for c in l.chars() {
			match c {
				'"' => quoted = !quoted,
				c if c == by && !quoted => out.push(std::mem::take(&mut cur)),
				c => cur.push(c),
			}
		}
		out.push(cur);
		out.into_iter().map(|s| s.trim().to_string()).collect()
	};
	let mut lines = text.lines().filter(|l| !l.trim().is_empty());
	let head = lines.next().map(row).unwrap_or_default();
	let rows: Vec<Vec<String>> = lines.map(row).collect();
	let mut p = Points::new(vec![Vec3::ZERO; rows.len()]);
	for (i, name) in head.iter().enumerate().filter(|h| !h.1.is_empty()) {
		let cells: Vec<&str> = rows.iter().map(|r| r.get(i).map_or("", |s| s.as_str())).collect();
		let whole = cells.iter().all(|c| c.is_empty() || c.parse::<i32>().is_ok());
		let c = if whole { Col::Int(cells.iter().map(|c| c.parse().unwrap_or(0)).collect::<Vec<_>>().into()) } else { Col::Float(cells.iter().map(|c| c.parse().unwrap_or(0.0)).collect::<Vec<_>>().into()) };
		p.attrs.insert(name.clone(), c);
	}
	p
}

// ---- sound
/// Magnitudes of a real signal whose length is a power of two (Cooley and Tukey 1965).
pub fn spectrum(x: &[f32]) -> Vec<f32> {
	let n = x.len();
	let bits = n.trailing_zeros();
	let mut re: Vec<f64> = (0..n).map(|i| x[(i as u32).reverse_bits() as usize >> (32 - bits)] as f64).collect();
	let mut im = vec![0.0f64; n];
	let mut len = 2;
	while len <= n {
		let w = -std::f64::consts::TAU / len as f64;
		for s in (0..n).step_by(len) {
			for k in 0..len / 2 {
				let (si, c) = (w * k as f64).sin_cos();
				let (a, b) = (s + k, s + k + len / 2);
				let (r, i) = (re[b] * c - im[b] * si, re[b] * si + im[b] * c);
				(re[b], im[b]) = (re[a] - r, im[a] - i);
				re[a] += r;
				im[a] += i;
			}
		}
		len *= 2;
	}
	(0..=n / 2).map(|i| (re[i] * re[i] + im[i] * im[i]).sqrt() as f32).collect()
}

/// Hair between guides: every new curve is the mean of its nearest guides, moved to its own root.
fn between(guides: &crate::spline::Curves, up: &[Vec3], ids: &[i32], to: &At, up2: &[Vec3], ids2: &[i32], most: usize) -> (crate::spline::Curves, Vec<i32>, Vec<f32>) {
	let roots: Vec<Vec3> = (0..guides.curves()).map(|c| guides.positions[guides.range(c).start]).collect();
	let place = to.positions();
	let near: Vec<Vec<(u32, f32)>> = (0..place.len())
		.into_par_iter()
		.map(|i| {
			let mut l: Vec<(f32, u32)> = roots.iter().enumerate().filter(|(g, _)| ids[*g] == ids2[i]).map(|(g, r)| (r.distance(place[i]), g as u32)).collect();
			let k = most.clamp(1, 64).min(l.len());
			if k == 0 {
				return Vec::new();
			}
			// weights fall to nothing at the first guide that is left out, so that nothing jumps when it takes a place
			let mut far = f32::INFINITY;
			if k < l.len() {
				l.select_nth_unstable_by(k, |a, b| a.0.total_cmp(&b.0));
				far = l[k].0;
				l.truncate(k);
			}
			l.sort_by(|a, b| a.0.total_cmp(&b.0));
			if l[0].0 < 1e-6 || k == 1 {
				return vec![(l[0].1, 1.0)];
			}
			let mut w: Vec<f32> = l.iter().map(|x| 1.0 / x.0 - 1.0 / far).collect();
			if w.iter().all(|w| *w <= 0.0) {
				w.fill(1.0);
			}
			let sum: f32 = w.iter().sum();
			l.iter().zip(&w).map(|(x, w)| (x.1, w / sum)).collect()
		})
		.collect();
	// guides are followed by their length
	let along: Vec<Vec<f32>> = (0..guides.curves())
		.map(|c| {
			let p = &guides.positions[guides.range(c)];
			let mut l = 0.0;
			(0..p.len()).map(|i| { if i > 0 { l += p[i].distance(p[i - 1]) }; l }).collect()
		})
		.collect();
	let mut start = vec![0u32];
	let mut pos = Vec::new();
	let mut from: Vec<Vec<(u32, f32)>> = Vec::new();
	for (i, l) in near.iter().enumerate() {
		let n = l.iter().map(|g| guides.range(g.0 as usize).len() as f32 * g.1).sum::<f32>().round().max(1.0) as usize;
		for k in 0..n {
			let t = if n > 1 { k as f32 / (n - 1) as f32 } else { 0.0 };
			let mut p = Vec3::ZERO;
			let mut mix = Vec::with_capacity(l.len() * 2);
			for (g, w) in l {
				let r = guides.range(*g as usize);
				let way = &along[*g as usize];
				let x = t * way[way.len() - 1];
				let a = way.partition_point(|w| *w <= x).clamp(1, r.len().max(2) - 1) - 1;
				let long = way.get(a + 1).map_or(0.0, |w| w - way[a]);
				let f = if long > 0.0 { ((x - way[a]) / long).min(1.0) } else { 0.0 };
				let (a, b) = (r.start + a, (r.start + a + 1).min(r.end - 1));
				let q = guides.positions[a].lerp(guides.positions[b], f) - guides.positions[r.start];
				let turn = if up[*g as usize] == Vec3::ZERO || up2[i] == Vec3::ZERO { Quat::IDENTITY } else { Quat::from_rotation_arc(up[*g as usize].normalize_or(Vec3::Z), up2[i].normalize_or(Vec3::Z)) };
				p += turn * q * *w;
				mix.push((a as u32, w * (1.0 - f)));
				mix.push((b as u32, w * f));
			}
			pos.push(place[i] + p);
			from.push(mix);
		}
		start.push(pos.len() as u32);
	}
	let mut c = crate::spline::Curves::new(pos, start);
	let mixer = |rows: &[Vec<(u32, f32)>]| Mixer { start: offsets(rows.iter().map(|r| r.len() as u32)), from: rows.iter().flatten().copied().collect() };
	let m = mixer(&from);
	c.point = guides.point.iter().filter(|a| !a.0.starts_with("handle_") && a.0 != "nurbs_weight").map(|(k, v)| (k.clone(), m.col(v))).collect();
	let m = mixer(&near);
	// smooth curves through the points: what the guides are made of does not fit any more
	let kept = |k: &str| !k.starts_with("nurbs_") && !["curve_type", "normal_mode"].contains(&k);
	// what one of the guides is, the new curve is too
	let any = |b: &[bool]| Col::Bool(near.iter().map(|l| l.iter().any(|g| b[g.0 as usize])).collect());
	c.curve = guides.curve.iter().filter(|a| kept(a.0)).map(|(k, v)| (k.clone(), if let Col::Bool(b) = v { any(b) } else { m.col(v) })).collect();
	c.curve.insert("curve_type".into(), Col::Int(vec![crate::spline::CATMULL; near.len()].into()));
	// what the points know, their curves know too
	for name in to.names() {
		if let Some(v) = to.stored(&name) {
			c.curve.insert(name, v.col(place.len()));
		}
	}
	c.materials = guides.materials.clone();
	(c, near.iter().map(|l| l.first().map_or(0, |x| x.0 as i32)).collect(), near.iter().map(|l| l.first().map_or(0.0, |x| x.1)).collect())
}

/// Lay the faces of a mesh flat: corners in 0..1.
fn unwrapped(m: &Shape, on: Vec<bool>, seam: &[bool], method: &str, steps: u32, margin: f32) -> Result<Vec<Vec2>> {
	use r3d_geom::uv::{self, Packing, Target, Unwrap, Work, chart::Sides, flatten::Method, pack};
	let mut mesh: Mesh = m.mesh.clone();
	mesh.set_attr(attr::SEAM, Domain::Edge, AttrData::Bool(seam.iter().map(|s| *s as u8).collect::<Vec<_>>().into()));
	let sides = Sides::new(&mesh, &|f| on[f]);
	let cf = r3d_geom::flat::corner_faces(&mesh);
	let n = mesh.corners();
	let mut w = Work { object: Id::NONE, cf, sides, name: attr::UV.into(), uv: vec![Vec2::ZERO; n], sel: vec![true; n], picked: false, pin: vec![false; n], changed: false, synced: false, on, m: mesh };
	let method = match method {
		"conformal" => Method::Conformal,
		"minimum_stretch" => Method::MinimumStretch,
		_ => Method::AngleBased,
	};
	let u = uv::unwrap(&mut w, &Unwrap { method, steps, cut: true, pinned: false })?;
	let list: Vec<(usize, usize)> = (0..u.split.faces.len()).map(|k| (0, k)).collect();
	let p = Packing { o: pack::Options { margin, ..Default::default() }, target: Target::default(), tile: [0, 0], merge: false, aspect: 1.0 };
	uv::pack_islands(&mut [&mut w], std::slice::from_ref(&u.split), &list, &p);
	Ok(w.uv)
}
/// Arrange the islands of a map in a square.
fn packed(m: &Shape, on: Vec<bool>, uv: Vec<Vec2>, margin: f32, turn: bool) -> Vec<Vec2> {
	use r3d_geom::uv::{self, Packing, Target, Work, chart::Sides, pack};
	let mesh: Mesh = m.mesh.clone();
	let sides = Sides::new(&mesh, &|f| on[f]);
	let cf = r3d_geom::flat::corner_faces(&mesh);
	let n = mesh.corners();
	let mut w = Work { object: Id::NONE, cf, sides, name: attr::UV.into(), uv, sel: vec![true; n], picked: false, pin: vec![false; n], changed: false, synced: false, on, m: mesh };
	let s = w.islands();
	let list: Vec<(usize, usize)> = (0..s.faces.len()).map(|k| (0, k)).collect();
	let o = pack::Options { margin, ..Default::default() };
	let o = if turn { o } else { pack::Options { turn: pack::Turn::None, ..o } };
	uv::pack_islands(&mut [&mut w], &[s], &list, &Packing { o, target: Target::default(), tile: [0, 0], merge: false, aspect: 1.0 });
	w.uv
}
fn two(v: &r3d_nodes::field::Vals<Vec3>, n: usize) -> Vec<Vec2> {
	(0..n).map(|i| v.at(i).truncate()).collect()
}
fn flat(v: Vec<Vec2>) -> Arr {
	v.into_iter().map(|p| p.extend(0.0)).collect::<Vec<Vec3>>().into()
}
/// Bring values made for corners to where they were asked.
fn at_corners(at: &At, v: Arr) -> Arr {
	match (v, at.on) {
		(Arr::Many(c), On::Mesh(d)) if d != Domain::Corner => Arr::Many(adapt(at.geo.mesh.as_ref().unwrap(), &c, Domain::Corner, d)),
		(v, _) => v,
	}
}

pub(super) fn init() {
	reg(
		node("get_geometry_component", "Get Geometry Component", "geometry").props([PropDef::choice("type", &["mesh", "points", "instances", "volume", "curve"])]).inputs([geo_in("Geometry"), S::bool("Remove", true).desc("Take it out of the geometry that goes on")]).outputs([geo_in("Geometry"), geo_in("Component"), S::plain("Exists", K::Bool)]),
		|r, n| {
			let g = geo(r, n, "Geometry")?;
			let (one, rest) = component(&g, &r.ps(n, "type"));
			let there = !one.is_empty();
			let g = if r.one::<bool>(n, "Remove")? { rest } else { g };
			put(r, n, "Geometry", g);
			put(r, n, "Component", one);
			r.out(n, "Exists", there);
			Ok(())
		},
	);
	reg(
		node("rename_attribute", "Rename Attribute", "attribute").props([PropDef::choice("mode", &["single", "prefix"]).desc("prefix: all names that begin with it")]).inputs([geo_in("Geometry"), string("Old"), string("New"), S::bool("Overwrite", false).desc("Also when the new name is taken")]).outputs([geo_in("Geometry")]),
		|r, n| {
			let g = geo(r, n, "Geometry")?;
			let (a, b, over) = (r.text(n, "Old")?, r.text(n, "New")?, r.one::<bool>(n, "Overwrite")?);
			let prefix = r.ps(n, "mode") == "prefix";
			let (o, k) = rename(&g, over, &|s| if s.starts_with('@') { None } else if prefix { s.strip_prefix(&*a).filter(|_| !a.is_empty()).map(|x| format!("{b}{x}")) } else { (s == &*a).then(|| b.to_string()) });
			if k == 0 && !g.is_empty() {
				r.warn(n, format!("there is no attribute '{a}' that could be renamed"));
			}
			put(r, n, "Geometry", o);
			Ok(())
		},
	);
	reg(
		node("transfer_attributes", "Transfer Attributes", "attribute")
			.desc("Copy attributes from elements of one geometry to those of another with the same ID")
			.props([PropDef::choice("mode", &["wildcard", "exact"])])
			.inputs([geo_in("Target")])
			.inputs(["Point", "Edge", "Face", "Corner", "Curve", "Instance"].map(|d| implied(&format!("Target {d} ID"), K::Int)))
			.inputs([geo_in("Source")])
			.inputs(["Point", "Edge", "Face", "Corner", "Curve", "Instance"].map(|d| implied(&format!("Source {d} ID"), K::Int)))
			.inputs([string("Attribute Names").desc("With commas between them; * stands for anything"), S::bool("Exclude Names", false).desc("All but these")])
			.outputs([geo_in("Target"), S::plain("Transferred Names", K::String)]),
		|r, n| {
			let (mut to, from) = (geo(r, n, "Target")?, geo(r, n, "Source")?);
			let (list, not, exact) = (r.text(n, "Attribute Names")?, r.one::<bool>(n, "Exclude Names")?, r.ps(n, "mode") == "exact");
			let list: Vec<String> = list.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
			let ok = |name: &str| !name.starts_with('@') && list.iter().any(|p| if exact { p == name } else { super::text::wild(p, name) }) != not;
			let mut done: Vec<Val> = Vec::new();
			let mut names = FxHashSet::default();
			for (d, w) in [(Dom::Point, "Point"), (Dom::Edge, "Edge"), (Dom::Face, "Face"), (Dom::Corner, "Corner"), (Dom::Curve, "Curve"), (Dom::Instance, "Instance")] {
				let ids = [r.field_or(n, &format!("Target {w} ID"), id_or_index, Kind::Int)?, r.field_or(n, &format!("Source {w} ID"), id_or_index, Kind::Int)?];
				for b in from.places(d) {
					let Some(a) = to.places(d).into_iter().find(|a| a.on == b.on) else { continue };
					let of: FxHashMap<i32, u32> = vals::<i32>(&b, &ids[1]).iter().enumerate().rev().map(|(i, k)| (*k, i as u32)).collect();
					let map: Vec<u32> = vals::<i32>(&a, &ids[0]).iter().map(|k| of.get(k).copied().unwrap_or(u32::MAX)).collect();
					for name in b.names().into_iter().filter(|x| ok(x)) {
						let Some(v) = b.stored(&name) else { continue };
						let v = v.col(r3d_nodes::field::Space::len(&b)).gather(&map);
						// those without a partner keep what they have
						let v = match a.has(&name).then(|| a.stored(&name)).flatten().filter(|o| o.kind() == v.kind()) {
							Some(old) => {
								let some: Vec<bool> = map.iter().map(|m| *m != u32::MAX).collect();
								evaluate(&a, &[&Field::select(&Field::column(Col::Bool(some.into())), &Field::arr(old), &Field::column(v))]).pop().unwrap().col(map.len())
							}
							None => v,
						};
						to = to.store(a.on, &name, v);
						if names.insert(name.clone()) {
							done.push(name.into());
						}
					}
				}
			}
			put(r, n, "Target", to);
			r.out(n, "Transferred Names", Val::Ext(Arc::new(Things(done))));
			Ok(())
		},
	);
	reg(node("uv_tangent", "UV Tangent", "mesh").desc("Direction in which the first coordinate of a map grows").props([PropDef::choice("method", &["exact", "fast"])]).inputs([implied("UV", K::Vector)]).outputs([S::plain("Tangent", K::Vector)]), |r, n| {
		let uv = r.field_or(n, "UV", || Field::named(Kind::Vec, "uv"), Kind::Vec)?;
		let fast = r.ps(n, "method") == "fast";
		r.out(
			n,
			"Tangent",
			asks(Kind::Vec, "", move |at| {
				let m = at.geo.mesh.as_ref()?;
				let c = At { geo: at.geo.clone(), on: On::Mesh(Domain::Corner) };
				at.mesh()?;
				Some(at_corners(at, uv_tangents(m, &two(&eval::<Vec3>(&c, &uv), m.corners()), fast).into()))
			}),
		);
		Ok(())
	});
	reg(node("matrix_svd", "Matrix SVD", "matrix").desc("Two turns and a size that make up a matrix: U S V-transposed").inputs([S::plain("Matrix", K::Matrix)]).outputs([S::plain("U", K::Matrix), S::plain("S", K::Vector), S::plain("V", K::Matrix)]), |r, n| {
		let m = r.field(n, "Matrix", Kind::Mat)?;
		r.out(n, "U", m.map(|m: Mat4| Mat4::from_mat3(svd(Mat3::from_mat4(m)).0)));
		r.out(n, "S", m.map(|m: Mat4| svd(Mat3::from_mat4(m)).1));
		r.out(n, "V", m.map(|m: Mat4| Mat4::from_mat3(svd(Mat3::from_mat4(m)).2)));
		Ok(())
	});
	// ---- texts
	reg(node("trim_string", "Trim String", "text").inputs([string("String"), string("Characters").desc("More characters to take away"), S::bool("Whitespace", true), S::bool("Start", true), S::bool("End", true)]).outputs([S::plain("String", K::String)]), |r, n| {
		let (s, c, w) = (r.text(n, "String")?, r.text(n, "Characters")?, r.one::<bool>(n, "Whitespace")?);
		let gone = |x: char| c.contains(x) || w && x.is_whitespace();
		let mut s = &*s;
		if r.one::<bool>(n, "Start")? {
			s = s.trim_start_matches(gone);
		}
		if r.one::<bool>(n, "End")? {
			s = s.trim_end_matches(gone);
		}
		r.out(n, "String", s);
		Ok(())
	});
	reg(node("reverse_string", "Reverse String", "text").inputs([string("String")]).outputs([S::plain("String", K::String)]), |r, n| {
		let s: String = r.text(n, "String")?.chars().rev().collect();
		r.out(n, "String", s);
		Ok(())
	});
	reg(node("set_string_case", "Set String Case", "text").props([PropDef::choice("case", &["uppercase", "lowercase"])]).inputs([string("String")]).outputs([S::plain("String", K::String)]), |r, n| {
		let s = r.text(n, "String")?;
		let s = if r.ps(n, "case") == "lowercase" { s.to_lowercase() } else { s.to_uppercase() };
		r.out(n, "String", s);
		Ok(())
	});
	// ---- values
	reg(node("rotate_euler", "Rotate Euler", "rotation").desc("Turn angles further, in the space of the object or in their own").props([PropDef::choice("mode", &["euler", "axis_angle"]), PropDef::choice("space", &["object", "local"])]).inputs([vector("Rotation"), vector("Rotate By").show_if("mode=euler"), S::vector("Axis", [0.0, 0.0, 1.0]).show_if("mode=axis_angle"), float("Angle").show_if("mode=axis_angle")]).outputs([vector("Rotation")]), |r, n| {
		let a = r.field(n, "Rotation", Kind::Vec)?;
		let by = if r.ps(n, "mode") == "euler" { r.field(n, "Rotate By", Kind::Vec)?.map(r3d_nodes::field::euler) } else { r.field(n, "Axis", Kind::Vec)?.zip(&r.field(n, "Angle", Kind::Float)?, |a: Vec3, t: f32| Quat::from_axis_angle(a.normalize_or(Vec3::Z), t)) };
		let local = r.ps(n, "space") == "local";
		r.out(n, "Rotation", a.map(r3d_nodes::field::euler).zip(&by, move |a: Quat, b: Quat| r3d_nodes::field::to_euler(if local { a * b } else { b * a })));
		Ok(())
	});
	reg(node("input_menu", "Menu", "input").desc("One word of a choice").props([PropDef::new("value", "")]).outputs([S::plain("Menu", K::Menu)]), |r, n| {
		let s = r.ps(n, "value");
		r.out(n, "Menu", s);
		Ok(())
	});
	reg(node("input_font", "Font", "input").props([PropDef::reference("font", DataKind::Font)]).outputs([S::plain("Font", K::Font)]), |r, n| {
		if let Some(f) = r.param(n, "font").as_ref() {
			r.out(n, "Font", Val::Ref(f));
		}
		Ok(())
	});
	reg(node("enable_output", "Enable Output", "utility").desc("Hands on the value, or nothing").props([all_types()]).inputs([S::bool("Enable", false), any("Value")]).outputs([any("Value")]), |r, n| {
		let k = r.def(&n.kind).map(|d| data_type(&d, n)).unwrap_or_default();
		let v = if r.one::<bool>(n, "Enable")? { super::utility::into_kind(r.input(n, "Value")?, k) } else { r3d_nodes::field::val_from(&graph::start_value(k), k) };
		r.out(n, "Value", v);
		Ok(())
	});
	reg(node("implicit_conversion", "Implicit Conversion", "utility").desc("The value as another kind").props([with_shader(all_types())]).inputs([any("Value")]).outputs([any("Value")]), |r, n| {
		let k = r.def(&n.kind).map(|d| data_type(&d, n)).unwrap_or_default();
		let v = super::utility::into_kind(r.input(n, "Value")?, k);
		r.out(n, "Value", v);
		Ok(())
	});
	// ---- handles in the viewport: they have no effect on the result
	for (id, label, props, inputs) in [
		("gizmo_linear", "Linear Gizmo", vec![PropDef::choice("color", &["primary", "secondary", "x", "y", "z"]), PropDef::choice("draw_style", &["arrow", "cross", "box"])], vec![float("Value").many(), vector("Position"), S::vector("Direction", [0.0, 0.0, 1.0])]),
		("gizmo_dial", "Dial Gizmo", vec![PropDef::choice("color", &["primary", "secondary", "x", "y", "z"])], vec![float("Value").many(), vector("Position"), S::vector("Up", [0.0, 0.0, 1.0]), S::bool("Screen Space", true), S::float("Radius", 1.0)]),
		(
			"gizmo_transform",
			"Transform Gizmo",
			["translation", "rotation", "scale"].iter().flat_map(|a| ["x", "y", "z"].map(|b| PropDef::new(&format!("use_{a}_{b}"), true))).collect(),
			vec![S::plain("Value", K::Matrix).many(), vector("Position"), turn("Rotation")],
		),
	] {
		reg(node(id, label, "gizmo").desc("Kept for files that have it; it changes no result and shows no handle yet").props(props).inputs(inputs).outputs([geo_in("Transform")]), |r, n| {
			put(r, n, "Transform", Geo::default());
			Ok(())
		});
	}
	reg(node("viewport_transform", "Viewport Transform", "tool").outputs([S::plain("Projection", K::Matrix), S::plain("View", K::Matrix), S::plain("Is Orthographic", K::Bool)]), |r, n| {
		r.warn(n, "there is no viewport here; the values are those of an empty view");
		r.out(n, "Projection", Mat4::IDENTITY);
		r.out(n, "View", Mat4::IDENTITY);
		r.out(n, "Is Orthographic", false);
		Ok(())
	});
	reg(node("mouse_position", "Mouse Position", "tool").outputs([S::plain("Mouse X", K::Int), S::plain("Mouse Y", K::Int), S::plain("Region Width", K::Int), S::plain("Region Height", K::Int)]), |r, n| {
		r.warn(n, "there is no window here; the mouse is at 0");
		Ok(())
	});
	reg(node("active_element", "Active Element", "tool").desc("The element that was selected last, for groups that run as tools").props([PropDef::choice("domain", &["point", "edge", "face"])]).outputs([S::plain("Index", K::Int), S::plain("Exists", K::Bool)]), |r, n| {
		let d = match r.ps(n, "domain").as_str() {
			"edge" => 1,
			"face" => 2,
			_ => 0,
		};
		let of = move |at: &At| -> Option<i32> {
			let m = at.geo.mesh.as_ref()?;
			let name = [attr::SEL_VERT, attr::SEL_EDGE, attr::SEL_FACE][d];
			// the only selected one
			let mut l = m.bools(name)?.iter().enumerate().filter(|x| *x.1 != 0).map(|x| x.0 as i32);
			let one = l.next()?;
			l.next().is_none().then_some(one)
		};
		r.out(n, "Index", asks(Kind::Int, format!("active {d}"), move |at| Some(of(at).unwrap_or(0).into())));
		r.out(n, "Exists", asks(Kind::Bool, format!("has active {d}"), move |at| Some(of(at).is_some().into())));
		Ok(())
	});
	reg(node("face_set", "Face Set", "tool").desc("Number of the set a face was put into while sculpting").outputs([S::plain("Face Set", K::Int), S::plain("Exists", K::Bool)]), |r, n| {
		r.out(n, "Face Set", attribute(Kind::Int, FACE_SET));
		r.out(n, "Exists", asks(Kind::Bool, "has face sets", |a| Some(a.has(FACE_SET).into())));
		Ok(())
	});
	reg(node("set_face_set", "Set Face Set", "tool").inputs([geo_in("Mesh"), selection(), S::int("Face Set", 0)]).outputs([geo_in("Mesh")]), |r, n| {
		let f = Field::select(&sel(r, n)?, &attribute(Kind::Int, FACE_SET), &r.field(n, "Face Set", Kind::Int)?);
		let o = each_mesh(r, n, "Mesh", |_, g, m| {
			let at = g.at(On::Mesh(Domain::Face));
			let c = evaluate(&at, &[&f]).pop().unwrap().col(m.faces());
			Ok(g.store(at.on, FACE_SET, c))
		})?;
		put(r, n, "Mesh", o);
		Ok(())
	});
	// ---- groups of elements
	reg(node("cluster_by_connected", "Cluster by Connected", "mesh").desc("Vertices that hang together by edges shorter than a distance get the same number").inputs([selection(), implied("Position", K::Vector), S::float("Distance", 0.001).min(0.0)]).outputs([S::plain("Cluster ID", K::Int)]), |r, n| {
		let (s, p, d) = (sel(r, n)?, r.field_or(n, "Position", Field::position, Kind::Vec)?, r.one::<f32>(n, "Distance")?);
		r.out(
			n,
			"Cluster ID",
			over(Kind::Int, Dom::Point, vec![s, p], move |at, v| {
				let n = r3d_nodes::field::Space::len(at);
				let Some(m) = at.geo.mesh.as_ref().filter(|_| at.mesh().is_some()) else { return (0..n as i32).collect::<Vec<_>>().into() };
				let (s, p) = (v[0].typed::<bool>(), v[1].typed::<Vec3>());
				let (id, k) = islands(n, m.edges.iter().filter(|e| e.iter().all(|x| s.at(*x as usize)) && p.at(e[0] as usize).distance(p.at(e[1] as usize)) <= d).copied());
				let mut first = vec![i32::MAX; k as usize];
				id.iter().enumerate().for_each(|(i, x)| first[*x as usize] = first[*x as usize].min(i as i32));
				id.iter().map(|x| first[*x as usize]).collect::<Vec<_>>().into()
			}),
		);
		Ok(())
	});
	reg(node("cluster_by_distance", "Cluster by Distance", "utility").desc("Elements whose places are close to each other get the same number").inputs([selection(), S::int("Group ID", 0), implied("Position", K::Vector), S::float("Distance", 0.001).min(0.0)]).outputs([S::plain("Cluster ID", K::Int)]), |r, n| {
		let f = [sel(r, n)?, r.field(n, "Group ID", Kind::Int)?, r.field_or(n, "Position", Field::position, Kind::Vec)?];
		let d = r.one::<f32>(n, "Distance")?;
		r.out(
			n,
			"Cluster ID",
			asks(Kind::Int, "", move |at| {
				let n = r3d_nodes::field::Space::len(at);
				let v = evaluate(at, &[&f[0], &f[1], &f[2]]);
				let (s, g, p) = (v[0].typed::<bool>(), v[1].typed::<i32>(), v[2].typed::<Vec3>().buf(n));
				let mut root: Vec<i32> = (0..n as i32).collect();
				let mut groups: FxHashMap<i32, Vec<u32>> = FxHashMap::default();
				(0..n).filter(|i| s.at(*i)).for_each(|i| groups.entry(g.at(i)).or_default().push(i as u32));
				for l in groups.values() {
					let q: Buf<Vec3> = l.iter().map(|i| p[*i as usize]).collect::<Vec<_>>().into();
					let r = super::mesh_edit::clusters(&q, &crate::bvh::Bvh::points(&q), d, &|_| true);
					r.iter().enumerate().for_each(|(i, x)| root[l[i] as usize] = l[*x as usize] as i32);
				}
				Some(root.into())
			}),
		);
		Ok(())
	});
	reg(node("index_of_nearest", "Index of Nearest", "geometry").desc("The nearest other element of the same group").inputs([implied("Position", K::Vector), S::int("Group ID", 0)]).outputs([S::plain("Index", K::Int), S::plain("Has Neighbor", K::Bool)]), |r, n| {
		let f = [r.field_or(n, "Position", Field::position, Kind::Vec)?, r.field(n, "Group ID", Kind::Int)?];
		let near = asks(Kind::Int, "", move |at| {
			let n = r3d_nodes::field::Space::len(at);
			let v = evaluate(at, &[&f[0], &f[1]]);
			let (p, g) = (v[0].typed::<Vec3>().buf(n), v[1].typed::<i32>());
			let b = crate::bvh::Bvh::points(&p);
			Some(par(n, |i| b.nearest(p[i], f32::MAX, |k| k as usize != i && g.at(k as usize) == g.at(i)).map_or(-1, |x| x.prim as i32)).into())
		});
		r.out(n, "Index", near.clone());
		r.out(n, "Has Neighbor", near.map(|i: i32| i >= 0));
		Ok(())
	});
	reg(node("instance_bounds", "Instance Bounds", "instance").desc("Box around what each instance shows, in its own space").inputs([S::bool("Use Radius", true)]).outputs([S::plain("Min", K::Vector), S::plain("Max", K::Vector)]), |r, n| {
		r.one::<bool>(n, "Use Radius")?;
		// other objects are looked up now: those that this tree speaks of
		let mut list: Vec<Id<Object>> = Vec::new();
		for v in r.tree().nodes.iter().flat_map(|n| n.inputs.values().chain(n.params.values())).filter_map(|v| v.as_ref()) {
			if let Some(o) = v.id::<Object>() {
				list.push(o);
			} else if let Some(c) = v.id::<r3d_core::Collection>() {
				list.extend(r.doc.collection_tree(c).into_iter().filter_map(|c| r.doc.collections.get(c)).flat_map(|c| c.objects.iter().copied()));
			}
		}
		let mut known: FxHashMap<Id<Object>, (Vec3, Vec3)> = FxHashMap::default();
		for o in list.into_iter().filter(|o| *o != r.host.object()) {
			if !known.contains_key(&o)
				&& let Some(b) = look(r.host)(o).and_then(|g| g.bounds(&|_| None))
			{
				known.insert(o, b);
			}
		}
		let known = Arc::new(known);
		let bound = |far: bool| {
			let known = known.clone();
			asks(Kind::Vec, format!("instance bounds {far}"), move |at| {
				let i = at.instances()?;
				let b: Vec<Vec3> = i
					.what
					.iter()
					.map(|w| match w {
						Source::Geo(g) => g.bounds(&|_| None).map_or(Vec3::ZERO, |b| if far { b.1 } else { b.0 }),
						Source::Object(o) => known.get(o).map_or(Vec3::ZERO, |b| if far { b.1 } else { b.0 }),
					})
					.collect();
				Some(i.index.iter().map(|k| b[*k as usize]).collect::<Vec<_>>().into())
			})
		};
		r.out(n, "Min", bound(false));
		r.out(n, "Max", bound(true));
		Ok(())
	});
	reg(node("merge_points", "Merge Points", "geometry").desc("Points with the same number become one in their middle").inputs([geo_in("Geometry"), selection(), implied("Merge ID", K::Int)]).outputs([geo_in("Geometry")]), |r, n| {
		let (g, s, id) = (geo(r, n, "Geometry")?, sel(r, n)?, r.field_or(n, "Merge ID", || Field::named(Kind::Int, "id"), Kind::Int)?);
		let root = |at: &At| -> Vec<u32> {
			let (s, id) = (vals::<bool>(at, &s), vals::<i32>(at, &id));
			let mut first: FxHashMap<i32, u32> = FxHashMap::default();
			(0..s.len()).map(|i| if s[i] { *first.entry(id[i]).or_insert(i as u32) } else { i as u32 }).collect()
		};
		let out = g.deep(&mut |g| {
			let mut o = g.clone();
			if let Some(m) = &g.mesh {
				o.mesh = Some(Arc::new(weld(m, &root(&g.at(On::Mesh(Domain::Vertex)))).into()));
			}
			if let Some(p) = &g.points {
				o.points = Some(Arc::new(super::geometry::merge_points(p, &root(&g.at(On::Cloud)))));
			}
			o
		});
		put(r, n, "Geometry", out);
		Ok(())
	});
	// ---- curves
	for (id, label, socket) in [("set_nurbs_order", "Set NURBS Order", S::int("Order", 4).range(2.0, 64.0)), ("set_nurbs_weight", "Set NURBS Weight", S::float("Weight", 1.0).min(0.0))] {
		reg(node(id, label, "curve").inputs([geo_in("Curves"), selection(), socket]).outputs([geo_in("Curves")]), |r, n| {
			let order = n.kind == "set_nurbs_order";
			let (name, socket, k, on) = if order { ("nurbs_order", "Order", Kind::Int, On::Spline) } else { ("nurbs_weight", "Weight", Kind::Float, On::Point) };
			let f = Field::select(&sel(r, n)?, &attribute(k, name), &r.field(n, socket, k)?);
			let o = each_curves(r, n, "Curves", |_, g, _| {
				let at = g.at(on);
				let c = evaluate(&at, &[&f]).pop().unwrap().col(r3d_nodes::field::Space::len(&at));
				Ok(g.store(on, name, c))
			})?;
			put(r, n, "Curves", o);
			Ok(())
		});
	}
	reg(
		node("interpolate_curves", "Interpolate Curves", "curve")
			.desc("New curves on points between guides, as hair grows")
			.inputs([geo_in("Guide Curves"), vector("Guide Up"), S::int("Guide Group ID", 0), geo_in("Points"), vector("Point Up"), S::int("Point Group ID", 0), S::int("Max Neighbors", 4).range(1.0, 64.0)])
			.outputs([geo_in("Curves"), S::plain("Closest Index", K::Int), S::plain("Closest Weight", K::Float)]),
		|r, n| {
			let (g, p) = (geo(r, n, "Guide Curves")?, geo(r, n, "Points")?);
			let (Some(c), Some(at)) = (g.curves.clone().filter(|c| c.curves() > 0), p.place(Dom::Point)) else {
				put(r, n, "Curves", Geo::default());
				return Ok(());
			};
			let sp = g.at(On::Spline);
			let (a, b) = (r.field(n, "Guide Up", Kind::Vec)?, r.field(n, "Guide Group ID", Kind::Int)?);
			let (x, y) = (r.field(n, "Point Up", Kind::Vec)?, r.field(n, "Point Group ID", Kind::Int)?);
			let most = r.one::<i32>(n, "Max Neighbors")?.max(1) as usize;
			let (c, near, w) = between(&c, &vals::<Vec3>(&sp, &a), &vals::<i32>(&sp, &b), &at, &vals::<Vec3>(&at, &x), &vals::<i32>(&at, &y), most);
			let (i, k) = (secret(r, n, "closest"), secret(r, n, "weight"));
			let o = Geo::from(c).store(On::Spline, &i, Col::Int(near.into())).store(On::Spline, &k, Col::Float(w.into()));
			put(r, n, "Curves", o);
			r.out(n, "Closest Index", attribute(Kind::Int, &i));
			r.out(n, "Closest Weight", attribute(Kind::Float, &k));
			Ok(())
		},
	);
	// ---- maps
	reg(
		node("uv_unwrap", "UV Unwrap", "mesh")
			.desc("Lay the faces flat along the seams")
			.props([PropDef::choice("method", &["angle_based", "conformal", "minimum_stretch"])])
			.inputs([selection(), S::bool("Seam", false), S::float("Margin", 0.001).min(0.0), S::bool("Fill Holes", true), S::int("Iterations", 10).min(0.0), S::bool("No Flip", false)])
			.outputs([S::plain("UV", K::Vector)]),
		|r, n| {
			let (s, seam, margin) = (sel(r, n)?, r.field(n, "Seam", Kind::Bool)?, r.one::<f32>(n, "Margin")?);
			let (method, steps) = (r.ps(n, "method"), r.one::<i32>(n, "Iterations")?.clamp(0, 1000) as u32);
			r.out(
				n,
				"UV",
				asks(Kind::Vec, "", move |at| {
					let m = at.geo.mesh.as_ref().filter(|_| at.mesh().is_some())?;
					let on = vals::<bool>(&at.geo.at(On::Mesh(Domain::Face)), &s).to_vec();
					let seam = vals::<bool>(&at.geo.at(On::Mesh(Domain::Edge)), &seam);
					let uv = unwrapped(m, on, &seam, &method, steps, margin).ok()?;
					Some(at_corners(at, flat(uv)))
				}),
			);
			Ok(())
		},
	);
	reg(
		node("uv_pack_islands", "Pack UV Islands", "mesh")
			.desc("Arrange the pieces of a map without overlaps")
			.props([PropDef::choice("method", &["bounding_box", "convex_hull", "exact_shape"])])
			.inputs([implied("UV", K::Vector), selection(), S::float("Margin", 0.001).min(0.0), S::bool("Rotate", true), vector("Bottom Left"), S::vector("Top Right", [1.0, 1.0, 0.0])])
			.outputs([S::plain("UV", K::Vector)]),
		|r, n| {
			let (uv, s, margin) = (r.field_or(n, "UV", || Field::named(Kind::Vec, "uv"), Kind::Vec)?, sel(r, n)?, r.one::<f32>(n, "Margin")?);
			let (turn, a, b) = (r.one::<bool>(n, "Rotate")?, r.one::<Vec3>(n, "Bottom Left")?.truncate(), r.one::<Vec3>(n, "Top Right")?.truncate());
			r.out(
				n,
				"UV",
				asks(Kind::Vec, "", move |at| {
					let m = at.geo.mesh.as_ref().filter(|_| at.mesh().is_some())?;
					let on = vals::<bool>(&at.geo.at(On::Mesh(Domain::Face)), &s).to_vec();
					let uv = two(&eval::<Vec3>(&at.geo.at(On::Mesh(Domain::Corner)), &uv), m.corners());
					if !on.contains(&true) {
						return Some(at_corners(at, flat(uv)));
					}
					let cf = m.corner_face();
					let new = packed(m, on.clone(), uv.clone(), margin, turn);
					Some(at_corners(at, flat((0..uv.len()).map(|c| if on[cf[c] as usize] { a + new[c] * (b - a) } else { uv[c] }).collect())))
				}),
			);
			Ok(())
		},
	);
	// ---- bones
	reg(
		node("bone_info", "Bone Info", "scene")
			.desc("Where a bone is at rest and in the pose")
			.props([PropDef::choice("space", &["original", "relative"]).desc("relative: as seen from the object that is being made")])
			.inputs([S::plain("Armature", K::Object), string("Bone Name")])
			.outputs([S::plain("Pose", K::Matrix), S::plain("Local Pose", K::Matrix), S::plain("Transform Pose", K::Matrix), S::plain("Rest Pose", K::Matrix), S::plain("Rest Length", K::Float), S::plain("Exists", K::Bool)]),
		|r, n| {
			let (o, name) = (r.reference::<Object>(n, "Armature")?, r.text(n, "Bone Name")?);
			let bone = o.and_then(|o| r.doc.objects.get(o)).and_then(|x| x.data_id::<r3d_core::Armature>()).and_then(|a| r.doc.armatures.get(a)).and_then(|a| a.bone(&name).map(|b| (b, a)));
			let Some((b, a)) = bone else {
				for s in ["Pose", "Local Pose", "Transform Pose", "Rest Pose"] {
					r.out(n, s, Mat4::IDENTITY);
				}
				r.out(n, "Rest Length", 0.0);
				r.out(n, "Exists", false);
				return Ok(());
			};
			let o = o.unwrap();
			let w = r3d_eval::World::new(r.doc);
			let of = |name: &str| w.poses.get(&o).and_then(|p| p.get(name)).copied();
			let to = if r.ps(n, "space") == "relative" { r.host.world(r.host.object()).inverse() * r.host.world(o) } else { Mat4::IDENTITY };
			let rest = b.rest();
			let pose = of(&b.name).unwrap_or(rest);
			// the change of the bone alone, with its constraints: what its parent does is taken out. The parent stays where
			// it is in its armature even when the bone is seen from another object: files count on it
			let up = a.bone(&b.parent).map_or(Mat4::IDENTITY, |p| p.rest() * of(&p.name).unwrap_or(p.rest()).inverse());
			let own = r.doc.objects.get(o).and_then(|x| x.pose.get(&b.name)).map_or(Mat4::IDENTITY, |p| p.matrix());
			r.out(n, "Pose", to * pose);
			r.out(n, "Local Pose", (to * rest).inverse() * up * to * pose);
			r.out(n, "Transform Pose", own);
			r.out(n, "Rest Pose", to * rest);
			r.out(n, "Rest Length", b.length());
			r.out(n, "Exists", true);
			Ok(())
		},
	);
	// ---- files
	for (id, label, out) in [("import_obj", "Import OBJ", "Instances"), ("import_ply", "Import PLY", "Mesh"), ("import_stl", "Import STL", "Mesh"), ("import_vdb", "Import VDB", "Volume")] {
		reg(node(id, label, "file").desc("Read a file; it is read again when it changes").inputs([string("Path")]).outputs([geo_in(out)]), |r, n| {
			let path = r.text(n, "Path")?;
			let kind = n.kind.trim_start_matches("import_").to_string();
			let out = r.sockets(n).outputs[0].name.clone();
			let g = if path.is_empty() {
				Geo::default()
			} else {
				load(&kind, &path)?
			};
			put(r, n, &out, g);
			Ok(())
		});
	}
	reg(node("import_csv", "Import CSV", "file").desc("A table as points: every column an attribute").inputs([string("Path"), S::new("Delimiter", K::String, ",")]).outputs([geo_in("Point Cloud")]), |r, n| {
		let (path, by) = (r.text(n, "Path")?, r.text(n, "Delimiter")?.chars().next().unwrap_or(','));
		let g = if path.is_empty() { Geo::default() } else { loaded(&format!("csv{by}"), &path, |p| Ok(table(&String::from_utf8_lossy(&std::fs::read(p)?), by).into()))? };
		put(r, n, "Point Cloud", g);
		Ok(())
	});
	reg(node("import_text", "Import Text", "file").inputs([string("Path")]).outputs([S::plain("String", K::String)]), |r, n| {
		let path = r.text(n, "Path")?;
		let s = if path.is_empty() { String::new() } else { String::from_utf8_lossy(&std::fs::read(&*path).map_err(|e| anyhow!("{path}: {e}"))?).into_owned() };
		r.out(n, "String", s);
		Ok(())
	});
	reg(
		node("sample_sound_frequencies", "Sample Sound Frequencies", "sound")
			.desc("How loud a range of pitches is at a time")
			.props([PropDef::choice("fft_size", &["4096", "128", "256", "512", "1024", "2048", "8192", "16384", "32768"]), PropDef::choice("window", &["hann", "rectangular", "hamming", "blackman"])])
			.inputs([S::plain("Sound", K::Sound), float("Time"), S::bool("All Channels", true), S::int("Channel", 0).min(0.0), S::float("Low", 0.0).min(0.0), S::float("High", 10000.0).min(0.0)])
			.outputs([S::plain("Amplitude", K::Float)]),
		|r, n| {
			let Some(s) = r.reference::<r3d_core::Sound>(n, "Sound")?.and_then(|s| r.doc.sounds.get(s)).filter(|s| s.sample_rate > 0 && !s.samples.is_empty()) else {
				r.warn(n, "there is no sound to listen to");
				r.out(n, "Amplitude", 0.0f32);
				return Ok(());
			};
			let (x, ch, rate) = (s.samples.clone(), s.channels.max(1) as usize, s.sample_rate as f32);
			let size: usize = r.ps(n, "fft_size").parse().unwrap_or(4096);
			let win = r.ps(n, "window");
			let q = |i: usize| (i as f32 / (size - 1) as f32 * std::f32::consts::TAU).cos();
			let w: Vec<f32> = (0..size)
				.map(|i| match win.as_str() {
					"rectangular" => 1.0,
					"hamming" => 0.54 - 0.46 * q(i),
					"blackman" => 0.42 - 0.5 * q(i) + 0.08 * (2.0 * q(i) * q(i) - 1.0),
					_ => 0.5 - 0.5 * q(i),
				})
				.collect();
			let whole: f32 = w.iter().sum();
			let one = r.one::<bool>(n, "All Channels")?;
			let c = r.field(n, "Channel", Kind::Int)?;
			let c = if one { Field::from(-1i32) } else { c };
			let args = vec![r.field(n, "Time", Kind::Float)?, c, r.field(n, "Low", Kind::Float)?, r.field(n, "High", Kind::Float)?];
			let sums: Mutex<FxHashMap<(i64, i32), Arc<Vec<f32>>>> = Mutex::default();
			let at = move |t: f32, c: i32| -> Arc<Vec<f32>> {
				let from = (t.max(0.0) as f64 * rate as f64) as i64;
				if let Some(v) = sums.lock().get(&(from, c)) {
					return v.clone();
				}
				let get = |i: i64| -> f32 {
					let f = &x[(i as usize * ch).min(x.len())..((i as usize + 1) * ch).min(x.len())];
					if c < 0 { f.iter().sum::<f32>() / ch as f32 } else { f.get(c as usize).copied().unwrap_or(0.0) }
				};
				let b: Vec<f32> = (0..size).map(|i| get(from + i as i64) * w[i] / whole).collect();
				let mut sum = vec![0.0f32];
				for m in spectrum(&b) {
					sum.push(sum.last().unwrap() + m);
				}
				let v = Arc::new(sum);
				sums.lock().insert((from, c), v.clone());
				v
			};
			r.out(
				n,
				"Amplitude",
				Field::kernel(Kind::Float, args, move |a, o| {
					let (t, c, lo, hi) = (a.get::<f32>(0), a.get::<i32>(1), a.get::<f32>(2), a.get::<f32>(3));
					let o = <f32 as r3d_nodes::field::Elem>::block(o);
					for i in 0..a.n {
						let s = at(t[i], c[i]);
						let v = |f: f32| {
							let x = (f * size as f32 / rate).clamp(0.0, (s.len() - 1) as f32);
							let k = (x as usize).min(s.len() - 2);
							s[k] + (s[k + 1] - s[k]) * (x - k as f32)
						};
						o[i] = (v(hi[i]) - v(lo[i])).max(0.0);
					}
				}),
			);
			Ok(())
		},
	);
}
const FACE_SET: &str = ".sculpt_face_set";
/// The number an element carries, or its place in the row.
fn id_or_index() -> Field {
	Field::named(Kind::Int, "id")
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Shares of the guides and points along them, as measured in the reference.
	#[test]
	fn new_curves_lie_between_their_guides() {
		let mut g = crate::spline::Curves::new(vec![Vec3::ZERO, Vec3::Z, Vec3::Z * 4.0, Vec3::X * 2.0, Vec3::new(2.0, 0.0, 1.0), Vec3::X * 9.0, Vec3::new(9.0, 0.0, 1.0)], vec![0, 3, 5, 7]);
		g.curve.insert("cyclic".into(), Col::Bool(vec![false, true, false].into()));
		let to = Geo::from(Points { positions: vec![Vec3::X * 0.5].into(), ..Default::default() });
		let at = to.at(On::Cloud);
		let (c, near, w) = between(&g, &[Vec3::ZERO; 3], &[0; 3], &at, &[Vec3::ZERO], &[0], 2);
		// 1/d less 1/d of the first guide that is left out
		let k = [2.0 - 1.0 / 8.5, 1.0 / 1.5 - 1.0 / 8.5];
		let first = k[0] / (k[0] + k[1]);
		assert_eq!((near[0], c.positions.len()), (0, 3));
		assert!((w[0] - first).abs() < 1e-5);
		// halfway by length, not by the number of points
		assert!(c.positions[1].distance(Vec3::new(0.5, 0.0, 2.0 * first + 0.5 * (1.0 - first))) < 1e-5, "{}", c.positions[1]);
		assert!(c.of_curve::<bool>("cyclic").at(0) && c.of_curve::<i32>("curve_type").at(0) == crate::spline::CATMULL);
	}
	#[test]
	fn parts_of_a_matrix() {
		let m = Mat3::from_cols(Vec3::new(1.0, 2.0, 0.5), Vec3::new(-0.3, 0.7, 2.0), Vec3::new(0.0, 1.5, -1.0));
		let (u, s, v) = svd(m);
		let b = u * Mat3::from_diagonal(s) * v.transpose();
		assert!(b.abs_diff_eq(m, 1e-5) && s.x >= s.y && s.y >= s.z);
		assert!((u.transpose() * u).abs_diff_eq(Mat3::IDENTITY, 1e-5));
		let (u, s, _) = svd(Mat3::from_diagonal(Vec3::new(2.0, 0.0, 0.0)));
		assert!((s - Vec3::new(2.0, 0.0, 0.0)).length() < 1e-6 && (u.determinant().abs() - 1.0).abs() < 1e-5);
	}
	#[test]
	fn a_tone_has_one_pitch() {
		let x: Vec<f32> = (0..1024).map(|i| (i as f32 * std::f32::consts::TAU * 32.0 / 1024.0).sin()).collect();
		let s = spectrum(&x);
		assert!((s[32] - 512.0).abs() < 0.1 && s[31] < 0.1 && s[100] < 0.1);
	}
	#[test]
	fn tables_become_points() {
		let p = table("a, b ,\"c,d\"\n1,2.5,3\n4,5,\"6\"\n", ',');
		assert_eq!(p.len(), 2);
		assert_eq!(p.attrs["a"], Col::Int(vec![1, 4].into()));
		assert_eq!(p.attrs["b"], Col::Float(vec![2.5, 5.0].into()));
		assert_eq!(p.attrs["c,d"], Col::Int(vec![3, 6].into()));
	}
}
