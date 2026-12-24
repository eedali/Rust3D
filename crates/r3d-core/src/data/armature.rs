use crate::{AnimData, Buf, Constraint, PropMap, RotationMode, datablock, euler_mat};
use glam::{Mat3, Mat4, Quat, Vec3, Vec4};
use r3d_derive::Reflect;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Bone {
	pub name: String,
	/// name of the parent bone, empty = root
	pub parent: String,
	#[prop(desc = "Head sits on the parent's tail")]
	pub connected: bool,
	#[prop(unit = "length")]
	pub head: Vec3,
	#[prop(unit = "length")]
	pub tail: Vec3,
	#[prop(unit = "angle")]
	pub roll: f32,
	#[prop(desc = "Moves the mesh")]
	pub deform: bool,
	pub inherit_rotation: bool,
	#[prop(desc = "full | none | average | aligned | fix_shear")]
	pub inherit_scale: String,
	pub local_location: bool,
	#[prop(min = 0.0)]
	pub envelope_distance: f32,
	pub envelope_weight: f32,
	pub head_radius: f32,
	pub tail_radius: f32,
	#[prop(min = 1, max = 32, desc = "Bendy bone segments")]
	pub segments: i32,
	#[prop(desc = "Bone that shapes the start of a bendy bone; empty = the connected parent")]
	pub handle_in: String,
	#[prop(desc = "Bone that shapes the end of a bendy bone; empty = the connected child")]
	pub handle_out: String,
	pub collection: String,
	pub hidden: bool,
	pub selected: bool,
	pub select_head: bool,
	pub select_tail: bool,
}
impl Default for Bone {
	fn default() -> Self {
		Bone {
			name: "Bone".into(),
			parent: String::new(),
			connected: false,
			head: Vec3::ZERO,
			tail: Vec3::Z,
			roll: 0.0,
			deform: true,
			inherit_rotation: true,
			inherit_scale: "full".into(),
			local_location: true,
			envelope_distance: 0.25,
			envelope_weight: 1.0,
			head_radius: 0.1,
			tail_radius: 0.05,
			segments: 1,
			handle_in: String::new(),
			handle_out: String::new(),
			collection: String::new(),
			hidden: false,
			selected: false,
			select_head: false,
			select_tail: false,
		}
	}
}
impl Bone {
	pub fn length(&self) -> f32 {
		self.head.distance(self.tail)
	}
	/// Rest matrix in armature space: Y runs along the bone, roll turns about it.
	pub fn rest(&self) -> Mat4 {
		let y = (self.tail - self.head).normalize_or(Vec3::Y);
		// shortest turn from +Y to the bone, then the roll
		let q = if y.y < -0.999999 { Quat::from_rotation_z(std::f32::consts::PI) } else { Quat::from_rotation_arc(Vec3::Y, y) };
		Mat4::from_translation(self.head) * Mat4::from_mat3(Mat3::from_axis_angle(y, self.roll) * Mat3::from_quat(q))
	}
}

/// Bones are put into collections by name (`Bone::collection`).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct BoneCollection {
	pub name: String,
	pub hidden: bool,
	#[prop(color, desc = "Colour of its bones in the viewport; black = the theme's")]
	pub color: Vec3,
}

#[derive(Clone, Debug, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Armature {
	pub name: String,
	pub bones: Vec<Bone>,
	pub collections: Vec<BoneCollection>,
	pub active_bone: String,
	#[prop(desc = "Show and deform in rest position")]
	pub rest_position: bool,
	#[prop(desc = "octahedral | stick | bbone | envelope | wire")]
	pub display: String,
	pub show_names: bool,
	pub show_axes: bool,
	#[prop(skip)]
	pub anim: AnimData,
	pub props: PropMap,
}
datablock!(Armature, Armature, armatures);
impl Default for Armature {
	fn default() -> Self {
		Armature { name: "Armature".into(), bones: Vec::new(), collections: Vec::new(), active_bone: String::new(), rest_position: false, display: "octahedral".into(), show_names: false, show_axes: false, anim: AnimData::default(), props: PropMap::new() }
	}
}
impl Armature {
	pub fn bone(&self, name: &str) -> Option<&Bone> {
		self.bones.iter().find(|b| b.name == name)
	}
	pub fn bone_index(&self, name: &str) -> Option<usize> {
		self.bones.iter().position(|b| b.name == name)
	}
}

