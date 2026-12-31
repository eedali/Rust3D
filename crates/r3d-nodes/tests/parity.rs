//! Textures and maths on the processor must give what the shader gives. One small dispatch.
use glam::{Vec3, Vec4};
use r3d_core::{Document, NodeTree, TreeKind};
use r3d_nodes::field::{self, Kind, Places};
use r3d_nodes::graph::{self, BuildOptions};
use r3d_nodes::shader::{self, Options, Program, uses};
use rayon::prelude::*;
use r3d_render::kernel::{Defines, Programs, Role};
use serde_json::{Value as Json, json};
use r3d_gpu::wgpu::*;

const N: usize = 512;

fn place(i: usize) -> Vec3 {
	let h = |k: u32| (i as u32).wrapping_mul(2654435761).wrapping_add(k.wrapping_mul(0x9e3779b9)).rotate_left(13).wrapping_mul(0x85ebca6b) >> 12;
	Vec3::new(h(1) as f32, h(2) as f32, h(3) as f32) / (1 << 20) as f32 * 6.0 - 3.0
}
fn cases() -> Vec<(String, Json, f32)> {
	let mut out: Vec<(String, Json, f32)> = Vec::new();
	let mut add = |name: &str, node: Json, tol: f32| {
		let kind = node[0].as_str().unwrap().to_string();
		let socket = ["Fac", "Color", "Value", "Vector", "Distance", "Result", "Val"];
		let d = r3d_core::defs::def(r3d_core::DefKind::Node, &kind).unwrap();
		for o in d.outputs.iter().filter(|o| socket.contains(&o.name.as_str()) || o.name == "Position") {
			out.push((format!("{name} {}", o.name), json!({"o": ["output_material", {"Surface": "@e"}], "e": ["emission", {"Color": format!("@n.{}", o.name)}], "n": node, "c": "tex_coord", "w": ["math", {"operation": "sine", "A": "@c.Object"}]}), tol));
		}
	};
	let p = "@c.Object";
	for t in ["fbm", "multifractal", "hetero", "hybrid", "ridged"] {
		add(t, json!(["tex_noise", {"type": t, "Vector": p, "Scale": 1.7, "Detail": 3.5, "Distortion": 0.4, "Offset": 0.8, "Gain": 1.2}]), 2e-4);
	}
	for d in ["1d", "2d", "4d"] {
		add(d, json!(["tex_noise", {"dimensions": d, "Vector": p, "W": "@w", "Scale": 2.0, "normalize": false}]), 2e-4);
		add(d, json!(["tex_noise", {"dimensions": d, "type": "ridged", "Vector": p, "W": "@w", "Scale": 2.0, "Detail": 2.5, "Distortion": 0.3}]), 2e-4);
		for f in ["f1", "f2", "smooth_f1", "distance_to_edge", "n_sphere_radius"] {
			add(&format!("voronoi {d} {f}"), json!(["tex_voronoi", {"dimensions": d, "feature": f, "Vector": p, "W": "@w", "Scale": 1.3}]), 2e-4);
		}
	}
	add("voronoi 3d smooth", json!(["tex_voronoi", {"feature": "smooth_f1", "Vector": p, "Scale": 1.3}]), 2e-4);
	for m in ["euclidean", "manhattan", "chebychev", "minkowski"] {
		add(m, json!(["tex_voronoi", {"metric": m, "Exponent": 1.5, "Vector": p, "Detail": 2.0, "Scale": 1.1}]), 2e-4);
	}
	for (t, d, s) in [("bands", "x", "sine"), ("rings", "z", "saw"), ("bands", "diagonal", "triangle"), ("rings", "diagonal", "sine")] {
		add(t, json!(["tex_wave", {"type": t, "direction": d, "profile": s, "Vector": p, "Distortion": 0.6, "Scale": 0.4}]), 2e-4);
	}
	add("magic", json!(["tex_magic", {"depth": 3, "Vector": p, "Scale": 0.7}]), 2e-4);
	for t in ["linear", "quadratic", "easing", "diagonal", "spherical", "quadratic_sphere", "radial"] {
		add(t, json!(["tex_gradient", {"type": t, "Vector": p}]), 1e-3);
	}
	add("checker", json!(["tex_checker", {"Vector": p, "Scale": 1.37}]), 1e-3);
	add("brick", json!(["tex_brick", {"Vector": p, "Scale": 1.7, "squash": 0.7, "Mortar Smooth": 0.3}]), 2e-4);
	add("white", json!(["tex_white_noise", {"dimensions": "4d", "Vector": p, "W": 0.7}]), 1e-5);
	add("gabor", json!(["tex_gabor", {"Vector": p, "Scale": 1.5}]), 2e-4);
	add("gabor 3d", json!(["tex_gabor", {"dimensions": "3d", "Vector": p, "Scale": 1.2}]), 2e-4);
	add("sky", json!(["tex_sky", {"Vector": p}]), 3e-2);
	add("sky air", json!(["tex_sky", {"Vector": p, "model": "multiple"}]), 3e-2);
	add("sky plain", json!(["tex_sky", {"Vector": p, "model": "preetham"}]), 3e-2);
	for op in r3d_core::defs::def(r3d_core::DefKind::Node, "math").unwrap().prop("operation").unwrap().options.iter().map(|i| i.0.clone()) {
		// below 0 geometry nodes give 0, materials keep the numbers they always had
		let a = if ["logarithm", "inverse_sqrt"].contains(&&op[..]) { "@a" } else { "@w" };
		add(&op, json!(["math", {"operation": op, "A": a, "B": 0.6, "C": 0.3}]), 2e-3);
	}
	for op in r3d_core::defs::def(r3d_core::DefKind::Node, "vector_math").unwrap().prop("operation").unwrap().options.iter().map(|i| i.0.clone()) {
		add(&op, json!(["vector_math", {"operation": op, "A": p, "B": [0.6, 0.5, -0.7], "C": [0.2, 0.1, -1.0], "Scale": 0.7}]), 3e-3);
	}
	for b in r3d_core::defs::def(r3d_core::DefKind::Node, "mix").unwrap().prop("blend").unwrap().options.iter().map(|i| i.0.clone()) {
		add(&b, json!(["mix", {"blend": b, "A": "@z", "B": [0.7, 0.4, 0.2], "Fac": 0.8, "clamp": true}]), 4e-3);
	}
	for t in ["linear", "stepped", "smoothstep", "smootherstep"] {
		add(t, json!(["map_range", {"interpolation": t, "Value": "@w", "From Min": -0.7, "To Max": 3.0}]), 2e-3);
		add(t, json!(["map_range_vector", {"interpolation": t, "Vector": p, "From Min": [-0.7, 0.0, 0.0]}]), 2e-3);
	}
	for t in ["point", "texture", "vector", "normal"] {
		add(t, json!(["mapping", {"type": t, "Vector": p, "Location": [0.1, 0.2, 0.3], "Rotation": [0.4, -0.5, 0.6], "Scale": [1.0, 2.0, 0.5]}]), 2e-3);
	}
	add("rotate", json!(["vector_rotate", {"type": "axis_angle", "Vector": p, "Axis": [1.0, 2.0, 0.5], "Angle": 0.8}]), 2e-3);
	add("rotate euler", json!(["vector_rotate", {"type": "euler", "Vector": p, "Rotation": [0.4, -0.5, 0.6], "invert": true}]), 2e-3);
	add("hue", json!(["hue_saturation", {"Color": "@z", "Hue": 0.7, "Saturation": 1.2}]), 4e-3);
	add("ramp", json!(["color_ramp", {"Fac": "@w", "stops": [[0.1, [1.0, 0.0, 0.0, 1.0]], [0.6, [0.0, 1.0, 0.3, 1.0]], [0.9, [0.2, 0.0, 1.0, 1.0]]]}]), 2e-3);
	add("curves", json!(["rgb_curves", {"Color": "@z", "combined": [[0.0, 0.1], [0.4, 0.7], [1.0, 0.9]]}]), 1e-2);
	add("bright", json!(["bright_contrast", {"Color": "@z", "Bright": 0.1, "Contrast": 0.3}]), 2e-3);
	add("gamma", json!(["gamma", {"Color": "@z", "Gamma": 2.2}]), 2e-3);
	add("heat", json!(["blackbody", {"Temperature": "@t"}]), 2e-2);
	add("waves", json!(["wavelength", {"Wavelength": "@l"}]), 2e-2);
	for c in &mut out {
		c.1["a"] = json!(["math", {"operation": "absolute", "A": "@w"}]);
		c.1["z"] = json!(["tex_white_noise", {"Vector": "@c.Object"}]);
		c.1["t"] = json!(["math", {"operation": "multiply_add", "A": "@w", "B": 5000.0, "C": 6500.0}]);
		c.1["l"] = json!(["math", {"operation": "multiply_add", "A": "@w", "B": 200.0, "C": 580.0}]);
	}
	out
}

