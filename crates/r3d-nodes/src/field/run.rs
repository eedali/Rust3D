//! Walks a value graph on the processor: groups, zones, muted nodes, settings and links become fields and things.
use super::{Cell, Elem, Field, Kind, Nothing, cell_from, eval};
use crate::graph;
use anyhow::{Result, anyhow, bail};
use parking_lot::RwLock;
use r3d_core::defs::{self, Def, DefKind, SocketDef, SocketKind};
use glam::Mat4;
use r3d_core::{DataRef, Document, Id, Node, NodeTree, Object, Value};
use rustc_hash::{FxHashMap, FxHashSet};
use std::any::Any;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::{Arc, LazyLock};

/// What travels along a link.
#[derive(Clone, Default)]
pub enum Val {
	#[default]
	None,
	Field(Field),
	Str(Arc<str>),
	Ref(DataRef),
	/// geometry and whatever else a crate above defines
	Ext(Arc<dyn Any + Send + Sync>),
}
impl<T: Elem> From<T> for Val {
	fn from(v: T) -> Val {
		Val::Field(v.into())
	}
}
impl From<Field> for Val {
	fn from(f: Field) -> Val {
		Val::Field(f)
	}
}
impl From<&str> for Val {
	fn from(s: &str) -> Val {
		Val::Str(s.into())
	}
}
impl From<String> for Val {
	fn from(s: String) -> Val {
		Val::Str(s.into())
	}
}
impl std::fmt::Debug for Val {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Val::None => write!(f, "None"),
			Val::Field(x) => write!(f, "{x:?}"),
			Val::Str(s) => write!(f, "{s:?}"),
			Val::Ref(r) => write!(f, "{r:?}"),
			Val::Ext(_) => write!(f, "Thing"),
		}
	}
}
/// A setting or default as something that can travel.
pub fn val_from(v: &Value, k: SocketKind) -> Val {
	match (v, Kind::of(k)) {
		(Value::None, _) => Val::None,
		(Value::Ref(r), _) => Val::Ref(*r),
		(Value::Str(s), None) => Val::Str(s.as_str().into()),
		(v, Some(k)) => Val::Field(Field::one(cell_from(v, k))),
		_ => Val::None,
	}
}

#[derive(Clone, Debug, PartialEq)]
pub struct Warning {
	/// `Group/Node`
	pub node: String,
	pub text: String,
	pub error: bool,
}

#[derive(Default)]
struct Index {
	by_id: FxHashMap<u32, usize>,
	/// links by (node, socket) they end in
	into: FxHashMap<(u32, String), Vec<usize>>,
	from: FxHashSet<(u32, String)>,
	viewer: Option<usize>,
}
/// One call: the open tree or a group inside another, or one round of a zone.
pub struct Frame<'a> {
	pub tree: &'a NodeTree,
	index: Rc<Index>,
	/// tells equal nodes of different calls and rounds apart
	pub path: u64,
	parent: Option<Rc<Frame<'a>>>,
	call: Option<&'a Node>,
	/// what the group input gives when nobody calls: the inputs of a modifier or tool
	args: Rc<FxHashMap<String, Val>>,
	zone: Option<Zone>,
	name: String,
}
#[derive(Clone)]
struct Zone {
	/// the node that opens the zone, and what it gives this time
	input: u32,
	values: Rc<FxHashMap<String, Val>>,
	/// nodes that depend on it; all others belong to the outside
	body: Rc<FxHashSet<u32>>,
}

/// What a graph may ask about the world it runs in.
pub trait Host {
	/// the object that is being made
	fn object(&self) -> Id<Object> {
		Id::NONE
	}
	/// frame
	fn time(&self) -> f64 {
		0.0
	}
	fn render(&self) -> bool {
		false
	}
	fn world(&self, _: Id<Object>) -> Mat4 {
		Mat4::IDENTITY
	}
	/// Finished geometry of another object, as geometry sockets carry it.
	fn geometry(&self, _: Id<Object>) -> Option<Val> {
		None
	}
	/// Whatever the crate above keeps here.
	fn any(&self) -> &dyn Any {
		&()
	}
}
impl Host for () {}

