//! The node editor driven like a person would, without opening a window.
use egui::{Modifiers, PointerButton::*, Pos2, Vec2};
use glam::Vec2 as V2;
use r3d_core::{Mesh, NodeTree, Object, Registry, Value};
use r3d_geom::prim;
use r3d_nodes::commands::{find_tree, tree_of};
use r3d_ui::headless::Headless;
use serde_json::{Value as Json, json};
use std::sync::Arc;

const CTRL: Modifiers = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
/// A window with a cube that has a material and an active object.
fn window(size: [f32; 2]) -> Headless {
	r3d_nodes::init();
	r3d_geonodes::init();
	r3d_geom::init();
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_render::register(&mut r);
	r3d_nodes::register(&mut r);
	r3d_geonodes::register(&mut r);
	let mut h = Headless::new(Arc::new(r), None, size, 1.0).unwrap();
	let s = h.session();
	let m = s.doc.add(Mesh { name: "Cube".into(), ..prim::cube(1.0) });
	let o = s.doc.spawn(Object::new("Cube", Some(m.into())), None);
	s.doc.select_only(&[o]);
	h
}
fn run(h: &mut Headless, id: &str, p: Json) -> Json {
	h.session().run(id, p).unwrap_or_else(|e| panic!("{id}: {e:#}"))
}
fn tree(h: &mut Headless, p: &str) -> NodeTree {
	let d = &h.session().doc;
	tree_of(d, find_tree(d, p).unwrap()).unwrap().clone()
}
/// Pictures to look at go to the folder in R3D_LOOK.
fn look(h: &mut Headless, name: &str) -> Vec<u8> {
	let (w, height, px) = h.picture().unwrap();
	if let Some(d) = std::env::var_os("R3D_LOOK") {
		let f = std::fs::File::create(std::path::Path::new(&d).join(format!("{name}.png"))).unwrap();
		let mut e = png::Encoder::new(f, w as u32, height as u32);
		e.set_color(png::ColorType::Rgb);
		e.write_header().unwrap().write_image_data(&px).unwrap();
	}
	h.frames(1);
	px
}
const BUILD: &str = r#"{ "tree": "materials/Rust", "layout": true, "nodes": {
	"Coordinates": ["tex_coord", {}],
	"Noise": ["tex_noise", { "Vector": "@Coordinates.Object", "Scale": 4.0 }],
	"Ramp": ["color_ramp", { "Fac": "@Noise.Fac" }],
	"Curves": ["rgb_curves", { "Color": "@Ramp.Color" }],
	"Bump": ["bump", { "Height": "@Noise.Fac" }],
	"Mul": ["math", { "operation": "multiply", "A": "@Noise.Fac", "B": 0.7 }],
	"Surface": { "set": { "Base Color": "@Curves.Color", "Roughness": "@Mul", "Normal": "@Bump" } }
} }"#;

#[test]
fn a_material_looks_like_nodes() {
	let mut h = window([1700.0, 950.0]);
	run(&mut h, "material.new", json!({ "name": "Rust" }));
	run(&mut h, "node.build", serde_json::from_str(BUILD).unwrap());
	h.only("shader", json!({ "side": true }));
	assert_eq!(h.errors(), Vec::<String>::new());
	let px = look(&mut h, "shader");
	assert!(px.iter().filter(|c| **c > 150).count() > 3000);
}

/// The shader editor with the little graph above and nothing selected.
fn shader() -> Headless {
	let mut h = window([1500.0, 900.0]);
	run(&mut h, "material.new", json!({ "name": "Rust" }));
	run(&mut h, "node.build", serde_json::from_str(BUILD).unwrap());
	h.only("shader", Json::Null);
	h
}
const RUST: &str = "materials/Rust";
fn at(h: &Headless, n: &str) -> Pos2 {
	h.place(n).unwrap_or_else(|| panic!("{n} is not on the screen"))
}
fn click(h: &mut Headless, n: &str) {
	let p = at(h, n);
	h.click(p.x, p.y);
}
fn selected(h: &mut Headless, p: &str) -> Vec<String> {
	tree(h, p).nodes.iter().filter(|n| n.selected).map(|n| n.name.clone()).collect()
}
fn linked(h: &mut Headless, p: &str, from: &str, to: &str) -> bool {
	let t = tree(h, p);
	t.links.iter().any(|l| {
		let n = |i: u32| t.node(i).map(|n| n.name.clone()).unwrap_or_default();
		format!("{}.{}", n(l.from), l.from_socket) == from && format!("{}.{}", n(l.to), l.to_socket) == to
	})
}
fn place(h: &mut Headless, p: &str, n: &str) -> V2 {
	tree(h, p).find(n).unwrap_or_else(|| panic!("{n} is there")).location
}
fn steps(h: &mut Headless) -> usize {
	h.session().history().0.len()
}
fn fine(h: &mut Headless) {
	assert_eq!(h.errors(), Vec::<String>::new());
}
/// A free place on the canvas.
fn free(h: &Headless) -> Pos2 {
	at(h, "Coordinates") + Vec2::new(0.0, -200.0)
}
fn over(h: &mut Headless) {
	let p = free(h);
	h.point(p.x, p.y);
}

