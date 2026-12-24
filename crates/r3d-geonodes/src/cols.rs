//! Columns of attribute values: moving them to other elements, blending several into one, storing them in meshes.
use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use r3d_core::{AttrData, Buf};
use r3d_nodes::field::{Arr, Cell, Col, Elem, Kind};
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::sync::OnceLock;

pub type Attrs = BTreeMap<String, Col>;

/// Something derived that is made when first asked for. A copy starts empty, because it is about to be changed.
pub struct Lazy<T>(OnceLock<T>);
impl<T> Default for Lazy<T> {
	fn default() -> Self {
		Lazy(OnceLock::new())
	}
}
impl<T> Clone for Lazy<T> {
	fn clone(&self) -> Self {
		Self::default()
	}
}
impl<T> Lazy<T> {
	pub fn get(&self, f: impl FnOnce() -> T) -> &T {
		// not made inside the lock: a thread that waits for others there could be given a task that wants the same
		if self.0.get().is_none() {
			let _ = self.0.set(f());
		}
		self.0.get().unwrap()
	}
}

/// Run the same code on whatever a column holds; the result is a column of the same kind.
#[macro_export]
macro_rules! same_col {
	($c:expr, $b:ident => $e:expr) => {{
		use r3d_nodes::field::Col;
		match $c {
			Col::Float($b) => Col::Float($e.into()),
			Col::Int($b) => Col::Int($e.into()),
			Col::Bool($b) => Col::Bool($e.into()),
			Col::Vec($b) => Col::Vec($e.into()),
			Col::Color($b) => Col::Color($e.into()),
			Col::Rot($b) => Col::Rot($e.into()),
			Col::Mat($b) => Col::Mat($e.into()),
		}
	}};
}
#[macro_export]
macro_rules! any_col {
	($c:expr, $b:ident => $e:expr) => {{
		use r3d_nodes::field::Col;
		match $c {
			Col::Float($b) => $e,
			Col::Int($b) => $e,
			Col::Bool($b) => $e,
			Col::Vec($b) => $e,
			Col::Color($b) => $e,
			Col::Rot($b) => $e,
			Col::Mat($b) => $e,
		}
	}};
}

/// Kinds that can be blended with weights.
pub trait Blend: Elem {
	fn blend(it: impl Iterator<Item = (Self, f32)>) -> Self;
	/// The mean of any number of things next to each other, where two are not a way from one to the other.
	fn mean(it: impl Iterator<Item = (Self, f32)>) -> Self {
		Self::blend(it)
	}
}
macro_rules! linear {
	($($t:ty),*) => { $(impl Blend for $t {
		#[inline(always)]
		fn blend(it: impl Iterator<Item = (Self, f32)>) -> Self {
			let (mut s, mut w) = (<$t>::default() * 0.0, 0.0);
			for (v, k) in it {
				s += v * k;
				w += k;
			}
			if w == 0.0 { s } else { s * (1.0 / w) }
		}
	})* };
}
linear!(f32, Vec3, Vec4);
impl Blend for i32 {
	fn blend(it: impl Iterator<Item = (Self, f32)>) -> Self {
		let (mut s, mut w) = (0.0f64, 0.0f64);
		for (v, k) in it {
			s += v as f64 * k as f64;
			w += k as f64;
		}
		if w == 0.0 { 0 } else { (s / w).round() as i32 }
	}
}
impl Blend for bool {
	fn blend(it: impl Iterator<Item = (Self, f32)>) -> Self {
		let (mut s, mut w) = (0.0, 0.0);
		for (v, k) in it {
			s += v as u8 as f32 * k;
			w += k;
		}
		w > 0.0 && s >= 0.5 * w
	}
}
/// Two rotations: the way between them; more are blended as axis times angle.
impl Blend for Quat {
	fn blend(mut it: impl Iterator<Item = (Self, f32)>) -> Self {
		let first = [it.next(), it.next(), it.next()];
		if let [Some(a), Some(b), None] = first {
			let w = a.1 + b.1;
			return if w == 0.0 { Quat::IDENTITY } else { a.0.slerp(b.0, b.1 / w) };
		}
		Quat::mean(first.into_iter().flatten().chain(it))
	}
	fn mean(it: impl Iterator<Item = (Self, f32)>) -> Self {
		Quat::from_scaled_axis(Vec3::blend(it.map(|(q, k)| (if q.w < 0.0 { -q } else { q }.to_scaled_axis(), k))))
	}
}
/// Place, turn and size one by one, so that a blend of two turned things is not squashed. What mirrors has a negative size.
impl Blend for Mat4 {
	fn blend(it: impl Iterator<Item = (Self, f32)>) -> Self {
		let l: Vec<(Self, f32)> = it.collect();
		if l.len() == 2 { parts(l.into_iter(), |t| Quat::blend(t)) } else { Self::mean(l.into_iter()) }
	}
	fn mean(it: impl Iterator<Item = (Self, f32)>) -> Self {
		parts(it, |t| Quat::mean(t))
	}
}
fn parts(it: impl Iterator<Item = (Mat4, f32)>, turns: impl FnOnce(&mut dyn Iterator<Item = (Quat, f32)>) -> Quat) -> Mat4 {
	let (mut at, mut size, mut w) = (Vec3::ZERO, Vec3::ZERO, 0.0);
	let turn = turns(&mut it.map(|(m, k)| {
		let [mut x, mut y, mut z] = [m.x_axis, m.y_axis, m.z_axis].map(|a| a.truncate());
		let mut s = Vec3::new(x.length(), y.length(), z.length());
		if x.cross(y).dot(z) < 0.0 {
			s = -s;
		}
		at += m.w_axis.truncate() * k;
		size += s * k;
		w += k;
		if s.x == 0.0 || s.y == 0.0 || s.z == 0.0 {
			return (Quat::IDENTITY, k);
		}
		(x, y, z) = (x / s.x, y / s.y, z / s.z);
		(r3d_nodes::field::turn_of(Mat4::from_mat3(glam::Mat3::from_cols(x, y, z))), k)
	}));
	if w == 0.0 { Mat4::ZERO } else { Mat4::from_scale_rotation_translation(size / w, turn, at / w) }
}

