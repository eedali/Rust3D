//! Fields: values that differ from element to element, computed only when somebody asks. A field is a small graph of
//! operations over columns; asking for one runs it in parallel over blocks that stay in the cache, with everything that is
//! the same for all elements worked out beforehand.
mod nodes;
mod run;

pub use nodes::init;
pub use run::{Closure, Emit, Frame, Host, Run, Val, Warning, items, of_input, partner, register, registered, val_from};

use glam::{EulerRot, Mat4, Quat, Vec3, Vec4};
use r3d_core::defs::SocketKind;
use r3d_core::{Buf, Value};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::any::Any;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Kind {
	#[default]
	Float,
	Int,
	Bool,
	Vec,
	Color,
	Rot,
	Mat,
}
impl Kind {
	pub fn of(k: SocketKind) -> Option<Kind> {
		Some(match k {
			SocketKind::Float | SocketKind::Any => Kind::Float,
			SocketKind::Int => Kind::Int,
			SocketKind::Bool => Kind::Bool,
			SocketKind::Vector => Kind::Vec,
			SocketKind::Color => Kind::Color,
			SocketKind::Rotation => Kind::Rot,
			SocketKind::Matrix => Kind::Mat,
			_ => return None,
		})
	}
	pub fn socket(self) -> SocketKind {
		[SocketKind::Float, SocketKind::Int, SocketKind::Bool, SocketKind::Vector, SocketKind::Color, SocketKind::Rotation, SocketKind::Matrix][self as usize]
	}
	pub fn parse(s: &str) -> Kind {
		SocketKind::from_name(s).and_then(Kind::of).unwrap_or_default()
	}
	pub fn name(self) -> &'static str {
		self.socket().name()
	}
}

macro_rules! kinds {
	($($k:ident $t:ty),*) => {
		/// One value of any kind.
		#[derive(Clone, Copy, Debug, PartialEq)]
		pub enum Cell { $($k($t)),* }
		/// A whole column.
		#[derive(Clone, Debug, PartialEq)]
		pub enum Col { $($k(Buf<$t>)),* }
		/// Room for one block of results.
		pub enum Block { $($k(Vec<$t>)),* }
		#[derive(Clone, Copy)]
		#[doc(hidden)]
		pub enum View<'a> { $($k(&'a [$t])),* }
		impl Cell {
			pub fn kind(&self) -> Kind { match self { $(Cell::$k(_) => Kind::$k),* } }
			pub fn zero(k: Kind) -> Cell { match k { $(Kind::$k => Cell::$k(Default::default())),* } }
			fn fill(&self, n: usize) -> Block { match self { $(Cell::$k(v) => Block::$k(vec![*v; n])),* } }
			pub fn col(&self, n: usize) -> Col { match self { $(Cell::$k(v) => Col::$k(vec![*v; n].into())),* } }
		}
		impl Col {
			pub fn kind(&self) -> Kind { match self { $(Col::$k(_) => Kind::$k),* } }
			pub fn len(&self) -> usize { match self { $(Col::$k(b) => b.len()),* } }
			pub fn is_empty(&self) -> bool { self.len() == 0 }
			pub fn get(&self, i: usize) -> Cell { match self { $(Col::$k(b) => Cell::$k(b.get(i).copied().unwrap_or_default())),* } }
			fn view(&self, a: usize, b: usize) -> View<'_> { match self { $(Col::$k(x) => View::$k(&x[a..b])),* } }
			/// Element i of the result is element `map[i]` of this; out of range = zero.
			pub fn gather(&self, map: &[u32]) -> Col { match self { $(Col::$k(b) => Col::$k(gather(b, map).into())),* } }
			pub fn key(&self) -> usize { match self { $(Col::$k(b) => b.key()),* } }
		}
		impl Block {
			fn new(k: Kind) -> Block { match k { $(Kind::$k => Block::$k(vec![Default::default(); BLOCK])),* } }
			fn view(&self) -> View<'_> { match self { $(Block::$k(x) => View::$k(x)),* } }
		}
		$(impl Elem for $t {
			const KIND: Kind = Kind::$k;
			fn cell(self) -> Cell { Cell::$k(self) }
			fn uncell(c: &Cell) -> Option<Self> { if let Cell::$k(v) = c { Some(*v) } else { None } }
			fn col(v: Buf<Self>) -> Col { Col::$k(v) }
			fn uncol(c: &Col) -> Option<&Buf<Self>> { if let Col::$k(v) = c { Some(v) } else { None } }
			fn block(b: &mut Block) -> &mut [Self] { if let Block::$k(v) = b { v } else { panic!("block of another kind") } }
			fn view<'a>(v: &View<'a>) -> &'a [Self] { if let View::$k(v) = v { v } else { panic!("column of another kind") } }
		})*
	};
}
kinds!(Float f32, Int i32, Bool bool, Vec Vec3, Color Vec4, Rot Quat, Mat Mat4);


