//! Speed, printed: `cargo test --profile fast -p r3d-rig --test bench -- --ignored --nocapture`.
mod common;
use common::*;
use glam::{Quat, Vec3};
use r3d_anim::edit;
use r3d_core::*;
use r3d_eval::{Evaluator, Options, World};
use serde_json::json;
use std::time::Instant;

fn ms(t: Instant, n: u32) -> f64 {
	t.elapsed().as_secs_f64() * 1e3 / n as f64
}
fn curve(path: String, f: impl Fn(f64) -> f64) -> FCurve {
	let mut c = FCurve { path, ..Default::default() };
	for k in 0..12 {
		edit::insert(&mut c, 1.0 + 10.0 * k as f64, f(k as f64), None);
	}
	r3d_anim::curve::update_handles(&mut c);
	c
}

#[test]
#[ignore]
fn ten_thousand_animated_objects() {
	r3d_rig::init();
	let mut d = Document::new();
	for i in 0..10_000 {
		let mut a = Action::default();
		for (p, k) in [("location", 1.0), ("rotation_euler", 0.3), ("scale", 0.1)] {
			a.curves.extend((0..3).map(|j| curve(format!("{p}/{j}"), |x| (x * 0.7 + i as f64 + j as f64).sin() * k + 1.0)));
		}
		let a = d.actions.add(a);
		let mut o = Object::new(&format!("o{i}"), None);
		o.anim.action = a;
		d.spawn(o, None);
	}
	let e = Evaluator::new();
	let t = Instant::now();
	e.at(&d, 1.0);
	println!("10k objects with 9 curves each: first frame {:.2} ms", ms(t, 1));
	let t = Instant::now();
	for f in 0..100 {
		std::hint::black_box(e.at(&d, 1.0 + f as f64));
	}
	println!("  curves and document {:.3} ms per frame", ms(t, 100));
	let t = Instant::now();
	for f in 0..100 {
		let x = e.at(&d, 1.0 + f as f64);
		std::hint::black_box(World::new(&x));
	}
	println!("  with world matrices {:.3} ms per frame", ms(t, 100));
}

#[test]
#[ignore]
fn five_hundred_bones_and_200k_vertices() {
	r3d_rig::init();
	let mut d = Document::new();
	// ten chains of fifty bones, each inside its own tube of 20k vertices
	let mut arm = Armature::default();
	let (mut p, mut f): (Vec<Vec3>, Vec<Vec<u32>>) = (Vec::new(), Vec::new());
	let (rings, around) = (625u32, 32u32);
	for c in 0..10 {
		let y = c as f32;
		for b in 0..50 {
			arm.bones.push(Bone { name: format!("b{c}.{b:02}"), parent: if b == 0 { String::new() } else { format!("b{c}.{:02}", b - 1) }, connected: b > 0, head: Vec3::new(b as f32 * 0.1, y, 0.0), tail: Vec3::new((b + 1) as f32 * 0.1, y, 0.0), ..Default::default() });
		}
		let base = p.len() as u32;
		for r in 0..rings {
			for a in 0..around {
				let (s, k) = (std::f32::consts::TAU * a as f32 / around as f32).sin_cos();
				p.push(Vec3::new(5.0 * r as f32 / (rings - 1) as f32, y + 0.1 * k, 0.1 * s));
			}
		}
		for r in 0..rings - 1 {
			f.extend((0..around).map(|a| vec![base + r * around + a, base + r * around + (a + 1) % around, base + (r + 1) * around + (a + 1) % around, base + (r + 1) * around + a]));
		}
	}
	let mut m = Mesh::from_faces("skin", p.clone(), &f);
	// four bones per vertex
	for (i, b) in arm.bones.iter().enumerate() {
		let (at, c) = (b.head.x + 0.05, i / 50);
		let w: Vec<f32> = p.iter().enumerate().map(|(v, p)| if v / (rings * around) as usize == c { (1.0 - (p.x - at).abs() / 0.2).max(0.0) } else { 0.0 }).collect();
		m.set_attr(&format!("group:{}", b.name), Domain::Vertex, AttrData::F32(w.into()));
	}
	let mut act = Action::default();
	for b in &arm.bones {
		act.curves.extend((0..4).map(|j| curve(format!("pose/{}/rotation_quaternion/{j}", b.name), |x| Quat::from_rotation_z((x * 0.8).sin() as f32 * 0.05).to_array()[j] as f64)));
	}
	let arm = d.armatures.add(arm);
	let act = d.actions.add(act);
	let mut r = Object::new("Rig", Some(arm.into()));
	r.anim.action = act;
	let r = d.spawn(r, None);
	let m = d.meshes.add(m);
	let o = d.spawn(Object::new("Skin", Some(m.into())), None);
	for (dual, label) in [(false, "linear"), (true, "dual quaternions")] {
		let mut s = Session::new(session().reg.clone());
		s.doc = d.clone();
		s.doc.objects.get_mut(o).unwrap().modifiers.clear();
		run(&mut s, "modifier.add", json!({ "object": "Skin", "kind": "armature", "params": { "object": "Rig", "preserve_volume": dual } }));
		let e = Evaluator::new();
		let opt = |t: f64| Options { time: t, render: false, aspect: 1.0, camera: Id::NONE };
		let one = |t: f64| {
			let x = e.at(&s.doc, t);
			let w = World::new(&x);
			assert_eq!(w.poses[&r].bones.len(), 500);
			e.geometry(&x, &w, o, &opt(t)).unwrap()
		};
		let t = Instant::now();
		one(1.0);
		println!("500 bones, 200k vertices, {label}: first frame {:.1} ms", ms(t, 1));
		let mut l: Vec<f64> = (0..60)
			.map(|f| {
				let t = Instant::now();
				std::hint::black_box(one(2.0 + f as f64));
				ms(t, 1)
			})
			.collect();
		l.sort_by(f64::total_cmp);
		println!("  {:.2} ms per frame, {:.2} at best", l.iter().sum::<f64>() / 60.0, l[0]);
		let t = Instant::now();
		for f in 0..200 {
			let x = e.at(&s.doc, 2.0 + f as f64 * 0.5);
			std::hint::black_box(World::new(&x));
		}
		println!("  of which animation and pose {:.3} ms", ms(t, 200));
		let x = e.at(&s.doc, 40.0);
		let mover = r3d_rig::skin::Mover::new(&x, &World::new(&x), o, &x.objects.get(o).unwrap().modifiers[0], None).unwrap();
		let t = Instant::now();
		for _ in 0..200 {
			std::hint::black_box(mover.go(&p));
		}
		println!("  of which skinning {:.2} ms; the rest makes triangles and normals", ms(t, 200));
	}
}

