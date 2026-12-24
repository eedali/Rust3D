//! Holding a shaking film still. How the whole picture moves is read from many points at once, the way of the camera is
//! smoothed, and the difference is what every picture has to be moved by.
use crate::clip::Clip;
use crate::follow::{Look, Pose};
use crate::gray::{Levels, drift};
use crate::work::{Wish, detect};
use anyhow::Result;
use glam::{DMat2, DVec2, Mat2, Vec2};
use r3d_core::{Track, TrackModel};
use rayon::prelude::*;

/// How a picture lies against the first one: about the middle, in pixels, y down. `p -> turn(angle) * exp(grow) * p + by`
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Lie {
	pub by: DVec2,
	pub angle: f64,
	pub grow: f64,
}
impl Lie {
	fn m(&self) -> DMat2 {
		DMat2::from_angle(self.angle) * self.grow.exp()
	}
	pub fn on(&self, p: DVec2) -> DVec2 {
		self.m() * p + self.by
	}
	/// First `b`, then this one.
	pub fn after(&self, b: &Lie) -> Lie {
		Lie { by: self.on(b.by), angle: self.angle + b.angle, grow: self.grow + b.grow }
	}
	pub fn back(&self) -> Lie {
		let i = Lie { by: DVec2::ZERO, angle: -self.angle, grow: -self.grow };
		Lie { by: -i.on(self.by), ..i }
	}
	fn mix(&self, k: f64) -> Lie {
		Lie { by: self.by * k, angle: self.angle * k, grow: self.grow * k }
	}
}
/// The movement, turn and growth that takes the first of every pair to the second in the mean.
fn fit(l: &[(DVec2, DVec2)], weight: &dyn Fn(DVec2, DVec2) -> f64) -> Lie {
	let w: Vec<f64> = l.iter().map(|(p, q)| weight(*p, *q)).collect();
	let n = w.iter().sum::<f64>().max(1e-12);
	let (a, b) = l.iter().zip(&w).fold((DVec2::ZERO, DVec2::ZERO), |s, (p, w)| (s.0 + p.0 * *w, s.1 + p.1 * *w));
	let (a, b) = (a / n, b / n);
	let (mut re, mut im, mut len) = (0.0, 0.0, 0.0);
	for ((p, q), w) in l.iter().zip(&w) {
		let (p, q) = (*p - a, *q - b);
		re += p.dot(q) * w;
		im += p.perp_dot(q) * w;
		len += p.length_squared() * w;
	}
	let k = Lie { by: DVec2::ZERO, angle: im.atan2(re), grow: if len > 0.0 { ((re * re + im * im).sqrt() / len).max(1e-6).ln() } else { 0.0 } };
	Lie { by: b - k.on(a), ..k }
}
/// The one that most pairs agree with: whatever moves by itself does not count. None when there is no such thing.
fn agree(l: &[(DVec2, DVec2)], limit: f64) -> Option<(Lie, usize)> {
	if l.len() < 3 {
		return None;
	}
	let mut seed = 9u64;
	let mut roll = |n: usize| { seed = seed.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f); ((seed >> 33) as usize) % n };
	let count = |k: &Lie, limit: f64| l.iter().filter(|(p, q)| k.on(*p).distance_squared(*q) < limit * limit).count();
	let mut best = (0, Lie::default());
	for _ in 0..200 {
		let (i, j) = (roll(l.len()), roll(l.len()));
		if i == j || l[i].0.distance(l[j].0) < 20.0 {
			continue;
		}
		let k = fit(&[l[i], l[j]], &|_, _| 1.0);
		let n = count(&k, limit);
		if n > best.0 {
			best = (n, k);
		}
	}
	if best.0 < 3 {
		return None;
	}
	// all of them count, the less the worse they fit: who is just inside and who is not must not make a difference
	let mut k = best.1;
	for _ in 0..8 {
		k = fit(l, &|p, q| (1.0 + k.on(p).distance_squared(q) / (limit * limit)).powi(-2));
	}
	Some((k, count(&k, limit)))
}
/// How every one of these pictures lies against the first. They are films as a rule, so the next is much like the last.
pub fn path(clip: &Clip, frames: &[i32], on: &mut dyn FnMut(f64) -> bool) -> Result<Vec<Lie>> {
	let mid = DVec2::new(clip.w as f64 - 1.0, clip.h as f64 - 1.0) * 0.5;
	let wish = Wish { count: 140, apart: 0.0, least: 0.002, margin: (clip.h / 30).max(8), like: Track { pattern: (clip.h as f32 / 25.0).clamp(21.0, 61.0), ..Default::default() } };
	let half = wish.like.pattern * 0.5;
	// what the whole picture does is known roughly before any point is looked for
	let reach = (clip.w as f32 / 60.0).max(12.0);
	// a turned wide lens moves the edges of the picture further than its middle; that much may differ
	let bend = (clip.w as f64 / 200.0).max(2.0);
	struct Base {
		at: Lie,
		points: Vec<(Look, Pose, DVec2)>,
	}
	let begin = |l: &Levels, at: Lie| Base { at, points: detect(l, &wish, wish.count, &[]).into_par_iter().filter_map(|p| { let q = Pose { at: p, shape: Mat2::IDENTITY }; Some((Look::new(l, &q, half, TrackModel::LocationRotationScale)?, q, p.as_dvec2() - mid)) }).collect() };
	let mut out: Vec<Lie> = Vec::with_capacity(frames.len());
	let mut base: Option<Base> = None;
	let mut before: Option<Levels> = None;
	let all = frames.len().max(1) as f64;
	clip.each(frames, &mut |_, l| {
		let Some(b) = &mut base else {
			base = Some(begin(&l, Lie::default()));
			out.push(Lie::default());
			before = Some(l);
			return Ok(true);
		};
		let speed = before.as_ref().map_or(Vec2::ZERO, |b| drift(b, &l));
		let found: Vec<Option<Pose>> = b.points.par_iter().map(|(look, p, _)| look.find(&l, &Pose { at: p.at + speed, ..*p }, reach, 0.7).map(|r| r.0)).collect();
		let pairs: Vec<(DVec2, DVec2)> = b.points.iter().zip(&found).filter_map(|(p, f)| Some((p.2, f.as_ref()?.at.as_dvec2() - mid))).collect();
		let last = *out.last().unwrap();
		let now = match agree(&pairs, bend) {
			Some((k, n)) if n * 4 >= pairs.len() => k.after(&b.at),
			// nothing to hold on to: as before
			_ => last,
		};
		out.push(now);
		// what is seen here, for the next one; where it is lost, where it should be
		let rel = now.after(&b.at.back());
		b.points.iter_mut().zip(found).for_each(|(p, f)| p.1 = f.unwrap_or(Pose { at: (rel.on(p.2) + mid).as_vec2(), shape: p.1.shape }));
		if pairs.len() * 2 < b.points.len() || pairs.len() < 30 {
			base = Some(begin(&l, now));
		}
		before = Some(l);
		Ok(on(out.len() as f64 / all))
	})?;
	Ok(out)
}
#[derive(Clone, Copy, Debug)]
pub struct Calm {
	/// pictures within which everything shaky goes; 0 = the camera stands still from beginning to end
	pub smooth: f64,
	pub turn: bool,
	pub grow: bool,
	/// enlarge so far that no edge is seen, but not more than this; the shaking comes back a little where it is not
	/// enough. 1 = the edges are seen
	pub most: f64,
	/// place in the list that stays where it is, when the camera stands still
	pub hold: usize,
}
/// What every picture has to be moved by, and how much all of them have to be enlarged. `size` in pixels.
pub fn calm(path: &[Lie], size: DVec2, c: &Calm) -> (Vec<Lie>, f64) {
	let n = path.len();
	let part = |l: &Lie| Lie { by: l.by, angle: if c.turn { l.angle } else { 0.0 }, grow: if c.grow { l.grow } else { 0.0 } };
	let goal: Vec<Lie> = if c.smooth <= 0.0 {
		vec![path[c.hold.min(n - 1)]; n]
	} else {
		let r = (c.smooth * 3.0).ceil() as i64;
		let w: Vec<f64> = (-r..=r).map(|i| (-(i as f64 / c.smooth).powi(2) * 0.5).exp()).collect();
		(0..n as i64).map(|i| {
			let mut s = (Lie::default(), 0.0);
			for (k, w) in w.iter().enumerate() {
				// beyond the ends the way goes on as it came, seen in a mirror
				let j = i + k as i64 - r;
				let l = if j < 0 || j >= n as i64 {
					let e = if j < 0 { 0 } else { n as i64 - 1 };
					let (e, m) = (path[e as usize], path[(2 * e - j).clamp(0, n as i64 - 1) as usize]);
					Lie { by: e.by * 2.0 - m.by, angle: e.angle * 2.0 - m.angle, grow: e.grow * 2.0 - m.grow }
				} else {
					path[j as usize]
				};
				s = (Lie { by: s.0.by + l.by * *w, angle: s.0.angle + l.angle * w, grow: s.0.grow + l.grow * w }, s.1 + w);
			}
			s.0.mix(1.0 / s.1)
		}).collect()
	};
	// what is left out of turn and growth stays in: only the middle is held
	let fix: Vec<Lie> = path.iter().zip(&goal).map(|(p, g)| {
		let whole = g.after(&p.back());
		if c.turn && c.grow { whole } else { let k = Lie { by: DVec2::ZERO, ..part(&whole) }; Lie { by: g.by - k.on(p.by), ..k } }
	}).collect();
	let half = size * 0.5;
	let need = |l: &Lie| {
		let i = l.back();
		let (m, free) = (i.m(), half - i.by.abs());
		let far = m.x_axis.abs() * half.x + m.y_axis.abs() * half.y;
		if free.min_element() <= 0.0 { f64::MAX } else { (far / free).max_element().max(1.0) }
	};
	if c.most <= 1.0 {
		return (fix, 1.0);
	}
	// where it would have to grow too much, less is taken away, the same share everywhere: the way stays smooth
	let zoom = |k: f64| fix.iter().map(|l| need(&l.mix(k))).fold(1.0, f64::max);
	let mut k = 1.0;
	if zoom(1.0) > c.most {
		let (mut a, mut b) = (0.0, 1.0);
		for _ in 0..30 {
			let m = (a + b) * 0.5;
			if zoom(m) > c.most { b = m } else { a = m }
		}
		k = a;
	}
	(fix.iter().map(|l| l.mix(k)).collect(), zoom(k))
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn lies_add_up() {
		let a = Lie { by: DVec2::new(3.0, -2.0), angle: 0.2, grow: 0.1 };
		let b = Lie { by: DVec2::new(-1.0, 5.0), angle: -0.5, grow: 0.03 };
		let p = DVec2::new(10.0, 20.0);
		assert!(a.after(&b).on(p).distance(a.on(b.on(p))) < 1e-9 && a.back().on(a.on(p)).distance(p) < 1e-9);
		let l: Vec<_> = (0..20).map(|i| { let q = DVec2::new((i * 37 % 100) as f64, (i * 53 % 90) as f64); (q, if i % 4 == 0 { q + DVec2::new(30.0, i as f64) } else { a.on(q) }) }).collect();
		let (k, n) = agree(&l, 0.5).unwrap();
		assert!(n == 15 && k.on(p).distance(a.on(p)) < 0.01);
	}
	#[test]
	fn shaking_goes_and_the_way_stays() {
		let size = DVec2::new(1920.0, 1080.0);
		let shake = |i: usize| DVec2::new(((i * 7919) % 41) as f64 - 20.0, ((i * 104729) % 31) as f64 - 15.0);
		let path: Vec<Lie> = (0..120).map(|i| Lie { by: DVec2::new(i as f64 * 6.0, 0.0) + shake(i), angle: ((i * 31) % 7) as f64 * 0.002, grow: 0.0 }).collect();
		let (fix, zoom) = calm(&path, size, &Calm { smooth: 12.0, turn: true, grow: false, most: 1.3, hold: 0 });
		let jump = |l: &[DVec2]| l.windows(3).map(|w| (w[0] - w[1] * 2.0 + w[2]).length()).sum::<f64>() / l.len() as f64;
		let now: Vec<DVec2> = path.iter().zip(&fix).map(|(p, f)| f.after(p).by).collect();
		let before: Vec<DVec2> = path.iter().map(|p| p.by).collect();
		println!("{} -> {}, zoom {zoom}, {} {}", jump(&before), jump(&now), now[20], now[100]);
		assert!(jump(&now) < jump(&before) * 0.05 && (now[100].x - now[20].x - 480.0).abs() < 25.0 && zoom > 1.01 && zoom < 1.12);
		// every corner of the final picture lies inside
		for f in &fix {
			for c in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
				let q = f.back().on(DVec2::from(c) * size * 0.5 / zoom);
				assert!(q.x.abs() <= 960.001 && q.y.abs() <= 540.001);
			}
		}
		let (fix, zoom) = calm(&path, size, &Calm { smooth: 0.0, turn: true, grow: true, most: 1.0, hold: 5 });
		assert!(zoom == 1.0 && path.iter().zip(&fix).all(|(p, f)| f.after(p).by.distance(path[5].by) < 1e-9));
		let (_, zoom) = calm(&path, size, &Calm { smooth: 0.0, turn: true, grow: true, most: 1.2, hold: 0 });
		assert!(zoom <= 1.2 && zoom > 1.15);
	}
}
