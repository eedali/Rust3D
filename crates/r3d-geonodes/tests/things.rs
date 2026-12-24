//! Bundles, lists, closures and grids: values as another program with the same nodes gives them.
#![recursion_limit = "512"]
use glam::Vec3;
use r3d_core::*;
use r3d_eval::{Evaluator, Options};
use serde_json::{Map, Value as Json, json};
use std::sync::Arc;

/// Nodes, and the values that are asked for by name: `[name, kind, link]`. They are read from a single point.
fn ask(nodes: Json, want: &[(&str, &str, &str)]) -> Map<String, Json> {
	ask_with(&[], nodes, want)
}
/// The same after some other commands.
fn ask_with(first: &[(&str, Json)], nodes: Json, want: &[(&str, &str, &str)]) -> Map<String, Json> {
	let mut r = command::Registry::default();
	commands::register(&mut r);
	r3d_nodes::register(&mut r);
	r3d_geonodes::register(&mut r);
	let mut s = Session::new(Arc::new(r));
	let m = s.doc.add(Mesh { name: "T".into(), positions: vec![Vec3::ZERO].into(), ..Default::default() });
	s.doc.spawn(Object::new("T", Some(m.into())), None);
	let mut n = nodes.as_object().unwrap().clone();
	let mut last = "$Geometry".to_string();
	for (i, (name, kind, link)) in want.iter().enumerate() {
		n.insert(format!("s{i}"), json!(["store_named_attribute", {"data_type": kind, "Geometry": last, "Name": name, "Value": link}]));
		last = format!("@s{i}");
	}
	n.insert("out".into(), json!(["group_output", {"Geometry": last}]));
	let run = |s: &mut Session, id: &str, p: Json| s.run(id, p.clone()).unwrap_or_else(|e| panic!("{id} {p}: {e:#}"));
	first.iter().for_each(|(id, p)| drop(run(&mut s, id, p.clone())));
	run(&mut s, "node.build", json!({"tree": "node_groups/T", "kind": "geometry", "clear": true, "nodes": n, "interface": [{"name": "Geometry", "kind": "geometry"}, {"name": "Geometry", "kind": "geometry", "output": true}]}));
	run(&mut s, "nodes.add", json!({"objects": ["T"], "group": "T"}));
	let opt = Options { time: 1.0, render: false, aspect: 1.0, camera: Id::NONE };
	let doc = s.doc.clone();
	let e = s.ext::<Evaluator>().scene(&doc, &opt);
	assert!(e.errors.is_empty(), "{:?}", e.errors);
	let names: Vec<&str> = want.iter().map(|w| w.0).collect();
	let t = run(&mut s, "nodes.table", json!({"object": "T", "domain": "point", "columns": names, "count": 1}));
	t["parts"][0]["columns"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v[0].clone())).collect()
}
fn near(got: &Map<String, Json>, name: &str, want: f64, by: f64) {
	let v = got[name].as_f64().unwrap_or_else(|| panic!("{name}: {}", got[name]));
	assert!((v - want).abs() <= by, "{name}: {v}, not {want}");
}

#[test]
fn bundles_hold_what_is_put_in() {
	let n = json!({
		"e": ["combine_bundle", {"items": [["E1", "float"], ["Type", "string"]], "E1": 3, "Type": "x"}],
		"c": ["combine_bundle", {"items": [["CC", "float"], ["Deep", "bundle"]], "CC": 2, "Deep": "@e"}],
		"b": ["combine_bundle", {"items": [["A", "float"], ["Bun", "bundle"], ["Type", "string"]], "A": 1, "Bun": "@c", "Type": "x"}],
		"all": ["get_nested_bundle_paths", {"Bundle": "@b"}], "lall": ["list_length", {"data_type": "string", "List": "@all"}],
		"i2": ["list_get_item", {"data_type": "string", "List": "@all", "Index": 2}], "l2": ["string_length", {"String": "@i2"}],
		"typed": ["get_nested_bundle_paths", {"Bundle": "@b", "mode": "bundle_type", "Bundle Type": "x"}], "lt": ["list_length", {"data_type": "string", "List": "@typed"}],
		"fl": ["get_nested_bundle_paths", {"Bundle": "@b", "mode": "data_type", "of": "float"}], "lf": ["list_length", {"data_type": "string", "List": "@fl"}],
		"deep": ["get_bundle_item", {"Bundle": "@b", "Path": "Bun/Deep/E1", "Remove": true}],
		"gone": ["get_bundle_item", {"Bundle": "@deep.Bundle", "Path": "Bun/Deep/E1"}],
		"b2": ["combine_bundle", {"items": [["A", "float"], ["C", "float"]], "A": 5, "C": 7}],
		"st": ["store_bundle_item", {"Bundle": "@b2", "Path": "X/Y", "Item": 9}],
		"xy": ["get_bundle_item", {"Bundle": "@st", "Path": "X/Y"}],
		"sep": ["separate_bundle", {"items": [["C", "int"], ["Nope", "float"]], "Bundle": "@st"}],
		"g": ["set_geometry_bundle", {"Geometry": "$Geometry", "Bundle": "@st"}], "h": ["get_geometry_bundle", {"Geometry": "@g"}], "hx": ["get_bundle_item", {"Bundle": "@h.Bundle", "Path": "C"}],
	});
	let r = ask(n, &[("all", "int", "@lall"), ("l2", "int", "@l2"), ("typed", "int", "@lt"), ("floats", "int", "@lf"), ("deep", "float", "@deep.Item"), ("gone", "bool", "@gone.Exists"), ("xy", "float", "@xy.Item"), ("sep", "int", "@sep.C"), ("geo", "float", "@hx.Item")]);
	assert_eq!(json!([r["all"], r["l2"], r["typed"], r["floats"]]), json!([4, 8, 1, 2]));
	assert_eq!(json!([r["deep"], r["gone"], r["xy"], r["sep"], r["geo"]]), json!([3.0, false, 9.0, 7, 7.0]));
}

