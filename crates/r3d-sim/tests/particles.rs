//! Particles and hair: thrown things against the formula, what happens at a wall, swarms, strands.
mod common;
use common::*;
use glam::{Mat4, Vec3};
use r3d_core::{Hair, Mesh, Session};
use r3d_eval::{Evaluator, World};
use r3d_geom::Geometry;
use r3d_sim::engine::Engine;
use serde_json::{Value as Json, json};
use std::sync::{Arc, Mutex};
static ALONE: Mutex<()> = Mutex::new(());

#[track_caller]
fn geometry(s: &Session, n: &str, f: f64) -> (Arc<Geometry>, Mat4) {
	let e = Evaluator::new();
	let d = e.at(&s.doc, f);
	let w = World::new(&d);
	let sc = e.evaluate(d.clone(), &options(f));
	assert!(sc.errors.is_empty(), "{:?}", sc.errors);
	(e.geometry(&d, &w, id(s, n), &options(f)).unwrap(), w.matrix(id(s, n)))
}
/// Places in the world, and the mesh of points.
#[track_caller]
fn points(s: &Session, n: &str, f: f64) -> (Vec<Vec3>, Mesh) {
	let (g, m) = geometry(s, n, f);
	let p = g.points.clone().unwrap_or_default();
	(p.positions.iter().map(|p| m.transform_point3(*p)).collect(), p)
}
fn emitter(s: &mut Session, name: &str, params: Json) {
	body(s, json!({ "kind": "plane", "name": name, "size": 1, "location": [0, 0, 2] }), "particles", params);
}
fn set(s: &mut Session, name: &str, k: &str, v: Json) {
	run(s, "prop.set", json!({ "path": format!("objects/{name}/modifiers/Particles/params/{k}"), "value": v }));
}

#[test]
fn thrown_things_follow_the_parabola() {
	let mut s = session();
	emitter(&mut s, "E", json!({ "count": 500, "emit_start": 1, "emit_end": 1, "normal_speed": 0, "speed": [1, 0, 4], "speed_random": 0, "life": 0, "size": 0.01 }));
	let (a, _) = points(&s, "E", 1.0);
	assert_eq!(a.len(), 500);
	assert!(a.iter().all(|p| (p.z - 2.0).abs() < 1e-5 && p.x.abs() <= 0.5 && p.y.abs() <= 0.5));
	assert!(a.iter().filter(|p| p.x > 0.0 && p.y > 0.0).count().abs_diff(125) < 40, "evenly over the plane");
	for f in [11.0, 26.0, 40.5] {
		let t = (f as f32 - 1.0) / 25.0;
		let (b, m) = points(&s, "E", f);
		for (a, b) in a.iter().zip(&b) {
			let want = *a + Vec3::new(t, 0.0, 4.0 * t - 0.5 * 9.81 * t * t);
			assert!(b.distance(want) < 2e-3, "frame {f}: {b} instead of {want}");
		}
		let v = m.vec3s("velocity").unwrap()[7];
		assert!(v.distance(Vec3::new(1.0, 0.0, 4.0 - 9.81 * t)) < 0.02, "{v}");
	}
}

#[test]
fn birth_and_death_keep_the_book() {
	let mut s = session();
	emitter(&mut s, "E", json!({ "count": 1000, "emit_start": 1, "emit_end": 101, "life": 1.0, "gravity": 0, "size": 0.01, "size_death": 0.0 }));
	// ten a frame, each lives for 25 frames
	for (f, want) in [(11.0, 100), (26.0, 250), (60.0, 250), (60.4, 250), (110.0, 160)] {
		let (p, m) = points(&s, "E", f);
		assert!(p.len().abs_diff(want) <= 3, "{} at frame {f}, not {want}", p.len());
		let (age, r) = (m.floats("age").unwrap(), m.floats("radius").unwrap());
		assert!(age.iter().all(|a| (0.0..=1.0001).contains(a)));
		assert!(age.iter().zip(r.iter()).all(|(a, r)| *a < 0.9 || *r < 0.0025), "they shrink before they go");
	}
	// a group: only the right half
	let m = s.doc.objects.get(id(&s, "E")).unwrap().data_id::<Mesh>().unwrap();
	let m = s.doc.meshes.get_mut(m).unwrap();
	let w: Vec<f32> = m.positions.iter().map(|p| if p.x > 0.0 { 1.0 } else { 0.0 }).collect();
	m.set_attr("group:right", r3d_core::Domain::Vertex, r3d_core::AttrData::F32(w.into()));
	set(&mut s, "E", "density_group", json!("right"));
	set(&mut s, "E", "emit_from", json!("vertices"));
	assert!(points(&s, "E", 30.0).0.iter().all(|p| p.x > 0.3));
	set(&mut s, "E", "density_group", json!("nobody"));
	let e = Evaluator::new();
	let err = e.evaluate(e.at(&s.doc, 5.0), &options(5.0)).errors;
	assert!(err.iter().any(|e| e.1.contains("nobody")), "{err:?}");
}

