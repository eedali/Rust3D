//! Node trees of .blend files. The files come from tools/blend_sample.py; tools/blend_compare.py checks a dump of what came
//! in against what was set.
use r3d_core::defs::{self, DefKind};
use r3d_core::{Document, NodeTree, Registry, Session};
use serde_json::{Value as Json, json};
use std::path::Path;
use std::sync::Arc;

fn open(path: &str) -> (Session, Vec<String>) {
	r3d_nodes::init();
	r3d_geom::init();
	r3d_geonodes::init();
	r3d_rig::init();
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_io::register(&mut r);
	r3d_geonodes::register(&mut r);
	let mut s = Session::new(Arc::new(r));
	let v = s.run("file.import", json!({ "path": path })).unwrap();
	let notes = v["notes"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_string()).collect();
	let d = &s.doc;
	for (at, t) in d.node_groups.iter().map(|(_, g)| (&g.name, &g.nodes)).chain(d.materials.iter().map(|(_, m)| (&m.name, &m.nodes))) {
		for n in &t.nodes {
			let def = defs::def(DefKind::Node, &n.kind).unwrap_or_else(|| panic!("{at}: no node {}", n.kind));
			for (k, v) in &n.params {
				let p = def.prop(k).unwrap_or_else(|| panic!("{at}: {} has no setting {k}", n.kind));
				assert!(p.options.is_empty() || v.as_str().is_some_and(|w| p.options.iter().any(|o| o.0 == w)), "{at}: {} {k} = {v:?} is no choice", n.kind);
			}
		}
	}
	(s, notes)
}
fn tree(doc: &Document, t: &NodeTree) -> Json {
	let name = |id: u32| t.node(id).map(|n| n.name.clone()).unwrap_or_default();
	let map = |m: &r3d_core::PropMap| m.iter().map(|(k, v)| (k.clone(), doc.to_json(v))).collect::<serde_json::Map<_, _>>();
	let nodes: serde_json::Map<String, Json> = t
		.nodes
		.iter()
		.map(|n| {
			let s = r3d_nodes::graph::sockets(doc, t, n);
			let l = |l: &[r3d_core::defs::SocketDef]| l.iter().map(|s| json!([s.name, s.kind.name(), s.implicit])).collect::<Vec<_>>();
			let j = json!({ "kind": n.kind, "params": map(&n.params), "inputs": map(&n.inputs), "exposed": n.exposed, "hidden": n.hidden, "mute": n.mute, "hide": n.collapsed, "frame": name(n.frame), "label": n.label,
				"at": [n.location.x, n.location.y], "group": doc.node_groups.get(n.group).map(|g| g.name.clone()), "in": l(&s.inputs), "out": l(&s.outputs) });
			(n.name.clone(), j)
		})
		.collect();
	let links: Vec<Json> = t.links.iter().map(|l| json!([name(l.from), l.from_socket, name(l.to), l.to_socket])).collect();
	let face: Vec<Json> = t.interface.iter().map(|i| json!({ "name": i.name, "kind": i.kind, "default": doc.to_json(&i.default), "min": i.min, "max": i.max, "desc": i.desc, "out": i.output, "implicit": i.implicit, "panel": i.panel, "attribute": i.attribute, "domain": i.domain, "unit": i.unit })).collect();
	json!({ "nodes": nodes, "links": links, "interface": face })
}
fn dump(s: &Session, notes: &[String]) -> Json {
	let d = &s.doc;
	let groups: serde_json::Map<String, Json> = d.node_groups.iter().map(|(_, g)| (g.name.clone(), tree(d, &g.nodes))).chain(d.materials.iter().map(|(_, m)| (m.name.clone(), tree(d, &m.nodes)))).collect();
	let mods: serde_json::Map<String, Json> = d.objects.iter().flat_map(|(_, o)| o.modifiers.iter().map(|m| (format!("{}/{}", o.name, m.name), m.params.iter().map(|(k, v)| (k.clone(), d.to_json(v))).collect::<serde_json::Map<_, _>>().into()))).collect();
	let lights: serde_json::Map<String, Json> = d.lights.iter().map(|(_, l)| (l.name.clone(), json!({ "kind": format!("{:?}", l.kind), "power": l.power, "radius": l.radius, "size": [l.size_x, l.size_y], "spot": [l.spot_size, l.spot_blend], "spread": l.spread, "angle": l.angle }))).collect();
	json!({ "trees": groups, "modifiers": mods, "lights": lights, "notes": notes })
}