/// Work of a node: read inputs from the run, publish outputs with `out`.
pub type Emit = fn(&mut Run, &Node) -> Result<()>;
static EMIT: LazyLock<RwLock<FxHashMap<String, Emit>>> = LazyLock::new(Default::default);
/// Give a node kind its meaning on the processor. Its definition is registered on its own.
pub fn register(kind: &str, f: Emit) {
	EMIT.write().insert(kind.into(), f);
}
pub fn registered(kind: &str) -> bool {
	EMIT.read().contains_key(kind)
}

type Key = (u64, u32, String);
/// Part of a graph that travels along a link and is run where somebody calls it. It lives as long as the run it was made in.
pub struct Closure {
	key: u64,
	node: u32,
}
static CLOSURES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
pub struct Run<'a> {
	pub doc: &'a Document,
	pub host: &'a dyn Host,
	cur: Rc<Frame<'a>>,
	memo: FxHashMap<Key, Val>,
	trees: FxHashMap<*const NodeTree, Rc<Index>>,
	defs: FxHashMap<String, Arc<Def>>,
	sockets: FxHashMap<(*const NodeTree, u32), Rc<graph::Sockets>>,
	busy: Vec<(u64, u32)>,
	closures: FxHashMap<u64, Rc<Frame<'a>>>,
	pub warnings: Vec<Warning>,
	/// time spent per node, when asked for
	pub times: Option<FxHashMap<String, f64>>,
	/// what arrives at a viewer that is on
	pub shown: Option<Val>,
	pub stop: Option<Arc<std::sync::atomic::AtomicBool>>,
}

fn mix(a: u64, b: impl Hash) -> u64 {
	let mut h = rustc_hash::FxHasher::default();
	(a, b).hash(&mut h);
	h.finish()
}

impl<'a> Run<'a> {
	pub fn new(doc: &'a Document, tree: &'a NodeTree, args: FxHashMap<String, Val>, host: &'a dyn Host) -> Run<'a> {
		crate::init();
		let mut trees = FxHashMap::default();
		let index = Rc::new(index(tree));
		trees.insert(tree as *const _, index.clone());
		Run {
			doc,
			host,
			cur: Rc::new(Frame { tree, index, path: 0, parent: None, call: None, args: Rc::new(args), zone: None, name: String::new() }),
			memo: FxHashMap::default(),
			trees,
			defs: FxHashMap::default(),
			sockets: FxHashMap::default(),
			busy: Vec::new(),
			closures: FxHashMap::default(),
			warnings: Vec::new(),
			times: None,
			shown: None,
			stop: None,
		}
	}
	pub fn tree(&self) -> &'a NodeTree {
		self.cur.tree
	}
	/// Number of this call and round: a key for caches that outlive the run.
	pub fn path(&self) -> u64 {
		self.cur.path
	}
	fn index_of(&mut self, t: &'a NodeTree) -> Rc<Index> {
		self.trees.entry(t as *const _).or_insert_with(|| Rc::new(index(t))).clone()
	}
	pub fn def(&mut self, kind: &str) -> Option<Arc<Def>> {
		if let Some(d) = self.defs.get(kind) {
			return Some(d.clone());
		}
		let d = defs::def(DefKind::Node, kind)?;
		self.defs.insert(kind.into(), d.clone());
		Some(d)
	}
	pub fn sockets(&mut self, n: &Node) -> Rc<graph::Sockets> {
		let k = (self.cur.tree as *const _, n.id);
		if let Some(s) = self.sockets.get(&k) {
			return s.clone();
		}
		let s = Rc::new(graph::sockets(self.doc, self.cur.tree, n));
		self.sockets.insert(k, s.clone());
		s
	}
	pub fn warn(&mut self, n: &Node, text: impl Into<String>) {
		self.tell(n, text.into(), false);
	}
	/// Something a person has to know about a node; an error stops nothing.
	pub fn tell(&mut self, n: &Node, text: String, error: bool) {
		let w = Warning { node: format!("{}{}", self.cur.name, n.name), text, error };
		if !self.warnings.contains(&w) && self.warnings.len() < 200 {
			self.warnings.push(w);
		}
	}

