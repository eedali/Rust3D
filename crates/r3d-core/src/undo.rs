//! Undo steps share everything that did not change. When a step changed only a part of a large array (a brush stroke on a
//! dense mesh or a big texture), the step keeps that part: the newest version of the array is kept whole, older ones as
//! the pieces in which they differ from the next.
use crate::{Arena, AttrData, Buf, Document, Id, Image, Mesh, Pixels};
use glam::{Vec2, Vec3, Vec4};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::collections::VecDeque;

/// Smaller arrays are kept whole.
const LARGE: usize = 64 << 10;
const PIECE: usize = 4 << 10;

#[derive(Clone)]
enum Array {
	U8(Buf<u8>),
	U32(Buf<u32>),
	Pair(Buf<[u32; 2]>),
	I32(Buf<i32>),
	F32(Buf<f32>),
	Vec2(Buf<Vec2>),
	Vec3(Buf<Vec3>),
	Vec4(Buf<Vec4>),
}
macro_rules! each {
	($s:expr, $b:ident => $e:expr) => {
		match $s {
			Array::U8($b) => $e,
			Array::U32($b) => $e,
			Array::Pair($b) => $e,
			Array::I32($b) => $e,
			Array::F32($b) => $e,
			Array::Vec2($b) => $e,
			Array::Vec3($b) => $e,
			Array::Vec4($b) => $e,
		}
	};
}
macro_rules! patched {
	($s:expr, $d:expr, $($k:ident $t:ty),*) => {
		match $s {
			$(Array::$k(b) => {
				let mut v: Vec<$t> = Vec::with_capacity($d.len / size_of::<$t>());
				v.extend_from_slice(&b[..b.len().min($d.len / size_of::<$t>())]);
				v.resize($d.len / size_of::<$t>(), Default::default());
				let raw: &mut [u8] = bytemuck::cast_slice_mut(&mut v);
				$d.pieces.iter().for_each(|(at, p)| raw[*at..*at + p.len()].copy_from_slice(p));
				Array::$k(v.into())
			})*
		}
	};
}
impl Array {
	fn bytes(&self) -> &[u8] {
		each!(self, b => bytemuck::cast_slice(b))
	}
	fn key(&self) -> usize {
		each!(self, b => b.key())
	}
	fn data(&self) -> Option<AttrData> {
		Some(match self.clone() {
			Array::U8(b) => AttrData::Bool(b),
			Array::I32(b) => AttrData::I32(b),
			Array::F32(b) => AttrData::F32(b),
			Array::Vec2(b) => AttrData::Vec2(b),
			Array::Vec3(b) => AttrData::Vec3(b),
			Array::Vec4(b) => AttrData::Vec4(b),
			_ => return None,
		})
	}
	fn like(&self) -> Array {
		match self {
			Array::U8(_) => Array::U8(Buf::default()),
			Array::U32(_) => Array::U32(Buf::default()),
			Array::Pair(_) => Array::Pair(Buf::default()),
			Array::I32(_) => Array::I32(Buf::default()),
			Array::F32(_) => Array::F32(Buf::default()),
			Array::Vec2(_) => Array::Vec2(Buf::default()),
			Array::Vec3(_) => Array::Vec3(Buf::default()),
			Array::Vec4(_) => Array::Vec4(Buf::default()),
		}
	}
	/// What turns this array into `old`; None when that is no less than the array itself.
	fn back_to(&self, old: &Array) -> Option<Delta> {
		if std::mem::discriminant(self) != std::mem::discriminant(old) {
			return None;
		}
		let (a, b) = (old.bytes(), self.bytes());
		let n = a.len().min(b.len());
		let l: Vec<usize> = a[..n].par_chunks(PIECE).zip(b[..n].par_chunks(PIECE)).enumerate().with_min_len(16).filter(|(_, (a, b))| a != b).map(|x| x.0).collect();
		let kept = l.len() * PIECE + (a.len() - n);
		if kept * 2 > a.len() {
			return None;
		}
		let mut pieces: Vec<(usize, Box<[u8]>)> = l.into_iter().map(|k| (k * PIECE, a[k * PIECE..((k + 1) * PIECE).min(n)].into())).collect();
		if a.len() > n {
			pieces.push((n, a[n..].into()));
		}
		Some(Delta { len: a.len(), pieces })
	}
	fn patch(&self, d: &Delta) -> Array {
		patched!(self, d, U8 u8, U32 u32, Pair [u32; 2], I32 i32, F32 f32, Vec2 Vec2, Vec3 Vec3, Vec4 Vec4)
	}
}
struct Delta {
	len: usize,
	pieces: Vec<(usize, Box<[u8]>)>,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum Place {
	Positions,
	Edges,
	Offsets,
	Corners,
	CornerEdges,
	Attr(String),
	Key(usize),
	Level(usize),
	LevelMask,
	Pixels,
}
trait Holds: crate::Datablock {
	const IMAGE: bool;
	fn arrays(&self) -> Vec<(Place, Array)>;
	fn put(&mut self, p: &Place, a: Array);
}
impl Holds for Mesh {
	const IMAGE: bool = false;
	fn arrays(&self) -> Vec<(Place, Array)> {
		let mut l = vec![
			(Place::Positions, Array::Vec3(self.positions.clone())),
			(Place::Edges, Array::Pair(self.edges.clone())),
			(Place::Offsets, Array::U32(self.face_offsets.clone())),
			(Place::Corners, Array::U32(self.corner_verts.clone())),
			(Place::CornerEdges, Array::U32(self.corner_edges.clone())),
			(Place::LevelMask, Array::F32(self.multires.mask.clone())),
		];
		l.extend(self.attrs.iter().map(|(n, a)| {
			let d = match &a.data {
				AttrData::Bool(b) => Array::U8(b.clone()),
				AttrData::I32(b) => Array::I32(b.clone()),
				AttrData::F32(b) => Array::F32(b.clone()),
				AttrData::Vec2(b) => Array::Vec2(b.clone()),
				AttrData::Vec3(b) => Array::Vec3(b.clone()),
				AttrData::Vec4(b) => Array::Vec4(b.clone()),
			};
			(Place::Attr(n.clone()), d)
		}));
		l.extend(self.shape_keys.iter().enumerate().map(|(i, k)| (Place::Key(i), Array::Vec3(k.positions.clone()))));
		l.extend(self.multires.levels.iter().enumerate().map(|(i, k)| (Place::Level(i), Array::Vec3(k.clone()))));
		l.retain(|x| x.1.bytes().len() >= LARGE);
		l
	}
	fn put(&mut self, p: &Place, a: Array) {
		match (p, a) {
			(Place::Positions, Array::Vec3(b)) => self.positions = b,
			(Place::Edges, Array::Pair(b)) => self.edges = b,
			(Place::Offsets, Array::U32(b)) => self.face_offsets = b,
			(Place::Corners, Array::U32(b)) => self.corner_verts = b,
			(Place::CornerEdges, Array::U32(b)) => self.corner_edges = b,
			(Place::LevelMask, Array::F32(b)) => self.multires.mask = b,
			(Place::Key(i), Array::Vec3(b)) => self.shape_keys[*i].positions = b,
			(Place::Level(i), Array::Vec3(b)) => self.multires.levels[*i] = b,
			(Place::Attr(n), a) => {
				if let (Some(x), Some(d)) = (self.attrs.get_mut(n), a.data()) {
					x.data = d;
				}
			}
			_ => {}
		}
	}
}
impl Holds for Image {
	const IMAGE: bool = true;
	fn arrays(&self) -> Vec<(Place, Array)> {
		match &self.pixels {
			Pixels::U8(b) if b.len() >= LARGE => vec![(Place::Pixels, Array::U8(b.clone()))],
			Pixels::F32(b) if b.bytes() >= LARGE => vec![(Place::Pixels, Array::F32(b.clone()))],
			_ => Vec::new(),
		}
	}
	fn put(&mut self, _: &Place, a: Array) {
		match a {
			Array::U8(b) => self.pixels = Pixels::U8(b),
			Array::F32(b) => self.pixels = Pixels::F32(b),
			_ => {}
		}
	}
}

/// All versions of one array.
struct Track {
	image: bool,
	idx: u32,
	place: Place,
	/// the newest version
	head: Array,
	/// `back[i]` leads from version `first + i + 1` to version `first + i`
	back: VecDeque<Delta>,
	first: u64,
	/// a version that was put together again and is in use
	live: Option<(u64, Array)>,
}
impl Track {
	fn newest(&self) -> u64 {
		self.first + self.back.len() as u64
	}
	fn version_of(&self, a: &Array) -> Option<u64> {
		let k = a.key();
		if self.head.key() == k {
			return Some(self.newest());
		}
		self.live.as_ref().filter(|l| l.1.key() == k).map(|l| l.0)
	}
	fn get(&mut self, v: u64) -> Array {
		if v == self.newest() {
			return self.head.clone();
		}
		let (mut at, mut a) = match &self.live {
			Some((k, a)) if *k >= v => (*k, a.clone()),
			_ => (self.newest(), self.head.clone()),
		};
		while at > v {
			at -= 1;
			a = a.patch(&self.back[(at - self.first) as usize]);
		}
		self.live = Some((v, a.clone()));
		a
	}
}
/// An array that was taken out of a document.
#[derive(Clone, Debug)]
struct Ref {
	image: bool,
	idx: u32,
	place: Place,
	track: u64,
	version: u64,
}
/// A document without the large arrays that are kept as differences.
#[derive(Clone)]
pub struct Packed {
	doc: Document,
	refs: Vec<Ref>,
}
#[derive(Default)]
pub struct Tracks {
	list: FxHashMap<u64, Track>,
	next: u64,
}
impl Tracks {
	/// Keep `before` for a step that led to `after`. `steps` are the undo steps so far.
	pub fn keep(&mut self, before: Document, after: &Document, steps: &mut [&mut Packed]) -> Packed {
		let mut changed = Vec::new();
		self.follow(&before.meshes, &after.meshes, steps, |d| &mut d.meshes, &mut changed);
		self.follow(&before.images, &after.images, steps, |d| &mut d.images, &mut changed);
		let p = self.pack(before);
		changed.iter().for_each(|k| self.list.get_mut(k).unwrap().live = None);
		p
	}
	fn follow<T: Holds>(&mut self, a: &Arena<T>, b: &Arena<T>, steps: &mut [&mut Packed], arena: fn(&mut Document) -> &mut Arena<T>, changed: &mut Vec<u64>) {
		for (idx, old, new) in a.differing(b) {
			let new: FxHashMap<Place, Array> = new.arrays().into_iter().collect();
			for (place, old) in old.arrays() {
				let Some(new) = new.get(&place).filter(|n| n.key() != old.key()) else { continue };
				let known = self.list.iter_mut().find(|(_, t)| t.image == T::IMAGE && t.idx == idx && t.place == place && t.version_of(&old).is_some()).map(|(k, _)| *k);
				let Some(d) = new.back_to(&old) else { continue };
				if let Some(k) = known {
					let t = self.list.get_mut(&k).unwrap();
					// versions after this one were undone and are forgotten
					let v = t.version_of(&old).unwrap();
					t.back.truncate((v - t.first) as usize);
					t.back.push_back(d);
					t.head = new.clone();
					// the document that is packed next has it
					t.live = Some((v, old));
					changed.push(k);
					continue;
				}
				let id = self.next;
				self.next += 1;
				// steps before this one may have the same array
				let mut last: Option<(Arena<T>, Arena<T>)> = None;
				for s in steps.iter_mut().rev() {
					let ar = arena(&mut s.doc);
					if let Some((x, y)) = &last && ar.same(x) {
						*ar = y.clone();
					} else {
						let Some(item) = ar.get(Id::new(idx)) else { break };
						if !item.arrays().iter().any(|x| x.0 == place && x.1.key() == old.key()) {
							break;
						}
						let mut item = item.clone();
						item.put(&place, old.like());
						let raw = ar.clone();
						ar.swap(idx, item);
						last = Some((raw, ar.clone()));
					}
					s.refs.push(Ref { image: T::IMAGE, idx, place: place.clone(), track: id, version: 0 });
				}
				changed.push(id);
				self.list.insert(id, Track { image: T::IMAGE, idx, place, head: new.clone(), back: [d].into(), first: 0, live: Some((0, old)) });
			}
		}
	}
	/// Take out of a document what the tracks have.
	pub fn pack(&self, mut doc: Document) -> Packed {
		let mut refs: Vec<Ref> = Vec::new();
		fn take<T: Holds>(id: u64, t: &Track, ar: &mut Arena<T>, refs: &mut Vec<Ref>) {
			let Some(item) = ar.get(Id::new(t.idx)) else { return };
			let Some(v) = item.arrays().into_iter().find(|x| x.0 == t.place).and_then(|x| t.version_of(&x.1).map(|v| (v, x.1))) else { return };
			let mut item = item.clone();
			item.put(&t.place, v.1.like());
			ar.swap(t.idx, item);
			refs.push(Ref { image: t.image, idx: t.idx, place: t.place.clone(), track: id, version: v.0 });
		}
		for (id, t) in &self.list {
			if t.image { take(*id, t, &mut doc.images, &mut refs) } else { take(*id, t, &mut doc.meshes, &mut refs) }
		}
		Packed { doc, refs }
	}
	pub fn unpack(&mut self, p: Packed) -> Document {
		let mut doc = p.doc;
		fn give<T: Holds>(ar: &mut Arena<T>, r: &Ref, a: Array) {
			if let Some(mut i) = ar.get(Id::new(r.idx)).cloned() {
				i.put(&r.place, a);
				ar.swap(r.idx, i);
			}
		}
		for r in &p.refs {
			let a = self.list.get_mut(&r.track).expect("a step's arrays are kept").get(r.version);
			if r.image { give(&mut doc.images, r, a) } else { give(&mut doc.meshes, r, a) }
		}
		doc
	}
	/// Drop what no step needs.
	pub fn trim<'a>(&mut self, steps: impl Iterator<Item = &'a Packed>) {
		if self.list.is_empty() {
			return;
		}
		let mut least: FxHashMap<u64, u64> = FxHashMap::default();
		for r in steps.flat_map(|s| &s.refs) {
			least.entry(r.track).and_modify(|v| *v = r.version.min(*v)).or_insert(r.version);
		}
		self.list.retain(|k, t| {
			let Some(v) = least.get(k) else { return false };
			while t.first < *v && !t.back.is_empty() {
				t.back.pop_front();
				t.first += 1;
			}
			true
		});
	}
	/// Memory of the differences.
	#[cfg(test)]
	fn bytes(&self) -> usize {
		self.list.values().flat_map(|t| &t.back).flat_map(|d| &d.pieces).map(|p| p.1.len()).sum()
	}
}

