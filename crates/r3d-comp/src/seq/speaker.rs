//! Speakers: sounds that objects of the 3D scene make, heard from where the camera is. Loudness by distance and by the
//! cone of the speaker, both ears by the direction, pitch by the movement (Doppler).
use super::sound::{Pair, Track, grab, track};
use super::{note, sound_file};
use r3d_core::glam::{Mat4, Vec3};
use r3d_core::{Document, Id, Object, Scene, Sound};
use r3d_eval::{Evaluator, World, camera_at, visible_objects};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::path::Path;
use std::sync::Arc;

/// Half the time sound needs from one ear to the other, in seconds.
const EARS: f64 = 0.000_33;
/// Frames looked at together.
const MANY: i64 = 32;

struct Voice {
	object: Id<Object>,
	track: Arc<Track>,
	/// frames, in order
	starts: Vec<f64>,
	cyclic: bool,
	pitch: f64,
}
/// Where a speaker is at a frame, as the ear has it.
#[derive(Clone, Copy, Default)]
struct Heard {
	/// from the camera, in seconds
	far: f64,
	/// from -1 = left to 1 = right
	side: f64,
	gain: f64,
}
pub struct Speakers {
	doc: Document,
	eval: Evaluator,
	fps: f64,
	voices: Vec<Voice>,
	/// all speakers by frame
	kept: FxHashMap<i64, Vec<Heard>>,
	a: Vec<Pair>,
}
fn data(doc: &Document, o: Id<Object>) -> Option<&Sound> {
	doc.sounds.get(doc.objects.get(o)?.data_id::<Sound>()?)
}
fn list(doc: &Document, scene: Id<Scene>) -> impl Iterator<Item = (Id<Object>, &Sound)> {
	doc.scene_objects(scene).into_iter().filter_map(|o| Some((o, data(doc, o)?)))
}
/// Are there any in the active scene that could be heard?
pub fn any(doc: &Document) -> bool {
	!doc.sounds.is_empty() && list(doc, doc.scene).any(|(_, s)| !s.path.is_empty() && !s.starts.is_empty())
}
/// What the sound of the speakers depends on besides the strips.
pub fn stamp(doc: &Document) -> u64 {
	if any(doc) { doc.objects.stamp().max(doc.sounds.stamp()).max(doc.actions.stamp()).max(doc.cameras.stamp()) } else { 0 }
}
impl Speakers {
	pub fn new(doc: &Document, scene: Id<Scene>, base: Option<&Path>, problems: &mut Vec<String>) -> Option<Speakers> {
		let mut voices = Vec::new();
		for (object, s) in list(doc, scene).filter(|x| !x.1.starts.is_empty()) {
			match sound_file(&s.path, base).and_then(|p| track(&p)) {
				Ok(track) => {
					let mut starts: Vec<f64> = s.starts.iter().filter(|x| x.is_finite()).map(|x| *x as f64).collect();
					starts.sort_by(f64::total_cmp);
					voices.push(Voice { object, track, starts, cyclic: s.cyclic, pitch: s.pitch.clamp(0.01, 100.0) as f64 });
				}
				Err(e) => note(problems, format!("{}: {e:#}", doc.objects.get(object).map_or("", |o| &o.name))),
			}
		}
		if voices.is_empty() {
			return None;
		}
		let mut doc = doc.clone();
		doc.scene = scene;
		Some(Speakers { fps: doc.active_scene().fps.max(0.01), doc, eval: Evaluator::new(), voices, kept: Default::default(), a: Vec::new() })
	}
	fn look(&self, frame: i64) -> Vec<Heard> {
		let d = self.eval.at(&self.doc, frame as f64);
		let w = World::new(&d);
		let sc = d.active_scene();
		let shown = visible_objects(&d, true);
		let cam = camera_at(&d, frame as f64);
		let ear = d.objects.get(cam).map_or(Mat4::IDENTITY, |_| w.matrix(cam));
		let (x, p) = (ear.x_axis.truncate().normalize_or(Vec3::X), ear.w_axis.truncate());
		self.voices
			.iter()
			.map(|v| {
				let Some(s) = data(&d, v.object) else { return Heard::default() };
				let m = w.matrix(v.object);
				let to = m.w_axis.truncate() - p;
				let far = to.length();
				// by the angle, not by the share of the way: so everybody else does it
				let side = if far > 1e-6 { (to.dot(x) / far).clamp(-1.0, 1.0).asin() / std::f32::consts::FRAC_PI_2 } else { 0.0 };
				let on = !s.mute && shown.iter().any(|o| o.0 == v.object);
				// quieter with the distance
				let near = s.distance.max(1e-6);
				let r = far.clamp(near, s.max_distance.max(near));
				let mut gain = if on { s.volume.max(0.0) * near / (near + s.falloff.max(0.0) * (r - near)) } else { 0.0 };
				let (inner, outer) = (s.cone_inner * 0.5, (s.cone_outer * 0.5).max(s.cone_inner * 0.5));
				if inner < std::f32::consts::PI && far > 1e-6 {
					let turn = (-m.z_axis.truncate().normalize_or(Vec3::Z)).angle_between(-to);
					let k = if turn <= inner { 0.0 } else if turn >= outer { 1.0 } else { (turn - inner) / (outer - inner) };
					gain *= 1.0 + (s.cone_volume - 1.0) * k;
				}
				Heard { far: far as f64 / sc.speed_of_sound.max(1.0) as f64 * sc.doppler.max(0.0) as f64, side: side as f64, gain: gain as f64 }
			})
			.collect()
	}
	fn need(&mut self, frame: i64) {
		if self.kept.contains_key(&frame) {
			return;
		}
		if self.kept.len() > 4096 {
			self.kept.clear();
		}
		let a = frame.div_euclid(MANY) * MANY;
		let l: Vec<i64> = (a..a + MANY).filter(|f| !self.kept.contains_key(f)).collect();
		let v: Vec<_> = l.par_iter().map(|f| (*f, self.look(*f))).collect();
		self.kept.extend(v);
	}
	/// Between frames; distances run smoothly, or the pitch would jump at every frame.
	fn at(&mut self, voice: usize, t: f64) -> Heard {
		let i = t.floor();
		let (i, x) = (i as i64, t - i);
		(i - 1..=i + 2).for_each(|f| self.need(f));
		let h = |k: i64| self.kept[&(i + k)][voice];
		let (a, b, c, d) = (h(-1), h(0), h(1), h(2));
		let mix = |a: f64, b: f64| a + (b - a) * x;
		// Catmull-Rom
		let far = b.far + 0.5 * x * (c.far - a.far + x * (2.0 * a.far - 5.0 * b.far + 4.0 * c.far - d.far + x * (3.0 * (b.far - c.far) + d.far - a.far)));
		Heard { far, side: mix(b.side, c.side), gain: mix(b.gain, c.gain) }
	}
	/// Add what is heard from sample `from` of the scene on, counted from frame 0.
	pub(super) fn add(&mut self, from: i64, out: &mut [Pair], rate: u32, wait: bool, room: &mut Vec<Pair>) -> bool {
		let per = self.fps / rate as f64;
		let (t0, t1) = (from as f64 * per, (from + out.len() as i64) as f64 * per);
		let mut ok = true;
		let mut a = std::mem::take(&mut self.a);
		for i in 0..self.voices.len() {
			if t1 <= self.voices[i].starts[0] {
				continue;
			}
			let (h0, h1) = (self.at(i, t0), self.at(i, t1));
			if h0.gain <= 1e-6 && h1.gain <= 1e-6 {
				continue;
			}
			let v = &self.voices[i];
			let (track, pitch, cyclic) = (v.track.clone(), v.pitch * v.track.rate as f64, v.cyclic);
			let (have, done) = track.len();
			let long = if done { have as f64 } else { track.seconds() * track.rate as f64 };
			let starts: Vec<f64> = if cyclic { vec![v.starts[0]] } else { v.starts.iter().copied().filter(|s| *s < t1 && ((t0 - s) / self.fps - 1.0) * pitch < long).collect() };
			// as loud with both ears together wherever it comes from
			let ear = |h: Heard, left: bool| { let k = (1.0 + if left { -h.side } else { h.side }) * std::f64::consts::FRAC_PI_4; k.sin() * h.gain };
			let n = out.len();
			for s in starts {
				// it begins on its frame however far away it is; from then on the way counts
				let begin = self.at(i, s).far;
				for (e, left) in [(0, true), (1, false)] {
					let place = |t: f64, h: Heard| ((t - s) / self.fps - (h.far - begin) + if left { -EARS } else { EARS } * h.side) * pitch;
					let (p0, p1) = (place(t0, h0), place(t1, h1));
					let step = (p1 - p0) / n as f64;
					let (g0, g1) = (ear(h0, left), ear(h1, left));
					let mut round = |p: f64| {
						if step.abs() < 1e-6 || p.max(p + step * n as f64) < -16.0 || p.min(p + step * n as f64) > long + 16.0 {
							return;
						}
						a.clear();
						a.resize(n, [0.0; 2]);
						ok &= grab(&track, p, step, &mut a, wait, room);
						for (j, (o, x)) in out.iter_mut().zip(&a).enumerate() {
							let k = j as f64 / n as f64;
							o[e] += (x[0] + x[1]) * 0.5 * (g0 + (g1 - g0) * k) as f32;
						}
					};
					if cyclic && long >= 1.0 {
						// round and round; at the seam the end of one and the beginning of the next
						let turn = (p0 / long).floor();
						for k in -1..=1 {
							let r = turn + k as f64;
							if r >= 0.0 {
								round(p0 - r * long);
							}
						}
					} else {
						round(p0);
					}
				}
			}
		}
		self.a = a;
		ok
	}
}
