//! Pictures beside the picture, holes and caught shadows, and drawings on top, against what is known about the scene.
mod common;
use common::*;
use r3d_render::passes::{Pass, Wish};
use r3d_render::{Output, Request, job};
use serde_json::json;
use std::sync::atomic::AtomicBool;

fn passes(doc: &Document, w: u32, h: u32, samples: u32, list: &str) -> Layers {
	let mut t = tracer().lock().unwrap_or_else(|e| e.into_inner());
	let gpu = t.gpu.clone();
	let mut s = t.start(doc, Job { width: w, height: h, samples, passes: Wish::new(&[list.to_string()], true).unwrap(), ..Job::of(doc, 1.0) }).unwrap();
	assert!(s.stage.errors.is_empty(), "{:?}", s.stage.errors);
	t.run(&mut s, &|| false).unwrap();
	t.read(&s).unwrap().wait(&gpu).unwrap()
}
fn get<'a>(l: &'a Layers, n: &str) -> &'a Pass {
	l.more.iter().find(|p| p.name == n).unwrap_or_else(|| panic!("no pass {n}: {:?}", l.more.iter().map(|p| &p.name).collect::<Vec<_>>()))
}
fn at(p: &Pass, i: usize) -> &[f32] {
	&p.data[i * p.channels.len()..(i + 1) * p.channels.len()]
}
/// A ball over a floor, seen from above through a flat lens: every pixel is a tenth of a unit.
fn table() -> (Document, Id<Object>, Id<Object>) {
	let mut doc = Document::new();
	let a = material(&mut doc, "bsdf_diffuse", &[("Color", Value::from([0.8f32, 0.4, 0.2, 1.0]))]);
	let b = material(&mut doc, "bsdf_principled", &[("Base Color", Value::from([0.2f32, 0.5, 0.9, 1.0])), ("Roughness", 0.3.into())]);
	doc.materials.get_mut(a).unwrap().pass_index = 3;
	let floor = place(&mut doc, prim::plane(20.0), a, Mat4::IDENTITY);
	let ball = place(&mut doc, prim::uv_sphere(1.0, 64, 32), b, Mat4::from_translation(Vec3::new(1.0, 0.0, 1.0)));
	doc.objects.get_mut(floor).unwrap().name = "Floor".into();
	doc.objects.get_mut(ball).unwrap().name = "Ball".into();
	doc.objects.get_mut(ball).unwrap().pass_index = 7;
	camera(&mut doc, Vec3::new(0.0, -0.0001, 10.0), Vec3::ZERO, 50.0);
	let c = doc.active_scene().camera;
	let c = doc.objects.get(c).unwrap().data_id::<Camera>().unwrap();
	let c = doc.cameras.get_mut(c).unwrap();
	(c.kind, c.ortho_scale) = (CameraKind::Orthographic, 4.0);
	world(&mut doc, Vec3::ONE);
	let r = &mut doc.active_scene_mut().render;
	(r.filter, r.filter_width) = (PixelFilter::Tent, 0.75);
	(doc, floor, ball)
}

