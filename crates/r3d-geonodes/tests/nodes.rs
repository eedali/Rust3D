//! Every node on its own, on every kind of geometry, with every setting.
use glam::{Mat4, Vec3};
use r3d_core::defs::{self, DefKind, SocketKind};
use r3d_core::{Document, IfaceSocket, Image, Material, Mesh, Node, NodeTree, Object, PropKind, PropMap, TreeKind, Value};
use r3d_geonodes::geo::{Geo, Instances, Points, Source};
use r3d_geonodes::modifier::{Outcome, run};
use r3d_geonodes::spline;
use r3d_nodes::graph;
use std::sync::Arc;

fn start() -> Document {
	r3d_geonodes::init();
	let mut d = Document::new();
	let m = d.add(Mesh { name: "Other".into(), ..r3d_geom::prim::cube(1.0) });
	d.add(Object { name: "Other".into(), data: Some(m.into()), ..Default::default() });
	d.add(Material { name: "Paint".into(), ..Default::default() });
	d.add(Image { name: "Picture".into(), ..Default::default() });
	d
}
fn shapes() -> Vec<(&'static str, Geo)> {
	let mut cube = r3d_geom::prim::cube(2.0);
	r3d_geom::prim::shade(&mut cube, false);
	let cube = Geo::from(cube);
	let mut round = spline::Curves::line(vec![Vec3::ZERO, Vec3::X, Vec3::new(1.0, 1.0, 0.5), Vec3::Y], true);
	round.curve.insert("curve_type".into(), r3d_nodes::field::Col::Int(vec![spline::BEZIER].into()));
	let curves = Geo::from(round.settle());
	let points = Geo::from(Points::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::Z]));
	let mut i = Instances::one(Source::Geo(Arc::new(cube.clone())), Mat4::from_translation(Vec3::X * 3.0));
	i = i.gather(&[0, 0, 0]);
	let inst = Geo::from(i);
	let volume = Geo::from(r3d_geonodes::nodes::volume_of("density", r3d_geonodes::nodes::grid(Vec3::splat(-1.0), 0.25, glam::UVec3::splat(8), |p| 1.0 - p.length())));
	let all = r3d_geonodes::geo::join(&[cube.clone(), curves.clone(), points.clone(), inst.clone(), volume.clone()]);
	vec![("nothing", Geo::default()), ("cube", cube), ("curves", curves), ("points", points), ("instances", inst), ("volume", volume), ("all", all)]
}
/// The node between the input of the group and its output, every output of it used.
fn around(d: &Document, kind: &str, params: &PropMap) -> (NodeTree, PropMap) {
	let mut t = NodeTree::new(TreeKind::Geometry);
	t.interface.push(IfaceSocket { name: "Geometry".into(), kind: "geometry".into(), ..Default::default() });
	let i = t.add(Node { kind: "group_input".into(), ..Default::default() });
	let o = t.add(Node { kind: "group_output".into(), ..Default::default() });
	let mut left = None;
	// a zone needs both its ends
	if let Some(k) = kind.strip_suffix("_output").filter(|_| defs::def(DefKind::Node, kind).is_some_and(|d| d.prop("zone").is_some())) {
		left = Some(t.add(Node { kind: format!("{k}_input"), ..Default::default() }));
	}
	let n = t.add(Node { kind: kind.into(), params: params.clone(), ..Default::default() });
	let mut outs = PropMap::new();
	let s = graph::sockets(d, &t, t.node(n).unwrap());
	t.interface.push(IfaceSocket { name: "Geometry".into(), kind: "geometry".into(), output: true, ..Default::default() });
	for (k, s) in s.outputs.iter().enumerate() {
		let name = if s.kind == SocketKind::Geometry && !t.links.iter().any(|l| l.to == o && l.to_socket == "Geometry") {
			"Geometry".to_string()
		} else {
			let name = format!("o{k}");
			t.interface.push(IfaceSocket { name: name.clone(), kind: s.kind.name().into(), output: true, ..Default::default() });
			outs.insert(format!("out.{name}"), format!("a{k}").as_str().into());
			name
		};
		t.link(n, &s.name, o, &name, false);
	}
	if !t.links.iter().any(|l| l.to_socket == "Geometry") {
		t.link(i, "Geometry", o, "Geometry", false);
	}
	for s in s.inputs.iter().filter(|s| s.kind == SocketKind::Geometry) {
		t.link(left.unwrap_or(i), "Geometry", n, &s.name, s.many);
	}
	if let Some(l) = left {
		t.link(i, "Geometry", l, "Geometry", false);
	}
	(t, outs)
}
fn go(d: &Document, t: &NodeTree, p: &PropMap, g: &Geo) -> Outcome {
	run(d, t, g, p, &()).unwrap()
}

#[test]
fn every_node_alone() {
	let d = start();
	let shapes = shapes();
	let mut count = 0;
	let mut bad = Vec::new();
	for def in defs::list(DefKind::Node).iter().filter(|d| d.trees.contains(&TreeKind::Geometry)) {
		if ["group", "group_input", "group_output", "frame", "reroute", "missing"].contains(&def.id.as_str()) || def.id.ends_with("_input") && def.prop("zone").is_some() {
			continue;
		}
		assert!(r3d_nodes::field::registered(&def.id), "{} has no meaning", def.id);
		let mut sets = vec![PropMap::new()];
		for p in &def.props {
			if let PropKind::Enum(options) = &p.info().kind {
				sets.extend(options.iter().skip(1).map(|o| [(p.name.clone(), Value::from(o.0.as_str()))].into_iter().collect()));
			}
		}
		for set in sets {
			let (t, outs) = around(&d, &def.id, &set);
			for (name, g) in &shapes {
				let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| go(&d, &t, &outs, g)));
				count += 1;
				match r {
					Ok(o) => {
						if let Err(e) = o.geo.check() {
							bad.push(format!("{} {set:?} on {name}: {e}", def.id));
						}
						for w in o.warnings.iter().filter(|w| w.error && !matches!(w.node.as_str(), "warning")) {
							bad.push(format!("{} {set:?} on {name}: {}", def.id, w.text));
						}
					}
					Err(_) => bad.push(format!("{} {set:?} on {name}: panic", def.id)),
				}
			}
		}
	}
	println!("{count} runs");
	assert!(bad.is_empty(), "{}\n{} of {count}", bad.join("\n"), bad.len());
}

#[test]
#[ignore = "prints what there is"]
fn catalog() {
	let d = start();
	let mut l = defs::list(DefKind::Node);
	l.sort_by(|a, b| (&a.category, &a.id).cmp(&(&b.category, &b.id)));
	for x in l.iter().filter(|d| d.trees.contains(&TreeKind::Geometry)) {
		let mut t = NodeTree::new(TreeKind::Geometry);
		let n = t.add(Node { kind: x.id.clone(), ..Default::default() });
		let s = graph::sockets(&d, &t, t.node(n).unwrap());
		let names = |l: &[r3d_core::defs::SocketDef]| l.iter().map(|s| format!("{}:{}", s.name, s.kind.name())).collect::<Vec<_>>().join(", ");
		let props: Vec<String> = x.props.iter().map(|p| format!("{}={}", p.name, if let PropKind::Enum(o) = &p.info().kind { o.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join("|") } else { p.default.to_json().to_string() })).collect();
		println!("[{}] {} ({}) {{{}}} -> {}", x.category, x.id, names(&s.inputs), props.join("; "), names(&s.outputs));
	}
}
