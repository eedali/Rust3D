//! Cloth and soft bodies against what the real thing does.
mod common;
use common::*;
use glam::Vec3;
use r3d_core::{AttrData, Domain, Mesh, Session, attr};
use r3d_eval::Evaluator;
use r3d_sim::engine::Engine;
use serde_json::{Value as Json, json};
use std::sync::Mutex;
static ALONE: Mutex<()> = Mutex::new(());

/// Weights for a vertex group from the places of the vertices.
fn group(s: &mut Session, o: &str, name: &str, f: impl Fn(Vec3) -> f32) {
	let m = s.doc.objects.get(id(s, o)).unwrap().data_id::<Mesh>().unwrap();
	let m = s.doc.meshes.get_mut(m).unwrap();
	let w: Vec<f32> = m.positions.iter().map(|p| f(*p)).collect();
	m.set_attr(&format!("{}{name}", attr::GROUP), Domain::Vertex, AttrData::F32(w.into()));
}
/// A square cloth of a metre, lying at z.
fn square(s: &mut Session, name: &str, n: usize, z: f32, params: Json) {
	let mut p = json!({ "substeps": 20 });
	p.as_object_mut().unwrap().extend(params.as_object().unwrap().clone());
	body(s, json!({ "kind": "grid", "name": name, "size": 1.0, "segments": n, "rings": n, "location": [0, 0, z] }), "cloth", p);
}
/// Length of the way along the column of vertices that starts at `a`, one row apart.
fn way(p: &[Vec3], row: usize, col: usize) -> f32 {
	(0..row - 1).map(|i| p[i * row + col].distance(p[(i + 1) * row + col])).sum()
}

#[test]
fn hung_up_it_keeps_its_length() {
	let mut s = session();
	square(&mut s, "Cloth", 50, 2.0, json!({ "pin_group": "pin" }));
	group(&mut s, "Cloth", "pin", |p| if p.y > 0.499 { 1.0 } else { 0.0 });
	let e = Evaluator::new();
	let a = verts(&e, &s, "Cloth", 1.0);
	let row = 51;
	for f in [15.0, 40.0, 100.0] {
		let p = verts(&e, &s, "Cloth", f);
		for c in [0, 25, 50] {
			let l = way(&p, row, c);
			assert!((l - 1.0).abs() < 0.03, "frame {f}: a metre of cloth is {l} m long");
		}
		// what is pinned stays, to the bit; everything else is below it
		for (a, p) in a.iter().zip(&p).filter(|x| x.0.y > 0.499) {
			assert_eq!(a, p);
		}
	}
	let p = verts(&e, &s, "Cloth", 100.0);
	let low = p.iter().map(|p| p.z).fold(f32::MAX, f32::min);
	assert!((low - 1.0).abs() < 0.05, "it hangs down a metre: {low}");
}

#[test]
fn over_a_ball_it_stays_outside() {
	let mut s = session();
	square(&mut s, "Cloth", 60, 0.62, json!({}));
	body(&mut s, json!({ "kind": "uv_sphere", "name": "Ball", "radius": 0.3, "segments": 64, "rings": 32, "location": [0.04, 0.02, 0.3] }), "collision", json!({ "thickness": 0.004 }));
	run(&mut s, "physics.preset", json!({ "objects": ["Cloth"], "preset": "silk" }));
	let e = Evaluator::new();
	for f in [10.0, 20.0, 40.0, 80.0] {
		let p = verts(&e, &s, "Cloth", f);
		let near = p.iter().map(|p| p.distance(Vec3::new(0.04, 0.02, 0.3))).fold(f32::MAX, f32::min);
		assert!(near > 0.299, "frame {f}: {near}");
	}
	let p = verts(&e, &s, "Cloth", 80.0);
	let (lo, hi) = p.iter().fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.z), a.1.max(p.z)));
	assert!(hi < 0.62 && hi > 0.59 && lo < 0.35, "it hangs over the ball: {lo} to {hi}");
}

