//! Parameters that a command could be given, made up from its description.
use r3d_core::{DataKind, Session};
use serde_json::{Map, Value as Json, json};

/// Small, the same everywhere (xorshift).
pub struct Dice(pub u64);
impl Dice {
	pub fn new(seed: u64) -> Self {
		Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
	}
	pub fn next(&mut self) -> u64 {
		self.0 ^= self.0 << 13;
		self.0 ^= self.0 >> 7;
		self.0 ^= self.0 << 17;
		self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11
	}
	pub fn below(&mut self, n: usize) -> usize {
		(self.next() % n.max(1) as u64) as usize
	}
	pub fn chance(&mut self, p: f64) -> bool {
		(self.next() % 10_000) as f64 / 10_000.0 < p
	}
	pub fn pick<'a, T>(&mut self, l: &'a [T]) -> Option<&'a T> {
		if l.is_empty() { None } else { Some(&l[self.below(l.len())]) }
	}
}

/// Names of the things in a document, by what a parameter would call them.
pub struct Names {
	pub objects: Vec<String>,
	armatures: Vec<String>,
	meshes: Vec<String>,
	drawings: Vec<String>,
	bones: Vec<String>,
	layers: Vec<String>,
	groups: Vec<String>,
	keys: Vec<String>,
	modifiers: Vec<String>,
	trees: Vec<String>,
	nodes: Vec<String>,
	links: Vec<String>,
	strips: Vec<String>,
	pub paths: Vec<String>,
	of: Vec<(DataKind, Vec<String>)>,
	pub folder: String,
}
impl Names {
	pub fn new(s: &Session, folder: &str) -> Names {
		let d = &s.doc;
		let of: Vec<_> = DataKind::ALL.iter().map(|(k, _)| (*k, d.names(*k))).collect();
		let kind = |k: DataKind| d.objects.iter().filter(|o| o.1.data.is_some_and(|r| r.kind == k)).map(|o| o.1.name.clone()).collect::<Vec<_>>();
		let (mut trees, mut nodes, mut links) = (Vec::new(), Vec::new(), Vec::new());
		let mut tree = |path: String, t: &r3d_core::NodeTree| {
			if t.nodes.is_empty() {
				return;
			}
			trees.push(path);
			let name = |i: u32| t.node(i).map(|n| n.name.clone()).unwrap_or_default();
			nodes.extend(t.nodes.iter().map(|n| n.name.clone()));
			links.extend(t.links.iter().map(|l| format!("{}.{} -> {}.{}", name(l.from), l.from_socket, name(l.to), l.to_socket)));
		};
		d.materials.iter().for_each(|m| tree(format!("materials/{}", m.1.name), &m.1.nodes));
		d.worlds.iter().for_each(|m| tree(format!("worlds/{}", m.1.name), &m.1.nodes));
		d.node_groups.iter().for_each(|m| tree(format!("node_groups/{}", m.1.name), &m.1.nodes));
		tree("scene".into(), &d.active_scene().compositor);
		let mut paths: Vec<String> = Vec::new();
		for (_, o) in d.objects.iter() {
			let p = format!("objects/{}", r3d_core::reflect::seg(&o.name));
			paths.extend(["location", "location/0", "rotation_euler", "scale", "hide_render", "color", "data"].map(|x| format!("{p}/{x}")));
			paths.extend(o.modifiers.iter().flat_map(|m| m.params.keys().map(move |k| (m.name.clone(), k.clone()))).map(|(m, k)| format!("{p}/modifiers/{m}/params/{k}")));
		}
		paths.extend(["scene/render/samples", "scene/frame", "scene/camera", "scene/render/engine", "scene/name"].map(String::from));
		let l = |f: fn(&r3d_core::Mesh) -> Vec<String>| d.meshes.iter().flat_map(|m| f(m.1)).collect::<Vec<_>>();
		Names {
			objects: of.iter().find(|x| x.0 == DataKind::Object).unwrap().1.clone(),
			armatures: kind(DataKind::Armature),
			meshes: kind(DataKind::Mesh),
			drawings: kind(DataKind::Drawing),
			bones: d.armatures.iter().flat_map(|a| a.1.bones.iter().map(|b| b.name.clone())).collect(),
			layers: d.drawings.iter().flat_map(|a| a.1.layers.iter().map(|b| b.name.clone())).collect(),
			groups: l(|m| m.group_names()),
			keys: l(|m| m.shape_keys.iter().map(|k| k.name.clone()).collect()),
			modifiers: d.objects.iter().flat_map(|o| o.1.modifiers.iter().map(|m| m.name.clone())).collect(),
			trees,
			nodes,
			links,
			strips: d.active_scene().strips.iter().map(|s| s.name.clone()).collect(),
			paths,
			of,
			folder: folder.into(),
		}
	}
	fn all(&self, k: DataKind) -> &[String] {
		&self.of.iter().find(|x| x.0 == k).unwrap().1
	}
	/// What a text parameter with this name probably wants.
	fn list(&self, command: &str, name: &str, desc: &str) -> Option<&[String]> {
		let c = command.split('.').next().unwrap_or("");
		let has = |w: &str| desc.contains(w);
		Some(match name {
			"object" | "objects" | "to" | "target" | "into" | "source" if matches!(c, "drawing" | "layer" | "stroke" | "frame" | "motion" | "svg" | "lottie") && name != "target" => &self.drawings,
			"drawing" => &self.drawings,
			"tree" => &self.trees,
			"node" | "nodes" | "frame" if c == "node" => &self.nodes,
			"from" | "to" if c == "node" => &self.links,
			"links" => &self.links,
			"strip" | "strips" => &self.strips,
			"bone" | "bones" | "subtarget" | "target_bone" => &self.bones,
			"armature" => &self.armatures,
			"mesh" | "meshes" => &self.meshes,
			"layer" | "layers" | "above" | "below" if c != "paint" => &self.layers,
			"group" | "groups" | "vertex_group" if matches!(c, "weights" | "mesh" | "shape_key" | "modifier") => &self.groups,
			"name" | "names" | "from" if c == "shape_key" => &self.keys,
			"name" | "modifier" if matches!(c, "modifier" | "nodes") => &self.modifiers,
			"material" => self.all(DataKind::Material),
			"image" => self.all(DataKind::Image),
			"camera" => self.all(DataKind::Object),
			"action" | "actions" if matches!(c, "action" | "anim" | "nla") => self.all(DataKind::Action),
			"collection" => self.all(DataKind::Collection),
			"font" => self.all(DataKind::Font),
			"sound" => self.all(DataKind::Sound),
			"group" => self.all(DataKind::NodeGroup),
			"bake" | "object" | "objects" | "parent" | "target" | "source" | "other" | "curve" | "into" | "path_object" | "surface" => &self.objects,
			"path" | "paths" if !has("file") && !has("File") && !has("folder") => &self.paths,
			_ => return None,
		})
	}
	fn text(&self, d: &mut Dice, command: &str, name: &str, desc: &str) -> String {
		if let Some(l) = self.list(command, name, desc)
			&& d.chance(0.9)
			&& let Some(n) = d.pick(l)
		{
			return n.clone();
		}
		if matches!(name, "path" | "output" | "folder" | "file") && !matches!(command.split('.').next(), Some("prop" | "action" | "anim" | "driver" | "motion")) {
			let end = ["r3d", "png", "glb", "obj", "json", "svg", "wav", "exr", "fbx", "ply", "stl", "usda", "srt", "abc", "mp4"];
			return format!("{}/{}.{}", self.folder, ["a", "b"][d.below(2)], end[d.below(end.len())]);
		}
		if name.contains("color") {
			return format!("#{:06x}", d.next() & 0xffffff);
		}
		if name == "frames" {
			return ["1-5", "1,3", "1", ""][d.below(4)].into();
		}
		// words of the description: `front, back or left`
		let words: Vec<&str> = desc.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|w| w.len() > 1).collect();
		if d.chance(0.8)
			&& let Some(w) = d.pick(&words)
		{
			return w.to_string();
		}
		["", "Thing", "x", "New name", "A/B", "É ü 日本"][d.below(6)].into()
	}
}