	// ---- settings
	pub fn param(&mut self, n: &Node, name: &str) -> Value {
		if n.exposed.iter().any(|e| e == name) && self.linked(n, name) {
			match self.input(n, name) {
				Ok(Val::Str(s)) => {
					let d = self.def(&n.kind);
					let words = d.as_ref().and_then(|d| d.prop(name)).map(|p| p.options.as_slice()).unwrap_or_default();
					let same = |a: &str| graph::norm(a) == graph::norm(&s);
					return match words.iter().find(|w| same(&w.0) || same(&w.1)) {
						Some(w) => w.0.as_str().into(),
						None if words.is_empty() => Value::Str(s.to_string()),
						None => {
							self.warn(n, format!("'{s}' is not one of {}", words.iter().map(|w| w.0.as_str()).collect::<Vec<_>>().join(", ")));
							words[0].0.as_str().into()
						}
					};
				}
				Ok(Val::Ref(r)) => return Value::Ref(r),
				Ok(Val::Field(f)) => {
					if f.fixed().is_none() {
						self.warn(n, format!("{name} must be one value for all elements, not a field"));
					}
					return setting(&f);
				}
				_ => {}
			}
		}
		n.params.get(name).cloned().or_else(|| self.def(&n.kind)?.prop(name).map(|p| p.default.clone())).unwrap_or_default()
	}
	pub fn ps(&mut self, n: &Node, name: &str) -> String {
		self.param(n, name).as_str().unwrap_or_default().to_string()
	}
	pub fn pf(&mut self, n: &Node, name: &str) -> f32 {
		self.param(n, name).f32()
	}
	pub fn pi(&mut self, n: &Node, name: &str) -> i64 {
		self.param(n, name).as_i64().unwrap_or(0)
	}
	pub fn pb(&mut self, n: &Node, name: &str) -> bool {
		self.param(n, name).as_bool().unwrap_or(false)
	}
	pub fn id<T: r3d_core::Datablock>(&mut self, n: &Node, name: &str) -> Option<Id<T>> {
		self.param(n, name).as_ref().and_then(|r| r.id())
	}