#[test]
fn what_lies_under_the_pixels() {
	let (mut doc, _, ball) = table();
	doc.objects.get_mut(ball).unwrap().location.x = 1.0;
	let l = passes(&doc, 40, 40, 16, "depth position uv object_index material_index ao mist motion cryptomatte normal");
	// the middle of the ball, a unit to the right; and the floor, a unit to the left
	let (on, off) = (20 * 40 + 30, 20 * 40 + 10);
	let near = |a: &[f32], b: &[f32], e: f32| assert!(a.iter().zip(b).all(|(a, b)| (a - b).abs() < e), "{a:?} instead of {b:?}");
	near(at(get(&l, "Depth"), on), &[8.0], 0.01);
	near(at(get(&l, "Depth"), off), &[10.0], 0.01);
	near(at(get(&l, "Position"), on), &[1.05, -0.05, 2.0], 0.01);
	near(at(get(&l, "Position"), off), &[-0.95, -0.05, 0.0], 0.01);
	near(at(get(&l, "UV"), off), &[0.5 - 0.95 / 20.0, 0.5 - 0.05 / 20.0, 1.0], 1e-3);
	near(at(get(&l, "Object Index"), on), &[7.0], 0.0001);
	near(at(get(&l, "Material Index"), off), &[3.0], 0.0001);
	near(at(get(&l, "Normal"), off), &[0.0, 0.0, 1.0], 1e-3);
	near(at(get(&l, "Vector"), on), &[0.0; 4], 1e-3);
	// mist: 5 to 30 units, squared
	near(at(get(&l, "Mist"), off), &[0.04], 1e-3);
	// open sky: nothing above the ball, a little less next to it
	assert!(at(get(&l, "AO"), on)[0] > 0.99);
	let beside = at(get(&l, "AO"), 20 * 40 + 18)[0];
	assert!(beside < 0.95 && beside > 0.4, "{beside}");
	// owners: whole pixels belong to one thing, together never more than all
	let id = |n: &str| f32::from_bits(r3d_render::passes::hash(n));
	near(at(get(&l, "CryptoObject00"), on), &[id("Ball"), 1.0, 0.0, 0.0], 1e-6);
	near(at(get(&l, "CryptoMaterial00"), off), &[id("bsdf_diffuse"), 1.0, 0.0, 0.0], 1e-6);
	let edge = get(&l, "CryptoObject00").data.chunks(4).filter(|p| p[3] > 0.0).inspect(|p| assert!((p[1] + p[3] - 1.0).abs() < 1e-5 && p[1] >= p[3])).count();
	assert!((40..90).contains(&edge), "{edge} pixels on the outline");
}

#[test]
fn movement_in_pixels() {
	let (mut doc, _, ball) = table();
	let o = doc.objects.get_mut(ball).unwrap();
	// 0.2 units a frame to the right, a pixel is 0.1
	o.anim.action = Id::NONE;
	let path = "location/0".to_string();
	let keys: Vec<Keyframe> = [(0.0, 0.8), (2.0, 1.2)].iter().map(|k| Keyframe::with(k.0, k.1, Interp::Linear)).collect();
	let a = doc.add(Action { name: "Move".into(), curves: vec![FCurve { path, keys: keys.into(), ..Default::default() }], ..Default::default() });
	doc.objects.get_mut(ball).unwrap().anim.action = a;
	let l = passes(&doc, 40, 40, 8, "motion");
	let v = at(get(&l, "Vector"), 20 * 40 + 30);
	assert!((v[0] + 2.0).abs() < 0.02 && v[1].abs() < 0.02 && (v[2] + 2.0).abs() < 0.02, "{v:?}");
	assert!(at(get(&l, "Vector"), 20 * 40 + 8).iter().all(|v| v.abs() < 1e-4));
}

