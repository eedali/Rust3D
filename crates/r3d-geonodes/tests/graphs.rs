//! Whole graphs, built and used the way a window or an agent does it, with numbers that can be worked out by hand.
use glam::Vec3;
use r3d_core::*;
use r3d_eval::{Evaluator, Options, World};
use r3d_geom::prim;
use serde_json::{Value as Json, json};
use std::sync::Arc;

fn session() -> Session {
	let mut r = command::Registry::default();
	commands::register(&mut r);
	r3d_nodes::register(&mut r);
	r3d_geonodes::register(&mut r);
	Session::new(Arc::new(r))
}
fn run(s: &mut Session, id: &str, p: Json) -> Json {
	s.run(id, p.clone()).unwrap_or_else(|e| panic!("{id} {p}: {e:#}"))
}
/// An object with a group of its own on it.
fn thing(s: &mut Session, name: &str, m: Mesh, nodes: Json, interface: Json) {
	let m = s.doc.add(Mesh { name: name.into(), ..m });
	s.doc.spawn(Object::new(name, Some(m.into())), None);
	run(s, "node.build", json!({"tree": format!("node_groups/{name}"), "kind": "geometry", "clear": true, "nodes": nodes, "interface": interface}));
	run(s, "nodes.add", json!({"objects": [name], "group": name}));
}
fn geometry_out() -> Json {
	json!([{"name": "Geometry", "kind": "geometry"}, {"name": "Geometry", "kind": "geometry", "output": true}])
}
/// The mesh an object ends as.
fn mesh(s: &mut Session, name: &str) -> Mesh {
	let o = s.object(name).unwrap();
	let opt = Options { time: s.doc.active_scene().frame, render: false, aspect: 1.0, camera: Id::NONE };
	let doc = s.doc.clone();
	let e = s.ext::<Evaluator>().scene(&doc, &opt);
	assert!(e.errors.is_empty(), "{:?}", e.errors);
	let i = e.instances.iter().find(|i| i.root == o).unwrap_or_else(|| panic!("{name} shows nothing"));
	r3d_geonodes::Geo::from(i.mesh.src.clone()).check().unwrap();
	i.mesh.src.clone()
}
fn column(s: &mut Session, name: &str, dom: &str, attr: &str) -> Vec<Json> {
	let t = run(s, "nodes.table", json!({"object": name, "domain": dom, "columns": [attr], "count": 1000}));
	t["parts"][0]["columns"][attr].as_array().unwrap_or_else(|| panic!("no {attr}: {t}")).clone()
}
fn numbers(v: &[Json]) -> Vec<f64> {
	v.iter().map(|v| v.as_f64().unwrap()).collect()
}
fn top(m: &Mesh) -> f32 {
	m.positions.iter().map(|p| p.z).fold(f32::MIN, f32::max)
}

#[test]
fn repeat_runs_round_after_round() {
	let mut s = session();
	// each round lifts by 1 + the round, and doubles a number: 1+2+3+4 = 10, 2^4 = 16
	thing(
		&mut s,
		"Lift",
		prim::plane(1.0),
		json!({
			"a": ["repeat_input", {"Geometry": "$Geometry", "Iterations": "$Rounds", "Value": 1}],
			"z": ["math", {"operation": "add", "A": "@a.Iteration", "B": 1}], "v": ["combine_xyz", {"Z": "@z"}],
			"m": ["set_position", {"Geometry": "@a.Geometry", "Offset": "@v"}], "d": ["math", {"operation": "multiply", "A": "@a.Value", "B": 2}],
			"b": ["repeat_output", {"items": [["Geometry", "geometry"], ["Value", "float"]], "Geometry": "@m", "Value": "@d"}],
			"n": ["store_named_attribute", {"Geometry": "@b.Geometry", "Name": "double", "Value": "@b.Value"}],
			"out": ["group_output", {"Geometry": "@n"}]
		}),
		json!([{"name": "Geometry", "kind": "geometry"}, {"name": "Rounds", "kind": "int", "default": 4}, {"name": "Geometry", "kind": "geometry", "output": true}]),
	);
	assert_eq!(top(&mesh(&mut s, "Lift")), 10.0);
	assert_eq!(numbers(&column(&mut s, "Lift", "point", "double")), [16.0; 4]);
	run(&mut s, "nodes.set", json!({"object": "Lift", "inputs": {"Rounds": 2}}));
	assert_eq!(top(&mesh(&mut s, "Lift")), 3.0);
	run(&mut s, "nodes.set", json!({"object": "Lift", "inputs": {"Rounds": 0}}));
	assert_eq!(top(&mesh(&mut s, "Lift")), 0.0);
	// null goes back to the default
	run(&mut s, "nodes.set", json!({"object": "Lift", "inputs": {"rounds": null}}));
	assert_eq!(top(&mesh(&mut s, "Lift")), 10.0);
	let e = s.run("nodes.set", json!({"object": "Lift", "inputs": {"Round": 2}})).unwrap_err();
	assert!(format!("{e:#}").contains("Rounds"), "{e:#}");
}

