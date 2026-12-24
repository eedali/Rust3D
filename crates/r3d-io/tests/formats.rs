//! Files written and read back say the same.
use glam::{Quat, Vec2, Vec3, Vec4};
use r3d_core::{Action, AttrData, ColorSpace, Domain, FCurve, Image, Interp, Keyframe, Material, Mesh, Object, Pixels, Registry, RotationMode, Session, ShapeKey, Value, attr};
use r3d_io::common::{Look, Map, look_of, material};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

fn session() -> Session {
	r3d_geom::init();
	r3d_rig::init();
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_geom::register(&mut r);
	r3d_io::register(&mut r);
	Session::new(Arc::new(r))
}
fn file(name: &str) -> PathBuf {
	let d = std::env::temp_dir().join(format!("r3d-io-{}", std::process::id()));
	std::fs::create_dir_all(&d).unwrap();
	d.join(name)
}
/// Two quads that meet at a right angle, with a UV map and two materials.
fn corner() -> Mesh {
	let p = vec![Vec3::ZERO, Vec3::X, Vec3::new(1.0, 2.0, 0.0), Vec3::new(0.0, 2.0, 0.0), Vec3::new(0.0, 0.0, 3.0), Vec3::new(1.0, 0.0, 3.0)];
	let mut m = Mesh::from_faces("Corner", p, &[[0u32, 1, 2, 3], [1, 0, 4, 5]]);
	m.set_attr(attr::UV, Domain::Corner, AttrData::Vec2((0..8).map(|i| Vec2::new((i % 4) as f32 * 0.25, 0.1 * i as f32)).collect::<Vec<_>>().into()));
	m.active_uv = attr::UV.into();
	m.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(vec![0, 1].into()));
	m.set_attr(attr::SHARP_FACE, Domain::Face, AttrData::Bool(vec![1, 1].into()));
	m
}
fn scene(s: &mut Session) {
	let d = &mut s.doc;
	let px: Vec<u8> = (0..16).flat_map(|i| [i * 16, 255 - i * 16, 40, 255]).collect();
	let img = d.add(Image { name: "Paint".into(), width: 4, height: 4, pixels: Pixels::U8(px.into()), color_space: ColorSpace::Srgb, ..Default::default() });
	let a = d.add(material(&Look { name: "Brass".into(), base: Vec4::new(0.9, 0.6, 0.2, 1.0), metallic: 1.0, roughness: 0.25, coat: 0.5, ..Default::default() }));
	let mut map = Map::new("Base Color", img, "");
	(map.scale, map.offset, map.rotation) = (Vec2::new(2.0, 3.0), Vec2::new(0.1, 0.2), 0.4);
	let b = d.add(material(&Look { name: "Paper".into(), roughness: 0.8, maps: vec![map], ..Default::default() }));
	let mut m = corner();
	m.materials = vec![a, b];
	let base = m.positions.to_vec();
	let bulge: Vec<Vec3> = base.iter().map(|p| *p + Vec3::Z * 0.5).collect();
	m.shape_keys = vec![ShapeKey { name: "Basis".into(), positions: base.into(), slider_max: 1.0, ..Default::default() }, ShapeKey { name: "Up".into(), positions: bulge.into(), slider_max: 1.0, ..Default::default() }];
	let m = d.add(m);
	let mut top = Object::new("Top", None);
	top.location = Vec3::new(1.0, 2.0, 3.0);
	top.rotation_euler = Vec3::new(0.0, 0.0, 0.5);
	let top = d.spawn(top, None);
	let mut o = Object::new("Body", Some(m.into()));
	o.parent = top;
	o.rotation_mode = RotationMode::Quaternion;
	o.rotation_quaternion = Quat::from_rotation_x(0.3);
	o.scale = Vec3::new(1.0, 2.0, 0.5);
	let key = |path: &str, v: [f64; 2]| FCurve { path: path.into(), keys: vec![Keyframe::with(1.0, v[0], Interp::Linear), Keyframe::with(21.0, v[1], Interp::Linear)].into(), ..Default::default() };
	o.anim.action = d.add(Action { name: "Slide".into(), curves: vec![key("location/0", [0.0, 4.0])], ..Default::default() });
	d.spawn(o, None);
	(d.active_scene_mut().frame_start, d.active_scene_mut().frame_end) = (1, 21);
	d.active_scene_mut().frame = 1.0;
}