/// Pose of one bone, relative to its rest position.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct PoseBone {
	pub location: Vec3,
	pub rotation_mode: RotationMode,
	#[prop(unit = "angle")]
	pub rotation_euler: Vec3,
	pub rotation_quaternion: Quat,
	pub rotation_axis_angle: Vec4,
	pub scale: Vec3,
	pub constraints: Vec<Constraint>,
	pub lock_ik_x: bool,
	pub lock_ik_y: bool,
	pub lock_ik_z: bool,
	pub ik_stretch: f32,
	pub ik_stiffness: Vec3,
	pub ik_limit: bool,
	pub ik_min: Vec3,
	pub ik_max: Vec3,
	#[prop(desc = "Object drawn instead of the bone")]
	pub custom_shape: crate::Id<crate::Object>,
	#[prop(label = "Curve In")]
	pub bbone_curve_in: glam::Vec2,
	#[prop(label = "Curve Out")]
	pub bbone_curve_out: glam::Vec2,
	#[prop(label = "Ease In", desc = "Length of the start handle of a bendy bone")]
	pub bbone_ease_in: f32,
	#[prop(label = "Ease Out")]
	pub bbone_ease_out: f32,
	#[prop(label = "Roll In", unit = "angle")]
	pub bbone_roll_in: f32,
	#[prop(label = "Roll Out", unit = "angle")]
	pub bbone_roll_out: f32,
	#[prop(label = "Scale In")]
	pub bbone_scale_in: f32,
	#[prop(label = "Scale Out")]
	pub bbone_scale_out: f32,
	pub selected: bool,
	pub props: PropMap,
}
impl Default for PoseBone {
	fn default() -> Self {
		PoseBone {
			location: Vec3::ZERO,
			rotation_mode: RotationMode::Quaternion,
			rotation_euler: Vec3::ZERO,
			rotation_quaternion: Quat::IDENTITY,
			rotation_axis_angle: Vec4::new(0.0, 1.0, 0.0, 0.0),
			scale: Vec3::ONE,
			constraints: Vec::new(),
			lock_ik_x: false,
			lock_ik_y: false,
			lock_ik_z: false,
			ik_stretch: 0.0,
			ik_stiffness: Vec3::ZERO,
			ik_limit: false,
			ik_min: Vec3::splat(-std::f32::consts::PI),
			ik_max: Vec3::splat(std::f32::consts::PI),
			custom_shape: crate::Id::NONE,
			bbone_curve_in: glam::Vec2::ZERO,
			bbone_curve_out: glam::Vec2::ZERO,
			bbone_ease_in: 1.0,
			bbone_ease_out: 1.0,
			bbone_roll_in: 0.0,
			bbone_roll_out: 0.0,
			bbone_scale_in: 1.0,
			bbone_scale_out: 1.0,
			selected: false,
			props: PropMap::new(),
		}
	}
}
impl PoseBone {
	pub fn matrix(&self) -> Mat4 {
		let r = match self.rotation_mode {
			RotationMode::Quaternion => Mat3::from_quat(self.rotation_quaternion.normalize()),
			RotationMode::AxisAngle => Mat3::from_axis_angle(self.rotation_axis_angle.truncate().normalize_or(Vec3::Y), self.rotation_axis_angle.w),
			m => euler_mat(self.rotation_euler, m),
		};
		Mat4::from_translation(self.location) * Mat4::from_mat3(r * Mat3::from_diagonal(self.scale))
	}
}

/// Deformation cage.
#[derive(Clone, Debug, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Lattice {
	pub name: String,
	#[prop(min = 1, max = 64)]
	pub points_u: i32,
	#[prop(min = 1, max = 64)]
	pub points_v: i32,
	#[prop(min = 1, max = 64)]
	pub points_w: i32,
	#[prop(desc = "linear | cardinal | catmull_rom | bspline")]
	pub interpolation: String,
	#[prop(unit = "length", min = 0.0001, desc = "Sides of the box when nothing is moved")]
	pub extent: Vec3,
	/// moved points, u fastest; empty = undeformed
	#[prop(skip)]
	pub points: Buf<Vec3>,
	#[prop(skip)]
	pub selected: Buf<u8>,
	#[prop(skip)]
	pub anim: AnimData,
	pub props: PropMap,
}
datablock!(Lattice, Lattice, lattices);
impl Default for Lattice {
	fn default() -> Self {
		Lattice { name: "Lattice".into(), points_u: 2, points_v: 2, points_w: 2, interpolation: "bspline".into(), extent: Vec3::ONE, points: Buf::default(), selected: Buf::default(), anim: AnimData::default(), props: PropMap::new() }
	}
}
impl Lattice {
	pub fn dims(&self) -> [usize; 3] {
		[self.points_u.max(1) as usize, self.points_v.max(1) as usize, self.points_w.max(1) as usize]
	}
	/// Undeformed grid round the origin.
	pub fn rest_point(&self, u: usize, v: usize, w: usize) -> Vec3 {
		let d = self.dims();
		let f = |i: usize, n: usize| if n > 1 { i as f32 / (n - 1) as f32 - 0.5 } else { 0.0 };
		Vec3::new(f(u, d[0]), f(v, d[1]), f(w, d[2])) * self.extent
	}
}
