//! Constraints: what they are called, what can be set, and what they do to the matrix of their owner. The same functions
//! serve objects and pose bones; the spaces they work in are the only difference.
use crate::bones::{Mount, Rig, rig_of};
use crate::bvh;
use crate::path::{self, Path};
use glam::{Mat3, Mat4, Quat, Vec3};
use r3d_core::defs::{self, Def, DefKind, PropDef};
use r3d_core::{Action, Armature, Constraint, Curve, DataKind, Document, Id, Mesh, Object, PoseBone, RotationMode, Value, decompose, euler_mat, mat_euler};
use r3d_eval::{ConstraintCtx, World};
use std::cell::OnceCell;
use std::sync::Arc;

/// The bone that owns a constraint, in an armature that is being solved.
#[derive(Clone, Copy)]
pub struct Side<'a> {
	pub rig: &'a Rig,
	pub pose: &'a [Mat4],
	pub bone: usize,
}
pub struct Ctx<'a> {
	pub doc: &'a Document,
	pub world: &'a World,
	pub con: &'a Constraint,
	/// looked up when a parameter is missing
	def: OnceCell<Option<Arc<Def>>>,
	pub owner: Id<Object>,
	/// object: the space its location is given in; bone: the armature object
	pub parent: Mat4,
	pub side: Option<Side<'a>>,
}

/// What a matrix is looked at from. A bone's own channels do not have to go through one matrix (see `Mount`).
#[derive(Clone, Copy)]
struct Space {
	at: Mat4,
	bone: Option<Mount>,
}
impl Space {
	fn matrix(&self) -> Mat4 {
		self.bone.map_or(self.at, |b| self.at * b.matrix())
	}
	fn take(&self, m: Mat4) -> Mat4 {
		let m = self.at.inverse() * m;
		self.bone.map_or(m, |b| b.take(m))
	}
	fn put(&self, l: Mat4) -> Mat4 {
		self.at * self.bone.map_or(l, |b| b.put(l))
	}
}
/// The armature that is being solved, or another one.
enum Known<'a> {
	Own(&'a Rig),
	Other(Arc<Rig>),
}
impl std::ops::Deref for Known<'_> {
	type Target = Rig;
	fn deref(&self) -> &Rig {
		match self {
			Known::Own(r) => r,
			Known::Other(r) => r,
		}
	}
}

pub fn join(s: Vec3, r: Mat3, t: Vec3) -> Mat4 {
	let mut m = Mat4::from_mat3(r * Mat3::from_diagonal(s));
	m.w_axis = t.extend(1.0);
	m
}
fn rot(m: Mat4) -> Mat4 {
	Mat4::from_mat3(decompose(m).1)
}
/// `x`, `-z`, `track_negative_z`: axis number and sign.
pub fn axis(s: &str) -> (usize, f32) {
	let i = match s.chars().last() {
		Some('y') => 1,
		Some('z') => 2,
		_ => 0,
	};
	(i, if s.starts_with('-') || s.contains("neg") { -1.0 } else { 1.0 })
}

impl<'a> Ctx<'a> {
	pub fn new(doc: &'a Document, world: &'a World, con: &'a Constraint, owner: Id<Object>, parent: Mat4, side: Option<Side<'a>>) -> Self {
		Ctx { doc, world, con, def: OnceCell::new(), owner, parent, side }
	}
	/// Seen from the evaluator, which calls constraints of objects.
	fn from(c: &ConstraintCtx<'a>) -> Self {
		Ctx::new(c.doc, c.world, c.con, c.owner, c.parent, None)
	}
	fn get(&self, n: &str) -> Option<&Value> {
		self.con.params.get(n).or_else(|| self.def.get_or_init(|| defs::def(DefKind::Constraint, &self.con.kind)).as_ref()?.prop(n).map(|p| &p.default))
	}
	pub fn f(&self, n: &str) -> f32 {
		self.get(n).map_or(0.0, Value::f32)
	}
	pub fn b(&self, n: &str) -> bool {
		self.get(n).and_then(Value::as_bool).unwrap_or(false)
	}
	pub fn i(&self, n: &str) -> i64 {
		self.get(n).and_then(Value::as_i64).unwrap_or(0)
	}
	pub fn s(&self, n: &str) -> &str {
		self.get(n).and_then(Value::as_str).unwrap_or("")
	}
	pub fn v3(&self, n: &str) -> Vec3 {
		self.get(n).map_or(Vec3::ZERO, Value::vec3)
	}
	fn axes(&self, prefix: &str) -> [bool; 3] {
		let names = match prefix {
			"use_" => ["use_x", "use_y", "use_z"],
			"invert_" => ["invert_x", "invert_y", "invert_z"],
			"use_limit_" => ["use_limit_x", "use_limit_y", "use_limit_z"],
			_ => return ["x", "y", "z"].map(|a| self.b(&format!("{prefix}{a}"))),
		};
		names.map(|n| self.b(n))
	}
	pub fn object(&self, n: &str) -> Id<Object> {
		self.get(n).and_then(Value::as_ref).and_then(|r| r.id()).unwrap_or(Id::NONE)
	}
	pub fn matrix(&self, n: &str) -> Mat4 {
		matrix_value(self.get(n))
	}