/// A surface that changes its shape moves in the picture, too, though the object stays where it is.
#[test]
fn movement_of_shapes() {
	let (mut doc, _, ball) = table();
	let o = doc.objects.get_mut(ball).unwrap();
	o.anim.action = Id::NONE;
	let m = o.data_id::<Mesh>().unwrap();
	let l = doc.meshes.get_mut(m).unwrap();
	// a shape key that shifts all of it, half on in the middle
	let base = l.positions.to_vec();
	let there: Vec<Vec3> = base.iter().map(|p| *p + Vec3::X * 0.4).collect();
	l.shape_keys = vec![ShapeKey { name: "Basis".into(), positions: base.into(), ..Default::default() }, ShapeKey { name: "Side".into(), positions: there.into(), value: 0.5, ..Default::default() }];
	let keys: Vec<Keyframe> = [(0.0, 0.0), (2.0, 1.0)].iter().map(|k| Keyframe::with(k.0, k.1, Interp::Linear)).collect();
	let a = doc.add(Action { name: "Grow".into(), curves: vec![FCurve { path: "shape_keys/Side/value".into(), keys: keys.into(), ..Default::default() }], ..Default::default() });
	doc.meshes.get_mut(m).unwrap().anim.action = a;
	let l = passes(&doc, 40, 40, 8, "motion");
	let v = at(get(&l, "Vector"), 20 * 40 + 30);
	assert!((v[0] + 2.0).abs() < 0.05 && v[1].abs() < 0.05 && (v[2] + 2.0).abs() < 0.05, "{v:?}");
}
/// A mesh that is pulled along by a shape key, and copies on the corners of such a mesh.
#[test]
fn shapes_and_copies_move() {
	let (mut doc, _, ball) = table();
	// 0.3 units a frame: at frame 1 the key is half on
	let pull = |doc: &mut Document, m: Id<Mesh>, by: Vec3| {
		let curve = FCurve { path: "shape_keys/1/value".into(), keys: [(0.0, 0.0), (2.0, 1.0)].iter().map(|k| Keyframe::with(k.0, k.1, Interp::Linear)).collect::<Vec<_>>().into(), ..Default::default() };
		let a = doc.add(Action { name: "Pull".into(), curves: vec![curve], ..Default::default() });
		let m = doc.meshes.get_mut(m).unwrap();
		let at = m.positions.to_vec();
		let far: Vec<Vec3> = at.iter().map(|p| *p + by * (p.z + 1.0)).collect();
		m.shape_keys = vec![ShapeKey { name: "Basis".into(), positions: at.into(), ..Default::default() }, ShapeKey { name: "Far".into(), positions: far.into(), ..Default::default() }];
		m.anim.action = a;
	};
	let m = doc.objects.get(ball).unwrap().data_id::<Mesh>().unwrap();
	pull(&mut doc, m, Vec3::X * 0.3);
	let l = passes(&doc, 40, 40, 8, "motion");
	// at the top of the ball the corners go twice as far as at its middle: 0.3 a frame
	let v = at(get(&l, "Vector"), 20 * 40 + 32).to_vec();
	assert!((v[0] + 3.0).abs() < 0.1 && v[1].abs() < 0.05 && (v[2] + 3.0).abs() < 0.1, "{v:?}");
	assert!(at(get(&l, "Vector"), 20 * 40 + 8).iter().all(|v| v.abs() < 1e-4));

	// two copies of a card on a line that is pulled up by 0.2 a frame
	let (mut doc, floor, ball) = table();
	doc.objects.remove(ball);
	doc.objects.remove(floor);
	world(&mut doc, Vec3::ZERO);
	let mat = material(&mut doc, "emission", &[("Color", Value::from([1.0f32; 4])), ("Strength", 1.0.into())]);
	let line = Mesh { positions: vec![Vec3::new(-1.0, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0)].into(), edges: vec![[0, 1]].into(), ..Default::default() };
	let up = place(&mut doc, line, mat, Mat4::IDENTITY);
	let m = doc.objects.get(up).unwrap().data_id::<Mesh>().unwrap();
	pull(&mut doc, m, Vec3::Y * 0.4);
	doc.objects.get_mut(up).unwrap().instance_kind = InstanceKind::Vertices;
	let card = place(&mut doc, prim::plane(0.6), mat, Mat4::from_translation(Vec3::Z * 0.5));
	doc.objects.get_mut(card).unwrap().parent = up;
	let l = passes(&doc, 40, 40, 8, "motion object_index");
	for x in [10, 30] {
		let v = at(get(&l, "Vector"), 18 * 40 + x).to_vec();
		assert!(v[0].abs() < 0.05 && (v[1] + 2.0).abs() < 0.05 && v[2].abs() < 0.05 && (v[3] + 2.0).abs() < 0.05, "{v:?}");
	}
	// with an open shutter they leave a trail as long as their way: six pixels of the card and two more
	let r = &mut doc.active_scene_mut().render;
	(r.motion_blur, r.shutter, r.filter, r.filter_width) = (true, 1.0, PixelFilter::Box, 0.01);
	let l = passes(&doc, 40, 40, 64, "depth");
	let column: Vec<f32> = (0..40).map(|y| l.color[(y * 40 + 10) * 3]).collect();
	let lit = column.iter().filter(|v| **v > 0.9).count();
	let half: f32 = column.iter().sum::<f32>();
	assert!((half - 6.0).abs() < 0.25 && (3..=5).contains(&lit), "{column:?}");
}