#[test]
fn lists_are_fields_by_number() {
	let n = json!({
		"i": "input_index", "a": ["field_to_list", {"items": [["v", "float"]], "Count": 3, "v": "@i"}], "b": ["field_to_list", {"items": [["v", "float"]], "Count": 5, "v": "@i"}],
		"s": ["math", {"A": "@a.v", "B": "@b.v"}], "n": ["list_length", {"List": "@s"}], "one": ["list_length", {"List": 4}],
		"g2": ["list_get_item", {"List": "@s", "Index": 2}], "g4": ["list_get_item", {"List": "@s", "Index": 4}], "g9": ["list_get_item", {"List": "@s", "Index": 9}],
		"odd": ["compare", {"operation": "greater_than", "A": "@b.v", "B": 2.5}], "f": ["filter_list", {"List": "@b.v", "Selection": "@odd"}], "fn": ["list_length", {"List": "@f.Selection"}], "f0": ["list_get_item", {"List": "@f.Selection", "Index": 0}],
		"m": ["math", {"operation": "multiply", "A": "@b.v", "B": -1}], "o": ["sort_list", {"List": "@b.v", "Sort Weight": "@m"}], "o0": ["list_get_item", {"List": "@o", "Index": 0}],
		"sp": ["split_string", {"String": "one,three,x", "Separator": ","}], "sn": ["list_length", {"data_type": "string", "List": "@sp"}], "word": ["list_get_item", {"data_type": "string", "List": "@sp", "Index": 1}], "sl": ["string_length", {"String": "@word"}],
	});
	let r = ask(n, &[("n", "int", "@n"), ("one", "int", "@one"), ("g2", "float", "@g2"), ("g4", "float", "@g4"), ("g9", "float", "@g9"), ("fn", "int", "@fn"), ("f0", "float", "@f0"), ("o0", "float", "@o0"), ("sn", "int", "@sn"), ("sl", "int", "@sl")]);
	// beyond the end of the shorter list there is nothing: 3 + 0
	assert_eq!(json!([r["n"], r["one"], r["g2"], r["g4"], r["g9"]]), json!([5, 0, 4.0, 4.0, 0.0]));
	assert_eq!(json!([r["fn"], r["f0"], r["o0"], r["sn"], r["sl"]]), json!([2, 3.0, 4.0, 3, 5]));
}

#[test]
fn closures_run_where_they_are_called() {
	let n = json!({
		"i": ["closure_input", {"zone": "c"}], "far": ["value", {"value": 100}],
		"m": ["math", {"operation": "multiply", "A": "@i.x", "B": 2}], "p": ["math", {"A": "@m", "B": "@far"}],
		"o": ["closure_output", {"zone": "c", "inputs": [["x", "float"]], "outputs": [["y", "float"]], "y": "@p"}],
		"e": ["evaluate_closure", {"Closure": "@o", "inputs": [["x", "float"]], "outputs": [["y", "float"]], "x": 3}],
		"f": ["evaluate_closure", {"Closure": "@o", "inputs": [["x", "float"]], "outputs": [["y", "float"]], "x": "@e.y"}],
		"li": ["closure_input", {"zone": "l"}], "lm": ["math", {"operation": "power", "A": 2, "B": "@li.Index"}],
		"lo": ["closure_output", {"zone": "l", "inputs": [["Index", "int"]], "outputs": [["v", "float"]], "v": "@lm"}],
		"l": ["closure_to_list", {"items": [["v", "float"]], "Count": 6, "Closure": "@lo"}], "l5": ["list_get_item", {"List": "@l.v", "Index": 5}],
	});
	let r = ask(n, &[("e", "float", "@e.y"), ("f", "float", "@f.y"), ("l5", "float", "@l5")]);
	assert_eq!(json!([r["e"], r["f"], r["l5"]]), json!([106.0, 312.0, 32.0]));
	// without a closure values go on by their names
	let n = json!({ "e": ["evaluate_closure", {"inputs": [["x", "vector"], ["w", "float"]], "outputs": [["x", "float"], ["y", "float"]], "x": [1, 2, 6], "w": 5}] });
	let r = ask(n, &[("x", "float", "@e.x"), ("y", "float", "@e.y")]);
	assert_eq!(json!([r["x"], r["y"]]), json!([3.0, 0.0]));
}

