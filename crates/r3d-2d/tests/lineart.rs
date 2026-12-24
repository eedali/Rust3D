//! Lines of 3D things: which edges, where they are seen, and how they are joined.
use r3d_2d::eval::{Ctx, Sheet, sheets};
use r3d_core::glam::{Vec2, Vec3};
use r3d_core::*;
use serde_json::{Value as Json, json};
use std::sync::{Arc, LazyLock};
use std::time::Instant;

static REG: LazyLock<Arc<Registry>> = LazyLock::new(|| {
	let mut r = Registry::default();
	commands::register(&mut r);
	r3d_geom::register(&mut r);
	r3d_2d::register(&mut r);
	Arc::new(r)
});
#[track_caller]
fn run(s: &mut Session, id: &str, p: Json) -> Json {
	match s.run(id, p) {
		Ok(j) => j,
		Err(e) => panic!("{id}: {e:#}"),
	}
}
/// A camera at a place that looks at the middle.
fn session(from: [f32; 3]) -> Session {
	let mut s = Session::new(REG.clone());
	run(&mut s, "object.add_camera", json!({ "name": "Cam", "location": from, "look_at": [0, 0, 0], "active": true }));
	s
}
fn lines(s: &Session) -> Vec<Sheet> {
	let o = s.active().unwrap();
	let d = s.doc.drawings.get(s.doc.objects.get(o).unwrap().data_id().unwrap()).unwrap();
	let w = r3d_eval::World::new(&s.doc);
	sheets(&Ctx { object: o, world: Some(&w), ..Ctx::new(&s.doc, d, 1.0) })
}
/// Name, points in the world, closed.
fn list(s: &Session, layer: usize) -> Vec<(String, Vec<Vec3>, bool)> {
	let m = s.doc.world_matrix(s.active().unwrap());
	let sh = lines(s);
	let x = &sh[layer];
	x.pieces.iter().map(|p| (p.s.name.clone(), p.s.points.iter().map(|q| (m * x.m * p.m).transform_point3(*q)).collect(), p.s.cyclic)).collect()
}
fn length(p: &[Vec3], closed: bool) -> f32 {
	p.windows(2).map(|w| w[0].distance(w[1])).sum::<f32>() + if closed { p[0].distance(p[p.len() - 1]) } else { 0.0 }
}
fn of<'a>(l: &'a [(String, Vec<Vec3>, bool)], kind: &str) -> Vec<&'a (String, Vec<Vec3>, bool)> {
	l.iter().filter(|x| x.0.ends_with(kind)).collect()
}

#[test]
fn a_cube_has_nine_lines_in_front_and_three_behind() {
	let mut s = session([4.0, -6.0, 5.0]);
	run(&mut s, "object.add_mesh", json!({ "kind": "cube", "name": "Box", "size": 2.0 }));
	run(&mut s, "drawing.line_art", json!({ "hidden": true }));
	let l = list(&s, 1);
	let c = of(&l, " contour");
	assert_eq!(c.len(), 1, "{l:?}");
	assert_eq!((c[0].0.as_str(), c[0].1.len(), c[0].2), ("Box contour", 6, true));
	let i = of(&l, " crease");
	assert_eq!(i.len(), 3, "{l:?}");
	assert!(i.iter().all(|x| (length(&x.1, false) - 2.0).abs() < 1e-3 && x.1.iter().any(|p| p.distance(Vec3::new(1.0, -1.0, 1.0)) < 1e-4)), "{i:?}");
	// the corner in the back
	let h = list(&s, 0);
	assert_eq!(h.len(), 3, "{h:?}");
	assert!(h.iter().all(|x| (length(&x.1, false) - 2.0).abs() < 0.02 && x.1.iter().any(|p| p.distance(Vec3::new(-1.0, 1.0, -1.0)) < 1e-4)), "{h:?}");
}

