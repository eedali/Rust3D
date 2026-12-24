//! `Buf<T>`: a shared, copy-on-write array. Cloning a document clones pointers; undo keeps only what changed; files store
//! each distinct array once.
use bytemuck::Pod;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};
use std::cell::RefCell;
use std::ops::Deref;
use std::sync::Arc;

pub struct Buf<T>(Arc<Vec<T>>);

impl<T> Clone for Buf<T> {
	fn clone(&self) -> Self {
		Buf(self.0.clone())
	}
}
impl<T> Default for Buf<T> {
	fn default() -> Self {
		Buf(Arc::new(Vec::new()))
	}
}
impl<T> Deref for Buf<T> {
	type Target = [T];
	fn deref(&self) -> &[T] {
		&self.0
	}
}
impl<T> From<Vec<T>> for Buf<T> {
	fn from(v: Vec<T>) -> Self {
		Buf(Arc::new(v))
	}
}
impl<T> FromIterator<T> for Buf<T> {
	fn from_iter<I: IntoIterator<Item = T>>(i: I) -> Self {
		Buf(Arc::new(i.into_iter().collect()))
	}
}
impl<'a, T> IntoIterator for &'a Buf<T> {
	type Item = &'a T;
	type IntoIter = std::slice::Iter<'a, T>;
	fn into_iter(self) -> Self::IntoIter {
		self.0.iter()
	}
}
impl<T: PartialEq> PartialEq for Buf<T> {
	fn eq(&self, o: &Self) -> bool {
		self.same(o) || self.0 == o.0
	}
}
impl<T> std::fmt::Debug for Buf<T> {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(f, "Buf[{}]", self.0.len())
	}
}
impl<T: Clone> Buf<T> {
	/// Write access; copies the array first when someone else (an undo step, a running render) still holds it.
	pub fn make_mut(&mut self) -> &mut Vec<T> {
		Arc::make_mut(&mut self.0)
	}
	pub fn into_vec(self) -> Vec<T> {
		Arc::try_unwrap(self.0).unwrap_or_else(|a| (*a).clone())
	}
}
impl<T> Buf<T> {
	/// Write access without a copy, when nobody else holds the array.
	pub fn own(&mut self) -> Option<&mut Vec<T>> {
		Arc::get_mut(&mut self.0)
	}
	/// Same storage, so certainly unchanged. The cheap test every cache uses.
	pub fn same(&self, o: &Self) -> bool {
		Arc::ptr_eq(&self.0, &o.0)
	}
	pub fn key(&self) -> usize {
		Arc::as_ptr(&self.0) as usize
	}
	pub fn bytes(&self) -> usize {
		self.0.len() * size_of::<T>()
	}
}

type Painted = (usize, usize, Vec<[u32; 4]>);
static PAINTED: parking_lot::Mutex<std::collections::VecDeque<Painted>> = parking_lot::Mutex::new(std::collections::VecDeque::new());
/// The pixels with the key `to` are those with the key `from` except in these rectangles (x, y, width, height). Whoever
/// shows pictures can then bring theirs up to date in parts. Whoever says so holds on to both, or calls `forget`.
pub fn painted(from: usize, to: usize, rects: Vec<[u32; 4]>) {
	let mut l = PAINTED.lock();
	l.push_back((from, to, rects));
	if l.len() > 256 {
		l.pop_front();
	}
}
/// The array with this key goes away: its address may soon belong to another one.
pub fn forget(key: usize) {
	PAINTED.lock().retain(|p| p.0 != key && p.1 != key);
}
/// What differs between two versions of some pixels, if that is known. Hold on to the older ones: their key may be given
/// to others otherwise.
pub fn painted_since(from: usize, to: usize) -> Option<Vec<[u32; 4]>> {
	let l = PAINTED.lock();
	let (mut at, mut out) = (to, Vec::new());
	for (a, b, r) in l.iter().rev() {
		if *b == at {
			out.extend_from_slice(r);
			at = *a;
			if at == from {
				return Some(out);
			}
		}
	}
	None
}