#[test]
fn clicks_select() {
	let mut h = shader();
	click(&mut h, "Noise");
	assert_eq!(selected(&mut h, RUST), ["Noise"]);
	h.hold(Modifiers::SHIFT);
	click(&mut h, "Bump");
	h.hold(Modifiers::NONE);
	assert_eq!(selected(&mut h, RUST), ["Noise", "Bump"]);
	let p = free(&h);
	h.click(p.x, p.y);
	assert!(selected(&mut h, RUST).is_empty());
	h.key("A");
	assert_eq!(selected(&mut h, RUST).len(), 8);
	h.key("A");
	assert_eq!(selected(&mut h, RUST).len(), 8, "A never lets go");
	h.key("Alt+A");
	assert!(selected(&mut h, RUST).is_empty(), "Alt A does");
	fine(&mut h);
}
#[test]
fn boxes_lassos_and_circles_select() {
	let mut h = shader();
	let (a, b) = (at(&h, "Coordinates") + Vec2::new(-90.0, -30.0), at(&h, "Noise") + Vec2::new(30.0, 60.0));
	h.drag(a, b, Primary);
	assert_eq!(selected(&mut h, RUST), ["Coordinates", "Noise"]);
	over(&mut h);
	h.key("B");
	let c = at(&h, "Bump") + Vec2::new(0.0, 40.0);
	h.hold(Modifiers::SHIFT);
	h.drag(at(&h, "Bump") + Vec2::new(-100.0, -12.0), c, Primary);
	h.hold(Modifiers::NONE);
	assert_eq!(selected(&mut h, RUST).len(), 3, "a box with Shift adds");
	h.hold(CTRL | Modifiers::ALT);
	let m = at(&h, "Surface");
	h.point(m.x - 100.0, m.y - 30.0);
	h.button(Primary, true);
	for (x, y) in [(100.0, -30.0), (100.0, 700.0), (-100.0, 700.0)] {
		h.point(m.x + x, m.y + y);
	}
	h.button(Primary, false);
	h.hold(Modifiers::NONE);
	h.frames(2);
	assert!(selected(&mut h, RUST).contains(&"Surface".to_string()), "lasso {:?} {m}", h.session().log.iter().skip(2).map(|l| (l.id.clone(), l.params.to_string())).collect::<Vec<_>>());
	over(&mut h);
	h.key("Alt+A");
	h.key("C");
	h.wheel(1.0);
	let p = at(&h, "Mul");
	h.click(p.x, p.y);
	h.key("Esc");
	assert_eq!(selected(&mut h, RUST), ["Mul"], "circle");
	fine(&mut h);
}
#[test]
fn nodes_are_dragged_and_grabbed() {
	let mut h = shader();
	let (a, n) = (place(&mut h, RUST, "Noise"), steps(&mut h));
	let p = at(&h, "Noise");
	h.drag(p, p + Vec2::new(40.0, -30.0), Primary);
	let b = place(&mut h, RUST, "Noise");
	assert!(((b - a) - V2::new(40.0, 30.0)).length() < 1.5, "{a} {b}");
	assert_eq!(h.session().log.iter().filter(|l| l.id == "node.move").count(), 1, "one command for a drag");
	assert_eq!(steps(&mut h), n + 2, "selecting and moving");
	h.key("Ctrl+Z");
	assert_eq!(place(&mut h, RUST, "Noise"), a);
	click(&mut h, "Noise");
	h.keys(&["G", "X", "5", "0", "Enter"]);
	assert_eq!(place(&mut h, RUST, "Noise") - a, V2::new(50.0, 0.0));
	h.key("G");
	h.point(700.0, 700.0);
	h.key("Esc");
	assert_eq!(place(&mut h, RUST, "Noise") - a, V2::new(50.0, 0.0), "Esc leaves it where it was");
	fine(&mut h);
}
#[test]
fn nodes_turn_and_spread() {
	let mut h = shader();
	run(&mut h, "node.select", json!({ "tree": RUST, "nodes": ["Bump", "Mul"], "mode": "set" }));
	over(&mut h);
	let (a, b) = (place(&mut h, RUST, "Bump"), place(&mut h, RUST, "Mul"));
	h.keys(&["S", "2", "Enter"]);
	let (c, d) = (place(&mut h, RUST, "Bump"), place(&mut h, RUST, "Mul"));
	assert!(((c - d).length() / (a - b).length() - 2.0).abs() < 0.15, "{a} {b} -> {c} {d}");
	h.keys(&["R", "9", "0", "Enter"]);
	let (e, f) = (place(&mut h, RUST, "Bump"), place(&mut h, RUST, "Mul"));
	assert!((e.x - f.x).abs() > (e.y - f.y).abs(), "a quarter turn puts them side by side: {e} {f}");
	fine(&mut h);
}
#[test]
fn links_are_dragged() {
	let mut h = shader();
	assert!(linked(&mut h, RUST, "Mul.Value", "Surface.Roughness"));
	// from an output to another input
	h.drag(at(&h, "Mul.>Value"), at(&h, "Surface.Metallic"), Primary);
	assert!(linked(&mut h, RUST, "Mul.Value", "Surface.Metallic"));
	// taken off its input and dropped on the next
	h.drag(at(&h, "Surface.Roughness"), at(&h, "Surface.IOR"), Primary);
	assert!(!linked(&mut h, RUST, "Mul.Value", "Surface.Roughness") && linked(&mut h, RUST, "Mul.Value", "Surface.IOR"));
	assert_eq!(h.session().history().0.last().map(|x| x.to_string()).unwrap_or_default(), "Link", "one step for both");
	// dropped on nothing it is gone
	let e = free(&h);
	h.drag(at(&h, "Surface.IOR"), e, Primary);
	assert!(!linked(&mut h, RUST, "Mul.Value", "Surface.IOR"));
	// from an input backwards
	h.drag(at(&h, "Surface.Coat Weight"), at(&h, "Noise.>Fac"), Primary);
	assert!(linked(&mut h, RUST, "Noise.Fac", "Surface.Coat Weight"));
	// onto a node: the input that fits best
	let n = tree(&mut h, RUST).links.len();
	h.drag(at(&h, "Coordinates.>UV"), at(&h, "Bump"), Primary);
	assert_eq!(tree(&mut h, RUST).links.len(), n + 1);
	fine(&mut h);
}
#[test]
fn a_link_on_nothing_asks_what_to_add() {
	let mut h = shader();
	let e = at(&h, "Coordinates") + Vec2::new(0.0, 420.0);
	h.drag(at(&h, "Coordinates.>Object"), e, Primary);
	h.type_text("voronoi");
	h.frames(1);
	look(&mut h, "search");
	assert!(h.text("Voronoi Texture  ›  Vector").is_some(), "only sockets that fit");
	h.key("Enter");
	h.frames(2);
	let t = tree(&mut h, RUST);
	let v = t.nodes.iter().find(|n| n.kind == "tex_voronoi").expect("the node is there").name.clone();
	assert!(linked(&mut h, RUST, "Coordinates.Object", &format!("{v}.Vector")), "{:?} {:?}", h.session().log.last().map(|l| (l.id.clone(), l.params.to_string())), t.links);
	// it hangs on the pointer until a click; Esc takes it back
	h.point(e.x + 60.0, e.y);
	h.key("Esc");
	assert!(tree(&mut h, RUST).nodes.iter().all(|n| n.kind != "tex_voronoi"));
	// and from an input
	h.drag(at(&h, "Bump.Normal"), e, Primary);
	h.type_text("normal map");
	h.frames(1);
	h.key("Enter");
	h.frames(1);
	h.button(Primary, true);
	h.button(Primary, false);
	h.frames(2);
	let n = tree(&mut h, RUST).nodes.iter().find(|n| n.kind == "normal_map").expect("the node is there").name.clone();
	assert!(linked(&mut h, RUST, &format!("{n}.Normal"), "Bump.Normal"));
	fine(&mut h);
}
#[test]
fn shift_a_adds_where_the_pointer_is() {
	let mut h = shader();
	over(&mut h);
	h.key("Shift+A");
	h.type_text("brick");
	h.frames(1);
	h.key("Enter");
	let p = free(&h) + Vec2::new(100.0, 30.0);
	h.point(p.x, p.y);
	h.button(Primary, true);
	h.button(Primary, false);
	h.frames(2);
	assert_eq!(selected(&mut h, RUST).len(), 1);
	let n = selected(&mut h, RUST)[0].clone();
	assert_eq!(tree(&mut h, RUST).find(&n).unwrap().kind, "tex_brick");
	assert!((at(&h, &n) - p).length() < 100.0, "beside the pointer");
	h.key("Ctrl+Z");
	assert!(tree(&mut h, RUST).find(&n).is_none(), "one step");
	fine(&mut h);
}
#[test]
fn a_node_dropped_on_a_link_goes_in_between() {
	let mut h = shader();
	run(&mut h, "node.add", json!({ "tree": RUST, "kind": "gamma", "name": "G", "at": [-900.0, 420.0] }));
	h.key("Home");
	over(&mut h);
	h.key("Home");
	h.frames(1);
	let (a, b) = (at(&h, "Curves.>Color"), at(&h, "Surface.Base Color"));
	let g = at(&h, "G");
	h.drag(g, a + (b - a) * 0.5 + Vec2::new(0.0, -20.0), Primary);
	assert!(linked(&mut h, RUST, "Curves.Color", "G.Color") && linked(&mut h, RUST, "G.Color", "Surface.Base Color"), "{:?}", tree(&mut h, RUST).links);
	h.key("Ctrl+Z");
	assert!(linked(&mut h, RUST, "Curves.Color", "Surface.Base Color"), "moving and joining are one step");
	fine(&mut h);
}
#[test]
fn the_right_button_cuts_bends_and_connects() {
	let mut h = shader();
	let (a, b) = (at(&h, "Coordinates.>Object"), at(&h, "Noise.Vector"));
	let m = a + (b - a) * 0.5;
	h.hold(Modifiers::SHIFT);
	h.drag(m - Vec2::Y * 50.0, m + Vec2::Y * 50.0, Secondary);
	h.hold(Modifiers::NONE);
	let t = tree(&mut h, RUST);
	let r = t.by_kind("reroute").expect("a reroute").name.clone();
	assert!(linked(&mut h, RUST, &format!("{r}.Output"), "Noise.Vector"), "{:?}", t.links);
	h.hold(CTRL);
	let q = at(&h, "Noise.Vector");
	h.drag(q + Vec2::new(-9.0, -40.0), q + Vec2::new(-9.0, 40.0), Secondary);
	h.hold(Modifiers::NONE);
	assert!(!linked(&mut h, RUST, &format!("{r}.Output"), "Noise.Vector"), "cut");
	h.hold(Modifiers::ALT);
	h.drag(at(&h, "Coordinates"), at(&h, "Noise"), Secondary);
	h.hold(Modifiers::NONE);
	let t = tree(&mut h, RUST);
	let noise = t.find("Noise").unwrap().id;
	assert!(t.links.iter().any(|l| l.to == noise), "joined by whatever fits");
	fine(&mut h);
}
#[test]
fn keys_do_what_they_say() {
	let mut h = shader();
	let has = |h: &mut Headless, n: &str| tree(h, RUST).find(n).is_some();
	click(&mut h, "Ramp");
	h.key("M");
	assert!(tree(&mut h, RUST).find("Ramp").unwrap().mute);
	h.key("M");
	h.key("H");
	assert!(tree(&mut h, RUST).find("Ramp").unwrap().collapsed);
	h.key("H");
	h.key("Ctrl+H");
	assert!(!tree(&mut h, RUST).find("Ramp").unwrap().hidden.is_empty(), "unused sockets are hidden");
	h.key("Ctrl+H");
	h.key("Ctrl+X");
	assert!(!has(&mut h, "Ramp") && linked(&mut h, RUST, "Noise.Fac", "Curves.Color"), "deleted, and joined again");
	click(&mut h, "Curves");
	h.key("X");
	assert!(!has(&mut h, "Curves"));
	click(&mut h, "Bump");
	h.key("Shift+D");
	h.point(300.0, 700.0);
	h.key("Enter");
	assert_eq!(tree(&mut h, RUST).nodes.iter().filter(|n| n.kind == "bump").count(), 2);
	assert!(!linked(&mut h, RUST, "Noise.Fac", "Bump.001.Height"));
	click(&mut h, "Bump");
	h.key("Ctrl+Shift+D");
	h.key("Enter");
	assert!(linked(&mut h, RUST, "Noise.Fac", "Bump.002.Height"), "with its inputs");
	click(&mut h, "Bump");
	h.key("Ctrl+C");
	h.key("Ctrl+V");
	assert_eq!(tree(&mut h, RUST).nodes.iter().filter(|n| n.kind == "bump").count(), 4);
	fine(&mut h);
}
#[test]
fn frames_groups_and_linked_nodes() {
	let mut h = shader();
	let pick = |h: &mut Headless, l: &[&str]| {
		h.session().run("node.select", json!({ "tree": RUST, "nodes": l, "mode": "set" })).unwrap();
		over(h);
	};
	pick(&mut h, &["Ramp", "Curves"]);
	h.key("Ctrl+J");
	let t = tree(&mut h, RUST);
	let f = t.by_kind("frame").expect("a frame").id;
	assert_eq!(t.find("Ramp").unwrap().frame, f);
	pick(&mut h, &["Ramp"]);
	h.key("Alt+P");
	assert_eq!(tree(&mut h, RUST).find("Ramp").unwrap().frame, 0);
	pick(&mut h, &["Bump"]);
	h.key("L");
	assert!(selected(&mut h, RUST).len() >= 2);
	pick(&mut h, &["Bump"]);
	h.key("Shift+L");
	assert!(selected(&mut h, RUST).contains(&"Surface".to_string()));
	pick(&mut h, &["Ramp", "Curves"]);
	h.key("Ctrl+G");
	assert!(tree(&mut h, RUST).by_kind("group").is_some());
	h.frames(2);
	assert!(h.place("Ramp").is_some() && h.place("Surface").is_none(), "the editor is inside the new group");
	h.key("Tab");
	h.frames(1);
	assert!(h.place("Surface").is_some(), "Tab goes out");
	h.key("Tab");
	h.frames(1);
	assert!(h.place("Ramp").is_some(), "and in again");
	h.key("Tab");
	h.frames(1);
	h.key("Ctrl+Alt+G");
	let t = tree(&mut h, RUST);
	assert!(t.by_kind("group").is_none() && t.find("Ramp").is_some());
	pick(&mut h, &["Noise", "Mul"]);
	run(&mut h, "node.unlink", json!({ "tree": RUST, "from": "Noise.Fac" }));
	h.frames(1);
	h.key("F");
	assert!(linked(&mut h, RUST, "Noise.Fac", "Mul.A"));
	fine(&mut h);
}
#[test]
fn preview_shows_a_node() {
	let mut h = shader();
	h.hold(CTRL | Modifiers::SHIFT);
	click(&mut h, "Noise");
	h.hold(Modifiers::NONE);
	let t = tree(&mut h, RUST);
	let v = t.by_kind("preview").expect("a preview").name.clone();
	assert!(linked(&mut h, RUST, "Noise.Fac", &format!("{v}.View")));
	fine(&mut h);
}
#[test]
fn the_view_moves_and_zooms() {
	let mut h = shader();
	let (a, b) = (at(&h, "Coordinates"), at(&h, "Noise"));
	h.drag(Pos2::new(700.0, 700.0), Pos2::new(760.0, 720.0), Middle);
	assert!((at(&h, "Coordinates") - a - Vec2::new(60.0, 20.0)).length() < 0.6);
	h.point(b.x + 60.0, b.y + 20.0);
	h.wheel(-2.0);
	h.frames(2);
	h.wheel(-4.0);
	h.frames(2);
	look(&mut h, "far");
	h.wheel(4.0);
	h.frames(2);
	let (c, d) = (at(&h, "Coordinates"), at(&h, "Noise"));
	assert!((d.x - c.x) < (b.x - a.x) * 0.8, "smaller");
	assert!((d - b - Vec2::new(60.0, 20.0)).length() < 5.0, "what is under the pointer stays");
	h.key("Home");
	h.frames(2);
	assert!((at(&h, "Coordinates") - a).length() < 1.5, "Home shows everything");
	click(&mut h, "Bump");
	h.key("Period");
	h.frames(2);
	assert!((at(&h, "Bump").x - 750.0).abs() < 90.0, "the point key goes to the selection");
	fine(&mut h);
}
#[test]
fn values_change_on_the_canvas() {
	let mut h = shader();
	let get = |h: &mut Headless, n: &str, s: &str| tree(h, RUST).find(n).unwrap().inputs.get(s).cloned().unwrap_or_default().as_f64().unwrap_or(0.0);
	let p = at(&h, "Noise.Detail") + Vec2::new(80.0, 0.0);
	let (a, n) = (get(&mut h, "Noise", "Detail"), steps(&mut h));
	h.drag(p, p + Vec2::new(30.0, 0.0), Primary);
	h.frames(2);
	assert!(get(&mut h, "Noise", "Detail") > a, "dragging raises the value");
	assert_eq!(steps(&mut h), n + 1, "one step");
	// typed
	h.click(p.x, p.y);
	h.key("Ctrl+A");
	h.type_text("7.5");
	h.key("Enter");
	h.frames(2);
	assert_eq!(get(&mut h, "Noise", "Detail"), 7.5);
	// the ramp: its second stop goes to the left
	let (x, y) = (at(&h, "Ramp#box"), at(&h, "Ramp#end"));
	let stop = Pos2::new(y.x - 5.0, x.y + (y.y - x.y) * 0.62);
	h.drag(stop, stop - Vec2::new(50.0, 0.0), Primary);
	let stops = tree(&mut h, RUST).find("Ramp").unwrap().params.get("stops").cloned().unwrap();
	let Value::List(l) = &stops else { panic!("{stops:?}") };
	let last = format!("{:?}", l[1]);
	assert!(!last.contains("1.0, List"), "{last}");
	let r = r3d_nodes::tex::Ramp::new(&stops, "linear", "rgb", "near");
	assert!(r.stops[1].0 > 0.4 && r.stops[1].0 < 0.8, "{:?}", r.stops);
	// the curve: a press on it makes a point
	let (x, y) = (at(&h, "Curves#box"), at(&h, "Curves#end"));
	let mid = Pos2::new((x.x + y.x) * 0.5, y.y - (y.x - x.x) * 0.45);
	h.drag(mid, mid - Vec2::new(0.0, 25.0), Primary);
	let c = tree(&mut h, RUST).find("Curves").unwrap().params.get("combined").cloned().unwrap();
	let Value::List(l) = &c else { panic!("{c:?}") };
	assert_eq!(l.len(), 3, "{c:?}");
	fine(&mut h);
}