/// `R3D_BLEND=in.blend R3D_OUT=out.json cargo test -p r3d-io --test blend_nodes -- --ignored dump_file`
#[test]
#[ignore = "a tool: writes down what an import gives"]
fn dump_file() {
	let (from, to) = (std::env::var("R3D_BLEND").unwrap(), std::env::var("R3D_OUT").unwrap());
	for f in from.split(';') {
		let start = std::time::Instant::now();
		let (s, notes) = open(f);
		let name = Path::new(f).file_stem().unwrap().to_string_lossy().into_owned();
		println!("{name}: {} groups, {} notes, {:.2} s", s.doc.node_groups.iter().count(), notes.len(), start.elapsed().as_secs_f64());
		let out = if from.contains(';') { format!("{to}/{name}.json") } else { to.clone() };
		std::fs::write(out, serde_json::to_string(&dump(&s, &notes)).unwrap()).unwrap();
	}
}
/// Pictures of all files in the folder R3D_BLEND, for tools/blend_looks.py; R3D_OUT = "160 64": size and samples.
#[test]
#[ignore = "a tool: renders files on the card"]
fn render_folder() {
	use r3d_render::{Job, Tracer};
	let dir = std::env::var("R3D_BLEND").unwrap();
	let want: Vec<u32> = std::env::var("R3D_OUT").unwrap_or_default().split_whitespace().filter_map(|x| x.parse().ok()).collect();
	let only = std::env::var("R3D_ONLY").unwrap_or_default();
	let (size, samples) = (want.first().copied().unwrap_or(160), want.get(1).copied().unwrap_or(64));
	// a third number is the height; then every picture is made twice with other random numbers, and the second time is told
	let height = want.get(2).copied();
	let gpu = r3d_gpu::Gpu::shared().unwrap();
	// kernel files and library pieces under work, without building anything anew
	if let Ok(d) = std::env::var("R3D_WGSL") {
		std::fs::read_dir(&d).unwrap().map(|f| f.unwrap().path()).filter(|f| f.extension().is_some_and(|e| e == "lib")).for_each(|f| r3d_nodes::shader::add_library(&std::fs::read_to_string(f).unwrap()));
		*r3d_render::kernel::OTHER.lock() = Some(d.into());
	}
	let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|f| f.unwrap().path()).filter(|f| f.extension().is_some_and(|e| e == "blend")).collect();
	files.sort();
	for f in files {
		let name = f.file_stem().unwrap().to_string_lossy().into_owned();
		if !only.is_empty() && !only.split(' ').any(|o| o == name) {
			continue;
		}
		let (s, notes) = open(&f.to_string_lossy());
		let mut t = Tracer::new(gpu.clone(), Arc::new(r3d_eval::Evaluator::new())).unwrap();
		if let Some(height) = height {
			let mut doc = s.doc.clone();
			for (k, end) in ["f32", "f32", "b32"].iter().enumerate() {
				doc.active_scene_mut().render.seed = k as i32;
				let mut r = t.start(&doc, Job { width: size, height, samples, final_quality: true, ..Job::of(&doc, doc.active_scene().frame) }).unwrap();
				let now = std::time::Instant::now();
				t.run(&mut r, &|| false).unwrap();
				let l = t.read(&r).unwrap().wait(&gpu).unwrap();
				println!("{name}: {k} {:.3} s", now.elapsed().as_secs_f64());
				std::fs::write(f.with_extension(end), l.color.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>()).unwrap();
			}
			continue;
		}
		let mut r = t.start(&s.doc, Job { width: size, height: size, samples, final_quality: true, ..Job::of(&s.doc, s.doc.active_scene().frame) }).unwrap();
		println!("{name}: {notes:?} {:?}", r.stage.errors);
		t.run(&mut r, &|| false).unwrap();
		let l = t.read(&r).unwrap().wait(&gpu).unwrap();
		std::fs::write(f.with_extension("f32"), l.color.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>()).unwrap();
	}
}
/// Where the points of all objects with node modifiers are and how much there is of everything, for tools/blend_values.py.
#[test]
#[ignore = "a tool: writes down what the graphs of a file make"]
fn run_file() {
	let (from, to) = (std::env::var("R3D_BLEND").unwrap(), std::env::var("R3D_OUT").unwrap());
	let (mut s, notes) = open(&from);
	let list: Vec<_> = s.doc.objects.iter().filter(|(_, o)| o.modifiers.iter().any(|m| m.kind == "nodes")).map(|(i, o)| (i, o.name.clone(), o.modifiers.iter().map(|m| m.name.clone()).collect::<Vec<_>>())).collect();
	let mut out = serde_json::Map::new();
	for (i, (id, name, mods)) in list.into_iter().enumerate() {
		if std::env::var("R3D_ONLY").is_ok_and(|o| !name.contains(&o)) {
			continue;
		}
		if i % 200 == 199 {
			// thousands of results do not fit into memory
			*s.ext::<r3d_eval::Evaluator>() = r3d_eval::Evaluator::new();
		}
		let start = std::time::Instant::now();
		if std::env::var("R3D_LOUD").is_ok() {
			eprintln!("{name}");
		}
		let mut parts = serde_json::Map::new();
		let mut error = Json::Null;
		let mut from = 0;
		loop {
			match s.run("nodes.table", json!({ "object": name, "columns": ["position"], "start": from, "count": 1000 })) {
				Ok(t) => {
					let mut more = false;
					for part in t["parts"].as_array().unwrap() {
						let e = parts.entry(part["part"].as_str().unwrap()).or_insert(json!({ "n": part["length"], "p": [] }));
						let l = part["columns"]["position"].as_array().cloned().unwrap_or_default();
						more |= l.len() == 1000 && from < 3000;
						e["p"].as_array_mut().unwrap().extend(l);
					}
					from += 1000;
					if !more {
						break;
					}
				}
				Err(e) => {
					error = json!(format!("{e:#}"));
					break;
				}
			}
		}
		for d in ["edge", "face", "corner", "curve"] {
			if let Ok(t) = s.run("nodes.table", json!({ "object": name, "domain": d, "columns": ["position"], "count": 0 })) {
				for part in t["parts"].as_array().unwrap() {
					if let Some(e) = parts.get_mut(part["part"].as_str().unwrap()) {
						e[d] = part["length"].clone();
					}
				}
			}
		}
		// R3D_FACES: how the mesh is put together, too
		if std::env::var("R3D_FACES").is_ok() && let Some(e) = parts.get_mut("mesh") {
			let snap = s.doc.clone();
			let w = r3d_eval::World::new(&snap);
			let opt = r3d_eval::Options { time: snap.active_scene().frame, render: false, aspect: 1.0, camera: r3d_core::Id::NONE };
			let g = s.ext::<r3d_eval::Evaluator>().geometry(&snap, &w, id, &opt).unwrap();
			if let Some(m) = &r3d_geonodes::modifier::from_geometry(&g, None).mesh {
				e["faces"] = (0..m.faces()).map(|f| m.face_verts(f).to_vec()).collect::<Vec<_>>().into();
				e["edges"] = m.edges.iter().map(|e| e.to_vec()).collect::<Vec<_>>().into();
				e["loop_edges"] = m.corner_edges.to_vec().into();
				e["attrs"] = m.attrs.iter().map(|(k, a)| (k.clone(), match &a.data {
					r3d_core::AttrData::Bool(v) => json!(v.to_vec()),
					r3d_core::AttrData::I32(v) => json!(v.to_vec()),
					r3d_core::AttrData::F32(v) => json!(v.to_vec()),
					r3d_core::AttrData::Vec2(v) => json!(v.iter().map(|v| v.to_array()).collect::<Vec<_>>()),
					r3d_core::AttrData::Vec3(v) => json!(v.iter().map(|v| v.to_array()).collect::<Vec<_>>()),
					r3d_core::AttrData::Vec4(v) => json!(v.iter().map(|v| v.to_array()).collect::<Vec<_>>()),
				})).collect::<serde_json::Map<_, _>>().into();
			}
		}
		let warn: Vec<String> = mods.iter().filter_map(|m| r3d_geonodes::modifier::report(id, m)).flat_map(|r| r.warnings.into_iter().map(|w| format!("{w:?}"))).collect();
		if start.elapsed().as_secs_f64() > 1.0 {
			println!("{name}: {:.2} s", start.elapsed().as_secs_f64());
		}
		out.insert(name, json!({ "parts": parts, "warn": warn, "error": error }));
	}
	std::fs::write(to, json!({ "objects": out, "notes": notes }).to_string()).unwrap();
}
/// All kinds of nodes with settings and sockets.
#[test]
#[ignore = "a tool: writes down all kinds of nodes"]
fn dump_kinds() {
	r3d_nodes::init();
	r3d_geonodes::init();
	let l = |l: &[r3d_core::defs::SocketDef]| l.iter().map(|s| json!([s.name, s.kind.name(), format!("{:?}", s.default), s.implicit])).collect::<Vec<_>>();
	let m: serde_json::Map<String, Json> = defs::list(DefKind::Node)
		.iter()
		.map(|d| {
			let p: Vec<Json> = d.props.iter().map(|p| json!([p.name, format!("{:?}", p.default), p.options.iter().map(|o| &o.0).collect::<Vec<_>>()])).collect();
			(d.id.clone(), json!({ "label": d.label, "category": d.category, "trees": format!("{:?}", d.trees), "props": p, "in": l(&d.inputs), "out": l(&d.outputs) }))
		})
		.collect();
	std::fs::write(std::env::var("R3D_OUT").unwrap(), serde_json::to_string(&m).unwrap()).unwrap();
}

