//! Fog, smoke and fire, and the nodes of the world and of lamps, against answers known by hand.
mod common;
use common::*;

fn node(t: &mut NodeTree, kind: &str, inputs: &[(&str, Value)]) -> u32 {
	r3d_nodes::init();
	let d = defs::def(DefKind::Node, kind).unwrap_or_else(|| panic!("no node {kind}"));
	let mut n = Node { kind: kind.into(), name: d.label.clone(), params: d.defaults(), inputs: d.default_inputs(), ..Default::default() };
	for (k, v) in inputs {
		n.inputs.insert(k.to_string(), v.clone());
	}
	t.add(n)
}
fn grey(v: f32) -> Value {
	Value::from([v, v, v, 1.0])
}
/// A material that is only an inside.
fn filled(doc: &mut Document, kind: &str, inputs: &[(&str, Value)]) -> Id<Material> {
	let mut t = NodeTree::new(TreeKind::Shader);
	let a = node(&mut t, kind, inputs);
	let b = node(&mut t, "output_material", &[]);
	t.link(a, "Volume", b, "Volume", false);
	doc.add(Material { name: kind.into(), nodes: t, ..Default::default() })
}
fn middle(l: &Layers) -> Vec3 {
	mean(&l.color, l.width, l.width / 4..l.width * 3 / 4, l.height / 4..l.height * 3 / 4)
}
fn near(got: Vec3, want: Vec3, tol: f32) {
	assert!((got - want).abs().max_element() < tol, "{got} instead of {want}");
}
fn smoke(doc: &mut Document, name: &str, v: f32, mat: Id<Material>) {
	// two units across in 8 cells
	let g = |v: f32| Grid { dims: glam::UVec3::splat(8), channels: 1, data: vec![v; 512].into(), transform: Mat4::from_translation(Vec3::splat(-1.0)) * Mat4::from_scale(Vec3::splat(0.25)) };
	let d = doc.add(Volume { grids: [(name.to_string(), g(v))].into(), materials: vec![mat], ..Default::default() });
	doc.spawn(Object::new("Smoke", Some(d.into())), None);
}

#[test]
fn light_is_lost_on_its_way() {
	let mut doc = Document::new();
	let m = filled(&mut doc, "volume_absorption", &[("Color", Value::from([0.0f32, 0.5, 1.0, 1.0])), ("Density", 0.7.into())]);
	place(&mut doc, prim::cube(2.0), m, Mat4::from_rotation_z(0.0));
	camera(&mut doc, Vec3::new(0.0, -8.0, 0.0), Vec3::ZERO, 200.0);
	world(&mut doc, Vec3::ONE);
	let want = Vec3::new((-1.4f32).exp(), (-0.7f32).exp(), 1.0);
	near(middle(&render(&doc, 32, 32, 16)), want, 0.01);
	// from inside there is less in the way
	let c = doc.active_scene().camera;
	doc.objects.get_mut(c).unwrap().location.y = 0.0;
	near(middle(&render(&doc, 32, 32, 16)), Vec3::new((-0.7f32).exp(), (-0.35f32).exp(), 1.0), 0.01);
}

/// White smoke in a white room cannot be seen, however it is stored.
#[test]
fn white_smoke_in_a_white_room() {
	for grid in [false, true] {
		let mut doc = Document::new();
		let m = filled(&mut doc, "volume_principled", &[("Color", grey(1.0)), ("Density", 1.5.into()), ("Anisotropy", 0.5.into())]);
		if grid {
			smoke(&mut doc, "density", 1.0, m);
		} else {
			place(&mut doc, prim::cube(2.0), m, Mat4::IDENTITY);
		}
		camera(&mut doc, Vec3::new(3.0, -7.0, 2.0), Vec3::ZERO, 200.0);
		world(&mut doc, Vec3::ONE);
		let l = render(&doc, 32, 32, 64);
		near(middle(&l), Vec3::ONE, 0.01);
		let cover = l.alpha[16 * 32 + 16];
		assert!(cover > 0.5 && cover < 1.0, "{cover}");
	}
}

