//! Graphs as structure: which sockets a node has, checked links and values, whole graphs from compact JSON, tidy layout.
use anyhow::{Context, Result, anyhow, bail};
use glam::{Vec2, Vec4};
use parking_lot::RwLock;
use r3d_core::defs::{self, Def, DefKind, PropDef, SocketDef, SocketKind};
use r3d_core::{DataKind, Document, Id, IfaceSocket, Node, NodeGroup, NodeTree, TreeKind, Value, reflect};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Map, Value as Json, json};
use std::sync::{Arc, LazyLock};

#[derive(Clone, Debug, Default)]
pub struct Sockets {
	pub inputs: Vec<SocketDef>,
	pub outputs: Vec<SocketDef>,
}
/// Sockets that depend on settings, on the group called or on the partner of a zone.
pub type Dynamic = fn(&Document, &NodeTree, &Node) -> Sockets;
/// The folder `//` stands for, as the last command or graph knew it: sockets that depend on files are asked for without a session.
pub static ROOT: RwLock<Option<std::path::PathBuf>> = RwLock::new(None);
static DYNAMIC: LazyLock<RwLock<FxHashMap<String, Dynamic>>> = LazyLock::new(Default::default);
pub fn register_dynamic(kind: &str, f: Dynamic) {
	DYNAMIC.write().insert(kind.into(), f);
}
pub fn is_dynamic(kind: &str) -> bool {
	DYNAMIC.read().contains_key(kind)
}

const ALL: &[TreeKind] = &[TreeKind::Shader, TreeKind::Geometry, TreeKind::Compositor, TreeKind::Texture];
pub fn iface_socket(i: &IfaceSocket) -> SocketDef {
	let kind = SocketKind::from_name(&i.kind).unwrap_or_default();
	SocketDef { name: i.name.clone(), label: i.name.clone(), kind, default: if i.implicit.is_empty() { i.default.clone() } else { Value::None }, min: i.min, max: i.max, desc: i.desc.clone(), implicit: i.default == Value::None || !i.implicit.is_empty(), unit: i.unit.clone(), ..Default::default() }
}
/// One side of a group's interface.
fn face(t: &NodeTree, out: bool) -> Vec<SocketDef> {
	t.interface.iter().filter(|i| i.output == out).map(iface_socket).collect()
}
pub(crate) fn init() {
	let reg = |d: Def| defs::register(DefKind::Node, d.trees(ALL));
	reg(Def::new("group", "Group", "group").desc("Calls a node group"));
	reg(Def::new("group_input", "Group Input", "group").desc("What the group is given"));
	reg(Def::new("group_output", "Group Output", "group").desc("What the group gives back"));
	reg(Def::new("reroute", "Reroute", "layout").desc("A bend in a link").inputs([SocketDef::plain("Input", SocketKind::Any)]).outputs([SocketDef::plain("Output", SocketKind::Any)]));
	reg(Def::new("frame", "Frame", "layout").desc("A box round nodes that belong together"));
	let list = |d: &str| PropDef::new(d, Value::List(Vec::new())).desc("Sockets: [[name, kind], ...]");
	reg(Def::new("missing", "Missing Node", "layout").desc("Holds the place of a node this program does not have, with its sockets and links. It hands on what comes in").props([PropDef::new("label", "").desc("What it was"), list("inputs"), list("outputs")]));
	register_dynamic("missing", |_, _, n| {
		let l = |p: &str| n.params.get(p).map(crate::field::items).unwrap_or_default().into_iter().map(|(s, k)| SocketDef::new(&s, k, start_value(k))).collect();
		Sockets { inputs: l("inputs"), outputs: l("outputs") }
	});
	register_dynamic("group", |d, _, n| d.node_groups.get(n.group).map(|g| Sockets { inputs: face(&g.nodes, false), outputs: face(&g.nodes, true) }).unwrap_or_default());
	register_dynamic("group_input", |_, t, _| Sockets { outputs: face(t, false), ..Default::default() });
	register_dynamic("group_output", |_, t, _| Sockets { inputs: face(t, true), ..Default::default() });
	register_dynamic("reroute", |d, t, n| {
		// takes the kind of what arrives
		let (mut id, mut kind) = (n.id, SocketKind::Any);
		for _ in 0..64 {
			let Some(l) = t.input_link(id, "Input") else { break };
			let Some(m) = t.node(l.from) else { break };
			if m.kind == "reroute" {
				id = m.id;
				continue;
			}
			kind = sockets(d, t, m).outputs.iter().find(|o| o.name == l.from_socket).map(|o| o.kind).unwrap_or_default();
			break;
		}
		Sockets { inputs: vec![SocketDef::plain("Input", kind)], outputs: vec![SocketDef::plain("Output", kind)] }
	});
}

