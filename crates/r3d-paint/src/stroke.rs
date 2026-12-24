//! What every brush has in common: the way it takes, how dabs are spread over that way, how it fades towards its rim,
//! the picture on its tip and its mirrored copies. The same points give the same dabs, whether they come one by one from
//! a mouse or all at once from a command.
use anyhow::{Result, bail};
use glam::{Mat3, Mat4, Vec2, Vec3, Vec4};
use r3d_core::{Document, Image, Pixels};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// A colour in a command: `#rrggbb`, a name as on the web, or three or four linear numbers.
#[derive(Serialize, Clone, Copy, Debug, PartialEq)]
pub struct Rgba(pub [f32; 4]);
impl<'de> Deserialize<'de> for Rgba {
	fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
		let c = r3d_2d::commands::Color::deserialize(d)?;
		Ok(Rgba(c.need().map_err(serde::de::Error::custom)?.to_array()))
	}
}
impl JsonSchema for Rgba {
	fn inline_schema() -> bool {
		true
	}
	fn schema_name() -> std::borrow::Cow<'static, str> {
		"Color".into()
	}
	fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
		schemars::json_schema!({ "type": ["array", "string"], "items": { "type": "number" }, "minItems": 3, "maxItems": 4 })
	}
}
impl From<Rgba> for Vec4 {
	fn from(c: Rgba) -> Vec4 {
		c.0.into()
	}
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Falloff {
	#[default]
	Smooth,
	Smoother,
	Sphere,
	Root,
	Sharp,
	Sharper,
	Linear,
	InverseSquare,
	Constant,
	/// the points in `curve`
	Custom,
}
pub const FALLOFFS: [(&str, &str); 10] = [
	("smooth", "Smooth"),
	("smoother", "Smoother"),
	("sphere", "Sphere"),
	("root", "Root"),
	("sharp", "Sharp"),
	("sharper", "Sharper"),
	("linear", "Linear"),
	("inverse_square", "Inverse Square"),
	("constant", "Constant"),
	("custom", "Custom"),
];
impl Falloff {
	/// Strength at a distance of 0 (middle) to 1 (rim).
	pub fn at(self, t: f32) -> f32 {
		if t >= 1.0 {
			return 0.0;
		}
		let x = 1.0 - t.max(0.0);
		match self {
			Falloff::Smooth | Falloff::Custom => x * x * (3.0 - 2.0 * x),
			Falloff::Smoother => x * x * x * (x * (6.0 * x - 15.0) + 10.0),
			Falloff::Sphere => (x * (2.0 - x)).max(0.0).sqrt(),
			Falloff::Root => x.sqrt(),
			Falloff::Sharp => x * x,
			Falloff::Sharper => x * x * x * x,
			Falloff::Linear => x,
			Falloff::InverseSquare => x * (2.0 - x),
			Falloff::Constant => 1.0,
		}
	}
}

/// A falloff as a table: the same speed for all of them.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile([f32; 130]);
impl Profile {
	/// `curve`: points from the middle (0) to the rim (1) with the strength there, for [`Falloff::Custom`].
	pub fn new(f: Falloff, curve: &[[f32; 2]]) -> Profile {
		if f != Falloff::Custom || curve.len() < 2 {
			return Profile(std::array::from_fn(|i| if i < 128 { f.at(i as f32 / 128.0) } else { if f == Falloff::Constant { 1.0 } else { 0.0 } }));
		}
		let mut p: Vec<Vec2> = curve.iter().map(|p| Vec2::new(p[0].clamp(0.0, 1.0), p[1].clamp(0.0, 1.0))).collect();
		p.sort_by(|a, b| a.x.total_cmp(&b.x));
		p.dedup_by(|a, b| a.x - b.x < 1e-5);
		// slopes that never overshoot (Fritsch & Carlson 1980)
		let n = p.len();
		let s: Vec<f32> = p.windows(2).map(|w| (w[1].y - w[0].y) / (w[1].x - w[0].x)).collect();
		let m: Vec<f32> = (0..n)
			.map(|i| match i {
				_ if s.is_empty() => 0.0,
				0 => s[0],
				i if i == n - 1 => s[n - 2],
				i if s[i - 1] * s[i] <= 0.0 => 0.0,
				i => 2.0 * s[i - 1] * s[i] / (s[i - 1] + s[i]),
			})
			.collect();
		Profile(std::array::from_fn(|i| {
			let x = (i as f32 / 128.0).min(1.0);
			let k = p.partition_point(|q| q.x <= x);
			if k == 0 || k == n {
				return p[k.min(n - 1)].y;
			}
			let (a, b, h) = (p[k - 1], p[k], p[k].x - p[k - 1].x);
			let t = (x - a.x) / h;
			let (t2, t3) = (t * t, t * t * t);
			(a.y * (2.0 * t3 - 3.0 * t2 + 1.0) + m[k - 1] * h * (t3 - 2.0 * t2 + t) + b.y * (3.0 * t2 - 2.0 * t3) + m[k] * h * (t3 - t2)).clamp(0.0, 1.0)
		}))
	}
	/// Strength at a distance from 0 to 1; nothing beyond.
	#[inline]
	pub fn at(&self, t: f32) -> f32 {
		if t >= 1.0 {
			return 0.0;
		}
		let x = t.max(0.0) * 128.0;
		let i = x as usize;
		self.0[i] + (self.0[i + 1] - self.0[i]) * (x - i as f32)
	}
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Method {
	/// Dabs at even distances
	#[default]
	Space,
	/// One dab per point
	Dots,
	/// Dabs at even distances, and one for every point where the brush stands still
	Airbrush,
	/// One dab at the first point that grows to the last one
	Anchored,
	/// A straight line from the first point to the last one
	Line,
}
pub const METHODS: [(&str, &str); 5] = [("space", "Space"), ("dots", "Dots"), ("airbrush", "Airbrush"), ("anchored", "Anchored"), ("line", "Line")];

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Mapping {
	/// Turns and moves with the brush
	#[default]
	Tip,
	/// The same, turned at random for every dab
	Random,
	/// Lies on the object; the brush uncovers it
	Surface,
	/// Lies on the screen, see `matrix`
	Stencil,
}
pub const MAPPINGS: [(&str, &str); 4] = [("tip", "Brush Tip"), ("random", "Random"), ("surface", "Surface"), ("stencil", "Stencil")];
/// Patterns that need no picture.
pub const PATTERNS: [(&str, &str); 7] = [("@clouds", "Clouds"), ("@grain", "Grain"), ("@cells", "Cells"), ("@scales", "Scales"), ("@cracks", "Cracks"), ("@fibers", "Fibers"), ("@dots", "Dots")];

params! {
	/// A picture or pattern that makes the brush stronger and weaker.
	#[derive(serde::Serialize, PartialEq)]
	pub struct Texture {
		/// Name of an image, or one of @clouds, @grain, @cells, @scales, @cracks, @fibers, @dots; empty = none
		name: String,
		mapping: Mapping,
		/// Size of the picture: 1 = as large as the brush; for `surface` in units of the object
		scale: f32 = 1.0,
		/// Turned by this many degrees
		angle: f32,
		/// 1 = as it is, larger = harder
		contrast: f32 = 1.0,
		/// Bright where it was dark
		invert: bool,
		/// For `stencil`: from the space of the object to the picture (0 to 1), 16 numbers by column
		matrix: Vec<f32>,
	}
	/// Where a stroke goes, and the brush that takes it.
	#[derive(serde::Serialize, PartialEq)]
	pub struct Way {
		/// Places the brush goes through, in the space of the object
		points: Vec<[f32; 3]>,
		/// Pressure of the pen at every point, 0 to 1; empty = full pressure
		pressure: Vec<f32>,
		/// Where one looks from, in the space of the object: points are carried to the surface along the line of sight. Without `eye` and `sight` they go to the nearest place on the surface
		eye: Option<[f32; 3]>,
		/// The direction of sight, for a view without perspective
		sight: Option<[f32; 3]>,
		/// Radius in units of the object; 0 = a tenth of the size of the object
		radius: f32,
		/// 0 to 1; without it every brush takes what suits it
		strength: Option<f32>,
		/// How the brush fades towards its rim; without it every brush takes what suits it
		falloff: Option<Falloff>,
		/// Points of the custom falloff: distance from the middle (0 to 1) and strength (0 to 1)
		curve: Vec<[f32; 2]>,
		/// Distance between dabs as a share of the width of the brush, usually 0.1
		spacing: Option<f32>,
		method: Method,
		/// Length of the string on which the brush is drawn behind the points: evens out a shaky hand
		stabilize: f32,
		/// Dabs land this far from the way, as a share of the radius
		jitter: f32,
		/// Pressure changes the radius
		pressure_radius: bool,
		/// Pressure changes the strength
		pressure_strength: bool = true,
		/// Leave alone what looks away
		front: bool,
		/// Do the same mirrored along X, Y, Z
		mirror: [bool; 3],
		/// Do the same this many times round X, Y, Z
		radial: [u32; 3] = [1; 3],
		texture: Texture,
		/// Changes everything that is random
		seed: u32,
	}
}

/// Points come in, places for dabs come out.
pub struct Path {
	method: Method,
	step: f32,
	string: f32,
	/// end of the string
	at: Option<Vec3>,
	/// where the last dab was, and the way since then
	last: Option<(Vec3, f32)>,
	/// first point of a line or an anchored dab
	pub first: Option<Vec3>,
	left: f32,
	n: u32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
	pub p: Vec3,
	pub pressure: f32,
	/// moved since the last dab
	pub step: Vec3,
	pub n: u32,
}
impl Path {
	pub fn new(w: &Way, radius: f32) -> Path {
		Path { method: w.method, step: (w.spacing.unwrap_or(0.1).clamp(0.005, 10.0) * 2.0 * radius).max(1e-9), string: w.stabilize.max(0.0), at: None, last: None, first: None, left: 0.0, n: 0 }
	}
	fn put(&mut self, p: Vec3, pressure: f32, from: Vec3) -> Place {
		self.n += 1;
		Place { p, pressure, step: p - from, n: self.n - 1 }
	}
	/// Places up to the next point.
	pub fn feed(&mut self, p: Vec3, pressure: f32) -> Vec<Place> {
		let mut out = Vec::new();
		let first = *self.first.get_or_insert(p);
		if matches!(self.method, Method::Anchored | Method::Line) {
			self.at = Some(p);
			self.last = Some((self.last.map_or(first, |l| l.0), pressure));
			return out;
		}
		// the string: only what is pulled moves
		let p = match self.at {
			Some(a) if self.string > 0.0 => {
				let d = p.distance(a);
				if d <= self.string { a } else { a + (p - a) * ((d - self.string) / d) }
			}
			_ => p,
		};
		self.at = Some(p);
		let Some((a, pa)) = self.last else {
			out.push(self.put(p, pressure, p));
			self.last = Some((p, pressure));
			return out;
		};
		if self.method == Method::Dots {
			out.push(self.put(p, pressure, a));
			self.last = Some((p, pressure));
			return out;
		}
		let d = p.distance(a);
		// a hair short of a step is a step
		let near = d / self.step + 1e-3;
		if near < 1.0 {
			if self.method == Method::Airbrush && d < self.step * 0.05 {
				out.push(self.put(p, pressure, p));
			}
			return out;
		}
		let n = near as usize;
		let mut from = a;
		for i in 1..=n.min(100_000) {
			let t = i as f32 * self.step / d;
			let q = a.lerp(p, t);
			out.push(self.put(q, pa + (pressure - pa) * t, from));
			from = q;
		}
		self.last = Some((from, out.last().map_or(pressure, |x| x.pressure)));
		self.left = 0.0;
		out
	}
	/// Places that are only known at the end.
	pub fn finish(&mut self) -> Vec<Place> {
		let (Method::Line, Some(a), Some(b)) = (self.method, self.first, self.at) else { return Vec::new() };
		let pressure = self.last.map_or(1.0, |l| l.1);
		let d = a.distance(b);
		let n = (d / self.step + 1e-3) as usize;
		let mut from = a;
		(0..=n.min(100_000))
			.map(|i| {
				let q = if d > 0.0 { a.lerp(b, i as f32 * self.step / d) } else { a };
				let r = self.put(q, pressure, from);
				from = q;
				r
			})
			.collect()
	}
	/// Where the brush is now.
	pub fn end(&self) -> Option<Vec3> {
		self.at
	}
}

/// All copies of a stroke: turned and mirrored round the origin of the object, itself first.
pub fn copies(mirror: [bool; 3], radial: [u32; 3]) -> Vec<Mat3> {
	let mut l: Vec<Mat3> = Vec::new();
	let mut add = |m: Mat3| {
		if !l.iter().any(|x| x.abs_diff_eq(m, 1e-4)) {
			l.push(m);
		}
	};
	for k in 0..8u32 {
		let s: [f32; 3] = std::array::from_fn(|i| if k >> i & 1 == 1 { -1.0 } else { 1.0 });
		if (0..3).any(|i| s[i] < 0.0 && !mirror[i]) {
			continue;
		}
		let m = Mat3::from_diagonal(s.into());
		add(m);
		for (axis, n) in radial.iter().enumerate() {
			for j in 1..(*n).clamp(1, 256) {
				let a = j as f32 / *n as f32 * std::f32::consts::TAU;
				add(match axis { 0 => Mat3::from_rotation_x(a), 1 => Mat3::from_rotation_y(a), _ => Mat3::from_rotation_z(a) } * m);
			}
		}
	}
	l
}

/// Number from 0 to 1 that depends on two others and nothing else.
pub fn random(a: u32, b: u32) -> f32 {
	let mut x = (a as u64) << 32 | b as u64;
	x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
	x = (x ^ x >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
	x = (x ^ x >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
	((x ^ x >> 31) >> 40) as f32 / (1u64 << 24) as f32
}

/// A texture ready to be asked.
#[derive(Clone)]
pub struct Tip {
	kind: Kind,
	pub mapping: Mapping,
	scale: f32,
	turn: Vec2,
	contrast: f32,
	invert: bool,
	matrix: Mat4,
}
#[derive(Clone)]
enum Kind {
	None,
	Pattern(u8),
	/// width, height, brightness; the first row is the top
	Picture(usize, usize, Arc<Vec<f32>>),
	/// the same with colours as they are kept, sRGB
	Colors(usize, usize, Arc<Vec<Vec4>>),
}
/// Between four pixels of a picture that repeats; -1 to 1 is one of them, up is up.
fn bilinear(q: Vec2, w: usize, h: usize, g: impl Fn(usize) -> Vec4) -> Vec4 {
	let f = Vec2::new((q.x * 0.5 + 0.5) * w as f32 - 0.5, (0.5 - q.y * 0.5) * h as f32 - 0.5);
	let (b, d) = (f.floor(), f - f.floor());
	let at = |x: i64, y: i64| g(x.rem_euclid(w as i64) as usize + w * y.rem_euclid(h as i64) as usize);
	let (x, y) = (b.x as i64, b.y as i64);
	at(x, y).lerp(at(x + 1, y), d.x).lerp(at(x, y + 1).lerp(at(x + 1, y + 1), d.x), d.y)
}
/// Linear to sRGB and back; alpha stays.
pub fn encode(c: Vec4) -> Vec4 {
	let f = |x: f32| if x <= 0.003_130_8 { x * 12.92 } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 };
	Vec4::new(f(c.x), f(c.y), f(c.z), c.w)
}
pub fn decode(c: Vec4) -> Vec4 {
	let f = |x: f32| if x <= 0.040_45 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) };
	Vec4::new(f(c.x), f(c.y), f(c.z), c.w)
}
/// Brightness of a picture, as the eye sees it.
pub fn grey(i: &Image) -> Vec<f32> {
	let l = |r: f32, g: f32, b: f32, a: f32| (r * 0.2126 + g * 0.7152 + b * 0.0722) * a;
	match &i.pixels {
		Pixels::U8(b) => b.as_chunks::<4>().0.iter().map(|c| l(c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32 / 255.0) / 255.0).collect(),
		Pixels::F32(b) => b.as_chunks::<4>().0.iter().map(|c| l(c[0], c[1], c[2], c[3]).clamp(0.0, 1.0)).collect(),
		Pixels::None => Vec::new(),
	}
}
impl Tip {
	/// A picture whose colours the brush paints.
	pub fn colored(t: &Texture, doc: &Document) -> Result<Tip> {
		let mut tip = Tip::new(t, doc)?;
		if let Kind::Picture(w, h, _) = tip.kind {
			let i = doc.find::<Image>(&t.name).and_then(|i| doc.images.get(i)).unwrap();
			let l: Vec<Vec4> = match &i.pixels {
				Pixels::U8(b) if i.color_space == r3d_core::ColorSpace::Srgb => b.as_chunks::<4>().0.iter().map(|c| Vec4::new(c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32) / 255.0).collect(),
				Pixels::U8(b) => b.as_chunks::<4>().0.iter().map(|c| encode(Vec4::new(c[0] as f32, c[1] as f32, c[2] as f32, c[3] as f32) / 255.0)).collect(),
				Pixels::F32(b) => b.as_chunks::<4>().0.iter().map(|c| encode(Vec4::new(c[0], c[1], c[2], c[3]))).collect(),
				Pixels::None => Vec::new(),
			};
			tip.kind = Kind::Colors(w, h, Arc::new(l));
		}
		Ok(tip)
	}
	/// Colour at a place, see `at`. Patterns are grey.
	pub fn color(&self, local: Vec2, p: Vec3, roll: Vec2) -> Vec4 {
		match &self.kind {
			Kind::Colors(w, h, l) => {
				let Some(q) = self.where_(local, p, roll) else { return Vec4::ZERO };
				bilinear(q, *w, *h, |i| l[i])
			}
			_ => { let v = self.at(local, p, roll); Vec4::new(v, v, v, 1.0) }
		}
	}
	pub fn new(t: &Texture, doc: &Document) -> Result<Tip> {
		let kind = match t.name.as_str() {
			"" => Kind::None,
			n if n.starts_with('@') => match PATTERNS.iter().position(|p| p.0 == n) {
				Some(i) => Kind::Pattern(i as u8),
				None => bail!("there is no pattern {n}; take one of {}", PATTERNS.map(|p| p.0).join(", ")),
			},
			n => {
				let Some(i) = doc.find::<Image>(n).and_then(|i| doc.images.get(i)) else { bail!("no image '{n}'; load it first, or take a pattern such as @clouds") };
				let g = grey(i);
				if g.len() != (i.width * i.height) as usize || g.is_empty() {
					bail!("the image '{n}' has no pixels");
				}
				Kind::Picture(i.width as usize, i.height as usize, Arc::new(g))
			}
		};
		let matrix = match t.matrix.len() {
			16 => Mat4::from_cols_slice(&t.matrix),
			0 if t.mapping != Mapping::Stencil => Mat4::IDENTITY,
			_ => bail!("a stencil needs `matrix`: 16 numbers that lead from the object to the picture"),
		};
		let (s, c) = t.angle.to_radians().sin_cos();
		Ok(Tip { kind, mapping: t.mapping, scale: t.scale.max(1e-5), turn: Vec2::new(c, s), contrast: t.contrast.max(0.0), invert: t.invert, matrix })
	}
	pub fn none() -> Tip {
		Tip { kind: Kind::None, mapping: Mapping::Tip, scale: 1.0, turn: Vec2::X, contrast: 1.0, invert: false, matrix: Mat4::IDENTITY }
	}
	pub fn is_none(&self) -> bool {
		matches!(self.kind, Kind::None)
	}
	/// Strength at a place: `local` lies on the brush (-1 to 1), `p` on the object. `roll` is the turn of this dab.
	pub fn at(&self, local: Vec2, p: Vec3, roll: Vec2) -> f32 {
		if self.is_none() {
			return 1.0;
		}
		let Some(q) = self.where_(local, p, roll) else { return 0.0 };
		let v = self.look(q, (self.mapping == Mapping::Surface).then(|| p / self.scale));
		let v = if self.invert { 1.0 - v } else { v };
		((v - 0.5) * self.contrast + 0.5).clamp(0.0, 1.0)
	}
	/// Where on the picture a place is, from -1 to 1; None beside a stencil.
	fn where_(&self, local: Vec2, p: Vec3, roll: Vec2) -> Option<Vec2> {
		let turned = |q: Vec2, t: Vec2| Vec2::new(q.x * t.x + q.y * t.y, q.y * t.x - q.x * t.y);
		Some(match self.mapping {
			Mapping::Tip => turned(local, self.turn) / self.scale,
			Mapping::Random => turned(turned(local, self.turn), roll) / self.scale,
			Mapping::Surface => turned(p.truncate(), self.turn) / self.scale,
			Mapping::Stencil => {
				let q = self.matrix * p.extend(1.0);
				let u = q.truncate() / q.w;
				if q.w.abs() < 1e-12 || u.x < 0.0 || u.y < 0.0 || u.x > 1.0 || u.y > 1.0 {
					return None;
				}
				u.truncate() * 2.0 - 1.0
			}
		})
	}
	/// Pictures repeat; -1 to 1 is one of them.
	fn look(&self, q: Vec2, solid: Option<Vec3>) -> f32 {
		use r3d_geom::noise::{cells, clouds, perlin};
		match &self.kind {
			Kind::None => 1.0,
			Kind::Pattern(k) => {
				let p = solid.unwrap_or(q.extend(0.37));
				match k {
					0 => (clouds(p * 2.5, 4) * 0.9 + 0.5).clamp(0.0, 1.0),
					1 => (perlin(p * 21.0) * 0.9 + 0.5).clamp(0.0, 1.0),
					2 => (1.0 - cells(p * 4.0)).clamp(0.0, 1.0),
					3 => (1.0 - cells(p * 5.0) * 1.25).clamp(0.0, 1.0).sqrt(),
					4 => 1.0 - (1.0 - (clouds(p * 2.0 + Vec3::splat(7.0), 3).abs() * 9.0).min(1.0)).powi(2),
					5 => (perlin(p * Vec3::new(18.0, 1.6, 18.0)) * 0.9 + 0.5).clamp(0.0, 1.0),
					_ => {
						let f = (q * 3.0 - (q * 3.0).round()).length();
						((0.42 - f) * 8.0).clamp(0.0, 1.0)
					}
				}
			}
			Kind::Picture(w, h, g) => bilinear(q, *w, *h, |i| Vec4::splat(g[i])).x,
			Kind::Colors(w, h, l) => bilinear(q, *w, *h, |i| l[i]).truncate().dot(Vec3::new(0.2126, 0.7152, 0.0722)),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn dabs_do_not_depend_on_how_points_arrive() {
		let w = Way { spacing: Some(0.1), stabilize: 0.0, ..Default::default() };
		let line = |n: usize| {
			let mut p = Path::new(&w, 0.5);
			(0..=n).flat_map(|i| p.feed(Vec3::X * i as f32 / n as f32, 1.0)).collect::<Vec<_>>()
		};
		for n in [1, 7, 100] {
			let l = line(n);
			assert_eq!(l.len(), 11, "{n}");
			assert!(l.iter().enumerate().all(|(i, d)| (d.p.x - i as f32 * 0.1).abs() < 1e-5));
			assert!(l[1..].iter().all(|d| (d.step.x - 0.1).abs() < 1e-5));
		}
		// a brush on a string stays behind
		let mut p = Path::new(&Way { stabilize: 0.3, ..w.clone() }, 0.5);
		p.feed(Vec3::ZERO, 1.0);
		assert!(p.feed(Vec3::X * 0.2, 1.0).is_empty());
		p.feed(Vec3::X, 1.0);
		assert!((p.end().unwrap().x - 0.7).abs() < 1e-6);
		let mut p = Path::new(&Way { method: Method::Line, ..w }, 0.5);
		for q in [Vec3::ZERO, Vec3::Y, Vec3::X] {
			assert!(p.feed(q, 1.0).is_empty());
		}
		assert_eq!(p.finish().last().unwrap().p, Vec3::X);
	}
	#[test]
	fn colours_are_words_or_numbers() {
		let c = |v: serde_json::Value| serde_json::from_value::<Rgba>(v).map(|c| c.0);
		assert_eq!(c("#ff0000".into()).unwrap(), [1.0, 0.0, 0.0, 1.0]);
		assert_eq!(c("white".into()).unwrap(), [1.0; 4]);
		assert_eq!(c(vec![0.5, 0.25, 0.0].into()).unwrap(), [0.5, 0.25, 0.0, 1.0]);
		assert!(c(vec![0.5, 0.25].into()).is_err() && c("none".into()).is_err());
	}
	#[test]
	fn falloffs_go_from_one_to_nothing() {
		for f in FALLOFFS {
			let k: Falloff = serde_json::from_value(f.0.into()).unwrap();
			let p = Profile::new(k, &[[0.0, 1.0], [0.4, 0.9], [1.0, 0.0]]);
			assert!((p.at(0.0) - 1.0).abs() < 1e-4 && p.at(1.0) == 0.0, "{}", f.0);
			assert!((0..100).all(|i| p.at(i as f32 / 100.0) >= p.at((i + 1) as f32 / 100.0) - 1e-6), "{}", f.0);
			if k != Falloff::Custom {
				assert!((0..100).all(|i| (p.at(i as f32 / 101.0) - k.at(i as f32 / 101.0)).abs() < 0.03), "{}", f.0);
			}
		}
	}
	#[test]
	fn copies_are_told_apart() {
		assert_eq!(copies([false; 3], [1; 3]).len(), 1);
		assert_eq!(copies([true, false, true], [1; 3]).len(), 4);
		assert_eq!(copies([false; 3], [1, 1, 6]).len(), 6);
		// a mirror and a half turn give the same picture twice
		assert_eq!(copies([true, true, false], [1, 1, 2]).len(), 4);
		assert_eq!(copies([true, false, false], [1; 3])[1] * Vec3::ONE, Vec3::new(-1.0, 1.0, 1.0));
	}
	#[test]
	fn patterns_and_pictures_on_the_tip() {
		let mut d = Document::new();
		d.add(Image { name: "Half".into(), width: 2, height: 1, pixels: Pixels::U8(vec![0, 0, 0, 255, 255, 255, 255, 255].into()), ..Default::default() });
		let t = Tip::new(&Texture { name: "Half".into(), ..Default::default() }, &d).unwrap();
		assert!(t.at(Vec2::new(-0.5, 0.0), Vec3::ZERO, Vec2::X) < 0.01 && t.at(Vec2::new(0.5, 0.0), Vec3::ZERO, Vec2::X) > 0.99);
		let t = Tip::new(&Texture { name: "Half".into(), angle: 180.0, ..Default::default() }, &d).unwrap();
		assert!(t.at(Vec2::new(0.5, 0.0), Vec3::ZERO, Vec2::X) < 0.01);
		for p in PATTERNS {
			let t = Tip::new(&Texture { name: p.0.into(), ..Default::default() }, &d).unwrap();
			let v: Vec<f32> = (0..400).map(|i| t.at(Vec2::new((i % 20) as f32 / 10.0 - 0.97, (i / 20) as f32 / 10.0 - 0.97), Vec3::ZERO, Vec2::X)).collect();
			let (a, b) = v.iter().fold((1.0f32, 0.0f32), |s, x| (s.0.min(*x), s.1.max(*x)));
			assert!(b - a > 0.4, "{} shows something: {a} to {b}", p.0);
		}
		assert!(Tip::new(&Texture { name: "@none".into(), ..Default::default() }, &d).is_err());
	}
}
