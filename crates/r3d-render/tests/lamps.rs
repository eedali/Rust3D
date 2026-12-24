//! Lamps against the reference: what their nodes see, soft falloff, IES files, openings for the sky. Values of tests/data were
//! measured there.
mod common;
use common::*;
use serde_json::{Value as Json, json};

fn set_nodes(doc: &mut Document, l: Id<Light>, nodes: Json) {
	r3d_nodes::init();
	let mut t = NodeTree::new(TreeKind::Shader);
	r3d_nodes::graph::build(doc, &mut t, &json!({ "nodes": nodes }), Default::default()).unwrap_or_else(|e| panic!("{e:#}"));
	doc.lights.get_mut(l).unwrap().nodes = t;
}
/// A white floor seen from above, 4 wide, without any blur over the pixels.
fn floor(doc: &mut Document) {
	let m = material(doc, "bsdf_diffuse", &[("Color", Value::from([1.0f32; 4]))]);
	place(doc, prim::plane(6.0), m, Mat4::IDENTITY);
	camera(doc, Vec3::Z * 5.0, Vec3::ZERO, 50.0);
	let c = doc.objects.get(doc.active_scene().camera).unwrap().data_id::<Camera>().unwrap();
	let c = doc.cameras.get_mut(c).unwrap();
	(c.kind, c.ortho_scale) = (CameraKind::Orthographic, 4.0);
	world(doc, Vec3::ZERO);
	let r = &mut doc.active_scene_mut().render;
	(r.filter, r.filter_width) = (PixelFilter::Box, 0.01);
}
fn lamp(doc: &mut Document, name: &str, l: Light, at: Mat4) -> Id<Light> {
	let l = doc.add(l);
	let mut o = Object::new(name, Some(l.into()));
	o.set_basis(at);
	(o.color, o.pass_index) = (glam::Vec4::new(0.2, 0.4, 0.6, 0.8), 5);
	doc.spawn(o, None);
	l
}

#[test]
fn nodes_see_what_those_of_cycles_see() {
	let all: Json = serde_json::from_str(include_str!("data/lamps.json")).unwrap();
	let pixels: Vec<usize> = all["pixels"].as_array().unwrap().iter().map(|p| (23 - p[1].as_u64().unwrap() as usize) * 24 + p[0].as_u64().unwrap() as usize).collect();
	let mut bad = Vec::new();
	for (kind, name) in [("POINT", "L"), ("SPOT", "L.001"), ("AREA", "L.002"), ("SUN", "L.003")] {
		let mut doc = Document::new();
		floor(&mut doc);
		let at = Mat4::from_scale_rotation_translation(Vec3::new(1.5, 0.8, 1.2), glam::Quat::from_euler(glam::EulerRot::ZYX, 0.6, 0.2, 0.35), Vec3::new(0.4, -0.3, 2.0));
		let base = Light { power: if kind == "SUN" { 3.0 } else { 100.0 }, radius: 0.0, angle: 0.0, cast_shadow: false, ..Default::default() };
		let l = lamp(
			&mut doc,
			name,
			match kind {
				"POINT" => base,
				"SPOT" => Light { kind: LightKind::Spot, spot_size: 2.6, spot_blend: 0.3, ..base },
				"AREA" => Light { kind: LightKind::Area, size_x: 0.002, size_y: 0.001, ..base },
				_ => Light { kind: LightKind::Sun, ..base },
			},
			at,
		);
		let white = render(&doc, 24, 24, 1).color;
		for (p, w) in pixels.iter().zip(all["kinds"][kind]["white"].as_array().unwrap()) {
			let w = w.as_f64().unwrap() as f32;
			if (white[p * 3] - w).abs() > w * 2e-3 {
				bad.push(format!("{kind}: {} instead of {w} at {p}", white[p * 3]));
			}
		}
		// all outputs in one shader, a number picks one of them
		let mut list = all["kinds"][kind]["out"].as_object().unwrap().clone();
		if let Ok(f) = std::env::var("LAMPS") {
			list.retain(|k, _| k.contains(&f));
		}
		let mut n = json!({"o": ["output_light", {"Surface": "@e"}], "sel": ["value", {"value": 0.0}]});
		let mut sum = json!([0.5, 0.5, 0.5]);
		for (k, name) in list.keys().enumerate() {
			let q: Vec<&str> = name.split('|').collect();
			n[format!("n{k}")] = match q[0] {
				"light_falloff" => json!([q[0], {"Strength": 2.0, "Smooth": q[2].parse::<f32>().unwrap()}]),
				_ => json!([q[0], {}]),
			};
			n[format!("c{k}")] = json!(["math", {"operation": "compare", "A": "@sel", "B": k, "C": 0.5}]);
			n[format!("s{k}")] = json!(["math", {"operation": "multiply", "A": format!("@c{k}"), "B": 0.05}]);
			n[format!("a{k}")] = json!(["vector_math", {"operation": "multiply_add", "A": format!("@n{k}.{}", q[1]), "B": format!("@s{k}"), "C": sum}]);
			sum = json!(format!("@a{k}.Vector"));
		}
		n["e"] = json!(["emission", {"Color": sum, "Strength": 1.0}]);
		set_nodes(&mut doc, l, n);
		for (k, (name, want)) in list.iter().enumerate() {
			// its place on the lamp is drawn by lot
			if kind == "AREA" && (name.contains("|UV") || name.contains("Parametric")) {
				continue;
			}
			let t = &mut doc.lights.get_mut(l).unwrap().nodes;
			let v = t.nodes.iter_mut().find(|n| n.kind == "value").unwrap();
			v.params.insert("value".into(), (k as f32).into());
			let got = render(&doc, 24, 24, 1).color;
			if std::env::var("LAMPS").is_ok() {
				println!("{kind} {name} {:?} white {}", &got[pixels[0] * 3..pixels[0] * 3 + 3], white[pixels[0] * 3]);
			}
			for (i, p) in pixels.iter().enumerate() {
				for a in 0..3 {
					let g = (got[p * 3 + a] / white[p * 3 + a] - 0.5) / 0.05;
					let w = want[i][a].as_f64().unwrap() as f32;
					// a ray towards the lens is measured from its near end there
					let tol = if name.ends_with("Camera|") || name.starts_with("camera_data") { 0.11 } else { 2e-3 * w.abs().max(1.0) };
					if (g - w).abs() >= tol || g.is_nan() {
						bad.push(format!("{kind} {name} [{a}]: {g} instead of {w} at {p}"));
					}
				}
			}
		}
	}
	assert!(bad.is_empty(), "{} differ:\n{}", bad.len(), bad.join("\n"));
}

