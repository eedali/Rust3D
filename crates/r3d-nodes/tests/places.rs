//! Textures have their spots where the reference has them: values measured with its geometry nodes (tests/data).
use glam::{Vec3, Vec4};
use r3d_core::{Document, NodeTree, TreeKind};
use r3d_nodes::field::{self, Kind, Places};
use r3d_nodes::graph::{self, BuildOptions};
use serde_json::{Value as Json, json};

#[test]
fn textures_have_the_values_of_the_reference() {
	r3d_nodes::init();
	let doc = Document::new();
	let all: Json = serde_json::from_str(include_str!("data/noise.json")).unwrap();
	let list = |j: &Json| j.as_array().unwrap().iter().map(|v| v.as_f64().unwrap() as f32).collect::<Vec<f32>>();
	let points: Vec<Vec4> = all["points"].as_array().unwrap().iter().map(|p| Vec4::from_slice(&list(p))).collect();
	let p: Vec<Vec3> = points.iter().map(|p| p.truncate()).collect();
	let w: Vec<f32> = points.iter().map(|p| p.w).collect();
	let space = Places { n: p.len(), columns: [("position".to_string(), p.into()), ("w".to_string(), w.into())].into_iter().collect() };
	let (mut bad, mut worst) = (Vec::new(), std::collections::BTreeMap::<String, f32>::new());
	for c in all["cases"].as_array().unwrap() {
		let mut set = c["props"].as_object().unwrap().clone();
		for (k, v) in c["inputs"].as_object().unwrap() {
			set.insert(k.clone(), if v == "@p" { json!("@c.Object") } else if v == "@w" { json!("@a.Fac") } else { v.clone() });
		}
		let kind = c["node"].as_str().unwrap();
		for (out, want) in c["out"].as_object().unwrap() {
			let spec = json!({"o": ["output_material", {"Surface": "@e"}], "e": ["emission", {"Color": format!("@n.{out}")}], "n": [kind, set], "c": "tex_coord", "a": ["attribute", {"name": "w"}]});
			let mut t = NodeTree::new(TreeKind::Shader);
			graph::build(&doc, &mut t, &json!({ "nodes": spec }), BuildOptions::default()).unwrap_or_else(|e| panic!("{spec}: {e:#}"));
			let e = t.nodes.iter().find(|n| n.kind == "emission").unwrap();
			let v = field::eval::<Vec4>(&space, &field::of_input(&doc, &t, e.id, "Color", Kind::Color).unwrap());
			let want = list(want);
			let each = want.len() / points.len();
			let mut off = (0.0f32, 0);
			for i in 0..points.len() {
				for a in 0..each {
					let d = (v.at(i)[a] - want[i * each + a]).abs() / want[i * each + a].abs().max(1.0);
					if d > off.0 || d.is_nan() {
						off = (d, i);
					}
				}
			}
			let k = worst.entry(format!("{kind} {out}")).or_default();
			*k = k.max(off.0);
			// Colours of the noise are looked up 150 units farther out, where the coordinates are coarser; and a sine of some
			// hundred turns keeps three digits: only the points far out are off by that much.
			let far = kind == "tex_noise" && out == "Color" || matches!(kind, "tex_wave" | "tex_magic") && points[off.1].abs().max_element() > 20.0;
			if off.0 > if far { 2e-3 } else { 1e-4 } || off.0.is_nan() {
				bad.push(format!("{kind} {out} {:?}: {} at {}, there {:?}, here {:?}", set, off.0, points[off.1], &want[off.1 * each..(off.1 + 1) * each], v.at(off.1)));
			}
		}
	}
	println!("{worst:#?}");
	assert!(bad.is_empty(), "{} differ:\n{}", bad.len(), bad.join("\n"));
}
