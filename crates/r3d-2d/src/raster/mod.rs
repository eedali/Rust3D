//! From drawings to pixels, at any size: exact coverage, linear light, 32 bit floats.
pub mod blend;
pub mod cover;
pub mod effects;
pub mod encode;
pub mod ink;
pub mod list;
pub mod outline;

pub use list::{Pix, Rect};
use r3d_core::Lens;
use r3d_core::glam::{Mat2, Mat4, Vec2, Vec3, Vec4, Vec4Swizzles};
use rayon::prelude::*;

/// Where a drawing is looked at from, and how large the picture is.
#[derive(Clone, Copy, Debug)]
pub struct View {
	/// World to clip space, depth 1 near and 0 far (as `Lens::projection` makes it)
	pub view_projection: Mat4,
	pub width: usize,
	pub height: usize,
	/// clip space to world
	pub inverse: Mat4,
	/// pixels per unit at distance 1
	pub scale: f32,
}
impl View {
	pub fn new(view_projection: Mat4, width: usize, height: usize) -> View {
		let t = view_projection.transpose();
		let (y, w) = (t.y_axis.xyz(), t.w_axis.xyz());
		// a shifted lens mixes the depth into the height; take it out again
		let l = w.length_squared();
		let y = if l > 0.0 { y - w * (y.dot(w) / l) } else { y };
		View { view_projection, width, height, inverse: view_projection.inverse(), scale: y.length() * height as f32 * 0.5 }
	}
	pub fn of(lens: &Lens, width: usize, height: usize) -> View {
		View::new(lens.projection(width as f32 / height as f32) * lens.view(), width, height)
	}
	/// Straight onto the XY plane: `center` in the middle, `scale` pixels per unit, Y up.
	pub fn flat(center: Vec2, scale: f32, width: usize, height: usize) -> View {
		View::turned(center, scale, 0.0, false, width, height)
	}
	/// The same with the paper turned counter-clockwise by some radians, or seen as in a mirror.
	pub fn turned(center: Vec2, scale: f32, turn: f32, mirror: bool, width: usize, height: usize) -> View {
		let r = Mat2::from_angle(turn) * Mat2::from_diagonal(Vec2::new(if mirror { -scale } else { scale }, scale));
		let k = Vec2::new(2.0 / width as f32, 2.0 / height as f32);
		let (x, y, t) = (r.x_axis * k, r.y_axis * k, -(r * center) * k);
		// depth: near = far up on Z, over a span large enough for anything that lies in a drawing
		let m = Mat4::from_cols(Vec4::new(x.x, x.y, 0.0, 0.0), Vec4::new(y.x, y.y, 0.0, 0.0), Vec4::new(0.0, 0.0, 1e-7, 0.0), Vec4::new(t.x, t.y, 0.5, 1.0));
		View::new(m, width, height)
	}
	/// Pixels (y down) and clip depth; None behind the camera.
	pub fn pixel(&self, p: Vec3) -> Option<Vec3> {
		let c = self.view_projection * p.extend(1.0);
		(c.w > 1e-6 && c.w >= c.z).then(|| self.to_pixel(c))
	}
	pub fn to_pixel(&self, c: Vec4) -> Vec3 {
		let k = 1.0 / c.w;
		Vec3::new((c.x * k * 0.5 + 0.5) * self.width as f32, (0.5 - c.y * k * 0.5) * self.height as f32, c.z * k)
	}
	/// Pixels per unit where something is.
	pub fn px_per_unit(&self, p: Vec3) -> f32 {
		self.scale / (self.view_projection * p.extend(1.0)).w.max(1e-6)
	}
	pub fn full(&self) -> Rect {
		Rect::new(0, 0, self.width as i32, self.height as i32)
	}
	/// Position of the eye, or the direction to it with w = 0 for parallel views.
	pub fn eye(&self) -> Vec4 {
		let e = self.inverse * Vec4::Z;
		if e.w.abs() > 1e-9 { e / e.w } else { e.xyz().normalize_or(Vec3::Z).extend(0.0) }
	}
	pub fn distance(&self, p: Vec3) -> f32 {
		let c = self.view_projection * p.extend(1.0);
		// parallel views have no distance; depth serves as well for sorting
		if self.eye().w == 0.0 { -c.z } else { c.w }
	}
}

/// What was rendered before, one number per pixel, rows from top to bottom.
#[derive(Clone, Copy, Debug)]
pub struct Depth<'a> {
	pub values: &'a [f32],
	pub kind: DepthKind,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepthKind {
	/// depth buffer of the viewport: 1 near, 0 far or nothing
	Clip,
	/// distance along the ray from the eye; 0 or infinite = nothing
	Distance,
	/// distance along the direction of view; 0 or infinite = nothing
	Planar,
}
impl Depth<'_> {
	pub fn clip(&self, v: &View) -> Vec<f32> {
		if self.kind == DepthKind::Clip {
			return self.values.to_vec();
		}
		let eye = v.eye();
		let (w, h) = (v.width, v.height);
		let mut out = vec![0f32; w * h];
		out.par_chunks_mut(w).zip(self.values.par_chunks(w)).enumerate().for_each(|(y, (o, d))| {
			for (x, (o, d)) in o.iter_mut().zip(d).enumerate() {
				if !d.is_finite() || *d <= 0.0 {
					continue;
				}
				let ndc = Vec2::new((x as f32 + 0.5) / w as f32 * 2.0 - 1.0, 1.0 - (y as f32 + 0.5) / h as f32 * 2.0);
				let on = v.inverse * Vec4::new(ndc.x, ndc.y, 1.0, 1.0);
				let on = on.xyz() / on.w;
				let p = if eye.w == 0.0 {
					on - eye.xyz() * *d
				} else {
					let ray = on - eye.xyz();
					if self.kind == DepthKind::Distance { eye.xyz() + ray.normalize() * *d } else { eye.xyz() + ray * (*d / (v.view_projection * on.extend(1.0)).w) }
				};
				let c = v.view_projection * p.extend(1.0);
				*o = c.z / c.w;
			}
		});
		out
	}
}

/// A finished picture: premultiplied linear light, rows from top to bottom.
#[derive(Clone, Debug)]
pub struct Picture {
	pub width: usize,
	pub height: usize,
	pub px: Vec<Vec4>,
}
impl Picture {
	pub fn new(width: usize, height: usize) -> Picture {
		Picture { width, height, px: vec![Vec4::ZERO; width * height] }
	}
	pub fn get(&self, x: usize, y: usize) -> Vec4 {
		self.px[y * self.width + x]
	}
	pub fn floats(&self) -> &[f32] {
		bytemuck::cast_slice(&self.px)
	}
	/// Straight sRGB with alpha, 8 bits, as PNG files want it.
	pub fn rgba8(&self) -> Vec<u8> {
		self.px
			.par_iter()
			.flat_map_iter(|c| {
				let v = if c.w > 0.0 { c.xyz() / c.w } else { Vec3::ZERO };
				let f = |x: f32| (ink::srgb(x.clamp(0.0, 1.0)) * 255.0 + 0.5) as u8;
				[f(v.x), f(v.y), f(v.z), (c.w.clamp(0.0, 1.0) * 255.0 + 0.5) as u8]
			})
			.collect()
	}
	/// Lay the picture over a plain colour (straight linear).
	pub fn over(&mut self, paper: Vec4) {
		let b = (paper.xyz() * paper.w).extend(paper.w);
		self.px.par_iter_mut().for_each(|p| *p = blend::over(b, *p));
	}
}
