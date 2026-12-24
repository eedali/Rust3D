//! Typed ids and arenas. An id is a slot that is never reused, so a stale id finds nothing rather than something else.
use crate::reflect::{PropKind, Reflect};
use crate::value::{DataKind, DataRef, PropError, Value};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

pub struct Id<T> {
	pub idx: u32,
	_t: PhantomData<fn() -> T>,
}
impl<T> Id<T> {
	pub const NONE: Id<T> = Id { idx: u32::MAX, _t: PhantomData };
	pub const fn new(idx: u32) -> Self {
		Id { idx, _t: PhantomData }
	}
}
impl<T> Clone for Id<T> {
	fn clone(&self) -> Self {
		*self
	}
}
impl<T> Copy for Id<T> {}
impl<T> PartialEq for Id<T> {
	fn eq(&self, o: &Self) -> bool {
		self.idx == o.idx
	}
}
impl<T> Eq for Id<T> {}
impl<T> std::hash::Hash for Id<T> {
	fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
		self.idx.hash(h)
	}
}
impl<T> PartialOrd for Id<T> {
	fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
		Some(self.cmp(o))
	}
}
impl<T> Ord for Id<T> {
	fn cmp(&self, o: &Self) -> std::cmp::Ordering {
		self.idx.cmp(&o.idx)
	}
}
impl<T> Default for Id<T> {
	fn default() -> Self {
		Self::NONE
	}
}
impl<T> std::fmt::Debug for Id<T> {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(f, "#{}", self.idx)
	}
}
impl<T> Serialize for Id<T> {
	fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
		s.serialize_u32(self.idx)
	}
}
impl<'de, T> Deserialize<'de> for Id<T> {
	fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
		u32::deserialize(d).map(Id::new)
	}
}

/// Everything that lives in a document arena.
pub trait Datablock: Reflect + Clone + Send + Sync + 'static {
	const KIND: DataKind;
	fn name(&self) -> &str;
	fn set_name(&mut self, n: String);
	fn arena(doc: &crate::Document) -> &Arena<Self>
	where
		Self: Sized;
	fn arena_mut(doc: &mut crate::Document) -> &mut Arena<Self>
	where
		Self: Sized;
}

impl<T: Datablock> From<Id<T>> for DataRef {
	fn from(i: Id<T>) -> Self {
		DataRef { kind: T::KIND, idx: i.idx }
	}
}
impl DataRef {
	pub fn id<T: Datablock>(self) -> Option<Id<T>> {
		(self.kind == T::KIND).then(|| Id::new(self.idx))
	}
}

impl<T: Datablock> Reflect for Id<T> {
	fn kind(&self) -> PropKind {
		PropKind::Ref(T::KIND)
	}
	fn value(&self) -> Value {
		if *self == Id::NONE { Value::None } else { Value::Ref((*self).into()) }
	}
	fn assign(&mut self, v: &Value) -> Result<(), PropError> {
		match v {
			Value::None => *self = Id::NONE,
			Value::Ref(r) if r.kind == T::KIND => *self = Id::new(r.idx),
			_ => return Err(PropError::BadValue(format!("expected a reference to one of {}", T::KIND.root()))),
		}
		Ok(())
	}
}

static STAMP: AtomicU64 = AtomicU64::new(1);
pub fn next_stamp() -> u64 {
	STAMP.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug)]
pub struct Slot<T> {
	pub item: Arc<T>,
	/// changes with every write; equal stamps mean equal content
	pub stamp: u64,
}
impl<T> Clone for Slot<T> {
	fn clone(&self) -> Self {
		Slot { item: self.item.clone(), stamp: self.stamp }
	}
}

pub struct Arena<T> {
	slots: Arc<Vec<Option<Slot<T>>>>,
	names: Arc<OnceLock<FxHashMap<String, u32>>>,
	stamp: u64,
}
impl<T> Clone for Arena<T> {
	fn clone(&self) -> Self {
		Arena { slots: self.slots.clone(), names: self.names.clone(), stamp: self.stamp }
	}
}
impl<T> Default for Arena<T> {
	fn default() -> Self {
		Arena { slots: Arc::default(), names: Arc::default(), stamp: 0 }
	}
}