#[test]
fn grids_are_worked_out_cell_by_cell() {
	let p = json!([1.0, 0.05, 0.05]);
	let n = json!({
		"ball": ["mesh_ico_sphere", {"Radius": 1, "Subdivisions": 4}], "d": ["mesh_to_sdf_grid", {"Mesh": "@ball", "Voxel Size": 0.1}],
		"a0": ["sample_grid", {"Grid": "@d", "Position": [0, 0, 0]}], "a1": ["sample_grid", {"Grid": "@d", "Position": [0.95, 0, 0]}], "a3": ["sample_grid", {"Grid": "@d", "Position": [3, 0, 0]}],
		"info": ["grid_info", {"Grid": "@d"}],
		"lap": ["grid_laplacian", {"Grid": "@d"}], "l": ["sample_grid", {"Grid": "@lap", "Position": p}],
		"gr": ["grid_gradient", {"Grid": "@d"}], "g": ["sample_grid", {"data_type": "vector", "Grid": "@gr", "Position": p}],
		"dv": ["grid_divergence", {"Grid": "@gr"}], "v": ["sample_grid", {"Grid": "@dv", "Position": p}],
		"m2": ["math", {"operation": "multiply", "A": "@d", "B": 2}], "m": ["sample_grid", {"Grid": "@m2", "Position": p}], "mb": ["sample_grid", {"Grid": "@m2", "Position": [3, 0, 0]}],
		"o2": ["sdf_grid_offset", {"Grid": "@d", "Distance": 0.2}], "o": ["sample_grid", {"Grid": "@o2", "Position": p}],
		"mc2": ["sdf_grid_mean_curvature", {"Grid": "@d", "Iterations": 5}], "mc": ["sample_grid", {"Grid": "@mc2", "Position": p}],
		"f2": ["sdf_grid_fillet", {"Grid": "@d", "Iterations": 2}], "f": ["sample_grid", {"Grid": "@f2", "Position": p}],
		"me2": ["grid_mean", {"Grid": "@d"}], "me": ["sample_grid", {"Grid": "@me2", "Position": p}],
		"den2": ["mesh_to_density_grid", {"Mesh": "@ball", "Density": 2, "Voxel Size": 0.1, "Gradient Width": 0.3}], "den": ["sample_grid", {"Grid": "@den2", "Position": [0.8, 0.05, 0.05]}],
		"top": ["cube_grid_topology", {"Resolution X": 4, "Resolution Y": 4, "Resolution Z": 4}], "vi": "voxel_index", "pos": "input_position",
		"fg": ["field_to_grid", {"data_type": "bool", "Topology": "@top", "items": [["i", "float"], ["p", "vector"]], "i": "@vi.X", "p": "@pos"}],
		"i1": ["sample_grid", {"Grid": "@fg.i", "Position": [-0.4, 0.1, 0.1]}], "ix": ["sample_grid_index", {"Grid": "@fg.i", "X": 2, "Y": 1, "Z": 1}],
		"p1": ["sample_grid", {"data_type": "vector", "Grid": "@fg.p", "Position": [0.1, 0.2, 0.3]}],
		"pts": ["grid_to_points", {"Grid": "@fg.i"}], "np": ["domain_size", {"component": "points", "Geometry": "@pts"}],
		"wide": ["cube_grid_topology", {"Resolution X": 30, "Resolution Y": 30, "Resolution Z": 30, "Bounds Min": [-1.5, -1.5, -1.5], "Bounds Max": [1.5, 1.5, 1.5]}], "flow": ["field_to_grid", {"Topology": "@wide", "items": [["v", "vector"]], "v": [0.1, 0, 0]}],
		"ad2": ["grid_advect", {"Grid": "@d", "Velocity": "@flow.v"}], "ad3": ["grid_advect", {"Grid": "@d", "Velocity": [0.1, 0, 0]}], "ad1": ["sample_grid", {"Grid": "@ad3", "Position": [1.1, 0, 0]}], "ad": ["sample_grid", {"Grid": "@ad2", "Position": [1.1, 0, 0]}],
		"mesh": ["grid_to_mesh", {"Grid": "@d", "Threshold": 0}], "size": ["bounding_box", {"Geometry": "@mesh"}],
		"st": ["store_named_grid", {"Name": "x", "Grid": "@d"}], "ge": ["get_named_grid", {"Volume": "@st", "Name": "x"}], "g1": ["sample_grid", {"Grid": "@ge.Grid", "Position": [0.95, 0, 0]}],
	});
	let r = ask(n, &[("a0", "float", "@a0"), ("a1", "float", "@a1"), ("a3", "float", "@a3"), ("bg", "float", "@info.Background Value"), ("l", "float", "@l"), ("g", "vector", "@g"), ("v", "float", "@v"), ("m", "float", "@m"), ("mb", "float", "@mb"), ("o", "float", "@o"), ("mc", "float", "@mc"), ("f", "float", "@f"), ("me", "float", "@me"), ("den", "float", "@den"), ("i1", "float", "@i1"), ("ix", "float", "@ix"), ("p1", "vector", "@p1"), ("np", "int", "@np.Point Count"), ("ad", "float", "@ad"), ("ad1", "float", "@ad1"), ("top", "vector", "@size.Max"), ("g1", "float", "@g1")]);
	for (name, want, by) in [("a0", -0.3, 1e-4), ("a1", -0.0498, 2e-3), ("a3", 0.3, 1e-5), ("bg", 0.3, 1e-5), ("l", 2.15, 0.3), ("v", 2.02, 0.3), ("m", 0.0146, 4e-3), ("mb", 0.6, 1e-5), ("o", -0.1924, 6e-3), ("mc", 0.0247, 3e-3), ("f", 0.0073, 2e-3), ("me", 0.0144, 3e-3), ("den", 1.28, 0.05), ("i1", 1.2, 1e-4), ("ix", 2.0, 0.0), ("np", 64.0, 0.0), ("ad", 0.0, 3e-3), ("ad1", 0.1, 3e-3), ("g1", -0.0498, 2e-3)] {
		near(&r, name, want, by);
	}
	let v = |n: &str| r[n].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect::<Vec<_>>();
	assert!((v("g")[0] - 0.995).abs() < 0.03 && v("g")[1].abs() < 0.08, "{:?}", v("g"));
	assert!((v("p1")[0] - 0.1).abs() < 1e-5 && (v("p1")[2] - 0.3).abs() < 1e-5, "{:?}", v("p1"));
	assert!((v("top")[0] - 1.0).abs() < 0.02, "{:?}", v("top"));
}

