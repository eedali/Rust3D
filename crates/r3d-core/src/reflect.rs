//! Property access by path. Panels, animation, drivers, commands and MCP all go through this one door.
use crate::value::{DataKind, PropError, Value};
use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub enum PropKind {
	Bool,
	Int,
	Float,
	Vec(u8),
	Quat,
	Matrix,
	Str,
	/// (key, label) pairs
	Enum(Vec<(String, String)>),
	Ref(DataKind),
	Struct,
	List,
	Map,
	Any,
}

impl PropKind {
	pub fn name(&self) -> String {
		match self {
			PropKind::Bool => "bool".into(),
			PropKind::Int => "int".into(),
			PropKind::Float => "float".into(),
			PropKind::Vec(n) => format!("vec{n}"),
			PropKind::Quat => "quaternion".into(),
			PropKind::Matrix => "matrix4".into(),
			PropKind::Str => "string".into(),
			PropKind::Enum(o) => format!("enum({})", o.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join("|")),
			PropKind::Ref(k) => format!("ref({})", k.root()),
			PropKind::Struct => "struct".into(),
			PropKind::List => "list".into(),
			PropKind::Map => "map".into(),
			PropKind::Any => "any".into(),
		}
	}
}

#[derive(Clone, Debug)]
pub struct PropInfo {
	pub name: String,
	pub label: String,
	pub desc: String,
	/// length | angle | time | percent | temperature | power | ...
	pub unit: String,
	pub kind: PropKind,
	pub min: Option<f64>,
	pub max: Option<f64>,
	pub step: Option<f64>,
	pub color: bool,
	pub readonly: bool,
}

impl PropInfo {
	pub fn new(name: impl Into<String>, kind: PropKind) -> Self {
		let name = name.into();
		PropInfo { label: name.clone(), name, desc: String::new(), unit: String::new(), kind, min: None, max: None, step: None, color: false, readonly: false }
	}
}

pub trait Reflect {
	fn kind(&self) -> PropKind;
	fn value(&self) -> Value;
	fn assign(&mut self, v: &Value) -> Result<(), PropError>;
	fn child(&self, _key: &str) -> Option<&dyn Reflect> {
		None
	}
	fn child_mut(&mut self, _key: &str) -> Option<&mut dyn Reflect> {
		None
	}
	fn fields(&self) -> Vec<PropInfo> {
		Vec::new()
	}
	/// The text itself, if it is one: finding names must not copy them.
	fn text(&self) -> Option<&str> {
		None
	}
}

/// Escape a name for use as one path segment.
pub fn seg(name: &str) -> String {
	name.replace('%', "%25").replace('/', "%2F")
}
pub fn unseg(s: &str) -> String {
	s.replace("%2F", "/").replace("%2f", "/").replace("%25", "%")
}
pub fn split(path: &str) -> Vec<String> {
	path.split('/').filter(|s| !s.is_empty()).map(unseg).collect()
}

pub fn walk<'a>(root: &'a dyn Reflect, path: &[String]) -> Result<&'a dyn Reflect, PropError> {
	let mut cur = root;
	for (i, s) in path.iter().enumerate() {
		cur = cur.child(s).ok_or_else(|| PropError::NotFound(path[..=i].join("/")))?;
	}
	Ok(cur)
}
pub fn walk_mut<'a>(root: &'a mut dyn Reflect, path: &[String]) -> Result<&'a mut dyn Reflect, PropError> {
	let mut cur = root;
	for (i, s) in path.iter().enumerate() {
		cur = cur.child_mut(s).ok_or_else(|| PropError::NotFound(path[..=i].join("/")))?;
	}
	Ok(cur)
}

pub fn struct_value(s: &dyn Reflect) -> Value {
	Value::Map(s.fields().iter().filter_map(|f| s.child(&f.name).map(|c| (f.name.clone(), c.value()))).collect())
}
pub fn assign_struct(s: &mut dyn Reflect, v: &Value) -> Result<(), PropError> {
	let Value::Map(m) = v else { return Err(PropError::BadValue("expected an object with fields".into())) };
	for (k, x) in m {
		s.child_mut(k).ok_or_else(|| PropError::NotFound(k.clone()))?.assign(x)?;
	}
	Ok(())
}

