//! One sample per pixel while the view or a thing moves: how near the picture comes to the true one.
mod common;
use common::*;
use r3d_render::steady::Steady;

const W: u32 = 320;
const H: u32 = 200;

/// Things of several kinds in a room that is lit by one soft lamp.
fn room() -> (Document, Id<Object>) {
	let mut d = Document::new();
	let grey = material(&mut d, "bsdf_diffuse", &[("Color", Value::from([0.7f32, 0.7, 0.7, 1.0]))]);
	let red = material(&mut d, "bsdf_diffuse", &[("Color", Value::from([0.8f32, 0.15, 0.1, 1.0]))]);
	let steel = material(&mut d, "bsdf_principled", &[("Base Color", Value::from([0.8f32, 0.8, 0.85, 1.0])), ("Metallic", 1.0.into()), ("Roughness", 0.25.into())]);
	let paint = material(&mut d, "bsdf_principled", &[("Base Color", Value::from([0.1f32, 0.3, 0.8, 1.0])), ("Roughness", 0.4.into())]);
	place(&mut d, prim::plane(12.0), grey, Mat4::IDENTITY);
	place(&mut d, prim::plane(12.0), red, Mat4::from_translation(Vec3::new(-4.0, 0.0, 0.0)) * Mat4::from_rotation_y(std::f32::consts::FRAC_PI_2));
	place(&mut d, prim::uv_sphere(1.0, 64, 32), steel, Mat4::from_translation(Vec3::new(-1.3, 0.4, 1.0)));
	place(&mut d, prim::cube(1.4), paint, Mat4::from_translation(Vec3::new(1.9, 1.2, 0.7)) * Mat4::from_rotation_z(0.5));
	let ball = place(&mut d, prim::uv_sphere(0.5, 48, 24), red, Mat4::from_translation(Vec3::new(0.6, -1.0, 0.5)));
	let l = d.add(Light { kind: LightKind::Area, power: 400.0, size_x: 1.5, size_y: 1.5, ..Default::default() });
	let mut o = Object::new("Lamp", Some(l.into()));
	o.set_basis(commands::look_at(Vec3::new(2.0, -3.0, 5.0), Vec3::ZERO));
	d.spawn(o, None);
	camera(&mut d, eye(0.0), Vec3::new(0.0, 0.0, 0.6), 40.0);
	world(&mut d, Vec3::splat(0.04));
	let r = &mut d.active_scene_mut().render;
	(r.max_bounces, r.diffuse_bounces, r.glossy_bounces, r.clamp_indirect) = (5, 2, 3, 8.0);
	(d, ball)
}
fn eye(t: f32) -> Vec3 {
	let a = -1.2 + t * 0.6;
	Vec3::new(a.cos() * 7.0, a.sin() * 7.0, 3.0 + t)
}
/// What the eye makes of it: brightness on a curve. Error of a picture against the true one.
fn error(a: &[f32], b: &[f32]) -> f64 {
	let t = |x: f32| ((x / (x + 1.0)).max(0.0) as f64).powf(1.0 / 2.2);
	(a.iter().zip(b).map(|(a, b)| (t(*a) - t(*b)).powi(2)).sum::<f64>() / a.len() as f64).sqrt()
}
fn save(name: &str, v: &[f32]) {
	let Ok(d) = std::env::var("R3D_PICTURES") else { return };
	let b: Vec<u8> = v.iter().map(|x| (r3d_render::film::srgb((x / (1.0 + x) * 1.6).clamp(0.0, 1.0)) * 255.0) as u8).collect();
	::image::save_buffer(std::path::Path::new(&d).join(name), &b, W, H, ::image::ColorType::Rgb8).unwrap();
}
/// The quiet picture after these scenes went by, with so many samples each. Also the last noisy one.
fn film(list: &[Document], samples: u32, lit: bool) -> (Vec<f32>, Vec<f32>) {
	let mut t = tracer().lock().unwrap_or_else(|e| e.into_inner());
	let gpu = t.gpu.clone();
	let mut f = Steady::new(&gpu);
	let mut out = (Vec::new(), Vec::new());
	for (k, d) in list.iter().enumerate() {
		let mut s = t.start(d, Job { grain: k as u32, width: W, height: H, samples, final_quality: false, batch: 1, slices: 1, guide: true, ..Job::of(d, 1.0) }).unwrap();
		t.run(&mut s, &|| false).unwrap();
		let lens = s.scene.camera.unwrap();
		let b = f.show(&t, &s, &lens, k as u64 + 1, lit).unwrap();
		if k + 1 == list.len() {
			let r = gpu.start_read(&b, 0, (W * H * 16) as u64);
			out.0 = r.with(&gpu, |b| bytemuck::cast_slice::<u8, f32>(b).as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect()).unwrap();
			out.1 = t.read(&s).unwrap().wait(&gpu).unwrap().color;
		}
	}
	out
}

