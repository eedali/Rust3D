//! Whole rigs in one step: people, four-legged animals, chains.
//!
//! The deforming bones are their own FK controls. Constraints with driven influence lay the limbs over IK controls;
//! a property of the object (`props/leg_ik.L`) says which of the two counts.
use super::armature::{BoneSpec, build};
use super::pose::{constraint, put_constraint};
use super::{armature, list3, v3};
use crate::{fit, names};
use anyhow::{Result, anyhow, bail};
use glam::{Mat4, Quat, Vec3};
use r3d_core::*;
use r3d_eval::World;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

params! {
	Humanoid {
		/// Name of the new armature object
		name: String = "Rig".into(),
		/// Height in metres. Default: that of the meshes, or 1.75
		height: Option<f32>,
		/// Point on the ground between the feet. Default: below the meshes, or the origin
		location: Option<[f32; 3]>,
		/// Degrees about Z from looking along -Y. Default: read off the meshes, or 0
		facing: Option<f32>,
		/// Joints in world space that take the place of the usual ones; those left out follow from them. In the middle: hips waist chest upper_chest neck head top. On the left (`knee`, `knee.L`), and on the right only where the figure is uneven (`knee.R`): collar shoulder elbow wrist, thumb index middle ring pinky and thumb_tip ..., hip knee ankle ball toe heel
		points: BTreeMap<String, [f32; 3]>,
		/// Mesh objects the rig is fitted to; they should stand with the arms away from the body
		meshes: Vec<String>,
		/// Degrees the arms hang down where nothing else tells: 0 for a T pose, 45 for an A pose
		arm_angle: f32,
		/// Fingers per hand, 0 to 5
		fingers: usize = 5,
		/// IK controls with switches, foot roll and curling fingers; off = only the bones of the body
		controls: bool = true,
		/// Attach the meshes with automatic weights
		bind: bool,
	}
	Quadruped {
		/// Name of the new armature object
		name: String = "Rig".into(),
		/// Height of the shoulders in metres. Default: from the meshes, or 0.6
		height: Option<f32>,
		/// Length from the front to the hind legs over the height of the shoulders. Default: from the meshes, or 1
		length: Option<f32>,
		/// Point on the ground in the middle. Default: below the meshes, or the origin
		location: Option<[f32; 3]>,
		/// Degrees about Z from looking along -Y
		facing: f32,
		/// Joints in world space that take the place of the usual ones. In the middle: hips waist chest withers neck head nose tail tail_tip. On the left or right: hip knee ankle ball toe heel, blade shoulder elbow wrist front_ball front_toe front_heel
		points: BTreeMap<String, [f32; 3]>,
		/// Mesh objects whose size the rig takes. Only roughly: give `points` for a good fit
		meshes: Vec<String>,
		/// Bones of the neck
		neck: usize = 2,
		/// Bones of the tail; 0 = none
		tail: usize = 5,
		/// IK controls with switches and paw roll; off = only the bones of the body
		controls: bool = true,
		/// Attach the meshes with automatic weights
		bind: bool,
	}
	Chain {
		/// Armature object that gets the chain. Default: the active one; a new one when there is none
		armature: String,
		/// Name of the bones: tail.01, tail.02 ...; a side stays at the end (`ear.L`)
		name: String = "tail".into(),
		/// Bone the chain hangs on. Empty = none
		parent: String,
		/// Joints in world space, first the root
		points: Vec<[f32; 3]>,
		/// Without points: from here
		from: [f32; 3],
		/// to here
		to: Option<[f32; 3]>,
		/// Or: along this curve object
		curve: String,
		/// Bones, for `from`, `to` and `curve`
		#[schemars(range(max = 1000))]
		count: usize = 6,
		/// fk (plain bones) | curl (turning the first bone curls the whole chain) | ik (a control at the tip) | rope (a control at every joint; bones stretch between them) | spline (laid along the curve object)
		kind: String = "fk".into(),
		/// The bones move the mesh
		deform: bool = true,
		/// Segments per bone; more than 1 makes them bend smoothly
		segments: i32 = 1,
	}
}

