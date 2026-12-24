//! What colours a shape: plain colour, gradients, pictures.
use r3d_core::glam::{Mat3, Vec2, Vec3, Vec3Swizzles, Vec4, Vec4Swizzles};
use r3d_core::{Buf, ColorMix, Document, GradientStop, Id, Image, Paint, PaintKind, Pixels, Spread};
use parking_lot::Mutex;
use rustc_hash::FxHashMap;
use std::sync::{Arc, LazyLock};

pub fn srgb(c: f32) -> f32 {
	if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}
pub fn linear(c: f32) -> f32 {
	if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}
pub fn map3(c: Vec3, f: impl Fn(f32) -> f32) -> Vec3 {
	Vec3::new(f(c.x), f(c.y), f(c.z))
}
/// B. Ottosson, "A perceptual color space for image processing", 2020.
pub fn to_oklab(c: Vec3) -> Vec3 {
	let l = c.dot(Vec3::new(0.412_221_46, 0.536_332_55, 0.051_445_995)).cbrt();
	let m = c.dot(Vec3::new(0.211_903_5, 0.680_699_5, 0.107_396_96)).cbrt();
	let s = c.dot(Vec3::new(0.088_302_46, 0.281_718_85, 0.629_978_7)).cbrt();
	Vec3::new(0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s, 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s, 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s)
}
pub fn from_oklab(c: Vec3) -> Vec3 {
	let l = (c.x + 0.396_337_78 * c.y + 0.215_803_76 * c.z).powi(3);
	let m = (c.x - 0.105_561_346 * c.y - 0.063_854_17 * c.z).powi(3);
	let s = (c.x - 0.089_484_18 * c.y - 1.291_485_5 * c.z).powi(3);
	Vec3::new(4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s, -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s, -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s)
}

/// How colours are changed on their way to the picture: tint, opacity, and the space they are mixed in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tone {
	pub alpha: f32,
	pub tint: Vec3,
	pub factor: f32,
	/// everything is mixed as sRGB numbers and turned into light at the end
	pub encoded: bool,
}
impl Default for Tone {
	fn default() -> Self {
		Tone { alpha: 1.0, tint: Vec3::ZERO, factor: 0.0, encoded: false }
	}
}
impl Tone {
	/// Straight linear colour to the premultiplied one that is painted.
	#[inline]
	pub fn apply(&self, c: Vec4) -> Vec4 {
		let mut v = c.xyz();
		if self.factor > 0.0 {
			v = v.lerp(self.tint, self.factor);
		}
		if self.encoded {
			v = map3(v.max(Vec3::ZERO), srgb);
		}
		let a = (c.w * self.alpha).clamp(0.0, 1.0);
		(v * a).extend(a)
	}
}

const STEPS: usize = 1024;
#[derive(Clone, Debug)]
pub enum Ink {
	/// premultiplied
	Solid(Vec4),
	Ramp(Arc<Ramp>),
	Picture(Arc<Texture>),
}
#[derive(Debug)]
pub struct Ramp {
	kind: PaintKind,
	/// pixel to gradient space
	m: Mat3,
	focus: Vec2,
	spread: Spread,
	lut: Vec<Vec4>,
}
#[derive(Debug)]
pub struct Texture {
	m: Mat3,
	mip: Arc<Mip>,
	level: usize,
	spread: Spread,
	tone: Tone,
}
/// A picture and its halves, straight linear colour.
#[derive(Debug)]
pub struct Mip {
	levels: Vec<(usize, usize, Vec<Vec4>)>,
}