#[test]
fn simulation_goes_from_frame_to_frame() {
	let mut s = session();
	thing(
		&mut s,
		"Rise",
		prim::plane(1.0),
		json!({
			"a": ["simulation_input", {"Geometry": "$Geometry"}],
			"v": ["combine_xyz", {"Z": "$Speed"}], "m": ["set_position", {"Geometry": "@a.Geometry", "Offset": "@v"}],
			"b": ["simulation_output", {"Geometry": "@m"}], "out": ["group_output", {"Geometry": "@b.Geometry"}]
		}),
		json!([{"name": "Geometry", "kind": "geometry"}, {"name": "Speed", "kind": "float", "default": 0.5}, {"name": "Geometry", "kind": "geometry", "output": true}]),
	);
	let first = s.doc.active_scene().frame_start as f64;
	let at = |s: &mut Session, f: f64| {
		let id = s.doc.scene;
		s.doc.get_mut(id).unwrap().frame = f;
		top(&mesh(s, "Rise"))
	};
	assert_eq!(at(&mut s, first), 0.5);
	assert_eq!(at(&mut s, first + 9.0), 5.0, "a jump works out the frames between");
	assert_eq!(at(&mut s, first + 3.0), 2.0, "and back");
	assert_eq!(at(&mut s, first - 5.0), 0.0, "before the start there is only what comes in");
	assert!(r3d_geonodes::nodes::zones::stored().0 >= 10);
	run(&mut s, "nodes.set", json!({"object": "Rise", "inputs": {"Speed": 1.0}}));
	assert_eq!(at(&mut s, first + 9.0), 10.0, "an edit starts it anew");
	// an edit of the graph too
	run(&mut s, "node.set", json!({"tree": "node_groups/Rise", "node": "v", "set": {"X": 1.0}}));
	let m = mesh(&mut s, "Rise");
	assert!(m.positions.iter().all(|p| p.x > 9.0), "{:?}", m.positions);
	run(&mut s, "nodes.clear_simulation", json!({}));
	assert_eq!(at(&mut s, first + 1.0), 2.0);
}

#[test]
fn for_each_element() {
	let mut s = session();
	// a cube on every face, as high as its number; each face learns how high
	thing(
		&mut s,
		"Bars",
		prim::grid(1.0, 2, 1),
		json!({
			"p": "input_position", "i": "input_index",
			"a": ["for_each_input", {"Geometry": "$Geometry", "Where": "@p", "Number": "@i"}],
			"h": ["math", {"operation": "add", "A": "@a.Number", "B": 1}], "size": ["combine_xyz", {"X": 0.1, "Y": 0.1, "Z": "@h"}],
			"c": ["mesh_cube", {"Size": "@size"}], "t": ["transform_geometry", {"Geometry": "@c.Mesh", "Translation": "@a.Where"}], "q": "input_index",
			"b": ["for_each_output", {"domain": "face", "inputs": [["Where", "vector"], ["Number", "int"]], "items": [["High", "float"]], "generated": [["Corner", "float"]], "High": "@h", "Geometry": "@t", "Corner": "@q"}],
			"f": ["store_named_attribute", {"Geometry": "@b.Geometry", "domain": "face", "Name": "high", "Value": "@b.High"}],
			"g": ["store_named_attribute", {"Geometry": "@b.Generated Geometry", "Name": "corner", "Value": "@b.Corner"}],
			"j": ["join_geometry", {"Geometry": ["@f", "@g"]}], "out": ["group_output", {"Geometry": "@j"}]
		}),
		geometry_out(),
	);
	let m = mesh(&mut s, "Bars");
	assert_eq!((m.verts(), m.faces()), (6 + 16, 2 + 12));
	assert_eq!(top(&m), 1.0, "half of the second cube");
	assert_eq!(numbers(&column(&mut s, "Bars", "face", "high"))[..2], [1.0, 2.0]);
	let c = numbers(&column(&mut s, "Bars", "point", "corner"));
	assert_eq!(c[6..], [(0..8).map(|i| i as f64).collect::<Vec<_>>(), (0..8).map(|i| i as f64).collect()].concat(), "numbered cube by cube");
}

