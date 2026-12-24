//! A compositor tree as a plain list of work: groups opened, reroutes and muted nodes gone, time known.
use super::{Inputs, kinds};
use anyhow::{Result, anyhow, bail};
use r3d_core::defs::{self, Def, DefKind, SocketKind};
use r3d_core::{Node, NodeTree, Value};
use r3d_nodes::graph::{self, Sockets};
use r3d_nodes::tex::Curve;
use rustc_hash::{FxHashMap, FxHasher};
use std::fmt::Write;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

/// What arrives at a socket.
#[derive(Clone, Debug)]
pub enum In {
	/// an output of an operation before this one
	From(usize, String),
	Value(Value),
	/// left to the node: its own coordinates, or nothing at all
	Nothing,
}
pub struct Op {
	pub node: Node,
	/// ids of the group nodes round it, outermost first
	pub path: Arc<[u32]>,
	/// `Group/Node`
	pub name: String,
	pub def: Arc<Def>,
	pub socks: Sockets,
	pub ins: FxHashMap<String, In>,
	/// the same number means the same picture
	pub key: u64,
	/// one value for the whole picture
	pub uniform: bool,
	/// a picture comes in somewhere above
	pub pictures: bool,
}
impl Op {
	pub fn kind(&self) -> &str {
		&self.node.kind
	}
	pub fn param(&self, n: &str) -> Value {
		self.def.get(&self.node.params, n)
	}
	pub fn ps(&self, n: &str) -> String {
		self.param(n).as_str().unwrap_or_default().to_string()
	}
	pub fn pf(&self, n: &str) -> f32 {
		self.param(n).f32()
	}
	pub fn pb(&self, n: &str) -> bool {
		self.param(n).as_bool().unwrap_or(false)
	}
	pub fn pi(&self, n: &str) -> i64 {
		self.param(n).as_i64().unwrap_or(0)
	}
	pub fn input(&self, n: &str) -> &In {
		self.ins.get(n).unwrap_or(&In::Nothing)
	}
	pub fn linked(&self, n: &str) -> bool {
		matches!(self.input(n), In::From(..))
	}
	pub fn socket(&self, n: &str) -> SocketKind {
		self.socks.inputs.iter().find(|s| s.name == n).map(|s| s.kind).unwrap_or_default()
	}
	pub fn output(&self, n: &str) -> SocketKind {
		self.socks.outputs.iter().find(|s| s.name == n).map(|s| s.kind).unwrap_or_default()
	}
}

/// What went wrong or was guessed at a node.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
	/// `Group/Node`
	pub node: String,
	pub id: (Vec<u32>, u32),
	pub text: String,
	pub error: bool,
}

struct Level<'a> {
	tree: &'a NodeTree,
	call: Option<(Rc<Level<'a>>, &'a Node)>,
	path: Arc<[u32]>,
	name: String,
}
pub struct Flat<'a> {
	pub inp: &'a Inputs<'a>,
	pub ops: Vec<Op>,
	pub notes: Vec<Note>,
	seen: FxHashMap<(Arc<[u32]>, u32), Option<usize>>,
	plates: FxHashMap<String, usize>,
	/// keys start with this: size of the canvas and all else every picture depends on
	base: u64,
}
/// A node the result is taken from.
pub struct Sink {
	pub op: usize,
	/// the output meant; empty: the node itself decides
	pub out: String,
	pub path: Arc<[u32]>,
	pub id: u32,
}

struct Say<'h>(&'h mut FxHasher);
impl Write for Say<'_> {
	fn write_str(&mut self, s: &str) -> std::fmt::Result {
		self.0.write(s.as_bytes());
		Ok(())
	}
}
pub fn hash_of(v: &impl std::fmt::Debug, h: &mut FxHasher) {
	let _ = write!(Say(h), "{v:?}");
	h.write_u8(255);
}

