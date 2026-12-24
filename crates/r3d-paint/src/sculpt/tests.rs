use crate::multires;
use crate::testing::*;
use glam::Vec3;
use r3d_core::*;
use r3d_geom::{normals, prim};
use serde_json::{Value as Json, json};
use std::time::Instant;

fn stroke(s: &mut Session, brush: &str, points: &[[f32; 3]], more: Json) {
	let mut p = json!({ "brush": brush, "points": points, "radius": 0.4 });
	more.as_object().unwrap().iter().for_each(|(k, v)| p[k] = v.clone());
	run(s, "sculpt.stroke", p);
}
fn rough(mut m: Mesh, k: f32) -> Mesh {
	let n = normals::vertex_normals(&m);
	let mut r = Rng(5);
	m.positions.make_mut().iter_mut().zip(n).for_each(|(p, n)| *p += n * (r.f() - 0.5) * k);
	m
}
fn at(m: &Mesh, x: f32, y: f32) -> Vec3 {
	*m.positions.iter().min_by(|a, b| a.truncate().distance_squared(glam::Vec2::new(x, y)).total_cmp(&b.truncate().distance_squared(glam::Vec2::new(x, y)))).unwrap()
}
fn spread(m: &Mesh, r: f32) -> f32 {
	let l: Vec<f32> = m.positions.iter().filter(|p| p.truncate().length() < r).map(|p| p.z).collect();
	let a = l.iter().sum::<f32>() / l.len() as f32;
	(l.iter().map(|z| (z - a) * (z - a)).sum::<f32>() / l.len() as f32).sqrt()
}
const C: [[f32; 3]; 1] = [[0.0; 3]];