	// ---- inputs
	pub fn linked(&self, n: &Node, socket: &str) -> bool {
		self.cur.index.into.contains_key(&(n.id, socket.to_string()))
	}
	/// Is this output of the node used by anybody?
	pub fn used(&self, n: &Node, socket: &str) -> bool {
		self.cur.index.from.contains(&(n.id, socket.to_string()))
	}
	pub fn socket(&mut self, n: &Node, socket: &str) -> Option<SocketDef> {
		self.sockets(n).inputs.iter().find(|s| s.name == socket).cloned()
	}
	/// What arrives at a socket; its own value when nothing is plugged in; None when it has none.
	pub fn input(&mut self, n: &Node, socket: &str) -> Result<Val> {
		if let Some(l) = self.cur.index.into.get(&(n.id, socket.to_string())).map(|l| l[0]) {
			let l = &self.cur.tree.links[l];
			return self.output(l.from, &l.from_socket);
		}
		Ok(self.constant(n, socket))
	}
	pub fn constant(&mut self, n: &Node, socket: &str) -> Val {
		let Some(s) = self.socket(n, socket) else { return Val::None };
		match n.inputs.get(socket).filter(|v| **v != Value::None) {
			Some(v) => val_from(v, s.kind),
			None => val_from(&s.default, s.kind),
		}
	}
	/// Everything plugged into a socket that takes many links.
	pub fn inputs(&mut self, n: &Node, socket: &str) -> Result<Vec<Val>> {
		let l = self.cur.index.into.get(&(n.id, socket.to_string())).cloned().unwrap_or_default();
		l.into_iter()
			.map(|l| {
				let l = &self.cur.tree.links[l];
				self.output(l.from, &l.from_socket)
			})
			.collect()
	}
	/// Input as a field of a kind.
	pub fn field(&mut self, n: &Node, socket: &str, k: Kind) -> Result<Field> {
		self.field_or(n, socket, || Field::one(Cell::zero(k)), k)
	}
	/// Input as a field, or this when nothing is there.
	pub fn field_or(&mut self, n: &Node, socket: &str, other: impl FnOnce() -> Field, k: Kind) -> Result<Field> {
		Ok(match self.input(n, socket)? {
			Val::Field(f) => f.to(k),
			Val::None => other().to(k),
			_ => {
				self.warn(n, format!("{socket} takes numbers, not what is plugged in"));
				other().to(k)
			}
		})
	}
	/// One value for the whole node. A field without a place to look at is asked once, in the void.
	pub fn one<T: Elem>(&mut self, n: &Node, socket: &str) -> Result<T> {
		let f = self.field(n, socket, T::KIND)?;
		if f.fixed().is_none() {
			self.warn(n, format!("{socket} must be one value for all elements, not a field"));
		}
		Ok(eval::<T>(&Nothing(1), &f).at(0))
	}
	pub fn text(&mut self, n: &Node, socket: &str) -> Result<Arc<str>> {
		Ok(match self.input(n, socket)? {
			Val::Str(s) => s,
			_ => "".into(),
		})
	}
	pub fn reference<T: r3d_core::Datablock>(&mut self, n: &Node, socket: &str) -> Result<Option<Id<T>>> {
		Ok(match self.input(n, socket)? {
			Val::Ref(r) => r.id(),
			_ => None,
		})
	}
	/// Publish an output.
	pub fn out(&mut self, n: &Node, socket: &str, v: impl Into<Val>) {
		self.memo.insert((self.cur.path, n.id, socket.to_string()), v.into());
	}

