//! Rigid bodies and joints, on rapier (Apache-2.0). All bodies of a scene are one simulation: they push each other.
//!
//! The frame is cut into `substeps`, each of which rapier cuts again (`iterations`). Rapier's threads stay off: with them
//! the order of contacts, and so the last bits, would depend on the machine.
use crate::collide::{Pose, split};
use crate::engine::{self, Set, Solver, Step, View};
use crate::forces::{self, Fields, Weights};
use crate::frame::{Col, Frame};
use crate::p;
use anyhow::{Result, bail};
use glam::{Mat3, Mat4, Quat, Vec3, Vec4};
use r3d_core::defs::{Def, PropDef};
use r3d_core::{DataKind, Document, Id, Object};
use r3d_geom::parts;
use rapier3d::math as rm;
use rapier3d::prelude as rp;
use rapier3d::prelude::{ColliderBuilder, GenericJoint, JointAxesMask, JointAxis, MotorModel, PhysicsWorld, RigidBodyBuilder, RigidBodyHandle, RigidBodyType, SharedShape};
use parking_lot::Mutex;
use rustc_hash::FxHashMap;
use std::hash::Hasher;
use std::sync::Arc;

pub fn def() -> Def {
	Def::new("rigid_body", "Rigid Body", "body")
		.desc("A hard thing that falls, collides and is held by joints")
		.props([
			PropDef::choice("type", &["active", "passive"]).desc("Active bodies are moved by the simulation; passive ones only by hand and animation"),
			p("animated", false).desc("Follow the animation instead of the simulation. Key it to off to let the body go: it keeps its speed").show_if("type=active"),
			PropDef::choice("shape", &["convex", "box", "sphere", "capsule", "cylinder", "cone", "mesh", "parts", "compound"]).desc("What collides: a hull round the object, a simple shape along Z, the surface itself, several hulls that follow hollows, or the shapes of the child objects"),
			p("max_parts", 16).range(1.0, 128.0).desc("Hulls at most").show_if("shape=parts|mesh"),
			PropDef::choice("source", &["final", "base"]).desc("Shape with modifiers or without"),
			p("deforming", false).desc("The shape changes from frame to frame").show_if("type=passive"),
			PropDef::choice("mass_by", &["mass", "density"]).show_if("type=active"),
			p("mass", 1.0).min(0.0001).desc("Kilograms").show_if("mass_by=mass"),
			p("density", 1000.0).min(0.001).desc("Kilograms per cubic metre; water is 1000, wood about 600, steel 7800").show_if("mass_by=density"),
			p("friction", 0.5).min(0.0),
			p("bounce", 0.0).range(0.0, 1.0).desc("0 stays where it lands, 1 jumps back as high"),
			p("margin", 0.0).min(0.0).unit("length").desc("Room kept round the shape"),
			p("linear_damping", 0.0).min(0.0).desc("Share of the speed lost per second").show_if("type=active"),
			p("angular_damping", 0.05).min(0.0).desc("Share of the spin lost per second").show_if("type=active"),
			p("velocity", Vec3::ZERO).desc("Speed at the start, m/s").show_if("type=active"),
			p("spin", Vec3::ZERO).unit("angle").desc("Turning speed at the start, per second, about the world axes").show_if("type=active"),
			p("sleep", true).desc("Things that lie still rest until something touches them: faster and calmer").show_if("type=active"),
			p("start_asleep", false).desc("Do not move before something touches it").show_if("type=active"),
			p("lock_location", "").desc("World axes along which it cannot move: x, y, z, xy ...").show_if("type=active"),
			p("lock_rotation", "").desc("World axes about which it cannot turn").show_if("type=active"),
			p("groups", "1").desc("Groups this body is in, 1 to 32: 1, 3"),
			p("collides_with", "").desc("Groups it collides with; empty: all"),
			p("air_drag", 1.0).min(0.0).desc("How much moving air (wind, vortex, turbulence) takes hold").show_if("type=active"),
		])
		.props(forces::weights())
}
pub fn joint_def() -> Def {
	const LIN: &str = "type=slider|piston|generic|spring";
	const ANG: &str = "type=hinge|piston|generic|ball|spring";
	Def::new("joint", "Joint", "body").desc("Ties two rigid bodies together. The object it sits on gives the place and the axes: a hinge turns about Z, a slider and a piston move along X").props([
		PropDef::choice("type", &["fixed", "hinge", "slider", "piston", "ball", "generic", "spring", "motor"]),
		PropDef::reference("object1", DataKind::Object).desc("First body; empty: the world"),
		PropDef::reference("object2", DataKind::Object).desc("Second body; empty: the world"),
		p("enabled", true).desc("Key it to let go"),
		p("collide", false).desc("The two bodies still collide with each other"),
		p("breaks", false),
		p("strength", 100.0).min(0.0).desc("Force in newtons at which it breaks").show_if("breaks=true"),
		p("limit_linear", false).label("Limit Movement").show_if(LIN),
		p("linear_lower", Vec3::splat(-1.0)).unit("length").desc("Lowest place along X, Y and Z; above the highest: free").show_if("limit_linear=true"),
		p("linear_upper", Vec3::splat(1.0)).unit("length").show_if("limit_linear=true"),
		p("limit_angular", false).label("Limit Rotation").show_if(ANG),
		p("angular_lower", Vec3::splat(-std::f32::consts::FRAC_PI_4)).unit("angle").show_if("limit_angular=true"),
		p("angular_upper", Vec3::splat(std::f32::consts::FRAC_PI_4)).unit("angle").show_if("limit_angular=true"),
		p("stiffness", 100.0).min(0.0).desc("Newtons per metre").show_if("type=spring"),
		p("damping", 2.0).min(0.0).desc("Newtons per m/s").show_if("type=spring"),
		p("angular_stiffness", 0.0).min(0.0).show_if("type=spring"),
		p("angular_damping", 0.0).min(0.0).show_if("type=spring"),
		p("motor", false).show_if("type=hinge|slider|piston|motor").desc("Drive the joint"),
		p("motor_speed", 1.0).desc("m/s along X").show_if("type=slider|piston|motor"),
		p("motor_force", 100.0).min(0.0).desc("Newtons at most").show_if("type=slider|piston|motor"),
		p("motor_spin", 1.0).unit("angle").desc("Turn per second, about Z for a hinge and about X for the others").show_if("type=hinge|piston|motor"),
		p("motor_torque", 100.0).min(0.0).desc("Newton metres at most").show_if("type=hinge|piston|motor"),
		p("solid", 0).range(0.0, 200.0).desc("Extra work for long chains and heavy loads"),
	])
}
pub fn world_def() -> Def {
	Def::new("world", "Simulation", "scene").desc("What all simulations of a scene share").props([
		p("speed", 1.0).min(0.0).desc("Simulated seconds per second: 0.25 is slow motion. Can be animated"),
		p("substeps", 4).range(1.0, 200.0).desc("Steps per frame for rigid bodies; more for fast and small things"),
		p("iterations", 4).range(1.0, 100.0).desc("Solver passes per step: firmer stacks and joints"),
		p("frame_start", 0).desc("First frame of all simulations; 0 = that of the scene"),
		p("frame_end", 0).desc("Last frame of the rigid bodies, which then stay as they are; 0 = no end"),
		p("memory", 4096).range(16.0, 1_000_000.0).desc("Megabytes that worked out frames may take. Frames that had to go are worked out again when they are needed"),
		p("bake", "").desc("Folder with the baked frames of the rigid bodies; empty: worked out"),
	])
}
pub fn reads(doc: &Document) -> Vec<Id<Object>> {
	doc.scene_objects(doc.scene).into_iter().filter(|o| doc.objects.get(*o).unwrap().physics.iter().any(|p| p.show_viewport && matches!(p.kind.as_str(), "rigid_body" | "joint" | "force"))).collect()
}