#[test]
fn attributes_in_and_out() {
	let mut s = session();
	let mut m = prim::grid(2.0, 2, 2);
	let n = m.verts();
	m.set_attr("paint", Domain::Vertex, AttrData::F32((0..n).map(|i| i as f32).collect()));
	thing(
		&mut s,
		"Field",
		m,
		json!({
			"v": ["combine_xyz", {"Z": "$High"}], "m": ["set_position", {"Geometry": "$Geometry", "Offset": "@v"}],
			"n": "input_normal", "l": ["math", {"operation": "multiply", "A": "$High", "B": 3}],
			"out": ["group_output", {"Geometry": "@m", "Triple": "@l"}]
		}),
		json!([{"name": "Geometry", "kind": "geometry"}, {"name": "High", "kind": "float", "default": 1}, {"name": "Geometry", "kind": "geometry", "output": true}, {"name": "Triple", "kind": "float", "output": true}]),
	);
	assert_eq!(top(&mesh(&mut s, "Field")), 1.0);
	run(&mut s, "nodes.set", json!({"object": "Field", "inputs": {"High": {"attribute": "paint"}, "out.Triple": {"attribute": "three", "domain": "point"}}}));
	let g = mesh(&mut s, "Field");
	assert!(g.positions.iter().enumerate().all(|(i, p)| p.z == i as f32), "{:?}", g.positions);
	assert_eq!(numbers(&column(&mut s, "Field", "point", "three")), (0..n).map(|i| i as f64 * 3.0).collect::<Vec<_>>());
	let e = s.run("nodes.set", json!({"object": "Field", "inputs": {"out.Nothing": "x"}})).unwrap_err();
	assert!(format!("{e:#}").contains("no output"), "{e:#}");
	// the values before the modifier are there too
	let t = run(&mut s, "nodes.table", json!({"object": "Field", "original": true, "start": 2, "count": 3}));
	assert_eq!(t["parts"][0]["columns"]["paint"], json!([2.0, 3.0, 4.0]));
}

#[test]
fn materials_keep_their_slots() {
	let mut s = session();
	for m in ["Red", "Green", "Blue"] {
		run(&mut s, "material.new", json!({"name": m, "assign": false}));
	}
	thing(
		&mut s,
		"Wear",
		prim::cube(1.0),
		json!({
			"i": "input_index", "c": ["compare", {"operation": "less_than", "A": "@i", "B": 2}],
			"a": ["set_material", {"Geometry": "$Geometry", "Selection": "@c", "Material": "Blue"}],
			"b": ["mesh_cube", {}], "d": ["set_material", {"Geometry": "@b.Mesh", "Material": "Green"}],
			"j": ["join_geometry", {"Geometry": ["@a", "@d"]}], "out": ["group_output", {"Geometry": "@j"}]
		}),
		geometry_out(),
	);
	let red = s.doc.find::<Material>("Red").unwrap();
	let o = s.object("Wear").unwrap();
	run(&mut s, "object.select", json!({"objects": ["Wear"]}));
	let id = s.doc.objects.get(o).unwrap().data_id::<Mesh>().unwrap();
	s.doc.meshes.get_mut(id).unwrap().materials = vec![red];
	let m = mesh(&mut s, "Wear");
	let names: Vec<&str> = m.materials.iter().map(|m| s.doc.materials.get(*m).map_or("", |m| m.name.as_str())).collect();
	assert_eq!(names[0], "Red", "the slot of the object stays the first: {names:?}");
	let of = |f: usize| names[m.material_of(f)];
	assert_eq!((0..12).map(of).collect::<Vec<_>>(), [["Blue"; 2].as_slice(), &["Red"; 4], &["Green"; 6]].concat());
}