/// Bones, constraints and switches of a rig that is being put together, in the space of the armature.
#[derive(Default)]
struct Plan {
	bones: Vec<BoneSpec>,
	/// owner, kind, target bone, parameters, switch: the property that says how much it counts, and whether 0 means full
	cons: Vec<Bound>,
	/// property of the object, value, highest value
	props: Vec<(String, f64)>,
	/// driven property, expression over `v`, property of the object
	drives: Vec<(String, String, String)>,
	euler: Vec<String>,
}
struct Bound {
	bone: String,
	kind: &'static str,
	target: String,
	params: Vec<(&'static str, Value)>,
	switch: String,
}
const FRONT: Vec3 = Vec3::NEG_Y;
const MECH: &str = "Mechanism";
const CONTROLS: &str = "Controls";

impl Plan {
	fn bone(&mut self, name: &str, parent: &str, head: Vec3, tail: Vec3, z: Vec3, collection: &str) {
		let tail = if tail.distance(head) < 1e-5 { head + Vec3::Z * 0.01 } else { tail };
		self.bones.push(BoneSpec { name: name.into(), parent: parent.into(), head: Some(list3(head)), tail: Some(list3(tail)), z_axis: Some(list3(z)), collection: collection.into(), ..Default::default() });
	}
	/// A control or helper whose axes are those of the armature.
	fn level(&mut self, name: &str, parent: &str, at: Vec3, size: f32, collection: &str) {
		self.bones.push(BoneSpec { name: name.into(), parent: parent.into(), head: Some(list3(at)), tail: Some(list3(at + Vec3::Y * size)), connected: Some(false), roll: Some(0.0), deform: false, collection: collection.into(), ..Default::default() });
	}
	/// A helper with the same rest position as another bone.
	fn twin(&mut self, name: &str, of: &str, parent: &str, collection: &str) {
		let b = self.bones.iter().find(|b| b.name == of).unwrap().clone();
		self.bones.push(BoneSpec { name: name.into(), parent: parent.into(), connected: Some(false), deform: false, collection: collection.into(), ..b });
	}
	fn tie(&mut self, bone: &str, kind: &'static str, target: &str, params: Vec<(&'static str, Value)>, switch: &str) {
		self.cons.push(Bound { bone: bone.into(), kind, target: target.into(), params, switch: switch.into() });
	}
	/// Three bones that a control can place: thigh, shin, foot (with toe), or arm, forearm, hand. `side` is `.L` or `.R`.
	#[allow(clippy::too_many_arguments)]
	fn leg(&mut self, side: &str, n: LegNames, parent: &str, p: [Vec3; 6], ik: f64, collection: &str, front: Vec3) {
		let [hip, knee, ankle, ball, toe, heel] = p;
		let f = |s: &str| format!("{s}{side}");
		let (up, low, foot, tip) = (f(n.up), f(n.low), f(n.foot), f(n.toe));
		self.bone(&up, parent, hip, knee, front, collection);
		self.bone(&low, &up, knee, ankle, front, collection);
		self.bone(&foot, &low, ankle, ball, Vec3::Z, collection);
		self.bone(&tip, &foot, ball, toe, Vec3::Z, collection);
		if ik < 0.0 {
			return;
		}
		let long = hip.distance(ankle);
		let size = ankle.distance(ball).max(0.2 * long);
		let ctrl = f(&format!("{}_ctrl", n.foot));
		let m = |s: &str| format!("mch_{}_{s}{side}", n.foot);
		// a foot rolls over its heel, its ball and the tip of its toes, each on top of the one before
		self.level(&ctrl, "root", ankle, size, CONTROLS);
		self.level(&m("heel"), &ctrl, heel, size * 0.3, MECH);
		self.level(&m("tip"), &m("heel"), toe, size * 0.3, MECH);
		self.level(&m("ball"), &m("tip"), ball, size * 0.3, MECH);
		self.twin(&m("ankle"), &foot, &m("ball"), MECH);
		self.twin(&f(&format!("{}_ctrl", n.toe)), &tip, &m("tip"), CONTROLS);
		let (sw, roll) = (f(n.switch), f(n.roll));
		self.props.extend([(sw.clone(), ik), (roll.clone(), 0.0)]);
		for (b, e) in [("heel", "radians(min(v, 0))"), ("ball", "radians(clamp(v, 0, 45))"), ("tip", "radians(max(v - 45, 0))")] {
			self.euler.push(m(b));
			self.drives.push((format!("pose/{}/rotation_euler/0", m(b)), e.into(), roll.clone()));
		}
		self.pole(side, n.pole, &low, &m("ankle"), &ctrl, [hip, knee, ankle], front, &sw);
		self.tie(&foot, "copy_rotation", &m("ankle"), vec![], &sw);
		self.tie(&tip, "copy_rotation", &f(&format!("{}_ctrl", n.toe)), vec![], &sw);
	}
	/// Two-bone IK with a control for the joint. The control goes where the foot or hand goes and turns with it, but
	/// only about the vertical: a joint that also followed the pitch of a foot would flip.
	#[allow(clippy::too_many_arguments)]
	fn pole(&mut self, side: &str, name: &str, low: &str, target: &str, ctrl: &str, p: [Vec3; 3], front: Vec3, switch: &str) {
		let long = p[0].distance(p[2]);
		let dir = (p[2] - p[0]).normalize_or(Vec3::NEG_Z);
		let flat = |v: Vec3| v - dir * dir.dot(v);
		let off = flat(p[1] - p[0]);
		let out = if off.length() > 1e-3 * long { off } else { flat(front) }.normalize_or(front);
		let (yaw, pole) = (format!("mch_{name}{side}"), format!("{name}{side}"));
		self.level(&yaw, "root", p[2], long * 0.1, MECH);
		self.level(&pole, &yaw, p[1] + out * long * 0.6, long * 0.12, CONTROLS);
		self.tie(&yaw, "copy_location", ctrl, vec![], "");
		self.tie(&yaw, "copy_rotation", ctrl, vec![("use_x", false.into()), ("use_y", false.into())], "");
		self.tie(low, "ik", target, vec![("chain_count", 2i64.into()), ("pole_subtarget", pole.as_str().into())], switch);
	}
	/// Make the object. `place` puts the space of the armature into the world.
	fn finish(self, s: &mut Session, name: &str, place: Mat4) -> Result<(Id<Object>, Json)> {
		let mut a = Armature { name: name.into(), ..Default::default() };
		build(&mut a, &self.bones)?;
		for c in &mut a.collections {
			(c.hidden, c.color) = match c.name.as_str() {
				MECH => (true, Vec3::splat(0.4)),
				CONTROLS => (false, Vec3::new(0.95, 0.7, 0.1)),
				"Left" => (false, Vec3::new(0.2, 0.5, 1.0)),
				"Right" => (false, Vec3::new(1.0, 0.25, 0.2)),
				_ => (false, Vec3::ZERO),
			};
		}
		a.active_bone = a.bones[0].name.clone();
		let arm = s.doc.armatures.add(a);
		let o = s.doc.spawn(Object::new(name, Some(arm.into())), None);
		s.doc.objects.get_mut(o).unwrap().set_basis(place);
		s.doc.select_only(&[o]);
		let me = DataRef::from(o);
		let x = s.doc.objects.get_mut(o).unwrap();
		x.show_in_front = true;
		x.props.extend(self.props.iter().map(|(n, v)| (n.clone(), Value::Float(*v))));
		for b in &self.euler {
			x.pose.entry(b.clone()).or_default().rotation_mode = RotationMode::Xyz;
		}
		let mut drives = self.drives;
		for c in self.cons {
			let mut k = constraint(&s.doc, c.kind, o, &c.target, &c.params);
			if k.params.contains_key("pole_subtarget") && c.params.iter().any(|p| p.0 == "pole_subtarget") {
				k.params.insert("pole_target".into(), Value::Ref(me));
			}
			let n = put_constraint(&mut s.doc, o, &c.bone, k);
			if !c.switch.is_empty() {
				drives.push((format!("pose/{}/constraints/{}/influence", reflect::seg(&c.bone), reflect::seg(&n)), "clamp(v, 0, 1)".into(), c.switch));
			}
		}
		let of = drives.into_iter().map(|(path, expression, prop)| Driver { path, expression, vars: vec![DriverVar { name: "v".into(), path: format!("self/props/{}", reflect::seg(&prop)), kind: "property".into(), ..Default::default() }], mute: false });
		s.doc.objects.get_mut(o).unwrap().anim.drivers.extend(of);
		let f = s.doc.active_scene().frame;
		s.go_to_frame(f);
		let x = s.doc.objects.get(o).unwrap();
		let a = s.doc.armatures.get(arm).unwrap();
		let mut by: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
		a.bones.iter().filter(|b| b.collection != MECH).for_each(|b| by.entry(&b.collection).or_default().push(&b.name));
		Ok((o, json!({ "object": x.name, "bones": a.bones.len(), "collections": by, "switches": self.props.iter().map(|p| (format!("objects/{}/props/{}", reflect::seg(&x.name), p.0), p.1.into())).collect::<serde_json::Map<String, Json>>() })))
	}
}
struct LegNames {
	up: &'static str,
	low: &'static str,
	foot: &'static str,
	toe: &'static str,
	switch: &'static str,
	roll: &'static str,
	pole: &'static str,
}
const LEG: LegNames = LegNames { up: "thigh", low: "shin", foot: "foot", toe: "toe", switch: "leg_ik", roll: "foot_roll", pole: "pole_leg" };
const FORELEG: LegNames = LegNames { up: "upper_arm", low: "forearm", foot: "front_foot", toe: "front_toe", switch: "front_ik", roll: "front_roll", pole: "pole_front" };

