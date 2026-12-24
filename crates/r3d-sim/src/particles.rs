//! Particles from the surface, the corners or the inside of a mesh: they fly, collide, flock, leave trails, and carry
//! copies of objects.
//!
//! When and where a particle is born, how long it lives and how large it is follow from its number alone. So a frame
//! needs to keep only places and speeds, and nothing depends on who was born with whom.
use crate::cells::Cells;
use crate::cloth::span;
use crate::collide::{self, Colliders};
use crate::engine::{self, Kind, Set, Solver, Step};
use crate::forces::{self, Fields, Weights};
use crate::frame::{Col, Frame};
use crate::sum::Sum;
use crate::{p, rnd};
use anyhow::{Result, bail};
use glam::{Mat3, Mat4, Quat, Vec3};
use half::f16;
use r3d_core::defs::{Def, PropDef};
use r3d_core::{AttrData, Collection, DataKind, Document, Domain, Hair, Id, Mesh, Modifier, Object, attr};
use r3d_eval::VELOCITY;
use r3d_geom::bvh::Tris;
use r3d_geom::modifier::{Geometry, ModCtx, Placed, Source};
use rayon::prelude::*;
use std::borrow::Cow;
use std::sync::Arc;

const PART: usize = 1024;

pub fn def() -> Def {
	Def::new("particles", "Particles", r3d_eval::PHYSICS)
		.desc("Sends particles out of the mesh: sparks, rain, dust, debris, swarms")
		.props([
			p("count", 1000).range(0.0, 20_000_000.0).desc("Particles in all"),
			p("seed", 0),
			p("emit_start", 1).desc("Frame at which the first one is born"),
			p("emit_end", 100).desc("Frame at which the last one is born; the same as the first: all at once"),
			p("life", 2.0).min(0.0).desc("Seconds a particle lives; 0 = for ever"),
			p("life_random", 0.0).range(0.0, 1.0).desc("Share of the life that chance takes away"),
			PropDef::choice("emit_from", &["faces", "vertices", "volume"]),
			p("density_group", "").desc("Vertex group: more particles where the weight is larger"),
			p("normal_speed", 1.0).desc("Speed at birth along the normal, m/s"),
			p("tangent_speed", 0.0).desc("Speed at birth along the surface, in a chance direction"),
			p("speed", Vec3::ZERO).desc("Speed at birth along the axes of the world"),
			p("speed_random", 0.2).min(0.0).desc("Speed at birth in any direction"),
			p("inherit", 0.0).desc("Share of the speed of the emitter"),
			PropDef::choice("motion", &["fly", "flock", "still"]).desc("Fly like thrown things, move like a swarm, or stay where they are born and move with the emitter"),
			p("mass", 0.01).min(1e-6).desc("Kilograms; heavier ones mind the air less"),
			p("drag", 0.0).min(0.0).desc("How much still or moving air holds them, for their size"),
			p("slow", 0.0).min(0.0).desc("Share of the speed lost per second"),
			p("jitter", 0.0).min(0.0).desc("Random pushes, m/s²"),
			p("substeps", 2).range(1.0, 100.0).desc("Steps per frame; more for fast ones that collide"),
			p("push", false).desc("Particles do not overlap: they push each other away"),
			// swarm
			p("sight", 1.0).min(0.001).unit("length").desc("How far one sees").show_if("motion=flock"),
			p("max_speed", 4.0).min(0.0).show_if("motion=flock"),
			p("separation", 1.0).min(0.0).desc("Keep a distance").show_if("motion=flock"),
			p("alignment", 1.0).min(0.0).desc("Fly like the neighbours").show_if("motion=flock"),
			p("cohesion", 1.0).min(0.0).desc("Stay with the neighbours").show_if("motion=flock"),
			p("wander", 0.5).min(0.0).show_if("motion=flock"),
			PropDef::reference("goal", DataKind::Object).desc("Fly towards this object").show_if("motion=flock"),
			p("goal_strength", 1.0).min(0.0).show_if("motion=flock"),
			PropDef::reference("fear", DataKind::Object).desc("Fly away from this object").show_if("motion=flock"),
			p("fear_distance", 3.0).min(0.0).unit("length").show_if("motion=flock"),
		])
		.props([
			PropDef::choice("show", &["points", "object", "collection", "trails", "nothing"]).label("Show as"),
			PropDef::reference("object", DataKind::Object).show_if("show=object"),
			PropDef::reference("collection", DataKind::Collection).desc("Each particle shows one of its objects").show_if("show=collection"),
			p("merge", false).desc("Put all copies into one mesh. Costs memory, but then each blurs with its own motion").show_if("show=object|collection"),
			p("size", 0.03).min(0.0).unit("length").desc("Radius of points and trails, and the room each keeps when it collides"),
			p("scale", 1.0).min(0.0).desc("Size of the copies").show_if("show=object|collection"),
			p("size_random", 0.0).range(0.0, 1.0).desc("Share of the size that chance takes away"),
			p("size_birth", 1.0).min(0.0).desc("Size at birth, as a share"),
			p("size_death", 1.0).min(0.0).desc("Size at the end of life, as a share"),
			PropDef::choice("turn", &["none", "random", "normal", "velocity"]).desc("Rotation at birth: none, any, along the normal; or always along the way it flies"),
			p("spin", 0.0).desc("Turns per second"),
			p("spin_random", 0.0).range(0.0, 1.0),
			p("trail", 0.5).min(0.0).desc("Seconds of its way that a trail shows").show_if("show=trails"),
			p("show_emitter", true).desc("Show the mesh as well"),
			PropDef::reference("material", DataKind::Material).desc("Material of points and trails; empty: that of the object"),
		])
		.props(collide::props())
		.props(forces::weights())
		.props(span())
}
pub fn reads(doc: &Document, own: Id<Object>, m: &Modifier) -> Vec<Id<Object>> {
	let mut l = crate::cloth::reads(doc, own, m);
	let get = |n: &str| m.params.get(n).and_then(|v| v.as_ref()).and_then(|r| r.id::<Object>());
	l.extend(get("goal"));
	l.extend(get("fear"));
	l
}