#[test]
fn glow_adds_up_along_the_ray() {
	for (kind, grid) in [("emission", false), ("emission", true)] {
		let mut doc = Document::new();
		let m = filled(&mut doc, "volume_principled", &[("Density", 0.0.into()), ("Emission Strength", 0.3.into()), ("Emission Color", Value::from([1.0f32, 0.5, 0.0, 1.0]))]);
		if grid { smoke(&mut doc, "density", 1.0, m) } else { place(&mut doc, prim::cube(2.0), m, Mat4::IDENTITY); }
		camera(&mut doc, Vec3::new(0.0, -8.0, 0.0), Vec3::ZERO, 200.0);
		world(&mut doc, Vec3::ZERO);
		let c = middle(&render(&doc, 32, 32, 16));
		println!("{kind} {grid}: {c}");
		// the box round a grid reaches half a cell further on both sides
		let l = if grid { 2.25 } else { 2.0 };
		near(c, Vec3::new(1.0, 0.5, 0.0) * 0.3 * l, 0.012);
	}
}

/// Smoke throws a shadow as dense as it is, and a stored cloud the same as a cube of it.
#[test]
fn smoke_throws_a_shadow() {
	for grid in [false, true] {
		let mut doc = Document::new();
		let floor = material(&mut doc, "bsdf_diffuse", &[("Color", grey(0.5))]);
		place(&mut doc, prim::plane(1.0), floor, Mat4::from_translation(Vec3::Z * -3.0));
		let m = filled(&mut doc, "volume_principled", &[("Color", grey(0.0)), ("Density", 0.5.into())]);
		if grid { smoke(&mut doc, "density", 1.0, m) } else { place(&mut doc, prim::cube(2.0), m, Mat4::IDENTITY); }
		let l = doc.add(Light { kind: LightKind::Sun, power: 2.0, angle: 0.0, ..Default::default() });
		doc.spawn(Object::new("Sun", Some(l.into())), None);
		camera(&mut doc, Vec3::new(0.0, -3.0, -2.0), Vec3::Z * -3.0, 400.0);
		world(&mut doc, Vec3::ZERO);
		let c = middle(&render(&doc, 32, 32, 64));
		near(c, Vec3::splat(2.0 * 0.5 / std::f32::consts::PI * (-1.0f32).exp()), 0.004);
	}
}

/// Even haze as a setting of the world and as nodes is the same thing, lamps included.
#[test]
fn haze_by_setting_and_by_nodes() {
	let shot = |nodes: bool| {
		let mut doc = Document::new();
		let floor = material(&mut doc, "bsdf_diffuse", &[("Color", grey(0.5))]);
		place(&mut doc, prim::plane(6.0), floor, Mat4::IDENTITY);
		let l = doc.add(Light { kind: LightKind::Point, power: 200.0, radius: 0.2, ..Default::default() });
		let mut o = Object::new("Lamp", Some(l.into()));
		o.location = Vec3::new(0.0, 1.0, 2.0);
		doc.spawn(o, None);
		camera(&mut doc, Vec3::new(0.0, -8.0, 2.0), Vec3::new(0.0, 0.0, 1.0), 40.0);
		world(&mut doc, Vec3::splat(0.2));
		let w = doc.active_scene().world;
		let w = doc.worlds.get_mut(w).unwrap();
		if nodes {
			let a = node(&mut w.nodes, "volume_scatter", &[("Color", grey(1.0)), ("Density", 0.06.into()), ("Anisotropy", 0.3.into())]);
			let b = node(&mut w.nodes, "background", &[("Color", grey(0.2)), ("Strength", 1.0.into())]);
			let e = node(&mut w.nodes, "output_world", &[]);
			w.nodes.link(a, "Volume", e, "Volume", false);
			w.nodes.link(b, "Background", e, "Surface", false);
		} else {
			(w.fog_density, w.fog_anisotropy) = (0.06, 0.3);
		}
		render(&doc, 48, 32, 512)
	};
	let (a, b) = (shot(false), shot(true));
	for (y, x) in [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2)] {
		let r = |l: &Layers| mean(&l.color, 48, x * 16..x * 16 + 16, y * 16..y * 16 + 16);
		println!("{x} {y}: {} {}", r(&a), r(&b));
		near(r(&a), r(&b), 0.03 * r(&a).max_element().max(0.1));
	}
}