/// Texts can only be asked for by their length and by what is found in them.
#[test]
fn numbers_become_words_and_back() {
	let mut n = Map::new();
	let mut want: Vec<(String, f64)> = Vec::new();
	let mut add = |name: &str, node: Json, out: &str, v: f64| {
		n.insert(name.into(), node);
		want.push((format!("{name}.{out}"), v));
	};
	for (i, (s, k, m, at, c)) in [("abcabc", "bc", "from_start", 1.0, 2.0), ("abcabc", "bc", "from_end", 4.0, 2.0), ("abc", "x", "from_start", 0.0, 0.0), ("aaaa", "aa", "from_end", 2.0, 2.0)].into_iter().enumerate() {
		add(&format!("f{i}"), json!(["find_in_string", {"String": s, "Search": k, "mode": m}]), "First Found", at);
		add(&format!("fc{i}"), json!(["find_in_string", {"String": s, "Search": k, "mode": m}]), "Count", c);
	}
	for (i, (s, b, v, l)) in [("ff", 16, 255.0, 2.0), ("0xff", 16, 0.0, 1.0), ("101", 2, 5.0, 3.0), ("-12 a", 10, -12.0, 3.0), ("+5", 10, 0.0, 0.0), ("99999999999", 10, 0.0, 0.0), ("12", 0, 0.0, 0.0), (" 7", 10, 0.0, 0.0)].into_iter().enumerate() {
		let node = json!(["string_to_value", {"data_type": "int", "String": s, "Base": b}]);
		add(&format!("i{i}"), node.clone(), "Value", v);
		add(&format!("il{i}"), node, "Length", l);
	}
	for (i, (s, v, l)) in [("1.5e3x", 1500.0, 5.0), (".5", 0.5, 2.0), ("1.", 1.0, 2.0), ("-3.25,", -3.25, 5.0), ("1e", 1.0, 1.0), ("  2.5", 0.0, 0.0), ("+2", 0.0, 0.0)].into_iter().enumerate() {
		let node = json!(["string_to_value", {"String": s}]);
		add(&format!("r{i}"), node.clone(), "Value", v);
		add(&format!("rl{i}"), node, "Length", l);
	}
	let list: Vec<(&str, &str, String)> = want.iter().map(|w| (w.0.split('.').next().unwrap(), "float", format!("@{}", w.0))).collect();
	let r = ask(Json::Object(n), &list.iter().map(|w| (w.0, w.1, w.2.as_str())).collect::<Vec<_>>());
	for (k, v) in &want {
		near(&r, k.split('.').next().unwrap(), *v, 1e-6);
	}
}

