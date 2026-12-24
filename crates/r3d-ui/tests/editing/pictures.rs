//! Pictures of what the tools look like while they work: `R3D_PICTURES=folder cargo test -p r3d-ui --test editing pictures -- --ignored`.
use super::*;

fn save(h: &mut Headless, name: &str) {
	let Ok(dir) = std::env::var("R3D_PICTURES") else { return };
	if std::env::var("R3D_ONLY").is_ok_and(|o| !o.split(',').any(|o| name.starts_with(o))) {
		return;
	}
	h.frames(4);
	let (w, k, rgb) = h.picture().unwrap();
	r3d_render::studio::save_rgb(&std::path::Path::new(&dir).join(format!("{name}.png")), w, k, &rgb, r3d_core::FileFormat::Png).unwrap();
	for e in h.errors() {
		eprintln!("{name}: {e}");
	}
}
fn edit(kind: Json) -> Headless {
	let mut h = window();
	run(&mut h, "object.add_mesh", kind);
	run(&mut h, "mode.set", json!({ "mode": "edit" }));
	run(&mut h, "mesh.select_none", json!({}));
	look(&mut h, "");
	h
}

#[test]
#[ignore]
fn pictures() {
	let ball = json!({ "kind": "uv_sphere", "segments": 24, "rings": 12 });
	// ---- the first look
	let mut h = window();
	h.start_scene();
	save(&mut h, "start");
	let p = h.view().unwrap();
	point(&mut h, p);
	h.key("Shift+A");
	save(&mut h, "add_menu");
	h.key("Esc");

	// ---- tools on meshes
	let mut h = edit(ball.clone());
	h.key("2");
	let p = at(&h, 0.4, -0.85, 0.35);
	point(&mut h, p);
	h.key("Ctrl+R");
	h.wheel(2.0);
	save(&mut h, "loop_cut");
	click(&mut h, p);
	point(&mut h, p + vec2(15.0, 22.0));
	save(&mut h, "loop_cut_slide");
	h.key("Enter");
	h.keys(&["Ctrl+B"]);
	h.wheel(2.0);
	point(&mut h, p + vec2(45.0, 32.0));
	save(&mut h, "bevel");
	h.key("Esc");
	h.key("3");
	h.key("Alt+A");
	click(&mut h, p);
	h.key("Ctrl+NumpadAdd");
	h.key("Ctrl+NumpadAdd");
	save(&mut h, "faces");
	h.key("I");
	point(&mut h, p + vec2(25.0, 32.0));
	save(&mut h, "inset");
	h.key("Enter");
	h.key("E");
	point(&mut h, p + vec2(65.0, 52.0));
	save(&mut h, "extrude");
	h.key("Enter");
	h.key("K");
	h.frames(2);
	for q in [vec2(-190.0, -90.0), vec2(-120.0, 60.0), vec2(30.0, 110.0)] {
		click(&mut h, p + q);
	}
	point(&mut h, p + vec2(110.0, 30.0));
	save(&mut h, "knife");
	h.key("Esc");
	h.key("A");
	h.tool("mesh.bisect");
	point(&mut h, p + vec2(-250.0, -120.0));
	h.button(LEFT, true);
	point(&mut h, p + vec2(0.0, 0.0));
	point(&mut h, p + vec2(200.0, 90.0));
	save(&mut h, "bisect");
	h.button(LEFT, false);
	h.tool("select");
	h.key("X");
	save(&mut h, "delete_menu");
	h.key("Esc");
	h.frames(2);
	h.button(RIGHT, true);
	h.button(RIGHT, false);
	save(&mut h, "context_menu");
	h.key("Esc");

	let mut h = edit(json!({ "kind": "grid", "size": 4.0, "segments": 30, "rings": 30 }));
	h.key("1");
	let p = at(&h, 0.0, 0.0, 0.0);
	click(&mut h, p);
	h.keys(&["O", "G", "Z"]);
	h.wheel(-4.0);
	point(&mut h, p - vec2(0.0, 80.0));
	save(&mut h, "proportional");
	h.key("Enter");
	h.key("C");
	h.frames(1);
	save(&mut h, "circle");
	h.key("Esc");

	let mut h = edit(json!({ "kind": "cube", "size": 2.0 }));
	h.key("A");
	run(&mut h, "mesh.subdivide", json!({ "cuts": 1 }));
	h.key("2");
	h.key("Alt+A");
	h.frames(2);
	let p = at(&h, 0.0, -1.0, 0.5);
	click_with(&mut h, p, Modifiers::ALT, LEFT);
	run(&mut h, "mesh.mark_seam", json!({}));
	let p = at(&h, 0.5, -1.0, 0.0);
	click_with(&mut h, p, Modifiers::ALT, LEFT);
	run(&mut h, "mesh.crease", json!({ "value": 1.0 }));
	let p = at(&h, 1.0, -0.5, 1.0);
	click(&mut h, p);
	run(&mut h, "mesh.mark_sharp", json!({}));
	h.key("3");
	h.key("Alt+A");
	let p = at(&h, 0.5, -1.0, 0.5);
	click(&mut h, p);
	h.overlays(&json!({ "face_normals": true, "vert_normals": true, "edge_length": true, "face_area": true, "stats": true, "panel": true }));
	save(&mut h, "overlays");
	h.overlays(&json!({ "face_normals": false, "vert_normals": false, "edge_length": false, "face_area": false, "face_angle": true, "edge_angle": true, "face_orientation": true }));
	save(&mut h, "orientation");
	h.key("Alt+A");
	run(&mut h, "mode.set", json!({ "mode": "object" }));
	run(&mut h, "object.add_mesh", json!({ "kind": "plane", "size": 1.4, "location": [0, -1, 0], "rotation": [90, 0, 0] }));
	run(&mut h, "mode.set", json!({ "mode": "edit" }));
	run(&mut h, "mesh.select_all", json!({}));
	run(&mut h, "mesh.subdivide", json!({ "cuts": 3 }));
	h.overlays(&json!({ "face_angle": false, "edge_angle": false, "face_orientation": false, "panel": false, "retopology": true }));
	save(&mut h, "retopology");

	// ---- curves
	let mut h = window();
	run(&mut h, "object.add_curve", json!({ "kind": "points", "points": [[-2, 0, 0], [-1, 1, 0.5], [0.5, -0.5, 0], [2, 0.6, 0]] }));
	run(&mut h, "mode.set", json!({ "mode": "edit" }));
	run(&mut h, "curve.select_none", json!({}));
	look(&mut h, "");
	let p = at(&h, -1.0, 1.0, 0.5);
	click(&mut h, p);
	h.overlays(&json!({ "curve_normals": true }));
	save(&mut h, "curve");
	h.keys(&["Alt+S"]);
	point(&mut h, p + vec2(90.0, 32.0));
	save(&mut h, "curve_radius");
	h.key("Esc");
	h.tool("curve.draw");
	point(&mut h, p + vec2(-100.0, 100.0));
	h.button(LEFT, true);
	for i in 0..40 {
		point(&mut h, p + vec2(i as f32 * 9.0 - 100.0, 100.0 + (i as f32 * 0.3).sin() * 40.0));
	}
	save(&mut h, "curve_draw");
	h.button(LEFT, false);
	save(&mut h, "curve_drawn");
	let mut h = window();
	run(&mut h, "object.add_text", json!({ "text": "Hello\nRust3D", "extrude": 0.1 }));
	look(&mut h, "");
	run(&mut h, "mode.set", json!({ "mode": "edit" }));
	h.frames(1);
	h.keys(&["Shift+Left", "Shift+Left", "Shift+Left"]);
	save(&mut h, "text");
	let mut h = window();
	run(&mut h, "object.add_lattice", json!({ "points": [3, 3, 4] }));
	run(&mut h, "mode.set", json!({ "mode": "edit" }));
	look(&mut h, "");
	h.key("Alt+A");
	save(&mut h, "lattice");

	// ---- measuring
	let mut h = window();
	h.start_scene();
	look(&mut h, "1");
	h.tool("measure");
	let (a, b) = (at(&h, -1.0, -1.0, 1.0), at(&h, 1.0, -1.0, 1.0));
	h.hold(Modifiers::COMMAND | Modifiers::CTRL);
	h.drag(a, b, LEFT);
	h.hold(Modifiers::NONE);
	let (a, b) = (at(&h, -1.0, -1.0, -1.3), at(&h, 1.0, -1.0, -1.6));
	h.drag(a, b, LEFT);
	let (m, c) = (a.lerp(b, 0.5), at(&h, -0.3, -1.0, -0.4));
	h.drag(m, c, LEFT);
	save(&mut h, "measure");

	// ---- modifiers
	let mut h = window();
	run(&mut h, "object.add_mesh", json!({ "kind": "cube", "name": "A" }));
	run(&mut h, "modifier.add", json!({ "kind": "bevel", "params": { "profile_type": "custom", "segments": 6, "width": 0.3 } }));
	run(&mut h, "modifier.add", json!({ "kind": "boolean" }));
	run(&mut h, "modifier.add", json!({ "kind": "subdivision" }));
	h.properties("modifiers");
	save(&mut h, "modifiers");
	let p = h.spot("add modifier").unwrap();
	click(&mut h, p);
	save(&mut h, "add_modifier");
	h.type_text("so");
	save(&mut h, "add_modifier_search");

	// ---- texture coordinates
	let mut h = window();
	h.workspace("UV Editing");
	run(&mut h, "object.add_mesh", json!({ "kind": "gear" }));
	run(&mut h, "mode.set", json!({ "mode": "edit" }));
	run(&mut h, "mesh.select_all", json!({}));
	run(&mut h, "uv.smart_project", json!({}));
	h.frames(3);
	let p = h.sheet(0.442, 0.292).unwrap();
	point(&mut h, p);
	h.key("Alt+A");
	h.key("4");
	click(&mut h, p);
	save(&mut h, "uv");
	h.key("R");
	point(&mut h, p + vec2(80.0, 40.0));
	save(&mut h, "uv_turn");
	h.key("Esc");
	h.key("N");
	save(&mut h, "uv_sidebar");
	h.key("U");
	save(&mut h, "uv_menu");
	h.key("Esc");
	h.click(420.0, 571.0);
	run(&mut h, "uv.cube_project", json!({}));
	save(&mut h, "uv_stretch");
}