/// What the shaders of some graphs give at some places: the values of the first graph, then those of the next.
fn on_the_card(doc: &Document, cases: &[(String, Json)], places: &[Vec3]) -> (Vec<NodeTree>, Vec<[f32; 4]>) {
	let n = places.len();
	let mut trees: Vec<NodeTree> = Vec::new();
	let mut progs = Programs::default();
	let mut calls = String::new();
	let mut params: Vec<f32> = Vec::new();
	for (k, (name, spec)) in cases.iter().enumerate() {
		let mut t = NodeTree::new(TreeKind::Shader);
		graph::build(doc, &mut t, &json!({ "nodes": spec }), BuildOptions::default()).unwrap_or_else(|e| panic!("{name}: {e:#}"));
		let p: Program = shader::compile(doc, &t, Options { inline: true, blend: false }, false);
		assert!(p.errors.is_empty(), "{name}: {:?}", p.errors);
		let id = progs.add(Role::Surface, &p);
		calls += &format!("\t{{ let i = g.x; var s: Sh; s.Po = place(i); s.P = s.Po; s.N = vec3f(0., 0., 1.); s.Ng = s.N; result[{k}u * {n}u + i] = vec4f(mat_{id}(&s, {}u).emit, 1.); }}\n", params.len());
		params.extend(&p.params);
		trees.push(t);
	}
	// spread over several entries: one with everything in it takes the driver long. Every place is a thread of its own: cards made
	// of software end a thread after 65535 turns of its loops
	let calls: Vec<&str> = calls.lines().collect();
	let parts: Vec<String> = calls.chunks(4).enumerate().map(|(i, c)| format!("@compute @workgroup_size(1) fn parity{i}(@builtin(global_invocation_id) g: vec3u) {{\n{}\n}}\n", c.join("\n"))).collect();
	let main = format!(
		"@group(3) @binding(0) var<storage, read_write> result: array<vec4f>;\n@group(3) @binding(1) var<storage, read> places: array<vec4f>;\nfn place(i: u32) -> vec3f {{ return places[i].xyz; }}\n{}",
		parts.concat()
	);
	progs.uses |= uses::DIFFUSE | uses::EMIT;
	progs.apart = true;
	let gpu = r3d_gpu::Gpu::shared().unwrap();
	let mut d = Defines::default();
	progs.defines(&mut d);
	d.set("SOFT", !gpu.ray).set("ONE_TLAS", gpu.ray && !gpu.ray_array);
	for (k, v) in [("BATCH", 1u32), ("CARDS", 0), ("THROUGH", 4), ("ENV", 1), ("NEE", 1), ("LAMPS", 1), ("EMITTERS", 1), ("MEDIA", 0), ("CAMERA_KINDS", 1), ("TEXTURES", 4)] {
		d.set(k, v);
	}
	let src = progs.source(&d, &[include_str!("../../r3d-render/src/kernel.wgsl"), if gpu.ray { "" } else { include_str!("../../r3d-render/src/soft.wgsl") }, include_str!("../../r3d-render/src/media.wgsl"), include_str!("../../r3d-render/src/lobes.wgsl"), &main]).unwrap();
	let t = std::time::Instant::now();
	let m = gpu.shader("parity", &src).unwrap();
	println!("module {:?}", t.elapsed());
	let empty = gpu.layout("none", ShaderStages::COMPUTE, &[]);
	let buf = |ro: bool| BindingType::Buffer { ty: BufferBindingType::Storage { read_only: ro }, has_dynamic_offset: false, min_binding_size: None };
	let heap_l = gpu.device.create_bind_group_layout(&BindGroupLayoutDescriptor { label: None, entries: &[BindGroupLayoutEntry { binding: 2, visibility: ShaderStages::COMPUTE, ty: buf(true), count: None }] });
	let heap = gpu.storage("heap", &[params.as_slice(), &[0.0; 4]].concat());
	let heap = gpu.device.create_bind_group(&BindGroupDescriptor { label: None, layout: &heap_l, entries: &[BindGroupEntry { binding: 2, resource: heap.as_entire_binding() }] });
	let l = gpu.layout("parity", ShaderStages::COMPUTE, &[buf(false), buf(true)]);
	let input: Vec<[f32; 4]> = places.iter().map(|p| p.extend(0.0).to_array()).collect();
	let input = gpu.storage("places", &input);
	let bytes = (cases.len() * n * 16) as u64;
	let out = gpu.buffer("result", bytes, BufferUsages::STORAGE | BufferUsages::COPY_SRC);
	let bind = gpu.bind("parity", &l, &[out.as_entire_binding(), input.as_entire_binding()]);
	let none = gpu.bind("none", &empty, &[]);
	let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
	let pipes: Vec<ComputePipeline> = pool.install(|| (0..parts.len()).into_par_iter().map(|i| gpu.compute("parity", &m, &format!("parity{i}"), &[&heap_l, &empty, &empty, &l]).unwrap()).collect());
	for p in pipes {
		let mut e = gpu.encoder("parity");
		{
			let mut c = e.begin_compute_pass(&Default::default());
			c.set_pipeline(&p);
			c.set_bind_group(0, &heap, &[]);
			for k in 1..3 {
				c.set_bind_group(k, &none, &[]);
			}
			c.set_bind_group(3, &bind, &[]);
			c.dispatch_workgroups(n as u32, 1, 1);
		}
		gpu.submit(e);
	}
	println!("pipelines {:?}", t.elapsed());
	let got: Vec<[f32; 4]> = gpu.read(&out, 0, bytes).unwrap();
	(trees, got)
}

