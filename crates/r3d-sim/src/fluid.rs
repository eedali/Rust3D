//! Fluids: what is set, the box they live in, what feeds them and what stands in their way. `gas` and `liquid` do the rest.
//!
//! The mesh that carries the modifier is the box. It may be turned and may move; what is inside goes along with it.
//! Everything in here counts in cells of that box, velocities are in cells per second.
use crate::collide::{self, Collider, Colliders, Pose, split};
use crate::engine::{self, Kind, Set, Solver, Step};
use crate::forces::{self, Fields, Weights};
use crate::grid::{Dim, Faces, most};
use crate::p;
use anyhow::{Result, bail};
use glam::{IVec3, Mat3, Mat4, Vec3};
use r3d_core::defs::{Def, PropDef};
use r3d_core::{Document, Id, Modifier, Object};
use r3d_geom::modifier::{Geometry, ModCtx};
use r3d_geom::noise;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::sync::Arc;

pub fn def() -> Def {
	Def::new("fluid", "Fluid", r3d_eval::PHYSICS)
		.desc("Smoke, fire or liquid inside the box of this mesh. Objects with Flow feed it, objects with Collision stand in its way")
		.props([
			PropDef::choice("type", &["gas", "liquid"]).desc("Gas is smoke and fire"),
			p("resolution", 64).range(4.0, 1000.0).desc("Cells along the longest side of the box. Twice as many take about ten times as long"),
			p("substeps", 1).range(1.0, 100.0).desc("Fewest steps per frame"),
			p("cfl", 3.0).range(0.25, 20.0).label("Cells per Step").desc("Nothing crosses more cells than this in one step; less is more exact and slower"),
			PropDef::choice("walls", &["auto", "all", "none", "floor", "open_top"]).desc("Closed sides of the box. auto: all for liquid, none for gas"),
		])
		.props([
			p("rise", 0.1).desc("How much lighter smoke of density 1 is than air, as a share of gravity; below 0 it falls").show_if("type=gas"),
			p("heat_rise", 0.5).desc("How much lighter gas of heat 1 is than air, as a share of gravity").show_if("type=gas"),
			p("vorticity", 0.1).min(0.0).desc("Keeps small swirls alive that the grid would swallow").show_if("type=gas"),
			p("dissolve", 0.0).min(0.0).unit("time").desc("Seconds until smoke has thinned to a third; 0 = it stays").show_if("type=gas"),
			p("cooling", 0.3).min(0.0).desc("Share of the heat lost per second").show_if("type=gas"),
			p("burn_rate", 1.5).min(0.0).desc("Fuel that burns per second").show_if("type=gas"),
			p("flame_life", 0.35).min(0.01).unit("time").desc("Seconds a flame lasts after its fuel is gone").show_if("type=gas"),
			p("flame_smoke", 0.6).min(0.0).desc("Smoke that one unit of fuel leaves").show_if("type=gas"),
			p("flame_heat", 2.0).min(0.0).desc("Heat where it burns").show_if("type=gas"),
			p("flame_vorticity", 0.5).min(0.0).desc("Extra swirl in flames").show_if("type=gas"),
			p("expansion", 0.5).min(0.0).desc("How much the gas grows where fuel burns: explosions 5 and more").show_if("type=gas"),
			p("ignition", 1200.0).min(0.0).unit("temperature").desc("Temperature of the weakest flame, for the renderer").show_if("type=gas"),
			p("hottest", 2200.0).min(0.0).unit("temperature").desc("Temperature of the strongest flame, for the renderer").show_if("type=gas"),
			p("detail", 1).range(1.0, 6.0).desc("Smoke and flames on a grid this many times finer, with swirls added that fit the motion; 1 = off").show_if("type=gas"),
			p("detail_strength", 1.0).min(0.0).show_if("type=gas"),
			p("keep_velocity", true).desc("Store the velocities too, as the grid `velocity`").show_if("type=gas"),
			p("limit", 0.001).min(0.0).desc("Thinner smoke than this counts as none; the grid only covers the rest").show_if("type=gas"),
		])
		.props([
			p("splash", 0.95).range(0.0, 1.0).desc("Share of the motion that drops keep for themselves: 1 lively and noisy, 0 calm").show_if("type=liquid"),
			p("viscosity", 0.0).min(0.0).desc("Thickness in m²/s: water 0.000001, oil 0.0001, honey 0.005, lava 0.1").show_if("type=liquid"),
			p("fill", 2).range(1.0, 4.0).desc("Drops along the side of a cell").show_if("type=liquid"),
			PropDef::choice("show", &["surface", "points", "both"]).show_if("type=liquid"),
			p("mesh_detail", 2).range(1.0, 4.0).desc("Cells of the surface along the side of a cell").show_if("type=liquid"),
			p("mesh_radius", 1.0).range(0.5, 3.0).desc("Size of a drop where it is alone").show_if("type=liquid"),
			p("mesh_smooth", 3).range(0.0, 50.0).show_if("type=liquid"),
			p("foam", 0.0).min(0.0).desc("How easily spray, foam and bubbles come up, as points; 0 = none").show_if("type=liquid"),
			p("foam_life", 2.0).min(0.0).unit("time").show_if("type=liquid&foam!=0"),
		])
		.props(collide::props())
		.props(forces::weights())
		.props(crate::cloth::span())
}
pub fn flow_def() -> Def {
	Def::new("flow", "Fluid Flow", "flow").desc("Smoke, fire or liquid comes out of this object, or goes into it. The box is an object with the Fluid modifier").props([
		PropDef::choice("type", &["smoke", "fire", "both", "liquid", "drain"]).desc("both: burning fuel and smoke. drain: takes away what touches it"),
		PropDef::choice("when", &["always", "start"]).desc("Feeds all the time, or is there once at the first frame"),
		p("flowing", true).desc("Key it to stop and start"),
		p("density", 1.0).min(0.0).desc("Density of the smoke").show_if("type=smoke|both"),
		p("heat", 1.0).desc("Heat of the smoke: 1 is about 300 degrees above the air").show_if("type=smoke|both"),
		p("fuel", 1.0).min(0.0).desc("Fuel; more burns longer and higher").show_if("type=fire|both"),
		p("skin", 0.0).min(0.0).unit("length").desc("Feed only this near to the surface; 0 = everywhere inside. Open meshes always feed from the surface"),
		PropDef::new("velocity", Vec3::ZERO).desc("Speed at which it comes out, in the world"),
		p("normal_speed", 0.0).desc("Speed away from the surface"),
		p("inherit", 1.0).desc("Share of the motion of the object that it takes along"),
		p("noise", 0.0).range(0.0, 1.0).desc("Breaks up what comes out").show_if("type=smoke|both|fire"),
		p("noise_size", 0.1).min(0.0001).unit("length").show_if("type=smoke|both|fire"),
	])
}
pub fn init() {
	r3d_core::defs::register(r3d_core::defs::DefKind::Physics, flow_def());
	r3d_geom::modifier::register(def(), show);
	engine::register_kind(Kind { id: "fluid", make, reads, looks: &["ignition", "hottest"] });
}