/// Light that comes from one side only, made by nodes: a floor facing it gets what the integral says.
#[test]
fn nodes_of_the_world_light_the_scene() {
	let mut doc = Document::new();
	let floor = material(&mut doc, "bsdf_diffuse", &[("Color", grey(1.0))]);
	place(&mut doc, prim::plane(1.0), floor, Mat4::IDENTITY);
	camera(&mut doc, Vec3::new(0.0, -3.0, 3.0), Vec3::ZERO, 400.0);
	world(&mut doc, Vec3::ZERO);
	let w = doc.active_scene().world;
	let t = &mut doc.worlds.get_mut(w).unwrap().nodes;
	// radiance = height of the direction, where it is positive
	let c = node(t, "tex_coord", &[]);
	let s = node(t, "separate_xyz", &[]);
	let b = node(t, "background", &[("Color", grey(1.0))]);
	let o = node(t, "output_world", &[]);
	t.link(c, "Generated", s, "Vector", false);
	t.link(s, "Z", b, "Strength", false);
	t.link(b, "Background", o, "Surface", false);
	let l = render(&doc, 32, 32, 256);
	// integral of cos² over the half space / pi
	near(middle(&l), Vec3::splat(2.0 / 3.0), 0.01);
}

/// Nodes of a lamp change its light by a factor, here half of it to one side only.
#[test]
fn nodes_of_a_lamp() {
	let mut doc = Document::new();
	let floor = material(&mut doc, "bsdf_diffuse", &[("Color", grey(1.0))]);
	place(&mut doc, prim::plane(4.0), floor, Mat4::IDENTITY);
	let l = doc.add(Light { kind: LightKind::Point, power: 100.0, radius: 0.0, ..Default::default() });
	let mut o = Object::new("Lamp", Some(l.into()));
	o.location = Vec3::Z;
	doc.spawn(o, None);
	camera(&mut doc, Vec3::Z * 8.0, Vec3::ZERO, 100.0);
	world(&mut doc, Vec3::ZERO);
	let plain = render(&doc, 32, 32, 64);
	let t = &mut doc.lights.get_mut(l).unwrap().nodes;
	let c = node(t, "tex_coord", &[]);
	let s = node(t, "separate_xyz", &[]);
	let k = node(t, "math", &[]);
	t.node_mut(k).unwrap().params.insert("operation".into(), "greater_than".into());
	let e = node(t, "emission", &[]);
	let o = node(t, "output_light", &[]);
	t.link(c, "Normal", s, "Vector", false);
	let first = defs::def(DefKind::Node, "math").unwrap().inputs[0].name.clone();
	let second = defs::def(DefKind::Node, "math").unwrap().inputs[1].name.clone();
	t.node_mut(k).unwrap().inputs.insert(second, 0.0.into());
	t.link(s, "X", k, &first, false);
	t.link(k, &defs::def(DefKind::Node, "math").unwrap().outputs[0].name.clone(), e, "Strength", false);
	t.link(e, "Emission", o, "Surface", false);
	let half = render(&doc, 32, 32, 64);
	let side = |l: &Layers, x: std::ops::Range<usize>| mean(&l.color, 32, x, 4..28);
	near(side(&half, 18..28), side(&plain, 18..28), 0.02 * side(&plain, 18..28).x);
	near(side(&half, 4..14), Vec3::ZERO, 1e-4);
}