fn follow<'a>(s: &'a Json, root: &'a Json) -> &'a Json {
	match s["$ref"].as_str() {
		Some(r) => root.pointer(r.trim_start_matches('#')).unwrap_or(s),
		None => s,
	}
}
/// Every value of a parameter that is one of a few.
pub fn choices(s: &Json, root: &Json) -> Vec<Json> {
	let t = follow(s, root);
	if let Some(l) = t["enum"].as_array() {
		return l.clone();
	}
	if !t["const"].is_null() {
		return vec![t["const"].clone()];
	}
	if t["type"] == "boolean" {
		return vec![false.into(), true.into()];
	}
	let mut out: Vec<Json> = ["anyOf", "oneOf"].iter().filter_map(|k| t[*k].as_array()).flatten().flat_map(|x| choices(x, root)).collect();
	if t["type"].as_array().is_some_and(|l| l.iter().any(|x| x == "boolean")) {
		out.extend([false.into(), true.into()]);
	}
	out
}

/// Numbers nobody means.
pub fn beyond(s: &Json, root: &Json) -> Vec<Json> {
	let t = follow(s, root);
	let is = |k: &str| t["type"] == k || t["type"].as_array().is_some_and(|l| l.iter().any(|x| x == k));
	let mut out: Vec<Json> = ["anyOf", "oneOf"].iter().filter_map(|k| t[*k].as_array()).flatten().flat_map(|x| beyond(x, root)).collect();
	let (lo, hi) = (t["minimum"].as_f64(), t["maximum"].as_f64());
	if is("integer") {
		out.push((hi.unwrap_or(2e9).min(2e9) as i64).into());
		out.push((lo.unwrap_or(-2e9).max(-2e9) as i64).into());
		out.push(3000.into());
	}
	if is("number") {
		out.extend([1e12, -1e12, 1e-12, 0.0].map(Json::from));
	}
	if is("array") {
		let n = t["minItems"].as_u64().unwrap_or(3) as usize;
		let i = follow(&t["items"], root);
		if i["type"] == "number" || i["type"] == "integer" {
			out.extend([1e9 as i64, -1e9 as i64, 0].map(|v| Json::from(vec![v; n])));
		}
	}
	out
}

