//! Pictures on the processor, looked up as the renderer does.
use super::{color::srgb_to_linear, fr};
use glam::{Vec2, Vec3, Vec4};
use r3d_core::{ColorSpace, Image, Pixels};
use std::sync::LazyLock;

static SRGB: LazyLock<[f32; 256]> = LazyLock::new(|| std::array::from_fn(|i| srgb_to_linear(Vec3::splat(i as f32 / 255.0)).x));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
	Repeat,
	Extend,
	Clip,
	Mirror,
}
impl Edge {
	pub fn parse(s: &str) -> Edge {
		match s {
			"extend" => Edge::Extend,
			"clip" => Edge::Clip,
			"mirror" => Edge::Mirror,
			_ => Edge::Repeat,
		}
	}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
	Closest,
	Linear,
	Cubic,
}
impl Filter {
	pub fn parse(s: &str) -> Filter {
		match s {
			"closest" => Filter::Closest,
			"cubic" | "smart" => Filter::Cubic,
			_ => Filter::Linear,
		}
	}
}
/// A picture ready to be looked up; shares its pixels with the image.
#[derive(Clone)]
pub struct Picture {
	pub w: usize,
	pub h: usize,
	px: Pixels,
	space: ColorSpace,
}
/// ACEScg to Rec.709, Bradford between the white points.
pub fn from_acescg(c: Vec4) -> Vec4 {
	Vec4::new(1.705_05 * c.x - 0.621_79 * c.y - 0.083_26 * c.z, -0.130_26 * c.x + 1.140_80 * c.y - 0.010_55 * c.z, -0.024_00 * c.x - 0.128_97 * c.y + 1.152_97 * c.z, c.w)
}
impl Picture {
	/// None when the image holds no pixels of the right size.
	pub fn new(i: &Image) -> Option<Picture> {
		let (w, h) = (i.width.max(0) as usize, i.height.max(0) as usize);
		let n = match &i.pixels {
			Pixels::U8(b) => b.len(),
			Pixels::F32(b) => b.len(),
			Pixels::None => return None,
		};
		(n == w * h * 4 && n > 0).then(|| Picture { w, h, px: i.pixels.clone(), space: i.color_space })
	}
	/// Linear colour of a pixel, rows from the top.
	pub fn pixel(&self, x: usize, y: usize) -> Vec4 {
		let i = (y * self.w + x) * 4;
		let c = match &self.px {
			Pixels::U8(b) => {
				let c = |k: usize| if self.space == ColorSpace::Srgb { SRGB[b[i + k] as usize] } else { b[i + k] as f32 / 255.0 };
				Vec4::new(c(0), c(1), c(2), b[i + 3] as f32 / 255.0)
			}
			Pixels::F32(b) => Vec4::new(b[i], b[i + 1], b[i + 2], b[i + 3]),
			Pixels::None => Vec4::ZERO,
		};
		if self.space == ColorSpace::Acescg { from_acescg(c) } else { c }
	}
	/// `q` counts from the lower left corner, 0..1 over the picture.
	pub fn at(&self, q: Vec2, filter: Filter, edge: Edge) -> Vec4 {
		let size = Vec2::new(self.w as f32, self.h as f32);
		if filter == Filter::Cubic {
			// the same four linear lookups as the shader (Sigg and Hadwiger 2005)
			let p = q * size - 0.5;
			let i = p.floor();
			let f = p - i;
			let g = Vec2::ONE - f;
			let w0 = g * g * g / 6.0;
			let w1 = Vec2::splat(2.0 / 3.0) - 0.5 * f * f * (2.0 - f);
			let w2 = Vec2::splat(2.0 / 3.0) - 0.5 * g * g * (2.0 - g);
			let w3 = f * f * f / 6.0;
			let (a, b) = (w0 + w1, w2 + w3);
			let (u, v) = ((i - 0.5 + w1 / a) / size, (i + 1.5 + w3 / b) / size);
			let l = |x: f32, y: f32| self.at(Vec2::new(x, y), Filter::Linear, edge);
			return (l(u.x, u.y) * a.x + l(v.x, u.y) * b.x) * a.y + (l(u.x, v.y) * a.x + l(v.x, v.y) * b.x) * b.y;
		}
		let mut uv = Vec2::new(q.x, 1.0 - q.y);
		match edge {
			Edge::Extend => uv = uv.clamp(0.5 / size, Vec2::ONE - 0.5 / size),
			Edge::Clip if uv.cmplt(Vec2::ZERO).any() || uv.cmpgt(Vec2::ONE).any() => return Vec4::ZERO,
			Edge::Mirror => uv = Vec2::new(1.0 - (1.0 - 2.0 * fr(uv.x * 0.5)).abs(), 1.0 - (1.0 - 2.0 * fr(uv.y * 0.5)).abs()),
			_ => {}
		}
		if !uv.is_finite() {
			return Vec4::ZERO;
		}
		let wrap = |x: i64, y: i64| self.pixel(x.rem_euclid(self.w as i64) as usize, y.rem_euclid(self.h as i64) as usize);
		if filter == Filter::Closest {
			let p = (uv * size).floor();
			return wrap(p.x as i64, p.y as i64);
		}
		let p = uv * size - 0.5;
		let i = p.floor();
		let f = p - i;
		let (x, y) = (i.x as i64, i.y as i64);
		(wrap(x, y) * (1.0 - f.x) + wrap(x + 1, y) * f.x) * (1.0 - f.y) + (wrap(x, y + 1) * (1.0 - f.x) + wrap(x + 1, y + 1) * f.x) * f.y
	}
}
/// Ways to lay a flat picture round a thing.
pub fn map_sphere(v: Vec3) -> Vec2 {
	let p = v * 2.0 - 1.0;
	Vec2::new(fr(p.x.atan2(-p.y) / std::f32::consts::TAU + 0.5), 1.0 - (p.z / p.length().max(1e-9)).clamp(-1.0, 1.0).acos() / std::f32::consts::PI)
}
pub fn map_tube(v: Vec3) -> Vec2 {
	let p = v * 2.0 - 1.0;
	Vec2::new(fr(p.x.atan2(-p.y) / std::f32::consts::TAU + 0.5), v.z)
}
pub fn map_equi(d: Vec3) -> Vec2 {
	Vec2::new(fr(0.5 - d.y.atan2(d.x) / std::f32::consts::TAU), 1.0 - (d.z / d.length().max(1e-9)).clamp(-1.0, 1.0).acos() / std::f32::consts::PI)
}
pub fn map_mirror(d: Vec3) -> Vec2 {
	let q = d.normalize_or_zero() - Vec3::Y;
	let l = q.length();
	if l > 1e-6 { Vec2::new(q.x, q.z) / l * 0.5 + 0.5 } else { Vec2::splat(0.5) }
}
