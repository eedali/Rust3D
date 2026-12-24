//! The document: every datablock, reachable by id, by name and by property path.
use crate::data::*;
use crate::defs::{self, DefKind};
use crate::reflect::{self, PropInfo, PropKind, Reflect};
use crate::value::{DataKind, DataRef, PropError, Value};
use crate::{Arena, Datablock, Id};
use glam::Mat4;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

/// What simulations add to the evaluated document of one instant. Never saved, and no part of an undo step.
#[derive(Clone, Default)]
pub struct Live {
	/// world matrices that replace transform, parent and constraints
	pub placed: Option<std::sync::Arc<rustc_hash::FxHashMap<Id<Object>, Mat4>>>,
	/// where simulations find the document before animation was applied to it
	pub source: Option<std::sync::Arc<dyn std::any::Any + Send + Sync>>,
}

fn no_links(l: &std::sync::Arc<Vec<crate::library::Link>>) -> bool {
	l.is_empty()
}
macro_rules! document {
	($($f:ident : $t:ident = $k:ident),* $(,)?) => {
		/// Cloning is cheap: all content is shared until it is written.
		#[derive(Clone, Default, Serialize, Deserialize)]
		#[serde(default)]
		pub struct Document {
			$(pub $f: Arena<$t>,)*
			pub scene: Id<Scene>,
			/// what came from other files, see [`crate::library`]
			#[serde(skip_serializing_if = "no_links")]
			pub links: std::sync::Arc<Vec<crate::library::Link>>,
			#[serde(skip)]
			pub live: Live,
			/// folder of the project file, for whoever has to read `//name` and has no session
			#[serde(skip)]
			pub dir: Option<std::sync::Arc<std::path::Path>>,
		}
		impl Document {
			pub fn block(&self, r: DataRef) -> Option<&dyn Reflect> {
				match r.kind { $(DataKind::$k => self.$f.get(Id::new(r.idx)).map(|x| x as &dyn Reflect),)* }
			}
			pub fn block_mut(&mut self, r: DataRef) -> Option<&mut dyn Reflect> {
				match r.kind { $(DataKind::$k => self.$f.get_mut(Id::new(r.idx)).map(|x| x as &mut dyn Reflect),)* }
			}
			pub fn name_of(&self, r: DataRef) -> Option<&str> {
				match r.kind { $(DataKind::$k => self.$f.get(Id::new(r.idx)).map(|x| x.name()),)* }
			}
			pub fn lookup(&self, kind: DataKind, name: &str) -> Option<DataRef> {
				if let Some(i) = name.strip_prefix('#').and_then(|n| n.parse().ok()) {
					let r = DataRef { kind, idx: i };
					return self.name_of(r).map(|_| r);
				}
				match kind { $(DataKind::$k => self.$f.find(name).map(Into::into),)* }
			}
			pub fn names(&self, kind: DataKind) -> Vec<String> {
				match kind { $(DataKind::$k => self.$f.iter().map(|x| x.1.name().to_string()).collect(),)* }
			}
			pub fn refs(&self, kind: DataKind) -> Vec<DataRef> {
				match kind { $(DataKind::$k => self.$f.iter().map(|x| x.0.into()).collect(),)* }
			}
			pub(crate) fn rename_only(&mut self, r: DataRef, name: &str) -> Option<String> {
				match r.kind { $(DataKind::$k => self.$f.rename(Id::new(r.idx), name),)* }
			}
			pub fn remove_ref(&mut self, r: DataRef) -> bool {
				match r.kind { $(DataKind::$k => self.$f.remove(Id::new(r.idx)).is_some(),)* }
			}
			/// A datablock of another document, under a new name when its own is taken. Its references are those of the other document.
			pub fn copy_from(&mut self, o: &Document, r: DataRef) -> Option<DataRef> {
				match r.kind { $(DataKind::$k => { let c = o.$f.get(Id::new(r.idx))?.clone(); Some(self.$f.add(c).into()) })* }
			}
			/// The content of a datablock of another document in the place of `at`, which keeps its name.
			pub fn write_from(&mut self, at: DataRef, o: &Document, r: DataRef) -> bool {
				match (at.kind == r.kind, r.kind) {
					$((true, DataKind::$k) => {
						let (Some(c), Some(x)) = (o.$f.get(Id::new(r.idx)), self.$f.get_mut(Id::new(at.idx))) else { return false };
						let name = x.name().to_string();
						*x = c.clone();
						x.set_name(name);
						true
					})*
					_ => false,
				}
			}
			/// A datablock as files have it. Its arrays go to the store of [`crate::buf::with_blobs`].
			pub fn block_tree(&self, r: DataRef) -> Option<Json> {
				match r.kind { $(DataKind::$k => serde_json::to_value(self.$f.get(Id::new(r.idx))?).ok(),)* }
			}
			pub fn set_block_tree(&mut self, r: DataRef, j: Json) -> anyhow::Result<()> {
				match r.kind { $(DataKind::$k => {
					let b = serde_json::from_value(j)?;
					*self.$f.get_mut(Id::new(r.idx)).ok_or_else(|| anyhow::anyhow!("it is gone"))? = b;
				})* }
				Ok(())
			}
			/// Copy of a datablock under a new name.
			pub fn duplicate(&mut self, r: DataRef) -> Option<DataRef> {
				match r.kind { $(DataKind::$k => { let c = self.$f.get(Id::new(r.idx))?.clone(); Some(self.$f.add(c).into()) })* }
			}
			/// Changes whenever anything in the document changes.
			pub fn stamp(&self) -> u64 {
				[$(self.$f.stamp()),*].into_iter().max().unwrap_or(0) ^ ((self.scene.idx as u64) << 48)
			}
			pub fn stamp_of(&self, r: DataRef) -> u64 {
				match r.kind { $(DataKind::$k => self.$f.slot(Id::new(r.idx)).map(|s| s.stamp).unwrap_or(0),)* }
			}
			pub fn counts(&self) -> Vec<(&'static str, usize)> {
				vec![$((stringify!($f), self.$f.len())),*]
			}
		}
	};
}
document! {
	scenes: Scene = Scene, collections: Collection = Collection, objects: Object = Object, meshes: Mesh = Mesh, curves: Curve = Curve,
	lights: Light = Light, cameras: Camera = Camera, materials: Material = Material, worlds: World = World, images: Image = Image,
	node_groups: NodeGroup = NodeGroup, actions: Action = Action, armatures: Armature = Armature, lattices: Lattice = Lattice,
	drawings: Drawing = Drawing, volumes: Volume = Volume, texts: Text = Text, fonts: Font = Font, sounds: Sound = Sound, hairs: Hair = Hair,
}