#[test]
fn walls_bounce_hold_swallow_and_let_through() {
	let mut s = session();
	emitter(&mut s, "E", json!({ "count": 400, "emit_start": 1, "emit_end": 1, "normal_speed": 0, "speed_random": 0, "life": 0, "size": 0.01 }));
	body(&mut s, json!({ "kind": "cube", "name": "Floor", "dimensions": [10, 10, 1], "location": [0, 0, -0.5] }), "collision", json!({ "thickness": 0.0, "bounce": 0.5, "friction": 0.0 }));
	// from 2 m it hits after 0.64 s; half the speed back is a quarter of the height
	let top = |s: &Session| (17..45).map(|f| points(s, "E", f as f64).0.iter().map(|p| p.z).sum::<f32>() / 400.0).skip(8).fold(0.0f32, f32::max);
	let h = top(&s);
	assert!((h - 0.5).abs() < 0.05, "it jumps {h} m high, not 0.5");
	assert!(points(&s, "E", 100.0).0.iter().all(|p| (p.z - 0.01).abs() < 0.01), "in the end all lie on the floor");
	let wall = |s: &mut Session, k: &str, v: Json| { run(s, "prop.set", json!({ "path": format!("objects/Floor/physics/Collision/params/{k}"), "value": v })); };
	wall(&mut s, "permeability", json!(0.25));
	let n = points(&s, "E", 60.0).0.iter().filter(|p| p.z < -1.0).count();
	assert!((60..140).contains(&n), "a quarter goes through: {n} of 400");
	wall(&mut s, "permeability", json!(0.0));
	wall(&mut s, "kill", json!(true));
	assert_eq!((points(&s, "E", 14.0).0.len(), points(&s, "E", 30.0).0.len()), (400, 0));
	wall(&mut s, "kill", json!(false));
	wall(&mut s, "stickiness", json!(1.0));
	let a = points(&s, "E", 30.0).0;
	// what sticks goes along
	for (f, z) in [(30, 0.0), (40, 3.0)] {
		run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Floor/location/0"], "frame": f, "value": z, "interp": "linear" }));
	}
	let b = points(&s, "E", 45.0).0;
	assert!(a.iter().zip(&b).all(|(a, b)| (b.x - a.x - 3.0).abs() < 0.02 && (b.z - a.z).abs() < 1e-3), "{} {}", a[0], b[0]);
}

