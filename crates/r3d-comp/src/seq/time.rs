//! Which frame of its source a strip shows at a moment: offset, speed, changes of speed.
use r3d_core::{FCurve, RetimeKey, Strip};
use std::sync::Arc;

#[derive(Clone, Debug, Default)]
pub struct Timing {
	offset: f64,
	speed: f64,
	keys: Vec<RetimeKey>,
	/// place in the source at every whole frame, when the speed itself is animated
	table: Option<Arc<Vec<f64>>>,
}
impl Timing {
	pub fn new(s: &Strip) -> Timing {
		let mut keys = s.retime.clone();
		keys.sort_by(|a, b| a.at.total_cmp(&b.at));
		keys.dedup_by(|b, a| (b.at - a.at).abs() < 1e-6);
		Timing { offset: s.offset, speed: s.speed, keys, table: None }
	}
	/// The speed follows a curve: what has gone by is its integral.
	pub fn animated(s: &Strip, c: &FCurve) -> Timing {
		let n = (s.length.ceil().clamp(1.0, 1e6)) as usize + 1;
		let mut at = s.offset;
		let v = |i: usize| r3d_anim::curve::eval(c, s.start + i as f64);
		let table = (0..=n)
			.map(|i| {
				let now = at;
				at += (v(i) + v(i + 1)) * 0.5;
				now
			})
			.collect();
		Timing { table: Some(Arc::new(table)), ..Timing::new(s) }
	}
	/// Frame of the source, `x` frames after the beginning of the strip. Goes on beyond both ends.
	pub fn at(&self, x: f64) -> f64 {
		if let Some(t) = &self.table {
			let i = (x.floor().max(0.0) as usize).min(t.len() - 2);
			return t[i] + (t[i + 1] - t[i]) * (x - i as f64);
		}
		let k = &self.keys;
		match k.len() {
			0 => return self.offset + x * self.speed,
			1 => return k[0].source + (x - k[0].at) * self.speed,
			_ => {}
		}
		let slope = |i: usize| (k[i + 1].source - k[i].source) / (k[i + 1].at - k[i].at);
		let i = k.partition_point(|k| k.at <= x).clamp(1, k.len() - 1) - 1;
		let line = k[i].source + (x - k[i].at) * slope(i);
		// round the corners off: a parabola between the two lines has their slopes at its ends
		for j in [i, i + 1] {
			if j == 0 || j + 1 >= k.len() {
				continue;
			}
			let e = k[j].ease.min((k[j].at - k[j - 1].at) * 0.5).min((k[j + 1].at - k[j].at) * 0.5);
			let d = x - k[j].at;
			if e > 1e-9 && d.abs() < e {
				let (a, b) = (slope(j - 1), slope(j));
				return k[j].source + d * a + (b - a) * (d + e).powi(2) / (4.0 * e);
			}
		}
		line
	}
	pub fn speed(&self, x: f64) -> f64 {
		(self.at(x + 0.005) - self.at(x - 0.005)) * 100.0
	}
	/// Same speed from beginning to end?
	pub fn even(&self) -> Option<f64> {
		(self.table.is_none() && self.keys.len() < 2).then_some(self.speed)
	}
	/// Number of the picture at `x` in a source with `rate` pictures per frame of the scene. A film that runs backwards
	/// has just left the picture before.
	pub fn picture(&self, x: f64, rate: f64) -> i64 {
		let p = self.at(x) * rate;
		if self.speed(x) < -1e-9 { (p - 1e-4).ceil() as i64 - 1 } else { (p + 1e-4).floor() as i64 }
	}
	/// Times at which something changes its speed, in frames after the beginning.
	pub fn corners(&self) -> impl Iterator<Item = f64> + '_ {
		self.keys.iter().flat_map(|k| [k.at - k.ease, k.at, k.at + k.ease])
	}
}

/// Move the retiming keys with the left edge of a strip: what it shows at a time stays.
pub fn cut_left(s: &mut Strip, by: f64) {
	if s.retime.is_empty() {
		s.offset += by * s.speed;
	} else {
		s.retime.iter_mut().for_each(|k| k.at -= by);
	}
	s.start += by;
	s.length -= by;
}

#[cfg(test)]
mod tests {
	use super::*;
	fn key(at: f64, source: f64, ease: f64) -> RetimeKey {
		RetimeKey { at, source, ease, ..Default::default() }
	}
	#[test]
	fn plain_and_backwards() {
		let t = Timing::new(&Strip { offset: 10.0, speed: 2.0, ..Default::default() });
		assert_eq!((t.at(0.0), t.at(5.0), t.picture(5.0, 0.8)), (10.0, 20.0, 16));
		// a hundred frames backwards: the last one first
		let t = Timing::new(&Strip { offset: 100.0, speed: -1.0, ..Default::default() });
		assert_eq!((t.picture(0.0, 1.0), t.picture(99.0, 1.0)), (99, 0));
	}
	#[test]
	fn keys_run_evenly_and_turn_gently() {
		let s = Strip { retime: vec![key(0.0, 0.0, 0.0), key(50.0, 50.0, 10.0), key(100.0, 200.0, 0.0)], ..Default::default() };
		let t = Timing::new(&s);
		assert_eq!((t.at(20.0), t.at(75.0), t.at(110.0)), (20.0, 125.0, 230.0));
		assert!((t.at(40.0) - 40.0).abs() < 1e-9 && (t.at(60.0) - 80.0).abs() < 1e-9);
		// no jump in speed anywhere
		let mut last = t.speed(1.0);
		for i in 1..990 {
			let v = t.speed(1.0 + i as f64 * 0.1);
			assert!((v - last).abs() < 0.021, "{i}: {last} {v}");
			last = v;
		}
	}
	#[test]
	fn cutting_keeps_the_picture() {
		for retime in [vec![], vec![key(0.0, 5.0, 0.0), key(30.0, 35.0, 4.0), key(60.0, 35.0, 0.0)]] {
			let a = Strip { start: 100.0, length: 80.0, offset: 5.0, speed: 1.5, retime, ..Default::default() };
			let mut b = a.clone();
			cut_left(&mut b, 25.0);
			let (ta, tb) = (Timing::new(&a), Timing::new(&b));
			for f in [125.0, 140.0, 170.0] {
				assert!((ta.at(f - a.start) - tb.at(f - b.start)).abs() < 1e-9);
			}
			assert_eq!(b.end(), a.end());
		}
	}
}
