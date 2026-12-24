//! Parts of other projects: copied, linked, and kept as assets.
use r3d_core::glam::Vec3;
use r3d_core::*;
use serde_json::{Value as Json, json};
use std::path::PathBuf;
use std::sync::Arc;

fn session() -> Session {
	let mut r = Registry::default();
	commands::register(&mut r);
	Session::new(Arc::new(r))
}
fn folder(n: &str) -> PathBuf {
	let d = std::env::temp_dir().join(format!("r3d-library-{n}-{}", std::process::id()));
	let _ = std::fs::remove_dir_all(&d);
	std::fs::create_dir_all(&d).unwrap();
	d
}
fn run(s: &mut Session, id: &str, p: Json) -> Json {
	s.run(id, p.clone()).unwrap_or_else(|e| panic!("{id} {p}: {e:#}"))
}
fn cube(s: &mut Session, name: &str, at: [f32; 3]) {
	let p = (0..8).map(|i| Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2 & 1) as f32) * 2.0 - 1.0).collect();
	let m = Mesh::from_faces(name, p, &[[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]]);
	commands::put_mesh(s, name, m, false, at.into()).unwrap();
}
fn at(s: &Session, n: &str) -> Vec3 {
	s.doc.objects.get(s.doc.find(n).unwrap_or_else(|| panic!("no {n}"))).unwrap().location
}
/// A chair of two parts in a room, and a lamp.
fn furniture(p: &std::path::Path) -> Session {
	let mut s = session();
	run(&mut s, "file.new", json!({ "empty": true }));
	run(&mut s, "object.add_empty", json!({ "name": "Room", "location": [10, 0, 0] }));
	cube(&mut s, "Seat", [10.0, 0.0, 1.0]);
	cube(&mut s, "Back", [10.0, 1.0, 2.0]);
	cube(&mut s, "Lamp", [0.0, 0.0, 0.0]);
	run(&mut s, "material.assign", json!({ "material": "Oak", "objects": ["Seat", "Back"] }));
	let id = |s: &Session, n: &str| s.doc.find::<Object>(n).unwrap();
	let (room, seat, back) = (id(&s, "Room"), id(&s, "Seat"), id(&s, "Back"));
	for (c, p) in [(seat, room), (back, seat)] {
		let i = s.doc.world_matrix(p).inverse();
		let o = s.doc.get_mut(c).unwrap();
		(o.parent, o.parent_inverse) = (p, i);
	}
	s.save(p).unwrap();
	s
}

#[test]
fn parts_are_copied_with_what_they_need() {
	let d = folder("copy");
	let f = d.join("furniture.r3d");
	furniture(&f);
	let mut s = session();
	run(&mut s, "file.new", json!({ "empty": true }));
	run(&mut s, "object.add_empty", json!({ "name": "Back" }));
	let c = run(&mut s, "library.contents", json!({ "path": f }));
	assert_eq!(c["materials"], json!(["Oak"]));
	assert_eq!(c["objects"].as_array().unwrap().len(), 4);
	let r = run(&mut s, "library.append", json!({ "path": f, "items": ["objects/Seat"], "location": [0, 5, 0] }));
	assert_eq!(r["brought"][0]["object"], "Seat");
	// the part below it came along under another name, the parent and the lamp did not
	assert!(s.doc.find::<Object>("Back.001").is_some() && s.doc.find::<Object>("Room").is_none() && s.doc.find::<Object>("Lamp").is_none());
	assert_eq!(at(&s, "Seat"), Vec3::Y * 5.0);
	let w = |n: &str| s.doc.world_matrix(s.doc.find(n).unwrap()).w_axis.truncate();
	assert!((w("Back.001") - w("Seat") - Vec3::new(0.0, 1.0, 1.0)).length() < 1e-5, "{} {}", w("Back.001"), w("Seat"));
	// once more: new objects, the same material and meshes
	run(&mut s, "library.append", json!({ "path": f, "items": ["objects/Seat"] }));
	assert_eq!((s.doc.materials.len(), s.doc.meshes.len(), s.doc.objects.len()), (1, 2, 5));
	assert!(s.run("library.append", json!({ "path": f, "items": ["objects/Table"] })).unwrap_err().to_string().contains("no objects/Table"));
	std::fs::remove_dir_all(d).unwrap();
}