#[test]
fn the_processor_agrees_with_the_shader() {
	r3d_nodes::init();
	let doc = Document::new();
	let mut cases = cases();
	if let Ok(f) = std::env::var("PARITY") {
		cases.retain(|c| c.0.contains(&f));
	}
	let specs: Vec<(String, Json)> = cases.iter().map(|c| (c.0.clone(), c.1.clone())).collect();
	let p: Vec<Vec3> = (0..N).map(place).collect();
	let (trees, got) = on_the_card(&doc, &specs, &p);
	let space = Places { n: N, columns: [("position".to_string(), p.clone().into())].into_iter().collect() };
	let mut bad = Vec::new();
	for (k, ((name, _, tol), t)) in cases.iter().zip(&trees).enumerate() {
		let e = t.nodes.iter().find(|n| n.kind == "emission").unwrap();
		let f = field::of_input(&doc, t, e.id, "Color", Kind::Color).unwrap();
		let v = field::eval::<Vec4>(&space, &f);
		let mut worst = (0.0f32, 0);
		let mut off = 0;
		for i in 0..N {
			let g = Vec4::from_array(got[k * N + i]).truncate();
			let c = v.at(i).truncate();
			let d = (g - c).abs().max_element() / c.abs().max_element().max(1.0);
			let d = if g.is_nan() && c.is_nan() { 0.0 } else if d.is_nan() { 9e9 } else { d };
			off += (d > *tol) as usize;
			if d > worst.0 {
				worst = (d, i);
			}
		}
		// where a cell or a step changes, rounding may put a point on the other side
		if off > N / 128 {
			let i = worst.1;
			bad.push(format!("{name}: {off} of {N} differ, most by {} at {}: shader {:?}, here {}", worst.0, p[i], got[k * N + i], v.at(i)));
		}
	}
	assert!(bad.is_empty(), "{} of {} differ:\n{}", bad.len(), cases.len(), bad.join("\n"));
}