/// What follows from the number of a particle.
#[derive(Clone, Copy)]
struct Fate {
	seed: u32,
	count: u32,
	/// in frames
	first: f32,
	last: f32,
	life: f32,
	life_random: f32,
}
impl Fate {
	fn of(s: &impl Fn(&str) -> f32, seed: u32, fps: f32) -> Fate {
		let first = s("emit_start");
		Fate { seed, count: s("count").max(0.0) as u32, first, last: s("emit_end").max(first), life: s("life") * fps, life_random: s("life_random") }
	}
	fn birth(&self, i: u32) -> f32 {
		if self.last <= self.first {
			return self.first;
		}
		// one after the other, a little shuffled so that they do not come in rows
		let k = (i as f64 + rnd(self.seed, i, 0) as f64) / self.count.max(1) as f64;
		self.first + (k * (self.last - self.first) as f64) as f32
	}
	fn death(&self, i: u32) -> f32 {
		if self.life <= 0.0 { f32::INFINITY } else { self.birth(i) + self.life * (1.0 - self.life_random * rnd(self.seed, i, 1)) }
	}
	/// How much of its life has gone at a time, 0 to 1; half for those that live for ever.
	fn part(&self, i: u32, t: f32) -> f32 {
		if self.life <= 0.0 {
			return 0.5;
		}
		let (a, b) = (self.birth(i), self.death(i));
		(t - a) / (b - a).max(1e-6)
	}
	/// Numbers of those born in `(a, b]`, plus those at the very start.
	fn born(&self, a: f32, b: f32, start: bool) -> std::ops::Range<u32> {
		// births go up with the number but for the shuffle within one place
		let n = |t: f32| -> u32 {
			if t < self.first {
				return 0;
			}
			if self.last <= self.first || t >= self.last {
				return self.count;
			}
			let k = ((t - self.first) as f64 / (self.last - self.first) as f64 * self.count as f64) as i64;
			let mut k = k.clamp(0, self.count as i64) as u32;
			while k > 0 && self.birth(k - 1) > t {
				k -= 1;
			}
			while k < self.count && self.birth(k) <= t {
				k += 1;
			}
			k
		};
		if start { 0..n(b) } else { n(a)..n(b) }
	}
}

/// The emitter at one frame, in the world.
#[derive(Clone)]
struct From {
	p: Vec<Vec3>,
	n: Vec<Vec3>,
	tris: Arc<Vec<[u32; 3]>>,
	/// running sum of area times weight, or of the weights of vertices
	sum: Arc<Vec<f64>>,
	volume: Option<Arc<Tris>>,
	at: Mat4,
}
impl From {
	fn new(step: &Step, s: &Set, old: Option<&From>) -> Result<From> {
		let g = step.input();
		let Some(m) = g.mesh.as_ref().filter(|m| m.verts() > 0) else { bail!("needs a mesh to come from") };
		let at = step.matrix(step.object());
		let p: Vec<Vec3> = m.positions.iter().map(|p| at.transform_point3(*p)).collect();
		let turned = at.determinant() < 0.0;
		let tris: Arc<Vec<[u32; 3]>> = Arc::new(m.tris().0.iter().map(|t| { let [a, b, c] = t.map(|c| m.corner_verts[c as usize]); if turned { [a, c, b] } else { [a, b, c] } }).collect());
		let mut n = vec![Vec3::ZERO; p.len()];
		for t in tris.iter() {
			let [a, b, c] = t.map(|v| p[v as usize]);
			let x = (b - a).cross(c - a);
			t.iter().for_each(|v| n[*v as usize] += x);
		}
		n.iter_mut().for_each(|n| *n = n.normalize_or_zero());
		let kind = s.s("emit_from");
		if let Some(o) = old.filter(|o| o.p.len() == p.len() && o.tris == tris) {
			// moved, but the same: chances stay
			let volume = if kind == "volume" { Some(Arc::new(solid(&p, &tris))) } else { None };
			return Ok(From { p, n, at, tris: o.tris.clone(), sum: o.sum.clone(), volume });
		}
		let group = s.s("density_group");
		let w = match (group.as_str(), m.group(&group)) {
			("", _) => None,
			(_, Some(w)) => Some(w),
			(g, None) => bail!("no vertex group '{g}'"),
		};
		let weight = |v: u32| w.map_or(1.0, |w| w[v as usize].max(0.0)) as f64;
		let mut sum = Vec::new();
		let mut all = 0.0f64;
		let list = match kind.as_str() {
			"vertices" => (0..p.len() as u32).map(weight).collect::<Vec<_>>(),
			_ => tris.iter().map(|t| { let [a, b, c] = t.map(|v| p[v as usize]); (b - a).cross(c - a).length() as f64 * t.iter().map(|v| weight(*v)).sum::<f64>() / 6.0 }).collect(),
		};
		for x in list {
			all += x;
			sum.push(all);
		}
		if all <= 0.0 {
			bail!("{}", if tris.is_empty() && kind != "vertices" { "the mesh has no faces to come from; emit from vertices" } else { "nothing to come from: all weights are 0" });
		}
		let volume = if kind == "volume" { Some(Arc::new(solid(&p, &tris))) } else { None };
		Ok(From { p, n, tris, sum: Arc::new(sum), volume, at })
	}
	/// Place and normal for particle `i`, at the share `k` of the way from the frame before.
	fn pick(&self, old: &From, k: f32, seed: u32, i: u32) -> (Vec3, Vec3, Vec3) {
		let mix = |v: u32| old.p.get(v as usize).filter(|_| old.p.len() == self.p.len()).map_or(self.p[v as usize], |o| o.lerp(self.p[v as usize], k));
		let far = |v: u32| old.p.get(v as usize).filter(|_| old.p.len() == self.p.len()).map_or(Vec3::ZERO, |o| self.p[v as usize] - *o);
		if let Some(b) = &self.volume {
			let (lo, hi) = self.p.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(*p), b.max(*p)));
			for t in 0..200 {
				let q = lo + (hi - lo) * Vec3::new(rnd(seed, i, 100 + t * 3), rnd(seed, i, 101 + t * 3), rnd(seed, i, 102 + t * 3));
				if b.inside(q) {
					// moves with the whole
					let go = old.at * self.at.inverse();
					let was = go.transform_point3(q);
					return (was.lerp(q, k), (q - (lo + hi) * 0.5).normalize_or(Vec3::Z), q - was);
				}
			}
		}
		let all = *self.sum.last().unwrap();
		let r = rnd(seed, i, 2) as f64 + rnd(seed, i, 3) as f64 / 16_777_216.0;
		let t = self.sum.partition_point(|s| *s <= r * all).min(self.sum.len() - 1);
		if self.sum.len() == self.p.len() && self.sum.len() != self.tris.len() || self.tris.is_empty() {
			let n = self.n[t];
			return (mix(t as u32), if n == Vec3::ZERO { (self.p[t] - self.at.w_axis.truncate()).normalize_or(Vec3::Z) } else { n }, far(t as u32));
		}
		let v = self.tris[t];
		let (a, b) = (rnd(seed, i, 4).sqrt(), rnd(seed, i, 5));
		let w = Vec3::new(1.0 - a, a * (1.0 - b), a * b);
		let at = |f: &dyn Fn(u32) -> Vec3| f(v[0]) * w.x + f(v[1]) * w.y + f(v[2]) * w.z;
		let n = at(&|v| self.n[v as usize]);
		let f = v.map(&mix);
		(at(&mix), n.normalize_or((f[1] - f[0]).cross(f[2] - f[0]).normalize_or(Vec3::Z)), at(&far))
	}
}
fn solid(p: &[Vec3], tris: &[[u32; 3]]) -> Tris {
	Tris::new(&tris.iter().map(|t| t.map(|v| p[v as usize])).collect::<Vec<_>>())
}

