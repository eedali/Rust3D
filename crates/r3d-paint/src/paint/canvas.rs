//! What brushes paint on: the pixels of one or more maps that lie on a surface, or flat in the image editor. A stroke
//! collects how much of it lies on every pixel, and the pixels are mixed from what was there before it began; so a
//! stroke that crosses itself is no darker there, and eight bits are enough for faint brushes.
use super::pixels::{AREA, Format, Source, pack};
use super::texels::{NONE, SIDE, Texels, weights};
use super::{Settings, What};
use crate::aim::{Aim, Dab};
use glam::{Mat3, Vec2, Vec3, Vec4, Vec4Swizzles};
use r3d_2d::raster::blend;
use r3d_core::BlendMode;
use r3d_geom::bvh::Tris;
use rayon::prelude::*;
use std::sync::{Arc, OnceLock};

/// Where the pixels are.
pub enum Ground {
	Surface(Arc<Texels>),
	/// Pixels are units of length; the middle of the picture is the origin, up is up.
	Flat(usize, usize),
}
/// A pixel under a brush.
#[derive(Clone, Copy)]
pub struct Spot {
	pub k: usize,
	pub x: usize,
	pub y: usize,
	/// triangle of the map, and the weights of its corners
	pub tri: u32,
	pub w: Vec3,
	pub p: Vec3,
	/// where the place is on the picture: the middle of the pixel, or the edge of the island for one beside it
	pub q: Vec2,
}
impl Ground {
	pub fn size(&self) -> (usize, usize) {
		match self {
			Ground::Surface(t) => (t.w, t.h),
			Ground::Flat(w, h) => (*w, *h),
		}
	}
	pub fn cols(&self) -> usize {
		self.size().0.div_ceil(SIDE)
	}
	pub fn squares(&self) -> usize {
		self.cols() * self.size().1.div_ceil(SIDE)
	}
	pub fn bounds(&self, k: usize) -> (Vec3, Vec3) {
		match self {
			Ground::Surface(t) => t.boxes[k],
			Ground::Flat(w, h) => {
				let (x, y) = ((k % self.cols() * SIDE) as f32 - *w as f32 * 0.5, *h as f32 * 0.5 - (k / self.cols() * SIDE) as f32);
				(Vec3::new(x, y - SIDE as f32, 0.0), Vec3::new(x + SIDE as f32, y, 0.0))
			}
		}
	}
	#[inline]
	pub fn each(&self, square: usize, mut f: impl FnMut(Spot)) {
		match self {
			Ground::Surface(t) => t.each(square, |k, tri, x, y| {
				let w = t.weights_at(tri, x, y);
				let (p, u) = (&t.pos[tri as usize], &t.uv[tri as usize]);
				f(Spot { k, x, y, tri, w, p: p[0] * w.x + p[1] * w.y + p[2] * w.z, q: u[0] * w.x + u[1] * w.y + u[2] * w.z });
			}),
			Ground::Flat(w, h) => {
				let (x0, y0) = (square % self.cols() * SIDE, square / self.cols() * SIDE);
				for y in y0..(y0 + SIDE).min(*h) {
					for x in x0..(x0 + SIDE).min(*w) {
						let q = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
						f(Spot { k: x - x0 + (y - y0) * SIDE, x, y, tri: 0, w: Vec3::X, p: self.flat(q), q });
					}
				}
			}
		}
	}
	/// Pixels from the upper left corner to a place on the flat picture, and back.
	pub fn flat(&self, q: Vec2) -> Vec3 {
		let (w, h) = self.size();
		Vec3::new(q.x - w as f32 * 0.5, h as f32 * 0.5 - q.y, 0.0)
	}
	fn unflat(&self, p: Vec3) -> Vec2 {
		let (w, h) = self.size();
		Vec2::new(p.x + w as f32 * 0.5, h as f32 * 0.5 - p.y)
	}
	#[inline]
	pub fn normal(&self, s: &Spot) -> Vec3 {
		match self {
			Ground::Surface(t) => {
				let n = &t.nrm[s.tri as usize];
				(n[0] * s.w.x + n[1] * s.w.y + n[2] * s.w.z).normalize_or(Vec3::Z)
			}
			Ground::Flat(..) => Vec3::Z,
		}
	}
}

