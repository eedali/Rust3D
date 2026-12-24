#![allow(dead_code)]
use r3d_core::*;
use serde_json::{Value as Json, json};
use std::sync::Arc;

pub fn session() -> Session {
	r3d_rig::init();
	let mut r = Registry::default();
	commands::register(&mut r);
	r3d_rig::register(&mut r);
	Session::new(Arc::new(r))
}
/// Run a command that has to work.
pub fn run(s: &mut Session, id: &str, p: Json) -> Json {
	match s.run(id, p.clone()) {
		Ok(j) => j,
		Err(e) => panic!("{id} {p}: {e:#}"),
	}
}
pub fn fails(s: &mut Session, id: &str, p: Json) -> String {
	format!("{:#}", s.run(id, p).expect_err("this should not work"))
}
pub fn num(s: &mut Session, path: &str, frame: f64) -> f64 {
	let j = run(s, "anim.evaluate", json!({ "paths": [path], "from": frame }));
	j["values"][path][0].as_f64().unwrap_or_else(|| panic!("{j}"))
}
pub fn near(a: f64, b: f64, t: f64) {
	assert!((a - b).abs() <= t, "{a} is not {b}");
}
/// Every curve sorted, with one key per frame.
pub fn sound(s: &Session) {
	for (_, a) in s.doc.actions.iter() {
		for c in &a.curves {
			assert!(c.keys.windows(2).all(|w| w[1].frame - w[0].frame > 1e-3), "{}: {:?}", c.path, c.keys.iter().map(|k| k.frame).collect::<Vec<_>>());
			assert!(c.keys.iter().all(|k| k.value.is_finite()));
		}
	}
}
/// Bones have their own names, parents that exist, and sit on their parents' tails when they say so.
pub fn healthy(s: &Session) {
	for (_, a) in s.doc.armatures.iter() {
		for (i, b) in a.bones.iter().enumerate() {
			assert!(a.bones.iter().skip(i + 1).all(|c| c.name != b.name), "two bones '{}'", b.name);
			assert!(b.parent.is_empty() || a.bone(&b.parent).is_some(), "'{}' has no parent '{}'", b.name, b.parent);
			assert!(b.length() > 1e-6 && b.roll.is_finite());
			if b.connected {
				assert_eq!(a.bone(&b.parent).unwrap().tail, b.head, "{}", b.name);
			}
		}
	}
}
pub fn arm<'a>(s: &'a Session, object: &str) -> &'a Armature {
	s.doc.armatures.get(s.doc.objects.get(s.doc.find(object).unwrap()).unwrap().data_id().unwrap()).unwrap()
}
pub fn close(a: glam::Vec3, b: [f32; 3], t: f32) {
	assert!(a.distance(b.into()) <= t, "{a} is not {b:?}");
}
/// Shoulder, elbow and hand on both sides of a spine.
pub fn body(s: &mut Session) {
	run(s, "armature.create", json!({ "name": "Rig", "symmetrize": true, "bones": [
		{ "name": "hips", "head": [0, 0, 1], "tail": [0, 0, 1.2] },
		{ "name": "spine", "parent": "hips", "tail": [0, 0, 1.6] },
		{ "name": "arm.L", "parent": "spine", "head": [0.2, 0, 1.5], "tail": [0.5, 0.02, 1.5] },
		{ "name": "fore.L", "parent": "arm.L", "tail": [0.8, 0, 1.5] },
		{ "name": "hand.L", "parent": "fore.L", "tail": [0.95, 0, 1.5] },
	] }));
}
/// A closed tube along X, from `a` to `b`, in a mesh object.
pub fn sleeve(s: &mut Session, name: &str, a: f32, b: f32, z: f32, r: f32, rings: u32) {
	let n = 12u32;
	let mut p = Vec::new();
	let mut f: Vec<Vec<u32>> = Vec::new();
	for j in 0..=rings {
		for i in 0..n {
			let t = std::f32::consts::TAU * i as f32 / n as f32;
			p.push(glam::Vec3::new(a + (b - a) * j as f32 / rings as f32, r * t.cos(), z + r * t.sin()));
		}
	}
	for j in 0..rings {
		for i in 0..n {
			let k = (i + 1) % n;
			f.push(vec![j * n + i, j * n + k, (j + 1) * n + k, (j + 1) * n + i]);
		}
	}
	f.push((0..n).rev().collect());
	f.push((0..n).map(|i| rings * n + i).collect());
	let m = s.doc.meshes.add(Mesh::from_faces(name, p, &f));
	let o = s.doc.spawn(Object::new(name, Some(m.into())), None);
	s.doc.select_only(&[o]);
}
pub fn mesh<'a>(s: &'a Session, name: &str) -> &'a Mesh {
	s.doc.meshes.get(s.doc.objects.get(s.doc.find(name).unwrap()).unwrap().data_id().unwrap()).unwrap()
}
/// Vertices of an object as they are shown, in world space.
pub fn shown(s: &Session, name: &str) -> Vec<glam::Vec3> {
	let (w, o) = (r3d_eval::World::new(&s.doc), s.doc.find::<Object>(name).unwrap());
	let g = r3d_eval::Evaluator::new().geometry(&s.doc, &w, o, &r3d_eval::Options { time: 0.0, render: false, aspect: 1.0, camera: Id::NONE }).unwrap();
	let m = g.mesh.as_ref().unwrap();
	m.check().unwrap();
	m.positions.iter().map(|p| w.matrix(o).transform_point3(*p)).collect()
}
