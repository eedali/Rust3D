//! The single surfaces (lobes.wgsl) and the extended layers in a white room: nothing may be lost or made. Tiny pictures.
use glam::Vec3;
use r3d_core::*;
use r3d_eval::Evaluator;
use r3d_geom::prim;
use r3d_nodes::graph::{self, BuildOptions};
use r3d_render::{Job, Layers, Tracer};
use serde_json::{Value as Json, json};
use std::sync::{Arc, Mutex, OnceLock};

fn render(doc: &Document, samples: u32) -> Layers {
	static T: OnceLock<Mutex<Tracer>> = OnceLock::new();
	let mut t = T.get_or_init(|| Mutex::new(Tracer::new(r3d_gpu::Gpu::shared().unwrap(), Arc::new(Evaluator::new())).unwrap())).lock().unwrap_or_else(|e| e.into_inner());
	let gpu = t.gpu.clone();
	let mut s = t.start(doc, Job { width: 32, height: 32, samples, ..Job::of(doc, 1.0) }).unwrap();
	assert!(s.stage.errors.is_empty(), "{:?}", s.stage.errors);
	t.run(&mut s, &|| false).unwrap();
	t.read(&s).unwrap().wait(&gpu).unwrap()
}
fn sphere(nodes: Json, world: Vec3) -> Document {
	let mut doc = Document::new();
	let mut m = Material::default();
	graph::build(&doc, &mut m.nodes, &json!({ "nodes": nodes }), BuildOptions::default()).unwrap();
	let m = doc.add(m);
	let mut s = prim::uv_sphere(1.0, 96, 48);
	prim::shade(&mut s, true);
	s.materials = vec![m];
	let s = doc.add(s);
	doc.spawn(Object::new("Ball", Some(s.into())), None);
	let c = doc.add(Camera { lens: 130.0, clip_start: 0.001, ..Default::default() });
	let mut o = Object::new("Camera", Some(c.into()));
	o.set_basis(commands::look_at(Vec3::new(0.0, -5.0, 0.0), Vec3::ZERO));
	let id = doc.spawn(o, None);
	let w = doc.add(World { color: world, ..Default::default() });
	let sc = doc.active_scene_mut();
	(sc.camera, sc.world) = (id, w);
	let r = &mut sc.render;
	r.filter_glossy = 0.0;
	(r.clamp_direct, r.clamp_indirect, r.max_bounces, r.diffuse_bounces, r.glossy_bounces, r.transmission_bounces) = (0.0, 0.0, 128, 128, 128, 128);
	r.volume_bounces = 128;
	doc
}
fn mean(l: &Layers) -> Vec3 {
	(8..24).flat_map(|y| (8..24).map(move |x| (y * 32 + x) * 3)).map(|i| Vec3::new(l.color[i], l.color[i + 1], l.color[i + 2])).sum::<Vec3>() / 256.0
}