/// Graphs with zones, groups, menus, closures and moving inputs put the points where the reference has them. The file and the
/// numbers come from tools/blend_nodes_test.py.
#[test]
fn graphs_do_what_they_do_there() {
	let here = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/");
	let (mut s, notes) = open(&format!("{here}nodes.blend"));
	assert!(notes.is_empty(), "{notes:#?}");
	let want: Json = serde_json::from_str(&std::fs::read_to_string(format!("{here}nodes.json")).unwrap()).unwrap();
	let mut bad = Vec::new();
	for (frame, objects) in want.as_object().unwrap() {
		s.doc.active_scene_mut().frame = frame.parse().unwrap();
		for (name, want) in objects.as_object().unwrap() {
			let t = s.run("nodes.table", json!({ "object": name, "columns": ["position"], "count": 100 })).unwrap();
			let got: Vec<[f32; 3]> = serde_json::from_value(t["parts"][0]["columns"]["position"].clone()).unwrap_or_default();
			let want: Vec<[f32; 3]> = serde_json::from_value(want.clone()).unwrap();
			let near = got.len() == want.len() && got.iter().zip(&want).all(|(a, b)| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 2e-4));
			if !near {
				bad.push(format!("{name}, frame {frame}: {got:?}\n  not {want:?}"));
			}
		}
	}
	assert!(bad.is_empty(), "{}", bad.join("\n"));
	// the groups out of nodes_lib.blend were linked; without that file they are missing, and it says so
	let alone = std::env::temp_dir().join(format!("r3d-alone-{}.blend", std::process::id()));
	std::fs::copy(format!("{here}nodes.blend"), &alone).unwrap();
	let (s, notes) = open(&alone.to_string_lossy());
	std::fs::remove_file(&alone).unwrap();
	assert!(notes.iter().any(|n| n.contains("nodes_lib.blend")), "{notes:#?}");
	assert_eq!(s.doc.objects.iter().count(), 5);
}