fn v(p: Vec3) -> rm::Vector {
	rm::Vector::new(p.x, p.y, p.z)
}
fn w(p: rm::Vector) -> Vec3 {
	Vec3::new(p.x, p.y, p.z)
}
fn pose(p: &Pose) -> rm::Pose {
	rm::Pose::from_parts(v(p.t), rm::Rotation::from_xyzw(p.r.x, p.r.y, p.r.z, p.r.w))
}
fn back(p: &rm::Pose) -> Pose {
	Pose { t: w(p.translation), r: Quat::from_xyzw(p.rotation.x, p.rotation.y, p.rotation.z, p.rotation.w) }
}
fn finite(s: &str) -> u32 {
	s.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse::<u32>().ok()).filter(|n| (1..=32).contains(n)).fold(0, |a, n| a | 1 << (n - 1))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Moves {
	Free,
	/// follows its animation
	Led,
	/// has not moved yet
	Still,
}
#[derive(Clone)]
struct Body {
	id: Id<Object>,
	handle: RigidBodyHandle,
	/// what the matrix has beside turning and moving
	size: Mat3,
	moves: Moves,
	to: Pose,
	active: bool,
	/// cross sections along the own axes
	area: Vec3,
	drag: f32,
	weights: Weights,
	deforms: bool,
	/// settings may change with time
	live: bool,
}
#[derive(Clone)]
struct Tie {
	id: Id<Object>,
	handle: rp::ImpulseJointHandle,
	limit: f32,
	broken: bool,
	live: bool,
	on: bool,
}
pub struct Rigid {
	world: PhysicsWorld,
	bodies: Vec<Body>,
	ties: Vec<Tie>,
	time: f32,
}