impl Mip {
	pub fn size(&self) -> (usize, usize) {
		(self.levels[0].0, self.levels[0].1)
	}
}
impl Ink {
	/// `m` takes pixels to the plane of the shape, `b` is the shape's box there.
	pub fn new(doc: &Document, p: &Paint, color: Vec4, tone: &Tone, m: &Mat3, b: (Vec2, Vec2)) -> Ink {
		if p.kind == PaintKind::Solid || (p.kind != PaintKind::Image && p.stops.is_empty()) {
			return Ink::Solid(tone.apply(color));
		}
		let place = |v: Vec2| if p.relative { b.0 + v * (b.1 - b.0) } else { v };
		let (o, x) = (place(p.start), place(p.end) - place(p.start));
		let y = if p.side == Vec2::ZERO {
			let k = match p.kind {
				// a picture keeps its proportions
				PaintKind::Image => picture(doc, p.image).map_or(1.0, |i| i.levels[0].1 as f32 / i.levels[0].0.max(1) as f32),
				_ => 1.0,
			};
			x.perp() * k
		} else if p.relative {
			p.side * (b.1 - b.0)
		} else {
			p.side
		};
		let frame = Mat3::from_cols(x.extend(0.0), y.extend(0.0), o.extend(1.0));
		if frame.determinant().abs() < 1e-20 || !frame.is_finite() {
			// SVG: a gradient without length shows its last colour
			let c = p.stops.last().map_or(color, |s| s.color);
			return Ink::Solid(tone.apply(c));
		}
		let m = frame.inverse() * *m;
		if p.kind == PaintKind::Image {
			let Some(mip) = picture(doc, p.image) else { return Ink::Solid(tone.apply(color)) };
			// texels per pixel in the middle of the shape
			let mid = frame_px(&m);
			let (w, h) = (mip.levels[0].0 as f32, mip.levels[0].1 as f32);
			let at = |q: Vec2| { let v = m * q.extend(1.0); v.xy() / v.z * Vec2::new(w, h) };
			let k = (at(mid + Vec2::X) - at(mid)).length().max((at(mid + Vec2::Y) - at(mid)).length());
			let level = if k.is_finite() { (k.max(1.0).log2() + 0.25).floor() as usize } else { 0 }.min(mip.levels.len() - 1);
			return Ink::Picture(Arc::new(Texture { m, mip, level, spread: p.spread, tone: *tone }));
		}
		let f = p.focus;
		let focus = if f.length() > 0.999 { f.normalize() * 0.999 } else { f };
		Ink::Ramp(Arc::new(Ramp { kind: p.kind, m, focus, spread: p.spread, lut: ramp(&p.stops, p.mix, tone) }))
	}
	/// Colours of the pixels from (x, y) to the right.
	pub fn fill(&self, x: i32, y: i32, out: &mut [Vec4]) {
		match self {
			Ink::Solid(c) => out.fill(*c),
			Ink::Ramp(r) => {
				let mut q = r.m * Vec3::new(x as f32 + 0.5, y as f32 + 0.5, 1.0);
				let d = r.m.x_axis;
				for o in out {
					let v = q.xy() / q.z;
					let t = match r.kind {
						PaintKind::Linear => v.x,
						PaintKind::Radial if r.focus == Vec2::ZERO => v.length(),
						PaintKind::Radial => {
							// circle through the point that grows out of the focus
							let e = v - r.focus;
							let (k, g) = (1.0 - r.focus.length_squared(), e.dot(r.focus));
							(g + (g * g + k * e.length_squared()).max(0.0).sqrt()) / k
						}
						_ => {
							let a = v.y.atan2(v.x) / std::f32::consts::TAU;
							if a < 0.0 { a + 1.0 } else { a }
						}
					};
					*o = look(&r.lut, wrap(t, r.spread));
					q += d;
				}
			}
			Ink::Picture(t) => {
				let (w, h, px) = &t.mip.levels[t.level];
				let mut q = t.m * Vec3::new(x as f32 + 0.5, y as f32 + 0.5, 1.0);
				let d = t.m.x_axis;
				for o in out {
					let v = q.xy() / q.z;
					*o = t.tone.apply(texel(px, *w, *h, v, t.spread));
					q += d;
				}
			}
		}
	}
	pub fn opaque(&self) -> bool {
		matches!(self, Ink::Solid(c) if c.w >= 1.0)
	}
}
/// A pixel whose place in the frame is finite: the origin of the frame, if there is nothing better.
fn frame_px(m: &Mat3) -> Vec2 {
	let i = m.inverse() * Vec3::new(0.5, 0.5, 1.0);
	if i.z.abs() > 1e-12 && i.is_finite() { i.xy() / i.z } else { Vec2::ZERO }
}
fn wrap(t: f32, s: Spread) -> f32 {
	match s {
		Spread::Pad => t.clamp(0.0, 1.0),
		Spread::Repeat => t - t.floor(),
		Spread::Reflect => {
			let u = (t * 0.5 - (t * 0.5).floor()) * 2.0;
			if u > 1.0 { 2.0 - u } else { u }
		}
	}
}
fn look(lut: &[Vec4], t: f32) -> Vec4 {
	let x = if t.is_finite() { t } else { 0.0 } * (STEPS - 1) as f32;
	let i = (x as usize).min(STEPS - 2);
	lut[i].lerp(lut[i + 1], x - i as f32)
}
/// Colours along a gradient, premultiplied. Transparent colours are mixed premultiplied, so that fades stay clean.
pub fn ramp(stops: &[GradientStop], mix: ColorMix, tone: &Tone) -> Vec<Vec4> {
	let mut s: Vec<&GradientStop> = stops.iter().collect();
	s.sort_by(|a, b| a.position.total_cmp(&b.position));
	let to = |c: Vec4| {
		let v = match mix {
			ColorMix::Linear => c.xyz(),
			ColorMix::Srgb => map3(c.xyz().max(Vec3::ZERO), srgb),
			ColorMix::Oklab => to_oklab(c.xyz()),
		};
		(v * c.w).extend(c.w)
	};
	let from = |c: Vec4| {
		let v = if c.w > 0.0 { c.xyz() / c.w } else { Vec3::ZERO };
		let v = match mix {
			ColorMix::Linear => v,
			ColorMix::Srgb => map3(v, linear),
			ColorMix::Oklab => from_oklab(v),
		};
		tone.apply(v.max(Vec3::ZERO).extend(c.w))
	};
	let c: Vec<(f32, Vec4)> = s.iter().map(|s| (s.position, to(s.color))).collect();
	(0..STEPS)
		.map(|i| {
			let t = i as f32 / (STEPS - 1) as f32;
			let k = c.partition_point(|s| s.0 <= t);
			from(if k == 0 {
				c[0].1
			} else if k == c.len() {
				c[k - 1].1
			} else {
				let (a, b) = (c[k - 1], c[k]);
				a.1.lerp(b.1, (t - a.0) / (b.0 - a.0).max(1e-9))
			})
		})
		.collect()
}
fn texel(px: &[Vec4], w: usize, h: usize, v: Vec2, spread: Spread) -> Vec4 {
	if !v.is_finite() {
		return Vec4::ZERO;
	}
	// a picture is not stretched beyond its border unless it repeats
	if spread == Spread::Pad && (v.x < 0.0 || v.y < 0.0 || v.x > 1.0 || v.y > 1.0) {
		return Vec4::ZERO;
	}
	let (x, y) = (v.x * w as f32 - 0.5, (1.0 - v.y) * h as f32 - 0.5);
	let (fx, fy) = (x.floor(), y.floor());
	let at = |i: i64, n: usize| {
		let n = n as i64;
		match spread {
			Spread::Pad => i.clamp(0, n - 1),
			Spread::Repeat => i.rem_euclid(n),
			Spread::Reflect => {
				let k = i.rem_euclid(2 * n);
				if k >= n { 2 * n - 1 - k } else { k }
			}
		}
	} as usize;
	let g = |dx: i64, dy: i64| {
		let c = px[at(fy as i64 + dy, h) * w + at(fx as i64 + dx, w)];
		(c.xyz() * c.w).extend(c.w)
	};
	let (tx, ty) = (x - fx, y - fy);
	let c = g(0, 0).lerp(g(1, 0), tx).lerp(g(0, 1).lerp(g(1, 1), tx), ty);
	if c.w > 0.0 { (c.xyz() / c.w).extend(c.w) } else { Vec4::ZERO }
}

