//! Definitions of everything that is configured by a property map: modifiers, constraints, nodes, effects, physics.
//! Crates register theirs at start-up; panels, file checks and agents read them here.
use crate::value::{DataKind, PropMap, Value};
use crate::{PropInfo, PropKind, TreeKind};
use parking_lot::RwLock;
use rustc_hash::FxHashMap;
use std::sync::{Arc, LazyLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DefKind {
	Modifier,
	Constraint,
	Node,
	FModifier,
	/// layer effects of 2D drawings
	Effect,
	/// kinds of sequencer strips and effects
	Strip,
	StripModifier,
	Physics,
	Brush,
	/// live shapes of 2D drawings: rectangle, text, callout
	Shape,
}

#[derive(Clone, Debug)]
pub struct PropDef {
	pub name: String,
	pub label: String,
	pub desc: String,
	pub unit: String,
	pub default: Value,
	pub min: Option<f64>,
	pub max: Option<f64>,
	pub options: Vec<(String, String)>,
	pub color: bool,
	/// for references that are empty by default
	pub reference: Option<DataKind>,
	/// "other_prop=value": only shown then
	pub show_if: String,
	/// a fine point: on the node itself only when it was changed
	pub detail: bool,
}

fn label(name: &str) -> String {
	match name {
		"1d" | "2d" | "3d" | "4d" | "rgb" | "hsv" | "hsl" | "uv" | "gcd" | "lcm" | "nurbs" | "and" | "or" | "not" | "nor" | "xor" => return name.to_uppercase(),
		"fbm" => return "fBM".into(),
		"ggx" => return "GGX".into(),
		"multi_ggx" => return "Multiscatter GGX".into(),
		"int" => return "Integer".into(),
		"bool" => return "Boolean".into(),
		_ => {}
	}
	let mut s = name.replace('_', " ");
	if let Some(c) = s.get(..1) {
		let u = c.to_uppercase();
		s.replace_range(..1, &u);
	}
	s
}

impl PropDef {
	pub fn new(name: &str, default: impl Into<Value>) -> Self {
		PropDef { name: name.into(), label: label(name), desc: String::new(), unit: String::new(), default: default.into(), min: None, max: None, options: Vec::new(), color: false, reference: None, show_if: String::new(), detail: false }
	}
	pub fn detail(self) -> Self {
		PropDef { detail: true, ..self }
	}
	/// Choice; the first option is the default.
	pub fn choice(name: &str, options: &[&str]) -> Self {
		PropDef { options: options.iter().map(|o| (o.to_string(), label(o))).collect(), ..PropDef::new(name, options[0]) }
	}
	pub fn reference(name: &str, kind: DataKind) -> Self {
		PropDef { reference: Some(kind), ..PropDef::new(name, Value::None) }
	}
	pub fn color(name: &str, c: impl Into<Value>) -> Self {
		PropDef { color: true, ..PropDef::new(name, c) }
	}
	pub fn range(mut self, min: f64, max: f64) -> Self {
		self.min = Some(min);
		self.max = Some(max);
		self
	}
	pub fn min(mut self, v: f64) -> Self {
		self.min = Some(v);
		self
	}
	pub fn unit(mut self, u: &str) -> Self {
		self.unit = u.into();
		self
	}
	pub fn desc(mut self, d: &str) -> Self {
		self.desc = d.into();
		self
	}
	pub fn label(mut self, d: &str) -> Self {
		self.label = d.into();
		self
	}
	pub fn show_if(mut self, c: &str) -> Self {
		self.show_if = c.into();
		self
	}
	pub fn info(&self) -> PropInfo {
		use crate::Reflect;
		let kind = if let Some(k) = self.reference {
			PropKind::Ref(k)
		} else if !self.options.is_empty() {
			PropKind::Enum(self.options.clone())
		} else {
			self.default.kind()
		};
		PropInfo { name: self.name.clone(), label: self.label.clone(), desc: self.desc.clone(), unit: self.unit.clone(), kind, min: self.min, max: self.max, step: None, color: self.color, readonly: false }
	}
	pub fn visible(&self, params: &PropMap) -> bool {
		let Some((k, want)) = self.show_if.split_once('=') else { return true };
		let v = params.get(k).map(|v| match v {
			Value::Str(s) => s.clone(),
			v => v.to_json().to_string(),
		});
		want.split('|').any(|w| Some(w) == v.as_deref())
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum SocketKind {
	#[default]
	Float,
	Int,
	Bool,
	Vector,
	Color,
	Rotation,
	Matrix,
	String,
	Shader,
	Volume,
	Geometry,
	Image,
	Object,
	Collection,
	Material,
	Font,
	Sound,
	/// one word out of a list
	Menu,
	/// many things under names
	Bundle,
	/// a piece of graph as a thing
	Closure,
	/// takes the kind of what is plugged in
	Any,
}
impl SocketKind {
	pub const NAMES: &'static [(SocketKind, &'static str)] = &[
		(SocketKind::Float, "float"),
		(SocketKind::Int, "int"),
		(SocketKind::Bool, "bool"),
		(SocketKind::Vector, "vector"),
		(SocketKind::Color, "color"),
		(SocketKind::Rotation, "rotation"),
		(SocketKind::Matrix, "matrix"),
		(SocketKind::String, "string"),
		(SocketKind::Shader, "shader"),
		(SocketKind::Volume, "volume"),
		(SocketKind::Geometry, "geometry"),
		(SocketKind::Image, "image"),
		(SocketKind::Object, "object"),
		(SocketKind::Collection, "collection"),
		(SocketKind::Material, "material"),
		(SocketKind::Font, "font"),
		(SocketKind::Sound, "sound"),
		(SocketKind::Menu, "menu"),
		(SocketKind::Bundle, "bundle"),
		(SocketKind::Closure, "closure"),
		(SocketKind::Any, "any"),
	];
	pub fn name(self) -> &'static str {
		Self::NAMES.iter().find(|x| x.0 == self).unwrap().1
	}
	pub fn from_name(s: &str) -> Option<Self> {
		Self::NAMES.iter().find(|x| x.1 == s).map(|x| x.0)
	}
	fn is_value(self) -> bool {
		use SocketKind::*;
		matches!(self, Float | Int | Bool | Vector | Color | Rotation)
	}
	/// Can a link convert from `self` to `to`?
	pub fn converts(self, to: SocketKind) -> bool {
		self == to || matches!((self, to), (SocketKind::Menu, SocketKind::String) | (SocketKind::String, SocketKind::Menu)) || self == SocketKind::Any || to == SocketKind::Any || (self.is_value() && to.is_value()) || (self == SocketKind::Color && to == SocketKind::Shader) || (self == SocketKind::Image && to.is_value()) || (self.is_value() && to == SocketKind::Image)
	}
}

