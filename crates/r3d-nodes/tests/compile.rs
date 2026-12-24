//! Every program the shader compiler can write must be accepted by naga, inside the real kernel.
use r3d_core::defs::{self, Def, DefKind, SocketKind};
use r3d_core::{Document, Image, ImageSource, Material, Node, NodeTree, TreeKind, Value};
use r3d_nodes::graph::{self, BuildOptions};
use r3d_nodes::shader::{self, Options, Program, uses};
use r3d_render::kernel::{Defines, Programs, Role};
use serde_json::{Value as Json, json};

fn kernel(list: &[Program]) -> Result<String, String> {
	let mut p = Programs::default();
	let mut roles = [false; 4];
	for x in list {
		let role = [("fn vol_@@", Role::Volume), ("fn world_@@", Role::World), ("fn light_@@", Role::Light)].iter().find(|r| x.code.contains(r.0)).map_or(Role::Surface, |r| r.1);
		roles[role as usize] = true;
		p.add(role, x);
	}
	p.uses |= uses::DIFFUSE | uses::GLASS | uses::COAT | uses::SHEEN | uses::SSS | uses::EMIT | uses::ALPHA | uses::METAL | uses::EXTRA | uses::HAIR | uses::ROUGH | uses::SSS_G | uses::AO | uses::PATH | uses::GLASS_PLUS | uses::FACETS | uses::PHASE | uses::CLOTH | uses::PORTAL | uses::RAYCAST | uses::FRESNEL;
	let mut d = Defines::default();
	p.defines(&mut d);
	for (k, v) in [("BATCH", 1u32), ("CARDS", 0), ("THROUGH", 4), ("ENV", 1), ("NEE", 1), ("LAMPS", 1), ("EMITTERS", 1), ("MEDIA", 1), ("CAMERA_KINDS", 1), ("TEXTURES", 4)] {
		d.set(k, v);
	}
	d.set("VOLUMES", roles[1]).set("WORLD", roles[2]).set("LIGHT_NODES", roles[3]);
	let hooks = "fn shade_now(s: ptr<function, Sh>, m: Surf) -> vec4f { return vec4f(m.base, 1.); }\n";
	p.source(&d, &[include_str!("../../r3d-render/src/kernel.wgsl"), include_str!("../../r3d-render/src/media.wgsl"), include_str!("../../r3d-render/src/lobes.wgsl"), hooks]).map_err(|e| e.to_string())
}
fn accept(src: &str) -> Result<(), String> {
	let m = naga::front::wgsl::Frontend::new().parse(src).map_err(|e| e.emit_to_string(src))?;
	naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&m).map(|_| ()).map_err(|e| e.emit_to_string(src))
}
/// The hair lobe and the finer glass of the kernel need their libraries.
fn hair() -> Program {
	let doc = Document::new();
	let mut t = NodeTree::new(TreeKind::Shader);
	graph::build(&doc, &mut t, &json!({"nodes": {"o": ["output_material", {"Surface": "@m"}], "m": ["mix_shader", {"Shader 1": "@h", "Shader 2": "@g"}], "h": "bsdf_hair_principled", "g": ["bsdf_glass", {"Thin Film Thickness": 300.0}]}}), BuildOptions::default()).unwrap();
	shader::compile(&doc, &t, Options::default(), false)
}
/// Check many at once; on failure look for the guilty ones.
fn check(list: Vec<(String, Program)>) {
	let hair = hair();
	let mut bad = Vec::new();
	for (n, p) in &list {
		if !p.errors.is_empty() {
			bad.push(format!("{n}: {}", p.errors.join("; ")));
		}
	}
	for part in list.chunks(150) {
		let mut all: Vec<Program> = part.iter().map(|x| x.1.clone()).collect();
		all.push(hair.clone());
		if kernel(&all).and_then(|s| accept(&s)).is_err() {
			for (n, p) in part {
				if let Err(e) = kernel(&[p.clone(), hair.clone()]).and_then(|s| accept(&s)) {
					bad.push(format!("{n}: {}\n{}", e.lines().take(14).collect::<Vec<_>>().join("\n"), if bad.len() < 3 { p.code.as_str() } else { "" }));
				}
			}
		}
	}
	assert!(bad.is_empty(), "{} programs are broken:\n{}", bad.len(), bad.iter().take(12).cloned().collect::<Vec<_>>().join("\n----\n"));
}