#[cfg(test)]
mod tests {
	use crate::*;
	use std::sync::Arc;

	fn session() -> (Session, Id<Mesh>, Id<Image>) {
		let mut r = Registry::default();
		commands::register(&mut r);
		let mut s = Session::new(Arc::new(r));
		let n = 100_000usize;
		let mut m = Mesh { positions: (0..n).map(|i| glam::Vec3::splat(i as f32)).collect(), ..Default::default() };
		m.set_attr(attr::MASK, Domain::Vertex, AttrData::F32(vec![0.0; n].into()));
		let m = s.doc.add(m);
		let i = s.doc.add(Image { width: 512, height: 512, pixels: Pixels::U8(vec![0; 512 * 512 * 4].into()), ..Default::default() });
		(s, m, i)
	}
	fn change(s: &mut Session, m: Id<Mesh>, at: usize, v: f32) {
		let b = s.snapshot();
		s.doc.get_mut(m).unwrap().positions.make_mut()[at].x = v;
		s.commit("stroke", b);
	}
	#[test]
	fn steps_keep_only_what_changed() {
		let (mut s, m, im) = session();
		let read = |s: &Session| -> Vec<f32> { [5usize, 50_000, 99_999].iter().map(|i| s.doc.get(m).unwrap().positions[*i].x).collect() };
		let mut want = vec![read(&s)];
		for k in 0..30 {
			let at = [5, 50_000, 99_999][k % 3];
			change(&mut s, m, at, -(k as f32) - 1.0);
			want.push(read(&s));
		}
		assert!(s.tracks.bytes() <= 30 * 4096, "{}", s.tracks.bytes());
		let stamps: Vec<u64> = vec![s.doc.stamp()];
		for k in (0..30).rev() {
			s.undo().unwrap();
			assert_eq!(read(&s), want[k], "undo {k}");
		}
		assert!(s.undo().is_none());
		for k in 1..=30 {
			s.redo().unwrap();
			assert_eq!(read(&s), want[k], "redo {k}");
		}
		assert_eq!(s.doc.stamp(), stamps[0]);
		// a new branch after some undos
		(0..10).for_each(|_| drop(s.undo()));
		assert_eq!(read(&s), want[20]);
		let b = s.snapshot();
		if let Pixels::U8(p) = &mut s.doc.get_mut(im).unwrap().pixels {
			p.make_mut()[1000] = 9;
		}
		s.commit("paint", b);
		change(&mut s, m, 700, 1.0);
		assert!(s.redo().is_none());
		assert_eq!(s.doc.get(m).unwrap().positions[700].x, 1.0);
		s.undo();
		s.undo();
		assert!(matches!(&s.doc.get(im).unwrap().pixels, Pixels::U8(p) if p[1000] == 0 && p.len() == 512 * 512 * 4));
		assert_eq!(read(&s), want[20]);
		s.redo();
		assert!(matches!(&s.doc.get(im).unwrap().pixels, Pixels::U8(p) if p[1000] == 9));
		(0..21).for_each(|_| drop(s.undo()));
		assert_eq!(read(&s), want[0]);
		assert!(s.doc.meshes.iter().all(|m| m.1.positions.len() == 100_000 && m.1.floats(attr::MASK).unwrap().len() == 100_000));
	}
	#[test]
	fn arrays_may_grow_and_the_limit_frees_memory() {
		let (mut s, m, _) = session();
		s.undo_limit = 5;
		for k in 0..20u32 {
			let b = s.snapshot();
			let p = s.doc.get_mut(m).unwrap();
			p.positions.make_mut().extend([glam::Vec3::splat(k as f32); 10]);
			if k % 7 == 6 {
				p.positions.make_mut().truncate(90_000);
			}
			s.commit("dig", b);
		}
		assert!(s.tracks.bytes() < 1 << 20);
		let n = s.doc.get(m).unwrap().positions.len();
		(0..5).for_each(|_| drop(s.undo().unwrap()));
		assert!(s.undo().is_none());
		assert_eq!(s.doc.get(m).unwrap().positions.len(), n - 50);
		(0..5).for_each(|_| drop(s.redo().unwrap()));
		assert_eq!(s.doc.get(m).unwrap().positions.len(), n);
		// everything changed: kept whole, still right
		let b = s.snapshot();
		s.doc.get_mut(m).unwrap().positions.make_mut().iter_mut().for_each(|p| p.y += 1.0);
		let y = b.0.get(m).unwrap().positions[77].y;
		s.commit("move all", b);
		change(&mut s, m, 3, 8.0);
		s.undo();
		assert_eq!(s.doc.get(m).unwrap().positions[77].y, y + 1.0);
		s.undo();
		assert_eq!(s.doc.get(m).unwrap().positions[77].y, y);
	}
}
