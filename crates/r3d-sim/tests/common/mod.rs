#![allow(dead_code)]
use glam::{Mat4, Vec3};
use r3d_core::{Id, Object, Registry, Session};
use r3d_eval::{Evaluator, Options, World};
use serde_json::{Value as Json, json};
use std::sync::Arc;

pub fn session() -> Session {
	r3d_geom::init();
	r3d_rig::init();
	r3d_sim::init();
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_geom::register(&mut r);
	r3d_rig::register(&mut r);
	r3d_sim::register(&mut r);
	let mut s = Session::new(Arc::new(r));
	let c = s.doc.active_scene_mut();
	(c.frame_start, c.frame_end, c.fps) = (1, 100, 25.0);
	s
}
#[track_caller]
pub fn run(s: &mut Session, id: &str, p: Json) -> Json {
	match s.run(id, p) {
		Ok(j) => j,
		Err(e) => panic!("{id}: {e:#}"),
	}
}
/// A shape with physics; returns its name.
#[track_caller]
pub fn body(s: &mut Session, mesh: Json, kind: &str, params: Json) -> String {
	let n = run(s, "object.add_mesh", mesh)["name"].as_str().unwrap().to_string();
	run(s, "physics.add", json!({ "objects": [n], "kind": kind, "params": params }));
	n
}
/// An empty that is turned by angles in degrees.
pub fn empty(s: &mut Session, name: &str, at: [f32; 3], turn: [f32; 3]) {
	run(s, "object.add_empty", json!({ "name": name, "location": at }));
	let o = id(s, name);
	s.doc.objects.get_mut(o).unwrap().rotation_euler = Vec3::from(turn).map(f32::to_radians);
}
pub fn id(s: &Session, n: &str) -> Id<Object> {
	s.doc.find(n).unwrap()
}
pub fn matrix(e: &Evaluator, s: &Session, n: &str, f: f64) -> Mat4 {
	World::new(&e.at(&s.doc, f)).matrix(id(s, n))
}
pub fn place(e: &Evaluator, s: &Session, n: &str, f: f64) -> Vec3 {
	matrix(e, s, n, f).w_axis.truncate()
}
pub fn options(t: f64) -> Options {
	Options { time: t, render: true, aspect: 1.0, camera: Id::NONE }
}
/// Vertices of an object in the world, as a render at that time sees them.
#[track_caller]
pub fn verts(e: &Evaluator, s: &Session, n: &str, f: f64) -> Vec<Vec3> {
	let d = e.at(&s.doc, f);
	let w = World::new(&d);
	let o = id(s, n);
	let sc = e.evaluate(d.clone(), &options(f));
	assert!(sc.errors.is_empty(), "{:?}", sc.errors);
	let g = e.geometry(&d, &w, o, &options(f)).expect("geometry");
	let m = w.matrix(o);
	g.mesh.as_ref().expect("a mesh").positions.iter().map(|p| m.transform_point3(*p)).collect()
}
/// Everything is worked out anew after this, as if the program had just started.
pub fn fresh(s: &mut Session) {
	let _ = s;
	r3d_sim::engine::Engine::get().clear();
}
