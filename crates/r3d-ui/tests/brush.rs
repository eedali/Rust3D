//! Sculpting and painting with the mouse, in the 3D view and in the image editor.
use egui::{Modifiers, PointerButton, Pos2, Vec2};
use glam::Vec3;
use r3d_core::{Buf, Mesh, Object, Registry, attr};
use r3d_ui::headless::Headless;
use serde_json::{Value as Json, json};
use std::sync::Arc;

const LEFT: PointerButton = PointerButton::Primary;
const RIGHT: PointerButton = PointerButton::Secondary;
fn window() -> Headless {
	r3d_nodes::init();
	r3d_geom::init();
	r3d_rig::init();
	r3d_paint::init();
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_render::register(&mut r);
	r3d_geom::register(&mut r);
	r3d_nodes::register(&mut r);
	r3d_rig::register(&mut r);
	r3d_paint::register(&mut r);
	Headless::new(Arc::new(r), None, [1400.0, 900.0], 1.0).unwrap()
}
fn run(h: &mut Headless, id: &str, p: Json) -> Json {
	h.session().run(id, p).unwrap_or_else(|e| panic!("{id}: {e:#}"))
}
fn clean(h: &mut Headless) {
	assert_eq!(h.errors(), Vec::<String>::new());
}
/// Nothing but a ball of even squares, seen from the front.
fn ball(h: &mut Headless, levels: u32, mode: &str) -> Pos2 {
	let all: Vec<String> = h.session().doc.objects.iter().map(|o| o.1.name.clone()).collect();
	if !all.is_empty() {
		run(h, "object.select", json!({ "objects": all }));
		run(h, "object.delete", json!({}));
	}
	let s = h.session();
	let mut m = r3d_geom::subdiv::catmull_clark(&r3d_geom::prim::cube(2.0), levels, &Default::default());
	m.positions.make_mut().iter_mut().for_each(|p| *p = p.normalize());
	m.name = "Ball".into();
	let m = s.doc.meshes.add(m);
	s.doc.spawn(Object::new("Ball", Some(m.into())), None);
	run(h, "object.select", json!({ "objects": ["Ball"] }));
	run(h, "mode.set", json!({ "mode": mode }));
	let p = h.view().unwrap();
	h.point(p.x, p.y);
	h.keys(&["Home", "Numpad1"]);
	std::thread::sleep(std::time::Duration::from_millis(200));
	h.frames(3);
	h.see(Vec3::new(0.0, -1.0, 0.0)).unwrap()
}
fn mesh(h: &mut Headless) -> Mesh {
	let d = &h.session().doc;
	d.meshes.get(d.meshes.find("Ball").unwrap()).unwrap().clone()
}
/// How far vertices lie outside (more than 0) or inside the ball, at most.
fn off(m: &Mesh) -> (f32, f32) {
	m.positions.iter().map(|p| p.length() - 1.0).fold((0.0, 0.0), |a, d| (f32::min(a.0, d), f32::max(a.1, d)))
}
/// How far vertices in the middle stand out from the middle of their neighbours, at most.
fn bend(m: &Mesh) -> f32 {
	let mut s = vec![(Vec3::ZERO, 0.0f32); m.verts()];
	for [a, b] in m.edges.iter().map(|e| e.map(|v| v as usize)) {
		s[a] = (s[a].0 + m.positions[b], s[a].1 + 1.0);
		s[b] = (s[b].0 + m.positions[a], s[b].1 + 1.0);
	}
	s.iter().zip(m.positions.iter()).filter(|x| x.1.y < -0.9 && x.1.z.abs() < 0.1).map(|(s, p)| (s.0 / s.1.max(1.0) - *p).dot(p.normalize()).abs()).fold(0.0, f32::max)
}
fn steps(h: &mut Headless) -> usize {
	h.session().history().0.len()
}

