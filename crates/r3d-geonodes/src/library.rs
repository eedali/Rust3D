//! Ready node groups: compact graphs in `library.json`.
use anyhow::{Result, anyhow};
use r3d_core::{DataKind, Document, Id, NodeGroup, NodeTree, TreeKind};
use r3d_nodes::graph::{self, BuildOptions};
use serde_json::{Value as Json, json};
use std::sync::LazyLock;

pub struct Ready {
	pub name: String,
	pub doc: String,
	/// scatter, curve, generator, growth, mesh
	pub category: String,
	/// what it works on: `mesh`, `curve`, or `none` when it makes everything itself
	pub needs: String,
	/// inputs by name: what they are at first, what they mean
	pub inputs: Json,
	spec: Json,
}
pub fn list() -> &'static [Ready] {
	static LIST: LazyLock<Vec<Ready>> = LazyLock::new(|| {
		let j: Json = serde_json::from_str(include_str!("library.json")).expect("library.json");
		let s = |v: &Json| v.as_str().unwrap_or_default().to_string();
		j.as_object()
			.unwrap()
			.iter()
			.map(|(k, v)| {
				let mut face = vec![json!({"name": "Geometry", "kind": "geometry"})];
				for i in v["in"].as_array().unwrap() {
					let kind = s(&i[1]);
					// lengths, counts and shares are not negative; angles and seeds may be
					let min = if (kind == "float" || kind == "int") && !["Seed", "Turn", "Offset", "Roll", "Twist", "Bend", "Sag", "Sea Level", "Sink"].contains(&s(&i[0]).as_str()) { json!(0) } else { Json::Null };
					face.push(json!({"name": i[0], "kind": kind, "default": i[2], "desc": i.get(3), "min": min, "unit": i.get(4)}));
				}
				face.push(json!({"name": "Geometry", "kind": "geometry", "output": true}));
				let spec = json!({"interface": face, "nodes": v["nodes"], "links": ["out -> Group Output.Geometry"]});
				Ready { name: k.clone(), doc: s(&v["doc"]), category: s(&v["category"]), needs: s(&v["needs"]), inputs: v["in"].as_array().into_iter().flatten().map(|i| (s(&i[0]), json!({ "kind": i[1], "default": i[2], "doc": i[3] }))).collect::<serde_json::Map<_, _>>().into(), spec }
			})
			.collect()
	});
	&LIST
}
fn key(s: &str) -> String {
	s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}
pub fn find(name: &str) -> Result<&'static Ready> {
	let k = key(name);
	// a part of the name is enough when only one has it
	let mut near = list().iter().filter(|r| !k.is_empty() && key(&r.name).contains(&k));
	let one = near.next().filter(|_| near.next().is_none());
	list().iter().find(|r| key(&r.name) == k).or(one).ok_or_else(|| anyhow!("no ready node group '{name}'; there are {}", list().iter().map(|r| r.name.as_str()).collect::<Vec<_>>().join(", ")))
}
/// The tree of a ready group.
pub fn tree(doc: &Document, r: &Ready) -> Result<NodeTree> {
	crate::init();
	let mut t = NodeTree::new(TreeKind::Geometry);
	let mut spec = r.spec.clone();
	spec["nodes"]["Group Output"] = json!("group_output");
	graph::build(doc, &mut t, &spec, BuildOptions { clear: true, layout: true })?;
	Ok(t)
}
/// The group in this document: the one that is there already, or a new one.
pub fn add(doc: &mut Document, r: &Ready, fresh: bool) -> Result<Id<NodeGroup>> {
	if !fresh
		&& let Some(g) = doc.lookup(DataKind::NodeGroup, &r.name).and_then(|g| g.id::<NodeGroup>())
		&& doc.node_groups.get(g).is_some_and(|g| g.nodes.kind == TreeKind::Geometry)
	{
		return Ok(g);
	}
	let nodes = tree(doc, r)?;
	Ok(doc.add(NodeGroup { name: r.name.clone(), description: r.doc.clone(), nodes, ..Default::default() }))
}