/// One map that is painted.
pub struct Channel {
	/// place in the list of targets
	pub at: usize,
	pub format: Format,
	pub before: Source,
	/// what a brush paints, as the pixels are kept
	pub color: Vec4,
	/// colours are kept as sRGB
	pub srgb: bool,
	/// a colour, not one number
	pub hue: bool,
	/// pixels of brushes that look at what they did just now
	work: Vec<Option<Box<[Vec4]>>>,
}
impl Channel {
	pub fn new(at: usize, format: Format, before: Source, color: Vec4, srgb: bool, hue: bool) -> Channel {
		Channel { at, format, before, color, srgb, hue, work: Vec::new() }
	}
	#[inline]
	fn now(&self, cols: usize, x: usize, y: usize) -> Vec4 {
		match self.work.get(x / SIDE + y / SIDE * cols) {
			Some(Some(s)) => s[x % SIDE + y % SIDE * SIDE],
			_ => self.before.at(self.format, x, y),
		}
	}
	/// Mixed with its neighbours, transparent ones do not count.
	fn sample(&self, cols: usize, size: (usize, usize), q: Vec2, ok: impl Fn(usize, usize) -> bool) -> Option<Vec4> {
		let b = q - 0.5;
		let f = b - b.floor();
		let (mut sum, mut all) = (Vec4::ZERO, 0.0);
		for (dx, dy, w) in [(0, 0, (1.0 - f.x) * (1.0 - f.y)), (1, 0, f.x * (1.0 - f.y)), (0, 1, (1.0 - f.x) * f.y), (1, 1, f.x * f.y)] {
			let (x, y) = (b.x.floor() as i64 + dx, b.y.floor() as i64 + dy);
			if w > 1e-4 && x >= 0 && y >= 0 && x < size.0 as i64 && y < size.1 as i64 && ok(x as usize, y as usize) {
				sum += thick(self.now(cols, x as usize, y as usize)) * w;
				all += w;
			}
		}
		(all > 1e-3).then(|| sum / all)
	}
}
/// Straight colour to premultiplied, and back.
#[inline]
pub fn thick(c: Vec4) -> Vec4 {
	(c.xyz() * c.w).extend(c.w)
}
#[inline]
pub fn thin(c: Vec4) -> Vec4 {
	if c.w > 1e-6 { (c.xyz() / c.w).extend(c.w) } else { Vec4::ZERO }
}
/// A colour with some alpha over a pixel, both straight.
#[inline]
pub fn over(b: Vec4, c: Vec3, a: f32, mode: BlendMode, keep: bool) -> Vec4 {
	if a <= 0.0 {
		return b;
	}
	if mode == BlendMode::Normal && b.w >= 1.0 {
		return b.xyz().lerp(c, a).extend(1.0);
	}
	if keep {
		// the alpha stays as it is, the colour changes as on opaque ground
		let m = blend::mix(mode, b.xyz(), c);
		return b.xyz().lerp(m, a).extend(b.w);
	}
	thin(blend::blend(mode, thick(b), (c * a).extend(a)))
}

/// Which places are protected: weights at the corners of every triangle of the map.
pub type Guard = Option<Vec<Vec3>>;

pub struct Canvas {
	pub ground: Ground,
	pub channels: Vec<Channel>,
	pub guard: Guard,
	/// per square, how much of the stroke lies on every pixel
	cover: Vec<Option<Box<[f32]>>>,
	/// its colour, when that is not everywhere the same
	tint: Vec<Option<Box<[Vec3]>>>,
	dirty: Vec<bool>,
	near: OnceLock<Tris>,
	/// width of a pixel on the surface
	pixel: f32,
}
/// From where a clone brush copies: a place, where it lands, and the turn between them.
#[derive(Clone, Copy, Debug)]
pub struct Copy3 {
	pub from: Vec3,
	pub to: Vec3,
	pub turn: Mat3,
}

