//! Commands that edit graphs (`node.*`) and make materials (`material.*`).
mod edit;
mod groups;
pub mod library;
mod material;
pub use material::{load_pixels, load_pixels_as, pixels_from, read_picture};
mod view;

pub use edit::search;

use crate::graph;
use anyhow::{Context, Result, anyhow, bail};
use r3d_core::command::Registry;
use r3d_core::defs::SocketKind;
use r3d_core::{DataKind, DataRef, Document, Id, Light, Material, NodeGroup, NodeTree, Object, Scene, Session, Value, World, commands::wild, reflect};
use rustc_hash::FxHashMap;
use serde_json::{Value as Json, json};

pub fn register(r: &mut Registry) {
	crate::init();
	r3d_core::file::register_loader(load_pixels_as);
	r3d_core::assets::register_source(library::source());
	edit::register(r);
	groups::register(r);
	material::register(r);
	view::register(r);
}

/// Every datablock that owns a graph.
const OWNERS: [DataKind; 5] = [DataKind::Material, DataKind::NodeGroup, DataKind::World, DataKind::Light, DataKind::Scene];
pub fn tree_of(doc: &Document, r: DataRef) -> Option<&NodeTree> {
	Some(match r.kind {
		DataKind::Material => &doc.get(r.id::<Material>()?)?.nodes,
		DataKind::NodeGroup => &doc.get(r.id::<NodeGroup>()?)?.nodes,
		DataKind::World => &doc.get(r.id::<World>()?)?.nodes,
		DataKind::Light => &doc.get(r.id::<Light>()?)?.nodes,
		DataKind::Scene => &doc.get(r.id::<Scene>()?)?.compositor,
		_ => return None,
	})
}
pub fn tree_mut(doc: &mut Document, r: DataRef) -> Option<&mut NodeTree> {
	Some(match r.kind {
		DataKind::Material => &mut doc.get_mut(r.id::<Material>()?)?.nodes,
		DataKind::NodeGroup => &mut doc.get_mut(r.id::<NodeGroup>()?)?.nodes,
		DataKind::World => &mut doc.get_mut(r.id::<World>()?)?.nodes,
		DataKind::Light => &mut doc.get_mut(r.id::<Light>()?)?.nodes,
		DataKind::Scene => &mut doc.get_mut(r.id::<Scene>()?)?.compositor,
		_ => return None,
	})
}
/// Datablocks that own a graph, in a fixed order.
pub fn trees(doc: &Document) -> Vec<DataRef> {
	OWNERS.iter().flat_map(|k| doc.refs(*k)).collect()
}
/// Node group of a `nodes` modifier.
pub fn modifier_group(doc: &Document, o: &Object, name: &str) -> Option<Id<NodeGroup>> {
	let m = o.modifiers.iter().find(|m| m.kind == "nodes" && (name.is_empty() || m.name == name))?;
	let g = m.params.get("group")?.as_ref()?.id::<NodeGroup>()?;
	doc.get(g).map(|_| g)
}
/// Find the graph a path means: `materials/Steel`, `worlds/World`, `world`, `lights/Key`, `node_groups/Scatter`, `scene` (its
/// compositor), `objects/Cube` (the active material, or the light), `objects/Cube/modifiers/Nodes`, a bare name, or a group
/// inside any of them (`materials/Steel/Rust`). Empty = the active material of the active object.
pub fn find_tree(doc: &Document, path: &str) -> Result<DataRef> {
	let p = path.trim().trim_matches('/');
	let of_object = |o: &Object| -> Result<DataRef> {
		if let Some(l) = o.data.filter(|d| d.kind == DataKind::Light) {
			return Ok(l);
		}
		let m = doc.material_in(o, o.active_material as usize).or_else(|| doc.material_in(o, 0));
		m.map(DataRef::from).ok_or_else(|| anyhow!("'{}' has no material; make one with material.new or name a graph: materials/<name>, node_groups/<name>, worlds/<name>, lights/<name>, scene", o.name))
	};
	if p.is_empty() {
		let o = doc.active().and_then(|o| doc.get(o)).context("no graph given and no active object; name one: materials/<name>, node_groups/<name>, worlds/<name>, lights/<name>, scene")?;
		return of_object(o);
	}
	if p == "compositor" {
		return Ok(doc.scene.into());
	}
	let segs = reflect::split(p);
	let (mut r, rest) = if segs[0] == "world" {
		(DataRef::from(doc.active_scene().world), segs[1..].to_vec())
	} else if segs[0] != "scene" && DataKind::from_root(&segs[0]).is_none() {
		let r = OWNERS.iter().find_map(|k| doc.lookup(*k, &segs[0])).ok_or_else(|| {
			let all: Vec<String> = trees(doc).into_iter().map(|r| doc.path_of(r)).take(40).collect();
			anyhow!("no graph '{}'; there are {}", segs[0], all.join(", "))
		})?;
		(r, segs[1..].to_vec())
	} else {
		doc.resolve(p)?
	};
	let mut rest: &[String] = &rest;
	if r.kind == DataKind::Object {
		let o = doc.get(r.id::<Object>().unwrap()).unwrap();
		if rest.first().is_some_and(|s| s == "modifiers") {
			let name = rest.get(1).map(String::as_str).unwrap_or("");
			r = modifier_group(doc, o, name).with_context(|| format!("'{}' has no nodes modifier '{name}' with a group", o.name))?.into();
			rest = &rest[2.min(rest.len())..];
		} else {
			r = of_object(o)?;
		}
	}
	for s in rest {
		if matches!(s.as_str(), "nodes" | "compositor") {
			continue;
		}
		let t = tree_of(doc, r).with_context(|| format!("{} has no graph", doc.path_of(r)))?;
		let n = t.node(graph::named(t, s)?).unwrap();
		if n.kind != "group" || doc.get(n.group).is_none() {
			bail!("'{s}' in {} is no group node", doc.path_of(r));
		}
		r = n.group.into();
	}
	tree_of(doc, r).with_context(|| format!("{} has no graph", doc.path_of(r)))?;
	Ok(r)
}
/// Work on a copy of a graph and put it back when everything went well.
pub fn edit<R>(s: &mut Session, path: &str, f: impl FnOnce(&Document, &mut NodeTree) -> Result<R>) -> Result<(DataRef, R)> {
	let r = find_tree(&s.doc, path)?;
	*graph::ROOT.write() = s.path.as_ref().and_then(|p| p.parent()).map(|p| p.to_path_buf());
	let mut t = tree_of(&s.doc, r).unwrap().clone();
	let out = f(&s.doc, &mut t)?;
	store(&mut s.doc, r, t)?;
	Ok((r, out))
}
/// The material, world or light at this path when it has no nodes at all.
fn bare(s: &Session, path: &str) -> Option<DataRef> {
	let r = find_tree(&s.doc, path).ok().filter(|r| matches!(r.kind, DataKind::Material | DataKind::World | DataKind::Light))?;
	tree_of(&s.doc, r)?.nodes.is_empty().then_some(r)
}
pub fn store(doc: &mut Document, r: DataRef, t: NodeTree) -> Result<()> {
	if let Some(me) = r.id::<NodeGroup>().filter(|_| r.kind == DataKind::NodeGroup) {
		for n in t.nodes.iter().filter(|n| n.kind == "group") {
			if graph::calls(doc, n.group, me) {
				bail!("'{}' would make the group call itself", n.name);
			}
		}
	}
	let old = tree_of(doc, r).context("this graph is gone")?;
	if *old == t {
		return Ok(());
	}
	let face = old.interface != t.interface;
	*tree_mut(doc, r).unwrap() = t;
	if face && let Some(g) = r.id::<NodeGroup>() {
		refresh_callers(doc, g, &[]);
	}
	Ok(())
}
/// After the sockets of a group changed: rename (old, new, is output) and tidy the nodes that call it.
pub fn refresh_callers(doc: &mut Document, g: Id<NodeGroup>, renamed: &[(String, String, bool)]) {
	for r in trees(doc) {
		let t = tree_of(doc, r).unwrap();
		if !t.nodes.iter().any(|n| n.kind == "group" && n.group == g) {
			continue;
		}
		let mut t = t.clone();
		let ids: Vec<(u32, String)> = t.nodes.iter().filter(|n| n.kind == "group" && n.group == g).map(|n| (n.id, n.name.clone())).collect();
		for (id, name) in &ids {
			for (old, new, out) in renamed {
				for l in &mut t.links {
					if *out && l.from == *id && l.from_socket == *old {
						l.from_socket = new.clone();
					}
					if !*out && l.to == *id && l.to_socket == *old {
						l.to_socket = new.clone();
					}
				}
				if !*out {
					if let Some(v) = t.node_mut(*id).unwrap().inputs.remove(old) {
						t.node_mut(*id).unwrap().inputs.insert(new.clone(), v);
					}
					repath(doc, r, &["nodes", name, "inputs", old], &["nodes", name, "inputs", new]);
				}
			}
			graph::fill_group(doc, &mut t, *id);
		}
		prune(doc, &mut t);
		*tree_mut(doc, r).unwrap() = t;
	}
	for r in doc.refs(DataKind::Object) {
		let id: Id<Object> = r.id().unwrap();
		let hit: Vec<(usize, String)> = doc.get(id).unwrap().modifiers.iter().enumerate().filter(|(_, m)| m.params.get("group").and_then(Value::as_ref).and_then(|r| r.id::<NodeGroup>()) == Some(g)).map(|(i, m)| (i, m.name.clone())).collect();
		for (i, name) in hit {
			for (old, new, out) in renamed.iter().filter(|x| x.0 != x.1) {
				if !*out && doc.get(id).unwrap().modifiers[i].params.contains_key(old) {
					let p = &mut doc.get_mut(id).unwrap().modifiers[i].params;
					let v = p.remove(old).unwrap();
					p.insert(new.clone(), v);
					repath(doc, r, &["modifiers", &name, "params", old], &["modifiers", &name, "params", new]);
				}
			}
		}
	}
}
/// Drop links whose sockets are gone.
pub fn prune(doc: &Document, t: &mut NodeTree) -> usize {
	let sock: FxHashMap<u32, graph::Sockets> = t.nodes.iter().map(|n| (n.id, graph::sockets(doc, t, n))).collect();
	let n = t.links.len();
	t.links.retain(|l| sock.get(&l.from).is_some_and(|s| s.outputs.iter().any(|o| o.name == l.from_socket)) && sock.get(&l.to).is_some_and(|s| s.inputs.iter().any(|o| o.name == l.to_socket)));
	n - t.links.len()
}
/// Animation and drivers follow a renamed thing.
pub fn repath(doc: &mut Document, r: DataRef, old: &[&str], new: &[&str]) {
	let join = |l: &[&str]| l.iter().map(|s| reflect::seg(s)).collect::<Vec<_>>().join("/");
	let (old, new) = (join(old), join(new));
	let fix = |p: &str| -> Option<String> { p.strip_prefix(old.as_str()).filter(|r| r.is_empty() || r.starts_with('/')).map(|r| format!("{new}{r}")) };
	let Some(a) = doc.anim(r) else { return };
	let act = a.action;
	if a.drivers.iter().any(|d| fix(&d.path).is_some()) {
		for d in &mut doc.anim_mut(r).unwrap().drivers {
			if let Some(p) = fix(&d.path) {
				d.path = p;
			}
		}
	}
	if doc.get(act).is_some_and(|a| a.curves.iter().any(|c| fix(&c.path).is_some())) {
		for c in &mut doc.get_mut(act).unwrap().curves {
			if let Some(p) = fix(&c.path) {
				c.path = p;
			}
		}
	}
}