#[test]
fn a_smooth_ball_has_one_round_outline() {
	let mut s = session([0.0, -8.0, 0.0]);
	run(&mut s, "object.add_mesh", json!({ "kind": "uv_sphere", "name": "Ball", "radius": 1.0, "segments": 48, "rings": 24, "shade": "smooth", "rotation": [20, 30, 0] }));
	run(&mut s, "drawing.line_art", json!({}));
	let l = list(&s, 0);
	assert_eq!(l.len(), 1, "{l:?}");
	assert!(l[0].2);
	// where the view touches the ball: a circle at 1/8 of its radius towards the eye
	for p in &l[0].1 {
		assert!((p.y + 0.125).abs() < 0.02 && (Vec2::new(p.x, p.z).length() - (1.0f32 - 1.0 / 64.0).sqrt()).abs() < 0.012, "{p}");
	}
	assert!((length(&l[0].1, true) - std::f32::consts::TAU * 0.992).abs() < 0.05);
	// the outline is wider than the lines inside
	let w = lines(&s)[0].pieces[0].s.width;
	let px = w / (2.0 * 7.875 * 36.0 / 50.0 * 0.5 / (16.0 / 9.0) / 1080.0);
	assert!((px - 3.0 * 1.6).abs() < 0.05, "{px}");
}

#[test]
fn what_is_behind_something_ends_at_its_border() {
	let mut s = session([0.0, -10.0, 0.0]);
	run(&mut s, "object.add_mesh", json!({ "kind": "plane", "name": "Paper", "size": 2.0, "rotation": [90, 0, 0] }));
	// covers the right half
	run(&mut s, "object.add_mesh", json!({ "kind": "plane", "name": "Wall", "size": 2.0, "rotation": [90, 0, 0], "location": [0.9, -1.0, 0.0], "dimensions": [1.8, 6.0, 0.0] }));
	run(&mut s, "drawing.line_art", json!({ "objects": "Paper", "hidden": true }));
	let (l, h) = (list(&s, 1), list(&s, 0));
	assert!(l.iter().chain(&h).all(|x| x.0 == "Paper contour"));
	assert_eq!((l.len(), h.len()), (1, 1), "{l:?} {h:?}");
	assert!((length(&l[0].1, false) - 4.0).abs() < 0.01, "{l:?}");
	assert!((length(&h[0].1, false) - 4.0).abs() < 0.01, "{h:?}");
	let ends = |p: &[Vec3]| p[0].x.abs().max(p[p.len() - 1].x.abs());
	assert!(ends(&l[0].1) < 0.005, "{l:?}");
	// glass hides nothing
	let o = s.active().unwrap();
	s.doc.objects.get_mut(o).unwrap().modifiers.iter_mut().for_each(|m| drop(m.params.insert("see_through".into(), "Wa*".into())));
	let (l, h) = (list(&s, 1), list(&s, 0));
	assert_eq!((l.len(), l[0].2, h.len()), (1, true, 0));
}

#[test]
fn surfaces_that_go_through_each_other_make_a_line() {
	let mut s = session([5.0, -7.0, 6.0]);
	run(&mut s, "object.add_mesh", json!({ "kind": "cube", "name": "Box", "size": 1.0, "rotation": [0, 0, 20], "location": [0.03, 0.02, 0.1] }));
	run(&mut s, "object.add_mesh", json!({ "kind": "grid", "name": "Floor", "size": 4.0, "segments": 7, "rings": 7 }));
	run(&mut s, "drawing.line_art", json!({ "hidden": true, "settings": { "contour": false, "crease": false } }));
	let (l, h) = (list(&s, 1), list(&s, 0));
	assert_eq!((l.len(), h.len()), (1, 1), "{l:?}\n{h:?}");
	assert!(l[0].0.ends_with("intersection") && (length(&l[0].1, false) - 2.0).abs() < 0.01 && (length(&h[0].1, false) - 2.0).abs() < 0.01, "{l:?}\n{h:?}");
	assert!(l[0].1.iter().all(|p| p.z.abs() < 1e-4));
}