pub trait Elem: Copy + Default + PartialEq + Send + Sync + bytemuck::Zeroable + std::fmt::Debug + 'static {
	const KIND: Kind;
	fn cell(self) -> Cell;
	fn uncell(c: &Cell) -> Option<Self>;
	fn col(v: Buf<Self>) -> Col;
	fn uncol(c: &Col) -> Option<&Buf<Self>>;
	fn block(b: &mut Block) -> &mut [Self];
	#[doc(hidden)]
	fn view<'a>(v: &View<'a>) -> &'a [Self];
}
/// Elements per block: a dozen registers of vectors fit the second level cache.
const BLOCK: usize = 1024;

/// Element i of the result is `b[map[i]]`, the default when out of range.
pub fn gather<T: Copy + Default + Send + Sync>(b: &[T], map: &[u32]) -> Vec<T> {
	if map.len() < 1 << 15 {
		return map.iter().map(|&i| b.get(i as usize).copied().unwrap_or_default()).collect();
	}
	let mut out = Vec::with_capacity(map.len());
	map.par_iter().with_min_len(1 << 13).map(|&i| b.get(i as usize).copied().unwrap_or_default()).collect_into_vec(&mut out);
	out
}

/// A column, or one value for everybody.
#[derive(Clone, Debug, PartialEq)]
pub enum Arr {
	One(Cell),
	Many(Col),
}
impl Arr {
	pub fn kind(&self) -> Kind {
		match self {
			Arr::One(c) => c.kind(),
			Arr::Many(c) => c.kind(),
		}
	}
	pub fn get(&self, i: usize) -> Cell {
		match self {
			Arr::One(c) => *c,
			Arr::Many(c) => c.get(i),
		}
	}
	pub fn col(&self, n: usize) -> Col {
		match self {
			Arr::One(c) => c.col(n),
			Arr::Many(c) => c.clone(),
		}
	}
	pub fn gather(&self, map: &[u32]) -> Arr {
		match self {
			Arr::One(_) => self.clone(),
			Arr::Many(c) => Arr::Many(c.gather(map)),
		}
	}
	/// In another kind, element by element.
	pub fn to(&self, k: Kind) -> Arr {
		if self.kind() == k {
			return self.clone();
		}
		match self {
			Arr::One(c) => Arr::One(convert(*c, k)),
			Arr::Many(c) => {
				let n = c.len();
				evaluate(&Nothing(n), &[&Field::column(c.clone()).to(k)]).pop().unwrap()
			}
		}
	}
	/// Typed access.
	pub fn typed<T: Elem>(&self) -> Vals<T> {
		match self.to(T::KIND) {
			Arr::One(c) => Vals { one: T::uncell(&c).unwrap(), many: None },
			Arr::Many(c) => Vals { one: T::default(), many: T::uncol(&c).cloned() },
		}
	}
}
/// Values by element, typed.
#[derive(Clone, Debug)]
pub struct Vals<T: Elem> {
	pub one: T,
	pub many: Option<Buf<T>>,
}
impl<T: Elem> Vals<T> {
	#[inline(always)]
	pub fn at(&self, i: usize) -> T {
		match &self.many {
			Some(m) => m[i],
			None => self.one,
		}
	}
	pub fn buf(&self, n: usize) -> Buf<T> {
		self.many.clone().unwrap_or_else(|| vec![self.one; n].into())
	}
	pub fn is_one(&self, v: T) -> bool {
		self.many.is_none() && self.one == v
	}
	pub fn arr(self) -> Arr {
		match self.many {
			Some(m) => Arr::Many(T::col(m)),
			None => Arr::One(self.one.cell()),
		}
	}
}
impl<T: Elem> From<Vec<T>> for Arr {
	fn from(v: Vec<T>) -> Arr {
		Arr::Many(T::col(v.into()))
	}
}
impl<T: Elem> From<T> for Arr {
	fn from(v: T) -> Arr {
		Arr::One(v.cell())
	}
}

/// Where a field is evaluated: the points of a mesh, a list of places, one lonely value.
pub trait Space: Send + Sync {
	fn len(&self) -> usize;
	fn is_empty(&self) -> bool {
		self.len() == 0
	}
	/// A named column: `position`, `normal`, `uv`, `id` and whatever the thing carries.
	fn named(&self, name: &str) -> Option<Arr>;
	/// The real thing, for inputs that need to know more.
	fn any(&self) -> &dyn Any;
}
/// Elements without properties.
pub struct Nothing(pub usize);
impl Space for Nothing {
	fn len(&self) -> usize {
		self.0
	}
	fn named(&self, _: &str) -> Option<Arr> {
		None
	}
	fn any(&self) -> &dyn Any {
		self
	}
}
/// A list of places with named columns: baking, brushes, displacement.
#[derive(Default)]
pub struct Places {
	pub n: usize,
	pub columns: FxHashMap<String, Arr>,
}
impl Space for Places {
	fn len(&self) -> usize {
		self.n
	}
	fn named(&self, name: &str) -> Option<Arr> {
		self.columns.get(name).cloned()
	}
	fn any(&self) -> &dyn Any {
		self
	}
}

