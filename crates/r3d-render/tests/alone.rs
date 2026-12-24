//! A frame is the same whether it is rendered alone or after others.
mod common;
use common::*;

/// A sheet that sags over a ball, light from the side, a floor below. Between the frames 11 and 12 the other diagonal of
/// its faces becomes the shorter one.
fn sagging() -> Document {
	let mut doc = Document::new();
	let grey = material(&mut doc, "bsdf_principled", &[("Base Color", Value::from([0.7f32, 0.7, 0.7, 1.0])), ("Roughness", 0.5.into())]);
	place(&mut doc, prim::plane(8.0), grey, Mat4::IDENTITY);
	place(&mut doc, prim::uv_sphere(0.6, 32, 16), grey, Mat4::from_translation(Vec3::Z));
	let mut m = prim::grid(3.0, 60, 60);
	prim::shade(&mut m, true);
	let lean = |p: &Vec3, k: f32| p.x + p.y * k;
	let flat: Vec<Vec3> = m.positions.iter().map(|p| Vec3::new(lean(p, -0.165), p.y, p.z)).collect();
	let down: Vec<Vec3> = m.positions.iter().map(|p| {
		let r = p.truncate().length();
		Vec3::new(lean(p, 0.135) * 0.9, p.y * 0.9, (0.62 - r * r).clamp(-0.6, 0.62).max(-0.3 * r) + 0.05 * (p.x * 9.0).sin() * (p.y * 7.0).cos() * r)
	}).collect();
	m.shape_keys = vec![ShapeKey { name: "Basis".into(), positions: flat.clone().into(), ..Default::default() }, ShapeKey { name: "Sag".into(), positions: down.into(), relative_to: "Basis".into(), ..Default::default() }];
	m.positions = flat.into();
	let mut a = Action { name: "Sag".into(), ..Default::default() };
	a.curve_mut("shape_keys/Sag/value").keys = vec![Keyframe::with(1.0, 0.0, Interp::Linear), Keyframe::with(20.0, 1.0, Interp::Linear)].into();
	m.anim.action = doc.add(a);
	place(&mut doc, m, grey, Mat4::from_translation(Vec3::Z));
	let l = doc.add(Light { kind: LightKind::Area, power: 400.0, ..Default::default() });
	let mut o = Object::new("Lamp", Some(l.into()));
	o.set_basis(commands::look_at(Vec3::new(3.0, 2.0, 3.0), Vec3::ZERO));
	doc.spawn(o, None);
	camera(&mut doc, Vec3::new(3.0, -5.0, 3.0), Vec3::new(0.0, 0.0, 0.8), 50.0);
	doc
}
fn frame(doc: &Document, t: &mut Tracer, f: f64) -> Vec<f32> {
	let gpu = t.gpu.clone();
	let mut s = t.start(doc, Job { width: 240, height: 160, samples: 8, ..Job::of(doc, f) }).unwrap();
	t.run(&mut s, &|| false).unwrap();
	t.read(&s).unwrap().wait(&gpu).unwrap().color
}

#[test]
fn a_bending_frame_is_the_same_alone_and_in_a_row() {
	same_alone_and_in_a_row(&sagging());
}
/// Particles are written over those of the last frame.
#[test]
fn a_cloud_is_the_same_alone_and_in_a_row() {
	r3d_geom::modifier::register(r3d_core::defs::Def::new("test_cloud", "Cloud", "simulate"), |c, mut g| {
		// some are born with every frame
		let n = 8000 + 100 * c.time as usize;
		let at = |i: usize, k: f32| (i as f32 * k).fract() - 0.5;
		let mut p = Mesh { positions: (0..n).map(|i| Vec3::new(at(i, 0.618) * 4.0 + c.time as f32 * 0.05, at(i, 0.7549) * 4.0, at(i, 0.5698) + 1.0)).collect(), materials: g.mesh.take().map(|m| m.materials).unwrap_or_default(), ..Default::default() };
		p.set_attr("radius", Domain::Vertex, AttrData::F32((0..n).map(|i| 0.02 + at(i, 0.31) * 0.02).collect()));
		g.points = Some(p);
		Ok(g)
	});
	let mut doc = sagging();
	let sheet = doc.objects.iter().find(|(_, o)| o.data_id::<Mesh>().is_some_and(|m| doc.meshes.get(m).unwrap().shape_keys.len() == 2)).unwrap().0;
	doc.objects.get_mut(sheet).unwrap().modifiers.push(Modifier { kind: "test_cloud".into(), name: "Cloud".into(), ..Default::default() });
	same_alone_and_in_a_row(&doc);
}
fn same_alone_and_in_a_row(doc: &Document) {
	let new = || Tracer::new(r3d_gpu::Gpu::shared().unwrap(), Arc::new(Evaluator::new())).unwrap();
	let alone = frame(doc, &mut new(), 12.0);
	let differ = |b: &[f32]| alone.chunks(3).zip(b.chunks(3)).filter(|(a, b)| a != b).count();
	assert_eq!(differ(&frame(doc, &mut new(), 12.0)), 0, "twice alone");
	let mut t = new();
	let before = frame(doc, &mut t, 11.0);
	assert!(differ(&before) > 1000, "it moves");
	let row = frame(doc, &mut t, 12.0);
	let mean = |l: &[f32]| l.iter().map(|x| *x as f64).sum::<f64>() / l.len() as f64;
	println!("{} pixels differ, mean {} / {}", differ(&row), mean(&alone), mean(&row));
	assert_eq!(differ(&row), 0, "after frame 11");
}