#[test]
fn a_geometry_graph_looks_like_nodes() {
	let mut h = window([1700.0, 950.0]);
	run(&mut h, "nodes.add", json!({ "name": "Rocks" }));
	run(&mut h, "node.build", json!({ "tree": "node_groups/Rocks", "clear": true, "layout": true, "nodes": {
		"In": ["group_input", {}],
		"Scatter": ["distribute_points_on_faces", { "Mesh": "@In.Geometry", "Density": 30.0 }],
		"Stone": ["mesh_ico_sphere", { "Radius": 0.1 }],
		"Bad": ["set_position", { "Geometry": "@Stone.Mesh" }],
		"Put": ["instance_on_points", { "Points": "@Scatter.Points", "Instance": "@Bad" }],
		"Out": ["group_output", { "Geometry": "@Put" }],
	} }));
	let z = run(&mut h, "node.add", json!({ "tree": "node_groups/Rocks", "kind": "repeat", "at": [-500.0, 420.0] }));
	assert_eq!(z["nodes"].as_array().map(Vec::len), Some(2), "{z}");
	run(&mut h, "node.frame", json!({ "tree": "node_groups/Rocks", "nodes": ["Stone", "Bad"], "label": "One stone" }));
	h.only("geometry", Json::Null);
	fine(&mut h);
	let px = look(&mut h, "geometry");
	assert!(px.iter().filter(|c| **c > 150).count() > 3000);
}
#[test]
fn panels_of_a_material() {
	let mut h = window([420.0, 1000.0]);
	h.only("properties", json!("material"));
	assert!(h.click_text(&format!("{}  New", egui_phosphor::regular::PLUS)));
	assert!(tree(&mut h, "materials/Material").by_kind("bsdf_principled").is_some());
	run(&mut h, "node.build", json!({ "tree": "materials/Material", "nodes": { "Noise": ["tex_noise", { "Scale": 4.0 }], "Ramp": ["color_ramp", { "Fac": "@Noise.Fac" }], "Surface": { "set": { "Base Color": "@Ramp.Color" } } } }));
	h.frames(2);
	assert!(h.click_text("Color Ramp"), "what is plugged in unfolds");
	look(&mut h, "panel_material");
	assert!(h.text("Position").is_some() || h.text("Position0.0").is_some(), "the ramp is shown");
	// the texture unfolds too, and its empty Vector can take other coordinates
	assert!(h.click_text("Noise Texture"));
	h.frames(2);
	let y = h.text("Noise Texture").unwrap().y;
	let p = h.texts("From the surface").into_iter().filter(|p| p.y > y).min_by(|a, b| a.y.total_cmp(&b.y)).expect("the place of the texture");
	h.click(p.x, p.y);
	h.frames(2);
	assert!(h.click_text("Generated"));
	assert_eq!(tree(&mut h, "materials/Material").find("Noise").unwrap().inputs["Vector"], Value::Str("generated".into()));
	fine(&mut h);
	// another one from the library, into a slot of its own
	let p = h.texts(egui_phosphor::regular::PLUS).into_iter().find(|p| p.x > 330.0 && p.y > 70.0).expect("a button for slots");
	h.click(p.x, p.y);
	assert!(h.click_text(&format!("{}  Library", egui_phosphor::regular::BOOKS)));
	h.type_text("oak");
	h.frames(2);
	look(&mut h, "panel_library");
	assert!(h.click_text("Oak"));
	let l = h.session().doc.names(r3d_core::DataKind::Material);
	assert!(l.iter().any(|n| n == "Oak"), "{l:?}");
	fine(&mut h);
}
#[test]
fn panels_of_worlds_and_lights() {
	let mut h = window([420.0, 900.0]);
	h.only("properties", json!("world"));
	run(&mut h, "world.new", json!({ "name": "Sky" }));
	h.frames(3);
	assert!(h.text("Background").is_some());
	look(&mut h, "panel_world");
	assert!(h.click_text("Without Nodes") && tree(&mut h, "worlds/Sky").nodes.is_empty());
	assert!(h.click_text(&format!("{}  Use Nodes", egui_phosphor::regular::GRAPH)) && tree(&mut h, "worlds/Sky").nodes.len() == 2);
	run(&mut h, "object.add_light", json!({ "name": "Key" }));
	h.only("properties", json!("data"));
	assert!(h.click_text(&format!("{}  Use Nodes", egui_phosphor::regular::GRAPH)));
	h.frames(2);
	assert!(h.text("Emission").is_some());
	fine(&mut h);
}
#[test]
fn panels_of_a_nodes_modifier() {
	let mut h = window([420.0, 900.0]);
	run(&mut h, "nodes.library", json!({ "name": "Scatter on Surface", "objects": ["Cube"] }));
	h.only("properties", json!("modifiers"));
	h.frames(3);
	look(&mut h, "panel_modifier");
	let m = |h: &mut Headless| {
		let d = &h.session().doc;
		d.objects.get(d.active().unwrap()).unwrap().modifiers[0].params.clone()
	};
	let p = h.text("Density").expect("an input of the group");
	// the button at the end of the row takes an attribute
	h.click(408.0 - 12.0, p.y);
	h.frames(2);
	assert!(matches!(m(&mut h).get("Density"), Some(Value::Map(_))), "{:?}", m(&mut h).get("Density"));
	h.click(300.0, p.y);
	h.type_text("paint");
	h.key("Enter");
	h.frames(2);
	let Some(Value::Map(a)) = m(&mut h).get("Density").cloned() else { panic!() };
	assert_eq!(a.get("attribute").and_then(|a| a.as_str()), Some("paint"));
	h.click(408.0 - 12.0, p.y);
	h.frames(2);
	assert!(!matches!(m(&mut h).get("Density"), Some(Value::Map(_))), "back to a value");
	fine(&mut h);
}
#[test]
fn the_side_panel_edits_nodes_and_groups() {
	let mut h = shader();
	click(&mut h, "Noise");
	h.key("N");
	h.frames(3);
	look(&mut h, "side_node");
	assert!(h.text("Lacunarity").is_some());
	run(&mut h, "node.select", json!({ "tree": RUST, "nodes": ["Ramp", "Curves"], "mode": "set" }));
	over(&mut h);
	h.key("Ctrl+G");
	h.frames(2);
	let g = "node_groups/NodeGroup";
	assert!(h.click_text("Group") || h.click_text("Group"));
	let n = tree(&mut h, g).interface.len();
	h.key("Esc");
	// the tab, not the menu of the header
	let p = h.text("Tree").unwrap();
	h.click(p.x - 50.0, p.y);
	h.frames(2);
	let p = h.texts(egui_phosphor::regular::PLUS).into_iter().filter(|p| p.x > 1200.0 && p.y > 80.0).min_by(|a, b| a.y.total_cmp(&b.y)).expect("a button to add an input");
	h.click(p.x, p.y);
	h.frames(1);
	look(&mut h, "side_menu");
	assert!(h.click_text("Vector"));
	h.frames(2);
	let t = tree(&mut h, g);
	assert_eq!(t.interface.len(), n + 1);
	look(&mut h, "side_group");
	// the new one is chosen: its name and limits can be changed below
	assert!(h.text("Smallest").is_some(), "settings of the socket");
	let p = h.texts(egui_phosphor::regular::MINUS).into_iter().find(|p| p.x > 1240.0 && p.y > 80.0).expect("a button to remove it");
	h.click(p.x, p.y);
	h.frames(1);
	assert_eq!(tree(&mut h, g).interface.len(), n);
	fine(&mut h);
}
#[test]
fn a_compositor_graph_looks_like_nodes() {
	let mut h = window([1500.0, 800.0]);
	h.only("compositor", Json::Null);
	fine(&mut h);
	h.point(400.0, 400.0);
	for (kind, x) in [("mix", 300.0), ("gamma", 600.0), ("rgb_curves", 900.0)] {
		h.key("Shift+A");
		h.type_text(kind.replace('_', " ").as_str());
		h.frames(1);
		h.key("Enter");
		h.point(x, 400.0);
		h.button(Primary, true);
		h.button(Primary, false);
		h.frames(2);
	}
	let t = tree(&mut h, "scene");
	assert_eq!(t.nodes.iter().map(|n| n.kind.as_str()).collect::<Vec<_>>(), ["mix", "gamma", "rgb_curves"]);
	let names: Vec<String> = t.nodes.iter().map(|n| n.name.clone()).collect();
	h.drag(at(&h, &format!("{}.>Result", names[0])), at(&h, &format!("{}.Color", names[1])), Primary);
	h.drag(at(&h, &format!("{}.>Color", names[1])), at(&h, &format!("{}.Color", names[2])), Primary);
	assert_eq!(tree(&mut h, "scene").links.len(), 2);
	let px = look(&mut h, "compositor");
	assert!(px.iter().filter(|c| **c > 150).count() > 1000);
	fine(&mut h);
}
/// A thousand nodes: how long a picture takes when all of them are in sight, and when a few are.
#[test]
fn a_thousand_nodes_stay_quick() {
	let mut h = window([1500.0, 900.0]);
	run(&mut h, "material.new", json!({ "name": "Rust" }));
	{
		let s = h.session();
		let r = find_tree(&s.doc, RUST).unwrap();
		let mut t = tree_of(&s.doc, r).unwrap().clone();
		for i in 0..1000u32 {
			let n = r3d_nodes::graph::add(&s.doc, &mut t, ["math", "tex_noise", "color_ramp", "mix"][i as usize % 4], "", V2::new((i % 40) as f32 * 220.0, -((i / 40) as f32) * 420.0)).unwrap();
			if i % 4 != 0 {
				let (from, to) = (r3d_nodes::graph::sockets(&s.doc, &t, t.node(n - 1).unwrap()).outputs[0].name.clone(), r3d_nodes::graph::sockets(&s.doc, &t, t.node(n).unwrap()).inputs[0].name.clone());
				r3d_nodes::graph::connect(&s.doc, &mut t, n - 1, &from, n, &to).unwrap();
			}
		}
		r3d_nodes::commands::store(&mut s.doc, r, t).unwrap();
	}
	h.only("shader", Json::Null);
	h.frames(3);
	let clock = |h: &mut Headless| {
		let b = std::time::Instant::now();
		h.frames(20);
		b.elapsed().as_secs_f64() * 50.0
	};
	let far = clock(&mut h);
	look(&mut h, "thousand");
	h.point(700.0, 450.0);
	h.wheel(9.0);
	h.frames(2);
	let near = clock(&mut h);
	// a value on its way changes the graph in every picture
	let b = std::time::Instant::now();
	for i in 0..20 {
		h.session().run("node.set", json!({ "tree": RUST, "node": "Math", "set": { "B": i as f64 * 0.1 } })).unwrap();
		h.frames(1);
	}
	let edit = b.elapsed().as_secs_f64() * 50.0;
	println!("all in sight {far:.1} ms, a few {near:.1} ms, while a value changes {edit:.1} ms");
	assert!(far < 60.0 && near < 40.0 && edit < 120.0, "all in sight {far:.1} ms, a few {near:.1} ms, while a value changes {edit:.1} ms");
	fine(&mut h);
}
/// The geometry editor with a group on the cube.
fn geometry(nodes: Json) -> Headless {
	let mut h = window([1500.0, 900.0]);
	run(&mut h, "nodes.add", json!({ "name": "Rocks" }));
	run(&mut h, "node.build", json!({ "tree": ROCKS, "clear": true, "layout": true, "nodes": nodes }));
	h.only("geometry", Json::Null);
	h
}
const ROCKS: &str = "node_groups/Rocks";
#[test]
fn geometry_shows_warnings_times_and_previews() {
	let mut h = geometry(json!({
		"In": ["group_input", {}],
		"Ball": ["mesh_ico_sphere", { "Radius": 0.1 }],
		"Curve": ["resample_curve", { "Curve": "@Ball.Mesh" }],
		"Warn": ["warning", { "Show": true, "Message": "careful" }],
		"Move": ["set_position", { "Geometry": "@In.Geometry" }],
		"Out": ["group_output", { "Geometry": "@Move" }],
	}));
	let o = h.session().doc.active().unwrap();
	// Ctrl+Shift+click: the viewer shows this node in the views
	h.hold(CTRL | Modifiers::SHIFT);
	click(&mut h, "Ball");
	h.hold(Modifiers::NONE);
	h.frames(2);
	let t = tree(&mut h, ROCKS);
	let v = t.by_kind("viewer").expect("a viewer").name.clone();
	assert!(linked(&mut h, ROCKS, "Ball.Mesh", &format!("{v}.Geometry")));
	// the stopwatch in the header
	assert!(h.click_text(egui_phosphor::regular::TIMER));
	h.frames(3);
	assert!(r3d_geonodes::modifier::report(o, "Rocks").is_some_and(|r| !r.times.is_empty()));
	over_canvas(&mut h);
	h.key("N");
	h.frames(2);
	let p = h.texts("Tree").pop().unwrap();
	h.click(p.x, p.y);
	h.frames(2);
	look(&mut h, "geometry_side");
	assert!(h.text("Time").is_some());
	h.click_text(egui_phosphor::regular::TIMER);
	fine(&mut h);
}
#[test]
fn a_link_on_the_empty_socket_makes_a_new_one() {
	let mut h = geometry(json!({
		"In": ["group_input", {}],
		"Ball": ["mesh_ico_sphere", { "Radius": 0.1 }],
		"Out": ["group_output", { "Geometry": "@In.Geometry" }],
	}));
	// an input of the group from a socket inside
	h.drag(at(&h, "Ball.Radius"), at(&h, "In.>+"), Primary);
	let t = tree(&mut h, ROCKS);
	assert!(t.interface.iter().any(|i| i.name == "Radius" && !i.output), "{:?}", t.interface);
	assert!(linked(&mut h, ROCKS, "In.Radius", "Ball.Radius"));
	h.drag(at(&h, "Ball.>UV Map"), at(&h, "Out.+"), Primary);
	assert!(linked(&mut h, ROCKS, "Ball.UV Map", "Out.UV Map"));
	// an item of a zone
	run(&mut h, "node.add", json!({ "tree": ROCKS, "kind": "repeat", "at": [-500.0, 500.0] }));
	h.frames(1);
	h.key("Home");
	over_canvas(&mut h);
	h.key("Home");
	h.frames(2);
	let z = tree(&mut h, ROCKS).by_kind("repeat_input").unwrap().name.clone();
	h.drag(at(&h, "In.>Radius"), at(&h, &format!("{z}.+")), Primary);
	assert!(linked(&mut h, ROCKS, "In.Radius", &format!("{z}.Radius")));
	fine(&mut h);
}
fn over_canvas(h: &mut Headless) {
	let p = at(h, "");
	h.point(p.x, p.y);
}
#[test]
fn a_pinned_graph_stays() {
	let mut h = shader();
	assert!(h.click_text(egui_phosphor::regular::PUSH_PIN));
	run(&mut h, "object.add_empty", json!({ "name": "Other" }));
	h.frames(2);
	assert!(h.place("Noise").is_some(), "another object is active, the graph is still there");
	let p = h.texts(egui_phosphor::regular::PUSH_PIN).pop().unwrap();
	h.click(p.x, p.y);
	h.frames(2);
	assert!(h.text("Noise Texture").is_none());
	fine(&mut h);
}
#[test]
fn an_empty_graph_offers_a_beginning() {
	let mut h = window([1200.0, 700.0]);
	h.only("shader", Json::Null);
	assert!(h.click_text(&format!("{}  New Material", egui_phosphor::regular::PLUS)));
	h.frames(2);
	assert!(h.place("Surface").is_some());
	assert!(h.click_text("World"));
	h.frames(2);
	if !h.click_text(&format!("{}  New World", egui_phosphor::regular::PLUS)) {
		assert!(h.click_text(&format!("{}  Use Nodes", egui_phosphor::regular::PLUS)));
	}
	h.frames(2);
	assert!(h.place("Background").is_some());
	h.only("geometry", Json::Null);
	assert!(h.click_text(&format!("{}  New graph on the object", egui_phosphor::regular::PLUS)));
	h.frames(2);
	assert!(h.place("Group Input").is_some() && h.place("Group Output").is_some());
	fine(&mut h);
}
#[test]
fn a_node_gets_wider_and_a_name() {
	let mut h = shader();
	let w = |h: &mut Headless| tree(h, RUST).find("Noise").unwrap().width;
	let a = w(&mut h);
	let p = at(&h, "Noise.>Fac") + Vec2::new(-1.0, 70.0);
	h.drag(p, p + Vec2::new(60.0, 0.0), Primary);
	assert!((w(&mut h) - a - 60.0).abs() < 4.0, "{a} {}", w(&mut h));
	click(&mut h, "Noise");
	h.key("F2");
	h.type_text("Clouds");
	h.key("Enter");
	h.frames(2);
	assert_eq!(tree(&mut h, RUST).find("Noise").unwrap().label, "Clouds");
	assert!(h.text("Clouds").is_some());
	fine(&mut h);
}
#[test]
fn the_right_click_opens_a_menu() {
	let mut h = shader();
	let p = at(&h, "Bump");
	h.point(p.x, p.y);
	h.button(Secondary, true);
	h.button(Secondary, false);
	h.frames(4);
	assert_eq!(selected(&mut h, RUST), ["Bump"]);
	look(&mut h, "menu");
	assert!(h.click_text("Mute"));
	assert!(tree(&mut h, RUST).find("Bump").unwrap().mute);
	h.frames(3);
	look(&mut h, "menu2");
	assert!(h.text("Make Group").is_none(), "the menu is gone");
	fine(&mut h);
}
/// Without typing: the mouse goes from Shift+A to a category and to the node in it.
#[test]
fn nodes_can_be_chosen_with_the_mouse() {
	let mut h = shader();
	over(&mut h);
	h.key("Shift+A");
	h.frames(3);
	let p = h.text("Texture").unwrap_or_else(|| panic!("no Texture in {:?}", h.written()));
	h.point(p.x, p.y);
	h.frames(3);
	assert!(h.click_text("Brick Texture"), "no Brick Texture in {:?}", h.written());
	let p = free(&h) + Vec2::new(100.0, 30.0);
	h.click(p.x, p.y);
	h.frames(2);
	assert!(tree(&mut h, RUST).nodes.iter().any(|n| n.kind == "tex_brick"));
	fine(&mut h);
}