/// A field that looks at the space: an attribute, a normal, a neighbour.
pub trait Input: Send + Sync {
	fn column(&self, at: &dyn Space) -> Arr;
	/// Inputs with equal keys are read once; empty = never shared.
	fn key(&self) -> String {
		String::new()
	}
	/// The grid or list whose values this is: a field of it can be worked out again for all its elements.
	fn thing(&self) -> Option<Arc<dyn Any + Send + Sync>> {
		None
	}
}
struct Named(String, Cell);
impl Input for Named {
	fn column(&self, at: &dyn Space) -> Arr {
		at.named(&self.0).unwrap_or(Arr::One(self.1))
	}
	fn key(&self) -> String {
		format!("{}{:?}", self.0, self.1)
	}
}
struct Fetch<F>(String, F);
impl<F: Fn(&dyn Space) -> Arr + Send + Sync> Input for Fetch<F> {
	fn column(&self, at: &dyn Space) -> Arr {
		(self.1)(at)
	}
	fn key(&self) -> String {
		self.0.clone()
	}
}

/// What a kernel gets: columns of equal length and where in the whole they start.
pub struct Args<'a> {
	cols: &'a [(View<'a>, bool)],
	pub start: usize,
	pub n: usize,
}
impl<'a> Args<'a> {
	pub fn get<T: Elem>(&self, i: usize) -> &'a [T] {
		&T::view(&self.cols[i].0)[..self.n]
	}
	/// Is this argument the same for all elements?
	pub fn same(&self, i: usize) -> bool {
		self.cols[i].1
	}
}
type Kernel = Box<dyn Fn(&Args, &mut Block) + Send + Sync>;
enum Op {
	One(Cell),
	Col(Col),
	Input(Box<dyn Input>),
	Map(Kernel, Vec<Field>),
}
struct Code {
	kind: Kind,
	op: Op,
}
#[derive(Clone)]
pub struct Field(Arc<Code>);
impl std::fmt::Debug for Field {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match &self.0.op {
			Op::One(c) => write!(f, "{c:?}"),
			_ => write!(f, "Field<{}>", self.0.kind.name()),
		}
	}
}
impl<T: Elem> From<T> for Field {
	fn from(v: T) -> Field {
		Field::one(v.cell())
	}
}

