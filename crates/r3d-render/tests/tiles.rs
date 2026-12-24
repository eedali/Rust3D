//! Pictures larger than the card can hold are traced in parts: nobody may see where they meet.
mod common;
use common::*;
use r3d_render::{Event, Output, Request, job};
use std::sync::atomic::AtomicBool;

fn scene() -> Document {
	r3d_nodes::init();
	let mut d = Document::new();
	let red = material(&mut d, "bsdf_principled", &[("Base Color", glam::Vec4::new(0.8, 0.15, 0.1, 1.0).into()), ("Roughness", 0.3.into())]);
	let grey = material(&mut d, "bsdf_diffuse", &[]);
	place(&mut d, prim::plane(20.0), grey, Mat4::IDENTITY);
	for i in 0..7 {
		let a = i as f32 * 0.9;
		place(&mut d, prim::uv_sphere(0.5, 32, 16), red, Mat4::from_translation(Vec3::new(a.cos() * 1.7, a.sin() * 1.7, 0.5)));
	}
	let l = d.add(Light { kind: LightKind::Area, power: 300.0, size_x: 1.0, size_y: 1.0, ..Default::default() });
	let mut o = Object::new("Lamp", Some(l.into()));
	o.set_basis(commands::look_at(Vec3::new(2.0, -3.0, 5.0), Vec3::ZERO));
	d.spawn(o, None);
	camera(&mut d, Vec3::new(0.0, -7.0, 4.0), Vec3::ZERO, 50.0);
	d
}
fn shot(d: &Document, most: u64) -> Vec<u8> {
	let mut t = tracer().lock().unwrap_or_else(|e| e.into_inner());
	t.most = most;
	let got = Mutex::new(None);
	let on = |e: Event| {
		if let Event::Frame(f) = e {
			assert_eq!((f.width, f.height), (400, 300));
			assert!(f.problems.is_empty(), "{:?}", f.problems);
			*got.lock().unwrap() = f.rgb.clone();
		}
	};
	let r = Request { doc: d.clone(), frames: vec![1], size: Some((400, 300)), samples: Some(16), output: Output::Nowhere, keep: true, share: false, root: None, time: None };
	job::render(&mut t, &r, &on, &AtomicBool::new(false)).unwrap();
	t.most = u64::MAX;
	got.into_inner().unwrap().unwrap().to_vec()
}
#[test]
fn parts_meet_without_a_seam() {
	let mut d = scene();
	d.active_scene_mut().render.denoise = false;
	let (one, parts) = (shot(&d, u64::MAX), shot(&d, 200 * 200));
	assert!(one.iter().any(|v| *v > 60), "there is a picture");
	let far = one.iter().zip(&parts).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
	assert!(far <= 1, "without the denoiser they are the same: {far}");
	if r3d_render::denoise::Denoiser::new().is_err() {
		return;
	}
	d.active_scene_mut().render.denoise = true;
	let (one, parts) = (shot(&d, u64::MAX), shot(&d, 200 * 200));
	let mean = one.iter().zip(&parts).map(|(a, b)| a.abs_diff(*b) as f64).sum::<f64>() / one.len() as f64;
	assert!(mean < 0.35, "the denoiser sees beyond the border of a part: {mean}");
	// part of a larger picture that stays black round about
	let r = &mut d.active_scene_mut().render;
	(r.use_region, r.region, r.crop_to_region) = (true, glam::Vec4::new(0.25, 0.25, 0.5, 0.5), false);
	let (one, parts) = (shot(&d, u64::MAX), shot(&d, 100 * 100));
	assert_eq!(&parts[..30], &one[..30]);
	let mean = one.iter().zip(&parts).map(|(a, b)| a.abs_diff(*b) as f64).sum::<f64>() / one.len() as f64;
	assert!(mean < 0.35, "{mean}");
}