pub fn flows(doc: &Document) -> Vec<Id<Object>> {
	doc.scene_objects(doc.scene).into_iter().filter(|o| doc.objects.get(*o).is_some_and(|o| o.physics.iter().any(|p| p.kind == "flow" && p.show_viewport))).collect()
}
fn reads(doc: &Document, own: Id<Object>, m: &Modifier) -> Vec<Id<Object>> {
	let mut l = crate::cloth::reads(doc, own, m);
	l.extend(flows(doc).into_iter().filter(|o| *o != own));
	l
}
fn make(step: &Step) -> Result<Box<dyn Solver>> {
	let s = step.set();
	match s.s("type").as_str() {
		"liquid" => crate::liquid::make(step),
		_ => crate::gas::make(step),
	}
}
fn show(c: &ModCtx, g: Geometry) -> Result<Geometry> {
	let Some(view) = engine::shown(c.params) else { return Ok(g) };
	if let Some(e) = &view.error {
		bail!("{e}");
	}
	match c.s("type").as_str() {
		"liquid" => crate::liquid::show(c, &view, g),
		_ => crate::gas::show(c, &view, g),
	}
}

/// The whole box: where it is, and how large a cell is.
#[derive(Clone, Debug)]
pub struct Tank {
	/// lowest corner in the frame of the object, in metres
	pub lo: Vec3,
	/// side of a cell in metres
	pub h: f32,
	pub n: IVec3,
	/// closed sides: lower x, upper x, lower y ...
	pub wall: [bool; 6],
	pub from: Pose,
	pub to: Pose,
	/// metres in the frame of the object to the space of its mesh
	pub back: Mat3,
}
impl Tank {
	pub fn new(step: &Step, s: &Set) -> Result<Tank> {
		let g = step.input();
		let Some((a, b)) = g.mesh.as_ref().and_then(|m| m.bounds()) else { bail!("needs a mesh: the box in which the fluid is worked out") };
		let (pose, size) = split(step.matrix(step.object()));
		let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
		for i in 0..8 {
			let q = size * Vec3::new(if i & 1 > 0 { a.x } else { b.x }, if i & 2 > 0 { a.y } else { b.y }, if i & 4 > 0 { a.z } else { b.z });
			(lo, hi) = (lo.min(q), hi.max(q));
		}
		let h = (hi - lo).max_element() / s.i("resolution").max(4) as f32;
		if h <= 0.0 || h.is_nan() || (hi - lo).min_element() <= h * 0.5 {
			bail!("the box is flat: it needs a size along all three axes");
		}
		let n = ((hi - lo) / h - 1e-3).ceil().as_ivec3().max(IVec3::ONE);
		if n.as_dvec3().element_product() > 1.2e9 || n.max_element() + 3 > crate::grid::LONGEST as i32 {
			bail!("{} x {} x {} cells are too many; take a lower resolution", n.x, n.y, n.z);
		}
		let wall = match (s.s("walls").as_str(), s.s("type").as_str()) {
			("all", _) | ("auto", "liquid") => [true; 6],
			("floor", _) => [false, false, false, false, true, false],
			("open_top", _) => [true, true, true, true, true, false],
			_ => [false; 6],
		};
		Ok(Tank { lo, h, n, wall, from: pose, to: pose, back: size.inverse() })
	}
	/// Where the object is at this frame. Its size and shape stay as they were.
	pub fn follow(&mut self, step: &Step) {
		self.from = self.to;
		self.to = split(step.matrix(step.object())).0;
	}
	pub fn pose(&self, k: f32) -> Pose {
		if k >= 1.0 { self.to } else { self.from.mix(&self.to, k) }
	}
	/// Cells of the whole box to the space of the mesh.
	pub fn out(&self) -> Mat4 {
		Mat4::from_mat3(self.back) * Mat4::from_translation(self.lo) * Mat4::from_scale(Vec3::splat(self.h))
	}
}
/// The part of the tank that is worked on. Its first cell inside the border is cell `lo` of the tank.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Part {
	pub lo: IVec3,
	pub d: Dim,
}
impl Part {
	pub fn new(lo: IVec3, hi: IVec3) -> Part {
		let n = (hi - lo).max(IVec3::ONE);
		Part { lo, d: Dim([n.x as usize + 2, n.y as usize + 2, n.z as usize + 2]) }
	}
	pub fn hi(&self) -> IVec3 {
		self.lo + self.size()
	}
	pub fn size(&self) -> IVec3 {
		IVec3::new(self.d.0[0] as i32 - 2, self.d.0[1] as i32 - 2, self.d.0[2] as i32 - 2)
	}
	/// Which of its sides are closed sides of the tank?
	pub fn walls(&self, t: &Tank) -> [bool; 6] {
		let (lo, hi) = (self.lo, self.hi());
		[0, 1, 2, 3, 4, 5].map(|i| t.wall[i] && if i % 2 == 0 { lo[i / 2] <= 0 } else { hi[i / 2] >= t.n[i / 2] })
	}
	/// Take values over from another part; what was not there is `0`.
	pub fn take(&self, from: &Part, a: &[f32]) -> Vec<f32> {
		let off = self.lo - from.lo;
		let mut v = vec![0.0; self.d.len()];
		let (nx, fx) = (self.d.0[0] as i32, from.d.0[0] as i32);
		// x of both: self x + off = from x
		let (x0, x1) = (0.max(-off.x), nx.min(fx - off.x));
		if x1 <= x0 {
			return v;
		}
		let s = self.d.slice();
		v.par_chunks_mut(s).enumerate().for_each(|(z, out)| {
			let fz = z as i32 + off.z;
			if fz < 0 || fz >= from.d.0[2] as i32 {
				return;
			}
			for y in 0..self.d.0[1] {
				let fy = y as i32 + off.y;
				if fy < 0 || fy >= from.d.0[1] as i32 {
					continue;
				}
				let i = from.d.at((x0 + off.x) as usize, fy as usize, fz as usize);
				let o = y * nx as usize;
				out[o + x0 as usize..o + x1 as usize].copy_from_slice(&a[i..i + (x1 - x0) as usize]);
			}
		});
		v
	}
	/// Place in the world to place in this part, counted in cells, border included.
	pub fn inward(&self, t: &Tank, k: f32) -> impl Fn(Vec3) -> Vec3 + Sync + use<> {
		let (pose, lo, h, off) = (t.pose(k), t.lo, 1.0 / t.h, Vec3::ONE - self.lo.as_vec3());
		move |p| (pose.back(p) - lo) * h + off
	}
	pub fn outward(&self, t: &Tank, k: f32) -> impl Fn(Vec3) -> Vec3 + Sync + use<> {
		let (pose, lo, h, off) = (t.pose(k), t.lo, t.h, Vec3::ONE - self.lo.as_vec3());
		move |p| pose.apply((p - off) * h + lo)
	}
}