impl Field {
	fn new(kind: Kind, op: Op) -> Field {
		Field(Arc::new(Code { kind, op }))
	}
	pub fn one(c: Cell) -> Field {
		Field::new(c.kind(), Op::One(c))
	}
	pub fn column(c: Col) -> Field {
		Field::new(c.kind(), Op::Col(c))
	}
	pub fn arr(a: Arr) -> Field {
		match a {
			Arr::One(c) => Field::one(c),
			Arr::Many(c) => Field::column(c),
		}
	}
	/// A named column of the space, zero where there is none.
	pub fn named(kind: Kind, name: &str) -> Field {
		Field::named_or(name, Cell::zero(kind))
	}
	pub fn named_or(name: &str, missing: Cell) -> Field {
		Field::new(missing.kind(), Op::Input(Box::new(Named(name.into(), missing))))
	}
	pub fn position() -> Field {
		Field::named(Kind::Vec, "position")
	}
	pub fn normal() -> Field {
		Field::named(Kind::Vec, "normal")
	}
	pub fn index() -> Field {
		Field::kernel(Kind::Int, vec![], |a, o| {
			let o = i32::block(o);
			for (i, v) in o.iter_mut().enumerate().take(a.n) {
				*v = (a.start + i) as i32;
			}
		})
	}
	/// Something only the space can tell. Equal keys are asked once; an empty key means never shared.
	pub fn fetch(kind: Kind, key: impl Into<String>, f: impl Fn(&dyn Space) -> Arr + Send + Sync + 'static) -> Field {
		Field::new(kind, Op::Input(Box::new(Fetch(key.into(), f))))
	}
	pub fn input(kind: Kind, i: impl Input + 'static) -> Field {
		Field::new(kind, Op::Input(Box::new(i)))
	}
	/// Own code over whole blocks.
	pub fn kernel(kind: Kind, args: Vec<Field>, f: impl Fn(&Args, &mut Block) + Send + Sync + 'static) -> Field {
		let fixed = !args.is_empty() && args.iter().all(|a| a.fixed().is_some());
		let r = Field::new(kind, Op::Map(Box::new(f), args));
		if fixed {
			let a = evaluate(&Nothing(1), &[&r]).pop().unwrap();
			return Field::one(a.get(0));
		}
		r
	}
	pub fn kind(&self) -> Kind {
		self.0.kind
	}
	/// The value when it is the same everywhere.
	pub fn fixed(&self) -> Option<Cell> {
		if let Op::One(c) = self.0.op { Some(c) } else { None }
	}
	pub fn fixed_as<T: Elem>(&self) -> Option<T> {
		self.to(T::KIND).fixed().and_then(|c| T::uncell(&c))
	}
	pub fn to(&self, k: Kind) -> Field {
		let f = self.kind();
		if f == k {
			return self.clone();
		}
		if let Some(c) = self.fixed() {
			return Field::one(convert(c, k));
		}
		macro_rules! by {
			($a:ty, $b:ty, $f:expr) => {
				self.map(move |v: $a| -> $b { $f(v) })
			};
		}
		use Kind::*;
		match (f, k) {
			(Float, Int) => by!(f32, i32, |v| v as i32),
			(Float, Bool) => by!(f32, bool, |v| v > 0.0),
			(Float, Vec) => by!(f32, Vec3, Vec3::splat),
			(Float, Color) => by!(f32, Vec4, |v| Vec3::splat(v).extend(1.0)),
			(Int, Float) => by!(i32, f32, |v| v as f32),
			(Int, Bool) => by!(i32, bool, |v| v > 0),
			(Int, Vec) => by!(i32, Vec3, |v| Vec3::splat(v as f32)),
			(Bool, Float) => by!(bool, f32, |v| v as u8 as f32),
			(Bool, Int) => by!(bool, i32, |v| v as i32),
			(Vec, Float) => by!(Vec3, f32, mean3),
			(Vec, Color) => by!(Vec3, Vec4, |v: Vec3| v.extend(1.0)),
			(Color, Vec) => by!(Vec4, Vec3, |v: Vec4| v.truncate()),
			(Color, Float) => by!(Vec4, f32, |v: Vec4| crate::tex::lum(v.truncate())),
			(Vec, Rot) => by!(Vec3, Quat, euler),
			(Rot, Vec) => by!(Quat, Vec3, to_euler),
			(Rot, Mat) => by!(Quat, Mat4, Mat4::from_quat),
			(Mat, Rot) => by!(Mat4, Quat, turn_of),
			_ => Field::kernel(k, vec![self.clone()], move |a, o| {
				for i in 0..a.n {
					set(o, i, convert(cell_of(&a.cols[0].0, i), k));
				}
			}),
		}
	}
	pub fn map<A: Elem, R: Elem>(&self, f: impl Fn(A) -> R + Send + Sync + 'static) -> Field {
		Field::kernel(R::KIND, vec![self.to(A::KIND)], move |a, o| {
			let x = a.get::<A>(0);
			for (o, x) in R::block(o).iter_mut().zip(x) {
				*o = f(*x);
			}
		})
	}
	pub fn zip<A: Elem, B: Elem, R: Elem>(&self, b: &Field, f: impl Fn(A, B) -> R + Send + Sync + 'static) -> Field {
		Field::kernel(R::KIND, vec![self.to(A::KIND), b.to(B::KIND)], move |a, o| {
			let (x, y) = (a.get::<A>(0), a.get::<B>(1));
			for ((o, x), y) in R::block(o).iter_mut().zip(x).zip(y) {
				*o = f(*x, *y);
			}
		})
	}
	pub fn zip3<A: Elem, B: Elem, C: Elem, R: Elem>(a: &Field, b: &Field, c: &Field, f: impl Fn(A, B, C) -> R + Send + Sync + 'static) -> Field {
		Field::kernel(R::KIND, vec![a.to(A::KIND), b.to(B::KIND), c.to(C::KIND)], move |a, o| {
			let (x, y, z) = (a.get::<A>(0), a.get::<B>(1), a.get::<C>(2));
			for (((o, x), y), z) in R::block(o).iter_mut().zip(x).zip(y).zip(z) {
				*o = f(*x, *y, *z);
			}
		})
	}
	/// `b` where `cond`, else `a`.
	pub fn select(cond: &Field, a: &Field, b: &Field) -> Field {
		if let Some(c) = cond.fixed_as::<bool>() {
			return if c { b.to(a.kind()) } else { a.clone() };
		}
		macro_rules! pick {
			($($k:ident $t:ty),*) => { match a.kind() { $(Kind::$k => Field::zip3(cond, a, b, |c: bool, a: $t, b: $t| if c { b } else { a })),* } };
		}
		pick!(Float f32, Int i32, Bool bool, Vec Vec3, Color Vec4, Rot Quat, Mat Mat4)
	}
	/// The grid or list this field is, without any change.
	pub fn itself<T: Any + Send + Sync>(&self) -> Option<Arc<T>> {
		if let Op::Input(i) = &self.0.op { i.thing()?.downcast().ok() } else { None }
	}
	/// The grids or lists of a kind this field is made from.
	pub fn things<T: Any + Send + Sync>(&self) -> Vec<Arc<T>> {
		let mut out = Vec::new();
		let mut seen = rustc_hash::FxHashSet::default();
		let mut todo = vec![self];
		while let Some(f) = todo.pop() {
			if !seen.insert(Arc::as_ptr(&f.0)) {
				continue;
			}
			match &f.0.op {
				Op::Input(i) => {
					if let Some(t) = i.thing().and_then(|t| t.downcast::<T>().ok()) {
						out.push(t);
					}
				}
				Op::Map(_, a) => todo.extend(a.iter().rev()),
				_ => {}
			}
		}
		out
	}
	/// Every input this field reads, for checks.
	pub fn is_constant(&self) -> bool {
		self.fixed().is_some()
	}
}