fn bad(want: &str, v: &Value) -> PropError {
	PropError::BadValue(format!("expected {want}, got {}", v.to_json()))
}

macro_rules! num {
	($($t:ty, $k:ident, $get:ident);* $(;)?) => { $(impl Reflect for $t {
		fn kind(&self) -> PropKind { PropKind::$k }
		fn value(&self) -> Value { Value::from(*self) }
		fn assign(&mut self, v: &Value) -> Result<(), PropError> { *self = v.$get().ok_or_else(|| bad(stringify!($t), v))? as $t; Ok(()) }
	})* };
}
num!(f32, Float, as_f64; f64, Float, as_f64; i32, Int, as_i64; i64, Int, as_i64);
impl Reflect for u32 {
	fn kind(&self) -> PropKind {
		PropKind::Int
	}
	fn value(&self) -> Value {
		Value::Int(*self as i64)
	}
	fn assign(&mut self, v: &Value) -> Result<(), PropError> {
		*self = v.as_i64().ok_or_else(|| bad("a whole number", v))?.clamp(0, u32::MAX as i64) as u32;
		Ok(())
	}
}
impl Reflect for bool {
	fn kind(&self) -> PropKind {
		PropKind::Bool
	}
	fn value(&self) -> Value {
		Value::Bool(*self)
	}
	fn assign(&mut self, v: &Value) -> Result<(), PropError> {
		*self = v.as_bool().ok_or_else(|| bad("true or false", v))?;
		Ok(())
	}
}
impl Reflect for String {
	fn kind(&self) -> PropKind {
		PropKind::Str
	}
	fn value(&self) -> Value {
		Value::Str(self.clone())
	}
	fn assign(&mut self, v: &Value) -> Result<(), PropError> {
		*self = v.as_str().ok_or_else(|| bad("text", v))?.to_string();
		Ok(())
	}
	fn text(&self) -> Option<&str> {
		Some(self)
	}
}
macro_rules! vector {
	($t:ty, $n:literal, $get:ident, $($k:literal $a:literal => $f:ident),*) => {
		impl Reflect for $t {
			fn kind(&self) -> PropKind { PropKind::Vec($n) }
			fn value(&self) -> Value { Value::from(*self) }
			fn assign(&mut self, v: &Value) -> Result<(), PropError> { if !v.numeric() { return Err(bad(concat!($n, " numbers"), v)); } *self = v.$get(); Ok(()) }
			fn child(&self, key: &str) -> Option<&dyn Reflect> { match key { $($k | $a => Some(&self.$f as &dyn Reflect),)* _ => None } }
			fn child_mut(&mut self, key: &str) -> Option<&mut dyn Reflect> { match key { $($k | $a => Some(&mut self.$f as &mut dyn Reflect),)* _ => None } }
		}
	};
}
vector!(Vec2, 2, vec2, "0" "x" => x, "1" "y" => y);
vector!(Vec3, 3, vec3, "0" "x" => x, "1" "y" => y, "2" "z" => z);
vector!(Vec4, 4, vec4, "0" "x" => x, "1" "y" => y, "2" "z" => z, "3" "w" => w);

/// Quaternions are x, y, z, w, as in glam and glTF.
impl Reflect for Quat {
	fn kind(&self) -> PropKind {
		PropKind::Quat
	}
	fn value(&self) -> Value {
		Value::Vec4((*self).into())
	}
	fn assign(&mut self, v: &Value) -> Result<(), PropError> {
		if !v.numeric() {
			return Err(bad("x, y, z, w", v));
		}
		*self = Quat::from_vec4(v.vec4());
		Ok(())
	}
	fn child(&self, key: &str) -> Option<&dyn Reflect> {
		match key {
			"0" | "x" => Some(&self.x),
			"1" | "y" => Some(&self.y),
			"2" | "z" => Some(&self.z),
			"3" | "w" => Some(&self.w),
			_ => None,
		}
	}
	fn child_mut(&mut self, key: &str) -> Option<&mut dyn Reflect> {
		match key {
			"0" | "x" => Some(&mut self.x),
			"1" | "y" => Some(&mut self.y),
			"2" | "z" => Some(&mut self.z),
			"3" | "w" => Some(&mut self.w),
			_ => None,
		}
	}
}