type Key = (usize, String);
/// The pixels are held on to: others could get their address otherwise, and with it their pictures.
static PICTURES: LazyLock<Mutex<FxHashMap<Key, (Pixels, Option<Arc<Mip>>)>>> = LazyLock::new(Default::default);
/// Pixels of an image datablock as light, with smaller copies. Files are read once.
pub fn picture(doc: &Document, id: Id<Image>) -> Option<Arc<Mip>> {
	let i = doc.images.get(id)?;
	let key: Key = (
		match &i.pixels {
			Pixels::None => 0,
			Pixels::U8(b) => b.key(),
			Pixels::F32(b) => b.key(),
		} ^ i.color_space as usize,
		if matches!(i.pixels, Pixels::None) { i.path.clone() } else { String::new() },
	);
	if let Some((_, m)) = PICTURES.lock().get(&key) {
		return m.clone();
	}
	let made = load(i).map(|(w, h, px)| {
		let mut levels = vec![(w, h, px)];
		while levels.last().is_some_and(|l| l.0 > 1 || l.1 > 1) {
			let (w, h, p) = levels.last().unwrap();
			let (nw, nh) = (w.div_ceil(2), h.div_ceil(2));
			let g = |x: usize, y: usize| { let c = p[y.min(h - 1) * w + x.min(w - 1)]; (c.xyz() * c.w).extend(c.w) };
			let q = (0..nw * nh)
				.map(|i| {
					let (x, y) = (i % nw * 2, i / nw * 2);
					let c = (g(x, y) + g(x + 1, y) + g(x, y + 1) + g(x + 1, y + 1)) * 0.25;
					if c.w > 0.0 { (c.xyz() / c.w).extend(c.w) } else { Vec4::ZERO }
				})
				.collect();
			levels.push((nw, nh, q));
		}
		Arc::new(Mip { levels })
	});
	let mut c = PICTURES.lock();
	if c.len() > 256 {
		c.clear();
	}
	c.insert(key, (i.pixels.clone(), made.clone()));
	made
}
pub fn load(i: &Image) -> Option<(usize, usize, Vec<Vec4>)> {
	let lin = i.color_space == r3d_core::ColorSpace::Srgb;
	let from8 = |b: &[u8]| -> Vec<Vec4> {
		let t: Vec<f32> = (0..256).map(|v| if lin { linear(v as f32 / 255.0) } else { v as f32 / 255.0 }).collect();
		b.as_chunks::<4>().0.iter().map(|p| Vec4::new(t[p[0] as usize], t[p[1] as usize], t[p[2] as usize], p[3] as f32 / 255.0)).collect()
	};
	let (w, h, px) = match &i.pixels {
		Pixels::U8(b) => (i.width as usize, i.height as usize, from8(b)),
		Pixels::F32(b) => (i.width as usize, i.height as usize, b.as_chunks::<4>().0.iter().map(|p| Vec4::from_array(*p)).collect()),
		Pixels::None if !i.path.is_empty() => {
			let f = image::open(&i.path).inspect_err(|e| log::warn!("{}: {e}", i.path)).ok()?.into_rgba8();
			(f.width() as usize, f.height() as usize, from8(f.as_raw()))
		}
		Pixels::None if i.width > 0 && i.height > 0 => (i.width as usize, i.height as usize, vec![i.generated_color; (i.width * i.height) as usize]),
		_ => return None,
	};
	(w > 0 && h > 0 && px.len() == w * h).then_some((w, h, px))
}
/// An image datablock from encoded bytes (PNG, JPEG ...).
pub fn decode(name: &str, bytes: &[u8]) -> Option<Image> {
	let f = image::load_from_memory(bytes).ok()?.into_rgba8();
	let (w, h) = f.dimensions();
	Some(Image { name: name.into(), width: w as i32, height: h as i32, packed: true, pixels: Pixels::U8(Buf::from(f.into_raw())), ..Default::default() })
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn oklab_round_trip() {
		for c in [Vec3::new(0.2, 0.5, 0.9), Vec3::ONE, Vec3::new(1.0, 0.0, 0.0)] {
			assert!(from_oklab(to_oklab(c)).abs_diff_eq(c, 2e-4), "{c}");
		}
		assert!(to_oklab(Vec3::ONE).abs_diff_eq(Vec3::X, 1e-3));
	}
	#[test]
	fn ramps() {
		let s = [GradientStop { position: 0.0, color: Vec4::new(0.0, 0.0, 0.0, 1.0) }, GradientStop { position: 1.0, color: Vec4::ONE }];
		let r = ramp(&s, ColorMix::Linear, &Tone::default());
		assert!((look(&r, 0.25).x - 0.25).abs() < 1e-3);
		let r = ramp(&s, ColorMix::Srgb, &Tone::default());
		assert!((look(&r, 0.5).x - linear(0.5)).abs() < 1e-3);
		assert!((wrap(1.25, Spread::Reflect) - 0.75).abs() < 1e-6 && (wrap(1.25, Spread::Repeat) - 0.25).abs() < 1e-6);
	}
}
