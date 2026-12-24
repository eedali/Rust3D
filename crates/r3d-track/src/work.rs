//! Tracks through a film: following those that are there, or finding points and following them all by itself.
use crate::clip::Clip;
use crate::follow::{Look, Pose};
use crate::gray::{Levels, corners, drift, up};
use anyhow::{Result, bail};
use glam::{Mat2, Vec2, Vec4};
use r3d_core::{Track, TrackMarker, TrackMatch, TrackModel};
use rayon::prelude::*;
use std::collections::BTreeMap;

/// Shares with y up, and pixels from the middle of the upper left one.
pub fn to_pixel(p: Vec2, size: Vec2) -> Vec2 {
	Vec2::new(p.x, 1.0 - p.y) * size - 0.5
}
pub fn to_share(p: Vec2, size: Vec2) -> Vec2 {
	let q = (p + 0.5) / size;
	Vec2::new(q.x, 1.0 - q.y)
}
fn pose(m: &TrackMarker, size: Vec2) -> Pose {
	Pose { at: to_pixel(m.at, size), shape: Mat2::from_cols(Vec2::new(m.shape.x, -m.shape.y), Vec2::new(-m.shape.z, m.shape.w)) }
}
fn marker(frame: i32, p: &Pose, size: Vec2) -> TrackMarker {
	let (x, y) = (p.shape.x_axis, p.shape.y_axis);
	TrackMarker { frame, at: to_share(p.at, size), shape: Vec4::new(x.x, -x.y, -y.x, y.y), key: false, off: false }
}
/// One point on its way.
struct Runner {
	/// place in the list of tracks
	i: usize,
	look: Option<Look>,
	last: Pose,
	speed: Vec2,
	half: f32,
	reach: f32,
	least: f32,
	model: TrackModel,
	previous: bool,
	new: Vec<TrackMarker>,
	alive: bool,
}
impl Runner {
	fn new(i: usize, t: &Track, last: Pose, look: Option<Look>) -> Runner {
		Runner { i, look, last, speed: Vec2::ZERO, half: (t.pattern * 0.5).max(2.5), reach: (t.search * 0.5).max(1.0), least: t.least, model: t.model, previous: t.compare == TrackMatch::Previous, new: Vec::new(), alive: true }
	}
	/// `drift`: how the whole picture has moved.
	fn step(&mut self, frame: i32, l: &Levels, drift: Vec2) {
		let Some(look) = &self.look else {
			self.alive = false;
			return;
		};
		let size = l.size();
		// where it goes on to; if it is not there, along with everything else, or where it was
		let mut tried: Vec<Vec2> = Vec::new();
		let mut r = None;
		for by in [self.speed, drift, Vec2::ZERO] {
			if r.is_some() || tried.iter().any(|t| t.distance(by) < 1.0) {
				continue;
			}
			r = look.find(l, &Pose { at: self.last.at + by, ..self.last }, self.reach, self.least);
			tried.push(by);
		}
		let edge = self.half * 0.5;
		let Some((p, _)) = r.filter(|(p, _)| p.at.min_element() > edge && (size - p.at).min_element() > edge) else {
			self.alive = false;
			return;
		};
		self.speed = p.at - self.last.at;
		self.last = p;
		self.new.push(marker(frame, &p, size));
		if self.previous {
			self.look = Look::new(l, &p, self.half, self.model);
		}
	}
}
/// Follow tracks from the picture `from`, where they must be, to the picture `to`, which may be before it. `on` hears
/// how much is done and can stop it. Returns how many pictures every one of them came along.
pub fn follow(clip: &Clip, tracks: &mut [Track], which: &[usize], from: i32, to: i32, on: &mut dyn FnMut(f64) -> bool) -> Result<Vec<i32>> {
	let to = to.clamp(1, clip.count);
	if !(1..=clip.count).contains(&from) {
		bail!("the film has no picture {from}; it has {}", clip.count);
	}
	let size = Vec2::new(clip.w as f32, clip.h as f32);
	let ahead = to >= from;
	// ---- what they look like: in the last picture where somebody put them, or in the first one of all
	let mut looks: BTreeMap<i32, Vec<(usize, Pose)>> = BTreeMap::new();
	let mut runners = Vec::new();
	for i in which {
		let t = &tracks[*i];
		let Some(m) = t.at(from) else { continue };
		let on = |m: &&TrackMarker| !m.off && if ahead { m.frame <= from } else { m.frame >= from };
		let key = if t.compare == TrackMatch::Previous { None } else if ahead { t.markers.iter().rev().filter(on).find(|m| m.key) } else { t.markers.iter().filter(on).find(|m| m.key) };
		let key = key.unwrap_or(m);
		looks.entry(key.frame).or_default().push((runners.len(), pose(key, size)));
		runners.push(Runner::new(*i, t, pose(m, size), None));
	}
	if runners.is_empty() {
		bail!("none of the tracks is seen in picture {from}; go to a picture in which they are");
	}
	let first: Vec<i32> = looks.keys().copied().collect();
	clip.each(&first, &mut |n, l| {
		let v: Vec<(usize, Option<Look>)> = looks[&n].par_iter().map(|(r, p)| (*r, Look::new(&l, p, runners[*r].half, runners[*r].model))).collect();
		v.into_iter().for_each(|(r, l)| runners[r].look = l);
		Ok(true)
	})?;
	// ---- and on
	let frames: Vec<i32> = if ahead { (from + 1..=to).collect() } else { (to..from).rev().collect() };
	let all = frames.len().max(1) as f64;
	let mut done = 0;
	let mut before: Option<Levels> = None;
	clip.each(&frames, &mut |n, l| {
		let by = before.as_ref().map_or(Vec2::ZERO, |b| drift(b, &l));
		let hand: Vec<Option<TrackMarker>> = runners.iter().map(|r| tracks[r.i].at(n).filter(|m| m.key).copied()).collect();
		runners.par_iter_mut().zip(&hand).filter(|r| r.0.alive).for_each(|(r, h)| match h {
			// somebody knew better: go on from there
			Some(m) => {
				(r.last, r.speed) = (pose(m, size), Vec2::ZERO);
				r.look = Look::new(&l, &r.last, r.half, r.model);
			}
			None => r.step(n, &l, by),
		});
		before = Some(l);
		done += 1;
		Ok(on(done as f64 / all) && runners.iter().any(|r| r.alive))
	})?;
	Ok(runners.into_iter().map(|r| { let n = r.new.len() as i32; let t = &mut tracks[r.i]; r.new.into_iter().for_each(|m| t.set(m)); n }).collect())
}

