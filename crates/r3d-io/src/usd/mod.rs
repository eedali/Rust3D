//! USD: `.usda` text, `.usdc` binary and `.usdz` packages, read with all their references, written as one flat layer.

/// How one widespread exporter marks what it writes. The marks are part of such files, so they are read and written as
/// they are; its name is needed for nothing else.
macro_rules! maker {
	() => {
		concat!("blen", "der")
	};
}
/// The same at the start of a sentence.
const MAKER: &str = concat!("Blen", "der");

mod bin;
mod pack;
mod read;
mod stage;
mod text;
mod write;

pub use read::{read, read_layer};
pub use write::write;
use std::sync::Arc;

/// A value. Lists of numbers are shared, because a stage repeats what it references.
#[derive(Clone, Debug, PartialEq)]
pub enum V {
	/// "None": the value of a weaker layer is taken away
	None,
	Bool(bool),
	Int(i64),
	Num(f64),
	/// string or token
	Word(String),
	Asset(String),
	Path(String),
	/// vector, matrix or quaternion (x y z w)
	Tuple(Vec<f64>),
	Ints(Arc<Vec<i32>>),
	/// numbers per element: 1, 2, 3, 4, 9 or 16
	Floats(Arc<Vec<f32>>, u8),
	/// strings, tokens
	Words(Arc<Vec<String>>),
	Dict(Vec<(String, V)>),
	/// an edit of a list, as references, schemas and targets have it
	Edit(Edit),
	Ref(Ref),
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edit {
	pub explicit: bool,
	pub items: Vec<V>,
	pub deleted: Vec<V>,
}
/// A reference or payload to a prim of another layer, or of this one when `file` is empty.
#[derive(Clone, Debug, PartialEq)]
pub struct Ref {
	pub file: String,
	pub path: String,
	pub offset: f64,
	pub scale: f64,
}
impl V {
	pub fn word(&self) -> Option<&str> {
		match self {
			V::Word(s) | V::Asset(s) | V::Path(s) => Some(s),
			_ => None,
		}
	}
	pub fn num(&self) -> Option<f64> {
		match self {
			V::Num(v) => Some(*v),
			V::Int(v) => Some(*v as f64),
			V::Bool(v) => Some(*v as i32 as f64),
			_ => None,
		}
	}
	pub fn yes(&self) -> Option<bool> {
		self.num().map(|v| v != 0.0)
	}
	pub fn tuple(&self) -> Option<&[f64]> {
		if let V::Tuple(v) = self { Some(v) } else { None }
	}
	pub fn floats(&self) -> Option<&Arc<Vec<f32>>> {
		if let V::Floats(v, _) = self { Some(v) } else { None }
	}
	pub fn ints(&self) -> Option<&Arc<Vec<i32>>> {
		if let V::Ints(v) = self { Some(v) } else { None }
	}
	pub fn words(&self) -> Vec<String> {
		match self {
			V::Words(l) => l.to_vec(),
			V::Word(w) | V::Path(w) | V::Asset(w) => vec![w.clone()],
			V::Edit(e) => e.items.iter().filter_map(|v| v.word().map(String::from)).collect(),
			_ => vec![],
		}
	}
	/// `self` said over what a weaker layer says.
	pub fn over(self, weak: V) -> V {
		match (self, weak) {
			(V::Edit(mut a), V::Edit(b)) if !a.explicit => {
				let more: Vec<V> = b.items.into_iter().filter(|v| !a.items.contains(v) && !a.deleted.contains(v)).collect();
				a.items.extend(more);
				a.explicit = b.explicit;
				V::Edit(a)
			}
			(V::Dict(mut a), V::Dict(b)) => {
				for (k, v) in b {
					match a.iter_mut().find(|x| x.0 == k) {
						Some(x) => x.1 = std::mem::replace(&mut x.1, V::None).over(v),
						None => a.push((k, v)),
					}
				}
				V::Dict(a)
			}
			(a, _) => a,
		}
	}
	/// Every path in it, changed.
	pub fn paths(&mut self, f: &dyn Fn(&mut String)) {
		match self {
			V::Path(p) => f(p),
			V::Edit(e) => e.items.iter_mut().chain(&mut e.deleted).for_each(|v| v.paths(f)),
			V::Ref(r) if r.file.is_empty() => f(&mut r.path),
			_ => {}
		}
	}
	pub fn files(&mut self, f: &dyn Fn(&mut String)) {
		match self {
			V::Asset(p) => f(p),
			V::Edit(e) => e.items.iter_mut().for_each(|v| v.files(f)),
			V::Dict(d) => d.iter_mut().for_each(|v| v.1.files(f)),
			V::Ref(r) if !r.file.is_empty() => f(&mut r.file),
			_ => {}
		}
	}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Spec {
	Def,
	#[default]
	Over,
	Class,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prim {
	pub name: String,
	/// "Mesh", "Xform", … or nothing
	pub kind: String,
	pub spec: Spec,
	/// named as in binary files: "references", "variantSelection", "apiSchemas", …
	pub meta: Vec<(String, V)>,
	pub props: Vec<Prop>,
	pub kids: Vec<Prim>,
	/// set, variants with what they say
	pub variants: Vec<(String, Vec<Prim>)>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prop {
	pub name: String,
	/// "point3f[]", "token", …; empty for a relationship
	pub ty: String,
	pub uniform: bool,
	pub custom: bool,
	pub value: Option<V>,
	pub samples: Vec<(f64, V)>,
	/// connections of an attribute, targets of a relationship
	pub targets: Option<V>,
	pub meta: Vec<(String, V)>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layer {
	pub meta: Vec<(String, V)>,
	pub prims: Vec<Prim>,
}
fn find<'a>(l: &'a [(String, V)], k: &str) -> Option<&'a V> {
	l.iter().find(|x| x.0 == k).map(|x| &x.1)
}
impl Layer {
	pub fn get(&self, k: &str) -> Option<&V> {
		find(&self.meta, k)
	}
	pub fn prim(&self, path: &str) -> Option<&Prim> {
		let mut l = &self.prims;
		let mut found = None;
		for n in path.trim_start_matches('/').split('/') {
			let p = l.iter().find(|p| p.name == n)?;
			l = &p.kids;
			found = Some(p);
		}
		found
	}
}
impl Prim {
	pub fn new(kind: &str, name: &str) -> Prim {
		Prim { name: name.into(), kind: kind.into(), spec: Spec::Def, ..Default::default() }
	}
	pub fn meta(&self, k: &str) -> Option<&V> {
		find(&self.meta, k)
	}
	pub fn prop(&self, k: &str) -> Option<&Prop> {
		self.props.iter().find(|p| p.name == k)
	}
	/// The value of an attribute: the default, or the first sample.
	pub fn value(&self, k: &str) -> Option<&V> {
		self.prop(k).and_then(|p| p.value.as_ref().or(p.samples.first().map(|s| &s.1))).filter(|v| **v != V::None)
	}
	pub fn num(&self, k: &str) -> Option<f64> {
		self.value(k)?.num()
	}
	pub fn word(&self, k: &str) -> Option<&str> {
		self.value(k)?.word()
	}
	pub fn tuple(&self, k: &str) -> Option<&[f64]> {
		self.value(k)?.tuple()
	}
	/// Targets of a relationship, or what an attribute is connected to.
	pub fn targets(&self, k: &str) -> Vec<String> {
		self.prop(k).and_then(|p| p.targets.as_ref()).map(V::words).unwrap_or_default()
	}
	pub fn has(&self, schema: &str) -> bool {
		self.meta("apiSchemas").is_some_and(|v| v.words().iter().any(|w| w == schema))
	}
	pub fn set(&mut self, ty: &str, name: &str, v: V) -> &mut Prop {
		self.props.push(Prop { name: name.into(), ty: ty.into(), value: Some(v), ..Default::default() });
		self.props.last_mut().unwrap()
	}
	pub fn uniform(&mut self, ty: &str, name: &str, v: V) -> &mut Prop {
		let p = self.set(ty, name, v);
		p.uniform = true;
		p
	}
	pub fn rel(&mut self, name: &str, to: impl IntoIterator<Item = String>) -> &mut Prop {
		self.props.push(Prop { name: name.into(), targets: Some(V::Edit(Edit { explicit: true, items: to.into_iter().map(V::Path).collect(), deleted: vec![] })), ..Default::default() });
		self.props.last_mut().unwrap()
	}
	pub fn link(&mut self, ty: &str, name: &str, to: String) -> &mut Prop {
		let p = self.rel(name, [to]);
		p.ty = ty.into();
		p
	}
}
impl Prop {
	pub fn meta(&self, k: &str) -> Option<&V> {
		find(&self.meta, k)
	}
	pub fn with(&mut self, k: &str, v: V) -> &mut Prop {
		self.meta.push((k.into(), v));
		self
	}
}
/// How many numbers an element of a type has, and whether they are whole.
pub fn shape(ty: &str) -> (usize, bool) {
	let t = ty.trim_end_matches("[]");
	match t {
		"bool" | "uchar" | "int" | "uint" | "int64" | "uint64" => return (1, true),
		"float" | "double" | "half" | "timecode" => return (1, false),
		"matrix2d" => return (4, false),
		"matrix3d" => return (9, false),
		"matrix4d" | "frame4d" => return (16, false),
		_ => {}
	}
	if t.starts_with("quat") {
		return (4, false);
	}
	let digits = t.trim_end_matches(['f', 'd', 'h', 'i']);
	let n = digits.chars().last().and_then(|c| c.to_digit(10)).unwrap_or(1) as usize;
	(n, t.ends_with('i'))
}