#[test]
#[ignore]
fn a_crowd_of_rigs() {
	let mut s = session();
	run(&mut s, "rig.humanoid", json!({}));
	run(&mut s, "rig.walk_cycle", json!({}));
	let t = Instant::now();
	for _ in 0..2000 {
		std::hint::black_box(World::new(&s.doc));
	}
	println!("one human of {} bones with IK: {:.3} ms", arm(&s, "Rig").bones.len(), ms(t, 2000));
	for _ in 0..99 {
		run(&mut s, "object.duplicate", json!({ "objects": ["Rig"], "linked": true, "translate": [1, 0, 0] }));
	}
	let e = Evaluator::new();
	e.at(&s.doc, 1.0);
	let t = Instant::now();
	for f in 0..60 {
		let x = e.at(&s.doc, 1.0 + f as f64);
		std::hint::black_box(World::new(&x));
	}
	println!("100 walking humans of {} bones with IK and drivers: {:.2} ms per frame", arm(&s, "Rig").bones.len(), ms(t, 60));
	let t = Instant::now();
	for f in 0..60 {
		std::hint::black_box(e.at(&s.doc, 1.0 + f as f64));
	}
	println!("  of which curves and drivers {:.2} ms", ms(t, 60));
}

/// What the animation editors do all the time, with ten thousand curves and a million keys.
#[test]
#[ignore]
fn editing_a_million_keys() {
	let mut s = session();
	for many in [1usize, 250] {
		let mut d = Document::new();
		let n = 10_000 / many;
		let all: Vec<Id<Object>> = (0..many)
			.map(|o| {
				let curves = (0..n)
					.map(|i| {
						let keys = (0..100).map(|k| Keyframe::new(k as f64 * 5.0, (k as f64 * 0.3 + i as f64).sin())).collect();
						let mut c = FCurve { path: format!("pose/bone{}/{}/{}", i / 9, ["location", "rotation_euler", "scale"][i / 3 % 3], i % 3), group: format!("bone{}", i / 9), keys, ..Default::default() };
						r3d_anim::curve::update_handles(&mut c);
						c
					})
					.collect();
				let mut x = Object::new(&format!("o{o}"), None);
				x.anim.action = d.actions.add(Action { curves, ..Default::default() });
				d.spawn(x, None)
			})
			.collect();
		d.select_only(&all);
		s.doc = d;
		println!("{many} objects");
		let mut go = |label: &str, id: &str, p: serde_json::Value| {
			let mut best = f64::MAX;
			for _ in 0..4 {
				let before = s.snapshot();
				let t = Instant::now();
				s.quiet(id, p.clone()).unwrap();
				best = best.min(ms(t, 1));
				if !id.contains("select") {
					s.restore(before);
				}
			}
			println!("  {label}: {best:.1} ms");
		};
		go("select one curve's keys", "anim.select_keys", json!({ "paths": ["objects/o0/pose/bone0/location/0"] }));
		go("move them", "anim.move_keys", json!({ "frames": 1.5 }));
		go("select a column", "anim.select_keys", json!({ "from": 100, "to": 100 }));
		go("move it", "anim.move_keys", json!({ "frames": 1.5 }));
		go("select everything", "anim.select_keys", json!({ "mode": "all" }));
		go("move everything", "anim.move_keys", json!({ "frames": 1.5 }));
		let e = Evaluator::new();
		let mut l = Vec::new();
		for f in 0..20 {
			s.quiet("anim.move_keys", json!({ "frames": 0.1 })).unwrap();
			let t = Instant::now();
			std::hint::black_box(e.at(&s.doc, f as f64));
			l.push(ms(t, 1));
		}
		l.sort_by(f64::total_cmp);
		println!("  evaluating after a change: {:.1} ms", l[0]);
	}
}
