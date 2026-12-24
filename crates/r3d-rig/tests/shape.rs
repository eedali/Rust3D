//! Shape keys.
mod common;
use common::*;
use glam::Vec3;
use r3d_core::*;
use serde_json::json;

/// Change a key by a function of the vertex.
fn sculpt(s: &mut Session, key: &str, f: impl Fn(Vec3) -> Vec3) {
	let id = s.doc.objects.get(s.doc.find("Face").unwrap()).unwrap().data_id::<Mesh>().unwrap();
	let k = s.doc.meshes.get_mut(id).unwrap().shape_keys.iter_mut().find(|k| k.name == key).unwrap();
	k.positions.make_mut().iter_mut().for_each(|p| *p = f(*p));
}
fn face() -> Session {
	let mut s = session();
	sleeve(&mut s, "Face", -1.0, 1.0, 0.0, 0.5, 20);
	run(&mut s, "shape_key.add", json!({ "name": "Smile.L" }));
	sculpt(&mut s, "Smile.L", |p| if p.x > 0.3 { p + Vec3::new(0.1, 0.0, 0.2) } else { p });
	s
}
fn same(a: &[Vec3], b: &[Vec3], t: f32) {
	assert_eq!(a.len(), b.len());
	a.iter().zip(b).for_each(|(a, b)| assert!(a.distance(*b) < t, "{a} is not {b}"));
}
#[test]
fn keys_mix_mirror_and_apply() {
	let mut s = face();
	let base = mesh(&s, "Face").positions.clone();
	same(&shown(&s, "Face"), &base, 1e-6);
	run(&mut s, "shape_key.set", json!({ "name": "Smile.L", "value": 0.5 }));
	let half: Vec<Vec3> = base.iter().map(|p| if p.x > 0.3 { *p + Vec3::new(0.05, 0.0, 0.1) } else { *p }).collect();
	same(&shown(&s, "Face"), &half, 1e-6);
	let r = run(&mut s, "shape_key.mirror", json!({ "name": "Smile.L", "copy": true }));
	assert_eq!((r["name"].as_str(), r["without_image"].as_u64()), (Some("Smile.R"), Some(0)));
	let both: Vec<Vec3> = base.iter().map(|p| if p.x.abs() > 0.3 { *p + Vec3::new(0.05 * p.x.signum(), 0.0, 0.1) } else { *p }).collect();
	same(&shown(&s, "Face"), &both, 1e-6);
	run(&mut s, "shape_key.add", json!({ "name": "Both", "from_mix": true }));
	run(&mut s, "shape_key.split", json!({ "name": "Both", "blend": 0.5 }));
	run(&mut s, "shape_key.clear", json!({}));
	same(&shown(&s, "Face"), &base, 1e-6);
	// the halves add up to the whole
	run(&mut s, "shape_key.set", json!({ "name": "Both.L", "value": 1 }));
	run(&mut s, "shape_key.set", json!({ "name": "Both.R", "value": 1 }));
	same(&shown(&s, "Face"), &both, 1e-5);
	run(&mut s, "shape_key.remove", json!({ "names": ["Smile.*"] }));
	run(&mut s, "shape_key.apply", json!({}));
	assert!(mesh(&s, "Face").shape_keys.is_empty());
	same(&mesh(&s, "Face").positions, &both, 1e-5);
	assert!(fails(&mut s, "shape_key.set", json!({ "value": 1 })).contains("no shape keys yet"));
}
#[test]
fn names_drivers_and_time() {
	let mut s = face();
	run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Face/data/shape_keys/Smile.L/value"], "frame": 1, "value": 0 }));
	run(&mut s, "object.add_empty", json!({ "name": "E" }));
	let m = s.doc.path_of(s.doc.objects.get(s.doc.find("Face").unwrap()).unwrap().data.unwrap());
	run(&mut s, "driver.add", json!({ "path": "objects/E/location/0", "from": format!("{m}/shape_keys/Smile.L/value") }));
	run(&mut s, "object.set_active", json!({ "objects": ["Face"] }));
	run(&mut s, "shape_key.set", json!({ "name": "Smile.L", "rename": "Grin" }));
	let id = s.doc.objects.get(s.doc.find("Face").unwrap()).unwrap().data_id::<Mesh>().unwrap();
	let a = s.doc.meshes.get(id).unwrap().anim.action;
	assert_eq!(s.doc.actions.get(a).unwrap().curves[0].path, "shape_keys/Grin/value");
	assert!(s.doc.objects.get(s.doc.find("E").unwrap()).unwrap().anim.drivers[0].vars[0].path.ends_with("shape_keys/Grin/value"));
	run(&mut s, "shape_key.add", json!({ "name": "Open" }));
	sculpt(&mut s, "Open", |p| p * 2.0);
	assert!(fails(&mut s, "shape_key.set", json!({ "name": "Grin", "relative_to": "Grin" })).contains("itself"));
	assert!(fails(&mut s, "shape_key.set", json!({ "name": "Gri" })).contains("Grin"));
	// blend, then propagate a part
	run(&mut s, "shape_key.blend_from", json!({ "name": "Grin", "from": "Open", "factor": 0.5 }));
	let base = mesh(&s, "Face").positions.clone();
	let i = (0..base.len()).find(|i| base[*i].x < 0.0).unwrap();
	close(mesh(&s, "Face").shape_keys[1].positions[i], (base[i] * 1.5).to_array(), 1e-5);
	run(&mut s, "shape_key.reset", json!({ "name": "Grin" }));
	// one after the other
	run(&mut s, "shape_key.move", json!({ "name": "Open", "by": -1 }));
	run(&mut s, "shape_key.absolute", json!({ "spacing": 10, "start": 1 }));
	run(&mut s, "scene.set_frame", json!({ "frame": 6 }));
	close(shown(&s, "Face")[i], (base[i] * 1.5).to_array(), 1e-4);
	run(&mut s, "scene.set_frame", json!({ "frame": 11 }));
	close(shown(&s, "Face")[i], (base[i] * 2.0).to_array(), 1e-4);
	run(&mut s, "shape_key.remove", json!({ "all": true }));
	mesh(&s, "Face").check().unwrap();
	assert!(s.doc.actions.get(a).unwrap().curves.iter().all(|c| !c.path.starts_with("shape_keys")));
}
#[test]
fn shapes_travel_between_meshes() {
	let mut s = face();
	run(&mut s, "shape_key.set", json!({ "name": "Smile.L", "value": 1 }));
	let want = shown(&s, "Face");
	run(&mut s, "shape_key.posed_copy", json!({ "name": "Copy" }));
	run(&mut s, "object.set_active", json!({ "objects": ["Face"] }));
	run(&mut s, "shape_key.remove", json!({ "all": true }));
	run(&mut s, "shape_key.join_shapes", json!({ "objects": ["Copy"] }));
	run(&mut s, "shape_key.set", json!({ "name": "Copy", "value": 1 }));
	same(&shown(&s, "Face"), &want, 1e-5);
	// a mesh with other vertices, somewhere else
	sleeve(&mut s, "Mask", -1.0, 1.0, 0.0, 0.5, 33);
	run(&mut s, "object.transform", json!({ "objects": ["Mask"], "scale": [2, 2, 2] }));
	run(&mut s, "object.transform", json!({ "objects": ["Face"], "scale": [2, 2, 2] }));
	run(&mut s, "shape_key.transfer", json!({ "from": "Face", "objects": ["Mask"] }));
	let m = mesh(&s, "Mask");
	for (p, k) in m.positions.iter().zip(m.shape_keys[1].positions.iter()) {
		if p.x > 0.45 {
			close(*k, (*p + Vec3::new(0.1, 0.0, 0.2)).to_array(), 1e-3);
		}
	}
	assert!(fails(&mut s, "shape_key.join_shapes", json!({ "objects": ["Mask"], "into": "Face" })).contains("vertices"));
}
#[test]
fn a_corrective_key_gives_the_wanted_shape() {
	for preserve in [false, true] {
		let mut s = session();
		body(&mut s);
		sleeve(&mut s, "Sleeve", 0.2, 0.95, 1.5, 0.05, 60);
		run(&mut s, "armature.bind", json!({ "meshes": ["Sleeve"], "armature": "Rig", "preserve_volume": preserve }));
		run(&mut s, "pose.transform", json!({ "armature": "Rig", "bones": ["fore.L"], "rotate": [0, -80, 0] }));
		run(&mut s, "shape_key.posed_copy", json!({ "object": "Sleeve", "name": "Fixed" }));
		same(&shown(&s, "Sleeve"), &shown(&s, "Fixed"), 1e-4);
		// push the elbow out by hand
		let id = s.doc.objects.get(s.doc.find("Fixed").unwrap()).unwrap().data_id::<Mesh>().unwrap();
		let bend = Vec3::new(0.5, 0.0, 1.5);
		s.doc.meshes.get_mut(id).unwrap().positions.make_mut().iter_mut().for_each(|p| if p.distance(bend) < 0.1 { *p += Vec3::new(0.03, 0.0, -0.03) });
		let want = shown(&s, "Fixed");
		run(&mut s, "shape_key.corrective", json!({ "object": "Sleeve", "from": "Fixed", "bone": "fore.L" }));
		same(&shown(&s, "Sleeve"), &want, 2e-4);
		// it fades out with the bend of the arm
		run(&mut s, "pose.clear", json!({ "armature": "Rig", "bones": ["*"] }));
		let f = s.doc.active_scene().frame;
		s.go_to_frame(f);
		assert!(mesh(&s, "Sleeve").shape_keys[1].value.abs() < 1e-4);
		same(&shown(&s, "Sleeve"), &mesh(&s, "Sleeve").positions, 1e-4);
	}
}