#[test]
fn a_view_that_turns() {
	let (d, _) = room();
	let turn: Vec<Document> = (0..40)
		.map(|i| {
			let mut d = d.clone();
			let c = d.active_scene().camera;
			d.objects.get_mut(c).unwrap().set_basis(commands::look_at(eye(i as f32 / 40.0), Vec3::new(0.0, 0.0, 0.6)));
			d
		})
		.collect();
	let truth = render(turn.last().unwrap(), W, H, 1024).color;
	let (quiet, noisy) = film(&turn, 1, false);
	let (first, _) = film(&turn[39..], 1, false);
	save("turn_true.png", &truth);
	save("turn_quiet.png", &quiet);
	save("turn_noisy.png", &noisy);
	save("turn_first.png", &first);
	let (a, b, c) = (error(&quiet, &truth), error(&noisy, &truth), error(&first, &truth));
	eprintln!("turning: quiet {a:.4}, first picture {c:.4}, noisy {b:.4}");
	assert!(a.max(c) < 0.019 && a.max(c) < b * 0.32, "quiet {a:.4}, first picture {c:.4}, noisy {b:.4}");
}
#[test]
fn a_ball_that_rolls() {
	let (d, ball) = room();
	let roll: Vec<Document> = (0..30)
		.map(|i| {
			let mut d = d.clone();
			d.objects.get_mut(ball).unwrap().location.x = 0.6 - 2.0 * (1.0 - i as f32 / 29.0);
			d
		})
		.collect();
	let truth = render(roll.last().unwrap(), W, H, 1024).color;
	let (quiet, noisy) = film(&roll, 1, false);
	save("roll_true.png", &truth);
	save("roll_quiet.png", &quiet);
	let (a, b) = (error(&quiet, &truth), error(&noisy, &truth));
	eprintln!("rolling: quiet {a:.4}, noisy {b:.4}");
	assert!(a < b * 0.29, "quiet {a:.4}, noisy {b:.4}");
}
/// The lamp goes out: the light must not stay on the walls.
#[test]
fn a_lamp_that_goes_out() {
	let (d, _) = room();
	let mut off = d.clone();
	let l = off.lights.iter().next().unwrap().0;
	off.lights.get_mut(l).unwrap().power = 20.0;
	let truth = render(&off, W, H, 1024).color;
	let list: Vec<Document> = (0..10).map(|_| d.clone()).chain((0..8).map(|_| off.clone())).collect();
	let (quiet, noisy) = film(&list, 1, true);
	save("lamp_true.png", &truth);
	save("lamp_quiet.png", &quiet);
	let (a, b) = (error(&quiet, &truth), error(&noisy, &truth));
	eprintln!("lamp: quiet {a:.4}, noisy {b:.4}");
	assert!(a < b * 0.45, "quiet {a:.4}, noisy {b:.4}");
}

#[test]
#[ignore = "a measurement"]
fn how_long_it_takes() {
	let (d, _) = room();
	let mut t = tracer().lock().unwrap_or_else(|e| e.into_inner());
	let gpu = t.gpu.clone();
	let (mut f, (w, h)) = (Steady::new(&gpu), (640, 360));
	let mut spent = [0.0; 3];
	for k in 0..60u64 {
		let a = std::time::Instant::now();
		let mut s = t.start(&d, Job { width: w, height: h, samples: 1, final_quality: false, batch: 1, slices: 1, guide: true, ..Job::of(&d, 1.0) }).unwrap();
		gpu.wait(None).unwrap();
		let b = std::time::Instant::now();
		t.run(&mut s, &|| false).unwrap();
		gpu.wait(None).unwrap();
		let c = std::time::Instant::now();
		f.show(&t, &s, &s.scene.camera.unwrap(), k + 1, false).unwrap();
		gpu.wait(None).unwrap();
		if k >= 10 {
			for (s, x) in spent.iter_mut().zip([b - a, c - b, c.elapsed()]) {
				*s += x.as_secs_f64() * 1e3 / 50.0;
			}
		}
	}
	eprintln!("{w} x {h}: start {:.2} ms, trace {:.2} ms, quiet {:.2} ms", spent[0], spent[1], spent[2]);
}