#[test]
fn copies_trails_and_swarms() {
	let _a = ALONE.lock().unwrap_or_else(|e| e.into_inner());
	let mut s = session();
	run(&mut s, "object.add_mesh", json!({ "kind": "cube", "name": "Brick", "size": 0.1 }));
	run(&mut s, "object.add_mesh", json!({ "kind": "cone", "name": "Cone", "radius": 0.1 }));
	emitter(&mut s, "E", json!({ "count": 100, "emit_start": 1, "emit_end": 20, "life": 0, "show": "object", "object": "Brick", "turn": "random", "spin": 1, "scale": 2.0 }));
	let e = Evaluator::new();
	let sc = e.evaluate(e.at(&s.doc, 30.0), &options(30.0));
	let bricks: Vec<_> = sc.instances.iter().filter(|i| i.object == id(&s, "Brick") && i.copy != 0).collect();
	assert_eq!(bricks.len(), 100);
	assert!(bricks.iter().all(|b| (b.matrix.x_axis.truncate().length() - 2.0).abs() < 1e-3));
	// how they look does not matter to how they fly
	let have = |s: &mut Session| run(s, "sim.status", json!({}))["simulations"][0]["frames"].as_str().unwrap().to_string();
	set(&mut s, "E", "merge", json!(true));
	assert_eq!(have(&mut s), "1-30");
	set(&mut s, "E", "slow", json!(0.1));
	assert_eq!(have(&mut s), "");
	set(&mut s, "E", "slow", json!(0.0));
	let (g, _) = geometry(&s, "E", 30.0);
	let m = g.mesh.as_ref().unwrap();
	assert_eq!(m.verts(), 4 + 800);
	assert_eq!(m.vec3s("velocity").unwrap()[0], Vec3::ZERO);
	assert!(m.vec3s("velocity").unwrap()[10].length() > 1.0);
	// what blurs: the same corners a little later
	let (d, w) = { let d = e.at(&s.doc, 30.0); let w = World::new(&d); (d, w) };
	let sc = e.evaluate(d, &options(30.0));
	let i = sc.instances.iter().find(|i| i.object == id(&s, "E") && i.mesh.positions.len() == 804).unwrap();
	assert!(e.flies(i));
	let moment = e.motion(&s.doc, &[30.5], &options(30.0)).remove(0);
	let t = e.mesh_in_motion(i, &moment, &options(30.0)).unwrap();
	let far = t.positions[10] - i.mesh.positions[10];
	assert!((far - m.vec3s("velocity").unwrap()[10] * 0.02).length() < 1e-5);
	drop(w);
	// trails: as long as they were told
	set(&mut s, "E", "show", json!("trails"));
	set(&mut s, "E", "trail", json!(0.4));
	set(&mut s, "E", "gravity", json!(0.0));
	let (g, _) = geometry(&s, "E", 60.0);
	let h: &Hair = g.hair.as_ref().unwrap();
	assert_eq!(h.offsets.len(), 101);
	let l = h.points[0..h.offsets[1] as usize].windows(2).map(|w| w[0].distance(w[1])).sum::<f32>();
	let v = 60.0;
	let speed = points_speed(&s, v);
	assert!((l / speed - 0.4).abs() < 0.03, "{l} m at {speed} m/s");
	// a swarm flies the same way after a while, and stays together
	let mut s = session();
	emitter(&mut s, "S", json!({ "count": 150, "emit_start": 1, "emit_end": 1, "life": 0, "motion": "flock", "speed_random": 1.5, "sight": 1.5, "normal_speed": 0, "wander": 0.1 }));
	let order = |f: f64| { let (_, m) = points(&s, "S", f); let v = m.vec3s("velocity").unwrap(); v.iter().map(|v| v.normalize_or_zero()).sum::<Vec3>().length() / v.len() as f32 };
	let (a, b) = (order(2.0), order(90.0));
	assert!(a < 0.4 && b > 0.8, "{a} to {b}");
}
fn points_speed(s: &Session, f: f64) -> f32 {
	let mut s2 = session();
	s2.doc = s.doc.clone();
	set(&mut s2, "E", "show", json!("points"));
	points(&s2, "E", f).1.vec3s("velocity").unwrap()[0].length()
}

#[test]
fn particles_are_the_same_every_time() {
	let _a = ALONE.lock().unwrap_or_else(|e| e.into_inner());
	let mut s = session();
	emitter(&mut s, "E", json!({ "count": 3000, "emit_start": 1, "emit_end": 60, "life": 1.5, "life_random": 0.5, "push": true, "size": 0.03, "jitter": 2.0 }));
	body(&mut s, json!({ "kind": "uv_sphere", "name": "Ball", "radius": 0.5, "location": [0, 0, 1] }), "collision", json!({}));
	empty(&mut s, "Gusts", [0.0; 3], [0.0; 3]);
	run(&mut s, "physics.add", json!({ "objects": ["Gusts"], "kind": "force", "params": { "type": "turbulence" } }));
	fresh(&mut s);
	let a = points(&s, "E", 50.0).0;
	assert!(a.len() > 1000);
	fresh(&mut s);
	Engine::get().threads(1);
	let b = (1..=50).map(|f| points(&s, "E", f as f64).0).next_back().unwrap();
	Engine::get().threads(0);
	assert!(a == b);
	assert!(a.iter().all(|p| p.distance(Vec3::Z) > 0.5), "none is inside the ball");
}