#[derive(Clone, Debug, Default)]
pub struct SocketDef {
	pub name: String,
	pub label: String,
	pub kind: SocketKind,
	pub default: Value,
	pub min: Option<f64>,
	pub max: Option<f64>,
	pub desc: String,
	/// nothing to edit when unplugged (normals, coordinates)
	pub implicit: bool,
	/// takes any number of links
	pub many: bool,
	pub show_if: String,
	/// "angle", "length", "factor", "time"
	pub unit: String,
}
impl SocketDef {
	pub fn new(name: &str, kind: SocketKind, default: impl Into<Value>) -> Self {
		SocketDef { name: name.into(), label: name.into(), kind, default: default.into(), ..Default::default() }
	}
	pub fn float(name: &str, v: f64) -> Self {
		Self::new(name, SocketKind::Float, v)
	}
	pub fn factor(name: &str, v: f64) -> Self {
		Self::new(name, SocketKind::Float, v).range(0.0, 1.0)
	}
	pub fn int(name: &str, v: i64) -> Self {
		Self::new(name, SocketKind::Int, v)
	}
	pub fn bool(name: &str, v: bool) -> Self {
		Self::new(name, SocketKind::Bool, v)
	}
	pub fn vector(name: &str, v: [f32; 3]) -> Self {
		Self::new(name, SocketKind::Vector, v)
	}
	pub fn color(name: &str, v: [f32; 3]) -> Self {
		Self::new(name, SocketKind::Color, [v[0], v[1], v[2], 1.0])
	}
	pub fn plain(name: &str, kind: SocketKind) -> Self {
		SocketDef { implicit: true, ..Self::new(name, kind, Value::None) }
	}
	pub fn range(mut self, min: f64, max: f64) -> Self {
		self.min = Some(min);
		self.max = Some(max);
		self
	}
	pub fn min(mut self, v: f64) -> Self {
		self.min = Some(v);
		self
	}
	pub fn implicit(mut self) -> Self {
		self.implicit = true;
		self
	}
	pub fn many(mut self) -> Self {
		self.many = true;
		self
	}
	pub fn desc(mut self, d: &str) -> Self {
		self.desc = d.into();
		self
	}
	pub fn show_if(mut self, c: &str) -> Self {
		self.show_if = c.into();
		self
	}
	pub fn info(&self) -> PropInfo {
		use crate::Reflect;
		// angles are radians inside and degrees for people; what goes from 0 to 1 is a part of a turn
		let turn = self.unit.is_empty() && (self.kind == SocketKind::Rotation || self.max != Some(1.0) && ["Angle", "Rotation", "Tilt", "Euler"].iter().any(|e| self.name.ends_with(e)));
		PropInfo { name: self.name.clone(), label: self.label.clone(), desc: self.desc.clone(), unit: if turn { "angle".into() } else { self.unit.clone() }, kind: self.default.kind(), min: self.min, max: self.max, step: None, color: self.kind == SocketKind::Color, readonly: false }
	}
}