	// ---- walking
	/// Value of an output of a node of the present tree.
	pub fn output(&mut self, id: u32, socket: &str) -> Result<Val> {
		// what a zone does not touch belongs to the world outside it
		if let Some(z) = &self.cur.zone
			&& !z.body.contains(&id)
		{
			let me = self.cur.clone();
			self.cur = me.parent.clone().unwrap();
			let r = self.output(id, socket);
			self.cur = me;
			return r;
		}
		let k = (self.cur.path, id, socket.to_string());
		if let Some(v) = self.memo.get(&k) {
			return Ok(v.clone());
		}
		if self.stop.as_ref().is_some_and(|s| s.load(std::sync::atomic::Ordering::Relaxed)) {
			bail!("stopped");
		}
		let i = *self.cur.index.by_id.get(&id).ok_or_else(|| anyhow!("a link starts at a missing node"))?;
		let n = &self.cur.tree.nodes[i];
		if let Some(z) = &self.cur.zone
			&& z.input == id
		{
			return Ok(z.values.get(socket).cloned().unwrap_or_default());
		}
		if self.busy.contains(&(self.cur.path, id)) {
			bail!("the graph runs in a circle at '{}'", n.name);
		}
		if self.busy.len() > 4000 {
			bail!("the graph is nested too deeply");
		}
		self.busy.push((self.cur.path, id));
		let t = self.times.is_some().then(std::time::Instant::now);
		let r = self.node(n);
		self.busy.pop();
		if let (Some(t), Some(l)) = (t, &mut self.times) {
			*l.entry(format!("{}{}", self.cur.name, n.name)).or_default() += t.elapsed().as_secs_f64();
		}
		if let Err(e) = r {
			let text = format!("{e:#}");
			if text == "stopped" || text.starts_with("the graph ") {
				return Err(e);
			}
			// a node that fails gives nothing; the rest of the graph goes on
			self.tell(n, text, true);
			self.memo.insert(k, Val::None);
			return Ok(Val::None);
		}
		Ok(self.memo.entry(k).or_default().clone())
	}
	fn node(&mut self, n: &'a Node) -> Result<()> {
		if n.mute {
			return self.pass(n);
		}
		match n.kind.as_str() {
			"missing" => {
				self.warn(n, format!("there is no node '{}' here; it hands on what comes in", n.params.get("label").and_then(Value::as_str).unwrap_or(&n.name)));
				return self.pass(n);
			}
			"group" => return self.group(n),
			"group_input" => return self.group_input(n),
			"reroute" => {
				let v = self.input(n, "Input")?;
				self.out(n, "Output", v);
				return Ok(());
			}
			_ => {}
		}
		let f = *EMIT.read().get(&n.kind).ok_or_else(|| anyhow!("node type '{}' does not work here", n.kind))?;
		f(self, n)
	}
	/// Muted: hand on the first input of the same kind.
	fn pass(&mut self, n: &Node) -> Result<()> {
		let s = self.sockets(n);
		for o in &s.outputs {
			let from = s.inputs.iter().find(|i| i.kind == o.kind && self.linked(n, &i.name)).or_else(|| s.inputs.iter().find(|i| i.kind == o.kind));
			let v = match from {
				Some(i) => self.input(n, &i.name)?,
				None => Val::None,
			};
			self.out(n, &o.name, v);
		}
		Ok(())
	}
	fn group(&mut self, n: &'a Node) -> Result<()> {
		let g = self.doc.node_groups.get(n.group).ok_or_else(|| anyhow!("no group chosen"))?;
		let mut depth = 0;
		let mut f = Some(&self.cur);
		while let Some(x) = f {
			depth += 1;
			f = x.parent.as_ref();
		}
		if depth > 64 {
			bail!("groups are nested too deeply");
		}
		let index = self.index_of(&g.nodes);
		let want: Vec<bool> = g.nodes.interface.iter().filter(|i| i.output).map(|i| self.used(n, &i.name)).collect();
		let path = mix(self.cur.path, n.id);
		let frame = Rc::new(Frame { tree: &g.nodes, index, path, parent: Some(self.cur.clone()), call: Some(n), args: Rc::default(), zone: None, name: format!("{}{}/", self.cur.name, n.name) });
		let me = std::mem::replace(&mut self.cur, frame);
		let r = self.results_of(&want);
		self.cur = me;
		// what the group made on the way is not needed again
		self.memo.retain(|k, _| k.0 != path);
		for (k, v) in r? {
			self.out(n, &k, v);
		}
		Ok(())
	}
	/// All outputs of the present tree by the name of the interface.
	pub fn results(&mut self) -> Result<Vec<(String, Val)>> {
		self.results_of(&[])
	}
	fn results_of(&mut self, want: &[bool]) -> Result<Vec<(String, Val)>> {
		let t = self.cur.tree;
		let o = t.nodes.iter().find(|n| n.kind == "group_output");
		let mut out = Vec::new();
		for (at, i) in t.interface.iter().filter(|i| i.output).enumerate() {
			if want.get(at) == Some(&false) {
				continue;
			}
			let k = SocketKind::from_name(&i.kind).unwrap_or_default();
			let v = match o {
				Some(o) if self.linked(o, &i.name) => {
					let v = self.input(o, &i.name)?;
					match (v, Kind::of(k)) {
						(Val::Field(f), Some(k)) => Val::Field(f.to(k)),
						(v, _) => v,
					}
				}
				_ => val_from(&i.default, k),
			};
			out.push((i.name.clone(), v));
		}
		if let Some(v) = self.cur.index.viewer.filter(|_| !self.host.render()) {
			self.shown = Some(self.input(&t.nodes[v], "Geometry")?);
		}
		Ok(out)
	}
	fn group_input(&mut self, n: &Node) -> Result<()> {
		// inside a zone the group's own frame is further out
		let mut at = self.cur.clone();
		while at.zone.is_some() {
			at = at.parent.clone().unwrap();
		}
		for i in at.tree.interface.iter().filter(|i| !i.output) {
			let k = SocketKind::from_name(&i.kind).unwrap_or_default();
			let mut v = match (at.call, &at.parent) {
				(Some(call), Some(p)) => {
					let me = std::mem::replace(&mut self.cur, p.clone());
					let r = self.input(call, &i.name);
					self.cur = me;
					r?
				}
				_ => at.args.get(&i.name).cloned().unwrap_or_else(|| if i.implicit.is_empty() { val_from(&i.default, k) } else { Val::None }),
			};
			if matches!(v, Val::None) {
				v = match i.implicit.as_str() {
					"scene_frame" => (self.host.time() as f32).into(),
					"self_object" if self.host.object() != Id::NONE => Val::Ref(self.host.object().into()),
					w => implied(w),
				};
			}
			if let (Val::Field(f), Some(k)) = (&v, Kind::of(k)) {
				v = Val::Field(f.to(k));
			}
			self.out(n, &i.name, v);
		}
		Ok(())
	}

