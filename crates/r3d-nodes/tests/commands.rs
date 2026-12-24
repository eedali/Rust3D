//! Graphs through the command registry, as a window or an agent works on them.
use r3d_core::command::Registry;
use r3d_core::{Material, NodeTree, Session, Value};
use serde_json::{Value as Json, json};
use std::sync::Arc;

fn session() -> Session {
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_nodes::register(&mut r);
	Session::new(Arc::new(r))
}
fn run(s: &mut Session, id: &str, p: Json) -> Json {
	s.run(id, p.clone()).unwrap_or_else(|e| panic!("{id} {p}: {e:#}"))
}
fn fail(s: &mut Session, id: &str, p: Json) -> String {
	let before = s.doc.stamp();
	let e = s.run(id, p.clone()).err().unwrap_or_else(|| panic!("{id} {p} must fail"));
	assert_eq!(s.doc.stamp(), before, "a failed command changes nothing");
	format!("{e:#}")
}
fn tree<'a>(s: &'a Session, m: &str) -> &'a NodeTree {
	&s.doc.get(s.doc.find::<Material>(m).unwrap()).unwrap().nodes
}
fn code(s: &Session, m: &str) -> String {
	let p = r3d_nodes::shader::compile(&s.doc, tree(s, m), Default::default(), false);
	assert!(p.errors.is_empty(), "{:?}", p.errors);
	p.code
}
fn steel(s: &mut Session) {
	run(
		s,
		"node.build",
		json!({"tree": "materials/Steel", "nodes": {
			"Out": ["output_material", {"Surface": "@Metal"}],
			"Metal": ["bsdf_principled", {"Roughness": "@Range", "Metallic": 1.0, "Base Color": "#c0c0c8"}],
			"Range": ["map_range", {"Value": "@Noise.Fac", "To Min": 0.2, "To Max": 0.4}],
			"Noise": ["tex_noise", {"Scale": 40.0, "Vector": "@Coord.Object"}],
			"Coord": "tex_coord"
		}}),
	);
}

