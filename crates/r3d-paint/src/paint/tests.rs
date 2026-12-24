use super::*;
use crate::stroke::decode;
use crate::testing::*;
use glam::Vec4Swizzles;
use r3d_geom::prim;
use serde_json::{Value as Json, json};
use std::time::Instant;

/// The sheet fills the whole texture.
fn page() -> Mesh {
	let mut m = sheet();
	let uv: Vec<Vec2> = m.corner_verts.iter().map(|v| m.positions[*v as usize].truncate() * 0.5 + 0.5).collect();
	m.set_attr("UVMap", Domain::Corner, AttrData::Vec2(uv.into()));
	m
}
/// A ball whose map has seams everywhere.
fn globe() -> Session {
	let mut s = session(ball(4));
	run(&mut s, "uv.cube_project", json!({}));
	run(&mut s, "uv.pack_islands", json!({ "margin": 0.02 }));
	s
}
fn image<'a>(s: &'a Session, name: &str) -> &'a Image {
	s.doc.images.get(s.doc.find::<Image>(name).unwrap_or_else(|| panic!("no image {name}"))).unwrap()
}
/// Pixel of an image as it is kept.
fn px(s: &Session, name: &str, x: usize, y: usize) -> Vec4 {
	let (i, f) = Source::picture(image(s, name)).unwrap();
	i.at(f, x, y)
}
/// Pixel of the sheet's texture at a place.
fn at(s: &Session, name: &str, x: f32, y: f32) -> Vec4 {
	let i = image(s, name);
	px(s, name, (((x * 0.5 + 0.5) * i.width as f32) as usize).min(i.width as usize - 1), (((0.5 - y * 0.5) * i.height as f32) as usize).min(i.height as usize - 1))
}
fn go(s: &mut Session, id: &str, p: Json) -> Json {
	run(s, id, p)
}
fn material_of(s: &Session) -> &Material {
	s.doc.materials.get(layers::material(s, "").unwrap()).unwrap()
}
const BASE: &str = "Painted Base Color";