	fn solved(&self, id: Id<Object>) -> Option<(Known<'_>, &[Mat4])> {
		if let Some(s) = self.side.as_ref().filter(|_| id == self.owner) {
			return Some((Known::Own(s.rig), s.pose));
		}
		let rig = rig_of(self.doc, self.doc.objects.get(id)?.data_id::<Armature>()?)?;
		let pose = &self.world.poses.get(&id)?.bones;
		(pose.len() == rig.len()).then_some((Known::Other(rig), pose))
	}
	/// World matrix of an object, of a bone (`along` 0 = head, 1 = tail) or of the middle of a vertex group.
	pub fn place(&self, id: Id<Object>, sub: &str, along: f32) -> Option<Mat4> {
		let o = self.doc.objects.get(id)?;
		let w = if self.side.is_some() && id == self.owner { self.parent } else { self.world.matrix(id) };
		if o.data.is_some_and(|d| d.kind == DataKind::Armature) && !sub.is_empty() {
			let (rig, pose) = self.solved(id)?;
			let i = rig.bone(sub)?;
			let mut m = w * pose[i];
			m.w_axis += m.y_axis * (rig.length[i] * along);
			return Some(m);
		}
		if !sub.is_empty()
			&& let Some(m) = o.data_id::<Mesh>().and_then(|m| self.doc.meshes.get(m))
			&& let Some(g) = m.group(sub)
		{
			let (p, n) = m.positions.iter().zip(g).filter(|x| *x.1 > 0.0).fold((Vec3::ZERO, 0.0), |a, (p, w)| (a.0 + *p * *w, a.1 + w));
			if n > 0.0 {
				let mut m = w;
				m.w_axis = w.transform_point3(p / n).extend(1.0);
				return Some(m);
			}
		}
		Some(w)
	}
	/// The space a matrix is looked at from: world = space * local.
	fn space(&self, name: &str, id: Id<Object>, bone: &str) -> Space {
		if matches!(name, "local" | "local_owner")
			&& !bone.is_empty()
			&& let Some((rig, pose)) = self.solved(id)
			&& let Some(i) = rig.bone(bone)
		{
			let w = if self.side.is_some() && id == self.owner { self.parent } else { self.world.matrix(id) };
			return Space { at: w, bone: Some(rig.mount(pose, i)) };
		}
		Space { at: self.plain_space(name, id, bone), bone: None }
	}
	fn plain_space(&self, name: &str, id: Id<Object>, bone: &str) -> Mat4 {
		let own = self.side.is_some() && id == self.owner;
		let w = if own { self.parent } else { self.world.matrix(id) };
		let rest = || self.solved(id).and_then(|(rig, _)| Some(w * rig.rest[rig.bone(bone)?]));
		match name {
			"custom" => self.place(self.object("space_object"), self.s("space_subtarget"), 0.0).unwrap_or_default(),
			"pose" if !bone.is_empty() => w,
			"local_with_parent" if !bone.is_empty() => rest().unwrap_or(w),
			"local_with_parent" => Mat4::IDENTITY,
			"own_axes" => self.doc.objects.get(id).map_or(Mat4::IDENTITY, |o| Mat4::from_mat3(r3d_core::data::decompose(o.basis()).1)),
			"local" | "local_owner" => self.parent_space(id),
			_ => Mat4::IDENTITY,
		}
	}
	fn parent_space(&self, id: Id<Object>) -> Mat4 {
		if id == self.owner && self.side.is_none() {
			return self.parent;
		}
		self.doc.objects.get(id).map_or(Mat4::IDENTITY, |o| parent_space(self.world, o))
	}
	fn owner_space(&self) -> Space {
		let bone = self.side.as_ref().map_or("", |s| s.rig.names[s.bone].as_str());
		self.space(self.s("owner_space"), self.owner, bone)
	}
	/// The target in its space.
	fn target(&self) -> Option<Mat4> {
		let c = self.con;
		let m = self.place(c.target, &c.subtarget, self.f("head_tail"))?;
		let name = self.s("target_space");
		let l = self.space(name, c.target, &c.subtarget).take(m);
		if name != "local_owner" {
			return Some(l);
		}
		// the same turn, told in the axes of the owner's rest position
		let rest = |id: Id<Object>, bone: &str| self.solved(id).and_then(|(r, _)| r.bone(bone).map(|i| Mat3::from_mat4(r.rest[i]))).unwrap_or(Mat3::IDENTITY);
		let own = self.side.map_or(Mat3::IDENTITY, |s| Mat3::from_mat4(s.rig.rest[s.bone]));
		let r = Mat4::from_mat3(own.inverse() * rest(c.target, &c.subtarget));
		Some(r * l * r.inverse())
	}
	/// Rotation order the owner's angles are read in.
	fn order(&self) -> RotationMode {
		if let Some(m) = RotationMode::from_name(self.s("euler_order")) {
			return m;
		}
		let o = self.doc.objects.get(self.owner);
		let m = match &self.side {
			Some(s) => o.and_then(|o| o.pose.get(&s.rig.names[s.bone])).map(|p| p.rotation_mode),
			None => o.map(|o| o.rotation_mode),
		};
		m.filter(|m| !matches!(m, RotationMode::Quaternion | RotationMode::AxisAngle)).unwrap_or_default()
	}
	pub fn curve(&self) -> Option<(Arc<Path>, Mat4)> {
		let id = self.doc.objects.get(self.con.target)?.data_id::<Curve>()?;
		Some((path::path_of(self.doc, id)?, self.world.matrix(self.con.target)))
	}
}
/// What an object's location is relative to: the parent, its bone, and the inverse kept when parenting.
pub fn parent_space(world: &World, o: &Object) -> Mat4 {
	if o.parent == Id::NONE {
		return Mat4::IDENTITY;
	}
	let mut m = world.matrix(o.parent);
	if !o.parent_bone.is_empty()
		&& let Some(b) = world.poses.get(&o.parent).and_then(|p| p.get(&o.parent_bone))
	{
		m *= *b;
	}
	m * o.parent_inverse
}
/// Matrices are kept in parameters row by row.
pub fn matrix_value(v: Option<&Value>) -> Mat4 {
	match v {
		Some(Value::List(l)) if l.len() == 16 => {
			let mut a = [0f32; 16];
			a.iter_mut().zip(l).for_each(|(a, v)| *a = v.f32());
			Mat4::from_cols_array(&a).transpose()
		}
		_ => Mat4::IDENTITY,
	}
}
pub fn value_matrix(m: Mat4) -> Value {
	Value::List(m.transpose().to_cols_array().iter().map(|v| Value::Float(*v as f64)).collect())
}

/// Look at a constraint from outside of the evaluation: calls `f` with it and with the world matrix its owner has
/// before any constraint.
pub fn seen<R>(doc: &Document, world: &World, owner: Id<Object>, bone: &str, con: &Constraint, f: impl FnOnce(&Ctx, Mat4) -> R) -> Option<R> {
	let o = doc.objects.get(owner)?;
	if bone.is_empty() {
		let parent = parent_space(world, o);
		return Some(f(&Ctx::new(doc, world, con, owner, parent, None), parent * o.basis()));
	}
	let rig = rig_of(doc, o.data_id::<Armature>()?)?;
	let pose = &world.poses.get(&owner)?.bones;
	let i = rig.bone(bone)?;
	let w = world.matrix(owner);
	let side = Side { rig: &rig, pose, bone: i };
	let m = w * crate::solve::forward(&rig, pose, i, o.pose.get(bone));
	Some(f(&Ctx::new(doc, world, con, owner, w, Some(side)), m))
}
/// The inverse for a Child Of constraint with which its owner is at `want` (world), given that it is at `own` without it.
pub fn child_inverse(c: &Ctx, own: Mat4, want: Mat4) -> Option<Mat4> {
	let plain = Constraint { params: c.con.params.iter().filter(|p| p.0 != "inverse").map(|p| (p.0.clone(), p.1.clone())).collect(), ..c.con.clone() };
	let c = Ctx { doc: c.doc, world: c.world, con: &plain, def: c.def.clone(), owner: c.owner, parent: c.parent, side: c.side };
	let s = c.owner_space();
	let t = solve(&c, Mat4::IDENTITY, s.matrix())?;
	let m = t.inverse() * s.take(want) * s.take(own).inverse();
	m.is_finite().then_some(m)
}

/// The owner's world matrix after the constraint, influence included.
pub fn apply(c: &Ctx, m: Mat4) -> Mat4 {
	let w = c.con.influence;
	if c.con.mute || w <= 0.0 {
		return m;
	}
	let r = run(c, m);
	if !r.is_finite() {
		m
	} else if w >= 1.0 {
		r
	} else {
		r3d_eval::blend(m, r, w)
	}
}
/// The same at full influence.
pub fn run(c: &Ctx, m: Mat4) -> Mat4 {
	let own = c.owner_space();
	match solve(c, own.take(m), own.matrix()) {
		Some(r) => own.put(r),
		None => m,
	}
}