/// A list that is shared until somebody writes to it. Unlike `Buf` it is used exactly like a `Vec`; reading through
/// `&mut` copies too, so look before you write.
pub struct Shared<T>(Arc<Vec<T>>);
impl<T> Shared<T> {
	pub fn same(&self, o: &Self) -> bool {
		Arc::ptr_eq(&self.0, &o.0)
	}
	/// Tells lists apart as long as they live.
	pub fn addr(&self) -> usize {
		Arc::as_ptr(&self.0) as usize
	}
}
impl<T> Clone for Shared<T> {
	fn clone(&self) -> Self {
		Shared(self.0.clone())
	}
}
impl<T> Default for Shared<T> {
	fn default() -> Self {
		Shared(Arc::default())
	}
}
impl<T> Deref for Shared<T> {
	type Target = Vec<T>;
	fn deref(&self) -> &Vec<T> {
		&self.0
	}
}
impl<T: Clone> std::ops::DerefMut for Shared<T> {
	fn deref_mut(&mut self) -> &mut Vec<T> {
		Arc::make_mut(&mut self.0)
	}
}
impl<T> From<Vec<T>> for Shared<T> {
	fn from(v: Vec<T>) -> Self {
		Shared(Arc::new(v))
	}
}
impl<T> FromIterator<T> for Shared<T> {
	fn from_iter<I: IntoIterator<Item = T>>(i: I) -> Self {
		Shared(Arc::new(i.into_iter().collect()))
	}
}
impl<T: Clone> IntoIterator for Shared<T> {
	type Item = T;
	type IntoIter = std::vec::IntoIter<T>;
	fn into_iter(self) -> Self::IntoIter {
		Arc::try_unwrap(self.0).unwrap_or_else(|a| (*a).clone()).into_iter()
	}
}
impl<'a, T> IntoIterator for &'a Shared<T> {
	type Item = &'a T;
	type IntoIter = std::slice::Iter<'a, T>;
	fn into_iter(self) -> Self::IntoIter {
		self.0.iter()
	}
}
impl<'a, T: Clone> IntoIterator for &'a mut Shared<T> {
	type Item = &'a mut T;
	type IntoIter = std::slice::IterMut<'a, T>;
	fn into_iter(self) -> Self::IntoIter {
		Arc::make_mut(&mut self.0).iter_mut()
	}
}
impl<T: PartialEq> PartialEq for Shared<T> {
	fn eq(&self, o: &Self) -> bool {
		self.same(o) || self.0 == o.0
	}
}
impl<T: std::fmt::Debug> std::fmt::Debug for Shared<T> {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		self.0.fmt(f)
	}
}
impl<T: Serialize> Serialize for Shared<T> {
	fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
		self.0.serialize(s)
	}
}
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Shared<T> {
	fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
		Ok(Vec::deserialize(d)?.into())
	}
}

/// Collects arrays while a document is written, or hands them out while one is read.
#[derive(Default)]
pub struct BlobStore {
	pub blobs: Vec<Arc<Vec<u8>>>,
	seen: rustc_hash::FxHashMap<(usize, usize), usize>,
	/// one shared array per blob when reading, so that sharing survives a round trip
	made: rustc_hash::FxHashMap<(usize, std::any::TypeId), Arc<dyn std::any::Any + Send + Sync>>,
	/// place of a blob that many small arrays share, and what it holds so far
	open: Option<(usize, Vec<u8>)>,
}

/// Small arrays go together into blobs of about this size.
const SHARED: usize = 4 << 20;
impl BlobStore {
	fn put(&mut self, b: &[u8]) -> String {
		if self.open.is_none() {
			self.open = Some((self.blobs.len(), Vec::with_capacity(SHARED)));
			self.blobs.push(Arc::default());
		}
		let (i, o) = self.open.as_mut().unwrap();
		let r = format!("blob:{i}@{}+{}", o.len(), b.len());
		o.extend_from_slice(b);
		if o.len() >= SHARED {
			self.close();
		}
		r
	}
	fn close(&mut self) {
		if let Some((i, b)) = self.open.take() {
			self.blobs[i] = Arc::new(b);
		}
	}
	/// A store that hands out these arrays.
	pub fn reading(blobs: Vec<Arc<Vec<u8>>>) -> Self {
		BlobStore { blobs, ..Default::default() }
	}
}