/// Glowing smoke that is carried along by its own speed while the shutter is open, against pictures of the reference.
#[test]
fn smoke_is_blurred_by_its_speed() {
	let all: serde_json::Value = serde_json::from_str(include_str!("data/flow.json")).unwrap();
	let n = 64usize;
	let x = |i: usize| (i as f32 + 0.5) / 16.0 - 2.0;
	let bump = |x: f32| if x.abs() < 1.6 { (-(x / 0.4) * (x / 0.4)).exp() } else { 0.0 };
	let mut bad = Vec::new();
	for (name, speed) in [("still", (|_| 0.0) as fn(f32) -> f32), ("const", |_| 1.0), ("spread", |x| x), ("wave", |x| (4.0 * x).sin()), ("part", |x| (x.abs() < 0.3) as u32 as f32), ("steep", |x| 0.5 * (9.0 * x + 1.0).sin())] {
		let mut doc = Document::new();
		let mut t = NodeTree::new(TreeKind::Shader);
		let e = node(&mut t, "emission", &[("Color", grey(1.0))]);
		let o = node(&mut t, "output_material", &[]);
		t.link(e, "Emission", o, "Volume", false);
		let a = t.add(Node { kind: "attribute".into(), name: "Attribute".into(), params: [("name".to_string(), Value::from("density"))].into_iter().collect(), ..Default::default() });
		t.link(a, "Fac", e, "Strength", false);
		let m = doc.add(Material { name: "Glow".into(), nodes: t, ..Default::default() });
		let at = Mat4::from_translation(Vec3::splat(-2.0)) * Mat4::from_scale(Vec3::splat(1.0 / 16.0));
		let dims = glam::UVec3::splat(n as u32);
		let inside = |i: usize| (8..n - 8).contains(&i);
		let d: Vec<f32> = (0..n * n * n).map(|i| if inside(i / n % n) && inside(i / n / n) { bump(x(i % n)) } else { 0.0 }).collect();
		let v: Vec<f32> = (0..n * n * n).flat_map(|i| [speed(x(i % n)) * 12.0, 0.0, 0.0]).collect();
		let grids = [("density".to_string(), Grid { dims, channels: 1, data: d.into(), transform: at }), ("speed".to_string(), Grid { dims, channels: 3, data: v.into(), transform: at })].into();
		let v = doc.add(Volume { grids, velocity_grid: "speed".into(), velocity_unit: VelocityUnit::Second, velocity_scale: 2.0, materials: vec![m], ..Default::default() });
		doc.spawn(Object::new("Smoke", Some(v.into())), None);
		camera(&mut doc, Vec3::Z * 5.0, Vec3::ZERO, 50.0);
		let c = doc.objects.get(doc.active_scene().camera).unwrap().data_id::<Camera>().unwrap();
		let c = doc.cameras.get_mut(c).unwrap();
		(c.kind, c.ortho_scale) = (CameraKind::Orthographic, 4.0);
		world(&mut doc, Vec3::ZERO);
		let s = doc.active_scene_mut();
		s.fps = 24.0;
		(s.render.motion_blur, s.render.shutter, s.render.filter, s.render.filter_width) = (true, 1.0, PixelFilter::Box, 0.5);
		let l = render(&doc, 64, 8, 512).color;
		let want: Vec<f32> = all[name].as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect();
		let got: Vec<f32> = (0..64).map(|x| (2..6).map(|y| l[(y * 64 + x) * 3]).sum::<f32>() / 4.0).collect();
		let far = got.iter().zip(&want).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
		if far > 0.05 {
			bad.push(format!("{name}: off by {far}\n{got:.2?}\n{want:.2?}"));
		}
	}
	assert!(bad.is_empty(), "{}", bad.join("\n"));
}
