//! `node.*`: what people do on the canvas - turning and spreading, hiding sockets, bends in links, looking at a node, lists of items.
use super::*;
use crate::field;
use glam::{Mat2, Vec2};
use r3d_core::defs::{self, DefKind};
use r3d_core::{Link, Node, TreeKind};
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Turn {
	/// Graph; see node.add
	tree: String,
	/// Node names or patterns. Empty: the selected nodes
	nodes: Vec<String>,
	/// Radians against the clock, round the middle of the nodes; the nodes themselves stay upright
	angle: f32,
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Spread {
	/// Graph; see node.add
	tree: String,
	/// Node names or patterns. Empty: the selected nodes
	nodes: Vec<String>,
	/// Distances from the middle of the nodes, across and up
	scale: [f32; 2],
}
impl Default for Spread {
	fn default() -> Self {
		Spread { tree: String::new(), nodes: Vec::new(), scale: [1.0; 2] }
	}
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Hide {
	/// Graph; see node.add
	tree: String,
	/// Node names or patterns. Empty: the selected nodes
	nodes: Vec<String>,
	/// Hide these sockets: `Roughness`, outputs with `>` in front: `>Alpha`. Empty: all that nothing is plugged into, or show them again
	sockets: Vec<String>,
	/// Hide or show; without it the state turns round
	on: Option<bool>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Expose {
	/// Graph; see node.add
	tree: String,
	/// Node; empty = the selected one
	node: String,
	/// Settings by name: `mode`
	settings: Vec<String>,
	/// With or without a socket; without this the state turns round
	on: Option<bool>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Here {
	/// Graph; see node.add
	tree: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Bend {
	/// Graph; see node.add
	tree: String,
	/// Links to bend: `["Noise.Fac -> Metal.Roughness"]`. Those from one output share the bend
	links: Vec<String>,
	/// Place of the bend; without it half way
	at: Option<[f32; 2]>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Preview {
	/// Graph; see node.add
	tree: String,
	/// Node to look at; empty = the selected one. `Group/Noise` looks into a group
	node: String,
	/// Its output; empty = the first, then the next each time
	output: String,
	/// Back to the normal look
	off: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct ItemAdd {
	/// Graph; see node.add
	tree: String,
	/// Node with a list: a zone, capture_attribute, menu_switch, index_switch, format_string. Empty = the selected one
	node: String,
	/// Which list: items; for_each has inputs, items and generated. Empty = the one its empty socket stands for
	list: String,
	/// Name of the new item
	name: String,
	/// float, int, bool, vector, color, rotation, matrix, string, geometry, object, collection, material, image
	kind: String,
	/// Take name and kind from this output and plug it in: `Noise.Fac`
	from: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct ItemSet {
	/// Graph; see node.add
	tree: String,
	/// Node with a list; empty = the selected one
	node: String,
	/// Which list; see node.item_add
	list: String,
	/// Item by name
	item: String,
	/// New name; links and animation follow
	rename: Option<String>,
	/// New kind
	kind: Option<String>,
	/// New place in the list
	to: Option<usize>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct ItemRemove {
	/// Graph; see node.add
	tree: String,
	/// Node with a list; empty = the selected one
	node: String,
	/// Which list; see node.item_add
	list: String,
	/// Item by name
	item: String,
}

/// Places of nodes seen from the middle of all of them.
fn about(s: &mut Session, tree: &str, nodes: &[String], f: impl Fn(Vec2) -> Vec2) -> Result<Json> {
	edit(s, tree, |d, t| {
		let ids: Vec<u32> = pick(t, nodes)?.into_iter().filter(|i| t.node(*i).unwrap().kind != "frame").collect();
		let mid = |n: &Node| n.location + Vec2::new(n.width, -graph::height(d, t, n)) * 0.5;
		let l: Vec<(u32, Vec2)> = ids.iter().map(|i| (*i, mid(t.node(*i).unwrap()))).collect();
		let c = l.iter().map(|x| x.1).sum::<Vec2>() / l.len().max(1) as f32;
		for (i, m) in l {
			t.node_mut(i).unwrap().location += f(m - c) - (m - c);
		}
		Ok(json!({ "nodes": names(t, &ids) }))
	})
	.map(|x| x.1)
}
/// The one node a command works on.
fn one(t: &NodeTree, node: &str) -> Result<u32> {
	Ok(pick(t, &if node.is_empty() { vec![] } else { vec![node.into()] })?[0])
}
pub(super) fn link(t: &NodeTree, s: &str) -> Result<Link> {
	let (a, b) = s.split_once("->").with_context(|| format!("'{s}': a link is 'node.Socket -> node.Socket'"))?;
	let ((from, x), (to, y)) = (end(t, a)?, end(t, b)?);
	let same = |a: &str, b: &str| b.is_empty() || a == b;
	t.links.iter().find(|l| l.from == from && l.to == to && same(&l.from_socket, &x) && same(&l.to_socket, &y)).cloned().with_context(|| format!("there is no link '{s}'"))
}
/// The node that keeps a list, and which one. Zones keep theirs at the end.
fn list_of(t: &NodeTree, id: u32, list: &str) -> Result<(u32, String)> {
	let n = t.node(id).unwrap();
	let (e, l) = graph::growing(t, n).with_context(|| format!("'{}' has no list of items", n.name))?;
	let l = if list.is_empty() { l } else { list };
	if l != "count" && !graph::def_of(&e.kind)?.props.iter().any(|p| p.name == l && matches!(p.default, Value::List(_))) {
		bail!("'{}' has no list '{l}'", e.name);
	}
	Ok((e.id, l.into()))
}
fn items_of(t: &NodeTree, id: u32, list: &str) -> Vec<(String, SocketKind)> {
	let n = t.node(id).unwrap();
	graph::def_of(&n.kind).map(|d| field::items(&d.get(&n.params, list))).unwrap_or_default()
}
fn put_items(t: &mut NodeTree, id: u32, list: &str, l: &[(String, SocketKind)]) {
	let plain = t.node(id).unwrap().kind == "menu_switch";
	let v = l.iter().map(|(n, k)| if plain { n.as_str().into() } else { Value::List(vec![n.as_str().into(), k.name().into()]) }).collect();
	t.node_mut(id).unwrap().params.insert(list.into(), Value::List(v));
}
/// Both ends of the zone a node belongs to, or the node alone.
fn ends(t: &NodeTree, id: u32) -> Vec<u32> {
	let n = t.node(id).unwrap();
	let z = n.params.get("zone").and_then(Value::as_str);
	match z {
		Some(z) => t.nodes.iter().filter(|m| m.params.get("zone").and_then(Value::as_str) == Some(z)).map(|m| m.id).collect(),
		None => vec![id],
	}
}
/// A name no socket of these nodes has.
fn fresh(d: &Document, t: &NodeTree, ids: &[u32], want: &str) -> String {
	let used: Vec<String> = ids
		.iter()
		.flat_map(|i| {
			let s = graph::sockets(d, t, t.node(*i).unwrap());
			s.inputs.into_iter().chain(s.outputs).map(|s| s.name)
		})
		.collect();
	let want = if want.is_empty() { "Item" } else { want };
	std::iter::once(want.to_string()).chain((1..).map(|i| format!("{want}.{i:03}"))).find(|n| !used.contains(n)).unwrap()
}

#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct NewWorld {
	/// Name of the world
	name: String,
	/// With nodes to begin with
	nodes: bool,
	/// The scene uses it at once
	assign: bool,
}
impl Default for NewWorld {
	fn default() -> Self {
		NewWorld { name: String::new(), nodes: true, assign: true }
	}
}

pub(super) fn register(r: &mut Registry) {
	r.add::<Turn, _, _>("node.rotate", "Rotate", "Turn the arrangement of nodes round its middle.", |s, a| about(s, &a.tree, &a.nodes, |p| Mat2::from_angle(a.angle) * p)).keys(&["node:R"]).menu("Node");
	r.add::<Spread, _, _>("node.scale", "Scale", "Move nodes apart or together, from their middle.", |s, a| about(s, &a.tree, &a.nodes, |p| p * Vec2::from(a.scale))).keys(&["node:S"]).menu("Node");
	r.add::<Hide, _, _>("node.hide_sockets", "Hide Unused Sockets", "Leave out sockets nothing is plugged into, or show them again. Only what is seen changes.", |s, a| {
		edit(s, &a.tree, |d, t| {
			let ids = pick(t, &a.nodes)?;
			let on = a.on.unwrap_or(if a.sockets.is_empty() { ids.iter().all(|i| t.node(*i).unwrap().hidden.is_empty()) } else { ids.iter().any(|i| a.sockets.iter().any(|k| !t.node(*i).unwrap().hidden.contains(k))) });
			for i in &ids {
				let s = graph::sockets(d, t, t.node(*i).unwrap());
				let l: Vec<String> = if a.sockets.is_empty() {
					let free = |o: bool, k: &str| !t.links.iter().any(|l| if o { l.from == *i && l.from_socket == k } else { l.to == *i && l.to_socket == k });
					let ins = s.inputs.iter().filter(|x| free(false, &x.name)).map(|x| x.name.clone());
					ins.chain(s.outputs.iter().filter(|x| free(true, &x.name)).map(|x| format!(">{}", x.name))).collect()
				} else {
					a.sockets.clone()
				};
				let h = &mut t.node_mut(*i).unwrap().hidden;
				h.retain(|x| !l.contains(x) && (on || !a.sockets.is_empty()));
				if on {
					h.extend(l);
				}
			}
			Ok(json!({ "nodes": names(t, &ids), "hidden": on }))
		})
		.map(|x| x.1)
	})
	.keys(&["node:Ctrl+H"])
	.menu("Node");
	r.add::<Expose, _, _>("node.expose", "Setting as Socket", "Give settings of a node a socket, so that something plugged in decides, for example a menu of the group.", |s, a| {
		edit(s, &a.tree, |_, t| {
			if t.kind == TreeKind::Shader {
				bail!("shaders are fixed before they run: their settings cannot come from a socket");
			}
			let id = one(t, &a.node)?;
			let d = graph::def_of(&t.node(id).unwrap().kind)?;
			for k in &a.settings {
				let p = d.prop(k).with_context(|| format!("'{}' has no setting '{k}'; it has {}", d.id, d.props.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")))?;
				if matches!(p.default, Value::List(_)) || ["data_type", "zone", "count"].contains(&k.as_str()) {
					bail!("the sockets of the node depend on '{k}', so it cannot be one itself");
				}
				let e = &mut t.node_mut(id).unwrap().exposed;
				let had = e.contains(k);
				if a.on.unwrap_or(!had) != had {
					if had { e.retain(|x| x != k) } else { e.push(k.clone()) }
				}
				if !t.node(id).unwrap().exposed.contains(k) {
					t.unlink(id, k);
				}
			}
			Ok(json!({ "node": t.node(id).unwrap().name, "sockets": t.node(id).unwrap().exposed }))
		})
		.map(|x| x.1)
	})
	.menu("Node");
	r.add::<Here, _, _>("node.select_linked_to", "Select Linked To", "Select what the selected nodes feed.", |s, a| s.quiet("node.select_linked", json!({ "tree": a.tree, "direction": "to" }))).keys(&["node:Shift+L"]).menu("Select");
	r.add::<Bend, _, _>("node.reroute", "Add Reroute", "Bend links at a point.", |s, a| {
		edit(s, &a.tree, |d, t| {
			let l = a.links.iter().map(|l| link(t, l)).collect::<Result<Vec<_>>>()?;
			if l.is_empty() {
				bail!("name the links to bend");
			}
			let mut made: Vec<(u32, String, u32)> = Vec::new();
			for l in l {
				let known = made.iter().find(|m| m.0 == l.from && m.1 == l.from_socket).map(|m| m.2);
				let b = match known {
					Some(b) => b,
					None => {
						let (p, q) = (t.node(l.from).unwrap(), t.node(l.to).unwrap());
						let at = a.at.map(Vec2::from).unwrap_or((p.location + Vec2::new(p.width, -30.0) + q.location - Vec2::Y * 30.0) * 0.5) - Vec2::new(8.0, 8.0) - Vec2::Y * made.len() as f32 * 20.0;
						let b = graph::add(d, t, "reroute", "", at + Vec2::Y * 16.0)?;
						let (f, both) = (t.node(b).unwrap().id, if p_frame(t, l.from) == p_frame(t, l.to) { p_frame(t, l.from) } else { 0 });
						t.node_mut(f).unwrap().frame = both;
						graph::connect(d, t, l.from, &l.from_socket, b, "Input")?;
						made.push((l.from, l.from_socket.clone(), b));
						b
					}
				};
				// in its place, so that the order of a socket with many links stays
				if let Some(x) = t.links.iter_mut().find(|x| **x == l) {
					(x.from, x.from_socket) = (b, "Output".into());
				}
			}
			let ids: Vec<u32> = made.iter().map(|m| m.2).collect();
			select_only(t, &ids);
			Ok(json!({ "nodes": names(t, &ids) }))
		})
		.map(|x| x.1)
	})
	.menu("Link");
	r.add::<Preview, _, _>("node.preview", "Preview Node", "Look at one output instead of the whole result: a surface glows in its colours, geometry is shown in the viewport. Mute or delete the viewer to go back.", preview).menu("Node");

	// ---- lists that become sockets
	r.add::<ItemAdd, _, _>("node.item_add", "Add Item", "Give a zone, a capture or a switch another item, on request made from an output and plugged into it.", |s, a| {
		edit(s, &a.tree, |d, t| {
			let id = one(t, &a.node)?;
			let (e, list) = list_of(t, id, &a.list)?;
			let from = if a.from.is_empty() {
				None
			} else {
				let (f, k) = end(t, &a.from)?;
				let n = t.node(f).unwrap();
				let o = if k.is_empty() { graph::sockets(d, t, n).outputs.into_iter().next().context("this node has no output")? } else { graph::output_of(d, t, n, &k)? };
				Some((f, o))
			};
			let kind = match (&from, a.kind.as_str()) {
				(Some((_, o)), "") => o.kind,
				(_, k) => SocketKind::from_name(or(k, "float")).with_context(|| format!("no socket kind '{k}'"))?,
			};
			let name = if list == "count" {
				let c = graph::def_of("index_switch")?.get(&t.node(e).unwrap().params, "count").as_i64().unwrap_or(2);
				t.node_mut(e).unwrap().params.insert("count".into(), Value::Int(c + 1));
				c.to_string()
			} else {
				let name = fresh(d, t, &ends(t, e), if a.name.is_empty() { from.as_ref().map_or("", |f| &f.1.name) } else { &a.name });
				let mut l = items_of(t, e, &list);
				l.push((name.clone(), kind));
				put_items(t, e, &list, &l);
				name
			};
			if let Some((f, o)) = from {
				graph::connect(d, t, f, &o.name, id, &name)?;
			}
			Ok(json!({ "node": super::name(t, e), "list": list, "item": name }))
		})
		.map(|x| x.1)
	})
	.menu("Node/Items");
	r.add::<ItemRemove, _, _>("node.item_remove", "Remove Item", "Take an item off a list with everything plugged into it.", |s, a| {
		edit(s, &a.tree, |d, t| {
			let (e, list) = list_of(t, one(t, &a.node)?, &a.list)?;
			if list == "count" {
				let c = graph::def_of("index_switch")?.get(&t.node(e).unwrap().params, "count").as_i64().unwrap_or(2);
				let gone: i64 = a.item.parse().context("items of this node are numbers")?;
				if c < 2 || gone >= c {
					bail!("there is no item '{}' to take away", a.item);
				}
				t.links.retain(|l| l.to != e || l.to_socket != a.item);
				// those behind it move up
				for i in gone + 1..c {
					t.links.iter_mut().filter(|l| l.to == e && l.to_socket == i.to_string()).for_each(|l| l.to_socket = (i - 1).to_string());
					let n = t.node_mut(e).unwrap();
					match n.inputs.remove(&i.to_string()) {
						Some(v) => n.inputs.insert((i - 1).to_string(), v),
						None => n.inputs.remove(&(i - 1).to_string()),
					};
				}
				t.node_mut(e).unwrap().params.insert("count".into(), Value::Int(c - 1));
			} else {
				let mut l = items_of(t, e, &list);
				let n = l.len();
				l.retain(|i| i.0 != a.item);
				if l.len() == n {
					bail!("there is no item '{}'", a.item);
				}
				put_items(t, e, &list, &l);
				for i in ends(t, e) {
					t.node_mut(i).unwrap().inputs.remove(&a.item);
				}
			}
			prune(d, t);
			Ok(json!({ "node": super::name(t, e) }))
		})
		.map(|x| x.1)
	})
	.menu("Node/Items");
	r.add::<ItemSet, _, _>("node.item_set", "Edit Item", "Rename an item of a list, change its kind or its place.", |s, a| {
		let mut paths: Vec<(String, String, String)> = Vec::new();
		let (r, out) = edit(s, &a.tree, |d, t| {
			let (e, list) = list_of(t, one(t, &a.node)?, &a.list)?;
			let mut l = items_of(t, e, &list);
			let at = l.iter().position(|i| i.0 == a.item).with_context(|| format!("there is no item '{}'", a.item))?;
			if let Some(k) = &a.kind {
				l[at].1 = SocketKind::from_name(k).with_context(|| format!("no socket kind '{k}'"))?;
			}
			let both = ends(t, e);
			let mut name = a.item.clone();
			if let Some(n) = a.rename.as_ref().filter(|n| !n.is_empty() && **n != a.item) {
				name = fresh(d, t, &both, n);
				l[at].0 = name.clone();
				for x in &mut t.links {
					if both.contains(&x.to) && x.to_socket == a.item {
						x.to_socket = name.clone();
					}
					if both.contains(&x.from) && x.from_socket == a.item {
						x.from_socket = name.clone();
					}
				}
				for i in &both {
					let n = t.node_mut(*i).unwrap();
					if let Some(v) = n.inputs.remove(&a.item) {
						n.inputs.insert(name.clone(), v);
						paths.push((n.name.clone(), a.item.clone(), name.clone()));
					}
				}
			}
			if let Some(k) = a.kind.as_ref().and_then(|k| SocketKind::from_name(k)) {
				let was = items_of(t, e, &list).get(at).map(|i| i.1).unwrap_or_default();
				for i in &both {
					let n = t.node_mut(*i).unwrap();
					if let Some(v) = n.inputs.remove(&name).and_then(|v| turn_value(&v, was, k)) {
						n.inputs.insert(name.clone(), v);
					}
				}
			}
			if let Some(to) = a.to {
				let x = l.remove(at);
				l.insert(to.min(l.len()), x);
			}
			put_items(t, e, &list, &l);
			prune(d, t);
			Ok(json!({ "node": super::name(t, e), "item": name }))
		})?;
		for (n, old, new) in paths {
			repath(&mut s.doc, r, &["nodes", &n, "inputs", &old], &["nodes", &n, "inputs", &new]);
		}
		Ok(out)
	})
	.menu("Node/Items");
	r.add::<Here, _, _>("node.start", "Use Nodes", "Give a world, light or material without nodes the ones that do what its settings did.", |s, a| {
		let r = find_tree(&s.doc, &a.tree)?;
		start(s, r)?;
		Ok(json!({ "path": s.doc.path_of(r) }))
	});
	r.add::<NewWorld, _, _>("world.new", "New World", "A world with background nodes, used by the scene.", |s, a| {
		let id = s.doc.add(r3d_core::World { name: or(&a.name, "World").into(), ..Default::default() });
		if a.nodes {
			start(s, id.into())?;
		}
		if a.assign {
			s.doc.active_scene_mut().world = id;
		}
		Ok(json!({ "path": s.doc.path_of(id.into()) }))
	});
}
/// The nodes that do what the plain settings of a datablock did.
pub fn start(s: &mut Session, r: DataRef) -> Result<()> {
	let j = match r.kind {
		DataKind::World => {
			let w = s.doc.get(r.id::<r3d_core::World>().unwrap()).context("no world")?;
			json!({ "Background": ["background", { "Color": [w.color.x, w.color.y, w.color.z, 1.0], "Strength": w.strength }], "World Output": ["output_world", { "Surface": "@Background" }] })
		}
		DataKind::Light => json!({ "Emission": ["emission", { "Color": [1, 1, 1, 1], "Strength": 1 }], "Light Output": ["output_light", { "Surface": "@Emission" }] }),
		DataKind::Material => json!({ "Principled BSDF": ["bsdf_principled", {}], "Material Output": ["output_material", { "Surface": "@Principled BSDF" }] }),
		_ => bail!("only materials, worlds and lights begin with nodes of their own"),
	};
	let mut t = tree_of(&s.doc, r).unwrap().clone();
	if !t.nodes.is_empty() {
		bail!("{} has nodes already", s.doc.path_of(r));
	}
	graph::build(&s.doc, &mut t, &json!({ "nodes": j }), graph::BuildOptions { clear: true, layout: true })?;
	store(&mut s.doc, r, t)
}
fn or<'a>(a: &'a str, b: &'a str) -> &'a str {
	if a.is_empty() { b } else { a }
}
fn p_frame(t: &NodeTree, id: u32) -> u32 {
	t.node(id).map_or(0, |n| n.frame)
}

/// The graph a way like `Rust/Edges/Noise` ends in, and the node there.
fn deep<'a>(d: &'a Document, t: &'a NodeTree, way: &str) -> Result<(DataRef, &'a NodeTree, u32)> {
	let mut l: Vec<&str> = way.split('/').collect();
	let end = l.pop().unwrap_or_default();
	let (mut at, mut t) = (DataRef::from(Id::<r3d_core::NodeGroup>::NONE), t);
	for g in l {
		let n = t.lookup(g).filter(|n| n.kind == "group").with_context(|| format!("no group node '{g}'"))?;
		at = n.group.into();
		t = tree_of(d, at).with_context(|| format!("'{g}' has no group"))?;
	}
	Ok((at, t, one(t, end)?))
}
fn preview(s: &mut Session, a: Preview) -> Result<Json> {
	let r = find_tree(&s.doc, &a.tree)?;
	let t = tree_of(&s.doc, r).unwrap();
	let far = !a.off && a.node.contains('/') && t.find(&a.node).is_none();
	if far && t.kind != TreeKind::Shader {
		// viewers of the other graphs work inside a group
		let (g, _, n) = deep(&s.doc, t, &a.node)?;
		let node = tree_of(&s.doc, g).and_then(|t| t.node(n)).unwrap().name.clone();
		return preview(s, Preview { tree: s.doc.path_of(g), node, ..a });
	}
	edit(s, &a.tree, |d, t| {
		// what shows things in this kind of graph
		let (viewer, socket) = match t.kind {
			TreeKind::Shader => ("preview".to_string(), "View".to_string()),
			k => {
				let v = defs::list(DefKind::Node).into_iter().find(|d| d.id.contains("viewer") && graph::fits(d, k).is_ok()).context("this kind of graph has no viewer")?;
				(v.id.clone(), v.inputs.first().map(|i| i.name.clone()).unwrap_or_default())
			}
		};
		let there = t.by_kind(&viewer).map(|n| n.id);
		let end = t.nodes.iter().find(|n| n.kind.starts_with("output_") && n.kind != "output_aov").map(|n| n.id);
		if t.kind == TreeKind::Shader && end.is_none() {
			bail!("a preview works in the graph of a material, a world or a light, not inside a group");
		}
		let inner = if far { Some(deep(d, t, &a.node)?) } else { None };
		let id = if a.off || far { 0 } else { one(t, &a.node)? };
		if a.off || Some(id) == end || Some(id) == there {
			if let Some(v) = there {
				if t.kind == TreeKind::Shader {
					let back = t.input_link(v, "Surface").cloned();
					let ends: Vec<Link> = t.links.iter().filter(|l| l.from == v).cloned().collect();
					t.remove(v);
					if let Some(b) = back {
						for e in ends {
							graph::connect(d, t, b.from, &b.from_socket, e.to, &e.to_socket)?;
						}
					}
				} else {
					t.node_mut(v).unwrap().params.insert("show".into(), false.into());
				}
			}
			return Ok(json!({ "preview": null }));
		}
		let (from, n) = match &inner {
			Some(x) => (x.1, x.1.node(x.2).unwrap()),
			None => (&*t, t.node(id).unwrap()),
		};
		let way = if far { format!("{}/{}", a.node.rsplit_once('/').unwrap().0, n.name) } else { String::new() };
		let geometry = t.kind == TreeKind::Geometry;
		let outs: Vec<_> = graph::sockets(d, from, n).outputs.into_iter().filter(|o| !geometry || o.kind == SocketKind::Geometry).collect();
		if outs.is_empty() {
			bail!("'{}' has {}", n.name, if geometry { "no geometry to show" } else { "no output" });
		}
		let o = if a.output.is_empty() {
			let now = match there {
				Some(v) if far => t.node(v).unwrap().params.get("inside").and_then(Value::as_str).and_then(|x| outs.iter().position(|o| x == format!("{way}.{}", o.name))),
				Some(v) => t.input_link(v, &socket).filter(|l| l.from == id).and_then(|l| outs.iter().position(|o| o.name == l.from_socket)),
				None => None,
			};
			let on = there.is_some_and(|v| !t.node(v).unwrap().mute && (!geometry || t.node(v).unwrap().params.get("show").and_then(Value::as_bool) == Some(true)));
			outs[now.map_or(0, |i| if on { (i + 1) % outs.len() } else { i })].name.clone()
		} else {
			graph::output_of(d, from, n, &a.output)?.name
		};
		let place = n.location + Vec2::new(n.width + 60.0, 60.0);
		let v = match there {
			Some(v) => v,
			None => {
				let v = graph::add(d, t, &viewer, "", place)?;
				if let Some(e) = end {
					let x = t.node(e).unwrap().location;
					t.node_mut(v).unwrap().location = x + Vec2::new(-20.0, 110.0);
					if let Some(l) = t.input_link(e, "Surface").cloned() {
						graph::connect(d, t, l.from, &l.from_socket, v, "Surface")?;
					}
					graph::connect(d, t, v, "Surface", e, "Surface")?;
				}
				v
			}
		};
		t.node_mut(v).unwrap().mute = false;
		if geometry {
			t.node_mut(v).unwrap().params.insert("show".into(), true.into());
		}
		if far {
			let x = format!("{way}.{o}");
			t.node_mut(v).unwrap().params.insert("inside".into(), x.as_str().into());
			return Ok(json!({ "preview": x, "viewer": name(t, v) }));
		}
		t.node_mut(v).unwrap().params.remove("inside");
		graph::connect(d, t, id, &o, v, &socket)?;
		Ok(json!({ "preview": format!("{}.{o}", name(t, id)), "viewer": name(t, v) }))
	})
	.map(|x| x.1)
}