impl<T: Datablock> Arena<T> {
	/// Changes whenever anything in the arena changes.
	pub fn stamp(&self) -> u64 {
		self.stamp
	}
	/// Is another copy of the arena alive?
	pub fn shared(&self) -> bool {
		Arc::strong_count(&self.slots) > 1
	}
	pub fn len(&self) -> usize {
		self.slots.iter().filter(|s| s.is_some()).count()
	}
	pub fn is_empty(&self) -> bool {
		self.slots.iter().all(|s| s.is_none())
	}
	/// One past the highest slot ever used.
	pub fn capacity(&self) -> usize {
		self.slots.len()
	}
	pub fn get(&self, id: Id<T>) -> Option<&T> {
		self.slots.get(id.idx as usize)?.as_ref().map(|s| &*s.item)
	}
	pub fn slot(&self, id: Id<T>) -> Option<&Slot<T>> {
		self.slots.get(id.idx as usize)?.as_ref()
	}
	pub fn arc(&self, id: Id<T>) -> Option<Arc<T>> {
		self.slot(id).map(|s| s.item.clone())
	}
	/// Write access to one item. Use `rename` for the name, or lookups go stale.
	pub fn get_mut(&mut self, id: Id<T>) -> Option<&mut T> {
		self.slots.get(id.idx as usize)?.as_ref()?;
		self.stamp = next_stamp();
		let s = Arc::make_mut(&mut self.slots)[id.idx as usize].as_mut()?;
		s.stamp = self.stamp;
		Some(Arc::make_mut(&mut s.item))
	}
	/// Write to many items at once, on all cores. `ids` must be sorted; unknown ones are left out.
	pub fn update_many(&mut self, ids: &[Id<T>], f: impl Fn(usize, &mut T) + Sync) {
		use rayon::prelude::*;
		if ids.is_empty() {
			return;
		}
		self.stamp = next_stamp();
		let stamp = self.stamp;
		let mut want = ids.iter().enumerate().peekable();
		let mut list: Vec<(usize, &mut Slot<T>)> = Vec::with_capacity(ids.len());
		for (i, s) in Arc::make_mut(&mut self.slots).iter_mut().enumerate() {
			while want.peek().is_some_and(|w| (w.1.idx as usize) < i) {
				want.next();
			}
			match want.peek() {
				None => break,
				Some((k, id)) if id.idx as usize == i => {
					if let Some(s) = s {
						list.push((*k, s));
					}
				}
				_ => {}
			}
		}
		let one = |(k, s): (usize, &mut Slot<T>)| {
			s.stamp = stamp;
			f(k, Arc::make_mut(&mut s.item));
		};
		if list.len() < 8 {
			list.into_iter().for_each(one);
		} else {
			// a few rigs are as much work as many plain objects
			let part = (list.len() / 128).clamp(1, 32);
			list.into_par_iter().with_min_len(part).for_each(one);
		}
	}
	pub fn iter(&self) -> impl Iterator<Item = (Id<T>, &T)> {
		self.slots.iter().enumerate().filter_map(|(i, s)| s.as_ref().map(|s| (Id::new(i as u32), &*s.item)))
	}
	pub fn ids(&self) -> Vec<Id<T>> {
		self.iter().map(|x| x.0).collect()
	}
	fn map(&self) -> &FxHashMap<String, u32> {
		self.names.get_or_init(|| self.iter().map(|(i, t)| (t.name().to_string(), i.idx)).collect())
	}
	pub fn find(&self, name: &str) -> Option<Id<T>> {
		self.map().get(name).map(|i| Id::new(*i))
	}
	/// `Cube`, `Cube.001`, `Cube.002`, ...
	pub fn unique_name(&self, want: &str, except: Option<Id<T>>) -> String {
		let m = self.map();
		let free = |n: &str| m.get(n).is_none_or(|i| Some(Id::new(*i)) == except);
		let want = if want.is_empty() { "Data" } else { want };
		if free(want) {
			return want.to_string();
		}
		let (base, num) = match want.rsplit_once('.') {
			Some((b, n)) if n.len() >= 3 && n.chars().all(|c| c.is_ascii_digit()) => (b, n.parse::<u64>().unwrap_or(0)),
			_ => (want, 0),
		};
		(num + 1..).map(|i| format!("{base}.{i:03}")).find(|n| free(n)).unwrap()
	}
	pub fn add(&mut self, mut t: T) -> Id<T> {
		t.set_name(self.unique_name(t.name(), None));
		let id = self.slots.len() as u32;
		self.stamp = next_stamp();
		match Arc::get_mut(&mut self.names).and_then(|n| n.get_mut()) {
			Some(m) => {
				m.insert(t.name().to_string(), id);
			}
			None => self.names = Arc::default(),
		}
		Arc::make_mut(&mut self.slots).push(Some(Slot { item: Arc::new(t), stamp: self.stamp }));
		Id::new(id)
	}
	pub fn remove(&mut self, id: Id<T>) -> Option<Arc<T>> {
		self.slot(id)?;
		self.stamp = next_stamp();
		self.names = Arc::default();
		Arc::make_mut(&mut self.slots)[id.idx as usize].take().map(|s| s.item)
	}
	pub fn rename(&mut self, id: Id<T>, name: &str) -> Option<String> {
		let n = self.unique_name(name, Some(id));
		self.get_mut(id)?.set_name(n.clone());
		self.names = Arc::default();
		Some(n)
	}
	/// Same content, so certainly nothing changed.
	pub(crate) fn same(&self, o: &Self) -> bool {
		Arc::ptr_eq(&self.slots, &o.slots)
	}
	/// Put in another form of the same content: nothing is told that something changed.
	pub(crate) fn swap(&mut self, idx: u32, t: T) {
		if let Some(Some(s)) = Arc::make_mut(&mut self.slots).get_mut(idx as usize) {
			s.item = Arc::new(t);
		}
	}
	/// Slots that are not the same item in both.
	pub(crate) fn differing<'a>(&'a self, o: &'a Self) -> impl Iterator<Item = (u32, &'a T, &'a T)> {
		let n = if self.same(o) { 0 } else { usize::MAX };
		self.slots.iter().zip(o.slots.iter()).take(n).enumerate().filter_map(|(i, (a, b))| match (a, b) {
			(Some(a), Some(b)) if !Arc::ptr_eq(&a.item, &b.item) => Some((i as u32, &*a.item, &*b.item)),
			_ => None,
		})
	}
	pub fn touch_names(&mut self) {
		self.names = Arc::default();
	}
}

impl<T: Serialize> Serialize for Arena<T> {
	fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
		s.collect_seq(self.slots.iter().map(|x| x.as_ref().map(|x| &*x.item)))
	}
}
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Arena<T> {
	fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
		let v: Vec<Option<T>> = Vec::deserialize(d)?;
		// one stamp each: equal stamps would tell the caches that all of them are the same
		let slots = v.into_iter().map(|x| x.map(|t| Slot { item: Arc::new(t), stamp: next_stamp() })).collect();
		Ok(Arena { slots: Arc::new(slots), names: Arc::default(), stamp: next_stamp() })
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn loaded_items_have_their_own_stamps() {
		let mut d = crate::Document::default();
		for i in 0..3 {
			d.add(crate::data::Material { name: format!("m{i}"), ..Default::default() });
		}
		let text = serde_json::to_string(&d.materials).unwrap();
		let a: Arena<crate::data::Material> = serde_json::from_str(&text).unwrap();
		let mut s: Vec<u64> = a.slots.iter().flatten().map(|s| s.stamp).collect();
		let n = s.len();
		s.sort();
		s.dedup();
		assert!(n >= 3 && s.len() == n && s.iter().all(|s| *s < a.stamp));
	}
}
