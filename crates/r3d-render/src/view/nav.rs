//! The free camera of a view: a point to look at, a direction and a distance.
use glam::{Mat3, Mat4, Quat, Vec2, Vec3};
use r3d_core::{CameraKind, Lens};
use r3d_eval::EvalScene;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Orbit {
	pub center: Vec3,
	/// view to world: the camera looks down its own -Z
	pub rotation: Quat,
	pub distance: f32,
	pub ortho: bool,
	/// focal length for a 36 mm wide picture
	pub lens: f32,
}
impl Default for Orbit {
	fn default() -> Self {
		let mut o = Orbit { center: Vec3::ZERO, rotation: Quat::IDENTITY, distance: 12.0, ortho: false, lens: 50.0 };
		o.look(-0.65, 0.48);
		o
	}
}
impl Orbit {
	/// Look from an azimuth (0 = from the front, -Y) and a height angle, in radians.
	pub fn look(&mut self, azimuth: f32, elevation: f32) {
		self.rotation = Quat::from_mat3(&(Mat3::from_rotation_z(azimuth) * Mat3::from_rotation_x(std::f32::consts::FRAC_PI_2 - elevation)));
	}
	/// front, back, left, right, top, bottom, iso. False for other names.
	pub fn preset(&mut self, name: &str) -> bool {
		use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI};
		let (a, e) = match name {
			"front" => (0.0, 0.0),
			"back" => (PI, 0.0),
			"right" => (FRAC_PI_2, 0.0),
			"left" => (-FRAC_PI_2, 0.0),
			"top" => (0.0, FRAC_PI_2),
			"bottom" => (0.0, -FRAC_PI_2),
			"iso" => (FRAC_PI_4, 0.6155),
			_ => return false,
		};
		self.look(a, e);
		true
	}
	/// Axis the view looks along, when it is one of the presets: 0 = Z, 1 = Y, 2 = X.
	pub fn axis(&self) -> Option<u32> {
		let f = (self.rotation * Vec3::Z).abs();
		if f.z > 0.99999 {
			Some(0)
		} else if f.y > 0.99999 {
			Some(1)
		} else if f.x > 0.99999 {
			Some(2)
		} else {
			None
		}
	}
	/// Turntable: x turns about the world's Z, y tilts.
	pub fn turn(&mut self, d: Vec2) {
		let up = if (self.rotation * Vec3::Y).z < -1e-4 { -1.0 } else { 1.0 };
		self.rotation = (Quat::from_rotation_z(-d.x * up) * self.rotation * Quat::from_rotation_x(-d.y)).normalize();
	}
	pub fn roll(&mut self, a: f32) {
		self.rotation = (self.rotation * Quat::from_rotation_z(a)).normalize();
	}
	fn tan(&self) -> f32 {
		18.0 / self.lens
	}
	/// Move by a part of the picture width.
	pub fn pan(&mut self, d: Vec2) {
		let k = 2.0 * self.tan() * self.distance;
		self.center += self.rotation * Vec3::new(-d.x * k, d.y * k, 0.0);
	}
	/// `by` > 1 comes nearer; `at` stays under the pointer.
	pub fn zoom(&mut self, by: f32, at: Option<Vec3>) {
		let d = (self.distance / by).clamp(1e-5, 1e7);
		if let Some(p) = at {
			let k = d / self.distance;
			self.center = p + (self.center - p) * k;
		}
		self.distance = d;
	}
	pub fn position(&self) -> Vec3 {
		self.center + self.rotation * Vec3::Z * self.distance
	}
	pub fn lens(&self) -> Lens {
		let far = self.distance * 100.0;
		let back = if self.ortho { self.distance.max(1.0) * 50.0 } else { 0.0 };
		Lens {
			kind: if self.ortho { CameraKind::Orthographic } else { CameraKind::Perspective },
			matrix: Mat4::from_rotation_translation(self.rotation, self.position() + self.rotation * Vec3::Z * back),
			tan: if self.ortho { self.tan() * self.distance } else { self.tan() },
			shift: Vec2::ZERO,
			focus: self.distance,
			aperture: 0.0,
			blades: 0,
			blade_rotation: 0.0,
			ratio: 1.0,
			near: if self.ortho { 0.0 } else { (self.distance * 1e-3).clamp(1e-5, 0.1) },
			far: far + back,
			..Default::default()
		}
	}
	/// Fit a box into a picture of the given width / height.
	pub fn frame(&mut self, b: (Vec3, Vec3), aspect: f32) {
		let r = ((b.1 - b.0).length() * 0.5).max(1e-4);
		self.center = (b.0 + b.1) * 0.5;
		// the shorter side has to hold the sphere round the box
		let t = self.tan() / aspect.max(1.0);
		self.distance = r / (t / (1.0 + t * t).sqrt()) * 1.05;
	}
}

/// Box round everything that is drawn, or round some objects only.
pub fn bounds(s: &EvalScene, only: Option<&dyn Fn(r3d_core::Id<r3d_core::Object>) -> bool>) -> Option<(Vec3, Vec3)> {
	let mut b: Option<(Vec3, Vec3)> = None;
	let mut add = |p: Vec3| b = Some(b.map_or((p, p), |(a, c)| (a.min(p), c.max(p))));
	for i in &s.instances {
		if only.is_none_or(|f| f(i.root)) {
			let (a, c) = i.mesh.tight();
			(0..8).for_each(|k| add(i.matrix.transform_point3(Vec3::new(if k & 1 == 0 { a.x } else { c.x }, if k & 2 == 0 { a.y } else { c.y }, if k & 4 == 0 { a.z } else { c.z }))));
		}
	}
	if let Some(f) = only {
		for (id, o) in s.doc.objects.iter() {
			if f(id) && !s.instances.iter().any(|i| i.root == id) {
				let m = s.world.matrix(id);
				let r = if o.data.is_none() { o.empty_size } else { 0.5 };
				let p = m.w_axis.truncate();
				add(p - r);
				add(p + r);
			}
		}
	}
	b
}