/// Map in parallel when it is worth it.
pub fn par<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync + Send) -> Vec<T> {
	if n < 1 << 13 {
		return (0..n).map(f).collect();
	}
	let mut v = Vec::with_capacity(n);
	(0..n).into_par_iter().with_min_len(1 << 11).map(f).collect_into_vec(&mut v);
	v
}
/// One array made of pieces of different length, each filled on its own.
pub fn pieces<T: Send + Copy + Default>(sizes: &[u32], f: impl Fn(usize, &mut [T]) + Sync) -> Vec<T> {
	let total: usize = sizes.iter().map(|s| *s as usize).sum();
	let mut out = vec![T::default(); total];
	if total < 1 << 13 {
		let mut at = 0;
		for (i, s) in sizes.iter().enumerate() {
			f(i, &mut out[at..at + *s as usize]);
			at += *s as usize;
		}
		return out;
	}
	let mut parts: Vec<(usize, &mut [T])> = Vec::with_capacity(sizes.len());
	let mut rest = &mut out[..];
	for (i, s) in sizes.iter().enumerate() {
		let (a, b) = rest.split_at_mut(*s as usize);
		parts.push((i, a));
		rest = b;
	}
	let min = (sizes.len() / 512).max(1);
	parts.into_par_iter().with_min_len(min).for_each(|(i, s)| f(i, s));
	out
}
/// `[a, b, c]` to `[0, a, a + b, a + b + c]`.
pub fn offsets(sizes: impl IntoIterator<Item = u32>) -> Vec<u32> {
	let mut at = 0;
	std::iter::once(0)
		.chain(sizes.into_iter().map(|s| {
			at += s;
			at
		}))
		.collect()
}

/// Rows of numbers of different length.
#[derive(Clone, Default, Debug)]
pub struct Csr {
	pub start: Vec<u32>,
	pub list: Vec<u32>,
}
impl Csr {
	/// `items` gives (row, value) and is walked twice; values keep their order.
	pub fn new<I: Iterator<Item = (u32, u32)>>(rows: usize, items: impl Fn() -> I) -> Csr {
		let mut start = vec![0u32; rows + 1];
		for (r, _) in items() {
			start[r as usize + 1] += 1;
		}
		for i in 0..rows {
			start[i + 1] += start[i];
		}
		let mut at = start.clone();
		let mut list = vec![0u32; start[rows] as usize];
		for (r, v) in items() {
			let p = &mut at[r as usize];
			list[*p as usize] = v;
			*p += 1;
		}
		Csr { start, list }
	}
	#[inline(always)]
	pub fn row(&self, i: usize) -> &[u32] {
		&self.list[self.start[i] as usize..self.start[i + 1] as usize]
	}
	pub fn rows(&self) -> usize {
		self.start.len().saturating_sub(1)
	}
}

