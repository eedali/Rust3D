//! Dynamic values: what properties, node sockets, commands and agents exchange.
use glam::{Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use std::collections::BTreeMap;

/// Which arena a data reference points into.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataKind {
	Scene,
	Collection,
	Object,
	Mesh,
	Curve,
	Light,
	Camera,
	Material,
	World,
	Image,
	NodeGroup,
	Action,
	Armature,
	Lattice,
	Drawing,
	Volume,
	Text,
	Font,
	Sound,
	Hair,
}

impl DataKind {
	pub const ALL: &'static [(DataKind, &'static str)] = &[
		(DataKind::Scene, "scenes"),
		(DataKind::Collection, "collections"),
		(DataKind::Object, "objects"),
		(DataKind::Mesh, "meshes"),
		(DataKind::Curve, "curves"),
		(DataKind::Light, "lights"),
		(DataKind::Camera, "cameras"),
		(DataKind::Material, "materials"),
		(DataKind::World, "worlds"),
		(DataKind::Image, "images"),
		(DataKind::NodeGroup, "node_groups"),
		(DataKind::Action, "actions"),
		(DataKind::Armature, "armatures"),
		(DataKind::Lattice, "lattices"),
		(DataKind::Drawing, "drawings"),
		(DataKind::Volume, "volumes"),
		(DataKind::Text, "texts"),
		(DataKind::Font, "fonts"),
		(DataKind::Sound, "sounds"),
		(DataKind::Hair, "hairs"),
	];
	/// The path root of this kind: `objects`, `materials`, ...
	pub fn root(self) -> &'static str {
		Self::ALL.iter().find(|x| x.0 == self).unwrap().1
	}
	/// What one of them is called in a sentence: `node_groups` is a node group.
	pub fn word(self) -> String {
		let r = self.root().replace('_', " ");
		match r.strip_suffix("es").filter(|x| x.ends_with('h')) {
			Some(x) => x.into(),
			None => r.strip_suffix('s').map(String::from).unwrap_or(r),
		}
	}
	pub fn from_root(s: &str) -> Option<Self> {
		Self::ALL.iter().find(|x| x.1 == s).map(|x| x.0)
	}
}

/// Untyped reference to a datablock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DataRef {
	pub kind: DataKind,
	pub idx: u32,
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Value {
	#[default]
	None,
	Bool(bool),
	Int(i64),
	Float(f64),
	Vec2(Vec2),
	Vec3(Vec3),
	Vec4(Vec4),
	Str(String),
	Ref(DataRef),
	List(Vec<Value>),
	Map(BTreeMap<String, Value>),
}