#[test]
fn clay_follows_the_mouse() {
	let mut h = window();
	let p = ball(&mut h, 5, "sculpt");
	let old = mesh(&mut h);
	let n = steps(&mut h);
	h.drag(p - Vec2::new(60.0, 0.0), p + Vec2::new(60.0, 0.0), LEFT);
	clean(&mut h);
	assert_eq!(steps(&mut h), n + 1, "a stroke is one step");
	let new = mesh(&mut h);
	let (a, b) = off(&new);
	assert!(b > 0.01 && a > -0.01, "raised by {b}, lowered by {a}");
	// only on the side one sees
	assert!(new.positions.iter().zip(old.positions.iter()).all(|(p, q)| q.y < 0.0 || p == q));
	// the command in the log makes the same stroke
	let l = h.session().log.last().unwrap();
	assert_eq!(l.id, "sculpt.stroke");
	let q = l.params.clone();
	h.key("Ctrl+Z");
	assert!(mesh(&mut h).positions.same(&old.positions) || mesh(&mut h).positions[..] == old.positions[..]);
	run(&mut h, "sculpt.stroke", q);
	let again = mesh(&mut h);
	let far = again.positions.iter().zip(new.positions.iter()).map(|(p, q)| p.distance(*q)).fold(0.0, f32::max);
	assert!(far < 1e-3, "{far}");
	h.key("Ctrl+Z");
	h.frames(2);
	// Ctrl lowers
	h.hold(Modifiers::COMMAND);
	h.drag(p - Vec2::new(60.0, 0.0), p + Vec2::new(60.0, 0.0), LEFT);
	h.hold(Modifiers::NONE);
	let (a, b) = off(&mesh(&mut h));
	assert!(a < -0.01 && b < 0.01, "{a} {b}");
	// Shift evens out
	run(&mut h, "sculpt.filter", json!({ "kind": "random", "strength": 0.02 }));
	h.frames(2);
	let rough = bend(&mesh(&mut h));
	h.hold(Modifiers::SHIFT);
	h.drag(p - Vec2::new(70.0, 0.0), p + Vec2::new(70.0, 0.0), LEFT);
	h.hold(Modifiers::NONE);
	let even = bend(&mesh(&mut h));
	assert!(even < rough * 0.5, "{rough} became {even}");
	clean(&mut h);
	// Esc takes a stroke back
	let was = mesh(&mut h);
	let n = steps(&mut h);
	h.point(p.x, p.y);
	h.button(LEFT, true);
	h.point(p.x + 40.0, p.y);
	assert!(mesh(&mut h).positions[..] != was.positions[..]);
	h.key("Esc");
	h.button(LEFT, false);
	h.frames(2);
	assert!(mesh(&mut h).positions[..] == was.positions[..]);
	assert_eq!(steps(&mut h), n);
}

#[test]
fn brushes_have_keys() {
	let mut h = window();
	let p = ball(&mut h, 5, "sculpt");
	// grab: the surface goes along
	h.key("G");
	h.drag(p, p + Vec2::new(0.0, -80.0), LEFT);
	clean(&mut h);
	let up = mesh(&mut h).positions.iter().filter(|p| p.y < -0.8).map(|p| p.z).fold(f32::MIN, f32::max);
	assert!(h.session().log.last().unwrap().params["brush"] == "grab" && up > 0.4, "{up}");
	h.key("Ctrl+Z");
	h.frames(2);
	// F: another size, and the click does not sculpt
	h.key("V");
	let n = steps(&mut h);
	h.point(p.x, p.y);
	h.key("F");
	h.point(p.x + 100.0, p.y);
	h.click(p.x + 100.0, p.y);
	assert_eq!(steps(&mut h), n);
	h.drag(p, p + Vec2::new(20.0, 0.0), LEFT);
	let l = h.session().log.last().unwrap().params.clone();
	let r = l["radius"].as_f64().unwrap() as f32;
	let one = 1.0 / (h.see(Vec3::X).unwrap().x - h.see(Vec3::ZERO).unwrap().x);
	assert!((r / one - 150.0).abs() < 4.0, "{} points", r / one);
	assert_eq!(l["brush"], "draw");
	// a box of masks, once
	h.key("B");
	h.drag(p - Vec2::splat(50.0), p + Vec2::splat(50.0), LEFT);
	clean(&mut h);
	let m = mesh(&mut h);
	let mask = m.floats(attr::MASK).cloned().unwrap_or_default();
	let n = mask.iter().filter(|x| **x > 0.5).count();
	assert!(n > 20 && n < m.verts() / 2, "{n}");
	assert_eq!(h.session().log.last().unwrap().params["what"], "mask");
	// what is masked stays
	h.drag(p - Vec2::new(20.0, 0.0), p + Vec2::new(20.0, 0.0), LEFT);
	let q = mesh(&mut h);
	assert_eq!(h.session().log.last().unwrap().id, "sculpt.stroke");
	assert!(q.positions.iter().zip(m.positions.iter()).zip(mask.iter()).all(|((a, b), k)| *k < 0.999 || a == b));
	h.key("Alt+M");
	assert!(mesh(&mut h).floats(attr::MASK).is_none_or(|m| m.iter().all(|x| *x == 0.0)));
	// the right button shows all brushes; the first one is Draw
	h.point(p.x, p.y);
	h.button(RIGHT, true);
	h.button(RIGHT, false);
	h.frames(3);
	h.key("Esc");
	h.frames(2);
	clean(&mut h);
	// Ctrl+R
	h.point(p.x, p.y);
	h.key("Ctrl+R");
	clean(&mut h);
	assert!(mesh(&mut h).check().is_ok());
	h.frames(3);
	h.drag(p, p + Vec2::new(30.0, 0.0), LEFT);
	clean(&mut h);
}