/// Joints: given ones, and for the rest what follows from those before them.
struct Joints {
	given: BTreeMap<String, Vec3>,
	p: BTreeMap<String, Vec3>,
}
impl Joints {
	/// `middle` and `sides` are the known names. Points without a side are those of the left one.
	fn new(given: impl IntoIterator<Item = (String, Vec3)>, middle: &[&str], sides: &[&str]) -> Result<Joints> {
		let mut g = BTreeMap::new();
		let mut right = Vec::new();
		for (n, p) in given {
			let (stem, side) = match n.strip_suffix(".L").map(|s| (s, 1)).or(n.strip_suffix(".R").map(|s| (s, -1))) {
				Some((s, k)) => (s.to_string(), k),
				None => (n.clone(), 0),
			};
			if middle.contains(&stem.as_str()) && side == 0 {
				g.insert(stem, p);
			} else if !sides.contains(&stem.as_str()) {
				bail!("points: there is no joint '{n}'; there are {} and, with a side, {}", middle.join(", "), sides.join(", "));
			} else if side < 0 {
				right.push((format!("{stem}.R"), p));
			} else {
				g.insert(format!("{stem}.R"), Vec3::new(-p.x, p.y, p.z));
				g.insert(format!("{stem}.L"), p);
			}
		}
		g.extend(right);
		Ok(Joints { given: g, p: BTreeMap::new() })
	}
	fn put(&mut self, n: &str, v: Vec3) -> Vec3 {
		let v = self.given.get(n).copied().unwrap_or(v);
		self.p.insert(n.into(), v);
		v
	}
	fn get(&self, n: &str) -> Vec3 {
		self.p[n]
	}
}
const FINGERS: [&str; 5] = ["thumb", "index", "middle", "ring", "pinky"];