fn cell_of(v: &View, i: usize) -> Cell {
	match v {
		View::Float(x) => Cell::Float(x[i]),
		View::Int(x) => Cell::Int(x[i]),
		View::Bool(x) => Cell::Bool(x[i]),
		View::Vec(x) => Cell::Vec(x[i]),
		View::Color(x) => Cell::Color(x[i]),
		View::Rot(x) => Cell::Rot(x[i]),
		View::Mat(x) => Cell::Mat(x[i]),
	}
}
fn set(b: &mut Block, i: usize, c: Cell) {
	match (b, c) {
		(Block::Float(b), Cell::Float(v)) => b[i] = v,
		(Block::Int(b), Cell::Int(v)) => b[i] = v,
		(Block::Bool(b), Cell::Bool(v)) => b[i] = v,
		(Block::Vec(b), Cell::Vec(v)) => b[i] = v,
		(Block::Color(b), Cell::Color(v)) => b[i] = v,
		(Block::Rot(b), Cell::Rot(v)) => b[i] = v,
		(Block::Mat(b), Cell::Mat(v)) => b[i] = v,
		_ => {}
	}
}
fn mean3(v: Vec3) -> f32 {
	(v.x + v.y + v.z) * (1.0 / 3.0)
}
/// Rotation from XYZ angles, as everywhere in the program.
pub fn euler(e: Vec3) -> Quat {
	Quat::from_euler(EulerRot::ZYX, e.z, e.y, e.x)
}
/// Two sets of angles stand for one rotation: the one that turns less.
pub fn to_euler(q: Quat) -> Vec3 {
	use std::f32::consts::PI;
	let (z, y, x) = q.to_euler(EulerRot::ZYX);
	let a = Vec3::new(x, y, z);
	let far = |v: f32| if v > 0.0 { v - PI } else { v + PI };
	let b = Vec3::new(far(x), if y > 0.0 { PI - y } else { -PI - y }, far(z));
	let sum = |v: Vec3| v.abs().element_sum();
	if sum(b) < sum(a) { b } else { a }
}
/// The turn of a matrix without its size: the one with its angles round X, Y and Z, which also decides what a slanted or
/// mirrored one gives.
pub fn turn_of(m: Mat4) -> Quat {
	let [x, y, z] = [m.x_axis, m.y_axis, m.z_axis].map(|a| a.truncate().normalize_or_zero());
	let c = x.x.hypot(x.y);
	let up = f32::atan2(-x.z, c);
	let q = euler(if c > 2e-6 { Vec3::new(y.z.atan2(z.z), up, x.y.atan2(x.x)) } else { Vec3::new(f32::atan2(-z.y, y.y), up, 0.0) });
	if q.is_finite() && x != Vec3::ZERO && y != Vec3::ZERO && z != Vec3::ZERO { q } else { Quat::IDENTITY }
}
/// The usual conversions between kinds: brightness of a colour, mean of a vector, angles of a rotation.
pub fn convert(c: Cell, k: Kind) -> Cell {
	let f = |v: f32| match k {
		Kind::Float => Cell::Float(v),
		Kind::Int => Cell::Int(v as i32),
		Kind::Bool => Cell::Bool(v > 0.0),
		Kind::Vec => Cell::Vec(Vec3::splat(v)),
		Kind::Color => Cell::Color(Vec3::splat(v).extend(1.0)),
		Kind::Rot => Cell::Rot(euler(Vec3::splat(v))),
		Kind::Mat => Cell::Mat(Mat4::IDENTITY),
	};
	match (c, k) {
		(c, k) if c.kind() == k => c,
		(Cell::Float(v), _) => f(v),
		(Cell::Int(v), Kind::Bool) => Cell::Bool(v > 0),
		(Cell::Int(v), _) => f(v as f32),
		(Cell::Bool(v), _) => f(v as u8 as f32),
		(Cell::Vec(v), Kind::Color) => Cell::Color(v.extend(1.0)),
		(Cell::Vec(v), Kind::Rot) => Cell::Rot(euler(v)),
		(Cell::Vec(v), Kind::Bool) => Cell::Bool(v != Vec3::ZERO),
		(Cell::Vec(v), Kind::Mat) => Cell::Mat(Mat4::from_translation(v)),
		(Cell::Vec(v), _) => f(mean3(v)),
		(Cell::Color(v), Kind::Vec) => Cell::Vec(v.truncate()),
		(Cell::Color(v), Kind::Rot) => Cell::Rot(euler(v.truncate())),
		(Cell::Color(v), _) => f(crate::tex::lum(v.truncate())),
		(Cell::Rot(q), Kind::Vec) => Cell::Vec(to_euler(q)),
		(Cell::Rot(q), Kind::Mat) => Cell::Mat(Mat4::from_quat(q)),
		(Cell::Mat(m), Kind::Rot) => Cell::Rot(turn_of(m)),
		(Cell::Mat(m), Kind::Vec) => Cell::Vec(m.w_axis.truncate()),
		_ => f(0.0),
	}
}
/// A setting or socket value as a cell of a kind.
pub fn cell_from(v: &Value, k: Kind) -> Cell {
	match k {
		Kind::Float => Cell::Float(v.f32()),
		Kind::Int => Cell::Int(v.as_i64().unwrap_or(0).clamp(i32::MIN as i64, i32::MAX as i64) as i32),
		Kind::Bool => Cell::Bool(v.as_bool().unwrap_or_else(|| v.f32() > 0.0)),
		Kind::Vec => Cell::Vec(v.vec3()),
		Kind::Color => Cell::Color(v.vec4()),
		Kind::Rot => Cell::Rot(match v {
			Value::Vec4(q) => Quat::from_vec4(*q).normalize(),
			v => euler(v.vec3()),
		}),
		Kind::Mat => Cell::Mat(match v {
			Value::List(l) if l.len() == 16 => Mat4::from_cols_array(&std::array::from_fn(|i| l[i].f32())),
			_ => Mat4::IDENTITY,
		}),
	}
}

