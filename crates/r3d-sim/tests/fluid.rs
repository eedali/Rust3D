//! Smoke, fire and liquid, as commands build them.
mod common;
use common::*;
use glam::Vec3;
use r3d_core::{Session, Volume};
use r3d_eval::{Evaluator, World};
use r3d_sim::engine::Engine;
use serde_json::{Value as Json, json};

fn tank(s: &mut Session, params: Json) {
	body(s, json!({ "kind": "cube", "name": "Tank", "size": 1.0, "location": [0, 0, 0.75] }), "fluid", params);
	let o = id(s, "Tank");
	s.doc.objects.get_mut(o).unwrap().scale.z = 1.5;
}
fn feed(s: &mut Session, name: &str, at: [f32; 3], radius: f32, params: Json) {
	run(s, "object.add_mesh", json!({ "kind": "uv_sphere", "name": name, "radius": radius, "location": at }));
	run(s, "physics.add", json!({ "objects": [name], "kind": "flow", "params": params }));
}
#[track_caller]
fn volume(s: &Session, f: f64) -> Volume {
	let e = Evaluator::new();
	let d = e.at(&s.doc, f);
	let w = World::new(&d);
	let sc = e.evaluate(d.clone(), &options(f));
	assert!(sc.errors.is_empty(), "{:?}", sc.errors);
	let g = e.geometry(&d, &w, id(s, "Tank"), &options(f)).unwrap();
	g.volume.clone().unwrap()
}
fn sum(v: &Volume, n: &str) -> f64 {
	v.grids.get(n).map_or(0.0, |g| g.data.iter().map(|x| *x as f64).sum())
}
/// Mean height of what is there, in the world.
fn height(v: &Volume, s: &Session, n: &str) -> f32 {
	let g = &v.grids[n];
	let m = matrix(&Evaluator::new(), s, "Tank", 1.0) * g.transform;
	let (mut t, mut a) = (0.0f64, 0.0f64);
	for (i, x) in g.data.iter().enumerate() {
		let (nx, ny) = (g.dims.x as usize, g.dims.y as usize);
		let p = m.transform_point3(Vec3::new((i % nx) as f32, (i / nx % ny) as f32, (i / nx / ny) as f32) + 0.5);
		t += p.z as f64 * *x as f64;
		a += *x as f64;
	}
	(t / a) as f32
}

#[test]
fn smoke_rises_round_a_ball() {
	let mut s = session();
	tank(&mut s, json!({ "resolution": 40 }));
	feed(&mut s, "Feed", [0.0, 0.0, 0.2], 0.1, json!({}));
	body(&mut s, json!({ "kind": "uv_sphere", "name": "Ball", "radius": 0.15, "location": [0.03, 0, 0.6] }), "collision", json!({}));
	let a = volume(&s, 1.0);
	assert!((height(&a, &s, "density") - 0.2).abs() < 0.03, "{}", height(&a, &s, "density"));
	let cell = 1.5f64 / 40.0;
	let full = 4.0 / 3.0 * std::f64::consts::PI * 0.001 / cell.powi(3);
	assert!((sum(&a, "density") / full - 1.0).abs() < 0.12, "{} of {full}", sum(&a, "density"));
	let (b, c) = (volume(&s, 20.0), volume(&s, 45.0));
	assert!(sum(&c, "density") > sum(&b, "density") && sum(&b, "density") > sum(&a, "density"));
	assert!(height(&c, &s, "density") > 0.5, "{}", height(&c, &s, "density"));
	// the ball stays clear
	let g = &c.grids["density"];
	let m = matrix(&Evaluator::new(), &s, "Tank", 1.0) * g.transform;
	let (nx, ny) = (g.dims.x as usize, g.dims.y as usize);
	let (mut inside, mut all) = (0.0f32, 0.0f32);
	for (i, x) in g.data.iter().enumerate() {
		let p = m.transform_point3(Vec3::new((i % nx) as f32, (i / nx % ny) as f32, (i / nx / ny) as f32) + 0.5);
		if p.distance(Vec3::new(0.03, 0.0, 0.6)) < 0.15 - cell as f32 {
			inside += x;
		}
		all += x;
	}
	assert!(inside < all * 0.005, "{inside} of {all}");
	assert!(c.grids["velocity"].channels == 3 && c.grids["velocity"].data.iter().any(|v| *v > 0.3));
}

