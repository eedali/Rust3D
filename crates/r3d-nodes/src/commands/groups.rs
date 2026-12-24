//! `node.*`: groups and their sockets.
use super::*;
use crate::graph::{iface_from, start_value};
use glam::Vec2;
use r3d_core::{IfaceSocket, Link, Node, TreeKind};
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Make {
	/// Graph: `materials/Steel`, `node_groups/X`, ... Empty: material of the active object
	tree: String,
	/// Node names or patterns. Empty: the selected nodes
	nodes: Vec<String>,
	/// Name of the new group
	name: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct NewGroup {
	/// Name of the group
	name: String,
	/// shader, geometry, compositor or texture
	kind: String,
	/// Sockets: `[{name, kind, default, min, max, desc, output}]`. A geometry group gets Geometry in and out when nothing is given
	interface: Json,
	/// What the group is for
	description: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct SocketAdd {
	/// Group: `node_groups/X`, or a path to a node or modifier that calls it
	tree: String,
	/// Name of the socket
	name: String,
	/// float, int, bool, vector, color, rotation, matrix, string, shader, volume, geometry, object, collection, material, image
	kind: String,
	/// An output instead of an input
	output: bool,
	/// Value while nothing is linked
	default: Json,
	min: Option<f64>,
	max: Option<f64>,
	/// Help text
	desc: String,
	/// Place among the sockets of its side, from 0
	at: Option<usize>,
	/// Make the socket from this one inside the group (`Noise.Scale`) and link it: kind, limits and value are taken over
	from: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct SocketName {
	/// Group; see node.socket_add
	tree: String,
	/// Name of the socket
	name: String,
	/// It is an output
	output: bool,
	/// New place among the sockets of its side, from 0 (node.socket_move)
	to: usize,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct SocketSet {
	/// Group; see node.socket_add
	tree: String,
	/// Name of the socket
	name: String,
	/// It is an output
	output: bool,
	/// New name; links, values, animation and modifiers that use it follow
	rename: Option<String>,
	/// New kind
	kind: Option<String>,
	/// New value while nothing is linked
	default: Option<Json>,
	min: Option<f64>,
	max: Option<f64>,
	/// Remove both limits
	unlimited: bool,
	/// Help text
	desc: Option<String>,
}

fn free_name(face: &[IfaceSocket], out: bool, want: &str) -> String {
	let taken = |n: &str| face.iter().any(|i| i.output == out && i.name == n);
	if !taken(want) {
		return want.into();
	}
	(1..).map(|i| format!("{want}.{i:03}")).find(|n| !taken(n)).unwrap()
}
fn group_of(doc: &Document, path: &str) -> Result<(DataRef, Id<NodeGroup>)> {
	let r = find_tree(doc, path)?;
	Ok((r, r.id::<NodeGroup>().with_context(|| format!("{} is no node group: only groups have sockets of their own", doc.path_of(r)))?))
}
fn socket(t: &NodeTree, name: &str, out: bool) -> Result<usize> {
	t.interface.iter().position(|i| i.output == out && i.name == name).ok_or_else(|| {
		let l: Vec<&str> = t.interface.iter().filter(|i| i.output == out).map(|i| i.name.as_str()).collect();
		anyhow!("the group has no {} '{name}'; it has {}", if out { "output" } else { "input" }, if l.is_empty() { "none".into() } else { l.join(", ") })
	})
}
/// Node of a kind in a graph, added at a place when missing.
fn ensure(doc: &Document, t: &mut NodeTree, kind: &str, at: Vec2) -> Result<u32> {
	match t.by_kind(kind) {
		Some(n) => Ok(n.id),
		None => graph::add(doc, t, kind, "", at),
	}
}

/// Move nodes into a new group and put a node that calls it in their place.
fn make(doc: &mut Document, r: DataRef, ids: &[u32], name_: &str) -> Result<Json> {
	let old = tree_of(doc, r).unwrap().clone();
	let mut ids: Vec<u32> = ids.to_vec();
	// a frame takes along what is in it
	loop {
		let more: Vec<u32> = old.nodes.iter().filter(|n| ids.contains(&n.frame) && !ids.contains(&n.id)).map(|n| n.id).collect();
		if more.is_empty() {
			break;
		}
		ids.extend(more);
	}
	for i in &ids {
		let n = old.node(*i).unwrap();
		if matches!(n.kind.as_str(), "group_input" | "group_output") {
			bail!("'{}' cannot go into a group", n.name);
		}
		if let Some(z) = n.params.get("zone").and_then(Value::as_str)
			&& old.nodes.iter().any(|m| m.params.get("zone").and_then(Value::as_str) == Some(z) && !ids.contains(&m.id))
		{
			bail!("both ends of the zone of '{}' must go into the group", n.name);
		}
	}
	let inside = |i: u32| ids.contains(&i);
	// something that leaves the group and comes back would close a loop
	for l in old.links.iter().filter(|l| inside(l.from) && !inside(l.to)) {
		if let Some(b) = old.links.iter().find(|k| !inside(k.from) && inside(k.to) && old.would_cycle(k.from, l.to)) {
			bail!("'{}' lies between the chosen nodes: take it into the group too", old.node(b.from).map(|n| n.name.as_str()).unwrap_or(""));
		}
	}
	let mut g = NodeTree::new(old.kind);
	let nodes: Vec<Node> = old.nodes.iter().filter(|n| inside(n.id)).cloned().collect();
	let (lo, hi) = nodes.iter().fold((Vec2::splat(f32::MAX), Vec2::splat(f32::MIN)), |(a, b), n| (a.min(n.location), b.max(n.location + Vec2::new(n.width, 0.0))));
	let mid = (lo + hi) * 0.5;
	let map = copy_nodes(&mut g, &nodes, &old.links);
	for n in &mut g.nodes {
		n.location -= mid;
		n.selected = false;
	}
	let half = (hi.x - lo.x) * 0.5;
	let (gi, go) = (graph::add(doc, &mut g, "group_input", "", Vec2::new(-half - 240.0, 0.0))?, graph::add(doc, &mut g, "group_output", "", Vec2::new(half + 80.0, 0.0))?);
	let mut t = old.clone();
	let mut ins: Vec<(u32, String, String)> = Vec::new();
	let mut outs: Vec<(u32, String, String)> = Vec::new();
	for l in &old.links {
		match (inside(l.from), inside(l.to)) {
			(false, true) => {
				let s = graph::input_of(doc, &old, old.node(l.to).unwrap(), &l.to_socket)?;
				let n = match ins.iter().find(|i| i.0 == l.from && i.1 == l.from_socket) {
					Some(i) => i.2.clone(),
					None => {
						let n = free_name(&g.interface, false, &s.name);
						let default = old.node(l.to).unwrap().inputs.get(&s.name).cloned().unwrap_or(if s.implicit { Value::None } else { s.default.clone() });
						g.interface.push(IfaceSocket { name: n.clone(), kind: s.kind.name().into(), default, min: s.min, max: s.max, desc: s.desc.clone(), unit: s.unit.clone(), ..Default::default() });
						ins.push((l.from, l.from_socket.clone(), n.clone()));
						n
					}
				};
				g.links.push(Link { from: gi, from_socket: n, to: map[&l.to], to_socket: l.to_socket.clone() });
			}
			(true, false) if !outs.iter().any(|o| o.0 == l.from && o.1 == l.from_socket) => {
				let s = graph::output_of(doc, &old, old.node(l.from).unwrap(), &l.from_socket)?;
				let n = free_name(&g.interface, true, &s.name);
				g.interface.push(IfaceSocket { name: n.clone(), kind: s.kind.name().into(), default: start_value(s.kind), output: true, ..Default::default() });
				g.links.push(Link { from: map[&l.from], from_socket: l.from_socket.clone(), to: go, to_socket: n.clone() });
				outs.push((l.from, l.from_socket.clone(), n));
			}
			_ => {}
		}
	}
	let title = if name_.is_empty() { "NodeGroup" } else { name_ };
	let gid = doc.add(NodeGroup { name: title.into(), nodes: g, ..Default::default() });
	let title = doc.get(gid).unwrap().name.clone();
	ids.iter().for_each(|i| t.remove(*i));
	let mut n = graph::new_node("group")?;
	(n.name, n.group, n.location, n.selected) = (title.clone(), gid, mid, true);
	let c = t.add(n);
	graph::fill_group(doc, &mut t, c);
	for (from, socket, n) in ins {
		t.links.push(Link { from, from_socket: socket, to: c, to_socket: n });
	}
	for l in old.links.iter().filter(|l| inside(l.from) && !inside(l.to)) {
		let n = outs.iter().find(|o| o.0 == l.from && o.1 == l.from_socket).unwrap().2.clone();
		t.links.push(Link { from: c, from_socket: n, to: l.to, to_socket: l.to_socket.clone() });
	}
	select_only(&mut t, &[c]);
	let out = json!({ "group": title, "node": name(&t, c) });
	store(doc, r, t)?;
	Ok(out)
}
/// Put the contents of a group in the place of the node that calls it.
fn dissolve(doc: &Document, t: &mut NodeTree, id: u32) -> Result<Vec<u32>> {
	let call = t.node(id).unwrap().clone();
	let g = doc.get(call.group).with_context(|| format!("'{}' calls no group", call.name))?.nodes.clone();
	let ends: Vec<u32> = g.nodes.iter().filter(|n| matches!(n.kind.as_str(), "group_input" | "group_output")).map(|n| n.id).collect();
	let nodes: Vec<Node> = g.nodes.iter().filter(|n| !ends.contains(&n.id)).cloned().collect();
	let mid = nodes.iter().map(|n| n.location).sum::<Vec2>() / nodes.len().max(1) as f32;
	let map = copy_nodes(t, &nodes, &g.links);
	for i in map.values() {
		let n = t.node_mut(*i).unwrap();
		n.location += call.location - mid;
		if n.frame == 0 {
			n.frame = call.frame;
		}
	}
	let is = |i: u32, k: &str| g.node(i).is_some_and(|n| n.kind == k);
	let outer = t.links.clone();
	let source = |s: &str| outer.iter().find(|l| l.to == id && l.to_socket == s).map(|l| (l.from, l.from_socket.clone()));
	let kind = |s: &str, out: bool| g.interface.iter().find(|i| i.output == out && i.name == s).and_then(|i| SocketKind::from_name(&i.kind)).unwrap_or_default();
	for l in &g.links {
		if is(l.from, "group_input")
			&& let Some(to) = map.get(&l.to)
		{
			match source(&l.from_socket) {
				Some((f, s)) => t.links.push(Link { from: f, from_socket: s, to: *to, to_socket: l.to_socket.clone() }),
				None => {
					let k = graph::input_of(doc, t, t.node(*to).unwrap(), &l.to_socket)?.kind;
					if let Some(v) = call.inputs.get(&l.from_socket).and_then(|v| turn_value(v, kind(&l.from_socket, false), k)) {
						t.node_mut(*to).unwrap().inputs.insert(l.to_socket.clone(), v);
					}
				}
			}
		}
	}
	for l in outer.iter().filter(|l| l.from == id) {
		let Some(o) = g.nodes.iter().find(|n| n.kind == "group_output") else { continue };
		let from = match g.links.iter().find(|k| k.to == o.id && k.to_socket == l.from_socket) {
			// straight through the group
			Some(k) if is(k.from, "group_input") => match source(&k.from_socket) {
				Some(f) => Some(f),
				None => {
					let to = t.node(l.to).unwrap();
					let want = graph::input_of(doc, t, to, &l.to_socket)?.kind;
					if let Some(v) = call.inputs.get(&k.from_socket).and_then(|v| turn_value(v, kind(&k.from_socket, false), want)) {
						t.node_mut(l.to).unwrap().inputs.insert(l.to_socket.clone(), v);
					}
					None
				}
			},
			Some(k) => map.get(&k.from).map(|f| (*f, k.from_socket.clone())),
			None => None,
		};
		if let Some((f, s)) = from {
			t.links.push(Link { from: f, from_socket: s, to: l.to, to_socket: l.to_socket.clone() });
		}
	}
	t.remove(id);
	Ok(nodes.iter().map(|n| map[&n.id]).collect())
}

pub fn register(r: &mut Registry) {
	r.add::<Make, _, _>("node.group", "Make Group", "Move nodes into a new group; what crossed its border becomes sockets.", |s, a| {
		let r = find_tree(&s.doc, &a.tree)?;
		let ids = pick(tree_of(&s.doc, r).unwrap(), &a.nodes)?;
		make(&mut s.doc, r, &ids, &a.name)
	})
	.keys(&["node:Ctrl+G"])
	.menu("Group");
	r.add::<Make, _, _>("node.ungroup", "Ungroup", "Put the contents of groups in their place.", |s, a| {
		edit(s, &a.tree, |d, t| {
			let ids: Vec<u32> = pick(t, &a.nodes)?.into_iter().filter(|i| t.node(*i).unwrap().kind == "group").collect();
			if ids.is_empty() {
				bail!("none of these nodes is a group");
			}
			let mut new = Vec::new();
			for i in ids {
				new.extend(dissolve(d, t, i)?);
			}
			select_only(t, &new);
			Ok(json!({ "nodes": names(t, &new) }))
		})
		.map(|x| x.1)
	})
	.keys(&["node:Ctrl+Alt+G"])
	.menu("Group");
	r.add::<NewGroup, _, _>("node.new_group", "New Group", "An empty node group with its sockets.", |s, a| {
		let kind = if a.kind.is_empty() { TreeKind::Geometry } else { TreeKind::from_name(&a.kind).with_context(|| format!("'{}' is not shader, geometry, compositor or texture", a.kind))? };
		let mut t = NodeTree::new(kind);
		match &a.interface {
			Json::Array(l) => {
				for i in l {
					t.interface.push(iface_from(&s.doc, i)?);
				}
			}
			Json::Null if kind == TreeKind::Geometry => {
				for output in [false, true] {
					t.interface.push(IfaceSocket { name: "Geometry".into(), kind: "geometry".into(), output, ..Default::default() });
				}
			}
			_ => {}
		}
		let i = graph::add(&s.doc, &mut t, "group_input", "", Vec2::new(-300.0, 0.0))?;
		let o = graph::add(&s.doc, &mut t, "group_output", "", Vec2::new(300.0, 0.0))?;
		if t.interface.iter().filter(|i| i.kind == "geometry").count() == 2 && kind == TreeKind::Geometry && a.interface.is_null() {
			t.links.push(Link { from: i, from_socket: "Geometry".into(), to: o, to_socket: "Geometry".into() });
		}
		let g = s.doc.add(NodeGroup { name: if a.name.is_empty() { "NodeGroup".into() } else { a.name }, description: a.description, nodes: t, ..Default::default() });
		Ok(json!({ "path": s.doc.path_of(g.into()) }))
	})
	.menu("Group");
	r.add::<SocketAdd, _, _>("node.socket_add", "Add Group Socket", "Give a group another input or output, on request made from a socket inside it.", |s, a| {
		let (r, _) = group_of(&s.doc, &a.tree)?;
		let mut t = tree_of(&s.doc, r).unwrap().clone();
		let mut i;
		let mut join = None;
		if a.from.is_empty() {
			i = iface_from(&s.doc, &json!({ "name": a.name, "kind": a.kind, "default": a.default, "min": a.min, "max": a.max, "desc": a.desc, "output": a.output }))?;
		} else {
			let (id, k) = end(&t, &a.from)?;
			let n = t.node(id).unwrap();
			let d = if a.output { if k.is_empty() { graph::sockets(&s.doc, &t, n).outputs.into_iter().next().context("this node has no output")? } else { graph::output_of(&s.doc, &t, n, &k)? } } else { graph::input_of(&s.doc, &t, n, &k)? };
			let default = if a.output { start_value(d.kind) } else { n.inputs.get(&d.name).cloned().unwrap_or(if d.implicit { Value::None } else { d.default.clone() }) };
			i = IfaceSocket { name: if a.name.is_empty() { d.name.clone() } else { a.name.clone() }, kind: d.kind.name().into(), default, min: a.min.or(d.min), max: a.max.or(d.max), desc: if a.desc.is_empty() { d.desc.clone() } else { a.desc.clone() }, output: a.output, unit: d.unit.clone(), ..Default::default() };
			join = Some((id, d.name));
		}
		i.name = free_name(&t.interface, i.output, &i.name);
		let n = i.name.clone();
		// `at` counts the sockets of one side
		let side: Vec<usize> = t.interface.iter().enumerate().filter(|x| x.1.output == i.output).map(|x| x.0).collect();
		let spot = a.at.and_then(|p| side.get(p).copied()).unwrap_or(t.interface.len());
		t.interface.insert(spot, i);
		if let Some((id, k)) = join {
			let e = ensure(&s.doc, &mut t, if a.output { "group_output" } else { "group_input" }, Vec2::new(if a.output { 400.0 } else { -400.0 }, 0.0))?;
			if a.output { graph::connect(&s.doc, &mut t, id, &k, e, &n)? } else { graph::connect(&s.doc, &mut t, e, &n, id, &k)? };
		}
		store(&mut s.doc, r, t)?;
		Ok(json!({ "group": s.doc.path_of(r), "socket": n }))
	})
	.menu("Group");
	r.add::<SocketName, _, _>("node.socket_remove", "Remove Group Socket", "Take a socket off a group with everything linked to it.", |s, a| {
		let (r, _) = group_of(&s.doc, &a.tree)?;
		let mut t = tree_of(&s.doc, r).unwrap().clone();
		let i = socket(&t, &a.name, a.output)?;
		t.interface.remove(i);
		prune(&s.doc, &mut t);
		store(&mut s.doc, r, t)?;
		Ok(json!({ "group": s.doc.path_of(r) }))
	})
	.menu("Group");
	r.add::<SocketName, _, _>("node.socket_move", "Move Group Socket", "Change the order of the sockets of a group.", |s, a| {
		let (r, _) = group_of(&s.doc, &a.tree)?;
		let mut t = tree_of(&s.doc, r).unwrap().clone();
		let i = socket(&t, &a.name, a.output)?;
		let x = t.interface.remove(i);
		let side: Vec<usize> = t.interface.iter().enumerate().filter(|x| x.1.output == a.output).map(|x| x.0).collect();
		let spot = side.get(a.to).copied().unwrap_or(side.last().map(|l| l + 1).unwrap_or(i.min(t.interface.len())));
		t.interface.insert(spot, x);
		let l: Vec<String> = t.interface.iter().filter(|x| x.output == a.output).map(|x| x.name.clone()).collect();
		store(&mut s.doc, r, t)?;
		Ok(json!({ "sockets": l }))
	})
	.menu("Group");
	r.add::<SocketSet, _, _>("node.socket_set", "Edit Group Socket", "Rename a socket of a group or change its kind, value, limits and help.", |s, a| {
		let (r, g) = group_of(&s.doc, &a.tree)?;
		let mut t = tree_of(&s.doc, r).unwrap().clone();
		let i = socket(&t, &a.name, a.output)?;
		let old = t.interface[i].clone();
		let mut x = old.clone();
		if let Some(k) = &a.kind {
			let k = SocketKind::from_name(k).with_context(|| format!("no socket kind '{k}'"))?;
			let was = SocketKind::from_name(&x.kind).unwrap_or_default();
			x.default = turn_value(&x.default, was, k).unwrap_or(start_value(k));
			x.kind = k.name().into();
		}
		if let Some(v) = &a.default {
			x.default = graph::cast(&s.doc, SocketKind::from_name(&x.kind).unwrap_or_default(), v)?;
		}
		if a.unlimited {
			(x.min, x.max) = (None, None);
		}
		x.min = a.min.or(x.min);
		x.max = a.max.or(x.max);
		if let Some(d) = a.desc {
			x.desc = d;
		}
		let mut renamed = Vec::new();
		if let Some(n) = a.rename.filter(|n| !n.is_empty() && *n != old.name) {
			let rest: Vec<IfaceSocket> = t.interface.iter().enumerate().filter(|y| y.0 != i).map(|y| y.1.clone()).collect();
			x.name = free_name(&rest, a.output, &n);
			let end = if a.output { "group_output" } else { "group_input" };
			let ends: Vec<u32> = t.nodes.iter().filter(|n| n.kind == end).map(|n| n.id).collect();
			for l in &mut t.links {
				if !a.output && ends.contains(&l.from) && l.from_socket == old.name {
					l.from_socket = x.name.clone();
				}
				if a.output && ends.contains(&l.to) && l.to_socket == old.name {
					l.to_socket = x.name.clone();
				}
			}
			renamed.push((old.name.clone(), x.name.clone(), a.output));
		}
		let out = x.name.clone();
		// callers that kept the old value follow the new one
		if x.default != old.default && !a.output {
			let kind = (SocketKind::from_name(&old.kind).unwrap_or_default(), SocketKind::from_name(&x.kind).unwrap_or_default());
			for c in trees(&s.doc) {
				if !tree_of(&s.doc, c).unwrap().nodes.iter().any(|n| n.group == g && n.inputs.contains_key(&old.name)) {
					continue;
				}
				for n in tree_mut(&mut s.doc, c).unwrap().nodes.iter_mut().filter(|n| n.group == g) {
					let v = n.inputs.get(&old.name).cloned();
					let new = match v {
						Some(v) if v == old.default => x.default.clone(),
						Some(v) => turn_value(&v, kind.0, kind.1).unwrap_or(x.default.clone()),
						None => continue,
					};
					n.inputs.insert(old.name.clone(), new);
				}
			}
		}
		t.interface[i] = x;
		*tree_mut(&mut s.doc, r).unwrap() = t;
		refresh_callers(&mut s.doc, g, &renamed);
		Ok(json!({ "socket": out }))
	})
	.menu("Group");
}