	// ---- closures
	/// What lies between a closure input and this closure output, as a thing.
	pub fn closure(&mut self, n: &Node) -> Closure {
		let key = CLOSURES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
		self.closures.insert(key, self.cur.clone());
		Closure { key, node: n.id }
	}
	/// Run a closure: what its input gives, and which of its results are wanted. Nothing when it is from another run.
	pub fn call(&mut self, c: &Closure, round: u64, values: FxHashMap<String, Val>, want: &dyn Fn(&str) -> bool) -> Result<Option<FxHashMap<String, Val>>> {
		let Some(home) = self.closures.get(&c.key).cloned() else { return Ok(None) };
		let Some(end) = home.tree.node(c.node) else { return Ok(None) };
		if self.busy.len() > 4000 {
			bail!("closures call each other without an end");
		}
		let round = mix(self.cur.path, round);
		let me = std::mem::replace(&mut self.cur, home);
		let results = |r: &mut Self| -> Result<FxHashMap<String, Val>> {
			let l: Vec<String> = r.sockets(end).inputs.iter().map(|s| s.name.clone()).filter(|s| want(s)).collect();
			l.into_iter().map(|s| Ok((s.clone(), r.input(end, &s)?))).collect()
		};
		let r = match partner(self.cur.tree, end, "closure_input") {
			Some(i) => self.zone(i, round, values, results),
			None => results(self),
		};
		self.cur = me;
		r.map(Some)
	}