pub fn value(d: &mut Dice, n: &Names, command: &str, name: &str, s: &Json, root: &Json, depth: u32) -> Json {
	let desc = s["description"].as_str().unwrap_or("");
	let t = follow(s, root);
	if let Some(l) = t["enum"].as_array() {
		return d.pick(l).cloned().unwrap_or_default();
	}
	if !t["const"].is_null() {
		return t["const"].clone();
	}
	for k in ["anyOf", "oneOf"] {
		if let Some(l) = t[k].as_array() {
			let l: Vec<&Json> = l.iter().filter(|x| x["type"] != "null").collect();
			return d.pick(&l).map(|x| value(d_reborrow(d), n, command, name, x, root, depth)).unwrap_or_default();
		}
	}
	let kind = match &t["type"] {
		Json::Array(l) => {
			let l: Vec<&str> = l.iter().filter_map(|x| x.as_str()).filter(|x| *x != "null").collect();
			d.pick(&l).copied().unwrap_or("null")
		}
		Json::String(s) => s,
		_ => "any",
	};
	let plain = t["default"].as_f64().or(s["default"].as_f64());
	match kind {
		"boolean" => d.chance(0.5).into(),
		"integer" => {
			let lo = t["minimum"].as_i64().unwrap_or(-2);
			// what multiplies with every step
			let most = if ["subdiv", "level", "octree", "depth", "refine", "detail"].iter().any(|w| name.contains(w)) { 3 } else { 9 };
			let hi = t["maximum"].as_i64().unwrap_or(most).min(most).max(lo);
			if ["width", "height", "resolution", "size", "voxels"].iter().any(|w| name.contains(w)) {
				return (8 + d.below(56) as i64).into();
			}
			(lo + d.below((hi - lo + 1) as usize) as i64).into()
		}
		"number" => {
			let around = plain.unwrap_or(1.0);
			let v = match d.below(8) {
				0 => 0.0,
				1 => 1.0,
				2 => -around,
				3 => around * 2.0,
				4 => around + 0.1,
				5 => 0.37,
				6 => -1.5,
				_ => around * d.below(100) as f64 / 50.0,
			};
			// sizes of cells: too small is asked for elsewhere
			let v = if name.contains("voxel") || name.contains("cell") || name == "step" || name == "detail" || name == "spacing" || name == "distance" { v.abs().max(0.3) } else { v };
			let lo = t["minimum"].as_f64().unwrap_or(f64::MIN);
			let hi = t["maximum"].as_f64().unwrap_or(f64::MAX);
			json!(v.clamp(lo, hi))
		}
		"string" => n.text(d, command, name, desc).into(),
		"array" => {
			let least = t["minItems"].as_u64().unwrap_or(0) as usize;
			let most = t["maxItems"].as_u64().map_or(4, |m| (m as usize).min(16)).max(least);
			let k = least + d.below(most - least + 1);
			if let Some(l) = t["prefixItems"].as_array() {
				return l.iter().map(|x| value(d, n, command, name, x, root, depth + 1)).collect();
			}
			let inner = if t["items"].is_object() { t["items"].clone() } else { json!({ "type": "number" }) };
			let mut inner = inner;
			if inner["description"].is_null() && inner.is_object() {
				inner["description"] = desc.into();
			}
			(0..k).map(|_| value(d, n, command, name, &inner, root, depth + 1)).collect()
		}
		"object" => {
			if depth > 3 {
				return json!({});
			}
			Json::Object(params(d, n, command, t, root, 0.5, depth + 1))
		}
		_ => match d.below(5) {
			0 => json!(1.0),
			1 => json!([0.5, 0.2, 0.1]),
			2 => json!(true),
			3 => json!("x"),
			_ => json!(3),
		},
	}
}
fn d_reborrow(d: &mut Dice) -> &mut Dice {
	d
}
/// Some of the parameters an object takes.
pub fn params(d: &mut Dice, n: &Names, command: &str, s: &Json, root: &Json, share: f64, depth: u32) -> Map<String, Json> {
	let need: Vec<&str> = s["required"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
	let mut out = Map::new();
	for (k, p) in s["properties"].as_object().into_iter().flatten() {
		if need.contains(&k.as_str()) || d.chance(share) {
			out.insert(k.clone(), value(d, n, command, k, p, root, depth));
		}
	}
	out
}