#[test]
fn tools_change_the_data() {
	let mut s = session();
	thing(
		&mut s,
		"Tool",
		prim::cube(2.0),
		json!({
			"e": ["extrude_mesh", {"Mesh": "$Geometry", "Selection": "$Selection", "Offset Scale": 1.0}], "out": ["group_output", {"Geometry": "@e.Mesh"}]
		}),
		json!([{"name": "Geometry", "kind": "geometry"}, {"name": "Selection", "kind": "bool", "default": true}, {"name": "Geometry", "kind": "geometry", "output": true}]),
	);
	let o = s.object("Tool").unwrap();
	s.doc.objects.get_mut(o).unwrap().modifiers.clear();
	let id = s.doc.objects.get(o).unwrap().data_id::<Mesh>().unwrap();
	s.doc.meshes.get_mut(id).unwrap().set_attr(".select_face", Domain::Face, AttrData::Bool(vec![1, 0, 0, 0, 0, 0].into()));
	let steps = s.history().0.len();
	let r = run(&mut s, "nodes.tool", json!({"group": "Tool", "objects": ["Tool"], "inputs": {"Selection": {"attribute": ".select_face"}}}));
	assert_eq!(r["objects"][0]["faces"], 10);
	assert_eq!(s.history().0.len(), steps + 1);
	let m = s.doc.meshes.get(id).unwrap();
	assert_eq!((m.verts(), m.faces()), (12, 10));
	m.check().unwrap();
	run(&mut s, "edit.undo", json!({}));
	assert_eq!(s.doc.meshes.get(id).unwrap().faces(), 6);
	// the same with the nodes made for it; the new faces end up selected
	run(
		&mut s,
		"node.build",
		json!({"tree": "node_groups/Tool", "clear": true, "interface": geometry_out(), "nodes": {
			"s": "tool_selection", "e": ["extrude_mesh", {"Mesh": "$Geometry", "Selection": "@s.Selection"}], "x": ["set_selection", {"domain": "face", "Geometry": "@e.Mesh", "Selection": "@e.Side"}],
			"out": ["group_output", {"Geometry": "@x"}]
		}}),
	);
	run(&mut s, "nodes.tool", json!({"group": "Tool", "objects": ["Tool"]}));
	let m = s.doc.meshes.get(id).unwrap();
	let count = |n: &str| m.bools(n).unwrap().iter().filter(|x| **x != 0).count();
	assert_eq!((m.faces(), count(".select_face"), count(".select_vert"), count(".select_edge")), (10, 4, 8, 12));
}

#[test]
fn edits_and_other_objects_are_noticed() {
	let mut s = session();
	thing(&mut s, "Far", prim::cube(1.0), json!({"out": ["group_output", {"Geometry": "$Geometry"}]}), geometry_out());
	thing(
		&mut s,
		"Copy",
		prim::cube(1.0),
		json!({
			"o": ["geo_object_info", {"Object": "Far", "space": "relative"}], "s": ["mesh_grid", {"Vertices X": 3, "Vertices Y": 3}],
			"j": ["join_geometry", {"Geometry": ["@o.Geometry", "@s.Mesh"]}], "out": ["group_output", {"Geometry": "@j"}]
		}),
		geometry_out(),
	);
	assert_eq!(mesh(&mut s, "Copy").verts(), 8 + 9);
	let doc = s.doc.clone();
	let opt = Options { time: 1.0, render: false, aspect: 1.0, camera: Id::NONE };
	let o = s.object("Copy").unwrap();
	let ev = Evaluator::new();
	let a = ev.mesh_at(&doc, &World::new(&doc), o, &opt).unwrap();
	// a node that is only moved changes nothing
	run(&mut s, "node.move", json!({"tree": "node_groups/Copy", "nodes": ["s"], "offset": [100, 0]}));
	assert!(Arc::ptr_eq(&a, &ev.mesh_at(&s.doc, &World::new(&s.doc), o, &opt).unwrap()), "worked out again for nothing");
	run(&mut s, "node.set", json!({"tree": "node_groups/Copy", "node": "s", "set": {"Vertices X": 5}}));
	assert_eq!(mesh(&mut s, "Copy").verts(), 8 + 15);
	// the other object's own graph
	run(&mut s, "node.build", json!({"tree": "node_groups/Far", "nodes": {"i": ["mesh_grid", {"Vertices X": 2, "Vertices Y": 2}], "out": {"set": {"Geometry": "@i.Mesh"}}}}));
	assert_eq!(mesh(&mut s, "Copy").verts(), 4 + 15);
	// and its place
	let f = s.object("Far").unwrap();
	s.doc.objects.get_mut(f).unwrap().location = Vec3::new(0.0, 0.0, 7.0);
	assert_eq!(top(&mesh(&mut s, "Copy")), 7.0);
}