fn strands(s: &Session, f: f64) -> (Vec<Vec<Vec3>>, Hair) {
	let (g, m) = geometry(s, "Head", f);
	let h = g.hair.clone().unwrap();
	(h.offsets.windows(2).map(|w| h.points[w[0] as usize..w[1] as usize].iter().map(|p| m.transform_point3(*p)).collect()).collect(), h)
}
#[test]
fn hair_grows_and_swings() {
	let mut s = session();
	body(&mut s, json!({ "kind": "uv_sphere", "name": "Head", "radius": 0.5, "location": [0, 0, 1] }), "hair_growth", json!({ "count": 200, "length": 0.3, "length_random": 0.0, "random": 0.0, "segments": 6 }));
	let hset = |s: &mut Session, k: &str, v: Json| { run(s, "prop.set", json!({ "path": format!("objects/Head/modifiers/Hair/params/{k}"), "value": v })); };
	let long = |l: &[Vec3]| l.windows(2).map(|w| w[0].distance(w[1])).sum::<f32>();
	let (l, _) = strands(&s, 1.0);
	assert_eq!(l.len(), 200);
	for h in &l {
		assert!((long(h) - 0.3).abs() < 1e-3);
		let n = (h[0] - Vec3::Z).normalize();
		assert!((h[6] - h[0]).normalize().dot(n) > 0.98, "it stands on the skin");
	}
	// children stand between; a clump draws them together at the tip
	hset(&mut s, "children", json!(20));
	let wide = |s: &Session| { let (l, _) = strands(s, 1.0); assert_eq!(l.len(), 200 * 21); let c = &l[200..]; c.iter().map(|h| l[..200].iter().map(|g| g[6].distance(h[6])).fold(f32::MAX, f32::min)).sum::<f32>() / c.len() as f32 };
	let a = wide(&s);
	hset(&mut s, "clump", json!(1.0));
	let b = wide(&s);
	assert!(b < a * 0.1, "{a} {b}");
	hset(&mut s, "curl", json!(0.02));
	hset(&mut s, "rough", json!(0.02));
	let (l, _) = strands(&s, 1.0);
	assert!(l.iter().flatten().all(|p| p.is_finite()));
	for k in ["children", "clump", "curl", "rough"] {
		hset(&mut s, k, json!(0));
	}
	// let go: it hangs down, keeps its length and stays out of the head
	hset(&mut s, "dynamics", json!(true));
	hset(&mut s, "stiffness", json!(0.02));
	hset(&mut s, "stiffness_tip", json!(0.0));
	let (l, _) = strands(&s, 60.0);
	for h in &l {
		assert!((long(h) - 0.3).abs() < 2e-3, "{}", long(h));
		assert!(h.iter().all(|p| p.distance(Vec3::Z) > 0.485), "in the head");
	}
	let side = l.iter().filter(|h| (h[0].z - 1.0).abs() < 0.2).map(|h| h[0].z - h[6].z).collect::<Vec<_>>();
	assert!(side.iter().sum::<f32>() / side.len() as f32 > 0.2, "strands at the sides hang down: {side:?}");
	// the head turns fast, the tips stay behind
	for (f, z) in [(60, 0.0), (64, 1.5)] {
		run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Head/rotation_euler/2"], "frame": f, "value": z, "interp": "linear" }));
	}
	let (m, _) = strands(&s, 62.0);
	let turn = |a: Vec3, b: Vec3| (b.y.atan2(b.x) - a.y.atan2(a.x) + 3.0 * std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
	let (mut root, mut tip, mut n) = (0.0, 0.0, 0.0);
	for (a, b) in l.iter().zip(&m).filter(|x| (x.0[0].z - 1.0).abs() < 0.2) {
		root += turn(a[0], b[0]);
		tip += turn(a[6], b[6]);
		n += 1.0;
	}
	assert!(root / n > 0.7 && tip / n < root / n - 0.1, "root {} tip {}", root / n, tip / n);
}