#[test]
fn colours_on_vertices() {
	let mut h = window();
	let p = ball(&mut h, 5, "vertex_paint");
	h.drag(p, p + Vec2::new(40.0, 0.0), LEFT);
	clean(&mut h);
	let m = mesh(&mut h);
	let c = m.vec4s(&m.active_color).cloned().unwrap_or_default();
	let red = c.iter().filter(|c| c.x > 0.5 && c.y < 0.2).count();
	assert!(red > 10 && red < c.len() / 3, "{red} of {}", c.len());
	// X: the other colour, white; S: the one under the pointer
	h.point(p.x, p.y);
	h.key("X");
	h.click(p.x, p.y);
	let m = mesh(&mut h);
	let i = (0..m.verts()).min_by(|a, b| m.positions[*a].distance(-Vec3::Y).total_cmp(&m.positions[*b].distance(-Vec3::Y))).unwrap();
	assert!(m.vec4s(&m.active_color).unwrap()[i].y > 0.9);
	h.drag(p + Vec2::new(0.0, 60.0), p + Vec2::new(50.0, 60.0), LEFT);
	clean(&mut h);
}
fn picture(h: &mut Headless, name: &str) -> (usize, Buf<u8>) {
	let d = &h.session().doc;
	let i = d.get(d.find::<r3d_core::Image>(name).unwrap_or_else(|| panic!("{name}: {:?}", d.names(r3d_core::DataKind::Image)))).unwrap();
	let r3d_core::Pixels::U8(b) = &i.pixels else { panic!("8 bit") };
	(i.width as usize, b.clone())
}
fn differ(a: &Buf<u8>, b: &Buf<u8>) -> usize {
	a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0).filter(|(a, b)| a != b).count()
}

#[test]
fn textures_on_the_mesh_and_flat() {
	let mut h = window();
	let p = ball(&mut h, 4, "texture_paint");
	let r = run(&mut h, "paint.setup", json!({ "width": 512 }));
	let name = r["images"][0]["image"].as_str().unwrap().to_string();
	h.frames(3);
	let (w, old) = picture(&mut h, &name);
	assert_eq!(w, 512);
	h.drag(p, p + Vec2::new(60.0, 20.0), LEFT);
	clean(&mut h);
	let (_, new) = picture(&mut h, &name);
	let n = differ(&old, &new);
	assert!(n > 200 && n < 512 * 512 / 4, "{n}");
	h.key("Ctrl+Z");
	assert_eq!(differ(&old, &picture(&mut h, &name).1), 0);
	h.frames(2);
	// the same picture lying flat
	let r = h.image(&name).expect("the picture lies in the image editor");
	let c = r.center();
	h.drag(c, c + Vec2::new(30.0, 0.0), LEFT);
	clean(&mut h);
	let (_, new) = picture(&mut h, &name);
	let hit: Vec<usize> = old.as_chunks::<4>().0.iter().zip(new.as_chunks::<4>().0).enumerate().filter(|(_, (a, b))| a != b).map(|x| x.0).collect();
	assert!(!hit.is_empty());
	let mid = hit.iter().fold(Vec2::ZERO, |s, i| s + Vec2::new((i % w) as f32, (i / w) as f32)) / hit.len() as f32;
	let want = (c + Vec2::new(15.0, 0.0) - r.min) / r.size() * w as f32;
	assert!((mid - want).length() < 12.0, "{mid:?} {want:?}");
	assert_eq!(h.session().log.last().unwrap().params["flat"], true);
	h.key("Ctrl+Z");
	h.frames(2);
	assert_eq!(differ(&old, &picture(&mut h, &name).1), 0);
}