#[test]
fn letters_stand_where_they_should() {
	// the letters stand as in the reference with a font of its own size; here the widths are measured by the font of the program
	let text = |p: Json| {
		let mut q = json!({"String": "Hp ab\nHd"});
		q.as_object_mut().unwrap().extend(p.as_object().unwrap().clone());
		json!(["string_to_curves", q])
	};
	let at = |i: i32, of: &str| json!(["sample_index", {"data_type": "vector", "domain": "instance", "Geometry": format!("@{of}.Curve Instances"), "Value": "@pos", "Index": i}]);
	let num = |i: i32, of: &str, what: &str| json!(["sample_index", {"data_type": "int", "domain": "instance", "Geometry": format!("@{of}.Curve Instances"), "Value": format!("@{of}.{what}"), "Index": i}]);
	let n = json!({
		"pos": "input_position", "t": text(json!({})), "top": text(json!({"align_y": "top"})), "mid": text(json!({"align_y": "middle"})), "low": text(json!({"align_y": "bottom"})), "right": text(json!({"align": "right"})),
		"cut": text(json!({"String": "Hp ab cd ef gh", "overflow": "truncate", "Text Box Width": 1.9, "Text Box Height": 2.1})), "fit": text(json!({"String": "Hp ab cd ef gh", "overflow": "scale_to_fit", "Text Box Width": 1.9, "Text Box Height": 2.1})),
		"fl": text(json!({"String": "Hp ab cd", "align": "flush", "Text Box Width": 3.0})),
		"t0": at(0, "t"), "t1": at(1, "t"), "t6": at(6, "t"), "top0": at(0, "top"), "mid0": at(0, "mid"), "low6": at(6, "low"), "r5": at(5, "right"), "f5": at(5, "fl"), "fit6": at(6, "fit"),
		"l6": num(6, "t", "Line"), "w5": num(5, "t", "Word"), "w2": num(2, "t", "Word"),
		"size": ["domain_size", {"component": "instances", "Geometry": "@t.Curve Instances"}], "csize": ["domain_size", {"component": "instances", "Geometry": "@cut.Curve Instances"}], "rem": ["string_length", {"String": "@cut.Remainder"}],
	});
	let v = |s| (s, "vector");
	let mut l: Vec<(&str, &str, String)> = [v("t0"), v("t1"), v("t6"), v("top0"), v("mid0"), v("low6"), v("r5"), v("f5"), v("fit6"), ("l6", "int"), ("w5", "int"), ("w2", "int"), ("rem", "int")].map(|(a, k)| (a, k, format!("@{a}"))).to_vec();
	l.push(("size", "int", "@size.Instance Count".into()));
	l.push(("csize", "int", "@csize.Instance Count".into()));
	let r = ask(n, &l.iter().map(|x| (x.0, x.1, x.2.as_str())).collect::<Vec<_>>());
	let p = |k: &str, i: usize| r[k][i].as_f64().unwrap();
	assert_eq!([p("t0", 0), p("t0", 1), p("t6", 0), p("t6", 1)], [0.0, 0.0, 0.0, -1.0]);
	assert!((p("t1", 0) - 0.7).abs() < 0.03, "{}", p("t1", 0));
	for (k, want) in [("top0", -0.8), ("mid0", 0.2), ("low6", 0.2)] {
		assert!((p(k, 1) - want).abs() < 1e-4, "{k}: {}", p(k, 1));
	}
	// blanks at the end of a line hang over
	assert!(p("r5", 0).abs() < 1e-4, "{}", p("r5", 0));
	assert!(p("f5", 0) > 3.0, "{}", p("f5", 0));
	assert!((p("fit6", 1) + 0.7).abs() < 0.1, "{}", p("fit6", 1));
	assert_eq!(json!([r["l6"], r["w5"], r["w2"], r["size"], r["csize"], r["rem"]]), json!([1, 2, 1, 8, 6, 8]));
}

