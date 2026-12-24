//! `nodes.*`: geometry node groups on objects, as modifiers or as tools, and what they gave.
use crate::cols::col_of;
use crate::geo::*;
use crate::modifier::{self, GROUP, KIND, OUT};
use crate::{library, nodes};
use anyhow::{Context, Result, anyhow, bail};
use glam::Vec3;
use r3d_core::assets::{self, Asset, Place, Source};
use r3d_core::command::NoParams;
use r3d_core::defs::SocketKind;
use r3d_core::{Curve, DataKind, Document, Id, IfaceSocket, Mesh, Modifier, Node, NodeGroup, NodeTree, Object, PropMap, Registry, Session, Spline, SplineKind, TreeKind, Value};
use r3d_eval::{Evaluator, Options, World};
use r3d_geom::modifier::Geometry;
use r3d_nodes::field::{Cell, Col, Space};
use r3d_nodes::graph;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Map, Value as Json, json};
use std::sync::Arc;

#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Add {
	/// Objects that get it. Empty: the selected objects
	objects: Vec<String>,
	/// Node group to use. Empty: a new one that hands its geometry through
	group: String,
	/// Name of a new group, or of the modifier when the group is there already
	name: String,
	/// Inputs by name: `{"Density": 40, "Object": "Tree", "Mask": {"attribute": "paint"}}`
	inputs: Map<String, Json>,
	/// Place among the modifiers; empty = the end
	index: Option<usize>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Set {
	/// Empty: the active object
	object: String,
	/// Name of the modifier. Empty: its first one with nodes
	modifier: String,
	/// Inputs by name: a value, `{"attribute": "name"}` for a field, null for the default. `out.<output>` names the attribute an output is written to: `"dist"` or `{"attribute": "dist", "domain": "face"}`
	inputs: Map<String, Json>,
	/// Another node group
	group: String,
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Library {
	/// Name of the group: `Scatter on Surface`, `Terrain`, `Ivy`. Empty: list them
	name: String,
	/// Inputs by name
	inputs: Map<String, Json>,
	/// Objects that get it. Empty: the selected objects that fit; one that makes its own geometry gets a new object, and one that needs a curve gets a new curve when none is selected
	objects: Vec<String>,
	/// Put it on objects; off: only bring the group into the document
	assign: bool,
	/// A copy of the group of its own, even when the document has one
	copy: bool,
	/// Place of a new object
	location: [f32; 3],
}
impl Default for Library {
	fn default() -> Self {
		Library { name: String::new(), inputs: Map::new(), objects: Vec::new(), assign: true, copy: false, location: [0.0; 3] }
	}
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Tool {
	/// Node group to run
	group: String,
	/// Objects to change. Empty: the selected objects
	objects: Vec<String>,
	/// Inputs by name; `{"attribute": ".select_face"}` hands over the selection
	inputs: Map<String, Json>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Which {
	/// Empty: the active object
	object: String,
	/// Name of the modifier. Empty: its first one with nodes
	modifier: String,
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Table {
	/// Empty: the active object
	object: String,
	/// point, edge, face, corner, curve, instance
	domain: String,
	/// Attributes to show. Empty: all of them
	columns: Vec<String>,
	/// First row
	start: usize,
	/// Rows, 1000 at most
	count: usize,
	/// The object before its modifiers
	original: bool,
}
impl Default for Table {
	fn default() -> Self {
		Table { object: String::new(), domain: "point".into(), columns: Vec::new(), start: 0, count: 20, original: false }
	}
}

fn find_group(doc: &Document, name: &str) -> Result<Id<NodeGroup>> {
	let n = name.strip_prefix("node_groups/").map(r3d_core::reflect::unseg).unwrap_or(name.into());
	let g = doc.lookup(DataKind::NodeGroup, &n).and_then(|g| g.id::<NodeGroup>()).ok_or_else(|| {
		let l: Vec<&str> = doc.node_groups.iter().filter(|g| g.1.nodes.kind == TreeKind::Geometry).map(|g| g.1.name.as_str()).collect();
		anyhow!("no node group '{n}'; there {}. nodes.library has ready ones", if l.is_empty() { "are none for geometry".into() } else { format!("are {}", l.join(", ")) })
	})?;
	if doc.node_groups.get(g).unwrap().nodes.kind != TreeKind::Geometry {
		bail!("'{n}' is no group for geometry");
	}
	Ok(g)
}
/// A group that hands its geometry through.
pub fn plain_group() -> NodeTree {
	let mut t = NodeTree::new(TreeKind::Geometry);
	for output in [false, true] {
		t.interface.push(IfaceSocket { name: "Geometry".into(), kind: "geometry".into(), output, ..Default::default() });
	}
	let i = t.add(Node { name: "Group Input".into(), kind: "group_input".into(), location: glam::Vec2::new(-200.0, 0.0), ..Default::default() });
	let o = t.add(Node { name: "Group Output".into(), kind: "group_output".into(), location: glam::Vec2::new(200.0, 0.0), ..Default::default() });
	t.link(i, "Geometry", o, "Geometry", false);
	t
}
/// Inputs from JSON, checked against the interface of the group.
fn read_inputs(doc: &Document, g: Id<NodeGroup>, given: &Map<String, Json>, into: &mut PropMap) -> Result<()> {
	let t = &doc.node_groups.get(g).unwrap().nodes;
	for (k, j) in given {
		if let Some(o) = k.strip_prefix(OUT) {
			if !t.interface.iter().any(|i| i.output && i.name == o) {
				bail!("the group has no output '{o}'");
			}
			into.insert(k.clone(), Value::from_json(j));
			continue;
		}
		let same = |i: &&IfaceSocket| !i.output && i.kind != "geometry" && i.name.eq_ignore_ascii_case(k);
		let i = t.interface.iter().find(same).with_context(|| format!("the group has no input '{k}'; it has {}", t.interface.iter().filter(|i| !i.output && i.kind != "geometry").map(|i| i.name.as_str()).collect::<Vec<_>>().join(", ")))?;
		if j.is_null() {
			into.remove(&i.name);
			continue;
		}
		let kind = SocketKind::from_name(&i.kind).unwrap_or_default();
		let v = match j.get("attribute") {
			Some(a) => Value::Map([("attribute".to_string(), Value::from_json(a))].into()),
			None => graph::cast(doc, kind, j).with_context(|| i.name.clone())?,
		};
		into.insert(i.name.clone(), v);
	}
	Ok(())
}
fn attach(doc: &mut Document, o: Id<Object>, g: Id<NodeGroup>, name: &str, params: PropMap, index: Option<usize>) -> String {
	let l = &mut doc.objects.get_mut(o).unwrap().modifiers;
	let mut n = name.to_string();
	for i in 1.. {
		if !l.iter().any(|m| m.name == n) {
			break;
		}
		n = format!("{name}.{i:03}");
	}
	let mut params = params;
	params.insert(GROUP.into(), Value::Ref(g.into()));
	let at = index.unwrap_or(l.len()).min(l.len());
	l.insert(at, Modifier { name: n.clone(), kind: KIND.into(), params, ..Default::default() });
	n
}
fn find_modifier(doc: &Document, o: Id<Object>, name: &str) -> Result<usize> {
	let x = doc.objects.get(o).unwrap();
	x.modifiers.iter().position(|m| m.kind == KIND && (name.is_empty() || m.name == name)).with_context(|| format!("'{}' has no nodes modifier{}", x.name, if name.is_empty() { String::new() } else { format!(" '{name}'") }))
}
fn options(doc: &Document) -> Options {
	Options { time: doc.active_scene().frame, render: false, aspect: 1.0, camera: Id::NONE }
}
fn has_data(doc: &Document, o: Id<Object>, needs: &str) -> bool {
	let k = doc.objects.get(o).and_then(|o| o.data).map(|d| d.kind);
	match needs {
		"curve" => k == Some(DataKind::Curve),
		"mesh" => k == Some(DataKind::Mesh),
		_ => matches!(k, Some(DataKind::Mesh | DataKind::Curve)),
	}
}
/// Finished geometry of an object at the present frame.
fn finished(s: &mut Session, o: Id<Object>) -> Option<Arc<Geometry>> {
	let doc = s.doc.clone();
	let opt = options(&doc);
	let ev = s.ext::<Evaluator>();
	let doc = ev.at(&doc, opt.time);
	let w = World::new(&doc);
	ev.geometry(&doc, &w, o, &opt)
}
fn cell(c: Cell) -> Json {
	let r = |x: f32| json!((x as f64 * 1e5).round() / 1e5);
	match c {
		Cell::Float(x) => r(x),
		Cell::Int(x) => json!(x),
		Cell::Bool(x) => json!(x),
		Cell::Vec(x) => json!(x.to_array().map(r)),
		Cell::Color(x) => json!(x.to_array().map(r)),
		Cell::Rot(x) => json!(r3d_nodes::field::to_euler(x).to_array().map(r)),
		Cell::Mat(x) => json!(x.to_cols_array().map(r)),
	}
}

/// The ready groups in the asset library.
fn source() -> Source {
	const NAME: &str = "Geometry Nodes";
	fn list() -> Vec<Asset> {
		let squares = include_str!("library_sheet.txt");
		library::list().iter().map(|r| Asset { description: r.doc.clone(), tags: if r.needs == "none" { Vec::new() } else { vec![r.needs.clone()] }, picture: assets::square("geometry", squares, &r.name), ..Asset::new(NAME, &r.category, &r.name, "node_group") }).collect()
	}
	fn add(s: &mut Session, a: &Asset, p: &Place) -> Result<Json> {
		ready(s, Library { name: a.name.clone(), objects: p.objects.clone(), location: p.location.unwrap_or_default(), ..Default::default() })
	}
	Source { name: NAME, list, add, sheet: Some(("geometry", include_bytes!("library_sheet.jpg"), 128)) }
}
pub fn register(r: &mut Registry) {
	crate::init();
	assets::register_source(source());
	r.add::<Add, _, _>("nodes.add", "Add Geometry Nodes", "Put a geometry node group on objects as a modifier. Without a group a new one is made; edit it with the node.* commands under node_groups/<name>.", |s, a| {
		let l = s.targets(&a.objects)?;
		let g = if a.group.is_empty() {
			let name = if a.name.is_empty() { "Geometry Nodes" } else { &a.name };
			s.doc.add(NodeGroup { name: name.into(), nodes: plain_group(), ..Default::default() })
		} else {
			find_group(&s.doc, &a.group)?
		};
		let mut p = PropMap::new();
		read_inputs(&s.doc, g, &a.inputs, &mut p)?;
		let label = if a.name.is_empty() { s.doc.node_groups.get(g).unwrap().name.clone() } else { a.name.clone() };
		let mut out = Vec::new();
		for o in l {
			let m = attach(&mut s.doc, o, g, &label, p.clone(), a.index);
			out.push(json!({ "object": s.doc.objects.get(o).unwrap().name, "modifier": m }));
		}
		if out.is_empty() {
			bail!("no object is selected");
		}
		Ok(json!({ "group": s.doc.path_of(g.into()), "modifiers": out }))
	})
	.menu("Object/Modifiers");
	r.add::<Set, _, _>("nodes.set", "Set Node Inputs", "Change inputs of a nodes modifier, or the group it runs.", |s, a| {
		let o = s.object(&a.object)?;
		let i = find_modifier(&s.doc, o, &a.modifier)?;
		let mut p = s.doc.objects.get(o).unwrap().modifiers[i].params.clone();
		if !a.group.is_empty() {
			let g = find_group(&s.doc, &a.group)?;
			p.insert(GROUP.into(), Value::Ref(g.into()));
		}
		let g = p.get(GROUP).and_then(|v| v.as_ref()).and_then(|r| r.id::<NodeGroup>()).filter(|g| s.doc.node_groups.get(*g).is_some()).context("the modifier has no node group")?;
		read_inputs(&s.doc, g, &a.inputs, &mut p)?;
		s.doc.objects.get_mut(o).unwrap().modifiers[i].params = p;
		Ok(json!({ "modifier": s.doc.objects.get(o).unwrap().modifiers[i].name }))
	});
	r.add::<Which, _, _>("nodes.report", "Node Report", "Inputs of a nodes modifier with their present values, warnings of its nodes, the slowest nodes and what comes out.", report).no_undo();
	r.add::<Table, _, _>("nodes.table", "Attribute Table", "Values of the attributes of an object after its modifiers, as rows.", table).no_undo();
	r.add::<Library, _, _>("nodes.library", "Node Library", "Ready geometry node groups: scatter, array on curve, cables, chain, fence, building, terrain, rock, ivy, voxels, pipes, grass, stairs and more. Without a name it lists them with their inputs.", ready).menu("Add/Geometry Nodes");
	r.add::<Tool, _, _>("nodes.tool", "Run Node Tool", "Run a geometry node group once on the mesh or curve of objects and keep the result.", tool);
	r.add::<NoParams, _, _>("nodes.clear_simulation", "Clear Simulations", "Forget the frames of all simulation zones; they are worked out anew from the first frame.", |s, _| {
		let (n, b) = nodes::zones::stored();
		nodes::zones::clear();
		s.ext::<Evaluator>().clear();
		Ok(json!({ "frames": n, "megabytes": b >> 20 }))
	})
	.no_undo();
}

fn report(s: &mut Session, a: Which) -> Result<Json> {
	let o = s.object(&a.object)?;
	let i = find_modifier(&s.doc, o, &a.modifier)?;
	let m = s.doc.objects.get(o).unwrap().modifiers[i].clone();
	let g = m.params.get(GROUP).and_then(|v| v.as_ref()).and_then(|r| r.id::<NodeGroup>());
	let mut inputs = Map::new();
	if let Some(g) = g.and_then(|g| s.doc.node_groups.get(g)) {
		for i in g.nodes.interface.iter().filter(|i| !i.output && i.kind != "geometry") {
			inputs.insert(i.name.clone(), json!({ "value": s.doc.to_json(m.params.get(&i.name).unwrap_or(&i.default)), "kind": i.kind, "desc": i.desc }));
		}
	}
	// ask again with the clock running
	modifier::MEASURE.store(true, std::sync::atomic::Ordering::Relaxed);
	s.ext::<Evaluator>().clear();
	let out = finished(s, o);
	modifier::MEASURE.store(false, std::sync::atomic::Ordering::Relaxed);
	let r = modifier::report(o, &m.name).unwrap_or_default();
	let made = out.map(|g| {
		let g = modifier::from_geometry(&g, None);
		let c = g.element_counts();
		json!({ "vertices": c[0], "edges": c[1], "faces": c[2], "curves": c[5], "points": c[6], "instances": c[7], "volume": g.volume.is_some() })
	});
	Ok(json!({
		"modifier": m.name,
		"group": g.map(|g| s.doc.path_of(g.into())),
		"inputs": inputs,
		"warnings": r.warnings.iter().map(|w| json!({ "node": w.node, "text": w.text, "error": w.error })).collect::<Vec<_>>(),
		"milliseconds": (r.seconds * 1e5).round() / 100.0,
		"slowest": r.times.iter().take(12).map(|t| json!([t.0, (t.1 * 1e5).round() / 100.0])).collect::<Vec<_>>(),
		"result": made,
	}))
}
fn table(s: &mut Session, a: Table) -> Result<Json> {
	if !Dom::NAMES.contains(&a.domain.as_str()) {
		bail!("no domain '{}'; there are {}", a.domain, Dom::NAMES.join(", "));
	}
	let o = s.object(&a.object)?;
	let g = if a.original { base_of(&s.doc, o).map(Arc::new) } else { finished(s, o).map(|g| Arc::new(modifier::from_geometry(&g, None))) };
	let g = g.context("the object has no geometry")?;
	let mut parts = Vec::new();
	for at in g.places(Dom::parse(&a.domain)) {
		let part = match at.on {
			On::Mesh(_) => "mesh",
			On::Cloud => "points",
			On::Instance => "instances",
			_ => "curves",
		};
		let mut names: Vec<String> = vec!["position".into()];
		match at.on {
			On::Mesh(d) => names.extend(g.mesh.iter().flat_map(|m| m.attrs.iter().filter(|a| a.1.domain == d).map(|a| a.0.clone()))),
			On::Point => names.extend(g.curves.iter().flat_map(|c| c.point.keys().cloned())),
			On::Spline => names.extend(g.curves.iter().flat_map(|c| c.curve.keys().cloned())),
			On::Cloud => names.extend(g.points.iter().flat_map(|c| c.attrs.keys().cloned())),
			On::Instance => {
				names.extend(["rotation".into(), "scale".into()]);
				names.extend(g.inst.iter().flat_map(|c| c.attrs.keys().cloned()));
			}
		}
		if !a.columns.is_empty() {
			names = a.columns.clone();
		}
		let n = at.len();
		let rows = a.start.min(n)..(a.start + a.count.min(1000)).min(n);
		let mut cols = Map::new();
		for k in names {
			let c: Option<Col> = match at.on {
				On::Mesh(d) => g.mesh.as_ref().and_then(|m| m.attrs.get(&k).filter(|a| a.domain == d).map(|a| col_of(&a.data))),
				_ => None,
			}
			.or_else(|| at.named(&k).map(|a| a.col(n)));
			match c {
				Some(c) => cols.insert(k, rows.clone().map(|i| cell(c.get(i))).collect::<Vec<_>>().into()),
				None => cols.insert(k, Json::Null),
			};
		}
		parts.push(json!({ "part": part, "length": n, "start": rows.start, "columns": cols }));
	}
	Ok(json!({ "domain": a.domain, "parts": parts }))
}
fn ready(s: &mut Session, a: Library) -> Result<Json> {
	if a.name.is_empty() {
		let l: Vec<Json> = library::list().iter().map(|r| json!({ "name": r.name, "category": r.category, "needs": r.needs, "doc": r.doc, "inputs": r.inputs.as_object().map(|i| i.iter().map(|(k, v)| (k.clone(), v["default"].clone())).collect::<Map<_, _>>()) })).collect();
		return Ok(json!({ "groups": l }));
	}
	let r = library::find(&a.name)?;
	let g = library::add(&mut s.doc, r, a.copy)?;
	let path = s.doc.path_of(g.into());
	if !a.assign {
		return Ok(json!({ "group": path }));
	}
	let mut p = PropMap::new();
	read_inputs(&s.doc, g, &a.inputs, &mut p)?;
	let mut l = if a.objects.is_empty() && r.needs == "none" { Vec::new() } else { s.targets(&a.objects).unwrap_or_default() };
	if a.objects.is_empty() {
		l.retain(|o| has_data(&s.doc, *o, &r.needs));
	} else if let Some(o) = l.iter().find(|o| !has_data(&s.doc, **o, &r.needs)) {
		bail!("'{}' works on a {}, and '{}' is none", r.name, r.needs, s.doc.objects.get(*o).unwrap().name);
	}
	if l.is_empty() {
		let data = match r.needs.as_str() {
			"none" => s.doc.add(Mesh { name: r.name.clone(), ..Default::default() }).into(),
			"curve" => {
				let points = [[-3.0, -0.6, 0.0], [-1.0, 0.8, 0.0], [1.0, -0.8, 0.0], [3.0, 0.6, 0.0]].map(|p| r3d_core::CurvePoint { co: Vec3::from(p), ..Default::default() }).to_vec();
				let c = Curve { name: r.name.clone(), splines: vec![Spline { kind: SplineKind::CatmullRom, points, resolution: 24, ..Default::default() }], ..Default::default() };
				s.doc.add(c).into()
			}
			_ => bail!("'{}' needs a mesh: select an object", r.name),
		};
		let o = s.doc.spawn(Object { name: r.name.clone(), data: Some(data), location: Vec3::from(a.location), ..Default::default() }, None);
		s.doc.select_only(&[o]);
		l.push(o);
	}
	let mut out = Vec::new();
	for o in l {
		let m = attach(&mut s.doc, o, g, &r.name, p.clone(), None);
		out.push(json!({ "object": s.doc.objects.get(o).unwrap().name, "modifier": m }));
	}
	Ok(json!({ "group": path, "modifiers": out }))
}
/// The data of an object as geometry, before its modifiers.
fn base_of(doc: &Document, o: Id<Object>) -> Option<Geo> {
	let x = doc.objects.get(o)?;
	let worn = modifier::worn(doc, o);
	let g = if let Some(m) = x.data_id::<Mesh>().and_then(|m| doc.meshes.get(m)) {
		Geometry { mesh: Some(m.clone()), ..Default::default() }
	} else {
		Geometry { curves: Some(x.data_id::<Curve>().and_then(|c| doc.curves.get(c))?.clone()), ..Default::default() }
	};
	Some(modifier::from_geometry(&g, Some(&worn)))
}
fn tool(s: &mut Session, a: Tool) -> Result<Json> {
	let g = find_group(&s.doc, &a.group)?;
	let mut p = PropMap::new();
	read_inputs(&s.doc, g, &a.inputs, &mut p)?;
	let l = s.targets(&a.objects)?;
	if l.is_empty() {
		bail!("no object is selected");
	}
	let doc = s.doc.clone();
	let opt = options(&doc);
	let world = World::new(&doc);
	let tree = &doc.node_groups.get(g).unwrap().nodes;
	let mut notes = Vec::new();
	let mut made = Vec::new();
	for o in &l {
		let name = doc.objects.get(*o).unwrap().name.clone();
		let base = base_of(&doc, *o).with_context(|| format!("'{name}' has neither a mesh nor a curve"))?;
		let ev = s.ext::<Evaluator>();
		let (m, f) = (|x| world.matrix(x), |x| ev.geometry(&doc, &world, x, &opt));
		let host = modifier::World::new(&doc, *o, opt.time, false, &m, &f);
		let r = modifier::run(&doc, tree, &base, &p, &host)?;
		notes.extend(r.warnings.iter().map(|w| json!({ "object": name, "node": w.node, "text": w.text, "error": w.error })));
		let look = nodes::look(&host);
		made.push((*o, realize_all(&r.geo, &look)));
	}
	let mut done = Vec::new();
	for (o, g) in made {
		let slots = modifier::worn(&s.doc, o);
		let g = modifier::to_geometry(&g, &slots, true);
		let x = s.doc.objects.get(o).unwrap();
		let name = x.name.clone();
		if let Some(id) = x.data_id::<Mesh>() {
			let old = s.doc.meshes.get(id).unwrap();
			let mut m = g.mesh.unwrap_or_default();
			(m.name, m.props) = (old.name.clone(), old.props.clone());
			if m.materials.is_empty() {
				m.materials = old.materials.clone();
			}
			done.push(json!({ "object": name, "vertices": m.verts(), "faces": m.faces() }));
			*s.doc.meshes.get_mut(id).unwrap() = m;
		} else if let Some(id) = x.data_id::<Curve>() {
			let old = s.doc.curves.get(id).unwrap();
			match g.curves {
				Some(mut c) => {
					(c.name, c.props) = (old.name.clone(), old.props.clone());
					done.push(json!({ "object": name, "curves": c.splines.len() }));
					*s.doc.curves.get_mut(id).unwrap() = c;
				}
				None => {
					// the curve has become something else
					let m = g.mesh.with_context(|| format!("nothing is left of '{name}'"))?;
					done.push(json!({ "object": name, "vertices": m.verts(), "faces": m.faces() }));
					let id = s.doc.add(Mesh { name: old.name.clone(), ..m });
					s.doc.objects.get_mut(o).unwrap().data = Some(id.into());
				}
			}
		}
	}
	Ok(json!({ "objects": done, "warnings": notes }))
}