#[test]
fn build_edit_and_describe() {
	let mut s = session();
	steel(&mut s);
	assert_eq!(s.history().0.len(), 1, "one undo step");
	let before = code(&s, "Steel");
	// describe gives what build reads
	let d = run(&mut s, "node.describe", json!({"tree": "Steel"}));
	assert_eq!(d["nodes"]["Metal"]["set"]["Roughness"], "@Range.Result");
	run(&mut s, "node.build", json!({"tree": "materials/Copy", "nodes": d["nodes"]}));
	assert_eq!(code(&s, "Copy"), before);

	// add with a link from and to
	let n = run(&mut s, "node.add", json!({"tree": "Steel", "kind": "color_ramp", "from": "Noise", "to": "Metal.Base Color"}));
	assert_eq!(n["node"], "Color Ramp");
	let t = tree(&s, "Steel");
	let r = t.find("Color Ramp").unwrap().id;
	assert_eq!(t.input_link(r, "Fac").unwrap().from, t.find("Noise").unwrap().id);
	assert_eq!(t.input_link(t.find("Metal").unwrap().id, "Base Color").unwrap().from, r);
	// errors that help
	assert!(fail(&mut s, "node.link", json!({"tree": "Steel", "from": "Noise.Fac", "to": "Metal.Rough"})).contains("Roughness"));
	assert!(fail(&mut s, "node.link", json!({"tree": "Steel", "from": "Metal.BSDF", "to": "Noise.Scale"})).contains("cannot take"));
	assert!(fail(&mut s, "node.link", json!({"tree": "Steel", "from": "Range", "to": "Noise.Scale"})).contains("circle"));
	assert!(fail(&mut s, "node.add", json!({"tree": "Steel", "kind": "tex_nois"})).contains("tex_noise"));
	assert!(fail(&mut s, "node.set", json!({"tree": "Steel", "node": "Noise", "set": {"dimensions": "5d"}})).contains("4d"));
	assert!(fail(&mut s, "node.describe", json!({"tree": "materials/None"})).contains("None"));

	// put on a link, delete with reconnect: back where we were
	run(&mut s, "node.insert", json!({"tree": "Steel", "kind": "gamma", "to": "Metal.Base Color"}));
	assert!(tree(&s, "Steel").by_kind("gamma").is_some());
	run(&mut s, "node.delete_reconnect", json!({"tree": "Steel", "nodes": ["Gamma"]}));
	let t = tree(&s, "Steel");
	assert_eq!(t.input_link(t.find("Metal").unwrap().id, "Base Color").unwrap().from, r);
	run(&mut s, "node.delete", json!({"tree": "Steel", "nodes": ["Color*"]}));
	assert_eq!(code(&s, "Steel"), before);

	// set, mute, rename with an animation, move, frame, align
	run(&mut s, "node.set", json!({"tree": "Steel", "nodes": {"Noise": {"Scale": 12, "type": "ridged"}, "Metal": {"Coat Weight": 0.5}}}));
	assert_eq!(tree(&s, "Steel").find("Noise").unwrap().inputs["Scale"], Value::Float(12.0));
	run(&mut s, "node.mute", json!({"tree": "Steel", "nodes": ["Range"]}));
	assert!(tree(&s, "Steel").find("Range").unwrap().mute);
	let m = s.doc.find::<Material>("Steel").unwrap();
	s.doc.get_mut(m).unwrap().anim.drivers.push(r3d_core::Driver { path: "nodes/Noise/inputs/Scale".into(), ..Default::default() });
	run(&mut s, "node.rename", json!({"tree": "Steel", "node": "Noise", "name": "Grain", "label": "grain"}));
	assert_eq!(s.doc.get(m).unwrap().anim.drivers[0].path, "nodes/Grain/inputs/Scale");
	run(&mut s, "node.select", json!({"tree": "Steel", "nodes": ["Grain", "Range"]}));
	run(&mut s, "node.frame", json!({"tree": "Steel", "label": "Wear"}));
	assert_eq!(tree(&s, "Steel").nodes.iter().filter(|n| n.frame != 0).count(), 2);
	run(&mut s, "node.move", json!({"tree": "Steel", "nodes": ["Frame"], "offset": [10, 0]}));
	run(&mut s, "node.align", json!({"tree": "Steel", "nodes": ["Grain", "Range"], "to": "left"}));
	let t = tree(&s, "Steel");
	assert_eq!(t.find("Grain").unwrap().location.x, t.find("Range").unwrap().location.x);
	run(&mut s, "node.layout", json!({"tree": "Steel", "nodes": ["*"]}));
	let t = tree(&s, "Steel");
	assert!(t.find("Grain").unwrap().location.x < t.find("Range").unwrap().location.x);

	// another kind keeps the links that fit
	run(&mut s, "node.switch_kind", json!({"tree": "Steel", "nodes": ["Grain"], "kind": "tex_voronoi"}));
	let t = tree(&s, "Steel");
	let v = t.by_kind("tex_voronoi").unwrap();
	assert_eq!(v.inputs["Scale"], Value::Float(12.0));
	assert!(t.input_link(v.id, "Vector").is_some());
	assert_eq!(t.input_link(t.find("Range").unwrap().id, "Value").unwrap().from, v.id);
	code(&s, "Steel");

	// copy to another graph, with links; swap
	run(&mut s, "node.copy", json!({"tree": "Steel", "nodes": ["Range"]}));
	let p = run(&mut s, "node.paste", json!({"tree": "Copy"}));
	assert_eq!(p["nodes"], json!(["Range.001"]));
	run(&mut s, "node.duplicate_linked", json!({"tree": "Copy", "nodes": ["Range"]}));
	let t = tree(&s, "Copy");
	assert!(t.input_link(t.find("Range.002").unwrap().id, "Value").is_some());
	run(&mut s, "node.add", json!({"tree": "Copy", "kind": "math", "name": "M", "set": {"A": "@Range", "B": 0.25}}));
	run(&mut s, "node.swap", json!({"tree": "Copy", "nodes": ["M"]}));
	let t = tree(&s, "Copy");
	let m = t.find("M").unwrap();
	assert!(t.input_link(m.id, "B").is_some() && t.input_link(m.id, "A").is_none() && m.inputs["A"] == Value::Float(0.25));

	run(&mut s, "node.select", json!({"tree": "Copy", "nodes": ["Metal"]}));
	let l = run(&mut s, "node.select_linked", json!({"tree": "Copy", "all": true}));
	assert_eq!(l["selected"].as_array().unwrap().len(), 4);
	assert_eq!(run(&mut s, "node.unlink", json!({"tree": "Copy", "to": "Metal.Roughness"}))["cut"], 1);
	let found = run(&mut s, "node.find", json!({"query": "voronoi"}));
	assert_eq!(found[0]["tree"], "materials/Steel");
}

