//! From light to picture: exposure, lens glow, vignette, film curve, split tone, grain.
use crate::color::view::Show;
use crate::grain::Rng;
use glam::{Mat3, Vec3};
use r3d_core::{Grade, GradeLook, ViewTransform};
use rayon::prelude::*;

/// The AgX inset as fitted by B. Wrensch (MIT, see NOTICE), scene-linear Rec.709 in and out.
const AGX_IN: Mat3 = Mat3::from_cols(
	Vec3::new(0.842479062253094, 0.0423282422610123, 0.0423756549057051),
	Vec3::new(0.0784335999999992, 0.878468636469772, 0.0784336),
	Vec3::new(0.0792237451477643, 0.0791661274605434, 0.879142973793104),
);
const LUMA: Vec3 = Vec3::new(0.2126, 0.7152, 0.0722);

#[inline]
fn agx(c: Vec3, back: &Mat3, slope: f32, power: f32, saturation: f32) -> Vec3 {
	let (lo, hi) = (-12.47393f32, 4.026069f32);
	let c = (AGX_IN * c).max(Vec3::splat(1e-10));
	let curve = |v: f32| {
		let x = ((v.log2() - lo) / (hi - lo)).clamp(0.0, 1.0);
		let x2 = x * x;
		let x4 = x2 * x2;
		let x = 15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x - 0.00232;
		(x * slope).max(0.0).powf(power)
	};
	let x = Vec3::new(curve(c.x), curve(c.y), curve(c.z));
	let y = Vec3::splat(x.dot(LUMA));
	(*back * (y + (x - y) * saturation)).clamp(Vec3::ZERO, Vec3::ONE)
}
pub fn srgb(c: f32) -> f32 {
	if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}
pub fn linear(c: f32) -> f32 {
	if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}
