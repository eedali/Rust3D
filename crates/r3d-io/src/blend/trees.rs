//! Node trees: every node with its settings, the sockets somebody added to it, values and links. data/nodes.txt says how
//! things are called here; what has no place here is told, not dropped in silence.
use super::file::At;
use super::map::{self, Rule, fresh, rules};
use super::rna::{self, Got};
use super::{Import, v3, v4};
use glam::{Vec2, Vec3};
use r3d_core::defs::{self, Def, DefKind, PropDef, SocketDef, SocketKind};
use r3d_core::{DataRef, Id, Image, Node, NodeTree, TreeKind, Value};
use r3d_nodes::graph;
use rustc_hash::{FxHashMap, FxHashSet};

/// Things that could not be brought along: each is told once, with the first place and how often.
#[derive(Default)]
pub struct Lost {
	list: Vec<(String, String, usize)>,
	index: FxHashMap<String, usize>,
}
impl Lost {
	pub(super) fn add(&mut self, what: String, place: &str) {
		let i = *self.index.entry(what.clone()).or_insert(self.list.len());
		match self.list.get_mut(i) {
			Some(l) => l.2 += 1,
			None => self.list.push((what, place.into(), 1)),
		}
	}
	pub fn notes(self) -> impl Iterator<Item = String> {
		self.list.into_iter().map(|(what, place, n)| match n {
			1 => format!("{place}: {what}"),
			2 => format!("{place} and one more place: {what}"),
			n => format!("{place} and {} more places: {what}", n - 1),
		})
	}
}

/// Lists of sockets a node was given: their node, our setting, where they are, what stands in front of the number in the
/// name of a socket. `i` and `o` are for one side only, `x` for the outputs of the other end of a zone.
const LISTS: &[(&str, &str, &str, &str, char)] = &[
	("GeometryNodeCaptureAttribute", "items", "capture_items", "Value", 'i'),
	("GeometryNodeCaptureAttribute", "", "capture_items", "Attribute", 'o'),
	("GeometryNodeMenuSwitch", "items", "enum_definition.items_array", "Item", 'b'),
	("GeometryNodeIndexSwitch", "count", "items", "Item", 'i'),
	("GeometryNodeRepeatOutput", "items", "items", "Item", 'b'),
	("GeometryNodeSimulationOutput", "items", "items", "Item", 'b'),
	("GeometryNodeForeachGeometryElementOutput", "inputs", "input_items.items", "Input", 'b'),
	("GeometryNodeForeachGeometryElementOutput", "items", "main_items.items", "Main", 'b'),
	("GeometryNodeForeachGeometryElementOutput", "generated", "generation_items.items", "Generation", 'b'),
	("GeometryNodeBake", "items", "items", "Item", 'b'),
	("GeometryNodeViewer", "items", "items", "Item", 'i'),
	("FunctionNodeFormatString", "items", "items", "Item", 'i'),
	("NodeClosureOutput", "inputs", "input_items.items", "Item", 'x'),
	("NodeClosureOutput", "outputs", "output_items.items", "Item", 'i'),
	("NodeEvaluateClosure", "inputs", "input_items.items", "Item", 'i'),
	("NodeEvaluateClosure", "outputs", "output_items.items", "Item", 'o'),
	("NodeCombineBundle", "items", "items", "Item", 'i'),
	("NodeSeparateBundle", "items", "items", "Item", 'o'),
	("GeometryNodeFieldToList", "items", "items", "Item", 'b'),
	("GeometryNodeClosureToList", "items", "items", "Item", 'o'),
	("GeometryNodeFieldToGrid", "items", "items", "Item", 'b'),
	("ShaderNodeRaycast", "items", "sample_attribute_items", "Attribute", 'o'),
];
/// Sockets in or out by what they are called in the file.
pub(super) type Names = FxHashMap<(bool, String), String>;
pub(super) struct Half<'a> {
	pub n: At<'a>,
	pub id: String,
	pub nid: u32,
	pub rule: Option<&'static Rule>,
	pub inputs: Vec<At<'a>>,
	pub outputs: Vec<At<'a>>,
	pub names: Names,
	/// inputs that are settings here
	taken: FxHashSet<u64>,
}
const OFF: i64 = 8;
const HIDDEN: i64 = 2;
/// the socket shows no value: what comes in by itself is not a number
const NO_VALUE: i64 = 128;