impl Canvas {
	pub fn new(ground: Ground, channels: Vec<Channel>, guard: Guard) -> Canvas {
		let n = ground.squares();
		let pixel = match &ground {
			Ground::Surface(t) => t.pixel_size(),
			Ground::Flat(..) => 1.0,
		};
		Canvas { channels, guard, cover: (0..n).map(|_| None).collect(), tint: (0..n).map(|_| None).collect(), dirty: vec![false; n], near: OnceLock::new(), pixel, ground }
	}
	#[inline]
	fn free(&self, s: &Spot) -> f32 {
		self.guard.as_ref().map_or(1.0, |g| g[s.tri as usize].dot(s.w))
	}
	fn hit(&self, dabs: &[Dab]) -> Vec<bool> {
		(0..self.dirty.len())
			.map(|k| {
				let (lo, hi) = self.ground.bounds(k);
				dabs.iter().any(|d| (lo - d.c).max(d.c - hi).max(Vec3::ZERO).length_squared() < d.r * d.r)
			})
			.collect()
	}
	/// Put dabs on the surface; `color` gives another colour (and its alpha) for every place, else the brush has one.
	pub fn dab(&mut self, aim: &Aim, dabs: &[Dab], add: bool, color: Option<&(dyn Fn(&Dab, Vec3) -> Vec4 + Sync)>) {
		let hit = self.hit(dabs);
		let (mut cover, mut tint) = (std::mem::take(&mut self.cover), std::mem::take(&mut self.tint));
		let me = &*self;
		let new: Vec<bool> = cover
			.par_iter_mut()
			.zip(tint.par_iter_mut())
			.enumerate()
			.map(|(k, (cover, tint))| {
				if !hit[k] {
					return false;
				}
				let mut any = false;
				me.ground.each(k, |s| {
					for d in dabs {
						let mut w = aim.weight(s.p, || me.ground.normal(&s), d);
						if w <= 0.0 {
							continue;
						}
						w *= d.s * me.free(&s);
						let c = color.map(|f| f(d, s.p));
						w *= c.map_or(1.0, |c| c.w);
						if w <= 0.0 {
							continue;
						}
						any = true;
						let cover = cover.get_or_insert_with(|| vec![0.0; AREA].into());
						let old = cover[s.k];
						let new = if add { old + (1.0 - old) * w.min(1.0) } else { old.max(w.min(1.0)) };
						if let Some(c) = c {
							let t = tint.get_or_insert_with(|| vec![Vec3::ZERO; AREA].into());
							t[s.k] = if old <= 0.0 { c.xyz() } else { t[s.k].lerp(c.xyz(), (w / new).min(1.0)) };
						}
						cover[s.k] = new;
					}
				});
				any
			})
			.collect();
		(self.cover, self.tint) = (cover, tint);
		self.dirty.iter_mut().zip(new).for_each(|(d, n)| *d |= n);
	}
	/// Give every pixel its share at once.
	pub fn flood(&mut self, f: impl Fn(&Spot, Vec3) -> Option<(f32, Option<Vec3>)> + Sync) {
		let me = &*self;
		let made: Vec<_> = (0..self.dirty.len())
			.into_par_iter()
			.map(|k| {
				let (mut cover, mut tint): (Option<Box<[f32]>>, Option<Box<[Vec3]>>) = (None, None);
				me.ground.each(k, |s| {
					let free = me.free(&s);
					let Some((w, c)) = (if free > 0.0 { f(&s, me.ground.normal(&s)) } else { None }) else { return };
					if w * free > 0.0 {
						cover.get_or_insert_with(|| vec![0.0; AREA].into())[s.k] = (w * free).min(1.0);
						if let Some(c) = c {
							tint.get_or_insert_with(|| vec![Vec3::ZERO; AREA].into())[s.k] = c;
						}
					}
				});
				(cover, tint)
			})
			.collect();
		for (k, (c, t)) in made.into_iter().enumerate() {
			self.dirty[k] |= c.is_some() || self.cover[k].is_some();
			(self.cover[k], self.tint[k]) = (c, t);
		}
	}
	/// Forget what the stroke did so far.
	pub fn clear(&mut self) {
		for k in 0..self.dirty.len() {
			self.dirty[k] |= self.cover[k].is_some();
			(self.cover[k], self.tint[k]) = (None, None);
		}
	}

