//! The asset library in the window: what is there, and putting it into the scene with the mouse.
use egui::PointerButton;
use r3d_core::{Material, Object, Registry};
use r3d_ui::headless::Headless;
use serde_json::{Value as Json, json};
use std::sync::Arc;

fn window() -> Headless {
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_geom::register(&mut r);
	r3d_nodes::register(&mut r);
	r3d_geonodes::register(&mut r);
	r3d_render::register(&mut r);
	let mut h = Headless::new(Arc::new(r), None, [1400.0, 900.0], 1.0).unwrap();
	assert!(h.workspace("Layout"));
	h.frames(2);
	h.show("assets");
	h.frames(3);
	h
}
/// Open the list of categories and click one, after bringing it into sight.
fn choose(h: &mut Headless, place: &str) {
	let p = h.spot("asset-places").expect("the list folded away in a narrow pane");
	h.click(p.x, p.y);
	h.frames(3);
	let top = h.spot("asset-place:").expect("the list of places");
	let at = |h: &Headless| h.spot(&format!("asset-place:{place}")).expect("the category");
	h.point(top.x, top.y + 20.0);
	for _ in 0..40 {
		if at(h).y < top.y + 60.0 {
			break;
		}
		h.wheel(-1.0);
		h.frames(12);
	}
	let p = at(h);
	h.click(p.x, p.y);
	h.frames(2);
}
fn worn(h: &mut Headless, name: &str) -> Vec<String> {
	let d = &h.session().doc;
	let o = d.find::<Object>(name).unwrap();
	let m = d.objects.get(o).unwrap().data_id::<r3d_core::Mesh>().unwrap();
	d.meshes.get(m).unwrap().materials.iter().filter_map(|m| d.materials.get(*m)).map(|m| m.name.clone()).collect()
}
#[test]
fn a_material_is_dropped_on_an_object() {
	let mut h = window();
	h.session().run("object.add_mesh", json!({ "kind": "cube", "name": "Box" })).unwrap();
	h.session().run("object.select", json!({ "action": "none" })).unwrap();
	h.frames(2);
	let at = h.see(glam::Vec3::ZERO).expect("the box is in the view");
	// one category of the materials that come with the program
	choose(&mut h, "Materials/metal");
	let l: Vec<Json> = h.session().run("asset.list", json!({ "within": "Materials/metal/" })).unwrap()["assets"].as_array().unwrap().clone();
	let first = l[0]["id"].as_str().unwrap().to_string();
	let from = h.spot(&format!("asset:{first}")).expect("the first metal");
	h.drag(from, at, PointerButton::Primary);
	assert_eq!(h.errors(), Vec::<String>::new());
	let name = first.rsplit('/').next().unwrap();
	assert_eq!(worn(&mut h, "Box"), [name]);
	// the same one twice is one material
	h.drag(from, at, PointerButton::Primary);
	assert_eq!(h.session().doc.materials.iter().filter(|m| m.1.name.starts_with(name)).count(), 1);
	// beside the box there is nothing to give it to
	h.drag(from, at + egui::Vec2::new(300.0, 0.0), PointerButton::Primary);
	assert_eq!(h.errors().len(), 1);
	h.key("Ctrl+Z");
	assert!(h.session().doc.find::<Material>(name).is_some());
}
#[test]
fn a_group_makes_an_object_where_it_is_dropped() {
	let mut h = window();
	let l: Vec<Json> = h.session().run("asset.list", json!({ "within": "Geometry Nodes/" })).unwrap()["assets"].as_array().unwrap().clone();
	assert!(l.len() > 10);
	let a = l.iter().find(|a| a["tags"] == json!([])).unwrap()["id"].as_str().unwrap().to_string();
	let (place, name) = a.rsplit_once('/').unwrap();
	choose(&mut h, place);
	let from = h.spot(&format!("asset:{a}")).expect("the group");
	let at = h.see(glam::Vec3::new(2.0, -1.0, 0.0)).unwrap();
	h.drag(from, at, PointerButton::Primary);
	assert_eq!(h.errors(), Vec::<String>::new());
	let d = &h.session().doc;
	let o = d.objects.get(d.find::<Object>(name).expect("a new object")).unwrap();
	assert!((o.location - glam::Vec3::new(2.0, -1.0, 0.0)).length() < 0.05, "{}", o.location);
	assert_eq!(o.modifiers.len(), 1);
}
#[test]
fn everything_in_the_library_has_its_picture() {
	let _ = window();
	let l = r3d_core::assets::all();
	let bare: Vec<&str> = l.iter().filter(|a| a.file.is_none() && a.picture.is_none()).map(|a| a.id.as_str()).collect();
	assert!(bare.is_empty(), "run `python tools/asset_sheet.py --new`: {}", bare.join(", "));
}