/// How new elements are made of old ones: every row lists sources with weights.
#[derive(Clone, Default)]
pub struct Mixer {
	pub start: Vec<u32>,
	pub from: Vec<(u32, f32)>,
}
impl Mixer {
	pub fn new() -> Self {
		Mixer { start: vec![0], from: Vec::new() }
	}
	pub fn push(&mut self, src: &[(u32, f32)]) {
		self.from.extend_from_slice(src);
		self.start.push(self.from.len() as u32);
	}
	pub fn copy(&mut self, i: u32) {
		self.push(&[(i, 1.0)]);
	}
	pub fn row(&self, i: usize) -> &[(u32, f32)] {
		&self.from[self.start[i] as usize..self.start[i + 1] as usize]
	}
	pub fn len(&self) -> usize {
		self.start.len() - 1
	}
	pub fn is_empty(&self) -> bool {
		self.len() == 0
	}
	pub fn run<T: Blend>(&self, v: &[T]) -> Vec<T> {
		par(self.len(), |i| {
			let r = self.row(i);
			if let [(a, _)] = r { v[*a as usize] } else { T::blend(r.iter().map(|&(a, w)| (v[a as usize], w))) }
		})
	}
	pub fn col(&self, c: &Col) -> Col {
		same_col!(c, b => self.run(b))
	}
}
/// Every element of the new column blends rows of fixed size: triangles, segments.
pub fn blend_rows<const N: usize>(c: &Col, rows: &[([u32; N], [f32; N])]) -> Col {
	same_col!(c, b => par(rows.len(), |i| {
		let (k, w) = &rows[i];
		Blend::blend(k.iter().zip(w).map(|(k, w)| (b.get(*k as usize).copied().unwrap_or_default(), *w)))
	}))
}
pub fn gather_attrs(a: &Attrs, map: &[u32]) -> Attrs {
	a.iter().map(|(k, v)| (k.clone(), v.gather(map))).collect()
}
pub fn blend_attrs<const N: usize>(a: &Attrs, rows: &[([u32; N], [f32; N])]) -> Attrs {
	a.iter().map(|(k, v)| (k.clone(), blend_rows(v, rows))).collect()
}

// ---- mesh attributes
/// Whole numbers of an attribute; nothing when it holds something else.
pub fn whole(a: &AttrData) -> r3d_core::Buf<i32> {
	if let AttrData::I32(b) = a { b.clone() } else { Default::default() }
}
pub fn col_of(a: &AttrData) -> Col {
	match a {
		AttrData::Bool(b) => Col::Bool(par(b.len(), |i| b[i] != 0).into()),
		AttrData::I32(b) => Col::Int(b.clone()),
		AttrData::F32(b) => Col::Float(b.clone()),
		AttrData::Vec2(b) => Col::Vec(par(b.len(), |i| b[i].extend(0.0)).into()),
		AttrData::Vec3(b) => Col::Vec(b.clone()),
		AttrData::Vec4(b) => Col::Color(b.clone()),
	}
}
/// Meshes have no matrices, and keep rotations as four numbers.
pub fn data_of(c: &Col) -> Option<AttrData> {
	Some(match c {
		Col::Bool(b) => AttrData::Bool(par(b.len(), |i| b[i] as u8).into()),
		Col::Int(b) => AttrData::I32(b.clone()),
		Col::Float(b) => AttrData::F32(b.clone()),
		Col::Vec(b) => AttrData::Vec3(b.clone()),
		Col::Color(b) => AttrData::Vec4(b.clone()),
		Col::Rot(b) => AttrData::Vec4(par(b.len(), |i| Vec4::from(b[i])).into()),
		Col::Mat(_) => return None,
	})
}
pub fn flat2(c: &Col) -> AttrData {
	let v: Buf<Vec3> = Arr::Many(c.clone()).typed::<Vec3>().buf(c.len());
	AttrData::Vec2(par(v.len(), |i| v[i].truncate()).into())
}
/// Change the values of a mesh attribute and keep its type.
pub fn remap(a: &AttrData, f: impl Fn(&Col) -> Col) -> AttrData {
	let c = f(&col_of(a));
	if let AttrData::Vec2(_) = a { flat2(&c) } else { data_of(&c).unwrap() }
}
pub fn gather_data(a: &AttrData, map: &[u32]) -> AttrData {
	match a {
		AttrData::Bool(b) => AttrData::Bool(r3d_nodes::field::gather(b, map).into()),
		AttrData::Vec2(b) => AttrData::Vec2(r3d_nodes::field::gather(b, map).into()),
		a => remap(a, |c| c.gather(map)),
	}
}
/// A rotation may have been stored as four numbers.
pub fn as_kind(a: Arr, k: Kind) -> Arr {
	if k == Kind::Rot && a.kind() == Kind::Color {
		return match a {
			Arr::One(Cell::Color(v)) => Arr::One(Cell::Rot(unit(v))),
			Arr::Many(Col::Color(b)) => Arr::from(par(b.len(), |i| unit(b[i]))),
			a => a,
		};
	}
	a.to(k)
}
fn unit(v: Vec4) -> Quat {
	if v.length_squared() < 1e-12 { Quat::IDENTITY } else { Quat::from_vec4(v.normalize()) }
}

