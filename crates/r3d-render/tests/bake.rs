//! Light baked from places on a surface, against what the camera sees of the same surface.
mod common;
use common::*;
use r3d_render::bake::{Order, light};
use r3d_render::{Ray, Rays};
use std::sync::Arc;

/// A coloured floor under a ball, in white light from everywhere.
fn table() -> (Document, Id<Object>) {
	let mut doc = Document::new();
	let a = material(&mut doc, "bsdf_diffuse", &[("Color", Value::from([0.8f32, 0.4, 0.2, 1.0]))]);
	let floor = place(&mut doc, prim::plane(20.0), a, Mat4::IDENTITY);
	place(&mut doc, prim::uv_sphere(1.0, 64, 32), a, Mat4::from_translation(Vec3::new(1.0, 0.0, 1.0)));
	world(&mut doc, Vec3::ONE);
	(doc, floor)
}
fn bake(doc: &Document, rays: Rays, passes: &str) -> Layers {
	let mut t = tracer().lock().unwrap_or_else(|e| e.into_inner());
	let n = rays.list.len() as u32;
	light(&mut t, doc, &Order { rays: Arc::new(rays), width: n / 4, height: 4, frame: 1.0, samples: 256, passes: vec![passes.into()] }, &|| false).unwrap()
}
/// 16 rows of the same place are averaged.
fn over(at: &[Vec3], above: f32) -> Vec<Ray> {
	(0..4).flat_map(|_| at.iter().flat_map(|p| [Ray::onto(*p, Vec3::Z, above, Vec3::X * 0.01, Vec3::NEG_Y * 0.01); 4])).collect()
}
fn mean(v: &[f32], of: usize, k: usize) -> Vec3 {
	(0..4).flat_map(|r| (0..4).map(move |c| (r * of * 4 + k * 4 + c) * 3)).map(|i| Vec3::from_slice(&v[i..])).sum::<Vec3>() / 16.0
}

#[test]
fn light_on_a_floor() {
	let (doc, floor) = table();
	let places = [Vec3::new(-6.0, 0.0, 0.0), Vec3::new(1.0, 0.6, 0.0), Vec3::new(40.0, 0.0, 0.0)];
	let mut list = over(&places, 0.01);
	list[3] = Ray::default();
	let near = bake(&doc, Rays { list, reach: 0.02, ..Default::default() }, "diffuse ao");
	let open = mean(&near.color, 3, 0) * 16.0 / 15.0;
	assert!((open - Vec3::new(0.8, 0.4, 0.2)).length() < 0.03, "{open}");
	assert_eq!((near.alpha[0], near.alpha[3], near.alpha[8]), (1.0, 0.0, 0.0), "an empty ray and a place beside the floor find nothing");
	let below = mean(&near.color, 3, 1);
	assert!(below.z < 0.5 * open.z && below.x < 0.75 * open.x, "under the ball {below}");
	let get = |n: &str| &near.more.iter().find(|p| p.name == n).unwrap().data;
	let parts = (mean(get("Diffuse Direct"), 3, 1) + mean(get("Diffuse Indirect"), 3, 1)) * if near.more.iter().any(|p| p.name == "Diffuse Color") { mean(get("Diffuse Color"), 3, 1) } else { Vec3::ONE };
	assert!((parts - below).length() < 0.02, "{parts} instead of {below}");
	// from high above, through the ball: only the floor counts
	let far = bake(&doc, Rays { list: over(&places, 5.0), reach: 6.0, only: vec![floor], ..Default::default() }, "");
	let same = mean(&far.color, 3, 1);
	assert!((same - below).length() < 0.02, "{same} instead of {below}");
}

#[test]
fn shadows_alone() {
	let (mut doc, floor) = table();
	world(&mut doc, Vec3::ZERO);
	let sun = doc.add(Light { kind: LightKind::Sun, power: 3.0, angle: 0.0, ..Default::default() });
	doc.spawn(Object::new("Sun", Some(sun.into())), None);
	let l = bake(&doc, Rays { list: over(&[Vec3::new(-6.0, 0.0, 0.0), Vec3::new(1.0, 0.1, 0.0)], 0.01), reach: 0.02, only: vec![floor], shadow: true }, "");
	assert!(l.alpha[0] < 1e-3 && l.alpha[4] > 0.999, "{:?}", l.alpha);
}
