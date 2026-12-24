use r3d_core::glam::Vec3;
use r3d_core::*;
use serde_json::{Value as Json, json};
use std::sync::Arc;

fn session() -> Session {
	let mut r = Registry::default();
	commands::register(&mut r);
	let mut s = Session::new(Arc::new(r));
	let tri = Mesh::from_faces("Tri", vec![Vec3::ZERO, Vec3::X, Vec3::Y], &[[0, 1, 2]]);
	let m = s.doc.add(tri.clone());
	let two = s.doc.add(tri);
	for (n, d, at) in [("A", m, 0.0), ("B", m, 2.0), ("C", two, 4.0)] {
		let o = s.doc.spawn(Object { location: Vec3::new(at, 0.0, 0.0), ..Object::new(n, Some(d.into())) }, None);
		s.doc.select_only(&[o]);
	}
	s
}
fn run(s: &mut Session, id: &str, p: Json) -> Json {
	s.run(id, p.clone()).unwrap_or_else(|e| panic!("{id} {p}: {e:#}"))
}
fn select(s: &mut Session, l: &[&str]) {
	run(s, "object.select", json!({ "objects": l, "action": "set" }));
	let id = s.doc.find::<Object>(l.last().unwrap()).unwrap();
	s.doc.active_scene_mut().active = id;
}
fn chosen(s: &Session) -> Vec<String> {
	let mut l: Vec<String> = s.doc.selected().into_iter().map(|o| s.doc.objects.get(o).unwrap().name.clone()).collect();
	l.sort();
	l
}
fn object<'a>(s: &'a Session, n: &str) -> &'a Object {
	s.doc.objects.get(s.doc.find::<Object>(n).unwrap()).unwrap()
}

#[test]
fn families_and_relatives_are_selected() {
	let mut s = session();
	run(&mut s, "object.parent", json!({ "objects": ["B"], "parent": "A" }));
	run(&mut s, "object.parent", json!({ "objects": ["C"], "parent": "B" }));
	for (by, from, want) in [("children", "A", vec!["B"]), ("children_recursive", "A", vec!["B", "C"]), ("parent", "C", vec!["B"]), ("type", "A", vec!["A", "B", "C"]), ("collection", "A", vec!["A", "B", "C"])] {
		select(&mut s, &[from]);
		run(&mut s, "object.select_grouped", json!({ "by": by }));
		assert_eq!(chosen(&s), want, "{by}");
	}
	select(&mut s, &["A"]);
	run(&mut s, "object.select_linked", json!({ "by": "data" }));
	assert_eq!(chosen(&s), ["A", "B"]);
	select(&mut s, &["B"]);
	run(&mut s, "object.select_hierarchy", json!({ "children": true, "extend": true }));
	assert_eq!(chosen(&s), ["B", "C"]);
	select(&mut s, &["A"]);
	let e = s.run("object.select_hierarchy", json!({})).unwrap_err().to_string();
	assert!(e.contains("parent"), "{e}");
}

#[test]
fn data_is_shared_and_made_single_again() {
	let mut s = session();
	run(&mut s, "material.assign", json!({ "objects": ["A"], "material": "Red" }));
	select(&mut s, &["C", "A"]);
	run(&mut s, "object.link_data", json!({ "what": "data" }));
	assert_eq!(object(&s, "C").data, object(&s, "A").data);
	select(&mut s, &["C"]);
	run(&mut s, "object.single_user", json!({ "materials": true }));
	let (a, c) = (object(&s, "A"), object(&s, "C"));
	assert_ne!(a.data, c.data);
	let (x, y) = (s.doc.material_in(a, 0).unwrap(), s.doc.material_in(c, 0).unwrap());
	assert!(x != y && s.doc.materials.get(y).is_some());
	select(&mut s, &["B", "C"]);
	run(&mut s, "object.link_data", json!({ "what": "materials" }));
	assert_eq!(s.doc.material_in(object(&s, "B"), 0), Some(y));
	// nothing to give
	assert!(s.run("object.link_data", json!({ "objects": ["C"] })).is_err());
}

#[test]
fn mirrored_cleared_and_smoothed() {
	let mut s = session();
	select(&mut s, &["A", "B"]);
	run(&mut s, "object.mirror", json!({ "axis": "x", "center": [0, 0, 0] }));
	let b = object(&s, "B");
	assert!(b.location.distance(Vec3::new(-2.0, 0.0, 0.0)) < 1e-5);
	assert!(b.scale.x * b.scale.y * b.scale.z < 0.0);
	run(&mut s, "object.clear_transform", json!({ "objects": ["B"], "scale": true }));
	assert_eq!(object(&s, "B").scale, Vec3::ONE);
	run(&mut s, "object.clear_transform", json!({ "objects": ["B"] }));
	assert_eq!(object(&s, "B").location, Vec3::ZERO);
}
