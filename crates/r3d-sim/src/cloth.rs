//! Cloth and soft bodies as modifiers: settings, building the particles from a mesh, showing them again.
//!
//! Stiffness is given in units of the real thing - newtons per metre of width, newton metres for bending, pascals for
//! solids - and shared out over edges by the area they stand for, so that a finer mesh is not a stiffer cloth.
use crate::body::{Body, Build, Cfg, Tied};
use crate::collide;
use crate::engine::{self, Kind, Set, Solver, Step};
use crate::forces::{self, Fields, Weights};
use crate::frame::{Col, Frame};
use crate::p;
use crate::pbd::{self, Bend, Colors, Dist, Near, Tet};
use anyhow::{Result, bail};
use glam::{Mat3, Mat4, Vec3};
use r3d_core::defs::{Def, PropDef};
use r3d_core::{Document, Id, Mesh, Modifier, Object, attr};
use r3d_geom::bvh::Tris;
use r3d_geom::modifier::{Geometry, ModCtx};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

/// Settings of every modifier that simulates.
pub fn span() -> Vec<PropDef> {
	vec![
		p("frame_start", 0).desc("First frame; 0 = that of all simulations"),
		p("frame_end", 0).desc("Last frame, which then stays; 0 = no end"),
		p("bake", "").desc("Folder with the baked frames; empty: worked out"),
	]
}
fn holding() -> Vec<PropDef> {
	vec![
		p("pin_group", "").desc("Vertices with weight 1 go where animation and earlier modifiers take them; smaller weights are drawn there"),
		p("pinned", true).desc("Key it to let go"),
		p("pull", 10.0).min(0.0).desc("How fast partly held vertices are drawn back, per second"),
	]
}
pub fn cloth_def() -> Def {
	Def::new("cloth", "Cloth", r3d_eval::PHYSICS)
		.desc("Fabric: falls, folds, stops at objects with Collision. Rests at the shape it has at the first frame")
		.props([
			p("substeps", 20).range(1.0, 500.0).desc("Steps per frame: more for stiff cloth, fine meshes and fast motion"),
			p("mass", 0.2).min(0.0001).desc("Kilograms per square metre: silk 0.08, cotton 0.2, denim 0.4, leather 0.9"),
			p("stretch", 5000.0).min(0.0).desc("Resistance to stretching, newtons per metre of width"),
			p("compression", 1.0).range(0.0, 1.0).desc("Resistance to being pushed together, as a share of that to stretching; cloth that gives way folds less"),
			p("shear", 500.0).min(0.0).desc("Resistance to going askew, newtons per metre"),
			p("bend", 2e-4).min(0.0).desc("Resistance to bending in newton metres: silk 0.00002, cotton 0.0002, denim 0.002, leather 0.01"),
			p("damping", 0.0002).min(0.0).desc("Seconds in which stretching calms down"),
			p("bend_damping", 0.0002).min(0.0).desc("Seconds in which bending calms down"),
			p("slow", 0.1).min(0.0).desc("Share of all speed lost per second"),
			p("shrink", 0.0).range(-2.0, 0.95).desc("How much smaller than its mesh the cloth wants to be"),
			p("rest_shape", "").desc("Shape key that has the lengths and folds the cloth wants; empty: the shape at the first frame"),
		])
		.props(holding())
		.props([
			p("pressure", 0.0).desc("Pressure inside in pascals above that outside: balloons, cushions"),
			p("inflate", 0.0).min(0.0).desc("Volume to keep, as a share of that at the first frame; 0 = whatever happens. For closed meshes"),
			p("sewing", false).desc("Loose edges are seams that pull shut"),
			p("sew_speed", 0.5).min(0.0).desc("Metres per second by which seams get shorter").show_if("sewing=true"),
			p("air", 1.0).min(0.0).desc("How much air, still or moving, holds the cloth"),
		])
		.props(collide::props())
		.props([
			p("friction", 0.4).min(0.0),
			p("gap", 0.002).min(0.0).unit("length").desc("Room kept in front of colliders, added to theirs"),
			p("self_collision", false).desc("Folds do not go through each other"),
			p("self_distance", 0.0).min(0.0).unit("length").desc("How near folds come; 0 = from the size of the faces. Less than the distance of neighbouring vertices lets folds slip through").show_if("self_collision=true"),
			p("self_friction", 0.2).min(0.0).show_if("self_collision=true"),
		])
		.props(forces::weights())
		.props(span())
}
pub fn soft_def() -> Def {
	Def::new("soft_body", "Soft Body", r3d_eval::PHYSICS)
		.desc("Jelly, rubber, flesh: bends and springs back, keeps its volume. Rests at the shape it has at the first frame")
		.props([
			PropDef::choice("method", &["solid", "shell"]).desc("Filled with something elastic, or a thick skin with nothing inside. Open meshes are always shells"),
			p("substeps", 20).range(1.0, 500.0).desc("Steps per frame: more for stiff things and fast motion"),
			p("resolution", 10).range(2.0, 60.0).desc("Cells along the longest side of what fills it").show_if("method=solid"),
			p("shell", 0.02).min(0.0001).unit("length").desc("Thickness of the skin").show_if("method=shell"),
			p("density", 1000.0).min(0.001).desc("Kilograms per cubic metre"),
			p("stiffness", 30000.0).min(1.0).desc("Pascals (Young's modulus): jelly 5000, flesh 30000, soft rubber 500000"),
			p("squash", 0.45).range(0.0, 0.495).desc("How much it bulges when it is pressed (Poisson's ratio): 0 cork, 0.49 rubber, which keeps its volume"),
			p("damping", 0.5).min(0.0).desc("How fast wobbling calms down"),
			p("slow", 0.05).min(0.0).desc("Share of all speed lost per second"),
		])
		.props(holding())
		.props([p("pressure", 0.0).desc("Pressure inside in pascals above that outside"), p("inflate", 0.0).min(0.0).desc("Volume to keep, as a share of that at the first frame; 0 = only what stiffness does"), p("air", 0.5).min(0.0).desc("How much air, still or moving, holds it")])
		.props(collide::props())
		.props([p("friction", 0.5).min(0.0), p("gap", 0.002).min(0.0).unit("length").desc("Room kept in front of colliders, added to theirs"), p("self_collision", false).desc("Folds of a shell do not go through each other").show_if("method=shell"), p("self_distance", 0.0).min(0.0).unit("length").desc("How near folds come; 0 = from the size of the faces").show_if("method=shell")])
		.props(forces::weights())
		.props(span())
}
/// Numbers for well known stuff: name, kind, settings.
pub const PRESETS: &[(&str, &str, &[(&str, f64)])] = &[
	("cotton", "cloth", &[("mass", 0.2), ("stretch", 5000.0), ("compression", 1.0), ("shear", 500.0), ("bend", 2e-4), ("damping", 2e-4), ("bend_damping", 2e-4), ("air", 1.0), ("friction", 0.4)]),
	("silk", "cloth", &[("mass", 0.08), ("stretch", 3000.0), ("compression", 1.0), ("shear", 120.0), ("bend", 2e-5), ("damping", 1e-4), ("bend_damping", 1e-4), ("air", 1.2), ("friction", 0.15)]),
	("leather", "cloth", &[("mass", 0.9), ("stretch", 25_000.0), ("compression", 1.0), ("shear", 8000.0), ("bend", 1e-2), ("damping", 1e-3), ("bend_damping", 4e-3), ("air", 0.8), ("friction", 0.6)]),
	("rubber", "cloth", &[("mass", 1.2), ("stretch", 900.0), ("compression", 1.0), ("shear", 400.0), ("bend", 2e-3), ("damping", 5e-4), ("bend_damping", 5e-4), ("air", 0.8), ("friction", 1.0)]),
	("denim", "cloth", &[("mass", 0.4), ("stretch", 20_000.0), ("compression", 1.0), ("shear", 2500.0), ("bend", 2e-3), ("damping", 4e-4), ("bend_damping", 1e-3), ("air", 0.9), ("friction", 0.5)]),
	("jelly", "soft_body", &[("density", 1050.0), ("stiffness", 5000.0), ("squash", 0.47), ("damping", 0.3), ("friction", 0.3)]),
	("flesh", "soft_body", &[("density", 1000.0), ("stiffness", 30_000.0), ("squash", 0.46), ("damping", 1.5), ("friction", 0.5)]),
	("foam", "soft_body", &[("density", 60.0), ("stiffness", 20_000.0), ("squash", 0.2), ("damping", 1.0), ("friction", 0.8)]),
	("soft rubber", "soft_body", &[("density", 1100.0), ("stiffness", 500_000.0), ("squash", 0.48), ("damping", 0.2), ("friction", 1.0)]),
];