#[test]
fn groups() {
	let mut s = session();
	steel(&mut s);
	let before = code(&s, "Steel");
	let g = run(&mut s, "node.group", json!({"tree": "Steel", "nodes": ["Noise", "Range"], "name": "Wear"}));
	assert_eq!(g["group"], "Wear");
	let t = tree(&s, "Steel");
	let n = t.by_kind("group").unwrap();
	assert!(t.input_link(n.id, "Vector").is_some() && t.nodes.len() == 4);
	code(&s, "Steel");
	// a socket from inside the group; the caller gets the value
	run(&mut s, "node.socket_add", json!({"tree": "Steel/Wear", "from": "Noise.Scale", "name": "Size"}));
	assert_eq!(tree(&s, "Steel").by_kind("group").unwrap().inputs["Size"], Value::Float(40.0));
	run(&mut s, "node.set", json!({"tree": "Steel", "node": "Wear", "set": {"Size": 7}}));
	run(&mut s, "node.socket_set", json!({"tree": "node_groups/Wear", "name": "Size", "rename": "Grain", "min": 0}));
	assert_eq!(tree(&s, "Steel").by_kind("group").unwrap().inputs["Grain"], Value::Float(7.0));
	run(&mut s, "node.socket_move", json!({"tree": "node_groups/Wear", "name": "Grain", "to": 0}));
	let d = run(&mut s, "node.describe", json!({"tree": "node_groups/Wear"}));
	assert_eq!(d["interface"].as_array().unwrap().iter().find(|i| i["output"].is_null()).unwrap()["name"], "Grain");
	// no group in itself
	assert!(fail(&mut s, "node.add", json!({"tree": "node_groups/Wear", "group": "Wear"})).contains("itself"));
	// and back: the same code as in the beginning with the value set
	run(&mut s, "node.set", json!({"tree": "Steel", "node": "Wear", "set": {"Grain": 40}}));
	run(&mut s, "node.ungroup", json!({"tree": "Steel", "nodes": ["Wear"]}));
	assert_eq!(code(&s, "Steel"), before);
	// taking a socket away takes the links
	run(&mut s, "node.group", json!({"tree": "Steel", "nodes": ["Noise", "Range"], "name": "Again"}));
	run(&mut s, "node.socket_remove", json!({"tree": "node_groups/Again", "name": "Vector"}));
	let t = tree(&s, "Steel");
	assert!(t.input_link(t.by_kind("group").unwrap().id, "Vector").is_none());
	// something between the chosen nodes
	assert!(fail(&mut s, "node.build", json!({"tree": "X", "nodes": {"a": "nope"}})).contains("nope"));
	run(&mut s, "node.build", json!({"tree": "X", "nodes": {"a": "tex_noise", "b": ["math", {"A": "@a"}], "c": ["math", {"A": "@b", "B": "@a"}]}}));
	assert!(fail(&mut s, "node.group", json!({"tree": "X", "nodes": ["a", "c"]})).contains("between"));
	let u = s.undo();
	assert!(u.is_some());
}