type Parts = Vec<(rm::Pose, SharedShape)>;
/// Collision shape of points and triangles that are already as large as they are in the world.
fn shape(kind: &str, p: &[Vec3], tris: &[[u32; 3]], active: bool, most: usize) -> Result<Parts> {
	if p.is_empty() {
		bail!("nothing to collide with");
	}
	let (lo, hi) = p.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(*p), b.max(*p)));
	let mid = (lo + hi) * 0.5;
	let h = ((hi - lo) * 0.5).max(Vec3::splat(1e-4));
	let at = |r: rm::Rotation| rm::Pose::from_parts(v(mid), r);
	let plain = rm::Rotation::IDENTITY;
	// rapier's round shapes stand along Y
	let up = rm::Rotation::from_rotation_x(std::f32::consts::FRAC_PI_2);
	let r = h.x.max(h.y);
	let hull = |p: &[Vec3]| -> Option<SharedShape> { SharedShape::convex_hull(&parts::fewer(p, 64).into_iter().map(v).collect::<Vec<_>>()) };
	let boxed = || vec![(at(plain), SharedShape::cuboid(h.x, h.y, h.z))];
	Ok(match kind {
		"box" => boxed(),
		"sphere" => vec![(at(plain), SharedShape::ball(h.max_element()))],
		"capsule" => vec![(at(up), SharedShape::capsule_y((h.z - r).max(1e-4), r))],
		"cylinder" => vec![(at(up), SharedShape::cylinder(h.z, r))],
		"cone" => vec![(at(up), SharedShape::cone(h.z, r))],
		"mesh" if !active && !tris.is_empty() => {
			let f = rp::TriMeshFlags::FIX_INTERNAL_EDGES | rp::TriMeshFlags::DELETE_DEGENERATE_TRIANGLES;
			match SharedShape::trimesh_with_flags(p.iter().map(|p| v(*p)).collect(), tris.to_vec(), f) {
				Ok(s) => vec![(rm::Pose::IDENTITY, s)],
				Err(e) => bail!("the mesh cannot collide: {e:?}"),
			}
		}
		"mesh" | "parts" if tris.len() > 3 => {
			let l = hulls(p, tris, most.max(1))?;
			let l: Parts = l.iter().filter_map(|p| Some((rm::Pose::IDENTITY, hull(p)?))).collect();
			if l.is_empty() { boxed() } else { l }
		}
		_ => match hull(p) {
			Some(s) => vec![(rm::Pose::IDENTITY, s)],
			None => boxed(),
		},
	})
}
/// Taking a shape apart is slow, and every edit builds the bodies anew: what was asked for last is kept.
fn hulls(p: &[Vec3], tris: &[[u32; 3]], most: usize) -> Result<Arc<Vec<Vec<Vec3>>>> {
	static KEPT: Mutex<Vec<(u64, Arc<Vec<Vec<Vec3>>>)>> = Mutex::new(Vec::new());
	let mut h = rustc_hash::FxHasher::default();
	h.write(bytemuck::cast_slice(p));
	h.write(bytemuck::cast_slice(tris));
	h.write_usize(most);
	let key = h.finish();
	if let Some(x) = KEPT.lock().iter().find(|x| x.0 == key) {
		return Ok(x.1.clone());
	}
	let x = Arc::new(parts::split(p, tris, &parts::Options { parts: most, cells: 12_000, ..Default::default() })?);
	let mut k = KEPT.lock();
	if k.len() >= 256 {
		k.remove(0);
	}
	k.push((key, x.clone()));
	Ok(x)
}
/// Points and triangles of an object, with its size in them.
fn points(step: &Step, id: Id<Object>, size: Mat3, base: bool) -> (Vec<Vec3>, Vec<[u32; 3]>) {
	let own = step.doc().objects.get(id).and_then(|o| o.data_id::<r3d_core::Mesh>()).and_then(|m| step.doc().meshes.get(m));
	let g = if base && own.is_some() { None } else { step.geometry(id) };
	let mesh = g.as_ref().and_then(|g| g.mesh.as_ref()).or(own);
	let Some(m) = mesh else {
		let c = g.as_ref().and_then(|g| g.points.as_ref()).map(|m| m.positions.to_vec()).unwrap_or_default();
		return (c.into_iter().map(|p| size * p).collect(), Vec::new());
	};
	let p = m.positions.iter().map(|p| size * *p).collect();
	let flip = size.determinant() < 0.0;
	(p, m.tris().0.iter().map(|t| { let [a, b, c] = t.map(|c| m.corner_verts[c as usize]); if flip { [a, c, b] } else { [a, b, c] } }).collect())
}
fn colliders(step: &Step, id: Id<Object>, set: &Set, size: Mat3) -> Result<Parts> {
	let doc = step.doc();
	let active = set.s("type") == "active";
	let most = set.i("max_parts") as usize;
	let base = set.s("source") == "base";
	if set.s("shape") == "compound" {
		let (own, _) = split(step.matrix(id));
		let mut out = Parts::new();
		for (c, o) in doc.objects.iter().filter(|(c, _)| *c != id) {
			// below us, however deep
			let mut up = o.parent;
			let mut n = 0;
			while up != Id::NONE && up != id && n < 1000 {
				up = doc.objects.get(up).map_or(Id::NONE, |o| o.parent);
				n += 1;
			}
			if up != id {
				continue;
			}
			let e = o.physics.iter().find(|p| p.kind == "rigid_body").and_then(Set::physics);
			let kind = e.as_ref().map_or("convex".into(), |e| e.s("shape"));
			let (at, s) = split(step.matrix(c));
			let (p, t) = points(step, c, s, base);
			if p.is_empty() || kind == "compound" {
				continue;
			}
			let rel = Pose { t: own.back(at.t), r: own.r.conjugate() * at.r };
			out.extend(shape(&kind, &p, &t, active, most)?.into_iter().map(|(q, s)| (pose(&rel) * q, s)));
		}
		if out.is_empty() {
			bail!("{} has no children to take shapes from", doc.objects.get(id).unwrap().name);
		}
		return Ok(out);
	}
	let (p, t) = points(step, id, size, base);
	if p.is_empty() {
		// an empty or a light: a small ball where it is
		return Ok(vec![(rm::Pose::IDENTITY, SharedShape::ball(0.05))]);
	}
	shape(&set.s("shape"), &p, &t, active, most)
}
/// Part of a compound: another body does its work.
fn below_compound(doc: &Document, id: Id<Object>) -> bool {
	let mut up = doc.objects.get(id).map_or(Id::NONE, |o| o.parent);
	for _ in 0..1000 {
		let Some(o) = doc.objects.get(up) else { return false };
		if o.physics.iter().any(|p| p.kind == "rigid_body" && p.show_viewport && Set::physics(p).is_some_and(|s| s.s("shape") == "compound")) {
			return true;
		}
		up = o.parent;
	}
	false
}
fn entry<'a>(doc: &'a Document, id: Id<Object>, kind: &str) -> Option<Set<'a>> {
	doc.objects.get(id)?.physics.iter().find(|p| p.kind == kind && p.show_viewport).and_then(Set::physics)
}