#[derive(Clone, Copy)]
struct One {
	id: u32,
	p: Vec3,
	v: Vec3,
	/// how far it may go before it can touch anything
	free: f32,
	/// object it sticks to
	on: u32,
	at: Vec3,
}
const FREE: u32 = u32::MAX;
/// `free` of one that has come to rest and stays where it is until something changes.
const REST: f32 = f32::MIN;
#[derive(Clone)]
struct Particles {
	l: Vec<One>,
	from: From,
	col: Colliders,
	/// past places of each, newest first, all of the same length
	trail: Vec<Vec3>,
	steps: usize,
	/// what they rest on and under which weight
	calm: u64,
}
fn random_dir(seed: u32, i: u32, k: u32) -> Vec3 {
	let z = rnd(seed, i, k) * 2.0 - 1.0;
	let (s, c) = (rnd(seed, i, k + 1) * std::f32::consts::TAU).sin_cos();
	let r = (1.0 - z * z).max(0.0).sqrt();
	Vec3::new(r * c, r * s, z)
}
/// How large a particle is over its life, as a share.
fn grown(s: &impl Fn(&str) -> f32, seed: u32, i: u32, age: f32) -> f32 {
	let a = age.clamp(0.0, 1.0);
	let (b, d) = (s("size_birth"), s("size_death"));
	// up in the first tenth, down in the last half
	let k = b + (1.0 - b) * (a * 10.0).min(1.0);
	let k = if a > 0.5 { k * (1.0 + (d - 1.0) * (a - 0.5) * 2.0) } else { k };
	k * (1.0 - s("size_random") * rnd(seed, i, 6))
}