/// All sockets a node has at present.
pub fn sockets(doc: &Document, tree: &NodeTree, n: &Node) -> Sockets {
	crate::init();
	let f = DYNAMIC.read().get(&n.kind).copied();
	let mut s = match f {
		Some(f) => f(doc, tree, n),
		None => defs::def(DefKind::Node, &n.kind).map(|d| Sockets { inputs: d.inputs.clone(), outputs: d.outputs.clone() }).unwrap_or_default(),
	};
	if !n.exposed.is_empty()
		&& let Some(d) = defs::def(DefKind::Node, &n.kind)
	{
		s.inputs.extend(n.exposed.iter().filter_map(|e| d.prop(e)).map(|p| {
			let v = n.params.get(&p.name).unwrap_or(&p.default).clone();
			let kind = match &p.default {
				_ if !p.options.is_empty() => SocketKind::Menu,
				Value::Bool(_) => SocketKind::Bool,
				Value::Int(_) => SocketKind::Int,
				Value::Str(_) => SocketKind::String,
				Value::Vec4(_) => SocketKind::Color,
				Value::Vec2(_) | Value::Vec3(_) => SocketKind::Vector,
				_ => SocketKind::Float,
			};
			SocketDef { label: p.label.clone(), min: p.min, max: p.max, desc: p.desc.clone(), show_if: p.show_if.clone(), unit: p.unit.clone(), ..SocketDef::new(&p.name, kind, v) }
		}));
	}
	s
}
/// Words a menu socket offers. The menu of a group is that of the node inside it is plugged into.
pub fn menu(doc: &Document, tree: &NodeTree, n: &Node, socket: &str) -> Vec<String> {
	menu_in(doc, tree, n, socket, 0)
}
fn menu_in(doc: &Document, tree: &NodeTree, n: &Node, socket: &str, deep: usize) -> Vec<String> {
	if deep > 32 {
		return Vec::new();
	}
	let d = defs::def(DefKind::Node, &n.kind);
	if let Some(p) = d.as_ref().and_then(|d| d.prop(socket)).filter(|p| !p.options.is_empty()) {
		return p.options.iter().map(|o| o.0.clone()).collect();
	}
	match n.kind.as_str() {
		"menu_switch" => crate::field::items(&d.unwrap().get(&n.params, "items")).into_iter().map(|i| i.0).collect(),
		"group" => doc.node_groups.get(n.group).map(|g| menu_of(doc, &g.nodes, socket, deep + 1)).unwrap_or_default(),
		// one that only hands on: ask who gets it
		_ => {
			let s = sockets(doc, tree, n);
			let Some(o) = s.outputs.iter().find(|o| o.name == socket || n.kind == "reroute" || o.kind == SocketKind::Menu) else { return Vec::new() };
			taken(doc, tree, n.id, &o.name, deep + 1)
		}
	}
}
fn taken(doc: &Document, tree: &NodeTree, id: u32, output: &str, deep: usize) -> Vec<String> {
	tree.links.iter().filter(|l| l.from == id && l.from_socket == output).filter_map(|l| Some(menu_in(doc, tree, tree.node(l.to)?, &l.to_socket, deep + 1))).find(|l| !l.is_empty()).unwrap_or_default()
}
/// Words for a menu among the inputs of a group.
pub fn menu_of(doc: &Document, tree: &NodeTree, input: &str, deep: usize) -> Vec<String> {
	tree.nodes.iter().filter(|n| n.kind == "group_input").map(|n| taken(doc, tree, n.id, input, deep)).find(|l| !l.is_empty()).unwrap_or_default()
}
pub fn def_of(kind: &str) -> Result<Arc<Def>> {
	crate::init();
	defs::def(DefKind::Node, kind).ok_or_else(|| {
		let words: Vec<&str> = kind.split(['_', ' ']).filter(|w| w.len() > 2).collect();
		let near: Vec<String> = defs::list(DefKind::Node).iter().filter(|d| words.iter().any(|w| d.id.contains(w))).map(|d| d.id.clone()).take(12).collect();
		anyhow!("no node kind '{kind}'{}", if near.is_empty() { "; node.catalog lists them".into() } else { format!("; did you mean {}?", near.join(", ")) })
	})
}
pub fn norm(s: &str) -> String {
	s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}