macro_rules! anim {
	($s:expr, $r:expr, $get:ident, $m:tt, $($k:ident $f:ident),*) => { match $r.kind { $(DataKind::$k => $s.$f.$get(Id::new($r.idx)).map(|x| anim!(@ $m x)),)* _ => None } };
	(@ shared $x:ident) => { &$x.anim };
	(@ unique $x:ident) => { &mut $x.anim };
}

impl Document {
	/// What to say when a datablock is asked for that is not there: names that look like it come first.
	pub fn missing(&self, kind: DataKind, name: &str) -> anyhow::Error {
		let mut l = self.names(kind);
		if l.is_empty() {
			return anyhow::anyhow!("no {} '{name}'; there are none yet", kind.word());
		}
		if name.is_empty() {
			let more = l.len().saturating_sub(12);
			l.truncate(12);
			return anyhow::anyhow!("which {}? there are {}{}", kind.word(), l.join(", "), if more > 0 { format!(" and {more} more") } else { String::new() });
		}
		let want = name.to_lowercase();
		let close = |n: &String| {
			let n = n.to_lowercase();
			let shared = n.chars().zip(want.chars()).take_while(|(a, b)| a == b).count();
			std::cmp::Reverse(if !want.is_empty() && (n.contains(&want) || want.contains(&n)) { 100 } else { shared })
		};
		l.sort_by_cached_key(close);
		let more = l.len().saturating_sub(12);
		l.truncate(12);
		anyhow::anyhow!("no {} '{name}'; there are {}{}", kind.word(), l.join(", "), if more > 0 { format!(" and {more} more") } else { String::new() })
	}
	/// A document with one empty scene.
	pub fn new() -> Self {
		let mut d = Document::default();
		let c = d.collections.add(Collection { name: "Scene Collection".into(), ..Default::default() });
		let w = d.worlds.add(World::default());
		d.scene = d.scenes.add(Scene { collection: c, world: w, ..Default::default() });
		d
	}
	pub fn get<T: Datablock>(&self, id: Id<T>) -> Option<&T> {
		T::arena(self).get(id)
	}
	pub fn get_mut<T: Datablock>(&mut self, id: Id<T>) -> Option<&mut T> {
		T::arena_mut(self).get_mut(id)
	}
	pub fn add<T: Datablock>(&mut self, t: T) -> Id<T> {
		T::arena_mut(self).add(t)
	}
	pub fn find<T: Datablock>(&self, name: &str) -> Option<Id<T>> {
		T::arena(self).find(name)
	}
	pub fn active_scene(&self) -> &Scene {
		self.scenes.get(self.scene).expect("a document always has a scene")
	}
	pub fn active_scene_mut(&mut self) -> &mut Scene {
		self.scenes.get_mut(self.scene).expect("a document always has a scene")
	}
	pub fn anim(&self, r: DataRef) -> Option<&AnimData> {
		anim!(self, r, get, shared, Scene scenes, Object objects, Mesh meshes, Curve curves, Light lights, Camera cameras, Material materials, World worlds, Image images, NodeGroup node_groups, Armature armatures, Lattice lattices, Drawing drawings, Volume volumes, Hair hairs, Sound sounds)
	}
	pub fn anim_mut(&mut self, r: DataRef) -> Option<&mut AnimData> {
		anim!(self, r, get_mut, unique, Scene scenes, Object objects, Mesh meshes, Curve curves, Light lights, Camera cameras, Material materials, World worlds, Image images, NodeGroup node_groups, Armature armatures, Lattice lattices, Drawing drawings, Volume volumes, Hair hairs, Sound sounds)
	}
	/// Datablocks that carry any animation.
	pub fn animated(&self) -> Vec<DataRef> {
		use DataKind::*;
		[Scene, Object, Mesh, Curve, Light, Camera, Material, World, Image, NodeGroup, Armature, Lattice, Drawing, Volume, Hair, Sound]
			.into_iter()
			.flat_map(|k| self.refs(k))
			.filter(|r| self.anim(*r).is_some_and(|a| !a.is_empty()))
			.collect()
	}