	// ---- zones
	/// The other end of a zone: a node of kind `kind` with the same `zone` setting.
	pub fn partner(&mut self, n: &Node, kind: &str) -> Result<&'a Node> {
		partner(self.cur.tree, n, kind).ok_or_else(|| anyhow!("this end of the zone has no partner"))
	}
	/// Run `f` with the zone that `input` opens giving `values`; `round` tells the rounds apart.
	pub fn zone<R>(&mut self, input: &Node, round: u64, values: FxHashMap<String, Val>, f: impl FnOnce(&mut Self) -> Result<R>) -> Result<R> {
		let body = {
			let t = self.cur.tree;
			let mut b = FxHashSet::default();
			let mut stack = vec![input.id];
			while let Some(x) = stack.pop() {
				if b.insert(x) {
					stack.extend(t.links.iter().filter(|l| l.from == x).map(|l| l.to));
				}
			}
			Rc::new(b)
		};
		let frame = Rc::new(Frame {
			tree: self.cur.tree,
			index: self.cur.index.clone(),
			path: mix(mix(self.cur.path, input.id), round + 1),
			parent: Some(self.cur.clone()),
			call: None,
			args: self.cur.args.clone(),
			zone: Some(Zone { input: input.id, values: Rc::new(values), body }),
			name: self.cur.name.clone(),
		});
		let path = frame.path;
		let me = std::mem::replace(&mut self.cur, frame);
		let r = f(self);
		self.cur = me;
		// a round is over: what it made is not needed again
		self.memo.retain(|k, _| k.0 != path);
		r
	}
}
/// What an input of a group stands for when nobody gives it anything.
fn implied(what: &str) -> Val {
	match what {
		"position" => Field::position().into(),
		"normal" => Field::normal().into(),
		"index" => Field::index().into(),
		"id_or_index" => {
			let i = Field::index();
			Field::fetch(Kind::Int, "id or index", move |s| s.named("id").map(|a| a.to(Kind::Int)).unwrap_or_else(|| super::evaluate(s, &[&i]).pop().unwrap())).into()
		}
		"instance_transform" => Field::named_or("transform", Cell::Mat(Mat4::IDENTITY)).into(),
		"handle_left" | "handle_right" => Field::named(Kind::Vec, what).into(),
		_ => Val::None,
	}
}
/// A field without a place to look at, as a setting.
fn setting(f: &Field) -> Value {
	match super::evaluate(&Nothing(1), &[f]).pop().unwrap().get(0) {
		Cell::Float(v) => Value::Float(v as f64),
		Cell::Int(v) => Value::Int(v as i64),
		Cell::Bool(v) => Value::Bool(v),
		Cell::Vec(v) => Value::Vec3(v),
		Cell::Color(v) => Value::Vec4(v),
		c => Value::Vec3(glam::Vec3::uncell(&super::convert(c, Kind::Vec)).unwrap_or_default()),
	}
}
/// The other end of a zone node.
pub fn partner<'a>(t: &'a NodeTree, n: &Node, kind: &str) -> Option<&'a Node> {
	let name = |n: &Node| n.params.get("zone").and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
	let me = name(n);
	t.nodes.iter().find(|m| m.kind == kind && name(m) == me)
}
fn index(t: &NodeTree) -> Index {
	let mut i = Index::default();
	for (k, n) in t.nodes.iter().enumerate() {
		i.by_id.insert(n.id, k);
		if n.kind == "viewer" && !n.mute && n.params.get("show").and_then(Value::as_bool) == Some(true) {
			i.viewer = Some(k);
		}
	}
	for (k, l) in t.links.iter().enumerate() {
		if i.by_id.contains_key(&l.from) {
			i.into.entry((l.to, l.to_socket.clone())).or_default().push(k);
			i.from.insert((l.from, l.from_socket.clone()));
		}
	}
	i
}

/// Sockets of a list of items, `[[name, kind], ...]`, as zones and capture nodes have them.
pub fn items(v: &Value) -> Vec<(String, SocketKind)> {
	let Value::List(l) = v else { return Vec::new() };
	l.iter()
		.filter_map(|i| match i {
			Value::List(p) => Some((p.first()?.as_str()?.to_string(), p.get(1).and_then(|k| SocketKind::from_name(k.as_str()?)).unwrap_or_default())),
			Value::Str(s) => Some((s.clone(), SocketKind::Float)),
			_ => None,
		})
		.collect()
}

/// A socket of a tree as a field, outside of any geometry: baking, displacement, brushes. Warnings are lost.
pub fn of_input(doc: &Document, tree: &NodeTree, node: u32, socket: &str, k: Kind) -> Result<Field> {
	let n = tree.node(node).ok_or_else(|| anyhow!("no node {node}"))?;
	let mut r = Run::new(doc, tree, FxHashMap::default(), &());
	let f = r.field(n, socket, k)?;
	match r.warnings.iter().find(|w| w.error) {
		Some(w) => Err(anyhow!("{}: {}", w.node, w.text)),
		None => Ok(f),
	}
}