#[test]
fn fire_burns_out_and_smoke_goes_away() {
	let mut s = session();
	tank(&mut s, json!({ "resolution": 32, "dissolve": 0.3, "detail": 2 }));
	feed(&mut s, "Feed", [0.0, 0.0, 0.3], 0.12, json!({ "type": "fire" }));
	run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Feed/physics/Fluid Flow/params/flowing"], "frame": 1, "value": true, "interp": "constant" }));
	run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Feed/physics/Fluid Flow/params/flowing"], "frame": 20, "value": false, "interp": "constant" }));
	let a = volume(&s, 15.0);
	assert!(sum(&a, "flame") > 10.0 && sum(&a, "density") > 10.0, "{} {}", sum(&a, "flame"), sum(&a, "density"));
	let hot = a.grids["temperature"].data.iter().fold(0.0f32, |a, b| a.max(*b));
	assert!(hot > 1500.0 && hot <= 2200.0, "{hot} K");
	let b = volume(&s, 90.0);
	assert!(sum(&b, "flame") < 1.0 && sum(&b, "density") < sum(&a, "density") * 0.1, "{} {}", sum(&b, "flame"), sum(&b, "density"));
}

#[test]
fn a_frame_alone_and_after_others_and_from_disk() {
	let mut s = session();
	tank(&mut s, json!({ "resolution": 28 }));
	feed(&mut s, "Feed", [0.1, 0.0, 0.3], 0.12, json!({ "type": "both", "noise": 0.5 }));
	empty(&mut s, "Gusts", [0.0; 3], [0.0; 3]);
	run(&mut s, "physics.add", json!({ "objects": ["Gusts"], "kind": "force", "params": { "type": "turbulence", "size": 0.3 } }));
	fresh(&mut s);
	let a = volume(&s, 40.0);
	fresh(&mut s);
	Engine::get().threads(1);
	let b = (1..=40).map(|f| volume(&s, f as f64)).next_back().unwrap();
	Engine::get().threads(0);
	assert!(a.grids == b.grids, "the same bits");
	let dir = std::env::temp_dir().join(format!("r3d-fluid-{}", std::process::id()));
	run(&mut s, "sim.bake", json!({ "objects": ["Tank"], "frames": "1-40", "folder": dir }));
	let c = volume(&s, 40.0);
	let _ = std::fs::remove_dir_all(&dir);
	assert!(a.grids == c.grids, "the same from disk");
}

// ---- liquid
fn mesh(s: &Session, f: f64) -> (Vec<Vec3>, Vec<Vec<u32>>) {
	let e = Evaluator::new();
	let d = e.at(&s.doc, f);
	let w = World::new(&d);
	let sc = e.evaluate(d.clone(), &options(f));
	assert!(sc.errors.is_empty(), "{:?}", sc.errors);
	let g = e.geometry(&d, &w, id(s, "Tank"), &options(f)).unwrap();
	let m = g.mesh.as_ref().unwrap();
	let t = w.matrix(id(s, "Tank"));
	(m.positions.iter().map(|p| t.transform_point3(*p)).collect(), (0..m.faces()).map(|f| m.corner_verts[m.face_range(f)].to_vec()).collect())
}
fn litres(m: &(Vec<Vec3>, Vec<Vec<u32>>)) -> f32 {
	m.1.iter().flat_map(|f| (1..f.len() - 1).map(|i| [f[0], f[i], f[i + 1]])).map(|t| { let [a, b, c] = t.map(|i| m.0[i as usize]); a.dot(b.cross(c)) / 6.0 }).sum::<f32>() * 1000.0
}
fn drops(s: &Session, f: f64) -> Vec<Vec3> {
	let e = Evaluator::new();
	let d = e.at(&s.doc, f);
	let w = World::new(&d);
	let g = e.geometry(&d, &w, id(s, "Tank"), &options(f)).unwrap();
	let t = w.matrix(id(s, "Tank"));
	g.points.as_ref().unwrap().positions.iter().map(|p| t.transform_point3(*p)).collect()
}
fn water(s: &mut Session, size: [f32; 3], at: [f32; 3], params: Json) {
	run(s, "object.add_mesh", json!({ "kind": "cube", "name": "Water", "dimensions": size, "location": at }));
	run(s, "physics.add", json!({ "objects": ["Water"], "kind": "flow", "params": params }));
}

