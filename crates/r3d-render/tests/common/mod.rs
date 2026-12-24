#![allow(dead_code, unused_imports)]
pub use glam::{Mat4, Vec3};
pub use r3d_core::defs::{self, DefKind};
pub use r3d_core::*;
pub use r3d_eval::Evaluator;
pub use r3d_geom::prim;
pub use r3d_render::{Job, Layers, Tracer};
pub use std::sync::{Arc, Mutex, OnceLock};

pub fn tracer() -> &'static Mutex<Tracer> {
	static T: OnceLock<Mutex<Tracer>> = OnceLock::new();
	T.get_or_init(|| Mutex::new(Tracer::new(r3d_gpu::Gpu::shared().unwrap(), Arc::new(Evaluator::new())).unwrap()))
}
pub fn render(doc: &Document, w: u32, h: u32, samples: u32) -> Layers {
	let mut t = tracer().lock().unwrap_or_else(|e| e.into_inner());
	let gpu = t.gpu.clone();
	let mut s = t.start(doc, Job { width: w, height: h, samples, ..Job::of(doc, 1.0) }).unwrap();
	assert!(s.stage.errors.is_empty(), "{:?}", s.stage.errors);
	t.run(&mut s, &|| false).unwrap();
	t.read(&s).unwrap().wait(&gpu).unwrap()
}
pub fn material(doc: &mut Document, kind: &str, inputs: &[(&str, Value)]) -> Id<Material> {
	r3d_nodes::init();
	let d = defs::def(DefKind::Node, kind).unwrap();
	let mut t = NodeTree::new(TreeKind::Shader);
	let mut n = Node { kind: kind.into(), name: d.label.clone(), params: d.defaults(), inputs: d.default_inputs(), ..Default::default() };
	for (k, v) in inputs {
		n.inputs.insert(k.to_string(), v.clone());
	}
	let out = d.outputs[0].name.clone();
	let a = t.add(n);
	let b = t.add(Node { kind: "output_material".into(), name: "Output".into(), ..Default::default() });
	t.link(a, &out, b, "Surface", false);
	doc.add(Material { name: kind.into(), nodes: t, ..Default::default() })
}
pub fn place(doc: &mut Document, mut m: Mesh, mat: Id<Material>, at: Mat4) -> Id<Object> {
	m.materials = vec![mat];
	let m = doc.add(m);
	let mut o = Object::new("Thing", Some(m.into()));
	o.set_basis(at);
	doc.spawn(o, None)
}
pub fn camera(doc: &mut Document, from: Vec3, to: Vec3, lens: f32) {
	let c = doc.add(Camera { lens, clip_start: 0.001, ..Default::default() });
	let mut o = Object::new("Camera", Some(c.into()));
	o.set_basis(commands::look_at(from, to));
	let id = doc.spawn(o, None);
	doc.active_scene_mut().camera = id;
}
pub fn world(doc: &mut Document, c: Vec3) {
	let w = doc.add(World { color: c, ..Default::default() });
	doc.active_scene_mut().world = w;
	let r = &mut doc.active_scene_mut().render;
	(r.clamp_direct, r.clamp_indirect, r.filter_glossy) = (0.0, 0.0, 0.0);
	(r.max_bounces, r.diffuse_bounces, r.glossy_bounces, r.transmission_bounces, r.volume_bounces) = (64, 64, 64, 64, 64);
}
pub fn mean(l: &[f32], w: usize, x: std::ops::Range<usize>, y: std::ops::Range<usize>) -> Vec3 {
	let n = (x.len() * y.len()) as f32;
	y.flat_map(|y| x.clone().map(move |x| (y * w + x) * 3)).map(|i| Vec3::new(l[i], l[i + 1], l[i + 2])).sum::<Vec3>() / n
}