/// The shares of light put together again are the picture.
#[test]
fn shares_add_up() {
	let (mut doc, _, _) = table();
	let glass = material(&mut doc, "bsdf_glass", &[("Color", Value::from([0.9f32, 1.0, 0.8, 1.0]))]);
	let glow = material(&mut doc, "emission", &[("Color", Value::from([1.0f32, 0.5, 0.1, 1.0])), ("Strength", 3.0.into())]);
	place(&mut doc, prim::uv_sphere(0.5, 48, 24), glass, Mat4::from_translation(Vec3::new(-1.0, 1.0, 1.0)));
	place(&mut doc, prim::cube(0.4), glow, Mat4::from_translation(Vec3::new(-1.0, -1.0, 0.5)));
	let l = passes(&doc, 48, 48, 32, "diffuse glossy transmission volume emission environment");
	let g = |n: &str| &get(&l, n).data;
	let part = |k: &str, i: usize| g(&format!("{k} Color"))[i] * (g(&format!("{k} Direct"))[i] + g(&format!("{k} Indirect"))[i]);
	let mut worst = 0f32;
	for i in 0..48 * 48 * 3 {
		let sum = part("Diffuse", i) + part("Glossy", i) + part("Transmission", i) + g("Emission")[i] + g("Environment")[i] + g("Volume Direct")[i] + g("Volume Indirect")[i];
		worst = worst.max((sum - l.color[i]).abs() / (0.05 + l.color[i]));
	}
	assert!(worst < 2e-3, "{worst}");
	let whole = |n: &str| g(n).iter().sum::<f32>();
	assert!(whole("Diffuse Direct") > 100.0 && whole("Glossy Direct") > 10.0 && whole("Emission") > 10.0 && whole("Diffuse Indirect") > 1.0 && whole("Transmission Indirect") > 1.0);
	// asking for shares changes nothing about the picture
	let far = render(&doc, 48, 48, 32).color.iter().zip(&l.color).map(|(a, b)| (a - b).abs() / (0.01 + b)).fold(0.0, f32::max);
	assert!(far < 1e-4, "{far}");
}

/// Light of the lamp, of a glowing thing and of the world, each alone, are what is left when the others are put out.
#[test]
fn light_by_groups() {
	let (mut doc, _, _) = table();
	let glow = material(&mut doc, "emission", &[("Color", Value::from([1.0f32, 0.5, 0.1, 1.0])), ("Strength", 3.0.into())]);
	let cube = place(&mut doc, prim::cube(0.4), glow, Mat4::from_translation(Vec3::new(-1.0, -1.0, 0.5)));
	let lamp = doc.add(Light { kind: LightKind::Area, power: 60.0, size_x: 1.0, size_y: 1.0, ..Default::default() });
	let lamp = doc.spawn(Object { location: Vec3::new(0.0, 1.5, 3.0), light_group: "Key Light".into(), ..Object::new("Lamp", Some(lamp.into())) }, None);
	doc.objects.get_mut(cube).unwrap().light_group = "Glow".into();
	let w = doc.active_scene().world;
	doc.worlds.get_mut(w).unwrap().light_group = "Sky".into();
	let list = |doc: &Document| {
		let mut t = tracer().lock().unwrap_or_else(|e| e.into_inner());
		let gpu = t.gpu.clone();
		let names = ["group:Key Light", "group:Glow", "group:Sky", "group:Nobody", "depth"].map(String::from);
		let mut s = t.start(doc, Job { width: 48, height: 48, samples: 64, passes: Wish::new(&names, false).unwrap(), ..Job::of(doc, 1.0) }).unwrap();
		t.run(&mut s, &|| false).unwrap();
		t.read(&s).unwrap().wait(&gpu).unwrap()
	};
	let l = list(&doc);
	let g = |l: &Layers, n: &str| get(l, &format!("Combined_{n}")).data.clone();
	let parts = ["Key Light", "Glow", "Sky"].map(|n| g(&l, n));
	let worst = (0..48 * 48 * 3).map(|i| (parts.iter().map(|p| p[i]).sum::<f32>() - l.color[i]).abs() / (0.05 + l.color[i])).fold(0.0, f32::max);
	assert!(worst < 2e-3, "{worst}");
	assert!(g(&l, "Nobody").iter().all(|v| *v == 0.0));
	// alone
	let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
	doc.objects.get_mut(lamp).unwrap().hide_render = true;
	doc.worlds.get_mut(w).unwrap().strength = 0.0;
	let alone = list(&doc);
	let (a, b) = (mean(&alone.color), mean(&parts[1]));
	assert!((a / b - 1.0).abs() < 0.03, "{a} {b}");
	assert!(mean(&parts[0]) > 0.05 && mean(&parts[2]) > 0.1 && b > 0.02, "{} {} {b}", mean(&parts[0]), mean(&parts[2]));
}