#[test]
fn raising_brushes_go_the_right_way_and_fade() {
	for b in ["draw", "draw_sharp", "clay", "clay_strips", "layer", "inflate", "blob"] {
		for inv in [false, true] {
			let mut s = session(sheet());
			let old = mesh(&s).clone();
			stroke(&mut s, b, &C, json!({ "invert": inv }));
			let m = mesh(&s);
			// this one cuts
			let k = if inv != (b == "draw_sharp") { -1.0 } else { 1.0 };
			assert!(at(m, 0.0, 0.0).z * k > 0.001, "{b} {inv}: {}", at(m, 0.0, 0.0));
			// nothing beyond the rim, less towards it
			assert!(m.positions.iter().zip(&old.positions[..]).all(|(a, b)| b.truncate().length() < 0.4 * 1.42 || a == b), "{b}");
			assert!(at(m, 0.35, 0.0).z * k <= at(m, 0.0, 0.0).z * k && at(m, 0.35, 0.0).z * k >= 0.0, "{b}");
			// the same to both sides
			assert!((at(m, 0.2, 0.0).z - at(m, -0.2, 0.0).z).abs() < 2e-3, "{b}");
		}
	}
	let mut s = session(sheet());
	stroke(&mut s, "crease", &C, json!({}));
	let m = mesh(&s);
	assert!(at(m, 0.0, 0.0).z < -0.01);
	let near = |m: &Mesh| m.positions.iter().filter(|p| p.truncate().length() < 0.1).count();
	assert!(near(m) > near(&sheet()), "drawn together");
}
#[test]
fn a_layer_has_one_height() {
	let go = |b: &str, n: usize, more: Json| {
		let mut s = session(sheet());
		let p: Vec<[f32; 3]> = (0..=n).map(|i| [if i % 2 == 0 { -0.5 } else { 0.5 }, 0.0, 0.0]).collect();
		let mut j = json!({ "radius": 0.3 });
		more.as_object().unwrap().iter().for_each(|(k, v)| j[k] = v.clone());
		stroke(&mut s, b, &p, j);
		at(mesh(&s), 0.0, 0.0).z
	};
	// the middle lies between two dabs
	let (a, b) = (go("layer", 1, json!({ "height": 0.1 })), go("layer", 6, json!({ "height": 0.1 })));
	assert!((a - 0.1).abs() < 3e-3 && (b - 0.1).abs() < 3e-3 && b <= 0.1, "{a} {b}");
	let (a, b) = (go("draw", 1, json!({})), go("draw", 6, json!({})));
	assert!((a - b).abs() < a * 0.03, "{a} {b}");
	assert!(go("draw", 6, json!({ "accumulate": true })) > 2.0 * go("draw", 1, json!({ "accumulate": true })));
}
#[test]
fn brushes_that_even_out() {
	for b in ["smooth", "flatten"] {
		let mut s = session(rough(sheet(), 0.03));
		let old = spread(mesh(&s), 0.2);
		stroke(&mut s, b, &[[0.0; 3]; 1], json!({ "strength": 1.0 }));
		assert!(spread(mesh(&s), 0.2) < old * 0.7, "{b} {} {old}", spread(mesh(&s), 0.2));
	}
	for (b, k) in [("fill", 1.0), ("scrape", -1.0)] {
		let mut s = session(rough(sheet(), 0.03));
		let old = mesh(&s).clone();
		stroke(&mut s, b, &[[-0.2, 0.0, 0.0], [0.2, 0.0, 0.0]], json!({ "strength": 1.0 }));
		let m = mesh(&s);
		assert!(m.positions.iter().zip(&old.positions[..]).all(|(a, b)| (a.z - b.z) * k >= -2e-3), "{b} goes one way only");
		assert!(m.positions.iter().zip(&old.positions[..]).any(|(a, b)| (a.z - b.z) * k > 0.005) && spread(m, 0.2) < spread(&old, 0.2));
	}
	// keeping the volume
	let shrink = |k: f32| {
		let mut s = session(rough(ball(5), 0.02));
		let v = volume(mesh(&s));
		stroke(&mut s, "smooth", &[[0.0, 0.0, 1.0]; 1], json!({ "radius": 5.0, "strength": 1.0, "falloff": "constant", "preserve": k }));
		volume(mesh(&s)) / v
	};
	assert!(shrink(0.0) < 0.998 && shrink(1.0) > shrink(0.0) + (1.0 - shrink(0.0)) * 0.5, "{} {}", shrink(0.0), shrink(1.0));
	// two planes meet in an edge along the stroke
	let mut s = session(sheet());
	stroke(&mut s, "multiplane_scrape", &[[0.0, -0.6, 0.0], [0.0, 0.6, 0.0]], json!({ "strength": 1.0 }));
	let m = mesh(&s);
	let (a, b, c) = (at(m, -0.15, 0.0).z, at(m, 0.0, 0.0).z, at(m, 0.15, 0.0).z);
	assert!(b > a + 0.01 && b > c + 0.01, "{a} {b} {c}");
	// even spacing, same shape
	let mut m = sheet();
	let mut r = Rng(2);
	m.positions.make_mut().iter_mut().filter(|p| p.x.abs() < 0.95 && p.y.abs() < 0.95).for_each(|p| *p += Vec3::new(r.f() - 0.5, r.f() - 0.5, 0.0) * 0.02);
	let ragged = |m: &Mesh| m.edges.iter().filter(|e| m.positions[e[0] as usize].truncate().length() < 0.2).map(|e| (m.positions[e[0] as usize].distance(m.positions[e[1] as usize]) - 0.025).powi(2)).sum::<f32>();
	let mut s = session(m);
	let old = ragged(mesh(&s));
	stroke(&mut s, "relax", &C, json!({ "strength": 1.0 }));
	assert!(ragged(mesh(&s)) < old * 0.6 && mesh(&s).positions.iter().all(|p| p.z.abs() < 1e-5));
}
#[test]
fn brushes_that_move_things() {
	let mut s = session(sheet());
	stroke(&mut s, "pinch", &C, json!({ "strength": 1.0 }));
	let near = |m: &Mesh| m.positions.iter().filter(|p| p.truncate().length() < 0.15).count();
	assert!(near(mesh(&s)) > near(&sheet()));
	s.undo();
	stroke(&mut s, "pinch", &C, json!({ "strength": 1.0, "invert": true }));
	assert!(near(mesh(&s)) < near(&sheet()));

	let mut s = session(sheet());
	stroke(&mut s, "grab", &[[0.0; 3], [0.1, 0.0, 0.1], [0.1, 0.05, 0.3]], json!({}));
	let m = mesh(&s);
	let mid = sheet().positions.iter().position(|p| p.length() < 1e-4).unwrap();
	assert!(m.positions[mid].distance(Vec3::new(0.1, 0.05, 0.3)) < 1e-5, "{}", m.positions[mid]);
	let half = sheet().positions.iter().position(|p| p.distance(Vec3::new(0.2, 0.0, 0.0)) < 1e-4).unwrap();
	assert!((m.positions[half].z - 0.15).abs() < 1e-3, "half way out half as far: {}", m.positions[half]);

	for (kind, far) in [("grab", 0.4), ("grab_biscale", 0.2), ("grab_triscale", 0.1)] {
		let mut s = session(sheet());
		stroke(&mut s, "elastic_grab", &[[0.0; 3], [0.0, 0.0, 0.2]], json!({ "elastic": kind }));
		let m = mesh(&s);
		assert!((m.positions[mid].z - 0.2).abs() < 1e-4, "{kind} {}", m.positions[mid]);
		assert!(m.positions[0].z.abs() < 0.2 * far, "{kind} {}", m.positions[0]);
	}
	let mut s = session(ball(5));
	stroke(&mut s, "snake_hook", &[[0.0, 0.0, 1.0], [0.0, 0.0, 1.8]], json!({ "radius": 0.3 }));
	let top = mesh(&s).positions.iter().map(|p| p.z).fold(0.0, f32::max);
	assert!((1.6..1.9).contains(&top), "{top}");

	for (b, lift) in [("thumb", false), ("nudge", false)] {
		let mut s = session(sheet());
		stroke(&mut s, b, &[[0.0; 3], [0.1, 0.0, 0.1], [0.3, 0.0, 0.0]], json!({}));
		let m = mesh(&s);
		assert!(m.positions[mid].x > 0.02, "{b} {}", m.positions[mid]);
		assert!(lift || m.positions.iter().all(|p| p.z.abs() < 1e-4), "{b} stays in the surface");
	}
	// round and round: a quarter turn
	let mut s = session(sheet());
	let p: Vec<[f32; 3]> = std::iter::once([0.0; 3]).chain((0..=18).map(|i| { let a = (i as f32 * 5.0).to_radians(); [a.cos() * 0.3, a.sin() * 0.3, 0.0] })).collect();
	stroke(&mut s, "rotate", &p, json!({ "falloff": "constant" }));
	let m = mesh(&s);
	let k = sheet().positions.iter().position(|p| p.distance(Vec3::new(0.2, 0.0, 0.0)) < 1e-4).unwrap();
	assert!(m.positions[mid].length() < 1e-5 && m.positions[k].distance(Vec3::new(0.0, 0.2, 0.0)) < 0.03, "{}", m.positions[k]);
}
#[test]
fn limbs_edges_and_cloth() {
	// a long box, bent near its end
	let mut m = prim::grid(2.0, 8, 60);
	let y = |i: usize| i as f32 * std::f32::consts::TAU / 9.0;
	m.positions.make_mut().iter_mut().for_each(|p| { let i = ((p.x + 1.0) * 4.0).round() as usize; *p = Vec3::new(y(i).cos() * 0.15, y(i).sin() * 0.15, p.y * 2.0); });
	let old = m.clone();
	let mut s = session(m);
	stroke(&mut s, "pose", &[[0.15, 0.0, 1.9], [1.0, 0.0, 1.6]], json!({ "radius": 0.6 }));
	let m = mesh(&s);
	let mean = |m: &Mesh, f: &dyn Fn(Vec3) -> bool| { let l: Vec<Vec3> = m.positions.iter().zip(&old.positions[..]).filter(|x| f(*x.1)).map(|x| *x.0).collect(); l.iter().sum::<Vec3>() / l.len() as f32 };
	assert!(mean(m, &|p| p.z > 1.8).x > 0.2, "{}", mean(m, &|p| p.z > 1.8));
	assert!(mean(m, &|p| p.z < 0.0).distance(mean(&old, &|p| p.z < 0.0)) < 1e-4, "the body stays");

	for how in ["bend", "expand", "inflate", "grab", "twist", "smooth"] {
		let mut s = session(rough(sheet(), 0.01));
		stroke(&mut s, "boundary", &[[1.0, 0.0, 0.0], [1.1, 0.05, 0.2], [1.1, 0.1, 0.4]], json!({ "boundary": how }));
		let m = mesh(&s);
		let moved = m.positions.iter().zip(&sheet().positions[..]).filter(|(a, b)| a.distance(**b) > 0.02 && b.x.abs() < 0.55 && b.y.abs() < 0.55).count();
		assert!(moved == 0, "{how}: only near the edge, {moved}");
	}
	for how in ["drag", "push", "pinch", "inflate", "grab", "expand"] {
		let mut s = session(sheet());
		stroke(&mut s, "cloth", &[[0.0; 3], [0.05, 0.0, 0.02], [0.1, 0.0, 0.05], [0.2, 0.0, 0.1]], json!({ "cloth": how, "strength": 1.0 }));
		let m = mesh(&s);
		let len = |m: &Mesh| m.edges.iter().map(|e| m.positions[e[0] as usize].distance(m.positions[e[1] as usize])).sum::<f32>() / m.edges.len() as f32;
		assert!(m.positions.iter().zip(&sheet().positions[..]).any(|(a, b)| a.distance(*b) > 1e-3), "{how} moves something");
		assert!((len(m) / len(&sheet()) - 1.0).abs() < 0.15, "{how}: cloth hardly stretches {}", len(m) / len(&sheet()));
	}
}
#[test]
fn masks_and_sets() {
	let mut s = session(sheet());
	stroke(&mut s, "mask", &[[-0.3, 0.0, 0.0]], json!({ "falloff": "constant" }));
	stroke(&mut s, "mask", &[[-0.3, 0.0, 0.0]], json!({ "falloff": "constant" }));
	for _ in 0..12 {
		stroke(&mut s, "mask", &[[-0.3, 0.0, 0.0]], json!({ "falloff": "constant" }));
	}
	let free = |m: &Mesh, x: f32| { let k = m.positions.iter().position(|p| (p.x - x).abs() < 1e-3 && p.y.abs() < 1e-3).unwrap(); m.floats(attr::MASK).unwrap()[k] };
	assert_eq!((free(mesh(&s), -0.3), free(mesh(&s), 0.5)), (1.0, 0.0));
	stroke(&mut s, "draw", &[[0.0; 3]], json!({ "falloff": "constant" }));
	assert!(at(mesh(&s), -0.2, 0.0).z == 0.0 && at(mesh(&s), 0.2, 0.0).z > 0.01);
	run(&mut s, "sculpt.mask", json!({ "op": "invert" }));
	assert_eq!((free(mesh(&s), -0.3), free(mesh(&s), 0.5)), (0.0, 1.0));
	let sum = |s: &Session| mesh(s).floats(attr::MASK).unwrap().iter().sum::<f32>();
	let a = sum(&s);
	run(&mut s, "sculpt.mask", json!({ "op": "grow" }));
	let b = sum(&s);
	run(&mut s, "sculpt.mask", json!({ "op": "shrink", "iterations": 2 }));
	let c = sum(&s);
	run(&mut s, "sculpt.mask", json!({ "op": "blur", "iterations": 3 }));
	assert!(b > a + 10.0 && c < a - 10.0 && mesh(&s).floats(attr::MASK).unwrap().iter().any(|x| *x > 0.1 && *x < 0.9));
	run(&mut s, "sculpt.mask", json!({ "op": "clear" }));
	assert_eq!(sum(&s), 0.0);

	// sets
	stroke(&mut s, "face_sets", &C, json!({}));
	let count = |s: &Session, k: i32| mesh(s).ints(attr::FACE_SET).unwrap().iter().filter(|x| **x == k).count();
	let n = count(&s, 2);
	assert!((n as f32 * 0.025 * 0.025 - 0.5).abs() < 0.03, "a disk: {n}");
	run(&mut s, "sculpt.face_set_edit", json!({ "op": "grow", "face_set": 2 }));
	assert!(count(&s, 2) > n);
	run(&mut s, "sculpt.face_set_edit", json!({ "op": "shrink", "face_set": 2, "iterations": 2 }));
	assert!(count(&s, 2) < n);
	// inside the set only
	stroke(&mut s, "draw", &[[0.2, 0.0, 0.3]], json!({ "auto_face_sets": true, "radius": 0.6 }));
	assert!(at(mesh(&s), 0.2, 0.0).z > 0.11 && at(mesh(&s), 0.6, 0.0).z == 0.0, "{} {}", at(mesh(&s), 0.2, 0.0), at(mesh(&s), 0.6, 0.0));
	run(&mut s, "sculpt.hide", json!({ "what": "set", "face_set": 2 }));
	let old = mesh(&s).clone();
	stroke(&mut s, "draw", &[[0.5, 0.0, 0.0]], json!({ "radius": 0.6 }));
	assert!(at(mesh(&s), 0.0, 0.0) == at(&old, 0.0, 0.0) && at(mesh(&s), 0.6, 0.0).z > 0.01, "hidden parts stay");
	run(&mut s, "sculpt.hide", json!({ "what": "nothing" }));
	assert!(mesh(&s).bools(attr::HIDE_FACE).is_none());

	let mut s = session(prim::cube(2.0));
	assert_eq!(run(&mut s, "sculpt.face_sets", json!({ "from": "normals" }))["face_sets"], 6);
	assert_eq!(run(&mut s, "sculpt.face_sets", json!({ "from": "parts" }))["face_sets"], 1);
}
#[test]
fn only_what_the_brush_may_touch() {
	// two sheets, one over the other
	let mut a = sheet();
	let mut b = sheet();
	b.positions.make_mut().iter_mut().for_each(|p| p.z = -0.1);
	a = r3d_geom::flat::join(&[(&a, glam::Mat4::IDENTITY), (&b, glam::Mat4::IDENTITY)]);
	let half = a.verts() / 2;
	for (k, both) in [(false, true), (true, false)] {
		let mut s = session(a.clone());
		stroke(&mut s, "grab", &[[0.0; 3], [0.0, 0.0, 0.2]], json!({ "auto_topology": k }));
		assert_eq!(mesh(&s).positions[half..].iter().any(|p| p.z != -0.1), both);
	}
	let mut s = session(sheet());
	stroke(&mut s, "draw", &[[0.9, 0.0, 0.0]], json!({ "auto_border": true, "auto_steps": 3 }));
	assert!(at(mesh(&s), 1.0, 0.0).z == 0.0 && at(mesh(&s), 0.8, 0.0).z > 0.01);
	// what looks away stays
	let mut s = session(ball(5));
	stroke(&mut s, "inflate", &[[0.0, 0.0, 1.0]], json!({ "radius": 1.9, "falloff": "constant", "front": true, "eye": [0, 0, 9] }));
	assert!(mesh(&s).positions.iter().zip(&ball(5).positions[..]).all(|(a, b)| b.z > 0.0 || a.distance(*b) < 1e-4) && mesh(&s).positions.iter().any(|p| p.z > 1.05));
	// points in the air go to the surface along the line of sight
	let mut s = session(ball(5));
	stroke(&mut s, "draw", &[[0.0, 0.0, 5.0]], json!({ "eye": [0, 0, 9], "radius": 0.3 }));
	assert!(mesh(&s).positions.iter().map(|p| p.z).fold(0.0, f32::max) > 1.03);
	// a pattern on the tip
	let mut s = session(sheet());
	stroke(&mut s, "draw", &C, json!({ "falloff": "constant", "texture": { "name": "@dots", "scale": 1.0 } }));
	assert!(spread(mesh(&s), 0.3) > 0.01);
}
#[test]
fn both_sides_are_equal() {
	for b in ["draw", "clay_strips", "crease", "smooth", "grab", "snake_hook", "pinch", "elastic_grab", "scrape", "inflate"] {
		let mut m = ball(5);
		m.positions.make_mut().iter_mut().for_each(|p| *p *= 1.0 + 0.05 * (p.x * p.x * 9.0).sin() + 0.02 * (p.z * 7.0).sin());
		let mut s = session(m);
		// close to the plane, so that the two sides overlap
		stroke(&mut s, b, &[[0.1, 0.1, 1.0], [0.3, 0.2, 1.1], [0.5, 0.3, 1.0]], json!({ "mirror": [true, false, false] }));
		let m = mesh(&s);
		let t = r3d_geom::bvh::Points::new(&m.positions);
		let worst = m.positions.iter().map(|p| t.nearest(*p * Vec3::new(-1.0, 1.0, 1.0), 1.0).unwrap().1).fold(0.0, f32::max);
		assert!(worst < 2e-3, "{b} {worst}");
	}
	let mut s = session(sheet());
	stroke(&mut s, "draw", &[[0.6, 0.0, 0.0]], json!({ "radius": 0.15, "radial": [1, 1, 6] }));
	let m = mesh(&s);
	for i in 0..6 {
		let a = i as f32 * std::f32::consts::FRAC_PI_3;
		assert!(at(m, 0.6 * a.cos(), 0.6 * a.sin()).z > 0.02);
	}
	assert!(at(m, 0.0, 0.0).z == 0.0 && at(m, 0.52, 0.3).z > 0.0 && at(m, 0.6 * 0.866, 0.6 * 0.5).z == 0.0 || at(m, 0.52, 0.3).z == 0.0);
}
#[test]
fn undo_and_shape_keys() {
	let mut s = session(ball(5));
	let before = mesh(&s).clone();
	stroke(&mut s, "draw", &[[0.0, 0.0, 1.0]], json!({}));
	let one = mesh(&s).clone();
	stroke(&mut s, "clay", &[[1.0, 0.0, 0.0]], json!({}));
	s.undo();
	assert_eq!(mesh(&s).positions, one.positions);
	s.undo();
	assert_eq!(mesh(&s).positions, before.positions);
	// what the brush keeps in memory follows
	stroke(&mut s, "draw", &[[0.0, 0.0, 1.0]], json!({}));
	assert_eq!(mesh(&s).positions, one.positions);
	assert!(s.run("sculpt.stroke", json!({ "points": [[50, 0, 0]], "radius": 0.1, "eye": [50, 0, 5] })).is_err());

	// a key gets the stroke, the basis stays; a stroke on the basis takes the keys along
	let mut m = sheet();
	let p = m.positions.clone();
	m.shape_keys = vec![ShapeKey { name: "Basis".into(), positions: p.clone(), ..Default::default() }, ShapeKey { name: "Up".into(), positions: p.iter().map(|q| *q + Vec3::Z).collect(), ..Default::default() }];
	m.active_shape = "Up".into();
	let mut s = session(m);
	stroke(&mut s, "draw", &[[0.0, 0.0, 1.0]], json!({}));
	let m = mesh(&s);
	assert!(m.positions == p && m.shape_keys[1].positions.iter().any(|q| q.z > 1.01));
	let id = s.active_mesh().unwrap().1;
	s.doc.get_mut(id).unwrap().active_shape = "Basis".into();
	stroke(&mut s, "draw", &[[0.6, 0.0, 0.0]], json!({ "radius": 0.2 }));
	let k = p.iter().position(|q| q.distance(Vec3::new(0.6, 0.0, 0.0)) < 1e-4).unwrap();
	let m = mesh(&s);
	assert!(m.positions[k].z > 0.01 && (m.shape_keys[1].positions[k].z - 1.0 - m.positions[k].z).abs() < 1e-5);
}
#[test]
fn triangles_come_and_go() {
	let mut m = prim::uv_sphere(1.0, 24, 12);
	let n = m.verts();
	m.set_attr("Color", Domain::Vertex, AttrData::Vec4((0..n).map(|i| glam::Vec4::splat(i as f32 / n as f32)).collect()));
	let uv = (0..m.corners()).map(|c| m.positions[m.corner_verts[c] as usize].truncate()).collect();
	m.set_attr("UVMap", Domain::Corner, AttrData::Vec2(uv));
	let e = m.edges.len();
	m.set_attr(attr::SEAM, Domain::Edge, AttrData::Bool(vec![0; e].into()));
	let f = m.faces();
	m.set_attr(attr::FACE_SET, Domain::Face, AttrData::I32((0..f as i32).map(|i| i % 3 + 1).collect()));
	let mut s = session(m);
	let good = |s: &Session, what: &str| {
		let m = mesh(s);
		assert!(closed(m) && euler(m) == 2, "{what}: watertight");
		// every corner knows its edge
		for f in 0..m.faces() {
			let r = m.face_range(f);
			for c in r.clone() {
				let n = if c + 1 == r.end { r.start } else { c + 1 };
				let (mut a, mut b) = (m.edges[m.corner_edges[c] as usize], [m.corner_verts[c], m.corner_verts[n]]);
				a.sort();
				b.sort();
				assert_eq!(a, b, "{what}");
			}
		}
		// attributes stayed with their places
		let AttrData::Vec2(uv) = &m.attrs["UVMap"].data else { panic!() };
		if what == "still" {
			assert!((0..m.corners()).all(|c| uv[c].distance(m.positions[m.corner_verts[c] as usize].truncate()) < 0.08));
		}
	};
	stroke(&mut s, "density", &[[0.0, 0.0, 1.0]], json!({ "detail": 0.03, "radius": 0.3 }));
	good(&s, "still");
	let m = mesh(&s);
	let long: Vec<f32> = m.edges.iter().map(|e| [m.positions[e[0] as usize], m.positions[e[1] as usize]]).filter(|p| p.iter().all(|p| p.distance(Vec3::Z) < 0.25)).map(|p| p[0].distance(p[1])).collect();
	assert!(long.len() > 300 && long.iter().all(|l| *l < 0.045), "{} {:?}", long.len(), long.iter().copied().fold(0.0, f32::max));
	let fine = m.faces();
	stroke(&mut s, "density", &[[0.0, 0.0, 1.0]], json!({ "detail": 0.2, "radius": 0.4, "refine": "collapse" }));
	good(&s, "fewer");
	assert!(mesh(&s).faces() < fine / 2, "{} of {fine}", mesh(&s).faces());
	let mut r = Rng(9);
	for i in 0..60 {
		let d = Vec3::new(r.f() - 0.5, r.f() - 0.5, r.f() - 0.5).normalize_or(Vec3::X);
		let b = ["draw", "clay", "snake_hook", "smooth", "crease", "inflate", "mask", "face_sets"][i % 8];
		let to = d * (1.0 + r.f() * 0.5) + Vec3::splat(r.f() * 0.2);
		stroke(&mut s, b, &[d.into(), to.into()], json!({ "detail": 0.03 + r.f() * 0.1, "radius": 0.1 + r.f() * 0.3, "mirror": [i % 3 == 0, false, false], "invert": i % 5 == 0 }));
		good(&s, &format!("{b} {i}"));
		if i % 7 == 6 {
			s.undo();
			good(&s, "undo");
			s.redo();
			good(&s, "redo");
		}
	}
	run(&mut s, "sculpt.detail", json!({ "detail": 0.05 }));
	good(&s, "flood");
	// an open sheet keeps its border
	let mut s = session(sheet());
	stroke(&mut s, "draw", &[[1.0, 0.0, 0.0], [0.0, 0.0, 0.0]], json!({ "detail": 0.05, "refine": "both" }));
	stroke(&mut s, "density", &[[1.0, 0.5, 0.0], [1.0, -1.0, 0.0]], json!({ "detail": 0.2 }));
	let m = mesh(&s);
	assert_eq!(euler(m), 1);
	[[1.0, 1.0], [-1.0, 1.0], [1.0, -1.0], [-1.0, -1.0]].iter().for_each(|c| assert!((at(m, c[0], c[1]).truncate() - glam::Vec2::from(*c)).length() < 1e-4, "{c:?} {}", at(m, c[0], c[1])));
}
/// What comes out of drawings, booleans and scans: edges with five faces, loose points, triangles laid on each other.
#[test]
fn the_flood_goes_over_any_mesh() {
	for seed in 0..200u64 {
		let mut r = Rng(seed + 1);
		let n = 4 + (r.f() * 24.0) as usize;
		let p: Vec<Vec3> = (0..n).map(|i| if i % 5 == 4 { Vec3::ZERO } else { Vec3::new(r.f(), r.f(), if seed % 2 == 0 { 0.0 } else { r.f() }) }).collect();
		let mut faces: Vec<Vec<u32>> = Vec::new();
		for _ in 0..1 + (r.f() * 40.0) as usize {
			let mut f: Vec<u32> = (0..3 + (r.f() * 2.0) as usize).map(|_| (r.f() * n as f32 * 0.999) as u32).collect();
			f.sort();
			f.dedup();
			if f.len() > 2 {
				faces.push(f);
			}
		}
		let mut m = Mesh::from_faces("Soup", p, &faces);
		for _ in 0..seed % 4 {
			let mut e = [(r.f() * n as f32 * 0.999) as u32, (r.f() * n as f32 * 0.999) as u32];
			e.sort();
			if e[0] != e[1] && !m.edges.iter().any(|x| x.contains(&e[0]) && x.contains(&e[1])) {
				m.edges.make_mut().push(e);
			}
		}
		let mut s = session(m);
		for (i, how) in ["both", "collapse", "subdivide", "both"].into_iter().enumerate() {
			let d = [0.3, 0.6, 0.05, 1.5][(i + seed as usize) % 4];
			if let Err(e) = s.run("sculpt.detail", json!({ "detail": d, "refine": how })) {
				assert!(!format!("{e:#}").contains("internal"), "{seed} {how} {d}: {e:#}");
			}
			mesh(&s).check().unwrap_or_else(|e| panic!("{seed} {how} {d}: {e}"));
		}
	}
}
#[test]
fn levels() {
	let mut s = session(prim::cube(2.0));
	run(&mut s, "multires.subdivide", json!({ "levels": 5 }));
	let shown = |s: &Session| {
		let o = s.active().unwrap();
		let m = mesh(s);
		let p = &s.doc.objects.get(o).unwrap().modifiers[0].params;
		multires::at_level(m, p["levels"].as_i64().unwrap() as usize, &multires::options(p))
	};
	let flat = shown(&s);
	assert_eq!(flat.faces(), 6 * 4usize.pow(5));
	let top = *flat.positions.iter().max_by(|a, b| a.z.total_cmp(&b.z)).unwrap();
	stroke(&mut s, "draw", &[top.into()], json!({ "radius": 0.3 }));
	let up = shown(&s);
	assert!(up.positions.iter().map(|p| p.z).fold(0.0, f32::max) > top.z + 0.03);
	assert_eq!(mesh(&s).positions, prim::cube(2.0).positions);
	// the same without what sculpt mode has at hand
	let o = multires::options(&s.doc.objects.get(s.active().unwrap()).unwrap().modifiers[0].params);
	let slow = multires::displaced(mesh(&s), 5, &o);
	assert!(slow.positions.iter().zip(&up.positions[..]).all(|(a, b)| a.distance(*b) < 1e-5));
	stroke(&mut s, "mask", &[top.into()], json!({ "radius": 0.3 }));
	assert!(mesh(&s).multires.mask.iter().any(|x| *x > 0.5));
	run(&mut s, "sculpt.mask", json!({ "op": "clear" }));
	stroke(&mut s, "face_sets", &[[1.0, 0.0, 0.0]], json!({ "radius": 0.1 }));
	assert_eq!(mesh(&s).ints(attr::FACE_SET).unwrap().iter().filter(|x| **x == 2).count(), 1);
	// down one level: the bump is not there; its details come back above
	let ob = s.active().unwrap();
	s.doc.get_mut(ob).unwrap().modifiers[0].params.insert("sculpt_levels".into(), Value::from(2));
	stroke(&mut s, "grab", &[[1.0, 0.0, 0.0], [1.5, 0.0, 0.0]], json!({ "radius": 1.0 }));
	let both = shown(&s);
	let (x, z) = (both.positions.iter().map(|p| p.x).fold(0.0, f32::max), both.positions.iter().map(|p| p.z).fold(0.0, f32::max));
	assert!(x > top.z + 0.35 && z > top.z + 0.03, "{x} {z} {top}");
	(0..2).for_each(|_| drop(s.undo()));
	stroke(&mut s, "draw", &[[0.0, 0.0, -1.0]], json!({ "radius": 0.3 }));
	run(&mut s, "multires.apply_base", json!({ "level": 5 }));
	run(&mut s, "multires.delete", json!({ "which": "lower", "level": 3 }));
	assert_eq!(mesh(&s).faces(), 6 * 64);
	run(&mut s, "multires.delete", json!({ "which": "all" }));
	// a coarse mesh with other faces
	let mut s = session(prim::cube(2.0));
	run(&mut s, "multires.subdivide", json!({ "levels": 2, "mode": "simple" }));
	assert!(shown(&s).positions.iter().all(|p| (p.abs().max_element() - 1.0).abs() < 1e-5), "still a cube");
	let id = s.active_mesh().unwrap().1;
	let t = r3d_geom::mods::generate::triangulate(mesh(&s), "beauty", "beauty", 4, false);
	*s.doc.get_mut(id).unwrap() = t;
	assert_eq!(multires::usable(mesh(&s)), 0);
}
#[test]
fn shapes_on_the_view() {
	let boxed = |x0: f32, y0: f32, x1: f32, y1: f32| json!([[x0, y0, 0], [x1, y0, 0], [x1, y1, 0], [x0, y1, 0]]);
	let mut s = session(ball(5));
	let v = volume(mesh(&s));
	run(&mut s, "sculpt.gesture", json!({ "what": "trim", "points": boxed(0.0, -3.0, 3.0, 3.0), "sight": [0, 0, -1] }));
	assert!(closed(mesh(&s)) && (volume(mesh(&s)) / v - 0.5).abs() < 0.01, "{}", volume(mesh(&s)) / v);
	s.undo();
	// up the middle: what is to the right goes, right as one sees it from above
	run(&mut s, "sculpt.gesture", json!({ "what": "trim", "outline": "line", "points": [[0.5, -1, 0], [0.5, 1, 0]], "eye": [0, 0, 5] }));
	let m = mesh(&s);
	assert!(closed(m) && m.positions.iter().all(|p| p.x < 0.61) && m.positions.iter().any(|p| p.x < -0.99));
	s.undo();
	run(&mut s, "sculpt.gesture", json!({ "what": "project", "outline": "line", "points": [[0.5, -1, 0], [0.5, 1, 0]], "sight": [0, 0, -1] }));
	assert!(mesh(&s).positions.iter().all(|p| p.x < 0.501) && mesh(&s).verts() == ball(5).verts());
	s.undo();
	run(&mut s, "sculpt.gesture", json!({ "what": "keep", "points": [[-0.5, -0.5, 0], [0.5, -0.5, 0], [0, 0.1, 0], [0.5, 0.5, 0], [-0.5, 0.5, 0]], "sight": [0, 0, -1] }));
	assert!(closed(mesh(&s)) && at(mesh(&s), 0.5, 0.0).truncate().distance(glam::Vec2::new(0.5, 0.0)) > 0.25, "a shape with a dent");
	s.undo();
	run(&mut s, "sculpt.gesture", json!({ "what": "mask", "points": boxed(-0.2, -0.2, 0.2, 0.2), "sight": [0, 0, -1], "front": true }));
	let m = mesh(&s);
	assert!(m.floats(attr::MASK).unwrap().iter().zip(&m.positions[..]).all(|(k, p)| (*k == 1.0) == (p.x.abs() < 0.2 && p.y.abs() < 0.2 && p.z > 0.0)));
	let r = run(&mut s, "sculpt.extract", json!({ "thickness": 0.1 }));
	let o = s.doc.find::<Object>(r["object"].as_str().unwrap()).unwrap();
	assert_eq!(s.doc.objects.get(o).unwrap().modifiers[0].kind, "solidify");
	run(&mut s, "sculpt.gesture", json!({ "what": "face_set", "points": boxed(0.3, 0.3, 0.9, 0.9), "sight": [0, 0, -1], "mirror": [true, false, false] }));
	assert_eq!(mesh(&s).ints(attr::FACE_SET).unwrap().iter().filter(|x| **x == 2).count() % 2, 0);
	run(&mut s, "sculpt.gesture", json!({ "what": "show_only", "points": boxed(0.3, 0.3, 0.9, 0.9), "sight": [0, 0, -1] }));
	let n = mesh(&s).bools(attr::HIDE_FACE).unwrap().iter().filter(|x| **x == 0).count();
	// 0.68 of the 4 pi on either side
	assert!((600..760).contains(&n), "{n}");
}
#[test]
fn filters_and_remesh() {
	let mut s = session(rough(ball(5), 0.03));
	let bumps = |s: &Session| mesh(s).positions.iter().map(|p| (p.length() - 1.0).abs()).sum::<f32>();
	let old = bumps(&s);
	run(&mut s, "sculpt.filter", json!({ "kind": "sharpen" }));
	assert!(bumps(&s) > old * 1.05);
	s.undo();
	run(&mut s, "sculpt.filter", json!({ "kind": "surface_smooth", "iterations": 3 }));
	assert!(bumps(&s) < old * 0.7);
	run(&mut s, "sculpt.filter", json!({ "kind": "sphere" }));
	let l: Vec<f32> = mesh(&s).positions.iter().map(|p| p.length()).collect();
	let (lo, hi) = (l.iter().fold(9.0, |a: f32, b| a.min(*b)), l.iter().fold(0.0, |a: f32, b| a.max(*b)));
	// round about the middle of its bounds, which is not quite the origin
	assert!(hi - lo < 0.02, "{lo} {hi}");
	run(&mut s, "sculpt.filter", json!({ "kind": "inflate", "strength": 0.1 }));
	assert!(mesh(&s).positions.iter().all(|p| (p.length() - 1.1).abs() < 0.03));
	run(&mut s, "sculpt.filter", json!({ "kind": "scale", "strength": 1.0, "axes": [true, false, false] }));
	assert!(mesh(&s).positions.iter().any(|p| p.x > 2.1) && mesh(&s).positions.iter().all(|p| p.y < 1.2));
	for k in ["relax", "relax_sets", "random", "smooth"] {
		run(&mut s, "sculpt.filter", json!({ "kind": k, "strength": 0.01 }));
	}
	let mut m = prim::torus(1.0, 0.4, 48, 24);
	let c = m.positions.iter().map(|p| if p.x > 0.0 { glam::Vec4::ONE } else { glam::Vec4::W }).collect();
	m.set_attr("Color", Domain::Vertex, AttrData::Vec4(c));
	let v = volume(&m);
	let mut s = session(m);
	stroke(&mut s, "mask", &[[1.4, 0.0, 0.0]], json!({}));
	run(&mut s, "sculpt.remesh", json!({ "voxel": 0.05 }));
	let m = mesh(&s);
	assert!(closed(m) && euler(m) == 0 && (volume(m) / v - 1.0).abs() < 0.02, "{}", volume(m) / v);
	assert!(m.floats(attr::MASK).unwrap().iter().any(|x| *x > 0.2));
	let AttrData::Vec4(c) = &m.attrs["Color"].data else { panic!() };
	assert!(c.iter().zip(&m.positions[..]).all(|(c, p)| p.x.abs() < 0.2 || (c.x > 0.5) == (p.x > 0.0)));
}
/// The mouse feeds a stroke point by point and shows it in between; a command gets all at once.
#[test]
fn in_parts_as_in_one() {
	use super::brush::{Running, Settings, Stroke};
	use super::{Sculpt, target};
	let p: Vec<[f32; 3]> = (0..30).map(|i| [i as f32 * 0.03 - 0.5, (i as f32 * 0.4).sin() * 0.2, 0.0]).collect();
	for b in ["draw", "clay_strips", "grab", "mask", "snake_hook"] {
		let j = json!({ "brush": b, "points": p, "radius": 0.2, "stabilize": 0.02, "mirror": [true, false, false] });
		let mut s = session(sheet());
		run(&mut s, "sculpt.stroke", j.clone());
		let whole = mesh(&s).clone();
		let mut s = session(sheet());
		let a: Stroke = serde_json::from_value(j).unwrap();
		let (o, id) = target(&s, "").unwrap();
		let mut m = Sculpt::open(&mut s, o, id).unwrap();
		let set: &Settings = &a.tip;
		let mut r = Running::new(&s.doc, &mut m, set, &a.way).unwrap();
		for q in &p {
			r.feed(&mut m, (*q).into(), 1.0);
			m.write(&mut s.doc, false);
			mesh(&s).check().unwrap();
		}
		r.finish(&mut m);
		m.write(&mut s.doc, true);
		assert_eq!(mesh(&s).positions, whole.positions, "{b}");
		assert_eq!(mesh(&s).floats(attr::MASK), whole.floats(attr::MASK));
	}
}
/// cargo test --profile fast -p r3d-paint speed -- --ignored --nocapture
#[test]
#[ignore]
fn speed() {
	use super::brush::{Running, Stroke};
	use super::{Sculpt, target};
	for (side, name) in [(708, "1M"), (1000, "2M")] {
		// a dome two units wide
		let mut m = prim::grid(2.0, side, side);
		m.positions.make_mut().iter_mut().for_each(|p| *p = Vec3::new(p.x, p.y, 1.0).normalize());
		let n = m.triangles();
		let mut s = session(m);
		let (o, id) = target(&s, "").unwrap();
		let t = Instant::now();
		let mut sc = Sculpt::open(&mut s, o, id).unwrap();
		println!("{name}: {n} triangles, laid out in {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
		for b in ["draw", "clay_strips", "smooth", "grab", "mask"] {
			for r in [0.05, 0.2] {
				let a: Stroke = serde_json::from_value(json!({ "brush": b, "radius": r })).unwrap();
				let mut run = Running::new(&s.doc, &mut sc, &a.tip, &a.way).unwrap();
				let mut l: Vec<f64> = Vec::new();
				let before = s.snapshot();
				for i in 0..60 {
					let q = Vec3::new(i as f32 * 0.01 - 0.3, 0.2, 1.0).normalize();
					let t = Instant::now();
					run.feed(&mut sc, q, 1.0);
					sc.write(&mut s.doc, false);
					l.push(t.elapsed().as_secs_f64() * 1e3);
				}
				run.finish(&mut sc);
				sc.write(&mut s.doc, true);
				let t = Instant::now();
				s.commit("stroke", before);
				let c = t.elapsed().as_secs_f64() * 1e3;
				l.sort_by(f64::total_cmp);
				println!("  {b} r {r}: {:.2} ms per step, worst {:.2}, undo step {c:.1} ms", l[30], l[59]);
			}
		}
	}
}