/// A socket by name; case, spaces and underscores do not matter.
pub fn find_socket<'a>(list: &'a [SocketDef], name: &str) -> Option<&'a SocketDef> {
	list.iter().find(|s| s.name == name).or_else(|| {
		let k = norm(name);
		list.iter().find(|s| norm(&s.name) == k)
	})
}
fn names(list: &[SocketDef]) -> String {
	if list.is_empty() { "none".into() } else { list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ") }
}
pub fn input_of(doc: &Document, tree: &NodeTree, n: &Node, name: &str) -> Result<SocketDef> {
	let s = sockets(doc, tree, n);
	find_socket(&s.inputs, name).cloned().ok_or_else(|| anyhow!("'{}' ({}) has no input '{name}'; it has {}", n.name, n.kind, names(&s.inputs)))
}
pub fn output_of(doc: &Document, tree: &NodeTree, n: &Node, name: &str) -> Result<SocketDef> {
	let s = sockets(doc, tree, n);
	find_socket(&s.outputs, name).cloned().ok_or_else(|| anyhow!("'{}' ({}) has no output '{name}'; it has {}", n.name, n.kind, names(&s.outputs)))
}
fn node(tree: &NodeTree, id: u32) -> Result<&Node> {
	tree.node(id).with_context(|| format!("no node with id {id}"))
}
/// Node by name.
pub fn named(tree: &NodeTree, name: &str) -> Result<u32> {
	tree.lookup(name).map(|n| n.id).ok_or_else(|| {
		let l: Vec<&str> = tree.nodes.iter().map(|n| n.name.as_str()).take(40).collect();
		anyhow!("no node '{name}'; there are {}", if l.is_empty() { "none".into() } else { l.join(", ") })
	})
}

/// Does group `g` call `inner`, directly or further down?
pub fn calls(doc: &Document, g: Id<NodeGroup>, inner: Id<NodeGroup>) -> bool {
	let (mut stack, mut seen) = (vec![g], FxHashSet::default());
	while let Some(x) = stack.pop() {
		if x == inner {
			return true;
		}
		if seen.insert(x)
			&& let Some(t) = doc.node_groups.get(x)
		{
			stack.extend(t.nodes.nodes.iter().filter(|n| n.kind == "group").map(|n| n.group));
		}
	}
	false
}

/// Connect two sockets after checking that they exist, fit together and close no loop. Returns the real socket names.
pub fn connect(doc: &Document, tree: &mut NodeTree, from: u32, from_socket: &str, to: u32, to_socket: &str) -> Result<(String, String)> {
	let (a, b) = (node(tree, from)?, node(tree, to)?);
	let i = input_of(doc, tree, b, to_socket)?;
	let o = if from_socket.is_empty() { best_output(doc, tree, a, i.kind)? } else { output_of(doc, tree, a, from_socket)? };
	if !o.kind.converts(i.kind) && !(o.kind == SocketKind::Shader && i.kind == SocketKind::Volume) && !(o.kind == SocketKind::Volume && i.kind == SocketKind::Shader) && !matrix_fits(o.kind, i.kind) {
		bail!("{}.{} is a {}, which {}.{} ({}) cannot take", a.name, o.name, o.kind.name(), b.name, i.name, i.kind.name());
	}
	if from == to || tree.would_cycle(from, to) {
		bail!("linking {} to {} would make the graph run in a circle", a.name, b.name);
	}
	tree.link(from, &o.name, to, &i.name, i.many);
	Ok((o.name, i.name))
}
fn matrix_fits(a: SocketKind, b: SocketKind) -> bool {
	use SocketKind::{Matrix, Rotation};
	matches!((a, b), (Matrix, Rotation) | (Rotation, Matrix))
}
/// First output of the wanted kind, else the first one that converts.
pub fn best_output(doc: &Document, tree: &NodeTree, n: &Node, want: SocketKind) -> Result<SocketDef> {
	let s = sockets(doc, tree, n).outputs;
	let rank = |k: SocketKind| if k == want { 0 } else if want == SocketKind::Color && k == SocketKind::Vector || want == SocketKind::Vector && k == SocketKind::Color { 2 } else if k.converts(want) { 1 } else { 9 };
	s.iter().min_by_key(|o| rank(o.kind)).filter(|o| rank(o.kind) < 9 || s.len() == 1).cloned().ok_or_else(|| anyhow!("'{}' has no output for a {}; it has {}", n.name, want.name(), names(&s)))
}
/// First input that fits what comes, preferring free ones of the same kind.
pub fn best_input(doc: &Document, tree: &NodeTree, n: &Node, from: SocketKind) -> Option<SocketDef> {
	let s = sockets(doc, tree, n).inputs;
	let free = |i: &SocketDef| i.many || tree.input_link(n.id, &i.name).is_none();
	let vectorish = |k: SocketKind| matches!(k, SocketKind::Vector | SocketKind::Color);
	s.iter()
		.filter(|i| from.converts(i.kind))
		.min_by_key(|i| (i.kind != from) as u8 * 4 + (!(vectorish(i.kind) && vectorish(from))) as u8 * (i.kind != from) as u8 + !free(i) as u8 * 2)
		.cloned()
}

/// What an unlinked vector socket of a shader can follow, besides a fixed value and its own habit.
pub const PLACES: &[&str] = &["generated", "uv", "object", "position", "normal", "radial"];
/// JSON to the value of a socket kind: names become references, `#ff8800` a colour, one number a whole vector.
pub fn cast(doc: &Document, kind: SocketKind, j: &Json) -> Result<Value> {
	if j.is_null() {
		return Ok(Value::None);
	}
	let v = Value::from_json(j);
	let refer = |k: DataKind| -> Result<Value> {
		match j {
			Json::String(s) if s.is_empty() => Ok(Value::None),
			Json::String(s) => {
				let n = s.strip_prefix(&format!("{}/", k.root())).map(reflect::unseg).unwrap_or(s.clone());
				doc.lookup(k, &n).map(Value::Ref).ok_or_else(|| doc.missing(k, &n))
			}
			_ if matches!(v, Value::Ref(r) if r.kind == k) => Ok(v.clone()),
			_ => Err(anyhow!("give the name of one of the {}", k.root())),
		}
	};
	let bad = |what: &str| anyhow!("{j} is not {what}");
	Ok(match kind {
		SocketKind::Float => Value::Float(v.as_f64().ok_or_else(|| bad("a number"))?),
		SocketKind::Int => Value::Int(v.as_i64().ok_or_else(|| bad("a whole number"))?),
		SocketKind::Bool => Value::Bool(v.as_bool().ok_or_else(|| bad("true or false"))?),
		SocketKind::Vector | SocketKind::Rotation if v.numeric() => Value::Vec3(v.vec3()),
		SocketKind::Vector if v.as_str().is_some_and(|s| PLACES.contains(&s)) => v,
		SocketKind::Color => Value::Vec4(match j {
			Json::String(s) => hex(s).ok_or_else(|| bad("a colour like #ff8800 or [1, 0.5, 0]"))?,
			_ if v.numeric() => v.vec4(),
			_ => return Err(bad("a colour like #ff8800 or [1, 0.5, 0]")),
		}),
		SocketKind::Matrix if matches!(&v, Value::List(l) if l.len() == 16) => v,
		SocketKind::String | SocketKind::Menu => Value::Str(match j {
			Json::String(s) => s.clone(),
			j => j.to_string(),
		}),
		SocketKind::Object => refer(DataKind::Object)?,
		SocketKind::Collection => refer(DataKind::Collection)?,
		SocketKind::Material => refer(DataKind::Material)?,
		SocketKind::Image => refer(DataKind::Image)?,
		SocketKind::Font => refer(DataKind::Font)?,
		SocketKind::Sound => refer(DataKind::Sound)?,
		SocketKind::Any => v,
		k => return Err(bad(&format!("a {}", k.name()))),
	})
}
/// `#rgb`, `#rrggbb`, `#rrggbbaa` in sRGB to linear light.
pub fn hex(s: &str) -> Option<Vec4> {
	let h = s.strip_prefix('#')?;
	let h: String = if h.len() == 3 { h.chars().flat_map(|c| [c, c]).collect() } else { h.into() };
	if !h.is_ascii() || (h.len() != 6 && h.len() != 8) {
		return None;
	}
	let p = |i: usize| u8::from_str_radix(h.get(i * 2..i * 2 + 2)?, 16).ok().map(|v| v as f32 / 255.0);
	let c = crate::tex::srgb_to_linear(glam::Vec3::new(p(0)?, p(1)?, p(2)?));
	Some(c.extend(if h.len() == 8 { p(3)? } else { 1.0 }))
}

/// A fresh node with every setting at its default.
pub fn new_node(kind: &str) -> Result<Node> {
	let d = def_of(kind)?;
	Ok(Node { kind: d.id.clone(), name: d.label.clone(), params: d.defaults(), inputs: d.default_inputs(), width: if kind == "reroute" { 16.0 } else { 160.0 }, ..Default::default() })
}
/// May this kind stand in this tree?
pub fn fits(d: &Def, k: TreeKind) -> Result<()> {
	if d.trees.is_empty() || d.trees.contains(&k) {
		return Ok(());
	}
	bail!("{} is a node for {} graphs, this is a {} graph", d.id, d.trees.iter().map(|t| format!("{t:?}").to_lowercase()).collect::<Vec<_>>().join(", "), format!("{k:?}").to_lowercase())
}
pub fn add(doc: &Document, tree: &mut NodeTree, kind: &str, name: &str, at: Vec2) -> Result<u32> {
	let d = def_of(kind)?;
	fits(&d, tree.kind)?;
	let mut n = new_node(kind)?;
	if !name.is_empty() {
		n.name = name.into();
	}
	n.location = at;
	let id = tree.add(n);
	fill_group(doc, tree, id);
	Ok(id)
}
/// Give a group node the defaults of the group's interface where it has no values yet.
pub fn fill_group(doc: &Document, tree: &mut NodeTree, id: u32) {
	let Some(n) = tree.node(id) else { return };
	let s = sockets(doc, tree, n);
	let n = tree.node_mut(id).unwrap();
	if n.kind == "group" {
		n.inputs.retain(|k, _| s.inputs.iter().any(|i| i.name == *k));
	}
	for i in s.inputs {
		if i.default != Value::None && !n.inputs.contains_key(&i.name) {
			n.inputs.insert(i.name, i.default);
		}
	}
}

/// A link into a setting that has a socket.
fn to_exposed(n: &Node, k: &str, j: &Json) -> bool {
	j.as_str().is_some_and(is_link) && n.exposed.iter().any(|e| e == k)
}
/// Set settings and unplugged inputs by name. `@node.Socket` makes a link, `$Name` takes a socket of the group input.
pub fn assign(doc: &Document, tree: &mut NodeTree, id: u32, values: &Map<String, Json>, look: &FxHashMap<String, u32>) -> Result<()> {
	let n = node(tree, id)?;
	let d = def_of(&n.kind)?;
	let (title, group) = (format!("{} ({})", n.name, n.kind), n.kind == "group");
	let (mut later, mut params) = (Vec::new(), Map::new());
	for (k, j) in values {
		if group && k == "group" {
			let v = cast_group(doc, j)?;
			tree.node_mut(id).unwrap().group = v;
			fill_group(doc, tree, id);
			continue;
		}
		if d.prop(k).is_some() && !to_exposed(node(tree, id)?, k, j) {
			params.insert(k.clone(), if k == "stops" { stops(j)? } else { j.clone() });
		} else {
			later.push((k, j));
		}
	}
	if !params.is_empty() {
		let given: std::collections::BTreeMap<String, Json> = params.into_iter().collect();
		let all = r3d_core::commands::fill_params(doc, &d, &given).with_context(|| title.clone())?;
		let n = tree.node_mut(id).unwrap();
		for (k, v) in all {
			if given.contains_key(&k) {
				n.params.insert(k, v);
			}
		}
		fill_group(doc, tree, id);
	}
	for (k, j) in later {
		let n = node(tree, id)?;
		let s = input_of(doc, tree, n, k).map_err(|e| {
			let p: Vec<&str> = d.props.iter().map(|p| p.name.as_str()).collect();
			if p.is_empty() { e } else { anyhow!("{e}; settings: {}", p.join(", ")) }
		})?;
		let links: Option<Vec<&str>> = match j {
			Json::String(t) if is_link(t) => Some(vec![t]),
			Json::Array(l) if !l.is_empty() && l.iter().all(|x| x.as_str().is_some_and(is_link)) => Some(l.iter().filter_map(Json::as_str).collect()),
			_ => None,
		};
		match links {
			Some(l) => {
				tree.unlink(id, &s.name);
				for t in l {
					let (from, socket) = source(doc, tree, t, look)?;
					connect(doc, tree, from, &socket, id, &s.name)?;
				}
			}
			None => {
				let v = cast(doc, s.kind, j).with_context(|| format!("{title}: {}", s.name))?;
				let n = tree.node_mut(id).unwrap();
				if v == Value::None && s.implicit { n.inputs.remove(&s.name) } else { n.inputs.insert(s.name, v) };
			}
		}
	}
	Ok(())
}
/// Stops of a colour ramp: `[at, r, g, b, a]`, `[at, [r, g, b]]` or `[at, "#ff8800"]`.
fn stops(j: &Json) -> Result<Json> {
	let Json::Array(l) = j else { return Ok(j.clone()) };
	let one = |s: &Json| -> Result<Json> {
		let Some([at, c]) = s.as_array().map(Vec::as_slice) else { return Ok(s.clone()) };
		let c = match c {
			Json::String(h) => hex(h).with_context(|| format!("{h} is no colour like #ff8800"))?.to_array().map(|v| json!(v)).to_vec(),
			Json::Array(c) => c.clone(),
			v => vec![v.clone(); 3],
		};
		Ok(Json::Array([at.clone()].into_iter().chain(c).collect()))
	};
	Ok(Json::Array(l.iter().map(one).collect::<Result<_>>()?))
}
fn is_link(s: &str) -> bool {
	(s.starts_with('@') || s.starts_with('$')) && s.len() > 1
}
fn cast_group(doc: &Document, j: &Json) -> Result<Id<NodeGroup>> {
	let v = Value::from_json(j);
	if let Value::Ref(r) = v {
		return r.id().context("this is no node group");
	}
	let s = j.as_str().context("give the name of a node group")?;
	let n = s.strip_prefix("node_groups/").map(reflect::unseg).unwrap_or(s.into());
	doc.find(&n).with_context(|| format!("no node group '{n}'; there are {}", doc.names(DataKind::NodeGroup).join(", ")))
}
/// `@node`, `@node.Socket` or `$Input` to a node and an output (empty = the best one).
fn source(doc: &Document, tree: &mut NodeTree, t: &str, look: &FxHashMap<String, u32>) -> Result<(u32, String)> {
	if let Some(name) = t.strip_prefix('$') {
		let id = match tree.by_kind("group_input") {
			Some(n) => n.id,
			None => add(doc, tree, "group_input", "", Vec2::ZERO)?,
		};
		return Ok((id, name.into()));
	}
	let t = &t[1..];
	let get = |k: &str| look.get(k).copied().or_else(|| tree.find(k).map(|n| n.id));
	if let Some(id) = get(t) {
		return Ok((id, String::new()));
	}
	if let Some((a, b)) = t.rsplit_once('.')
		&& let Some(id) = get(a)
	{
		return Ok((id, b.into()));
	}
	Err(named(tree, t.split('.').next().unwrap_or(t)).err().unwrap_or_else(|| anyhow!("no node '{t}'")))
}

/// Settings of `build` beyond the nodes.
#[derive(Clone, Copy, Debug, Default)]
pub struct BuildOptions {
	/// throw away what is there first
	pub clear: bool,
	/// move the new nodes into a tidy arrangement
	pub layout: bool,
}
/// A graph from compact JSON:
/// `{"nodes": {"b": ["bsdf_principled", {"Roughness": "@n.Fac"}], "n": "tex_noise"}, "links": ["b -> out.Surface"], "interface": [...]}`.
/// A node is its kind, `[kind, {settings and inputs}]` or `{"kind", "set", "label", "at", "group", "frame", "mute", "expose"}`; a key that
/// names a node already there (and no kind) changes that one. Returns the ids by key.
pub fn build(doc: &Document, tree: &mut NodeTree, spec: &Json, opt: BuildOptions) -> Result<FxHashMap<String, u32>> {
	let mut t = tree.clone();
	if opt.clear {
		t.nodes.clear();
		t.links.clear();
		if !spec["interface"].is_null() {
			t.interface.clear();
		}
	}
	if let Json::Array(l) = &spec["interface"] {
		for i in l {
			let s = iface_from(doc, i)?;
			match t.interface.iter_mut().find(|x| x.name == s.name && x.output == s.output) {
				Some(x) => *x = s,
				None => t.interface.push(s),
			}
		}
	}
	let mut list: Vec<(String, Json)> = Vec::new();
	match &spec["nodes"] {
		Json::Object(m) => list.extend(m.iter().map(|(k, v)| (k.clone(), v.clone()))),
		Json::Array(l) => {
			for (i, v) in l.iter().enumerate() {
				list.push((v["name"].as_str().map(String::from).unwrap_or_else(|| format!("{}{i}", v["kind"].as_str().or(v.as_str()).unwrap_or("node"))), v.clone()));
			}
		}
		Json::Null => {}
		_ => bail!("nodes must be an object {{name: node}} or a list"),
	}
	let mut look: FxHashMap<String, u32> = FxHashMap::default();
	let mut sets = Vec::new();
	let mut made = Vec::new();
	for (key, v) in &list {
		let (kind, set) = match v {
			Json::String(k) => (k.as_str(), Map::new()),
			Json::Array(a) => (a.first().and_then(Json::as_str).with_context(|| format!("{key}: a node list starts with its kind"))?, a[1..].iter().filter_map(Json::as_object).flat_map(|m| m.clone()).collect()),
			Json::Object(o) => {
				let mut m = Map::new();
				for f in ["set", "params", "inputs"] {
					if let Some(x) = o.get(f).and_then(Json::as_object) {
						m.extend(x.clone());
					}
				}
				if let Some(g) = o.get("group") {
					m.insert("group".into(), g.clone());
				}
				(o.get("kind").and_then(Json::as_str).unwrap_or(""), m)
			}
			_ => bail!("{key}: a node is a kind, [kind, {{...}}] or {{kind, ...}}"),
		};
		let id = if kind.is_empty() {
			named(&t, key).context("a node without a kind must be there already")?
		} else {
			let id = add(doc, &mut t, kind, key, Vec2::ZERO).with_context(|| key.clone())?;
			made.push(id);
			id
		};
		look.insert(key.clone(), id);
		if let Some(l) = v["expose"].as_array() {
			let d = def_of(&t.node(id).unwrap().kind)?;
			t.node_mut(id).unwrap().exposed = l.iter().filter_map(Json::as_str).filter(|k| d.prop(k).is_some()).map(String::from).collect();
		}
		// the group first: it decides which sockets there are
		if let Some(g) = set.get("group").filter(|_| t.node(id).unwrap().kind == "group") {
			assign(doc, &mut t, id, &Map::from_iter([("group".to_string(), g.clone())]), &look)?;
		}
		sets.push((id, key.clone(), set, v.clone()));
	}
	// settings before links: they decide which sockets there are
	for pass in 0..2 {
		for (id, key, set, _) in &sets {
			let n = t.node(*id).unwrap();
			let d = def_of(&n.kind)?;
			let part: Map<String, Json> = set.iter().filter(|(k, v)| (d.prop(k).is_some() && !to_exposed(n, k, v) || (*k == "group" && d.id == "group")) == (pass == 0)).map(|(k, v)| (k.clone(), v.clone())).collect();
			assign(doc, &mut t, *id, &part, &look).with_context(|| format!("node '{key}'"))?;
		}
	}
	for (id, _, _, v) in &sets {
		let Some(o) = v.as_object() else { continue };
		let frame = o.get("frame").and_then(Json::as_str).map(|f| look.get(f).copied().map(Ok).unwrap_or_else(|| named(&t, f))).transpose()?;
		let n = t.node_mut(*id).unwrap();
		if let Some(s) = o.get("label").and_then(Json::as_str) {
			n.label = s.into();
		}
		if let Some(b) = o.get("mute").and_then(Json::as_bool) {
			n.mute = b;
		}
		if let Some(p) = o.get("at") {
			n.location = Value::from_json(p).vec2();
			made.retain(|m| m != id);
		}
		if let Some(f) = frame {
			n.frame = f;
		}
	}
	if let Json::Array(l) = &spec["links"] {
		for x in l {
			let (a, b) = match x {
				Json::String(s) => s.split_once("->").map(|(a, b)| (a.trim().to_string(), b.trim().to_string())).with_context(|| format!("'{s}': a link is 'node.Socket -> node.Socket'"))?,
				Json::Array(p) if p.len() == 2 => (p[0].as_str().unwrap_or_default().into(), p[1].as_str().unwrap_or_default().into()),
				Json::Array(p) if p.len() == 4 => (format!("{}.{}", p[0].as_str().unwrap_or_default(), p[1].as_str().unwrap_or_default()), format!("{}.{}", p[2].as_str().unwrap_or_default(), p[3].as_str().unwrap_or_default())),
				_ => bail!("{x}: a link is 'node.Socket -> node.Socket' or [from node, socket, to node, socket]"),
			};
			let (from, fs) = source(doc, &mut t, &if a.starts_with(['@', '$']) { a } else { format!("@{a}") }, &look)?;
			let (to, ts) = source(doc, &mut t, &format!("@{}", b.trim_start_matches('@')), &look)?;
			let ts = if ts.is_empty() {
				let k = output_of(doc, &t, node(&t, from)?, &fs).map(|s| s.kind).unwrap_or(SocketKind::Any);
				best_input(doc, &t, node(&t, to)?, k).with_context(|| format!("nothing of '{b}' fits"))?.name
			} else {
				ts
			};
			connect(doc, &mut t, from, &fs, to, &ts)?;
		}
	}
	if opt.layout {
		made.extend(t.nodes.iter().filter(|n| n.kind == "group_input" && n.location == Vec2::ZERO).map(|n| n.id));
		layout(doc, &mut t, &made);
	}
	*tree = t;
	Ok(look)
}
/// A socket of a group from `{"name", "kind", "default", "min", "max", "desc", "output"}`.
pub fn iface_from(doc: &Document, j: &Json) -> Result<IfaceSocket> {
	let s = |k: &str| j[k].as_str().unwrap_or_default().to_string();
	let name = s("name");
	if name.is_empty() {
		bail!("a socket needs a name");
	}
	let kind = if s("kind").is_empty() { "float".into() } else { s("kind") };
	let k = SocketKind::from_name(&kind).with_context(|| format!("no socket kind '{kind}'; there are {}", SocketKind::NAMES.iter().map(|x| x.1).collect::<Vec<_>>().join(", ")))?;
	let default = if j["default"].is_null() { start_value(k) } else { cast(doc, k, &j["default"])? };
	Ok(IfaceSocket { name, kind, default, min: j["min"].as_f64(), max: j["max"].as_f64(), desc: s("desc"), output: j["output"].as_bool().unwrap_or(false), implicit: s("implicit"), panel: s("panel"), attribute: s("attribute"), domain: s("domain"), unit: s("unit") })
}
pub fn start_value(k: SocketKind) -> Value {
	match k {
		SocketKind::Float => Value::Float(0.0),
		SocketKind::Int => Value::Int(0),
		SocketKind::Bool => Value::Bool(false),
		SocketKind::Vector | SocketKind::Rotation => [0.0f32; 3].into(),
		SocketKind::Color => [0.8f32, 0.8, 0.8, 1.0].into(),
		SocketKind::String | SocketKind::Menu => "".into(),
		_ => Value::None,
	}
}

/// Sizes on the canvas at 100 %.
pub const HEADER: f32 = 22.0;
pub const ROW: f32 = 21.0;
/// Distance of sockets on a node that is folded up.
pub const TIGHT: f32 = 11.0;

/// One line of a node on the canvas. Numbers count the sockets of `Sockets` and the settings of the definition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
	Output(usize),
	/// the group a group node calls
	Group,
	Setting(usize),
	/// all curves of a node, drawn into one box
	Curves,
	Ramp(usize),
	/// a list of names (and kinds) that become sockets
	Items(usize),
	Picture(usize),
	Input(usize),
	/// an empty socket at the end: what is plugged in here becomes a new input or output
	MoreInput,
	MoreOutput,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
	pub what: What,
	/// from the top of the node
	pub y: f32,
	pub h: f32,
}
/// Settings that hold points of curves.
pub fn curves(d: &Def) -> Vec<usize> {
	let pair = |v: &Value| matches!(v, Value::List(p) if p.len() == 2 && p.iter().all(|x| matches!(x, Value::Float(_))));
	d.props.iter().enumerate().filter(|(_, p)| matches!(&p.default, Value::List(l) if !l.is_empty() && l.iter().all(pair))).map(|(i, _)| i).collect()
}
/// The list a node's empty socket adds to, and the node that keeps it: zones keep theirs at the end.
pub fn growing<'a>(tree: &'a NodeTree, n: &'a Node) -> Option<(&'a Node, &'static str)> {
	let end = |kind: &str| crate::field::partner(tree, n, kind);
	match n.kind.as_str() {
		"capture_attribute" => Some((n, "items")),
		"menu_switch" | "format_string" => Some((n, "items")),
		"index_switch" => Some((n, "count")),
		"repeat_input" => end("repeat_output").map(|e| (e, "items")),
		"simulation_input" => end("simulation_output").map(|e| (e, "items")),
		"repeat_output" | "simulation_output" => Some((n, "items")),
		"for_each_input" => end("for_each_output").map(|e| (e, "inputs")),
		"for_each_output" => Some((n, "generated")),
		_ => None,
	}
}
/// Does a socket belong on the canvas? One with a link always does.
pub fn shown(n: &Node, s: &SocketDef, output: bool, linked: bool) -> bool {
	linked || (visible(n, &s.show_if) && !n.hidden.iter().any(|h| if output { h.strip_prefix('>') == Some(&s.name) } else { *h == s.name }))
}
/// The lines of a node from top to bottom, and its height. `linked(output, socket)` tells what is plugged in.
pub fn rows(doc: &Document, tree: &NodeTree, n: &Node, s: &Sockets, linked: &dyn Fn(bool, &str) -> bool) -> (Vec<Row>, f32) {
	if n.kind == "reroute" {
		return (Vec::new(), 16.0);
	}
	let outs = (0..s.outputs.len()).filter(|i| shown(n, &s.outputs[*i], true, linked(true, &s.outputs[*i].name)));
	let ins = (0..s.inputs.len()).filter(|i| shown(n, &s.inputs[*i], false, linked(false, &s.inputs[*i].name)));
	let (outs, ins): (Vec<usize>, Vec<usize>) = (outs.collect(), ins.collect());
	let mut out = Vec::with_capacity(outs.len() + ins.len() + 4);
	if n.collapsed {
		let h = (outs.len().max(ins.len()) as f32 * TIGHT + 4.0).max(HEADER);
		for (l, output) in [(&outs, true), (&ins, false)] {
			let top = (h - l.len() as f32 * TIGHT) * 0.5;
			out.extend(l.iter().enumerate().map(|(k, i)| Row { what: if output { What::Output(*i) } else { What::Input(*i) }, y: top + k as f32 * TIGHT, h: TIGHT }));
		}
		return (out, h);
	}
	let mut y = HEADER + 3.0;
	let mut put = |what: What, h: f32| {
		out.push(Row { what, y, h });
		y += h;
	};
	outs.iter().for_each(|i| put(What::Output(*i), ROW));
	if n.kind == "group_input" {
		put(What::MoreOutput, ROW);
	}
	if n.kind == "group" {
		put(What::Group, ROW);
	}
	if let Some(d) = defs::def(DefKind::Node, &n.kind) {
		let c = curves(&d);
		if !c.is_empty() {
			put(What::Curves, 128.0 + if c.len() > 1 { ROW } else { 0.0 });
		}
		for (i, p) in d.props.iter().enumerate().filter(|(i, p)| !c.contains(i) && p.name != "zone" && (!p.detail || n.params.get(&p.name).is_some_and(|v| *v != p.default)) && !n.exposed.contains(&p.name) && visible(n, &p.show_if)) {
			let v = n.params.get(&p.name).unwrap_or(&p.default);
			match (&p.default, p.reference) {
				(Value::List(_), _) if p.name == "stops" => put(What::Ramp(i), ROW * 3.0),
				(Value::List(_), _) => {
					let l = crate::field::items(v).len();
					if l > 0 {
						put(What::Items(i), ROW * l as f32);
					}
				}
				(_, Some(DataKind::Image)) => {
					put(What::Setting(i), ROW);
					if v.as_ref().and_then(|r| r.id::<r3d_core::Image>()).and_then(|i| doc.images.get(i)).is_some() {
						put(What::Picture(i), 92.0);
					}
				}
				(Value::Vec3(_) | Value::Vec2(_), _) => put(What::Setting(i), ROW * 2.0),
				_ => put(What::Setting(i), ROW),
			}
		}
	}
	for i in ins {
		let s = &s.inputs[i];
		let wide = matches!(s.kind, SocketKind::Vector | SocketKind::Rotation) && !s.implicit && s.default != Value::None && !linked(false, &s.name);
		put(What::Input(i), if wide { ROW * 2.0 } else { ROW });
	}
	if n.kind == "group_output" || growing(tree, n).is_some() {
		put(What::MoreInput, ROW);
	}
	(out, y + 5.0)
}
/// Height a node takes on the canvas.
pub fn height(doc: &Document, tree: &NodeTree, n: &Node) -> f32 {
	let s = sockets(doc, tree, n);
	rows(doc, tree, n, &s, &|out, k| tree.links.iter().any(|l| if out { l.from == n.id && l.from_socket == k } else { l.to == n.id && l.to_socket == k })).1
}
/// Is a socket or setting with this condition shown?
pub fn visible(n: &Node, show_if: &str) -> bool {
	let Some((k, want)) = show_if.split_once('=') else { return true };
	if n.exposed.iter().any(|e| e == k) {
		return true;
	}
	let v = n.params.get(k).cloned().or_else(|| defs::def(DefKind::Node, &n.kind)?.prop(k).map(|p| p.default.clone()));
	let v = match v {
		Some(Value::Str(s)) => s,
		Some(v) => v.to_json().to_string(),
		None => return true,
	};
	want.split('|').any(|w| w == v)
}
/// Arrange nodes in columns from left to right, close to what they feed. Empty list = all.
pub fn layout(doc: &Document, tree: &mut NodeTree, which: &[u32]) {
	let ids: Vec<u32> = tree.nodes.iter().filter(|n| n.kind != "frame" && (which.is_empty() || which.contains(&n.id))).map(|n| n.id).collect();
	let index: FxHashMap<u32, usize> = ids.iter().enumerate().map(|(i, n)| (*n, i)).collect();
	let n = ids.len();
	if n == 0 {
		return;
	}
	let edges: Vec<(usize, usize)> = tree.links.iter().filter_map(|l| Some((*index.get(&l.from)?, *index.get(&l.to)?))).collect();
	// column = longest way to an end
	let mut col = vec![0usize; n];
	for _ in 0..n {
		let mut moved = false;
		for &(a, b) in &edges {
			if col[a] <= col[b] && col[b] < n {
				col[a] = col[b] + 1;
				moved = true;
			}
		}
		if !moved {
			break;
		}
	}
	let last = *col.iter().max().unwrap();
	let mut columns: Vec<Vec<usize>> = vec![Vec::new(); last + 1];
	for i in 0..n {
		columns[col[i]].push(i);
	}
	let high: Vec<f32> = ids.iter().map(|i| height(doc, tree, tree.node(*i).unwrap())).collect();
	let mut y = vec![0.0f32; n];
	let place = |c: &[usize], y: &mut [f32], want: &dyn Fn(usize, &[f32]) -> Option<f32>| {
		let mut o: Vec<(f32, usize)> = c.iter().map(|&i| (want(i, y).unwrap_or(y[i]), i)).collect();
		o.sort_by(|a, b| b.0.total_cmp(&a.0));
		// as near to the wish as the neighbour above allows, then the whole column back to its mean
		let mut top = f32::MAX;
		let mut off = 0.0;
		for (w, i) in &o {
			y[*i] = w.min(top);
			off += w - y[*i];
			top = y[*i] - high[*i] - 24.0;
		}
		let off = off / o.len().max(1) as f32;
		o.iter().for_each(|(_, i)| y[*i] += off);
	};
	for c in &columns {
		let mut t = 0.0;
		for &i in c {
			y[i] = t;
			t -= high[i] + 24.0;
		}
	}
	for round in 0..4 {
		for c in 1..=last {
			place(&columns[c], &mut y, &|i, y| {
				let l: Vec<f32> = edges.iter().filter(|e| e.0 == i).map(|e| y[e.1]).collect();
				(!l.is_empty()).then(|| l.iter().sum::<f32>() / l.len() as f32)
			});
		}
		if round < 3 {
			for c in (0..last).rev() {
				place(&columns[c], &mut y, &|i, y| {
					let l: Vec<f32> = edges.iter().filter(|e| e.1 == i).map(|e| y[e.0]).collect();
					(!l.is_empty()).then(|| l.iter().sum::<f32>() / l.len() as f32)
				});
			}
		}
	}
	let mut x = vec![0.0f32; last + 1];
	for c in 1..=last {
		let w = columns[c].iter().map(|i| tree.node(ids[*i]).unwrap().width).fold(0.0, f32::max);
		x[c] = x[c - 1] - w - 60.0;
	}
	// new nodes go left of nothing: keep the old place of the group as its anchor
	let keep: Vec2 = if which.is_empty() || n == tree.nodes.len() { Vec2::ZERO } else { tree.nodes.iter().filter(|m| !index.contains_key(&m.id)).map(|m| m.location).fold(Vec2::new(f32::MAX, 0.0), |a, b| if b.x < a.x { b } else { a }) - Vec2::new(300.0, 0.0) };
	let keep = if keep.is_finite() && keep.x < 1e30 { keep } else { Vec2::ZERO };
	for i in 0..n {
		tree.node_mut(ids[i]).unwrap().location = (keep + Vec2::new(x[col[i]], y[i])).round();
	}
}