/// ShaderNodeTexImage -> tex_image, FunctionNodeSeparateXYZ -> separate_xyz
pub fn snake(id: &str) -> String {
	let c: Vec<char> = id.chars().collect();
	let mut s = String::new();
	for (i, x) in c.iter().enumerate() {
		let before = i > 0 && (c[i - 1].is_lowercase() || c[i - 1].is_ascii_digit());
		let after = i > 0 && c[i - 1].is_uppercase() && c.get(i + 1).is_some_and(|n| n.is_lowercase());
		if x.is_uppercase() && (before || after) {
			s.push('_');
		}
		s.extend(x.to_lowercase());
	}
	s
}
fn plain(s: &str) -> String {
	let s: String = s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect();
	// names that changed over the versions
	match s.as_str() {
		"factor" => "fac".into(),
		"brightness" => "bright".into(),
		"subsurface" => "subsurfaceweight".into(),
		"specular" => "speculariorlevel".into(),
		"transmission" => "transmissionweight".into(),
		"coat" | "clearcoat" => "coatweight".into(),
		"clearcoatroughness" => "coatroughness".into(),
		"sheen" => "sheenweight".into(),
		"emission" => "emissioncolor".into(),
		_ => s,
	}
}
/// Rule for a node and what it is here.
fn kind_of(n: &At, id: &str, kind: TreeKind) -> (Option<&'static Rule>, String) {
	let word = rna::word(n, id, "data_type");
	let rule = rules().get(&format!("{id}/{word}")).or_else(|| rules().get(id));
	let here = |s: &str| defs::def(DefKind::Node, s).is_none_or(|d| d.trees.is_empty() || d.trees.contains(&kind));
	if let Some(r) = rule {
		return if here(&r.kind) { (rule, r.kind.clone()) } else { (None, format!("{} of a {kind:?} tree", r.kind)) };
	}
	if id.ends_with("NodeGroup") {
		return (None, "group".into());
	}
	let s = snake(["ShaderNode", "GeometryNode", "FunctionNode", "CompositorNode", "TextureNode", "Node"].iter().find_map(|p| id.strip_prefix(p)).unwrap_or(id));
	// what is called the same in both worlds is told apart here
	let own = format!("geo_{s}");
	let s = if kind == TreeKind::Geometry && !id.starts_with("ShaderNode") && defs::def(DefKind::Node, &own).is_some() { own } else { s };
	// a name that only means something in the other kind of tree is another thing
	(None, if here(&s) { s } else { format!("{s} of a {kind:?} tree") })
}
/// The number of a kind of socket or attribute as one of ours.
fn kind_by(number: i64, table: (&str, &str)) -> Option<SocketKind> {
	let w = rna::table().get(table.0)?.props.get(table.1)?[2].as_object()?.iter().find(|(_, v)| v.as_i64() == Some(number))?.0.as_str();
	kind_word(w)
}
fn kind_word(w: &str) -> Option<SocketKind> {
	Some(match w {
		"value" => SocketKind::Float,
		"boolean" => SocketKind::Bool,
		"rgba" | "float_color" | "byte_color" | "float4" => SocketKind::Color,
		"float_vector" | "int_vector" | "float2" | "int16_2d" | "int32_2d" => SocketKind::Vector,
		"int8" => SocketKind::Int,
		"quaternion" => SocketKind::Rotation,
		"float4x4" => SocketKind::Matrix,
		w => SocketKind::from_name(w)?,
	})
}
/// Kind of a socket type number, and of a data type of attributes.
pub fn socket_kind(number: i64) -> Option<SocketKind> {
	kind_by(number, ("GeometryNodeSwitch", "input_type")).or(match number { 3 => Some(SocketKind::Shader), _ => None })
}
fn data_kind(number: i64) -> Option<SocketKind> {
	kind_by(number, ("GeometryNodeInputNamedAttribute", "data_type"))
}
/// The kind of a socket in a tree, by the name of its type.
pub fn kind_named(s: &str) -> SocketKind {
	let s = s.trim_start_matches("NodeSocket");
	let k = ["Float", "IntVector", "Int", "Bool", "Vector", "Color", "Shader", "Geometry", "String", "Object", "Image", "Collection", "Material", "Rotation", "Matrix", "Menu", "Font", "Sound", "Bundle", "Closure"].iter().find(|k| s.starts_with(**k)).copied().unwrap_or("Float");
	if k == "IntVector" { SocketKind::Vector } else { SocketKind::from_name(&k.to_lowercase()).unwrap_or(SocketKind::Float) }
}
pub(super) fn unique(name: String, used: &mut FxHashSet<String>) -> String {
	let name = if name.is_empty() { "Item".to_string() } else { name };
	let n = if used.contains(&name) { (1..).map(|i| format!("{name}.{i:03}")).find(|n| !used.contains(n)).unwrap() } else { name };
	used.insert(n.clone());
	n
}
/// The same value in the form our socket wants.
pub(super) fn fit(v: Value, to: &SocketDef) -> Option<Value> {
	// a socket that follows the type of its node may still have the number of another type
	let start = match (&to.default, to.kind) {
		(Value::None, k) | (Value::Float(_) | Value::Int(_), k @ (SocketKind::Vector | SocketKind::Color | SocketKind::Rotation | SocketKind::Bool)) => graph::start_value(k),
		(Value::Float(_), SocketKind::Int) => Value::Int(0),
		(d, _) => d.clone(),
	};
	Some(match (&start, v) {
		(Value::Float(_), Value::Vec4(c)) => Value::Float((c.x + c.y + c.z) as f64 / 3.0),
		(Value::Float(_), v) => Value::Float(v.as_f64()?),
		(Value::Int(_), v) => Value::Int(v.as_f64()? as i64),
		(Value::Bool(_), v) => Value::Bool(v.as_f64()? != 0.0),
		(Value::Vec3(_), Value::Vec4(c)) => Value::Vec3(c.truncate()),
		(Value::Vec3(_), Value::Vec3(c)) => Value::Vec3(c),
		(Value::Vec3(_), v) => Value::Vec3(Vec3::splat(v.as_f64()? as f32)),
		(Value::Vec4(_), Value::Vec3(c)) => Value::Vec4(c.extend(1.0)),
		(Value::Vec4(_), Value::Vec4(c)) => Value::Vec4(c),
		(Value::Vec4(_), v) => Value::Vec4(Vec3::splat(v.as_f64()? as f32).extend(1.0)),
		(_, v) => v,
	})
}
/// How a value of the file looks in a note.
fn shown(g: &Got) -> String {
	let n = |v: &f64| format!("{}", (v * 1e4).round() / 1e4);
	match g {
		Got::Bool(b) => b.to_string(),
		Got::Bools(l) => format!("{l:?}"),
		Got::Int(v) => v.to_string(),
		Got::Num(v) => n(v),
		Got::Nums(l) => l.iter().map(n).collect::<Vec<_>>().join(" "),
		Got::Word(w) | Got::Text(w) => format!("\"{w}\""),
		Got::Words(l) => l.join(" "),
		Got::Ref(_) => "a datablock".into(),
	}
}

