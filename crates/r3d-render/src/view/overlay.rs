//! Lines, dots and flat areas drawn over a view: lights, cameras, bones, guides.
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable, PartialEq)]
pub struct Segment {
	pub a: [f32; 3],
	pub color: u32,
	pub b: [f32; 3],
	/// in pixels
	pub width: f32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable, PartialEq)]
pub struct Dot {
	pub p: [f32; 3],
	pub color: u32,
	pub size: f32,
	/// 0 = disc, 1 = square, 2 = diamond, 3 = ring
	pub shape: u32,
	pub pad: [u32; 2],
}
/// Corner of a flat triangle.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable, PartialEq)]
pub struct Tint {
	pub p: [f32; 3],
	pub color: u32,
}

pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> u32 {
	u32::from_le_bytes([r, g, b, a])
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overlay {
	pub lines: Vec<Segment>,
	pub dots: Vec<Dot>,
	pub tints: Vec<Tint>,
	/// seen through everything
	pub front_lines: Vec<Segment>,
	pub front_dots: Vec<Dot>,
	pub front_tints: Vec<Tint>,
	/// where the next marks go
	pub front: bool,
}

impl Overlay {
	pub fn is_empty(&self) -> bool {
		self.lines.is_empty() && self.dots.is_empty() && self.tints.is_empty() && self.front_lines.is_empty() && self.front_dots.is_empty() && self.front_tints.is_empty()
	}
	pub fn line(&mut self, a: Vec3, b: Vec3, color: u32, width: f32) {
		let s = Segment { a: a.to_array(), color, b: b.to_array(), width };
		if self.front { self.front_lines.push(s) } else { self.lines.push(s) }
	}
	pub fn path(&mut self, p: &[Vec3], closed: bool, color: u32, width: f32) {
		for w in p.windows(2) {
			self.line(w[0], w[1], color, width);
		}
		if closed && p.len() > 2 {
			self.line(p[p.len() - 1], p[0], color, width);
		}
	}
	pub fn dot(&mut self, p: Vec3, color: u32, size: f32, shape: u32) {
		let d = Dot { p: p.to_array(), color, size, shape, pad: [0; 2] };
		if self.front { self.front_dots.push(d) } else { self.dots.push(d) }
	}
	pub fn tri(&mut self, p: [Vec3; 3], color: u32) {
		let t = p.map(|p| Tint { p: p.to_array(), color });
		if self.front { self.front_tints.extend(t) } else { self.tints.extend(t) }
	}
	/// Circle round `c` in the plane of `x` and `y`, which carry the radius.
	pub fn circle(&mut self, c: Vec3, x: Vec3, y: Vec3, n: usize, color: u32, width: f32) {
		let p: Vec<Vec3> = (0..n).map(|i| (i as f32 / n as f32 * std::f32::consts::TAU).sin_cos()).map(|(s, k)| c + x * k + y * s).collect();
		self.path(&p, true, color, width);
	}
	/// Edges of the box from -1 to 1 seen through `m`.
	pub fn cube(&mut self, m: Mat4, color: u32, width: f32) {
		let p = |i: usize| m.transform_point3(Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32) * 2.0 - 1.0);
		for i in 0..8 {
			for b in [1, 2, 4] {
				if i & b == 0 {
					self.line(p(i), p(i | b), color, width);
				}
			}
		}
	}
	/// Everything of another overlay as well.
	pub fn extend(&mut self, o: &Overlay) {
		self.lines.extend_from_slice(&o.lines);
		self.dots.extend_from_slice(&o.dots);
		self.tints.extend_from_slice(&o.tints);
		self.front_lines.extend_from_slice(&o.front_lines);
		self.front_dots.extend_from_slice(&o.front_dots);
		self.front_tints.extend_from_slice(&o.front_tints);
	}
}