#[test]
fn gltf_there_and_back() {
	for name in ["a.glb", "a.gltf"] {
		let mut s = session();
		scene(&mut s);
		let p = file(name);
		let r = s.run("file.export", json!({ "path": p })).unwrap();
		assert_eq!(r["triangles"], 4);
		assert_eq!(r["animations"], 1, "{r}");
		let mut t = session();
		t.run("file.import", json!({ "path": p })).unwrap();
		let d = &t.doc;
		let (a, b) = (s.doc.find::<Object>("Body").unwrap(), d.find::<Object>("Body").unwrap());
		assert!(s.doc.world_matrix(a).abs_diff_eq(d.world_matrix(b), 1e-5), "{} {}", s.doc.world_matrix(a), d.world_matrix(b));
		let o = d.objects.get(b).unwrap();
		assert_eq!(d.name_of(o.parent.into()), Some("Top"));
		let m = d.meshes.get(o.data_id().unwrap()).unwrap();
		assert_eq!((m.verts(), m.faces()), (6, 4), "seams are joined again");
		assert_eq!(m.shape_keys.len(), 2);
		assert_eq!(m.shape_keys[1].name, "Up");
		assert!((m.shape_keys[1].positions[0] - m.positions[0] - Vec3::Z * 0.5).length() < 1e-5);
		assert!(m.bools(attr::SHARP_FACE).is_some_and(|f| f.iter().all(|x| *x == 1)), "flat stays flat");
		let uv = m.uvs().unwrap();
		assert!(uv.iter().any(|u| (*u - Vec2::new(0.75, 0.7)).length() < 1e-5));
		// surfaces
		let look = |n: &str| look_of(d, d.find::<Material>(n).unwrap());
		let l = look("Brass");
		assert!((l.metallic - 1.0).abs() < 1e-5 && (l.roughness - 0.25).abs() < 1e-5 && (l.coat - 0.5).abs() < 1e-5 && (l.base.y - 0.6).abs() < 1e-5, "{l:?}");
		let l = look("Paper");
		let q = &l.maps[0];
		assert_eq!(q.input, "Base Color");
		assert!((q.scale - Vec2::new(2.0, 3.0)).length() < 1e-4 && (q.offset - Vec2::new(0.1, 0.2)).length() < 1e-4 && (q.rotation - 0.4).abs() < 1e-4, "{q:?}");
		let Pixels::U8(px) = &d.images.get(q.image).unwrap().pixels else { panic!("pixels") };
		assert_eq!(&px[..8], [0, 255, 40, 255, 16, 239, 40, 255]);
		// movement
		let c = &d.actions.get(o.anim.action).unwrap();
		assert_eq!(c.name, "Slide");
		let x = c.curves.iter().find(|c| c.path == "location/0").unwrap();
		assert_eq!(x.keys.len(), 2, "a straight line needs two keys");
		assert!((x.keys[1].frame - 21.0).abs() < 1e-4 && (x.keys[1].value - 4.0).abs() < 1e-5);
		assert_eq!(d.active_scene().frame_end, 21);
	}
}
#[test]
fn plain_formats_keep_the_shape() {
	let mut s = session();
	scene(&mut s);
	let w = s.doc.world_matrix(s.doc.find::<Object>("Body").unwrap());
	let want: Vec<Vec3> = corner().positions.iter().map(|p| w.transform_point3(*p)).collect();
	for (name, faces, opt) in [("b.obj", 2, json!({})), ("b.stl", 4, json!({})), ("b.ply", 2, json!({})), ("c.ply", 2, json!({ "ascii": true })), ("d.obj", 2, json!({ "up": "z" }))] {
		let p = file(name);
		let mut o = opt.clone();
		o["path"] = json!(p);
		s.run("file.export", o).unwrap();
		let mut t = session();
		let mut i = json!({ "path": p });
		if let Some(u) = opt.get("up") {
			i["up"] = u.clone();
		}
		let r = t.run("file.import", i).unwrap();
		let o = t.doc.objects.get(t.doc.find::<Object>(r["objects"][0].as_str().unwrap()).unwrap()).unwrap();
		let m = t.doc.meshes.get(o.data_id().unwrap()).unwrap();
		assert_eq!((m.verts(), m.faces()), (6, faces), "{name}");
		for p in &want {
			assert!(m.positions.iter().any(|q| q.distance(*p) < 1e-4), "{name}: {p} is missing in {:?}", m.positions);
		}
		if name.ends_with("obj") {
			assert_eq!(m.materials.len(), 2);
			let l = look_of(&t.doc, t.doc.find::<Material>("Brass").unwrap());
			assert!((l.metallic - 1.0).abs() < 1e-5 && (l.roughness - 0.25).abs() < 1e-4);
			assert!(m.uvs().is_some());
		}
	}
}
#[test]
fn odd_files_are_refused_with_a_reason() {
	let mut s = session();
	for (n, b, why) in [("x.glb", &b"glTF"[..], "early"), ("x.ply", b"ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nend_header\n0 0 0\n", "position"), ("x.obj", b"v 0 0 0\nf 1 2 3\n", "line 2"), ("x.foo", b"", ".foo")] {
		let p = file(n);
		std::fs::write(&p, b).unwrap();
		let e = format!("{:#}", s.run("file.import", json!({ "path": p })).unwrap_err());
		assert!(e.contains(why), "{n}: {e}");
	}
	assert_eq!(s.doc.objects.len(), 0, "nothing is left of what failed");
	let _ = Value::None;
}