impl<'a> Import<'a> {
	/// What a socket of the file holds when nothing is plugged in. `n` is the node it belongs to, for the words of menus.
	pub fn held(&mut self, s: &At<'a>, n: Option<(&At<'a>, &str)>) -> Option<Value> {
		let v = s.ptr("default_value")?;
		if v.name() == "bNodeSocketValueMenu" {
			let (n, id) = n?;
			let (mut l, k) = (self.menu(n, id, &s.str("identifier"), 0), v.i("value"));
			if l.is_empty()
				&& let Some(t) = self.here
			{
				// a node that hands a menu on offers what the one behind it does
				let from = n.list("outputs").iter().filter(|o| o.str("idname") == "NodeSocketMenu").map(|o| o.address_of()).collect();
				l = self.offers(&t, from, 0);
			}
			return l.into_iter().find(|w| w.0 == k).map(|w| Value::Str(w.1));
		}
		self.value_of(&v)
	}
	pub fn value_of(&mut self, v: &At<'a>) -> Option<Value> {
		Some(match v.name() {
			"bNodeSocketValueFloat" => Value::Float(v.f("value") as f64),
			"bNodeSocketValueInt" => Value::Int(v.i("value")),
			"bNodeSocketValueBoolean" => Value::Bool(v.i("value") != 0),
			"bNodeSocketValueVector" => Value::Vec3(v3(v, "value")),
			"bNodeSocketValueIntVector" => Value::Vec3(Vec3::new(v.i("value[0]") as f32, v.i("value[1]") as f32, v.i("value[2]") as f32)),
			"bNodeSocketValueRotation" => Value::Vec3(v3(v, "value_euler")),
			"bNodeSocketValueRGBA" => Value::Vec4(v4(v, "value")),
			"bNodeSocketValueString" => Value::Str(v.str("value")),
			"bNodeSocketValueObject" | "bNodeSocketValueImage" | "bNodeSocketValueCollection" | "bNodeSocketValueMaterial" | "bNodeSocketValueFont" | "bNodeSocketValueSound" => Value::Ref(self.datablock(v.key("value"))?),
			_ => return None,
		})
	}
	/// Numbers and words a menu input of a node offers.
	fn menu(&mut self, n: &At<'a>, id: &str, socket: &str, deep: usize) -> Vec<(i64, String)> {
		if id == "GeometryNodeMenuSwitch" && socket == "Menu" {
			return items(n, "enum_definition.items_array").iter().map(|i| (i.i("identifier"), i.str("name"))).collect();
		}
		if id.ends_with("NodeGroup") {
			return n.ptr("id").map(|t| self.menu_of(&t, socket, deep + 1)).unwrap_or_default();
		}
		// menus of the program itself have their words in the table
		fresh(id).map(|f| f.menu(socket).collect()).unwrap_or_default()
	}
	/// The same for an input of a group: whoever takes it inside says what it offers.
	pub fn menu_of(&mut self, tree: &At<'a>, socket: &str, deep: usize) -> Vec<(i64, String)> {
		let key = (tree.address_of(), socket.to_string());
		if let Some(l) = self.menus.get(&key) {
			return l.clone();
		}
		if deep > 32 {
			return Vec::new();
		}
		let mut todo: Vec<u64> = Vec::new();
		for n in tree.list("nodes").iter().filter(|n| n.str("idname") == "NodeGroupInput") {
			todo.extend(n.list("outputs").iter().filter(|s| s.str("identifier") == socket).map(|s| s.address_of()));
		}
		let out = self.offers(tree, todo, deep);
		self.menus.insert(key, out.clone());
		out
	}
	/// Words of whoever takes one of these outputs.
	fn offers(&mut self, tree: &At<'a>, mut todo: Vec<u64>, deep: usize) -> Vec<(i64, String)> {
		let links = tree.list("links");
		let mut out = Vec::new();
		let mut seen = FxHashSet::default();
		while let Some(from) = todo.pop() {
			if !out.is_empty() || !seen.insert(from) {
				continue;
			}
			for l in links.iter().filter(|l| l.key("fromsock") == from) {
				let (Some(n), Some(s)) = (l.ptr("tonode"), l.ptr("tosock")) else { continue };
				let id = n.str("idname");
				if id == "NodeReroute" {
					todo.extend(n.list("outputs").iter().map(|s| s.address_of()));
				} else {
					let w = self.menu(&n, &id, &s.str("identifier"), deep + 1);
					// a switch between menus hands them on
					if w.is_empty() { todo.extend(n.list("outputs").iter().filter(|o| o.str("idname") == "NodeSocketMenu").map(|s| s.address_of())) } else { out = w }
				}
			}
		}
		out
	}

	pub fn tree(&mut self, a: &At<'a>, kind: TreeKind, owner: DataRef) -> NodeTree {
		let outside = self.here.replace(*a);
		let place = { let p = self.doc.name_of(owner).unwrap_or_default().to_string(); if p.is_empty() { a.id() } else { p } };
		let mut t = NodeTree::new(kind);
		t.interface = match owner.id::<r3d_core::NodeGroup>() {
			Some(g) => self.doc.node_groups.get(g).map(|g| g.nodes.interface.clone()).unwrap_or_default(),
			None => self.interface(a),
		};
		let list = a.list("nodes");
		let root = kind == TreeKind::Compositor && owner.id::<r3d_core::Scene>().is_some();
		let muted = |l: &At| map::place("@NodeLink", "is_muted").and_then(|p| rna::read(l, p)).is_some_and(|g| matches!(g, Got::Bool(true)));
		let (off, links): (Vec<At<'a>>, Vec<At<'a>>) = a.list("links").into_iter().partition(muted);
		for _ in off {
			self.lost.add("a link that is switched off is left out".into(), &place);
		}
		let fed: FxHashSet<u64> = links.iter().map(|l| l.key("tosock")).collect();
		let asked: FxHashSet<u64> = links.iter().map(|l| l.key("fromsock")).collect();
		let by_number: FxHashMap<i64, At<'a>> = list.iter().map(|n| (n.i("identifier"), *n)).collect();

		// ---- the nodes themselves
		let mut all: Vec<Half<'a>> = Vec::with_capacity(list.len());
		for n in &list {
			let id = { let s = n.str("idname"); if s.is_empty() { "ShaderNode".to_string() + &n.str("name") } else { s } };
			// the end of the graph of a scene is the picture
			let (rule, name) = if root && id == "NodeGroupOutput" { (None, "composite".into()) } else { kind_of(n, &id, kind) };
			let label = fresh(&id).map_or(id.as_str(), |f| &f.label);
			let mut h = Half { n: *n, id: id.clone(), nid: 0, rule, inputs: n.list("inputs"), outputs: n.list("outputs"), names: Names::default(), taken: FxHashSet::default() };
			let mut group = Id::NONE;
			let mut node = match graph::new_node(&name) {
				Ok(x) if name != "group" => x,
				Ok(x) => match n.ptr("id") {
					Some(g) => {
						group = self.group(&g, kind);
						x
					}
					None => {
						self.lost.add("a group has lost its nodes; its sockets are kept".into(), &place);
						missing(&mut h, "Group")
					}
				},
				Err(_) => {
					self.lost.add(format!("the node {label} does not exist here; it hands on what comes in"), &place);
					missing(&mut h, label)
				}
			};
			(node.name, node.label, node.group) = (n.str("name"), n.str("label"), group);
			node.width = if node.kind == "reroute" { node.width } else { n.f("width").max(80.0) };
			(node.mute, node.collapsed) = (n.i("flag") & 512 != 0, n.i("flag") & 8 != 0);
			node.location = Vec2::from_array(n.floats::<2>(if n.has("location") { "location" } else { "locx" }).unwrap_or_default());
			// a node says its place inside of its frame
			let mut up = n.ptr("parent").filter(|_| a.version() < 405);
			while let Some(p) = up {
				node.location += Vec2::new(p.f("locx"), p.f("locy"));
				up = p.ptr("parent");
			}
			if node.kind != "missing" {
				let def = defs::def(DefKind::Node, &node.kind).unwrap();
				if node.kind == "group" {
					node.inputs.clear();
				}
				self.zone(n, &id, &def, &by_number, &mut node, &mut h.names);
				self.settings(&mut h, &def, &mut node, &fed, &asked, &place, owner);
				if kind == TreeKind::Compositor {
					self.comp_make(&mut h, &mut node, &place, root);
				}
			}
			h.nid = t.add(node);
			all.push(h);
		}
		let ids: FxHashMap<u64, u32> = all.iter().map(|h| (h.n.address_of(), h.nid)).collect();
		for h in &all {
			if let Some(f) = ids.get(&h.n.key("parent"))
				&& let Some(x) = t.node_mut(h.nid)
			{
				x.frame = *f;
			}
		}

		// ---- sockets
		let mut sockets: FxHashMap<u64, (u32, String, bool)> = FxHashMap::default();
		for h in &all {
			let n = t.node(h.nid).unwrap().clone();
			let ours = graph::sockets(self.doc, &t, &n);
			let label = || if n.kind == "missing" { n.label.clone() } else { fresh(&h.id).map_or(h.id.clone(), |f| f.label.clone()) };
			let face: Option<u64> = match n.kind.as_str() {
				"group" => Some(h.n.key("id")),
				"group_input" | "group_output" => Some(a.address_of()),
				_ => None,
			};
			let old = a.version() < 500;
			let [pi, po] = [(&h.inputs, &ours.inputs, false), (&h.outputs, &ours.outputs, true)].map(|(l, o, out)| {
				let side = match face {
					// inside of the group its inputs come out
					Some(_) if n.kind == "group" => out,
					Some(_) => !out,
					None => out,
				};
				let known = |ident: &str| match face {
					Some(k) => self.faces.get(&(k, side)).and_then(|f| f.get(ident)).cloned(),
					None => h.names.get(&(out, ident.to_string())).cloned().or_else(|| h.rule.and_then(|r| if out { r.outputs.get(ident) } else { r.inputs.get(ident) }).cloned()),
				};
				pair(l, o, known, old)
			});
			let mut node = n.clone();
			for (i, (s, k)) in h.inputs.iter().zip(&pi).enumerate() {
				if h.taken.contains(&s.address_of()) || s.str("idname") == "NodeSocketVirtual" {
					continue;
				}
				let on = s.i("flag") & OFF == 0;
				let linked = fed.contains(&s.address_of());
				let Some(k) = *k else {
					if on && !h.rule.is_some_and(|r| r.none.contains(&s.str("identifier")) || r.split.contains_key(&s.str("identifier"))) && (linked || self.touched(s, &h.n, &h.id)) {
						self.lost.add(format!("the input {} of {} has no place here", s.str("name"), label()), &place);
					}
					continue;
				};
				let d = &ours.inputs[k];
				let silent = d.implicit && s.i("flag") & NO_VALUE != 0;
				if !linked && !silent
					&& let Some(v) = self.held(s, Some((&h.n, &h.id))).and_then(|v| fit(v, d))
				{
					node.inputs.insert(d.name.clone(), v);
				} else if !linked && d.implicit && t.kind == TreeKind::Shader
					&& let Some(v) = habit(&n.kind, &d.name)
				{
					node.inputs.insert(d.name.clone(), v);
				}
				if s.i("flag") & HIDDEN != 0 {
					node.hidden.push(d.name.clone());
				}
				self.inputs.insert((owner, n.name.clone(), i), d.name.clone());
				sockets.insert(s.address_of(), (h.nid, d.name.clone(), d.many));
			}
			for (s, k) in h.outputs.iter().zip(&po) {
				if s.str("idname") == "NodeSocketVirtual" {
					continue;
				}
				let Some(k) = *k else {
					if s.i("flag") & OFF == 0 && asked.contains(&s.address_of()) {
						self.lost.add(format!("the output {} of {} has no place here", s.str("name"), label()), &place);
					}
					continue;
				};
				let d = &ours.outputs[k];
				if s.i("flag") & HIDDEN != 0 {
					node.hidden.push(format!(">{}", d.name));
				}
				sockets.insert(s.address_of(), (h.nid, d.name.clone(), false));
			}
			for e in &node.exposed {
				// settings with something plugged in
				let ident = h.rule.and_then(|r| r.take.iter().find(|t| t.0 == *e)).map(|t| t.1.clone()).unwrap_or_default();
				if let Some((i, s)) = h.inputs.iter().enumerate().find(|(_, s)| s.str("identifier") == ident) {
					sockets.insert(s.address_of(), (h.nid, e.clone(), false));
					self.inputs.insert((owner, n.name.clone(), i), e.clone());
				}
			}
			if kind == TreeKind::Compositor {
				let fed = |s: &At| fed.contains(&s.address_of());
				self.comp_units(h, &mut node, &mut t, &mut sockets, &fed);
				self.comp_done(h, &mut node, &mut t, &mut sockets, &fed, &place);
			}
			*t.node_mut(h.nid).unwrap() = node;
		}
		// a scene gives its graph nothing: whatever is plugged in there is empty
		if root {
			let from: FxHashSet<u64> = all.iter().filter(|h| h.id == "NodeGroupInput").flat_map(|h| &h.outputs).map(|s| s.address_of()).collect();
			for l in links.iter().filter(|l| from.contains(&l.key("fromsock"))) {
				if let Some((n, s, _)) = sockets.get(&l.key("tosock"))
					&& let Some(n) = t.node_mut(*n)
				{
					n.inputs.insert(s.clone(), Value::Vec4(glam::Vec4::ZERO));
				}
			}
		}

		// ---- links; where many meet, they say their order
		let mut links = links;
		links.sort_by_key(|l| if l.has("multi_input_socket_index") { -l.i("multi_input_socket_index") } else { 0 });
		// a colour that arrives at a number was the plain mean of its channels before 5.0
		let mut means: FxHashMap<u64, u32> = FxHashMap::default();
		for l in links.iter().filter(|_| kind == TreeKind::Compositor && a.version() < 500) {
			let is = |k: &str, n: &str| l.ptr(k).is_some_and(|s| s.str("idname").starts_with(n));
			let k = l.key("fromsock");
			if !is("fromsock", "NodeSocketColor") || !is("tosock", "NodeSocketFloat") || !sockets.contains_key(&l.key("tosock")) {
				continue;
			}
			let Some((from, x, _)) = sockets.get(&k).cloned() else { continue };
			let mean = match means.get(&k) {
				Some(m) => *m,
				None => {
					let Ok(mut m) = graph::new_node("vector_math") else { continue };
					m.params.insert("operation".into(), Value::Str("dot".into()));
					m.inputs.insert("B".into(), Value::Vec3(Vec3::splat(1.0 / 3.0)));
					m.label = "Mean".into();
					let n = t.node(from).unwrap();
					(m.location, m.frame) = (n.location + Vec2::new(170.0, -40.0), n.frame);
					let id = t.add(m);
					t.link(from, &x, id, "A", false);
					means.insert(k, id);
					id
				}
			};
			let (b, y, many) = sockets[&l.key("tosock")].clone();
			if !t.would_cycle(mean, b) {
				t.link(mean, "Value", b, &y, many);
			}
		}
		for l in &links {
			if means.contains_key(&l.key("fromsock")) && l.ptr("tosock").is_some_and(|s| s.str("idname").starts_with("NodeSocketFloat")) {
				continue;
			}
			if let (Some((a, x, _)), Some((b, y, many))) = (sockets.get(&l.key("fromsock")), sockets.get(&l.key("tosock"))) {
				if t.would_cycle(*a, *b) {
					self.lost.add("a link that closes a circle is left out".into(), &place);
				} else {
					t.link(*a, x, *b, y, *many);
				}
			}
		}
		self.here = outside;
		t
	}
	/// Has somebody put a value into an input?
	fn touched(&mut self, s: &At<'a>, n: &At<'a>, id: &str) -> bool {
		let Some(d) = fresh(id).and_then(|f| f.inputs.get(&s.str("identifier"))) else { return false };
		let Some(v) = self.held(s, Some((n, id))) else { return false };
		let g = match v {
			Value::Bool(b) => Got::Bool(b),
			Value::Int(i) => Got::Int(i),
			Value::Float(f) => Got::Num(f),
			Value::Vec3(v) => Got::Nums(v.to_array().map(f64::from).to_vec()),
			Value::Vec4(v) => Got::Nums(v.to_array().map(f64::from).to_vec()),
			Value::Str(s) => Got::Text(s),
			_ => return true,
		};
		!map::untouched(&g, d)
	}

	/// The two ends of a zone, and all sockets that were added to a node.
	fn zone(&mut self, n: &At<'a>, id: &str, def: &Def, by_number: &FxHashMap<i64, At<'a>>, node: &mut Node, names: &mut Names) {
		let first = n.has("storage>output_node_id");
		let end = if first { by_number.get(&n.i("storage>output_node_id")).copied() } else { Some(*n) };
		let Some(end) = end else { return };
		if def.prop("zone").is_some() {
			node.params.insert("zone".into(), Value::Str(end.str("name")));
		}
		let of = if first { end.str("idname") } else { id.to_string() };
		// names of the sockets both ends have anyway, in and out
		let fixed = |last: bool| {
			let k = node.kind.strip_suffix(if first { "_input" } else { "_output" }).map_or(node.kind.clone(), |k| format!("{k}{}", if last { "_output" } else { "_input" }));
			let d = defs::def(DefKind::Node, &k);
			let l = |o: bool| d.iter().flat_map(|d| if o { &d.outputs } else { &d.inputs }).map(|s| s.name.clone()).collect::<FxHashSet<String>>();
			[l(false), l(true)]
		};
		let mut used = [fixed(false), fixed(true)];
		let mut last: Vec<(i64, String, SocketKind)> = Vec::new();
		for (_, param, at, prefix, side) in LISTS.iter().filter(|l| l.0 == of) {
			let sides: &[usize] = match side {
				'i' => &[0],
				'o' | 'x' => &[1],
				_ => &[0, 1],
			};
			if !param.is_empty() {
				let used = &mut used[!(*prefix == "Input" || *side == 'x') as usize];
				last = items(&end, at)
					.iter()
					.enumerate()
					.map(|(i, x)| {
						let k = if x.has("socket_type") { socket_kind(x.i("socket_type")) } else if of == "GeometryNodeFieldToGrid" { socket_kind(x.i("data_type")) } else if x.has("data_type") { data_kind(x.i("data_type")) } else { Some(SocketKind::Any) }.unwrap_or_default();
						let name = if *param == "count" { i.to_string() } else { x.str("name") };
						let mut taken: FxHashSet<String> = sides.iter().flat_map(|s| used[*s].iter().cloned()).collect();
						let name = if *param == "count" { name } else { unique(name, &mut taken) };
						for s in sides {
							used[*s].insert(name.clone());
						}
						(x.i("identifier"), name, k)
					})
					.collect();
			}
			// the first geometry has a socket of its own here
			let made = *prefix == "Generation";
			let own = if made { last.first().filter(|x| x.2 == SocketKind::Geometry) } else if def.id == "bake" || def.id == "viewer" { last.iter().find(|x| x.2 == SocketKind::Geometry) } else { None }.map(|x| x.0);
			if !first && def.prop(param).is_some() {
				let v = match *param {
					"count" => Value::Int(last.len() as i64),
					_ => Value::List(last.iter().filter(|x| Some(x.0) != own).map(|(_, name, k)| if *k == SocketKind::Any { Value::Str(name.clone()) } else { Value::List(vec![Value::Str(name.clone()), Value::Str(k.name().into())]) }).collect()),
				};
				node.params.insert((*param).into(), v);
			}
			for (k, name, _) in &last {
				let ident = if *k == 0 && matches!(*prefix, "Value" | "Attribute") && of != "ShaderNodeRaycast" { prefix.to_string() } else { format!("{prefix}_{k}") };
				for out in sides.iter().map(|s| *s == 1) {
					let name = match (Some(*k) == own, out) {
						(true, true) if made => "Generated Geometry".to_string(),
						(true, _) => "Geometry".into(),
						_ => name.clone(),
					};
					// a viewer kept the names it had when it showed one thing
					if of == "GeometryNodeViewer" && *k < 2 {
						names.insert((out, if *k == 0 { "Geometry" } else { "Value" }.into()), name.clone());
					}
					if of == "ShaderNodeRaycast" {
						names.insert((out, format!("{ident}_Alpha")), format!("{name} Alpha"));
					}
					names.insert((out, ident.clone()), name);
				}
			}
		}
	}

	/// Settings of a node: words, numbers, texts, and inputs of theirs that are settings here.
	fn settings(&mut self, h: &mut Half<'a>, def: &Def, node: &mut Node, fed: &FxHashSet<u64>, asked: &FxHashSet<u64>, place: &str, owner: DataRef) {
		let empty = serde_json::Map::new();
		let table = rna::table().get(&h.id).map_or(&empty, |t| &t.props);
		// the compositor had other settings before 5.0
		let old = Some(h.n.version()).filter(|v| *v < 500).and_then(|_| map::old(&h.id));
		let both: serde_json::Map<String, serde_json::Value>;
		let table = match old {
			Some(o) => {
				both = o.iter().map(|(k, v)| (k.clone(), v[0].clone())).chain(table.iter().map(|(k, v)| (k.clone(), v.clone()))).collect();
				&both
			}
			None => table,
		};
		let label = fresh(&h.id).map_or(h.id.clone(), |f| f.label.clone());
		let mut used: FxHashSet<&str> = FxHashSet::default();
		for p in &def.props {
			if let Some((_, ident)) = h.rule.and_then(|r| r.take.iter().find(|t| t.0 == p.name)) {
				let Some((i, s)) = h.inputs.iter().enumerate().find(|(_, s)| s.str("identifier") == *ident).map(|(i, s)| (i, *s)) else {
					match self.then(h, ident) {
						Some(Value::Str(w)) if !p.options.is_empty() => match rules().word(h.rule, p, &w) {
							Some(w) => drop(node.params.insert(p.name.clone(), Value::Str(w))),
							None => self.lost.add(format!("{} \"{w}\" of {label} does not exist here", p.label), place),
						},
						Some(v) => drop(node.params.insert(p.name.clone(), v)),
						None => {}
					}
					continue;
				};
				self.inputs.insert((owner, h.n.str("name"), i), p.name.clone());
				h.taken.insert(s.address_of());
				if fed.contains(&s.address_of()) {
					if h.id.starts_with("CompositorNode") {
						self.lost.add(format!("{} of {label} follows a link there; here it is a setting and keeps the value of the socket", p.label), place);
					} else {
						node.exposed.push(p.name.clone());
					}
				}
				match self.held(&s, Some((&h.n, &h.id))) {
					Some(Value::Str(w)) if !p.options.is_empty() => match rules().word(h.rule, p, &w) {
						Some(w) => drop(node.params.insert(p.name.clone(), Value::Str(w))),
						None => self.lost.add(format!("{} \"{w}\" of {label} does not exist here", p.label), place),
					},
					Some(v) => drop(node.params.insert(p.name.clone(), v)),
					None if !p.options.is_empty() => self.lost.add(format!("the choice in {ident} of {label} is not known here"), place),
					None => {}
				}
				continue;
			}
			let theirs = h.rule.and_then(|r| r.set.get(&p.name)).unwrap_or(&p.name);
			let q = table.get_key_value(theirs).or_else(|| {
				// "dimensions" is called noise_dimensions, voronoi_dimensions ... there
				let (a, b) = (format!("_{}", p.name), format!("{}_", p.name));
				let mut l = table.iter().filter(|(k, _)| !k.starts_with("active_") && (k.ends_with(&a) || k.starts_with(&b)));
				l.next().filter(|_| l.next().is_none())
			});
			let Some((q, w)) = q else { continue };
			used.insert(q);
			self.settings.insert((owner, h.n.str("name"), q.clone()), p.name.clone());
			let Some(g) = rna::read(&h.n, w) else { continue };
			match self.setting(g, p, h.rule) {
				Ok(Some(v)) => drop(node.params.insert(p.name.clone(), v)),
				Ok(None) => {}
				Err(w) => self.lost.add(format!("{} \"{w}\" of {label} does not exist here", p.label), place),
			}
		}
		node.params.extend(h.rule.iter().flat_map(|r| &r.fix).map(|(p, w)| (p.clone(), match w.as_str() { "true" => Value::Bool(true), "false" => Value::Bool(false), w => Value::Str(w.into()) })));
		self.special(&h.n, &h.id, node, place);
		if node.kind == "shader_raycast" {
			// the attributes it looks up have a name of their own, in an input
			let mut names = Vec::new();
			for s in h.inputs.iter().filter(|s| s.str("identifier").starts_with("Value_")) {
				h.taken.insert(s.address_of());
				if fed.contains(&s.address_of()) {
					self.lost.add(format!("the name of an attribute of {label} must be typed in here"), place);
				}
				names.push(self.held(s, None));
			}
			if let Some(Value::List(l)) = node.params.get_mut("items") {
				for (i, a) in l.iter_mut().zip(names) {
					if let (Value::List(i), Some(a)) = (i, a) {
						i.push(a);
					}
				}
			}
		}
		for (q, w, text) in h.rule.iter().flat_map(|r| &r.tell) {
			let yes = match q.as_str() {
				">" => h.outputs.iter().any(|s| s.str("identifier") == *w && asked.contains(&s.address_of())),
				"<" => {
					let (w, word) = w.split_once(':').map_or((w.as_str(), None), |(a, b)| (a, Some(b)));
					let s = h.inputs.iter().find(|s| s.str("identifier") == w).copied();
					s.is_some_and(|s| match word {
						Some(x) => matches!(self.held(&s, Some((&h.n, &h.id))), Some(Value::Str(v)) if map::tidy(&v) == x),
						None => fed.contains(&s.address_of()) || self.touched(&s, &h.n, &h.id),
					})
				}
				q => rna::word(&h.n, &h.id, q) == *w,
			};
			if yes {
				self.lost.add(format!("{label}: {text}"), place);
			}
		}
		// ---- the rest: told if somebody has changed it
		for (q, w) in table {
			// (the chosen row of a list is nobody's setting)
			if used.contains(q.as_str()) || q == "mute" || q.starts_with("active_") || q == "data_type" && h.id.starts_with("ShaderNodeM") || rules().skips(h.rule, q) {
				continue;
			}
			if old.is_some() && rules().past(&h.id).iter().any(|p| p.props.contains(q)) {
				continue;
			}
			let (Some(g), Some(d)) = (rna::read(&h.n, w), old.and_then(|o| o.get(q)).map(|v| &v[1]).or_else(|| fresh(&h.id).and_then(|f| f.props.get(q)))) else { continue };
			if !map::untouched(&g, d) {
				self.lost.add(format!("{} {} of {label} has no place here", q.replace('_', " "), shown(&g)), place);
			}
		}
	}
	fn setting(&mut self, g: Got, p: &PropDef, rule: Option<&Rule>) -> Result<Option<Value>, String> {
		Ok(Some(match g {
			Got::Word(w) if !p.options.is_empty() => Value::Str(rules().word(rule, p, &w).ok_or(w)?),
			Got::Word(w) => Value::Str(w),
			// sides that can be ticked one by one there
			Got::Words(l) if p.options.iter().any(|o| o.0 == "both") => Value::Str(match l.as_slice() { [] => "none".into(), [one] => one.clone(), _ => "both".into() }),
			Got::Bool(b) if matches!(p.default, Value::Str(_)) => Value::Str(b.to_string()),
			Got::Nums(l) if matches!(p.default, Value::Vec3(_)) => Value::Vec3(Vec3::new(l[0] as f32, l[1] as f32, l.get(2).copied().unwrap_or(0.0) as f32)),
			g => return Ok(self.value(g, p, None)),
		}))
	}
	/// What is not a plain setting there: ramps, curves, numbers kept in the output, texts behind pointers.
	fn special(&mut self, n: &At<'a>, id: &str, node: &mut Node, place: &str) {
		let def = defs::def(DefKind::Node, &node.kind).unwrap();
		let mut p = std::mem::take(&mut node.params);
		let mut set = |k: &str, v: Value| {
			if def.prop(k).is_some() {
				p.insert(k.into(), v);
			}
		};
		match node.kind.as_str() {
			"value" | "rgb" if id != "FunctionNodeInputColor" => {
				if let Some(v) = n.list("outputs").first().and_then(|s| self.held(s, None)) {
					set(if id == "ShaderNodeRGB" { "color" } else { "value" }, v);
				}
			}
			"normal" => {
				if let Some(v) = n.list("outputs").first().and_then(|s| self.held(s, None)) {
					set("direction", v);
				}
			}
			"input_vector" => {
				if n.i("storage>dimensions") == 4 {
					self.lost.add("a vector of four numbers keeps the first three".into(), place);
				}
				let v = if id == "FunctionNodeInputIntVector" { Vec3::new(n.i("storage>vector[0]") as f32, n.i("storage>vector[1]") as f32, n.i("storage>vector[2]") as f32) } else { v3(n, "storage>vector") };
				// two numbers leave what was there in the third
				set("value", Value::Vec3(if n.i("storage>dimensions") == 2 { v * Vec3::new(1.0, 1.0, 0.0) } else { v }));
			}
			"implicit_conversion" => set("data_type", Value::Str(kind_named(&n.str("storage>type_idname")).name().into())),
			"input_string" => set("value", Value::Str(n.str("storage>string"))),
			"mix" if id == "ShaderNodeMixRGB" => set("clamp", Value::Bool(n.i("custom2") & 2 != 0)),
			"tex_wave" => set("direction", Value::Str(rna::word(n, id, if rna::word(n, id, "wave_type") == "rings" { "rings_direction" } else { "bands_direction" }))),
			"geometry" => set("tangent", Value::Str("radial".into())),
			// files from before the Scale socket took the radius of the points
			"curve_to_mesh" => set("use_radius", Value::Bool(!n.list("inputs").iter().any(|s| s.str("identifier") == "Scale"))),
			"tangent" => set("around_box", Value::Bool(true)),
			"tex_sky" if matches!(rna::word(n, id, "sky_type").as_str(), "preetham" | "hosek_wilkie") => {
				let s = rna::table().get(id).and_then(|t| t.props.get("sun_direction")).and_then(|w| rna::read(n, w));
				if let Some(Got::Nums(d)) = s
					&& let [x, y, z] = d[..]
				{
					set("sun_elevation", Value::Float(z.atan2(x.hypot(y))));
					set("sun_rotation", Value::Float(x.atan2(y)));
				}
			}
			"output_material" | "output_world" | "output_light" => {
				// each renderer has its own active output
				if n.i("flag") & 64 == 0 || rna::word(n, id, "target") == "eevee" {
					set("active", Value::Bool(false));
				}
			}
			"normal_map" => set("flip_green", Value::Bool(rna::word(n, id, "convention") == "directx")),
			"switch" | "index_switch" | "menu_switch" if n.has("storage>input_type") || n.has("storage>data_type") => {
				if let Some(k) = socket_kind(if n.has("storage>input_type") { n.i("storage>input_type") } else { n.i("storage>data_type") }) {
					set("data_type", Value::Str(k.name().into()));
				}
			}
			"color_ramp" => {
				if let Some(b) = n.ptr("storage") {
					let l = (0..b.i("tot").clamp(0, 32)).filter_map(|i| b.part(&format!("data[{i}]"))).map(|c| Value::List([c.f("pos"), c.f("r"), c.f("g"), c.f("b"), c.f("a")].iter().map(|v| Value::Float(*v as f64)).collect())).collect();
					set("stops", Value::List(l));
					set("interpolation", Value::Str(match b.i("ipotype") { 1 => "ease", 2 => "b_spline", 3 => "cardinal", 4 => "constant", _ => "linear" }.into()));
					set("mode", Value::Str(match b.i("color_mode") { 1 => "hsv", 2 => "hsl", _ => "rgb" }.into()));
					set("hue", Value::Str(match b.i("ipotype_hue") { 1 => "far", 2 => "cw", 3 => "ccw", _ => "near" }.into()));
				}
			}
			"rgb_curves" | "vector_curves" | "float_curve" => {
				let names: &[&str] = match node.kind.as_str() { "rgb_curves" => &["red", "green", "blue", "combined"], "vector_curves" => &["x", "y", "z"], _ => &["curve"] };
				for (i, name) in names.iter().enumerate() {
					let Some(c) = n.ptr("storage").and_then(|s| s.part(&format!("cm[{i}]"))) else { continue };
					let l = c.array("curve").into_iter().take(c.i("totpoint").max(0) as usize).map(|q| {
						// vector handles make a corner
						let kind = match q.i("flag") { f if f & 2 != 0 => 1.0, f if f & 4 != 0 => 3.0, _ => 2.0 };
						Value::List(vec![Value::Float(q.f("x") as f64), Value::Float(q.f("y") as f64), Value::Float(kind)])
					}).collect::<Vec<_>>();
					// two points are a straight line whatever their handles
					let l = if l.len() == 2 { l.into_iter().map(|v| if let Value::List(v) = v { Value::List(v[..2].to_vec()) } else { v }).collect() } else { l };
					if l.len() > 1 {
						set(name, Value::List(l));
					}
				}
				// the float curve stays level there whatever this says (measured)
				set("extend", Value::Bool(n.i("storage>flag") & 16 != 0 && node.kind != "float_curve"));
			}
			_ => {}
		}
		node.params = p;
		// ---- hidden parts of old texture nodes
		if let Some(m) = n.part("storage>base.tex_mapping")
			&& (v3(&m, "loc") != Vec3::ZERO || v3(&m, "rot") != Vec3::ZERO || v3(&m, "size") != Vec3::ONE || (m.i("projx"), m.i("projy"), m.i("projz")) != (1, 2, 3))
		{
			self.lost.add("the texture mapping kept inside of a texture node has no place here; use a Mapping node".into(), place);
		}
		if let Some(m) = n.part("storage>base.color_mapping")
			&& ((m.f("bright"), m.f("contrast"), m.f("saturation"), m.f("blend_factor")) != (1.0, 1.0, 1.0, 0.0) || m.i("flag") & 1 != 0)
		{
			self.lost.add("the colour mapping kept inside of a texture node has no place here".into(), place);
		}
		if node.kind == "tex_image" || node.kind == "tex_environment" {
			if let Some(i) = n.ptr("id")
				&& matches!(rna::word(&i, "Image", "source").as_str(), "sequence" | "movie")
			{
				self.lost.add(format!("{} is a film; its first picture is used", i.id()), place);
			}
			if !node.params.get("image").is_some_and(|v| matches!(v, Value::Ref(r) if r.id::<Image>().is_some()))
				&& let Some(i) = n.ptr("id").filter(|i| i.name() == "Image").and_then(|i| self.image(&i))
			{
				node.params.insert("image".into(), Value::Ref(i.into()));
			}
		}
		if node.kind == "tex_ies" && rna::word(n, id, "mode") == "internal"
			&& let Some(t) = n.ptr("id")
		{
			let text: Vec<String> = t.list("lines").iter().map(|l| l.str("line")).collect();
			let (name, body) = (t.id(), text.join("\n"));
			let old = self.doc.texts.iter().find(|x| x.1.name == name && x.1.body == body).map(|x| x.0);
			let id = old.unwrap_or_else(|| self.doc.texts.add(r3d_core::Text { name, body, ..Default::default() }));
			node.params.insert("text".into(), Value::Ref(id.into()));
		}
	}
}