#[test]
fn a_dam_breaks_and_the_water_is_all_there() {
	let mut s = session();
	body(&mut s, json!({ "kind": "cube", "name": "Tank", "size": 1.0, "location": [0, 0, 0.5] }), "fluid", json!({ "type": "liquid", "resolution": 24, "show": "both" }));
	water(&mut s, [0.4, 1.0, 0.6], [-0.3, 0.0, 0.3], json!({ "type": "liquid", "when": "start" }));
	let v = 240.0;
	let a = mesh(&s, 1.0);
	assert!((litres(&a) / v - 1.0).abs() < 0.05, "{} litres of {v} at the start", litres(&a));
	let n = drops(&s, 1.0).len();
	assert!((n as f32 / (0.24 * 24.0f32.powi(3) * 8.0) - 1.0).abs() < 0.05, "{n} drops");
	for f in [10.0, 30.0, 60.0] {
		let p = drops(&s, f);
		assert_eq!(p.len(), n);
		assert!(p.iter().all(|p| p.x.abs() <= 0.5 && p.y.abs() <= 0.5 && p.z >= 0.0 && p.z <= 1.0));
		let l = litres(&mesh(&s, f));
		println!("frame {f}: {l} litres");
		assert!((l / v - 1.0).abs() < 0.12, "frame {f}: {l} litres of {v}");
	}
	// in the end it lies flat: 24 cm deep
	let (p, _) = mesh(&s, 140.0);
	let mut top: Vec<f32> = p.iter().filter(|p| p.x.abs() < 0.4 && p.y.abs() < 0.4 && p.z > 0.1).map(|p| p.z).collect();
	let mean = top.iter().sum::<f32>() / top.len() as f32;
	top.sort_by(f32::total_cmp);
	let (lo, hi) = (top[top.len() / 20], top[top.len() * 19 / 20]);
	println!("at the end {mean} m deep, {lo} to {hi}, {} litres", litres(&mesh(&s, 140.0)));
	assert!((mean - 0.24).abs() < 0.012, "{mean} m deep");
	assert!(hi - lo < 0.12, "it still sways a little: {lo} to {hi}");
	assert!((litres(&mesh(&s, 140.0)) / v - 1.0).abs() < 0.05);
}

#[test]
fn a_drop_falls_as_everything_else_and_goes_round_a_ball() {
	let mut s = session();
	body(&mut s, json!({ "kind": "cube", "name": "Tank", "dimensions": [1, 1, 2], "location": [0, 0, 1.0] }), "fluid", json!({ "type": "liquid", "resolution": 32, "show": "points" }));
	run(&mut s, "object.add_mesh", json!({ "kind": "uv_sphere", "name": "Drop", "radius": 0.2, "location": [0, 0, 1.6] }));
	run(&mut s, "physics.add", json!({ "objects": ["Drop"], "kind": "flow", "params": { "type": "liquid", "when": "start" } }));
	body(&mut s, json!({ "kind": "uv_sphere", "name": "Ball", "radius": 0.2, "location": [0.02, 0, 0.6] }), "collision", json!({}));
	let mid = |f: f64| { let p = drops(&s, f); p.iter().map(|p| p.z).sum::<f32>() / p.len() as f32 };
	let a = mid(1.0);
	assert!((a - 1.6).abs() < 0.01);
	for f in [5.0f32, 9.0] {
		let t = (f - 1.0) / 25.0;
		let want = 0.5 * 9.81 * t * t;
		let got = a - mid(f as f64);
		assert!((got / want - 1.0).abs() < 0.04, "frame {f}: fell {got} m, should be {want}");
	}
	for f in [16.0, 20.0, 40.0] {
		let near = drops(&s, f).iter().map(|p| p.distance(Vec3::new(0.02, 0.0, 0.6))).fold(9.0, f32::min);
		assert!(near > 0.19, "frame {f}: {near} from the middle of the ball");
	}
}