#[test]
fn shapes_answer_like_the_measured_ones() {
	let point = |of: &str, i: i32| json!(["sample_index", {"data_type": "vector", "Geometry": of, "Value": "@pos", "Index": i}]);
	let n = json!({
		"pos": "input_position", "i": "input_index",
		"arc": ["curve_arc", {"mode": "points", "Resolution": 5, "Middle": [0, 2, 0], "Offset Angle": 0.7}], "a0": point("@arc", 0), "a4": point("@arc", 4),
		"line": "curve_line", "rl": ["set_curve_radius", {"Curve": "@line", "Radius": 0.5}], "bb": ["bounding_box", {"Geometry": "@rl"}], "bt": ["bounding_box", {"Geometry": "@rl", "Use Radius": false}],
		"cube": ["mesh_cube", {}], "ins": ["geometry_to_instance", {"Geometry": "@cube"}], "bi": ["bounding_box", {"Geometry": "@ins"}], "bis": ["domain_size", {"component": "instances", "Geometry": "@bi"}],
		"long": ["resample_curve", {"Curve": "@line", "mode": "length", "Length": 2}], "short": ["resample_curve", {"Curve": "@line", "mode": "length", "Length": 2, "keep_last_segment": false}],
		"nl": ["domain_size", {"component": "curve", "Geometry": "@long"}], "ns": ["domain_size", {"component": "curve", "Geometry": "@short"}],
		"circle": ["curve_circle", {"Resolution": 4}], "both": ["join_geometry", {"Geometry": ["@line", "@circle"]}], "len": ["curve_length", {"Curve": "@both"}],
		"ml": ["mesh_line", {"Count": 4}], "late": ["compare", {"data_type": "int", "operation": "greater_equal", "A": "@i", "B": 2}], "plus": ["math", {"A": "@i", "B": 10}],
		"cap": ["capture_attribute", {"items": [["v", "float"]], "Geometry": "@ml", "Selection": "@late", "v": "@plus"}],
		"c1": ["sample_index", {"Geometry": "@cap.Geometry", "Value": "@cap.v", "Index": 1}], "c3": ["sample_index", {"Geometry": "@cap.Geometry", "Value": "@cap.v", "Index": 3}],
		"xyz": ["combine_xyz", {"X": "@i"}], "rot": ["combine_xyz", {"Z": "@i"}], "tr": ["combine_transform", {"Translation": "@xyz", "Rotation": "@rot"}],
		"acc": ["accumulate_field", {"data_type": "matrix", "Value": "@tr"}], "am": ["sample_index", {"data_type": "matrix", "Geometry": "@ml", "Value": "@acc.Leading", "Index": 2}], "ap": ["transform_point", {"Transform": "@am", "Vector": [0, 0, 0]}],
		"moved": ["transform_geometry", {"Geometry": "@cube", "Translation": [0.5, 0.3, 0.2]}], "cut": ["mesh_boolean", {"Mesh 1": "@cube", "Mesh 2": "@moved"}],
		"st": ["attribute_statistic", {"domain": "edge", "Geometry": "@cut.Mesh", "Attribute": "@cut.Intersecting Edges"}],
		"bev": ["mesh_bevel", {"Mesh": "@cube", "Start Left Offset": 0.1}], "nb": ["domain_size", {"Geometry": "@bev.Mesh"}],
		"b1": ["attribute_statistic", {"domain": "face", "Geometry": "@bev.Mesh", "Attribute": "@bev.Edge Face"}], "b2": ["attribute_statistic", {"domain": "face", "Geometry": "@bev.Mesh", "Attribute": "@bev.Vertex Face"}], "b3": ["attribute_statistic", {"domain": "edge", "Geometry": "@bev.Mesh", "Attribute": "@bev.Outer Edge"}],
		"menu": ["menu_switch", {"items": ["one", "two"], "Menu": "two", "one": 3, "two": 4}],
	});
	let r = ask(n, &[
		("a0", "vector", "@a0"), ("a4", "vector", "@a4"), ("bmin", "vector", "@bb.Min"), ("bmax", "vector", "@bb.Max"), ("tmax", "vector", "@bt.Max"), ("imax", "vector", "@bi.Max"), ("ni", "int", "@bis.Instance Count"),
		("nl", "int", "@nl.Point Count"), ("ns", "int", "@ns.Point Count"), ("len", "float", "@len"), ("c1", "float", "@c1"), ("c3", "float", "@c3"), ("ap", "vector", "@ap"), ("cuts", "float", "@st.Sum"),
		("nb", "int", "@nb.Face Count"), ("b1", "float", "@b1.Sum"), ("b2", "float", "@b2.Sum"), ("b3", "float", "@b3.Sum"), ("mo", "float", "@menu.Output"), ("m1", "float", "@menu.one"), ("m2", "float", "@menu.two"),
	]);
	let close = |k: &str, want: [f64; 3]| (0..3).for_each(|i| assert!((r[k][i].as_f64().unwrap() - want[i]).abs() < 2e-4, "{k}: {} not {want:?}", r[k]));
	close("a0", [-1.248, 0.8206, 0.0]);
	close("a4", [0.2817, -0.4678, 0.0]);
	close("bmin", [-0.5, -0.5, -0.5]);
	close("bmax", [0.5, 0.5, 1.5]);
	close("tmax", [0.0, 0.0, 1.0]);
	close("imax", [0.0; 3]);
	close("ap", [2.0806, 1.6829, 0.0]);
	near(&r, "len", 6.65685, 1e-4);
	assert_eq!(json!([r["ni"], r["nl"], r["ns"], r["c1"], r["c3"], r["cuts"]]), json!([1, 2, 1, 0.0, 13.0, 6.0]));
	// a cube without its corners and edges: 6 old faces, 12 strips, 8 corners
	assert_eq!(json!([r["nb"], r["b1"], r["b2"], r["b3"]]), json!([26, 12.0, 8.0, 24.0]));
	assert_eq!(json!([r["mo"], r["m1"], r["m2"]]), json!([4.0, 0.0, 1.0]));
}