/// ACES 1.0 output for a 100 nit screen (fit by S. Hill, MIT, see NOTICE).
fn aces(c: Vec3) -> Vec3 {
	let a = Mat3::from_cols(Vec3::new(0.59719, 0.07600, 0.02840), Vec3::new(0.35458, 0.90834, 0.13383), Vec3::new(0.04823, 0.01566, 0.83777));
	let b = Mat3::from_cols(Vec3::new(1.60475, -0.10208, -0.00327), Vec3::new(-0.53108, 1.10813, -0.07276), Vec3::new(-0.07367, -0.00605, 1.07602));
	let v = a * c;
	b * ((v * (v + 0.0245786) - 0.000090537) / (v * (0.983729 * v + 0.4329510) + 0.238081))
}
/// Khronos PBR Neutral: base colours keep their hue and lightness, only highlights roll off.
fn neutral(mut c: Vec3) -> Vec3 {
	let (start, desat) = (0.8 - 0.04, 0.15);
	let x = c.min_element();
	c -= if x < 0.08 { x - 6.25 * x * x } else { 0.04 };
	let peak = c.max_element();
	if peak < start {
		return c;
	}
	let d = 1.0 - start;
	let new = 1.0 - d * d / (peak + d - start);
	c *= new / peak;
	let g = 1.0 - 1.0 / (desat * (peak - new) + 1.0);
	c.lerp(Vec3::splat(new), g)
}
/// An S through (x, y) with slope `s` there that ends in (0, 0) and (1, 1); the powers bend it below and above.
#[derive(Clone, Copy)]
struct Bend {
	x: f32,
	y: f32,
	s: f32,
	low: (f32, f32),
	high: (f32, f32),
}
impl Bend {
	fn new(x: f32, y: f32, s: f32, low: f32, high: f32) -> Bend {
		let reach = |x: f32, y: f32, q: f32| ((s * x).powf(-q) * ((s * x / y).powf(q) - 1.0)).powf(-1.0 / q);
		Bend { x, y, s, low: (reach(x, y, low), low), high: (reach(1.0 - x, 1.0 - y, high), high) }
	}
	#[inline]
	fn at(&self, x: f32) -> f32 {
		let d = (x.clamp(0.0, 1.0) - self.x) * self.s;
		let (k, q) = if d < 0.0 { self.low } else { self.high };
		(self.y + d / (1.0 + (d.abs() / k).powf(q)).powf(1.0 / q)).clamp(0.0, 1.0)
	}
}
/// How both film views count light: 0 is ten stops under middle grey, 1 is six and a half over it.
#[inline]
fn stops(v: f32) -> f32 {
	((v.max(1e-10) / 0.18).log2() + 10.0) / 16.5
}
/// Hue in sixths of the circle, and how far the smallest number is from the largest.
#[inline]
fn hue(c: Vec3) -> f32 {
	let (hi, lo) = (c.max_element(), c.min_element());
	let d = hi - lo;
	if d <= hi * 1e-6 {
		0.0
	} else if hi == c.x {
		(c.y - c.z) / d
	} else if hi == c.y {
		(c.z - c.x) / d + 2.0
	} else {
		(c.x - c.y) / d + 4.0
	}
}
/// AgX. The way of it (narrower primaries inside of Rec.2020, a curve per channel, wider
/// again) and the matrices are those of Filament (Apache-2.0). The curve, the share of the hue that stays as it was, and
/// the looks were fitted to 6000 colours of the reference.
struct Agx {
	inn: Mat3,
	out: Mat3,
	curve: Bend,
	contrast: f32,
	/// strength of the colours, on the logs
	vivid: f32,
	/// what the punchy look does to the light of the screen
	power: f32,
	grey: bool,
}
impl Agx {
	fn new(look: GradeLook) -> Agx {
		let wide = Mat3::from_cols(Vec3::new(0.627404, 0.069097, 0.016391), Vec3::new(0.329283, 0.919540, 0.088013), Vec3::new(0.043313, 0.011362, 0.895595));
		let narrow = Mat3::from_cols(Vec3::new(0.856627153315983, 0.137318972929847, 0.11189821299995), Vec3::new(0.0951212405381588, 0.761241990602591, 0.0767994186031903), Vec3::new(0.0482516061458583, 0.101439036467562, 0.811302368396859));
		let back = Mat3::from_cols(Vec3::new(1.1271005818144368, -0.1413297634984383, -0.14132976349843826), Vec3::new(-0.11060664309660323, 1.157823702216272, -0.11060664309660294), Vec3::new(-0.016493938717834573, -0.016493938717834257, 1.2519364065950405));
		let (contrast, vivid) = match look {
			GradeLook::VeryLowContrast => (0.7, 1.15),
			GradeLook::LowContrast => (0.8, 1.1),
			GradeLook::MediumLowContrast => (0.9, 1.05),
			GradeLook::MediumHighContrast => (1.2, 1.0),
			GradeLook::HighContrast => (1.4, 0.9),
			GradeLook::VeryHighContrast => (1.57, 0.85),
			_ => (1.0, 1.0),
		};
		Agx { inn: narrow * wide, out: wide.inverse() * back, curve: Bend::new(10.0 / 16.5, 0.18f32.powf(1.0 / 2.4), 2.4, 1.5, 1.5), contrast, vivid, power: if look == GradeLook::Punchy { 1.37 } else { 1.0 }, grey: look == GradeLook::Greyscale }
	}
	/// Scene light to the light of the screen.
	#[inline]
	fn run(&self, c: Vec3) -> Vec3 {
		let c = if self.grey { Vec3::splat(c.dot(Vec3::new(0.2379, 0.5782, 0.1839))) } else { c };
		let mut v = (self.inn * c).max(Vec3::splat(1e-10));
		if self.contrast != 1.0 {
			let l = v.map(|v| (v / 0.18).log2()) * self.contrast;
			let m = Vec3::splat(l.dot(LUMA));
			v = (m + (l - m) * self.vivid).map(|l| 0.18 * l.exp2());
		}
		let l = v.map(|v| self.curve.at(stops(v)).powf(2.4));
		// a curve per channel turns the hue; two fifths of that turn are kept
		let (hi, lo) = (l.max_element(), l.min_element());
		let (a, b) = (hue(v), hue(l));
		let h = a + ((b - a + 3.0).rem_euclid(6.0) - 3.0) * 0.4;
		let part = |n: f32| { let k = (n + h).rem_euclid(6.0); hi - (hi - lo) * k.min(4.0 - k).clamp(0.0, 1.0) };
		let o = (self.out * Vec3::new(part(5.0), part(3.0), part(1.0))).clamp(Vec3::ZERO, Vec3::ONE);
		if self.power == 1.0 { o } else { o.map(|v| v.powf(self.power)) }
	}
}
/// Filmic: very bright light loses its colour, then a curve on the logs for every look. Both were
/// fitted to colours of the reference.
struct Filmic(Bend);
impl Filmic {
	fn new(look: GradeLook) -> Filmic {
		let k = match look {
			GradeLook::VeryLowContrast => [0.62534, 0.52783, 1.55383, 1.94509, 4.1056],
			GradeLook::LowContrast => [0.64157, 0.56076, 1.73702, 2.36248, 2.83842],
			GradeLook::MediumLowContrast => [0.6412, 0.56828, 1.94989, 2.6295, 2.55563],
			GradeLook::MediumHighContrast => [0.63027, 0.56014, 2.477, 2.95517, 2.51757],
			GradeLook::HighContrast => [0.62392, 0.55053, 2.8131, 3.03324, 2.65531],
			GradeLook::VeryHighContrast => [0.62186, 0.55181, 3.28711, 3.2039, 2.4503],
			_ => [0.63543, 0.56415, 2.17629, 2.75228, 2.67062],
		};
		Filmic(Bend::new(k[0], k[1], k[2], k[3], k[4]))
	}
	/// Scene light to the numbers of the screen.
	#[inline]
	fn run(&self, c: Vec3) -> Vec3 {
		let m = c.max_element();
		let k = if m > 4.0 { (6.156e-5 * m.powf(1.11852) * (1.0 - (3.97366 / m).powf(1.62591)).powf(12.7327)).min(1.0) } else { 0.0 };
		(c + (m - c) * k).map(|v| self.0.at(stops(v)))
	}
}
/// Gains that make light of `k` kelvin look neutral.
fn balance(k: f32, tint: f32) -> Vec3 {
	let w = r3d_core::blackbody(k) / r3d_core::blackbody(6500.0);
	let g = 1.0 / w.max(Vec3::splat(1e-3));
	let g = g * Vec3::new(1.0, 1.0 - (tint - 10.0) * 0.004, 1.0);
	g / g.dot(LUMA)
}