pub fn make(step: &Step) -> Result<Box<dyn Solver>> {
	let doc = step.doc();
	let mut world = PhysicsWorld::new();
	// half a millimetre instead of five: a tower of things sinks into itself by that much at every floor
	world.integration_parameters.normalized_allowed_linear_error = 0.0005;
	let mut bodies = Vec::new();
	let mut ids = doc.scene_objects(doc.scene);
	ids.sort();
	for id in ids {
		let Some(set) = entry(doc, id, "rigid_body") else { continue };
		if below_compound(doc, id) {
			continue;
		}
		let o = doc.objects.get(id).unwrap();
		let active = set.s("type") == "active";
		let (at, size) = split(step.matrix(id));
		let led = active && set.b("animated");
		let moves = if !active { Moves::Still } else if led { Moves::Led } else { Moves::Free };
		let kind = match moves {
			Moves::Free => RigidBodyType::Dynamic,
			Moves::Led => RigidBodyType::KinematicPositionBased,
			Moves::Still => RigidBodyType::Fixed,
		};
		let mut l = rp::LockedAxes::empty();
		for (s, x, y, z) in [(set.s("lock_location"), rp::LockedAxes::TRANSLATION_LOCKED_X, rp::LockedAxes::TRANSLATION_LOCKED_Y, rp::LockedAxes::TRANSLATION_LOCKED_Z), (set.s("lock_rotation"), rp::LockedAxes::ROTATION_LOCKED_X, rp::LockedAxes::ROTATION_LOCKED_Y, rp::LockedAxes::ROTATION_LOCKED_Z)] {
			for (c, a) in [('x', x), ('y', y), ('z', z)] {
				if s.to_lowercase().contains(c) {
					l |= a;
				}
			}
		}
		let b = RigidBodyBuilder::new(kind)
			.pose(pose(&at))
			.linvel(v(set.v3("velocity")))
			.angvel(v(set.v3("spin")))
			.can_sleep(set.b("sleep") || set.b("start_asleep"))
			.sleeping(active && !led && set.b("start_asleep"))
			.ccd_enabled(active)
			.locked_axes(l)
			.user_data(id.idx as u128);
		let handle = world.bodies.insert(b);
		let parts = colliders(step, id, &set, size).map_err(|e| e.context(o.name.clone()))?;
		let volume: f32 = parts.iter().map(|p| p.1.mass_properties(1.0).mass()).sum();
		let density = if set.s("mass_by") == "density" { set.f("density") } else if volume > 1e-12 { set.f("mass") / volume } else { 1.0 };
		let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
		for (q, s) in &parts {
			let b = s.compute_aabb(q);
			lo = lo.min(w(b.mins));
			hi = hi.max(w(b.maxs));
		}
		add_colliders(&mut world, handle, parts, &set, density);
		if active && volume <= 1e-12 {
			// flat things have no volume to spread the mass in
			let d = hi - lo;
			let i = Vec3::new(d.y * d.y + d.z * d.z, d.x * d.x + d.z * d.z, d.x * d.x + d.y * d.y).max(Vec3::splat(1e-4)) / 12.0 * set.f("mass");
			world.bodies[handle].set_additional_mass_properties(rp::MassProperties::new(rm::Vector::ZERO, set.f("mass"), v(i)), false);
		}
		let d = hi - lo;
		bodies.push(Body {
			id,
			handle,
			size,
			moves,
			to: at,
			active,
			area: Vec3::new(d.y * d.z, d.x * d.z, d.x * d.y),
			drag: set.f("air_drag"),
			weights: Weights::of(&set),
			deforms: !active && set.b("deforming"),
			live: !o.anim.is_empty(),
		});
	}
	let mut r = Rigid { world, bodies, ties: Vec::new(), time: 0.0 };
	r.world.gravity = v(step.gravity());
	r.settings(step, true);
	r.tie(step);
	// velocities live between two steps: half a step back makes a fall follow the parabola exactly
	let h = r.step_length(step);
	let g = step.gravity();
	for b in r.bodies.iter().filter(|b| b.moves == Moves::Free) {
		let b2 = &mut r.world.bodies[b.handle];
		let lin = w(b2.linvel()) - g * b.weights.gravity * h * 0.5;
		if !b2.is_sleeping() {
			b2.set_linvel(v(lin), false);
		}
	}
	Ok(Box::new(r))
}
fn add_colliders(world: &mut PhysicsWorld, handle: RigidBodyHandle, parts: Parts, set: &Set, density: f32) {
	let (groups, with) = (finite(&set.s("groups")), finite(&set.s("collides_with")));
	let g = rp::InteractionGroups::new(rp::Group::from_bits_truncate(if groups == 0 { 1 } else { groups }), rp::Group::from_bits_truncate(if with == 0 { u32::MAX } else { with }), rp::InteractionTestMode::And);
	for (q, s) in parts {
		let c = ColliderBuilder::new(s).position(q).density(density).friction(set.f("friction")).restitution(set.f("bounce")).restitution_combine_rule(rp::CoefficientCombineRule::Max).friction_combine_rule(rp::CoefficientCombineRule::GeometricMean).contact_skin(set.f("margin")).collision_groups(g);
		world.colliders.insert_with_parent(c, handle, &mut world.bodies);
	}
}

