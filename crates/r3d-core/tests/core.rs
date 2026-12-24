use r3d_core::glam::{Mat4, Vec2, Vec3};
use r3d_core::*;
use serde_json::json;
use std::sync::Arc;

fn session() -> Session {
	let mut r = Registry::default();
	commands::register(&mut r);
	Session::new(Arc::new(r))
}
fn cube() -> Mesh {
	let p = (0..8).map(|i| Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2 & 1) as f32) * 2.0 - 1.0).collect();
	Mesh::from_faces("Cube", p, &[[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]])
}
fn with_cube() -> (Session, Id<Object>) {
	let mut s = session();
	let m = s.doc.add(cube());
	let o = s.doc.spawn(Object::new("Cube", Some(m.into())), None);
	s.doc.select_only(&[o]);
	(s, o)
}

#[test]
fn mesh_topology() {
	let m = cube();
	m.check().unwrap();
	assert_eq!((m.verts(), m.edges.len(), m.faces(), m.corners(), m.triangles()), (8, 12, 6, 24, 12));
	for f in 0..6 {
		let c = m.face_verts(f).iter().map(|&v| m.positions[v as usize]).sum::<Vec3>() / 4.0;
		assert!(m.face_normal(f).dot(c) > 0.99, "face {f} looks inwards");
	}
	// flipping twice is the identity as a face loop
	let mut g = m.clone();
	commands::flip_faces(&mut g);
	g.check().unwrap();
	assert!((0..6).all(|f| g.face_normal(f).dot(m.face_normal(f)) < -0.99));
	for c in 0..24 {
		let f = c / 4;
		let n = f * 4 + (c + 1) % 4;
		let e = g.edges[g.corner_edges[c] as usize];
		let mut have = [g.corner_verts[c], g.corner_verts[n]];
		have.sort();
		assert_eq!(e, have);
	}
}

#[test]
fn ear_clipping_keeps_area() {
	// a comb: many concave corners
	let mut p = vec![Vec2::new(0.0, 0.0), Vec2::new(10.0, 0.0)];
	for i in (0..10).rev() {
		p.push(Vec2::new(i as f32 + 0.6, 5.0));
		p.push(Vec2::new(i as f32 + 0.3, 1.0));
	}
	let area = |t: &[Vec2]| t.iter().zip(t.iter().cycle().skip(1)).map(|(a, b)| a.perp_dot(*b)).sum::<f32>() * 0.5;
	let m = Mesh::from_faces("comb", p.iter().map(|q| Vec3::new(1.0, q.x, q.y)).collect(), &[(0..p.len() as u32).collect::<Vec<_>>()]);
	let mut sum = 0.0;
	m.triangulate(|_, t| {
		let q: Vec<_> = t.iter().map(|&c| p[c as usize]).collect();
		let a = area(&q);
		assert!(a >= -1e-6, "a triangle is turned around");
		sum += a;
	});
	assert!((sum - area(&p)).abs() < 1e-3, "{sum} != {}", area(&p));
}

#[test]
fn euler_round_trips() {
	use RotationMode::*;
	for m in [Xyz, Xzy, Yxz, Yzx, Zxy, Zyx] {
		for i in 0..200 {
			let f = i as f32;
			let e = Vec3::new((f * 0.37).sin() * 3.0, (f * 0.71).cos() * 1.4, (f * 1.13).sin() * 3.0);
			let r = euler_mat(e, m);
			let b = euler_mat(mat_euler(r, m), m);
			assert!((r - b).to_cols_array().iter().all(|x| x.abs() < 1e-3), "{m:?} {e}");
		}
	}
	let mut o = Object { rotation_euler: Vec3::new(0.0, 0.0, 7.0), scale: Vec3::new(1.0, 2.0, 3.0), location: Vec3::new(4.0, 5.0, 6.0), ..Default::default() };
	let b = o.basis();
	o.set_basis(b);
	assert!((o.rotation_euler.z - 7.0).abs() < 1e-3, "turns are kept: {}", o.rotation_euler);
	assert!(o.basis().abs_diff_eq(b, 1e-4));
	let mirrored = Mat4::from_scale(Vec3::new(1.0, -1.0, 1.0));
	o.set_basis(mirrored);
	assert!(o.basis().abs_diff_eq(mirrored, 1e-5), "mirrored transforms survive");
}

