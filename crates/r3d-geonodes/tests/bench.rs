//! Times of large graphs: `cargo test --release -p r3d-geonodes --test bench -- --ignored --nocapture --test-threads 1`
use r3d_core::*;
use r3d_eval::{Evaluator, Options};
use r3d_geom::prim;
use serde_json::{Value as Json, json};
use std::sync::Arc;
use std::time::Instant;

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
/// Run a graph on a mesh three times and print the best time of the modifier and of the whole scene.
fn clock(name: &str, m: Mesh, nodes: Json) -> Session {
	let mut s = session();
	let pebble = s.doc.add(Mesh { name: "Pebble".into(), ..prim::ico_sphere(0.002, 1) });
	let p = s.doc.spawn(Object::new("Pebble", Some(pebble.into())), None);
	s.doc.objects.get_mut(p).unwrap().hide_render = true;
	let m = s.doc.add(Mesh { name: "Base".into(), ..m });
	s.doc.spawn(Object::new("Base", Some(m.into())), None);
	run(&mut s, "node.build", json!({"tree": "node_groups/G", "kind": "geometry", "clear": true, "nodes": nodes, "interface": [{"name": "Geometry", "kind": "geometry"}, {"name": "Geometry", "kind": "geometry", "output": true}]}));
	run(&mut s, "nodes.add", json!({"objects": ["Base"], "group": "G"}));
	let mut best = [f64::MAX; 2];
	for _ in 0..3 {
		let ev = Evaluator::new();
		let t = Instant::now();
		let e = ev.scene(&s.doc, &Options { time: 1.0, render: true, aspect: 1.0, camera: Id::NONE });
		let t = t.elapsed().as_secs_f64();
		assert!(e.errors.is_empty(), "{:?}", e.errors);
		let o = s.object("Base").unwrap();
		let r = r3d_geonodes::modifier::report(o, "G").unwrap();
		assert!(r.warnings.is_empty(), "{:?}", r.warnings);
		best = [best[0].min(r.seconds), best[1].min(t)];
	}
	let rep = run(&mut s, "nodes.report", json!({"object": "Base"}));
	println!("{name}: nodes {:.1} ms, whole scene with triangles and placing {:.1} ms; {}", best[0] * 1e3, best[1] * 1e3, rep["result"]);
	println!("    {}", rep["slowest"]);
	s
}

#[test]
#[ignore = "benchmark"]
fn noise_on_a_million_vertices() {
	clock(
		"noise displaced grid",
		prim::plane(1.0),
		json!({
			"g": ["mesh_grid", {"Size X": 4, "Size Y": 4, "Vertices X": 1000, "Vertices Y": 1000}], "t": ["tex_noise", {"Scale": 3, "Detail": 4}],
			"m": ["math", {"operation": "multiply", "A": "@t.Fac", "B": 0.4}], "v": ["combine_xyz", {"Z": "@m"}], "s": ["set_position", {"Geometry": "@g.Mesh", "Offset": "@v"}],
			"out": ["group_output", {"Geometry": "@s"}]
		}),
	);
}
#[test]
#[ignore = "benchmark"]
fn a_million_points_and_instances() {
	let scatter = |method: &str, density: f64| {
		json!({
			"d": ["distribute_points_on_faces", {"method": method, "Mesh": "$Geometry", "Density": density, "Density Max": density, "Distance Min": 0.0007}],
			"o": ["geo_object_info", {"Object": "Pebble", "As Instance": true}], "r": ["random_value", {"Min": 0.5, "Max": 1.5}],
			"i": ["instance_on_points", {"Points": "@d.Points", "Instance": "@o.Geometry", "Rotation": "@d.Rotation", "Scale": "@r"}],
			"out": ["group_output", {"Geometry": "@i"}]
		})
	};
	clock("random points on faces, instanced", prim::grid(1.0, 100, 100), scatter("random", 1e6));
	clock("poisson disk points on faces, instanced", prim::grid(1.0, 100, 100), scatter("poisson", 2e6));
	clock(
		"instances of a mesh made by nodes",
		prim::grid(1.0, 999, 999),
		json!({"c": ["mesh_cube", {"Size": [0.0005, 0.0005, 0.0005]}], "i": ["instance_on_points", {"Points": "$Geometry", "Instance": "@c.Mesh"}], "out": ["group_output", {"Geometry": "@i"}]}),
	);
}
#[test]
#[ignore = "benchmark"]
fn mesh_work_on_a_million_faces() {
	clock(
		"extrude, smooth, pick and delete",
		prim::grid(1.0, 1000, 1000),
		json!({
			"n": ["tex_voronoi", {"Scale": 30}], "c": ["compare", {"A": "@n.Distance", "B": 0.4, "operation": "less_than"}],
			"e": ["extrude_mesh", {"Mesh": "$Geometry", "Selection": "@c", "Offset Scale": 0.01}], "a": "input_position", "b": ["blur_attribute", {"data_type": "vector", "Value": "@a", "Iterations": 4}],
			"s": ["set_position", {"Geometry": "@e.Mesh", "Position": "@b"}], "d": ["delete_geometry", {"domain": "face", "Geometry": "@s", "Selection": "@e.Side"}],
			"out": ["group_output", {"Geometry": "@d"}]
		}),
	);
}