impl Rigid {
	/// Length of rapier's innermost step.
	fn step_length(&self, step: &Step) -> f32 {
		step.dt / engine::world_i(step.doc(), "substeps").max(1) as f32 / engine::world_i(step.doc(), "iterations").max(1) as f32
	}
	/// Settings that may be animated.
	fn settings(&mut self, step: &Step, all: bool) {
		let doc = step.doc();
		self.world.gravity = v(step.gravity());
		self.world.integration_parameters.num_solver_iterations = engine::world_i(doc, "iterations").max(1) as usize;
		// contacts as hard as steps of this length bear (Catto 2024, soft step): the default lets a tower sink by centimetres
		self.world.integration_parameters.contact_softness.natural_frequency = 0.25 / self.step_length(step).max(1e-5);
		for b in self.bodies.iter_mut().filter(|b| all || b.live) {
			let Some(s) = entry(doc, b.id, "rigid_body") else { continue };
			b.weights = Weights::of(&s);
			b.drag = s.f("air_drag");
			let r = &mut self.world.bodies[b.handle];
			r.set_linear_damping(s.f("linear_damping"));
			r.set_angular_damping(s.f("angular_damping"));
			r.set_gravity_scale(b.weights.gravity, !all);
			for c in r.colliders().to_vec() {
				let c = &mut self.world.colliders[c];
				c.set_friction(s.f("friction"));
				c.set_restitution(s.f("bounce"));
			}
		}
	}
	fn tie(&mut self, step: &Step) {
		let doc = step.doc();
		let mut ids = doc.scene_objects(doc.scene);
		ids.sort();
		let of: FxHashMap<Id<Object>, (RigidBodyHandle, Pose)> = self.bodies.iter().map(|b| (b.id, (b.handle, b.to))).collect();
		let mut ground = None;
		for id in ids {
			let o = doc.objects.get(id).unwrap();
			for e in o.physics.iter().filter(|p| p.kind == "joint" && p.show_viewport) {
				let Some(s) = Set::physics(e) else { continue };
				let (at, _) = split(step.matrix(id));
				let mut end = |n: &str| match s.r::<Object>(n).and_then(|o| of.get(&o)) {
					Some(b) => *b,
					None => (*ground.get_or_insert_with(|| self.world.bodies.insert(RigidBodyBuilder::fixed())), Pose { t: Vec3::ZERO, r: Quat::IDENTITY }),
				};
				let (a, b) = (end("object1"), end("object2"));
				if a.0 == b.0 {
					continue;
				}
				let mut j = joint(&s);
				let frame = |p: &Pose| pose(&Pose { t: p.back(at.t), r: p.r.conjugate() * at.r });
				j.set_local_frame1(frame(&a.1));
				j.set_local_frame2(frame(&b.1));
				j.set_contacts_enabled(s.b("collide"));
				let on = s.b("enabled");
				j.set_enabled(on);
				let extra = s.i("solid").max(0) as usize;
				if extra > 0 {
					for h in [a.0, b.0] {
						let r = &mut self.world.bodies[h];
						r.set_additional_solver_iterations(r.additional_solver_iterations().max(extra));
					}
				}
				let handle = self.world.impulse_joints.insert(a.0, b.0, j, true);
				self.ties.push(Tie { id, handle, limit: if s.b("breaks") { s.f("strength") } else { f32::MAX }, broken: false, live: !o.anim.is_empty(), on });
			}
		}
	}
}
/// Axes of the object the joint sits on: a hinge turns about Z, the others move along X.
fn joint(s: &Set) -> GenericJoint {
	use JointAxesMask as M;
	let kind = s.s("type");
	let all = M::LIN_AXES | M::ANG_AXES;
	let locked = match kind.as_str() {
		"hinge" => all - M::ANG_Z,
		"slider" => all - M::LIN_X,
		"piston" => all - M::LIN_X - M::ANG_X,
		"ball" => M::LIN_AXES,
		"generic" | "spring" | "motor" => M::empty(),
		_ => all,
	};
	let mut j = GenericJoint::new(locked);
	const LIN: [JointAxis; 3] = [JointAxis::LinX, JointAxis::LinY, JointAxis::LinZ];
	const ANG: [JointAxis; 3] = [JointAxis::AngX, JointAxis::AngY, JointAxis::AngZ];
	let mut fixed = locked;
	for (axes, on, lo, hi) in [(LIN, "limit_linear", "linear_lower", "linear_upper"), (ANG, "limit_angular", "angular_lower", "angular_upper")] {
		if !s.b(on) {
			continue;
		}
		let (lo, hi) = (s.v3(lo), s.v3(hi));
		for (k, a) in axes.iter().enumerate() {
			let m: M = (*a).into();
			if locked.contains(m) || lo[k] > hi[k] {
				continue;
			}
			if lo[k] == hi[k] && lo[k] == 0.0 {
				fixed |= m;
			} else {
				j.set_limits(*a, [lo[k], hi[k]]);
			}
		}
	}
	if fixed != locked {
		j.lock_axes(fixed);
	}
	if kind == "spring" {
		for (axes, k, d) in [(LIN, s.f("stiffness"), s.f("damping")), (ANG, s.f("angular_stiffness"), s.f("angular_damping"))] {
			for a in axes {
				if !fixed.contains(a.into()) && (k > 0.0 || d > 0.0) {
					j.set_motor_model(a, MotorModel::ForceBased);
					j.set_motor(a, 0.0, 0.0, k, d);
				}
			}
		}
	}
	if s.b("motor") || kind == "motor" {
		let mut drive = |a: JointAxis, speed: f32, most: f32| {
			j.set_motor_model(a, MotorModel::AccelerationBased);
			j.set_motor_velocity(a, speed, 1e4);
			j.set_motor_max_force(a, most);
		};
		match kind.as_str() {
			"hinge" => drive(JointAxis::AngZ, s.f("motor_spin"), s.f("motor_torque")),
			"slider" => drive(JointAxis::LinX, s.f("motor_speed"), s.f("motor_force")),
			"piston" | "motor" => {
				drive(JointAxis::LinX, s.f("motor_speed"), s.f("motor_force"));
				drive(JointAxis::AngX, s.f("motor_spin"), s.f("motor_torque"));
			}
			_ => {}
		}
	}
	j
}

