//! Cameras, with a real lens and an optional orbit rig for macro and product shots.
use crate::{AnimData, Id, Object, PropMap, datablock};
use glam::{Mat4, Vec2, Vec3};
use r3d_derive::{Reflect, ReflectEnum};
use serde::{Deserialize, Serialize};

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CameraKind {
	#[default]
	Perspective,
	Orthographic,
	Panoramic,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SensorFit {
	#[default]
	Auto,
	Horizontal,
	Vertical,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PanoKind {
	#[default]
	Equirectangular,
	/// a circle; its radius is the angle
	Fisheye,
	/// the same, stretched over the whole picture
	FisheyeFull,
	/// equal areas, by focal length and sensor, as real lenses have it
	FisheyeLens,
	/// six squares: +X -X +Y above -Y +Z -Z
	CubeMap,
	MirrorBall,
}

/// Camera placed by angles round a point, framed by the width of the field at that point. Takes over transform, focus and
/// aperture while it is on; every value can be keyed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct OrbitRig {
	pub enabled: bool,
	#[prop(unit = "degree")]
	pub azimuth: f32,
	#[prop(unit = "degree")]
	pub elevation: f32,
	#[prop(unit = "degree")]
	pub roll: f32,
	#[prop(unit = "length", min = 0.00001, desc = "Width of the picture at the aim point")]
	pub width: f32,
	#[prop(unit = "length")]
	pub aim: Vec3,
	#[prop(unit = "length", desc = "Point that is sharp")]
	pub focus: Vec3,
	#[prop(min = 0.0, desc = "Lens radius as a quarter share of the width")]
	pub blur: f32,
}
impl Default for OrbitRig {
	fn default() -> Self {
		OrbitRig { enabled: false, azimuth: -45.0, elevation: 30.0, roll: 0.0, width: 10.0, aim: Vec3::ZERO, focus: Vec3::ZERO, blur: 0.0 }
	}
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct DepthOfField {
	pub enabled: bool,
	#[prop(unit = "length", min = 0.0)]
	pub distance: f32,
	#[prop(desc = "Focus on this object instead of the distance")]
	pub object: Id<Object>,
	#[prop(min = 0.0001)]
	pub fstop: f32,
	#[prop(min = 0, max = 16)]
	pub blades: i32,
	#[prop(unit = "angle")]
	pub rotation: f32,
	#[prop(min = 0.01, desc = "Anamorphic bokeh")]
	pub ratio: f32,
}
impl Default for DepthOfField {
	fn default() -> Self {
		DepthOfField { enabled: false, distance: 10.0, object: Id::NONE, fstop: 2.8, blades: 0, rotation: 0.0, ratio: 1.0 }
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Camera {
	pub name: String,
	pub kind: CameraKind,
	#[prop(min = 1.0, max = 5000.0, desc = "Focal length in mm")]
	pub lens: f32,
	#[prop(min = 1.0, desc = "Sensor width in mm")]
	pub sensor_width: f32,
	#[prop(min = 1.0)]
	pub sensor_height: f32,
	pub sensor_fit: SensorFit,
	pub ortho_scale: f32,
	#[prop(desc = "Moves the picture on the sensor, in widths of the longer side")]
	pub shift: Vec2,
	#[prop(unit = "length", min = 0.000001)]
	pub clip_start: f32,
	#[prop(unit = "length")]
	pub clip_end: f32,
	pub dof: DepthOfField,
	pub orbit: OrbitRig,
	pub pano: PanoKind,
	#[prop(unit = "angle", min = 0.17, max = 31.4)]
	pub fisheye_fov: f32,
	pub show_passepartout: bool,
	#[prop(min = 0.0, max = 1.0)]
	pub passepartout_alpha: f32,
	pub show_thirds: bool,
	pub show_center: bool,
	pub show_safe_areas: bool,
	pub display_size: f32,
	#[prop(desc = "Seen in the 3D view when looking through the camera: a film that was tracked, a drawing to build after. It is not rendered")]
	pub background_image: Id<crate::Image>,
	#[prop(min = 0.0, max = 1.0)]
	pub background_alpha: f32,
	#[prop(desc = "Draw it over the scene instead of behind it")]
	pub background_front: bool,
	#[prop(skip)]
	pub anim: AnimData,
	pub props: PropMap,
}
datablock!(Camera, Camera, cameras);
impl Default for Camera {
	fn default() -> Self {
		Camera {
			name: "Camera".into(),
			kind: CameraKind::Perspective,
			lens: 50.0,
			sensor_width: 36.0,
			sensor_height: 24.0,
			sensor_fit: SensorFit::Auto,
			ortho_scale: 6.0,
			shift: Vec2::ZERO,
			clip_start: 0.1,
			clip_end: 1000.0,
			dof: DepthOfField::default(),
			orbit: OrbitRig::default(),
			pano: PanoKind::Equirectangular,
			fisheye_fov: std::f32::consts::PI,
			show_passepartout: true,
			passepartout_alpha: 0.5,
			show_thirds: false,
			show_center: false,
			show_safe_areas: false,
			display_size: 1.0,
			background_image: Id::NONE,
			background_alpha: 0.5,
			background_front: false,
			anim: AnimData::default(),
			props: PropMap::new(),
		}
	}
}

/// What a renderer needs to know about the lens at one instant.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Lens {
	pub kind: CameraKind,
	pub pano: PanoKind,
	/// half the field of a fisheye
	pub half_fov: f32,
	/// camera to world; looks down -Z, Y up
	pub matrix: Mat4,
	/// half picture width / distance (perspective) or half width (orthographic)
	pub tan: f32,
	/// in widths of the picture
	pub shift: Vec2,
	pub focus: f32,
	/// lens radius in scene units, 0 = pinhole
	pub aperture: f32,
	pub blades: i32,
	pub blade_rotation: f32,
	pub ratio: f32,
	pub near: f32,
	pub far: f32,
}

impl Camera {
	/// `focus` is the distance to the focus object, when there is one.
	pub fn lens_at(&self, world: Mat4, aspect: f32, focus: Option<f32>) -> Lens {
		// sensor width that spans the picture width
		let span = match self.sensor_fit {
			SensorFit::Horizontal => self.sensor_width,
			SensorFit::Vertical => self.sensor_height * aspect,
			SensorFit::Auto => self.sensor_width * aspect.min(1.0),
		};
		let tan = match self.kind {
			CameraKind::Orthographic => self.ortho_scale * 0.5 * aspect.min(1.0),
			_ => span * 0.5 / self.lens,
		};
		// a shift counts the side the sensor is fitted to
		let side = match self.sensor_fit {
			SensorFit::Horizontal => 1.0,
			SensorFit::Vertical => 1.0 / aspect,
			SensorFit::Auto => 1.0 / aspect.min(1.0),
		};
		let mut l = Lens {
			kind: self.kind,
			pano: self.pano,
			half_fov: self.fisheye_fov * 0.5,
			matrix: world,
			tan,
			shift: self.shift * side,
			focus: focus.unwrap_or(self.dof.distance).max(1e-5),
			aperture: if self.dof.enabled { self.lens * 1e-3 / (2.0 * self.dof.fstop.max(1e-4)) } else { 0.0 },
			blades: self.dof.blades,
			blade_rotation: self.dof.rotation,
			ratio: self.dof.ratio,
			near: self.clip_start,
			far: self.clip_end,
		};
		if self.orbit.enabled {
			let o = &self.orbit;
			let (az, el, roll) = (o.azimuth.to_radians(), o.elevation.to_radians(), o.roll.to_radians());
			let back = Vec3::new(az.cos() * el.cos(), az.sin() * el.cos(), el.sin());
			let pos = o.aim + back * o.width / (2.0 * tan);
			let x = (-back).cross(Vec3::Z).normalize_or(Vec3::X);
			let y = x.cross(-back);
			let (xr, yr) = (x * roll.cos() + y * roll.sin(), y * roll.cos() - x * roll.sin());
			l.matrix = Mat4::from_cols(xr.extend(0.0), yr.extend(0.0), back.extend(0.0), pos.extend(1.0));
			l.focus = (o.focus - pos).dot(-back).max(1e-5);
			l.aperture = o.blur * o.width / 4.0;
		}
		l
	}
}
impl Lens {
	pub fn position(&self) -> Vec3 {
		self.matrix.w_axis.truncate()
	}
	pub fn forward(&self) -> Vec3 {
		-self.matrix.z_axis.truncate()
	}
	pub fn view(&self) -> Mat4 {
		self.matrix.inverse()
	}
	/// Reversed depth: 1 at the near plane, 0 far away.
	pub fn projection(&self, aspect: f32) -> Mat4 {
		let shift = Mat4::from_translation(Vec3::new(-2.0 * self.shift.x, -2.0 * self.shift.y * aspect, 0.0));
		let (sx, sy) = (1.0 / self.tan, aspect / self.tan);
		let p = match self.kind {
			CameraKind::Orthographic => {
				let d = 1.0 / (self.far - self.near);
				Mat4::from_cols_array(&[sx, 0.0, 0.0, 0.0, 0.0, sy, 0.0, 0.0, 0.0, 0.0, d, 0.0, 0.0, 0.0, self.far * d, 1.0])
			}
			_ => Mat4::from_cols_array(&[sx, 0.0, 0.0, 0.0, 0.0, sy, 0.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, self.near, 0.0]),
		};
		shift * p
	}
}