	/// Split a path into the datablock that owns the property and the rest. References on the way are followed, so
	/// `objects/Cube/data/materials/0/nodes/...` works.
	pub fn resolve(&self, path: &str) -> Result<(DataRef, Vec<String>), PropError> {
		let segs = reflect::split(path);
		let mut it = segs.into_iter();
		let root = it.next().ok_or_else(|| PropError::NotFound("empty path".into()))?;
		let mut cur = if root == "scene" {
			DataRef::from(self.scene)
		} else {
			let kind = DataKind::from_root(&root).ok_or_else(|| PropError::NotFound(format!("{root} (start with scene, {})", DataKind::ALL.iter().map(|x| x.1).collect::<Vec<_>>().join(", "))))?;
			let name = it.next().ok_or_else(|| PropError::NotFound(format!("{root}/<name>")))?;
			self.lookup(kind, &name).ok_or_else(|| PropError::NotFound(format!("{root}/{name}")))?
		};
		let mut rest: Vec<String> = Vec::new();
		let tail: Vec<String> = it.collect();
		for (i, s) in tail.iter().enumerate() {
			rest.push(s.clone());
			if i + 1 < tail.len()
				&& let Ok(p) = reflect::walk(self.block(cur).ok_or_else(|| PropError::NotFound(path.into()))?, &rest)
				// a value of a whole list or node tree only to look at it would be slow
				&& matches!(p.kind(), PropKind::Ref(_))
				&& let Value::Ref(r) = p.value()
			{
				cur = r;
				rest.clear();
			}
		}
		Ok((cur, rest))
	}
	pub fn prop(&self, path: &str) -> Result<&dyn Reflect, PropError> {
		let (r, p) = self.resolve(path)?;
		reflect::walk(self.block(r).unwrap(), &p)
	}
	pub fn get_value(&self, path: &str) -> Result<Value, PropError> {
		Ok(self.prop(path)?.value())
	}
	pub fn set_value(&mut self, path: &str, v: &Value) -> Result<(), PropError> {
		let (r, p) = self.resolve(path)?;
		self.set_in(r, &p, v)
	}
	pub fn set_in(&mut self, r: DataRef, p: &[String], v: &Value) -> Result<(), PropError> {
		if p == ["name"] {
			let n = v.as_str().ok_or_else(|| PropError::BadValue("a name is text".into()))?;
			self.rename(r, n);
			return Ok(());
		}
		if p.last().is_some_and(|l| l == "name") && let Some(n) = v.as_str() && self.rename_entry(r, p, n).is_some() {
			return Ok(());
		}
		let Some((last, parent)) = p.split_last() else { return Err(PropError::BadValue("this is a datablock, not a property".into())) };
		// check before writing, so that a failed write leaves the undo history alone
		let holder = reflect::walk(self.block(r).ok_or_else(|| PropError::NotFound(p.join("/")))?, parent)?;
		let fresh = holder.child(last).is_none();
		if fresh && holder.kind() != PropKind::Map {
			return Err(PropError::NotFound(p.join("/")));
		}
		if holder.fields().iter().any(|f| f.name == *last && f.readonly) {
			return Err(PropError::ReadOnly(p.join("/")));
		}
		let v = self.fit(r, p, v)?;
		let holder = reflect::walk_mut(self.block_mut(r).unwrap(), parent)?;
		if fresh { holder.assign(&Value::Map([(last.clone(), v)].into())) } else { holder.child_mut(last).unwrap().assign(&v) }
	}
	/// Names become references where the property wants one; definitions tell what an empty parameter wants.
	fn fit(&self, r: DataRef, p: &[String], v: &Value) -> Result<Value, PropError> {
		let want = match reflect::walk(self.block(r).unwrap(), p) {
			Ok(c) => match c.kind() {
				PropKind::Any => self.def_info(r, p).map(|i| i.kind).unwrap_or(PropKind::Any),
				k => k,
			},
			Err(_) => self.def_info(r, p).map(|i| i.kind).unwrap_or(PropKind::Any),
		};
		match (&want, v) {
			(PropKind::Ref(k), Value::Str(s)) => {
				if s.is_empty() {
					return Ok(Value::None);
				}
				self.lookup(*k, s).map(Value::Ref).ok_or_else(|| PropError::NotFound(format!("{}/{s}", k.root())))
			}
			(PropKind::Any, Value::Str(s)) => match s.split_once('/') {
				Some((root, name)) if DataKind::from_root(root).is_some() => self.lookup(DataKind::from_root(root).unwrap(), &reflect::unseg(name)).map(Value::Ref).ok_or_else(|| PropError::NotFound(s.clone())),
				_ => Ok(v.clone()),
			},
			(PropKind::Enum(o), Value::Str(s)) if !o.iter().any(|x| x.0 == *s) => Err(PropError::BadValue(format!("'{s}' is not one of {}", o.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(", ")))),
			(PropKind::List, Value::List(l)) => {
				// lists of references given by name
				let c = reflect::walk(self.block(r).unwrap(), p)?;
				let kind = c.child("0").map(|x| x.kind()).or_else(|| match p.last().map(String::as_str) {
					Some("materials" | "material_slots") => Some(PropKind::Ref(DataKind::Material)),
					_ => None,
				});
				if let Some(PropKind::Ref(k)) = kind {
					let f = |x: &Value| match x {
						Value::Str(s) => self.lookup(k, s).map(Value::Ref).ok_or_else(|| PropError::NotFound(format!("{}/{s}", k.root()))),
						x => Ok(x.clone()),
					};
					return Ok(Value::List(l.iter().map(f).collect::<Result<_, _>>()?));
				}
				Ok(v.clone())
			}
			_ => Ok(v.clone()),
		}
	}
	/// Definition of a dynamic property: `modifiers/Bevel/params/width`, `nodes/Metal/inputs/Roughness`.
	fn def_info(&self, r: DataRef, p: &[String]) -> Option<PropInfo> {
		if let [s, name] = p
			&& s == "simulation" && r.kind == DataKind::Scene
		{
			return defs::def(DefKind::Physics, "world")?.prop(name).map(|p| p.info());
		}
		let [.., owner_end, _] = p else { return None };
		if owner_end != "params" && owner_end != "inputs" {
			return None;
		}
		let owner = &p[..p.len() - 2];
		let id = reflect::walk(self.block(r)?, owner).ok()?.child("kind")?.value();
		let id = id.as_str()?;
		let name = p.last()?;
		let kinds = if owner.iter().any(|s| s == "constraints") {
			[DefKind::Constraint, DefKind::Node]
		} else if owner.iter().any(|s| s == "effects") {
			[DefKind::Effect, DefKind::Node]
		} else if owner.iter().any(|s| s == "strokes") {
			[DefKind::Shape, DefKind::Modifier]
		} else if owner.iter().any(|s| s == "strips") {
			[if owner.iter().any(|s| s == "modifiers") { DefKind::StripModifier } else { DefKind::Strip }, DefKind::Node]
		} else if owner.iter().any(|s| s == "physics") {
			[DefKind::Physics, DefKind::Physics]
		} else if owner.iter().any(|s| s == "nodes" || s == "compositor") {
			[DefKind::Node, DefKind::Node]
		} else {
			[DefKind::Modifier, DefKind::FModifier]
		};
		let d = kinds.iter().find_map(|k| defs::def(*k, id))?;
		match owner_end.as_str() {
			"params" => d.prop(name).map(|p| p.info()),
			"inputs" => d.inputs.iter().find(|s| s.name == *name).map(|s| s.info()),
			_ => None,
		}
	}
	/// What can be read and set below a path.
	pub fn describe(&self, path: &str) -> Result<Vec<PropInfo>, PropError> {
		let (r, p) = self.resolve(path)?;
		let c = reflect::walk(self.block(r).unwrap(), &p)?;
		let mut f = c.fields();
		for i in &mut f {
			let mut q = p.clone();
			q.push(i.name.clone());
			if let Some(d) = self.def_info(r, &q) {
				*i = d;
			}
		}
		Ok(f)
	}
	/// Value as JSON, references as `objects/Name`.
	pub fn to_json(&self, v: &Value) -> Json {
		match v {
			Value::Ref(r) => match self.name_of(*r) {
				Some(n) => Json::from(format!("{}/{}", r.kind.root(), reflect::seg(n))),
				None => Json::Null,
			},
			Value::List(l) => Json::Array(l.iter().map(|x| self.to_json(x)).collect()),
			Value::Map(m) => Json::Object(m.iter().map(|(k, x)| (k.clone(), self.to_json(x))).collect()),
			v => v.to_json(),
		}
	}
	pub fn get_json(&self, path: &str) -> Result<Json, PropError> {
		let (r, p) = self.resolve(path)?;
		Ok(self.to_json(&reflect::walk(self.block(r).unwrap(), &p)?.value()))
	}
	pub fn set_json(&mut self, path: &str, j: &Json) -> Result<(), PropError> {
		let v = match j {
			// "materials/Steel" is accepted anywhere a reference is
			Json::String(s) => match self.resolve(path).ok().and_then(|(r, p)| reflect::walk(self.block(r)?, &p).ok().map(|c| c.kind())) {
				Some(PropKind::Ref(k)) => Value::Str(s.strip_prefix(&format!("{}/", k.root())).map(reflect::unseg).unwrap_or(s.clone())),
				_ => Value::Str(s.clone()),
			},
			j => Value::from_json(j),
		};
		self.set_value(path, &v)
	}
	pub fn path_of(&self, r: DataRef) -> String {
		format!("{}/{}", r.kind.root(), reflect::seg(self.name_of(r).unwrap_or("?")))
	}

