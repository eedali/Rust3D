//! Curves and 3D text: splines with optional extrusion and bevel.
use crate::{AnimData, Font, Id, Material, Object, PropMap, datablock};
use glam::Vec3;
use r3d_derive::{Reflect, ReflectEnum};
use serde::{Deserialize, Serialize};

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SplineKind {
	Poly,
	#[default]
	Bezier,
	Nurbs,
	CatmullRom,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CurveHandle {
	Free,
	Aligned,
	Vector,
	#[default]
	Auto,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FillMode {
	/// Flat curves: fill the inside
	#[default]
	Both,
	Front,
	Back,
	None,
	Half,
	Full,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TextAlign {
	#[default]
	Left,
	Center,
	Right,
	Justify,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct CurvePoint {
	pub co: Vec3,
	pub left: Vec3,
	pub right: Vec3,
	pub left_type: CurveHandle,
	pub right_type: CurveHandle,
	#[prop(unit = "angle")]
	pub tilt: f32,
	#[prop(min = 0.0)]
	pub radius: f32,
	#[prop(desc = "NURBS weight")]
	pub weight: f32,
	pub selected: bool,
	pub hidden: bool,
}
impl Default for CurvePoint {
	fn default() -> Self {
		CurvePoint { co: Vec3::ZERO, left: Vec3::NEG_X, right: Vec3::X, left_type: CurveHandle::Auto, right_type: CurveHandle::Auto, tilt: 0.0, radius: 1.0, weight: 1.0, selected: false, hidden: false }
	}
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Spline {
	pub kind: SplineKind,
	pub cyclic: bool,
	pub points: Vec<CurvePoint>,
	#[prop(min = 1, max = 1024)]
	pub resolution: i32,
	#[prop(min = 2, max = 6)]
	pub order: i32,
	#[prop(desc = "NURBS reach their end points")]
	pub endpoint: bool,
	#[prop(desc = "NURBS are made of pieces that meet in a point, as Bezier curves are: with weights they give exact circles")]
	pub bezier: bool,
	pub smooth: bool,
	pub material: i32,
}
impl Default for Spline {
	fn default() -> Self {
		Spline { kind: SplineKind::Bezier, cyclic: false, points: Vec::new(), resolution: 12, order: 4, endpoint: true, bezier: false, smooth: true, material: 0 }
	}
}

/// Length of an automatic handle against its segment. Four points then make (nearly) a circle.
const ROUND: f32 = 0.390_411_53;

impl Spline {
	/// Put automatic, vector and aligned handles where they belong.
	pub fn fix_handles(&mut self) {
		let n = self.points.len();
		if n == 0 || self.points.iter().all(|p| p.left_type == CurveHandle::Free && p.right_type == CurveHandle::Free) {
			return;
		}
		let co: Vec<Vec3> = self.points.iter().map(|p| p.co).collect();
		let wrap = self.cyclic && n > 1;
		for (i, p) in self.points.iter_mut().enumerate() {
			let prev = if i > 0 { Some(co[i - 1]) } else { wrap.then(|| co[n - 1]) };
			let next = if i + 1 < n { Some(co[i + 1]) } else { wrap.then(|| co[0]) };
			// at an open end the line goes straight on
			let (a, b) = match (prev, next) {
				(Some(a), Some(b)) => (a, b),
				(Some(a), None) => (a, p.co * 2.0 - a),
				(None, Some(b)) => (p.co * 2.0 - b, b),
				_ => (p.co - Vec3::X, p.co + Vec3::X),
			};
			let (la, lb) = (a.distance(p.co), b.distance(p.co));
			let dir = ((p.co - a).normalize_or_zero() + (b - p.co).normalize_or_zero()).normalize_or((b - a).normalize_or(Vec3::X));
			// next to a very short segment a long handle would overshoot
			let auto = |l: f32, other: f32| dir * l.min(if other > 0.0 { other * 5.0 } else { l }) * ROUND;
			match p.left_type {
				CurveHandle::Auto => p.left = p.co - auto(la, lb),
				CurveHandle::Vector => p.left = p.co + (a - p.co) / 3.0,
				_ => {}
			}
			match p.right_type {
				CurveHandle::Auto => p.right = p.co + auto(lb, la),
				CurveHandle::Vector => p.right = p.co + (b - p.co) / 3.0,
				_ => {}
			}
			if p.left_type == CurveHandle::Aligned {
				p.left = p.co - (p.right - p.co).normalize_or(dir) * p.left.distance(p.co);
			} else if p.right_type == CurveHandle::Aligned {
				p.right = p.co - (p.left - p.co).normalize_or(-dir) * p.right.distance(p.co);
			}
		}
	}
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct TextSettings {
	pub enabled: bool,
	pub body: String,
	pub font: Id<Font>,
	#[prop(min = 0.0)]
	pub size: f32,
	pub align: TextAlign,
	pub shear: f32,
	pub char_spacing: f32,
	pub word_spacing: f32,
	pub line_spacing: f32,
	#[prop(desc = "Wrap at this width, 0 = no wrapping")]
	pub box_width: f32,
}
impl Default for TextSettings {
	fn default() -> Self {
		TextSettings { enabled: false, body: "Text".into(), font: Id::NONE, size: 1.0, align: TextAlign::Left, shear: 0.0, char_spacing: 1.0, word_spacing: 1.0, line_spacing: 1.0, box_width: 0.0 }
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Curve {
	pub name: String,
	#[prop(desc = "Lies in its XY plane and can be filled")]
	pub flat: bool,
	pub splines: Vec<Spline>,
	pub fill: FillMode,
	#[prop(unit = "length", desc = "Half thickness")]
	pub extrude: f32,
	#[prop(unit = "length")]
	pub offset: f32,
	#[prop(unit = "length", min = 0.0)]
	pub bevel_depth: f32,
	#[prop(min = 0, max = 32)]
	pub bevel_resolution: i32,
	#[prop(desc = "Curve used as the cross section")]
	pub bevel_object: Id<Object>,
	pub taper_object: Id<Object>,
	#[prop(min = 0.0, max = 1.0)]
	pub bevel_start: f32,
	#[prop(min = 0.0, max = 1.0)]
	pub bevel_end: f32,
	pub fill_caps: bool,
	#[prop(desc = "z_up | minimum | tangent")]
	pub twist_mode: String,
	pub text: TextSettings,
	pub materials: Vec<Id<Material>>,
	#[prop(desc = "Path length in frames for Follow Path")]
	pub path_duration: i32,
	#[prop(skip)]
	pub anim: AnimData,
	pub props: PropMap,
}
datablock!(Curve, Curve, curves);
impl Default for Curve {
	fn default() -> Self {
		Curve {
			name: "Curve".into(),
			flat: false,
			splines: Vec::new(),
			fill: FillMode::Full,
			extrude: 0.0,
			offset: 0.0,
			bevel_depth: 0.0,
			bevel_resolution: 4,
			bevel_object: Id::NONE,
			taper_object: Id::NONE,
			bevel_start: 0.0,
			bevel_end: 1.0,
			fill_caps: false,
			twist_mode: "minimum".into(),
			text: TextSettings::default(),
			materials: Vec::new(),
			path_duration: 100,
			anim: AnimData::default(),
			props: PropMap::new(),
		}
	}
}