/// What their path tracer puts into an unlinked socket of a shader node where we do something else (measured, node by node).
fn habit(kind: &str, socket: &str) -> Option<Value> {
	Some(match (kind, socket) {
		(_, "Tangent") if kind != "bsdf_hair_principled" => Value::Str("radial".into()),
		("tex_white_noise", "Vector") => Value::Vec3(Vec3::ZERO),
		("tex_environment", "Vector") => Value::Str("position".into()),
		("tex_image" | "tex_sky" | "tex_ies", _) => return None,
		(k, "Vector") if k.starts_with("tex_") => Value::Str("generated".into()),
		_ => return None,
	})
}
/// Parts of a list a node keeps. The count stands beside it.
fn items<'a>(n: &At<'a>, at: &str) -> Vec<At<'a>> {
	let num = match at.strip_suffix("items_array") {
		Some(h) => format!("{h}items_num"),
		None => format!("{at}_num"),
	};
	n.array(&format!("storage>{at}")).into_iter().take(n.i(&format!("storage>{num}")).max(0) as usize).collect()
}
/// A node we have nothing for: all its sockets stay, so that its links do too.
fn missing<'a>(h: &mut Half<'a>, label: &str) -> Node {
	let mut n = graph::new_node("missing").unwrap();
	n.params.insert("label".into(), Value::Str(label.into()));
	for (param, l, out) in [("inputs", &h.inputs, false), ("outputs", &h.outputs, true)] {
		let mut used = FxHashSet::default();
		let mut v = Vec::new();
		for s in l.iter().filter(|s| s.i("flag") & OFF == 0 && s.str("idname") != "NodeSocketVirtual") {
			let name = unique(s.str("name"), &mut used);
			h.names.insert((out, s.str("identifier")), name.clone());
			v.push(Value::List(vec![Value::Str(name), Value::Str(kind_named(&s.str("idname")).name().into())]));
		}
		n.params.insert(param.into(), Value::List(v));
	}
	h.rule = None;
	n
}
/// Which of our sockets is which of theirs: what is known first, then by name. In old files the rest goes by order.
fn pair(theirs: &[At], ours: &[SocketDef], known: impl Fn(&str) -> Option<String>, old: bool) -> Vec<Option<usize>> {
	let mut used = vec![false; ours.len()];
	let off = |s: &At| s.i("flag") & OFF != 0;
	let mut out: Vec<Option<usize>> = vec![None; theirs.len()];
	for (i, s) in theirs.iter().enumerate().filter(|(_, s)| !off(s)) {
		if let Some(k) = known(&s.str("identifier")).and_then(|n| ours.iter().position(|o| o.name == n)) {
			used[k] = true;
			out[i] = Some(k);
		}
	}
	for pass in 0..2 {
		for (i, s) in theirs.iter().enumerate() {
			if off(s) || out[i].is_some() {
				continue;
			}
			let n = plain(&s.str(if pass == 0 { "name" } else { "identifier" }));
			if let Some(k) = ours.iter().enumerate().position(|(k, o)| !used[k] && plain(&o.name) == n) {
				used[k] = true;
				out[i] = Some(k);
			}
		}
	}
	if old {
		for (i, s) in theirs.iter().enumerate() {
			if off(s) || out[i].is_some() || s.str("idname") == "NodeSocketVirtual" {
				continue;
			}
			let kind = kind_named(&s.str("idname"));
			if let Some(k) = (0..ours.len()).find(|k| !used[*k] && ours[*k].kind == kind) {
				used[k] = true;
				out[i] = Some(k);
			}
		}
	}
	out
}