pub fn reads(doc: &Document, own: Id<Object>, m: &Modifier) -> Vec<Id<Object>> {
	let def = r3d_core::defs::def(r3d_core::defs::DefKind::Modifier, &m.kind);
	let Some(def) = def else { return Vec::new() };
	let s = Set { def, params: &m.params };
	let mut l = collide::objects(doc, own, &s);
	l.extend(forces::objects(doc, s.r("force_collection")));
	l
}

fn mesh_of(step: &Step) -> Result<Mesh> {
	let g = step.input();
	match &g.mesh {
		Some(m) if m.verts() > 0 => Ok(m.clone()),
		_ => bail!("needs a mesh"),
	}
}
fn placed(step: &Step, m: &Mesh) -> Vec<Vec3> {
	let t = step.matrix(step.object());
	m.positions.iter().map(|p| t.transform_point3(*p)).collect()
}
fn holds(m: &Mesh, group: &str) -> Vec<f32> {
	match m.group(group) {
		Some(g) => g.iter().map(|g| g.clamp(0.0, 1.0)).collect(),
		None => vec![0.0; m.verts()],
	}
}
/// What a sheet is made of, in units of the real thing.
struct Sheet {
	/// kilograms per square metre
	mass: f32,
	shrink: f32,
	sewing: bool,
	own: f32,
}
/// Particles for the vertices of a mesh, with springs along edges, across faces and over folds. All springs are of
/// stiffness one: `Cfg` has the real numbers, which may change.
fn sheet(m: &Mesh, x: &[Vec3], rest: &[Vec3], hold: Vec<f32>, s: &Sheet) -> (Build, Colors<Dist>) {
	let n = x.len();
	let grow = 1.0 - s.shrink;
	let rest: Vec<Vec3> = rest.iter().map(|p| *p * grow).collect();
	let (corner, face) = m.tris();
	let tris: Vec<[u32; 3]> = corner.iter().map(|t| t.map(|c| m.corner_verts[c as usize])).collect();
	let area = |t: &[u32; 3]| (rest[t[1] as usize] - rest[t[0] as usize]).cross(rest[t[2] as usize] - rest[t[0] as usize]).length() * 0.5;
	let mut mass = vec![0.0f32; n];
	// around every edge of the triangles: the two far corners and the area
	let mut round: FxHashMap<(u32, u32), ([u32; 2], u32, f32, bool)> = Default::default();
	let sides: rustc_hash::FxHashSet<(u32, u32)> = m.edges.iter().map(|e| (e[0].min(e[1]), e[0].max(e[1]))).collect();
	for (i, t) in tris.iter().enumerate() {
		let a = area(t);
		for k in 0..3 {
			mass[t[k] as usize] += a * s.mass / 3.0;
			let (u, v, w) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
			let e = round.entry((u.min(v), u.max(v))).or_insert(([w, w], 0, 0.0, false));
			if e.1 == 1 {
				e.0[1] = w;
			}
			e.1 += 1;
			e.2 += a;
			// the opposite corner of a quad: its other diagonal
			e.3 |= i > 0 && face[i - 1] == face[i] && !sides.contains(&(u.min(v), u.max(v)));
		}
	}
	let len = |a: u32, b: u32| rest[a as usize].distance(rest[b as usize]);
	let loose: Vec<[u32; 2]> = m.edges.iter().copied().filter(|e| !round.contains_key(&(e[0].min(e[1]), e[0].max(e[1])))).collect();
	// threads weigh as much as a strip as wide as a tenth of their length
	for e in &loose {
		if !s.sewing {
			for v in e {
				mass[*v as usize] += len(e[0], e[1]).powi(2) * 0.05 * s.mass;
			}
		}
	}
	let mean = (mass.iter().map(|m| *m as f64).sum::<f64>() / n.max(1) as f64) as f32;
	let im: Vec<f32> = mass.iter().map(|m| if *m > 0.0 { 1.0 / m.max(mean * 1e-3) } else if mean > 0.0 { 1.0 / mean } else { 1.0 }).collect();
	// springs of stiffness k = E * area / length² stretch like a sheet of stiffness E (Van Gelder 1998)
	let give = |l: f32, a: f32| if a > 1e-14 { l * l / a } else { 1.0 };
	let mut keys: Vec<(&(u32, u32), &([u32; 2], u32, f32, bool))> = round.iter().collect();
	keys.sort_unstable_by_key(|k| k.0);
	let (mut edges, mut shear, mut bends) = (Vec::new(), Vec::new(), Vec::new());
	let mut flat: Vec<[u32; 2]> = Vec::new();
	for (k, r) in &keys {
		let l = len(k.0, k.1);
		let d = Dist { v: [k.0, k.1], rest: l, give: give(l, r.2), rope: false };
		if sides.contains(*k) {
			edges.push(d);
			flat.push(d.v);
		} else {
			shear.push(d);
			if r.1 == 2 && r.3 {
				let [a, b] = r.0;
				let l = len(a, b);
				shear.push(Dist { v: [a, b], rest: l, give: give(l, r.2), rope: false });
			}
		}
		if r.1 == 2 {
			let [a, b] = r.0;
			// D length² / area: right for grids of squares and of triangles (Seung & Nelson 1988)
			let v = [k.0, k.1, a, b];
			let g = r.2 / (l * l).max(1e-20);
			bends.push(Bend { v, rest: 0.0, give: g });
		}
	}
	// angles the rest shape has; the two triangles must stand to the edge as `bend` expects them
	for b in &mut bends {
		b.rest = pbd::angle(b.v.map(|v| rest[v as usize]));
	}
	if !s.sewing {
		edges.extend(loose.iter().map(|e| Dist { v: *e, rest: len(e[0], e[1]), give: 1.0, rope: false }));
		flat.extend(&loose);
	}
	let runs = pbd::runs(&rest, &flat, 6);
	let all = pbd::links(&runs, 6);
	let levels = all.iter().filter(|l| !l.is_empty()).count() as f32 + 1.0;
	let mut links: Vec<Colors<Dist>> = Vec::new();
	let part: FxHashMap<(u32, u32), f32> = edges.iter().map(|e| ((e.v[0], e.v[1]), e.give)).collect();
	let give1 = if edges.is_empty() { 1.0 } else { part.values().map(|g| *g as f64).fold(0.0, f64::max).min(edges.iter().map(|e| e.give as f64).sum::<f64>() / edges.len() as f64) as f32 };
	for (k, l) in all.iter().enumerate().rev().filter(|l| !l.1.is_empty()) {
		// n springs in a row, and n such links side by side; every level carries an equal share
		let n = (2usize << k) as f32;
		let l: Vec<Dist> = l.iter().map(|(a, b, len)| Dist { v: [*a, *b], rest: *len, give: give1 * n * n * levels, rope: true }).collect();
		links.push(Colors::new(&l, x.len()));
	}
	let w = im.iter().map(|w| *w as f64).sum::<f64>() as f32 / n as f32;
	let mean = |l: &mut dyn Iterator<Item = (f32, f32)>| { let (a, b, n) = l.fold((0.0f64, 0.0f64, 0.0f64), |s, x| (s.0 + x.0 as f64, s.1 + x.1 as f64, s.2 + 1.0)); ((a / n.max(1.0)) as f32, (b / n.max(1.0)) as f32) };
	let mut ease = vec![mean(&mut bends.iter().map(|b| {
		// one over the heights of the two triangles
		let [p, q, r, s] = b.v.map(|v| rest[v as usize]);
		let l = p.distance(q);
		let h = |r: Vec3| l / (r - p).cross(r - q).length().max(1e-12);
		let (x, y) = (h(r), h(s));
		(b.give, w * (x * x + y * y + (x + y) * (x + y) * 0.5))
	}))];
	let mut arches = Vec::new();
	let own_area: Vec<f32> = mass.iter().map(|m| m / s.mass.max(1e-9)).collect();
	for l in pbd::arches(&rest, &own_area, &runs, 5).into_iter().take_while(|l| !l.is_empty()) {
		ease.push(mean(&mut l.iter().map(|a| (a.give, w * 1.5))));
		arches.push(Colors::new(&l, n));
	}
	let corners: Vec<(u32, u32)> = tris.iter().enumerate().flat_map(|(i, t)| t.map(|v| (v, i as u32))).collect();
	let average = edges.iter().map(|e| e.rest as f64).sum::<f64>() / edges.len().max(1) as f64;
	let volume = volume(&rest, &tris);
	// neighbours in memory are neighbours in the cloth: the order of the vertices
	let seams: Vec<Dist> = if s.sewing { loose.iter().map(|e| Dist { v: *e, rest: x[e[0] as usize].distance(x[e[1] as usize]), give: 0.0, rope: true }).collect() } else { Vec::new() };
	let b = Build { edges: Colors::new(&edges, n), shear: Colors::new(&shear, n), bends: Colors::new(&bends, n), arches, ease, links, tets: Colors::default(), round: Near::new(n, &corners), tris, tied: None, im, hold, volume, own: if s.own > 0.0 { s.own } else { average as f32 * 0.8 }, rest };
	(b, Colors::new(&seams, n))
}
fn volume(p: &[Vec3], tris: &[[u32; 3]]) -> f32 {
	tris.iter().map(|t| { let [a, b, c] = t.map(|v| p[v as usize].as_dvec3()); a.dot(b.cross(c)) / 6.0 }).sum::<f64>() as f32
}
/// Six tetrahedra per cell, the same way in all of them, so that neighbours fit together (Kuhn).
const KUHN: [[usize; 3]; 6] = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];
/// A lattice that fills a closed mesh, and carries its surface.
fn solid(m: &Mesh, x: &[Vec3], hold: &[f32], cells: usize, density: f32) -> Result<(Build, Vec<Vec3>)> {
	let (corner, _) = m.tris();
	let tris: Vec<[u32; 3]> = corner.iter().map(|t| t.map(|c| m.corner_verts[c as usize])).collect();
	let (lo, hi) = x.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(*p), b.max(*p)));
	let size = (hi - lo).max_element() / cells as f32;
	if size <= 0.0 {
		bail!("the mesh has no size");
	}
	let dim = ((hi - lo) / size - 1e-3).ceil().max(Vec3::ONE).as_uvec3();
	let start = (lo + hi) * 0.5 - dim.as_vec3() * size * 0.5;
	let bvh = Tris::new(&tris.iter().map(|t| t.map(|v| x[v as usize])).collect::<Vec<_>>());
	let of = |c: glam::UVec3| (c.x + dim.x * (c.y + dim.y * c.z)) as usize;
	let count = (dim.x * dim.y * dim.z) as usize;
	// how much of each cell is filled
	let mut full: Vec<f32> = (0..count)
		.into_par_iter()
		.map(|i| {
			let c = glam::UVec3::new(i as u32 % dim.x, i as u32 / dim.x % dim.y, i as u32 / dim.x / dim.y).as_vec3();
			let n = 3;
			let hits = (0..n * n * n).filter(|k| bvh.inside(start + (c + (Vec3::new((k % n) as f32, (k / n % n) as f32, (k / n / n) as f32) + 0.5) / n as f32) * size)).count();
			hits as f32 / (n * n * n) as f32
		})
		.collect();
	let cell_of = |p: Vec3| ((p - start) / size).floor().max(Vec3::ZERO).as_uvec3().min(dim - 1);
	for p in x {
		let c = of(cell_of(*p));
		full[c] = full[c].max(0.15);
	}
	let mut number: FxHashMap<glam::UVec3, u32> = Default::default();
	let mut nodes: Vec<Vec3> = Vec::new();
	let mut node = |c: glam::UVec3| *number.entry(c).or_insert_with(|| { nodes.push(start + c.as_vec3() * size); nodes.len() as u32 - 1 });
	let corner = |c: glam::UVec3, k: usize| {
		// corners along the way of tetrahedron k: 000, one axis, two axes, 111
		let mut v = [c; 4];
		for s in 0..3 {
			v[s + 1] = v[s];
			v[s + 1][KUHN[k][s]] += 1;
		}
		v
	};
	let odd = |k: usize| matches!(KUHN[k], [0, 2, 1] | [1, 0, 2] | [2, 1, 0]);
	let mut tets = Vec::new();
	let mut mass: Vec<(u32, f32)> = Vec::new();
	for i in (0..count).filter(|i| full[*i] > 0.0) {
		let c = glam::UVec3::new(i as u32 % dim.x, i as u32 / dim.x % dim.y, i as u32 / dim.x / dim.y);
		for k in 0..6 {
			let mut v = corner(c, k).map(&mut node);
			if odd(k) {
				v.swap(2, 3);
			}
			let vol = size * size * size / 6.0 * full[i];
			tets.push((v, vol));
			v.iter().for_each(|v| mass.push((*v, vol * density / 4.0)));
		}
	}
	let mut m4 = vec![0.0f32; nodes.len()];
	mass.iter().for_each(|(i, m)| m4[*i as usize] += m);
	let list: Vec<Tet> = tets
		.iter()
		.map(|(v, vol)| {
			let p = v.map(|v| nodes[v as usize]);
			Tet { v: *v, inv: Mat3::from_cols(p[1] - p[0], p[2] - p[0], p[3] - p[0]).inverse(), volume: *vol }
		})
		.collect();
	// large faces have no corners in their middle: points there, one per node near the surface, feel the floor as well
	let mut feel = x.to_vec();
	let have = crate::cells::Cells::new(x, size * 0.6);
	for n in &nodes {
		if let Some(h) = bvh.nearest(*n, size * 0.8) {
			let mut free = true;
			have.each(h.point, size * 0.6, |_, _, _| free = false);
			if free {
				feel.push(h.point);
			}
		}
	}
	let at: Vec<([u32; 4], [f32; 4])> = feel
		.iter()
		.enumerate()
		.filter_map(|(i, p)| {
			let c = cell_of(*p);
			// points added above may lie at an empty cell
			if i >= x.len() && full[of(c)] <= 0.0 {
				return None;
			}
			let f = (*p - start) / size - c.as_vec3();
			// the tetrahedron whose axes come in the order of the coordinates
			let mut o = [0usize, 1, 2];
			o.sort_by(|a, b| f[*b].total_cmp(&f[*a]).then(a.cmp(b)));
			let k = KUHN.iter().position(|k| *k == o).unwrap();
			Some((corner(c, k).map(|c| number[&c]), [1.0 - f[o[0]], f[o[0]] - f[o[1]], f[o[1]] - f[o[2]], f[o[2]]]))
		})
		.collect();
	let tied = Tied::new(at, nodes.len());
	let held: Vec<f32> = (0..nodes.len()).map(|i| tied.back.of(i).iter().filter(|b| b.1 > 0.02).map(|(s, _)| hold.get(*s as usize).copied().unwrap_or(0.0)).fold(0.0, f32::max)).collect();
	let corners: Vec<(u32, u32)> = tris.iter().enumerate().flat_map(|(i, t)| t.map(|v| (v, i as u32))).collect();
	let b = Build { tets: Colors::new(&list, nodes.len()), round: Near::new(tied.at.len(), &corners), volume: volume(x, &tris), tris, tied: Some(tied), rest: nodes.clone(), im: m4.iter().map(|m| 1.0 / m.max(1e-12)).collect(), hold: held, ..Default::default() };
	Ok((b, nodes))
}

