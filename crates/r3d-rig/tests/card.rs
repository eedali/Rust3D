//! Meshes on bones moved by the graphics card look like those moved on this side, in the window and in the path tracer.
mod common;
use common::*;
use r3d_core::glam::{Mat4, Quat, Vec3};
use r3d_core::*;
use r3d_eval::{Evaluator, Options};
use r3d_geom::prim;
use r3d_render::{Job, Tracer};
use r3d_render::view::{Input, Look, Overlay, Renderer};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::atomic::Ordering::Relaxed;

/// A tube on six bones that bend from frame to frame; `sharp`: with hard edges, and a part that hangs on nothing.
fn rig(sharp: bool) -> (Session, Id<Object>) {
	let mut s = session();
	let bones: Vec<_> = (0..6).map(|i| Bone { name: format!("B{i}"), parent: if i > 0 { format!("B{}", i - 1) } else { String::new() }, connected: i > 0, head: Vec3::Z * i as f32 * 0.5, tail: Vec3::Z * (i + 1) as f32 * 0.5, ..Default::default() }).collect();
	let a = s.doc.add(Armature { bones, ..Default::default() });
	let r = s.doc.spawn(Object::new("Rig", Some(a.into())), None);
	s.doc.get_mut(r).unwrap().pose = (0..6).map(|i| (format!("B{i}"), PoseBone { rotation_mode: RotationMode::Xyz, ..Default::default() })).collect();
	for i in 0..6 {
		for (f, v) in [(1.0, 0.0), (11.0, 0.35 - 0.1 * i as f64), (21.0, -0.2)] {
			run(&mut s, "anim.insert_key", json!({ "paths": [format!("objects/Rig/pose/B{i}/rotation_euler/0")], "frame": f, "value": v }));
		}
	}
	let mut m = prim::cone(0.4, 0.25, 3.0, 40, true);
	let mut pts = Vec::new();
	let mut faces = Vec::new();
	let (n, h) = (40u32, 60u32);
	for k in 0..=h {
		for i in 0..n {
			let a = i as f32 / n as f32 * std::f32::consts::TAU;
			pts.push(Vec3::new(a.cos() * 0.35, a.sin() * 0.35, k as f32 / h as f32 * 3.0));
			if k < h {
				faces.push(vec![k * n + i, k * n + (i + 1) % n, (k + 1) * n + (i + 1) % n, (k + 1) * n + i]);
			}
		}
	}
	m = Mesh { materials: m.materials.clone(), ..Mesh::from_faces("Tube", pts, &faces) };
	prim::shade(&mut m, true);
	if sharp {
		let e = m.edges.len();
		m.set_attr(attr::SHARP_EDGE, Domain::Edge, AttrData::Bool((0..e).map(|i| (i % 7 == 0) as u8).collect()));
	}
	for i in 0..6 {
		let w: Vec<f32> = m.positions.iter().map(|p| if sharp && p.z < 0.3 { 0.0 } else { (1.0 - (p.z * 2.0 - i as f32 - 0.5).abs()).max(0.0) }).collect();
		m.set_attr(&format!("{}B{i}", attr::GROUP), Domain::Vertex, AttrData::F32(w.into()));
	}
	let m = s.doc.add(m);
	let o = s.doc.spawn(Object::new("Tube", Some(m.into())), None);
	run(&mut s, "modifier.add", json!({ "object": "Tube", "kind": "armature", "params": { "object": "objects/Rig" } }));
	let l = s.doc.add(Light { kind: LightKind::Area, power: 300.0, size_x: 1.0, size_y: 1.0, ..Default::default() });
	let mut lamp = Object::new("Lamp", Some(l.into()));
	lamp.set_basis(commands::look_at(Vec3::new(3.0, -4.0, 5.0), Vec3::Z));
	s.doc.spawn(lamp, None);
	let c = s.doc.add(Camera { lens: 40.0, ..Default::default() });
	let mut cam = Object::new("Camera", Some(c.into()));
	cam.set_basis(commands::look_at(Vec3::new(5.0, -4.0, 2.5), Vec3::Z * 1.4));
	let c = s.doc.spawn(cam, None);
	s.doc.active_scene_mut().camera = c;
	(s, o)
}
fn at(time: f64) -> Options {
	Options { time, render: false, aspect: 4.0 / 3.0, camera: Id::NONE }
}
fn off(a: &[f32], b: &[f32]) -> f32 {
	a.iter().zip(b).map(|(a, b)| (a - b).abs()).sum::<f32>() / a.len() as f32
}
#[test]
fn the_same_in_the_window() {
	let mut r = Renderer::new(r3d_render::Gpu::shared().unwrap()).unwrap();
	let look = Look::default();
	let lens = Lens { matrix: Mat4::from_rotation_translation(Quat::from_rotation_x(1.5), Vec3::new(0.0, -7.0, 2.0)), tan: 0.4, near: 0.1, far: 100.0, focus: 7.0, ratio: 1.0, ..Default::default() };
	for sharp in [false, true] {
		let (s, tube) = rig(sharp);
		let mut shots: Vec<BTreeMap<u32, Vec<u8>>> = Vec::new();
		for card in [true, false] {
			let e = Evaluator::new();
			let mut v = r.view((160, 120));
			let mut all = BTreeMap::new();
			for (stamp, f) in [1u32, 6, 11, 17, 6].into_iter().enumerate() {
				// the card comes and goes on the way, as when somebody starts to work on the mesh
				e.card.store(card && f != 17, Relaxed);
				let scene = e.scene(&s.doc, &at(f as f64));
				let t = scene.instances.iter().find(|i| i.object == tube).unwrap().mesh.clone();
				assert_eq!(t.skin.is_some(), card && f != 17);
				r.draw_all(&mut v, &Input { scene: &scene, stamp: stamp as u64, lens, size: (160, 120), look: &look, overlay: &Overlay::default(), edit: None, film: None, hidden: &Default::default(), behind: None }).unwrap();
				assert!(!card || f == 17 || !t.positions.ready(), "frame {f} ({stamp}): nobody asked for the vertices on this side");
				let g = e.geometry(&scene.doc, &scene.world, tube, &at(f as f64)).unwrap();
				all.insert(f * 10 + stamp as u32, r.gpu.read_texture(&v.output).unwrap());
				assert_eq!(g.mesh.as_ref().unwrap().positions, t.whole().positions);
			}
			shots.push(all);
		}
		let first = shots[0].values().next().unwrap().clone();
		for (f, a) in &shots[0] {
			let b = &shots[1][f];
			let other = a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 2).count();
			let since = a.iter().zip(&first).filter(|(a, b)| a.abs_diff(**b) > 2).count();
			println!("frame {f}, sharp {sharp}: {other} of {} differ, {since} since the first", a.len());
			assert!(other * 2000 < a.len(), "{other}");
			assert!(*f == 10 || since * 50 > a.len(), "it does not move");
		}
	}
}
#[test]
fn the_same_in_the_path_tracer() {
	let mut t = Tracer::new(r3d_render::Gpu::shared().unwrap(), std::sync::Arc::new(Evaluator::new())).unwrap();
	let gpu = t.gpu.clone();
	for sharp in [false, true] {
		let (s, _) = rig(sharp);
		for f in [1.0, 11.0, 17.0] {
			let mut shot = |last: bool| {
				let mut r = t.start(&s.doc, Job { width: 128, height: 96, samples: 4, final_quality: last, batch: 1, slices: 1, ..Job::of(&s.doc, f) }).unwrap();
				assert!(r.stage.errors.is_empty(), "{:?}", r.stage.errors);
				t.run(&mut r, &|| false).unwrap();
				t.read(&r).unwrap().wait(&gpu).unwrap()
			};
			let (card, here) = (shot(false), shot(true));
			let (n, c) = (off(&card.normal, &here.normal), off(&card.color, &here.color));
			println!("frame {f}, sharp {sharp}: normals {n}, colours {c}");
			assert!(here.color.iter().any(|c| *c > 0.05));
			assert!(n < 1e-3 && c < 2e-3, "{n} {c}");
		}
	}
}