/// Signed distance to a shape at the lower corners of the cells, in cells, up to a few cells away; negative inside. Sheets
/// without an inside are as thick as a cell.
fn distance(c: &Collider, t: &Tank, part: &Part, k: f32, dist: &mut [f32], mut speed: Option<&mut Vec<Vec3>>, per: f32) {
	const REACH: f32 = 2.5;
	let d = part.d;
	let (a, b) = span(c, t, part, k);
	let a = (a - REACH).floor().max(Vec3::ZERO).as_uvec3();
	let b = (b + REACH + 1.0).ceil().clamp(Vec3::ZERO, d.vec()).as_uvec3();
	if a.cmpge(b).any() {
		return;
	}
	let pose = c.pose(k);
	let outward = part.outward(t, k);
	let turn = t.pose(k).r.conjugate();
	let sheet = !c.closed();
	let slice = d.slice();
	let work = |z: usize, s: &mut [f32], mut v: Option<&mut [Vec3]>| {
		if z < a.z as usize || z >= b.z as usize {
			return;
		}
		for y in a.y as usize..b.y as usize {
			// too far from the surface to have crossed it since the last cell: still on that side
			let mut inside: Option<bool> = None;
			for x in a.x as usize..b.x as usize {
				let i = x + y * d.0[0];
				let p = outward(Vec3::new(x as f32, y as f32, z as f32));
				let Some(h) = c.contact(p, k, REACH * t.h) else {
					if !sheet && *inside.get_or_insert_with(|| c.bvh().inside(pose.back(p))) {
						s[i] = s[i].min(-REACH);
						if let Some(v) = &mut v {
							v[i] = turn * (pose.apply(pose.back(p)) - c.pose(0.0).apply(pose.back(p))) * (per / (t.h * k.max(1e-6)));
						}
					}
					continue;
				};
				inside = Some(h.dist < 0.0);
				let mut l = h.dist / t.h;
				if sheet {
					l = l.abs() - (c.thickness / t.h).max(0.75);
				}
				if l < s[i] {
					s[i] = l;
					if let Some(v) = &mut v {
						v[i] = turn * h.moved * (per / t.h);
					}
				}
			}
		}
	};
	match &mut speed {
		Some(v) => dist.par_chunks_mut(slice).zip(v.par_chunks_mut(slice)).enumerate().for_each(|(z, (s, v))| work(z, s, Some(v))),
		None => dist.par_chunks_mut(slice).enumerate().for_each(|(z, s)| work(z, s, None)),
	}
}
pub const FAR: f32 = 1e3;
/// Box around a shape, in cells of a part.
fn span(c: &Collider, t: &Tank, part: &Part, k: f32) -> (Vec3, Vec3) {
	let (lo, hi) = c.bounds(k);
	let inward = part.inward(t, k);
	(0..8).map(|i| inward(Vec3::new(if i & 1 > 0 { lo.x } else { hi.x }, if i & 2 > 0 { lo.y } else { hi.y }, if i & 4 > 0 { lo.z } else { hi.z }))).fold((Vec3::MAX, Vec3::MIN), |m, q| (m.0.min(q), m.1.max(q)))
}

