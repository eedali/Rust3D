use super::*;
use crate::paint::pixels::Source;
use crate::testing::*;
use r3d_geom::prim;
use std::time::Instant;

fn mapped(mut m: Mesh, f: impl Fn(Vec3) -> Vec2) -> Mesh {
	let uv: Vec<Vec2> = m.corner_verts.iter().map(|v| f(m.positions[*v as usize])).collect();
	m.set_attr("UVMap", Domain::Corner, AttrData::Vec2(uv.into()));
	m
}
/// 2 x 2 units in n x n squares that fill the texture, moved.
fn page(n: u32, f: impl Fn(Vec3) -> Vec3) -> Mesh {
	let mut m = mapped(prim::grid(2.0, n, n), |p| p.truncate() * 0.5 + 0.5);
	m.positions.make_mut().iter_mut().for_each(|p| *p = f(*p));
	m
}
fn put_in(s: &mut Session, name: &str, m: Mesh, at: Vec3) {
	let id = s.doc.add(m);
	let mut o = Object::new(name, Some(id.into()));
	o.location = at;
	commands::add_object(s, o).unwrap();
	s.run("object.select", json!({ "objects": ["Clay"] })).unwrap();
}
/// Pixel under a place of the page.
fn at(s: &Session, name: &str, x: f32, y: f32) -> Vec4 {
	let i = s.doc.images.get(s.doc.find::<Image>(name).unwrap_or_else(|| panic!("no image {name}"))).unwrap();
	let (p, f) = Source::picture(i).unwrap();
	let k = |v: f32, n: i32| ((v * n as f32) as usize).min(n as usize - 1);
	p.at(f, k(x * 0.5 + 0.5, i.width), k(0.5 - y * 0.5, i.height))
}
#[track_caller]
fn near(a: Vec4, b: [f32; 3], e: f32) {
	assert!(a.truncate().abs_diff_eq(Vec3::from(b), e), "{a} is not {b:?}");
}