/// Lamps of IES files shine as in the reference: values of the node for some directions, measured there.
#[test]
fn ies_files() {
	r3d_nodes::init();
	let all: Json = serde_json::from_str(include_str!("data/ies.json")).unwrap();
	let list = |j: &Json| j.as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect::<Vec<f32>>();
	let points: Vec<Vec3> = all["points"].as_array().unwrap().iter().map(|p| Vec3::from_slice(&list(p))).collect();
	let mut doc = Document::new();
	let files = all["files"].as_array().unwrap();
	let cases: Vec<(String, Json)> = files
		.iter()
		.map(|f| {
			let name = f["name"].as_str().unwrap().to_string();
			doc.add(r3d_core::Text { name: name.clone(), body: f["text"].as_str().unwrap().into(), ..Default::default() });
			(name.clone(), json!({"o": ["output_material", {"Surface": "@e"}], "e": ["emission", {"Color": "@n.Fac"}], "n": ["tex_ies", {"text": name, "Vector": "@c.Object"}], "c": "tex_coord"}))
		})
		.collect();
	let (_, got) = on_the_card(&doc, &cases, &points);
	let mut bad = Vec::new();
	for (k, f) in files.iter().enumerate() {
		for (i, w) in list(&f["values"]).into_iter().enumerate() {
			let g = got[k * points.len() + i][0];
			if (g.max(0.0) - w).abs() > 2e-3 * w.max(1.0) {
				bad.push(format!("{}: {g} instead of {w} along {}", f["name"], points[i]));
			}
		}
	}
	assert!(bad.is_empty(), "{} differ:\n{}", bad.len(), bad.join("\n"));
}