/// A bar with two bones; the upper one swings.
fn arm(s: &mut Session) {
	use r3d_core::{Armature, Bone, Camera, Light, LightKind, Modifier};
	let d = &mut s.doc;
	let p: Vec<Vec3> = (0..5).flat_map(|k| [(-0.2, -0.2), (0.2, -0.2), (0.2, 0.2), (-0.2, 0.2)].map(|(x, y)| Vec3::new(x, y, k as f32 * 0.5))).collect();
	let mut f: Vec<[u32; 4]> = (0..4u32).flat_map(|k| (0..4u32).map(move |i| [k * 4 + i, k * 4 + (i + 1) % 4, k * 4 + 4 + (i + 1) % 4, k * 4 + 4 + i])).collect();
	f.extend([[3, 2, 1, 0], [16, 17, 18, 19]]);
	let up: Vec<f32> = p.iter().map(|p| (p.z - 0.5).clamp(0.0, 1.0)).collect();
	let mut m = Mesh::from_faces("Bar", p, &f);
	m.set_attr("group:Low", Domain::Vertex, AttrData::F32(up.iter().map(|w| 1.0 - w).collect::<Vec<_>>().into()));
	m.set_attr("group:High", Domain::Vertex, AttrData::F32(up.into()));
	let m = d.add(m);
	let bone = |n: &str, parent: &str, a: f32, b: f32| Bone { name: n.into(), parent: parent.into(), connected: !parent.is_empty(), head: Vec3::Z * a, tail: Vec3::Z * b, ..Default::default() };
	let a = d.add(Armature { name: "Rig".into(), bones: vec![bone("Low", "", 0.0, 1.0), bone("High", "Low", 1.0, 2.0)], ..Default::default() });
	let mut o = Object::new("Rig", Some(a.into()));
	o.location = Vec3::new(2.0, 0.0, 0.5);
	o.rotation_euler.z = 0.7;
	let key = |f: f64, v: f64| Keyframe::with(f, v, Interp::Bezier);
	o.anim.action = d.add(Action { name: "Swing".into(), curves: vec![FCurve { path: "pose/High/rotation_euler/0".into(), keys: vec![key(1.0, 0.0), key(11.0, 1.2), key(21.0, -0.4)].into(), ..Default::default() }], ..Default::default() });
	o.pose.entry("High".into()).or_default().rotation_mode = RotationMode::Xyz;
	let rig = d.spawn(o, None);
	let mut o = Object::new("Bar", Some(m.into()));
	o.parent = rig;
	let mut arm = Modifier { kind: "armature".into(), name: "Armature".into(), ..Default::default() };
	arm.params.insert("object".into(), Value::Ref(rig.into()));
	o.modifiers.push(arm);
	d.spawn(o, None);
	let c = d.add(Camera { name: "Lens".into(), lens: 85.0, ..Default::default() });
	let mut o = Object::new("Lens", Some(c.into()));
	(o.location, o.rotation_euler) = (Vec3::new(3.0, -4.0, 2.0), Vec3::new(1.1, 0.0, 0.6));
	d.spawn(o, None);
	let l = d.add(Light { name: "Lamp".into(), kind: LightKind::Spot, power: 250.0, spot_size: 0.9, color: Vec3::new(1.0, 0.5, 0.25), ..Default::default() });
	let mut o = Object::new("Lamp", Some(l.into()));
	(o.location, o.rotation_euler) = (Vec3::new(-1.0, 2.0, 4.0), Vec3::new(0.3, 0.2, 0.0));
	d.spawn(o, None);
	(d.active_scene_mut().frame_start, d.active_scene_mut().frame_end) = (1, 21);
	d.active_scene_mut().frame = 1.0;
}
/// Where the points of an object are at a frame, all modifiers applied.
fn points(s: &Session, name: &str, frame: f64) -> Vec<Vec3> {
	let e = r3d_eval::Evaluator::new().scene(&s.doc, &r3d_eval::Options { time: frame, render: true, aspect: 1.0, camera: r3d_core::Id::NONE });
	assert!(e.errors.is_empty(), "{:?}", e.errors);
	let i = e.instances.iter().find(|i| i.object == e.doc.find::<Object>(name).unwrap()).unwrap();
	i.mesh.positions.iter().map(|p| i.matrix.transform_point3(*p)).collect()
}
#[test]
fn formats_with_polygons_there_and_back() {
	for name in ["a.fbx", "a.usda", "a.usdc", "a.usdz"] {
		let mut s = session();
		scene(&mut s);
		let p = file(name);
		let r = s.run("file.export", json!({ "path": p })).unwrap();
		assert_eq!(r["animations"], 1, "{r}");
		let mut t = session();
		t.run("file.import", json!({ "path": p })).unwrap();
		let d = &t.doc;
		let (a, b) = (s.doc.find::<Object>("Body").unwrap(), d.find::<Object>("Body").unwrap());
		assert!(s.doc.world_matrix(a).abs_diff_eq(d.world_matrix(b), 1e-5), "{} {}", s.doc.world_matrix(a), d.world_matrix(b));
		let o = d.objects.get(b).unwrap();
		assert_eq!(d.name_of(o.parent.into()), Some("Top"));
		let m = d.meshes.get(o.data_id().unwrap()).unwrap();
		assert_eq!((m.verts(), m.faces()), (6, 2), "faces stay whole");
		assert_eq!(m.shape_keys.len(), 2);
		assert_eq!(m.shape_keys[1].name, "Up");
		assert!((m.shape_keys[1].positions[0] - m.positions[0] - Vec3::Z * 0.5).length() < 1e-5);
		assert_eq!(m.ints(attr::MATERIAL).unwrap()[..], [0, 1]);
		assert!(m.uvs().unwrap().iter().any(|u| (*u - Vec2::new(0.75, 0.7)).length() < 1e-5));
		let l = look_of(d, d.find::<Material>("Paper").unwrap());
		assert!((l.roughness - 0.8).abs() < 1e-3, "{l:?}");
		let q = &l.maps[0];
		assert!((q.scale - Vec2::new(2.0, 3.0)).length() < 1e-4 && (q.offset - Vec2::new(0.1, 0.2)).length() < 1e-4 && (q.rotation - 0.4).abs() < 1e-4, "{q:?}");
		assert_eq!(d.images.get(q.image).unwrap().width, 4, "the picture is in the file");
		let c = d.actions.get(o.anim.action).unwrap();
		let x = c.curves.iter().find(|c| c.path == "location/0").unwrap();
		assert_eq!(x.keys.len(), 2, "a straight line needs two keys");
		assert!((x.keys[1].frame - 21.0).abs() < 1e-4 && (x.keys[1].value - 4.0).abs() < 1e-4);
	}
}
#[test]
fn skins_cameras_and_lights_there_and_back() {
	for name in ["s.glb", "s.fbx", "s.usda", "s.usdc", "s.usdz"] {
		let mut s = session();
		arm(&mut s);
		let p = file(name);
		let r = s.run("file.export", json!({ "path": p })).unwrap();
		assert_eq!(r["animations"], 1, "{r}");
		let mut t = session();
		t.run("file.import", json!({ "path": p })).unwrap();
		for f in [1.0, 6.0, 11.0, 17.0, 21.0] {
			let (a, b) = (points(&s, "Bar", f), points(&t, "Bar", f));
			let far = a.iter().map(|p| b.iter().map(|q| p.distance(*q)).fold(f32::MAX, f32::min)).fold(0.0, f32::max);
			assert!(far < 2e-3, "{name}, frame {f}: {far}");
		}
		assert!(points(&s, "Bar", 1.0).iter().zip(points(&s, "Bar", 11.0)).any(|(a, b)| a.distance(b) > 0.5), "it does swing");
		for n in ["Lens", "Lamp"] {
			let (a, b) = (s.doc.world_matrix(s.doc.find::<Object>(n).unwrap()), t.doc.world_matrix(t.doc.find::<Object>(n).unwrap()));
			assert!(a.abs_diff_eq(b, 1e-4), "{name}, {n}: {a} {b}");
		}
		let c = t.doc.cameras.iter().next().unwrap().1;
		let c0 = s.doc.cameras.iter().next().unwrap().1;
		assert!((c.lens / c.sensor_width - c0.lens / c0.sensor_width).abs() < 1e-3, "{name}: {c:?}");
		let l = t.doc.lights.iter().next().unwrap().1;
		assert_eq!(l.kind, r3d_core::LightKind::Spot);
		assert!((l.power - 250.0).abs() < 0.1 && (l.spot_size - 0.9).abs() < 1e-3 && (l.color.y - 0.5).abs() < 1e-3, "{name}: {l:?}");
	}
}
#[test]
fn baked_scenes_there_and_back() {
	let mut s = session();
	arm(&mut s);
	// a lens that zooms, and something that is only there for a while
	let key = |f: f64, v: f64| Keyframe::with(f, v, Interp::Linear);
	let zoom = s.doc.add(Action { name: "Zoom".into(), curves: vec![FCurve { path: "lens".into(), keys: vec![key(1.0, 85.0), key(21.0, 35.0)].into(), ..Default::default() }], ..Default::default() });
	let c = s.doc.cameras.iter().next().unwrap().0;
	s.doc.cameras.get_mut(c).unwrap().anim.action = zoom;
	let blink = |f: f64, v: f64| Keyframe::with(f, v, Interp::Constant);
	let hide = s.doc.add(Action { name: "Blink".into(), curves: vec![FCurve { path: "hide_render".into(), keys: vec![blink(1.0, 1.0), blink(5.0, 0.0), blink(9.0, 1.0)].into(), ..Default::default() }], ..Default::default() });
	let m = s.doc.add(Mesh::from_faces("Flash", vec![Vec3::ZERO, Vec3::X, Vec3::Y], &[[0u32, 1, 2]]));
	let mut o = Object::new("Flash", Some(m.into()));
	o.anim.action = hide;
	o.props.insert("part".into(), Value::Str("D-1".into()));
	s.doc.spawn(o, None);
	let p = file("s.abc");
	let r = s.run("file.export", json!({ "path": p })).unwrap();
	assert_eq!(r["nodes"], 4, "lights are not in this format: {r}");
	let mut t = session();
	t.run("file.import", json!({ "path": p })).unwrap();
	assert_eq!((t.doc.active_scene().frame_start, t.doc.active_scene().frame_end), (1, 21));
	for f in [1.0, 6.0, 11.0, 17.0, 21.0] {
		let (a, b) = (points(&s, "Bar", f), points(&t, "Bar", f));
		assert!(a.iter().zip(&b).all(|(a, b)| a.distance(*b) < 1e-4), "frame {f}: the same points in the same order");
		let see = |s: &Session| {
			let e = r3d_eval::Evaluator::new().scene(&s.doc, &r3d_eval::Options { time: f, render: true, aspect: 1.0, camera: r3d_core::Id::NONE });
			(e.instances.iter().any(|i| e.doc.objects.get(i.object).unwrap().name == "Flash"), e.doc.cameras.iter().next().unwrap().1.lens)
		};
		let (a, b) = (see(&s), see(&t));
		assert_eq!((a.0, b.0), (f == 6.0, f == 6.0), "frame {f}");
		assert!((a.1 - b.1).abs() < 0.01, "frame {f}: {a:?} {b:?}");
	}
	let x = t.doc.objects.get(t.doc.find::<Object>("Flash").unwrap()).unwrap();
	assert_eq!(x.props.get("part"), Some(&Value::Str("D-1".into())));
	let a = s.doc.world_matrix(s.doc.find::<Object>("Lens").unwrap());
	assert!(a.abs_diff_eq(t.doc.world_matrix(t.doc.find::<Object>("Lens").unwrap()), 1e-4));
}
#[test]
fn models_for_games() {
	let mut s = session();
	arm(&mut s);
	let ball = r3d_geom::prim::uv_sphere(0.5, 48, 24);
	let b = s.doc.add(ball);
	let mut o = Object::new("Ball", Some(b.into()));
	o.location = Vec3::new(0.0, 3.0, 1.0);
	s.doc.spawn(o, None);
	let names = |p: &std::path::Path| {
		let mut t = session();
		t.run("file.import", json!({ "path": p })).unwrap();
		let mut l: Vec<String> = t.doc.objects.iter().map(|o| o.1.name.clone()).collect();
		l.sort();
		(t, l)
	};
	let stamp = s.doc.stamp();
	// ---- Godot: shapes by name, the weight limit holds
	let p = file("g.glb");
	let r = s.run("file.export_game", json!({ "path": p, "engine": "godot", "collision": "hull", "max_triangles": 600, "scene": false })).unwrap();
	assert!(r["triangles"][0].as_u64().unwrap() <= 630 && r["triangles_before"].as_u64().unwrap() > 2000, "{r}");
	assert_eq!(r["collision_shapes"], 1, "nothing for what bends: {r}");
	let (_, l) = names(&p);
	assert_eq!(l, ["Ball", "Ball_01-convcolonly", "Bar", "Rig"]);
	// ---- Unreal: levels and shapes, the bending one bends in every level
	let p = file("g.fbx");
	let r = s.run("file.export_game", json!({ "path": p, "engine": "unreal", "collision": "sphere", "lods": 2 })).unwrap();
	let t: Vec<u64> = r["triangles"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
	assert!(t.len() == 3 && t[1] < t[0] * 6 / 10 && t[2] < t[1] * 6 / 10, "{r}");
	let (t, l) = names(&p);
	assert_eq!(l, ["Ball_LOD0", "Ball_LOD1", "Ball_LOD2", "Bar_LOD0", "Bar_LOD1", "Bar_LOD2", "Rig", "USP_Ball_01"]);
	let far = |n: &str, f: f64| points(&t, n, f).iter().fold(Vec3::splat(f32::MIN), |a, p| a.max(*p));
	for n in ["Bar_LOD0", "Bar_LOD1"] {
		assert!(far(n, 1.0).distance(far(n, 11.0)) > 0.3, "{n} swings");
		assert!(far(n, 11.0).distance(far("Bar_LOD0", 11.0)) < 0.25, "{n}");
	}
	assert_eq!(s.doc.stamp(), stamp, "the scene itself is not touched");
}

/// The import nodes of geometry trees read the same files.
#[test]
fn import_nodes_read_files() {
	r3d_io::init();
	let dir = std::env::temp_dir().join("r3d-import-nodes");
	std::fs::create_dir_all(&dir).unwrap();
	let obj = dir.join("two.obj");
	std::fs::write(&obj, "o a\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\no b\nv 0 0 2\nv 1 0 2\nv 0 1 2\nf 4 5 6\n").unwrap();
	let g = r3d_geonodes::nodes::load("obj", obj.to_str().unwrap()).unwrap();
	assert_eq!(g.inst.unwrap().len(), 2);
	let stl = dir.join("one.stl");
	std::fs::write(&stl, "solid a\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid a\n").unwrap();
	assert_eq!(r3d_geonodes::nodes::load("stl", stl.to_str().unwrap()).unwrap().mesh.unwrap().mesh.faces(), 1);
}
