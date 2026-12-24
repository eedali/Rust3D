//! The ready groups and the commands that put graphs on objects.
use glam::Vec3;
use r3d_core::*;
use r3d_eval::{Evaluator, Options};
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
fn thing(s: &mut Session, name: &str, m: Mesh) -> Id<Object> {
	let m = s.doc.add(Mesh { name: name.into(), ..m });
	s.doc.spawn(Object::new(name, Some(m.into())), None)
}
fn curve(s: &mut Session, name: &str, p: &[[f32; 3]]) -> Id<Object> {
	let points = p.iter().map(|p| CurvePoint { co: Vec3::from(*p), ..Default::default() }).collect();
	let c = s.doc.add(Curve { name: name.into(), splines: vec![Spline { kind: SplineKind::CatmullRom, points, resolution: 16, ..Default::default() }], ..Default::default() });
	s.doc.spawn(Object::new(name, Some(c.into())), None)
}
/// A small scene for a ready group, with inputs that show it well.
fn stage(s: &mut Session, name: &str) -> Id<Object> {
	for (m, preset) in [("Skin A", if matches!(name, "Rock" | "Terrain") { "Plaster" } else if name == "Grass" { "Leaf" } else if name == "Chain Links" { "Stainless Steel" } else { "Oak" }), ("Skin B", "Moss"), ("Skin C", "Concrete")] {
		if s.run("material.library", json!({"preset": preset, "name": m, "assign": false})).is_err() {
			run(s, "material.new", json!({"name": m, "assign": false}));
		}
	}
	let mut rock = prim::ico_sphere(0.09, 3);
	prim::shade(&mut rock, true);
	let set = |s: &mut Session, o: Id<Object>, hide: bool| s.doc.objects.get_mut(o).unwrap().hide_render = hide;
	let pebble = thing(s, "Pebble", rock);
	set(s, pebble, true);
	s.doc.objects.get_mut(pebble).unwrap().location = Vec3::splat(50.0);
	let line = [[-1.6, -0.5, 0.0], [-0.5, 0.45, 0.0], [0.5, -0.45, 0.0], [1.6, 0.5, 0.0]];
	let r = r3d_geonodes::library::find(name).unwrap();
	let (o, inputs) = match name {
		"Scatter on Surface" => (Some(thing(s, "Base", prim::uv_sphere(1.0, 48, 24))), json!({"Object": "Pebble", "Density": 60, "Distance": 0.12, "Steepest": 1.9})),
		"Array on Curve" => (Some(curve(s, "Line", &line)), json!({"Object": "Pebble", "Distance": 0.24})),
		"Cables" => (Some(curve(s, "Line", &line.map(|p| [p[0], p[1], 0.8]))), json!({"Sag": 0.4, "Radius": 0.03, "Spread": 0.08})),
		"Chain Links" => (Some(curve(s, "Line", &line.map(|p| [p[0], p[1], 0.3]))), json!({"Wire": 0.035})),
		"Fence" => (Some(curve(s, "Line", &line.map(|p| [p[0] * 2.0, p[1] * 2.0, 0.0]))), json!({})),
		"Building" | "Rock" | "Stairs" | "Terrain" => (None, if name == "Terrain" { json!({"Resolution": 160}) } else if name == "Stairs" { json!({"Turn": 0.35}) } else { json!({"Seed": std::env::var("SEED").map_or(0, |s| s.parse::<i32>().unwrap())}) }),
		"Ivy" => (Some(thing(s, "Base", prim::cube(1.6))), json!({"Subdivide": 3, "Branches": 0.12})),
		"Grass" => (Some(thing(s, "Base", prim::plane(2.0))), json!({"Density": 900})),
		"Wireframe to Pipes" => (Some(thing(s, "Base", prim::ico_sphere(1.0, 2))), json!({"Joints": 2.5, "Radius": 0.03})),
		"Random Transform" => {
			let mut parts = Vec::new();
			for i in 0..27 {
				let mut m = prim::cube(0.4);
				let at = Vec3::new((i % 3) as f32, (i / 3 % 3) as f32, (i / 9) as f32) * 0.6 - 0.6;
				m.positions.make_mut().iter_mut().for_each(|p| *p += at);
				parts.push(r3d_geonodes::Geo::from(m));
			}
			(Some(thing(s, "Base", r3d_geonodes::geo::join(&parts).mesh.unwrap().mesh.clone())), json!({}))
		}
		_ => (Some(thing(s, "Base", prim::torus(0.8, 0.35, 48, 24))), json!({})),
	};
	let mut inputs = inputs.as_object().unwrap().clone();
	let tree = r3d_geonodes::library::tree(&s.doc, r).unwrap();
	for (k, i) in tree.interface.iter().filter(|i| i.kind == "material").enumerate() {
		inputs.insert(i.name.clone(), format!("Skin {}", ["A", "B", "C"][k % 3]).into());
	}
	let objects: Vec<String> = o.iter().map(|o| s.doc.objects.get(*o).unwrap().name.clone()).collect();
	let a = run(s, "nodes.library", json!({"name": name, "objects": objects, "inputs": inputs}));
	s.object(a["modifiers"][0]["object"].as_str().unwrap()).unwrap()
}