/// Light on the floor right under a lamp of radius 0.5, one unit above: a soft one is a disc, a hard one a ball.
#[test]
fn soft_falloff() {
	for (soft, kind) in [(true, LightKind::Point), (false, LightKind::Point), (true, LightKind::Spot), (false, LightKind::Spot)] {
		let mut doc = Document::new();
		floor(&mut doc);
		lamp(&mut doc, "Lamp", Light { kind, power: 100.0, radius: 0.5, soft_falloff: soft, spot_size: 2.8, spot_blend: 0.0, ..Default::default() }, Mat4::from_translation(Vec3::Z));
		let got = mean(&render(&doc, 33, 33, 512).color, 33, 16..17, 16..17).x;
		let want = 100.0 / (4.0 * std::f32::consts::PI * std::f32::consts::PI) / if soft { 1.25 } else { 1.0 };
		assert!((got / want - 1.0).abs() < 0.02, "{kind:?} soft {soft}: {got} instead of {want}");
	}
}
/// A dark room with a window: a portal finds the sky more often, and the picture stays the same. Under a plain sky, one of
/// nodes and a picture of one.
#[test]
fn openings_for_the_sky() {
	for sky in 0..3 {
		let mut doc = Document::new();
		let m = material(&mut doc, "bsdf_diffuse", &[("Color", Value::from([0.6f32, 0.6, 0.6, 1.0]))]);
		place(&mut doc, prim::cube(4.0), m, Mat4::IDENTITY);
		// a wall of the room is a frame round the window
		let id = doc.meshes.iter().next().unwrap().0;
		let faces: Vec<Vec<u32>> = {
			let m = doc.meshes.get(id).unwrap();
			(0..m.faces()).map(|f| m.face_verts(f).to_vec()).filter(|f| !f.iter().all(|v| m.positions[*v as usize].x > 1.0)).collect()
		};
		let at = doc.meshes.get(id).unwrap().positions.to_vec();
		let mut walls = Mesh::from_faces("Room", at, &faces);
		walls.materials = vec![m];
		*doc.meshes.get_mut(id).unwrap() = walls;
		for (y, z, w, h) in [(-1.25, 0.0, 1.5, 4.0), (1.25, 0.0, 1.5, 4.0), (0.0, -1.25, 1.0, 1.5), (0.0, 1.25, 1.0, 1.5)] {
			let t = Mat4::from_translation(Vec3::new(2.0, y, z)) * Mat4::from_rotation_y(std::f32::consts::FRAC_PI_2) * Mat4::from_scale(Vec3::new(h, w, 1.0));
			place(&mut doc, prim::plane(1.0), m, t);
		}
		camera(&mut doc, Vec3::new(1.5, 0.0, 0.0), Vec3::new(-2.0, 0.0, -0.5), 24.0);
		world(&mut doc, Vec3::splat(3.0));
		if sky > 0 {
			r3d_nodes::init();
			let w = doc.active_scene().world;
			let mut t = NodeTree::new(TreeKind::Shader);
			let color = if sky == 1 { json!([3.0, 3.0, 3.0, 1.0]) } else { json!("@s") };
			r3d_nodes::graph::build(&doc, &mut t, &json!({"nodes": {"o": ["output_world", {"Surface": "@b"}], "b": ["background", {"Color": color}], "s": ["tex_gradient", {"Vector": "@c.Generated"}], "c": "tex_coord"}}), Default::default()).unwrap();
			doc.worlds.get_mut(w).unwrap().nodes = t;
		}
		let r = &mut doc.active_scene_mut().render;
		(r.max_bounces, r.diffuse_bounces) = (3, 3);
		let all = |doc: &Document, n: u32| {
			let l = render(doc, 24, 24, n);
			let m = mean(&l.color, 24, 2..22, 2..22);
			let v = l.color.chunks(3).map(|c| (c[0] - m.x).powi(2)).sum::<f32>() / 576.0;
			(m, v)
		};
		let (want, _) = all(&doc, 4096);
		let (_, rough) = all(&doc, 16);
		// it faces into the room
		lamp(&mut doc, "Window", Light { kind: LightKind::Area, portal: true, size_x: 1.0, size_y: 1.0, ..Default::default() }, Mat4::from_translation(Vec3::new(2.0, 0.0, 0.0)) * Mat4::from_rotation_y(std::f32::consts::FRAC_PI_2));
		let (got, _) = all(&doc, 1024);
		let (_, calm) = all(&doc, 16);
		assert!(((got - want) / want).abs().max_element() < 0.02, "sky {sky}: {got} instead of {want}");
		assert!(calm < rough, "sky {sky}: {calm} is no calmer than {rough}");
	}
}
