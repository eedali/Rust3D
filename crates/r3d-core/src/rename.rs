//! Renaming: whatever names a thing by its path (curves, drivers and their variables) follows it.
use crate::reflect::{self, seg, split};
use crate::value::{DataKind, DataRef};
use crate::{Action, Document, DriverVar, Id, Value};
use parking_lot::RwLock;

/// Entries of a list whose names are used in more places than paths. True: it has done all there is to do.
pub type Renamer = fn(&mut Document, DataRef, &str, &str) -> bool;
static MORE: RwLock<Vec<(DataKind, &'static str, Renamer)>> = RwLock::new(Vec::new());
/// `list` is the property the entries are in: `bones`, `shape_keys`.
pub fn register_renamer(k: DataKind, list: &'static str, f: Renamer) {
	let mut l = MORE.write();
	l.retain(|x| (x.0, x.1) != (k, list));
	l.push((k, list, f));
}

pub fn join(p: &[String]) -> String {
	p.iter().map(|s| seg(s)).collect::<Vec<_>>().join("/")
}
/// A name nobody has: `Arm.001` when `Arm` is taken.
pub fn unique(want: &str, taken: impl Fn(&str) -> bool) -> String {
	if !taken(want) {
		return want.into();
	}
	let stem = match want.rfind('.') {
		Some(i) if i > 0 && want.len() - i == 4 && want[i + 1..].bytes().all(|b| b.is_ascii_digit()) => &want[..i],
		_ => want,
	};
	(1..).map(|i| format!("{stem}.{i:03}")).find(|n| !taken(n)).unwrap()
}

impl Document {
	/// Give a datablock another name; returns the one it got. Drivers that read it find it again.
	pub fn rename(&mut self, r: DataRef, name: &str) -> Option<String> {
		let old = self.name_of(r)?.to_string();
		let new = self.rename_only(r, name)?;
		if old != new {
			self.vars(|_, _, v| {
				let place = r.kind == DataKind::Object && !matches!(v.kind.as_str(), "" | "property");
				[&mut v.path, &mut v.other].into_iter().for_each(|p| {
					let mut s = split(p);
					let i = if s.len() > 1 && s[0] == r.kind.root() { 1 } else if place { 0 } else { return };
					if s.get(i) == Some(&old) {
						s[i].clone_from(&new);
						*p = join(&s);
					}
				});
			});
		}
		Some(new)
	}
	/// Every variable of every driver; only what `f` changes is written.
	fn vars(&mut self, f: impl Fn(&Document, DataRef, &mut DriverVar)) {
		for r in self.animated() {
			let l = &self.anim(r).unwrap().drivers;
			let mut n = l.clone();
			n.iter_mut().flat_map(|d| &mut d.vars).for_each(|v| f(self, r, v));
			if *l != n {
				self.anim_mut(r).unwrap().drivers = n;
			}
		}
	}
	/// Rename an entry of a list, `at` being the path to its name: `constraints/0/name`. None: this is no such entry.
	pub(crate) fn rename_entry(&mut self, r: DataRef, at: &[String], name: &str) -> Option<String> {
		let [list @ .., entry, last] = at else { return None };
		if last != "name" || list.is_empty() {
			return None;
		}
		let l = reflect::walk(self.block(r)?, list).ok()?;
		let named = |v: Option<&dyn reflect::Reflect>| match v.and_then(|x| x.child("name")).map(|n| n.value()) {
			Some(Value::Str(s)) => Some(s),
			_ => None,
		};
		if l.kind() != reflect::PropKind::List {
			return None;
		}
		let old = named(l.child(entry))?;
		if old == name {
			return Some(old);
		}
		let mut others: Vec<String> = (0..l.fields().len()).filter_map(|i| named(l.child(&i.to_string()))).collect();
		others.swap_remove(others.iter().position(|x| *x == old)?);
		let new = unique(name, |n| others.iter().any(|o| o == n));
		let more = MORE.read().iter().find(|m| m.0 == r.kind && list.len() == 1 && m.1 == list[0]).map(|m| m.2);
		if more.is_some_and(|f| f(self, r, &old, &new)) {
			return Some(new);
		}
		let _ = reflect::walk_mut(self.block_mut(r)?, at).ok()?.assign(&Value::Str(new.clone()));
		self.repath(r, list, &old, &new);
		Some(new)
	}
	/// Paths through entry `old` of a list of this datablock lead through `new` from now on.
	pub fn repath(&mut self, r: DataRef, list: &[String], old: &str, new: &str) {
		let swap = |p: &mut String, from: usize| {
			let mut s = split(p);
			let i = from + list.len();
			if s.len() > i && s[from..i] == *list && s[i] == old {
				s[i] = new.into();
				*p = join(&s);
			}
		};
		if let Some(a) = self.anim(r) {
			let acts = a.actions();
			if a.drivers.iter().any(|d| split(&d.path).starts_with(list)) {
				self.anim_mut(r).unwrap().drivers.iter_mut().for_each(|d| swap(&mut d.path, 0));
			}
			for id in acts {
				if self.actions.get(id).is_some_and(|a| a.curves.iter().any(|c| split(&c.path).starts_with(list))) {
					self.actions.get_mut(id).unwrap().curves.iter_mut().for_each(|c| swap(&mut c.path, 0));
				}
			}
		}
		self.vars(|d, of, v| {
			for p in [&mut v.path, &mut v.other] {
				if p == "self" || p.starts_with("self/") {
					if of == r {
						swap(p, 1);
					}
				} else if let Some((_, rest)) = d.resolve(p).ok().filter(|x| x.0 == r) {
					let n = split(p).len() - rest.len();
					swap(p, n);
				}
			}
		});
	}
}
impl crate::AnimData {
	/// Every action this plays: its own, those of all strips, the one put aside while a strip is edited.
	pub fn actions(&self) -> Vec<Id<Action>> {
		fn go(l: &[crate::NlaStrip], out: &mut Vec<Id<Action>>) {
			for s in l {
				out.push(s.action);
				go(&s.strips, out);
			}
		}
		let mut out = vec![self.action];
		self.nla.iter().for_each(|t| go(&t.strips, &mut out));
		out.extend(self.tweak.as_ref().map(|t| t.stash));
		out.retain(|a| *a != Id::NONE);
		out.sort_by_key(|a| a.idx);
		out.dedup();
		out
	}
}