fn scene() -> Document {
	r3d_nodes::init();
	let mut doc = Document::new();
	doc.add(Image { name: "Wall.1001".into(), source: ImageSource::Tiled, tiles: vec![1001, 1002], ..Default::default() });
	doc.add(Image { name: "Wall.1002".into(), ..Default::default() });
	doc
}
/// Node kinds the shader compiler knows, except ends and groups.
fn kinds() -> Vec<std::sync::Arc<Def>> {
	defs::list(DefKind::Node).into_iter().filter(|d| d.trees.contains(&TreeKind::Shader) && !matches!(d.category.as_str(), "output" | "group" | "layout")).collect()
}
/// A source for a socket of any kind.
fn feed(tree: &mut NodeTree, kind: SocketKind, r: u32) -> (u32, &'static str) {
	let add = |t: &mut NodeTree, k: &str| {
		let n = graph::new_node(k).unwrap();
		t.add(n)
	};
	match (kind, r % 3) {
		(SocketKind::Shader, 0) => (add(tree, "bsdf_principled"), "BSDF"),
		(SocketKind::Shader, 1) => (add(tree, "emission"), "Emission"),
		(SocketKind::Shader, _) => (add(tree, "bsdf_glossy"), "BSDF"),
		(SocketKind::Volume, _) => (add(tree, "volume_principled"), "Volume"),
		(SocketKind::Vector | SocketKind::Color, 0) => (add(tree, "tex_noise"), "Color"),
		(SocketKind::Vector | SocketKind::Color, 1) => (add(tree, "geometry"), "Position"),
		(_, 0) => (add(tree, "tex_noise"), "Fac"),
		(_, 1) => (add(tree, "layer_weight"), "Facing"),
		_ => (add(tree, "geometry"), "Normal"),
	}
}
fn root(tree: &mut NodeTree, from: u32, socket: &str, kind: SocketKind) {
	let o = tree.add(graph::new_node("output_material").unwrap());
	match kind {
		SocketKind::Shader => tree.link(from, socket, o, "Surface", false),
		SocketKind::Volume => tree.link(from, socket, o, "Volume", false),
		_ => {
			let e = tree.add(graph::new_node("emission").unwrap());
			tree.link(from, socket, e, "Color", false);
			tree.link(e, "Emission", o, "Surface", false);
		}
	}
}
fn programs(doc: &Document, tree: &NodeTree, name: &str, blend: bool, out: &mut Vec<(String, Program)>) {
	for inline in [true, false] {
		let o = Options { inline, blend };
		let volume = tree.by_kind("output_material").is_some_and(|n| tree.input_link(n.id, "Volume").is_some());
		let p = match shader::compile_volume(doc, tree, o, false).filter(|_| volume) {
			Some(p) => p,
			None => shader::compile(doc, tree, o, false),
		};
		if !out.iter().any(|x| x.1.code == p.code) {
			out.push((format!("{name} inline={inline}"), p));
		}
	}
}
/// Settings worth trying: the defaults, then each option of each choice and each switch turned.
fn variants(d: &Def, img: Value) -> Vec<Node> {
	let base = {
		let mut n = graph::new_node(&d.id).unwrap();
		if d.prop("image").is_some() {
			n.params.insert("image".into(), img);
		}
		if d.id == "tex_ies" {
			n.params.insert("path".into(), concat!(env!("CARGO_MANIFEST_DIR"), "/tests/lamp.ies").into());
		}
		if d.id == "shader_raycast" {
			let item = |l: &[&str]| Value::List(l.iter().map(|s| Value::from(*s)).collect());
			n.params.insert("items".into(), Value::List(vec![item(&["Tone", "color", "paint"]), item(&["Way", "vector"]), item(&["High", "float", "height"])]));
		}
		if d.id == "bsdf_glass" || d.id == "bsdf_refraction" {
			// a mirror has no facets to choose
			n.inputs.insert("Roughness".into(), 0.5.into());
		}
		n
	};
	let mut v = vec![base.clone()];
	let mut with = |p: &str, x: Value| {
		let mut n = base.clone();
		n.params.insert(p.into(), x);
		v.push(n);
	};
	for p in &d.props {
		for o in p.options.iter().skip(1) {
			with(&p.name, o.0.as_str().into());
		}
		if let Value::Bool(b) = p.default {
			with(&p.name, (!b).into());
		}
	}
	if d.prop("dimensions").is_some() && d.props.len() > 1 && matches!(d.id.as_str(), "tex_noise" | "tex_voronoi") {
		for dim in ["1d", "2d", "4d"] {
			for p in d.props.iter().filter(|p| p.name != "dimensions") {
				for o in &p.options {
					let mut n = base.clone();
					n.params.insert("dimensions".into(), dim.into());
					n.params.insert(p.name.clone(), o.0.as_str().into());
					v.push(n);
				}
			}
		}
	}
	if d.id == "color_ramp" {
		for (a, b) in [("cardinal", "rgb"), ("b_spline", "hsv"), ("linear", "hsl"), ("ease", "hsv")] {
			let mut n = base.clone();
			n.params.insert("interpolation".into(), a.into());
			n.params.insert("mode".into(), b.into());
			n.params.insert("stops".into(), Value::List([(0.0, 0.2), (0.4, 0.9), (0.7, 0.1), (1.0, 0.5)].iter().map(|s| r3d_nodes::tex::stop(s.0, [s.1, 0.3, 0.6, s.1])).collect()));
			v.push(n);
		}
	}
	v
}