#[derive(Clone, Copy, Debug)]
enum Src {
	Reg(u32),
	Col(u32),
	One(u32),
}
struct Step<'a> {
	run: &'a Kernel,
	args: Vec<Src>,
	out: u32,
}
/// Compute fields over all elements of a space.
pub fn evaluate(space: &dyn Space, fields: &[&Field]) -> Vec<Arr> {
	let n = space.len();
	let mut seen: FxHashMap<*const Code, Src> = FxHashMap::default();
	let (mut cols, mut ones): (Vec<Col>, Vec<Cell>) = (Vec::new(), Vec::new());
	let mut keys: FxHashMap<(String, Kind), Src> = FxHashMap::default();
	let mut order: Vec<&Field> = Vec::new();
	// inputs first, then the operations in an order that has everything ready
	let mut stack: Vec<(&Field, bool)> = fields.iter().rev().map(|f| (*f, false)).collect();
	while let Some((f, ready)) = stack.pop() {
		let p = Arc::as_ptr(&f.0);
		if seen.contains_key(&p) {
			continue;
		}
		let mut leaf = |a: Arr| match a {
			Arr::One(c) => {
				ones.push(c);
				Src::One(ones.len() as u32 - 1)
			}
			Arr::Many(c) => {
				assert_eq!(c.len(), n, "a column of the wrong length");
				cols.push(c);
				Src::Col(cols.len() as u32 - 1)
			}
		};
		match &f.0.op {
			Op::One(c) => {
				seen.insert(p, leaf(Arr::One(*c)));
			}
			Op::Col(c) => {
				// a column made for other elements says nothing here
				let a = if c.len() == n { Arr::Many(c.clone()) } else { Arr::One(c.get(0)) };
				seen.insert(p, leaf(a));
			}
			Op::Input(i) => {
				let k = i.key();
				let s = match keys.get(&(k.clone(), f.0.kind)).filter(|_| !k.is_empty()) {
					Some(s) => *s,
					None => {
						let s = leaf(i.column(space).to(f.0.kind));
						keys.insert((k, f.0.kind), s);
						s
					}
				};
				seen.insert(p, s);
			}
			Op::Map(_, args) => {
				if ready {
					seen.insert(p, Src::Reg(order.len() as u32));
					order.push(f);
				} else {
					stack.push((f, true));
					stack.extend(args.iter().rev().map(|a| (a, false)));
				}
			}
		}
	}
	let src = |f: &Field| seen[&Arc::as_ptr(&f.0)];
	// registers are used again as soon as nobody needs what is in them
	let mut last = vec![0usize; order.len()];
	for (i, f) in order.iter().enumerate() {
		last[i] = i;
		if let Op::Map(_, args) = &f.0.op {
			for a in args {
				if let Src::Reg(r) = src(a) {
					last[r as usize] = i;
				}
			}
		}
	}
	for f in fields {
		if let Src::Reg(r) = src(f) {
			last[r as usize] = usize::MAX;
		}
	}
	let mut place = vec![0u32; order.len()];
	let mut regs: Vec<Kind> = Vec::new();
	let mut free: Vec<u32> = Vec::new();
	let mut steps: Vec<Step> = Vec::new();
	for (i, f) in order.iter().enumerate() {
		let Op::Map(run, args) = &f.0.op else { unreachable!() };
		let r = match free.iter().position(|r| regs[*r as usize] == f.0.kind) {
			Some(p) => free.swap_remove(p),
			None => {
				regs.push(f.0.kind);
				regs.len() as u32 - 1
			}
		};
		place[i] = r;
		let args: Vec<Src> = args.iter().map(|a| match src(a) { Src::Reg(x) => Src::Reg(place[x as usize]), s => s }).collect();
		steps.push(Step { run, args, out: r });
		free.extend((0..=i).filter(|&j| last[j] == i && (j == i || uses(f, order[j]))).map(|j| place[j]));
	}
	let mut want: Vec<(usize, u32, Kind)> = Vec::new();
	let mut out: Vec<Option<Arr>> = Vec::new();
	for (i, f) in fields.iter().enumerate() {
		out.push(match src(f) {
			Src::One(o) => Some(Arr::One(ones[o as usize])),
			Src::Col(c) => Some(Arr::Many(cols[c as usize].clone())),
			Src::Reg(r) => {
				want.push((i, place[r as usize], f.0.kind));
				None
			}
		});
	}
	if !want.is_empty() {
		let blocks = n.div_ceil(BLOCK);
		let broad: Vec<Block> = ones.iter().map(|c| c.fill(BLOCK.min(n.max(1)))).collect();
		let mut made: Vec<Sheet> = want.iter().map(|w| Sheet::new(w.2, n)).collect();
		{
			let mut rows: Vec<Vec<Part>> = (0..blocks).map(|_| Vec::with_capacity(want.len())).collect();
			for s in &mut made {
				s.split(&mut rows);
			}
			let work = |regs: &mut Vec<Block>, (b, row): (usize, &mut Vec<Part>)| {
				let start = b * BLOCK;
				let len = BLOCK.min(n - start);
				for s in &steps {
					let mut o = std::mem::replace(&mut regs[s.out as usize], Block::Bool(Vec::new()));
					// the block being written has been taken out, everything else is only read
					let ro: &Vec<Block> = regs;
					let v: Vec<(View, bool)> = s
						.args
						.iter()
						.map(|a| match a {
							Src::Reg(r) => (ro[*r as usize].view(), false),
							Src::Col(c) => (cols[*c as usize].view(start, start + len), false),
							Src::One(c) => (broad[*c as usize].view(), true),
						})
						.collect();
					(s.run)(&Args { cols: &v, start, n: len }, &mut o);
					regs[s.out as usize] = o;
				}
				for (p, w) in row.iter_mut().zip(&want) {
					p.take(&regs[w.1 as usize], len);
				}
			};
			let fresh = || regs.iter().map(|k| Block::new(*k)).collect::<Vec<_>>();
			if blocks < 4 {
				let mut r = fresh();
				rows.iter_mut().enumerate().for_each(|x| work(&mut r, x));
			} else {
				rows.par_iter_mut().enumerate().for_each_init(fresh, |r, x| work(r, x));
			}
		}
		for (w, s) in want.iter().zip(made) {
			out[w.0] = Some(Arr::Many(s.done()));
		}
	}
	out.into_iter().map(|a| a.unwrap()).collect()
}
fn uses(f: &Field, g: &Field) -> bool {
	if let Op::Map(_, args) = &f.0.op { args.iter().any(|a| Arc::ptr_eq(&a.0, &g.0)) } else { false }
}

