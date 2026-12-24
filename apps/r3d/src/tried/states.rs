//! One of everything a person can have open when a command comes.
use r3d_core::*;
use serde_json::{Value as Json, json};

pub struct State {
	pub name: &'static str,
	pub doc: Document,
	pub mode: Mode,
}

/// Twelve numbered pictures of spots in space, taken by a camera that walks past them. Returns the name of all.
fn shot() -> String {
	let mut x = 7u32;
	let mut some = |a: f32, b: f32| {
		x = x.wrapping_mul(1664525).wrapping_add(1013904223);
		a + (b - a) * (x >> 8) as f32 / (1 << 24) as f32
	};
	let spots: Vec<[f32; 5]> = (0..70).map(|_| [some(-3.0, 3.6), some(-2.0, 2.0), some(4.0, 9.0), some(0.4, 1.0), some(0.5, 2.0)]).collect();
	let d = super::folder().join("shot");
	std::fs::create_dir_all(&d).unwrap();
	let (w, h) = (240u32, 160u32);
	for f in 0..12 {
		let (at, turn) = (f as f32 * 0.08, f as f32 * -0.004);
		let mut v = vec![40.0f32; (w * h) as usize];
		for [x, y, z, light, long] in &spots {
			// the lens is as long as the picture is wide
			let (x, z) = ((x - at) * turn.cos() - z * turn.sin(), (x - at) * turn.sin() + z * turn.cos());
			let (cx, cy, r) = (120.0 + x / z * 240.0, 80.0 - y / z * 240.0, 14.0 / z);
			for j in ((cy - r * 7.0).max(0.0) as u32)..((cy + r * 7.0).clamp(0.0, h as f32) as u32) {
				for i in ((cx - r * 7.0).max(0.0) as u32)..((cx + r * 7.0).clamp(0.0, w as f32) as u32) {
					let (a, b) = ((i as f32 + 0.5 - cx) / r, (j as f32 + 0.5 - cy) / r * long.max(0.6));
					v[(j * w + i) as usize] += 170.0 * light * (-0.5 * (a * a + b * b)).exp();
				}
			}
		}
		::image::GrayImage::from_raw(w, h, v.iter().map(|v| v.min(255.0) as u8).collect()).unwrap().save(d.join(format!("shot.{:04}.png", f + 1))).unwrap();
	}
	d.join("shot.0001.png").to_string_lossy().replace('\\', "/")
}