#[test]
fn each_node_alone() {
	let doc = scene();
	let img = Value::Ref(doc.find::<Image>("Wall.1001").unwrap().into());
	let mut out = Vec::new();
	for d in kinds() {
		for (i, n) in variants(&d, img.clone()).into_iter().enumerate() {
			for linked in [false, true] {
				for o in &d.outputs {
					let mut t = NodeTree::new(TreeKind::Shader);
					let id = t.add(n.clone());
					if linked {
						for (k, s) in d.inputs.iter().enumerate() {
							if d.id == "bevel" {
								continue;
							}
							let (f, fs) = feed(&mut t, s.kind, k as u32 + i as u32);
							t.link(f, fs, id, &s.name, false);
						}
					}
					root(&mut t, id, &o.name, o.kind);
					programs(&doc, &t, &format!("{} #{i} linked={linked} {}", d.id, o.name), d.id == "shader_to_rgb", &mut out);
				}
			}
		}
	}
	println!("{} programs of {} kinds", out.len(), kinds().len());
	assert!(out.len() > 500);
	check(out);
}

/// Small random numbers without another crate.
struct Dice(u64);
impl Dice {
	fn roll(&mut self, n: usize) -> usize {
		self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
		((self.0 >> 33) % n.max(1) as u64) as usize
	}
}
#[test]
fn random_graphs() {
	let doc = scene();
	let img = Value::Ref(doc.find::<Image>("Wall.1001").unwrap().into());
	let all: Vec<_> = kinds().into_iter().filter(|d| d.id != "shader_to_rgb" && d.id != "thin_guide").collect();
	let mut out = Vec::new();
	for seed in 0..120u64 {
		let mut r = Dice(seed * 7919 + 1);
		let mut t = NodeTree::new(TreeKind::Shader);
		let mut made: Vec<(u32, SocketKind, String)> = Vec::new();
		for _ in 0..14 {
			let d = &all[r.roll(all.len())];
			let v = variants(d, img.clone());
			let id = t.add(v[r.roll(v.len())].clone());
			for s in &d.inputs {
				let fit: Vec<_> = made.iter().filter(|m| m.1.converts(s.kind) && (m.1 == SocketKind::Shader) == (s.kind == SocketKind::Shader)).collect();
				if !fit.is_empty() && r.roll(3) > 0 && d.id != "bevel" {
					let m = fit[r.roll(fit.len())];
					t.link(m.0, &m.2, id, &s.name, false);
				}
			}
			made.extend(d.outputs.iter().map(|o| (id, o.kind, o.name.clone())));
		}
		let last = made.iter().rev().find(|m| m.1 == SocketKind::Shader).or(made.last()).unwrap().clone();
		root(&mut t, last.0, &last.2, last.1);
		// and a surface that is pushed about
		if let Some(m) = made.iter().rev().find(|m| m.1 == SocketKind::Vector) {
			let o = t.by_kind("output_material").unwrap().id;
			t.link(m.0, &m.2, o, "Displacement", false);
		}
		programs(&doc, &t, &format!("seed {seed}"), seed % 2 == 0, &mut out);
	}
	check(out);
}

