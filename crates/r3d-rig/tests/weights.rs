//! Binding and weights.
mod common;
use common::*;
use glam::Vec3;
use r3d_core::*;
use serde_json::json;

fn sums(m: &Mesh) -> Vec<f32> {
	let g: Vec<_> = m.group_names().iter().map(|g| m.group(g).unwrap().clone()).collect();
	(0..m.verts()).map(|v| g.iter().map(|g| g[v]).sum()).collect()
}
fn bound(method: &str) -> Session {
	let mut s = session();
	body(&mut s);
	sleeve(&mut s, "Sleeve", 0.2, 0.95, 1.5, 0.05, 60);
	run(&mut s, "object.transform", json!({ "objects": ["Rig"], "translate": [0, 0, 1] }));
	run(&mut s, "object.transform", json!({ "objects": ["Sleeve"], "translate": [0, 0, 1] }));
	run(&mut s, "armature.bind", json!({ "meshes": ["Sleeve"], "armature": "Rig", "method": method }));
	s
}
#[test]
fn a_sleeve_follows_the_arm() {
	for method in ["heat", "envelope", "nearest"] {
		let mut s = bound(method);
		let m = mesh(&s, "Sleeve");
		assert!(sums(m).iter().all(|w| (w - 1.0).abs() < 1e-4), "{method}");
		for v in 0..m.verts() {
			assert!(m.group_names().iter().filter(|g| m.group(g).unwrap()[v] > 0.0).count() <= 4);
			// the middle of a bone belongs to it
			let x = m.positions[v].x;
			for (b, at) in [("arm.L", 0.35), ("fore.L", 0.65)] {
				if (x - at).abs() < 0.05 {
					assert!(m.group(b).unwrap()[v] > 0.9, "{method} {b} {x}: {}", m.group(b).unwrap()[v]);
				}
			}
		}
		let rest = shown(&s, "Sleeve");
		assert!(rest.iter().zip(m.positions.iter()).all(|(a, b)| a.distance(*b + Vec3::Z) < 1e-5), "at rest nothing moves");
		run(&mut s, "pose.transform", json!({ "armature": "Rig", "bones": ["fore.L"], "rotate": [0, -90, 0] }));
		let now = shown(&s, "Sleeve");
		// the forearm points up now
		let top = now.iter().fold(Vec3::MIN, |a, b| a.max(*b));
		assert!((top.z - 2.95).abs() < 0.02 && (top.x - 0.55).abs() < 0.03, "{method} {top}");
		// and hangs on the armature as a child
		run(&mut s, "object.transform", json!({ "objects": ["Rig"], "translate": [3, 0, 0] }));
		let there = shown(&s, "Sleeve");
		assert!(now.iter().zip(&there).all(|(a, b)| (*a + Vec3::X * 3.0).distance(*b) < 1e-4));
	}
}
#[test]
fn rest_with_meshes_and_envelopes_without_groups() {
	let mut s = bound("heat");
	run(&mut s, "pose.transform", json!({ "armature": "Rig", "bones": ["fore.L"], "rotate": [20, -60, 0] }));
	let before = shown(&s, "Sleeve");
	run(&mut s, "pose.apply_rest", json!({ "armature": "Rig" }));
	assert!(before.iter().zip(shown(&s, "Sleeve")).all(|(a, b)| a.distance(b) < 1e-4));
	run(&mut s, "weights.remove_group", json!({ "object": "Sleeve", "groups": ["*"] }));
	run(&mut s, "prop.set", json!({ "path": "objects/Sleeve/modifiers/Armature/params/use_envelopes", "value": true }));
	assert!(before.iter().zip(shown(&s, "Sleeve")).all(|(a, b)| a.distance(b) < 1e-4));
	run(&mut s, "pose.transform", json!({ "armature": "Rig", "bones": ["fore.L"], "rotate": [0, 60, 0] }));
	assert!(before.iter().zip(shown(&s, "Sleeve")).any(|(a, b)| a.distance(b) > 0.1));
}
#[test]
fn weights_are_tidied() {
	let mut s = bound("heat");
	let o = json!("Sleeve");
	run(&mut s, "weights.levels", json!({ "object": o, "groups": ["arm.L"], "gain": 0.5, "offset": 0.1 }));
	assert!(sums(mesh(&s, "Sleeve")).iter().any(|w| (w - 1.0).abs() > 0.01));
	run(&mut s, "weights.normalize_all", json!({ "object": o }));
	assert!(sums(mesh(&s, "Sleeve")).iter().all(|w| (w - 1.0).abs() < 1e-4));
	// a locked group is left alone by everything
	run(&mut s, "weights.lock", json!({ "object": o, "groups": ["arm.L"], "mode": "lock" }));
	let old = mesh(&s, "Sleeve").group("arm.L").unwrap().clone();
	run(&mut s, "weights.levels", json!({ "object": o, "groups": ["fore.L"], "gain": 0.3 }));
	run(&mut s, "weights.normalize_all", json!({ "object": o }));
	run(&mut s, "weights.smooth", json!({ "object": o, "groups": ["*"], "repeat": 3 }));
	assert_eq!(old, *mesh(&s, "Sleeve").group("arm.L").unwrap());
	assert!(fails(&mut s, "weights.invert", json!({ "object": o, "groups": ["arm.L"] })).contains("locked"));
	run(&mut s, "weights.lock", json!({ "object": o, "mode": "unlock" }));
	run(&mut s, "weights.limit_total", json!({ "object": o, "limit": 1 }));
	let m = mesh(&s, "Sleeve");
	assert!((0..m.verts()).all(|v| m.group_names().iter().filter(|g| m.group(g).unwrap()[v] > 0.0).count() == 1));
	assert!(sums(m).iter().all(|w| (w - 1.0).abs() < 1e-3));
	run(&mut s, "weights.gradient", json!({ "object": o, "group": "hand.L", "start": [0.2, 0, 1.5], "end": [0.95, 0, 1.5], "weight_start": 0, "weight_end": 1 }));
	let m = mesh(&s, "Sleeve");
	for v in 0..m.verts() {
		assert!((m.group("hand.L").unwrap()[v] - (m.positions[v].x - 0.2) / 0.75).abs() < 1e-4);
	}
	run(&mut s, "weights.quantize", json!({ "object": o, "groups": ["hand.L"], "steps": 2 }));
	assert!(mesh(&s, "Sleeve").group("hand.L").unwrap().iter().all(|w| [0.0, 0.5, 1.0].contains(w)));
	run(&mut s, "weights.clean", json!({ "object": o, "groups": ["hand.L"], "limit": 0.6, "keep_single": false }));
	assert!(mesh(&s, "Sleeve").group("hand.L").unwrap().iter().all(|w| [0.0, 1.0].contains(w)));
	run(&mut s, "weights.set", json!({ "object": o, "group": "hand.L", "weight": 0 }));
	let r = run(&mut s, "weights.remove_group", json!({ "object": o, "unused": true }));
	assert!(r["groups"].as_array().unwrap().iter().any(|g| g == "hand.L"));
	assert!(fails(&mut s, "weights.invert", json!({ "object": o, "groups": ["nose"] })).contains("arm.L"));
	mesh(&s, "Sleeve").check().unwrap();
}
#[test]
fn a_brush_paints() {
	let mut s = bound("heat");
	let o = json!("Sleeve");
	run(&mut s, "weights.set", json!({ "object": o, "group": "hand.L", "weight": 0 }));
	run(&mut s, "weights.normalize_all", json!({ "object": o }));
	let stroke = json!([[0.3, 0, 1.55], [0.4, 0, 1.55]]);
	run(&mut s, "weights.paint", json!({ "object": o, "group": "hand.L", "points": stroke, "radius": 0.06, "falloff": "linear", "strength": 0.5, "normalize": true }));
	let m = mesh(&s, "Sleeve");
	let g = m.group("hand.L").unwrap();
	let mut hit = 0;
	for v in 0..m.verts() {
		let p = m.positions[v];
		let q = Vec3::new(p.x.clamp(0.3, 0.4), 0.0, 1.55);
		let f = (1.0 - p.distance(q) / 0.06).max(0.0) * 0.5;
		assert!((g[v] - f).abs() < 0.02, "{p}: {} {f}", g[v]);
		hit += (f > 0.0) as u32;
	}
	assert!(hit > 10);
	assert!(sums(m).iter().all(|w| (w - 1.0).abs() < 1e-3));
	// on the posed surface the stroke is where the mesh is seen
	run(&mut s, "pose.transform", json!({ "armature": "Rig", "bones": ["arm.L"], "rotate": [0, -90, 0] }));
	let r = run(&mut s, "weights.paint", json!({ "object": o, "group": "hand.L", "points": [[0.2, 0, 1.75]], "radius": 0.08, "posed": true, "mode": "add", "weight": 1 }));
	assert!(r["vertices"].as_u64().unwrap() > 5);
	let r = run(&mut s, "weights.paint", json!({ "object": o, "group": "hand.L", "points": [[0.2, 0, 1.75]], "radius": 0.08 }));
	assert_eq!(r["vertices"], 0);
	// animated: where it is at this frame, also with a modifier that makes more vertices
	run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Rig/pose/arm.L/rotation_quaternion"], "frame": 1 }));
	run(&mut s, "pose.clear", json!({ "armature": "Rig", "bones": ["arm.L"] }));
	run(&mut s, "anim.insert_key", json!({ "paths": ["objects/Rig/pose/arm.L/rotation_quaternion"], "frame": 21 }));
	let m = mesh(&s, "Sleeve").clone();
	let id = s.doc.objects.find("Sleeve").unwrap();
	r3d_geom::modifier::register(Def::new("one_more", "One More", "test"), |_, g| {
		r3d_geom::modifier::on_mesh(g, |m| {
			let p = m.positions.iter().copied().chain([Vec3::splat(9.0)]).collect();
			*m = Mesh::from_faces("more", p, &[[0u32, 1, 2]]);
			Ok(())
		})
	});
	s.doc.objects.get_mut(id).unwrap().modifiers.push(Modifier { kind: "one_more".into(), ..Default::default() });
	assert_eq!(shown(&s, "Sleeve").len(), m.verts() + 1);
	for (f, up) in [(1, true), (21, false)] {
		run(&mut s, "scene.set_frame", json!({ "frame": f }));
		for (p, there) in [([0.2, 0.0, 1.75], up), ([0.4, 0.0, 1.5], !up)] {
			let r = run(&mut s, "weights.paint", json!({ "object": o, "group": "hand.L", "points": [p], "radius": 0.08, "posed": true }));
			assert_eq!(r["vertices"].as_u64().unwrap() > 0, there, "frame {f}, {p:?}");
		}
	}
	s.doc.objects.get_mut(id).unwrap().modifiers.pop();
	assert_eq!(mesh(&s, "Sleeve").verts(), m.verts());
	// away from the eye nothing is painted
	run(&mut s, "weights.paint", json!({ "object": o, "group": "Mask", "points": [[0.8, 0, 1.5]], "radius": 0.1, "facing": [0, 0, 1], "falloff": "constant" }));
	let m = mesh(&s, "Sleeve");
	let g = m.group("Mask").unwrap();
	assert!((0..m.verts()).all(|v| g[v] == 0.0 || m.positions[v].z > 1.499) && g.contains(&1.0));
	run(&mut s, "weights.paint", json!({ "object": o, "group": "Mask", "points": [[0.8, 0, 1.55]], "radius": 0.2, "mode": "blur" }));
	mesh(&s, "Sleeve").check().unwrap();
}
#[test]
fn sides_and_clothes() {
	let mut s = session();
	body(&mut s);
	sleeve(&mut s, "Body", -0.95, 0.95, 1.5, 0.05, 40);
	run(&mut s, "armature.bind", json!({ "meshes": ["Body"], "armature": "Rig" }));
	run(&mut s, "weights.set", json!({ "object": "Body", "group": "arm.R", "weight": 0 }));
	run(&mut s, "weights.set", json!({ "object": "Body", "group": "fore.R", "weight": 0.3 }));
	let r = run(&mut s, "weights.mirror", json!({ "object": "Body" }));
	assert_eq!(r["without_image"], 0);
	let m = mesh(&s, "Body");
	for v in 0..m.verts() {
		let p = m.positions[v];
		let w = (0..m.verts()).find(|w| m.positions[*w].distance(p * Vec3::new(-1.0, 1.0, 1.0)) < 1e-4).unwrap();
		for (a, b) in [("arm.L", "arm.R"), ("fore.L", "fore.R"), ("spine", "spine")] {
			assert!((m.group(a).unwrap()[v] - m.group(b).unwrap()[w]).abs() < 1e-3, "{p} {a}");
		}
	}
	// a finer and wider coat gets nearly the same weights and moves with it
	run(&mut s, "weights.normalize_all", json!({ "object": "Body" }));
	sleeve(&mut s, "Coat", -0.9, 0.9, 1.5, 0.06, 77);
	run(&mut s, "weights.transfer", json!({ "from": "Body", "objects": ["Coat"] }));
	let c = mesh(&s, "Coat");
	assert!(sums(c).iter().all(|w| (w - 1.0).abs() < 1e-3));
	run(&mut s, "pose.transform", json!({ "armature": "Rig", "bones": ["fore.L"], "rotate": [0, -90, 0] }));
	assert!(shown(&s, "Coat").iter().fold(0f32, |a, p| a.max(p.z)) > 1.75);
	run(&mut s, "weights.rename_group", json!({ "object": "Coat", "group": "fore.L", "name": "elbow" }));
	assert!(mesh(&s, "Coat").group("elbow").is_some() && mesh(&s, "Coat").group("fore.L").is_none());
}