/// nice -n 10 cargo test --profile fast -p r3d-ui --test brush speed -- --ignored --nocapture
#[test]
#[ignore]
fn speed() {
	use std::time::Instant;
	let stroke = |h: &mut Headless, p: Pos2, name: &str| {
		h.point(p.x - 100.0, p.y);
		h.frames(2);
		let t = Instant::now();
		h.button(LEFT, true);
		let first = t.elapsed().as_secs_f64() * 1e3;
		let mut l: Vec<f64> = (0..60)
			.map(|i| {
				let t = Instant::now();
				h.point(p.x - 100.0 + i as f32 * 3.5, p.y + (i as f32 * 0.3).sin() * 20.0);
				t.elapsed().as_secs_f64() * 1e3
			})
			.collect();
		let t = Instant::now();
		h.button(LEFT, false);
		let last = t.elapsed().as_secs_f64() * 1e3;
		l.sort_by(f64::total_cmp);
		println!("{name}: begins in {first:.1} ms, {:.1} ms per picture, worst {:.1}, ends in {last:.1} ms", l[30], l[59]);
		clean(h);
	};
	for (side, name) in [(708, "1M"), (1000, "2M")] {
		let mut h = window();
		let p = ball(&mut h, 2, "sculpt");
		let mut m = r3d_geom::prim::grid(2.0, side, side);
		m.positions.make_mut().iter_mut().for_each(|p| *p = Vec3::new(p.x, -1.0, p.y).normalize());
		m.name = "Ball".into();
		let s = h.session();
		let id = s.doc.meshes.find("Ball").unwrap();
		*s.doc.meshes.get_mut(id).unwrap() = m;
		let t = Instant::now();
		h.frames(3);
		println!("{name}: {} triangles, first pictures in {:.0} ms", mesh(&mut h).triangles(), t.elapsed().as_secs_f64() * 1e3);
		for b in ["draw", "clay_strips", "smooth", "grab", "mask"] {
			h.tool(b);
			stroke(&mut h, p, &format!("  {b}"));
		}
	}
	let mut h = window();
	let p = ball(&mut h, 6, "texture_paint");
	let r = run(&mut h, "paint.setup", json!({ "width": 4096 }));
	h.frames(3);
	stroke(&mut h, p, "4096 x 4096 on the mesh");
	let r = h.image(r["images"][0]["image"].as_str().unwrap()).unwrap();
	stroke(&mut h, r.center(), "4096 x 4096 flat");
}

/// With R3D_SHOTS=folder the window is written there in every mode.
#[test]
fn every_panel_is_drawn() {
	let shots = std::env::var_os("R3D_SHOTS").map(std::path::PathBuf::from);
	let mut h = window();
	for (mode, tools) in [("sculpt", &["clay_strips", "mask"][..]), ("vertex_paint", &["draw"]), ("texture_paint", &["draw", "#fill"]), ("weight_paint", &["mix"])] {
		let p = ball(&mut h, 5, mode);
		h.tab(1);
		if mode == "texture_paint" {
			h.frames(2);
			run(&mut h, "paint.setup", json!({ "width": 512 }));
		}
		for t in tools {
			h.tool(t);
			h.frames(3);
			h.drag(p, p + Vec2::new(70.0, -30.0), LEFT);
			clean(&mut h);
			if let Some(d) = &shots {
				let (w, k, px) = h.picture().unwrap();
				r3d_render::studio::save_rgb(&d.join(format!("{mode}_{}.png", t.trim_start_matches('#'))), w, k, &px, r3d_core::FileFormat::Png).unwrap();
			}
		}
	}
}