#[test]
fn worlds_lights_and_groups() {
	let mut doc = scene();
	let mut out = Vec::new();
	let build = |doc: &Document, t: &mut NodeTree, j: Json| graph::build(doc, t, &j, BuildOptions { clear: true, layout: true }).unwrap();
	let mut w = NodeTree::new(TreeKind::Shader);
	build(
		&doc,
		&mut w,
		json!({"nodes": {
			"out": ["output_world", {"Surface": "@mix"}],
			"mix": ["mix_shader", {"Fac": "@path.Is Camera Ray", "Shader 1": "@sky", "Shader 2": "@env"}],
			"sky": ["background", {"Color": "@day", "Strength": 0.5}], "day": ["tex_sky", {"Vector": "@at.Generated"}],
			"env": ["background", {"Color": "@pic"}], "pic": ["tex_environment", {"image": "Wall.1001", "projection": "mirror_ball"}],
			"at": "tex_coord", "path": "light_path"
		}}),
	);
	for inline in [true, false] {
		out.push(("world".to_string(), shader::compile_world(&doc, &w, Options { inline, blend: false }, false)));
	}
	let mut l = NodeTree::new(TreeKind::Shader);
	build(&doc, &mut l, json!({"nodes": {"out": ["output_light", {"Surface": "@e"}], "e": ["emission", {"Strength": "@i"}], "i": ["tex_ies", {"path": concat!(env!("CARGO_MANIFEST_DIR"), "/tests/lamp.ies"), "Vector": "@c.Normal"}], "c": "tex_coord"}}));
	out.push(("light".into(), shader::compile_light(&doc, &l, Options::default(), false)));
	// a group in a group, a mute, a reroute, a volume
	let mut g = NodeTree::new(TreeKind::Shader);
	build(
		&doc,
		&mut g,
		json!({"interface": [{"name": "Scale", "default": 4.0}, {"name": "Tint", "kind": "color"}, {"name": "Surface", "kind": "shader", "output": true}, {"name": "Dust", "kind": "shader", "output": true}],
			"nodes": {"o": ["group_output", {"Surface": "@b", "Dust": "@v"}], "b": ["bsdf_principled", {"Base Color": "$Tint", "Roughness": "@r"}], "r": ["reroute", {"Input": "@n.Fac"}], "n": ["tex_noise", {"Scale": "$Scale"}], "v": ["volume_scatter", {"Color": "$Tint"}]}}),
	);
	let inner = doc.add(r3d_core::NodeGroup { name: "Inner".into(), nodes: g, ..Default::default() });
	let mut m = Material::default();
	build(&doc, &mut m.nodes, json!({"nodes": {"o": ["output_material", {"Surface": "@m", "Volume": "@a.Dust"}], "a": ["group", {"group": "Inner", "Scale": 9.0}], "b": {"kind": "group", "group": "Inner", "mute": true}, "m": ["mix_shader", {"Shader 1": "@a.Surface", "Shader 2": "@b.Surface"}]}}));
	assert_eq!(m.nodes.find("a").unwrap().inputs["Scale"], Value::Float(9.0));
	assert_eq!(m.nodes.find("a").unwrap().group, inner);
	out.push(("groups".into(), shader::compile(&doc, &m.nodes, Options { inline: true, blend: true }, false)));
	out.push(("group volume".into(), shader::compile_volume(&doc, &m.nodes, Options { inline: true, blend: true }, false).unwrap()));
	assert!(out.last().unwrap().1.code.contains("scatter"));
	check(out);
	// what cannot work says so
	let e = graph::build(&doc, &mut m.nodes, &json!({"nodes": {"x": ["bsdf_principled", {"Rough": 1}]}}), BuildOptions::default()).unwrap_err();
	assert!(format!("{e:#}").contains("Roughness"), "{e:#}");
	let e = graph::build(&doc, &mut m.nodes, &json!({"nodes": {"x": ["math", {"A": "@y"}], "y": ["math", {"A": "@x"}]}}), BuildOptions::default()).unwrap_err();
	assert!(format!("{e:#}").contains("circle"), "{e:#}");
	let e = graph::build(&doc, &mut m.nodes, &json!({"nodes": {"x": ["math", {"A": "@y"}], "y": "bsdf_glossy"}}), BuildOptions::default()).unwrap_err();
	assert!(format!("{e:#}").contains("shader"), "{e:#}");
}