thread_local!(static STORE: RefCell<Option<BlobStore>> = const { RefCell::new(None) });

/// Run `f` with arrays going to / coming from a blob store instead of inline JSON.
pub fn with_blobs<R>(store: BlobStore, f: impl FnOnce() -> R) -> (R, BlobStore) {
	let old = STORE.with(|s| s.borrow_mut().replace(store));
	let r = f();
	let mut store = STORE.with(|s| std::mem::replace(&mut *s.borrow_mut(), old)).unwrap();
	store.close();
	(r, store)
}

/// Puts bytes beside others into the file that is being written; None when there is no file. Returns where they are.
pub fn put(b: impl FnOnce() -> Vec<u8>) -> Option<String> {
	STORE.with(|s| s.borrow_mut().as_mut().map(|s| s.put(&b())))
}
/// The bytes `put` spoke of.
pub fn take<R>(place: &str, f: impl FnOnce(&[u8]) -> R) -> Option<R> {
	let (i, r) = place.strip_prefix("blob:")?.split_once('@')?;
	let (o, n) = r.split_once('+')?;
	let (i, o, n): (usize, usize, usize) = (i.parse().ok()?, o.parse().ok()?, n.parse().ok()?);
	let b = STORE.with(|s| s.borrow().as_ref()?.blobs.get(i).cloned())?;
	b.get(o..o.checked_add(n)?).map(f)
}

impl<T: Pod + Serialize> Serialize for Buf<T> {
	fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
		if self.0.is_empty() {
			return self.0.serialize(s);
		}
		let id = STORE.with(|st| {
			st.borrow_mut().as_mut().map(|b| {
				*b.seen.entry((self.key(), self.0.len())).or_insert_with(|| {
					b.blobs.push(Arc::new(bytemuck::cast_slice::<T, u8>(&self.0).to_vec()));
					b.blobs.len() - 1
				})
			})
		});
		match id {
			Some(i) => s.serialize_str(&format!("blob:{i}")),
			// pictures are not for reading, and a number for each of their bytes takes fifty times the room
			None if std::any::TypeId::of::<T>() == std::any::TypeId::of::<u8>() && self.0.len() > 1 << 16 => {
				use base64::Engine;
				s.serialize_str(&format!("base64:{}", base64::engine::general_purpose::STANDARD.encode(bytemuck::cast_slice::<T, u8>(&self.0))))
			}
			None => self.0.serialize(s),
		}
	}
}

impl<'de, T: Pod + Deserialize<'de> + Send + Sync> Deserialize<'de> for Buf<T> {
	fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
		#[derive(Deserialize)]
		#[serde(untagged)]
		enum Either<T> {
			Blob(String),
			Inline(Vec<T>),
		}
		match Either::<T>::deserialize(d)? {
			Either::Inline(v) => Ok(v.into()),
			Either::Blob(s) => {
				if let Some(b) = s.strip_prefix("base64:") {
					use base64::Engine;
					let raw = base64::engine::general_purpose::STANDARD.decode(b).map_err(D::Error::custom)?;
					if raw.len() % size_of::<T>() != 0 {
						return Err(D::Error::custom("array has the wrong size"));
					}
					return Ok(bytemuck::pod_collect_to_vec::<u8, T>(&raw).into());
				}
				let i: usize = s.strip_prefix("blob:").and_then(|x| x.parse().ok()).ok_or_else(|| D::Error::custom("bad array reference"))?;
				STORE.with(|st| {
					let mut st = st.borrow_mut();
					let b = st.as_mut().ok_or_else(|| D::Error::custom("array reference outside a file"))?;
					let k = (i, std::any::TypeId::of::<T>());
					if let Some(a) = b.made.get(&k) {
						return Ok(Buf(a.clone().downcast::<Vec<T>>().unwrap()));
					}
					let raw = b.blobs.get(i).ok_or_else(|| D::Error::custom("missing array"))?;
					if raw.len() % size_of::<T>() != 0 {
						return Err(D::Error::custom("array has the wrong size"));
					}
					let v: Arc<Vec<T>> = Arc::new(bytemuck::pod_collect_to_vec(raw.as_slice()));
					b.made.insert(k, v.clone());
					Ok(Buf(v))
				})
			}
		}
	}
}