/// One pixel, without anything that needs its neighbours.
pub fn tone(c: Vec3, g: &Grade) -> Vec3 {
	let c = c * (g.exposure + g.iris).exp2();
	Tone::new(g).run(c)
}
pub(crate) struct Tone {
	/// newer views, looks, screens and tables
	show: Option<Show>,
	view: ViewTransform,
	agx: Agx,
	filmic: Filmic,
	back: Mat3,
	white: Option<Vec3>,
	slope: f32,
	power: f32,
	saturation: f32,
	gamma: f32,
}
impl Tone {
	pub(crate) fn new(g: &Grade) -> Tone {
		let film = g.view == ViewTransform::Film;
		Tone {
			show: Show::new(g),
			view: g.view,
			agx: Agx::new(g.look),
			filmic: Filmic::new(g.look),
			back: AGX_IN.inverse(),
			white: g.white_balance.then(|| balance(g.temperature, g.tint)),
			slope: if film { g.slope } else { 1.0 },
			power: if film { g.power } else { 1.0 },
			saturation: if film { g.saturation } else { 1.0 },
			gamma: 1.0 / g.gamma.max(0.01),
		}
	}
	#[inline]
	pub(crate) fn run(&self, c: Vec3) -> Vec3 {
		let c = self.white.map_or(c, |w| c * w);
		let d = match &self.show {
			None => self.plain(c),
			Some(s) => s.run(c, |c| self.plain(c)),
		};
		if self.gamma == 1.0 { d } else { d.max(Vec3::ZERO).map(|v| v.powf(self.gamma)) }
	}
	#[inline]
	fn plain(&self, c: Vec3) -> Vec3 {
		match self.view {
			ViewTransform::Film => agx(c, &self.back, self.slope, self.power, self.saturation),
			ViewTransform::Agx => self.agx.run(c.max(Vec3::ZERO)).map(srgb),
			ViewTransform::Filmic => self.filmic.run(c.max(Vec3::ZERO)),
			ViewTransform::Raw => c,
			v => {
				let c = c.max(Vec3::ZERO);
				let l = match v {
					ViewTransform::Aces => aces(c),
					ViewTransform::Neutral => neutral(c),
					_ => c,
				};
				l.clamp(Vec3::ZERO, Vec3::ONE).map(srgb)
			}
		}
	}
}