/// Surface of mesh objects as they are shown, in world space.
fn surface(s: &Session, meshes: &[String]) -> Result<Vec<[Vec3; 3]>> {
	let w = World::new(&s.doc);
	let sc = s.doc.active_scene();
	let opt = r3d_eval::Options { time: sc.frame, render: false, aspect: 1.0, camera: sc.camera };
	let e = r3d_eval::Evaluator::new();
	let mut out = Vec::new();
	for n in meshes {
		let o = s.object(n)?;
		let g = e.geometry(&s.doc, &w, o, &opt);
		let Some(m) = g.as_ref().and_then(|g| g.mesh.as_ref()) else { bail!("'{n}' has no surface") };
		let at = w.matrix(o);
		let p: Vec<Vec3> = m.positions.iter().map(|p| at.transform_point3(*p)).collect();
		m.triangulate(|_, t| out.push(t.map(|i| p[m.corner_verts[i as usize] as usize])));
	}
	Ok(out)
}
fn attach(s: &mut Session, o: Id<Object>, meshes: &[String]) -> Result<Json> {
	let name = s.doc.objects.get(o).unwrap().name.clone();
	let r = s.run("armature.bind", json!({ "meshes": meshes, "armature": name }))?;
	s.doc.select_only(&[o]);
	Ok(r)
}