fn solve(c: &Ctx, m: Mat4, own: Mat4) -> Option<Mat4> {
	let (s, r, t) = decompose(m);
	Some(match c.con.kind.as_str() {
		"copy_location" => {
			let q = c.target()?.w_axis.truncate();
			let (on, inv) = (c.axes("use_"), c.axes("invert_"));
			let mut p = t;
			for i in 0..3 {
				if on[i] {
					p[i] = if inv[i] { -q[i] } else { q[i] } + if c.b("use_offset") { t[i] } else { 0.0 };
				}
			}
			at(m, p)
		}
		"copy_rotation" => {
			let q = decompose(c.target()?).1;
			let (on, inv, mix) = (c.axes("use_"), c.axes("invert_"), c.s("mix_mode"));
			if on == [true; 3] && inv == [false; 3] && mix == "replace" {
				return Some(join(s, q, t));
			}
			let o = c.order();
			let (e, g) = (mat_euler(r, o), mat_euler(q, o));
			let g = Vec3::from_array([0, 1, 2].map(|i| if inv[i] { -g[i] } else { g[i] }));
			let part = euler_mat(Vec3::from_array([0, 1, 2].map(|i| if on[i] { g[i] } else { 0.0 })), o);
			let new = match mix {
				"before" => part * r,
				"after" => r * part,
				_ => euler_mat(Vec3::from_array([0, 1, 2].map(|i| if !on[i] { e[i] } else if mix == "add" { e[i] + g[i] } else { g[i] })), o),
			};
			join(s, new, t)
		}
		"copy_scale" => {
			let mut q = decompose(c.target()?).0;
			let on = c.axes("use_");
			if c.b("make_uniform") {
				q = Vec3::splat((q.x * q.y * q.z).abs().cbrt());
			}
			let p = c.f("power");
			let mut n = s;
			for i in 0..3 {
				if on[i] {
					let v = if p == 1.0 { q[i] } else { q[i].signum() * q[i].abs().powf(p) };
					n[i] = if !c.b("use_offset") { v } else if c.b("use_add") { s[i] + v - 1.0 } else { s[i] * v };
				}
			}
			join(n, r, t)
		}
		"copy_transforms" => {
			let mut q = c.target()?;
			let (qs, qr, qt) = decompose(q);
			if c.b("remove_target_shear") {
				q = join(qs, qr, qt);
			}
			match c.s("mix_mode") {
				"before_full" => q * m,
				"after_full" => m * q,
				"before_split" => join(qs * s, qr * r, qt + t),
				"after_split" => join(s * qs, r * qr, t + qt),
				_ => q,
			}
		}
		"limit_location" => at(m, limits(c, t, "use_")),
		"limit_scale" => join(limits(c, s, "use_"), r, t),
		"limit_rotation" => {
			let o = c.order();
			let e = mat_euler(r, o);
			let on = c.axes("use_limit_");
			let mut n = e;
			for (i, a) in ["x", "y", "z"].iter().enumerate() {
				if on[i] {
					let (lo, hi) = (c.f(&format!("min_{a}")), c.f(&format!("max_{a}")));
					// the full turn nearest to the middle of the range
					let mid = 0.5 * (lo + hi);
					let v = e[i] + ((mid - e[i]) / std::f32::consts::TAU).round() * std::f32::consts::TAU;
					n[i] = v.clamp(lo, hi.max(lo));
				}
			}
			if n == e { m } else { join(s, euler_mat(n, o), t) }
		}
		"limit_distance" => {
			let q = c.target()?.w_axis.truncate();
			let d = t.distance(q);
			let want = c.f("distance");
			let go = match c.s("limit_mode") {
				"outside" => d < want,
				"surface" => true,
				_ => d > want,
			};
			if go { at(m, q + (t - q).try_normalize().unwrap_or(Vec3::Z) * want) } else { m }
		}
		"maintain_volume" => {
			let (i, _) = axis(c.s("free_axis"));
			let (v, f) = (c.f("volume").max(0.0), s[i].abs().max(1e-9));
			let k = match c.s("mode") {
				"uniform" => v / (f * f * f),
				"single_axis" => v / f,
				_ => v / (s.x * s.y * s.z).abs().max(1e-9),
			}
			.sqrt();
			let mut n = s * k;
			n[i] = s[i];
			join(n, r, t)
		}
		"transformation" => transformation(c, (s, r, t))?,
		"track_to" => {
			let q = c.target()?;
			let d = (q.w_axis.truncate() - t).try_normalize()?;
			let up = if c.b("use_target_z") { q.z_axis.truncate().normalize_or(Vec3::Z) } else { (own.inverse().transform_vector3(Vec3::Z)).normalize_or(Vec3::Z) };
			let ((a, sign), (u, _)) = (axis(c.s("track_axis")), axis(c.s("up_axis")));
			let u = if u == a { (a + 1) % 3 } else { u };
			let f = d * sign;
			let v = (up - f * f.dot(up)).try_normalize().unwrap_or_else(|| {
				// looking straight up or down: keep the present side
				let w = r.col(u);
				(w - f * f.dot(w)).normalize_or(f.any_orthonormal_vector())
			});
			let mut k = [Vec3::ZERO; 3];
			(k[a], k[u]) = (f, v);
			let w = 3 - a - u;
			k[w] = k[(w + 1) % 3].cross(k[(w + 2) % 3]);
			join(s, Mat3::from_cols(k[0], k[1], k[2]), t)
		}
		"damped_track" => {
			let d = (c.target()?.w_axis.truncate() - t).try_normalize()?;
			let (a, sign) = axis(c.s("track_axis"));
			join(s, Mat3::from_quat(arc(r.col(a) * sign, d, r.col((a + 1) % 3))) * r, t)
		}
		"locked_track" => {
			let d = c.target()?.w_axis.truncate() - t;
			let ((a, sign), (l, _)) = (axis(c.s("track_axis")), axis(c.s("lock_axis")));
			if a == l {
				return None;
			}
			let k = r.col(l);
			let d = (d - k * k.dot(d)).try_normalize()?;
			let f = r.col(a) * sign;
			let turn = k.dot(f.cross(d)).atan2(f.dot(d));
			join(s, Mat3::from_axis_angle(k, turn) * r, t)
		}
		"stretch_to" => {
			let q = c.target()?;
			let v = q.w_axis.truncate() - t;
			let dist = v.length();
			let y = v.try_normalize()?;
			let rest = match c.f("rest_length") {
				l if l > 0.0 => l,
				_ => c.side.map_or(1.0, |s| s.rig.length[s.bone]).max(1e-9),
			};
			let new = match c.s("keep_axis") {
				"swing_y" => Mat3::from_quat(arc(r.y_axis, y, r.x_axis)) * r,
				k => {
					// the named axis stays as near as it can
					let i = if k == "plane_z" { 2 } else { 0 };
					let a = (r.col(i) - y * y.dot(r.col(i))).normalize_or(y.any_orthonormal_vector());
					if i == 0 { Mat3::from_cols(a, y, a.cross(y)) } else { Mat3::from_cols(y.cross(a), y, a) }
				}
			};
			let long = dist / rest;
			let mut side = long.max(1e-6).powf(-c.f("bulge"));
			if c.b("use_bulge_max") {
				side = side.min(c.f("bulge_max"));
			}
			if c.b("use_bulge_min") {
				side = side.max(c.f("bulge_min"));
			}
			let half = side.sqrt();
			let (x, z) = match c.s("volume") {
				"x" => (side, 1.0),
				"z" => (1.0, side),
				"none" => (1.0, 1.0),
				_ => (half, half),
			};
			join(Vec3::new(s.x * x, s.y * long, s.z * z), new, t)
		}
		"clamp_to" => {
			let (p, w) = c.curve()?;
			let to = w.inverse() * own;
			let l = to.transform_point3(t);
			let size = p.bounds.1 - p.bounds.0;
			let i = match c.s("main_axis") {
				"x" => 0,
				"y" => 1,
				"z" => 2,
				_ => if size.x >= size.y && size.x >= size.z { 0 } else if size.y >= size.z { 1 } else { 2 },
			};
			let mut u = (l[i] - p.bounds.0[i]) / size[i].max(1e-9);
			u = if c.b("use_cyclic") { u.rem_euclid(1.0) } else { u.clamp(0.0, 1.0) };
			at(m, to.inverse().transform_point3(p.at(u).p))
		}
		"follow_path" => {
			let (p, w) = c.curve()?;
			let mut u = c.f("offset_factor");
			u = if p.cyclic || c.b("use_cyclic") { u.rem_euclid(1.0) } else { u.clamp(0.0, 1.0) };
			let q = p.at(u);
			let mut f = if c.b("use_curve_follow") {
				let (a, sign) = axis(c.s("forward_axis"));
				q.frame(a, sign < 0.0, axis(c.s("up_axis")).0)
			} else {
				Mat4::from_translation(q.p)
			};
			if c.b("use_curve_radius") {
				f *= Mat4::from_scale(Vec3::splat(q.radius));
			}
			let base = own.inverse() * w * f;
			if c.b("use_curve_follow") { base * m } else { at(m, t + base.w_axis.truncate()) }
		}
		"child_of" => {
			let (qs, qr, qt) = decompose(c.target()?);
			let (l, k, z) = (c.axes("use_location_"), c.axes("use_rotation_"), c.axes("use_scale_"));
			let pick = |v: Vec3, on: [bool; 3], d: f32| Vec3::from_array([0, 1, 2].map(|i| if on[i] { v[i] } else { d }));
			let q = if k == [true; 3] { qr } else { euler_mat(pick(mat_euler(qr, RotationMode::Xyz), k, 0.0), RotationMode::Xyz) };
			join(pick(qs, z, 1.0), q, pick(qt, l, 0.0)) * c.matrix("inverse") * m
		}
		"pivot" => {
			let base = match c.target() {
				Some(q) => q.w_axis.truncate(),
				None if c.b("use_relative_location") => t,
				None => Vec3::ZERO,
			};
			let pivot = base + c.v3("offset");
			let e = mat_euler(r, RotationMode::Xyz);
			let on = match c.s("rotation_range") {
				"always" | "" => true,
				k => {
					let (i, sign) = axis(k);
					e[i] * sign > 0.0
				}
			};
			if on { at(m, pivot + r * (t - pivot)) } else { m }
		}
		"floor" => {
			let q = c.target()?;
			// in the axes of the target, if it is tilted
			let f = if c.b("use_rotation") { rot(q) } else { Mat4::IDENTITY };
			let (a, b) = (f.inverse().transform_point3(t), f.inverse().transform_point3(q.w_axis.truncate()));
			let (i, sign) = axis(c.s("floor_location"));
			let h = (a[i] - b[i]) * sign - c.f("offset");
			if h < 0.0 {
				let mut p = a;
				p[i] = b[i] + c.f("offset") * sign;
				at(m, f.transform_point3(p))
			} else {
				m
			}
		}
		"armature" => {
			let mut sum = [0f32; 8];
			let mut plain = Mat4::ZERO;
			let mut n = 0.0;
			for (tp, sp, wp) in [("", "", "weight"), ("target_2", "subtarget_2", "weight_2"), ("target_3", "subtarget_3", "weight_3"), ("target_4", "subtarget_4", "weight_4")] {
				let (id, bone, w) = if tp.is_empty() { (c.con.target, c.con.subtarget.as_str(), c.f(wp)) } else { (c.object(tp), c.s(sp), c.f(wp)) };
				if id == Id::NONE || w <= 0.0 {
					continue;
				}
				let Some((rig, pose)) = c.solved(id) else { continue };
				let Some(i) = rig.bone(bone) else { continue };
				let a = if c.side.is_some() && id == c.owner { c.parent } else { c.world.matrix(id) };
				let d = a * pose[i] * rig.inv[i] * a.inverse();
				crate::skin::add_dual(&mut sum, d, w);
				plain += d * w;
				n += w;
			}
			if n <= 0.0 {
				return None;
			}
			let d = if c.b("use_deform_preserve_volume") { crate::skin::dual_matrix(&sum) } else { plain * (1.0 / n) };
			d * m
		}
		"shrinkwrap" => shrinkwrap(c, m, own)?,
		"action" => action(c, m)?,
		// solved for whole chains by the pose
		"ik" | "spline_ik" => return None,
		_ => return None,
	})
}
fn at(mut m: Mat4, p: Vec3) -> Mat4 {
	m.w_axis = p.extend(1.0);
	m
}
/// Shortest turn from one direction to another; about `side` when they are opposite.
pub fn arc(a: Vec3, b: Vec3, side: Vec3) -> Quat {
	if a.dot(b) < -0.999999 {
		return Quat::from_axis_angle((side - a * a.dot(side)).normalize_or(a.any_orthonormal_vector()), std::f32::consts::PI);
	}
	Quat::from_rotation_arc(a.normalize_or(Vec3::Y), b.normalize_or(Vec3::Y))
}
fn limits(c: &Ctx, v: Vec3, p: &str) -> Vec3 {
	let mut o = v;
	for (i, a) in ["x", "y", "z"].iter().enumerate() {
		if c.b(&format!("{p}min_{a}")) {
			o[i] = o[i].max(c.f(&format!("min_{a}")));
		}
		if c.b(&format!("{p}max_{a}")) {
			o[i] = o[i].min(c.f(&format!("max_{a}")));
		}
	}
	o
}
fn transformation(c: &Ctx, (s, r, t): (Vec3, Mat3, Vec3)) -> Option<Mat4> {
	let q = c.target()?;
	let (qs, qr, qt) = decompose(q);
	let v = match c.s("map_from") {
		"rotation" => mat_euler(qr, RotationMode::Xyz),
		"scale" => qs,
		_ => qt,
	};
	let (a, b, x, y) = (c.v3("from_min"), c.v3("from_max"), c.v3("to_min"), c.v3("to_max"));
	let out = Vec3::from_array([0, 1, 2].map(|i| {
		let (k, _) = axis(c.s(["map_to_x_from", "map_to_y_from", "map_to_z_from"][i]));
		let mut u = if b[k] == a[k] { 0.0 } else { (v[k] - a[k]) / (b[k] - a[k]) };
		if !c.b("use_motion_extrapolate") {
			u = u.clamp(0.0, 1.0);
		}
		x[i] + (y[i] - x[i]) * u
	}));
	let mix = c.s("mix_mode");
	Some(match c.s("map_to") {
		"rotation" => {
			let o = c.order();
			let n = euler_mat(out, o);
			let n = match mix {
				"replace" => n,
				"before" => n * r,
				"after" => r * n,
				_ => euler_mat(mat_euler(r, o) + out, o),
			};
			join(s, n, t)
		}
		"scale" => join(if mix == "replace" { out } else { s * out }, r, t),
		_ => join(s, r, if mix == "replace" { out } else { t + out }),
	})
}
fn shrinkwrap(c: &Ctx, m: Mat4, own: Mat4) -> Option<Mat4> {
	let o = c.doc.objects.get(c.con.target)?;
	let mesh = c.doc.meshes.get(o.data_id::<Mesh>()?)?;
	let tree = bvh::bvh_of(mesh);
	let to = c.world.matrix(c.con.target).inverse() * own;
	let back = to.inverse();
	let p = to.transform_point3(m.w_axis.truncate());
	let normal_of = |tri: usize, near: Vec3| {
		// smooth: the average of the corner normals would need them; the face normal is exact and enough for flat parts
		let n = tree.normal(tri);
		(Mat3::from_mat4(back).inverse().transpose() * n).normalize_or((back.transform_vector3(near)).normalize_or(Vec3::Z))
	};
	let (q, n, outside) = match c.s("shrinkwrap_type") {
		"project" => {
			let (i, sign) = axis(c.s("project_axis"));
			let dir = match c.s("project_axis_space") {
				"world" => own.inverse().transform_vector3(Vec3::AXES[i]) * sign,
				_ => decompose(m).1.col(i) * sign,
			};
			let limit = if c.f("project_limit") > 0.0 { c.f("project_limit") } else { 1e9 };
			let d = to.transform_vector3(dir.normalize_or(Vec3::NEG_Z));
			let h = tree.ray(p - d * 1e-5, d, limit, false);
			if c.b("use_project_opposite") {
				let g = tree.ray(p + d * 1e-5, -d, limit, false);
				if let Some(g) = g.filter(|g| h.is_none_or(|h| g.t < h.t)) {
					let n = normal_of(g.tri, d);
					let q = back.transform_point3(p - d * g.t);
					return Some(finish(c, m, q, n, dir));
				}
			}
			let h = h?;
			let q = back.transform_point3(p + d * h.t);
			return Some(finish(c, m, q, normal_of(h.tri, -d), -dir));
		}
		"nearest_vertex" => {
			let v = mesh.positions.iter().min_by(|a, b| a.distance_squared(p).total_cmp(&b.distance_squared(p)))?;
			(back.transform_point3(*v), Vec3::Z, true)
		}
		_ => {
			let h = tree.nearest(p, f32::MAX.sqrt() * 0.5)?;
			let n = normal_of(h.tri, p - h.p);
			(back.transform_point3(h.p), n, (p - h.p).dot(tree.normal(h.tri)) >= 0.0)
		}
	};
	let t = m.w_axis.truncate();
	let dir = (t - q).try_normalize().unwrap_or(n);
	let dir = if outside { dir } else { -dir };
	let d = c.f("distance");
	let far = t.distance(q) * if outside { 1.0 } else { -1.0 };
	let place = match c.s("wrap_mode") {
		"inside" if far <= -d => t,
		"inside" => q - dir * d,
		"outside" if far >= d => t,
		"above_surface" => q + n * d,
		_ => q + dir * d,
	};
	Some(align(c, at(m, place), n))
}
fn finish(c: &Ctx, m: Mat4, q: Vec3, n: Vec3, away: Vec3) -> Mat4 {
	align(c, at(m, q + away.normalize_or(n) * c.f("distance")), n)
}
fn align(c: &Ctx, m: Mat4, n: Vec3) -> Mat4 {
	if !c.b("use_track_normal") {
		return m;
	}
	let (s, r, t) = decompose(m);
	let (a, sign) = axis(c.s("track_axis"));
	join(s, Mat3::from_quat(arc(r.col(a) * sign, n, r.col((a + 1) % 3))) * r, t)
}
fn action(c: &Ctx, m: Mat4) -> Option<Mat4> {
	let a = c.doc.actions.arc(c.get("action")?.as_ref()?.id::<Action>()?)?;
	let (f0, f1) = (c.f("frame_start") as f64, c.f("frame_end") as f64);
	let u = if c.b("use_eval_time") {
		c.f("eval_time") as f64
	} else {
		let v = r3d_anim::plan::channel(c.target()?, match c.s("transform_channel") { "" => "loc_x", s => s });
		let (lo, hi) = (c.f("min") as f64, c.f("max") as f64);
		if hi == lo { 0.0 } else { (v - lo) / (hi - lo) }
	};
	let frame = f0 + (f1 - f0) * u.clamp(0.0, 1.0);
	let p = match c.side {
		Some(s) => pose_in(&a, &s.rig.names[s.bone], frame)?.matrix(),
		None => {
			let mut o = Object { rotation_mode: c.doc.objects.get(c.owner)?.rotation_mode, ..Default::default() };
			let mut any = false;
			for k in a.curves.iter().filter(|k| !k.mute) {
				if let Ok(f) = r3d_core::reflect::walk_mut(&mut o, &r3d_core::reflect::split(&k.path)) {
					any |= f.assign(&Value::Float(r3d_anim::curve::eval(k, frame))).is_ok();
				}
			}
			if !any {
				return None;
			}
			o.basis()
		}
	};
	Some(match c.s("mix_mode") {
		"before" => p * m,
		"replace" => p,
		_ => m * p,
	})
}
/// Pose of one bone in an action; None when it has no curves for it.
pub fn pose_in(a: &Action, bone: &str, frame: f64) -> Option<PoseBone> {
	let head = format!("pose/{}/", r3d_core::reflect::seg(bone));
	let mut b: Option<PoseBone> = None;
	for k in a.curves.iter().filter(|k| !k.mute) {
		let Some(rest) = k.path.strip_prefix(&head) else { continue };
		let p = b.get_or_insert_with(PoseBone::default);
		if rest.starts_with("rotation_euler") {
			p.rotation_mode = RotationMode::Xyz;
		}
		if let Ok(f) = r3d_core::reflect::walk_mut(p, &r3d_core::reflect::split(rest)) {
			let _ = f.assign(&Value::Float(r3d_anim::curve::eval(k, frame)));
		}
	}
	b
}