/// What stands in the way: the open share of every face, and how fast walls move.
#[derive(Clone, Default)]
pub struct Solids {
	pub part: Part,
	/// distance at the corners; empty when there is nothing
	pub dist: Arc<Vec<f32>>,
	pub speed: Arc<Vec<Vec3>>,
	pub open: Arc<Faces>,
	k: f32,
	fresh: bool,
}
impl Solids {
	/// Call at the start of a frame, when objects may have moved.
	pub fn stale(&mut self) {
		self.fresh = false;
	}
	pub fn update(&mut self, col: &Colliders, t: &Tank, part: &Part, k: f32, per: f32) {
		let still = !col.list.iter().any(|c| c.moves()) && t.from.t == t.to.t && t.from.r == t.to.r;
		if self.fresh && self.part == *part && (still || self.k == k) {
			return;
		}
		(self.part, self.k, self.fresh) = (*part, k, true);
		let d = part.d;
		let (mut dist, mut speed) = (Vec::new(), Vec::new());
		if !col.is_empty() {
			dist = vec![FAR; d.len()];
			if !still {
				speed = vec![Vec3::ZERO; d.len()];
			}
			for c in &col.list {
				distance(c, t, part, k, &mut dist, (!still).then_some(&mut speed), per);
			}
		}
		let wall = part.walls(t);
		let s = d.steps();
		let open = [0, 1, 2].map(|a| {
			let (u, v) = (s[(a + 1) % 3], s[(a + 2) % 3]);
			let n = d.0[a];
			d.fill(|x, y, z| {
				let c = [x, y, z];
				if (0..3).any(|b| b != a && (c[b] == 0 || c[b] + 1 == d.0[b])) || c[a] == 0 || (c[a] == 1 && wall[a * 2]) || (c[a] + 1 == n && wall[a * 2 + 1]) {
					return 0.0;
				}
				if dist.is_empty() {
					return 1.0;
				}
				let i = d.at(x, y, z);
				let q = [dist[i], dist[i + u], dist[i + v], dist[i + u + v]];
				let (lo, hi) = q.iter().fold((f32::MAX, f32::MIN), |m, x| (m.0.min(*x), m.1.max(*x)));
				if lo >= 0.0 {
					1.0
				} else if hi <= 0.0 {
					0.0
				} else {
					// slivers only make the pressure hard to find
					let w = hi / (hi - lo);
					if w < 0.03 { 0.0 } else { w }
				}
			})
		});
		(self.dist, self.speed, self.open) = (Arc::new(dist), Arc::new(speed), Arc::new(open));
	}
	/// Distance at any place, in cells.
	pub fn at(&self, p: Vec3) -> f32 {
		if self.dist.is_empty() { FAR } else { crate::grid::tri(&self.dist, &self.part.d, p) }
	}
	/// The way from `p` along `b` as far as nothing stands in it.
	pub fn way(&self, p: Vec3, b: Vec3) -> Vec3 {
		let start = self.at(p);
		let long = b.length();
		if start <= 0.0 || start > long + 1.0 {
			return b;
		}
		let n = (long * 2.0).ceil();
		let mut was = start;
		for i in 1..=n as u32 {
			let now = self.at(p + b * (i as f32 / n));
			if now < 0.0 {
				return b * ((i as f32 - 1.0 + was / (was - now)) / n);
			}
			was = now;
		}
		b
	}
	/// Speed of the wall at a face.
	pub fn wall(&self, a: usize, i: usize) -> f32 {
		if self.speed.is_empty() {
			return 0.0;
		}
		let s = self.part.d.steps();
		let (u, v) = (s[(a + 1) % 3], s[(a + 2) % 3]);
		(self.speed[i][a] + self.speed[i + u][a] + self.speed[i + v][a] + self.speed[i + u + v][a]) * 0.25
	}
}