#[test]
fn normals_by_hand() {
	let mut s = session(page(1, |p| p));
	put_in(&mut s, "East", page(4, |p| p + Vec3::Z * (p.x * 0.1)), Vec3::ZERO);
	put_in(&mut s, "North", page(4, |p| p + Vec3::Z * (p.y * 0.1)), Vec3::ZERO);
	let n = Vec3::new(-0.1, 0.0, 1.0).normalize() * 0.5;
	run(&mut s, "bake.run", json!({ "from": ["East"], "extrusion": 0.2, "image": "E", "width": 32 }));
	near(at(&s, "E", 0.3, 0.3), [n.x + 0.5, 0.5, n.z + 0.5], 3e-3);
	run(&mut s, "bake.run", json!({ "from": ["North"], "extrusion": 0.2, "image": "N", "width": 32 }));
	near(at(&s, "N", 0.3, 0.3), [0.5, n.x + 0.5, n.z + 0.5], 3e-3);
	run(&mut s, "bake.run", json!({ "from": ["North"], "extrusion": 0.2, "image": "D", "width": 32, "directx": true, "float": true }));
	near(at(&s, "D", 0.3, 0.3), [0.5, 0.5 - n.x, n.z + 0.5], 1e-5);
	// a turned object: in its own space nothing changes, in the world everything does
	s.run("object.transform", json!({ "objects": ["Clay", "East"], "rotate": [90.0, 0.0, 0.0] })).unwrap();
	run(&mut s, "bake.run", json!({ "from": ["East"], "extrusion": 0.2, "image": "O", "width": 32, "space": "object", "float": true }));
	near(at(&s, "O", 0.3, 0.3), [n.x + 0.5, 0.5, n.z + 0.5], 1e-4);
	run(&mut s, "bake.run", json!({ "from": ["East"], "extrusion": 0.2, "image": "W", "width": 32, "space": "world", "float": true }));
	near(at(&s, "W", 0.3, 0.3), [n.x + 0.5, 0.5 - n.z, 0.5], 1e-4);
	// too short: says so
	let e = s.run("bake.run", json!({ "from": ["North"], "extrusion": 1e-4, "image": "X", "width": 32 })).unwrap_err().to_string();
	assert!(e.contains("extrusion"), "{e}");
	// a mirrored island: red follows u, green stays with v
	let mut s = session(mapped(prim::grid(2.0, 1, 1), |p| Vec2::new(-p.x, p.y) * 0.5 + 0.5));
	put_in(&mut s, "Both", page(4, |p| p + Vec3::Z * (p.x * 0.1 + p.y * 0.2)), Vec3::ZERO);
	let n = Vec3::new(-0.1, -0.2, 1.0).normalize() * 0.5;
	run(&mut s, "bake.run", json!({ "from": ["Both"], "extrusion": 0.4, "image": "M", "width": 32, "float": true }));
	near(at(&s, "M", 0.3, 0.3), [0.5 - n.x, n.y + 0.5, n.z + 0.5], 1e-5);
}
/// What the map is for: the coarse mesh with it looks as the fine one.
#[test]
fn normal_map_gives_the_shape_back() {
	let bumpy = |mut m: Mesh, k: f32| {
		m.positions.make_mut().iter_mut().for_each(|p| *p *= 1.0 + k * (p.x * 9.0).sin() * (p.y * 9.0).sin() * (p.z * 9.0).cos());
		m
	};
	let mut s = session(ball(3));
	run(&mut s, "uv.cube_project", json!({}));
	run(&mut s, "uv.pack_islands", json!({ "margin": 0.02 }));
	put_in(&mut s, "Fine", bumpy(ball(6), 0.02), Vec3::ZERO);
	run(&mut s, "bake.run", json!({ "from": ["Fine"], "extrusion": 0.1, "image": "N", "width": 512, "connect": true, "float": true }));
	let o = s.object("Clay").unwrap();
	let mat = s.doc.material_in(s.doc.objects.get(o).unwrap(), 0).unwrap();
	assert!(graph::check(&s.doc, &s.doc.get(mat).unwrap().nodes).is_empty());
	let m = mesh(&s).clone();
	let uv = texels::uv_map(&m, "").cloned();
	let k = Skin::new(m.clone(), uv);
	let b = skin::bend(&s.doc, mat).expect("a normal map");
	let (t, f) = m.tris();
	let spots: Vec<Spot> = t.iter().zip(&f).enumerate().map(|(i, (c, f))| Spot { k: i as u32, c: *c, face: *f, w: Vec3::splat(1.0 / 3.0) }).collect();
	let got = b.normals(&k, &spots, 0.01);
	let fine = Skin::new(s.doc.meshes.get(s.doc.objects.get(s.object("Fine").unwrap()).unwrap().data_id::<Mesh>().unwrap()).unwrap().clone(), None);
	let (ft, ff) = fine.mesh.tris();
	let tree = Tris::new(&ft.iter().map(|t| t.map(|c| fine.mesh.positions[fine.mesh.corner_verts[c as usize] as usize])).collect::<Vec<_>>());
	let (mut with, mut without) = (0.0, 0.0);
	for (s, g) in spots.iter().zip(&got) {
		let (p, n) = (k.position(s), k.normal(s));
		let h = tree.ray(p + n * 0.1, -n, 0.3).unwrap();
		let want = fine.normal(&Spot { k: 0, c: ft[h.tri as usize], face: ff[h.tri as usize], w: h.w });
		with += want.dot(*g).clamp(-1.0, 1.0).acos();
		without += want.dot(n).clamp(-1.0, 1.0).acos();
	}
	let (with, without) = (with / spots.len() as f32, without / spots.len() as f32);
	assert!(with < 0.01 && without > 0.05, "off by {with} instead of {without}");
	// the materials of the coarse mesh itself: its own bumps go into a plain normal map
	run(&mut s, "bake.run", json!({ "image": "Again", "width": 512, "float": true }));
	let (a, b) = ["N", "Again"].map(|n| Source::picture(s.doc.get(s.doc.find::<Image>(n).unwrap()).unwrap()).unwrap()).into();
	let x = Texels::new(&m, &m.positions, texels::uv_map(&m, "").unwrap(), 512, 512, 0, (0, 0), None);
	let far = (0..512 * 512).filter(|i| x.tri[*i] != NONE && !a.0.at(a.1, i % 512, i / 512).abs_diff_eq(b.0.at(b.1, i % 512, i / 512), 0.02)).count();
	assert!(far < x.covered / 200, "{far} of {}", x.covered);
}
#[test]
fn light_and_depth_by_hand() {
	// a floor with a wall of height 1 at x = 1, long enough
	let mut s = session(page(1, |p| p));
	let mut wall = prim::grid(2.0, 1, 1);
	wall.positions.make_mut().iter_mut().for_each(|p| *p = Vec3::new(1.0, p.x * 200.0, p.y * 0.5 + 0.5));
	put_in(&mut s, "Wall", wall, Vec3::ZERO);
	run(&mut s, "bake.run", json!({ "what": "ao", "occluders": ["Wall"], "distance": 1000.0, "samples": 1024, "image": "A", "width": 32, "float": true }));
	for x in [-0.9, 0.0, 0.5, 0.9f32] {
		let d = 1.0 - ((x * 0.5 + 0.5) * 32.0f32).floor() / 16.0 + 1.0 - 1.0 / 32.0;
		let want = 1.0 - (1.0 - d / (d * d + 1.0f32).sqrt()) / 2.0;
		near(at(&s, "A", x, 0.0), [want; 3], 0.01);
	}
	// alone the floor sees everything
	run(&mut s, "bake.run", json!({ "what": "ao", "image": "F", "width": 32 }));
	near(at(&s, "F", 0.0, 0.0), [1.0; 3], 1e-3);
	// a slab 0.1 thick; rays leave with a cosine around the normal
	let mut slab = prim::cube(2.0);
	slab.positions.make_mut().iter_mut().for_each(|p| p.z *= 0.05);
	let slab = mapped(slab, |p| if p.z > 0.0 { p.truncate() * 0.4 + 0.5 } else { Vec2::splat(-5.0) });
	let mut s = session(slab);
	run(&mut s, "bake.run", json!({ "what": "thickness", "distance": 1.0, "samples": 1024, "image": "T", "width": 32, "float": true }));
	near(at(&s, "T", 0.0, 0.0), [0.19; 3], 0.01);
	// heights and places
	let mut s = session(page(1, |p| p));
	put_in(&mut s, "Up", page(1, |p| p + Vec3::Z * 0.05), Vec3::ZERO);
	run(&mut s, "bake.run", json!({ "what": "height", "from": ["Up"], "extrusion": 0.1, "distance": 0.1, "image": "H", "width": 32, "float": true }));
	near(at(&s, "H", 0.2, 0.2), [0.75; 3], 1e-4);
	run(&mut s, "bake.run", json!({ "what": "position", "image": "P", "width": 32, "float": true }));
	near(at(&s, "P", 0.01, -0.99), [0.5 + 1.0 / 64.0, 1.0 / 64.0, 0.0], 1e-4);
}
#[test]
fn edges_and_grooves() {
	let mut s = session(page(100, |p| p + Vec3::Z * (0.1 * (p.x * std::f32::consts::PI * 2.0).cos())));
	run(&mut s, "bake.run", json!({ "what": "curvature", "distance": 0.1, "image": "C", "width": 64 }));
	run(&mut s, "bake.run", json!({ "what": "cavity", "distance": 0.1, "image": "V", "width": 64 }));
	let (top, side, low) = (at(&s, "C", 0.0, 0.0).x, at(&s, "C", 0.25, 0.0).x, at(&s, "C", 0.5, 0.0).x);
	assert!(top > 0.58 && (side - 0.5).abs() < 0.03 && low < 0.42, "{top} {side} {low}");
	assert!((top + low - 1.0).abs() < 0.04, "a groove is a ridge from below: {top} {low}");
	let (top, low) = (at(&s, "V", 0.0, 0.0).x, at(&s, "V", 0.5, 0.0).x);
	assert!(top > 0.97 && low < 0.85, "{top} {low}");
}
#[test]
fn materials_ids_and_colours() {
	let mut s = session(page(8, |p| p));
	run(&mut s, "material.new", json!({ "name": "Red", "set": { "Roughness": 0.3, "Metallic": 1.0 } }));
	let id = s.doc.find::<Material>("Red").unwrap();
	let mut m = s.doc.get(id).unwrap().clone();
	graph::build(&s.doc, &mut m.nodes, &json!({ "nodes": { "Tex": "tex_coord", "Surface": { "set": { "Base Color": "@Tex.UV" } } } }), BuildOptions::default()).unwrap();
	*s.doc.get_mut(id).unwrap() = m;
	for (what, want) in [("roughness", [0.3; 3]), ("metallic", [1.0; 3])] {
		run(&mut s, "bake.run", json!({ "what": what, "image": what, "width": 32 }));
		near(at(&s, what, 0.5, 0.5), want, 3e-3);
	}
	run(&mut s, "bake.run", json!({ "what": "base_color", "image": "B", "width": 32, "float": true }));
	near(at(&s, "B", 0.01, 0.51), [0.5 + 1.0 / 64.0, 0.75 + 1.0 / 64.0, 0.0], 1e-3);
	run(&mut s, "bake.run", json!({ "what": "base_color", "image": "B8", "width": 32 }));
	near(at(&s, "B8", 0.01, 0.51), [encode(Vec4::splat(0.5156)).x, encode(Vec4::splat(0.7656)).x, 0.0], 4e-3);
	// ids: every face set its own colour
	run(&mut s, "sculpt.gesture", json!({ "what": "face_set", "points": [[0.2, 0.2, 0], [0.8, 0.2, 0], [0.8, 0.8, 0], [0.2, 0.8, 0]], "sight": [0, 0, -1] }));
	run(&mut s, "bake.run", json!({ "what": "id", "ids": "face_set", "image": "I", "width": 32 }));
	assert!(at(&s, "I", 0.5, 0.5).distance(at(&s, "I", -0.5, -0.5)) > 0.3);
	// vertex colours into a texture and back
	let m = s.doc.meshes.get_mut(s.active_mesh().unwrap().1).unwrap();
	let c: Vec<Vec4> = m.positions.iter().map(|p| Vec4::new(p.x * 0.5 + 0.5, p.y * 0.5 + 0.5, 0.25, 1.0)).collect();
	m.set_attr("Color", Domain::Vertex, AttrData::Vec4(c.clone().into()));
	run(&mut s, "bake.run", json!({ "what": "attribute", "image": "K", "width": 128, "float": true }));
	near(at(&s, "K", 0.5, -0.5), [0.75 + 1.0 / 256.0, 0.25 - 1.0 / 256.0, 0.25], 1e-4);
	run(&mut s, "bake.to_vertices", json!({ "what": "image", "source": "K", "name": "Back" }));
	let m = mesh(&s);
	assert_eq!(m.active_color, "Back");
	let b = m.vec4s("Back").unwrap();
	assert!(m.positions.iter().zip(b.iter()).zip(&c).all(|((p, a), b)| p.x.abs().max(p.y.abs()) > 0.99 || a.abs_diff_eq(*b, 4e-3)));
	run(&mut s, "bake.to_vertices", json!({ "what": "position", "corners": true, "name": "Where" }));
	assert_eq!(mesh(&s).attrs["Where"].domain, Domain::Corner);
	let e = s.run("bake.run", json!({ "what": "attribute", "attribute": "Nothing" })).unwrap_err().to_string();
	assert!(e.contains("Back"), "names what there is: {e}");
}
#[test]
fn other_map_tiles_and_atlas() {
	// the second map is turned by a right angle
	let mut m = page(4, |p| p);
	let turned: Vec<Vec2> = m.vec2s("UVMap").unwrap().iter().map(|u| Vec2::new(1.0 - u.y, u.x)).collect();
	m.set_attr("Turned", Domain::Corner, AttrData::Vec2(turned.into()));
	let mut s = session(m);
	run(&mut s, "bake.run", json!({ "what": "position", "image": "P", "uv": "UVMap", "width": 64, "float": true }));
	run(&mut s, "bake.run", json!({ "what": "image", "source": "P", "source_uv": "UVMap", "uv": "Turned", "image": "Q", "width": 64, "float": true }));
	// the place (x, y) now lies at u = 1 - v, v = u
	near(at(&s, "Q", -0.5 + 0.01, 0.25 + 0.01), [0.25 / 2.0 + 0.5, 0.75, 0.0], 0.02);
	// UDIM: the right half goes into the next tile
	let mut m = prim::grid(2.0, 2, 2);
	m = mapped(m, |p| p.truncate() * 0.5 + 0.5);
	let uv: Vec<Vec2> = (0..m.faces()).flat_map(|f| { let r = m.face_range(f); let side = r.clone().map(|c| m.positions[m.corner_verts[c] as usize].x).sum::<f32>(); r.map(|c| { let p = m.positions[m.corner_verts[c] as usize]; Vec2::new(if side > 0.0 { 1.05 + p.x * 0.9 } else { 0.95 + p.x * 0.9 }, p.y * 0.45 + 0.5) }).collect::<Vec<_>>() }).collect();
	m.set_attr("UVMap", Domain::Corner, AttrData::Vec2(uv.into()));
	let mut s = session(m);
	let r = run(&mut s, "bake.run", json!({ "what": "position", "image": "U", "width": 64, "margin": 2, "connect": false }));
	assert_eq!(r["images"], json!(["U.1001", "U.1002"]));
	assert!(at(&s, "U.1001", 0.0, 0.0).x < 0.5 && at(&s, "U.1002", 0.0, 0.0).x > 0.5);
	// two pixels beyond the island, no further
	let y = |x: usize| at(&s, "U.1001", (x as f32 + 0.5) / 32.0 - 1.0, 0.0).w;
	let first = (0..64).find(|x| y(*x) > 0.0).unwrap();
	assert_eq!(first, 1, "the island begins at pixel 3 (0.05 * 64 = 3.2)");
	assert_eq!(r3d_nodes::shader::udim_tiles(&s.doc, s.doc.find::<Image>("U.1001").unwrap()).len(), 1);
	// two objects in one texture
	let half = |k: f32| mapped(prim::grid(2.0, 1, 1), move |p| Vec2::new(p.x * 0.2 + 0.25 + k, p.y * 0.4 + 0.5));
	let mut s = session(half(0.0));
	put_in(&mut s, "Second", half(0.5), Vec3::new(5.0, 0.0, 0.0));
	run(&mut s, "bake.run", json!({ "what": "id", "objects": ["Clay", "Second"], "image": "T", "width": 64 }));
	assert!(at(&s, "T", -0.5, 0.0).distance(at(&s, "T", 0.5, 0.0)) > 0.3);
}
#[test]
fn cages_and_smooth_edges() {
	// a step at x = 0 of the detailed mesh, seen at 1, 2 x 2 and 4 x 4 places per pixel
	let mut s = session(page(1, |p| p));
	put_in(&mut s, "Step", page(2, |p| if p.x > 0.01 { p + Vec3::Z * 0.1 } else { p }), Vec3::ZERO);
	run(&mut s, "bake.run", json!({ "what": "height", "from": ["Step"], "extrusion": 0.3, "distance": 0.1, "image": "H", "width": 33, "antialias": 4, "float": true }));
	near(at(&s, "H", -0.5, 0.0), [0.5; 3], 1e-3);
	let mid = at(&s, "H", 0.0, 0.0).x;
	assert!(mid > 0.5 && mid < 0.6, "{mid}");
	// a cage pushed to the side: rays come from there
	let mut s = session(page(1, |p| p));
	put_in(&mut s, "Cage", page(1, |p| p + Vec3::new(0.5, 0.0, 0.5)), Vec3::ZERO);
	put_in(&mut s, "Roof", page(1, |p| p * 3.0 + Vec3::Z * 0.25), Vec3::ZERO);
	run(&mut s, "bake.run", json!({ "what": "position", "from": ["Roof"], "cage": "Cage", "image": "C", "width": 32, "float": true }));
	let v = at(&s, "C", 0.01, 0.01);
	assert!((v.x - (0.5 + 1.0 / 64.0 + 0.125)).abs() < 1e-4 && (v.y - (0.5 + 1.0 / 64.0)).abs() < 1e-4, "{v}");
}
/// A coloured page under a ball, in white light from everywhere.
fn lit() -> Option<Session> {
	if !r3d_gpu::Gpu::shared().is_ok_and(|g| g.ray && g.bindless) {
		return None;
	}
	let mut s = session(page(1, |p| p * 4.0));
	let mut m = Material { name: "Paint".into(), ..Default::default() };
	graph::build(&s.doc, &mut m.nodes, &json!({ "nodes": { "Surface": ["bsdf_diffuse", { "Color": [0.8, 0.4, 0.2, 1.0] }], "Out": ["output_material", { "Surface": "@Surface" }] } }), BuildOptions { clear: true, layout: true }).unwrap();
	let m = s.doc.add(m);
	let me = s.active_mesh().unwrap().1;
	s.doc.meshes.get_mut(me).unwrap().materials = vec![m];
	put_in(&mut s, "Ball", ball(4), Vec3::new(2.0, 0.0, 1.0));
	let w = s.doc.add(r3d_core::World { name: "White".into(), kind: WorldKind::Color, color: Vec3::ONE, strength: 1.0, ..Default::default() });
	s.doc.active_scene_mut().world = w;
	Some(s)
}
#[test]
fn light_of_the_sky() {
	let Some(mut s) = lit() else { return };
	// the page is 8 wide: the ball stands at x = 0.5 of its map
	let go = |s: &mut Session, name: &str, p: Json| {
		let mut j = json!({ "image": name, "width": 32, "float": true, "samples": 256, "denoise": false });
		p.as_object().unwrap().iter().for_each(|(k, v)| j[k] = v.clone());
		run(s, "bake.run", j)
	};
	let mean = |s: &Session, n: &str| [(-0.9, -0.9), (-0.9, 0.9), (-0.8, 0.0), (-0.8, 0.5)].iter().map(|p| at(s, n, p.0, p.1)).sum::<Vec4>() / 4.0;
	go(&mut s, "All", json!({ "what": "combined" }));
	near(mean(&s, "All"), [0.8, 0.4, 0.2], 0.02);
	assert!(at(&s, "All", 0.5, 0.0).x < 0.3, "under the ball {}", at(&s, "All", 0.5, 0.0));
	go(&mut s, "Light", json!({ "what": "diffuse" }));
	near(mean(&s, "Light"), [1.0; 3], 0.02);
	go(&mut s, "Color", json!({ "what": "diffuse", "direct": false, "indirect": false, "color": true }));
	near(at(&s, "Color", 0.5, 0.0), [0.8, 0.4, 0.2], 1e-3);
	// what comes straight and what comes from the ball are together the whole
	go(&mut s, "Direct", json!({ "what": "combined", "indirect": false }));
	go(&mut s, "Indirect", json!({ "what": "combined", "direct": false }));
	for (x, y) in [(-0.9, -0.9), (0.4, 0.1), (0.2, 0.0)] {
		let (a, b, c) = (at(&s, "Direct", x, y), at(&s, "Indirect", x, y), at(&s, "All", x, y));
		assert!((a + b - c).truncate().length() < 0.06, "{a} + {b} is not {c}");
	}
	assert!(at(&s, "Indirect", 0.2, 0.0).x > 0.03 && at(&s, "Indirect", 0.2, 0.0).x > at(&s, "Indirect", -0.9, 0.0).x * 2.0);
	// from meshes above, through the ball, and with a cage; the page itself is out of the way
	let mut hi = page(1, |p| p * 4.0 + Vec3::Z * 0.2);
	hi.materials = mesh(&s).materials.clone();
	put_in(&mut s, "High", hi, Vec3::ZERO);
	put_in(&mut s, "Cage", page(1, |p| p * 4.0 + Vec3::Z * 3.0), Vec3::ZERO);
	s.doc.objects.get_mut(s.doc.find("Cage").unwrap()).unwrap().hide_render = true;
	go(&mut s, "From", json!({ "what": "combined", "from": ["High"], "extrusion": 3.0 }));
	near(mean(&s, "From"), [0.8, 0.4, 0.2], 0.02);
	assert!(at(&s, "From", 0.5, 0.0).x < 0.3);
	go(&mut s, "Caged", json!({ "what": "diffuse", "color": true, "from": ["High"], "cage": "Cage" }));
	near(mean(&s, "Caged"), [0.8, 0.4, 0.2], 0.02);
	// the denoiser makes even ground even
	s.doc.objects.get_mut(s.doc.find("High").unwrap()).unwrap().hide_render = true;
	go(&mut s, "Clean", json!({ "what": "diffuse", "samples": 32, "denoise": true, "width": 128 }));
	near(mean(&s, "Clean"), [1.0; 3], 0.05);
	run(&mut s, "bake.to_vertices", json!({ "what": "diffuse", "color": true, "samples": 256 }));
	let AttrData::Vec4(v) = &mesh(&s).attrs[attr::COLOR].data else { panic!() };
	near(v[0], [0.8, 0.4, 0.2], 0.03);
}
#[test]
fn shadow_of_a_sun() {
	let Some(mut s) = lit() else { return };
	let w = s.doc.active_scene().world;
	s.doc.worlds.get_mut(w).unwrap().strength = 0.0;
	let sun = s.doc.add(Light { kind: LightKind::Sun, power: 3.0, angle: 0.0, ..Default::default() });
	s.doc.spawn(Object::new("Sun", Some(sun.into())), None);
	run(&mut s, "bake.run", json!({ "what": "shadow", "image": "S", "width": 32, "samples": 16 }));
	near(at(&s, "S", -0.5, 0.0), [1.0; 3], 1e-3);
	near(at(&s, "S", 0.5, 0.0), [0.0; 3], 1e-3);
}
/// Beside the window: nothing changes until the result is put in, in one step.
#[test]
fn in_the_background() {
	let mut s = session(page(4, |p| p));
	s.ext::<queue::Bakes>().window = true;
	let steps = s.history().0.len();
	let r = run(&mut s, "bake.run", json!({ "what": "position", "image": "P", "width": 64 }));
	let j = r["job"].as_u64().unwrap();
	assert!(s.doc.find::<Image>("P").is_none() && s.history().0.len() == steps);
	let r = run(&mut s, "bake.finish", json!({ "job": j }));
	assert_eq!(r["images"][0], "P");
	assert_eq!(s.history().0.len(), steps + 1);
	near(at(&s, "P", 1.0, 1.0), [1.0, 1.0, 0.0], 0.02);
	assert_eq!(run(&mut s, "render.status", json!({ "job": j }))["finished"], true);
	assert!(s.run("bake.finish", json!({})).is_err(), "it is put in once");
	// many places and rays: stopped halfway
	let r = run(&mut s, "bake.run", json!({ "what": "ao", "image": "A", "width": 4096, "samples": 512, "gpu": false }));
	run(&mut s, "render.stop", json!({ "job": r["job"] }));
	let e = s.run("bake.finish", json!({})).unwrap_err().to_string();
	assert!(e.contains("stopped") && s.doc.find::<Image>("A").is_none(), "{e}");
	assert!(run(&mut s, "bake.run", json!({ "what": "position", "image": "P", "width": 64, "wait": true }))["images"][0] == "P");
}
/// The graphics card counts the same rays.
#[test]
fn both_ways_of_tracing_agree() {
	if !r3d_gpu::Gpu::shared().is_ok_and(|g| g.ray) {
		return;
	}
	let mut s = session(ball(4));
	run(&mut s, "uv.cube_project", json!({}));
	run(&mut s, "uv.pack_islands", json!({ "margin": 0.02 }));
	let bumps = |mut m: Mesh| {
		m.positions.make_mut().iter_mut().for_each(|p| *p *= 1.0 + 0.06 * (p.x * 7.0).sin() * (p.y * 7.0).sin() * (p.z * 7.0).cos());
		m
	};
	put_in(&mut s, "Fine", bumps(ball(6)), Vec3::ZERO);
	put_in(&mut s, "Floor", prim::grid(6.0, 1, 1), -Vec3::Z * 1.1);
	for what in ["ao", "thickness", "curvature", "cavity"] {
		for gpu in [true, false] {
			run(&mut s, "bake.run", json!({ "what": what, "from": ["Fine"], "occluders": if what == "ao" { vec!["Floor"] } else { vec![] }, "extrusion": 0.15, "samples": 90, "width": 512, "float": true, "image": format!("{what} {gpu}"), "gpu": gpu }));
		}
		let [a, b] = [true, false].map(|g| s.doc.images.get(s.doc.find::<Image>(&format!("{what} {g}")).unwrap()).unwrap());
		let (a, b) = (Source::picture(a).unwrap(), Source::picture(b).unwrap());
		let mut sum = 0.0;
		let (mut lo, mut hi) = (f32::MAX, f32::MIN);
		for i in 0..512 * 512 {
			let (x, y) = (a.0.at(a.1, i % 512, i / 512).x, b.0.at(b.1, i % 512, i / 512).x);
			sum += (x - y).abs();
			(lo, hi) = (lo.min(y), hi.max(y));
		}
		let off = sum / (512.0 * 512.0);
		assert!(off < 2e-3 && hi - lo > 0.2, "{what}: off by {off}, {lo} to {hi}");
	}
}
/// nice -n 10 cargo test --profile fast -p r3d-paint bake::tests::speed -- --ignored --nocapture
#[test]
#[ignore]
fn speed() {
	let mut s = session(ball(5));
	run(&mut s, "uv.cube_project", json!({}));
	run(&mut s, "uv.pack_islands", json!({ "margin": 0.01 }));
	put_in(&mut s, "Fine", ball(9), Vec3::ZERO);
	for (what, n) in [("normal", 1), ("height", 1), ("ao", 64), ("thickness", 64), ("curvature", 64)] {
		let t = Instant::now();
		let r = run(&mut s, "bake.run", json!({ "what": what, "from": ["Fine"], "samples": n, "width": 4096, "image": what }));
		println!("{what} 4096 with {n} rays from 3.1M triangles: {} ms {r}", t.elapsed().as_millis());
	}
}
