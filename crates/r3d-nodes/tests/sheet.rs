//! Small pictures of the material library, to look at. Not part of the usual run.
use glam::Vec3;
use r3d_core::*;
use r3d_eval::Evaluator;
use r3d_geom::prim;
use r3d_render::{Job, Tracer};
use serde_json::json;
use std::sync::Arc;

const SIZE: usize = 160;

#[test]
#[ignore = "renders every preset; writes target/materials-*.png"]
fn contact_sheet() {
	let mut reg = command::Registry::default();
	commands::register(&mut reg);
	r3d_nodes::register(&mut reg);
	let reg = Arc::new(reg);
	let mut t = Tracer::new(r3d_gpu::Gpu::shared().unwrap(), Arc::new(Evaluator::new())).unwrap();
	let gpu = t.gpu.clone();
	let only = std::env::var("PRESET").unwrap_or_default();
	let list: Vec<_> = r3d_nodes::commands::library::presets().iter().filter(|p| p.category != "watch" && (only.is_empty() || only.split(',').any(|o| p.name.contains(o) || p.category == o))).collect();
	let columns = 8;
	for (page, part) in list.chunks(40).enumerate() {
		let rows = part.len().div_ceil(columns);
		let mut out = ::image::RgbImage::new((columns * SIZE) as u32, (rows * SIZE) as u32);
		for (k, p) in part.iter().enumerate() {
			let mut s = Session::new(reg.clone());
			// a ball, and a cube with a ledge, on a neutral floor
			let mut ball = prim::uv_sphere(0.5, 96, 48);
			prim::shade(&mut ball, true);
			let ball = s.doc.add(ball);
			let mut o = Object::new("Ball", Some(ball.into()));
			o.location = Vec3::new(-0.12, 0.0, 0.5);
			s.doc.spawn(o, None);
			let cube = s.doc.add(prim::cube(0.5));
			let mut o = Object::new("Cube", Some(cube.into()));
			o.location = Vec3::new(0.62, 0.42, 0.25);
			o.rotation_euler = Vec3::new(0.0, 0.0, 0.5);
			s.doc.spawn(o, None);
			let floor = s.doc.add(prim::plane(12.0));
			s.doc.spawn(Object::new("Floor", Some(floor.into())), None);
			s.run("material.new", json!({"name": "Floor", "objects": ["Floor"], "set": {"Base Color": [0.18, 0.18, 0.19], "Roughness": 0.6}})).unwrap();
			s.run("material.library", json!({"preset": p.name, "objects": ["Ball", "Cube"]})).unwrap();
			s.run("object.add_light", json!({"name": "Key", "kind": "area", "location": [-2.2, -2.4, 3.0], "look_at": [0, 0, 0.4], "power": 220, "size": [1.4, 1.4]})).unwrap();
			s.run("object.add_light", json!({"name": "Rim", "kind": "area", "location": [2.6, 2.2, 1.8], "look_at": [0, 0, 0.4], "power": 140, "size": [1.0, 1.0]})).unwrap();
			s.run("object.add_camera", json!({"name": "Camera", "location": [0.5, -3.4, 1.5], "look_at": [0.15, 0.0, 0.42], "lens": 70, "active": true})).unwrap();
			let w = s.doc.active_scene().world;
			s.doc.get_mut(w).unwrap().color = Vec3::splat(0.32);
			let mut j = t.start(&s.doc, Job { width: SIZE as u32, height: SIZE as u32, samples: 96, ..Job::of(&s.doc, 1.0) }).unwrap();
			assert!(j.stage.errors.is_empty(), "{}: {:?}", p.name, j.stage.errors);
			t.run(&mut j, &|| false).unwrap();
			let l = t.read(&j).unwrap().wait(&gpu).unwrap();
			let (x0, y0) = ((k % columns) * SIZE, (k / columns) * SIZE);
			for i in 0..SIZE * SIZE {
				let f = |v: f32| {
					let v = (v * 1.1).max(0.0);
					let v = v * (1.0 + v * 0.12) / (1.0 + v);
					((v * 1.35).min(1.0).powf(1.0 / 2.2) * 255.0) as u8
				};
				out.put_pixel((x0 + i % SIZE) as u32, (y0 + i / SIZE) as u32, ::image::Rgb([f(l.color[i * 3]), f(l.color[i * 3 + 1]), f(l.color[i * 3 + 2])]));
			}
			println!("{page} {k}: {}", p.name);
		}
		let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
		out.save(dir.join(format!("materials-{page}.png"))).unwrap();
	}
}