	// ---- scene graph
	/// Add an object to the scene (and to `collection`, or the scene's own).
	pub fn spawn(&mut self, o: Object, collection: Option<Id<Collection>>) -> Id<Object> {
		let id = self.objects.add(o);
		let c = collection.unwrap_or(self.active_scene().collection);
		if let Some(c) = self.collections.get_mut(c) {
			c.objects.push(id);
		}
		id
	}
	pub fn delete_object(&mut self, id: Id<Object>) {
		let children: Vec<_> = self.objects.iter().filter(|(_, o)| o.parent == id).map(|x| x.0).collect();
		for c in children {
			let w = self.world_matrix(c);
			if let Some(o) = self.objects.get_mut(c) {
				o.parent = Id::NONE;
				o.parent_inverse = Mat4::IDENTITY;
				o.set_basis(w);
			}
		}
		for c in self.collections.ids() {
			if self.collections.get(c).unwrap().objects.contains(&id) {
				self.collections.get_mut(c).unwrap().objects.retain(|x| *x != id);
			}
		}
		for s in self.scenes.ids() {
			let (cam, act) = { let s = self.scenes.get(s).unwrap(); (s.camera, s.active) };
			if cam == id || act == id {
				let s = self.scenes.get_mut(s).unwrap();
				if cam == id { s.camera = Id::NONE }
				if act == id { s.active = Id::NONE }
			}
		}
		self.objects.remove(id);
	}
	/// Collections below (and with) `root`, each once.
	pub fn collection_tree(&self, root: Id<Collection>) -> Vec<Id<Collection>> {
		let (mut out, mut stack) = (Vec::new(), vec![root]);
		while let Some(c) = stack.pop() {
			if !out.contains(&c)
				&& let Some(x) = self.collections.get(c)
			{
				out.push(c);
				stack.extend(x.children.iter().rev());
			}
		}
		out
	}
	/// Objects of a scene, each once; `render` / viewport visibility of collections is applied when asked.
	pub fn scene_objects(&self, scene: Id<Scene>) -> Vec<Id<Object>> {
		let Some(s) = self.scenes.get(scene) else { return Vec::new() };
		let mut seen = rustc_hash::FxHashSet::default();
		self.collection_tree(s.collection).into_iter().flat_map(|c| self.collections.get(c).unwrap().objects.clone()).filter(|o| seen.insert(*o) && self.objects.get(*o).is_some()).collect()
	}
	/// World matrix from parents only: no constraints, no bones. The evaluated scene has the final one.
	pub fn world_matrix(&self, id: Id<Object>) -> Mat4 {
		let mut m = Mat4::IDENTITY;
		let mut cur = id;
		for _ in 0..1024 {
			let Some(o) = self.objects.get(cur) else { break };
			m = o.parent_inverse * o.basis() * m;
			cur = o.parent;
		}
		m
	}
	pub fn selected(&self) -> Vec<Id<Object>> {
		self.scene_objects(self.scene).into_iter().filter(|o| self.objects.get(*o).unwrap().selected).collect()
	}
	pub fn active(&self) -> Option<Id<Object>> {
		let a = self.active_scene().active;
		self.objects.get(a).map(|_| a)
	}
	pub fn select_only(&mut self, ids: &[Id<Object>]) {
		for (i, s) in self.objects.iter().map(|(i, o)| (i, o.selected)).collect::<Vec<_>>() {
			let want = ids.contains(&i);
			if want != s {
				self.objects.get_mut(i).unwrap().selected = want;
			}
		}
		if let Some(l) = ids.last() {
			self.active_scene_mut().active = *l;
		}
	}
	/// Material in a slot: the object's own, else that of its data.
	pub fn material_in(&self, o: &Object, slot: usize) -> Option<Id<Material>> {
		if let Some(m) = o.material_slots.get(slot).filter(|m| self.materials.get(**m).is_some()) {
			return Some(*m);
		}
		let list: &[Id<Material>] = match o.data? {
			r if r.kind == DataKind::Mesh => &self.meshes.get(r.id()?)?.materials,
			r if r.kind == DataKind::Curve => &self.curves.get(r.id()?)?.materials,
			r if r.kind == DataKind::Hair => &self.hairs.get(r.id()?)?.materials,
			r if r.kind == DataKind::Volume => &self.volumes.get(r.id()?)?.materials,
			r if r.kind == DataKind::Drawing => &self.drawings.get(r.id()?)?.materials,
			_ => return None,
		};
		list.get(slot).copied().filter(|m| self.materials.get(*m).is_some())
	}
}
