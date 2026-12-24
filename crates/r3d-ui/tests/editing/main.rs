//! Editing meshes, curves, texture coordinates and modifiers in the window, with mouse and keys.
mod curves;
mod hands;
mod mesh;
mod panels;
mod pictures;
mod uv;

pub use egui::{Modifiers, PointerButton, Pos2, vec2};
pub use glam::Vec3;
pub use r3d_core::{Curve, Mesh, Object, Registry, attr};
pub use r3d_ui::headless::Headless;
pub use serde_json::{Value as Json, json};

pub const LEFT: PointerButton = PointerButton::Primary;
pub const RIGHT: PointerButton = PointerButton::Secondary;

pub fn registry() -> Registry {
	r3d_nodes::init();
	r3d_geom::init();
	r3d_comp::init();
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_render::register(&mut r);
	r3d_geom::register(&mut r);
	r3d_rig::register(&mut r);
	r3d_comp::register(&mut r);
	r3d_track::register(&mut r);
	r
}
pub fn window() -> Headless {
	Headless::new(std::sync::Arc::new(registry()), None, [1500.0, 950.0], 1.0).unwrap()
}
pub fn run(h: &mut Headless, id: &str, p: Json) -> Json {
	h.session().run(id, p).unwrap_or_else(|e| panic!("{id}: {e:#}"))
}
pub fn clean(h: &mut Headless) {
	assert_eq!(h.errors(), Vec::<String>::new());
}
/// Everything in sight, from the front: 1, the right: 3, the top: 7; anything else keeps the direction.
pub fn look(h: &mut Headless, k: &str) {
	let p = h.view().unwrap();
	h.point(p.x, p.y);
	h.key("Home");
	if !k.is_empty() {
		h.key(&format!("Numpad{k}"));
	}
	std::thread::sleep(std::time::Duration::from_millis(200));
	h.frames(3);
	// a little space round it
	h.wheel(-3.0);
	std::thread::sleep(std::time::Duration::from_millis(100));
	h.frames(10);
}
pub fn at(h: &Headless, x: f32, y: f32, z: f32) -> Pos2 {
	h.see(Vec3::new(x, y, z)).expect("in front of the viewer")
}
pub fn click(h: &mut Headless, p: Pos2) {
	h.click(p.x, p.y);
}
/// Click with keys held.
pub fn click_with(h: &mut Headless, p: Pos2, m: Modifiers, b: PointerButton) {
	h.hold(m);
	h.point(p.x, p.y);
	h.button(b, true);
	h.button(b, false);
	h.hold(Modifiers::NONE);
	h.frames(2);
}
pub fn point(h: &mut Headless, p: Pos2) {
	h.point(p.x, p.y);
}
pub fn wheel(h: &mut Headless, y: f32) {
	h.wheel(y);
}
pub fn steps(h: &mut Headless) -> usize {
	h.session().history().0.len()
}
