//! The strips of a scene, ready to be asked: who is on when, whose keys are whose. Made once for every change.
use super::time::Timing;
use parking_lot::Mutex;
use r3d_core::buf::Shared;
use r3d_core::reflect::{split, walk_mut};
use r3d_core::{DefKind, Document, FCurve, Id, Scene, Strip, StripChannel, Value};
use rustc_hash::{FxHashMap, FxHasher};
use std::borrow::Cow;
use std::collections::VecDeque;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock, OnceLock};

type Curves = Vec<(Vec<String>, FCurve)>;
pub struct Cut {
	pub scene: Id<Scene>,
	pub strips: Shared<Strip>,
	channels: Vec<StripChannel>,
	names: FxHashMap<String, usize>,
	timing: Vec<Timing>,
	moving: FxHashMap<usize, Curves>,
	/// curves of the scene that belong to no strip, by path
	pub own: FxHashMap<String, FCurve>,
	/// strips in every meta strip ("" = outside), lowest channel first
	kids: FxHashMap<String, Vec<usize>>,
	/// effects that work on a strip
	users: Vec<Vec<usize>>,
	marks: Vec<OnceLock<u64>>,
	/// drivers and strips of actions need the whole document
	full: Option<Document>,
	last: Mutex<Option<(f64, Shared<Strip>)>>,
	action: u64,
}
static CUTS: LazyLock<Mutex<VecDeque<Arc<Cut>>>> = LazyLock::new(Default::default);
/// The strips of a scene.
pub fn cut(doc: &Document, scene: Id<Scene>) -> Arc<Cut> {
	let Some(s) = doc.get(scene) else { return Arc::new(Cut::new(doc, scene, Default::default(), Vec::new(), false, 0)) };
	let full = !s.anim.drivers.is_empty() || !s.anim.nla.is_empty() || s.anim.tweak.is_some();
	let action = doc.actions.slot(s.anim.action).map_or(0, |s| s.stamp) ^ if full { doc.stamp() } else { 0 };
	let mut l = CUTS.lock();
	if let Some(i) = l.iter().position(|c| c.scene == scene && c.action == action && c.full.is_some() == full && c.strips.same(&s.strips) && c.channels == s.channels) {
		let c = l.remove(i).unwrap();
		l.push_back(c.clone());
		return c;
	}
	let c = Arc::new(Cut::new(doc, scene, s.strips.clone(), s.channels.clone(), full, action));
	if l.len() >= 6 {
		l.pop_front();
	}
	l.push_back(c.clone());
	c
}
impl Cut {
	fn new(doc: &Document, scene: Id<Scene>, strips: Shared<Strip>, channels: Vec<StripChannel>, full: bool, action: u64) -> Cut {
		let names: FxHashMap<String, usize> = strips.iter().enumerate().map(|(i, s)| (s.name.clone(), i)).collect();
		let (mut moving, mut own): (FxHashMap<usize, Curves>, FxHashMap<String, FCurve>) = Default::default();
		if let Some(a) = doc.get(scene).and_then(|s| doc.actions.get(s.anim.action)) {
			for c in a.curves.iter().filter(|c| !c.mute && (!c.keys.is_empty() || c.samples.is_some())) {
				let p = split(&c.path);
				match (p.first().map(String::as_str), p.get(1).and_then(|n| names.get(n).copied().or_else(|| n.parse().ok().filter(|i| *i < strips.len())))) {
					(Some("strips"), Some(i)) if p.len() > 2 => moving.entry(i).or_default().push((p[2..].to_vec(), c.clone())),
					_ => _ = own.insert(c.path.clone(), c.clone()),
				}
			}
		}
		let timing = strips
			.iter()
			.enumerate()
			.map(|(i, s)| match moving.get(&i).and_then(|c: &Curves| c.iter().find(|c| c.0 == ["speed"])) {
				Some(c) if s.retime.is_empty() => Timing::animated(s, &c.1),
				_ => Timing::new(s),
			})
			.collect();
		let mut kids: FxHashMap<String, Vec<usize>> = FxHashMap::default();
		let mut users = vec![Vec::new(); strips.len()];
		for (i, s) in strips.iter().enumerate() {
			kids.entry(s.meta.clone()).or_default().push(i);
			for u in s.sources.iter().filter_map(|n| names.get(n)) {
				users[*u].push(i);
			}
		}
		kids.values_mut().for_each(|l| l.sort_by_key(|i| strips[*i].channel));
		let marks = strips.iter().map(|_| OnceLock::new()).collect();
		Cut { scene, names, timing, moving, own, kids, users, marks, full: full.then(|| doc.clone()), last: Mutex::new(None), action, strips, channels }
	}
	pub fn find(&self, name: &str) -> Option<usize> {
		self.names.get(name).copied()
	}
	pub fn channel(&self, n: i32) -> Option<&StripChannel> {
		self.channels.get(usize::try_from(n - 1).ok()?)
	}
	pub fn timing(&self, i: usize) -> &Timing {
		&self.timing[i]
	}
	pub fn curves(&self, i: usize) -> &[(Vec<String>, FCurve)] {
		self.moving.get(&i).map_or(&[], |c| c)
	}
	/// The meta strip that holds all others round a strip, or itself.
	pub fn outermost(&self, mut i: usize) -> usize {
		for _ in 0..64 {
			match self.find(&self.strips[i].meta) {
				Some(j) if !self.strips[i].meta.is_empty() => i = j,
				_ => break,
			}
		}
		i
	}
	/// A strip with the values its curves have at a frame.
	pub fn strip(&self, i: usize, t: f64) -> Cow<'_, Strip> {
		if let Some(d) = &self.full {
			static EVAL: LazyLock<r3d_eval::Evaluator> = LazyLock::new(r3d_eval::Evaluator::new);
			let old = self.last.lock().clone().filter(|l| l.0 == t);
			let now = old.or_else(|| {
				let at = EVAL.at(d, t);
				let new = at.get(self.scene).map(|s| (t, s.strips.clone()));
				*self.last.lock() = new.clone();
				new
			});
			return now.as_ref().and_then(|l| l.1.get(i)).map_or(Cow::Borrowed(&self.strips[i]), |s| Cow::Owned(s.clone()));
		}
		let Some(l) = self.moving.get(&i) else { return Cow::Borrowed(&self.strips[i]) };
		let mut s = self.strips[i].clone();
		for (p, c) in l {
			// a parameter that is still at its default
			if let Some(k) = p.iter().rposition(|n| n == "params").filter(|k| k + 1 < p.len()) {
				let (kind, id) = match walk_mut(&mut s, &p[..k]) {
					Ok(m) => (if p[0] == "modifiers" { DefKind::StripModifier } else { DefKind::Strip }, m.child("kind").map(|k| k.value())),
					Err(_) => continue,
				};
				let d = id.as_ref().and_then(Value::as_str).and_then(|id| r3d_core::defs::def(kind, id));
				if let (Some(d), Ok(m)) = (d, walk_mut(&mut s, &p[..=k]))
					&& m.child(&p[k + 1]).is_none()
					&& let Some(d) = d.prop(&p[k + 1])
				{
					let _ = m.assign(&Value::Map([(d.name.clone(), d.default.clone())].into()));
				}
			}
			if let Ok(x) = walk_mut(&mut s, p) {
				let _ = x.assign(&Value::Float(r3d_anim::curve::eval(c, t)));
			}
		}
		Cow::Owned(s)
	}
	pub fn moves(&self, i: usize) -> bool {
		self.full.is_some() || self.moving.contains_key(&i)
	}
	/// Strips in a meta strip that show at a frame, lowest first. Those that only feed an effect are left out.
	pub fn on<'a>(&'a self, meta: &str, t: f64) -> impl Iterator<Item = usize> + 'a {
		self.kids.get(meta).into_iter().flatten().copied().filter(move |i| self.shows(*i, t) && !self.users[*i].iter().any(|u| self.shows(*u, t) && self.strips[*u].meta == self.strips[*i].meta))
	}
	fn shows(&self, i: usize, t: f64) -> bool {
		let s = &self.strips[i];
		t >= s.start && t < s.end() && !s.mute && s.kind != "sound" && !self.channel(s.channel).is_some_and(|c| c.mute)
	}
	pub fn effects_on(&self, i: usize) -> &[usize] {
		&self.users[i]
	}
	pub fn members(&self, meta: &str) -> &[usize] {
		self.kids.get(meta).map_or(&[], |v| v)
	}
	/// A number that changes with everything about a strip but its selection.
	pub fn mark(&self, i: usize) -> u64 {
		*self.marks[i].get_or_init(|| {
			let mut s = self.strips[i].clone();
			(s.selected, s.selected_left, s.selected_right, s.tag, s.link, s.locked, s.volume) = Default::default();
			let mut h = FxHasher::default();
			serde_json::to_string(&s).unwrap_or_default().hash(&mut h);
			h.finish()
		})
	}
	/// Where the edit begins and ends.
	pub fn range(&self) -> Option<(f64, f64)> {
		self.members("").iter().map(|i| &self.strips[*i]).map(|s| (s.start, s.end())).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
	}
}