fn humanoid(s: &mut Session, a: Humanoid) -> Result<Json> {
	if a.fingers > 5 {
		bail!("fingers: a hand has 0 to 5 of them");
	}
	let found = if a.meshes.is_empty() { None } else { fit::fit(surface(s, &a.meshes)?, a.facing.map(f32::to_radians)) };
	if a.bind && a.meshes.is_empty() {
		bail!("bind: name the mesh objects with `meshes`");
	}
	let turn = Quat::from_rotation_z(found.as_ref().map(|f| f.facing).or(a.facing.map(f32::to_radians)).unwrap_or(0.0));
	let base = a.location.map(v3).or(found.as_ref().map(|f| f.ground)).unwrap_or_default();
	let back = |p: &[f32; 3]| turn.inverse() * (v3(*p) - base);
	let h = a.height.or(found.as_ref().map(|f| f.height)).or(a.points.get("top").map(|p| back(p).z)).unwrap_or(1.75);
	if !(h > 1e-4 && h.is_finite()) {
		bail!("height has to be above 0");
	}
	let mut given: BTreeMap<String, Vec3> = found.as_ref().map(|f| f.points.clone()).unwrap_or_default();
	let tip = given.remove("tip");
	let seen: Vec<String> = given.keys().cloned().collect();
	a.points.keys().for_each(|n| if let Some(n) = n.strip_suffix(".L") { given.remove(n); });
	given.extend(a.points.iter().map(|(n, p)| (n.clone(), back(p))));
	let mut sides: Vec<String> = ["collar", "shoulder", "elbow", "wrist", "hip", "knee", "ankle", "ball", "toe", "heel"].map(String::from).to_vec();
	sides.extend(FINGERS.iter().flat_map(|f| [f.to_string(), format!("{f}_tip")]));
	let mut j = Joints::new(given, &["hips", "waist", "chest", "upper_chest", "neck", "head", "top"], &sides.iter().map(String::as_str).collect::<Vec<_>>())?;

	let v = |x: f32, y: f32, z: f32| Vec3::new(x, y, z) * h;
	let hips = j.put("hips", v(0.0, 0.0, 0.53));
	let neck = j.put("neck", v(0.0, 0.012, 0.82) + Vec3::new(hips.x, hips.y, 0.0));
	for (n, t, y) in [("waist", 0.24, -0.008), ("chest", 0.55, 0.002), ("upper_chest", 0.78, 0.008)] {
		j.put(n, hips.lerp(neck, t) + v(0.0, y, 0.0));
	}
	let head = j.put("head", neck + v(0.0, -0.008, 0.05));
	let top = j.put("top", Vec3::new(head.x, head.y, h));
	let mut k = Plan::default();
	k.level("root", "", Vec3::ZERO, 0.2 * h, if a.controls { CONTROLS } else { "Body" });
	for (n, parent, from, to) in [("hips", "root", "hips", "waist"), ("spine", "hips", "waist", "chest"), ("chest", "spine", "chest", "upper_chest"), ("upper_chest", "chest", "upper_chest", "neck"), ("neck", "upper_chest", "neck", "head"), ("head", "neck", "head", "top")] {
		k.bone(n, parent, j.get(from), j.get(to), FRONT, "Body");
	}
	let ik = |v: f64| if a.controls { v } else { -1.0 };
	for (side, x) in [(".L", 1.0), (".R", -1.0)] {
		let v = |a: f32, b: f32, c: f32| Vec3::new(a * x, b, c) * h;
		let f = |s: &str| format!("{s}{side}");
		let group = if x > 0.0 { "Left" } else { "Right" };
		// arm
		let collar = j.put(&f("collar"), neck + v(0.012, -0.006, -0.02));
		let shoulder = j.put(&f("shoulder"), neck + v(0.1, 0.0, -0.01));
		let (sin, cos) = a.arm_angle.to_radians().sin_cos();
		let wrist = j.put(&f("wrist"), shoulder + v(cos * 0.31, 0.0, -sin * 0.31));
		let long = shoulder.distance(wrist);
		let elbow = j.put(&f("elbow"), shoulder.lerp(wrist, 0.53) + Vec3::Y * 0.025 * long);
		// the hand goes on where the arm goes; its size is that of the mesh when that was found
		let along = tip.map(|t| Vec3::new(t.x * x, t.y, t.z) - wrist).filter(|d| d.length() > 0.03 * h);
		let size = along.map_or(0.105 * h, |d| d.length());
		let d = along.unwrap_or(wrist - elbow).normalize_or(Vec3::X * x);
		let front = (FRONT - d * d.dot(FRONT)).normalize_or(Vec3::NEG_Z);
		let palm = d.cross(front) * x;
		let hand = |a: f32, b: f32, c: f32| wrist + (d * a + front * b - palm * c) * size;
		k.bone(&f("shoulder"), "upper_chest", collar, shoulder, FRONT, group);
		k.bone(&f("upper_arm"), &f("shoulder"), shoulder, elbow, FRONT, group);
		k.bone(&f("forearm"), &f("upper_arm"), elbow, wrist, FRONT, group);
		let knuckle = j.given.get(&f("middle")).copied().unwrap_or(hand(0.52, 0.03, 0.0));
		k.bone(&f("hand"), &f("forearm"), wrist, knuckle, palm, group);
		if a.controls {
			let (sw, ctrl) = (f("arm_ik"), f("hand_ctrl"));
			k.level(&ctrl, "root", wrist, size, CONTROLS);
			k.twin(&f("mch_hand"), &f("hand"), &ctrl, MECH);
			k.props.push((sw.clone(), 0.0));
			k.pole(side, "pole_arm", &f("forearm"), &f("mch_hand"), &ctrl, [shoulder, elbow, wrist], Vec3::Y, &sw);
			k.tie(&f("hand"), "copy_rotation", &f("mch_hand"), vec![], &sw);
		}
		let shape = [(hand(0.14, 0.17, -0.04), hand(0.5, 0.42, -0.1)), (hand(0.51, 0.18, 0.0), hand(0.93, 0.2, 0.0)), (hand(0.53, 0.06, 0.0), hand(1.0, 0.06, 0.0)), (hand(0.51, -0.06, 0.0), hand(0.94, -0.07, 0.0)), (hand(0.47, -0.17, 0.0), hand(0.81, -0.2, 0.0))];
		for (n, (from, to)) in FINGERS.iter().zip(shape).take(a.fingers) {
			let from = j.put(&f(n), from);
			let to = j.put(&f(&format!("{n}_tip")), to);
			let z = if *n == "thumb" { palm - front } else { palm };
			// a little bent, so that they know which way to go
			let at = |t: f32, up: f32| from.lerp(to, t) - palm * up * from.distance(to);
			let joints = [from, at(0.42, 0.02), at(0.73, 0.02), to];
			for i in 0..3 {
				let name = |i: usize| f(&format!("{n}.{:02}", i + 1));
				k.bone(&name(i), &if i == 0 { f("hand") } else { name(i - 1) }, joints[i], joints[i + 1], z, group);
				if i > 0 && a.controls {
					k.tie(&name(i), "copy_rotation", &name(0), vec![("mix_mode", "add".into()), ("use_y", false.into()), ("use_z", false.into()), ("target_space", "local".into()), ("owner_space", "local".into())], "finger_curl");
				}
			}
		}
		// leg
		let hip = j.put(&f("hip"), hips + v(0.052, 0.0, -0.02));
		let ankle = j.put(&f("ankle"), v(0.055, 0.012, 0.045) + Vec3::new(hips.x, hips.y, 0.0));
		let knee = j.put(&f("knee"), hip.lerp(ankle, 0.49) - Vec3::Y * 0.02 * hip.distance(ankle));
		let ball = j.put(&f("ball"), Vec3::new(ankle.x, ankle.y, 0.0) + v(0.005, -0.072, 0.012));
		let toe = j.put(&f("toe"), ball + v(0.0, -0.042, -0.002));
		let heel = j.put(&f("heel"), Vec3::new(ankle.x, ankle.y, 0.0) + v(0.0, 0.028, 0.0));
		k.leg(side, LEG, "hips", [hip, knee, ankle, ball, toe, heel], ik(1.0), group, FRONT);
	}
	if a.controls && a.fingers > 0 {
		k.props.push(("finger_curl".into(), 1.0));
	}
	let _ = top;
	let (o, mut out) = k.finish(s, &a.name, Mat4::from_rotation_translation(turn, base))?;
	if !a.meshes.is_empty() {
		out["fitted"] = json!(seen);
	}
	if a.bind {
		out["bind"] = attach(s, o, &a.meshes)?;
	}
	Ok(out)
}