impl Value {
	pub fn as_f64(&self) -> Option<f64> {
		match self {
			Value::Float(v) => Some(*v),
			Value::Int(v) => Some(*v as f64),
			Value::Bool(v) => Some(*v as u8 as f64),
			Value::Vec2(v) => Some(v.x as f64),
			Value::Vec3(v) => Some(v.x as f64),
			Value::Vec4(v) => Some(v.x as f64),
			_ => None,
		}
	}
	pub fn f32(&self) -> f32 {
		self.as_f64().unwrap_or(0.0) as f32
	}
	pub fn as_i64(&self) -> Option<i64> {
		match self {
			Value::Int(v) => Some(*v),
			Value::Float(v) => Some(v.round() as i64),
			Value::Bool(v) => Some(*v as i64),
			_ => None,
		}
	}
	pub fn as_bool(&self) -> Option<bool> {
		match self {
			Value::Bool(v) => Some(*v),
			Value::Int(v) => Some(*v != 0),
			Value::Float(v) => Some(*v != 0.0),
			_ => None,
		}
	}
	pub fn as_str(&self) -> Option<&str> {
		if let Value::Str(s) = self { Some(s) } else { None }
	}
	pub fn as_ref(&self) -> Option<DataRef> {
		if let Value::Ref(r) = self { Some(*r) } else { None }
	}
	/// Numbers spread over missing components, so 0.5 works where a vector is wanted.
	pub fn vec3(&self) -> Vec3 {
		match self {
			Value::Vec3(v) => *v,
			Value::Vec4(v) => v.truncate(),
			Value::Vec2(v) => v.extend(0.0),
			Value::List(l) => Vec3::new(at(l, 0), at(l, 1), at(l, 2)),
			v => Vec3::splat(v.f32()),
		}
	}
	pub fn vec4(&self) -> Vec4 {
		match self {
			Value::Vec4(v) => *v,
			Value::Vec3(v) => v.extend(1.0),
			Value::Vec2(v) => Vec4::new(v.x, v.y, 0.0, 1.0),
			Value::List(l) => Vec4::new(at(l, 0), at(l, 1), at(l, 2), if l.len() > 3 { at(l, 3) } else { 1.0 }),
			v => Vec3::splat(v.f32()).extend(1.0),
		}
	}
	pub fn vec2(&self) -> Vec2 {
		match self {
			Value::Vec2(v) => *v,
			Value::Vec3(v) => v.truncate(),
			Value::Vec4(v) => Vec2::new(v.x, v.y),
			Value::List(l) => Vec2::new(at(l, 0), at(l, 1)),
			v => Vec2::splat(v.f32()),
		}
	}
	/// The same information in the shape of `like`: JSON lists become vectors, ints become floats and so on.
	pub fn cast_like(&self, like: &Value) -> Option<Value> {
		Some(match like {
			Value::None => self.clone(),
			Value::Bool(_) => Value::Bool(self.as_bool()?),
			Value::Int(_) => Value::Int(self.as_i64()?),
			Value::Float(_) => Value::Float(self.as_f64()?),
			Value::Vec2(_) if self.numeric() => Value::Vec2(self.vec2()),
			Value::Vec3(_) if self.numeric() => Value::Vec3(self.vec3()),
			Value::Vec4(_) if self.numeric() => Value::Vec4(self.vec4()),
			Value::Str(_) => Value::Str(self.as_str()?.to_string()),
			Value::Ref(r) => match self {
				Value::Ref(s) if s.kind == r.kind => self.clone(),
				Value::None => Value::None,
				_ => return None,
			},
			Value::List(_) => match self {
				Value::List(_) => self.clone(),
				_ => return None,
			},
			Value::Map(_) => match self {
				Value::Map(_) => self.clone(),
				_ => return None,
			},
			_ => return None,
		})
	}
	pub fn numeric(&self) -> bool {
		match self {
			Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Vec2(_) | Value::Vec3(_) | Value::Vec4(_) => true,
			Value::List(l) => l.iter().all(|v| matches!(v, Value::Int(_) | Value::Float(_))),
			_ => false,
		}
	}
	pub fn to_json(&self) -> Json {
		let f = |v: f32| Json::from(round_f32(v));
		match self {
			Value::None => Json::Null,
			Value::Bool(v) => Json::from(*v),
			Value::Int(v) => Json::from(*v),
			Value::Float(v) => Json::from(if *v as f32 as f64 == *v { round_f32(*v as f32) } else { *v }),
			Value::Vec2(v) => Json::from(vec![f(v.x), f(v.y)]),
			Value::Vec3(v) => Json::from(vec![f(v.x), f(v.y), f(v.z)]),
			Value::Vec4(v) => Json::from(vec![f(v.x), f(v.y), f(v.z), f(v.w)]),
			Value::Str(s) => Json::from(s.clone()),
			Value::Ref(r) => serde_json::json!({ "ref": r.kind.root(), "id": r.idx }),
			Value::List(l) => Json::Array(l.iter().map(Value::to_json).collect()),
			Value::Map(m) => Json::Object(m.iter().map(|(k, v)| (k.clone(), v.to_json())).collect()),
		}
	}
	pub fn from_json(j: &Json) -> Value {
		match j {
			Json::Null => Value::None,
			Json::Bool(b) => Value::Bool(*b),
			Json::Number(n) => n.as_i64().map(Value::Int).unwrap_or_else(|| Value::Float(n.as_f64().unwrap_or(0.0))),
			Json::String(s) => Value::Str(s.clone()),
			Json::Array(a) => Value::List(a.iter().map(Value::from_json).collect()),
			Json::Object(o) => {
				if let (Some(k), Some(i)) = (o.get("ref").and_then(Json::as_str).and_then(DataKind::from_root), o.get("id").and_then(Json::as_u64)) {
					return Value::Ref(DataRef { kind: k, idx: i as u32 });
				}
				Value::Map(o.iter().map(|(k, v)| (k.clone(), Value::from_json(v))).collect())
			}
		}
	}
	pub fn lerp(&self, b: &Value, t: f64) -> Value {
		let s = t as f32;
		match (self, b) {
			(Value::Float(a), b) if b.as_f64().is_some() => Value::Float(a + (b.as_f64().unwrap() - a) * t),
			(Value::Int(a), b) if b.as_f64().is_some() => Value::Int((*a as f64 + (b.as_f64().unwrap() - *a as f64) * t).round() as i64),
			(Value::Vec2(a), b) => Value::Vec2(a.lerp(b.vec2(), s)),
			(Value::Vec3(a), b) => Value::Vec3(a.lerp(b.vec3(), s)),
			(Value::Vec4(a), b) => Value::Vec4(a.lerp(b.vec4(), s)),
			_ => {
				if t < 0.5 {
					self.clone()
				} else {
					b.clone()
				}
			}
		}
	}
}

fn at(l: &[Value], i: usize) -> f32 {
	l.get(i).map(Value::f32).unwrap_or(0.0)
}

/// 0.1f32 prints as 0.1, not 0.10000000149011612.
pub fn round_f32(v: f32) -> f64 {
	if v == 0.0 || !v.is_finite() {
		return if v.is_finite() { 0.0 } else { v as f64 };
	}
	format!("{v}").parse().unwrap_or(v as f64)
}

macro_rules! from {
	($($t:ty => $v:ident $(as $c:ty)?),* $(,)?) => { $(impl From<$t> for Value { fn from(v: $t) -> Self { Value::$v(v $(as $c)?) } })* };
}
from!(bool => Bool, i64 => Int, i32 => Int as i64, u32 => Int as i64, usize => Int as i64, f64 => Float, f32 => Float as f64, Vec2 => Vec2, Vec3 => Vec3, Vec4 => Vec4, String => Str, DataRef => Ref);
impl From<&str> for Value {
	fn from(v: &str) -> Self {
		Value::Str(v.into())
	}
}
impl From<[f32; 3]> for Value {
	fn from(v: [f32; 3]) -> Self {
		Value::Vec3(v.into())
	}
}
impl From<[f32; 4]> for Value {
	fn from(v: [f32; 4]) -> Self {
		Value::Vec4(v.into())
	}
}

pub type PropMap = BTreeMap<String, Value>;

#[derive(thiserror::Error, Debug, Clone, PartialEq)]
pub enum PropError {
	#[error("no property '{0}'")]
	NotFound(String),
	#[error("wrong value: {0}")]
	BadValue(String),
	#[error("'{0}' is read only")]
	ReadOnly(String),
}
