//! The path tracer against cases with a known answer. Small pictures, a second or two each.
mod common;
use common::*;

/// A white thing in a white room must be invisible: nothing is lost and nothing is made.
#[test]
fn white_furnace() {
	let mut report = Vec::new();
	for (kind, inputs, tol) in [
		("bsdf_diffuse", vec![("Color", Value::from([1.0f32; 4]))], 0.003),
		("bsdf_metal", vec![("Color", Value::from([1.0f32; 4])), ("Roughness Along", 0.1.into()), ("Roughness Across", 0.1.into())], 0.01),
		("bsdf_glass", vec![("Color", Value::from([1.0f32; 4]))], 0.01),
		("bsdf_principled", vec![("Base Color", Value::from([1.0f32; 4])), ("Roughness", 0.2.into())], 0.03),
		("bsdf_principled", vec![("Base Color", Value::from([1.0f32; 4])), ("Roughness", 0.8.into())], 0.03),
		("bsdf_principled", vec![("Base Color", Value::from([1.0f32; 4])), ("Roughness", 0.7.into()), ("Metallic", 1.0.into())], 0.03),
		("bsdf_principled", vec![("Base Color", Value::from([1.0f32; 4])), ("Roughness", 0.4.into()), ("Coat Weight", 1.0.into())], 0.03),
		("bsdf_principled", vec![("Base Color", Value::from([0.8f32, 0.5, 0.3, 1.0])), ("Specular IOR Level", 0.0.into()), ("Subsurface Weight", 1.0.into()), ("Subsurface Scale", 0.02.into())], 0.007),
	] {
		let mut doc = Document::new();
		let m = material(&mut doc, kind, &inputs);
		place(&mut doc, { let mut s = prim::uv_sphere(1.0, 96, 48); prim::shade(&mut s, true); s }, m, Mat4::IDENTITY);
		camera(&mut doc, Vec3::new(0.0, -5.0, 0.0), Vec3::ZERO, 100.0);
		world(&mut doc, Vec3::ONE);
		let l = render(&doc, 64, 64, 256);
		let c = mean(&l.color, 64, 12..52, 12..52);
		let want = inputs.iter().find(|i| i.0 == "Subsurface Weight").map_or(Vec3::ONE, |_| Vec3::new(0.7916, 0.4585, 0.2626)); // measured in the reference
		report.push((kind, inputs.len(), c - want, tol));
	}
	println!("{report:?}");
	for (k, n, c, tol) in report {
		assert!(c.abs().max_element() < tol, "{k} ({n}): {c}");
	}
}

/// The same light as a lamp and as a glowing mesh, sampled in entirely different ways, gives the same picture.
#[test]
fn lamp_equals_glowing_mesh() {
	let scene = |mesh: bool| {
		let mut doc = Document::new();
		let grey = material(&mut doc, "bsdf_principled", &[("Base Color", Value::from([0.6f32, 0.5, 0.4, 1.0])), ("Roughness", 0.35.into())]);
		place(&mut doc, prim::plane(20.0), grey, Mat4::IDENTITY);
		place(&mut doc, prim::cube(1.0), grey, Mat4::from_translation(Vec3::new(0.0, 0.0, 0.5)));
		let at = Mat4::from_translation(Vec3::new(0.5, -0.5, 3.0)) * Mat4::from_rotation_x(std::f32::consts::PI);
		if mesh {
			// radiance of an area light: the power per area over pi
			let glow = material(&mut doc, "emission", &[("Strength", (100.0 / std::f32::consts::PI).into())]);
			place(&mut doc, prim::plane(1.0), glow, at);
		} else {
			let l = doc.add(Light { kind: LightKind::Area, power: 100.0, ..Default::default() });
			let mut o = Object::new("Lamp", Some(l.into()));
			o.set_basis(at * Mat4::from_rotation_x(std::f32::consts::PI));
			doc.spawn(o, None);
		}
		camera(&mut doc, Vec3::new(4.0, -5.0, 3.0), Vec3::new(0.0, 0.0, 0.5), 50.0);
		world(&mut doc, Vec3::ZERO);
		render(&doc, 96, 64, 512)
	};
	let (a, b) = (scene(false), scene(true));
	for (y, x) in [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2)] {
		let r = |l: &Layers| mean(&l.color, 96, x * 32..x * 32 + 32, y * 32..y * 32 + 32);
		let (a, b) = (r(&a), r(&b));
		println!("{x} {y}: lamp {a} mesh {b}");
		assert!((a - b).abs().max_element() < 0.03 * a.max_element().max(0.05), "{a} {b}");
	}
}