/// A linked part changes when its file does; its place here and what uses it stay.
#[test]
fn links_follow_their_file() {
	let d = folder("link");
	let f = d.join("furniture.r3d");
	let mut src = furniture(&f);
	let mut s = session();
	run(&mut s, "file.new", json!({ "empty": true }));
	let home = d.join("house.r3d");
	s.save(&home).unwrap();
	run(&mut s, "library.link", json!({ "path": "//furniture.r3d", "items": ["objects/Seat"], "location": [3, 0, 0] }));
	run(&mut s, "library.link", json!({ "path": "//furniture.r3d", "items": ["materials/Oak"], "objects": [] }));
	cube(&mut s, "Mine", [0.0, 0.0, 0.0]);
	let oak = s.doc.materials.iter().map(|m| m.1.name.clone()).collect::<Vec<_>>();
	run(&mut s, "material.assign", json!({ "material": oak[0], "objects": ["Mine"] }));
	s.save(&home).unwrap();

	// the source changes: another shape, a new leg, a finer material
	cube(&mut src, "Leg", [0.0, 0.0, 0.0]);
	let (leg, seat) = (src.doc.find::<Object>("Leg").unwrap(), src.doc.find::<Object>("Seat").unwrap());
	src.doc.get_mut(leg).unwrap().parent = seat;
	let m = src.doc.objects.get(seat).unwrap().data_id::<Mesh>().unwrap();
	src.doc.get_mut(m).unwrap().positions = src.doc.get(m).unwrap().positions.iter().map(|p| *p * 2.0).collect::<Vec<_>>().into();
	let k = src.doc.find::<Material>("Oak").unwrap();
	src.doc.get_mut(k).unwrap().props.insert("age".into(), Value::Int(7));
	std::thread::sleep(std::time::Duration::from_millis(20));
	src.save(&f).unwrap();

	let mut t = session();
	run(&mut t, "file.open", json!({ "path": home }));
	assert_eq!(at(&t, "Seat"), Vec3::X * 3.0);
	assert!(t.doc.find::<Object>("Leg").is_some());
	assert!(t.doc.scene_objects(t.doc.scene).contains(&t.doc.find("Leg").unwrap()));
	let mesh = |t: &Session, n: &str| t.doc.objects.get(t.doc.find(n).unwrap()).unwrap().data_id::<Mesh>().unwrap();
	let size = |t: &Session, n: &str| t.doc.get(mesh(t, n)).unwrap().positions.iter().map(|p| p.x).fold(0.0, f32::max);
	assert!((size(&t, "Seat") - 2.0 * size(&t, "Mine")).abs() < 1e-5, "{} {}", size(&t, "Seat"), size(&t, "Mine"));
	// the material on an object of this project is the renewed one
	let worn = t.doc.get(mesh(&t, "Mine")).unwrap().materials[0];
	assert_eq!(t.doc.get(worn).unwrap().props.get("age"), Some(&Value::Int(7)));
	let l = run(&mut t, "library.list", json!({}));
	assert_eq!(l["links"].as_array().unwrap().len(), 2);
	assert!(l["links"].as_array().unwrap().iter().all(|l| l["changed"] == false && l["missing"] == false), "{l}");

	// cut loose, it no longer follows; without the file nothing is lost
	run(&mut t, "library.make_local", json!({ "links": ["objects/*"] }));
	t.save(&home).unwrap();
	std::fs::remove_file(&f).unwrap();
	let mut t = session();
	run(&mut t, "file.open", json!({ "path": home }));
	assert!(t.doc.find::<Object>("Leg").is_some());
	assert_eq!(run(&mut t, "library.list", json!({}))["links"].as_array().unwrap().len(), 1);
	assert_eq!(run(&mut t, "library.refresh", json!({}))["problems"].as_array().unwrap().len(), 1);
	std::fs::remove_dir_all(d).unwrap();
}