/// Shaders have no zones, closures and bundles when they are done: all is written out.
#[test]
fn shaders_follow_zones_while_they_are_written() {
	use r3d_nodes::shader::{self, Options};
	r3d_nodes::init();
	r3d_geonodes::init();
	let build = |doc: &Document, n: Json| {
		let mut t = NodeTree::new(TreeKind::Shader);
		r3d_nodes::graph::build(doc, &mut t, &json!({ "nodes": n }), Default::default()).unwrap();
		let p = shader::compile(doc, &t, Options { inline: true, blend: true }, false);
		(p.code, p.errors)
	};
	let doc = Document::new();
	let (code, e) = build(
		&doc,
		json!({
			"n": ["input_int", {"value": 3}],
			"in": ["repeat_input", {"Iterations": "@n", "a": 0.7}], "out": ["repeat_output", {"items": [["a", "float"], ["c", "color"]], "a": "@add", "c": "@same.Color"}],
			"mul": ["math", {"operation": "multiply", "A": "@in.a", "B": 2.5}], "add": ["math", {"operation": "add", "A": "@mul", "B": "@in.Iteration"}],
			"same": ["tex_noise", {"Vector": [1, 2, 3]}],
			"m": ["math", {"operation": "subtract", "A": "@out.a", "B": 0.25}],
			"e": ["emission", {"Color": "@out.c", "Strength": "@m"}], "o": ["output_material", {"Surface": "@e"}],
		}),
	);
	assert!(e.is_empty(), "{e:?}");
	let count = |s: &str| code.matches(s).count();
	assert_eq!((count("* 2.5"), count(" = 0.0;"), count(" = 1.0;"), count(" = 2.0;"), count("- 0.25")), (3, 1, 1, 1, 1), "{code}");
	assert_eq!(count("noise"), build(&doc, json!({"same": ["tex_noise", {"Vector": [1, 2, 3]}], "e": ["emission", {"Color": "@same.Color"}], "o": ["output_material", {"Surface": "@e"}]})).0.matches("noise").count(), "what does not change is written once");
	// a closure, through a bundle and a menu, run twice with other numbers
	let closure = json!({
		"ci": ["closure_input", {"zone": "f"}], "co": ["closure_output", {"zone": "f", "inputs": [["x", "float"]], "outputs": [["y", "float"]], "y": "@sq"}], "sq": ["math", {"operation": "power", "A": "@ci.x", "B": "@v"}], "v": ["value", {"value": 3.5}],
		"b": ["combine_bundle", {"items": [["f", "closure"], ["w", "float"]], "f": "@co", "w": 0.125}], "s": ["separate_bundle", {"items": [["f", "closure"], ["w", "float"]], "Bundle": "@b"}],
		"e1": ["evaluate_closure", {"inputs": [["x", "float"]], "outputs": [["y", "float"]], "Closure": "@s.f", "x": 11}], "e2": ["evaluate_closure", {"inputs": [["x", "float"]], "outputs": [["y", "float"]], "Closure": "@s.f", "x": "@e1.y"}],
		"add": ["math", {"operation": "add", "A": "@e2.y", "B": "@s.w"}],
		"word": ["input_menu", {"value": "Two"}], "sw": ["menu_switch", {"items": ["One", "Two"], "Menu": "@word", "One": 77, "Two": "@add"}],
		"e": ["emission", {"Strength": "@sw.Output"}], "o": ["output_material", {"Surface": "@e"}],
	});
	let (code, e) = build(&doc, closure);
	assert!(e.is_empty(), "{e:?}");
	assert_eq!(["safe_pow", "3.5", "11.0", "0.125", "77"].map(|s| code.matches(s).count()), [2, 1, 1, 1, 0], "{code}");
	// no closure: values go on by their names
	let (code, e) = build(&doc, json!({ "c": ["evaluate_closure", {"inputs": [["y", "float"]], "outputs": [["y", "float"]], "y": 41.5}], "e": ["emission", {"Strength": "@c.y"}], "o": ["output_material", {"Surface": "@e"}] }));
	assert!(e.is_empty() && code.contains("41.5"), "{e:?} {code}");
	// a closure that runs itself ends in a message, not in a full stack
	let (_, e) = build(
		&doc,
		json!({
			"ci": ["closure_input", {"zone": "f"}], "co": ["closure_output", {"zone": "f", "inputs": [["f", "closure"]], "outputs": [["y", "float"]], "y": "@in.y"}], "in": ["evaluate_closure", {"inputs": [["f", "closure"]], "outputs": [["y", "float"]], "Closure": "@ci.f", "f": "@ci.f"}],
			"e1": ["evaluate_closure", {"inputs": [["f", "closure"]], "outputs": [["y", "float"]], "Closure": "@co", "f": "@co"}], "e": ["emission", {"Strength": "@e1.y"}], "o": ["output_material", {"Surface": "@e"}],
		}),
	);
	assert!(e[0].contains("without an end"), "{e:?}");
}