/// Light on a floor right under a small lamp, by hand: I / d².
#[test]
fn point_light_by_hand() {
	let mut doc = Document::new();
	let white = material(&mut doc, "bsdf_diffuse", &[("Color", Value::from([0.5f32, 0.5, 0.5, 1.0]))]);
	place(&mut doc, prim::plane(0.1), white, Mat4::IDENTITY);
	for (r, x) in [(0.0, 0.0), (0.1, 0.0)] {
		let l = doc.add(Light { kind: LightKind::Point, power: 50.0, radius: r, ..Default::default() });
		let mut o = Object::new("Lamp", Some(l.into()));
		o.location = Vec3::new(x, 0.0, 2.0);
		doc.spawn(o, None);
	}
	camera(&mut doc, Vec3::new(0.0, -1.0, 1.0), Vec3::ZERO, 2000.0);
	world(&mut doc, Vec3::ZERO);
	let l = render(&doc, 16, 16, 256);
	let c = mean(&l.color, 16, 4..12, 4..12);
	// radiant intensity P / 4pi²  -> irradiance I pi / d² -> radiance albedo E / pi, for two lamps
	let want = 2.0 * 0.5 * 50.0 / (4.0 * std::f32::consts::PI.powi(2)) / 4.0;
	assert!((c.x - want).abs() < want * 0.02, "{c} instead of {want}");
}

/// Every kind of lamp 3 m above a grey floor: the brightness right below and 1.5 m beside, as the reference has it.
#[test]
fn lamps_like_in_the_reference() {
	let base = Light { power: 100.0, radius: 0.0, ..Default::default() };
	let spot = Light { kind: LightKind::Spot, spot_size: 1.0, spot_blend: 0.2, ..base.clone() };
	for (name, l, below, beside) in [
		("rectangle", Light { kind: LightKind::Area, size_x: 1.0, size_y: 2.0, ..base.clone() }, 0.5117, 0.3403),
		("disk", Light { kind: LightKind::Area, shape: AreaShape::Disk, size_x: 1.5, size_y: 1.5, ..base.clone() }, 0.5254, 0.3517),
		("narrow", Light { kind: LightKind::Area, spread: 1.0, ..base.clone() }, 4.7476, 0.5726),
		("point", Light { kind: LightKind::Point, ..base.clone() }, 0.1397, 0.1004),
		("ball", Light { kind: LightKind::Point, radius: 0.3, ..base.clone() }, 0.1384, 0.0996),
		("spot", spot.clone(), 0.1397, 0.0589),
		("large spot", Light { radius: 0.2, ..spot }, 0.1391, 0.0577),
		("sun", Light { kind: LightKind::Sun, power: 2.0, angle: 0.1, ..base.clone() }, std::f32::consts::FRAC_1_PI, std::f32::consts::FRAC_1_PI),
	] {
		let mut doc = Document::new();
		let grey = material(&mut doc, "bsdf_diffuse", &[("Color", Value::from([0.5f32, 0.5, 0.5, 1.0]))]);
		place(&mut doc, prim::plane(20.0), grey, Mat4::IDENTITY);
		let l = doc.add(l);
		let mut o = Object::new("Lamp", Some(l.into()));
		o.location = Vec3::Z * 3.0;
		doc.spawn(o, None);
		let c = doc.add(Camera { kind: CameraKind::Orthographic, ortho_scale: 6.0, ..Default::default() });
		let mut o = Object::new("Camera", Some(c.into()));
		o.location = Vec3::Z * 10.0;
		doc.active_scene_mut().camera = doc.spawn(o, None);
		world(&mut doc, Vec3::ZERO);
		let r = render(&doc, 96, 96, 128);
		let (a, b) = (mean(&r.color, 96, 44..52, 44..52).x, mean(&r.color, 96, 20..28, 44..52).x);
		println!("{name}: {a} {b}, wanted {below} {beside}");
		assert!((a / below - 1.0f32).abs() < 0.015 && (b / beside - 1.0f32).abs() < 0.015, "{name}: {a} {b} instead of {below} {beside}");
	}
}