/// Made with commands as far as there are commands.
pub fn all(reg: &std::sync::Arc<Registry>) -> Vec<State> {
	let mut out = Vec::new();
	let mut wrong = Vec::new();
	let mut add = |name: &'static str, l: Vec<(&str, Json)>, more: fn(&mut Session)| {
		let mut s = Session::new(reg.clone());
		let sc = s.doc.active_scene_mut();
		(sc.frame_end, sc.render.width, sc.render.height, sc.render.scale, sc.render.samples) = (12, 48, 32, 100, 2);
		for (id, p) in l {
			if let Err(e) = s.run(id, p) {
				wrong.push(format!("state {name}: {id}: {e:#}"));
			}
		}
		more(&mut s);
		out.push(State { name, mode: s.mode, doc: s.doc });
	};
	let nothing: fn(&mut Session) = |_| ();
	let cube = || ("object.add_mesh", json!({ "kind": "cube", "name": "Cube", "size": 2.0 }));
	let grid = || ("object.add_mesh", json!({ "kind": "grid", "name": "Sheet", "size": 2.0, "segments": 4, "rings": 4 }));
	let mode = |m: &str| ("mode.set", json!({ "mode": m }));

	add("empty", vec![], nothing);
	add(
		"scene",
		vec![
			cube(),
			("material.assign", json!({ "objects": ["Cube"], "material": "Red" })),
			("modifier.add", json!({ "object": "Cube", "kind": "bevel" })),
			("modifier.add", json!({ "object": "Cube", "kind": "array" })),
			("object.add_mesh", json!({ "kind": "uv_sphere", "name": "Ball", "segments": 8, "rings": 6, "location": [3, 0, 0] })),
			("object.parent", json!({ "objects": ["Ball"], "parent": "Cube" })),
			("object.add_empty", json!({ "name": "Aim" })),
			("object.add_light", json!({ "name": "Lamp", "kind": "area", "location": [2, -2, 4] })),
			("object.add_camera", json!({ "name": "Camera", "location": [6, -6, 4], "look_at": [0, 0, 0] })),
			("collection.new", json!({ "name": "Things" })),
			("scene.add_marker", json!({ "name": "Here", "frame": 5 })),
			("object.select", json!({ "objects": ["Cube", "Ball"], "action": "set" })),
		],
		nothing,
	);
	add("selected mesh", vec![cube(), grid(), ("object.select", json!({ "objects": ["Cube"], "action": "set" })), ("object.set_active", json!({ "objects": ["Cube"] }))], nothing);
	add("edit mesh", vec![cube(), ("uv.smart_project", json!({})), mode("edit"), ("mesh.select_all", json!({}))], nothing);
	add(
		"edit part",
		vec![
			grid(),
			("material.assign", json!({ "objects": ["Sheet"], "material": "Red" })),
			("uv.unwrap", json!({ "objects": ["Sheet"] })),
			("shape_key.add", json!({ "object": "Sheet" })),
			("shape_key.add", json!({ "object": "Sheet", "name": "Up" })),
			("weights.add_group", json!({ "object": "Sheet", "group": "Pin" })),
			("weights.add_group", json!({ "object": "Sheet", "group": "Rest", "weight": 0.5, "vertices": [0, 1, 2, 3] })),
			mode("edit"),
			("mesh.select", json!({ "faces": [5, 6] })),
		],
		nothing,
	);
	add("edit nothing selected", vec![cube(), mode("edit"), ("mesh.select_none", json!({}))], nothing);
	add("edit empty mesh", vec![cube(), mode("edit"), ("mesh.select_all", json!({})), ("mesh.delete", json!({ "kind": "verts" }))], nothing);
	add(
		"curve",
		vec![("object.add_curve", json!({ "kind": "bezier", "name": "Way", "cyclic": true })), cube(), ("object.select", json!({ "objects": ["Way"], "action": "set" })), ("object.set_active", json!({ "objects": ["Way"] }))],
		nothing,
	);
	add("edit curve", vec![("object.add_curve", json!({ "kind": "bezier", "name": "Way" })), mode("edit"), ("curve.select_all", json!({}))], nothing);
	add("text", vec![("object.add_text", json!({ "text": "Hello", "name": "Words" }))], nothing);
	let rig = || ("armature.create", json!({ "name": "Rig", "bones": [{ "name": "Low", "head": [0, 0, -1], "tail": [0, 0, 0] }, { "name": "High", "parent": "Low", "tail": [0, 0, 1] }, { "name": "hand.L", "parent": "High", "tail": [0.5, 0, 1.5] }, { "name": "hand.R", "parent": "High", "tail": [-0.5, 0, 1.5] }] }));
	add("edit bones", vec![rig(), mode("edit"), ("bone.select", json!({ "bones": ["High", "hand.L"] }))], nothing);
	add(
		"pose",
		vec![
			cube(),
			rig(),
			("armature.bind", json!({ "meshes": ["Cube"], "armature": "Rig" })),
			("object.set_active", json!({ "objects": ["Rig"] })),
			mode("pose"),
			("bone.select", json!({ "bones": ["High", "hand.L"] })),
			("pose.set", json!({ "bones": ["High"], "rotation": [10, 20, 30] })),
			("anim.insert_key", json!({ "paths": ["objects/Rig/pose/High/rotation_euler", "objects/Rig/pose/High/location"], "frame": 1 })),
			("anim.insert_key", json!({ "paths": ["objects/Rig/pose/High/location"], "frame": 10, "value": [0, 0, 1] })),
		],
		nothing,
	);
	add("lattice", vec![cube(), ("object.add_lattice", json!({ "name": "Cage", "points": [3, 3, 3], "objects": ["Cube"] })), ("object.set_active", json!({ "objects": ["Cage"] })), mode("edit"), ("lattice.select_all", json!({}))], nothing);
	add("sculpt", vec![("object.add_mesh", json!({ "kind": "ico_sphere", "name": "Clay", "subdivisions": 3 })), mode("sculpt")], nothing);
	add("weight paint", vec![grid(), rig(), ("armature.bind", json!({ "meshes": ["Sheet"], "armature": "Rig" })), ("object.set_active", json!({ "objects": ["Sheet"] })), mode("weight_paint")], nothing);
	add(
		"texture paint",
		vec![
			cube(),
			("uv.smart_project", json!({})),
			("material.assign", json!({ "objects": ["Cube"], "material": "Coat" })),
			("paint.setup", json!({ "width": 32, "height": 32, "maps": ["base_color", "roughness", "height"] })),
			("image.new", json!({ "name": "Photo", "width": 8, "height": 8, "color": [0.8, 0.2, 0.1] })),
			mode("texture_paint"),
		],
		nothing,
	);
	add("vertex paint", vec![grid(), ("paint.colors_add", json!({ "object": "Sheet", "name": "Colour" })), mode("vertex_paint")], nothing);
	add(
		"drawing",
		vec![
			("drawing.add", json!({ "name": "Page" })),
			("drawing.add_stroke", json!({ "points": [[0, 0], [1, 0], [1, 1], [0, 1]], "closed": true, "fill": "#ff8800", "name": "Box" })),
			("drawing.add_stroke", json!({ "points": [[-1, 0], [0, 0.4], [2, 0.2]], "name": "Line" })),
			("layer.add", json!({ "name": "Ink" })),
			("drawing.add_stroke", json!({ "points": [[0.2, 0.2], [0.6, 0.9]], "name": "Dash" })),
			("frame.insert", json!({ "frame": 5, "copy": true })),
			mode("draw"),
			("stroke.select", json!({ "strokes": ["*"] })),
		],
		nothing,
	);
	add(
		"material nodes",
		vec![
			cube(),
			("material.assign", json!({ "objects": ["Cube"], "material": "Steel" })),
			("node.build", json!({ "tree": "materials/Steel", "nodes": { "Noise": ["tex_noise", { "Scale": 6 }], "Ramp": ["color_ramp", { "Fac": "@Noise.Fac" }], "Principled BSDF": { "set": { "Base Color": "@Ramp.Color" } } } })),
			("node.select", json!({ "tree": "materials/Steel", "nodes": ["Noise", "Ramp"] })),
		],
		nothing,
	);
	add(
		"geometry nodes",
		vec![
			grid(),
			("nodes.library", json!({ "name": "Scatter on Surface", "objects": ["Sheet"] })),
			("node.build", json!({ "tree": "node_groups/Lift", "kind": "geometry", "nodes": { "Move": ["set_position", { "Geometry": "@Group Input.Geometry", "Offset": [0, 0, 1] }], "Group Input": "group_input", "Group Output": ["group_output", { "Geometry": "@Move.Geometry" }] }, "interface": [{ "name": "Geometry", "kind": "geometry" }, { "name": "Geometry", "kind": "geometry", "output": true }] })),
			("nodes.add", json!({ "objects": ["Sheet"], "group": "Lift" })),
		],
		nothing,
	);
	add("compositor", vec![cube(), ("object.add_camera", json!({ "name": "Camera", "location": [0, -8, 1], "look_at": [0, 0, 0] })), ("comp.setup", json!({})), ("comp.preset", json!({ "preset": "glow" }))], nothing);
	add(
		"strips",
		vec![
			("strip.add", json!({ "kind": "color", "name": "a", "channel": 1, "frame": 1, "length": 10 })),
			("strip.add", json!({ "kind": "color", "name": "b", "channel": 1, "frame": 11, "length": 10, "params": { "color": [0.9, 0.2, 0.1, 1] } })),
			("strip.add", json!({ "kind": "text", "text": "Title", "name": "t", "channel": 2, "frame": 3, "length": 12 })),
			("strip.add", json!({ "kind": "cross", "strips": ["a", "b"], "name": "x" })),
			("strip.select", json!({ "strips": ["a", "t"] })),
		],
		nothing,
	);
	add(
		"physics",
		vec![
			("object.add_mesh", json!({ "kind": "plane", "name": "Floor", "size": 6 })),
			("physics.add", json!({ "objects": ["Floor"], "kind": "rigid_body", "params": { "type": "passive" } })),
			cube(),
			("physics.add", json!({ "objects": ["Cube"], "kind": "rigid_body" })),
			grid(),
			("physics.add", json!({ "objects": ["Sheet"], "kind": "cloth" })),
			("object.add_mesh", json!({ "kind": "plane", "name": "Tap" })),
			("physics.add", json!({ "objects": ["Tap"], "kind": "particles", "params": { "count": 40 } })),
			("object.select", json!({ "objects": ["Cube", "Sheet"], "action": "set" })),
			("scene.set_frame", json!({ "frame": 4 })),
		],
		nothing,
	);
	add(
		"moving",
		vec![
			cube(),
			("anim.insert_key", json!({ "paths": ["objects/Cube/location"], "frame": 1 })),
			("anim.insert_key", json!({ "paths": ["objects/Cube/location"], "frame": 10, "value": [1, 2, 3] })),
			("anim.insert_key", json!({ "paths": ["objects/Cube/rotation_euler/2"], "frame": 5, "value": 1.0 })),
			("object.add_mesh", json!({ "kind": "cube", "name": "Other" })),
			("driver.add", json!({ "path": "objects/Other/location/0", "expression": "frame / 10" })),
			("object.select", json!({ "objects": ["Cube"], "action": "set" })),
			("object.set_active", json!({ "objects": ["Cube"] })),
			("action.push_down", json!({})),
			("anim.insert_key", json!({ "paths": ["objects/Cube/location"], "frame": 3, "value": [0, 0, 1] })),
			("scene.set_frame", json!({ "frame": 4 })),
		],
		nothing,
	);
	add(
		"soft shapes",
		vec![
			("object.add_metaball", json!({ "name": "Drop" })),
			("object.add_metaball", json!({ "name": "Drop", "kind": "ellipsoid", "location": [1, 0, 0] })),
			("object.add_speaker", json!({ "name": "Voice", "location": [0, 2, 0] })),
			("object.add_camera", json!({ "name": "Camera", "location": [0, -8, 1], "look_at": [0, 0, 0] })),
		],
		nothing,
	);
	let film = shot();
	add(
		"tracked film",
		vec![
			cube(),
			("image.open", json!({ "path": film, "sequence": true })),
			("track.detect", json!({ "frame": 1, "count": 40, "pattern": 15.0, "search": 31.0 })),
			("track.follow", json!({ "from": 1 })),
			("track.solve", json!({ "lens": 36.0 })),
			("track.to_scene", json!({ "camera": "Taken", "match_scene": false })),
			("strip.add_image", json!({ "path": film.replace("0001", "####"), "name": "shot" })),
		],
		nothing,
	);
	add("volume and hair", vec![cube()], |s| {
		let cells: Vec<f32> = (0..64).map(|i| (i % 5) as f32 * 0.2).collect();
		let g = Grid { dims: glam::UVec3::splat(4), channels: 1, data: cells.into(), transform: glam::Mat4::IDENTITY };
		let v = s.doc.add(Volume { name: "Cloud".into(), grids: [("density".to_string(), g)].into(), ..Default::default() });
		s.doc.spawn(Object::new("Cloud", Some(v.into())), None);
		let p: Vec<glam::Vec3> = (0..12).map(|i| glam::Vec3::new((i / 4) as f32, 0.0, (i % 4) as f32 * 0.2)).collect();
		let h = s.doc.add(Hair { name: "Fur".into(), points: p.into(), offsets: vec![0, 4, 8, 12].into(), root_radius: 0.01, ..Default::default() });
		let o = s.doc.spawn(Object::new("Fur", Some(h.into())), None);
		let c = s.doc.find::<Object>("Cloud").unwrap();
		s.doc.select_only(&[c, o]);
	});
	assert!(wrong.is_empty(), "{}", wrong.join("\n"));
	out
}