impl Solver for Rigid {
	fn step(&mut self, step: &Step) -> Result<()> {
		let doc = step.doc();
		let n = engine::world_i(doc, "substeps").max(1) as usize;
		let dt = step.dt / n as f32;
		self.settings(step, false);
		self.world.integration_parameters.dt = dt;
		if dt <= 0.0 {
			return Ok(());
		}
		let half = step.gravity() * self.step_length(step) * 0.5;
		// ---- who follows an animation, and who is let go now
		let mut led: Vec<(usize, Pose, Pose)> = Vec::new();
		for (i, b) in self.bodies.iter_mut().enumerate() {
			if b.moves == Moves::Free && !b.live {
				continue;
			}
			let (to, size) = split(step.matrix(b.id));
			let from = b.to;
			let r = &mut self.world.bodies[b.handle];
			if b.active && b.live {
				let Some(s) = entry(doc, b.id, "rigid_body") else { continue };
				let hold = s.b("animated");
				if hold && b.moves == Moves::Free {
					// taken by the hand again: from where it is
					b.moves = Moves::Led;
					b.to = back(r.position());
					r.set_body_type(RigidBodyType::KinematicPositionBased, true);
					led.push((i, b.to, to));
					b.to = to;
					b.size = size;
					continue;
				}
				if !hold && b.moves == Moves::Led {
					b.moves = Moves::Free;
					b.size = size;
					let (lin, ang) = (w(r.linvel()), w(r.angvel()));
					r.set_body_type(RigidBodyType::Dynamic, true);
					r.set_linvel(v(lin - half * b.weights.gravity), true);
					r.set_angvel(v(ang), true);
					continue;
				}
				if b.moves == Moves::Free {
					continue;
				}
			}
			b.to = to;
			b.size = size;
			let moved = !from.t.abs_diff_eq(to.t, 1e-7) || !(from.r.abs_diff_eq(to.r, 1e-7) || from.r.abs_diff_eq(-to.r, 1e-7));
			if moved && b.moves == Moves::Still {
				b.moves = Moves::Led;
				r.set_body_type(RigidBodyType::KinematicPositionBased, true);
			}
			if b.moves == Moves::Led {
				led.push((i, from, to));
			}
			if b.deforms {
				let old = r.colliders().to_vec();
				let s = entry(doc, b.id, "rigid_body").unwrap();
				let parts = colliders(step, b.id, &s, size)?;
				if old.len() == parts.len() {
					for (h, (_, s)) in old.iter().zip(parts) {
						self.world.colliders[*h].set_shape(s);
					}
				} else {
					for h in old {
						self.world.colliders.remove(h, &mut self.world.islands, &mut self.world.bodies, &mut self.world.soft_bodies, true);
					}
					add_colliders(&mut self.world, b.handle, parts, &s, 1.0);
				}
			}
		}
		for t in self.ties.iter_mut().filter(|t| t.live && !t.broken) {
			let on = entry(doc, t.id, "joint").is_none_or(|s| s.b("enabled"));
			if on != t.on {
				t.on = on;
				if let Some(j) = self.world.impulse_joints.get_mut(t.handle, true) {
					j.data.set_enabled(on);
				}
			}
			// motors and springs may be keyed too
			if let (Some(s), Some(j)) = (entry(doc, t.id, "joint"), self.world.impulse_joints.get_mut(t.handle, true)) {
				let mut n = joint(&s);
				(n.local_frame1, n.local_frame2) = (j.data.local_frame1, j.data.local_frame2);
				n.set_contacts_enabled(s.b("collide"));
				n.set_enabled(on);
				j.data = n;
				t.limit = if s.b("breaks") { s.f("strength") } else { f32::MAX };
			}
		}
		// ---- the frame
		let fields = Fields::new(step, None);
		let any = !fields.is_empty();
		for k in 0..n {
			let s = (k + 1) as f32 / n as f32;
			for (i, a, b) in &led {
				self.world.bodies[self.bodies[*i].handle].set_next_kinematic_position(pose(&a.mix(b, s)));
			}
			if any {
				for b in self.bodies.iter().filter(|b| b.moves == Moves::Free) {
					let r = &mut self.world.bodies[b.handle];
					let at = w(r.center_of_mass());
					let vel = w(r.linvel());
					let p = fields.at(at, vel, (k as f32 + 0.5) * dt, &b.weights);
					let mut f = p.acc * r.mass();
					if p.windy {
						let rel = p.air - vel;
						let l = rel.length();
						if l > 1e-6 {
							let d = back(r.position()).r.conjugate() * (rel / l);
							// half the density of air times the area it meets
							f += rel * l * 0.6 * b.drag * b.area.dot(d.abs());
						}
					}
					// air never pushes past its own speed within one step
					let most = if p.windy { (p.air - vel).length() / dt * r.mass() + p.acc.length() * r.mass() } else { f32::MAX };
					let f = f.clamp_length_max(most);
					r.reset_forces(false);
					let wake = f.length() > 0.05 * r.mass();
					if wake || !r.is_sleeping() {
						r.add_force(v(f), wake);
					}
				}
			}
			self.world.step();
			self.time += dt;
			for t in self.ties.iter_mut().filter(|t| t.limit < f32::MAX && !t.broken) {
				if let Some(j) = self.world.impulse_joints.get_mut(t.handle, false) {
					let i = j.impulses;
					let p = Vec3::new(i[0], i[1], i[2]).length() / dt * self.world.integration_parameters.num_solver_iterations as f32;
					if p > t.limit {
						t.broken = true;
						j.data.set_enabled(false);
						let (a, b) = (j.body1(), j.body2());
						for h in [a, b] {
							self.world.bodies[h].wake_up(true);
						}
					}
				}
			}
		}
		Ok(())
	}
	fn show(&self) -> Frame {
		let free: Vec<&Body> = self.bodies.iter().filter(|b| b.moves == Moves::Free).collect();
		let at: Vec<Pose> = free.iter().map(|b| back(self.world.bodies[b.handle].position())).collect();
		Frame::default()
			.with("id", Col::U(free.iter().map(|b| b.id.idx).collect()))
			.with("loc", Col::V(at.iter().map(|p| p.t).collect()))
			.with("rot", Col::Q(at.iter().map(|p| Vec4::from(p.r)).collect()))
			.with("sx", Col::V(free.iter().map(|b| b.size.x_axis).collect()))
			.with("sy", Col::V(free.iter().map(|b| b.size.y_axis).collect()))
			.with("sz", Col::V(free.iter().map(|b| b.size.z_axis).collect()))
	}
	fn copy(&self) -> Box<dyn Solver> {
		let w = &self.world;
		Box::new(Rigid {
			world: PhysicsWorld {
				gravity: w.gravity,
				integration_parameters: w.integration_parameters,
				islands: w.islands.clone(),
				broad_phase: w.broad_phase.clone(),
				narrow_phase: w.narrow_phase.clone(),
				bodies: w.bodies.clone(),
				colliders: w.colliders.clone(),
				impulse_joints: w.impulse_joints.clone(),
				multibody_joints: w.multibody_joints.clone(),
				..PhysicsWorld::new()
			},
			bodies: self.bodies.clone(),
			ties: self.ties.clone(),
			time: self.time,
		})
	}
	fn bytes(&self) -> usize {
		self.bodies.len() * 4096 + self.ties.len() * 1024
	}
}