#[test]
fn ready_groups_work() {
	for r in r3d_geonodes::library::list() {
		let mut s = session();
		let o = stage(&mut s, &r.name);
		let name = s.doc.objects.get(o).unwrap().name.clone();
		let rep = run(&mut s, "nodes.report", json!({"object": name}));
		assert_eq!(rep["warnings"], json!([]), "{}", r.name);
		let ev = Evaluator::new();
		let e = ev.scene(&s.doc, &Options { time: 1.0, render: true, aspect: 1.0, camera: Id::NONE });
		assert!(e.errors.is_empty(), "{}: {:?}", r.name, e.errors);
		let l: Vec<_> = e.instances.iter().filter(|i| i.root == o).collect();
		assert!(!l.is_empty(), "{} shows nothing", r.name);
		for i in &l {
			i.mesh.src.check().unwrap_or_else(|e| panic!("{}: {e}", r.name));
			assert!(i.mesh.src.positions.iter().all(|p| p.is_finite()), "{}", r.name);
		}
		println!("{:20} {:4} shown, {} ms, {}", r.name, l.len(), rep["milliseconds"], rep["result"]);
	}
}

#[test]
#[ignore = "renders every ready group; writes target/nodes.png"]
fn contact_sheet() {
	use r3d_render::{Job, Tracer};
	const SIZE: usize = 240;
	let mut t = Tracer::new(r3d_gpu::Gpu::shared().unwrap(), Arc::new(Evaluator::new())).unwrap();
	let gpu = t.gpu.clone();
	let only = std::env::var("GROUP").unwrap_or_default();
	let l: Vec<_> = r3d_geonodes::library::list().iter().filter(|r| only.is_empty() || only.split(',').any(|o| r.name.contains(o))).collect();
	let mut out = ::image::RgbImage::new((4.min(l.len()) * SIZE) as u32, (l.len().div_ceil(4) * SIZE) as u32);
	for (k, r) in l.iter().enumerate() {
		let mut s = session();
		let o = stage(&mut s, &r.name);
		let e = Evaluator::new().scene(&s.doc, &Options { time: 1.0, render: true, aspect: 1.0, camera: Id::NONE });
		let (mut a, mut b) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
		for i in e.instances.iter().filter(|i| i.root == o) {
			for p in i.mesh.src.positions.iter() {
				let p = i.matrix.transform_point3(*p);
				(a, b) = (a.min(p), b.max(p));
			}
		}
		let (c, d) = ((a + b) * 0.5, (b - a).length());
		let floor = s.doc.add(prim::plane(d * 12.0));
		let f = s.doc.spawn(Object::new("Floor", Some(floor.into())), None);
		s.doc.objects.get_mut(f).unwrap().location = Vec3::new(c.x, c.y, a.z - 0.002 * d);
		run(&mut s, "material.new", json!({"name": "Floor", "objects": ["Floor"], "set": {"Base Color": [0.2, 0.2, 0.22], "Roughness": 0.7}}));
		let at = |v: Vec3| (c + v * d).to_array();
		run(&mut s, "object.add_light", json!({"name": "Key", "kind": "area", "location": at(Vec3::new(-0.9, -1.0, 1.3)), "look_at": c.to_array(), "power": 45.0 * d * d, "size": [d * 0.5, d * 0.5]}));
		run(&mut s, "object.add_camera", json!({"name": "Camera", "location": at(Vec3::new(0.7, -1.5, 0.75)), "look_at": c.to_array(), "lens": std::env::var("LENS").map_or(58.0, |l| l.parse::<f64>().unwrap()), "active": true}));
		let w = s.doc.active_scene().world;
		s.doc.get_mut(w).unwrap().color = Vec3::splat(0.4);
		let mut j = t.start(&s.doc, Job { width: SIZE as u32, height: SIZE as u32, samples: 48, ..Job::of(&s.doc, 1.0) }).unwrap();
		assert!(j.stage.errors.is_empty(), "{}: {:?}", r.name, j.stage.errors);
		t.run(&mut j, &|| false).unwrap();
		let l = t.read(&j).unwrap().wait(&gpu).unwrap();
		let (x0, y0) = ((k % 4) * SIZE, (k / 4) * SIZE);
		for i in 0..SIZE * SIZE {
			let f = |v: f32| ((v.max(0.0) * 1.3 / (1.0 + v.max(0.0) * 0.4)).min(1.0).powf(1.0 / 2.2) * 255.0) as u8;
			out.put_pixel((x0 + i % SIZE) as u32, (y0 + i / SIZE) as u32, ::image::Rgb([f(l.color[i * 3]), f(l.color[i * 3 + 1]), f(l.color[i * 3 + 2])]));
		}
		println!("{k}: {}", r.name);
	}
	out.save(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/nodes.png")).unwrap();
}