#[test]
fn holes_and_caught_shadows() {
	let (mut doc, floor, ball) = table();
	doc.active_scene_mut().render.transparent = true;
	let sun = doc.add(Light { kind: LightKind::Sun, power: 3.0, ..Default::default() });
	let mut o = Object::new("Sun", Some(sun.into()));
	o.set_basis(commands::look_at(Vec3::new(1.0, 0.0, 1.0), Vec3::ZERO));
	doc.spawn(o, None);
	world(&mut doc, Vec3::ZERO);
	doc.active_scene_mut().render.transparent = true;
	doc.objects.get_mut(floor).unwrap().shadow_catcher = true;
	let l = render(&doc, 40, 40, 16);
	let a = |x: usize, y: usize| l.alpha[y * 40 + x];
	// light comes from the right at 45 degrees: the ball at 1 throws its shadow round 0
	assert!(a(30, 20) > 0.999 && a(18, 20) > 0.96 && a(2, 20) < 1e-3, "{} {} {}", a(30, 20), a(18, 20), a(2, 20));
	assert!(l.color[(20 * 40 + 18) * 3] < 1e-6);
	doc.objects.get_mut(ball).unwrap().holdout = true;
	let l = render(&doc, 40, 40, 16);
	let a = |x: usize, y: usize| l.alpha[y * 40 + x];
	assert!(a(30, 20) < 1e-3 && a(18, 20) > 0.96, "{} {}", a(30, 20), a(18, 20));
}

/// Text and shapes keep the colour they were given; what lies behind a thing stays behind it.
/// What a catcher gets, colour by colour, against the same floor in the picture with and without the thing on it.
#[test]
fn shadows_in_colour() {
	for lamp in [false, true] {
		let (mut doc, floor, ball) = table();
		let red = material(&mut doc, "bsdf_diffuse", &[("Color", Value::from([0.9f32, 0.05, 0.05, 1.0]))]);
		doc.objects.get_mut(ball).unwrap().material_slots = vec![red];
		if lamp {
			let l = doc.add(Light { kind: LightKind::Area, power: 80.0, size_x: 1.0, size_y: 1.0, ..Default::default() });
			let mut o = Object::new("Lamp", Some(l.into()));
			o.set_basis(commands::look_at(Vec3::new(-2.0, 0.0, 3.0), Vec3::ZERO));
			doc.spawn(o, None);
			world(&mut doc, Vec3::splat(0.2));
		}
		doc.active_scene_mut().render.transparent = true;
		let with = render(&doc, 40, 40, 1024);
		doc.objects.get_mut(ball).unwrap().hide_render = true;
		let without = render(&doc, 40, 40, 256);
		doc.objects.get_mut(ball).unwrap().hide_render = false;
		doc.objects.get_mut(floor).unwrap().shadow_catcher = true;
		let l = passes(&doc, 40, 40, 1024, "shadow_catcher");
		let got = get(&l, "Shadow Catcher");
		let mut worst = 0f32;
		// places on the floor, some near the ball
		for x in [3, 10, 14, 16, 18, 19] {
			for c in 0..3 {
				// the mean of a few pixels
				let m = |v: &[f32]| (18..22).map(|y| v[(y * 40 + x) * 3 + c]).sum::<f32>() * 0.25;
				let want = m(&with.color) / m(&without.color);
				worst = worst.max((m(&got.data) - want).abs());
			}
		}
		assert!(worst < 0.03, "{lamp}: {worst}");
		// red light comes back from the ball
		let p = |c: usize| got.data[(20 * 40 + 18) * 3 + c];
		assert!(p(0) > p(1) + 0.03, "{} {}", p(0), p(1));
		assert!(l.color[(20 * 40 + 18) * 3 + 1].abs() < 1e-6);
	}
}

