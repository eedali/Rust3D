//! Ready materials: compact graphs in `presets.json`, and the watchmaking finishes. All colour comes from formulas, so they
//! have no resolution and need no pictures.
use crate::graph::{self, BuildOptions};
use crate::shader::{finish_material, watch_finishes};
use anyhow::{Result, anyhow};
use r3d_core::assets::{self, Asset, Place, Source};
use r3d_core::{Document, Material, Session, Value};
use serde_json::{Value as Json, json};
use std::sync::LazyLock;

pub struct Preset {
	pub name: String,
	/// metal, paint, wood, stone, masonry, ground, fabric, leather, organic, glass, liquid, plastic, ceramic, light, stylised, watch
	pub category: String,
	pub doc: String,
	nodes: Json,
	view: Json,
	alpha: f32,
}
/// All presets, watch finishes last.
pub fn presets() -> &'static [Preset] {
	static LIST: LazyLock<Vec<Preset>> = LazyLock::new(|| {
		let j: Json = serde_json::from_str(include_str!("presets.json")).expect("presets.json");
		let s = |v: &Json| v.as_str().unwrap_or_default().to_string();
		let mut l: Vec<Preset> = j.as_object().unwrap().iter().map(|(k, v)| Preset { name: k.clone(), category: s(&v["in"]), doc: s(&v["doc"]), nodes: v["nodes"].clone(), view: v["view"].clone(), alpha: v["alpha"].as_f64().unwrap_or(1.0) as f32 }).collect();
		l.sort_by(|a, b| (&a.category, &a.name).cmp(&(&b.category, &b.name)));
		l.extend(watch_finishes().iter().map(|n| Preset { name: n.to_string(), category: "watch".into(), doc: "Watchmaking finish".into(), nodes: Json::Null, view: Json::Null, alpha: 1.0 }));
		l
	});
	&LIST
}
fn key(s: &str) -> String {
	s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}
pub fn find(name: &str) -> Result<&'static Preset> {
	let k = key(name);
	presets().iter().find(|p| key(&p.name) == k).ok_or_else(|| {
		let near: Vec<&str> = presets().iter().filter(|p| key(&p.name).contains(&k) || k.contains(&key(&p.name)) || p.category == name).map(|p| p.name.as_str()).collect();
		anyhow!("no material preset '{name}'{}", if near.is_empty() { "; material.library without a name lists them".into() } else { format!("; did you mean {}?", near.join(", ")) })
	})
}
/// Lengths and densities follow the size of the pattern.
fn rescale(kind: &str, set: &mut Json, size: f32) {
	let mut by = |k: &str, f: f32| {
		if let Some(v) = set.get_mut(k) {
			match v {
				Json::Number(n) => *v = json!(n.as_f64().unwrap() * f as f64),
				Json::Array(l) => l.iter_mut().for_each(|x| *x = json!(x.as_f64().unwrap_or(0.0) * f as f64)),
				_ => {}
			}
		}
	};
	match kind {
		"bump" => by("Distance", size),
		"bsdf_principled" => by("Subsurface Scale", size),
		"bsdf_glass" => by("Absorption", 1.0 / size),
		"wireframe" => by("Size", size),
		_ => {}
	}
}
/// A preset as a material. `size`: how large the pattern is, 1 = made for things about a unit across.
pub fn make(doc: &Document, name: &str, size: f32, space: &str) -> Result<Material> {
	let p = find(name)?;
	if p.nodes.is_null() {
		return finish_material(&p.name, size).ok_or_else(|| anyhow!("no watch finish '{name}'"));
	}
	let size = if size > 0.0 { size } else { 1.0 };
	let mut nodes = p.nodes.clone();
	for v in nodes.as_object_mut().unwrap().values_mut() {
		if let Some([kind, set]) = v.as_array_mut().map(Vec::as_mut_slice) {
			let k = kind.as_str().unwrap_or_default().to_string();
			rescale(&k, set, size);
		}
	}
	let used = nodes.to_string().contains("\"@v\"");
	nodes["out"] = json!(["output_material", {"Surface": "@s"}]);
	if used {
		let s = 1.0 / size;
		nodes["v"] = json!(["mapping", {"Vector": format!("@coord.{space}"), "Scale": [s, s, s]}]);
		nodes["coord"] = json!("tex_coord");
	}
	let mut m = Material { name: p.name.clone(), ..Default::default() };
	let ids = graph::build(doc, &mut m.nodes, &json!({ "nodes": nodes }), BuildOptions { clear: true, layout: true })?;
	// short names were for writing; people want to read what a node is
	let mut order: Vec<(&String, &u32)> = ids.iter().collect();
	order.sort();
	for (k, id) in order {
		let n = m.nodes.node(*id).unwrap();
		let title = match k.as_str() {
			"v" => "Size".to_string(),
			_ => graph::def_of(&n.kind)?.label.clone(),
		};
		m.nodes.node_mut(*id).unwrap().name = String::new();
		let title = m.nodes.unique_name(&title);
		m.nodes.node_mut(*id).unwrap().name = title;
	}
	if let Some(c) = p.view.as_str().and_then(graph::hex) {
		m.viewport_color = c.truncate().extend(p.alpha);
	}
	let part = |s: &str| m.nodes.nodes.iter().find(|n| n.kind == s);
	m.viewport_metallic = if p.category == "metal" { 1.0 } else { 0.0 };
	let rough = part("bsdf_principled").and_then(|n| n.inputs.get("Roughness")).or_else(|| part("bsdf_metal").and_then(|n| n.inputs.get("Roughness Along")));
	m.viewport_roughness = rough.map(Value::f32).unwrap_or(0.4);
	Ok(m)
}

/// The presets in the asset library.
pub fn source() -> Source {
	const NAME: &str = "Materials";
	fn list() -> Vec<Asset> {
		let squares = include_str!("presets_sheet.txt");
		presets().iter().map(|p| Asset { description: p.doc.clone(), picture: assets::square("materials", squares, &p.name), ..Asset::new(NAME, &p.category, &p.name, "material") }).collect()
	}
	fn add(s: &mut Session, a: &Asset, p: &Place) -> Result<Json> {
		let m = make(&s.doc, &a.name, 1.0, "Object")?;
		// the same one twice is one material
		let there = s.doc.materials.iter().find(|x| x.1.name == m.name && x.1.nodes == m.nodes).map(|x| x.0);
		let m = there.unwrap_or_else(|| s.doc.add(m));
		r3d_core::library::put(s, m.into(), Vec::new(), None, &p.objects, false)
	}
	Source { name: NAME, list, add, sheet: Some(("materials", include_bytes!("presets_sheet.jpg"), 128)) }
}