#[test]
fn honey_is_slow_and_a_tap_fills_the_tank() {
	let far = |v: f64| {
		let mut s = session();
		body(&mut s, json!({ "kind": "cube", "name": "Tank", "dimensions": [1, 0.25, 0.5], "location": [0, 0, 0.25] }), "fluid", json!({ "type": "liquid", "resolution": 32, "show": "points", "viscosity": v }));
		water(&mut s, [0.3, 0.25, 0.4], [-0.35, 0.0, 0.2], json!({ "type": "liquid", "when": "start" }));
		drops(&s, 12.0).iter().map(|p| p.x).fold(-9.0, f32::max)
	};
	let (water, honey) = (far(0.0), far(0.05));
	assert!(water > 0.35 && honey < 0.1, "{water} {honey}");
	let mut s = session();
	body(&mut s, json!({ "kind": "cube", "name": "Tank", "size": 0.5, "location": [0, 0, 0.25] }), "fluid", json!({ "type": "liquid", "resolution": 24, "show": "points" }));
	run(&mut s, "object.add_mesh", json!({ "kind": "uv_sphere", "name": "Tap", "radius": 0.06, "location": [0, 0, 0.4] }));
	run(&mut s, "physics.add", json!({ "objects": ["Tap"], "kind": "flow", "params": { "type": "liquid", "velocity": [0, 0, -1] } }));
	let n = |f: f64| drops(&s, f).len() as f32 / 8.0 * (0.5f32 / 24.0).powi(3);
	let (a, b) = (n(20.0), n(40.0));
	// a pipe as wide as the ball at a metre per second
	let want = std::f32::consts::PI * 0.0036 * 20.0 / 25.0;
	assert!((b - a) / want > 0.6 && (b - a) / want < 1.5, "{} m³ came, should be about {want}", b - a);
}

#[test]
fn liquid_is_the_same_every_time() {
	let mut s = session();
	body(&mut s, json!({ "kind": "cube", "name": "Tank", "size": 1.0, "location": [0, 0, 0.5] }), "fluid", json!({ "type": "liquid", "resolution": 16, "show": "both", "foam": 2.0 }));
	water(&mut s, [0.4, 1.0, 0.7], [-0.3, 0.0, 0.35], json!({ "type": "liquid", "when": "start" }));
	fresh(&mut s);
	let a = (drops(&s, 25.0), mesh(&s, 25.0));
	assert!(a.0.len() > (0.28 * 4096.0 * 8.0) as usize, "there is foam as well");
	fresh(&mut s);
	Engine::get().threads(1);
	(1..25).for_each(|f| { drops(&s, f as f64); });
	let b = (drops(&s, 25.0), mesh(&s, 25.0));
	Engine::get().threads(0);
	assert!(a.0 == b.0 && a.1.0 == b.1.0);
}

#[test]
fn one_command_makes_it_all() {
	let mut s = session();
	run(&mut s, "object.add_mesh", json!({ "kind": "uv_sphere", "name": "Ball", "radius": 0.5, "location": [1, 2, 3] }));
	let r = run(&mut s, "fluid.setup", json!({ "objects": ["Ball"], "type": "water", "resolution": 24, "material": false, "params": { "splash": 0.5 } }));
	assert_eq!(r["box"], "Fluid");
	assert!(s.doc.objects.get(id(&s, "Ball")).unwrap().hide_render);
	let made = run(&mut s, "sim.to_mesh", json!({ "objects": ["Fluid"], "frame": 6 }))["objects"][0].as_str().unwrap().to_string();
	let m = s.doc.meshes.get(s.doc.objects.get(id(&s, &made)).unwrap().data_id::<r3d_core::Mesh>().unwrap()).unwrap();
	let v = (0..m.faces()).flat_map(|f| { let l = m.face_verts(f); (1..l.len() - 1).map(|i| [l[0], l[i], l[i + 1]]).collect::<Vec<_>>() }).map(|t| { let [a, b, c] = t.map(|i| m.positions[i as usize]); a.dot(b.cross(c)) / 6.0 }).sum::<f32>();
	assert!((v / 0.52 - 1.0).abs() < 0.15, "{v} m³ of water");
	run(&mut s, "object.add_mesh", json!({ "kind": "uv_sphere", "name": "Log", "radius": 0.2 }));
	run(&mut s, "fluid.setup", json!({ "objects": ["Log"], "type": "fire", "resolution": 24, "material": false }));
	let e = Evaluator::new();
	let d = e.at(&s.doc, 12.0);
	let g = e.geometry(&d, &World::new(&d), id(&s, "Fluid.001"), &options(12.0)).unwrap();
	assert!(sum(g.volume.as_ref().unwrap(), "flame") > 1.0);
	let e = s.run("modifier.apply", json!({ "object": "Fluid" })).unwrap_err().to_string();
	assert!(e.contains("sim.to_mesh"), "{e}");
}
