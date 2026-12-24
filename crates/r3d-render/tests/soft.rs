//! Cards without ray tracing hardware: our own trees give the same picture as the hardware.
mod common;
use common::*;
use r3d_gpu::Gpu;

fn turning(doc: &mut Document, o: Id<Object>, path: &str, to: f64) {
	let keys = vec![Keyframe::with(0.0, 0.0, Interp::Linear), Keyframe::with(2.0, to, Interp::Linear)];
	let a = doc.add(Action { curves: vec![FCurve { path: path.into(), keys: keys.into(), ..Default::default() }], ..Default::default() });
	doc.get_mut(o).unwrap().anim.action = a;
}
#[test]
fn the_same_picture_without_the_hardware() {
	if !Gpu::shared().is_ok_and(|g| g.ray) {
		return;
	}
	r3d_geom::init();
	let mut doc = Document::new();
	let grey = material(&mut doc, "bsdf_principled", &[("Base Color", Value::from([0.6f32, 0.5, 0.4, 1.0])), ("Roughness", 0.5.into())]);
	let metal = material(&mut doc, "bsdf_principled", &[("Metallic", 1.0.into()), ("Roughness", 0.3.into())]);
	let glass = material(&mut doc, "bsdf_glass", &[("Color", Value::from([1.0f32; 4])), ("Roughness", 0.0.into())]);
	place(&mut doc, prim::plane(12.0), grey, Mat4::IDENTITY);
	let smooth = |mut m: Mesh| { prim::shade(&mut m, true); m };
	place(&mut doc, smooth(prim::uv_sphere(0.6, 48, 24)), glass, Mat4::from_translation(Vec3::new(-1.2, 0.0, 0.62)));
	// squeezed and mirrored
	place(&mut doc, smooth(prim::torus(0.5, 0.2, 48, 24)), metal, Mat4::from_translation(Vec3::new(0.2, 0.3, 0.5)) * Mat4::from_scale(Vec3::new(-1.3, 0.7, 1.0)));
	// turns while the shutter is open
	let o = place(&mut doc, prim::cube(0.8), metal, Mat4::from_translation(Vec3::new(1.6, -0.3, 0.5)));
	turning(&mut doc, o, "rotation_euler/2", 1.2);
	// bends while the shutter is open
	let o = place(&mut doc, prim::grid(1.0, 12, 12), grey, Mat4::from_translation(Vec3::new(0.2, -1.4, 0.4)));
	let d = defs::def(DefKind::Modifier, "simple_deform").unwrap();
	doc.get_mut(o).unwrap().modifiers.push(Modifier { kind: "simple_deform".into(), name: "Bend".into(), params: d.defaults(), ..Default::default() });
	turning(&mut doc, o, "modifiers/Bend/params/angle", 2.0);
	// many copies in one place of the tree
	for i in 0..40 {
		place(&mut doc, prim::cube(0.12), grey, Mat4::from_translation(Vec3::new(i as f32 * 0.17 - 3.0, 1.6, 0.06 + (i % 3) as f32 * 0.2)));
	}
	let l = doc.add(Light { kind: LightKind::Area, power: 300.0, ..Default::default() });
	let mut o = Object::new("Lamp", Some(l.into()));
	o.set_basis(commands::look_at(Vec3::new(2.0, -2.0, 4.0), Vec3::ZERO));
	doc.spawn(o, None);
	camera(&mut doc, Vec3::new(0.0, -6.0, 2.6), Vec3::new(0.0, 0.0, 0.4), 40.0);
	world(&mut doc, Vec3::splat(0.1));
	let r = &mut doc.active_scene_mut().render;
	(r.motion_blur, r.shutter, r.max_bounces) = (true, 1.0, 8);

	let shot = |gpu: Arc<Gpu>, doc: &Document| {
		let mut t = Tracer::new(gpu.clone(), Arc::new(Evaluator::new())).unwrap();
		// twice, so that what is kept between frames is used too
		(0..2).map(|i| {
			let mut s = t.start(doc, Job { width: 160, height: 100, samples: 64, slices: 8, ..Job::of(doc, 1.0 + i as f64 * 0.25) }).unwrap();
			assert!(s.stage.errors.is_empty(), "{:?}", s.stage.errors);
			t.run(&mut s, &|| false).unwrap();
			t.read(&s).unwrap().wait(&gpu).unwrap()
		}).collect::<Vec<_>>()
	};
	let hard = shot(Gpu::shared().unwrap(), &doc);
	let soft = Gpu::without_ray().unwrap();
	assert!(!soft.ray);
	let soft = shot(soft, &doc);
	for (i, (a, b)) in hard.iter().zip(&soft).enumerate() {
		let light = a.color.iter().sum::<f32>() / a.color.len() as f32;
		let off = a.color.iter().zip(&b.color).map(|(a, b)| (a - b).abs()).sum::<f32>() / a.color.len() as f32 / light;
		println!("frame {i}: light {light}, apart {off}");
		assert!(light > 0.05 && off < 0.02, "frame {i}: light {light}, apart {off}");
	}
	let moved = hard[0].color.iter().zip(&hard[1].color).map(|(a, b)| (a - b).abs()).sum::<f32>();
	assert!(moved > 1.0, "nothing moves");
}