macro_rules! sheets {
	($($k:ident $t:ty),*) => {
		/// A column being filled.
		enum Sheet { $($k(Vec<$t>)),* }
		enum Part<'a> { $($k(&'a mut [$t])),* }
		impl Sheet {
			fn new(k: Kind, n: usize) -> Sheet { match k { $(Kind::$k => Sheet::$k(bytemuck::zeroed_vec(n))),* } }
			fn split<'a>(&'a mut self, rows: &mut [Vec<Part<'a>>]) { match self { $(Sheet::$k(v) => v.chunks_mut(BLOCK).zip(rows).for_each(|(c, r)| r.push(Part::$k(c)))),* } }
			fn done(self) -> Col { match self { $(Sheet::$k(v) => Col::$k(v.into())),* } }
		}
		impl Part<'_> {
			fn take(&mut self, b: &Block, n: usize) { match (self, b) { $((Part::$k(p), Block::$k(b)) => p.copy_from_slice(&b[..n]),)* _ => unreachable!() } }
		}
	};
}
sheets!(Float f32, Int i32, Bool bool, Vec Vec3, Color Vec4, Rot Quat, Mat Mat4);

/// One field, typed.
pub fn eval<T: Elem>(space: &dyn Space, f: &Field) -> Vals<T> {
	evaluate(space, &[&f.to(T::KIND)]).pop().unwrap().typed()
}
/// Elements a selection field picks.
pub fn picked(space: &dyn Space, f: &Field) -> Vec<u32> {
	let v = eval::<bool>(space, f);
	match &v.many {
		Some(m) => m.iter().enumerate().filter(|x| *x.1).map(|x| x.0 as u32).collect(),
		None => (0..if v.one { space.len() as u32 } else { 0 }).collect(),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn places(n: usize) -> Places {
		let p: Vec<Vec3> = (0..n).map(|i| Vec3::new(i as f32, (i * 7 % 13) as f32, 1.0)).collect();
		Places { n, columns: [("position".to_string(), p.into())].into_iter().collect() }
	}
	#[test]
	fn shared_parts_and_registers() {
		for n in [0, 1, 5, 1024, 1025, 10_000] {
			let s = places(n);
			let p = Field::position();
			let x = p.map(|v: Vec3| v.x);
			let y = p.map(|v: Vec3| v.y);
			let mut f = x.clone();
			// a long chain that keeps using an early result
			for k in 0..20 {
				f = f.zip(&y, move |a: f32, b: f32| a + b * k as f32).zip(&x, |a: f32, b: f32| a - b * 0.5);
			}
			let i = Field::index().zip(&x, |i: i32, x: f32| i as f32 - x);
			let r = evaluate(&s, &[&f, &i, &p, &Field::from(3.0f32)]);
			let (f, i) = (r[0].typed::<f32>(), r[1].typed::<f32>());
			for e in 0..n {
				let (x, y) = (e as f32, (e * 7 % 13) as f32);
				let mut w = x;
				for k in 0..20 {
					w = w + y * k as f32 - x * 0.5;
				}
				assert!((f.at(e) - w).abs() < 1e-2 * w.abs().max(1.0), "{e}: {} {w}", f.at(e));
				assert_eq!(i.at(e), 0.0);
			}
			assert_eq!(r[3], Arr::One(Cell::Float(3.0)));
			if n > 0 {
				assert_eq!(r[2], s.columns["position"], "an input goes straight through");
			}
		}
	}
	#[test]
	fn constants_fold_and_kinds_convert() {
		let f = Field::from(2.0f32).zip(&Field::from(3i32), |a: f32, b: f32| a * b);
		assert_eq!(f.fixed(), Some(Cell::Float(6.0)));
		assert_eq!(f.to(Kind::Bool).fixed(), Some(Cell::Bool(true)));
		assert_eq!(convert(Cell::Vec(Vec3::new(1.0, 2.0, 6.0)), Kind::Float), Cell::Float(3.0));
		let q = euler(Vec3::new(0.3, -0.4, 1.2));
		assert!((to_euler(q) - Vec3::new(0.3, -0.4, 1.2)).length() < 1e-5);
		// a slanted matrix, as the reference takes it apart
		let m = Mat4::from_mat3(glam::Mat3::from_cols(Vec3::new(0.291, -0.4311, 1.2893), Vec3::new(1.505, 0.032, -0.4519), Vec3::new(0.7333, 0.4778, -1.0404)));
		assert!((to_euler(turn_of(m)) - Vec3::new(0.3594, -1.9543, 2.1645)).length() < 1e-3);
		let up = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2) * Quat::from_rotation_x(0.4);
		assert!(turn_of(Mat4::from_quat(up)).angle_between(up) < 2e-3);
		// of the two ways to say it the one that turns less
		assert!((to_euler(euler(Vec3::new(-0.4, 2.1, -0.7))) - Vec3::new(-0.4, 2.1, -0.7)).length() < 1e-5);
		// the same turn as the shader's euler3
		let m = glam::Mat3::from_quat(q);
		assert!((m.x_axis.z - 0.4f32.sin()).abs() < 1e-5);
		let s = places(3000);
		let v = eval::<bool>(&s, &Field::position().map(|v: Vec3| v.x as i32 % 2).to(Kind::Bool));
		assert!(v.at(1) && !v.at(2));
		assert_eq!(picked(&s, &Field::index().map(|i: i32| i == 77)), vec![77]);
	}
	#[test]
	#[ignore = "benchmark"]
	fn five_million() {
		let s = places(5_000_000);
		let p = Field::position();
		let f = p.map(|v: Vec3| v.length()).zip(&Field::index(), |a: f32, i: i32| (a * 0.01).fract() + i as f32 * 1e-6);
		let f = Field::zip3(&f, &p, &Field::from(2.0f32), |a: f32, p: Vec3, k: f32| p * a * k + Vec3::Z).map(|v: Vec3| v * v + 1.0);
		for _ in 0..3 {
			let t = std::time::Instant::now();
			let r = evaluate(&s, &[&f]);
			println!("field maths over 5M points: {:.2} ms", t.elapsed().as_secs_f64() * 1e3);
			assert!(r[0].typed::<Vec3>().at(17).is_finite());
		}
	}
}