/// Weights of a bell curve, cut off at four widths.
fn bell(s: f64) -> Vec<f32> {
	let r = (4.0 * s + 0.5) as i64;
	let w: Vec<f64> = (-r..=r).map(|x| (-0.5 / (s * s) * (x * x) as f64).exp()).collect();
	let sum: f64 = w.iter().sum();
	w.iter().map(|x| (x / sum) as f32).collect()
}
/// Gaussian blur of an image with `n` numbers per pixel. Beyond the edge the picture goes on with its last pixel, or
/// mirrored.
pub fn gaussian(v: &[f32], w: usize, h: usize, n: usize, s: f64, mirror: bool) -> Vec<f32> {
	let k = bell(s);
	let r = (k.len() / 2) as i64;
	let at = |i: i64, m: i64| -> usize {
		(if mirror {
			let i = i.rem_euclid(2 * m);
			if i < m { i } else { 2 * m - 1 - i }
		} else {
			i.clamp(0, m - 1)
		}) as usize
	};
	let row = w * n;
	let mut mid = vec![0f32; v.len()];
	mid.par_chunks_mut(row).enumerate().for_each(|(y, out)| {
		for (j, k) in k.iter().enumerate() {
			let src = &v[at(y as i64 + j as i64 - r, h as i64) * row..][..row];
			for (o, s) in out.iter_mut().zip(src) {
				*o += s * k;
			}
		}
	});
	let mut out = vec![0f32; v.len()];
	out.par_chunks_mut(row).zip(mid.par_chunks(row)).for_each_init(
		|| vec![0f32; row + 2 * r as usize * n],
		|pad, (out, src)| {
			for x in 0..r {
				for c in 0..n {
					pad[x as usize * n + c] = src[at(x - r, w as i64) * n + c];
					pad[(r as usize + w + x as usize) * n + c] = src[at(w as i64 + x, w as i64) * n + c];
				}
			}
			pad[r as usize * n..][..row].copy_from_slice(src);
			for (j, k) in k.iter().enumerate() {
				for (o, s) in out.iter_mut().zip(&pad[j * n..]) {
					*o += s * k;
				}
			}
		},
	);
	out
}
/// Wide blurs work on a smaller picture.
fn wide(v: &[f32], w: usize, h: usize, s: f64) -> Vec<f32> {
	let k = ((s / 3.0) as usize).max(1);
	if k == 1 || w < k * 2 || h < k * 2 {
		return gaussian(v, w, h, 3, s, false);
	}
	let (sw, sh) = (w / k, h / k);
	let mut small = vec![0f32; sw * sh * 3];
	small.par_chunks_mut(sw * 3).enumerate().for_each(|(y, out)| {
		for j in 0..k {
			let src = &v[(y * k + j) * w * 3..];
			for x in 0..sw {
				for i in 0..k {
					for c in 0..3 {
						out[x * 3 + c] += src[(x * k + i) * 3 + c];
					}
				}
			}
		}
		out.iter_mut().for_each(|o| *o /= (k * k) as f32);
	});
	let small = gaussian(&small, sw, sh, 3, s / k as f64, false);
	let spot = |i: usize, n: usize, m: usize| -> (usize, usize, f32) {
		let x = ((i as f64 + 0.5) * m as f64 / n as f64 - 0.5).clamp(0.0, (m - 1) as f64);
		let a = x as usize;
		(a, (a + 1).min(m - 1), (x - a as f64) as f32)
	};
	let xs: Vec<_> = (0..w).map(|x| spot(x, w, sw)).collect();
	let mut out = vec![0f32; v.len()];
	out.par_chunks_mut(w * 3).enumerate().for_each(|(y, out)| {
		let (a, b, t) = spot(y, h, sh);
		let (ra, rb) = (&small[a * sw * 3..][..sw * 3], &small[b * sw * 3..][..sw * 3]);
		let line: Vec<f32> = ra.iter().zip(rb).map(|(p, q)| p + (q - p) * t).collect();
		for (o, (a, b, t)) in out.as_chunks_mut::<3>().0.iter_mut().zip(&xs) {
			for c in 0..3 {
				o[c] = line[a * 3 + c] + (line[b * 3 + c] - line[a * 3 + c]) * t;
			}
		}
	});
	out
}