/// Something that feeds or drains.
#[derive(Clone)]
pub struct Source {
	pub id: Id<Object>,
	pub kind: SourceKind,
	pub start_only: bool,
	pub on: bool,
	pub density: f32,
	pub heat: f32,
	pub fuel: f32,
	skin: f32,
	pub velocity: Vec3,
	pub normal_speed: f32,
	pub inherit: f32,
	noise: f32,
	noise_size: f32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
	Gas,
	Liquid,
	Drain,
}
pub fn sources(doc: &Document, own: Id<Object>, liquid: bool) -> Vec<Source> {
	let mut l = Vec::new();
	for id in flows(doc).into_iter().filter(|o| *o != own) {
		for e in doc.objects.get(id).unwrap().physics.iter().filter(|p| p.kind == "flow" && p.show_viewport) {
			let Some(s) = Set::physics(e) else { continue };
			let t = s.s("type");
			let kind = match t.as_str() {
				"liquid" => SourceKind::Liquid,
				"drain" => SourceKind::Drain,
				_ => SourceKind::Gas,
			};
			if kind != SourceKind::Drain && liquid != (kind == SourceKind::Liquid) {
				continue;
			}
			let smoke = t != "fire";
			l.push(Source {
				id,
				kind,
				start_only: s.s("when") == "start",
				on: s.b("flowing"),
				density: if smoke { s.f("density") } else { 0.0 },
				heat: if smoke { s.f("heat") } else { 0.0 },
				fuel: if matches!(t.as_str(), "fire" | "both") { s.f("fuel") } else { 0.0 },
				skin: s.f("skin"),
				velocity: s.v3("velocity"),
				normal_speed: s.f("normal_speed"),
				inherit: s.f("inherit"),
				noise: s.f("noise"),
				noise_size: s.f("noise_size").max(1e-4),
			});
		}
	}
	l
}
/// Which cells a source covers, and how much of each.
#[derive(Clone, Default)]
pub struct Cover {
	pub cells: Vec<(u32, f32)>,
	/// velocity in cells per second
	pub speed: Vec<Vec3>,
}
/// Sources and their covers; those that stand still are looked at once.
#[derive(Clone, Default)]
pub struct Feeds {
	pub list: Vec<Source>,
	pub shapes: Colliders,
	covers: FxHashMap<(Id<Object>, usize, Part), Arc<Cover>>,
}
impl Feeds {
	pub fn update(&mut self, step: &Step, liquid: bool) {
		self.list = sources(step.doc(), step.object(), liquid);
		let mut ids: Vec<_> = self.list.iter().map(|s| s.id).collect();
		ids.sort();
		ids.dedup();
		self.shapes.update_list(step, ids, None);
		// settings may be animated
		self.covers.clear();
	}
	/// `fine`: cells of the part are this many times smaller than those of the tank.
	pub fn cover(&mut self, i: usize, t: &Tank, part: &Part, k: f32, fine: usize, time: f32, per: f32) -> Option<Arc<Cover>> {
		let s = &self.list[i];
		let c = self.shapes.list.iter().find(|c| c.id == s.id)?;
		let moving = c.moves() || s.noise > 0.0 || t.from.t != t.to.t || t.from.r != t.to.r;
		let key = (s.id, i * 8 + fine, *part);
		if !moving && let Some(c) = self.covers.get(&key) {
			return Some(c.clone());
		}
		let mut f = t.clone();
		f.h /= fine as f32;
		// only the cells round it
		let (a, b) = span(c, &f, part, k);
		let a = (a.floor().as_ivec3() - 2).max(IVec3::ONE);
		let b = (b.ceil().as_ivec3() + 2).min(part.size() + 1);
		if a.cmpge(b).any() {
			return Some(Arc::default());
		}
		let whole = part.d;
		let at = a - 1;
		let part = Part::new(part.lo + a - 1, part.lo + b - 1);
		let d = part.d;
		let mut dist = vec![FAR; d.len()];
		let mut speed = vec![Vec3::ZERO; d.len()];
		distance(c, &f, &part, k, &mut dist, Some(&mut speed), per);
		let outward = part.outward(&f, k);
		let turn = f.pose(k).r.conjugate();
		let (sy, sz) = (d.0[0], d.slice());
		let own = turn * s.velocity / f.h;
		let slices: Vec<Vec<(u32, f32, Vec3)>> = (1..d.0[2] - 1)
			.into_par_iter()
			.map(|z| {
				let mut l = Vec::new();
				for y in 1..d.0[1] - 1 {
					for x in 1..d.0[0] - 1 {
						let i = d.at(x, y, z);
						let q = [i, i + 1, i + sy, i + sy + 1, i + sz, i + sz + 1, i + sz + sy, i + sz + sy + 1].map(|i| dist[i]);
						let m = q.iter().sum::<f32>() / 8.0;
						if m >= 0.87 {
							continue;
						}
						let mut w = (0.5 - m).clamp(0.0, 1.0);
						if s.skin > 0.0 {
							w *= (0.5 + m + (s.skin / f.h).max(1.0)).clamp(0.0, 1.0);
						}
						if s.noise > 0.0 {
							let p = outward(Vec3::new(x as f32, y as f32, z as f32) + 0.5) / s.noise_size;
							w *= (1.0 - s.noise + s.noise * (noise::clouds(p + Vec3::new(0.0, 0.0, time * 1.7), 2) * 2.0 + 0.5)).clamp(0.0, 1.0);
						}
						if w <= 0.0 {
							continue;
						}
						let mut v = speed[i] * s.inherit + own;
						if s.normal_speed != 0.0 {
							let g = Vec3::new(q[1] - q[0] + q[3] - q[2] + q[5] - q[4] + q[7] - q[6], q[2] - q[0] + q[3] - q[1] + q[6] - q[4] + q[7] - q[5], q[4] - q[0] + q[5] - q[1] + q[6] - q[2] + q[7] - q[3]);
							v += g.normalize_or_zero() * (s.normal_speed / f.h);
						}
						l.push((whole.at(x + at.x as usize, y + at.y as usize, z + at.z as usize) as u32, w, v));
					}
				}
				l
			})
			.collect();
		let l = slices.concat();
		let c = Arc::new(Cover { cells: l.iter().map(|l| (l.0, l.1)).collect(), speed: l.iter().map(|l| l.2).collect() });
		if !moving {
			self.covers.insert(key, c.clone());
		}
		Some(c)
	}
	/// Cells of the tank that sources touch.
	pub fn reach(&self, t: &Tank, k: f32, want: impl Fn(&Source) -> bool) -> Option<(IVec3, IVec3)> {
		let whole = Part { lo: IVec3::ONE, d: Dim([1; 3]) };
		let mut out: Option<(IVec3, IVec3)> = None;
		for s in self.list.iter().filter(|s| want(s)) {
			let Some(c) = self.shapes.list.iter().find(|c| c.id == s.id) else { continue };
			let (a, b) = span(c, t, &whole, k);
			let (a, b) = (a.floor().as_ivec3() - 1, b.ceil().as_ivec3() + 1);
			out = Some(out.map_or((a, b), |o| (o.0.min(a), o.1.max(b))));
		}
		out.map(|(a, b)| (a.clamp(IVec3::ZERO, t.n), b.clamp(IVec3::ZERO, t.n))).filter(|(a, b)| a.cmplt(*b).all())
	}
}