/// How points are found.
#[derive(Clone, Debug)]
pub struct Wish {
	/// how many at a time
	pub count: usize,
	/// smallest distance between two, in pixels; 0 = so that they fill the picture
	pub apart: f32,
	/// how much weaker than the strongest a corner may be
	pub least: f32,
	/// pixels at the edge that stay free
	pub margin: usize,
	/// settings of the new tracks
	pub like: Track,
}
/// Good points in a picture that are not near `taken`; pixels.
pub fn detect(l: &Levels, w: &Wish, most: usize, taken: &[Vec2]) -> Vec<Vec2> {
	let size = l.size();
	let apart = if w.apart > 0.0 { w.apart } else { (size.x * size.y / w.count.max(1) as f32).sqrt() * 0.65 };
	// very large pictures are searched in half their size
	let k = if size.x > 2600.0 { 1.min(l.0.len() - 1) } else { 0 };
	let z = 1.0 / (1 << k) as f32;
	let near: Vec<Vec2> = taken.iter().map(|p| crate::gray::down(*p, k)).collect();
	let mut v: Vec<Vec2> = corners(&l.0[k], ((w.margin as f32).max(w.like.pattern * 0.6) * z) as usize, apart * z, w.least, most, &near).into_iter().map(|p| up(p.0, k)).collect();
	v.truncate(most);
	v
}
/// Find points and follow them through a film; new ones take the place of those that are lost.
pub fn auto(clip: &Clip, from: i32, to: i32, w: &Wish, on: &mut dyn FnMut(f64) -> bool) -> Result<Vec<Track>> {
	let size = Vec2::new(clip.w as f32, clip.h as f32);
	let (from, to) = (from.clamp(1, clip.count), to.clamp(1, clip.count));
	let frames: Vec<i32> = (from..=to).collect();
	let mut tracks: Vec<Track> = Vec::new();
	let mut run: Vec<Runner> = Vec::new();
	let mut wait = 0;
	let all = frames.len().max(1) as f64;
	let mut before: Option<Levels> = None;
	clip.each(&frames, &mut |n, l| {
		let by = before.as_ref().map_or(Vec2::ZERO, |b| drift(b, &l));
		run.par_iter_mut().for_each(|r| r.step(n, &l, by));
		for r in run.extract_if(.., |r| !r.alive) {
			r.new.into_iter().for_each(|m| tracks[r.i].set(m));
		}
		// a point that runs into another one has nothing more to tell
		let mut at: Vec<Vec2> = Vec::new();
		let near = w.like.pattern * 0.3;
		run.iter_mut().for_each(|r| if at.iter().any(|q| q.distance(r.last.at) < near) { r.alive = false } else { at.push(r.last.at) });
		wait -= 1;
		if n < to && (wait <= 0 && run.len() < w.count || run.len() * 10 < w.count * 7 && wait <= 3) {
			wait = 6;
			let new = detect(&l, w, w.count.saturating_sub(run.len()), &at);
			let more: Vec<(Track, Runner)> = new.par_iter().filter_map(|p| {
				let p = Pose { at: *p, shape: Mat2::IDENTITY };
				let mut t = w.like.clone();
				t.set(TrackMarker { key: true, ..marker(n, &p, size) });
				let look = Look::new(&l, &p, t.pattern * 0.5, t.model)?;
				Some((t.clone(), Runner::new(0, &t, p, Some(look))))
			}).collect();
			for (t, mut r) in more {
				r.i = tracks.len();
				tracks.push(t);
				run.push(r);
			}
		}
		before = Some(l);
		Ok(on((n - from + 1) as f64 / all))
	})?;
	for r in run {
		r.new.into_iter().for_each(|m| tracks[r.i].set(m));
	}
	Ok(tracks)
}