#[test]
fn settings_and_silent_inputs_come_from_outside() {
	let first = [
		("node.build", json!({"tree": "node_groups/Op", "kind": "geometry", "clear": true, "nodes": {"m": {"kind": "math", "expose": ["operation"], "set": {"operation": "$Mode", "A": 3, "B": 4}}, "o": ["group_output", {"R": "@m", "When": "$When"}]}, "interface": [{"name": "Mode", "kind": "menu", "default": "multiply"}, {"name": "When", "kind": "float", "implicit": "scene_frame"}, {"name": "R", "kind": "float", "output": true}, {"name": "When", "kind": "float", "output": true}]})),
		// taking the socket away takes the link, and back again
		("node.expose", json!({"tree": "node_groups/Op", "node": "m", "settings": ["operation"], "on": false})),
		("node.expose", json!({"tree": "node_groups/Op", "node": "m", "settings": ["operation"]})),
		("node.set", json!({"tree": "node_groups/Op", "node": "m", "set": {"operation": "@Group Input.Mode"}})),
	];
	// past the end of the turn only when it may
	let turn = |clamp: bool| json!(["mix_rotation", {"clamp_factor": clamp, "Factor": 1.7, "A": [0.3, 0.2, 0.0], "B": [1.0, 0.5, 2.0]}]);
	let r = ask(json!({"a": turn(true), "ea": ["rotation_to_euler", {"Rotation": "@a"}], "b": turn(false), "eb": ["rotation_to_euler", {"Rotation": "@b"}]}), &[("a", "vector", "@ea"), ("b", "vector", "@eb")]);
	for (k, want) in [("a", [1.0, 0.5, 2.0]), ("b", [1.19305, -0.00458, -3.03899])] {
		let v: [f64; 3] = serde_json::from_value(r[k].clone()).unwrap();
		assert!(v.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-4), "{k}: {v:?}");
	}
	let n = json!({"a": ["group", {"group": "Op"}], "b": ["group", {"group": "Op", "Mode": "add", "When": 5}], "c": ["group", {"group": "Op", "Mode": "Subtract"}]});
	let r = ask_with(&first, n, &[("a", "float", "@a.R"), ("b", "float", "@b.R"), ("c", "float", "@c.R"), ("wa", "float", "@a.When"), ("wb", "float", "@b.When")]);
	assert_eq!(json!([r["a"], r["b"], r["c"], r["wa"], r["wb"]]), json!([12.0, 7.0, -1.0, 1.0, 5.0]));
}

/// Numbers that the reference gives for the same ids and seeds.
#[test]
fn random_numbers_are_those_of_the_reference() {
	let mut n = json!({
		"t": ["set_id", {"Geometry": "$Geometry", "ID": 0}],
		"hf": ["hash_value", {"data_type": "float", "Value": 0.007, "Seed": 9}], "hi": ["hash_value", {"data_type": "int", "Value": 7, "Seed": 9}], "hv": ["hash_value", {"data_type": "vector", "Value": [1.5, -2.0, 3.25], "Seed": 9}],
	});
	let mut want = vec![("hf".to_string(), "int", "@hf".to_string(), -1149102436.0), ("hi".into(), "int", "@hi".into(), -1909534060.0), ("hv".into(), "int", "@hv".into(), -1110798306.0)];
	for (k, id) in [7, -12, 12345].into_iter().enumerate() {
		for (kind, set, v) in [
			("float", json!({"Min": -1.0, "Max": 4.0}), [0.628257632255, -0.837207794189, 2.42045426369]),
			("int", json!({"Min": -3, "Max": 90}), [15.0, 4.0, 76.0]),
			("bool", json!({"Probability": 0.6}), [1.0, 0.0, 0.0]),
		] {
			let mut set = set.as_object().unwrap().clone();
			set.extend([("data_type".to_string(), json!(kind)), ("ID".into(), json!(id)), ("Seed".into(), json!(5))]);
			let name = format!("{kind}{k}");
			n[&name] = json!(["random_value", set]);
			want.push((name.clone(), if kind == "bool" { "float" } else { kind }, format!("@{name}"), v[k]));
		}
		let y = [1.4910290241, 0.556376576424, 0.849141955376][k];
		n[format!("v{k}")] = json!(["random_value", {"data_type": "vector", "Min": [0, 0, 0], "Max": [1, 2, 3], "ID": id, "Seed": 5}]);
		n[format!("y{k}")] = json!(["separate_xyz", {"Vector": format!("@v{k}")}]);
		want.push((format!("y{k}"), "float", format!("@y{k}.Y"), y));
	}
	let ask_for: Vec<(&str, &str, &str)> = want.iter().map(|w| (w.0.as_str(), w.1, w.2.as_str())).collect();
	let got = ask(n, &ask_for);
	for (name, _, _, v) in &want {
		near(&got, name, *v, 6e-6); // the table shows six digits
	}
}