#[test]
fn drawings_on_the_picture() {
	r3d_2d::init();
	let mut r = Registry::default();
	commands::register(&mut r);
	r3d_2d::register(&mut r);
	let mut s = Session::new(Arc::new(r));
	s.doc = table().0;
	let red = json!([0.8, 0.1, 0.2, 1.0]);
	for (name, screen, z) in [("Title", true, 0.0), ("Low", false, 0.5), ("High", false, 5.0)] {
		s.run("drawing.add", json!({ "name": name, "screen": screen, "canvas": [400, 400], "location": [0, 0, z], "rotation": [0, 0, 0] })).unwrap();
		// a bar over the whole width: on the screen at the top, in the scene through the middle of the ball or above it
		let (w, h, y) = if screen { (400.0, 40.0, 150.0) } else if z < 1.0 { (4.0, 0.4, 0.0) } else { (4.0, 0.4, -1.5) };
		s.run("shape.rectangle", json!({ "object": name, "width": w, "height": h, "at": [0.0, y], "fill": red, "line_width": 0.0 })).unwrap();
	}
	let got: Mutex<Option<Arc<Vec<u8>>>> = Mutex::new(None);
	let rq = Request { doc: s.doc.clone(), frames: vec![1], size: Some((40, 40)), samples: Some(8), output: Output::Nowhere, keep: true, share: false, root: None, time: None };
	let mut t = tracer().lock().unwrap_or_else(|e| e.into_inner());
	job::render(&mut t, &rq, &|e| if let r3d_render::Event::Frame(d) = e { *got.lock().unwrap() = d.rgb.clone() }, &AtomicBool::new(false)).unwrap();
	let rgb = got.lock().unwrap().clone().unwrap();
	let px = |x: usize, y: usize| <[u8; 3]>::try_from(&rgb[(y * 40 + x) * 3..][..3]).unwrap();
	let want = [0.8f32, 0.1, 0.2].map(|c| (r3d_render::film::srgb(c) * 255.0 + 0.5) as i32);
	let same = |p: [u8; 3]| p.iter().zip(want).all(|(a, b)| (*a as i32 - b).abs() <= 1);
	assert!(same(px(5, 5)) && same(px(35, 5)), "{:?} instead of {want:?}", px(5, 5));
	assert!(same(px(5, 20)) && !same(px(30, 20)), "the bar in the ball: {:?} {:?}", px(5, 20), px(30, 20));
	assert!(same(px(30, 35)) && !same(px(5, 28)), "{:?}", px(30, 35));
}