#[test]
fn nodes_warn_by_name() {
	let mut s = session();
	thing(
		&mut s,
		"Bad",
		prim::cube(1.0),
		json!({
			"Empty": ["geo_object_info", {}], "Curve To Mesh": ["resample_curve", {"Curve": "$Geometry", "mode": "count", "Count": 0}],
			"Named": ["named_attribute", {"Name": "no such thing"}], "S": ["store_named_attribute", {"Geometry": "$Geometry", "Name": "", "Value": "@Named.Attribute"}],
			"j": ["join_geometry", {"Geometry": ["@Empty.Geometry", "@Curve To Mesh", "@S"]}], "out": ["group_output", {"Geometry": "@j"}]
		}),
		geometry_out(),
	);
	let r = run(&mut s, "nodes.report", json!({"object": "Bad"}));
	let w = r["warnings"].as_array().unwrap();
	assert!(!w.is_empty(), "{r}");
	assert!(w.iter().all(|w| ["Empty", "Curve To Mesh", "Named", "S"].iter().any(|n| w["node"].as_str().unwrap().ends_with(n))), "{w:?}");
	assert_eq!(r["result"]["faces"], 12, "the rest still works");
	assert!(r["slowest"].as_array().unwrap().len() > 3);
}

#[test]
fn groups_in_groups_and_curves() {
	let mut s = session();
	run(
		&mut s,
		"node.build",
		json!({"tree": "node_groups/Tube", "kind": "geometry", "clear": true, "nodes": {
			"p": ["curve_circle", {"Resolution": 8, "Radius": "$Radius"}], "t": ["curve_to_mesh", {"Curve": "$Curve", "Profile Curve": "@p.Curve"}], "out": ["group_output", {"Mesh": "@t.Mesh"}]
		}, "interface": [{"name": "Curve", "kind": "geometry"}, {"name": "Radius", "kind": "float", "default": 0.1}, {"name": "Mesh", "kind": "geometry", "output": true}]}),
	);
	thing(
		&mut s,
		"Pipe",
		prim::cube(1.0),
		json!({
			"l": ["curve_line", {"End": [0, 0, 4]}], "r": ["resample_curve", {"Curve": "@l", "mode": "count", "Count": 5}],
			"a": {"kind": "group", "group": "Tube", "set": {"Curve": "@r", "Radius": 0.5}},
			"out": ["group_output", {"Geometry": "@a.Mesh"}]
		}),
		geometry_out(),
	);
	let m = mesh(&mut s, "Pipe");
	assert_eq!((m.verts(), m.faces()), (40, 32));
	assert_eq!(top(&m), 4.0);
	assert!(m.positions.iter().all(|p| (p.truncate().length() - 0.5).abs() < 1e-5));
	// an edit two groups down
	run(&mut s, "node.set", json!({"tree": "node_groups/Tube", "node": "p", "set": {"Resolution": 6}}));
	assert_eq!(mesh(&mut s, "Pipe").verts(), 30);
}