#[test]
fn white_room() {
	let one = [1.0, 1.0, 1.0];
	let cases = [
		("translucent", json!({"o": ["output_material", {"Surface": "@b"}], "b": ["bsdf_translucent", {"Color": one}]}), 1.0, 0.01),
		("refraction", json!({"o": ["output_material", {"Surface": "@b"}], "b": ["bsdf_refraction", {"Color": one}]}), 1.0, 0.01),
		("toon", json!({"o": ["output_material", {"Surface": "@b"}], "b": ["bsdf_toon", {"Color": one, "Size": 0.6}]}), 1.0, 0.02),
		("toon glossy", json!({"o": ["output_material", {"Surface": "@b"}], "b": ["bsdf_toon", {"Color": one, "Size": 0.1, "component": "glossy"}]}), 1.0, 0.04),
		("hair", json!({"o": ["output_material", {"Surface": "@b"}], "b": ["bsdf_hair_principled", {"parametrization": "absorption", "Absorption Coefficient": [0.0, 0.0, 0.0], "Tangent": [0.0, 0.0, 1.0]}]}), 1.0, 0.05),
		("dusty", json!({"o": ["output_material", {"Surface": "@b"}], "b": ["bsdf_diffuse", {"Color": one, "Roughness": 1.0}]}), 1.0, 0.01),
		("two halves", json!({"o": ["output_material", {"Surface": "@s"}], "s": ["add_shader", {"Shader 1": "@a", "Shader 2": "@b"}], "a": ["bsdf_diffuse", {"Color": [0.4, 0.4, 0.4]}], "b": ["bsdf_translucent", {"Color": [0.4, 0.4, 0.4]}]}), 0.8, 0.1),
		("skin", json!({"o": ["output_material", {"Surface": "@b"}], "b": ["bsdf_subsurface", {"Color": [0.6, 0.6, 0.6], "Scale": 0.02, "Radius": one, "Anisotropy": 0.7}]}), 0.6, 0.04),
		("half skin", json!({"o": ["output_material", {"Surface": "@b"}], "b": ["bsdf_principled", {"Base Color": one, "Roughness": 0.5, "Subsurface Weight": 0.5, "Subsurface Scale": 0.3, "Subsurface Radius": one}]}), 1.0, 0.01),
		("glass between its facets", json!({"o": ["output_material", {"Surface": "@b"}], "b": ["bsdf_glass", {"Color": one, "Roughness": 0.7, "distribution": "multi_ggx"}]}), 1.0, 0.02),
		("glass under a film", json!({"o": ["output_material", {"Surface": "@b"}], "b": ["bsdf_glass", {"Color": one, "Thin Film Thickness": 400.0, "Thin Film IOR": 1.8}]}), 1.0, 0.01),
		("portal", json!({"o": ["output_material", {"Surface": "@b"}], "b": "bsdf_ray_portal"}), 1.0, 0.001),
		("rayleigh", json!({"o": ["output_material", {"Volume": "@v"}], "v": ["volume_scatter", {"Color": one, "Density": 2.0, "phase": "rayleigh"}]}), 1.0, 0.01),
		("draine", json!({"o": ["output_material", {"Volume": "@v"}], "v": ["volume_scatter", {"Color": one, "Density": 2.0, "phase": "draine", "Anisotropy": 0.6, "Alpha": 5.0}]}), 1.0, 0.01),
		("fournier forand", json!({"o": ["output_material", {"Volume": "@v"}], "v": ["volume_scatter", {"Color": one, "Density": 2.0, "phase": "fournier_forand", "IOR": 1.2, "Backscatter": 0.1}]}), 1.0, 0.01),
		("two clouds in one", json!({"o": ["output_material", {"Volume": "@v"}], "v": ["add_shader", {"Shader 1": "@a", "Shader 2": "@b"}], "a": ["volume_scatter", {"Color": one, "Anisotropy": 0.8}], "b": ["volume_scatter", {"Color": one, "Anisotropy": -0.3}]}), 1.0, 0.01),
		("mie", json!({"o": ["output_material", {"Volume": "@v"}], "v": ["volume_scatter", {"Color": one, "Density": 2.0, "phase": "mie", "Diameter": 8.0}]}), 1.0, 0.01),
		("open sky", json!({"o": ["output_material", {"Surface": "@e"}], "e": ["emission", {"Color": "@a.Color"}], "a": "ambient_occlusion"}), 1.0, 0.001),
	];
	let mut bad = Vec::new();
	for (name, nodes, want, tol) in cases {
		let doc = sphere(nodes, Vec3::ONE);
		let c = mean(&render(&doc, 128));
		println!("{name}: {c}");
		if name == "two halves" {
			// inside the ball light goes round between both halves; only the sum matters: at most what came in
			if c.max_element() > 1.0 || c.min_element() < 0.6 {
				bad.push(format!("{name}: {c}"));
			}
		} else if (c - want).abs().max_element() > tol {
			bad.push(format!("{name}: {c}, not {want}"));
		}
	}
	assert!(bad.is_empty(), "{bad:?}");
}
/// What glows under the skin is lit by lamps as well, not only by the sky.
#[test]
fn skin_in_the_sun() {
	let lit = |b: serde_json::Value| {
		let mut doc = sphere(json!({"o": ["output_material", {"Surface": "@b"}], "b": b}), Vec3::ZERO);
		let l = doc.add(Light { kind: LightKind::Sun, power: 3.0, ..Default::default() });
		let mut o = Object::new("Sun", Some(l.into()));
		o.set_basis(commands::look_at(Vec3::new(0.0, -5.0, 0.0), Vec3::ZERO));
		doc.spawn(o, None);
		mean(&render(&doc, 64)).x
	};
	let (skin, chalk) = (lit(json!(["bsdf_subsurface", {"Color": [1.0, 1.0, 1.0], "Scale": 0.01, "Radius": [1.0, 1.0, 1.0]}])), lit(json!(["bsdf_diffuse", {"Color": [1.0, 1.0, 1.0]}])));
	// (a little of it comes out at the back)
	assert!(chalk > 0.5 && (0.85..1.0).contains(&(skin / chalk)), "{skin} {chalk}");
}
/// Values an object carries, of what placed it, and of the scene.
#[test]
fn attributes_of_objects() {
	let mut doc = sphere(json!({"o": ["output_material", {"Surface": "@e"}], "e": ["emission", {"Color": "@c.Color"}], "c": ["combine_color", {"Red": "@a.Fac", "Green": "@b.Fac", "Blue": "@d.Fac"}],
		"a": ["attribute", {"name": "warm", "type": "object"}], "b": ["attribute", {"name": "[\"bright\"]", "type": "instancer"}], "d": ["attribute", {"name": "render.fps", "type": "view_layer"}]}), Vec3::ZERO);
	let ball = doc.objects.iter().find(|(_, o)| o.name == "Ball").unwrap().0;
	doc.objects.get_mut(ball).unwrap().props.insert("warm".into(), 0.25.into());
	doc.active_scene_mut().fps = 25.0;
	// nothing placed it: it is asked itself
	assert_eq!(mean(&render(&doc, 2)), Vec3::new(0.25, 0.0, 25.0));
	let mut m = Mesh { positions: vec![Vec3::ZERO].into(), ..Default::default() };
	m.name = "Spot".into();
	let m = doc.add(m);
	let mut up = Object::new("Spots", Some(m.into()));
	up.instance_kind = InstanceKind::Vertices;
	up.props.insert("bright".into(), 0.75.into());
	let up = doc.spawn(up, None);
	doc.objects.get_mut(ball).unwrap().parent = up;
	assert_eq!(mean(&render(&doc, 2)), Vec3::new(0.25, 0.75, 25.0));
}
/// A ray from a shader: how far the ball over a floor is, and what is stored there.
#[test]
fn rays_from_shaders() {
	let mut doc = sphere(json!({"o": ["output_material", {"Surface": "@e"}], "e": ["emission", {"Color": [0.0, 0.0, 0.0]}]}), Vec3::ZERO);
	let ball = doc.objects.iter().find(|(_, o)| o.name == "Ball").unwrap().0;
	let mesh = doc.objects.get(ball).unwrap().data_id::<Mesh>().unwrap();
	let n = doc.meshes.get(mesh).unwrap().verts();
	doc.meshes.get_mut(mesh).unwrap().set_attr("tone", Domain::Vertex, AttrData::Vec4(vec![glam::Vec4::new(0.0, 0.5, 0.0, 1.0); n].into()));
	doc.objects.get_mut(ball).unwrap().location = Vec3::new(0.0, 0.0, 1.5);
	let mut floor = Material::default();
	graph::build(&doc, &mut floor.nodes, &json!({"nodes": {"o": ["output_material", {"Surface": "@e"}], "e": ["emission", {"Color": "@c.Result"}], "c": ["mix", {"blend": "add", "Fac": 1.0, "A": "@k.Color", "B": "@r.Paint"}],
		"k": ["combine_color", {"Red": "@r.Hit Distance", "Green": 0.0, "Blue": "@r.Self Hit"}], "r": ["shader_raycast", {"Length": 3.0, "items": [["Paint", "color", "tone"]]}]}}), BuildOptions::default()).unwrap();
	let floor = doc.add(floor);
	let mut p = prim::plane(0.3);
	p.materials = vec![floor];
	let p = doc.add(p);
	doc.spawn(Object::new("Floor", Some(p.into())), None);
	let cam = doc.active_scene().camera;
	doc.objects.get_mut(cam).unwrap().set_basis(commands::look_at(Vec3::new(0.0, -0.3, 0.06), Vec3::ZERO));
	let lens = doc.objects.get(cam).unwrap().data_id::<Camera>().unwrap();
	doc.cameras.get_mut(lens).unwrap().lens = 800.0;
	let c = mean(&render(&doc, 4));
	assert!((c - Vec3::new(0.5, 0.5, 0.0)).abs().max_element() < 0.002, "{c}");
	// away from everything
	doc.objects.get_mut(ball).unwrap().location = Vec3::new(5.0, 0.0, 1.5);
	assert_eq!(mean(&render(&doc, 4)), Vec3::new(3.0, 0.0, 0.0));
}
#[test]
fn holdout_is_a_hole() {
	let mut doc = sphere(json!({"o": ["output_material", {"Surface": "@b"}], "b": "holdout"}), Vec3::ONE);
	let c = doc.cameras.ids()[0];
	doc.cameras.get_mut(c).unwrap().lens = 70.0;
	let l = render(&doc, 8);
	assert!(mean(&l).max_element() == 0.0);
	assert!(l.color[0] > 0.9);
}
/// Emission below nothing takes light away in one channel and leaves the others alone.
#[test]
fn emission_below_zero() {
	let doc = sphere(json!({"o": ["output_material", {"Surface": "@e"}], "e": ["emission", {"Color": [1.0, -0.5, 0.25, 1.0], "Strength": 2.0}]}), Vec3::ZERO);
	assert_eq!(mean(&render(&doc, 2)), Vec3::new(2.0, -1.0, 0.5));
}
/// Only a mirror sends singular rays, and the eye is none.
#[test]
fn singular_rays() {
	for (rough, want) in [(0.0, 1.0), (0.3, 0.0)] {
		let mut doc = sphere(json!({"o": ["output_material", {"Surface": "@g"}], "g": ["bsdf_glossy", {"Color": [1.0, 1.0, 1.0, 1.0], "Roughness": rough}]}), Vec3::ZERO);
		let w = doc.active_scene().world;
		let mut t = NodeTree::new(TreeKind::Shader);
		graph::build(&doc, &mut t, &json!({"nodes": {"o": ["output_world", {"Surface": "@b"}], "b": ["background", {"Color": [1.0, 1.0, 1.0, 1.0], "Strength": "@p.Is Singular Ray"}], "p": "light_path"}}), BuildOptions::default()).unwrap();
		doc.worlds.get_mut(w).unwrap().nodes = t;
		let l = render(&doc, 4);
		assert!((mean(&l).x - want).abs() < 1e-3, "{rough}: {}", mean(&l));
	}
}
/// Numbers and colours of copies and of the parts of a mesh.
#[test]
fn numbers_of_copies_and_islands() {
	let mut doc = sphere(json!({"o": ["output_material", {"Surface": "@e"}], "e": ["emission", {"Color": "@c.Color"}], "c": ["combine_color", {"Red": "@s.Red", "Green": "@i.Random", "Blue": "@g.Random Per Island"}],
		"s": ["separate_color", {"Color": "@i.Color"}], "i": "object_info", "g": "geometry"}), Vec3::ZERO);
	let ball = doc.objects.iter().find(|(_, o)| o.name == "Ball").unwrap().0;
	doc.objects.get_mut(ball).unwrap().color = glam::Vec4::new(0.25, 0.0, 0.0, 1.0);
	let island = random::unit(random::jenkins([0]));
	let near = |a: Vec3, b: Vec3| assert!(a.abs_diff_eq(b, 1e-5), "{a} instead of {b}");
	near(mean(&render(&doc, 2)), Vec3::new(0.25, random::of_object("Ball"), island));
	let m = doc.add(Mesh { positions: vec![Vec3::ZERO].into(), ..Default::default() });
	let up = doc.spawn(Object { instance_kind: InstanceKind::Vertices, color: glam::Vec4::new(0.75, 0.0, 0.0, 1.0), ..Object::new("Spots", Some(m.into())) }, None);
	doc.objects.get_mut(ball).unwrap().parent = up;
	near(mean(&render(&doc, 2)), Vec3::new(0.75, random::of_copy("Ball", "Spots", [0].into_iter()), island));
}
/// Moving the object whose coordinates a shader uses changes numbers, not the program.
#[test]
fn coordinates_of_an_object_are_data() {
	let mut doc = Document::new();
	let e = doc.spawn(Object::new("Middle", None), None);
	let mut t = NodeTree::new(TreeKind::Shader);
	graph::build(&doc, &mut t, &json!({"nodes": {"o": ["output_material", {"Surface": "@e"}], "e": ["emission", {"Color": "@c.Object"}], "c": "tex_coord"}}), BuildOptions::default()).unwrap();
	t.nodes.iter_mut().find(|n| n.kind == "tex_coord").unwrap().params.insert("object".into(), Value::Ref(e.into()));
	let o = r3d_nodes::shader::Options { inline: true, blend: false };
	let a = r3d_nodes::shader::compile(&doc, &t, o, false);
	doc.objects.get_mut(e).unwrap().location = Vec3::new(1.0, 2.0, 3.0);
	let b = r3d_nodes::shader::compile(&doc, &t, o, false);
	assert!(a.errors.is_empty() && a.code == b.code && a.params != b.params, "{:?}\n{}", a.errors, b.code);
}
