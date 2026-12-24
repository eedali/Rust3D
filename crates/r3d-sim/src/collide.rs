//! What simulated things run into: objects with a `collision` entry, as triangles that move from frame to frame.
use crate::engine::{Set, Step};
use crate::sum::Sum;
use glam::{Mat3, Mat4, Quat, Vec3};
use r3d_core::defs::{Def, PropDef};
use r3d_core::{Collection, Document, Id, Object};
use r3d_geom::bvh::Tris;
use r3d_geom::modifier::Geometry;
use rayon::prelude::*;
use std::sync::Arc;

pub fn def() -> Def {
	Def::new("collision", "Collision", "collision").desc("Cloth, soft bodies, particles, hair and fluids stop at this object").props([
		PropDef::new("thickness", 0.01).min(0.0).unit("length").desc("Room kept in front of the surface"),
		PropDef::new("friction", 0.4).range(0.0, 10.0).desc("0 slides freely"),
		PropDef::new("bounce", 0.1).range(0.0, 1.0).desc("Share of the speed that particles keep when they hit"),
		PropDef::new("randomness", 0.0).range(0.0, 1.0).desc("How much bounce and friction differ from particle to particle"),
		PropDef::new("permeability", 0.0).range(0.0, 1.0).desc("Share of the particles that go through"),
		PropDef::new("stickiness", 0.0).range(0.0, 1.0).desc("Share of the particles that stay where they hit"),
		PropDef::new("kill", false).desc("Particles end where they hit"),
		PropDef::new("both_sides", false).desc("Hold things back on both sides instead of pushing them out of the inside; right for open surfaces, and always done for them"),
	])
}
/// Settings of everything that collides.
pub fn props() -> Vec<PropDef> {
	vec![
		PropDef::new("collide", true).desc("Stop at objects that have Collision"),
		PropDef::reference("collision_collection", r3d_core::DataKind::Collection).desc("Only objects in here; empty: all").show_if("collide=true"),
	]
}
pub fn members(doc: &Document, c: Id<Collection>) -> Vec<Id<Object>> {
	let mut l: Vec<Id<Object>> = doc.collection_tree(c).into_iter().filter_map(|c| doc.collections.get(c)).flat_map(|c| c.objects.clone()).filter(|o| doc.objects.get(*o).is_some()).collect();
	l.sort();
	l.dedup();
	l
}
pub fn objects(doc: &Document, own: Id<Object>, set: &Set) -> Vec<Id<Object>> {
	if !set.b("collide") {
		return Vec::new();
	}
	let l = match set.r::<Collection>("collision_collection") {
		Some(c) => members(doc, c),
		None => doc.scene_objects(doc.scene),
	};
	let mut l: Vec<_> = l.into_iter().filter(|o| *o != own && doc.objects.get(*o).is_some_and(|o| o.physics.iter().any(|p| p.kind == "collision" && p.show_viewport))).collect();
	l.sort();
	l
}