/// Row-major list of 16 numbers.
impl Reflect for Mat4 {
	fn kind(&self) -> PropKind {
		PropKind::Matrix
	}
	fn value(&self) -> Value {
		Value::List(self.transpose().to_cols_array().iter().map(|v| Value::Float(*v as f64)).collect())
	}
	fn assign(&mut self, v: &Value) -> Result<(), PropError> {
		match v {
			Value::List(l) if l.len() == 16 && v.numeric() => {
				let mut a = [0f32; 16];
				for (i, x) in l.iter().enumerate() {
					a[i] = x.f32();
				}
				*self = Mat4::from_cols_array(&a).transpose();
				Ok(())
			}
			_ => Err(bad("16 numbers, row by row", v)),
		}
	}
}

impl<T: Reflect + Default + Clone> Reflect for Vec<T> {
	fn kind(&self) -> PropKind {
		PropKind::List
	}
	fn value(&self) -> Value {
		Value::List(self.iter().map(|x| x.value()).collect())
	}
	fn assign(&mut self, v: &Value) -> Result<(), PropError> {
		let Value::List(l) = v else { return Err(bad("a list", v)) };
		let mut out = Vec::with_capacity(l.len());
		for (i, x) in l.iter().enumerate() {
			let mut t = self.get(i).cloned().unwrap_or_default();
			t.assign(x)?;
			out.push(t);
		}
		*self = out;
		Ok(())
	}
	fn child(&self, key: &str) -> Option<&dyn Reflect> {
		if let Ok(i) = key.parse::<usize>() {
			return self.get(i).map(|x| x as &dyn Reflect);
		}
		self.iter().find(|x| named(*x, key)).map(|x| x as &dyn Reflect)
	}
	fn child_mut(&mut self, key: &str) -> Option<&mut dyn Reflect> {
		if let Ok(i) = key.parse::<usize>() {
			return self.get_mut(i).map(|x| x as &mut dyn Reflect);
		}
		self.iter_mut().find(|x| named(*x, key)).map(|x| x as &mut dyn Reflect)
	}
	fn fields(&self) -> Vec<PropInfo> {
		self.iter()
			.enumerate()
			.map(|(i, x)| {
				let mut p = PropInfo::new(i.to_string(), x.kind());
				if let Some(Value::Str(s)) = x.child("name").map(|n| n.value()) {
					p.label = s;
				}
				p
			})
			.collect()
	}
}
impl<T: Reflect + Default + Clone> Reflect for crate::Shared<T> {
	fn kind(&self) -> PropKind {
		PropKind::List
	}
	fn value(&self) -> Value {
		(**self).value()
	}
	fn assign(&mut self, v: &Value) -> Result<(), PropError> {
		(**self).assign(v)
	}
	fn child(&self, key: &str) -> Option<&dyn Reflect> {
		(**self).child(key)
	}
	fn child_mut(&mut self, key: &str) -> Option<&mut dyn Reflect> {
		(**self).child_mut(key)
	}
	fn fields(&self) -> Vec<PropInfo> {
		(**self).fields()
	}
}
// List entries with a `name` are also reachable by it: modifiers/Bevel/width.
fn named(x: &dyn Reflect, key: &str) -> bool {
	x.child("name").and_then(|n| n.text()) == Some(key)
}

impl<T: Reflect + Default> Reflect for Option<T> {
	fn kind(&self) -> PropKind {
		match self {
			Some(x) => x.kind(),
			None => T::default().kind(),
		}
	}
	fn value(&self) -> Value {
		self.as_ref().map(|x| x.value()).unwrap_or(Value::None)
	}
	fn assign(&mut self, v: &Value) -> Result<(), PropError> {
		if *v == Value::None {
			*self = None;
			return Ok(());
		}
		let mut t = self.take().unwrap_or_default();
		let r = t.assign(v);
		*self = Some(t);
		r
	}
	fn child(&self, key: &str) -> Option<&dyn Reflect> {
		self.as_ref()?.child(key)
	}
	fn child_mut(&mut self, key: &str) -> Option<&mut dyn Reflect> {
		self.as_mut()?.child_mut(key)
	}
	fn fields(&self) -> Vec<PropInfo> {
		self.as_ref().map(|x| x.fields()).unwrap_or_default()
	}
}