#[test]
fn a_region_is_extruded_as_one() {
	let mut s = session();
	// the four middle faces of a 4 by 4 grid go up together: 9 new vertices, 8 sides
	thing(
		&mut s,
		"Raise",
		prim::grid(4.0, 4, 4),
		json!({
			"p": "input_position", "l": ["vector_math", {"operation": "length", "A": "@p.Position"}], "c": ["compare", {"operation": "less_than", "A": "@l.Value", "B": 1.0}],
			"e": ["extrude_mesh", {"Mesh": "$Geometry", "Selection": "@c", "Offset Scale": 0.5, "Individual": false}],
			"t": ["store_named_attribute", {"Geometry": "@e.Mesh", "domain": "face", "data_type": "bool", "Name": "top", "Value": "@e.Top"}],
			"u": ["store_named_attribute", {"Geometry": "@t.Geometry", "domain": "face", "data_type": "bool", "Name": "side", "Value": "@e.Side"}],
			"out": ["group_output", {"Geometry": "@u"}]
		}),
		geometry_out(),
	);
	let m = mesh(&mut s, "Raise");
	// one vertex in the middle had only raised faces, so its old place is gone
	assert_eq!((m.verts(), m.faces()), (25 - 1 + 9, 16 + 8));
	assert_eq!(top(&m), 0.5);
	// a closed sheet: vertices - edges + faces = 1
	assert_eq!(m.verts() as i32 - m.edges.len() as i32 + m.faces() as i32, 1);
	let count = |s: &mut Session, n: &str| column(s, "Raise", "face", n).iter().filter(|x| **x == json!(true)).count();
	assert_eq!((count(&mut s, "top"), count(&mut s, "side")), (4, 8));
}
/// Words out of numbers, letters out of words, plates out of letters.
#[test]
fn letters_from_a_number() {
	let mut s = session();
	thing(
		&mut s,
		"Sign",
		prim::grid(1.0, 1, 1),
		json!({
			"v": ["value_to_string", {"Value": 10.5, "Decimals": 1}],
			"c": ["string_to_curves", {"String": "@v.String", "Size": 2.0}],
			"r": ["realize_instances", {"Geometry": "@c.Curve Instances"}],
			"f": ["fill_curve", {"Curve": "@r.Geometry"}],
			"out": ["group_output", {"Geometry": "@f.Mesh"}]
		}),
		geometry_out(),
	);
	let m = mesh(&mut s, "Sign");
	let (a, b) = m.bounds().unwrap();
	// four signs on the line, digits a good two thirds of the size high
	assert!((1.3..1.6).contains(&(b.y - a.y)) && b.x > 3.0 && b.x < 6.0 && a.y.abs() < 0.1, "{a} {b}");
}
#[test]
fn items_of_lists_and_dots_in_names() {
	let mut s = session();
	run(&mut s, "node.new_group", json!({"name": "G", "kind": "geometry"}));
	let t = "node_groups/G";
	run(&mut s, "node.add", json!({"tree": t, "kind": "menu_switch", "name": "Pick.me", "set": {"data_type": "float"}}));
	run(&mut s, "node.add", json!({"tree": t, "kind": "input_id", "name": "Id"}));
	let r = run(&mut s, "node.item_add", json!({"tree": t, "node": "Pick.me", "name": "A.1"}));
	assert_eq!(r["item"], "A.1", "{r}");
	run(&mut s, "node.link", json!({"tree": t, "from": "Id", "to": "Pick.me.A.1"}));
	run(&mut s, "node.add", json!({"tree": t, "kind": "index_switch", "name": "Nth", "set": {"data_type": "vector", "1": [1, 2, 3]}}));
	let g = |s: &Session| s.doc.node_groups.get(s.doc.find::<r3d_core::NodeGroup>("G").unwrap()).unwrap().nodes.clone();
	assert!(g(&s).links.iter().any(|l| l.to_socket == "A.1"));
	run(&mut s, "node.item_set", json!({"tree": t, "node": "Pick.me", "item": "A.1", "rename": "C"}));
	assert!(g(&s).links.iter().any(|l| l.to_socket == "C"), "links follow");
	run(&mut s, "node.item_remove", json!({"tree": t, "node": "Pick.me", "item": "C"}));
	assert!(!g(&s).links.iter().any(|l| l.to_socket == "C"));
}