#[test]
fn properties_by_path() {
	let (mut s, _) = with_cube();
	let mut set = |p: &str, v: serde_json::Value| s.run("prop.set", json!({ "path": p, "value": v }));
	set("objects/Cube/location/1", json!(3.5)).unwrap();
	set("objects/Cube/scale", json!([1, 2, 3])).unwrap();
	set("scene/render/samples", json!(64)).unwrap();
	set("scene/grade/view", json!("film")).unwrap();
	assert!(set("scene/grade/view", json!("kodak")).is_err());
	assert!(set("objects/Cube/nothing", json!(1)).is_err());
	assert!(set("objects/Ghost/location/1", json!(1)).is_err());
	set("objects/Cube/props/tag", json!("hero")).unwrap();
	s.run("material.assign", json!({ "material": "Steel" })).unwrap();
	assert_eq!(s.doc.get_json("objects/Cube/data/materials/0/name").unwrap(), json!("Steel"));
	assert_eq!(s.doc.get_json("objects/Cube/data/materials").unwrap(), json!(["materials/Steel"]));
	assert_eq!(s.doc.get_json("objects/Cube/location").unwrap(), json!([0.0, 3.5, 0.0]));
	assert_eq!(s.doc.get_json("objects/Cube/props/tag").unwrap(), json!("hero"));
	assert_eq!(s.doc.active_scene().render.samples, 64);
	let d = s.run("prop.describe", json!({ "path": "scene/render" })).unwrap();
	assert!(d.as_array().unwrap().iter().any(|f| f["name"] == "samples" && f["min"] == 1.0 && f["desc"].as_str().unwrap().contains("Samples")), "{d}");
	// references by name
	s.run("object.add_camera", json!({ "name": "Cam", "location": [0, -5, 0], "look_at": [0, 0, 0] })).unwrap();
	s.run("prop.set", json!({ "path": "scene/camera", "value": "objects/Cube" })).unwrap();
	assert_eq!(s.doc.get_json("scene/camera").unwrap(), json!("objects/Cube"));
	s.run("prop.set", json!({ "path": "scene/camera", "value": "Cam" })).unwrap();
	assert_eq!(s.doc.get_json("scene/camera").unwrap(), json!("objects/Cam"));
	let w = s.doc.world_matrix(s.doc.find("Cam").unwrap());
	assert!((w.transform_vector3(-Vec3::Z) - Vec3::Y).length() < 1e-5, "look_at aims the camera");
}

#[test]
fn undo_redo_and_failure() {
	let (mut s, o) = with_cube();
	for i in 1..=5 {
		s.run("prop.set", json!({ "path": "objects/Cube/location/0", "value": i })).unwrap();
	}
	let x = |s: &Session| s.doc.objects.get(o).unwrap().location.x;
	assert_eq!(x(&s), 5.0);
	s.run("edit.undo", json!({})).unwrap();
	s.run("edit.undo", json!({})).unwrap();
	assert_eq!(x(&s), 3.0);
	s.run("edit.redo", json!({})).unwrap();
	assert_eq!(x(&s), 4.0);
	// a failing batch leaves everything as it was, and no undo step
	let n = s.history().0.len();
	let b = s.batch("two", vec![("prop.set".into(), json!({ "path": "objects/Cube/location/0", "value": 99 })), ("prop.set".into(), json!({ "path": "objects/Nope/x", "value": 1 }))]);
	assert!(b.is_err());
	assert_eq!((x(&s), s.history().0.len()), (4.0, n));
	s.batch("two", vec![("prop.set".into(), json!({ "path": "objects/Cube/location/0", "value": 7 })), ("object.delete".into(), json!({}))]).unwrap();
	assert!(s.doc.objects.get(o).is_none());
	s.run("edit.undo", json!({})).unwrap();
	assert_eq!(x(&s), 4.0);
	// queries never make steps
	let n = s.history().0.len();
	s.run("scene.query", json!({ "details": true })).unwrap();
	s.run("scene.set_frame", json!({ "frame": 12 })).unwrap();
	assert_eq!(s.history().0.len(), n);
	assert!(s.run("prop.sett", json!({})).unwrap_err().to_string().contains("no command"));
}