struct Bends {
	body: Body,
	soft: bool,
	/// place of the input at the start, for solids: nodes follow what the mesh does as a whole
	start: Mat4,
	verts: usize,
}
fn cfg(s: &Set, soft: bool) -> Cfg {
	let shell = soft && s.s("method") == "shell";
	let over = |k: f32| if k > 0.0 { 1.0 / k } else { 1e12 };
	let mut c = Cfg {
		substeps: s.i("substeps").max(1) as usize,
		stretch: 0.0,
		squeeze: 1.0,
		shear: 0.0,
		bend: 0.0,
		mu: 1.0,
		lambda: 1.0,
		damping: s.f("damping"),
		bend_damping: 0.0,
		slow: s.f("slow"),
		pinned: s.b("pinned"),
		pull: s.f("pull"),
		pressure: s.f("pressure"),
		inflate: s.f("inflate"),
		sew: 0.0,
		air: s.f("air"),
		friction: s.f("friction"),
		gap: s.f("gap"),
		own: s.b("self_collision"),
		own_friction: 0.2,
		weights: Weights::of(s),
	};
	if soft {
		let (e, nu, t) = (s.f("stiffness"), s.f("squash"), s.f("shell"));
		c.mu = e / (2.0 * (1.0 + nu));
		c.lambda = e * nu.max(0.01) / ((1.0 + nu) * (1.0 - 2.0 * nu));
		c.stretch = over(e * t);
		c.shear = over(e * t / (2.0 * (1.0 + nu)));
		c.bend = over(e * t * t * t / (12.0 * (1.0 - nu * nu)));
		if shell {
			// here it is the time in which springs calm down
			c.damping *= 1e-3;
			c.bend_damping = c.damping;
		}
	} else {
		c.stretch = over(s.f("stretch"));
		c.squeeze = over(s.f("compression")).min(1e9);
		c.shear = over(s.f("shear"));
		c.bend = over(s.f("bend"));
		c.bend_damping = s.f("bend_damping");
		c.sew = if s.b("sewing") { s.f("sew_speed") } else { 0.0 };
		c.own_friction = s.f("self_friction");
	}
	c
}
/// Where the lattice of a solid is when its mesh only moved as a whole.
fn carried(b: &Body, start: Mat4, now: Mat4) -> Vec<Vec3> {
	let m = now * start.inverse();
	b.build.rest.iter().map(|p| m.transform_point3(*p)).collect()
}
fn make(step: &Step, soft: bool) -> Result<Box<dyn Solver>> {
	let s = step.set();
	let m = mesh_of(step)?;
	let x = placed(step, &m);
	let hold = holds(&m, &s.s("pin_group"));
	if !s.s("pin_group").is_empty() && m.group(&s.s("pin_group")).is_none() {
		bail!("no vertex group '{}'", s.s("pin_group"));
	}
	let t = step.matrix(step.object());
	let closed = m.edges.len() * 3 > 0 && {
		let mut n: FxHashMap<(u32, u32), u32> = Default::default();
		for f in 0..m.faces() {
			let v = m.face_verts(f);
			(0..v.len()).for_each(|k| { let (a, b) = (v[k], v[(k + 1) % v.len()]); *n.entry((a.min(b), a.max(b))).or_default() += 1 });
		}
		!n.is_empty() && n.values().all(|n| *n == 2)
	};
	let mut body = if soft && s.s("method") == "solid" && closed {
		let (b, nodes) = solid(&m, &x, &hold, s.i("resolution").max(1) as usize, s.f("density"))?;
		Body::new(b, nodes, Colors::default())
	} else {
		let mut rest = x.clone();
		if !soft && !s.s("rest_shape").is_empty() {
			let name = s.s("rest_shape");
			let own = step.doc().objects.get(step.object()).and_then(|o| o.data_id::<Mesh>()).and_then(|m| step.doc().meshes.get(m));
			match own.and_then(|m| m.shape_keys.iter().find(|k| k.name == name)).filter(|k| k.positions.len() == x.len()) {
				Some(k) => rest = k.positions.iter().map(|p| t.transform_point3(*p)).collect(),
				None => bail!("no shape key '{name}' with as many vertices as arrive here"),
			}
		}
		let w = Sheet { mass: if soft { s.f("density") * s.f("shell") } else { s.f("mass") }, shrink: if soft { 0.0 } else { s.f("shrink") }, sewing: !soft && s.b("sewing"), own: s.f("self_distance") };
		let (b, seams) = sheet(&m, &x, &rest, hold, &w);
		Body::new(b, x, seams)
	};
	body.col.update(step, step.object(), &s);
	Ok(Box::new(Bends { body, soft, start: t, verts: m.verts() }))
}
impl Solver for Bends {
	fn step(&mut self, step: &Step) -> Result<()> {
		let s = step.set();
		let c = cfg(&s, self.soft);
		let any = self.body.build.hold.iter().any(|h| *h > 0.0);
		let to = if !any || !c.pinned {
			None
		} else {
			let m = mesh_of(step)?;
			if m.verts() != self.verts {
				bail!("the mesh had {} vertices at the first frame and has {} now", self.verts, m.verts());
			}
			let x = placed(step, &m);
			Some(match &self.body.build.tied {
				None => x,
				Some(t) => {
					// inside there is nothing to follow: as a whole, plus what the nearest vertices do beyond that
					let mut all = carried(&self.body, self.start, step.matrix(step.object()));
					let bent = t.points(&all);
					for (i, p) in all.iter_mut().enumerate() {
						let (mut d, mut n) = (Vec3::ZERO, 0.0);
						for (s, b) in t.back.of(i).iter().filter(|s| (s.0 as usize) < self.verts) {
							d += (x[*s as usize] - bent[*s as usize]) * *b;
							n += *b;
						}
						if n > 0.0 {
							*p += d / n;
						}
					}
					all
				}
			})
		};
		self.body.col.update(step, step.object(), &s);
		let f = Fields::gather(step, &s);
		self.body.frame(step, &c, &f, to)
	}
	fn show(&self) -> Frame {
		let mut p = self.body.surface();
		p.truncate(self.verts);
		Frame::default().with("p", Col::V(p))
	}
	fn copy(&self) -> Box<dyn Solver> {
		Box::new(Bends { body: self.body.clone(), ..*self })
	}
	fn bytes(&self) -> usize {
		self.body.bytes()
	}
}
/// Vertices where a simulation put them.
pub fn positions(c: &ModCtx, m: &mut Mesh) -> Result<()> {
	let Some(v) = engine::shown(c.params) else { return Ok(()) };
	if let Some(e) = &v.error {
		bail!("{e}");
	}
	let Some(a) = &v.a else { return Ok(()) };
	let p = a.v("p");
	if p.len() != m.verts() {
		bail!("the simulation has {} vertices and the mesh {}; modifiers before it must not change their number", p.len(), m.verts());
	}
	let back = (c.world)(c.object).inverse();
	let b = v.b.as_ref().map(|b| b.v("p")).filter(|b| b.len() == p.len());
	m.positions = p.iter().enumerate().map(|(i, p)| back.transform_point3(b.map_or(*p, |b| p.lerp(b[i], v.k)))).collect::<Vec<_>>().into();
	m.attrs.remove(attr::NORMAL);
	Ok(())
}
pub fn init() {
	for (d, k) in [(cloth_def(), Kind { id: "cloth", make: |s| make(s, false), reads, looks: &[] }), (soft_def(), Kind { id: "soft_body", make: |s| make(s, true), reads, looks: &[] })] {
		r3d_geom::modifier::register(d, |c, g: Geometry| r3d_geom::modifier::on_mesh(g, |m| positions(c, m)));
		engine::register_kind(k);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn a_lattice_pushes_back_as_the_formula_says() {
		// a cube of a metre, pressed to 90 % in height with free sides kept: stress = (lambda + 2 mu) * strain for small ones
		let m = r3d_geom::prim::cube(1.0);
		let x = m.positions.to_vec();
		let (b, nodes) = solid(&m, &x, &[0.0; 8], 4, 1000.0).unwrap();
		let mass: f32 = b.im.iter().map(|w| 1.0 / w).sum();
		assert!((mass - 1000.0).abs() < 1.0, "{mass} kg");
		assert!((b.tets.items.iter().map(|t| t.volume).sum::<f32>() - 1.0).abs() < 1e-3);
		let (mu, lambda, h) = (1e4f32, 1e5f32, 1e-3f32);
		let old: Vec<Vec3> = nodes.iter().map(|p| *p * Vec3::new(1.0, 1.0, 0.99)).collect();
		let mut x = old.clone();
		pbd::tets(&b.tets, &mut x, &old, &b.im, h, mu, lambda, 0.0);
		// force on the upper face, from what its nodes were moved
		let f: f32 = (0..nodes.len()).filter(|i| nodes[*i].z > 0.499).map(|i| (x[i] - old[i]).z / h / h / b.im[i]).sum();
		let want = (lambda + 2.0 * mu) * 0.01;
		assert!((f / want - 1.0).abs() < 0.12, "{f} N instead of {want}");
	}
}