impl<'a> Flat<'a> {
	pub fn new(inp: &'a Inputs<'a>) -> Flat<'a> {
		let mut h = FxHasher::default();
		(inp.size, inp.rect.map(f32::to_bits), inp.full, inp.precise).hash(&mut h);
		Flat { inp, ops: Vec::new(), notes: Vec::new(), seen: FxHashMap::default(), plates: FxHashMap::default(), base: h.finish() }
	}
	/// Take in the nodes of a tree that `want` picks and everything they need. Nodes in groups are found too.
	pub fn sinks(&mut self, tree: &'a NodeTree, want: &dyn Fn(&[u32], &Node) -> bool) -> Vec<Sink> {
		let top = Rc::new(Level { tree, call: None, path: [].into(), name: String::new() });
		let mut out = Vec::new();
		self.search(&top, want, &mut out);
		out
	}
	fn search(&mut self, lv: &Rc<Level<'a>>, want: &dyn Fn(&[u32], &Node) -> bool, out: &mut Vec<Sink>) {
		for n in lv.tree.nodes.iter().filter(|n| !n.mute) {
			if want(&lv.path, n) {
				let r = if matches!(n.kind.as_str(), "render_layers" | "scene_time" | "time_curve" | "switch" | "group" | "reroute" | "group_input") {
					// these only hand on
					let first = graph::sockets(self.inp.doc, lv.tree, n).outputs.first().map(|o| o.name.clone()).unwrap_or_default();
					self.from(lv, n.id, &first).map(|i| match i {
						In::From(op, o) => Some((op, o)),
						_ => None,
					})
				} else if matches!(n.kind.as_str(), "group_output" | "frame") {
					Ok(None)
				} else {
					self.visit(lv, n).map(|op| Some((op, String::new())))
				};
				match r {
					Ok(Some((op, o))) => out.push(Sink { op, out: o, path: lv.path.clone(), id: n.id }),
					Ok(None) => {}
					Err(e) => self.note(lv, n, e.to_string(), true),
				}
			}
			if n.kind == "group"
				&& let Some(l) = self.enter(lv, n)
			{
				self.search(&l, want, out);
			}
		}
	}
	fn note(&mut self, lv: &Level, n: &Node, text: String, error: bool) {
		let m = Note { node: format!("{}{}", lv.name, n.name), id: (lv.path.to_vec(), n.id), text, error };
		if !self.notes.contains(&m) {
			self.notes.push(m);
		}
	}
	fn enter(&self, lv: &Rc<Level<'a>>, n: &'a Node) -> Option<Rc<Level<'a>>> {
		let g = self.inp.doc.node_groups.get(n.group)?;
		if lv.path.len() > 32 {
			return None;
		}
		Some(Rc::new(Level { tree: &g.nodes, call: Some((lv.clone(), n)), path: lv.path.iter().copied().chain([n.id]).collect(), name: format!("{}{}/", lv.name, n.name) }))
	}
	fn visit(&mut self, lv: &Rc<Level<'a>>, n: &'a Node) -> Result<usize> {
		let at = (lv.path.clone(), n.id);
		match self.seen.get(&at) {
			Some(Some(i)) => return Ok(*i),
			Some(None) => bail!("the graph runs in a circle at '{}'", n.name),
			None => {}
		}
		let def = defs::def(DefKind::Node, &n.kind).ok_or_else(|| anyhow!("no node kind '{}'", n.kind))?;
		if !kinds::known(&n.kind) {
			bail!("'{}' does not work in the compositor", def.label);
		}
		self.seen.insert(at.clone(), None);
		let socks = graph::sockets(self.inp.doc, lv.tree, n);
		let mut ins = FxHashMap::default();
		for s in &socks.inputs {
			let v = match self.input(lv, n, &s.name) {
				Ok(v) => v,
				Err(e) => {
					self.note(lv, n, e.to_string(), true);
					In::Value(s.default.clone())
				}
			};
			ins.insert(s.name.clone(), v);
		}
		for (s, name) in kinds::hidden(&n.kind, n, self.inp) {
			let v = self.plate(&name).map_or(In::Nothing, |i| In::From(i, "Out".into()));
			ins.insert(s, v);
		}
		let i = self.push(n.clone(), lv.path.clone(), format!("{}{}", lv.name, n.name), def, socks, ins);
		self.seen.insert(at, Some(i));
		Ok(i)
	}
	fn push(&mut self, node: Node, path: Arc<[u32]>, name: String, def: Arc<Def>, socks: Sockets, ins: FxHashMap<String, In>) -> usize {
		let mut h = FxHasher::default();
		(self.base, &node.kind).hash(&mut h);
		hash_of(&node.params, &mut h);
		let mut names: Vec<&String> = ins.keys().collect();
		names.sort();
		let (mut uniform, mut pictures) = (kinds::uniform(&node.kind), false);
		for k in names {
			k.hash(&mut h);
			match &ins[k] {
				In::From(i, o) => {
					(self.ops[*i].key, o).hash(&mut h);
					uniform &= self.ops[*i].uniform;
					pictures |= self.ops[*i].pictures;
				}
				In::Value(v) => hash_of(v, &mut h),
				In::Nothing => uniform &= !socks.inputs.iter().any(|s| s.name == *k && s.implicit && s.kind == SocketKind::Vector),
			}
		}
		pictures |= kinds::is_work(&node.kind);
		if kinds::timed(&node.kind) {
			self.inp.frame.to_bits().hash(&mut h);
		}
		kinds::outside(&node, self.inp, &mut h);
		self.ops.push(Op { node, path, name, def, socks, ins, key: h.finish(), uniform, pictures });
		self.ops.len() - 1
	}
	/// A picture that was given from outside, by name.
	fn plate(&mut self, name: &str) -> Option<usize> {
		if let Some(i) = self.plates.get(name) {
			return Some(*i);
		}
		let p = self.inp.plates.get(name)?;
		let kind = p.kind();
		let mut node = Node { kind: kinds::PLATE.into(), name: name.into(), ..Default::default() };
		node.params.insert("name".into(), name.into());
		node.params.insert("key".into(), Value::Int(p.key as i64));
		let def = defs::def(DefKind::Node, kinds::PLATE)?;
		let socks = Sockets { inputs: Vec::new(), outputs: vec![defs::SocketDef::plain("Out", kind)] };
		let i = self.push(node, [].into(), name.into(), def, socks, FxHashMap::default());
		self.plates.insert(name.into(), i);
		Some(i)
	}
	fn input(&mut self, lv: &Rc<Level<'a>>, n: &'a Node, socket: &str) -> Result<In> {
		if let Some(l) = lv.tree.input_link(n.id, socket) {
			return self.from(lv, l.from, &l.from_socket);
		}
		let v = n.inputs.get(socket).cloned().filter(|v| *v != Value::None);
		let v = v.or_else(|| graph::sockets(self.inp.doc, lv.tree, n).inputs.iter().find(|s| s.name == socket).map(|s| s.default.clone())).unwrap_or_default();
		Ok(if v == Value::None { In::Nothing } else { In::Value(v) })
	}
	fn from(&mut self, lv: &Rc<Level<'a>>, id: u32, socket: &str) -> Result<In> {
		let n = lv.tree.node(id).ok_or_else(|| anyhow!("a link starts at a missing node"))?;
		if n.kind == "reroute" {
			// a ring of them would never end
			let mut at = n;
			for _ in 0..256 {
				let Some(l) = lv.tree.input_link(at.id, "Input") else { return Ok(In::Nothing) };
				at = lv.tree.node(l.from).ok_or_else(|| anyhow!("a link starts at a missing node"))?;
				if at.kind != "reroute" {
					return self.from(lv, l.from, &l.from_socket);
				}
			}
			bail!("reroutes run in a circle");
		}
		if n.mute {
			let s = graph::sockets(self.inp.doc, lv.tree, n);
			let want = s.outputs.iter().find(|o| o.name == socket).map(|o| o.kind).unwrap_or_default();
			let i = s.inputs.iter().find(|i| i.kind == want && lv.tree.input_link(n.id, &i.name).is_some()).or_else(|| s.inputs.iter().find(|i| i.kind == want));
			return match i {
				Some(i) => self.input(lv, n, &i.name),
				None => Ok(In::Nothing),
			};
		}
		let empty = |k: &str| graph::start_value(SocketKind::from_name(k).unwrap_or_default());
		match n.kind.as_str() {
			"group" => {
				let g = self.enter(lv, n).ok_or_else(|| anyhow!("'{}' calls no group, or groups are nested too deeply", n.name))?;
				let face = g.tree.interface.iter().find(|i| i.output && i.name == socket).ok_or_else(|| anyhow!("the group has no output '{socket}'"))?;
				Ok(match g.tree.by_kind("group_output") {
					Some(o) if g.tree.input_link(o.id, socket).is_some() => self.input(&g, o, socket)?,
					Some(o) => In::Value(o.inputs.get(socket).cloned().filter(|v| *v != Value::None).unwrap_or(face.default.clone())),
					None => In::Value(face.default.clone()),
				})
			}
			"group_input" => {
				let Some((out, call)) = &lv.call else {
					// a group looked at on its own: what its interface says
					let f = lv.tree.interface.iter().find(|i| !i.output && i.name == socket);
					return Ok(f.map_or(In::Nothing, |f| In::Value(if f.default == Value::None { empty(&f.kind) } else { f.default.clone() })));
				};
				if out.tree.input_link(call.id, socket).is_some() {
					return self.input(out, call, socket);
				}
				let v = call.inputs.get(socket).cloned().filter(|v| *v != Value::None).or_else(|| lv.tree.interface.iter().find(|i| !i.output && i.name == socket).map(|i| i.default.clone())).unwrap_or_default();
				Ok(if v == Value::None { In::Nothing } else { In::Value(v) })
			}
			"render_layers" => {
				if let Some(s) = n.params.get("scene").and_then(Value::as_ref)
					&& s.idx != self.inp.scene.idx
				{
					self.note(lv, n, "only the scene that is being rendered has pictures".into(), false);
				}
				Ok(match self.plate(socket) {
					Some(i) => In::From(i, "Out".into()),
					None => {
						self.note(lv, n, format!("there is no picture '{socket}' here"), false);
						In::Value(if socket == "Alpha" { Value::Float(1.0) } else { graph::start_value(graph::sockets(self.inp.doc, lv.tree, n).outputs.iter().find(|o| o.name == socket).map(|o| o.kind).unwrap_or_default()) })
					}
				})
			}
			"scene_time" => Ok(In::Value(Value::Float(if socket == "Frame" { self.inp.frame } else { self.inp.frame / self.inp.fps.max(1e-6) }))),
			"time_curve" => {
				let d = graph::def_of("time_curve")?;
				let (a, b) = (d.get(&n.params, "start").f32(), d.get(&n.params, "end").f32());
				let t = if a == b { (self.inp.frame as f32 >= b) as u32 as f32 } else { ((self.inp.frame as f32 - a) / (b - a)).clamp(0.0, 1.0) };
				Ok(In::Value(Value::Float(Curve::new(&d.get(&n.params, "curve"), 0.0, 1.0).at(t, false).clamp(0.0, 1.0) as f64)))
			}
			// what is not chosen is not worked out
			"switch" => match self.input(lv, n, "Switch")? {
				In::Value(v) => {
					let s = if v.as_bool().unwrap_or(v.f32() > 0.0) { "True" } else { "False" };
					self.input(lv, n, s)
				}
				_ => Ok(In::From(self.visit(lv, n)?, socket.into())),
			},
			_ => Ok(In::From(self.visit(lv, n)?, socket.into())),
		}
	}
}