/// What was changed in a linked part stays when its file has a new version, and goes when it is given up.
#[test]
fn changes_of_links_last() {
	let d = folder("changes");
	let f = d.join("furniture.r3d");
	let mut src = furniture(&f);
	let id = |s: &Session, n: &str| s.doc.find::<Object>(n).unwrap();
	let mesh = |s: &Session, n: &str| s.doc.objects.get(id(s, n)).unwrap().data_id::<Mesh>().unwrap();
	let oak = |s: &Session| s.doc.find::<Material>("Oak").unwrap();
	let node = |kind: &str, name: &str| Node { kind: kind.into(), name: name.into(), ..Default::default() };
	{
		let (seat, m) = (id(&src, "Seat"), oak(&src));
		let o = src.doc.get_mut(seat).unwrap();
		o.modifiers = ["Bevel", "Smooth"].iter().map(|n| Modifier { name: (*n).into(), kind: "bevel".into(), ..Default::default() }).collect();
		let n = &mut src.doc.get_mut(m).unwrap().nodes;
		let a = n.add(node("rgb", "Tone"));
		let b = n.add(node("emission", "Glow"));
		n.link(a, "Color", b, "Color", false);
		src.save(&f).unwrap();
	}
	let mut s = session();
	run(&mut s, "file.new", json!({ "empty": true }));
	let home = d.join("house.r3d");
	run(&mut s, "library.link", json!({ "path": f, "items": ["objects/Seat"], "location": [3, 0, 0] }));
	let changes = |s: &mut Session| -> Vec<String> { serde_json::from_value(run(s, "library.list", json!({}))["links"][0]["changes"].clone()).unwrap() };
	assert_eq!(changes(&mut s), Vec::<String>::new());

	// here: a modifier changed, one removed, one added; a colour, a node and a link; a shape; a part deleted
	{
		let (seat, m, g) = (id(&s, "Seat"), oak(&s), mesh(&s, "Seat"));
		let o = s.doc.get_mut(seat).unwrap();
		o.modifiers.remove(1);
		o.modifiers[0].show_render = false;
		o.modifiers.push(Modifier { name: "Mine".into(), kind: "array".into(), ..Default::default() });
		let n = &mut s.doc.get_mut(m).unwrap().nodes;
		n.nodes.iter_mut().find(|n| n.name == "Tone").unwrap().params.insert("color".into(), Value::Vec4(glam::Vec4::splat(0.5)));
		let glow = n.nodes.iter().find(|n| n.name == "Glow").unwrap().id;
		let x = n.add(node("noise", "Extra"));
		n.links.clear();
		n.link(x, "Fac", glow, "Color", false);
		s.doc.get_mut(g).unwrap().positions = s.doc.get(g).unwrap().positions.iter().map(|p| *p * 3.0).collect::<Vec<_>>().into();
		run(&mut s, "object.delete", json!({ "objects": ["Back"] }));
	}
	let l = changes(&mut s);
	for p in ["objects/Seat/modifiers/Bevel/show_render", "objects/Seat/modifiers/Smooth", "objects/Seat/modifiers/Mine", "materials/Oak/nodes/Tone/params/color", "materials/Oak/nodes/Extra", "meshes/Seat/positions", "objects/Back"] {
		assert!(l.iter().any(|x| x == p), "{p} is missing: {l:#?}");
	}
	assert!(!l.iter().any(|x| x.contains("location")), "{l:#?}");
	s.save(&home).unwrap();

	// there: another modifier, a setting of the changed one, a node with the number of the one added here, another shape
	{
		let (seat, m, g) = (id(&src, "Seat"), oak(&src), mesh(&src, "Seat"));
		let o = src.doc.get_mut(seat).unwrap();
		o.modifiers[0].show_viewport = false;
		o.modifiers.insert(0, Modifier { name: "First".into(), kind: "array".into(), ..Default::default() });
		o.pass_index = 5;
		let n = &mut src.doc.get_mut(m).unwrap().nodes;
		n.nodes.iter_mut().find(|n| n.name == "Glow").unwrap().inputs.insert("Strength".into(), Value::Float(9.0));
		n.add(node("noise", "Extra"));
		src.doc.get_mut(g).unwrap().positions = src.doc.get(g).unwrap().positions.iter().map(|p| *p * 2.0).collect::<Vec<_>>().into();
		let back = mesh(&src, "Back");
		src.doc.get_mut(back).unwrap().positions = src.doc.get(back).unwrap().positions.iter().map(|p| *p * 2.0).collect::<Vec<_>>().into();
		std::thread::sleep(std::time::Duration::from_millis(20));
		src.save(&f).unwrap();
	}
	let mut t = session();
	run(&mut t, "file.open", json!({ "path": home }));
	let o = t.doc.objects.get(id(&t, "Seat")).unwrap();
	assert_eq!(o.modifiers.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["First", "Bevel", "Mine"]);
	assert_eq!((o.modifiers[1].show_viewport, o.modifiers[1].show_render, o.pass_index, o.location), (false, false, 5, Vec3::X * 3.0));
	let n = &t.doc.get(oak(&t)).unwrap().nodes;
	let of = |x: &str| n.nodes.iter().filter(|n| n.name == x).collect::<Vec<_>>();
	assert_eq!(of("Tone")[0].params["color"], Value::Vec4(glam::Vec4::splat(0.5)));
	assert_eq!((of("Glow")[0].inputs["Strength"].clone(), of("Extra").len(), of("Extra.001").len()), (Value::Float(9.0), 1, 1));
	assert_eq!(n.links.iter().map(|l| (l.from, l.to)).collect::<Vec<_>>(), [(of("Extra.001")[0].id, of("Glow")[0].id)]);
	assert_ne!(of("Extra")[0].id, of("Extra.001")[0].id);
	let size = |s: &Session| s.doc.get(mesh(s, "Seat")).unwrap().positions.iter().map(|p| p.x).fold(0.0, f32::max);
	assert_eq!(size(&t), 3.0);
	assert!(t.doc.find::<Object>("Back").is_none());
	assert!(changes(&mut t).len() >= 7);

	// some of it is given up, then the rest
	run(&mut t, "library.reset", json!({ "changes": ["meshes/*", "objects/Seat/modifiers/Bevel"] }));
	assert_eq!(size(&t), 2.0);
	let o = t.doc.objects.get(id(&t, "Seat")).unwrap();
	assert_eq!((o.modifiers.len(), o.modifiers[1].show_render), (3, true));
	run(&mut t, "library.reset", json!({}));
	assert_eq!(changes(&mut t), Vec::<String>::new());
	let o = t.doc.objects.get(id(&t, "Seat")).unwrap();
	assert_eq!(o.modifiers.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["First", "Bevel", "Smooth"]);
	assert_eq!(o.location, Vec3::X * 3.0);
	assert_eq!(t.doc.objects.get(id(&t, "Back")).unwrap().parent, id(&t, "Seat"));
	assert!(t.doc.scene_objects(t.doc.scene).contains(&id(&t, "Back")));
	assert!(t.run("library.reset", json!({})).unwrap_err().to_string().contains("nothing like that"));
	run(&mut t, "edit.undo", json!({}));
	assert!(t.doc.find::<Object>("Back").is_none() && changes(&mut t).len() >= 4);
	std::fs::remove_dir_all(d).unwrap();
}

