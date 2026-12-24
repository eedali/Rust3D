//! Changing an edit: moving, trimming, splitting and copying strips, with everything that hangs on them: keys, effects,
//! what lies inside a meta strip.
use super::defs::{Set, inputs, transition};
use super::time::{Timing, cut_left};
use r3d_core::reflect::{seg, split as parts};
use r3d_core::{Document, FCurve, Interp, Keyframe, Shared, Strip, rename::unique};
use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

/// What happens when strips are put where others are.
#[derive(Clone, Copy, Debug, PartialEq, Default, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Overlap {
	/// They go to the nearest free place
	#[default]
	Shuffle,
	/// They cut away what is there
	Overwrite,
	/// What is there makes room: it is cut and moves to the right with everything after it
	Insert,
	/// They go up to a free channel
	Channel,
}

/// Times closer than this are the same.
pub const SAME: f64 = 1e-6;

/// The strips of the active scene while something is done with them.
pub struct Board {
	was: Shared<Strip>,
	pub list: Vec<Strip>,
	/// where the keys of a strip come from, and how far they have moved
	origin: FxHashMap<String, (String, f64)>,
	/// new curves
	curves: Vec<FCurve>,
	/// channels nothing is moved in
	locked: Vec<i32>,
}
/// Frames after the beginning of a strip between which its source has pictures.
pub fn reach(s: &Strip) -> (f64, f64) {
	if s.source_length <= 0.0 {
		return (f64::NEG_INFINITY, f64::INFINITY);
	}
	let t = Timing::new(s);
	let (first, last) = (s.source_first, s.source_length.max(s.source_first));
	let to = |x: f64, back: bool| {
		let v = t.speed(if back { x - 0.1 } else { x + 0.1 });
		if v.abs() < 1e-9 {
			return if back { f64::NEG_INFINITY } else { f64::INFINITY };
		}
		x + (if back == (v > 0.0) { first } else { last } - t.at(x)) / v
	};
	(to(0.0, true), to(s.length, false))
}
fn hit(a: &Strip, b: &Strip) -> bool {
	a.channel == b.channel && a.meta == b.meta && a.start < b.end() - SAME && b.start < a.end() - SAME
}
fn prefix(name: &str) -> String {
	format!("strips/{}", seg(name))
}
impl Board {
	pub fn new(doc: &Document) -> Board {
		let s = doc.active_scene();
		let locked = s.channels.iter().enumerate().filter(|c| c.1.lock).map(|c| c.0 as i32 + 1).collect();
		Board { was: s.strips.clone(), list: s.strips.to_vec(), origin: FxHashMap::default(), curves: Vec::new(), locked }
	}
	pub fn find(&self, name: &str) -> Option<usize> {
		self.list.iter().position(|s| s.name == name)
	}
	pub fn name(&self, want: &str) -> String {
		unique(want, |n| self.list.iter().any(|s| s.name == n))
	}
	pub fn is_locked(&self, s: &Strip) -> bool {
		s.locked || self.locked.contains(&s.channel)
	}
	/// A strip and everything inside it.
	pub fn tree(&self, i: usize) -> Vec<usize> {
		let mut l = vec![i];
		let mut k = 0;
		while k < l.len() && k < 1 << 16 {
			let s = &self.list[l[k]];
			if s.kind == "meta" {
				l.extend((0..self.list.len()).filter(|j| self.list[*j].meta == s.name && !self.list[*j].meta.is_empty() && *j != i));
			}
			k += 1;
		}
		l
	}
	/// Move in time, with keys and everything inside.
	pub fn shift(&mut self, i: usize, by: f64) {
		if by == 0.0 {
			return;
		}
		for j in self.tree(i) {
			let s = &mut self.list[j];
			s.start += by;
			if s.kind == "meta" {
				let o = Set(s).f("origin") + by;
				s.params.insert("origin".into(), o.into());
			}
			self.origin.entry(s.name.clone()).or_insert_with(|| (s.name.clone(), 0.0)).1 += by;
		}
	}
	/// The lowest channel from `want` on with nothing between two frames. `skip`: strips that do not count.
	pub fn free(&self, meta: &str, from: f64, to: f64, want: i32, skip: &[usize]) -> i32 {
		let mut c = want.max(1);
		while self.locked.contains(&c) || self.list.iter().enumerate().any(|(i, s)| s.channel == c && s.meta == meta && s.start < to - SAME && from < s.end() - SAME && !skip.contains(&i)) {
			c += 1;
		}
		c
	}
	/// Put a new strip in; it goes up until there is room.
	pub fn add(&mut self, mut s: Strip) -> usize {
		s.name = self.name(&s.name);
		s.length = s.length.max(1.0);
		s.channel = self.free(&s.meta, s.start, s.end(), s.channel, &[]);
		self.list.push(s);
		self.list.len() - 1
	}
	pub fn select(&mut self, l: &[usize]) {
		for (i, s) in self.list.iter_mut().enumerate() {
			(s.selected, s.selected_left, s.selected_right) = (l.contains(&i), false, false);
		}
	}
	/// Remove strips, what is inside them and the effects on them. Returns the names.
	pub fn remove(&mut self, l: &[usize]) -> Vec<String> {
		let mut gone = vec![false; self.list.len()];
		let mut todo: Vec<usize> = l.to_vec();
		while let Some(i) = todo.pop() {
			if std::mem::replace(&mut gone[i], true) {
				continue;
			}
			todo.extend(self.tree(i).into_iter().skip(1));
			let n = &self.list[i].name;
			todo.extend((0..self.list.len()).filter(|j| self.list[*j].sources.contains(n)));
		}
		let mut out = Vec::new();
		let mut k = 0;
		self.list.retain(|s| {
			k += 1;
			if gone[k - 1] {
				out.push(s.name.clone());
			}
			!gone[k - 1]
		});
		out
	}
	/// Copy strips with everything inside. Effects come along when all they work on does. Returns the places of the copies
	/// of `l` in the same order, None for effects that were left out.
	pub fn copy(&mut self, l: &[usize], by: f64) -> Vec<Option<usize>> {
		let mut all: Vec<usize> = l.iter().flat_map(|i| self.tree(*i)).collect();
		all.sort_unstable();
		all.dedup();
		loop {
			let n = all.len();
			let names: Vec<&str> = all.iter().map(|i| self.list[*i].name.as_str()).collect();
			all = all.iter().copied().filter(|i| self.list[*i].sources.iter().all(|s| s.is_empty() || names.contains(&s.as_str()))).collect();
			if all.len() == n {
				break;
			}
		}
		let (mut names, mut links): (FxHashMap<String, String>, FxHashMap<i32, i32>) = Default::default();
		let mut link = self.list.iter().map(|s| s.link).max().unwrap_or(0);
		let first = self.list.len();
		for i in &all {
			let mut s = self.list[*i].clone();
			let from = self.origin.get(&s.name).cloned().unwrap_or_else(|| (s.name.clone(), 0.0));
			let new = self.name(&s.name);
			names.insert(std::mem::replace(&mut s.name, new.clone()), new.clone());
			self.origin.insert(new, from);
			if s.link != 0 {
				s.link = *links.entry(s.link).or_insert_with(|| {
					link += 1;
					link
				});
			}
			self.list.push(s);
		}
		for s in &mut self.list[first..] {
			for n in s.sources.iter_mut().chain([&mut s.meta]) {
				if let Some(m) = names.get(n) {
					n.clone_from(m);
				}
			}
			for m in &mut s.modifiers {
				for v in m.params.values_mut() {
					if let r3d_core::Value::Str(n) = v
						&& let Some(m) = names.get(n)
					{
						n.clone_from(m);
					}
				}
			}
		}
		let out: Vec<Option<usize>> = l.iter().map(|i| all.iter().position(|j| j == i).map(|k| first + k)).collect();
		// only the outer ones: shift takes the rest along
		out.iter().flatten().for_each(|i| self.shift(*i, by));
		out
	}
	/// Move an edge of a strip to a frame; what shows at any other moment stays. Returns how far it went.
	pub fn trim(&mut self, i: usize, left: bool, to: f64, beyond: bool) -> f64 {
		let (lo, hi) = if beyond { (f64::NEG_INFINITY, f64::INFINITY) } else { reach(&self.list[i]) };
		// a frame that the source fills only partly does not count
		let (lo, hi) = ((lo - 0.02).ceil(), (hi + 0.02).floor());
		let s = &mut self.list[i];
		if left {
			let by = (to - s.start).max(lo.min(0.0)).min(s.length - 1.0);
			cut_left(s, by);
			by
		} else {
			let n = (to - s.start).min(hi.max(s.length)).max(1.0);
			let by = n - s.length;
			s.length = n;
			by
		}
	}
	/// Cut strips in two at a frame. Effects on them are cut as well. Returns the names of (left, right).
	pub fn split(&mut self, l: &[usize], at: f64, hard: bool) -> Vec<(String, String)> {
		// a piece shorter than a frame would never be seen
		let inside = |s: &Strip| at > s.start + 1.0 - SAME && at < s.end() - 1.0 + SAME;
		let mut todo: Vec<usize> = l.iter().copied().filter(|i| inside(&self.list[*i])).collect();
		let mut k = 0;
		while k < todo.len() {
			let n = self.list[todo[k]].name.clone();
			for j in 0..self.list.len() {
				if self.list[j].sources.contains(&n) && inside(&self.list[j]) && !todo.contains(&j) {
					todo.push(j);
				}
			}
			k += 1;
		}
		let mut names: Vec<(String, String)> = Vec::new();
		let mut links: FxHashMap<i32, i32> = FxHashMap::default();
		for i in &todo {
			let s = &self.list[*i];
			// a transition goes on where it was
			if transition(&s.kind) && Set(s).b("auto") {
				let c = FCurve { path: format!("{}/params/fade", prefix(&s.name)), ..Default::default() };
				let (from, to) = (s.start, s.end());
				let k = |f: f64, v: f64| Keyframe::with(f, v, Interp::Linear);
				let half = 0.5 / s.length;
				self.curves.push(FCurve { keys: vec![k(from, half), k(to, 1.0 + half)].into(), ..c });
				self.list[*i].params.insert("auto".into(), false.into());
			}
			let (name, kind) = (self.list[*i].name.clone(), self.list[*i].kind.clone());
			let new = self.name(&name);
			let from = self.origin.get(&name).cloned().unwrap_or_else(|| (name.clone(), 0.0));
			self.origin.insert(new.clone(), from);
			let more: Vec<FCurve> = self.curves.iter().filter_map(|c| c.path.strip_prefix(&format!("{}/", prefix(&name))).map(|r| FCurve { path: format!("{}/{r}", prefix(&new)), ..c.clone() })).collect();
			self.curves.extend(more);
			if kind == "meta" {
				let kids: Vec<usize> = (0..self.list.len()).filter(|j| self.list[*j].meta == name).collect();
				for j in self.copy(&kids, 0.0).into_iter().flatten() {
					self.list[j].meta.clone_from(&new);
				}
			}
			let link = self.list.iter().map(|s| s.link).max().unwrap_or(0) + 1;
			let s = &mut self.list[*i];
			let mut r = Strip { name: new.clone(), ..s.clone() };
			if r.link != 0 {
				r.link = *links.entry(r.link).or_insert(link);
			}
			let by = at - s.start;
			let source = Timing::new(s).at(by);
			cut_left(&mut r, by);
			s.length = by;
			(s.fade_out, r.fade_in) = (0.0, 0.0);
			(s.fade_in, r.fade_out) = (s.fade_in.min(s.length), r.fade_out.min(r.length));
			(s.selected_right, r.selected_left) = (false, false);
			if hard && s.source_length > 0.0 {
				let (a, b) = if s.speed < 0.0 && s.retime.is_empty() { (&mut r, s) } else { (s, &mut r) };
				a.source_length = source.max(a.source_first);
				b.source_first = source.max(0.0);
			}
			self.list.push(r);
			names.push((name, new));
		}
		// everything after the cut works on the right halves
		for s in &mut self.list {
			if s.start >= at - SAME {
				for n in &mut s.sources {
					if let Some(m) = names.iter().find(|m| m.0 == *n) {
						n.clone_from(&m.1);
					}
				}
			}
		}
		names
	}
	/// Effects go with what they work on: they keep covering it, or the place where one strip follows the other.
	pub fn settle(&mut self) {
		let old: FxHashMap<&str, (f64, f64)> = self.was.iter().map(|s| (s.name.as_str(), (s.start, s.end()))).collect();
		let was = |n: &str| old.get(n).copied();
		let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < SAME && (a.1 - b.1).abs() < SAME;
		let both = |a: (f64, f64), b: (f64, f64)| (a.0.max(b.0), a.1.min(b.1));
		let mut now: FxHashMap<String, (f64, f64)> = self.list.iter().map(|s| (s.name.clone(), (s.start, s.end()))).collect();
		// effects on effects follow in the next round
		for _ in 0..8 {
			let mut again = false;
			for s in self.list.iter_mut().filter(|s| !s.sources.is_empty()) {
				let Some(o) = was(&s.name) else { continue };
				let l: Vec<_> = s.sources.iter().filter_map(|n| Some((was(n)?, *now.get(n)?))).collect();
				if l.len() < s.sources.len() || l.iter().all(|(a, b)| near(*a, *b)) {
					continue;
				}
				let mine = (s.start, s.end());
				let new = match l[..] {
					[(a, b)] if near(o, a) => b,
					[(a, b)] => (o.0 + b.0 - a.0, o.1 + b.0 - a.0),
					[(a, b), (c, d), ..] => {
						let (was, is) = (both(a, c), both(b, d));
						if near(o, was) && is.1 - is.0 >= 1.0 {
							is
						} else {
							let by = (is.0 + is.1 - was.0 - was.1) * 0.5;
							let by = if transition(&s.kind) { by.round() } else { is.0 - was.0 };
							(o.0 + by, o.1 + by)
						}
					}
					_ => continue,
				};
				if near(new, mine) {
					continue;
				}
				again = true;
				let had = self.origin.get(&s.name).map_or(0.0, |x| x.1);
				self.origin.entry(s.name.clone()).or_insert_with(|| (s.name.clone(), 0.0)).1 = had + new.0 - mine.0;
				(s.start, s.length) = (new.0, (new.1 - new.0).max(1.0));
				now.insert(s.name.clone(), (s.start, s.end()));
			}
			if !again {
				break;
			}
		}
	}
	/// Make room for strips that were moved or put in: `l` stay what they are, others give way or they do.
	pub fn room(&mut self, l: &[usize], how: Overlap) {
		let fixed = |b: &Board| -> Vec<usize> { (0..b.list.len()).filter(|i| !l.contains(i) && l.iter().any(|j| b.list[*j].meta == b.list[*i].meta)).collect() };
		let crowded = |b: &Board| fixed(b).into_iter().any(|i| l.iter().any(|j| hit(&b.list[i], &b.list[*j])));
		if !crowded(self) {
			return;
		}
		match how {
			Overlap::Channel => {
				while crowded(self) {
					l.iter().for_each(|i| self.list[*i].channel += 1);
				}
			}
			Overlap::Shuffle => {
				// every pair on the same channel forbids a stretch of movements; take the nearest that is allowed
				let mut no: Vec<(f64, f64)> = Vec::new();
				for i in fixed(self) {
					let f = &self.list[i];
					no.extend(l.iter().map(|j| &self.list[*j]).filter(|m| m.channel == f.channel && m.meta == f.meta).map(|m| (f.start - m.end(), f.end() - m.start)));
				}
				no.sort_by(|a, b| a.0.total_cmp(&b.0));
				let (mut left, mut right) = (0.0f64, 0.0f64);
				for (a, b) in &no {
					if *a < right - SAME && *b > right + SAME {
						right = *b;
					}
				}
				no.sort_by(|a, b| b.1.total_cmp(&a.1));
				for (a, b) in &no {
					if *b > left + SAME && *a < left - SAME {
						left = *a;
					}
				}
				let by = if -left < right { left } else { right };
				l.iter().for_each(|i| self.shift(*i, by));
			}
			Overlap::Overwrite => {
				let mut gone = Vec::new();
				for j in l {
					let m = self.list[*j].clone();
					for i in 0..self.list.len() {
						if l.contains(&i) || !hit(&self.list[i], &m) || gone.contains(&i) {
							continue;
						}
						let (a, b) = (self.list[i].start, self.list[i].end());
						if a >= m.start - SAME && b <= m.end() + SAME {
							gone.push(i);
						} else if a < m.start - SAME && b > m.end() + SAME {
							if let Some((_, r)) = self.split(&[i], m.start, false).first().cloned() {
								let r = self.find(&r).unwrap();
								self.trim(r, true, m.end(), true);
							}
						} else if a < m.start {
							self.trim(i, false, m.start, true);
						} else {
							self.trim(i, true, m.end(), true);
						}
					}
				}
				self.remove(&gone);
			}
			Overlap::Insert => {
				let (a, b) = self.span(l);
				let all = fixed(self);
				let all: Vec<usize> = all.into_iter().filter(|i| !self.is_locked(&self.list[*i])).collect();
				self.split(&all, a, false);
				for i in fixed(self) {
					if self.list[i].start >= a - SAME && !self.is_locked(&self.list[i]) && self.list[i].sources.is_empty() {
						self.shift(i, b - a);
					}
				}
			}
		}
	}
	/// First frame and end of several strips.
	pub fn span(&self, l: &[usize]) -> (f64, f64) {
		l.iter().map(|i| &self.list[*i]).fold((f64::INFINITY, f64::NEG_INFINITY), |r, s| (r.0.min(s.start), r.1.max(s.end())))
	}
	/// Everything in a meta that begins at or after a frame moves, on all channels that are not locked.
	pub fn ripple(&mut self, meta: &str, from: f64, by: f64, skip: &[usize]) {
		if by == 0.0 {
			return;
		}
		let l: Vec<usize> = (0..self.list.len()).filter(|i| { let s = &self.list[*i]; s.meta == meta && s.start >= from - SAME && !self.is_locked(s) && !skip.contains(i) }).collect();
		l.iter().for_each(|i| self.shift(*i, by));
		if by < 0.0 {
			// something long may be in the way
			for i in l {
				let s = &self.list[i];
				if self.list.iter().enumerate().any(|(j, o)| j != i && hit(o, s)) {
					let c = self.free(&s.meta, s.start, s.end(), s.channel, &[i]);
					self.list[i].channel = c;
				}
			}
		}
	}
	/// Stretches without any strip, between two frames.
	pub fn gaps(&self, meta: &str, from: f64, to: f64) -> Vec<(f64, f64)> {
		let mut l: Vec<(f64, f64)> = self.list.iter().filter(|s| s.meta == meta).map(|s| (s.start, s.end())).collect();
		l.sort_by(|a, b| a.0.total_cmp(&b.0));
		let (mut out, mut at) = (Vec::new(), from);
		for (a, b) in l {
			if a > at + SAME && at < to {
				out.push((at, a));
			}
			at = at.max(b);
		}
		out
	}
	/// Write what has changed: strips, keys, the active strip.
	pub fn finish(mut self, doc: &mut Document) {
		self.settle();
		self.write(doc);
	}
	/// The same without moving effects.
	pub fn write(self, doc: &mut Document) {
		let id = doc.scene;
		if self.list != *self.was {
			let s = doc.active_scene_mut();
			let has = |n: &str| self.list.iter().any(|s| s.name == n);
			if !s.active_strip.is_empty() && !has(&s.active_strip) {
				s.active_strip = self.list.iter().find(|s| s.selected).map(|s| s.name.clone()).unwrap_or_default();
			}
			if !s.open_meta.is_empty() && !has(&s.open_meta) {
				s.open_meta.clear();
			}
			s.strips = self.list.clone().into();
		}
		// who gets the keys of whom
		let mut heirs: FxHashMap<&str, Vec<(&str, f64)>> = FxHashMap::default();
		let mut other = false;
		for s in &self.list {
			let (from, by) = self.origin.get(&s.name).map_or((s.name.as_str(), 0.0), |o| (o.0.as_str(), o.1));
			heirs.entry(from).or_default().push((&s.name, by));
			other |= from != s.name || by != 0.0;
		}
		other |= self.was.iter().any(|s| !heirs.contains_key(s.name.as_str()));
		let a = doc.get(id).map(|s| s.anim.action).unwrap_or_default();
		if other && doc.actions.get(a).is_some_and(|a| a.curves.iter().any(|c| c.path.starts_with("strips/"))) {
			let c = &mut doc.actions.get_mut(a).unwrap().curves;
			let mut out = Vec::with_capacity(c.len());
			for c in c.iter() {
				let p = parts(&c.path);
				if p.first().is_none_or(|p| p != "strips") || p.len() < 3 || !self.was.iter().any(|s| s.name == p[1]) {
					out.push(c.clone());
					continue;
				}
				for (n, by) in heirs.get(p[1].as_str()).into_iter().flatten() {
					let mut c = c.clone();
					if *n != p[1] {
						c.path = format!("{}/{}", prefix(n), r3d_core::rename::join(&p[2..]));
						c.group = n.to_string();
					}
					later(&mut c, *by);
					out.push(c);
				}
			}
			*c = out;
		}
		for c in self.curves {
			r3d_2d::keys::put(doc, id, &c.path, c.keys.to_vec());
		}
	}
}
/// Move a curve in time.
pub fn later(c: &mut FCurve, by: f64) {
	if by == 0.0 {
		return;
	}
	c.keys.iter_mut().for_each(|k| k.frame += by);
	if let Some(s) = &mut c.samples {
		s.grid = s.grid.iter().map(|x| x + by).collect();
	}
}
/// An effect needs so many strips.
pub fn check(kind: &str, n: usize) -> anyhow::Result<()> {
	match inputs(kind) {
		Some(k) if k != n => anyhow::bail!("{kind} works on {k} strip{}; {n} given", if k == 1 { "" } else { "s" }),
		_ => Ok(()),
	}
}