/// What is wrong with a graph, node by node.
pub fn check(doc: &Document, tree: &NodeTree) -> Vec<(String, String)> {
	let mut out = Vec::new();
	let mut say = |n: &Node, m: String| out.push((n.name.clone(), m));
	for n in &tree.nodes {
		let Ok(d) = def_of(&n.kind) else {
			say(n, format!("unknown kind '{}'", n.kind));
			continue;
		};
		if let Err(e) = fits(&d, tree.kind) {
			say(n, e.to_string());
		}
		if n.kind == "group" && doc.node_groups.get(n.group).is_none() {
			say(n, "no group chosen".into());
		}
	}
	for l in &tree.links {
		let (Some(a), Some(b)) = (tree.node(l.from), tree.node(l.to)) else { continue };
		if let Err(e) = output_of(doc, tree, a, &l.from_socket) {
			say(a, e.to_string());
		}
		if let Err(e) = input_of(doc, tree, b, &l.to_socket) {
			say(b, e.to_string());
		}
		if tree.would_cycle(l.from, l.to) && l.from == l.to {
			say(a, "is linked to itself".into());
		}
	}
	out
}

/// One definition for agents and the interface.
pub fn describe_def(doc: &Document, d: &Def) -> Json {
	let sock = |s: &SocketDef| {
		let mut j = json!({ "name": s.name, "kind": s.kind.name() });
		if s.default != Value::None && !s.implicit {
			j["default"] = doc.to_json(&s.default);
		}
		put_range(&mut j, s.min, s.max);
		if !s.desc.is_empty() {
			j["desc"] = json!(s.desc);
		}
		if s.many {
			j["many"] = json!(true);
		}
		if !s.show_if.is_empty() {
			j["only_if"] = json!(s.show_if);
		}
		j
	};
	let mut j = json!({ "kind": d.id, "label": d.label, "category": d.category });
	if !d.desc.is_empty() {
		j["desc"] = json!(d.desc);
	}
	if !d.props.is_empty() {
		j["settings"] = d
			.props
			.iter()
			.map(|p| {
				let mut j = json!({ "name": p.name, "default": doc.to_json(&p.default) });
				if !p.options.is_empty() {
					j["options"] = json!(p.options.iter().map(|o| &o.0).collect::<Vec<_>>());
				}
				if let Some(k) = p.reference {
					j["reference"] = json!(k.root());
				}
				put_range(&mut j, p.min, p.max);
				if !p.desc.is_empty() {
					j["desc"] = json!(p.desc);
				}
				if !p.show_if.is_empty() {
					j["only_if"] = json!(p.show_if);
				}
				j
			})
			.collect();
	}
	j["inputs"] = d.inputs.iter().map(sock).collect();
	j["outputs"] = d.outputs.iter().map(sock).collect();
	j["trees"] = json!(d.trees.iter().map(|t| format!("{t:?}").to_lowercase()).collect::<Vec<_>>());
	j
}
fn put_range(j: &mut Json, min: Option<f64>, max: Option<f64>) {
	if let Some(v) = min {
		j["min"] = json!(v);
	}
	if let Some(v) = max {
		j["max"] = json!(v);
	}
}
/// A graph as the JSON that `build` reads.
pub fn describe(doc: &Document, tree: &NodeTree, all: bool) -> Json {
	let mut nodes = Map::new();
	let link = |l: &r3d_core::Link| tree.node(l.from).map(|n| format!("@{}.{}", n.name, l.from_socket)).unwrap_or_default();
	for n in &tree.nodes {
		let mut set = Map::new();
		let d = defs::def(DefKind::Node, &n.kind);
		for (k, v) in &n.params {
			if all || d.as_ref().and_then(|d| d.prop(k)).is_none_or(|p| p.default != *v) {
				set.insert(k.clone(), doc.to_json(v));
			}
		}
		let s = sockets(doc, tree, n);
		for i in &s.inputs {
			let l: Vec<String> = tree.links.iter().filter(|l| l.to == n.id && l.to_socket == i.name).map(link).collect();
			if l.len() == 1 && !i.many {
				set.insert(i.name.clone(), json!(l[0]));
			} else if !l.is_empty() {
				set.insert(i.name.clone(), json!(l));
			} else if let Some(v) = n.inputs.get(&i.name)
				&& (all || *v != i.default)
			{
				set.insert(i.name.clone(), doc.to_json(v));
			}
		}
		let mut j = json!({ "kind": n.kind, "set": set, "at": [n.location.x, n.location.y] });
		if !n.label.is_empty() {
			j["label"] = json!(n.label);
		}
		if n.mute {
			j["mute"] = json!(true);
		}
		if !n.exposed.is_empty() {
			j["expose"] = json!(n.exposed);
		}
		if n.selected {
			j["selected"] = json!(true);
		}
		if let Some(g) = doc.node_groups.get(n.group) {
			j["group"] = json!(g.name);
		}
		if let Some(f) = tree.node(n.frame) {
			j["frame"] = json!(f.name);
		}
		nodes.insert(n.name.clone(), j);
	}
	let mut o = json!({ "tree": format!("{:?}", tree.kind).to_lowercase(), "nodes": nodes });
	if !tree.interface.is_empty() {
		o["interface"] = tree
			.interface
			.iter()
			.map(|i| {
				let mut j = json!({ "name": i.name, "kind": i.kind });
				if i.default != Value::None {
					j["default"] = doc.to_json(&i.default);
				}
				put_range(&mut j, i.min, i.max);
				if !i.desc.is_empty() {
					j["desc"] = json!(i.desc);
				}
				if i.output {
					j["output"] = json!(true);
				}
				j
			})
			.collect();
	}
	o
}
