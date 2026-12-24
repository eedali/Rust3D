//! Objects place data in the scene: transform, parenting, modifiers, constraints, visibility.
use crate::{AnimData, DataRef, Datablock, Id, Material, PoseBone, PropMap, datablock};
use glam::{EulerRot, Mat3, Mat4, Quat, Vec3, Vec4};
use r3d_derive::{Reflect, ReflectEnum};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RotationMode {
	#[default]
	#[prop(label = "XYZ Euler")]
	Xyz,
	#[prop(label = "XZY Euler")]
	Xzy,
	#[prop(label = "YXZ Euler")]
	Yxz,
	#[prop(label = "YZX Euler")]
	Yzx,
	#[prop(label = "ZXY Euler")]
	Zxy,
	#[prop(label = "ZYX Euler")]
	Zyx,
	Quaternion,
	AxisAngle,
}

/// `XYZ` turns about X first, then Y, then Z (fixed axes).
pub fn euler_mat(e: Vec3, m: RotationMode) -> Mat3 {
	let (x, y, z) = (Mat3::from_rotation_x(e.x), Mat3::from_rotation_y(e.y), Mat3::from_rotation_z(e.z));
	match m {
		RotationMode::Xzy => y * z * x,
		RotationMode::Yxz => z * x * y,
		RotationMode::Yzx => x * z * y,
		RotationMode::Zxy => y * x * z,
		RotationMode::Zyx => x * y * z,
		_ => z * y * x,
	}
}
pub fn mat_euler(m: Mat3, mode: RotationMode) -> Vec3 {
	let q = Quat::from_mat3(&m);
	let e = |o| q.to_euler(o);
	match mode {
		RotationMode::Xzy => { let (a, b, c) = e(EulerRot::YZX); Vec3::new(c, a, b) }
		RotationMode::Yxz => { let (a, b, c) = e(EulerRot::ZXY); Vec3::new(b, c, a) }
		RotationMode::Yzx => { let (a, b, c) = e(EulerRot::XZY); Vec3::new(a, c, b) }
		RotationMode::Zxy => { let (a, b, c) = e(EulerRot::YXZ); Vec3::new(b, a, c) }
		RotationMode::Zyx => { let (a, b, c) = e(EulerRot::XYZ); Vec3::new(a, b, c) }
		_ => { let (a, b, c) = e(EulerRot::ZYX); Vec3::new(c, b, a) }
	}
}

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DisplayType {
	Bounds,
	Wire,
	Solid,
	#[default]
	Textured,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum EmptyShape {
	#[default]
	PlainAxes,
	Arrows,
	Circle,
	Cube,
	Sphere,
	Cone,
	SingleArrow,
	Image,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum InstanceKind {
	#[default]
	None,
	Vertices,
	Faces,
	Collection,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Modifier {
	pub name: String,
	/// id of a modifier definition: `subdivision`, `mirror`, `nodes`, ...
	#[prop(readonly)]
	pub kind: String,
	pub show_viewport: bool,
	pub show_render: bool,
	pub show_edit: bool,
	pub expanded: bool,
	pub params: PropMap,
}
impl Default for Modifier {
	fn default() -> Self {
		Modifier { name: "Modifier".into(), kind: String::new(), show_viewport: true, show_render: true, show_edit: true, expanded: true, params: PropMap::new() }
	}
}

/// Files from before the list had a map from kind to settings.
fn physics_list<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Modifier>, D::Error> {
	#[derive(Deserialize)]
	#[serde(untagged)]
	enum Any {
		List(Vec<Modifier>),
		Map(BTreeMap<String, PropMap>),
	}
	Ok(match Any::deserialize(d)? {
		Any::List(l) => l,
		Any::Map(m) => m.into_iter().map(|(kind, params)| Modifier { name: kind.clone(), kind, params, ..Default::default() }).collect(),
	})
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Constraint {
	pub name: String,
	#[prop(readonly)]
	pub kind: String,
	pub mute: bool,
	#[prop(min = 0.0, max = 1.0)]
	pub influence: f32,
	pub target: Id<Object>,
	#[prop(desc = "Bone or vertex group of the target")]
	pub subtarget: String,
	pub params: PropMap,
}
impl Default for Constraint {
	fn default() -> Self {
		Constraint { name: "Constraint".into(), kind: String::new(), mute: false, influence: 1.0, target: Id::NONE, subtarget: String::new(), params: PropMap::new() }
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Object {
	pub name: String,
	#[prop(unit = "length")]
	pub location: Vec3,
	pub rotation_mode: RotationMode,
	#[prop(unit = "angle")]
	pub rotation_euler: Vec3,
	pub rotation_quaternion: Quat,
	#[prop(desc = "Axis x, y, z and the angle")]
	pub rotation_axis_angle: Vec4,
	pub scale: Vec3,
	#[prop(unit = "length", desc = "Added on top of the location")]
	pub delta_location: Vec3,
	#[prop(unit = "angle")]
	pub delta_rotation: Vec3,
	pub delta_scale: Vec3,
	pub parent: Id<Object>,
	#[prop(desc = "Bone of the parent armature")]
	pub parent_bone: String,
	pub parent_inverse: Mat4,
	#[prop(desc = "Mesh, curve, light, camera ... shown by this object")]
	pub data: Option<DataRef>,
	/// overrides the materials of the data, slot by slot
	pub material_slots: Vec<Id<Material>>,
	pub active_material: u32,
	pub modifiers: Vec<Modifier>,
	pub constraints: Vec<Constraint>,
	pub pose: BTreeMap<String, PoseBone>,
	pub hide_viewport: bool,
	pub hide_render: bool,
	pub hide_select: bool,
	pub visible_camera: bool,
	pub visible_diffuse: bool,
	pub visible_glossy: bool,
	pub visible_transmission: bool,
	pub visible_volume: bool,
	pub visible_shadow: bool,
	#[prop(desc = "Catch shadows and reflections over a transparent background")]
	pub shadow_catcher: bool,
	pub holdout: bool,
	#[prop(min = 0.0, max = 1.0, desc = "Read by the Object Info node; fades see-through guides")]
	pub opacity: f32,
	#[prop(color)]
	pub color: Vec4,
	pub pass_index: i32,
	#[prop(desc = "Name under which the light of this object can be a picture of its own: pass `group:Name`")]
	pub light_group: String,
	pub display_type: DisplayType,
	pub show_name: bool,
	pub show_axis: bool,
	pub show_wire: bool,
	pub show_in_front: bool,
	pub empty_shape: EmptyShape,
	pub empty_size: f32,
	#[prop(desc = "Vertices and faces show the children of this object again on each of them")]
	pub instance_kind: InstanceKind,
	pub instance_collection: Id<crate::Collection>,
	#[prop(desc = "Copies on vertices look along the normal")]
	pub instance_align: bool,
	#[prop(desc = "Copies on faces grow with the size of the face")]
	pub instance_scaled: bool,
	pub instance_scale: f32,
	#[prop(desc = "Show the object itself besides the copies")]
	pub show_instancer_viewport: bool,
	pub show_instancer_render: bool,
	/// from object space to the space procedural finishes are laid out in
	pub texture_space: Mat4,
	#[prop(desc = "What the object is to the simulations: rigid body, joint, collision, force ...")]
	#[serde(deserialize_with = "physics_list")]
	pub physics: Vec<Modifier>,
	#[prop(skip)]
	pub anim: AnimData,
	pub selected: bool,
	pub props: PropMap,
}
datablock!(Object, Object, objects);

impl Default for Object {
	fn default() -> Self {
		Object {
			name: "Object".into(),
			location: Vec3::ZERO,
			rotation_mode: RotationMode::Xyz,
			rotation_euler: Vec3::ZERO,
			rotation_quaternion: Quat::IDENTITY,
			rotation_axis_angle: Vec4::new(0.0, 1.0, 0.0, 0.0),
			scale: Vec3::ONE,
			delta_location: Vec3::ZERO,
			delta_rotation: Vec3::ZERO,
			delta_scale: Vec3::ONE,
			parent: Id::NONE,
			parent_bone: String::new(),
			parent_inverse: Mat4::IDENTITY,
			data: None,
			material_slots: Vec::new(),
			active_material: 0,
			modifiers: Vec::new(),
			constraints: Vec::new(),
			pose: BTreeMap::new(),
			hide_viewport: false,
			hide_render: false,
			hide_select: false,
			visible_camera: true,
			visible_diffuse: true,
			visible_glossy: true,
			visible_transmission: true,
			visible_volume: true,
			visible_shadow: true,
			shadow_catcher: false,
			holdout: false,
			opacity: 1.0,
			color: Vec4::ONE,
			pass_index: 0,
			light_group: String::new(),
			display_type: DisplayType::Textured,
			show_name: false,
			show_axis: false,
			show_wire: false,
			show_in_front: false,
			empty_shape: EmptyShape::PlainAxes,
			empty_size: 1.0,
			instance_kind: InstanceKind::None,
			instance_collection: Id::NONE,
			instance_align: false,
			instance_scaled: false,
			instance_scale: 1.0,
			show_instancer_viewport: true,
			show_instancer_render: true,
			texture_space: Mat4::IDENTITY,
			physics: Vec::new(),
			anim: AnimData::default(),
			selected: false,
			props: PropMap::new(),
		}
	}
}

impl Object {
	pub fn new(name: &str, data: Option<DataRef>) -> Self {
		Object { name: name.into(), data, ..Default::default() }
	}
	pub fn data_id<T: Datablock>(&self) -> Option<Id<T>> {
		self.data?.id::<T>()
	}
	pub fn rotation(&self) -> Mat3 {
		match self.rotation_mode {
			RotationMode::Quaternion => Mat3::from_quat(self.rotation_quaternion.normalize()),
			RotationMode::AxisAngle => {
				let a = self.rotation_axis_angle;
				Mat3::from_axis_angle(a.truncate().normalize_or(Vec3::Y), a.w)
			}
			m => euler_mat(self.rotation_euler, m),
		}
	}
	/// Order of the angles in `delta_rotation`.
	pub fn delta_order(&self) -> RotationMode {
		match self.rotation_mode {
			RotationMode::Quaternion | RotationMode::AxisAngle => RotationMode::Xyz,
			m => m,
		}
	}
	/// Own transform, without parent and constraints.
	pub fn basis(&self) -> Mat4 {
		let r = euler_mat(self.delta_rotation, self.delta_order()) * self.rotation();
		Mat4::from_translation(self.location + self.delta_location) * Mat4::from_mat3(r * Mat3::from_diagonal(self.scale * self.delta_scale))
	}
	pub fn set_basis(&mut self, m: Mat4) {
		let (s, r, t) = decompose(m);
		self.location = t - self.delta_location;
		self.scale = s / self.delta_scale;
		let r = euler_mat(self.delta_rotation, self.delta_order()).transpose() * r;
		self.set_rotation(r);
	}
	pub fn set_rotation(&mut self, r: Mat3) {
		match self.rotation_mode {
			RotationMode::Quaternion => {
				let q = Quat::from_mat3(&r);
				self.rotation_quaternion = if q.dot(self.rotation_quaternion) < 0.0 { -q } else { q };
			}
			RotationMode::AxisAngle => {
				let (a, w) = Quat::from_mat3(&r).to_axis_angle();
				self.rotation_axis_angle = a.extend(w);
			}
			m => {
				// stay near the present angles, so that turning past 180 degrees does not jump
				let mut e = mat_euler(r, m);
				for i in 0..3 {
					e[i] += ((self.rotation_euler[i] - e[i]) / std::f32::consts::TAU).round() * std::f32::consts::TAU;
				}
				self.rotation_euler = e;
			}
		}
	}
}

/// The matrix of a thing that something is to be brought into the space of. Scaled to nothing along an axis it would have
/// no way back, and what goes through it would be no numbers: such axes get the length 1.
pub fn invertible(m: Mat4) -> Mat4 {
	if m.determinant() != 0.0 && m.inverse().is_finite() {
		return m;
	}
	let (s, r, t) = decompose(m);
	let some = |v: f32| if v.abs() > 1e-9 { v } else { 1.0 };
	Mat4::from_translation(t) * Mat4::from_mat3(r) * Mat4::from_scale(Vec3::new(some(s.x), some(s.y), some(s.z)))
}
/// scale, rotation, translation; mirrored matrices get a negative x scale, sheared ones lose the shear.
pub fn decompose(m: Mat4) -> (Vec3, Mat3, Vec3) {
	let l = Mat3::from_mat4(m);
	let mut s = Vec3::new(l.x_axis.length(), l.y_axis.length(), l.z_axis.length());
	if l.determinant() < 0.0 {
		s.x = -s.x;
	}
	let x = (l.x_axis / if s.x == 0.0 { 1.0 } else { s.x }).normalize_or(Vec3::X);
	let y = (l.y_axis - x * x.dot(l.y_axis)).normalize_or(x.any_orthonormal_vector());
	let z = x.cross(y);
	(s, Mat3::from_cols(x, y, z), m.w_axis.truncate())
}