/// Nodes by name or pattern (`Noise*`); nothing given = the selected ones.
fn pick(t: &NodeTree, names: &[String]) -> Result<Vec<u32>> {
	if names.is_empty() {
		let l: Vec<u32> = t.nodes.iter().filter(|n| n.selected).map(|n| n.id).collect();
		if l.is_empty() {
			bail!("no nodes are named and none are selected");
		}
		return Ok(l);
	}
	let mut out = Vec::new();
	for name in names {
		if name.contains('*') && t.find(name).is_none() {
			let l: Vec<u32> = t.nodes.iter().filter(|n| wild(name, &n.name)).map(|n| n.id).collect();
			if l.is_empty() {
				bail!("no node matches '{name}'");
			}
			out.extend(l);
		} else {
			out.push(graph::named(t, name)?);
		}
	}
	let mut seen = rustc_hash::FxHashSet::default();
	out.retain(|i| seen.insert(*i));
	Ok(out)
}
fn name(t: &NodeTree, id: u32) -> &str {
	t.node(id).map(|n| n.name.as_str()).unwrap_or("")
}
fn names(t: &NodeTree, ids: &[u32]) -> Vec<String> {
	ids.iter().map(|i| name(t, *i).to_string()).collect()
}
/// `Node.Socket` or `Node`: the node and the socket text (empty when not given).
fn end(t: &NodeTree, s: &str) -> Result<(u32, String)> {
	let s = s.trim().trim_start_matches('@');
	if let Some(n) = t.find(s) {
		return Ok((n.id, String::new()));
	}
	// nodes and sockets may both have dots in their names
	for (i, _) in s.rmatch_indices('.') {
		if let Some(n) = t.find(&s[..i]) {
			return Ok((n.id, s[i + 1..].into()));
		}
	}
	graph::named(t, s.rsplit_once('.').map(|x| x.0).unwrap_or(s)).map(|i| (i, String::new()))
}
fn select_only(t: &mut NodeTree, ids: &[u32]) {
	for n in &mut t.nodes {
		n.selected = ids.contains(&n.id);
	}
}
/// What a caller wants to know about a node it just made.
fn brief(doc: &Document, t: &NodeTree, id: u32) -> Json {
	let n = t.node(id).unwrap();
	let s = graph::sockets(doc, t, n);
	let l = |v: &[r3d_core::defs::SocketDef]| v.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
	json!({ "node": n.name, "kind": n.kind, "inputs": l(&s.inputs), "outputs": l(&s.outputs) })
}
/// A value taken from a socket of one kind to a socket of another.
fn turn_value(v: &Value, from: SocketKind, to: SocketKind) -> Option<Value> {
	use crate::field::{Kind, cell_from, convert};
	if from == to {
		return Some(v.clone());
	}
	let (a, b) = (Kind::of(from)?, Kind::of(to)?);
	(*v != Value::None).then(|| cell_value(convert(cell_from(v, a), b)))
}
pub fn cell_value(c: crate::field::Cell) -> Value {
	use crate::field::Cell;
	match c {
		Cell::Float(v) => v.into(),
		Cell::Int(v) => Value::Int(v as i64),
		Cell::Bool(v) => Value::Bool(v),
		Cell::Vec(v) => Value::Vec3(v),
		Cell::Color(v) => Value::Vec4(v),
		Cell::Rot(q) => Value::Vec3(crate::field::to_euler(q)),
		Cell::Mat(m) => Value::List(m.to_cols_array().iter().map(|v| (*v).into()).collect()),
	}
}
/// Name without the number a copy gets.
fn stem(s: &str) -> &str {
	match s.rsplit_once('.') {
		Some((a, b)) if b.len() == 3 && b.bytes().all(|c| c.is_ascii_digit()) && !a.is_empty() => a,
		_ => s,
	}
}
/// Copy nodes (and the links among them) into a graph; returns the new id of each. Pairs of zone nodes stay pairs.
fn copy_nodes(t: &mut NodeTree, nodes: &[r3d_core::Node], links: &[r3d_core::Link]) -> FxHashMap<u32, u32> {
	let mut map = FxHashMap::default();
	let mut zones: FxHashMap<String, String> = FxHashMap::default();
	for n in nodes {
		let mut c = n.clone();
		c.name = stem(&n.name).into();
		if let Some(z) = n.params.get("zone").and_then(Value::as_str) {
			if !zones.contains_key(z) {
				zones.insert(z.into(), free_zone(t));
			}
			let new = &zones[z];
			c.params.insert("zone".into(), new.as_str().into());
		}
		map.insert(n.id, t.add(c));
	}
	for n in nodes {
		let outside = if t.node(n.frame).is_some_and(|f| f.kind == "frame") { n.frame } else { 0 };
		t.node_mut(map[&n.id]).unwrap().frame = map.get(&n.frame).copied().unwrap_or(outside);
	}
	for l in links {
		if let (Some(a), Some(b)) = (map.get(&l.from), map.get(&l.to)) {
			t.links.push(r3d_core::Link { from: *a, to: *b, ..l.clone() });
		}
	}
	map
}
/// A zone name nobody uses yet.
fn free_zone(t: &NodeTree) -> String {
	(1..).map(|i| format!("zone {i}")).find(|z| !t.nodes.iter().any(|n| n.params.get("zone").and_then(Value::as_str) == Some(z))).unwrap()
}