#[test]
fn catalog_knows_everything() {
	let mut s = session();
	let c = run(&mut s, "node.catalog", json!({"tree": "shader"}));
	assert!(c["count"].as_u64().unwrap() > 90, "{}", c["count"]);
	let c = run(&mut s, "node.catalog", json!({"query": "voronoi"}));
	assert_eq!(c["nodes"][0]["kind"], "tex_voronoi");
	assert!(c["nodes"][0]["settings"].as_array().unwrap().iter().any(|p| p["options"].is_array()));
	let d = run(&mut s, "node.describe", json!({"kind": "bsdf_principled"}));
	assert!(d["inputs"].as_array().unwrap().len() > 20);
	// a world and a lamp are graphs too
	run(&mut s, "node.build", json!({"tree": "world", "nodes": {"o": ["output_world", {"Surface": "@b"}], "b": ["background", {"Color": "@s"}], "s": "tex_sky"}}));
	run(&mut s, "object.add_light", json!({"name": "Key", "kind": "area"}));
	run(&mut s, "node.build", json!({"tree": "objects/Key", "nodes": {"o": ["output_light", {"Surface": "@e"}], "e": ["emission", {"Color": "@k"}], "k": ["blackbody", {"Temperature": 3200}]}}));
	let l = run(&mut s, "node.trees", json!({}));
	assert_eq!(l.as_array().unwrap().len(), 2, "{l}");
}
#[test]
#[ignore = "prints the signatures of all shader nodes"]
fn signatures() {
	r3d_nodes::init();
	for d in r3d_core::defs::list(r3d_core::DefKind::Node) {
		if !d.trees.contains(&r3d_core::TreeKind::Shader) {
			continue;
		}
		let p: Vec<String> = d.props.iter().map(|p| if p.options.is_empty() { format!("{}={}", p.name, p.default.to_json()) } else { p.name.clone() }).collect();
		let i: Vec<String> = d.inputs.iter().map(|p| if p.implicit { p.name.clone() } else { format!("{}={}", p.name, p.default.to_json()) }).collect();
		let o: Vec<&str> = d.outputs.iter().map(|p| p.name.as_str()).collect();
		println!("{} [{}] ({}) -> {}", d.id, p.join(", "), i.join(", "), o.join(", "));
	}
}

