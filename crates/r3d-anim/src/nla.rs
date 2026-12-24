//! Layered animation: strips of actions on tracks, from bottom to top, with the active action above them.
use crate::curve;
use r3d_core::glam::DQuat;
use r3d_core::reflect::{split, walk};
use r3d_core::{Action, AnimData, DataKind, DataRef, Document, FCurve, NlaBlend, NlaExtend, NlaKind, NlaStrip, Object, PoseBone, Reflect};
use rustc_hash::FxHashMap;
use std::sync::Arc;

/// Frame inside the action that a strip shows at timeline frame `t` (held at its ends).
pub fn to_action(s: &NlaStrip, t: f64) -> f64 {
	let len = (s.action_end - s.action_start).max(1e-9);
	let u = ((t.clamp(s.start, s.end) - s.start) / s.scale.max(1e-9)).max(0.0);
	let k = (u / len).floor().min((s.repeat - 1e-9).floor()).max(0.0);
	let mut x = u - k * len;
	if s.reversed {
		x = len - x;
	}
	s.action_start + x
}
/// Timeline frame at which the first repetition of a strip shows frame `f` of its action. Works beyond the ends too, so
/// that keys can be put there in tweak mode.
pub fn to_timeline(s: &NlaStrip, f: f64) -> f64 {
	let x = if s.reversed { s.action_end - f } else { f - s.action_start };
	s.start + x * s.scale
}
/// Inverse of `to_timeline`.
pub fn from_timeline(s: &NlaStrip, t: f64) -> f64 {
	let inside = t >= s.start && t <= s.end;
	if inside {
		return to_action(s, t);
	}
	let x = (t - s.start) / s.scale.max(1e-9);
	if s.reversed { s.action_end - x } else { s.action_start + x }
}
/// Length on the timeline that the action, scale and repetitions ask for.
pub fn natural_length(s: &NlaStrip) -> f64 {
	(s.action_end - s.action_start).max(0.0) * s.scale * s.repeat
}
/// Time inside a cyclic action.
pub fn wrap(a: &Action, t: f64) -> f64 {
	if !a.cyclic {
		return t;
	}
	match a.range() {
		Some((x, y)) if y > x => x + (t - x).rem_euclid(y - x),
		_ => t,
	}
}
/// The strip that is being tweaked: track and strip number.
pub fn tweaked(a: &AnimData) -> Option<(usize, usize)> {
	let w = a.tweak.as_ref()?;
	let t = a.nla.iter().position(|t| t.name == w.track)?;
	Some((t, a.nla[t].strips.iter().position(|s| s.name == w.strip)?))
}
/// From the timeline to the frames of the active action.
pub fn action_frame(a: &AnimData, t: f64) -> f64 {
	tweaked(a).map_or(t, |(i, k)| from_timeline(&a.nla[i].strips[k], t))
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
	Plain,
	Scale,
	/// quaternion number and component
	Quat(u32, u8),
}
struct Clip {
	s: NlaStrip,
	action: Option<Arc<Action>>,
	/// channel of every curve
	map: Vec<u32>,
	kids: Vec<Clip>,
}
/// All tracks of one datablock, ready to be evaluated.
pub struct Mix {
	pub paths: Vec<String>,
	kinds: Vec<Kind>,
	/// value without animation; NaN = unknown
	base: Vec<f64>,
	quats: Vec<[u32; 4]>,
	tracks: Vec<Vec<Clip>>,
	top: Option<Clip>,
}

/// What a property is before anything animates it. The document cannot tell: it holds the values of the present frame.
pub fn default_value(of: DataRef, path: &[String]) -> Option<f64> {
	fn at(b: &dyn Reflect, p: &[String]) -> Option<f64> {
		walk(b, p).ok()?.value().as_f64()
	}
	if path.first().is_some_and(|p| p == "pose") && path.len() > 2 {
		return at(&PoseBone::default(), &path[2..]);
	}
	if path.first().is_some_and(|p| p == "shape_keys") {
		return (path.last()? == "value").then_some(0.0);
	}
	match of.kind {
		DataKind::Object => at(&Object::default(), path),
		DataKind::Light => at(&r3d_core::Light::default(), path),
		DataKind::Camera => at(&r3d_core::Camera::default(), path),
		DataKind::Scene => at(&r3d_core::Scene::default(), path),
		DataKind::World => at(&r3d_core::World::default(), path),
		DataKind::Curve => at(&r3d_core::Curve::default(), path),
		DataKind::Material => at(&r3d_core::Material::default(), path),
		DataKind::Mesh => at(&r3d_core::Mesh::default(), path),
		_ => None,
	}
}