#[test]
fn a_strip_bends_as_much_as_the_formula_says() {
	// a strip 0.2 m long, clamped at one end, sags by w L⁴ / 8 D for small angles, with w its weight per area
	let mut s = session();
	let (l, d, mass) = (0.2f32, 2e-3f32, 0.2f32);
	body(&mut s, json!({ "kind": "grid", "name": "Strip", "size": 1.0, "segments": 22, "rings": 5 }), "cloth", json!({ "substeps": 40, "bend": d, "mass": mass, "pin_group": "pin", "slow": 8.0, "air": 0.0, "stretch": 20000 }));
	let m = s.doc.objects.get(id(&s, "Strip")).unwrap().data_id::<Mesh>().unwrap();
	s.doc.meshes.get_mut(m).unwrap().positions.make_mut().iter_mut().for_each(|p| *p = Vec3::new((p.x + 0.5) * l * 1.1 - l * 0.1, p.y * 0.05, 0.0));
	// two rows hold place and direction
	group(&mut s, "Strip", "pin", |p| if p.x < 1e-4 { 1.0 } else { 0.0 });
	s.doc.active_scene_mut().gravity = Vec3::new(0.0, 0.0, -1.0);
	let mut off = 0.0f32;
	let want = mass * l.powi(4) / (8.0 * d);
	// neither the steps nor the stiffness may change what comes out
	for (steps, d, g) in [(20, d, 1.0), (40, d, 1.0), (40, d * 10.0, 10.0), (40, d * 0.1, 0.1), (150, d, 1.0)] {
		for (k, v) in [("substeps", json!(steps)), ("bend", json!(d))] {
			run(&mut s, "prop.set", json!({ "path": format!("objects/Strip/modifiers/Cloth/params/{k}"), "value": v }));
		}
		s.doc.active_scene_mut().gravity = Vec3::new(0.0, 0.0, -g);
		let p = verts(&Evaluator::new(), &s, "Strip", 100.0);
		let tip = -p.iter().skip(22).step_by(23).map(|p| p.z).sum::<f32>() / 6.0;
		println!("{steps} steps, D = {d}: {tip} m, should be {want}");
		off = off.max((tip / want).ln().abs());
	}
	assert!(off < 0.3);
}

#[test]
fn wind_pressure_seams_and_letting_go() {
	let mut s = session();
	square(&mut s, "Flag", 20, 2.0, json!({ "pin_group": "pin" }));
	group(&mut s, "Flag", "pin", |p| if p.y > 0.499 { 1.0 } else { 0.0 });
	empty(&mut s, "Wind", [0.0; 3], [-90.0, 0.0, 0.0]);
	run(&mut s, "physics.add", json!({ "objects": ["Wind"], "kind": "force", "params": { "type": "wind", "strength": 12 } }));
	let e = Evaluator::new();
	let mid = |p: Vec<Vec3>| p.iter().sum::<Vec3>() / p.len() as f32;
	let blown = mid(verts(&e, &s, "Flag", 60.0));
	assert!(blown.y > 0.6, "the wind along +Y lifts it: {blown}");
	run(&mut s, "prop.set", json!({ "path": "objects/Flag/modifiers/Cloth/params/forces", "value": 0.0 }));
	assert!(mid(verts(&e, &s, "Flag", 60.0)).y < 0.55);
	// let go at frame 20 it falls
	for (f, on) in [(1, true), (20, false)] {
		run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Flag/modifiers/Cloth/params/pinned"], "frame": f, "value": on }));
	}
	assert!(mid(verts(&e, &s, "Flag", 45.0)).z < 0.0);
	// a cushion: closed, blown up, and as large as it was asked to be
	body(&mut s, json!({ "kind": "cube", "name": "Cushion", "size": 0.5, "location": [5, 0, 5] }), "cloth", json!({ "inflate": 1.0, "gravity": 0.0, "stretch": 200, "shear": 50 }));
	run(&mut s, "modifier.add", json!({ "object": "Cushion", "kind": "subdivision", "params": { "levels": 3, "render_levels": 3, "subdivision_type": "simple" } }));
	let c = id(&s, "Cushion");
	s.doc.objects.get_mut(c).unwrap().modifiers.rotate_left(1);
	run(&mut s, "prop.set", json!({ "path": "objects/Cushion/modifiers/Cloth/params/inflate", "value": 1.3 }));
	let vol = |e: &Evaluator, s: &Session, n: &str, f: f64| {
		let d = e.at(&s.doc, f);
		let g = e.geometry(&d, &r3d_eval::World::new(&d), id(s, n), &options(f)).unwrap();
		let m = g.mesh.as_ref().unwrap();
		r3d_geom::parts::volume(&m.positions, &m.tris().0.iter().map(|t| t.map(|c| m.corner_verts[c as usize])).collect::<Vec<_>>()) as f32
	};
	let (a, b) = (vol(&e, &s, "Cushion", 1.0), vol(&e, &s, "Cushion", 40.0));
	assert!((b / a - 1.3).abs() < 0.02, "{a} became {b}");
	// two squares and a seam
	let m = Mesh::from_faces("Two", vec![Vec3::new(-1.0, 0.0, 0.0), Vec3::new(-0.5, 0.0, 0.0), Vec3::new(-0.5, 1.0, 0.0), Vec3::new(-1.0, 1.0, 0.0), Vec3::new(0.5, 0.0, 0.0), Vec3::new(1.0, 0.0, 0.0), Vec3::new(1.0, 1.0, 0.0), Vec3::new(0.5, 1.0, 0.0)], &[[0u32, 1, 2, 3], [4, 5, 6, 7]]);
	run(&mut s, "object.add_mesh", json!({ "kind": "plane", "name": "Two" }));
	let d = s.doc.objects.get(id(&s, "Two")).unwrap().data_id::<Mesh>().unwrap();
	let mut m = m;
	m.rebuild_edges(&[[1, 4], [2, 7]]);
	*s.doc.meshes.get_mut(d).unwrap() = m;
	run(&mut s, "physics.add", json!({ "objects": ["Two"], "kind": "cloth", "params": { "sewing": true, "sew_speed": 2.0, "gravity": 0.0 } }));
	let p = verts(&e, &s, "Two", 40.0);
	assert!(p[1].distance(p[4]) < 0.01 && p[2].distance(p[7]) < 0.01, "the seam is shut: {p:?}");
}

