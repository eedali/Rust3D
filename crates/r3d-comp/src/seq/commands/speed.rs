//! Speed: constant, changing, backwards, frozen. Fades.
use super::*;
use crate::seq::time::Timing;
use r3d_core::command::Drag;
use r3d_core::{FadeCurve, RetimeKey};

#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Speed {
	#[serde(flatten)]
	which: Which,
	/// 2 = twice as fast, 0.5 = slow motion, negative = backwards
	speed: f64,
	/// Last this many frames instead; the speed follows from it
	length: f64,
	/// Keep the length and show more or less of the source
	keep_length: bool,
	/// Everything after them moves along
	ripple: bool,
	/// Sounds keep their pitch
	keep_pitch: bool,
}
impl Default for Speed {
	fn default() -> Self {
		Speed { which: Which::default(), speed: 1.0, length: 0.0, keep_length: false, ripple: false, keep_pitch: true }
	}
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Retime {
	#[serde(flatten)]
	which: Which,
	/// First frame of the part; default: the beginning of the strip
	from: Option<f64>,
	/// Frame after the part; default: the end of the strip
	to: Option<f64>,
	/// Speed of the part: 2 = twice as fast, 0.5 = slow motion
	speed: f64,
	/// Frames over which the speed changes at both ends of the part
	ease: f64,
	/// Everything after the strips moves along
	ripple: bool,
}
impl Default for Retime {
	fn default() -> Self {
		Retime { which: Which::default(), from: None, to: None, speed: 1.0, ease: 0.0, ripple: false }
	}
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Freeze {
	#[serde(flatten)]
	which: Which,
	/// Picture that stays; default: the current frame
	frame: Option<f64>,
	/// Frames it stays
	length: f64,
	/// Everything after the strips moves along
	ripple: bool,
}
impl Default for Freeze {
	fn default() -> Self {
		Freeze { which: Which::default(), frame: None, length: 24.0, ripple: false }
	}
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct KeyMove {
	#[serde(flatten)]
	which: Which,
	/// Which retiming key, counted from 0
	key: usize,
	/// Frames to the right: what is before it gets slower, what is after it keeps its speed
	frames: f64,
	/// Everything after the strips moves along
	ripple: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct KeyAt {
	#[serde(flatten)]
	which: Which,
	/// Default: the current frame
	frame: Option<f64>,
	/// Remove the key next to the frame instead
	remove: bool,
	/// Remove all of them: one even speed again
	reset: bool,
}
#[derive(Clone, Copy, Deserialize, JsonSchema, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Ends {
	#[default]
	Both,
	In,
	Out,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Fade {
	#[serde(flatten)]
	which: Which,
	/// Frames until they are fully there; 0 = no fade
	fade_in: Option<f64>,
	/// Frames in which they vanish at the end
	fade_out: Option<f64>,
	/// Which ends 'frames' and 'to_frame' change
	ends: Ends,
	/// Make the fades so much longer
	frames: f64,
	/// Fade in until the current frame, or out from there
	to_frame: bool,
	/// linear, smooth, constant_power
	curve: String,
}

fn fits(q: &Strip) -> bool {
	timed(&q.kind)
}
/// The next strip on the channel that is not in `l`.
fn wall(b: &Board, i: usize, l: &[usize]) -> f64 {
	let s = &b.list[i];
	b.list.iter().enumerate().filter(|(j, o)| !l.contains(j) && o.channel == s.channel && o.meta == s.meta && o.start >= s.start + SAME).map(|x| x.1.start).fold(f64::INFINITY, f64::min)
}
/// New lengths are there: others move along, or strips stop at what comes next.
fn fit_in(b: &mut Board, l: &[usize], was: &[f64], ripple: bool) {
	if ripple {
		let mut by: Vec<(f64, f64)> = l.iter().zip(was).map(|(i, e)| (*e, b.list[*i].end() - e)).collect();
		by.sort_by(|x, y| y.0.total_cmp(&x.0));
		by.dedup_by(|x, y| (x.0 - y.0).abs() < SAME);
		let meta = b.list[l[0]].meta.clone();
		by.iter().for_each(|(at, by)| b.ripple(&meta, *at, *by, l));
	} else {
		for i in l {
			let w = wall(b, *i, l);
			let s = &mut b.list[*i];
			s.length = s.length.min((w - s.start).max(1.0));
		}
	}
}
fn set_speed(q: &mut Strip, speed: f64, keep: bool) {
	let t = Timing::new(q);
	let (a, z) = (t.at(0.0), t.at(q.length));
	let (lo, hi) = (a.min(z), a.max(z));
	// backwards from where it ended, forwards from where it began
	let back = speed < 0.0;
	q.offset = if back == (z < a) { a } else if back { hi } else { lo };
	q.speed = speed;
	q.retime.clear();
	if !keep && hi - lo > 1e-6 {
		q.length = ((hi - lo) / speed.abs()).round().max(1.0);
	}
}
/// Keys at both ends and at some places in between.
fn keys(q: &mut Strip, at: &[f64]) {
	let t = Timing::new(q);
	let mut l = q.retime.clone();
	for x in [0.0, q.length].iter().chain(at) {
		if !l.iter().any(|k| (k.at - x).abs() < 1e-3) {
			l.push(RetimeKey { at: *x, source: t.at(*x), ..Default::default() });
		}
	}
	l.sort_by(|a, b| a.at.total_cmp(&b.at));
	q.retime = l;
}

pub fn register(r: &mut Registry) {
	r.add::<Speed, _, _>("strip.speed", "Set Speed", "Play films, sounds, scenes and metas faster, slower or backwards. The same part of the source is shown, so they get shorter or longer.", |s, a| {
		if a.length <= 0.0 && a.speed.abs() < 1e-3 {
			bail!("a speed of 0 shows nothing but one picture; use strip.freeze");
		}
		let (mut b, mut l) = a.which.open(s)?;
		l.retain(|i| fits(&b.list[*i]));
		if l.is_empty() {
			bail!("only films, numbered pictures, sounds, scenes and metas have a speed");
		}
		let was: Vec<f64> = l.iter().map(|i| b.list[*i].end()).collect();
		for i in &l {
			let q = &mut b.list[*i];
			if a.length > 0.0 {
				let t = Timing::new(q);
				let (p, z) = (t.at(0.0), t.at(q.length));
				let v = (z - p) / a.length.round().max(1.0);
				q.length = a.length.round().max(1.0);
				(q.offset, q.speed) = (p, v);
				q.retime.clear();
			} else {
				set_speed(q, a.speed, a.keep_length);
			}
			q.keep_pitch = a.keep_pitch;
		}
		fit_in(&mut b, &l, &was, a.ripple);
		let d = done(&b, &l);
		b.finish(&mut s.doc);
		Ok(d)
	})
	.keys(&["sequencer:R"])
	.menu("Sequencer/Strip/Speed")
	.poll(has_strips);
	r.add::<Which, _, _>("strip.reverse", "Play Backwards", "Turn the direction round; the same part of the source stays.", |s, a| {
		let (mut b, mut l) = a.open(s)?;
		l.retain(|i| fits(&b.list[*i]));
		if l.is_empty() {
			bail!("only films, numbered pictures, sounds, scenes and metas can run backwards");
		}
		for i in &l {
			let q = &mut b.list[*i];
			if q.retime.is_empty() {
				q.offset += q.length * q.speed;
				q.speed = -q.speed;
			} else {
				keys(q, &[]);
				let n = q.length;
				q.retime.iter_mut().for_each(|k| k.at = n - k.at);
				q.retime.reverse();
				q.speed = -q.speed;
			}
		}
		let d = done(&b, &l);
		b.finish(&mut s.doc);
		Ok(d)
	})
	.menu("Sequencer/Strip/Speed")
	.poll(has_strips);
	r.add::<Retime, _, _>("strip.retime", "Speed Ramp", "Another speed for a part of strips, with a gradual change at both ends.", |s, a| {
		if a.speed.abs() < 1e-3 {
			bail!("a speed of 0 shows one picture forever; use strip.freeze");
		}
		let (mut b, mut l) = a.which.open(s)?;
		l.retain(|i| fits(&b.list[*i]));
		let was: Vec<f64> = l.iter().map(|i| b.list[*i].end()).collect();
		let mut n = Vec::new();
		for i in &l {
			let q = &mut b.list[*i];
			let (x, y) = ((a.from.unwrap_or(q.start) - q.start).clamp(0.0, q.length), (a.to.unwrap_or(q.end()) - q.start).clamp(0.0, q.length));
			if y - x < 0.5 {
				continue;
			}
			keys(q, &[x, y]);
			let at = |k: &RetimeKey, x: f64| (k.at - x).abs() < 1e-3;
			q.retime.retain(|k| !(k.at > x + 1e-3 && k.at < y - 1e-3));
			let (p, z) = (q.retime.iter().position(|k| at(k, x)).unwrap(), q.retime.iter().position(|k| at(k, y)).unwrap());
			let run = q.retime[z].source - q.retime[p].source;
			if run.abs() < 1e-6 {
				bail!("{} is frozen there; there is nothing to play faster", q.name);
			}
			let m = (run.abs() / a.speed.abs()).round().max(1.0);
			let by = m - (y - x);
			q.retime[z..].iter_mut().for_each(|k| k.at += by);
			(q.retime[p].ease, q.retime[z].ease) = (a.ease.max(0.0), a.ease.max(0.0));
			q.length += by;
			n.push(*i);
		}
		if n.is_empty() {
			bail!("no strip that has a speed shows there");
		}
		fit_in(&mut b, &l, &was, a.ripple);
		let d = done(&b, &n);
		b.finish(&mut s.doc);
		Ok(d)
	})
	.menu("Sequencer/Strip/Speed")
	.poll(has_strips);
	r.add::<Freeze, _, _>("strip.freeze", "Freeze Frame", "Let a picture stay for some time, then go on.", |s, a| {
		let f = a.frame.unwrap_or(now(s));
		let (mut b, mut l) = a.which.open(s)?;
		l.retain(|i| { let q = &b.list[*i]; fits(q) && f >= q.start && f < q.end() });
		if l.is_empty() {
			bail!("no film, sound, scene or meta of them shows at frame {f}");
		}
		let was: Vec<f64> = l.iter().map(|i| b.list[*i].end()).collect();
		let n = a.length.round().max(1.0);
		for i in &l {
			let q = &mut b.list[*i];
			let x = f - q.start;
			keys(q, &[x]);
			let k = q.retime.iter().position(|k| (k.at - x).abs() < 1e-3).unwrap();
			let mut m = q.retime[k].clone();
			q.retime[k..].iter_mut().for_each(|k| k.at += n);
			m.ease = 0.0;
			q.retime.insert(k, m);
			q.length += n;
		}
		fit_in(&mut b, &l, &was, a.ripple);
		let d = done(&b, &l);
		b.finish(&mut s.doc);
		Ok(d)
	})
	.keys(&["sequencer:Shift+F"])
	.menu("Sequencer/Strip/Speed")
	.poll(has_strips);
	r.add::<KeyAt, _, _>("strip.retime_key", "Retiming Key", "Add a key that divides strips into parts with speeds of their own, or remove keys.", |s, a| {
		let f = a.frame.unwrap_or(now(s));
		let (mut b, mut l) = a.which.open(s)?;
		l.retain(|i| { let q = &b.list[*i]; fits(q) && (a.reset || f >= q.start && f <= q.end()) });
		if l.is_empty() {
			bail!("no film, sound, scene or meta of them shows at frame {f}");
		}
		for i in &l {
			let q = &mut b.list[*i];
			if a.reset {
				let t = Timing::new(q);
				let v = (t.at(q.length) - t.at(0.0)) / q.length;
				(q.offset, q.speed) = (t.at(0.0), if v.abs() < 1e-3 { 1.0 } else { v });
				q.retime.clear();
			} else if a.remove {
				let Some(k) = (0..q.retime.len()).min_by(|x, y| (q.retime[*x].at + q.start - f).abs().total_cmp(&(q.retime[*y].at + q.start - f).abs())) else { continue };
				q.retime.remove(k);
			} else {
				keys(q, &[f - q.start]);
			}
		}
		let d = done(&b, &l);
		b.finish(&mut s.doc);
		Ok(d)
	})
	.keys(&["sequencer:I"])
	.menu("Sequencer/Strip/Speed")
	.poll(has_strips);
	r.add::<KeyMove, _, _>("strip.retime_move", "Move Retiming Key", "What is before the key gets slower or faster; what is after it moves along.", |s, a| {
		let (mut b, l) = a.which.open(s)?;
		let l: Vec<usize> = l.into_iter().filter(|i| a.key > 0 && a.key < b.list[*i].retime.len()).collect();
		if l.is_empty() {
			bail!("there is no retiming key {} that can move", a.key);
		}
		let was: Vec<f64> = l.iter().map(|i| b.list[*i].end()).collect();
		for i in &l {
			let q = &mut b.list[*i];
			let by = whole(a.frames).max(q.retime[a.key - 1].at + 1.0 - q.retime[a.key].at);
			q.retime[a.key..].iter_mut().for_each(|k| k.at += by);
			q.length = (q.length + by).max(1.0);
		}
		fit_in(&mut b, &l, &was, a.ripple);
		let d = done(&b, &l);
		b.finish(&mut s.doc);
		Ok(d)
	})
	.menu("Sequencer/Strip/Speed")
	.drag(Drag::Length("frames"))
	.poll(has_strips);
	r.add::<Fade, _, _>("strip.fade", "Fades", "Let pictures and sounds come and go gradually.", |s, a| {
		let c = match a.curve.as_str() {
			"" => None,
			n => Some(FadeCurve::from_name(n).ok_or_else(|| anyhow!("'{n}' is not one of linear, smooth, constant_power"))?),
		};
		let (mut b, l) = a.which.open(s)?;
		let f = now(s);
		for i in &l {
			let q = &mut b.list[*i];
			let (mut x, mut y) = (a.fade_in.unwrap_or(q.fade_in), a.fade_out.unwrap_or(q.fade_out));
			if a.ends != Ends::Out {
				x = if a.to_frame { f - q.start } else { x + a.frames };
			}
			if a.ends != Ends::In {
				y = if a.to_frame { q.end() - f } else { y + a.frames };
			}
			(q.fade_in, q.fade_out) = (whole(x.clamp(0.0, q.length)), whole(y.clamp(0.0, q.length)));
			q.fade_curve = c.unwrap_or(q.fade_curve);
		}
		let d = done(&b, &l);
		b.finish(&mut s.doc);
		Ok(d)
	})
	.menu("Sequencer/Strip")
	.drag(Drag::Length("frames"))
	.poll(has_strips);
}
