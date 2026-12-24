//! `node.*`: adding, wiring, arranging and looking at nodes.
use super::*;
use crate::graph::BuildOptions;
use crate::shader::{self, Options};
use glam::Vec2;
use r3d_core::command::Drag;
use r3d_core::defs::{self, DefKind};
use r3d_core::{Link, Node, TreeKind};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Map;

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Which {
	/// Graph: `materials/Steel`, `worlds/World`, `lights/Key`, `node_groups/X`, `scene`, `objects/Cube/modifiers/Nodes`. Empty: material of the active object
	tree: String,
	/// Node names or patterns (`Noise*`). Empty: the selected nodes
	nodes: Vec<String>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Catalog {
	/// Words to look for in names, labels and descriptions
	query: String,
	/// texture, converter, color, vector, shader, geometry, mesh, curve, ...
	category: String,
	/// shader, geometry, compositor or texture; empty = all
	tree: String,
	/// Sockets, settings and their limits too; on by itself when few nodes match
	full: Option<bool>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Describe {
	/// Graph to describe; see node.add
	tree: String,
	/// Only these nodes
	nodes: Vec<String>,
	/// Describe a node kind instead of a graph
	kind: String,
	/// Values that are at their defaults too
	all: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Build {
	/// Graph to write; see node.add. A material or node group that does not exist is made
	tree: String,
	/// `{"n": "tex_noise", "b": ["bsdf_principled", {"Roughness": "@n.Fac", "Metallic": 1}], "o": ["output_material", {"Surface": "@b"}]}`. A node is its kind, `[kind, {settings and inputs}]` or `{kind, set, label, at, group, frame, mute}`. `@node.Socket` links, `$Name` takes an input of the group. The name of a node that is there, without a kind, changes that node
	nodes: Json,
	/// More links: `["a.Color -> b.Base Color"]`
	links: Json,
	/// Sockets of a group: `[{name, kind, default, min, max, desc, output}]`
	interface: Json,
	/// Throw away the present graph first
	clear: bool,
	/// Kind of a group that is made: shader, geometry, compositor
	kind: String,
	/// Arrange the new nodes
	layout: Option<bool>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Add {
	/// Graph: `materials/Steel`, `worlds/World`, `lights/Key`, `node_groups/X`, `scene`, `objects/Cube/modifiers/Nodes`. Empty: material of the active object
	tree: String,
	/// Kind of node; node.catalog lists them. `group` with `group` set calls a node group; `repeat`, `simulation`, `for_each` add both ends of a zone
	kind: String,
	/// Name of the new node
	name: String,
	/// Place on the canvas; without it next to what it is linked to
	at: Option<[f32; 2]>,
	/// Settings and inputs by name; `@node.Socket` links
	set: Map<String, Json>,
	/// Node group to call
	group: String,
	/// Link from this output: `Noise.Fac`, or `Noise` for the best one
	from: String,
	/// Link into this input: `Metal.Roughness`
	to: String,
	/// Output of the new node for `to`; empty = the best one
	output: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Delete {
	/// Graph; see node.add
	tree: String,
	/// Node names or patterns. Empty: the selected nodes
	nodes: Vec<String>,
	/// Join what came in with what went out
	reconnect: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Wire {
	/// Graph; see node.add
	tree: String,
	/// Output: `Noise.Fac`; `Noise` takes the best one. Empty (and no links): connect the selected nodes from left to right
	from: String,
	/// Input: `Metal.Roughness`; `Metal` takes the first that fits
	to: String,
	/// Several at once: `["a.Color -> b.Base Color"]`
	links: Vec<String>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Unwire {
	/// Graph; see node.add
	tree: String,
	/// Input to free: `Metal.Roughness`
	to: String,
	/// Output to free: `Noise.Fac`
	from: String,
	/// Single links: `["Noise.Fac -> Metal.Roughness"]`
	links: Vec<String>,
	/// Cut every link of these nodes
	nodes: Vec<String>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Copies {
	/// Graph; see node.add
	tree: String,
	/// Node names or patterns. Empty: the selected nodes
	nodes: Vec<String>,
	/// Where the copies go, from the originals
	offset: Option<[f32; 2]>,
	/// Keep the links that come into the copied nodes
	keep_inputs: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct SetNode {
	/// Graph; see node.add
	tree: String,
	/// One node (or a pattern)
	node: String,
	/// Settings and inputs by name; `@other.Socket` links, null clears
	set: Map<String, Json>,
	/// Several nodes at once: `{"Noise": {"Scale": 4}, "Metal": {"Roughness": 0.3}}`
	nodes: Map<String, Json>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Flag {
	/// Graph; see node.add
	tree: String,
	/// Node names or patterns. Empty: the selected nodes
	nodes: Vec<String>,
	/// On or off; without it the state turns round
	on: Option<bool>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Rename {
	/// Graph; see node.add
	tree: String,
	/// Node; empty = the selected one
	node: String,
	/// New name; animation and drivers follow
	name: Option<String>,
	/// Text shown in the header instead of the name
	label: Option<String>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Move {
	/// Graph; see node.add
	tree: String,
	/// Node names or patterns. Empty: the selected nodes
	nodes: Vec<String>,
	/// Move by this much; y points up
	offset: [f32; 2],
	/// Put the first node here and the others along with it
	to: Option<[f32; 2]>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Framed {
	/// Graph; see node.add
	tree: String,
	/// Node names or patterns. Empty: the selected nodes
	nodes: Vec<String>,
	/// Text of the frame
	label: String,
	/// An existing frame to put them into
	frame: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Insert {
	/// Graph; see node.add
	tree: String,
	/// Node that is there; empty = the selected one, unless `kind` is given
	node: String,
	/// Add a new node of this kind instead
	kind: String,
	/// The link to put it on, by the input it ends in: `Metal.Roughness`
	to: String,
	/// Settings of the node
	set: Map<String, Json>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Swap {
	/// Graph; see node.add
	tree: String,
	/// One node: its first two linked inputs change places. Two nodes: what hangs on their outputs. Empty: the selected
	nodes: Vec<String>,
	/// Two inputs of one node to swap by name
	inputs: Option<[String; 2]>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Switch {
	/// Graph; see node.add
	tree: String,
	/// Node names or patterns. Empty: the selected nodes
	nodes: Vec<String>,
	/// New kind; links and values stay where sockets match
	kind: String,
	/// Settings of the new node
	set: Map<String, Json>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Paste {
	/// Graph; see node.add
	tree: String,
	/// Middle of the pasted nodes; without it a little off the originals
	at: Option<[f32; 2]>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Align {
	/// Graph; see node.add
	tree: String,
	/// Node names or patterns. Empty: the selected nodes
	nodes: Vec<String>,
	/// left, right, center, top, bottom, middle; or spread_x, spread_y for equal gaps
	to: String,
	/// Gap for spread_x and spread_y; without it what there is gets shared out
	gap: Option<f32>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Select {
	/// Graph; see node.add
	tree: String,
	/// Node names or patterns
	nodes: Vec<String>,
	/// All nodes of this kind
	kind: String,
	/// set, add, remove, toggle
	mode: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct SelectAll {
	/// Graph; see node.add
	tree: String,
	/// select (default), deselect, invert, toggle
	action: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct SelectLinked {
	/// Graph; see node.add
	tree: String,
	/// from: what feeds the selection; to: what it feeds; both
	direction: String,
	/// Go on to the ends of the graph
	all: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct SelectGrouped {
	/// Graph; see node.add
	tree: String,
	/// kind, label, frame
	by: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Find {
	/// Text in the name, label or kind of a node
	query: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Tree {
	/// Graph; see node.add
	tree: String,
}

fn at(s: Vec2, p: Option<[f32; 2]>) -> Vec2 {
	p.map(Vec2::from).unwrap_or(s)
}
fn or<'a>(s: &'a str, d: &'a str) -> &'a str {
	if s.is_empty() { d } else { s }
}
fn tree_kind(s: &str) -> Result<TreeKind> {
	TreeKind::from_name(s).with_context(|| format!("'{s}' is not shader, geometry, compositor or texture"))
}
/// Kinds of nodes for a tree that fit some words, best first.
pub fn search(query: &str, tree: Option<TreeKind>) -> Vec<std::sync::Arc<defs::Def>> {
	let words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
	let mut l: Vec<(i32, std::sync::Arc<defs::Def>)> = defs::list(DefKind::Node)
		.into_iter()
		.filter(|d| tree.is_none_or(|t| d.trees.is_empty() || d.trees.contains(&t)))
		.filter_map(|d| {
			let (id, label, desc) = (d.id.to_lowercase(), d.label.to_lowercase(), d.desc.to_lowercase());
			let mut n = 0;
			for w in &words {
				n += if label == *w || id == *w {
					12
				} else if label.starts_with(w.as_str()) {
					8
				} else if label.split(' ').any(|x| x.starts_with(w.as_str())) {
					6
				} else if id.contains(w.as_str()) || label.contains(w.as_str()) {
					4
				} else if desc.contains(w.as_str()) || d.category == *w {
					1
				} else {
					return None;
				};
			}
			Some((n * 100 - label.len() as i32, d))
		})
		.collect();
	l.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.category.cmp(&b.1.category)).then(a.1.label.cmp(&b.1.label)));
	l.into_iter().map(|x| x.1).collect()
}

/// Settings through `assign`, naming nodes of the graph in links.
fn set(doc: &Document, t: &mut NodeTree, id: u32, v: &Map<String, Json>) -> Result<()> {
	graph::assign(doc, t, id, v, &FxHashMap::default())?;
	if v.keys().any(|k| t.node(id).and_then(|n| graph::def_of(&n.kind).ok()).is_some_and(|d| d.prop(k).is_some())) || v.contains_key("group") {
		prune(doc, t);
	}
	Ok(())
}
/// Join `from` to a node, choosing sockets that fit where none are named.
fn wire(doc: &Document, t: &mut NodeTree, from: (u32, String), to: (u32, String)) -> Result<(String, String)> {
	let ts = if to.1.is_empty() {
		let b = t.node(to.0).context("no such node")?;
		let a = t.node(from.0).context("no such node")?;
		let outs = graph::sockets(doc, t, a).outputs;
		let list: Vec<_> = if from.1.is_empty() { outs } else { vec![graph::output_of(doc, t, a, &from.1)?] };
		// the pair with equal kinds wins, then the first that converts
		let best = list.iter().filter_map(|o| graph::best_input(doc, t, b, o.kind).map(|i| (o, i))).min_by_key(|(o, i)| (o.kind != i.kind) as u8);
		let (o, i) = best.with_context(|| format!("no output of '{}' fits an input of '{}'", a.name, b.name))?;
		return graph::connect(doc, t, from.0, &o.name.clone(), to.0, &i.name);
	} else {
		to.1
	};
	graph::connect(doc, t, from.0, &from.1, to.0, &ts)
}
/// Take a node out; with `join` what fed it feeds what it fed.
fn remove(doc: &Document, t: &mut NodeTree, id: u32, join: bool) {
	if join && let Some(n) = t.node(id).cloned() {
		let s = graph::sockets(doc, t, &n);
		let links: Vec<Link> = t.links.iter().filter(|l| l.from == id).cloned().collect();
		for l in links {
			let Some(o) = s.outputs.iter().find(|o| o.name == l.from_socket) else { continue };
			let src = |f: &dyn Fn(SocketKind) -> bool| s.inputs.iter().filter(|i| f(i.kind)).find_map(|i| t.input_link(id, &i.name).cloned());
			if let Some(i) = src(&|k| k == o.kind).or_else(|| src(&|k| k.converts(o.kind))) {
				let _ = graph::connect(doc, t, i.from, &i.from_socket, l.to, &l.to_socket);
			}
		}
	}
	t.remove(id);
}
/// Put a node on the link that ends in an input.
fn insert(doc: &Document, t: &mut NodeTree, id: u32, to: (u32, String)) -> Result<()> {
	let b = t.node(to.0).unwrap();
	let i = graph::input_of(doc, t, b, &to.1)?;
	let old = t.input_link(to.0, &i.name).cloned().with_context(|| format!("nothing is linked to '{}'.{}", b.name, i.name))?;
	if old.from == id {
		bail!("the node is on this link already");
	}
	t.unlink(to.0, &i.name);
	wire(doc, t, (old.from, old.from_socket), (id, String::new()))?;
	graph::connect(doc, t, id, "", to.0, &i.name)?;
	Ok(())
}
/// Right-hand end of a chain in a zone's list: both ends of a zone for one word.
fn zone_pair(kind: &str) -> Option<(String, String)> {
	let base = kind.strip_suffix("_input").or_else(|| kind.strip_suffix("_output")).unwrap_or(kind);
	let (a, b) = (format!("{base}_input"), format!("{base}_output"));
	let zoned = |k: &str| defs::def(DefKind::Node, k).is_some_and(|d| d.prop("zone").is_some());
	(zoned(&a) && zoned(&b)).then_some((a, b))
}

/// Nodes copied with `node.copy`, with the project they came from for the names of what they use.
#[derive(Default)]
struct Clip {
	nodes: Vec<Node>,
	links: Vec<Link>,
	doc: Option<Document>,
}
/// References of a node of another project, by name; what is not here becomes empty.
fn rehome(doc: &Document, from: &Document, n: &mut Node) -> Vec<String> {
	let mut lost = Vec::new();
	let mut look = |r: DataRef| -> Option<DataRef> {
		let name = from.name_of(r)?;
		if doc.name_of(r) == Some(name) {
			return Some(r);
		}
		let new = doc.lookup(r.kind, name);
		if new.is_none() {
			lost.push(from.path_of(r));
		}
		new
	};
	for v in n.params.values_mut().chain(n.inputs.values_mut()) {
		if let Value::Ref(r) = *v {
			*v = look(r).map(Value::Ref).unwrap_or(Value::None);
		}
	}
	if n.group != Id::NONE {
		n.group = look(n.group.into()).and_then(|r| r.id()).unwrap_or(Id::NONE);
	}
	lost
}
/// Errors a graph gives when it is put to work.
fn trouble(doc: &Document, r: DataRef, t: &NodeTree) -> Vec<Json> {
	let mut out: Vec<Json> = graph::check(doc, t).into_iter().map(|(n, m)| json!({ "node": n, "problem": m })).collect();
	if t.kind == TreeKind::Shader && r.kind != DataKind::NodeGroup && !t.nodes.is_empty() {
		let o = Options::default();
		let p = match r.kind {
			DataKind::World => shader::compile_world(doc, t, o, false),
			DataKind::Light => shader::compile_light(doc, t, o, false),
			_ => shader::compile(doc, t, o, false),
		};
		out.extend(p.errors.iter().map(|e| json!({ "problem": e })));
	}
	out
}

pub fn register(r: &mut Registry) {
	// ---- looking
	r.add::<Catalog, _, _>("node.catalog", "Node Catalog", "Kinds of nodes that exist, with sockets, settings and help. Start here to learn what can be built.", |_, a| {
		let tree = if a.tree.is_empty() { None } else { Some(tree_kind(&a.tree)?) };
		let l: Vec<_> = search(&a.query, tree).into_iter().filter(|d| a.category.is_empty() || d.category == a.category).collect();
		let full = a.full.unwrap_or(l.len() <= 6);
		let doc = Document::default();
		Ok(if full {
			json!({ "nodes": l.iter().map(|d| graph::describe_def(&doc, d)).collect::<Vec<_>>() })
		} else {
			let mut by: std::collections::BTreeMap<&str, Vec<Json>> = Default::default();
			for d in &l {
				by.entry(d.category.as_str()).or_default().push(if d.desc.is_empty() { json!(d.id) } else { json!(format!("{}: {}", d.id, d.desc)) });
			}
			json!({ "count": l.len(), "nodes": by, "more": "give `query` or `category`, or `full`, for sockets and settings" })
		})
	})
	.no_undo();
	r.add::<Describe, _, _>("node.describe", "Describe Graph", "A graph as the compact JSON node.build reads, or a node kind with its sockets, settings and help.", |s, a| {
		if !a.kind.is_empty() {
			let d = graph::def_of(&a.kind)?;
			return Ok(graph::describe_def(&s.doc, &d));
		}
		let r = find_tree(&s.doc, &a.tree)?;
		let mut t = tree_of(&s.doc, r).unwrap().clone();
		if !a.nodes.is_empty() {
			let ids = pick(&t, &a.nodes)?;
			let all = graph::describe(&s.doc, &t, a.all);
			let only: Map<String, Json> = names(&t, &ids).into_iter().map(|n| (n.clone(), all["nodes"][&n].clone())).collect();
			return Ok(json!({ "path": s.doc.path_of(r), "nodes": only }));
		}
		t.nodes.retain(|n| !n.kind.is_empty());
		let mut j = graph::describe(&s.doc, &t, a.all);
		j["path"] = json!(s.doc.path_of(r));
		let p = trouble(&s.doc, r, &t);
		if !p.is_empty() {
			j["problems"] = json!(p);
		}
		Ok(j)
	})
	.no_undo();
	r.add::<NoParams, _, _>("node.trees", "List Graphs", "Every graph of the project with its number of nodes and what uses it.", |s, _| {
		let d = &s.doc;
		Ok(trees(d)
			.into_iter()
			.filter_map(|r| {
				let t = tree_of(d, r)?;
				(!t.nodes.is_empty() || r.kind == DataKind::NodeGroup).then(|| json!({ "path": d.path_of(r), "kind": format!("{:?}", t.kind).to_lowercase(), "nodes": t.nodes.len() }))
			})
			.collect::<Vec<_>>())
	})
	.no_undo();
	r.add::<Find, _, _>("node.find", "Find Node", "Look for nodes in every graph of the project.", |s, a| {
		let q = a.query.to_lowercase();
		let d = &s.doc;
		let mut out = Vec::new();
		for r in trees(d) {
			for n in tree_of(d, r).into_iter().flat_map(|t| &t.nodes) {
				if [&n.name, &n.label, &n.kind].iter().any(|x| x.to_lowercase().contains(&q)) {
					out.push(json!({ "tree": d.path_of(r), "node": n.name, "kind": n.kind }));
				}
			}
		}
		Ok(out)
	})
	.no_undo()
	.keys(&["node:Ctrl+F"])
	.menu("Node");
	r.add::<Tree, _, _>("node.check", "Check Graph", "Put a graph to work and report what is wrong with it.", |s, a| {
		let r = find_tree(&s.doc, &a.tree)?;
		let t = tree_of(&s.doc, r).unwrap();
		Ok(json!({ "path": s.doc.path_of(r), "problems": trouble(&s.doc, r, t) }))
	})
	.no_undo();

	// ---- making
	r.add::<Build, _, _>("node.build", "Build Graph", "Write a whole graph in one call from compact JSON. Everything is checked; nothing changes when something is wrong.", |s, a| {
		let mut new = None;
		if let Err(e) = find_tree(&s.doc, &a.tree) {
			// a material or group that is not there yet
			let p = a.tree.trim_matches('/');
			let segs = reflect::split(p);
			let (root, name) = match segs.as_slice() {
				[r, n] => (r.as_str(), n.as_str()),
				[n] if !a.kind.is_empty() => ("node_groups", n.as_str()),
				[n] if n != "world" && n != "scene" => ("materials", n.as_str()),
				_ => return Err(e),
			};
			new = Some(match root {
				"materials" => DataRef::from(s.doc.add(Material { name: name.into(), ..Default::default() })),
				"worlds" => s.doc.add(World { name: name.into(), ..Default::default() }).into(),
				"node_groups" => {
					let kind = tree_kind(or(&a.kind, "geometry"))?;
					s.doc.add(NodeGroup { name: name.into(), nodes: NodeTree::new(kind), ..Default::default() }).into()
				}
				_ => return Err(e),
			});
		}
		let path = new.map(|r| s.doc.path_of(r)).unwrap_or(a.tree);
		let spec = json!({ "nodes": a.nodes, "links": a.links, "interface": a.interface });
		let how = BuildOptions { clear: a.clear, layout: a.layout.unwrap_or(true) };
		// nodes are named that a material without nodes does not have yet: give it the usual ones
		if !a.clear && bare(s, &path).is_some_and(|r| graph::build(&s.doc, &mut tree_of(&s.doc, r).unwrap().clone(), &spec, how).is_err()) {
			super::view::start(s, find_tree(&s.doc, &path)?)?;
		}
		let (r, map) = edit(s, &path, |d, t| {
			let had = t.interface.clone();
			let m = graph::build(d, t, &spec, how)?;
			if had != t.interface {
				prune(d, t);
			}
			Ok(m)
		})?;
		let t = tree_of(&s.doc, r).unwrap();
		let mut nodes = Map::new();
		for (k, id) in &map {
			nodes.insert(k.clone(), json!(name(t, *id)));
		}
		let p = trouble(&s.doc, r, t);
		let mut j = json!({ "path": s.doc.path_of(r), "nodes": nodes });
		if !p.is_empty() {
			j["problems"] = json!(p);
		}
		Ok(j)
	});
	r.add::<Add, _, _>("node.add", "Add Node", "Add a node, set it up and link it in one go.", |s, a| {
		if a.kind.is_empty() && a.group.is_empty() {
			bail!("which kind? node.catalog lists them");
		}
		let (r, out) = edit(s, &a.tree, |d, t| {
			let from = if a.from.is_empty() { None } else { Some(end(t, &a.from)?) };
			let to = if a.to.is_empty() { None } else { Some(end(t, &a.to)?) };
			let place = |t: &NodeTree, id: u32| t.node(id).map(|n| n.location).unwrap_or_default();
			let sel: Vec<Vec2> = t.nodes.iter().filter(|n| n.selected).map(|n| n.location).collect();
			let spot = match (&from, &to) {
				(Some(f), Some(b)) => (place(t, f.0) + place(t, b.0)) * 0.5,
				(Some(f), None) => place(t, f.0) + Vec2::new(t.node(f.0).unwrap().width + 60.0, 0.0),
				(None, Some(b)) => place(t, b.0) - Vec2::new(220.0, 0.0),
				_ if !sel.is_empty() => sel.iter().sum::<Vec2>() / sel.len() as f32 + Vec2::new(40.0, -40.0),
				_ => Vec2::ZERO,
			};
			let spot = at(spot, a.at);
			if let Some((x, y)) = zone_pair(&a.kind) {
				let zone = free_zone(t);
				let i = graph::add(d, t, &x, "", spot)?;
				let o = graph::add(d, t, &y, "", spot + Vec2::new(360.0, 0.0))?;
				for id in [i, o] {
					t.node_mut(id).unwrap().params.insert("zone".into(), zone.as_str().into());
				}
				set(d, t, if graph::def_of(&y)?.prop("items").is_some() { o } else { i }, &a.set)?;
				for id in [i, o] {
					graph::fill_group(d, t, id);
				}
				select_only(t, &[i, o]);
				return Ok(json!({ "nodes": [brief(d, t, i), brief(d, t, o)] }));
			}
			let id = graph::add(d, t, or(&a.kind, "group"), &a.name, spot)?;
			let mut v = a.set.clone();
			if !a.group.is_empty() {
				v.insert("group".into(), json!(a.group));
				if a.name.is_empty() {
					let n = t.unique_name(&a.group);
					t.node_mut(id).unwrap().name = n;
				}
			}
			// settings decide which sockets there are
			set(d, t, id, &v)?;
			if let Some(f) = from {
				wire(d, t, f, (id, String::new()))?;
			}
			if let Some(b) = to {
				wire(d, t, (id, a.output.clone()), b)?;
			}
			select_only(t, &[id]);
			Ok(brief(d, t, id))
		})?;
		let mut out = out;
		out["path"] = json!(s.doc.path_of(r));
		Ok(out)
	})
	.keys(&["node:Shift+A"])
	.menu("Add");
	let delete = |s: &mut Session, a: Delete, join: bool| {
		edit(s, &a.tree, |d, t| {
			let ids = pick(t, &a.nodes)?;
			let l = names(t, &ids);
			ids.iter().for_each(|i| remove(d, t, *i, join));
			Ok(json!({ "deleted": l }))
		})
		.map(|x| x.1)
	};
	r.add::<Delete, _, _>("node.delete", "Delete", "Delete nodes with their links.", move |s, a| {
		let join = a.reconnect;
		delete(s, a, join)
	})
	.keys(&["node:X", "node:Delete"])
	.menu("Node");
	r.add::<Delete, _, _>("node.delete_reconnect", "Delete with Reconnect", "Delete nodes and join what came in with what went out.", move |s, a| delete(s, a, true)).keys(&["node:Ctrl+X"]).menu("Node");
	r.add::<Copies, _, _>("node.duplicate", "Duplicate", "Copy nodes inside a graph.", |s, a| duplicate(s, a, false)).keys(&["node:Shift+D"]).menu("Node").drag(Drag::Vector("offset"));
	r.add::<Copies, _, _>("node.duplicate_linked", "Duplicate with Inputs", "Copy nodes and keep the links that come into them.", |s, a| duplicate(s, a, true)).keys(&["node:Ctrl+Shift+D"]).menu("Node").drag(Drag::Vector("offset"));
	r.add::<Which, _, _>("node.copy", "Copy", "Copy nodes for pasting into any graph.", |s, a| {
		let r = find_tree(&s.doc, &a.tree)?;
		let t = tree_of(&s.doc, r).unwrap();
		let ids = pick(t, &a.nodes)?;
		let c = Clip { nodes: t.nodes.iter().filter(|n| ids.contains(&n.id)).cloned().collect(), links: t.links.iter().filter(|l| ids.contains(&l.from) && ids.contains(&l.to)).cloned().collect(), doc: Some(s.doc.clone()) };
		let n = c.nodes.len();
		s.set_ext(c);
		Ok(json!({ "copied": n }))
	})
	.no_undo()
	.keys(&["node:Ctrl+C"])
	.menu("Node");
	r.add::<Paste, _, _>("node.paste", "Paste", "Paste copied nodes. Images, groups and materials they use are found by name.", |s, a| {
		let c = s.ext_opt::<Clip>().filter(|c| !c.nodes.is_empty()).context("no nodes were copied")?;
		let (mut nodes, links, from) = (c.nodes.clone(), c.links.clone(), c.doc.clone().unwrap());
		let mut lost = Vec::new();
		for n in &mut nodes {
			lost.extend(rehome(&s.doc, &from, n));
		}
		let mid = nodes.iter().map(|n| n.location).sum::<Vec2>() / nodes.len() as f32;
		let (r, l) = edit(s, &a.tree, |d, t| {
			for n in &nodes {
				graph::fits(&*graph::def_of(&n.kind)?, t.kind)?;
			}
			let map = copy_nodes(t, &nodes, &links);
			let ids: Vec<u32> = nodes.iter().map(|n| map[&n.id]).collect();
			let by = a.at.map(|p| Vec2::from(p) - mid).unwrap_or(Vec2::new(40.0, -40.0));
			for i in &ids {
				t.node_mut(*i).unwrap().location += by;
			}
			prune(d, t);
			select_only(t, &ids);
			Ok(names(t, &ids))
		})?;
		let mut j = json!({ "path": s.doc.path_of(r), "nodes": l });
		if !lost.is_empty() {
			j["missing"] = json!(lost);
		}
		Ok(j)
	})
	.keys(&["node:Ctrl+V"])
	.menu("Node");

	// ---- links
	r.add::<Wire, _, _>("node.link", "Link", "Connect an output to an input. Kinds convert by themselves; loops are refused.", |s, a| {
		edit(s, &a.tree, |d, t| {
			let mut made = Vec::new();
			let mut pairs: Vec<((u32, String), (u32, String))> = Vec::new();
			for l in &a.links {
				let (x, y) = l.split_once("->").with_context(|| format!("'{l}': a link is 'node.Socket -> node.Socket'"))?;
				pairs.push((end(t, x)?, end(t, y)?));
			}
			if !a.from.is_empty() || !a.to.is_empty() {
				if a.from.is_empty() || a.to.is_empty() {
					bail!("give both `from` and `to`");
				}
				pairs.push((end(t, &a.from)?, end(t, &a.to)?));
			}
			if pairs.is_empty() {
				let mut l = pick(t, &[])?;
				if l.len() < 2 {
					bail!("select two nodes or more, or give `from` and `to`");
				}
				l.sort_by(|a, b| t.node(*a).unwrap().location.x.total_cmp(&t.node(*b).unwrap().location.x));
				pairs = l.windows(2).map(|w| ((w[0], String::new()), (w[1], String::new()))).collect();
			}
			for (x, y) in pairs {
				let (i, o) = (x.0, y.0);
				let (a, b) = wire(d, t, x, y)?;
				made.push(format!("{}.{a} -> {}.{b}", name(t, i), name(t, o)));
			}
			Ok(json!({ "links": made }))
		})
		.map(|x| x.1)
	})
	.keys(&["node:F"])
	.menu("Link");
	r.add::<Unwire, _, _>("node.unlink", "Unlink", "Cut links by input, by output, or all of some nodes.", |s, a| {
		edit(s, &a.tree, |d, t| {
			let n = t.links.len();
			for l in &a.links {
				let l = super::view::link(t, l)?;
				t.links.retain(|x| *x != l);
			}
			if !a.to.is_empty() {
				let (id, k) = end(t, &a.to)?;
				if k.is_empty() {
					t.links.retain(|l| l.to != id);
				} else {
					let k = graph::input_of(d, t, t.node(id).unwrap(), &k)?.name;
					t.unlink(id, &k);
				}
			}
			if !a.from.is_empty() {
				let (id, k) = end(t, &a.from)?;
				let k = if k.is_empty() { k } else { graph::output_of(d, t, t.node(id).unwrap(), &k)?.name };
				t.links.retain(|l| l.from != id || (!k.is_empty() && l.from_socket != k));
			}
			if !a.nodes.is_empty() || (a.to.is_empty() && a.from.is_empty() && a.links.is_empty()) {
				let ids = pick(t, &a.nodes)?;
				t.links.retain(|l| !ids.contains(&l.from) && !ids.contains(&l.to));
			}
			Ok(json!({ "cut": n - t.links.len() }))
		})
		.map(|x| x.1)
	})
	.menu("Link");
	r.add::<Insert, _, _>("node.insert", "Insert on Link", "Put a node into an existing link.", |s, a| {
		edit(s, &a.tree, |d, t| {
			let to = end(t, &a.to)?;
			if to.1.is_empty() {
				bail!("name the input the link ends in: 'Node.Socket'");
			}
			let b = t.node(to.0).unwrap().location;
			let id = if a.kind.is_empty() {
				let l = pick(t, &if a.node.is_empty() { vec![] } else { vec![a.node.clone()] })?;
				l[0]
			} else {
				let i = graph::input_of(d, t, t.node(to.0).unwrap(), &to.1)?.name;
				let f = t.input_link(to.0, &i).and_then(|l| t.node(l.from)).map(|n| n.location).unwrap_or(b);
				graph::add(d, t, &a.kind, "", (f + b) * 0.5)?
			};
			set(d, t, id, &a.set)?;
			insert(d, t, id, to)?;
			select_only(t, &[id]);
			Ok(brief(d, t, id))
		})
		.map(|x| x.1)
	})
	.menu("Link");
	r.add::<Swap, _, _>("node.swap", "Swap Links", "Exchange the first two linked inputs of a node, or the outgoing links of two nodes.", |s, a| {
		edit(s, &a.tree, |d, t| {
			let ids = pick(t, &a.nodes)?;
			match ids.as_slice() {
				[n] => {
					let node = t.node(*n).unwrap();
					let (x, y) = match &a.inputs {
						Some([x, y]) => (graph::input_of(d, t, node, x)?.name, graph::input_of(d, t, node, y)?.name),
						None => {
							let s = graph::sockets(d, t, node).inputs;
							let on: Vec<_> = s.iter().filter(|i| t.input_link(*n, &i.name).is_some()).collect();
							let first = on.first().context("nothing is linked to this node")?;
							let other = on.get(1).copied().or_else(|| s.iter().find(|i| i.name != first.name && i.kind == first.kind)).context("there is no second input of this kind")?;
							(first.name.clone(), other.name.clone())
						}
					};
					for l in t.links.iter_mut().filter(|l| l.to == *n) {
						if l.to_socket == x {
							l.to_socket = y.clone();
						} else if l.to_socket == y {
							l.to_socket = x.clone();
						}
					}
					let v = &mut t.node_mut(*n).unwrap().inputs;
					let (p, q) = (v.remove(&x), v.remove(&y));
					if let Some(p) = p {
						v.insert(y.clone(), p);
					}
					if let Some(q) = q {
						v.insert(x.clone(), q);
					}
				}
				[a, b] => {
					let old: Vec<Link> = t.links.iter().filter(|l| l.from == *a || l.from == *b).cloned().collect();
					t.links.retain(|l| l.from != *a && l.from != *b);
					for l in old {
						let to = if l.from == *a { *b } else { *a };
						if to == l.to {
							continue;
						}
						let n = t.node(to).unwrap();
						let o = graph::find_socket(&graph::sockets(d, t, n).outputs, &l.from_socket).map(|s| s.name.clone()).unwrap_or_default();
						graph::connect(d, t, to, &o, l.to, &l.to_socket)?;
					}
				}
				_ => bail!("this works on one node or two"),
			}
			Ok(json!({ "swapped": names(t, &ids) }))
		})
		.map(|x| x.1)
	})
	.keys(&["node:Alt+S"])
	.menu("Link");

	// ---- changing
	r.add::<SetNode, _, _>("node.set", "Set Node", "Set settings and inputs of nodes by name; `@node.Socket` as a value makes a link.", |s, a| {
		if let Some(r) = bare(s, &a.tree) {
			super::view::start(s, r)?;
		}
		edit(s, &a.tree, |d, t| {
			let mut done = Vec::new();
			let mut list: Vec<(String, Map<String, Json>)> = Vec::new();
			if !a.set.is_empty() {
				list.push((a.node.clone(), a.set.clone()));
			}
			for (k, v) in &a.nodes {
				list.push((k.clone(), v.as_object().with_context(|| format!("{k}: an object of settings and inputs"))?.clone()));
			}
			if list.is_empty() {
				bail!("nothing to set: give `set` or `nodes`");
			}
			for (n, v) in list {
				for id in pick(t, &if n.is_empty() { vec![] } else { vec![n] })? {
					set(d, t, id, &v)?;
					done.push(name(t, id).to_string());
				}
			}
			Ok(json!({ "nodes": done }))
		})
		.map(|x| x.1)
	});
	type Get = fn(&mut Node) -> &mut bool;
	let flag = |s: &mut Session, a: Flag, f: Get| {
		edit(s, &a.tree, |_, t| {
			let ids = pick(t, &a.nodes)?;
			let on = a.on.unwrap_or(!ids.iter().all(|i| *f(&mut t.node(*i).unwrap().clone())));
			for i in &ids {
				*f(t.node_mut(*i).unwrap()) = on;
			}
			Ok(json!({ "nodes": names(t, &ids), "on": on }))
		})
		.map(|x| x.1)
	};
	r.add::<Flag, _, _>("node.mute", "Mute", "Switch nodes off: they hand on what comes in.", move |s, a| flag(s, a, |n| &mut n.mute)).keys(&["node:M"]).menu("Node");
	r.add::<Flag, _, _>("node.collapse", "Hide", "Fold nodes up to their header.", move |s, a| flag(s, a, |n| &mut n.collapsed)).keys(&["node:H"]).menu("Node");
	r.add::<Rename, _, _>("node.rename", "Rename", "Give a node another name or a label; animation and drivers follow.", |s, a| {
		let mut was = (String::new(), String::new());
		let (r, _) = edit(s, &a.tree, |_, t| {
			let id = pick(t, &if a.node.is_empty() { vec![] } else { vec![a.node.clone()] })?[0];
			if let Some(l) = &a.label {
				t.node_mut(id).unwrap().label = l.clone();
			}
			if let Some(n) = a.name.as_ref().filter(|n| !n.is_empty() && **n != name(t, id)) {
				let new = t.unique_name(n);
				was = (name(t, id).into(), new.clone());
				t.node_mut(id).unwrap().name = new;
			} else {
				was = (name(t, id).into(), name(t, id).into());
			}
			Ok(())
		})?;
		if was.0 != was.1 {
			let root = if r.kind == DataKind::Scene { "compositor" } else { "nodes" };
			repath(&mut s.doc, r, &[root, &was.0], &[root, &was.1]);
		}
		Ok(json!({ "node": was.1 }))
	})
	.keys(&["node:F2"])
	.menu("Node");
	r.add::<Move, _, _>("node.move", "Move", "Move nodes on the canvas.", |s, a| {
		edit(s, &a.tree, |_, t| {
			let ids = pick(t, &a.nodes)?;
			let by = a.to.map(|p| Vec2::from(p) - t.node(ids[0]).unwrap().location).unwrap_or(a.offset.into());
			// a frame takes along what is in it
			let inside = |t: &NodeTree, mut id: u32| {
				for _ in 0..32 {
					let f = t.node(id).map(|n| n.frame).unwrap_or(0);
					if f == 0 {
						return false;
					}
					if ids.contains(&f) {
						return true;
					}
					id = f;
				}
				false
			};
			let all: Vec<u32> = t.nodes.iter().map(|n| n.id).filter(|i| ids.contains(i) || inside(t, *i)).collect();
			for i in all {
				t.node_mut(i).unwrap().location += by;
			}
			Ok(json!({ "nodes": names(t, &ids) }))
		})
		.map(|x| x.1)
	})
	.keys(&["node:G"])
	.menu("Node")
	.drag(Drag::Vector("offset"));
	r.add::<Framed, _, _>("node.frame", "Join in Frame", "Put nodes into a labelled box.", |s, a| {
		edit(s, &a.tree, |d, t| {
			let ids = pick(t, &a.nodes)?;
			let new = a.frame.is_empty();
			let f = if new {
				let top = ids.iter().map(|i| t.node(*i).unwrap().location).fold(Vec2::new(f32::MAX, f32::MIN), |a, b| Vec2::new(a.x.min(b.x), a.y.max(b.y)));
				let f = graph::add(d, t, "frame", "", top + Vec2::new(-30.0, 40.0))?;
				t.node_mut(f).unwrap().label = a.label.clone();
				f
			} else {
				graph::named(t, &a.frame)?
			};
			if t.node(f).unwrap().kind != "frame" || ids.contains(&f) {
				bail!("'{}' cannot hold these nodes", name(t, f));
			}
			for i in ids {
				t.node_mut(i).unwrap().frame = f;
			}
			if new {
				select_only(t, &[f]);
			}
			Ok(json!({ "frame": name(t, f) }))
		})
		.map(|x| x.1)
	})
	.keys(&["node:Ctrl+J"])
	.menu("Node");
	r.add::<Which, _, _>("node.unframe", "Remove from Frame", "Take nodes out of their frame.", |s, a| {
		edit(s, &a.tree, |_, t| {
			let ids = pick(t, &a.nodes)?;
			ids.iter().for_each(|i| t.node_mut(*i).unwrap().frame = 0);
			Ok(json!({ "nodes": names(t, &ids) }))
		})
		.map(|x| x.1)
	})
	.keys(&["node:Alt+P"])
	.menu("Node");
	r.add::<Switch, _, _>("node.switch_kind", "Switch Type", "Turn nodes into another kind and keep links and values where sockets match.", |s, a| {
		edit(s, &a.tree, |d, t| {
			let ids = pick(t, &a.nodes)?;
			for i in &ids {
				switch(d, t, *i, &a.kind)?;
				set(d, t, *i, &a.set)?;
			}
			Ok(json!({ "nodes": ids.iter().map(|i| brief(d, t, *i)).collect::<Vec<_>>() }))
		})
		.map(|x| x.1)
	})
	.keys(&["node:Shift+S"])
	.menu("Node");

	// ---- arranging
	r.add::<Which, _, _>("node.layout", "Arrange", "Lay nodes out in tidy columns. Nothing named or selected = the whole graph.", |s, a| {
		edit(s, &a.tree, |d, t| {
			let ids = if a.nodes.is_empty() { t.nodes.iter().filter(|n| n.selected).map(|n| n.id).collect() } else { pick(t, &a.nodes)? };
			graph::layout(d, t, if ids.len() < 2 { &[] } else { &ids });
			Ok(())
		})
		.map(|_| ())
	})
	.menu("Node");
	r.add::<Align, _, _>("node.align", "Align", "Line nodes up at an edge or their middles, or give them equal gaps.", |s, a| {
		edit(s, &a.tree, |d, t| {
			let ids = pick(t, &a.nodes)?;
			let mut b: Vec<(u32, Vec2, Vec2)> = ids.iter().map(|i| t.node(*i).unwrap()).map(|n| (n.id, n.location, Vec2::new(n.width, graph::height(d, t, n)))).collect();
			let min = b.iter().map(|n| Vec2::new(n.1.x, n.1.y - n.2.y)).fold(Vec2::splat(f32::MAX), Vec2::min);
			let max = b.iter().map(|n| Vec2::new(n.1.x + n.2.x, n.1.y)).fold(Vec2::splat(f32::MIN), Vec2::max);
			let mid = (min + max) * 0.5;
			let how = or(&a.to, "left");
			if let Some(ax) = ["spread_x", "spread_y"].iter().position(|x| *x == how) {
				b.sort_by(|p, q| if ax == 0 { p.1.x.total_cmp(&q.1.x) } else { q.1.y.total_cmp(&p.1.y) });
				let used: f32 = b.iter().map(|n| n.2[ax]).sum();
				let gap = a.gap.unwrap_or(((max - min)[ax] - used) / (b.len().max(2) - 1) as f32);
				let mut p = if ax == 0 { min.x } else { max.y };
				for n in &mut b {
					n.1[ax] = p;
					p += (n.2[ax] + gap) * if ax == 0 { 1.0 } else { -1.0 };
				}
			} else {
				for n in &mut b {
					match how {
						"left" => n.1.x = min.x,
						"right" => n.1.x = max.x - n.2.x,
						"center" => n.1.x = mid.x - n.2.x * 0.5,
						"top" => n.1.y = max.y,
						"bottom" => n.1.y = min.y + n.2.y,
						"middle" => n.1.y = mid.y + n.2.y * 0.5,
						x => bail!("'{x}' is not left, right, center, top, bottom, middle, spread_x or spread_y"),
					}
				}
			}
			for n in b {
				t.node_mut(n.0).unwrap().location = n.1;
			}
			Ok(())
		})
		.map(|_| ())
	})
	.menu("Node/Align");

	// ---- choosing
	r.add::<Select, _, _>("node.select", "Select", "Choose nodes by name, pattern or kind.", |s, a| {
		edit(s, &a.tree, |_, t| {
			let mut ids = if a.nodes.is_empty() { Vec::new() } else { pick(t, &a.nodes)? };
			if !a.kind.is_empty() {
				ids.extend(t.nodes.iter().filter(|n| n.kind == a.kind).map(|n| n.id));
			}
			let mode = or(&a.mode, "set").to_string();
			if !["set", "add", "remove", "toggle"].contains(&mode.as_str()) {
				bail!("'{mode}' is not set, add, remove or toggle");
			}
			for n in &mut t.nodes {
				let hit = ids.contains(&n.id);
				n.selected = match mode.as_str() {
					"add" => n.selected || hit,
					"remove" => n.selected && !hit,
					"toggle" => n.selected ^ hit,
					_ => hit,
				};
			}
			Ok(json!({ "selected": t.nodes.iter().filter(|n| n.selected).map(|n| &n.name).collect::<Vec<_>>() }))
		})
		.map(|x| x.1)
	});
	r.add::<SelectAll, _, _>("node.select_all", "Select All", "Select all nodes, none, or turn the selection round.", |s, a| {
		edit(s, &a.tree, |_, t| {
			let all = t.nodes.iter().all(|n| n.selected);
			for n in &mut t.nodes {
				n.selected = match or(&a.action, "select") {
					"select" => true,
					"deselect" => false,
					"invert" => !n.selected,
					_ => !all,
				};
			}
			Ok(())
		})
		.map(|_| ())
	})
	.keys(&["node:A"])
	.menu("Select");
	r.add::<SelectLinked, _, _>("node.select_linked", "Select Linked", "Go on with the selection along the links.", |s, a| {
		edit(s, &a.tree, |_, t| {
			let (from, to) = match or(&a.direction, "from") {
				"to" => (false, true),
				"both" => (true, true),
				_ => (true, false),
			};
			let mut on: Vec<u32> = t.nodes.iter().filter(|n| n.selected).map(|n| n.id).collect();
			let mut edge = on.clone();
			while !edge.is_empty() {
				let next: Vec<u32> = t.links.iter().flat_map(|l| [(from && edge.contains(&l.to)).then_some(l.from), (to && edge.contains(&l.from)).then_some(l.to)]).flatten().filter(|i| !on.contains(i)).collect();
				on.extend(&next);
				edge = if a.all { next } else { Vec::new() };
			}
			select_only(t, &on);
			Ok(json!({ "selected": names(t, &on) }))
		})
		.map(|x| x.1)
	})
	.keys(&["node:L"])
	.menu("Select");
	r.add::<SelectGrouped, _, _>("node.select_grouped", "Select Grouped", "Select nodes like the selected ones: same kind, label or frame.", |s, a| {
		edit(s, &a.tree, |_, t| {
			let by = |n: &Node| match a.by.as_str() {
				"label" => n.label.clone(),
				"frame" => n.frame.to_string(),
				_ => n.kind.clone(),
			};
			let keys: Vec<String> = t.nodes.iter().filter(|n| n.selected).map(by).collect();
			let ids: Vec<u32> = t.nodes.iter().filter(|n| keys.contains(&by(n))).map(|n| n.id).collect();
			select_only(t, &ids);
			Ok(json!({ "selected": names(t, &ids) }))
		})
		.map(|x| x.1)
	})
	.keys(&["node:Shift+G"])
	.menu("Select");
}

use r3d_core::command::NoParams;

fn duplicate(s: &mut Session, a: Copies, keep: bool) -> Result<Json> {
	edit(s, &a.tree, |_, t| {
		let ids = pick(t, &a.nodes)?;
		let nodes: Vec<Node> = t.nodes.iter().filter(|n| ids.contains(&n.id)).cloned().collect();
		let links = t.links.clone();
		let map = copy_nodes(t, &nodes, &links);
		if keep || a.keep_inputs {
			for l in links.iter().filter(|l| map.contains_key(&l.to) && !map.contains_key(&l.from)) {
				t.links.push(Link { to: map[&l.to], ..l.clone() });
			}
		}
		let by = at(Vec2::new(40.0, -40.0), a.offset);
		let new: Vec<u32> = ids.iter().map(|i| map[i]).collect();
		for i in &new {
			t.node_mut(*i).unwrap().location += by;
		}
		select_only(t, &new);
		Ok(json!({ "nodes": names(t, &new) }))
	})
	.map(|x| x.1)
}
/// Another kind for a node that keeps its place, links and values.
fn switch(d: &Document, t: &mut NodeTree, id: u32, kind: &str) -> Result<()> {
	let def = graph::def_of(kind)?;
	graph::fits(&def, t.kind)?;
	let old = t.node(id).unwrap().clone();
	let was = graph::sockets(d, t, &old);
	let mut n = graph::new_node(kind)?;
	let odef = graph::def_of(&old.kind)?;
	for (k, v) in &old.params {
		// the same setting with the same choices
		if let (Some(p), Some(q)) = (def.prop(k), odef.prop(k))
			&& (p.options.is_empty() || p.options.iter().any(|o| v.as_str() == Some(&o.0)))
			&& p.default.cast_like(&q.default).is_some()
		{
			n.params.insert(k.clone(), v.clone());
		}
	}
	(n.id, n.location, n.width, n.frame, n.collapsed, n.mute, n.selected) = (id, old.location, old.width, old.frame, old.collapsed, old.mute, old.selected);
	n.label = old.label.clone();
	n.name = if old.name.starts_with(&odef.label) { def.label.clone() } else { old.name.clone() };
	n.group = old.group;
	let links: Vec<Link> = t.links.iter().filter(|l| l.to == id || l.from == id).cloned().collect();
	t.links.retain(|l| l.to != id && l.from != id);
	*t.node_mut(id).unwrap() = Node { name: String::new(), ..n.clone() };
	n.name = t.unique_name(&n.name);
	*t.node_mut(id).unwrap() = n;
	graph::fill_group(d, t, id);
	let now = graph::sockets(d, t, t.node(id).unwrap());
	let mut used: Vec<String> = Vec::new();
	let mut find = |list: &[r3d_core::defs::SocketDef], s: &r3d_core::defs::SocketDef, out: bool| -> Option<r3d_core::defs::SocketDef> {
		let tag = |x: &str| format!("{out}{x}");
		let fits = |x: &r3d_core::defs::SocketDef| if out { s.kind == x.kind || x.kind.converts(s.kind) } else { s.kind == x.kind || s.kind.converts(x.kind) };
		let r = graph::find_socket(list, &s.name).filter(|x| fits(x)).or_else(|| list.iter().find(|x| x.kind == s.kind && !used.contains(&tag(&x.name)))).or_else(|| list.iter().find(|x| fits(x) && !used.contains(&tag(&x.name))))?;
		used.push(tag(&r.name));
		Some(r.clone())
	};
	for s in &was.inputs {
		let ins: Vec<&Link> = links.iter().filter(|l| l.to == id && l.to_socket == s.name).collect();
		let value = old.inputs.get(&s.name).filter(|v| **v != s.default);
		if ins.is_empty() && value.is_none() {
			continue;
		}
		let Some(to) = find(&now.inputs, s, false) else { continue };
		if let Some(v) = value.and_then(|v| turn_value(v, s.kind, to.kind)) {
			t.node_mut(id).unwrap().inputs.insert(to.name.clone(), v);
		}
		for l in ins {
			let _ = graph::connect(d, t, l.from, &l.from_socket, id, &to.name);
		}
	}
	for s in &was.outputs {
		let outs: Vec<&Link> = links.iter().filter(|l| l.from == id && l.from_socket == s.name).collect();
		if outs.is_empty() {
			continue;
		}
		if let Some(o) = find(&now.outputs, s, true) {
			for l in outs {
				let _ = graph::connect(d, t, id, &o.name, l.to, &l.to_socket);
			}
		}
	}
	Ok(())
}