#[test]
fn strokes_on_layers() {
	let mut s = session(page());
	let r = go(&mut s, "paint.setup", json!({ "width": 256, "maps": ["base_color", "roughness", "height"] }));
	assert_eq!(r["images"].as_array().unwrap().len(), 4, "{r}");
	assert!(r3d_nodes::graph::check(&s.doc, &material_of(&s).nodes).is_empty());
	let grey = encode(Vec4::new(0.8, 0.8, 0.8, 1.0));
	assert!(at(&s, BASE, 0.0, 0.0).abs_diff_eq(grey, 3e-3) && at(&s, "Painted Normal", 0.0, 0.0).abs_diff_eq(Vec4::new(0.5, 0.5, 1.0, 1.0), 5e-3));
	go(&mut s, "paint.stroke", json!({ "points": [[-0.5, 0.0, 0.0], [0.5, 0.0, 0.0]], "radius": 0.2, "color": [1.0, 0.0, 0.0, 1.0], "roughness": 0.25, "height": 0.9 }));
	assert!(at(&s, BASE, 0.0, 0.0).abs_diff_eq(Vec4::new(1.0, 0.0, 0.0, 1.0), 0.02), "{}", at(&s, BASE, 0.0, 0.0));
	assert!((at(&s, "Painted Roughness", 0.0, 0.0).x - 0.25).abs() < 0.01 && (at(&s, "Painted Height", 0.0, 0.0).x - 0.9).abs() < 0.02);
	assert!(at(&s, BASE, 0.0, 0.25).abs_diff_eq(grey, 3e-3) && at(&s, BASE, 0.8, 0.0).abs_diff_eq(grey, 3e-3));
	// half way out half as much
	assert!((at(&s, BASE, 0.0, 0.1).y / grey.y - 0.5).abs() < 0.06, "{}", at(&s, BASE, 0.0, 0.1).y / grey.y);
	// the slope looks away from the ridge
	assert!(at(&s, "Painted Normal", 0.0, 0.1).y > 0.53 && at(&s, "Painted Normal", 0.0, -0.1).y < 0.47);
	// one stroke does not add up, two do
	let half = json!({ "points": [[0.0, 0.6, 0.0], [0.3, 0.6, 0.0], [0.0, 0.6, 0.0]], "radius": 0.15, "strength": 0.5, "color": [0, 0, 0, 1], "falloff": "constant" });
	go(&mut s, "paint.stroke", half.clone());
	assert!((at(&s, BASE, 0.1, 0.6).x / grey.x - 0.5).abs() < 0.01);
	go(&mut s, "paint.stroke", half);
	assert!((at(&s, BASE, 0.1, 0.6).x / grey.x - 0.25).abs() < 0.01);
	go(&mut s, "paint.stroke", json!({ "points": [[0.1, 0.6, 0.0]], "radius": 0.3, "brush": "erase", "falloff": "constant" }));
	assert!(at(&s, BASE, 0.1, 0.6).abs_diff_eq(grey, 3e-3), "the layer is empty again");
	s.undo();
	assert!((at(&s, BASE, 0.1, 0.6).x / grey.x - 0.25).abs() < 0.01);
	(0..3).for_each(|_| drop(s.undo()));
	assert!(at(&s, BASE, 0.0, 0.0).abs_diff_eq(grey, 3e-3) && material_of(&s).paint.layers[1].maps.iter().all(|m| m.tiles.0.is_empty()));
	s.redo();
	assert!(at(&s, BASE, 0.0, 0.0).x > 0.98);
	let r = go(&mut s, "paint.pick", json!({ "point": [0, 0, 0] }));
	assert!((r["color"][0].as_f64().unwrap() - 1.0).abs() < 0.03 && (r["roughness"].as_f64().unwrap() - 0.25).abs() < 0.01, "{r}");
}
#[test]
fn layers_mix() {
	let mut s = session(page());
	go(&mut s, "paint.setup", json!({ "width": 128, "maps": ["base_color"], "keep": false }));
	let c = |s: &Session| at(s, BASE, 0.0, 0.0);
	go(&mut s, "paint.layer_set", json!({ "layer": "Base", "map": "base_color", "value": [0.5, 0.5, 0.5] }));
	let e = |v: f32| encode(Vec4::splat(v)).x;
	assert!((c(&s).x - e(0.5)).abs() < 3e-3);
	go(&mut s, "paint.layer_add", json!({ "name": "Shade", "kind": "fill", "color": [0.2, 0.2, 0.2, 1.0], "blend": "multiply", "opacity": 0.5 }));
	let want = e(0.5) * (1.0 + e(0.2)) * 0.5;
	assert!((c(&s).x - want).abs() < 4e-3, "{} {want}", c(&s).x);
	// a mask painted in: only where it is light
	go(&mut s, "paint.layer_mask", json!({ "op": "black" }));
	assert!((c(&s).x - e(0.5)).abs() < 3e-3);
	go(&mut s, "paint.stroke", json!({ "points": [[0, 0, 0]], "radius": 0.3, "falloff": "constant" }));
	assert!((c(&s).x - want).abs() < 4e-3 && (at(&s, BASE, 0.5, 0.0).x - e(0.5)).abs() < 3e-3);
	go(&mut s, "paint.layer_mask", json!({ "op": "invert" }));
	assert!((c(&s).x - e(0.5)).abs() < 3e-3 && (at(&s, BASE, 0.5, 0.0).x - want).abs() < 4e-3);
	go(&mut s, "paint.layer_mask", json!({ "op": "remove" }));
	// a group fades what is in it
	go(&mut s, "paint.layer_add", json!({ "name": "All", "kind": "group" }));
	go(&mut s, "paint.layer_add", json!({ "name": "Red", "kind": "fill", "color": [1, 0, 0, 1], "group": "All" }));
	assert!(c(&s).abs_diff_eq(Vec4::new(1.0, 0.0, 0.0, 1.0), 3e-3));
	// properties work without a command of their own
	let id = layers::material(&s, "").unwrap();
	let k = material_of(&s).paint.layers.iter().position(|l| l.name == "All").unwrap();
	let path = format!("{}/paint/layers/{k}/opacity", s.doc.path_of(id.into()));
	go(&mut s, "prop.set", json!({ "path": path, "value": 0.25 }));
	assert!((c(&s).y - want * 0.75).abs() < 5e-3, "{} {want}", c(&s).y);
	s.undo();
	assert!(c(&s).y < 5e-3);
	s.redo();
	let whole = image(&s, BASE).pixels.clone();
	go(&mut s, "paint.layer_merge", json!({ "what": "visible" }));
	assert_eq!(material_of(&s).paint.layers.len(), 1);
	let (Pixels::U8(a), Pixels::U8(b)) = (&whole, &image(&s, BASE).pixels) else { panic!() };
	assert!(a.iter().zip(b.iter()).all(|(a, b)| a.abs_diff(*b) <= 1), "the same picture from one layer");
	s.undo();
	go(&mut s, "paint.layer_move", json!({ "layer": "Shade", "by": 9 }));
	assert_eq!(material_of(&s).paint.layers.last().unwrap().name, "Shade");
	go(&mut s, "paint.layer_remove", json!({ "layer": "All" }));
	assert!(material_of(&s).paint.layers.iter().all(|l| l.group.is_empty()));
	go(&mut s, "paint.layer_duplicate", json!({ "layer": "Shade" }));
	go(&mut s, "paint.map_add", json!({ "map": "height" }));
	assert!(r3d_nodes::graph::check(&s.doc, &material_of(&s).nodes).is_empty() && material_of(&s).paint.image("normal").is_some());
	go(&mut s, "paint.resize", json!({ "width": 64 }));
	assert_eq!(image(&s, BASE).width, 64);
	go(&mut s, "paint.map_remove", json!({ "map": "height" }));
	// a group in itself
	go(&mut s, "paint.layer_add", json!({ "name": "A", "kind": "group" }));
	assert!(s.run("paint.layer_set", json!({ "layer": "A", "group": "A" })).is_err());
}
#[test]
fn a_material_becomes_layers() {
	let mut s = session(page());
	// a checker in the colour, a number for the roughness
	s.run("material.new", json!({ "name": "Check", "set": { "Roughness": 0.7 } })).unwrap();
	let id = s.doc.find::<Material>("Check").unwrap();
	let mut m = s.doc.get(id).unwrap().clone();
	r3d_nodes::graph::build(&s.doc, &mut m.nodes, &json!({ "nodes": { "C": ["tex_checker", { "Vector": "@U.UV", "Color1": [1, 0, 0, 1], "Color2": [0, 0, 1, 1], "Scale": 2.0 }], "U": "tex_coord", "Surface": { "set": { "Base Color": "@C" } } } }), Default::default()).unwrap();
	*s.doc.get_mut(id).unwrap() = m;
	go(&mut s, "paint.setup", json!({ "width": 64 }));
	let l: Vec<Vec4> = [(-0.5, 0.5), (0.5, 0.5), (0.5, -0.5), (-0.5, -0.5)].iter().map(|p| at(&s, "Check Base Color", p.0, p.1)).collect();
	assert!(l[0] == l[2] && l[1] == l[3] && l[0] != l[1] && l.iter().all(|c| c.y == 0.0 && c.x + c.z == 1.0), "{l:?}");
	assert!((at(&s, "Check Roughness", 0.0, 0.0).x - 0.7).abs() < 3e-3);
	// a second material as a fill
	s.run("material.new", json!({ "name": "Gold", "assign": false, "set": { "Metallic": 1.0, "Base Color": [1.0, 0.7, 0.2, 1.0] } })).unwrap();
	go(&mut s, "paint.layer_add", json!({ "name": "Gold", "kind": "fill", "source": "Gold" }));
	assert!(at(&s, "Check Metallic", 0.3, 0.3).x > 0.99 && at(&s, "Check Base Color", 0.3, 0.3).abs_diff_eq(encode(Vec4::new(1.0, 0.7, 0.2, 1.0)), 5e-3));
}
/// Places on both sides of every seam, a little inside the triangles, and their pixels.
fn seams(s: &mut Session, name: &str) -> Vec<(Vec3, Vec4, Vec4)> {
	let o = s.active().unwrap();
	let m = evaluated(s, o).unwrap();
	let uv = m.uvs().unwrap();
	let mut by: std::collections::HashMap<u32, Vec<(Vec2, Vec2)>> = Default::default();
	for f in 0..m.faces() {
		let r = m.face_range(f);
		for c in r.clone() {
			let n = if c + 1 == r.end { r.start } else { c + 1 };
			let flip = m.edges[m.corner_edges[c] as usize][0] != m.corner_verts[c];
			let (a, b) = (uv[c], uv[n]);
			by.entry(m.corner_edges[c]).or_default().push(if flip { (b, a) } else { (a, b) });
		}
	}
	let i = image(s, name);
	let look = |q: Vec2| px(s, name, ((q.x * i.width as f32) as usize).min(i.width as usize - 1), (((1.0 - q.y) * i.height as f32) as usize).min(i.height as usize - 1));
	by.iter().filter(|(_, l)| l.len() == 2 && (l[0].0.distance(l[1].0) > 1e-3 || l[0].1.distance(l[1].1) > 1e-3)).map(|(e, l)| {
		let [a, b] = m.edges[*e as usize].map(|v| m.positions[v as usize]);
		((a + b) * 0.5, look((l[0].0 + l[0].1) * 0.5), look((l[1].0 + l[1].1) * 0.5))
	}).collect()
}
#[test]
fn no_seams() {
	let mut s = globe();
	go(&mut s, "paint.setup", json!({ "width": 512, "maps": ["base_color"] }));
	let p: Vec<[f32; 3]> = (0..=30).map(|i| { let a = i as f32 * 0.1; Vec3::new(a.cos(), a.sin() * 0.8, (a * 2.0).sin() * 0.6).normalize().into() }).collect();
	go(&mut s, "paint.stroke", json!({ "points": p, "radius": 0.35, "color": [0, 0, 0, 1] }));
	let l = seams(&mut s, BASE);
	let painted = l.iter().filter(|x| x.1.x < 0.5).count();
	assert!(l.len() > 50 && painted > 10, "{} {painted}", l.len());
	let worst = l.iter().map(|x| (x.1 - x.2).abs().max_element()).fold(0.0, f32::max);
	assert!(worst < 0.06, "both sides of a seam have the same colour: {worst}");
	// brushes that look at the neighbours: red and blue halves, softened and smeared over the seams
	for (b, more) in [("soften", json!({ "blur": 3.0, "strength": 1.0 })), ("smear", json!({}))] {
		let mut s = globe();
		go(&mut s, "paint.setup", json!({ "width": 512, "maps": ["base_color"] }));
		let half = |c: [f32; 4], x: f32| json!({ "color": c, "points": [[x, 0, 0]], "radius": 1.41, "falloff": "constant", "through": true });
		go(&mut s, "paint.stroke", half([1.0, 0.0, 0.0, 1.0], 1.0));
		go(&mut s, "paint.stroke", half([0.0, 0.0, 1.0, 1.0], -1.0));
		let mut j = json!({ "brush": b, "points": (0..=24).map(|i| { let a = i as f32 * 0.13; Vec3::new((a * 4.0).sin() * 0.3, a.cos(), a.sin()).normalize().to_array() }).collect::<Vec<_>>(), "radius": 0.4 });
		more.as_object().unwrap().iter().for_each(|(k, v)| j[k] = v.clone());
		go(&mut s, "paint.stroke", j);
		let l = seams(&mut s, BASE);
		let mixed = l.iter().filter(|x| x.1.x > 0.1 && x.1.x < 0.9).count();
		let far = l.iter().filter(|x| (x.1 - x.2).abs().max_element() > 0.25).count();
		assert!(mixed > 2 && far <= l.len() / 40, "{b}: {mixed} mixed, {far} of {} differ", l.len());
	}
}
#[test]
fn soften_smear_clone() {
	let mut s = session(page());
	go(&mut s, "paint.setup", json!({ "width": 256, "maps": ["base_color"] }));
	go(&mut s, "paint.stroke", json!({ "points": [[-1.0, 0, 0]], "radius": 1.0, "falloff": "constant", "color": [0, 0, 0, 1] }));
	let old = image(&s, BASE).pixels.clone();
	let steep = |s: &Session| (at(s, BASE, 0.03, 0.0).x - at(s, BASE, -0.03, 0.0).x).abs();
	let a = steep(&s);
	go(&mut s, "paint.stroke", json!({ "brush": "soften", "points": [[0.0, -0.2, 0.0], [0.0, 0.2, 0.0]], "radius": 0.3, "strength": 1.0, "blur": 4.0 }));
	assert!(a > 0.85 && steep(&s) < 0.6, "{a} {}", steep(&s));
	s.undo();
	assert!(same_pixels(&image(&s, BASE).pixels, &old));
	go(&mut s, "paint.stroke", json!({ "brush": "smear", "points": [[-0.3, 0.0, 0.0], [0.3, 0.0, 0.0]], "radius": 0.2, "strength": 1.0 }));
	assert!(at(&s, BASE, 0.2, 0.0).x < 0.3 && at(&s, BASE, 0.2, 0.4).x > 0.8, "black goes along: {}", at(&s, BASE, 0.2, 0.0).x);
	s.undo();
	go(&mut s, "paint.stroke", json!({ "brush": "clone", "source": [-0.5, 0.0, 0.0], "points": [[0.5, 0.0, 0.0], [0.6, 0.0, 0.0]], "radius": 0.2, "falloff": "constant" }));
	assert!(at(&s, BASE, 0.5, 0.0).x < 0.02 && at(&s, BASE, 0.5, 0.4).x > 0.8);
	assert!(s.run("paint.stroke", json!({ "brush": "clone", "points": [[0, 0, 0]] })).is_err());
}
fn same_pixels(a: &Pixels, b: &Pixels) -> bool {
	matches!((a, b), (Pixels::U8(a), Pixels::U8(b)) if a == b)
}
#[test]
fn fills_and_gradients() {
	let mut s = globe();
	go(&mut s, "paint.setup", json!({ "width": 256, "maps": ["base_color"] }));
	// a ring round the ball keeps the paint in the upper part, over all seams
	let ring: Vec<[f32; 3]> = (0..=80).map(|i| { let a = i as f32 / 80.0 * std::f32::consts::TAU; [a.cos(), a.sin(), 0.0] }).collect();
	go(&mut s, "paint.stroke", json!({ "points": ring, "radius": 0.15, "falloff": "constant", "color": [0, 0, 0, 1], "spacing": 0.05 }));
	go(&mut s, "paint.fill", json!({ "point": [0, 0, 1], "color": [0, 1, 0, 1], "tolerance": 0.2 }));
	let look = |s: &mut Session, p: [f32; 3]| { let r = go(s, "paint.pick", json!({ "point": p })); let c = r["color"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap() as f32).collect::<Vec<_>>(); Vec3::new(c[0], c[1], c[2]) };
	for (p, green) in [([0.0, 0.0, 1.0], true), ([0.7, 0.0, 0.7], true), ([-0.6, 0.5, 0.6], true), ([0.0, -0.8, 0.5], true), ([0.0, 0.0, -1.0], false), ([0.6, 0.5, -0.6], false)] {
		let c = look(&mut s, p);
		assert_eq!(c.y > 0.9 && c.x < 0.1, green, "{p:?} {c}");
	}
	assert!(look(&mut s, [1.0, 0.0, 0.0]).max_element() < 0.05);
	// a line with a soft edge leaves a pale rim, unless the paint goes on under it
	let pale = |s: &mut Session| (0..40).map(|i| { let a = 0.05 + i as f32 * 0.01; look(s, [a.cos(), 0.0, a.sin()]).min_element() }).fold(0f32, f32::max);
	for (grow, white) in [(0, true), (12, false)] {
		let mut s = globe();
		go(&mut s, "paint.setup", json!({ "width": 256, "maps": ["base_color"] }));
		go(&mut s, "paint.stroke", json!({ "points": ring, "radius": 0.15, "color": [0, 0, 0, 1], "spacing": 0.05 }));
		go(&mut s, "paint.fill", json!({ "point": [0, 0, 1], "color": [0, 1, 0, 1], "grow": grow }));
		assert_eq!(pale(&mut s) > 0.3, white, "{grow} {}", pale(&mut s));
	}
	go(&mut s, "paint.fill", json!({ "area": "all", "color": [0, 0, 1, 1] }));
	assert!(look(&mut s, [0.0, 0.0, -1.0]).abs_diff_eq(Vec3::Z, 0.02));
	go(&mut s, "paint.gradient", json!({ "from": [0, 0, -1], "to": [0, 0, 1], "color": [0, 0, 0, 1], "end": [1, 1, 1, 1] }));
	let (a, b) = (look(&mut s, [1.0, 0.0, 0.0]), look(&mut s, [0.866, 0.0, 0.5]));
	assert!((a.x - 0.5).abs() < 0.03 && (b.x - 0.75).abs() < 0.03, "{a} {b}");
	// only what may be painted
	let id = s.active_mesh().unwrap().1;
	let m = s.doc.meshes.get_mut(id).unwrap();
	let k: Buf<f32> = m.positions.iter().map(|p| if p.x > 0.0 { 1.0 } else { 0.0 }).collect();
	m.set_attr(attr::MASK, Domain::Vertex, AttrData::F32(k));
	go(&mut s, "paint.fill", json!({ "area": "all", "color": [1, 0, 0, 1] }));
	assert!(look(&mut s, [-0.8, 0.0, 0.2]).abs_diff_eq(Vec3::X, 0.02) && look(&mut s, [0.8, 0.0, 0.2]).x < 0.75);
	let r = go(&mut s, "paint.palette", json!({ "op": "from_image", "image": BASE, "count": 3 }));
	assert!(r["colors"].as_array().unwrap().len() == 3, "{r}");
	go(&mut s, "paint.pick", json!({ "point": [-0.8, 0.0, 0.2], "palette": "Mine" }));
	assert_eq!(cmd::palettes(&s.doc).iter().find(|p| p.0 == "Mine").unwrap().1.len(), 1);
}
#[test]
fn vertex_colours() {
	for corners in [false, true] {
		let mut s = session(sheet());
		go(&mut s, "paint.colors_add", json!({ "corners": corners }));
		let c = |s: &Session, x: f32, y: f32| {
			let m = mesh(s);
			let v = m.positions.iter().position(|p| p.distance(Vec3::new(x, y, 0.0)) < 1e-3).unwrap();
			let a = &m.attrs["Color"];
			let i = if corners { m.corner_verts.iter().position(|k| *k as usize == v).unwrap() } else { v };
			a.data.get4(i)
		};
		go(&mut s, "paint.stroke", json!({ "on": "vertex", "points": [[-0.5, 0, 0], [0.5, 0, 0]], "radius": 0.2, "color": [1, 0, 0, 1] }));
		assert!(c(&s, 0.0, 0.0).abs_diff_eq(Vec4::new(1.0, 0.0, 0.0, 1.0), 0.03) && c(&s, 0.0, 0.3) == Vec4::ONE);
		assert!((c(&s, 0.0, 0.1).y - 0.5).abs() < 0.05);
		s.undo();
		assert_eq!(c(&s, 0.0, 0.0), Vec4::ONE);
		go(&mut s, "paint.gradient", json!({ "on": "vertex", "from": [-1, 0, 0], "to": [1, 0, 0], "color": [0, 0, 0, 1], "end": [1, 1, 1, 1] }));
		assert!((c(&s, 0.5, 0.0).x - 0.75).abs() < 1e-3);
		go(&mut s, "paint.stroke", json!({ "on": "vertex", "brush": "clone", "source": [-0.5, 0, 0], "points": [[0.5, 0, 0]], "radius": 0.2, "falloff": "constant" }));
		assert!((c(&s, 0.55, 0.0).x - 0.275).abs() < 0.01, "{}", c(&s, 0.55, 0.0));
		go(&mut s, "paint.stroke", json!({ "on": "vertex", "brush": "smear", "points": [[0.6, 0, 0], [0.9, 0, 0]], "radius": 0.2, "strength": 1.0 }));
		assert!(c(&s, 0.8, 0.0).x < 0.7, "dark comes along: {}", c(&s, 0.8, 0.0));
		go(&mut s, "paint.fill", json!({ "on": "vertex", "point": [-0.9, 0, 0], "tolerance": 0.1, "color": [0, 1, 0, 1] }));
		assert!(c(&s, -0.9, 0.5) == Vec4::new(0.0, 1.0, 0.0, 1.0) && c(&s, 0.0, 0.0).x > 0.4);
		go(&mut s, "paint.stroke", json!({ "on": "vertex", "brush": "soften", "points": [[-0.7, -0.2, 0], [-0.7, 0.2, 0]], "radius": 0.3 }));
		go(&mut s, "paint.stroke", json!({ "on": "vertex", "brush": "erase", "points": [[0, 0, 0]], "radius": 0.2, "falloff": "constant" }));
		assert_eq!(c(&s, 0.0, 0.0).w, 0.0);
	}
}
#[test]
fn flat_pictures() {
	let mut s = session(sheet());
	let i = Image { name: "Tile".into(), width: 100, height: 60, source: ImageSource::Generated, generated_color: Vec4::ONE, ..Default::default() };
	s.doc.add(i);
	go(&mut s, "paint.stroke", json!({ "image": "Tile", "flat": true, "points": [[20, 10, 0], [40, 10, 0]], "radius": 5, "color": [1, 0, 0, 1], "falloff": "constant" }));
	assert!(px(&s, "Tile", 30, 10) == Vec4::new(1.0, 0.0, 0.0, 1.0) && px(&s, "Tile", 30, 20) == Vec4::ONE && px(&s, "Tile", 60, 10) == Vec4::ONE);
	// over the edge and in again
	go(&mut s, "paint.stroke", json!({ "image": "Tile", "flat": true, "wrap": true, "points": [[0, 0, 0]], "radius": 8, "color": [0, 0, 1, 1], "falloff": "constant" }));
	for (x, y) in [(1, 1), (98, 1), (1, 58), (98, 58)] {
		assert_eq!(px(&s, "Tile", x, y), Vec4::new(0.0, 0.0, 1.0, 1.0), "{x} {y}");
	}
	go(&mut s, "paint.fill", json!({ "image": "Tile", "flat": true, "point": [30, 10, 0], "color": [0, 1, 0, 1] }));
	assert!(px(&s, "Tile", 24, 12) == Vec4::new(0.0, 1.0, 0.0, 1.0) && px(&s, "Tile", 50, 30) == Vec4::ONE);
	go(&mut s, "paint.stroke", json!({ "image": "Tile", "flat": true, "brush": "clone", "source": [30, 10, 0], "points": [[70, 40, 0]], "radius": 4, "falloff": "constant" }));
	assert_eq!(px(&s, "Tile", 70, 40), Vec4::new(0.0, 1.0, 0.0, 1.0));
	// a picture on the tip, upright
	s.doc.add(Image { name: "Two".into(), width: 1, height: 2, color_space: ColorSpace::Srgb, pixels: Pixels::U8(vec![255, 0, 0, 255, 0, 0, 255, 255].into()), ..Default::default() });
	go(&mut s, "paint.stroke", json!({ "image": "Tile", "flat": true, "points": [[50, 30, 0]], "radius": 10, "falloff": "constant", "picture": { "name": "Two" } }));
	assert!(px(&s, "Tile", 50, 25).x > 0.9 && px(&s, "Tile", 50, 35).z > 0.9, "{} {}", px(&s, "Tile", 50, 25), px(&s, "Tile", 50, 35));
	// floats stay floats
	s.doc.add(Image { name: "Deep".into(), width: 64, height: 64, color_space: ColorSpace::Linear, pixels: Pixels::F32(vec![0.0; 64 * 64 * 4].into()), ..Default::default() });
	go(&mut s, "paint.stroke", json!({ "image": "Deep", "flat": true, "points": [[32, 32, 0]], "radius": 10, "falloff": "constant", "color": [4, 0, 0, 1] }));
	assert_eq!(px(&s, "Deep", 32, 32), Vec4::new(4.0, 0.0, 0.0, 1.0));
	// the same image seen on the surface
	let mut s = session(page());
	s.doc.add(Image { name: "Skin".into(), width: 64, height: 64, source: ImageSource::Generated, generated_color: Vec4::ONE, ..Default::default() });
	go(&mut s, "paint.stroke", json!({ "image": "Skin", "points": [[0.5, 0.5, 0]], "radius": 0.2, "color": [0, 0, 0, 1], "mirror": [true, false, false] }));
	assert!(at(&s, "Skin", 0.5, 0.5).x < 0.05 && at(&s, "Skin", -0.5, 0.5).x < 0.05 && at(&s, "Skin", 0.0, 0.5).x == 1.0);
}
/// A picture on the tip is mirrored as well, and the copy finds the surface where the two sides are not alike.
#[test]
fn mirrored_pictures() {
	let four = Image { name: "Four".into(), width: 2, height: 2, color_space: ColorSpace::Srgb, pixels: Pixels::U8(vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 0, 0, 0, 255].into()), ..Default::default() };
	// the right half is bent up
	for bent in [false, true] {
		let mut m = page();
		if bent {
			m.positions.make_mut().iter_mut().filter(|p| p.x > 0.0).for_each(|p| p.z += p.x * 0.15);
		}
		let mut s = session(m);
		s.doc.add(four.clone());
		s.doc.add(Image { name: "Skin".into(), width: 256, height: 256, source: ImageSource::Generated, generated_color: Vec4::ONE, ..Default::default() });
		let sweep = json!([[-0.5, -0.02, 0], [-0.5, 0.0, 0]]);
		go(&mut s, "paint.stroke", json!({ "image": "Skin", "points": sweep, "method": "dots", "radius": 0.3, "falloff": "constant", "picture": { "name": "Four" }, "mirror": [true, false, false] }));
		let mut n = 0;
		for (x, y) in [(-0.1, 0.1), (0.1, 0.1), (-0.1, -0.12), (0.1, -0.12), (0.18, 0.02), (-0.15, -0.2)] {
			let (l, r) = (at(&s, "Skin", -0.5 + x, y), at(&s, "Skin", 0.5 - x, y));
			assert!(l.abs_diff_eq(r, 0.15), "{x} {y} {bent}: {l} {r}");
			n += (l != Vec4::ONE) as u32;
		}
		assert!(n >= 5);
	}
}
#[test]
fn thin_parts_and_hidden_sides() {
	let mut m = prim::cube(2.0);
	m.positions.make_mut().iter_mut().for_each(|p| p.z *= 0.02);
	let mut s = session(m);
	go(&mut s, "uv.smart_project", json!({}));
	go(&mut s, "paint.setup", json!({ "width": 128, "maps": ["base_color"] }));
	let c = |s: &mut Session, z: f32| go(s, "paint.pick", json!({ "point": [0, 0, z] }))["color"][0].as_f64().unwrap();
	go(&mut s, "paint.stroke", json!({ "points": [[0, 0, 1]], "radius": 0.5, "color": [0, 0, 0, 1], "falloff": "constant" }));
	assert!(c(&mut s, 1.0) < 0.05 && c(&mut s, -1.0) > 0.7);
	go(&mut s, "paint.stroke", json!({ "points": [[0, 0, 1]], "radius": 0.5, "color": [0, 0, 0, 1], "falloff": "constant", "through": true }));
	assert!(c(&mut s, -1.0) < 0.05);
}
#[test]
fn in_parts_as_in_one() {
	let p: Vec<[f32; 3]> = (0..30).map(|i| [i as f32 * 0.03 - 0.5, (i as f32 * 0.4).sin() * 0.2, 0.0]).collect();
	for b in ["draw", "smear", "soften", "erase"] {
		let start = || {
			let mut s = session(page());
			go(&mut s, "paint.setup", json!({ "width": 256 }));
			go(&mut s, "paint.stroke", json!({ "points": [[-0.2, 0, 0]], "radius": 0.5, "color": [1, 0, 0, 1], "height": 0.8 }));
			s
		};
		let j = json!({ "brush": b, "points": p, "radius": 0.15 });
		let mut a = start();
		go(&mut a, "paint.stroke", j.clone());
		let mut s = start();
		let k: Stroke = serde_json::from_value(j).unwrap();
		let mut r = Painting::new(&mut s, &k.target, &k.tip, &k.way).unwrap();
		for q in &p {
			r.feed((*q).into(), 1.0);
			r.write(&mut s.doc, false);
		}
		r.finish();
		r.write(&mut s.doc, true);
		for n in [BASE, "Painted Height", "Painted Normal"] {
			assert!(same_pixels(&image(&a, n).pixels, &image(&s, n).pixels), "{b} {n}");
		}
	}
	let c = decode(encode(Vec4::new(0.3, 0.001, 2.0, 0.5)));
	assert!(c.xyz().abs_diff_eq(Vec3::new(0.3, 0.001, 2.0), 1e-4));
}
/// cargo test --profile fast -p r3d-paint paint::tests::speed -- --ignored --nocapture
#[test]
#[ignore]
fn speed() {
	for (maps, note) in [(json!(["base_color"]), "one map"), (json!(["base_color", "metallic", "roughness", "height", "emission"]), "five maps and a normal map")] {
		let mut s = session(ball(7));
		go(&mut s, "uv.sphere_project", json!({}));
		let t = Instant::now();
		go(&mut s, "paint.setup", json!({ "width": 4096, "maps": maps }));
		println!("4096 x 4096, {note}: set up in {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
		for b in ["draw", "smear", "soften", "clone"] {
			for r in [0.03, 0.15] {
				let k: Stroke = serde_json::from_value(json!({ "brush": b, "radius": r, "source": [0, 1, 0], "color": [1, 0, 0, 1], "roughness": 0.2, "metallic": 1.0, "height": 0.7, "emission": [0, 0, 1] })).unwrap();
				let t = Instant::now();
				let before = s.snapshot();
				let mut p = Painting::new(&mut s, &k.target, &k.tip, &k.way).unwrap();
				let first = t.elapsed().as_secs_f64() * 1e3;
				let mut l = Vec::new();
				for i in 0..60 {
					let q = Vec3::new(1.0, i as f32 * 0.012 - 0.35, 0.2).normalize();
					let t = Instant::now();
					p.feed(q, 1.0);
					p.write(&mut s.doc, false);
					l.push(t.elapsed().as_secs_f64() * 1e3);
				}
				let t = Instant::now();
				p.finish();
				p.write(&mut s.doc, true);
				s.commit("stroke", before);
				let c = t.elapsed().as_secs_f64() * 1e3;
				// (the first one copies the pictures, and a step without a dab costs nothing)
				let one = l[0];
				let mut l: Vec<f64> = l[1..].iter().copied().filter(|t| *t > 0.05).collect();
				l.sort_by(f64::total_cmp);
				println!("  {b} r {r}: begins in {first:.0} ms, the first dab {one:.1} ms, {:.2} ms per dab, worst {:.2}, undo step {c:.1} ms", l[l.len() / 2], l[l.len() - 1]);
			}
		}
	}
}