#[derive(Clone, Debug, Default)]
pub struct Def {
	pub id: String,
	pub label: String,
	pub category: String,
	pub desc: String,
	pub props: Vec<PropDef>,
	/// nodes only
	pub inputs: Vec<SocketDef>,
	pub outputs: Vec<SocketDef>,
	pub trees: Vec<TreeKind>,
}
impl Def {
	pub fn new(id: &str, label: &str, category: &str) -> Self {
		Def { id: id.into(), label: label.into(), category: category.into(), ..Default::default() }
	}
	pub fn desc(mut self, d: &str) -> Self {
		self.desc = d.into();
		self
	}
	pub fn props(mut self, p: impl IntoIterator<Item = PropDef>) -> Self {
		self.props.extend(p);
		self
	}
	pub fn inputs(mut self, p: impl IntoIterator<Item = SocketDef>) -> Self {
		self.inputs.extend(p);
		self
	}
	pub fn outputs(mut self, p: impl IntoIterator<Item = SocketDef>) -> Self {
		self.outputs.extend(p);
		self
	}
	pub fn trees(mut self, t: &[TreeKind]) -> Self {
		self.trees = t.to_vec();
		self
	}
	pub fn defaults(&self) -> PropMap {
		self.props.iter().map(|p| (p.name.clone(), p.default.clone())).collect()
	}
	pub fn default_inputs(&self) -> PropMap {
		self.inputs.iter().filter(|s| s.default != Value::None).map(|s| (s.name.clone(), s.default.clone())).collect()
	}
	pub fn prop(&self, name: &str) -> Option<&PropDef> {
		self.props.iter().find(|p| p.name == name)
	}
	/// A parameter, falling back to its default (files from before the parameter existed).
	pub fn get(&self, params: &PropMap, name: &str) -> Value {
		params.get(name).cloned().or_else(|| self.prop(name).map(|p| p.default.clone())).unwrap_or_default()
	}
}

type Table = FxHashMap<(DefKind, String), Arc<Def>>;
static DEFS: LazyLock<RwLock<Table>> = LazyLock::new(Default::default);

pub fn register(kind: DefKind, d: Def) {
	DEFS.write().insert((kind, d.id.clone()), Arc::new(d));
}
pub fn def(kind: DefKind, id: &str) -> Option<Arc<Def>> {
	DEFS.read().get(&(kind, id.to_string())).cloned()
}
/// All definitions of a kind, by category and label.
pub fn list(kind: DefKind) -> Vec<Arc<Def>> {
	let mut v: Vec<_> = DEFS.read().iter().filter(|(k, _)| k.0 == kind).map(|(_, d)| d.clone()).collect();
	v.sort_by(|a, b| (&a.category, &a.label).cmp(&(&b.category, &b.label)));
	v
}