struct Channels<'a> {
	of: DataRef,
	mix: Mix,
	seen: FxHashMap<String, u32>,
	doc: &'a Document,
}
impl Channels<'_> {
	fn get(&mut self, path: &str) -> u32 {
		if let Some(i) = self.seen.get(path) {
			return *i;
		}
		let (head, last) = path.rsplit_once('/').unwrap_or(("", path));
		let field = head.rsplit('/').next().unwrap_or("");
		if field == "rotation_quaternion"
			&& let Some(c) = ["0", "1", "2", "3"].iter().position(|x| *x == last)
		{
			// blending needs all four parts
			let q = self.mix.quats.len() as u32;
			let all = [0u8, 1, 2, 3].map(|i| self.push(format!("{head}/{i}"), Kind::Quat(q, i)));
			self.mix.quats.push(all);
			return all[c];
		}
		self.push(path.to_string(), if field == "scale" || field == "delta_scale" { Kind::Scale } else { Kind::Plain })
	}
	fn push(&mut self, p: String, k: Kind) -> u32 {
		let i = self.mix.paths.len() as u32;
		self.mix.base.push(default_value(self.of, &split(&p)).unwrap_or(f64::NAN));
		self.mix.kinds.push(k);
		self.seen.insert(p.clone(), i);
		self.mix.paths.push(p);
		i
	}
	fn clip(&mut self, s: &NlaStrip) -> Clip {
		let action = (s.kind == NlaKind::Clip).then(|| self.doc.actions.arc(s.action)).flatten();
		let map = action.as_ref().map(|a| a.curves.iter().map(|c| if c.mute { u32::MAX } else { self.get(&c.path) }).collect()).unwrap_or_default();
		let mut kids: Vec<Clip> = s.strips.iter().filter(|x| !x.mute).map(|x| self.clip(x)).collect();
		kids.sort_by(|a, b| a.s.start.total_cmp(&b.s.start));
		Clip { s: NlaStrip { strips: Vec::new(), ..s.clone() }, action, map, kids }
	}
}

