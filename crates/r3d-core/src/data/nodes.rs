//! Node graphs as plain data. What a node means is defined in r3d-nodes (and by whoever registers more).
use crate::{AnimData, Id, PropMap, Value, datablock};
use crate::reflect::{PropInfo, PropKind, Reflect};
use glam::Vec2;
use r3d_derive::{Reflect, ReflectEnum};
use serde::{Deserialize, Serialize};

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum TreeKind {
	#[default]
	Shader,
	Geometry,
	Compositor,
	Texture,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Node {
	#[prop(readonly)]
	pub id: u32,
	pub name: String,
	#[prop(readonly)]
	pub kind: String,
	pub label: String,
	pub location: Vec2,
	pub width: f32,
	pub collapsed: bool,
	pub mute: bool,
	pub selected: bool,
	/// id of the frame node this one sits in, 0 = none
	pub frame: u32,
	/// values of the sockets nothing is plugged into
	pub inputs: PropMap,
	pub params: PropMap,
	/// the group a `group` node calls
	pub group: Id<NodeGroup>,
	/// sockets left out on the canvas: inputs by name, outputs with `>` in front
	pub hidden: Vec<String>,
	/// settings that have a socket: something plugged in there decides instead of the value
	pub exposed: Vec<String>,
}
impl Default for Node {
	fn default() -> Self {
		Node {
			id: 0,
			name: "Node".into(),
			kind: String::new(),
			label: String::new(),
			location: Vec2::ZERO,
			width: 160.0,
			collapsed: false,
			mute: false,
			selected: false,
			frame: 0,
			inputs: PropMap::new(),
			params: PropMap::new(),
			group: Id::NONE,
			hidden: Vec::new(),
			exposed: Vec::new(),
		}
	}
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default, Serialize, Deserialize, Reflect)]
pub struct Link {
	pub from: u32,
	pub from_socket: String,
	pub to: u32,
	pub to_socket: String,
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct IfaceSocket {
	pub name: String,
	#[prop(desc = "float | int | bool | vector | color | shader | volume | geometry | string | menu | object | material | image | collection | rotation | matrix | font | sound | bundle | closure")]
	pub kind: String,
	pub default: Value,
	pub min: Option<f64>,
	pub max: Option<f64>,
	pub desc: String,
	pub output: bool,
	#[prop(desc = "What stands here when nothing is plugged in, instead of the value: index | id_or_index | position | normal | instance_transform | handle_left | handle_right")]
	pub implicit: String,
	#[prop(desc = "Heading this socket is listed under; `/` between nested ones")]
	pub panel: String,
	#[prop(desc = "Attribute a modifier reads or writes here unless it is told otherwise")]
	pub attribute: String,
	#[prop(desc = "Elements an output is written to: point | edge | face | corner | curve | instance")]
	pub domain: String,
	#[prop(desc = "angle | length | factor | time")]
	pub unit: String,
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NodeTree {
	pub kind: TreeKind,
	pub nodes: Vec<Node>,
	pub links: Vec<Link>,
	pub interface: Vec<IfaceSocket>,
	next: u32,
}

impl NodeTree {
	pub fn new(kind: TreeKind) -> Self {
		NodeTree { kind, ..Default::default() }
	}
	pub fn node(&self, id: u32) -> Option<&Node> {
		self.nodes.iter().find(|n| n.id == id)
	}
	pub fn node_mut(&mut self, id: u32) -> Option<&mut Node> {
		self.nodes.iter_mut().find(|n| n.id == id)
	}
	pub fn find(&self, name: &str) -> Option<&Node> {
		self.nodes.iter().find(|n| n.name == name)
	}
	/// By name, or else the only node of that kind: `Principled BSDF` finds the one principled surface whatever it is called.
	pub fn lookup(&self, name: &str) -> Option<&Node> {
		self.find(name).or_else(|| {
			let mut l = self.nodes.iter().filter(|n| n.kind == name || n.label == name || crate::defs::def(crate::DefKind::Node, &n.kind).is_some_and(|d| d.label == name));
			l.next().filter(|_| l.next().is_none())
		})
	}
	pub fn by_kind(&self, kind: &str) -> Option<&Node> {
		self.nodes.iter().find(|n| n.kind == kind)
	}
	pub fn unique_name(&self, want: &str) -> String {
		if self.find(want).is_none() {
			return want.into();
		}
		(1..).map(|i| format!("{want}.{i:03}")).find(|n| self.find(n).is_none()).unwrap()
	}
	/// Add a node with a fresh id and a unique name; returns the id.
	pub fn add(&mut self, mut n: Node) -> u32 {
		self.next = self.next.max(self.nodes.iter().map(|n| n.id).max().unwrap_or(0)) + 1;
		n.id = self.next;
		n.name = self.unique_name(if n.name.is_empty() || n.name == "Node" { &n.kind } else { &n.name });
		self.nodes.push(n);
		self.next
	}
	pub fn remove(&mut self, id: u32) {
		self.nodes.retain(|n| n.id != id);
		self.links.retain(|l| l.from != id && l.to != id);
		self.nodes.iter_mut().filter(|n| n.frame == id).for_each(|n| n.frame = 0);
	}
	/// An input takes one link; a new one replaces the old. `many` keeps the others (Join Geometry).
	pub fn link(&mut self, from: u32, from_socket: &str, to: u32, to_socket: &str, many: bool) {
		if !many {
			self.links.retain(|l| !(l.to == to && l.to_socket == to_socket));
		}
		let l = Link { from, from_socket: from_socket.into(), to, to_socket: to_socket.into() };
		if !self.links.contains(&l) {
			self.links.push(l);
		}
	}
	pub fn unlink(&mut self, to: u32, to_socket: &str) {
		self.links.retain(|l| !(l.to == to && l.to_socket == to_socket));
	}
	pub fn input_link(&self, to: u32, socket: &str) -> Option<&Link> {
		self.links.iter().find(|l| l.to == to && l.to_socket == socket)
	}
	/// Would this link close a loop?
	pub fn would_cycle(&self, from: u32, to: u32) -> bool {
		let (mut stack, mut seen) = (vec![from], rustc_hash::FxHashSet::default());
		while let Some(n) = stack.pop() {
			if n == to {
				return true;
			}
			if seen.insert(n) {
				stack.extend(self.links.iter().filter(|l| l.to == n).map(|l| l.from));
			}
		}
		false
	}
}

/// Children are the nodes themselves, by name: `materials/Steel/nodes/Metal/inputs/Roughness`.
impl Reflect for NodeTree {
	fn kind(&self) -> PropKind {
		PropKind::Struct
	}
	fn value(&self) -> Value {
		Value::Map([("nodes".to_string(), self.nodes.value()), ("links".to_string(), self.links.value())].into())
	}
	fn assign(&mut self, _: &Value) -> Result<(), crate::PropError> {
		Err(crate::PropError::ReadOnly("node tree (use the node.* commands)".into()))
	}
	fn child(&self, key: &str) -> Option<&dyn Reflect> {
		match key {
			"@interface" => Some(&self.interface),
			_ => self.nodes.child(key).or_else(|| self.lookup(key).map(|n| n as &dyn Reflect)),
		}
	}
	fn child_mut(&mut self, key: &str) -> Option<&mut dyn Reflect> {
		match key {
			"@interface" => Some(&mut self.interface),
			_ => {
				if self.find(key).is_none()
					&& let Some(id) = self.lookup(key).map(|n| n.id)
				{
					return self.node_mut(id).map(|n| n as &mut dyn Reflect);
				}
				self.nodes.child_mut(key)
			}
		}
	}
	fn fields(&self) -> Vec<PropInfo> {
		self.nodes.iter().map(|n| PropInfo::new(n.name.clone(), PropKind::Struct)).collect()
	}
}

/// A reusable graph: shader groups, geometry node setups, compositor effects.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct NodeGroup {
	pub name: String,
	pub description: String,
	pub nodes: NodeTree,
	#[prop(skip)]
	pub anim: AnimData,
	pub props: PropMap,
}
datablock!(NodeGroup, NodeGroup, node_groups);