impl<T: Reflect + Default> Reflect for BTreeMap<String, T> {
	fn kind(&self) -> PropKind {
		PropKind::Map
	}
	fn value(&self) -> Value {
		Value::Map(self.iter().map(|(k, v)| (k.clone(), v.value())).collect())
	}
	fn assign(&mut self, v: &Value) -> Result<(), PropError> {
		let Value::Map(m) = v else { return Err(bad("an object", v)) };
		for (k, x) in m {
			self.entry(k.clone()).or_default().assign(x)?;
		}
		Ok(())
	}
	fn child(&self, key: &str) -> Option<&dyn Reflect> {
		self.get(key).map(|x| x as &dyn Reflect)
	}
	fn child_mut(&mut self, key: &str) -> Option<&mut dyn Reflect> {
		self.get_mut(key).map(|x| x as &mut dyn Reflect)
	}
	fn fields(&self) -> Vec<PropInfo> {
		self.iter().map(|(k, v)| PropInfo::new(k.clone(), v.kind())).collect()
	}
}

impl Reflect for Value {
	fn kind(&self) -> PropKind {
		match self {
			Value::None => PropKind::Any,
			Value::Bool(_) => PropKind::Bool,
			Value::Int(_) => PropKind::Int,
			Value::Float(_) => PropKind::Float,
			Value::Vec2(_) => PropKind::Vec(2),
			Value::Vec3(_) => PropKind::Vec(3),
			Value::Vec4(_) => PropKind::Vec(4),
			Value::Str(_) => PropKind::Str,
			Value::Ref(r) => PropKind::Ref(r.kind),
			Value::List(_) => PropKind::List,
			Value::Map(_) => PropKind::Map,
		}
	}
	fn value(&self) -> Value {
		self.clone()
	}
	fn text(&self) -> Option<&str> {
		self.as_str()
	}
	/// Keeps its own type: a list of three numbers assigned to a colour stays a colour.
	fn assign(&mut self, v: &Value) -> Result<(), PropError> {
		*self = v.cast_like(self).ok_or_else(|| bad(&self.kind().name(), v))?;
		Ok(())
	}
	fn child(&self, key: &str) -> Option<&dyn Reflect> {
		match self {
			Value::Vec2(v) => v.child(key),
			Value::Vec3(v) => v.child(key),
			Value::Vec4(v) => v.child(key),
			Value::List(l) => l.get(key.parse::<usize>().ok()?).map(|x| x as &dyn Reflect),
			Value::Map(m) => m.get(key).map(|x| x as &dyn Reflect),
			_ => None,
		}
	}
	fn child_mut(&mut self, key: &str) -> Option<&mut dyn Reflect> {
		match self {
			Value::Vec2(v) => v.child_mut(key),
			Value::Vec3(v) => v.child_mut(key),
			Value::Vec4(v) => v.child_mut(key),
			Value::List(l) => l.get_mut(key.parse::<usize>().ok()?).map(|x| x as &mut dyn Reflect),
			Value::Map(m) => m.get_mut(key).map(|x| x as &mut dyn Reflect),
			_ => None,
		}
	}
	fn fields(&self) -> Vec<PropInfo> {
		match self {
			Value::Map(m) => m.iter().map(|(k, v)| PropInfo::new(k.clone(), v.kind())).collect(),
			Value::List(l) => l.iter().enumerate().map(|(i, v)| PropInfo::new(i.to_string(), v.kind())).collect(),
			_ => Vec::new(),
		}
	}
}

/// The data of an object: any datablock kind.
impl Reflect for Option<crate::DataRef> {
	fn kind(&self) -> PropKind {
		match self {
			Some(r) => PropKind::Ref(r.kind),
			None => PropKind::Any,
		}
	}
	fn value(&self) -> Value {
		self.map(Value::Ref).unwrap_or(Value::None)
	}
	fn assign(&mut self, v: &Value) -> Result<(), PropError> {
		*self = match v {
			Value::None => None,
			Value::Ref(r) => Some(*r),
			_ => return Err(bad("a data reference", v)),
		};
		Ok(())
	}
}