/// Force fields on a coarse net of points: they are smooth, and dear.
pub struct Pushes {
	d: Dim,
	step: usize,
	/// acceleration, and speed of the air, in cells
	acc: Vec<Vec3>,
	air: Vec<Vec3>,
	pub windy: bool,
}
impl Pushes {
	pub fn new(f: &Fields, w: &Weights, t: &Tank, part: &Part, k: f32, dt: f32, speed: impl Fn(Vec3) -> Vec3 + Sync) -> Option<Pushes> {
		if f.is_empty() {
			return None;
		}
		let step = 4;
		let d = Dim(part.d.0.map(|n| n.div_ceil(step) + 1));
		let outward = part.outward(t, k);
		let pose = t.pose(k);
		let l = d.fill(|x, y, z| {
			let q = Vec3::new(x as f32, y as f32, z as f32) * step as f32;
			let v = pose.r * speed(q) * t.h;
			let p = f.at(outward(q), v, k * dt, w);
			let r = pose.r.conjugate();
			(r * p.acc / t.h, r * p.air / t.h, p.windy)
		});
		Some(Pushes { d, step, windy: l.iter().any(|l| l.2), acc: l.iter().map(|l| l.0).collect(), air: l.iter().map(|l| l.1).collect() })
	}
	/// Acceleration and air speed at a place, in cells.
	pub fn at(&self, p: Vec3) -> (Vec3, Vec3) {
		let (i, f) = crate::grid::place(&self.d, p / self.step as f32);
		let (sy, sz) = (self.d.0[0], self.d.slice());
		let g = |a: &[Vec3]| {
			let c = [a[i], a[i + 1], a[i + sy], a[i + sy + 1], a[i + sz], a[i + sz + 1], a[i + sz + sy], a[i + sz + sy + 1]];
			let x = [c[0].lerp(c[1], f.x), c[2].lerp(c[3], f.x), c[4].lerp(c[5], f.x), c[6].lerp(c[7], f.x)];
			x[0].lerp(x[1], f.y).lerp(x[2].lerp(x[3], f.y), f.z)
		};
		(g(&self.acc), g(&self.air))
	}
}
/// How a frame is cut into steps: each no longer than what may be crossed in it.
pub struct Steps {
	k: f32,
	least: usize,
	dt: f32,
	cfl: f32,
	count: usize,
}
impl Steps {
	pub fn new(s: &Set, dt: f32) -> Steps {
		Steps { k: 0.0, least: s.i("substeps").max(1) as usize, dt, cfl: s.f("cfl").max(0.1), count: 0 }
	}
	/// Next piece of the frame, as shares of it.
	pub fn next(&mut self, u: &Faces, extra: f32) -> Option<(f32, f32)> {
		if self.k >= 1.0 || self.dt <= 0.0 {
			return None;
		}
		let v = u.iter().map(|u| most(u)).fold(0.0, f32::max) + extra;
		let rest = 1.0 - self.k;
		// 60 steps are the end: a fluid that is that fast will not look better
		let most = (self.cfl / (v * self.dt).max(1e-9)).min(1.0 / self.least as f32).max(1.0 / 60.0);
		let n = (rest / most - 1e-3).ceil().max(1.0);
		let a = self.k;
		self.k = if n <= 1.0 { 1.0 } else { a + rest / n };
		self.count += 1;
		Some((a, self.k))
	}
}