impl Mix {
	pub fn new(doc: &Document, of: DataRef, a: &AnimData) -> Mix {
		let mut c = Channels { of, doc, seen: FxHashMap::default(), mix: Mix { paths: Vec::new(), kinds: Vec::new(), base: Vec::new(), quats: Vec::new(), tracks: Vec::new(), top: None } };
		let solo = a.nla.iter().any(|t| t.solo);
		let tweak = tweaked(a);
		for (i, t) in a.nla.iter().enumerate() {
			if t.mute || (solo && !t.solo) || tweak.is_some_and(|w| i > w.0) {
				continue;
			}
			let mut l: Vec<Clip> = t.strips.iter().filter(|s| !s.mute).map(|s| c.clip(s)).collect();
			l.sort_by(|a, b| a.s.start.total_cmp(&b.s.start));
			c.mix.tracks.push(l);
		}
		if tweak.is_none() && !solo && doc.actions.get(a.action).is_some() {
			c.mix.top = Some(c.clip(&NlaStrip { action: a.action, ..Default::default() }));
		}
		c.mix
	}
	/// Values of all channels; NaN where nothing has a say.
	pub fn eval(&self, t: f64) -> Vec<f64> {
		let mut v = self.base.clone();
		let mut set = vec![false; v.len()];
		for l in &self.tracks {
			self.track(l, t, 1.0, &mut v, &mut set);
		}
		if let Some(c) = &self.top {
			let a = c.action.as_ref().unwrap();
			self.layer(a, &c.map, wrap(a, t), 1.0, NlaBlend::Replace, &mut v, &mut set);
		}
		// nothing plays here now: the property keeps what it has
		v.iter_mut().zip(set).filter(|x| !x.1).for_each(|x| *x.0 = f64::NAN);
		v
	}
	fn track(&self, l: &[Clip], t: f64, w: f64, v: &mut [f64], set: &mut [bool]) {
		let mut any = false;
		for (i, _) in l.iter().enumerate().filter(|c| t >= c.1.s.start && t <= c.1.s.end) {
			any = true;
			self.play(l, i, t, w, v, set);
		}
		if any {
			return;
		}
		let before = l.iter().rposition(|c| c.s.end < t);
		match before {
			Some(i) if l[i].s.extend != NlaExtend::Nothing => self.play(l, i, l[i].s.end, w, v, set),
			None => {
				if let Some(c) = l.first().filter(|c| c.s.extend == NlaExtend::Hold) {
					self.play(l, 0, c.s.start, w, v, set);
				}
			}
			_ => {}
		}
	}
	/// One strip at a frame inside it.
	fn play(&self, l: &[Clip], i: usize, t: f64, w: f64, v: &mut [f64], set: &mut [bool]) {
		let c = &l[i];
		let own = |n: &str| c.s.curves.iter().find(|c| c.path == n && !c.mute && (!c.keys.is_empty() || c.samples.is_some())).map(|c: &FCurve| curve::eval(c, t));
		let mut w = w * own("influence").unwrap_or(c.s.influence as f64).clamp(0.0, 1.0);
		if c.s.blend_in > 0.0 {
			w *= ((t - c.s.start) / c.s.blend_in).clamp(0.0, 1.0);
		}
		if c.s.blend_out > 0.0 {
			w *= ((c.s.end - t) / c.s.blend_out).clamp(0.0, 1.0);
		}
		match c.s.kind {
			NlaKind::Clip => {
				if let Some(a) = &c.action {
					self.layer(a, &c.map, own("time").unwrap_or_else(|| to_action(&c.s, t)), w, c.s.blend, v, set);
				}
			}
			NlaKind::Meta => self.track(&c.kids, t, w, v, set),
			NlaKind::Transition => {
				let real = |j: &usize| l[*j].s.kind != NlaKind::Transition;
				let (a, b) = ((0..i).rev().find(real), (i + 1..l.len()).find(real));
				let u = ((t - c.s.start) / (c.s.end - c.s.start).max(1e-9)).clamp(0.0, 1.0);
				let side = |j: Option<usize>, end: bool, set: &mut [bool]| {
					let mut x = v.to_vec();
					if let Some(j) = j {
						self.play(l, j, if end { l[j].s.end } else { l[j].s.start }, 1.0, &mut x, set);
					}
					x
				};
				let (x, y) = (side(a, true, set), side(b, false, set));
				let mut mixed: Vec<f64> = x.iter().zip(&y).map(|(x, y)| if x.is_nan() { *y } else if y.is_nan() { *x } else { x + (y - x) * u }).collect();
				for q in &self.quats {
					let (a, b) = (quat(&x, q), quat(&y, q));
					put(&mut mixed, q, a.slerp(b, u));
				}
				for (i, m) in mixed.into_iter().enumerate() {
					v[i] = if v[i].is_nan() { m } else { v[i] + (m - v[i]) * w };
				}
			}
		}
	}
	fn layer(&self, a: &Action, map: &[u32], at: f64, w: f64, blend: NlaBlend, v: &mut [f64], set: &mut [bool]) {
		let mut turns: Vec<(u32, [f64; 4])> = Vec::new();
		for (c, &ch) in a.curves.iter().zip(map).filter(|c| *c.1 != u32::MAX) {
			let (i, x) = (ch as usize, curve::eval(c, at));
			set[i] = true;
			let old = v[i];
			if let Kind::Quat(q, k) = self.kinds[i] {
				match turns.iter_mut().find(|t| t.0 == q) {
					Some(t) => t.1[k as usize] = x,
					None => {
						let mut r = [0.0, 0.0, 0.0, 1.0];
						r[k as usize] = x;
						turns.push((q, r));
					}
				}
				continue;
			}
			if old.is_nan() {
				v[i] = match blend {
					NlaBlend::Replace | NlaBlend::Multiply => x,
					NlaBlend::Combine | NlaBlend::Add => x * w,
					NlaBlend::Subtract => -x * w,
				};
				continue;
			}
			let new = match blend {
				NlaBlend::Replace => x,
				NlaBlend::Combine if self.kinds[i] == Kind::Scale => {
					if x > 0.0 {
						v[i] = old * x.powf(w);
						continue;
					}
					old * x
				}
				NlaBlend::Combine | NlaBlend::Add => old + x,
				NlaBlend::Subtract => old - x,
				NlaBlend::Multiply => old * x,
			};
			v[i] = old + (new - old) * w;
		}
		for (q, r) in turns {
			let q = &self.quats[q as usize];
			let old = quat(v, q);
			let x = DQuat::from_array(r);
			let new = match blend {
				NlaBlend::Replace => old.slerp(if x.length_squared() > 1e-12 { x.normalize() } else { DQuat::IDENTITY }, w),
				NlaBlend::Combine => (old * DQuat::IDENTITY.slerp(if x.length_squared() > 1e-12 { x.normalize() } else { DQuat::IDENTITY }, w)).normalize(),
				NlaBlend::Add => old + x * w,
				NlaBlend::Subtract => old + x * -w,
				NlaBlend::Multiply => DQuat::from_array([0, 1, 2, 3].map(|i| {
					let o = old.to_array()[i];
					o + (o * r[i] - o) * w
				})),
			};
			// full replacement keeps the numbers of the curve, sign and length included
			put(v, q, if blend == NlaBlend::Replace && w >= 1.0 { x } else { new });
		}
	}
}
fn quat(v: &[f64], q: &[u32; 4]) -> DQuat {
	let r = DQuat::from_array(q.map(|i| v[i as usize]));
	if r.is_finite() && r.length_squared() > 1e-12 { r.normalize() } else { DQuat::IDENTITY }
}
fn put(v: &mut [f64], q: &[u32; 4], x: DQuat) {
	for (i, a) in q.iter().zip(x.to_array()) {
		v[*i as usize] = a;
	}
}