fn quadruped(s: &mut Session, a: Quadruped) -> Result<Json> {
	if a.bind && a.meshes.is_empty() {
		bail!("bind: name the mesh objects with `meshes`");
	}
	let turn = Quat::from_rotation_z(a.facing.to_radians());
	let (mut h, mut l) = (a.height, a.length);
	let mut ground = a.location.map(v3);
	if !a.meshes.is_empty() {
		let (lo, hi) = surface(s, &a.meshes)?.iter().flatten().fold((Vec3::MAX, Vec3::MIN), |b, p| {
			let p = turn.inverse() * *p;
			(b.0.min(p), b.1.max(p))
		});
		if lo.x > hi.x {
			bail!("the meshes have no surface");
		}
		// the head carries a third of the height, nose and tail stick out by three quarters of the body
		h = h.or(Some((hi.z - lo.z) / 1.42));
		l = l.or(Some((hi.y - lo.y) / (h.unwrap() * 1.9)));
		ground = ground.or(Some(turn * Vec3::new((lo.x + hi.x) * 0.5, lo.y + (hi.y - lo.y) * 0.53, lo.z)));
	}
	let (h, l, base) = (h.unwrap_or(0.6), l.unwrap_or(1.0), ground.unwrap_or_default());
	if !(h > 1e-4 && h.is_finite() && l > 0.0 && l.is_finite()) {
		bail!("height and length have to be above 0");
	}
	let given = a.points.iter().map(|(n, p)| (n.clone(), turn.inverse() * (v3(*p) - base)));
	let mut j = Joints::new(given, &["hips", "waist", "chest", "withers", "neck", "head", "nose", "tail", "tail_tip"], &["hip", "knee", "ankle", "ball", "toe", "heel", "blade", "shoulder", "elbow", "wrist", "front_ball", "front_toe", "front_heel"])?;
	let v = |x: f32, y: f32, z: f32| Vec3::new(x, y * l, z) * h;
	let hips = j.put("hips", v(0.0, 0.42, 0.97));
	let withers = j.put("withers", v(0.0, -0.4, 1.0));
	let waist = j.put("waist", hips.lerp(withers, 0.3) + v(0.0, 0.0, 0.02));
	let chest = j.put("chest", hips.lerp(withers, 0.65) + v(0.0, 0.0, 0.0));
	let neck = j.put("neck", withers + v(0.0, -0.1, 0.05));
	let head = j.put("head", neck + Vec3::new(0.0, -0.28, 0.32) * h);
	let nose = j.put("nose", head + Vec3::new(0.0, -0.32, -0.08) * h);
	let mut k = Plan::default();
	k.level("root", "", Vec3::ZERO, 0.4 * h, if a.controls { CONTROLS } else { "Body" });
	// the hips turn about the hind legs, and the spine goes forwards from there
	k.bone("hips", "root", hips, waist, Vec3::Z, "Body");
	k.bone("spine", "hips", waist, chest, Vec3::Z, "Body");
	k.bone("chest", "spine", chest, withers, Vec3::Z, "Body");
	let mut last = "chest".to_string();
	let n = a.neck.clamp(1, 16);
	for i in 0..n {
		let name = if n == 1 { "neck".into() } else { format!("neck.{:02}", i + 1) };
		k.bone(&name, &last, neck.lerp(head, i as f32 / n as f32), neck.lerp(head, (i + 1) as f32 / n as f32), Vec3::Z, "Body");
		last = name;
	}
	k.bone("head", &last, head, nose, Vec3::Z, "Body");
	if a.tail > 0 {
		let root = j.put("tail", hips + v(0.0, 0.16, 0.0));
		let tip = j.put("tail_tip", root + Vec3::new(0.0, 0.45, -0.4) * h);
		let n = a.tail.min(64);
		let at = |i: usize| {
			let t = i as f32 / n as f32;
			root.lerp(tip, t) + Vec3::Z * 0.12 * h * 4.0 * t * (1.0 - t) * 0.5
		};
		for i in 0..n {
			let name = |i: usize| format!("tail.{:02}", i + 1);
			k.bone(&name(i), &if i == 0 { "hips".into() } else { name(i - 1) }, at(i), at(i + 1), Vec3::Z, "Body");
			if i > 0 && a.controls {
				k.tie(&name(i), "copy_rotation", &name(0), vec![("mix_mode", "add".into()), ("target_space", "local".into()), ("owner_space", "local".into())], "tail_curl");
			}
		}
		if a.controls && n > 1 {
			k.props.push(("tail_curl".into(), 0.0));
		}
	}
	let ik = if a.controls { 1.0 } else { -1.0 };
	for (side, x) in [(".L", 1.0), (".R", -1.0)] {
		let w = |a: f32, b: f32, c: f32| Vec3::new(a * x, b, c) * h;
		let f = |s: &str| format!("{s}{side}");
		let group = if x > 0.0 { "Left" } else { "Right" };
		let mut leg = |names: [&str; 6], p: [Vec3; 6]| {
			let mut out = p;
			// joints below a moved one move along, down to the ground
			for i in 0..6 {
				let on = if i == 0 { Vec3::ZERO } else { out[(i - 1).min(3)] - p[(i - 1).min(3)] };
				let on = if i >= 3 { Vec3::new(on.x, on.y, 0.0) } else { on };
				out[i] = j.put(&f(names[i]), p[i] + on);
			}
			out
		};
		let y = hips.y;
		let hind = leg(["hip", "knee", "ankle", "ball", "toe", "heel"], [w(0.11, 0.0, 0.86), w(0.13, -0.12, 0.54), w(0.13, 0.13, 0.27), w(0.13, 0.08, 0.04), w(0.13, -0.05, 0.015), w(0.13, 0.11, 0.0)].map(|p| p + Vec3::Y * y));
		k.leg(side, LEG, "hips", hind, ik, group, FRONT);
		let y = withers.y;
		let fore = leg(["shoulder", "elbow", "wrist", "front_ball", "front_toe", "front_heel"], [w(0.12, -0.13, 0.72), w(0.12, 0.06, 0.52), w(0.12, 0.03, 0.2), w(0.12, 0.0, 0.04), w(0.12, -0.12, 0.015), w(0.12, 0.05, 0.0)].map(|p| p + Vec3::Y * y));
		let blade = j.put(&f("blade"), withers + w(0.07, 0.03, -0.02));
		k.bone(&f("shoulder"), "chest", blade, fore[0], FRONT, group);
		k.leg(side, FORELEG, &f("shoulder"), fore, ik, group, FRONT);
	}
	let (o, mut out) = k.finish(s, &a.name, Mat4::from_rotation_translation(turn, base))?;
	if a.bind {
		out["bind"] = attach(s, o, &a.meshes)?;
	}
	Ok(out)
}