pub fn make(step: &Step) -> Result<Box<dyn Solver>> {
	let s = step.set();
	let from = From::new(step, &s, None)?;
	let mut me = Particles { l: Vec::new(), col: Colliders::default(), trail: Vec::new(), steps: trail_steps(step, &s), from, calm: 0 };
	me.col.update(step, step.object(), &s);
	let old = me.from.clone();
	me.emit(step, &s, &old, true);
	Ok(Box::new(me))
}
fn fps(step: &Step) -> f32 {
	step.doc().active_scene().fps.max(0.01) as f32
}
fn trail_steps(step: &Step, s: &Set) -> usize {
	if s.s("show") == "trails" { ((s.f("trail") * fps(step)).ceil() as usize).clamp(1, 1000) } else { 0 }
}
impl Particles {
	fn emit(&mut self, step: &Step, s: &Set, old: &From, start: bool) {
		let seed = s.i("seed") as u32;
		let fate = Fate::of(&|n| s.f(n), seed, fps(step));
		let t = step.frame as f32;
		let still = s.s("motion") == "still";
		let new = fate.born(t - 1.0, t, start);
		if new.is_empty() {
			return;
		}
		let (normal, tangent, speed, random, inherit) = (s.f("normal_speed"), s.f("tangent_speed"), s.v3("speed"), s.f("speed_random"), s.f("inherit"));
		let from = &self.from;
		let g = step.gravity() * s.f("gravity");
		let l: Vec<One> = new
			.into_par_iter()
			.with_min_len(PART)
			.filter(|i| fate.death(*i) > t)
			.map(|i| {
				let k = (fate.birth(i) - (t - 1.0)).clamp(0.0, 1.0);
				let (p, n, moved) = from.pick(old, k, seed, i);
				let mut v = n * normal + speed + random_dir(seed, i, 10) * (random * rnd(seed, i, 12).cbrt());
				if tangent != 0.0 {
					let (s, c) = (rnd(seed, i, 13) * std::f32::consts::TAU).sin_cos();
					let (a, b) = n.any_orthonormal_pair();
					v += (a * c + b * s) * tangent;
				}
				if step.dt > 0.0 {
					v += moved * (inherit / step.dt);
				}
				// the part of the frame it has lived already
				let h = if start { 0.0 } else { (1.0 - k) * step.dt };
				let inv = from.at.inverse();
				let mut o = One { id: i, p, v, free: 0.0, on: FREE, at: inv.transform_point3(p) };
				if still {
					o.v = Vec3::ZERO;
				} else {
					o.p += v * h + g * (0.5 * h * h);
					o.v += g * h;
				}
				o
			})
			.collect();
		self.trail.extend(l.iter().flat_map(|o| std::iter::repeat_n(o.p, self.steps)));
		self.l.extend(l);
	}
}
impl Solver for Particles {
	fn step(&mut self, step: &Step) -> Result<()> {
		let s = step.set();
		let seed = s.i("seed") as u32;
		let fate = Fate::of(&|n| s.f(n), seed, fps(step));
		let t = step.frame as f32;
		let kind = s.s("motion");
		let old = self.from.clone();
		let births = !fate.born(t - 1.0, t, false).is_empty();
		if births || kind == "still" {
			self.from = From::new(step, &s, Some(&old))?;
		}
		// ---- the dead
		let trail = self.steps;
		let keep: Vec<bool> = if fate.life > 0.0 { self.l.par_iter().with_min_len(PART).map(|o| fate.death(o.id) > t).collect() } else { Vec::new() };
		self.keep(&keep);
		if trail > 0 {
			let l = &self.l;
			self.trail.par_chunks_mut(trail).zip(l.par_iter()).with_min_len(256).for_each(|(t, o)| {
				t.rotate_right(1);
				t[0] = o.p;
			});
		}
		self.col.update(step, step.object(), &s);
		let dt = step.dt;
		if kind == "still" {
			// stay where they are on the emitter
			let m = self.from.at;
			let same = self.from.p.len() == old.p.len();
			let (from, seeds) = (&self.from, seed);
			self.l.par_iter_mut().with_min_len(PART).for_each(|o| {
				let p = if same { from.pick(&old, 1.0, seeds, o.id).0 } else { m.transform_point3(o.at) };
				o.v = if dt > 0.0 { (p - o.p) / dt } else { Vec3::ZERO };
				o.p = p;
			});
		} else if dt > 0.0 {
			let alive = self.fly(step, &s, &kind, &fate);
			self.keep(&alive);
		}
		self.emit(step, &s, &old, false);
		if self.l.par_iter().any(|o| !o.p.is_finite()) {
			bail!("a particle flew to infinity");
		}
		Ok(())
	}
	fn show(&self) -> Frame {
		let l = || self.l.par_iter().with_min_len(PART);
		let mut v = vec![0u16; self.l.len() * 3];
		v.par_chunks_mut(3).zip(self.l.par_iter()).with_min_len(PART).for_each(|(v, o)| v.copy_from_slice(&o.v.to_array().map(|x| f16::from_f32(x).to_bits())));
		let mut f = Frame::default().with("id", Col::U(l().map(|o| o.id).collect())).with("p", Col::V(l().map(|o| o.p).collect())).with("v", Col::H(v));
		if self.steps > 0 {
			f = f.with("t", Col::V(self.trail.clone()));
		}
		f
	}
	fn copy(&self) -> Box<dyn Solver> {
		Box::new(self.clone())
	}
	fn bytes(&self) -> usize {
		self.l.len() * size_of::<One>() + self.trail.len() * 12 + self.from.p.len() * 24 + self.from.tris.len() * 20
	}
}
impl Particles {
	fn keep(&mut self, keep: &[bool]) {
		if keep.iter().all(|k| *k) {
			return;
		}
		let n = self.steps;
		if n > 0 {
			let mut k = 0;
			for (i, y) in keep.iter().enumerate() {
				if *y {
					self.trail.copy_within(i * n..(i + 1) * n, k * n);
					k += 1;
				}
			}
			self.trail.truncate(k * n);
		}
		let mut i = 0;
		self.l.retain(|_| { i += 1; keep[i - 1] });
	}
	/// Move everything through a frame. Says who is still there.
	fn fly(&mut self, step: &Step, s: &Set, kind: &str, fate: &Fate) -> Vec<bool> {
		let n = s.i("substeps").max(1) as usize;
		let h = step.dt / n as f32;
		let w = Weights::of(s);
		let fields = Fields::gather(step, s);
		let g = step.gravity() * w.gravity;
		let flock = kind == "flock";
		let g = if flock { Vec3::ZERO } else { g };
		let (mass, drag, slow, jitter) = (s.f("mass"), s.f("drag"), s.f("slow"), s.f("jitter"));
		let get = |n: &str| s.f(n);
		let big = s.f("size");
		let radius: Vec<f32> = self.l.par_iter().with_min_len(PART).map(|o| big * grown(&get, fate.seed, o.id, fate.part(o.id, step.frame as f32))).collect();
		let thick = self.col.thickest() + radius.par_iter().copied().reduce(|| 0.0, f32::max);
		let travel = self.col.travel() / n as f32;
		let mut alive = vec![true; self.l.len()];
		// one that lies still on something still need not be asked again
		let mut now = Sum::default();
		self.col.state(&mut now);
		g.to_array().into_iter().chain([big, get("size_random"), drag]).for_each(|x| now.u(x.to_bits() as u64));
		let now = now.done();
		let steady = fields.is_empty() && !flock && jitter <= 0.0 && travel == 0.0 && !s.b("push") && (fate.life <= 0.0 || get("size_birth") == 1.0 && get("size_death") == 1.0);
		let calm = steady && now == self.calm;
		self.calm = now;
		let place = |o: &str| s.r::<Object>(o).filter(|o| step.doc().objects.get(*o).is_some()).map(|o| step.matrix(o).w_axis.truncate());
		let (goal, fear) = (place("goal"), place("fear"));
		for k in 0..n {
			let steer: Vec<Vec3> = if flock { self.steer(s, fate.seed, goal, fear, step.frame as u32 * 1000 + k as u32) } else { Vec::new() };
			let (k0, k1) = (k as f32 / n as f32, (k + 1) as f32 / n as f32);
			let (col, frame) = (&self.col, step.frame as u32);
			let time = k as f32 * h;
			self.l.par_iter_mut().zip(alive.par_iter_mut()).with_min_len(256).enumerate().for_each(|(i, (o, alive))| {
				if o.on != FREE {
					// stuck: goes where the thing goes
					match col.list.iter().find(|c| c.id.idx == o.on) {
						Some(c) => {
							let p = c.pose(k1).apply(o.at);
							o.v = (p - o.p) / h;
							o.p = p;
						}
						None => o.on = FREE,
					}
					return;
				}
				if !*alive || calm && o.free == REST {
					return;
				}
				let mut a = g;
				let r = radius[i];
				let mut air = Vec3::ZERO;
				if !fields.is_empty() {
					let f = fields.at(o.p, o.v, time, &w);
					a += f.acc;
					air = f.air;
				}
				if flock {
					a += steer[i];
				}
				if jitter > 0.0 {
					a += random_dir(fate.seed ^ frame.wrapping_mul(0x9e37), o.id, 20 + 2 * k as u32) * jitter;
				}
				let was = o.p;
				// constant push during the step: thrown things follow the parabola exactly
				let mut p = o.p + o.v * h + a * (0.5 * h * h);
				o.v += a * h;
				if slow > 0.0 {
					o.v *= (-slow * h).exp();
				}
				let hold = drag + if air == Vec3::ZERO { 0.0 } else { 1.0 - drag.min(1.0) };
				if hold > 0.0 {
					// a ball in air, solved to the end of the step: never faster than the air
					let rel = air - o.v;
					let r = if r > 0.0 { r } else { 0.02 };
					let k = 0.5 * 1.2 * 0.47 * std::f32::consts::PI * r * r * rel.length() / mass * h * hold;
					o.v += rel * (k / (1.0 + k));
				}
				if flock || slow > 0.0 || hold > 0.0 {
					p = was + o.v * h;
				}
				if !col.is_empty() {
					let way = p.distance(was) + travel;
					o.free -= way;
					if o.free <= thick {
						let reach = thick * 1.5 + way * 6.0 + 1e-4;
						let mut near = reach;
						let start = p;
						let (mut dead, mut held) = (false, false);
						col.each(p, was, k0, k1, reach, |c| {
							let m = &col.list[c.which];
							let d = c.dist + (p - start).dot(c.normal);
							near = near.min(d);
							let room = m.thickness + r;
							if d >= room || dead || o.on != FREE || rnd(fate.seed ^ m.id.idx.wrapping_mul(0x51), o.id, 30) < m.permeable {
								return;
							}
							if m.kill {
								dead = true;
								return;
							}
							let chance = 1.0 - m.random * rnd(fate.seed, o.id, 31);
							p += c.normal * (room - d);
							let surface = c.moved / step.dt;
							let rel = o.v - surface;
							let into = rel.dot(c.normal);
							if into < 0.0 {
								if rnd(fate.seed ^ m.id.idx, o.id, 32) < m.sticky {
									o.on = m.id.idx;
									o.at = m.pose(k1).back(p);
									o.v = surface;
									return;
								}
								let side = rel - c.normal * into;
								let l = side.length();
								let rub = (m.friction * chance * -into).min(l);
								let side = if l > 1e-9 { side * (1.0 - rub / l) } else { side };
								// slower than what a step of gravity gives it lies still
								let lies = -into < a.length() * h * 2.0;
								let back = if lies { 0.0 } else { -into * m.bounce * chance };
								if lies && rub >= l && surface == Vec3::ZERO {
									// friction holds it: it does not creep down a slope either
									let way = p - was;
									p = was + c.normal * way.dot(c.normal);
									held = true;
								}
								o.v = surface + side + c.normal * back;
							}
						});
						if dead {
							*alive = false;
						}
						o.free = if held && steady && o.v == Vec3::ZERO && p.distance_squared(was) < 1e-10 { REST } else { near };
					}
				}
				o.p = p;
			});
			if s.b("push") && self.l.len() > 1 {
				self.apart(&radius, h);
			}
		}
		alive
	}
	/// Overlapping particles go apart, each half of the way, and lose the speed with which they met.
	fn apart(&mut self, radius: &[f32], h: f32) {
		let r = radius.par_iter().copied().reduce(|| 0.0, f32::max);
		if r <= 0.0 {
			return;
		}
		for _ in 0..2 {
			let p: Vec<Vec3> = self.l.par_iter().with_min_len(PART).map(|o| o.p).collect();
			let cells = Cells::new(&p, r * 2.0);
			let d: Vec<Vec3> = (0..p.len())
				.into_par_iter()
				.with_min_len(256)
				.map(|i| {
					let (mut s, mut n) = (Vec3::ZERO, 0.0f32);
					cells.each(p[i], r * 2.0, |j, q, l2| {
						let want = radius[i] + radius[j as usize];
						if j as usize != i && l2 < want * want {
							let l = l2.sqrt();
							let dir = if l > 1e-9 { (p[i] - q) / l } else if (j as usize) < i { Vec3::X } else { -Vec3::X };
							s += dir * ((want - l) * 0.5);
							n += 1.0;
						}
					});
					if n > 1.0 { s / (0.4 + 0.6 * n) } else { s }
				})
				.collect();
			self.l.par_iter_mut().zip(d.par_iter()).with_min_len(PART).for_each(|(o, d)| {
				if *d != Vec3::ZERO && o.on == FREE {
					o.p += *d;
					o.free -= d.length();
					let n = d.normalize_or_zero();
					let into = o.v.dot(n);
					// what pushes it apart is not to throw it
					o.v += n * (d.length() / h - into).clamp(0.0, (-into).max(0.0) + 0.5 * d.length() / h);
				}
			});
		}
	}
	/// Boids (Reynolds 1987): accelerations from what each sees of the others.
	fn steer(&self, s: &Set, seed: u32, goal: Option<Vec3>, fear: Option<Vec3>, tick: u32) -> Vec<Vec3> {
		let sight = s.f("sight");
		let p: Vec<Vec3> = self.l.iter().map(|o| o.p).collect();
		let cells = Cells::new(&p, sight);
		let close = sight * 0.4;
		let (sep, ali, coh, wander, top, pull, scare) = (s.f("separation"), s.f("alignment"), s.f("cohesion"), s.f("wander"), s.f("max_speed").max(1e-3), s.f("goal_strength"), s.f("fear_distance").max(1e-3));
		self.l
			.par_iter()
			.with_min_len(64)
			.enumerate()
			.map(|(i, o)| {
				let (mut away, mut near, mut mid, mut vel, mut n) = (Vec3::ZERO, 0.0f32, Vec3::ZERO, Vec3::ZERO, 0.0f32);
				cells.each(o.p, sight, |j, q, d2| {
					if j as usize == i || n >= 64.0 {
						return;
					}
					let d = d2.sqrt().max(1e-6);
					if d < close {
						away += (o.p - q) / d * (1.0 - d / close);
						near += 1.0;
					}
					mid += q;
					vel += self.l[j as usize].v;
					n += 1.0;
				});
				let mut a = away / near.max(1.0) * (sep * top * 8.0);
				if n > 0.0 {
					// the way the others fly, at a speed a swarm has
					let v = vel / n;
					a += (v.normalize_or_zero() * v.length().clamp(top * 0.4, top) - o.v) * (ali * 4.0);
					a += (mid / n - o.p) / sight * (coh * top);
				}
				a += random_dir(seed ^ (tick / 200).wrapping_mul(0x9e37), o.id, 40) * (wander * top);
				if let Some(g) = goal {
					a += ((g - o.p).normalize_or_zero() * top - o.v) * pull;
				}
				if let Some(f) = fear {
					let d = o.p - f;
					let l = d.length();
					if l < scare {
						a += d.normalize_or(Vec3::Z) * ((1.0 - l / scare) * top * 8.0);
					}
				}
				// no faster than it can, no slower than a third of that
				let v = o.v.length();
				if v > top {
					a -= o.v * ((v - top) / v * 4.0);
				} else if v < top * 0.3 {
					a += o.v.normalize_or(random_dir(seed, o.id, 44)) * top;
				}
				a.clamp_length_max(top * 8.0)
			})
			.collect()
	}
}