/// A glowing picture that is painted on: the tracer shows the new pixels, also when an array comes back with other ones.
#[test]
fn painted_pictures_change() {
	let mut doc = Document::new();
	let make = |r: u8, g: u8| -> Vec<u8> { [r, g, 0, 255].repeat(64 * 64) };
	let mut a: Buf<u8> = make(255, 0).into();
	let image = doc.add(Image { width: 64, height: 64, pixels: Pixels::U8(a.clone()), ..Default::default() });
	let glow = material(&mut doc, "emission", &[]);
	let t = &mut doc.materials.get_mut(glow).unwrap().nodes;
	let d = defs::def(DefKind::Node, "tex_image").unwrap();
	let mut n = Node { kind: "tex_image".into(), name: "Picture".into(), params: d.defaults(), inputs: d.default_inputs(), ..Default::default() };
	n.params.insert("image".into(), Value::Ref(image.into()));
	let n = t.add(n);
	let e = t.nodes.iter().find(|n| n.kind == "emission").unwrap().id;
	t.link(n, "Color", e, "Color", false);
	place(&mut doc, prim::grid(2.0, 1, 1), glow, Mat4::IDENTITY);
	camera(&mut doc, Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO, 80.0);
	world(&mut doc, Vec3::ZERO);
	let c = |doc: &Document| { let l = render(doc, 16, 16, 4); mean(&l.color, 16, 4..12, 4..12) };
	let red = c(&doc);
	assert!(red.x > 0.9 && red.y < 0.01, "{red}");
	// the middle becomes green
	let mut b: Buf<u8> = make(255, 0).into();
	for y in 8..56 {
		for x in 8..56 {
			b.make_mut()[(x + y * 64) * 4..][..2].copy_from_slice(&[0, 255]);
		}
	}
	r3d_core::buf::painted(a.key(), b.key(), vec![[8, 8, 48, 48]]);
	doc.get_mut(image).unwrap().pixels = Pixels::U8(b.clone());
	let green = c(&doc);
	assert!(green.y > 0.9 && green.x < 0.01, "{green}");
	// the first array, with nothing said about what is in it now
	r3d_core::buf::forget(a.key());
	a.make_mut().fill(255);
	doc.get_mut(image).unwrap().pixels = Pixels::U8(a.clone());
	let white = c(&doc);
	assert!(white.min_element() > 0.9, "{white}");
}

/// A picture round the world is seen from inside the right way round, and a sun of four pixels in it lights the floor by
/// as much as it holds, without grains.
#[test]
fn pictures_round_the_world() {
	let (w, h) = (256usize, 128usize);
	let set = |doc: &mut Document, turn: f32, px: &dyn Fn(usize, usize) -> [f32; 4]| {
		let v: Vec<f32> = (0..w * h).flat_map(|i| px(i % w, i / w)).collect();
		let i = doc.add(Image { name: "Round".into(), width: w as i32, height: h as i32, color_space: ColorSpace::Linear, pixels: Pixels::F32(v.into()), ..Default::default() });
		let x = doc.add(World { name: "Round".into(), kind: WorldKind::Hdri, image: i, strength: 1.0, rotation: turn, ..Default::default() });
		doc.active_scene_mut().world = x;
	};
	for (to, turn, want) in [(Vec3::Y, 0.0, 0.25), (Vec3::X, 0.0, 0.5), (Vec3::NEG_Y, 0.0, 0.75), (Vec3::Y, 0.5, 0.25 + 0.5 / std::f32::consts::TAU)] {
		let mut doc = Document::new();
		camera(&mut doc, Vec3::ZERO, to, 100.0);
		set(&mut doc, turn, &|x, _| [(x as f32 + 0.5) / w as f32, 0.0, 0.0, 1.0]);
		let c = mean(&render(&doc, 16, 16, 16).color, 16, 7..9, 7..9);
		assert!((c.x - want).abs() < 2e-3, "{to} {turn}: {} instead of {want}", c.x);
	}
	let mut doc = Document::new();
	let m = material(&mut doc, "bsdf_diffuse", &[("Color", Value::from([0.8f32, 0.8, 0.8, 1.0]))]);
	place(&mut doc, prim::plane(4.0), m, Mat4::IDENTITY);
	camera(&mut doc, Vec3::new(0.0, 0.0, 3.0), Vec3::ZERO, 100.0);
	set(&mut doc, 0.0, &|x, y| if (100..102).contains(&x) && (31..33).contains(&y) { [1000.0, 1000.0, 1000.0, 1.0] } else { [0.0, 0.0, 0.0, 1.0] });
	let l = render(&doc, 32, 32, 64);
	let (a, b) = (std::f32::consts::TAU / w as f32, std::f32::consts::PI / h as f32);
	let want = 0.8 / std::f32::consts::PI * 4.0 * 1000.0 * 0.5 * a * b;
	let c = mean(&l.color, 32, 0..32, 0..32).x;
	assert!((c / want - 1.0).abs() < 0.01, "{c} instead of {want}");
	let grain = (l.color.iter().step_by(3).map(|v| (v / c - 1.0).powi(2)).sum::<f32>() / 1024.0).sqrt();
	assert!(grain < 0.12, "{grain}");
}