	// ---- brushes that look at the pixels round them
	/// To be asked for once before many threads need it. Never made inside the lock: that work is shared out too, and a
	/// thread that waits for it could come across somebody else who wants the same.
	fn tris(&self) -> &Tris {
		if self.near.get().is_none() {
			let _ = self.near.set(match &self.ground {
				Ground::Surface(t) => Tris::new(&t.pos),
				Ground::Flat(..) => Tris::new(&[]),
			});
		}
		self.near.get().unwrap()
	}
	/// The pixel that shows a place of the surface. `guess` is where it ought to be if there is no seam between.
	fn find(&self, p: Vec3, guess: Vec2, slack: f32) -> Option<Vec2> {
		let Ground::Surface(t) = &self.ground else {
			let (w, h) = self.ground.size();
			return (guess.x >= 0.0 && guess.y >= 0.0 && guess.x < w as f32 && guess.y < h as f32).then_some(guess);
		};
		if guess.x >= 0.0 && guess.y >= 0.0 && guess.x < t.w as f32 && guess.y < t.h as f32 {
			let i = t.tri[guess.x as usize + guess.y as usize * t.w];
			if i != NONE {
				let w = weights(&t.uv[i as usize], guess);
				let c = &t.pos[i as usize];
				if (c[0] * w.x + c[1] * w.y + c[2] * w.z).distance_squared(p) <= slack * slack {
					return Some(guess);
				}
			}
		}
		let h = self.tris().nearest(p, slack.max(self.pixel) * 8.0)?;
		let u = &t.uv[h.tri as usize];
		Some(u[0] * h.w.x + u[1] * h.w.y + u[2] * h.w.z)
	}
	/// How far a step on the surface goes in pixels, at a triangle.
	fn across(&self, tri: u32, d: Vec3) -> Vec2 {
		let Ground::Surface(t) = &self.ground else { return Vec2::new(d.x, -d.y) };
		let (p, u) = (&t.pos[tri as usize], &t.uv[tri as usize]);
		let (a, b) = (p[1] - p[0], p[2] - p[0]);
		let (aa, ab, bb) = (a.dot(a), a.dot(b), b.dot(b));
		let det = aa * bb - ab * ab;
		if det.abs() < 1e-30 {
			return Vec2::ZERO;
		}
		let (x, y) = (d.dot(a), d.dot(b));
		(u[1] - u[0]) * ((x * bb - y * ab) / det) + (u[2] - u[0]) * ((y * aa - x * ab) / det)
	}
	/// Steps on the surface that go one pixel to the right and one down.
	fn along(&self, tri: u32) -> (Vec3, Vec3) {
		let Ground::Surface(t) = &self.ground else { return (Vec3::X, Vec3::NEG_Y) };
		let (p, u) = (&t.pos[tri as usize], &t.uv[tri as usize]);
		let (a, b) = (p[1] - p[0], p[2] - p[0]);
		let (c, d) = (u[1] - u[0], u[2] - u[0]);
		let det = c.perp_dot(d);
		if det.abs() < 1e-20 {
			return (Vec3::ZERO, Vec3::ZERO);
		}
		((a * d.y - b * c.y) / det, (b * c.x - a * d.x) / det)
	}
	/// New pixels for all channels from the ones round them. `look` finds the places that are needed once, `f` mixes what
	/// is there for every channel: from the pixel as it is, and how much of the brush lies on it.
	fn rework<L>(&mut self, aim: &Aim, dabs: &[Dab], look: impl Fn(&Canvas, &Spot, &Dab) -> L + Sync, f: impl Fn(&Canvas, &Channel, &L, Vec4, f32) -> Vec4 + Sync) {
		let hit = self.hit(dabs);
		let cols = self.ground.cols();
		self.tris();
		for c in &mut self.channels {
			if c.work.is_empty() {
				c.work = hit.iter().map(|_| None).collect();
			}
		}
		let me = &*self;
		// per square the pixels, and their new values, one channel after the other for each
		let made: Vec<Option<(Vec<u16>, Vec<Vec4>)>> = hit
			.par_iter()
			.enumerate()
			.map(|(k, hit)| {
				let (mut at, mut new) = (Vec::new(), Vec::new());
				let mut seen = Vec::new();
				if *hit {
					me.ground.each(k, |s| {
						seen.clear();
						seen.extend(dabs.iter().filter_map(|d| {
							let w = aim.weight(s.p, || me.ground.normal(&s), d) * d.s * me.free(&s);
							(w > 0.0).then(|| (w.min(1.0), look(me, &s, d)))
						}));
						if !seen.is_empty() {
							at.push(s.k as u16);
							new.extend(me.channels.iter().map(|ch| seen.iter().fold(ch.now(cols, s.x, s.y), |old, (w, l)| f(me, ch, l, old, *w))));
						}
					});
				}
				(!at.is_empty()).then_some((at, new))
			})
			.collect();
		let n = self.channels.len();
		self.channels.par_iter_mut().enumerate().for_each(|(c, ch)| {
			let (before, format) = (&ch.before, ch.format);
			ch.work.par_iter_mut().zip(&made).enumerate().for_each(|(k, (work, made))| {
				let Some((at, new)) = made else { return };
				let w = work.get_or_insert_with(|| {
					let mut b: Box<[Vec4]> = vec![Vec4::ZERO; AREA].into();
					before.load(format, k % cols, k / cols, &mut b);
					b
				});
				at.iter().zip(new.iter().skip(c).step_by(n)).for_each(|(i, v)| w[*i as usize] = *v);
			});
		});
		self.dirty.iter_mut().zip(&made).for_each(|(d, m)| *d |= m.is_some());
	}
	pub fn soften(&mut self, aim: &Aim, dabs: &[Dab], reach: f32) {
		let size = self.ground.size();
		let cols = self.ground.cols();
		let look = |me: &Canvas, s: &Spot, _: &Dab| {
			let (dx, dy) = me.along(s.tri);
			let slack = dx.length().max(dy.length()) * 1.5 * reach.max(1.0);
			[(-1.0f32, 0.0f32), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0), (-0.7, -0.7), (0.7, -0.7), (-0.7, 0.7), (0.7, 0.7)].map(|(i, j)| {
				let (i, j) = (i * reach, j * reach);
				let q = me.find(s.p + dx * i + dy * j, s.q + Vec2::new(i, j), slack * 0.25)?;
				Some(((q.x as usize).min(size.0 - 1) as u32, (q.y as usize).min(size.1 - 1) as u32))
			})
		};
		self.rework(aim, dabs, look, |_, ch, l, old, w| {
			let (sum, all) = l.iter().flatten().fold((thick(old), 1.0), |(s, n), (x, y)| (s + thick(ch.now(cols, *x as usize, *y as usize)), n + 1.0));
			thin(thick(old).lerp(sum / all, w))
		});
	}
	pub fn smear(&mut self, aim: &Aim, dabs: &[Dab]) {
		let size = self.ground.size();
		let cols = self.ground.cols();
		let pixel = self.pixel;
		let look = |me: &Canvas, s: &Spot, d: &Dab| {
			// (a pixel that stays as it is counts as painted, too)
			let n = me.ground.normal(s);
			let step = d.step - n * n.dot(d.step);
			if d.step == Vec3::ZERO { None } else { me.find(s.p - step, s.q - me.across(s.tri, step), (step.length() * 0.3).max(pixel * 2.0)) }
		};
		self.rework(aim, dabs, look, |me, ch, q, old, w| {
			let shown = |x: usize, y: usize| match &me.ground {
				Ground::Surface(t) => t.tri[x + y * t.w] != NONE,
				Ground::Flat(..) => true,
			};
			match q.and_then(|q| ch.sample(cols, size, q, shown)) {
				Some(c) => thin(thick(old).lerp(c, w)),
				None => old,
			}
		});
	}
	/// Squares that changed since the last time, for every channel, as they are kept.
	pub fn emit(&mut self, set: &Settings, clone: Option<Copy3>) -> Vec<Vec<(usize, Vec<u8>)>> {
		let list: Vec<usize> = (0..self.dirty.len()).filter(|k| self.dirty[*k]).collect();
		self.dirty.iter_mut().for_each(|d| *d = false);
		let cols = self.ground.cols();
		let size = self.ground.size();
		if set.brush == What::Clone {
			self.tris();
		}
		let me = &*self;
		// where the clone brush looks is the same for all channels
		let from: Vec<Option<Vec<Vec2>>> = match clone.filter(|_| set.brush == What::Clone) {
			Some(c) => list
				.par_iter()
				.map(|k| {
					let cover = me.cover[*k].as_ref()?;
					let mut l = vec![Vec2::NAN; AREA];
					me.ground.each(*k, |s| {
						if cover[s.k] > 0.0 {
							let p = c.from + c.turn * (s.p - c.to);
							let guess = if matches!(me.ground, Ground::Flat(..)) { me.ground.unflat(p) } else { Vec2::NEG_ONE };
							if let Some(q) = me.find(p, guess, me.pixel * 4.0) {
								l[s.k] = q;
							}
						}
					});
					Some(l)
				})
				.collect(),
			None => Vec::new(),
		};
		// all squares of all channels are shared out at once: waiting for threads again and again takes longer than the work
		let n = list.len();
		let mut all: Vec<(usize, Vec<u8>)> = (0..n * self.channels.len())
			.into_par_iter()
			.map(|j| {
				let (ch, i) = (&me.channels[j / n], j % n);
				let k = list[i];
				if let Some(Some(w)) = ch.work.get(k) {
					return (k, pack(ch.format, w));
				}
				let mut px = vec![Vec4::ZERO; AREA];
				ch.before.load(ch.format, k % cols, k / cols, &mut px);
				if let Some(cover) = &me.cover[k] {
					let tint = me.tint[k].as_ref().filter(|_| ch.hue);
					for (j, (p, c)) in px.iter_mut().zip(cover.iter()).enumerate() {
						if *c <= 0.0 {
							continue;
						}
						*p = match set.brush {
							What::Erase if ch.format == Format::Mask => *p * Vec3::splat(1.0 - c).extend(1.0),
							What::Erase => p.xyz().extend(p.w * (1.0 - c)),
							What::Clone => {
								let q = from.get(i).and_then(|f| f.as_ref()).map_or(Vec2::NAN, |f| f[j]);
								if q.is_nan() {
									continue;
								}
								let shown = |x: usize, y: usize| match &me.ground {
									Ground::Surface(t) => t.tri[x + y * t.w] != NONE,
									Ground::Flat(..) => true,
								};
								match ch.sample(cols, size, q, shown) {
									Some(s) if set.blend == BlendMode::Normal => thin(thick(*p).lerp(s, *c)),
									Some(s) => { let s = thin(s); over(*p, s.xyz(), s.w * c, set.blend, set.lock_alpha) }
									None => continue,
								}
							}
							_ => over(*p, tint.map_or(ch.color.xyz(), |t| t[j]), c * ch.color.w, set.blend, set.lock_alpha),
						};
					}
				}
				(k, pack(ch.format, &px))
			})
			.collect();
		let mut out: Vec<Vec<(usize, Vec<u8>)>> = (0..self.channels.len()).rev().map(|c| all.split_off(c * n)).collect();
		out.reverse();
		out
	}
	/// Pixels as they are now, at a place on the surface.
	pub fn pick(&self, p: Vec3) -> Option<Vec<Vec4>> {
		let q = match &self.ground {
			Ground::Surface(t) => {
				let h = self.tris().nearest(p, f32::MAX)?;
				let u = &t.uv[h.tri as usize];
				u[0] * h.w.x + u[1] * h.w.y + u[2] * h.w.z
			}
			g => g.unflat(p),
		};
		let (w, h) = self.ground.size();
		let (x, y) = ((q.x.max(0.0) as usize).min(w - 1), (q.y.max(0.0) as usize).min(h - 1));
		Some(self.channels.iter().map(|c| c.now(self.ground.cols(), x, y)).collect())
	}
	/// Pixels that hang together with the one at `p` and whose colour is no farther from its own than `tolerance`, over
	/// seams too.
	/// `grow` is the number of pixels it goes on under what encloses it.
	pub fn alike(&self, p: Vec3, tolerance: f32, grow: u32) -> Option<Vec<Option<Box<[bool]>>>> {
		let (w, h) = self.ground.size();
		let cols = self.ground.cols();
		let start = match &self.ground {
			Ground::Surface(t) => {
				let h = self.tris().nearest(p, f32::MAX)?;
				let u = &t.uv[h.tri as usize];
				u[0] * h.w.x + u[1] * h.w.y + u[2] * h.w.z
			}
			g => g.unflat(p),
		};
		let start = ((start.x.max(0.0) as usize).min(w - 1), (start.y.max(0.0) as usize).min(h - 1));
		let want: Vec<Vec4> = self.channels.iter().map(|c| thick(c.now(cols, start.0, start.1))).collect();
		let like = |x: usize, y: usize| self.channels.iter().zip(&want).all(|(c, w)| (thick(c.now(cols, x, y)) - *w).abs().max_element() <= tolerance + 1e-6);
		let mut seen = vec![false; w * h];
		let mut out: Vec<Option<Box<[bool]>>> = (0..self.dirty.len()).map(|_| None).collect();
		let mut stack = vec![start];
		// the first pixels that are different, for growing
		let mut rim: Vec<(usize, usize)> = Vec::new();
		let mut round = 0;
		seen[start.0 + start.1 * w] = true;
		loop {
			let Some((x, y)) = stack.pop() else {
				if round == grow || rim.is_empty() {
					break;
				}
				round += 1;
				stack = std::mem::take(&mut rim);
				continue;
			};
			out[x / SIDE + y / SIDE * cols].get_or_insert_with(|| vec![false; AREA].into())[x % SIDE + y % SIDE * SIDE] = true;
			let own = match &self.ground {
				Ground::Surface(t) => t.tri[x + y * w],
				_ => 0,
			};
			let mut go = |a: usize, b: usize, stack: &mut Vec<(usize, usize)>| {
				if !std::mem::replace(&mut seen[a + b * w], true) {
					if round == 0 && like(a, b) {
						stack.push((a, b));
					} else if grow > 0 {
						rim.push((a, b));
					}
				}
			};
			for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
				let (a, b) = (x as i64 + dx, y as i64 + dy);
				let inside = a >= 0 && b >= 0 && a < w as i64 && b < h as i64;
				match &self.ground {
					Ground::Flat(..) => {
						if inside {
							go(a as usize, b as usize, &mut stack);
						}
					}
					Ground::Surface(t) => {
						let place = |tri: u32, c: Vec3| { let r = &t.pos[tri as usize]; r[0] * c.x + r[1] * c.y + r[2] * c.z };
						let q = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
						let u = &t.uv[own as usize];
						let c = weights(u, q);
						let from = place(own, c);
						let (ax, ay) = self.along(own);
						let step = ax * dx as f32 + ay * dy as f32;
						// the margins of two islands may touch in the picture while they lie far apart on the surface
						let other = if inside { t.tri[a as usize + b as usize * w] } else { NONE };
						let near = other != NONE && place(other, t.weights_at(other, a as usize, b as usize)).distance_squared(from) <= (step.length_squared() * 9.0).max(self.pixel * self.pixel * 9.0);
						if near {
							go(a as usize, b as usize, &mut stack);
						}
						// the edge of an island: carry on where the surface does
						let beside = (u[0] * c.x + u[1] * c.y + u[2] * c.z).distance_squared(q) > 0.0;
						if beside || !near {
							let to = from + step * 1.5;
							if let Some(h) = self.tris().nearest(to, self.pixel * 8.0) {
								let u = &t.uv[h.tri as usize];
								let q = u[0] * h.w.x + u[1] * h.w.y + u[2] * h.w.z;
								go((q.x.max(0.0) as usize).min(w - 1), (q.y.max(0.0) as usize).min(t.h - 1), &mut stack);
							}
						}
					}
				}
			}
		}
		Some(out)
	}
	pub fn is_dirty(&self) -> bool {
		self.dirty.iter().any(|d| *d)
	}
}