#[test]
fn library_presets() {
	let doc = scene();
	let mut list = Vec::new();
	for p in r3d_nodes::commands::library::presets().iter().filter(|p| p.category != "watch") {
		let m = r3d_nodes::commands::library::make(&doc, &p.name, 0.7, "Object").unwrap_or_else(|e| panic!("{}: {e:#}", p.name));
		programs(&doc, &m.nodes, &p.name, false, &mut list);
	}
	check(list);
}

#[test]
#[ignore = "benchmark"]
fn a_hundred_nodes() {
	let doc = scene();
	let mut t = NodeTree::new(TreeKind::Shader);
	let mut nodes = serde_json::Map::new();
	nodes.insert("c0".into(), "tex_coord".into());
	nodes.insert("m0".into(), json!(["rgb", {}]));
	for i in 1..=16 {
		let kind = ["tex_noise", "tex_voronoi", "tex_wave", "tex_magic"][i % 4];
		let out = if kind == "tex_voronoi" { "Distance" } else { "Fac" };
		nodes.insert(format!("p{i}"), json!(["mapping", {"Vector": "@c0.Object", "Location": [i, 0, 0]}]));
		nodes.insert(format!("t{i}"), json!([kind, {"Vector": format!("@p{i}"), "Scale": i}]));
		nodes.insert(format!("r{i}"), json!(["map_range", {"Value": format!("@t{i}.{out}"), "To Max": 0.8}]));
		nodes.insert(format!("h{i}"), json!(["hue_saturation", {"Color": format!("@t{i}.Color"), "Saturation": 0.7}]));
		nodes.insert(format!("f{i}"), json!(["math", {"operation": "power", "A": format!("@r{i}"), "B": 1.5}]));
		nodes.insert(format!("m{i}"), json!(["mix", {"Fac": format!("@f{i}"), "A": format!("@m{}", i - 1), "B": format!("@h{i}")}]));
	}
	nodes.insert("s".into(), json!(["bsdf_principled", {"Base Color": "@m16", "Roughness": "@f3"}]));
	nodes.insert("o".into(), json!(["output_material", {"Surface": "@s"}]));
	graph::build(&doc, &mut t, &json!({"nodes": nodes}), BuildOptions::default()).unwrap();
	let best = |f: &mut dyn FnMut()| {
		(0..20)
			.map(|_| {
				let s = std::time::Instant::now();
				f();
				s.elapsed().as_secs_f64() * 1e3
			})
			.fold(f64::MAX, f64::min)
	};
	let mut p = Program::default();
	let a = best(&mut || p = shader::compile(&doc, &t, Options::default(), false));
	assert!(p.errors.is_empty(), "{:?}", p.errors);
	let mut src = String::new();
	let b = best(&mut || src = kernel(&[p.clone(), hair()]).unwrap());
	let c = best(&mut || accept(&src).unwrap());
	println!("{} nodes: graph to WGSL {a:.2} ms ({} lines), kernel source with it {b:.2} ms, naga reads and checks all of it {c:.1} ms", t.nodes.len(), p.code.lines().count());
	// with the driver: the first tiny picture of a new kernel, then the same again
	let mut doc = doc;
	let m = doc.add(Material { name: "Hundred".into(), nodes: t, ..Default::default() });
	let mesh = doc.add(r3d_core::Mesh { materials: vec![m], ..r3d_geom::prim::plane(2.0) });
	doc.spawn(r3d_core::Object::new("Plane", Some(mesh.into())), None);
	let cam = doc.add(r3d_core::Camera::default());
	let cam = doc.spawn(r3d_core::Object { location: glam::Vec3::Z * 4.0, ..r3d_core::Object::new("Camera", Some(cam.into())) }, None);
	let s = doc.scene;
	doc.get_mut(s).unwrap().camera = cam;
	let mut r = r3d_render::Tracer::new(r3d_gpu::Gpu::shared().unwrap(), std::sync::Arc::new(r3d_eval::Evaluator::new())).unwrap();
	for _ in 0..2 {
		let s = std::time::Instant::now();
		let mut j = r.start(&doc, r3d_render::Job { width: 16, height: 16, samples: 1, ..r3d_render::Job::of(&doc, 1.0) }).unwrap();
		assert!(j.stage.errors.is_empty(), "{:?}", j.stage.errors);
		r.run(&mut j, &|| false).unwrap();
		println!("16x16 picture with it: {:.0} ms", s.elapsed().as_secs_f64() * 1e3);
	}
}