// ---- definitions

const SPACES: &[&str] = &["world", "pose", "local_with_parent", "local", "own_axes", "custom"];
const TARGET_SPACES: &[&str] = &["world", "pose", "local_with_parent", "local", "local_owner", "own_axes", "custom"];
fn spaces(owner: &str, target: Option<&str>) -> Vec<PropDef> {
	let pick = |name: &str, l: &[&str], d: &str| PropDef { default: d.into(), ..PropDef::choice(name, l) };
	let mut v = vec![pick("owner_space", SPACES, owner).desc("Space the owner is read and written in. pose and local_with_parent are for bones")];
	if let Some(t) = target {
		v.push(pick("target_space", TARGET_SPACES, t).desc("Space the target is read in. local_owner: the target's own motion, in the axes of the owner"));
	}
	v.push(PropDef::reference("space_object", DataKind::Object).desc("Object of the custom space"));
	v.push(PropDef::new("space_subtarget", "").desc("Bone of the custom space"));
	v
}
fn xyz(prefix: &str, on: bool, what: &str) -> Vec<PropDef> {
	["x", "y", "z"].iter().map(|a| PropDef::new(&format!("{prefix}{a}"), on).desc(what)).collect()
}
fn head_tail() -> PropDef {
	PropDef::new("head_tail", 0.0).range(0.0, 1.0).desc("Point along the target bone: 0 head, 1 tail")
}
fn min_max(unit: &str, d: f64, with: &str) -> Vec<PropDef> {
	let mut v = Vec::new();
	for a in ["x", "y", "z"] {
		if with == "use_limit_" {
			v.push(PropDef::new(&format!("use_limit_{a}"), false));
			v.push(PropDef::new(&format!("min_{a}"), d).unit(unit));
			v.push(PropDef::new(&format!("max_{a}"), d).unit(unit));
		} else {
			for e in ["min", "max"] {
				v.push(PropDef::new(&format!("use_{e}_{a}"), false));
				v.push(PropDef::new(&format!("{e}_{a}"), d).unit(unit));
			}
		}
	}
	v
}
const AXES: &[&str] = &["x", "y", "z", "-x", "-y", "-z"];
fn axis_prop(name: &str, d: &str) -> PropDef {
	PropDef { default: d.into(), ..PropDef::choice(name, AXES) }
}
fn plain_axis(name: &str, d: &str) -> PropDef {
	PropDef { default: d.into(), ..PropDef::choice(name, &["x", "y", "z"]) }
}
fn orders() -> PropDef {
	PropDef::choice("euler_order", &["auto", "xyz", "xzy", "yxz", "yzx", "zxy", "zyx"]).desc("Order the angles are taken in; auto = that of the owner")
}
fn list() -> Vec<Def> {
	let d = |id: &str, label: &str, cat: &str, desc: &str| Def::new(id, label, cat).desc(desc);
	vec![
		d("copy_location", "Copy Location", "transform", "Sits where the target is").props([head_tail(), PropDef::new("use_offset", false).desc("Add the owner's own location")]).props(xyz("use_", true, "Copy this axis")).props(xyz("invert_", false, "Turn this axis round")).props(spaces("world", Some("world"))),
		d("copy_rotation", "Copy Rotation", "transform", "Turns with the target").props([PropDef::choice("mix_mode", &["replace", "add", "before", "after"]), orders()]).props(xyz("use_", true, "Copy this axis")).props(xyz("invert_", false, "Turn this axis round")).props(spaces("world", Some("world"))),
		d("copy_scale", "Copy Scale", "transform", "Takes the size of the target")
			.props([PropDef::new("power", 1.0).desc("Raise the target's scale to this power"), PropDef::new("make_uniform", false).desc("Same scale on all axes, with the target's volume"), PropDef::new("use_offset", false).desc("Combine with the owner's own scale"), PropDef::new("use_add", false).desc("Combine by adding instead of multiplying")])
			.props(xyz("use_", true, "Copy this axis"))
			.props(spaces("world", Some("world"))),
		d("copy_transforms", "Copy Transforms", "transform", "Takes place, turn and size of the target")
			.props([head_tail(), PropDef::choice("mix_mode", &["replace", "before_full", "after_full", "before_split", "after_split"]).desc("before: the target acts as a parent; after: as a child; split: location, rotation and scale each for itself"), PropDef::new("remove_target_shear", false)])
			.props(spaces("world", Some("world"))),
		d("limit_location", "Limit Location", "transform", "Keeps the location inside a box").props(min_max("length", 0.0, "")).props(spaces("world", None)),
		d("limit_rotation", "Limit Rotation", "transform", "Keeps the angles inside a range").props(min_max("angle", 0.0, "use_limit_")).props([orders()]).props(spaces("local", None)),
		d("limit_scale", "Limit Scale", "transform", "Keeps the size inside a range").props(min_max("", 1.0, "")).props(spaces("world", None)),
		d("limit_distance", "Limit Distance", "transform", "Stays inside, outside or on a sphere about the target").props([PropDef::new("distance", 1.0).unit("length").min(0.0), PropDef::choice("limit_mode", &["inside", "outside", "surface"]), head_tail()]).props(spaces("world", Some("world"))),
		d("maintain_volume", "Maintain Volume", "transform", "Gets thinner when it gets longer")
			.props([plain_axis("free_axis", "y").desc("The axis that is scaled by hand"), PropDef::choice("mode", &["strict", "uniform", "single_axis"]).desc("strict: the other axes follow from the volume alone; uniform, single_axis: their own scale counts too"), PropDef::new("volume", 1.0).min(0.0)])
			.props(spaces("local", None)),
		d("transformation", "Transformation", "transform", "Turns motion of the target into another kind of motion")
			.props([
				PropDef::choice("map_from", &["location", "rotation", "scale"]),
				PropDef::new("from_min", Vec3::ZERO).desc("Angles are in radians"),
				PropDef::new("from_max", Vec3::ZERO),
				PropDef::choice("map_to", &["location", "rotation", "scale"]),
				plain_axis("map_to_x_from", "x"),
				plain_axis("map_to_y_from", "y"),
				plain_axis("map_to_z_from", "z"),
				PropDef::new("to_min", Vec3::ZERO),
				PropDef::new("to_max", Vec3::ZERO),
				PropDef::new("use_motion_extrapolate", false).desc("Go on beyond the ranges"),
				PropDef::choice("mix_mode", &["add", "replace", "before", "after"]).desc("add multiplies for scale"),
				orders(),
			])
			.props(spaces("world", Some("world"))),
		d("track_to", "Track To", "tracking", "Looks at the target and keeps upright. For cameras and lamps: track -z, up y").props([axis_prop("track_axis", "-z"), plain_axis("up_axis", "y"), PropDef::new("use_target_z", false).desc("Upright means the target's Z axis"), head_tail()]).props(spaces("world", Some("world"))),
		d("damped_track", "Damped Track", "tracking", "Points an axis at the target with the shortest turn").props([axis_prop("track_axis", "y"), head_tail()]).props(spaces("world", Some("world"))),
		d("locked_track", "Locked Track", "tracking", "Points an axis at the target by turning about another one only").props([axis_prop("track_axis", "y"), plain_axis("lock_axis", "z"), head_tail()]).props(spaces("world", Some("world"))),
		d("stretch_to", "Stretch To", "tracking", "Reaches for the target like rubber")
			.props([
				PropDef::new("rest_length", 0.0).unit("length").min(0.0).desc("Length without stretch; 0 = length of the bone, or 1"),
				PropDef::new("bulge", 1.0).range(0.0, 100.0).desc("How much thinner it gets; 1 keeps the volume"),
				PropDef::new("use_bulge_min", false),
				PropDef::new("bulge_min", 1.0).range(0.0, 1.0),
				PropDef::new("use_bulge_max", false),
				PropDef::new("bulge_max", 1.0).min(1.0),
				PropDef::choice("volume", &["xz", "x", "z", "none"]),
				PropDef::choice("keep_axis", &["plane_x", "plane_z", "swing_y"]),
				head_tail(),
			])
			.props(spaces("world", Some("world"))),
		d("clamp_to", "Clamp To", "tracking", "Stays on a curve, following its own motion along one axis").props([PropDef::choice("main_axis", &["auto", "x", "y", "z"]), PropDef::new("use_cyclic", false)]).props(spaces("world", None)),
		d("follow_path", "Follow Path", "relationship", "Moves along a curve. object.follow_path sets up the motion")
			.props([
				PropDef::new("offset_factor", 0.0).desc("Place on the curve: 0 start, 1 end. Animate this"),
				PropDef::new("use_curve_follow", false).desc("Turn with the curve"),
				axis_prop("forward_axis", "y"),
				plain_axis("up_axis", "z"),
				PropDef::new("use_curve_radius", false).desc("Scale by the radius of the curve"),
				PropDef::new("use_cyclic", false).desc("Start again after the end of an open curve"),
			])
			.props(spaces("world", None)),
		d("child_of", "Child Of", "relationship", "A parent that can be switched on and off")
			.props(xyz("use_location_", true, "Follow on this axis"))
			.props(xyz("use_rotation_", true, "Follow about this axis"))
			.props(xyz("use_scale_", true, "Follow on this axis"))
			.props([PropDef::new("inverse", value_matrix(Mat4::IDENTITY)).desc("Matrix that keeps the owner in place; see constraint.set_inverse")])
			.props(spaces("world", Some("world"))),
		d("pivot", "Pivot", "relationship", "Turns about another point")
			.props([PropDef::new("offset", Vec3::ZERO).unit("length").desc("From the target, or from the world's middle without one"), PropDef::new("use_relative_location", false).desc("Without a target: offset from the owner"), PropDef::choice("rotation_range", &["always", "x", "y", "z", "-x", "-y", "-z"]).desc("Only for turns in this direction"), head_tail()])
			.props(spaces("world", Some("world"))),
		d("floor", "Floor", "relationship", "Does not go through the plane of the target").props([axis_prop("floor_location", "z").desc("Side the owner stays on"), PropDef::new("offset", 0.0).unit("length"), PropDef::new("use_rotation", false).desc("The plane tilts with the target"), head_tail()]).props(spaces("world", Some("world"))),
		d("armature", "Armature", "relationship", "Moves the way a vertex with these bone weights would")
			.props([PropDef::new("weight", 1.0).range(0.0, 1.0), PropDef::new("use_deform_preserve_volume", false)])
			.props((2..=4).flat_map(|i| [PropDef::reference(&format!("target_{i}"), DataKind::Object), PropDef::new(&format!("subtarget_{i}"), ""), PropDef::new(&format!("weight_{i}"), 0.0).range(0.0, 1.0)])),
		d("ik", "Inverse Kinematics", "tracking", "Bones only: bends a chain of bones so that its end reaches the target. pose.add_ik sets it up")
			.props([
				PropDef::reference("pole_target", DataKind::Object).desc("Object the knee or elbow points at"),
				PropDef::new("pole_subtarget", ""),
				PropDef::new("pole_angle", 0.0).unit("angle").desc("Extra turn about the line from root to target; 0 points the joint at the pole"),
				PropDef::new("chain_count", 0i64).range(0.0, 255.0).desc("Bones in the chain; 0 = all up to the root"),
				PropDef::new("use_tail", true).desc("The tail of the bone reaches the target; off = its head"),
				PropDef::new("use_stretch", false).desc("Bones get longer when the target is out of reach (weighted by their ik_stretch)"),
				PropDef::new("softness", 0.0).range(0.0, 1.0).desc("Share of the length over which the chain slows down before it is straight"),
				PropDef::new("use_rotation", false).desc("The last bone turns with the target"),
				PropDef::new("iterations", 64i64).range(1.0, 10000.0),
				head_tail(),
			])
			.props(spaces("world", Some("world"))),
		d("spline_ik", "Spline IK", "tracking", "Bones only: lays a chain of bones along a curve")
			.props([
				PropDef::new("chain_count", 1i64).range(1.0, 255.0).desc("Bones in the chain"),
				PropDef::new("use_even_divisions", false).desc("All bones get the same share of the curve"),
				PropDef::new("use_chain_offset", false).desc("The chain keeps its place and only takes the shape"),
				PropDef::new("offset", 0.0).unit("length").desc("Start this far along the curve"),
				PropDef::choice("y_scale_mode", &["fit_curve", "bone_original", "none"]).desc("fit_curve stretches the bones over the whole curve"),
				PropDef::choice("xz_scale_mode", &["none", "bone_original", "inverse_preserve", "volume_preserve"]),
				PropDef::new("bulge", 1.0).range(0.0, 100.0),
				PropDef::new("use_curve_radius", true),
			])
			.props(spaces("world", None)),
		d("shrinkwrap", "Shrinkwrap", "relationship", "Sticks to the surface of a mesh, as it is before its modifiers")
			.props([
				PropDef::choice("shrinkwrap_type", &["nearest_surface", "project", "nearest_vertex"]),
				PropDef::new("distance", 0.0).unit("length"),
				PropDef::choice("wrap_mode", &["on_surface", "inside", "outside", "outside_surface", "above_surface"]),
				axis_prop("project_axis", "-z").show_if("shrinkwrap_type=project"),
				PropDef::choice("project_axis_space", &["local", "world"]).show_if("shrinkwrap_type=project"),
				PropDef::new("project_limit", 0.0).unit("length").min(0.0).desc("0 = no limit").show_if("shrinkwrap_type=project"),
				PropDef::new("use_project_opposite", false).show_if("shrinkwrap_type=project"),
				PropDef::new("use_track_normal", false).desc("Turn an axis along the surface normal"),
				axis_prop("track_axis", "z"),
			])
			.props(spaces("world", None)),
		d("action", "Action", "relationship", "Plays an action by the motion of the target instead of by time")
			.props([
				PropDef::reference("action", DataKind::Action),
				PropDef::choice("transform_channel", r3d_anim::plan::TRANSFORM_CHANNELS),
				PropDef::new("min", 0.0).desc("Value of the channel at the first frame (radians for angles)"),
				PropDef::new("max", 1.0).desc("Value of the channel at the last frame"),
				PropDef::new("frame_start", 1.0).unit("time"),
				PropDef::new("frame_end", 10.0).unit("time"),
				PropDef::choice("mix_mode", &["after", "before", "replace"]),
				PropDef::new("use_eval_time", false),
				PropDef::new("eval_time", 0.0).range(0.0, 1.0).desc("Place in the action when no target drives it"),
			])
			.props(spaces("local", Some("local"))),
	]
}
pub fn register_all() {
	for d in list() {
		r3d_eval::register_constraint(&d.id, |c, m| run(&Ctx::from(c), m));
		defs::register(DefKind::Constraint, d);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::testing::*;
	use std::f32::consts::{FRAC_PI_2, PI};
	fn setup() -> (Document, Id<Object>, Id<Object>) {
		crate::init();
		let mut d = Document::new();
		let t = d.spawn(Object { location: Vec3::new(2.0, 3.0, 4.0), rotation_euler: Vec3::new(0.3, -0.4, 1.1), scale: Vec3::new(2.0, 0.5, 1.5), ..Object::new("t", None) }, None);
		let o = d.spawn(Object { location: Vec3::new(-1.0, 0.5, 0.2), rotation_euler: Vec3::new(-0.2, 0.7, 0.1), ..Object::new("o", None) }, None);
		(d, o, t)
	}
	fn with(d: &Document, o: Id<Object>, c: Constraint) -> Mat4 {
		let mut d = d.clone();
		d.objects.get_mut(o).unwrap().constraints = vec![c];
		World::new(&d).matrix(o)
	}
	fn pos(m: Mat4) -> Vec3 {
		m.w_axis.truncate()
	}
	fn near(a: Vec3, b: Vec3) {
		assert!(a.distance(b) < 1e-4, "{a} is not {b}");
	}
	#[test]
	fn copies_and_limits() {
		let (d, o, t) = setup();
		let own = d.objects.get(o).unwrap().basis();
		near(pos(with(&d, o, con("copy_location", t, "", &[]))), Vec3::new(2.0, 3.0, 4.0));
		near(pos(with(&d, o, con("copy_location", t, "", &[("use_y", false.into()), ("invert_z", true.into()), ("use_offset", true.into())]))), Vec3::new(1.0, 0.5, -3.8));
		let half = Constraint { influence: 0.5, ..con("copy_location", t, "", &[]) };
		near(pos(with(&d, o, half)), Vec3::new(0.5, 1.75, 2.1));
		let tb = d.objects.get(t).unwrap().basis();
		assert!(with(&d, o, con("copy_transforms", t, "", &[])).abs_diff_eq(tb, 1e-5));
		assert!(with(&d, o, con("copy_transforms", t, "", &[("mix_mode", "before_full".into())])).abs_diff_eq(tb * own, 1e-4));
		let r = with(&d, o, con("copy_rotation", t, "", &[]));
		assert!(decompose(r).1.abs_diff_eq(decompose(tb).1, 1e-5) && pos(r) == pos(own));
		let r = with(&d, o, con("copy_rotation", t, "", &[("use_x", false.into()), ("use_y", false.into())]));
		assert!((mat_euler(decompose(r).1, RotationMode::Xyz) - Vec3::new(-0.2, 0.7, 1.1)).length() < 1e-4);
		let s = decompose(with(&d, o, con("copy_scale", t, "", &[("use_x", false.into())]))).0;
		near(s, Vec3::new(1.0, 0.5, 1.5));
		near(pos(with(&d, o, con("limit_location", Id::NONE, "", &[("use_min_x", true.into()), ("min_x", 0.5.into()), ("use_max_y", true.into()), ("max_y", 0.1.into())]))), Vec3::new(0.5, 0.1, 0.2));
		let r = with(&d, o, con("limit_rotation", Id::NONE, "", &[("use_limit_y", true.into()), ("min_y", 0.0.into()), ("max_y", 0.25.into())]));
		assert!((mat_euler(decompose(r).1, RotationMode::Xyz) - Vec3::new(-0.2, 0.25, 0.1)).length() < 1e-4);
		let r = with(&d, o, con("limit_distance", t, "", &[("distance", 1.0.into())]));
		assert!((pos(r).distance(pos(tb)) - 1.0).abs() < 1e-5);
		// already inside: stays
		assert!(with(&d, o, con("limit_distance", t, "", &[("distance", 100.0.into())])).abs_diff_eq(own, 1e-6));
		let mut e = d.clone();
		e.objects.get_mut(o).unwrap().scale = Vec3::new(1.0, 4.0, 1.0);
		near(decompose(with(&e, o, con("maintain_volume", Id::NONE, "", &[]))).0, Vec3::new(0.5, 4.0, 0.5));
	}
	#[test]
	fn tracking() {
		let (d, o, t) = setup();
		let to = (Vec3::new(2.0, 3.0, 4.0) - Vec3::new(-1.0, 0.5, 0.2)).normalize();
		let m = with(&d, o, con("track_to", t, "", &[]));
		near(-m.z_axis.truncate(), to);
		assert!(m.x_axis.z.abs() < 1e-5 && m.y_axis.z > 0.0, "upright");
		for a in ["x", "-x", "y", "-y", "z", "-z"] {
			let m = with(&d, o, con("damped_track", t, "", &[("track_axis", a.into())]));
			let (i, s) = axis(a);
			near(m.col(i).truncate() * s, to);
		}
		// turned about its own Z only
		let own = d.objects.get(o).unwrap().basis();
		let m = with(&d, o, con("locked_track", t, "", &[]));
		near(m.z_axis.truncate(), own.z_axis.truncate());
		let z = m.z_axis.truncate();
		let flat = (to - z * z.dot(to)).normalize();
		near(m.y_axis.truncate(), flat);
		let m = with(&d, o, con("stretch_to", t, "", &[("rest_length", 2.0.into())]));
		near(m.transform_point3(Vec3::Y * 2.0), Vec3::new(2.0, 3.0, 4.0));
		assert!((m.determinant() - 1.0).abs() < 1e-3, "keeps its volume");
	}
	#[test]
	fn relations() {
		let (mut d, o, t) = setup();
		// setting the inverse of child_of leaves the owner where it is, and then it follows
		let own = d.objects.get(o).unwrap().basis();
		let inv = World::new(&d).matrix(t).inverse();
		let c = con("child_of", t, "", &[("inverse", value_matrix(inv))]);
		assert!(with(&d, o, c.clone()).abs_diff_eq(own, 1e-4));
		d.objects.get_mut(t).unwrap().location += Vec3::X;
		near(pos(with(&d, o, c)), pos(own) + Vec3::X);
		near(pos(with(&d, o, con("floor", t, "", &[("offset", 0.5.into())]))), Vec3::new(-1.0, 0.5, 4.5));
		let m = with(&d, o, con("pivot", t, "", &[]));
		let p = Vec3::new(3.0, 3.0, 4.0);
		near(pos(m), p + decompose(own).1 * (pos(own) - p));
		let m = with(&d, o, con("transformation", t, "", &[("from_min", Vec3::ZERO.into()), ("from_max", Vec3::splat(6.0).into()), ("map_to", "rotation".into()), ("map_to_z_from", "x".into()), ("to_max", Vec3::new(0.0, 0.0, PI).into()), ("mix_mode", "replace".into())]));
		assert!((mat_euler(decompose(m).1, RotationMode::Xyz).z - FRAC_PI_2).abs() < 1e-4);
		// an action played by the target
		let mut c = r3d_core::FCurve { path: "location/x".into(), ..Default::default() };
		r3d_anim::edit::insert(&mut c, 1.0, 0.0, Some(r3d_core::Interp::Linear));
		r3d_anim::edit::insert(&mut c, 11.0, 5.0, Some(r3d_core::Interp::Linear));
		let a = d.actions.add(Action { curves: vec![c], ..Default::default() });
		let q = con("action", t, "", &[("action", Value::Ref(a.into())), ("frame_start", 1.0.into()), ("frame_end", 11.0.into()), ("max", 6.0.into()), ("target_space", "world".into()), ("mix_mode", "before".into())]);
		near(pos(with(&d, o, q)), pos(own) + Vec3::X * 2.5);
	}
	#[test]
	fn curves_and_surfaces() {
		let (mut d, o, _) = setup();
		let points = (0..64).map(|i| r3d_core::CurvePoint { co: Vec3::new((i as f32 * PI / 32.0).cos(), (i as f32 * PI / 32.0).sin(), 0.0) * 3.0, ..Default::default() }).collect();
		let c = d.curves.add(Curve { splines: vec![r3d_core::Spline { kind: r3d_core::SplineKind::CatmullRom, cyclic: true, points, ..Default::default() }], ..Default::default() });
		let k = d.spawn(Object { location: Vec3::Z, ..Object::new("c", Some(c.into())) }, None);
		d.objects.get_mut(o).unwrap().set_basis(Mat4::IDENTITY);
		let m = with(&d, o, con("follow_path", k, "", &[("offset_factor", 0.25.into()), ("use_curve_follow", true.into())]));
		assert!(pos(m).distance(Vec3::new(0.0, 3.0, 1.0)) < 0.01 && m.y_axis.truncate().distance(Vec3::NEG_X) < 0.01 && m.z_axis.z > 0.999, "{m}");
		d.objects.get_mut(o).unwrap().location = Vec3::new(1.5, 9.0, 9.0);
		let p = pos(with(&d, o, con("clamp_to", k, "", &[("main_axis", "x".into())])));
		assert!((p.z - 1.0).abs() < 1e-4 && (p.truncate().length() - 3.0).abs() < 0.01);
		let g = d.meshes.add(Mesh::from_faces("p", vec![Vec3::new(-5.0, -5.0, 0.0), Vec3::new(5.0, -5.0, 0.0), Vec3::new(5.0, 5.0, 0.0), Vec3::new(-5.0, 5.0, 0.0)], &[[0, 1, 2, 3]]));
		let g = d.spawn(Object { location: Vec3::new(0.0, 0.0, 2.0), ..Object::new("g", Some(g.into())) }, None);
		d.objects.get_mut(o).unwrap().location = Vec3::new(1.5, 1.0, 9.0);
		near(pos(with(&d, o, con("shrinkwrap", g, "", &[("distance", 0.25.into())]))), Vec3::new(1.5, 1.0, 2.25));
		near(pos(with(&d, o, con("shrinkwrap", g, "", &[("shrinkwrap_type", "project".into())]))), Vec3::new(1.5, 1.0, 2.0));
		near(pos(with(&d, o, con("shrinkwrap", g, "", &[("shrinkwrap_type", "nearest_vertex".into())]))), Vec3::new(5.0, 5.0, 2.0));
	}
	#[test]
	fn spaces_of_bones() {
		let (mut d, o) = arm(&[("a", "", Vec3::ZERO, Vec3::Z), ("b", "a", Vec3::Z, Vec3::Z * 2.0), ("x", "", Vec3::X, Vec3::X * 2.0), ("y", "x", Vec3::X * 2.0, Vec3::X * 3.0)]);
		let turn = Quat::from_euler(glam::EulerRot::XYZ, 0.3, 0.5, -0.2);
		pose(&mut d, o, "a").rotation_quaternion = Quat::from_rotation_z(0.8);
		pose(&mut d, o, "x").rotation_quaternion = Quat::from_rotation_y(0.4);
		pose(&mut d, o, "b").rotation_quaternion = turn;
		let local = |d: &Document, b: &str| {
			let w = World::new(d);
			let rig = rig_of(d, d.objects.get(o).unwrap().data_id().unwrap()).unwrap();
			let i = rig.bone(b).unwrap();
			decompose(crate::solve::inverse(&rig, &w.poses[&o].bones, i, w.poses[&o].bones[i])).1
		};
		// local to local: the same channels, whatever the parents do
		pose(&mut d, o, "y").constraints = vec![con("copy_rotation", o, "b", &[("target_space", "local".into()), ("owner_space", "local".into())])];
		assert!(local(&d, "y").abs_diff_eq(Mat3::from_quat(turn), 1e-5));
		// pose to pose: the same direction in the armature
		pose(&mut d, o, "y").constraints = vec![con("copy_rotation", o, "b", &[("target_space", "pose".into()), ("owner_space", "pose".into())])];
		d.objects.get_mut(o).unwrap().rotation_euler = Vec3::new(1.0, 2.0, 3.0);
		let w = World::new(&d);
		let p = &w.poses[&o];
		assert!(decompose(*p.get("y").unwrap()).1.abs_diff_eq(decompose(*p.get("b").unwrap()).1, 1e-5));
		// an armature constraint does what skinning would do to a point
		let t = d.spawn(Object { location: Vec3::new(0.2, 0.1, 1.5), ..Object::new("t", None) }, None);
		let m = with(&d, t, con("armature", o, "b", &[]));
		let a = World::new(&d).matrix(o);
		near(pos(m), (a * World::new(&d).poses[&o].skin[1] * a.inverse()).transform_point3(Vec3::new(0.2, 0.1, 1.5)));
	}
	#[test]
	fn every_kind_is_registered_and_survives_nonsense() {
		let (mut d, o, t) = setup();
		let kinds = list();
		assert_eq!(kinds.len(), 24);
		for k in kinds {
			for target in [t, o, Id::NONE] {
				assert!(with(&d, o, con(&k.id, target, "nothing", &[])).is_finite(), "{}", k.id);
			}
			d.objects.get_mut(o).unwrap().scale = Vec3::ZERO;
			assert!(!with(&d, o, con(&k.id, t, "", &[])).is_nan(), "{}", k.id);
			d.objects.get_mut(o).unwrap().scale = Vec3::ONE;
		}
	}
}