#[test]
fn undo_shares_memory() {
	let (mut s, _) = with_cube();
	let m = s.doc.meshes.iter().next().unwrap().0;
	let k = s.doc.meshes.get(m).unwrap().positions.key();
	s.run("prop.set", json!({ "path": "objects/Cube/location/0", "value": 1 })).unwrap();
	s.run("prop.set", json!({ "path": "meshes/Cube/active_uv", "value": "x" })).unwrap();
	assert_eq!(s.doc.meshes.get(m).unwrap().positions.key(), k, "moving an object must not copy its mesh");
}

#[test]
fn files_round_trip() {
	let (mut s, _) = with_cube();
	s.run("object.duplicate", json!({ "linked": true, "translate": [3, 0, 0] })).unwrap();
	s.run("object.duplicate", json!({ "translate": [0, 3, 0] })).unwrap();
	s.run("object.add_light", json!({ "kind": "card", "size": [2, 1], "location": [0, 0, 5], "look_at": [0, 0, 0] })).unwrap();
	s.run("material.assign", json!({ "objects": ["Cube"], "material": "Gold / 18k" })).unwrap();
	s.doc.meshes.get_mut(Id::new(0)).unwrap().set_attr(attr::UV, Domain::Corner, AttrData::Vec2((0..24).map(|i| Vec2::splat(i as f32 / 7.0)).collect()));
	// many keys go into shared blocks of the file, few stay readable
	for n in [3, 100, 3_000] {
		let keys = (0..n).map(|i| Keyframe { frame: i as f64, value: (i as f64 * 0.1).sin(), interp: Interp::ALL[i % 3], ..Default::default() }).collect();
		s.doc.add(Action { name: format!("A{n}"), curves: vec![FCurve { path: "location/0".into(), keys, ..Default::default() }], ..Default::default() });
	}
	let dir = std::env::temp_dir().join(format!("r3d-core-{}", std::process::id()));
	let p = dir.join("a.r3d");
	s.run("file.save", json!({ "path": p })).unwrap();
	assert!(!s.dirty());
	let want = file::to_json(&s.doc).unwrap();
	let mut t = session();
	t.run("file.open", json!({ "path": p })).unwrap();
	assert_eq!(file::to_json(&t.doc).unwrap(), want);
	assert_eq!(file::to_json(&file::from_json(want.clone()).unwrap()).unwrap(), want);
	assert!(t.doc.get_json("materials/Gold ~1 18k/name").or(t.doc.get_json(&t.doc.path_of(DataRef { kind: DataKind::Material, idx: 0 }))).is_ok());
	// merging two projects keeps references inside the merged part
	t.run("file.append", json!({ "path": p })).unwrap();
	assert_eq!(t.doc.objects.len(), 2 * s.doc.objects.len());
	for (_, o) in t.doc.objects.iter() {
		assert!(t.doc.block(o.data.unwrap()).is_some());
	}
	let b = std::fs::read(&p).unwrap();
	assert!(file::from_bytes(&b[..b.len() / 2]).is_err(), "a cut file is an error, not a crash");
	let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn parenting_and_deleting() {
	let (mut s, o) = with_cube();
	s.run("object.add_empty", json!({ "name": "Rig", "location": [1, 2, 3] })).unwrap();
	s.run("prop.set", json!({ "path": "objects/Rig/rotation_euler", "value": [0.3, 0.2, 0.9] })).unwrap();
	s.run("prop.set", json!({ "path": "objects/Cube/location", "value": [5, 0, 0] })).unwrap();
	let w = s.doc.world_matrix(o);
	s.run("object.parent", json!({ "objects": ["Cube"], "parent": "Rig" })).unwrap();
	assert!(s.doc.world_matrix(o).abs_diff_eq(w, 1e-4));
	assert!(s.run("object.parent", json!({ "objects": ["Rig"], "parent": "Cube" })).is_err(), "no loops");
	s.run("object.transform", json!({ "objects": ["Rig"], "translate": [0, 0, 10] })).unwrap();
	assert!((s.doc.world_matrix(o).w_axis.z - w.w_axis.z - 10.0).abs() < 1e-3);
	let w = s.doc.world_matrix(o);
	s.run("object.delete", json!({ "objects": ["Rig"] })).unwrap();
	assert!(s.doc.world_matrix(o).abs_diff_eq(w, 1e-4));
	s.run("object.apply_transform", json!({ "objects": ["Cube"] })).unwrap();
	assert!(s.doc.world_matrix(o).abs_diff_eq(Mat4::IDENTITY, 1e-5));
	let p = s.doc.meshes.iter().next().unwrap().1.positions[0];
	assert!((p - w.transform_point3(Vec3::splat(-1.0))).length() < 1e-4);
	assert_eq!(s.run("data.purge", json!({})).unwrap()["deleted"], 0);
	s.run("object.delete", json!({ "objects": ["Cube"] })).unwrap();
	assert_eq!(s.run("data.purge", json!({})).unwrap()["deleted"], 1);
}

#[test]
fn copy_paste_and_names() {
	let (mut s, _) = with_cube();
	s.run("object.copy", json!({})).unwrap();
	s.run("object.paste", json!({})).unwrap();
	s.run("object.paste", json!({})).unwrap();
	assert_eq!(s.doc.names(DataKind::Object), ["Cube", "Cube.001", "Cube.002"]);
	assert_eq!(s.run("data.rename", json!({ "target": "objects/Cube.002", "name": "Cube" })).unwrap()["name"], "Cube.002");
	assert_eq!(s.run("data.rename", json!({ "target": "objects/Cube.002", "name": "Ball" })).unwrap()["name"], "Ball");
	assert!(s.doc.find::<Object>("Cube.002").is_none() && s.doc.find::<Object>("Ball").is_some());
	assert_eq!(s.run("scene.query", json!({ "objects": ["cu*"] })).unwrap()["count"], 2);
}

/// Every command has a description and a schema with a type: agents depend on both.
#[test]
fn commands_document_themselves() {
	let s = session();
	for c in s.reg.iter() {
		assert!(c.doc.len() > 8 && !c.label.is_empty(), "{} has no description", c.id);
		assert_eq!(c.schema["type"], "object", "{}", c.id);
	}
}
#[test]
fn renaming_keeps_paths() {
	let mut s = session();
	for n in ["Rig", "Cube", "Rigging"] {
		s.run("object.add_empty", json!({ "name": n })).unwrap();
	}
	let id = |s: &Session, n: &str| s.doc.find::<Object>(n).unwrap();
	let (rig, cube) = (id(&s, "Rig"), id(&s, "Cube"));
	let mut a = Action::default();
	a.curves.push(FCurve { path: "constraints/Look/influence".into(), ..Default::default() });
	let a = s.doc.add(a);
	let var = |kind: &str, path: &str| DriverVar { name: "v".into(), kind: kind.into(), path: path.into(), ..Default::default() };
	let o = s.doc.objects.get_mut(rig).unwrap();
	o.anim.action = a;
	o.constraints = ["Look", "Other"].map(|n| Constraint { name: n.into(), ..Default::default() }).into();
	let vars = vec![var("", "objects/Rig/location/0"), var("transform", "Rig/pose/Hand"), var("", "objects/Rigging/location/0"), var("property", "objects/Rig/constraints/Look/influence")];
	s.doc.objects.get_mut(cube).unwrap().anim.drivers.push(Driver { path: "scale/0".into(), expression: "v".into(), vars, ..Default::default() });
	let paths = |s: &Session| s.doc.objects.get(cube).unwrap().anim.drivers[0].vars.iter().map(|v| v.path.clone()).collect::<Vec<_>>();
	s.run("data.rename", json!({ "target": "objects/Rig", "name": "Body/1" })).unwrap();
	assert_eq!(paths(&s), ["objects/Body%2F1/location/0", "Body%2F1/pose/Hand", "objects/Rigging/location/0", "objects/Body%2F1/constraints/Look/influence"]);
	s.run("prop.set", json!({ "path": "objects/Body%2F1/constraints/0/name", "value": "Aim" })).unwrap();
	assert_eq!(paths(&s)[3], "objects/Body%2F1/constraints/Aim/influence");
	assert_eq!(s.doc.actions.get(a).unwrap().curves[0].path, "constraints/Aim/influence");
	s.run("prop.set", json!({ "path": "objects/Body%2F1/constraints/Aim/name", "value": "Other" })).unwrap();
	assert_eq!(s.doc.objects.get(rig).unwrap().constraints[0].name, "Other.001", "two of the same name could not be told apart");
	for _ in 0..3 {
		s.undo();
	}
	assert_eq!(paths(&s)[..2], ["objects/Rig/location/0", "Rig/pose/Hand"], "one step with the renaming");
}

/// After a crash the newest automatic save comes back as unsaved work on its own file, with pictures beside that file.
#[test]
fn automatic_saves_come_back() {
	let dir = std::env::temp_dir().join(format!("r3d-core-recover-{}", std::process::id()));
	let (keep, work) = (dir.join("autosave"), dir.join("work"));
	std::fs::create_dir_all(&work).unwrap();
	let (mut s, o) = with_cube();
	s.set_autosave(Some(keep.clone()));
	let file = work.join("scene.r3d");
	s.save(&file).unwrap();
	s.doc.objects.get_mut(o).unwrap().location = Vec3::X;
	s.write_autosave(&keep).unwrap();
	// a second program, with a scene that was never saved
	std::fs::write(keep.join("notes.txt"), "not ours").unwrap();
	for i in 0..30 {
		std::fs::copy(&file, keep.join(format!("old-{i}.r3d"))).unwrap();
		let f = std::fs::File::options().write(true).open(keep.join(format!("old-{i}.r3d"))).unwrap();
		f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(1000 + i)).unwrap();
	}
	let first = s.write_autosave(&keep).unwrap();
	assert_eq!(s.autosaves().len(), 20);
	assert!(keep.join("notes.txt").exists());
	let mut t = session();
	t.set_autosave(Some(keep.clone()));
	let list = t.run("file.recover", json!({ "list": true })).unwrap();
	assert_eq!(list["saves"][0]["path"], json!(first.display().to_string()));
	t.run("file.recover", json!({})).unwrap();
	assert_eq!(t.path.as_deref(), Some(file.as_path()));
	assert_eq!(t.doc.dir.as_deref(), Some(work.as_path()));
	assert!(t.dirty());
	assert_eq!(t.doc.objects.get(t.doc.find("Cube").unwrap()).unwrap().location, Vec3::X);
	t.run("file.save", json!({})).unwrap();
	assert!(!t.dirty());
	std::fs::remove_dir_all(&dir).unwrap();
}
#[test]
fn what_is_scaled_to_nothing_can_still_be_edited() {
	use r3d_core::glam::Quat;
	let turn = Mat4::from_rotation_translation(Quat::from_rotation_x(0.4), Vec3::new(1.0, 2.0, 3.0));
	for s in [[0.0, 1.0, 2.0], [0.0, 0.0, -1.0], [0.0; 3], [1.0, -2.0, 0.5]] {
		let m = turn * Mat4::from_scale(s.into());
		let k = invertible(m);
		assert!((k.inverse() * k).abs_diff_eq(Mat4::IDENTITY, 1e-5), "{s:?}");
		assert_eq!(k == m, s[0] != 0.0, "{s:?}");
	}
}