/// Triangles in a space of their own, which moves without bending; or bent anew every frame.
#[derive(Clone)]
struct Shape {
	geo: Arc<Geometry>,
	size: Mat3,
	p: Arc<Vec<Vec3>>,
	tris: Arc<Vec<[u32; 3]>>,
	bvh: Arc<Tris>,
	/// normals for telling the sides apart: of triangles, edges (opposite corner k) and vertices (Bærentzen & Aanæs 2005)
	face: Arc<Vec<Vec3>>,
	edge: Arc<Vec<[Vec3; 3]>>,
	vert: Arc<Vec<Vec3>>,
	closed: bool,
}
fn shape(geo: Arc<Geometry>, size: Mat3) -> Option<Shape> {
	let m = geo.mesh.as_ref().filter(|m| m.faces() > 0)?;
	let p: Vec<Vec3> = m.positions.iter().map(|p| size * *p).collect();
	let (c, _) = m.tris();
	let turned = size.determinant() < 0.0;
	let tris: Vec<[u32; 3]> = c.iter().map(|t| { let [a, b, c] = t.map(|c| m.corner_verts[c as usize]); if turned { [a, c, b] } else { [a, b, c] } }).collect();
	let bvh = Tris::new(&tris.par_iter().map(|t| t.map(|v| p[v as usize])).collect::<Vec<_>>());
	let face: Vec<Vec3> = tris.par_iter().map(|t| { let [a, b, c] = t.map(|v| p[v as usize]); (b - a).cross(c - a).normalize_or_zero() }).collect();
	let mut vert = vec![Vec3::ZERO; p.len()];
	let mut edges: rustc_hash::FxHashMap<(u32, u32), (Vec3, u32)> = Default::default();
	for (t, n) in tris.iter().zip(&face) {
		for k in 0..3 {
			let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
			let (u, v) = (p[b as usize] - p[a as usize], p[c as usize] - p[a as usize]);
			vert[a as usize] += *n * u.angle_between(v).max(0.0);
			let e = edges.entry((b.min(c), b.max(c))).or_default();
			e.0 += *n;
			e.1 += 1;
		}
	}
	let closed = edges.values().all(|e| e.1 == 2);
	let edge = tris.iter().map(|t| [0, 1, 2].map(|k| { let (b, c) = (t[(k + 1) % 3], t[(k + 2) % 3]); edges[&(b.min(c), b.max(c))].0 })).collect();
	Some(Shape { size, p: Arc::new(p), tris: Arc::new(tris), bvh: Arc::new(bvh), face: Arc::new(face), edge: Arc::new(edge), vert: Arc::new(vert), closed, geo })
}
#[derive(Clone, Copy, Debug)]
pub struct Pose {
	pub t: Vec3,
	pub r: Quat,
}
impl Pose {
	pub fn apply(&self, p: Vec3) -> Vec3 {
		self.t + self.r * p
	}
	pub fn back(&self, p: Vec3) -> Vec3 {
		self.r.conjugate() * (p - self.t)
	}
	pub fn mix(&self, o: &Pose, k: f32) -> Pose {
		Pose { t: self.t.lerp(o.t, k), r: self.r.slerp(o.r, k) }
	}
}
/// Place without size, and the size: a matrix is `pose * size`.
pub fn split(m: Mat4) -> (Pose, Mat3) {
	let (_, r, t) = r3d_core::decompose(m);
	(Pose { t, r: Quat::from_mat3(&r).normalize() }, r.transpose() * Mat3::from_mat4(m))
}
#[derive(Clone)]
pub struct Collider {
	pub id: Id<Object>,
	shape: Shape,
	/// corners a frame ago, when the shape bends
	old: Option<Arc<Vec<Vec3>>>,
	from: Pose,
	to: Pose,
	pub thickness: f32,
	pub friction: f32,
	pub bounce: f32,
	pub random: f32,
	pub permeable: f32,
	pub sticky: f32,
	pub kill: bool,
	both: bool,
	/// how far any point of it moves during the frame
	pub travel: f32,
}
#[derive(Clone, Copy, Debug)]
pub struct Contact {
	/// nearest point of the surface
	pub point: Vec3,
	/// towards the outside
	pub normal: Vec3,
	/// distance along the normal, negative inside
	pub dist: f32,
	/// velocity of the surface per frame
	pub moved: Vec3,
	pub which: usize,
	pub tri: u32,
}
#[derive(Clone, Default)]
pub struct Colliders {
	pub list: Vec<Collider>,
}
impl Colliders {
	/// Bring everything to the frame of the step; the first call has no motion.
	pub fn update(&mut self, step: &Step, own: Id<Object>, set: &Set) {
		self.update_with(step, own, set, None);
	}
	/// The same, and one more shape that has no collision settings of its own.
	pub fn update_with(&mut self, step: &Step, own: Id<Object>, set: &Set, more: Option<(Id<Object>, Arc<Geometry>)>) {
		let mut want = objects(step.doc(), own, set);
		want.extend(more.iter().map(|m| m.0));
		self.update_list(step, want, more);
	}
	/// Exactly these objects, whether they have collision settings or not.
	pub fn update_list(&mut self, step: &Step, want: Vec<Id<Object>>, more: Option<(Id<Object>, Arc<Geometry>)>) {
		let doc = step.doc();
		self.list.retain(|c| want.contains(&c.id));
		for id in want {
			let e = doc.objects.get(id).and_then(|o| o.physics.iter().find(|p| p.kind == "collision" && p.show_viewport)).and_then(Set::physics);
			let given = more.as_ref().filter(|m| m.0 == id).map(|m| m.1.clone());
			let Some(geo) = given.or_else(|| step.geometry(id)) else { continue };
			let (pose, size) = split(step.matrix(id));
			let at = self.list.iter().position(|c| c.id == id);
			let same = |s: &Shape| Arc::ptr_eq(&s.geo, &geo) || matches!((&s.geo.mesh, &geo.mesh), (Some(a), Some(b)) if a.positions.same(&b.positions) && a.corner_verts.same(&b.corner_verts));
			let kept = at.map(|i| &self.list[i]).filter(|c| same(&c.shape) && c.shape.size.abs_diff_eq(size, 1e-6)).map(|c| c.shape.clone());
			let bent = kept.is_none();
			let Some(s) = kept.or_else(|| shape(geo, size)) else {
				self.list.retain(|c| c.id != id);
				continue;
			};
			let new = |s: Shape| Collider { id, shape: s, old: None, from: pose, to: pose, thickness: 0.0, friction: 0.0, bounce: 0.0, random: 0.0, permeable: 0.0, sticky: 0.0, kill: false, both: false, travel: 0.0 };
			let i = match at {
				Some(i) => {
					let c = &mut self.list[i];
					c.from = c.to;
					c.to = pose;
					c.old = (bent && c.shape.p.len() == s.p.len()).then(|| c.shape.p.clone());
					if bent && c.old.is_none() {
						c.from = pose;
					}
					c.shape = s;
					i
				}
				None => {
					self.list.push(new(s));
					self.list.len() - 1
				}
			};
			let c = &mut self.list[i];
			if let Some(e) = &e {
				(c.thickness, c.friction, c.bounce, c.random, c.permeable, c.sticky, c.kill) = (e.f("thickness"), e.f("friction"), e.f("bounce"), e.f("randomness"), e.f("permeability"), e.f("stickiness"), e.b("kill"));
			}
			c.both = e.is_some_and(|e| e.b("both_sides")) || !c.shape.closed;
			c.travel = match &c.old {
				Some(o) => o.par_iter().zip(c.shape.p.par_iter()).map(|(a, b)| c.from.apply(*a).distance(c.to.apply(*b))).reduce(|| 0.0, f32::max),
				None => {
					let r = c.shape.p.par_iter().map(|p| p.length()).reduce(|| 0.0, f32::max);
					c.from.t.distance(c.to.t) + r * c.from.r.angle_between(c.to.r)
				}
			};
		}
		self.list.sort_by_key(|c| c.id);
	}
	pub fn is_empty(&self) -> bool {
		self.list.is_empty()
	}
	pub fn thickest(&self) -> f32 {
		self.list.iter().map(|c| c.thickness).fold(0.0, f32::max)
	}
	/// Changes whenever a surface or what it does to others does.
	pub fn state(&self, h: &mut Sum) {
		for c in &self.list {
			h.u(c.id.idx as u64);
			h.u(Arc::as_ptr(&c.shape.p) as u64);
			[c.thickness, c.friction, c.bounce, c.random, c.permeable, c.sticky, c.kill as u8 as f32].into_iter().for_each(|x| h.u(x.to_bits() as u64));
		}
	}
	pub fn travel(&self) -> f32 {
		self.list.iter().map(|c| c.travel).fold(0.0, f32::max)
	}
	/// Nearest surface within `reach` of `p`, at the share `k` of the frame. `was` is where the point came from: it tells the
	/// side of surfaces that have no inside, and what was crossed on the way.
	pub fn near(&self, p: Vec3, was: Vec3, k0: f32, k: f32, reach: f32) -> Option<Contact> {
		let mut best: Option<Contact> = None;
		for (which, c) in self.list.iter().enumerate() {
			if let Some(h) = c.near(p, was, k0, k, reach, which)
				&& best.is_none_or(|b| h.dist < b.dist)
			{
				best = Some(h);
			}
		}
		best
	}
	/// All surfaces within `reach`, one contact per object.
	pub fn each(&self, p: Vec3, was: Vec3, k0: f32, k: f32, reach: f32, mut f: impl FnMut(Contact)) {
		for (which, c) in self.list.iter().enumerate() {
			if let Some(h) = c.near(p, was, k0, k, reach, which) {
				f(h);
			}
		}
	}
	/// Distance to the nearest surface, up to `max`; a lower bound during the whole frame.
	pub fn room(&self, p: Vec3, max: f32) -> f32 {
		let mut d = max;
		for c in &self.list {
			let q = c.to.back(p);
			let far = d + c.travel;
			if let Some(h) = c.shape.bvh.nearest(q, far) {
				d = d.min(h.t - c.travel);
			}
		}
		d
	}
	pub fn inside(&self, p: Vec3) -> Option<usize> {
		self.list.iter().position(|c| c.shape.closed && c.shape.bvh.inside(c.to.back(p)))
	}
}
impl Collider {
	/// Nearest place of the surface as it stands at the share `k` of the frame, and the side `p` is on.
	pub fn contact(&self, p: Vec3, k: f32, reach: f32) -> Option<Contact> {
		self.near(p, p, k, k, reach, 0)
	}
	/// Does it move or bend during this frame?
	pub fn moves(&self) -> bool {
		self.travel > 1e-7 || self.old.is_some()
	}
	/// Corners in the world at the share `k` of the frame.
	pub fn bounds(&self, k: f32) -> (Vec3, Vec3) {
		let pose = self.pose(k);
		let grow = if self.old.is_some() { self.travel * (1.0 - k) } else { 0.0 };
		let (lo, hi) = self.shape.p.par_iter().with_min_len(4096).map(|p| { let q = pose.apply(*p); (q, q) }).reduce(|| (Vec3::MAX, Vec3::MIN), |a, b| (a.0.min(b.0), a.1.max(b.1)));
		(lo - grow, hi + grow)
	}
	pub fn triangles(&self) -> (&[Vec3], &[[u32; 3]]) {
		(&self.shape.p, &self.shape.tris)
	}
	pub fn bvh(&self) -> &Tris {
		&self.shape.bvh
	}
	pub fn closed(&self) -> bool {
		self.shape.closed
	}
	pub fn pose(&self, k: f32) -> Pose {
		if k >= 1.0 { self.to } else { self.from.mix(&self.to, k) }
	}
	/// Where a point of the surface goes during the whole frame.
	fn moved(&self, tri: u32, w: Vec3) -> Vec3 {
		let t = self.shape.tris[tri as usize];
		let at = |p: &[Vec3]| p[t[0] as usize] * w.x + p[t[1] as usize] * w.y + p[t[2] as usize] * w.z;
		let b = at(&self.shape.p);
		let a = self.old.as_ref().map_or(b, |o| at(o));
		self.to.apply(b) - self.from.apply(a)
	}
	fn near(&self, p: Vec3, was: Vec3, k0: f32, k: f32, reach: f32, which: usize) -> Option<Contact> {
		let s = &self.shape;
		let pose = self.pose(k);
		// a shape that bends is looked up at its last state; what is left of the motion goes into the answer
		let late = if self.old.is_some() { 1.0 - k } else { 0.0 };
		let lag = if late > 0.0 { self.travel * late } else { 0.0 };
		let q = pose.back(p);
		let path = q - self.pose(k0).back(was);
		// crossed on the way? then the place where it went through counts, however far behind it lies
		let len = path.length();
		let from = q - path;
		if self.both && len > 1e-9 {
			if let Some(h) = s.bvh.ray(from, path / len, len) {
				let n = s.face[h.tri as usize];
				let n = if n.dot(path) > 0.0 { -n } else { n };
				let m = self.moved(h.tri, h.w);
				return Some(Contact { point: pose.apply(h.point) - m * late, normal: pose.r * n, dist: (q - h.point).dot(n), moved: m, which, tri: h.tri });
			}
		} else if !self.both
			&& len > reach
			&& let Some(h) = s.bvh.ray(from, path / len, len).filter(|h| s.face[h.tri as usize].dot(path) < 0.0)
		{
			let n = s.face[h.tri as usize];
			let m = self.moved(h.tri, h.w);
			return Some(Contact { point: pose.apply(h.point) - m * late, normal: pose.r * n, dist: (q - h.point).dot(n), moved: m, which, tri: h.tri });
		}
		let h = s.bvh.nearest(q, reach + lag)?;
		let m = self.moved(h.tri, h.w);
		let point = pose.apply(h.point) - m * late;
		let d = p - point;
		// which side: the normal of the feature that is nearest
		let w = h.w;
		let t = s.tris[h.tri as usize];
		const E: f32 = 1e-5;
		let zero = [w.x < E, w.y < E, w.z < E];
		let n = match zero.iter().filter(|z| **z).count() {
			0 => s.face[h.tri as usize],
			1 => s.edge[h.tri as usize][zero.iter().position(|z| *z).unwrap()],
			_ => s.vert[t[zero.iter().position(|z| !*z).unwrap_or(0)] as usize],
		};
		let n = pose.r * n.normalize_or(Vec3::Z);
		let l = d.length();
		let out = if self.both {
			// the side it came from
			let side = (from - h.point).dot(s.face[h.tri as usize]);
			let n = if side < 0.0 { -(pose.r * s.face[h.tri as usize]) } else { pose.r * s.face[h.tri as usize] };
			if d.dot(n) >= 0.0 && l > 1e-7 { (d / l, l) } else { (n, d.dot(n)) }
		} else if d.dot(n) >= 0.0 {
			if l > 1e-7 { (d / l, l) } else { (n, 0.0) }
		} else if l > 1e-7 {
			(-d / l, -l)
		} else {
			(n, 0.0)
		};
		(out.1 <= reach).then_some(Contact { point, normal: out.0, dist: out.1, moved: m, which, tri: h.tri })
	}
}