#[test]
fn folds_do_not_go_through_each_other() {
	let mut s = session();
	// a strip standing on its edge folds onto itself
	square(&mut s, "Pile", 40, 1.2, json!({ "self_collision": true }));
	let o = id(&s, "Pile");
	s.doc.objects.get_mut(o).unwrap().rotation_euler.x = 1.52;
	body(&mut s, json!({ "kind": "cube", "name": "Floor", "dimensions": [10, 10, 1], "location": [0, 0, -0.5] }), "collision", json!({}));
	let e = Evaluator::new();
	let p = verts(&e, &s, "Pile", 80.0);
	let edge = 1.0 / 40.0;
	let mut near = f32::MAX;
	for i in 0..p.len() {
		for j in 0..i {
			let (dx, dy) = ((i % 41).abs_diff(j % 41), (i / 41).abs_diff(j / 41));
			if dx + dy > 3 {
				near = near.min(p[i].distance(p[j]));
			}
		}
	}
	assert!(near > edge * 0.5, "two layers came as near as {near}");
	assert!(p.iter().all(|p| p.z > 0.0), "nothing sinks into the floor");
}

#[test]
fn a_soft_cube_lands_and_keeps_its_volume() {
	let mut s = session();
	body(&mut s, json!({ "kind": "cube", "name": "Floor", "dimensions": [10, 10, 1], "location": [0, 0, -0.5] }), "collision", json!({}));
	body(&mut s, json!({ "kind": "rounded_cube", "name": "Jelly", "size": 0.5, "location": [0, 0, 0.35] }), "soft_body", json!({ "resolution": 8, "stiffness": 30000, "squash": 0.49 }));
	let e = Evaluator::new();
	let vol = |f: f64| {
		let d = e.at(&s.doc, f);
		let g = e.geometry(&d, &r3d_eval::World::new(&d), id(&s, "Jelly"), &options(f)).unwrap();
		let m = g.mesh.as_ref().unwrap();
		r3d_geom::parts::volume(&m.positions, &m.tris().0.iter().map(|t| t.map(|c| m.corner_verts[c as usize])).collect::<Vec<_>>())
	};
	let v = vol(1.0);
	// pressed together while it hits the floor, itself again afterwards
	for (f, off) in [(6.0, 0.08), (8.0, 0.08), (15.0, 0.06), (90.0, 0.015)] {
		assert!((vol(f) / v - 1.0).abs() < off, "frame {f}: {} of the volume", vol(f) / v);
	}
	let p = verts(&e, &s, "Jelly", 90.0);
	let (lo, hi) = p.iter().fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.z), a.1.max(p.z)));
	assert!(lo > 0.0 && lo < 0.03 && hi > 0.45 && hi < 0.53, "it stands on the floor: {lo} to {hi}");
}

#[test]
fn one_thread_and_many_and_a_jump_give_the_same() {
	let _a = ALONE.lock().unwrap_or_else(|e| e.into_inner());
	let mut s = session();
	square(&mut s, "Cloth", 60, 0.62, json!({ "self_collision": true }));
	body(&mut s, json!({ "kind": "uv_sphere", "name": "Ball", "radius": 0.3, "location": [0, 0, 0.3] }), "collision", json!({}));
	body(&mut s, json!({ "kind": "ico_sphere", "name": "Soft", "radius": 0.2, "location": [2, 0, 1] }), "soft_body", json!({}));
	empty(&mut s, "Gusts", [0.0; 3], [0.0; 3]);
	run(&mut s, "physics.add", json!({ "objects": ["Gusts"], "kind": "force", "params": { "type": "turbulence" } }));
	let look = |s: &Session, f: f64| { let e = Evaluator::new(); [verts(&e, s, "Cloth", f), verts(&e, s, "Soft", f)].concat() };
	fresh(&mut s);
	let a = look(&s, 40.0);
	fresh(&mut s);
	Engine::get().threads(1);
	let b = (1..=40).map(|f| look(&s, f as f64)).next_back().unwrap();
	Engine::get().threads(0);
	assert!(a == b);
	fresh(&mut s);
	look(&s, 11.0);
	assert!(a == look(&s, 40.0));
}

#[test]
fn shapes_can_be_kept() {
	let mut s = session();
	square(&mut s, "Cloth", 12, 1.0, json!({}));
	let e = Evaluator::new();
	let want = verts(&e, &s, "Cloth", 21.0);
	let r = run(&mut s, "sim.to_shape_keys", json!({ "objects": ["Cloth"], "frames": "1-31", "step": 5 }));
	assert_eq!(r[0]["shapes"], 7, "{r}");
	let got = verts(&e, &s, "Cloth", 21.0);
	assert!(want.iter().zip(&got).all(|(a, b)| a.distance(*b) < 1e-4));
}