/// Particles of a moment, ready to be shown.
struct Now<'a> {
	id: Cow<'a, [u32]>,
	p: Cow<'a, [Vec3]>,
	/// per second
	v: Vec<Vec3>,
	/// place in the frame that has the trails
	at: Vec<u32>,
}
fn now<'a>(view: &'a engine::View, t: f32, fate: &Fate, dt: f32) -> Now<'a> {
	let Some(a) = view.a.as_deref() else { return Now { id: Cow::default(), p: Cow::default(), v: Vec::new(), at: Vec::new() } };
	let v = |h: &[u16], i: usize| Vec3::from_array([0, 1, 2].map(|k| f16::from_bits(h[i * 3 + k]).to_f32()));
	let va = a.h("v");
	let Some(b) = view.b.as_deref() else {
		let n = a.u("id").len();
		return Now { id: Cow::Borrowed(a.u("id")), p: Cow::Borrowed(a.v("p")), v: (0..n).into_par_iter().with_min_len(PART).map(|i| v(va, i)).collect(), at: (0..n as u32).collect() };
	};
	// both lists go up with the number
	let (ia, ib) = (a.u("id"), b.u("id"));
	let (pa, pb, vb) = (a.v("p"), b.v("p"), b.h("v"));
	let (mut ids, mut places, mut speeds, mut rows) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
	let (mut i, mut j) = (0, 0);
	let k = view.k;
	// one that is in both
	let between = |i: usize, j: usize| -> (Vec3, Vec3) {
		let (va, vb) = (v(va, i), v(vb, j));
		let (p, q) = (pa[i], pb[j]);
		// a curve through both places with both speeds, unless something was hit on the way
		let (m, n) = (va * dt, vb * dt);
		let line = q - p;
		let smooth = (m - line).length() + (n - line).length() < line.length() * 0.6;
		let at = if smooth {
			let (k2, k3) = (k * k, k * k * k);
			p * (2.0 * k3 - 3.0 * k2 + 1.0) + m * (k3 - 2.0 * k2 + k) + q * (3.0 * k2 - 2.0 * k3) + n * (k3 - k2)
		} else {
			p + line * k
		};
		(at, if smooth { va.lerp(vb, k) } else if dt > 0.0 { line / dt } else { Vec3::ZERO })
	};
	if fate.life <= 0.0 && ia == ib {
		(places, speeds) = (0..ia.len()).into_par_iter().with_min_len(PART).map(|i| between(i, i)).unzip();
		return Now { id: Cow::Borrowed(ia), p: places.into(), v: speeds, at: (0..ia.len() as u32).collect() };
	}
	while i < ia.len() || j < ib.len() {
		let (x, y) = (ia.get(i).copied().unwrap_or(u32::MAX), ib.get(j).copied().unwrap_or(u32::MAX));
		let id = x.min(y);
		if fate.birth(id) <= t && fate.death(id) > t {
			let (p, w) = if x == y {
				between(i, j)
			} else if y < x {
				let w = v(vb, j);
				(pb[j] - w * dt * (1.0 - k), w)
			} else {
				let w = v(va, i);
				(pa[i] + w * dt * k, w)
			};
			ids.push(id);
			places.push(p);
			speeds.push(w);
			rows.push(if x <= y { i as u32 } else { u32::MAX });
		}
		i += (x == id) as usize;
		j += (y == id) as usize;
	}
	Now { id: ids.into(), p: places.into(), v: speeds, at: rows }
}
fn show(c: &ModCtx, mut g: Geometry) -> Result<Geometry> {
	let Some(view) = engine::shown(c.params) else { return Ok(g) };
	if let Some(e) = &view.error {
		bail!("{e}");
	}
	let kind = c.s("show");
	let host = if c.b("show_emitter") { None } else { g.mesh.take() };
	let own = host.as_ref().or(g.mesh.as_ref()).map(|m| m.materials.clone()).unwrap_or_default();
	if view.a.is_none() || kind == "nothing" {
		return Ok(g);
	}
	let sc = c.doc.active_scene();
	let fps = sc.fps.max(0.01) as f32;
	let dt = engine::world_f(c.doc, "speed") / fps;
	let seed = c.i("seed") as u32;
	let vals: rustc_hash::FxHashMap<&str, f32> = ["emit_start", "emit_end", "count", "life", "life_random", "size_random", "size_birth", "size_death", "spin", "spin_random"].into_iter().map(|n| (n, c.f(n))).collect();
	let get = |n: &str| vals[n];
	let fate = Fate::of(&get, seed, fps);
	let last = view.at.1 as f32;
	let t = (view.at.0 as f32 + view.k).min(last);
	let n = now(&view, t, &fate, dt);
	let age = |i: u32| (t - fate.birth(i)) / fps;
	let part = |i: u32| fate.part(i, t);
	let big = if matches!(kind.as_str(), "object" | "collection") { c.f("scale") } else { c.f("size") };
	let radius: Vec<f32> = n.id.par_iter().with_min_len(PART).map(|i| big * grown(&get, seed, *i, part(*i))).collect();
	let back = (c.world)(c.object).inverse();
	let turn = Mat3::from_mat4(back);
	// sizes are in the world, the geometry in the space of the object
	let scale = turn.determinant().abs().cbrt();
	let material: Vec<Id<r3d_core::Material>> = match c.value("material").as_ref().and_then(|r| r.id()) {
		Some(m) => vec![m],
		None => own,
	};
	// what the shutter sees: the speed of the picture, slow motion included
	let seen = dt * fps;
	match kind.as_str() {
		"object" | "collection" => {
			let list: Vec<Id<Object>> = if kind == "object" { c.object_param("object").into_iter().collect() } else { c.value("collection").as_ref().and_then(|r| r.id::<Collection>()).map(|x| collide::members(c.doc, x)).unwrap_or_default() };
			let list: Vec<_> = list.into_iter().filter(|o| *o != c.object).collect();
			if list.is_empty() {
				bail!("choose {} to show", if kind == "object" { "an object" } else { "a collection with objects" });
			}
			// each turned and sized as it stands in the scene, but at the place of the particle
			let own: Vec<Mat4> = list.iter().map(|o| { let mut m = (c.world)(*o); m.w_axis = glam::Vec4::W; m }).collect();
			let how = c.s("turn");
			let (spin, wild) = (get("spin"), get("spin_random"));
			let base = |i: usize| -> (usize, Mat4) {
				let id = n.id[i];
				let which = if list.len() == 1 { 0 } else { (rnd(seed, id, 7) * list.len() as f32) as usize };
				let mut r = match how.as_str() {
					"random" => { let (a, b, c) = (rnd(seed, id, 50), rnd(seed, id, 51) * std::f32::consts::TAU, rnd(seed, id, 52) * std::f32::consts::TAU); let (x, y) = ((1.0 - a).sqrt(), a.sqrt()); Quat::from_xyzw(x * b.sin(), x * b.cos(), y * c.sin(), y * c.cos()) }
					"velocity" => Quat::from_rotation_arc(Vec3::Z, n.v[i].normalize_or(Vec3::Z)),
					"normal" => Quat::from_rotation_arc(Vec3::Z, random_dir(seed, id, 53)),
					_ => Quat::IDENTITY,
				};
				if spin != 0.0 {
					let s = spin * (1.0 - wild * rnd(seed, id, 54)) * std::f32::consts::TAU * age(id);
					r = Quat::from_axis_angle(if how == "none" { Vec3::Z } else { random_dir(seed, id, 55) }, s) * r;
				}
				(which, back * Mat4::from_scale_rotation_translation(Vec3::splat(radius[i]), r, n.p[i]) * own[which])
			};
			if c.b("merge") {
				let parts: Vec<Option<Mesh>> = list.iter().map(|o| (c.geometry)(*o).and_then(|g| g.mesh.clone())).collect();
				let placed: Vec<(usize, Mat4)> = (0..n.id.len()).into_par_iter().map(base).collect();
				let l: Vec<(&Mesh, Mat4)> = placed.iter().filter_map(|(w, m)| parts[*w].as_ref().map(|p| (p, *m))).collect();
				if l.iter().map(|x| x.0.corners()).sum::<usize>() > 60_000_000 {
					bail!("too much to merge: fewer particles or a simpler object");
				}
				let mut v: Vec<Vec3> = Vec::new();
				for (i, (w, _)) in placed.iter().enumerate() {
					if let Some(p) = &parts[*w] {
						v.extend(std::iter::repeat_n(turn * n.v[i] * seen, p.verts()));
					}
				}
				let mut m = r3d_geom::flat::join(&l);
				m.set_attr(VELOCITY, Domain::Vertex, AttrData::Vec3(v.into()));
				g.mesh = Some(match g.mesh.take() {
					Some(e) => {
						let mut e = e;
						let zero = vec![Vec3::ZERO; e.verts()];
						e.set_attr(VELOCITY, Domain::Vertex, AttrData::Vec3(zero.into()));
						r3d_geom::flat::join(&[(&e, Mat4::IDENTITY), (&m, Mat4::IDENTITY)])
					}
					None => m,
				});
			} else {
				g.instances.par_extend((0..n.id.len()).into_par_iter().with_min_len(256).map(|i| { let (w, m) = base(i); Placed { what: Source::Object(list[w]), matrix: m, id: n.id[i] } }));
			}
		}
		"trails" => {
			let f = view.a.as_deref().unwrap();
			let all = f.v("t");
			let k = all.len() / f.u("id").len().max(1);
			let (mut points, mut offsets, mut radii) = (Vec::new(), vec![0u32], Vec::new());
			for i in 0..n.id.len() {
				let Some(r) = all.get(n.at[i] as usize * k..(n.at[i] as usize).wrapping_add(1).wrapping_mul(k)).filter(|_| n.at[i] != u32::MAX) else { continue };
				let start = points.len();
				points.push(back.transform_point3(n.p[i]));
				let mut last = n.p[i];
				for q in std::iter::once(&f.v("p")[n.at[i] as usize]).chain(r) {
					if q.distance_squared(last) > 1e-12 {
						points.push(back.transform_point3(*q));
						last = *q;
					}
				}
				let m = points.len() - start;
				if m < 2 {
					points.truncate(start);
					continue;
				}
				radii.extend((0..m).map(|j| radius[i] * scale * (1.0 - j as f32 / (m - 1) as f32)));
				offsets.push(points.len() as u32);
			}
			let r = c.f("size") * scale;
			g.hair = Some(Hair { name: "Trails".into(), points: points.into(), offsets: offsets.into(), radii: radii.into(), root_radius: r, tip_radius: 0.0, materials: material, ..Default::default() });
		}
		_ => {
			let mut m = Mesh { name: "Particles".into(), positions: n.p.par_iter().with_min_len(PART).map(|p| back.transform_point3(*p)).collect::<Vec<_>>().into(), materials: material, ..Default::default() };
			m.set_attr("radius", Domain::Vertex, AttrData::F32(radius.par_iter().map(|r| r * scale).collect::<Vec<_>>().into()));
			m.set_attr(VELOCITY, Domain::Vertex, AttrData::Vec3(n.v.par_iter().map(|v| turn * *v * seen).collect::<Vec<_>>().into()));
			m.set_attr("age", Domain::Vertex, AttrData::F32(n.id.par_iter().map(|i| age(*i)).collect::<Vec<_>>().into()));
			m.set_attr("life", Domain::Vertex, AttrData::F32(n.id.par_iter().map(|i| part(*i)).collect::<Vec<_>>().into()));
			m.set_attr("random", Domain::Vertex, AttrData::F32(n.id.par_iter().map(|i| rnd(seed, *i, 60)).collect::<Vec<_>>().into()));
			m.set_attr("id", Domain::Vertex, AttrData::I32(n.id.par_iter().map(|i| *i as i32).collect::<Vec<_>>().into()));
			m.attrs.remove(attr::NORMAL);
			g.points = Some(match g.points.take() {
				Some(o) => r3d_geom::flat::join(&[(&o, Mat4::IDENTITY), (&m, Mat4::IDENTITY)]),
				None => m,
			});
		}
	}
	Ok(g)
}
pub fn init() {
	r3d_geom::modifier::register(def(), show);
	let looks = &["object", "collection", "merge", "scale", "turn", "spin", "spin_random", "show_emitter", "material"];
	engine::register_kind(Kind { id: "particles", make, reads, looks });
}