/// A collection comes as one instance; an asset is kept, found, used and deleted.
#[test]
fn assets_are_kept_and_used() {
	let d = folder("assets");
	// SAFETY: no other test of this file asks for the folder of the program
	#[allow(unsafe_code)]
	unsafe {
		std::env::set_var("R3D_DATA", d.join("data"));
	}
	let mut s = furniture(&d.join("furniture.r3d"));
	run(&mut s, "collection.move_to", json!({ "objects": ["Seat", "Back"], "collection": "Chair" }));
	let r = run(&mut s, "asset.save", json!({ "item": "collections/Chair", "category": "Furniture/Seats", "tags": ["wood"], "description": "A plain chair" }));
	assert_eq!(r["asset"], "My Library/Furniture/Seats/Chair");
	run(&mut s, "asset.save", json!({ "item": "materials/Oak", "category": "Wood" }));
	run(&mut s, "asset.save", json!({ "item": "objects/Lamp" }));
	assert!(s.run("asset.save", json!({ "item": "objects/Lamp" })).unwrap_err().to_string().contains("replace"));
	let mut t = session();
	run(&mut t, "file.new", json!({ "empty": true }));
	let l = run(&mut t, "asset.list", json!({ "search": "wood" }));
	assert_eq!((l["count"].clone(), l["assets"][0]["kind"].clone()), (json!(2), json!("collection")), "{l}");
	let r = run(&mut t, "asset.add", json!({ "asset": "Chair", "location": [1, 2, 3], "link": true }));
	assert_eq!((t.doc.objects.get(t.doc.selected()[0]).unwrap().instance_kind, at(&t, r["brought"][0]["object"].as_str().or(r["object"].as_str()).unwrap())), (InstanceKind::Collection, Vec3::new(1.0, 2.0, 3.0)));
	run(&mut t, "asset.add", json!({ "asset": "My Library/Lamp", "location": [4, 0, 0] }));
	run(&mut t, "asset.add", json!({ "asset": "oak" }));
	let lamp = t.doc.objects.get(t.doc.find("Lamp").unwrap()).unwrap().data_id::<Mesh>().unwrap();
	assert_eq!(t.doc.get(lamp).unwrap().materials.len(), 1);
	// a folder of a team
	let team = d.join("Team");
	std::fs::create_dir_all(&team).unwrap();
	std::fs::copy(d.join("furniture.r3d"), team.join("Everything.r3d")).unwrap();
	run(&mut t, "asset.folders", json!({ "add": team }));
	assert_eq!(run(&mut t, "asset.list", json!({ "within": "Team/" }))["assets"][0]["kind"], "project");
	run(&mut t, "asset.add", json!({ "asset": "Everything" }));
	assert!(t.doc.find::<Object>("Room").is_some());
	run(&mut t, "asset.folders", json!({ "remove": "Team" }));
	run(&mut t, "asset.delete", json!({ "asset": "My Library/Lamp" }));
	assert_eq!(run(&mut t, "asset.list", json!({}))["count"], 2);
	std::fs::remove_dir_all(d).unwrap();
}
