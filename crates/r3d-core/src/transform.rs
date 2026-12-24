//! How a selection is moved, turned and scaled. `object.transform`, `mesh.transform`, `pose.transform` and the like share
//! these parameters, so the viewport drives all of them with one tool.
use crate::{RotationMode, euler_mat};
use glam::{Mat3, Mat4, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Delta {
	/// Move by, along the axes of `basis`
	#[serde(skip_serializing_if = "Option::is_none")]
	pub translate: Option<[f32; 3]>,
	/// Turn by these degrees about X, Y, Z
	#[serde(skip_serializing_if = "Option::is_none")]
	pub rotate: Option<[f32; 3]>,
	/// Axis to turn about by `angle`
	#[serde(skip_serializing_if = "Option::is_none")]
	pub axis: Option<[f32; 3]>,
	/// Degrees to turn about `axis`
	#[serde(skip_serializing_if = "is_zero")]
	pub angle: f32,
	/// Scale by, along the axes of `basis`
	#[serde(skip_serializing_if = "Option::is_none")]
	pub scale: Option<[f32; 3]>,
	/// Point that turning and scaling leave in place. Default: by the pivot setting.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub center: Option<[f32; 3]>,
	/// X, Y and Z axis to work along. Default: the world axes.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub basis: Option<[[f32; 3]; 3]>,
}
fn is_zero(v: &f32) -> bool {
	*v == 0.0
}
impl Delta {
	/// World matrix of the change; `center` is used when none was given.
	pub fn matrix(&self, center: Vec3) -> Mat4 {
		let c = self.center.map_or(center, Vec3::from);
		let b = self.basis.map_or(Mat3::IDENTITY, |b| Mat3::from_cols(Vec3::from(b[0]).normalize_or(Vec3::X), Vec3::from(b[1]).normalize_or(Vec3::Y), Vec3::from(b[2]).normalize_or(Vec3::Z)));
		let mut m = b * Mat3::from_diagonal(self.scale.map_or(Vec3::ONE, Vec3::from)) * b.inverse();
		if let Some(r) = self.rotate {
			m = b * euler_mat(Vec3::from(r) * std::f32::consts::PI / 180.0, RotationMode::Xyz) * b.inverse() * m;
		}
		if let Some(a) = self.axis {
			m = Mat3::from_axis_angle(Vec3::from(a).normalize_or(Vec3::Z), self.angle.to_radians()) * m;
		}
		Mat4::from_translation(c + b * self.translate.map_or(Vec3::ZERO, Vec3::from)) * Mat4::from_mat3(m) * Mat4::from_translation(-c)
	}
}