fn chain(s: &mut Session, a: Chain) -> Result<Json> {
	if !["fk", "curl", "ik", "rope", "spline"].contains(&a.kind.as_str()) {
		bail!("kind: '{}' is not one of fk, curl, ik, rope, spline", a.kind);
	}
	let curve = if a.curve.is_empty() { None } else { Some(s.object(&a.curve)?) };
	if a.kind == "spline" && curve.is_none() {
		bail!("name the curve object the chain is laid along with `curve`");
	}
	let n = a.count.clamp(1, 512);
	let points: Vec<Vec3> = if a.points.len() > 1 {
		a.points.iter().map(|p| v3(*p)).collect()
	} else if let Some(c) = curve {
		let at = World::new(&s.doc).matrix(c);
		let path = s.doc.objects.get(c).unwrap().data_id::<Curve>().and_then(|c| crate::path::path_of(&s.doc, c)).ok_or_else(|| anyhow!("'{}' is not a curve", a.curve))?;
		(0..=n).map(|i| at.transform_point3(path.at(i as f32 / n as f32 * if path.cyclic { 0.999 } else { 1.0 }).p)).collect()
	} else {
		let (from, to) = (v3(a.from), v3(a.to.ok_or_else(|| anyhow!("say where the chain goes: `points`, `from` and `to`, or `curve`"))?));
		(0..=n).map(|i| from.lerp(to, i as f32 / n as f32)).collect()
	};
	if points.windows(2).any(|w| w[0].distance(w[1]) < 1e-6) {
		bail!("two joints of the chain are at the same place");
	}
	let (o, arm) = match armature(s, &a.armature) {
		Ok(x) => x,
		Err(e) if !a.armature.is_empty() => return Err(e),
		Err(_) => {
			let arm = s.doc.armatures.add(Armature { name: "Armature".into(), ..Default::default() });
			let o = s.doc.spawn(Object::new("Armature", Some(arm.into())), None);
			s.doc.select_only(&[o]);
			(o, arm)
		}
	};
	let x = s.doc.armatures.get(arm).unwrap();
	if !a.parent.is_empty() && x.bone(&a.parent).is_none() {
		bail!("no bone '{}' to hang the chain on", a.parent);
	}
	let back = super::armature::into_bones(s, o)?;
	let p: Vec<Vec3> = points.iter().map(|p| back.transform_point3(*p)).collect();
	let side = names::side_of(&a.name);
	let stem = if side == 0 { a.name.clone() } else { a.name.trim_end_matches(".L").trim_end_matches(".R").to_string() };
	let side = if stem == a.name { 0 } else { side };
	let name = |i: usize| names::with_side(&format!("{stem}.{:02}", i + 1), side);
	let ctrl = |i: usize| names::with_side(&format!("{stem}_ctrl.{:02}", i + 1), side);
	if x.bone(&name(0)).is_some() {
		bail!("there is a bone '{}' already; give the chain another name", name(0));
	}
	let n = p.len() - 1;
	let mut k = Plan::default();
	// one direction across for the whole chain, carried along without twist
	let line = (p[n] - p[0]).normalize_or(Vec3::Y);
	let mut z = [Vec3::Z, Vec3::NEG_Y, Vec3::X].into_iter().min_by(|a, b| a.dot(line).abs().total_cmp(&b.dot(line).abs())).unwrap();
	let long: f32 = p.windows(2).map(|w| w[0].distance(w[1])).sum::<f32>() / n as f32;
	let local = |mix: &'static str| vec![("mix_mode", mix.into()), ("target_space", "local".into()), ("owner_space", "local".into())];
	if a.kind == "rope" {
		(0..=n).for_each(|i| k.level(&ctrl(i), &a.parent, p[i], long * 0.4, CONTROLS));
	}
	for i in 0..n {
		let d = (p[i + 1] - p[i]).normalize();
		z = (z - d * d.dot(z)).normalize_or(d.any_orthonormal_vector());
		let parent = if i == 0 || a.kind == "rope" { a.parent.clone() } else { name(i - 1) };
		k.bone(&name(i), &parent, p[i], p[i + 1], z, "");
		let b = k.bones.last_mut().unwrap();
		(b.deform, b.segments) = (a.deform, a.segments);
		b.connected = Some(i > 0 && a.kind != "rope");
		match a.kind.as_str() {
			"curl" if i > 0 => k.tie(&name(i), "copy_rotation", &name(0), local("add"), ""),
			"rope" => {
				k.tie(&name(i), "copy_location", &ctrl(i), vec![], "");
				k.tie(&name(i), "stretch_to", &ctrl(i + 1), vec![("rest_length", (p[i].distance(p[i + 1])).into())], "");
			}
			_ => {}
		}
	}
	if a.kind == "ik" {
		k.level(&ctrl(0), if a.parent.is_empty() { "" } else { &a.parent }, p[n], long * 0.6, CONTROLS);
		k.tie(&name(n - 1), "ik", &ctrl(0), vec![("chain_count", (n as i64).into())], "");
	}
	let x = s.doc.armatures.get_mut(arm).unwrap();
	let at = build(x, &k.bones)?;
	x.active_bone = name(0);
	let made: Vec<String> = at.iter().map(|i| x.bones[*i].name.clone()).collect();
	for c in k.cons {
		let q = constraint(&s.doc, c.kind, o, &c.target, &c.params);
		put_constraint(&mut s.doc, o, &c.bone, q);
	}
	if a.kind == "spline" {
		let q = constraint(&s.doc, "spline_ik", curve.unwrap(), "", &[("chain_count", (n as i64).into())]);
		put_constraint(&mut s.doc, o, &name(n - 1), q);
	}
	let of = s.doc.objects.get(o).unwrap().name.clone();
	let (controls, bones): (Vec<String>, Vec<String>) = made.into_iter().partition(|b| b.contains("_ctrl"));
	Ok(json!({ "object": of, "bones": bones, "controls": controls }))
}

pub fn register(r: &mut Registry) {
	r.add::<Humanoid, _, _>("rig.humanoid", "Human Rig", "Make a rig for a person: spine, arms and legs with IK/FK switches, foot roll and fingers. Fits itself to a mesh, to given joints, or takes usual proportions.", humanoid).menu("Add/Armature");
	r.add::<Quadruped, _, _>("rig.quadruped", "Quadruped Rig", "Make a rig for a four-legged animal: spine, neck, tail, and four legs with IK/FK switches and paw roll.", quadruped).menu("Add/Armature");
	r.add::<Chain, _, _>("rig.chain", "Bone Chain", "Add a chain of bones for a tail, a rope, hair or a tentacle, with controls of the wished kind.", chain).menu("Add/Armature");
}