#[test]
fn library_compiles_and_assigns() {
	let mut s = session();
	let m = s.doc.add(r3d_core::Mesh::default());
	let o = s.doc.spawn(r3d_core::Object::new("Cube", Some(m.into())), None);
	s.doc.select_only(&[o]);
	let l = run(&mut s, "material.library", json!({}));
	let mut n = 0;
	for (_, list) in l.as_object().unwrap() {
		for name in list.as_object().unwrap().keys() {
			let r = run(&mut s, "material.library", json!({"preset": name, "size": 0.5}));
			assert_eq!(r["objects"], json!(["Cube"]));
			code(&s, r["material"].as_str().unwrap());
			n += 1;
		}
	}
	assert!(n > 100, "{n}");
	assert!(fail(&mut s, "material.library", json!({"preset": "marble"})).contains("White Marble"));
	let r = run(&mut s, "material.new", json!({"name": "Red", "set": {"Base Color": "#ff0000", "Roughness": 0.2}}));
	assert_eq!(r["material"], "Red");
	run(&mut s, "material.copy", json!({"material": "Red", "name": "Blue", "objects": ["Cube"]}));
	assert_eq!(s.doc.get(s.doc.material_in(s.doc.get(o).unwrap(), 0).unwrap()).unwrap().name, "Blue");
	run(&mut s, "material.replace", json!({"from": "Blue", "to": "Red"}));
	assert_eq!(s.doc.get(s.doc.material_in(s.doc.get(o).unwrap(), 0).unwrap()).unwrap().name, "Red");
}
#[test]
fn textures_by_name() {
	let mut s = session();
	let dir = std::env::temp_dir().join(format!("r3d-pbr-{}", std::process::id()));
	std::fs::create_dir_all(&dir).unwrap();
	for f in ["old_wall_diff_1k.png", "old_wall_rough_1k.png", "old_wall_nor_gl_1k.png", "old_wall_nor_dx_1k.png", "old_wall_disp_1k.png", "old_wall_AO_1k.png", "readme.txt", "preview.png"] {
		if f.ends_with("txt") {
			std::fs::write(dir.join(f), "x").unwrap();
		} else {
			image::RgbaImage::from_pixel(4, 4, image::Rgba([128, 128, 255, 255])).save(dir.join(f)).unwrap();
		}
	}
	let r = run(&mut s, "material.from_textures", json!({"folder": dir.to_string_lossy(), "assign": false}));
	assert_eq!(r["material"], "old wall", "{r}");
	assert_eq!(r["used"]["normal"], json!(["old_wall_nor_gl_1k.png"]), "{r}");
	assert_eq!(r["used"].as_object().unwrap().len(), 5);
	let c = code(&s, "old wall");
	assert!(c.contains("image_at"));
	let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn every_kind_of_tree() {
	let mut s = session();
	run(&mut s, "object.add_light", json!({"name": "Key", "kind": "area"}));
	for (tree, kind) in [("scene", "math"), ("worlds/World", "tex_sky"), ("lights/Key", "tex_ies"), ("node_groups/New", "math")] {
		if tree.starts_with("node_groups") {
			run(&mut s, "node.new_group", json!({"name": "New", "kind": "geometry"}));
		}
		let n = run(&mut s, "node.add", json!({"tree": tree, "kind": kind}))["node"].as_str().unwrap().to_string();
		let d = run(&mut s, "node.describe", json!({"tree": tree}));
		assert!(!d["nodes"][&n].is_null(), "{tree} {n}: {d}");
	}
	// a surface is no picture
	assert!(fail(&mut s, "node.add", json!({"tree": "scene", "kind": "bsdf_principled"})).contains("compositor"));
}

#[test]
fn canvas_commands() {
	let mut s = session();
	steel(&mut s);
	let t = "materials/Steel";
	let at = |s: &Session, n: &str| tree(s, "Steel").find(n).unwrap().location;
	let joined = |s: &Session, a: &str, b: &str| {
		let t = tree(s, "Steel");
		let n = |i: u32, k: &str| format!("{}.{k}", t.node(i).unwrap().name);
		t.links.iter().any(|l| n(l.from, &l.from_socket) == a && n(l.to, &l.to_socket) == b)
	};
	// turning and spreading keep the middle where it is
	let mid = |s: &Session| (at(s, "Noise") + at(s, "Range")) * 0.5;
	let (m, d) = (mid(&s), at(&s, "Range") - at(&s, "Noise"));
	run(&mut s, "node.scale", json!({"tree": t, "nodes": ["Noise", "Range"], "scale": [2.0, 1.0]}));
	assert!((mid(&s) - m).length() < 1.0 && ((at(&s, "Range") - at(&s, "Noise")).x - d.x * 2.0).abs() < 1.0);
	let a = at(&s, "Range") - at(&s, "Noise");
	run(&mut s, "node.rotate", json!({"tree": t, "nodes": ["Noise", "Range"], "angle": std::f64::consts::PI}));
	let b = at(&s, "Range") - at(&s, "Noise");
	assert!((a.x + b.x).abs() < 1.0, "{a} {b}");
	// sockets nobody uses
	run(&mut s, "node.hide_sockets", json!({"tree": t, "nodes": ["Noise"]}));
	let h = tree(&s, "Steel").find("Noise").unwrap().hidden.clone();
	assert!(h.contains(&">Color".to_string()) && !h.contains(&">Fac".to_string()) && !h.contains(&"Vector".to_string()), "{h:?}");
	run(&mut s, "node.hide_sockets", json!({"tree": t, "nodes": ["Noise"]}));
	assert!(tree(&s, "Steel").find("Noise").unwrap().hidden.is_empty(), "turned round");
	// what the selection feeds
	run(&mut s, "node.select", json!({"tree": t, "nodes": ["Noise"]}));
	run(&mut s, "node.select_linked_to", json!({"tree": t}));
	assert!(tree(&s, "Steel").find("Range").unwrap().selected);
	// a point in two links of one output
	run(&mut s, "node.link", json!({"tree": t, "from": "Noise.Fac", "to": "Metal.Metallic"}));
	let r = run(&mut s, "node.reroute", json!({"tree": t, "links": ["Noise.Fac -> Range.Value", "Noise.Fac -> Metal.Metallic"], "at": [0.0, 0.0]}));
	let l: Vec<&str> = tree(&s, "Steel").nodes.iter().filter(|n| n.kind == "reroute").map(|n| n.name.as_str()).collect();
	assert_eq!(l.len(), 1, "{r}");
	let p = l[0].to_string();
	assert!(joined(&s, "Noise.Fac", &format!("{p}.Input")) && joined(&s, &format!("{p}.Output"), "Range.Value") && joined(&s, &format!("{p}.Output"), "Metal.Metallic"));
	run(&mut s, "node.unlink", json!({"tree": t, "links": [format!("{p}.Output -> Metal.Metallic")]}));
	assert!(!joined(&s, &format!("{p}.Output"), "Metal.Metallic") && joined(&s, &format!("{p}.Output"), "Range.Value"));
	assert!(fail(&mut s, "node.unlink", json!({"tree": t, "links": ["Noise.Fac -> Metal.Metallic"]})).contains("Metal"));
}
#[test]
fn preview_of_a_node() {
	let mut s = session();
	steel(&mut s);
	let t = "materials/Steel";
	let before = code(&s, "Steel");
	run(&mut s, "node.preview", json!({"tree": t, "node": "Noise"}));
	let c = code(&s, "Steel");
	assert!(c != before && !c.contains("principled"), "only what is looked at: {c}");
	// again: the next output; the end of the graph: over
	let r = run(&mut s, "node.preview", json!({"tree": t, "node": "Noise"}));
	assert_eq!(r["preview"], "Noise.Color");
	run(&mut s, "node.mute", json!({"tree": t, "nodes": [r["viewer"]], "on": true}));
	assert!(code(&s, "Steel").contains(".metallic = "), "a muted preview hands the surface on");
	run(&mut s, "node.preview", json!({"tree": t, "off": true}));
	assert_eq!(code(&s, "Steel"), before);
	assert!(tree(&s, "Steel").by_kind("preview").is_none());
}
#[test]
fn worlds_and_lights_begin_with_nodes() {
	let mut s = session();
	let r = run(&mut s, "world.new", json!({"name": "Dusk", "nodes": false}));
	assert_eq!(r["path"], "worlds/Dusk");
	assert_eq!(s.doc.active_scene().world, s.doc.find::<r3d_core::World>("Dusk").unwrap());
	run(&mut s, "prop.set", json!({"path": "worlds/Dusk/strength", "value": 2.5}));
	run(&mut s, "node.start", json!({"tree": "worlds/Dusk"}));
	let w = s.doc.worlds.get(s.doc.active_scene().world).unwrap();
	assert_eq!(w.nodes.find("Background").unwrap().inputs.get("Strength").map(|v| v.f32()), Some(2.5), "as bright as before");
	assert!(fail(&mut s, "node.start", json!({"tree": "worlds/Dusk"})).contains("already"));
}

#[test]
fn inputs_without_a_link_choose_their_coordinates() {
	let mut s = session();
	run(&mut s, "node.build", json!({"tree": "materials/M", "nodes": {"out": ["output_material", {"Surface": "@e"}], "e": ["emission", {"Color": "@n"}], "n": "tex_noise"}}));
	let own = code(&s, "M");
	for (w, c) in [("uv", ").uv"), ("normal", ").N"), ("generated", "generated(")] {
		run(&mut s, "node.set", json!({"tree": "M", "node": "n", "set": {"Vector": w}}));
		assert_eq!(tree(&s, "M").find("n").unwrap().inputs["Vector"], Value::Str(w.into()));
		let new = code(&s, "M");
		assert!(new.matches(c).count() > own.matches(c).count(), "{w}: {new}");
	}
	assert!(fail(&mut s, "node.set", json!({"tree": "M", "node": "n", "set": {"Vector": "somewhere"}})).contains("Vector"));
	run(&mut s, "node.set", json!({"tree": "M", "node": "n", "set": {"Vector": null}}));
	assert_eq!(code(&s, "M"), own);
	// settings of shaders are fixed before they run
	assert!(fail(&mut s, "node.expose", json!({"tree": "M", "node": "n", "settings": ["dimensions"]})).contains("shaders"));
}
#[test]
fn preview_inside_groups() {
	let mut s = session();
	steel(&mut s);
	let t = "materials/Steel";
	let before = code(&s, "Steel");
	let g = run(&mut s, "node.group", json!({"tree": t, "nodes": ["Noise", "Range"], "name": "Rust"}));
	let n = g["node"].as_str().unwrap().to_string();
	let r = run(&mut s, "node.preview", json!({"tree": t, "node": format!("{n}/Noise"), "output": "Fac"}));
	assert_eq!(r["preview"], format!("{n}/Noise.Fac"));
	let c = code(&s, "Steel");
	assert!(c.contains("fbmn3(") && !c.contains(".metallic = "), "{c}");
	// the next output, then something outside again
	let r = run(&mut s, "node.preview", json!({"tree": t, "node": format!("{n}/Noise")}));
	assert_eq!(r["preview"], format!("{n}/Noise.Color"));
	assert!(code(&s, "Steel") != c);
	run(&mut s, "node.preview", json!({"tree": t, "node": n}));
	assert!(!tree(&s, "Steel").by_kind("preview").unwrap().params.contains_key("inside"));
	run(&mut s, "node.preview", json!({"tree": t, "off": true}));
	assert!(code(&s, "Steel").contains(".metallic = ") && before.contains(".metallic = "));
	assert!(fail(&mut s, "node.preview", json!({"tree": t, "node": "Nobody/Noise"})).contains("Nobody"));
}