#[test]
fn layers_in_a_file() {
	use exr::prelude::*;
	let (mut doc, _, _) = table();
	doc.active_scene_mut().render.passes = vec!["depth".into(), "cryptomatte".into(), "diffuse".into()];
	let p = std::env::temp_dir().join(format!("r3d-passes-{}.exr", std::process::id()));
	let out = p.clone();
	let rq = Request { doc, frames: vec![1], size: Some((40, 40)), samples: Some(8), output: Output::Files(Arc::new(move |_| out.clone()), r3d_core::FileFormat::ExrMultilayer), keep: false, share: false, root: None, time: None };
	let mut t = tracer().lock().unwrap_or_else(|e| e.into_inner());
	job::render(&mut t, &rq, &|_| {}, &AtomicBool::new(false)).unwrap();
	let img = read_all_flat_layers_from_file(&p).unwrap();
	std::fs::remove_file(&p).unwrap();
	let name = |l: &Layer<AnyChannels<FlatSamples>>| l.attributes.layer_name.as_ref().map(|n| n.to_string()).unwrap_or_default();
	let find = |n: &str| img.layer_data.iter().find(|l| name(l) == n).unwrap_or_else(|| panic!("no layer {n}: {:?}", img.layer_data.iter().map(name).collect::<Vec<_>>()));
	let z = find("Depth").channel_data.list[0].sample_data.value_by_flat_index(20 * 40 + 30).to_f32();
	assert!((z - 8.0).abs() < 0.01);
	for n in ["Combined", "Diffuse Direct", "Diffuse Indirect", "Diffuse Color", "CryptoMaterial02", "CryptoAsset00"] {
		find(n);
	}
	let c = find("CryptoObject00");
	let text = |k: &str| c.attributes.other.iter().find(|a| a.0.to_string().ends_with(k)).map(|a| match a.1 { AttributeValue::Text(t) => t.to_string(), x => panic!("{x:?}") }).unwrap();
	assert_eq!((text("/name").as_str(), text("/hash").as_str(), text("/conversion").as_str()), ("CryptoObject", "MurmurHash3_32", "uint32_to_float32"));
	let m: serde_json::Value = serde_json::from_str(&text("/manifest")).unwrap();
	let id = u32::from_str_radix(m["Ball"].as_str().unwrap(), 16).unwrap();
	let r = c.channel_data.list.iter().find(|c| c.name.to_string() == "R").unwrap();
	assert_eq!(r.sample_data.value_by_flat_index(20 * 40 + 30).to_f32().to_bits(), id);
}

/// Materials hand out colours and numbers of their own, weighed by how much of a pixel they cover.
#[test]
fn pictures_of_materials() {
	let (mut doc, ..) = table();
	let m = doc.materials.iter().nth(1).unwrap().0;
	let spec = json!({ "nodes": {
		"tint": ["output_aov", {"name": "My Tint", "Color": [0.25, 0.5, 2.0]}],
		"amount": ["output_aov", {"name": "amount", "Value": 7.0}],
	} });
	let mut t = doc.materials.get(m).unwrap().nodes.clone();
	r3d_nodes::graph::build(&doc, &mut t, &spec, Default::default()).unwrap();
	doc.materials.get_mut(m).unwrap().nodes = t;
	let mut t = tracer().lock().unwrap_or_else(|e| e.into_inner());
	let gpu = t.gpu.clone();
	let list = ["aov:My Tint".to_string(), "aov:amount:float".into(), "aov:nobody".into(), "depth".into()];
	let mut j = t.start(&doc, Job { width: 40, height: 40, samples: 16, passes: Wish::new(&list, false).unwrap(), ..Job::of(&doc, 1.0) }).unwrap();
	t.run(&mut j, &|| false).unwrap();
	let l = t.read(&j).unwrap().wait(&gpu).unwrap();
	let (on, off, edge) = (20 * 40 + 30, 20 * 40 + 10, 20 * 40 + 19);
	assert_eq!((get(&l, "My Tint").channels.len(), get(&l, "amount").channels.len()), (3, 1));
	let c = at(get(&l, "My Tint"), on);
	assert!((c[0] - 0.25).abs() < 1e-4 && (c[1] - 0.5).abs() < 1e-4 && (c[2] - 2.0).abs() < 1e-3, "{c:?}");
	assert!((at(get(&l, "amount"), on)[0] - 7.0).abs() < 1e-3 && at(get(&l, "amount"), off)[0] == 0.0);
	let e = at(get(&l, "amount"), edge)[0];
	assert!(e < 6.99, "{e}");
	assert!(get(&l, "nobody").data.iter().all(|v| *v == 0.0));
}