/// Numbers that look random, the same for the same input everywhere.
pub fn hash(x: impl std::hash::Hash) -> u64 {
	use std::hash::Hasher;
	let mut h = rustc_hash::FxHasher::default();
	x.hash(&mut h);
	mix64(h.finish())
}
/// Finaliser of SplitMix64 (Steele et al. 2014).
#[inline(always)]
pub fn mix64(mut x: u64) -> u64 {
	x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
	x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
	x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
	x ^ (x >> 31)
}
/// A stream of random numbers from a seed.
#[derive(Clone, Copy)]
pub struct Rng(pub u64);
impl Rng {
	pub fn new(a: u64, b: u64) -> Rng {
		Rng(mix64(a.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ mix64(b)))
	}
	#[inline(always)]
	pub fn bits(&mut self) -> u64 {
		self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
		mix64(self.0)
	}
	#[inline(always)]
	pub fn f(&mut self) -> f32 {
		(self.bits() >> 40) as f32 * (1.0 / (1u64 << 24) as f32)
	}
	/// Three numbers for the price of one.
	#[inline(always)]
	pub fn f3(&mut self) -> Vec3 {
		let x = self.bits();
		const K: f32 = 1.0 / (1u32 << 21) as f32;
		Vec3::new((x >> 43) as f32, ((x >> 22) & 0x1f_ffff) as f32, ((x >> 1) & 0x1f_ffff) as f32) * K
	}
	pub fn f2(&mut self) -> Vec2 {
		self.f3().truncate()
	}
}
/// Abramowitz & Stegun 4.4.45: good to 7e-5, which is plenty for weights.
#[inline(always)]
pub fn acos_fast(x: f32) -> f32 {
	let a = x.abs().min(1.0);
	let r = (1.0 - a).sqrt() * (1.570_728_8 + a * (-0.212_114_4 + a * (0.074_261 - 0.018_729_3 * a)));
	if x < 0.0 { std::f32::consts::PI - r } else { r }
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn turns_and_sizes_blend_on_their_own() {
		let q = |a: f32| Quat::from_rotation_z(a);
		assert!(Quat::blend([(q(0.0), 1.0), (q(2.0), 3.0)].into_iter()).angle_between(q(1.5)) < 1e-3);
		assert!(Quat::blend([0.1, 0.5, 1.8].map(|a| (q(a), 1.0)).into_iter()).angle_between(q(0.8)) < 1e-3);
		// a quarter turn halfway keeps its size, which a mean of the numbers would not
		let m = Mat4::blend([(Mat4::IDENTITY, 1.0), (Mat4::from_scale_rotation_translation(Vec3::splat(3.0), q(std::f32::consts::FRAC_PI_2), Vec3::X), 1.0)].into_iter());
		let (s, r, p) = m.to_scale_rotation_translation();
		assert!(s.distance(Vec3::splat(2.0)) < 1e-4 && r.angle_between(q(std::f32::consts::FRAC_PI_4)) < 1e-3 && p.distance(Vec3::X * 0.5) < 1e-5);
	}
}
