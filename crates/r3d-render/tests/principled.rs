//! The Principled BSDF in a white room against the reference: light sent back by base colour, roughness, index, tints, coat and sheen
//! at several angles. Values of tests/data were measured there.
mod common;
use common::*;
use serde_json::Value as Json;

#[test]
fn sends_back_as_much_as_that_of_cycles() {
	let all: Vec<Json> = serde_json::from_str(include_str!("data/principled.json")).unwrap();
	let mut bad = Vec::new();
	for c in &all {
		let num = |v: &Json| v.as_f64().unwrap() as f32;
		let mut set: Vec<(&str, Value)> = c["set"].as_object().unwrap().iter().map(|(k, v)| (k.as_str(), match v.as_array() { Some(a) => Value::from([num(&a[0]), num(&a[1]), num(&a[2]), 1.0]), None => num(v).into() })).collect();
		if !set.iter().any(|s| s.0 == "IOR") {
			set.push(("IOR", 1.5.into()));
		}
		for a in c["at"].as_array().unwrap() {
			let mut doc = Document::new();
			let m = material(&mut doc, "bsdf_principled", &set);
			let t = &mut doc.materials.get_mut(m).unwrap().nodes;
			let n = t.nodes.iter_mut().find(|n| n.kind == "bsdf_principled").unwrap();
			n.params.insert("fresnel".into(), "exact".into());
			n.params.insert("sheen_model".into(), "microfiber".into());
			place(&mut doc, prim::plane(1.0), m, Mat4::from_rotation_x(num(&a[0]).to_radians()) * Mat4::from_scale(Vec3::splat(20.0)));
			camera(&mut doc, Vec3::Z * 50.0, Vec3::ZERO, 50.0);
			let cam = doc.objects.get(doc.active_scene().camera).unwrap().data_id::<Camera>().unwrap();
			let cam = doc.cameras.get_mut(cam).unwrap();
			(cam.kind, cam.ortho_scale) = (CameraKind::Orthographic, 1.0);
			world(&mut doc, Vec3::ONE);
			let got = mean(&render(&doc, 24, 24, 256).color, 24, 0..24, 0..24);
			let want = Vec3::new(num(&a[1][0]), num(&a[1][1]), num(&a[1][2]));
			if !got.abs_diff_eq(want, 0.0015 + want.max_element() * 0.005) {
				bad.push(format!("{} at {}: {got} instead of {want}", c["set"], a[0]));
			}
		}
	}
	assert!(bad.is_empty(), "{} differ\n{}", bad.len(), bad.join("\n"));
}