/// Where the bodies are, between two frames.
pub fn matrices(doc: &Document, view: &View) -> FxHashMap<Id<Object>, Mat4> {
	let Some(a) = &view.a else { return Default::default() };
	let list = |f: &Frame| -> Vec<(u32, Pose, Mat3)> {
		let (l, r) = (f.v("loc"), f.q("rot"));
		let (x, y, z) = (f.v("sx"), f.v("sy"), f.v("sz"));
		f.u("id").iter().enumerate().map(|(i, id)| (*id, Pose { t: l[i], r: Quat::from_vec4(r[i]) }, Mat3::from_cols(x[i], y[i], z[i]))).collect()
	};
	let la = list(a);
	let lb = view.b.as_ref().map(|b| list(b));
	la.iter()
		.enumerate()
		.filter(|(_, x)| doc.objects.get(Id::new(x.0)).is_some())
		.map(|(i, x)| {
			let mut p = x.1;
			if let Some(l) = &lb
				&& let Some(y) = l.get(i).filter(|y| y.0 == x.0).or_else(|| l.iter().find(|y| y.0 == x.0))
			{
				p = p.mix(&y.1, view.k);
			}
			(Id::new(x.0), Mat4::from_rotation_translation(p.r, p.t) * Mat4::from_mat3(x.2))
		})
		.collect()
}