#[test]
fn marks_borders_and_colors() {
	let mut s = session([4.0, -6.0, 5.0]);
	run(&mut s, "object.add_mesh", json!({ "kind": "cube", "name": "Box", "size": 2.0 }));
	let o = s.active().unwrap();
	s.doc.objects.get_mut(o).unwrap().color = glam_color();
	let id: Id<Mesh> = s.doc.objects.get(o).unwrap().data_id().unwrap();
	let (a, b) = (s.doc.add(Material::default()), s.doc.add(Material::default()));
	let m = s.doc.meshes.get_mut(id).unwrap();
	m.materials = vec![a, b];
	let top = (0..m.faces()).find(|f| m.face_verts(*f).iter().all(|v| m.positions[*v as usize].z > 0.0)).unwrap();
	let mut slots = vec![0; m.faces()];
	slots[top] = 1;
	m.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(slots.into()));
	run(&mut s, "drawing.line_art", json!({ "settings": { "contour": false, "crease": false, "color_from": "object", "dash": 10.0 } }));
	let l = list(&s, 0);
	// the two edges of the top that are in front of its sides
	assert!(l.iter().all(|x| x.0 == "Box border") && (l.iter().map(|x| length(&x.1, x.2)).sum::<f32>() - 8.0).abs() < 0.01, "{l:?}");
	let p = &lines(&s)[0].pieces[0].s;
	assert_eq!((p.stroke_color, p.dash.len()), (glam_color(), 2));
}
fn glam_color() -> r3d_core::glam::Vec4 {
	r3d_core::glam::Vec4::new(0.2, 0.4, 0.8, 1.0)
}

#[test]
fn the_lines_follow_the_camera_and_the_scene() {
	let mut s = session([4.0, -6.0, 5.0]);
	run(&mut s, "object.add_mesh", json!({ "kind": "cube", "name": "Box", "size": 2.0 }));
	run(&mut s, "drawing.line_art", json!({}));
	let e = r3d_eval::Evaluator::new();
	let o = s.active().unwrap();
	let box_ = s.doc.objects.iter().find(|o| o.1.name == "Box").unwrap().0;
	let at = |s: &Session| {
		let x = e.scene(&s.doc, &r3d_eval::Options { time: 1.0, render: false, aspect: 16.0 / 9.0, camera: Id::NONE });
		assert!(x.errors.is_empty(), "{:?}", x.errors);
		let i = x.instances.iter().find(|i| i.object == o).unwrap();
		let (a, b) = i.mesh.positions.iter().map(|p| i.matrix.transform_point3(*p)).fold((Vec3::MAX, Vec3::MIN), |b, p| (b.0.min(p), b.1.max(p)));
		(a, b)
	};
	let a = at(&s);
	assert!(a.0.distance(Vec3::splat(-1.0)) < 0.05 && a.1.distance(Vec3::splat(1.0)) < 0.05, "{a:?}");
	s.doc.objects.get_mut(box_).unwrap().location.x = 0.5;
	let b = at(&s);
	assert!((b.1.x - 1.5).abs() < 0.03, "{b:?}");
	// no camera, no lines, no trouble
	s.doc.active_scene_mut().camera = Id::NONE;
	assert!(lines(&s)[0].pieces.is_empty());
}

#[test]
fn a_quarter_of_a_million_triangles() {
	let mut s = session([0.0, -8.0, 3.0]);
	run(&mut s, "object.add_mesh", json!({ "kind": "torus", "name": "Ring", "radius": 1.5, "radius2": 0.6, "segments": 256, "rings": 512, "shade": "smooth", "rotation": [50, 0, 0] }));
	run(&mut s, "object.add_mesh", json!({ "kind": "cube", "name": "Box", "size": 1.6 }));
	run(&mut s, "drawing.line_art", json!({}));
	lines(&s);
	let mut best = f64::MAX;
	for i in 0..5 {
		// another view each time, the same meshes
		let c = s.doc.active_scene().camera;
		s.doc.objects.get_mut(c).unwrap().location.x = (i + 1) as f32 * 0.1;
		let t = Instant::now();
		let l = lines(&s);
		best = best.min(t.elapsed().as_secs_f64());
		assert!(!l[0].pieces.is_empty());
	}
	println!("{:.1} ms, {:?}", best * 1e3, list(&s, 0).iter().map(|x| (x.0.clone(), x.1.len(), x.2)).collect::<Vec<_>>());
	assert!(best < 1.0);
}