/// A picture ready for the screen: values 0..1 as the screen wants them, top row first.
pub struct Developed {
	pub width: usize,
	pub height: usize,
	pub rgb: Vec<f32>,
	rng: Rng,
	dither: bool,
	/// the screen it is for
	pub display: r3d_core::DisplaySpace,
}

/// Numbers that are written as they are: masks, or pictures that went through a view before.
pub fn plain(rgb: Vec<f32>, w: usize, h: usize) -> Developed {
	Developed { width: w, height: h, rgb, rng: Rng::new(1), dither: false, display: r3d_core::DisplaySpace::Srgb }
}

/// Everything the grade asks for. `frame` picks the grain.
pub fn develop(light: &[f32], w: usize, h: usize, g: &Grade, frame: i64) -> Developed {
	let gain = (g.exposure + g.iris).exp2();
	let mut c: Vec<f32> = light.par_iter().map(|v| v * gain).collect();
	let s = w as f64 / 1920.0;
	if g.glow > 0.0 {
		// a lens veils real highlights: a tight halo and wider, warmer ones
		let hot: Vec<f32> = c.par_iter().map(|v| (v - g.glow_threshold).clamp(0.0, 12.0)).collect();
		if hot.par_iter().any(|v| *v > 0.0) {
			let (a, (b, d)) = rayon::join(|| wide(&hot, w, h, 6.0 * s), || rayon::join(|| wide(&hot, w, h, 22.0 * s), || wide(&hot, w, h, 70.0 * s)));
			let (kb, kd) = ([0.3 * 1.05, 0.3, 0.3 * 0.93], [0.25 * 1.12, 0.25 * 0.98, 0.25 * 0.84]);
			c.par_iter_mut().enumerate().for_each(|(i, v)| *v += g.glow * (0.55 * a[i] + kb[i % 3] * b[i] + kd[i % 3] * d[i]));
		}
	}
	let mut rng = Rng::new((frame + 1).unsigned_abs());
	let grain = (g.grain > 0.0).then(|| {
		let v: Vec<f32> = (0..w * h).map(|_| rng.normal()).collect();
		gaussian(&v, w, h, 1, 0.55 * s.max(0.6), true)
	});
	let tone = Tone::new(g);
	c.par_chunks_mut(w * 3).enumerate().for_each(|(y, row)| {
		let v = (y as f32 / h as f32 - 0.5) * 0.75;
		for (x, p) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
			let mut c = Vec3::from_slice(p);
			if g.vignette != 0.0 {
				let u = x as f32 / w as f32 - 0.5;
				c *= 1.0 - g.vignette * ((u * u + v * v) * 4.0).clamp(0.0, 1.4).powf(1.3);
			}
			let mut d = tone.run(c);
			let l = (d.x + d.y + d.z) / 3.0;
			if g.tone != 0.0 {
				// cool floor, warm shoulder
				let k = 1.0 - l;
				d += g.tone * (k * k * k * l * Vec3::new(-0.35, 0.02, 0.55) + l * l * k * Vec3::new(0.55, 0.08, -0.6));
			}
			if let Some(n) = &grain {
				d += g.grain * n[y * w + x] * 1.9 * (0.35 + l * (1.0 - l) * 2.6);
			}
			d.write_to_slice(p);
		}
	});
	Developed { width: w, height: h, rgb: c, rng, dither: g.dither, display: g.display }
}

impl Developed {
	/// 8 bits per channel; the rounding is hidden in noise.
	pub fn bytes(&mut self) -> Vec<u8> {
		if !self.dither {
			return self.rgb.par_iter().map(|v| (v * 255.0 + 0.5) as u8).collect();
		}
		let r = &mut self.rng;
		let n: Vec<f32> = (0..self.width * self.height).map(|_| r.uniform()).collect();
		self.rgb.par_chunks_exact(3).zip(&n).flat_map_iter(|(p, n)| p.iter().map(move |v| (v * 255.0 + n) as u8)).collect()
	}
	pub fn words(&self) -> Vec<u16> {
		self.rgb.par_iter().map(|v| (v * 65535.0 + 0.5) as u16).collect()
	}
}
