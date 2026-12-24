//! How the nodes of .blend files are called here: data/nodes.txt says what differs, data/blend_nodes.json what every node is like
//! before somebody touches it.
use super::rna::Got;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value as Json;
use std::sync::OnceLock;

#[derive(Default)]
pub struct Rule {
	pub kind: String,
	/// our setting -> their setting
	pub set: FxHashMap<String, String>,
	/// our setting -> their input
	pub take: Vec<(String, String)>,
	/// our settings that always have this word (or are on), because theirs only works like that
	pub fix: Vec<(String, String)>,
	/// (our setting, their word) -> our word
	pub say: FxHashMap<(String, String), String>,
	pub inputs: FxHashMap<String, String>,
	/// their vector -> our numbers
	pub split: FxHashMap<String, Vec<String>>,
	/// our input counts in other units
	pub by: Vec<(String, f64)>,
	pub outputs: FxHashMap<String, String>,
	pub skip: FxHashSet<String>,
	/// inputs of theirs without any effect
	pub none: FxHashSet<String>,
	/// (their setting, its word), (">", an output that is used) or ("<", an input, perhaps `:word`) -> what is not quite the same
	pub tell: Vec<(String, String, String)>,
}
/// What a socket of today was before it was one: settings, a factor and a number on top.
pub struct Past {
	pub socket: String,
	pub props: Vec<String>,
	pub times: f64,
	pub plus: f64,
}
pub struct Rules {
	nodes: FxHashMap<String, Rule>,
	past: FxHashMap<String, Vec<Past>>,
	words: FxHashMap<String, String>,
}
/// Settings of theirs that are about their windows.
const SHOW: &[&str] = &["active_index", "active_item", "inspection_index", "ui_shortcut", "use_custom_color", "warning_propagation"];

pub fn rules() -> &'static Rules {
	static R: OnceLock<Rules> = OnceLock::new();
	R.get_or_init(|| {
		let mut r = Rules { nodes: FxHashMap::default(), past: FxHashMap::default(), words: FxHashMap::default() };
		let pairs = |s: &str| s.split(',').filter_map(|p| p.split_once('=')).map(|(a, b)| (a.trim().to_string(), b.trim().to_string())).collect::<Vec<_>>();
		for line in include_str!("../../data/nodes.txt").lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
			if let Some(w) = line.strip_prefix('*') {
				r.words.extend(pairs(w).into_iter().map(|(a, b)| (tidy(&a), b)));
				continue;
			}
			let mut parts = line.split(';').map(str::trim);
			if let Some(id) = line.strip_prefix("- ").and_then(|l| l.split(';').next()) {
				let l = parts.skip(1).filter_map(|p| p.split_once('=')).map(|(s, q)| {
					let (q, times) = q.split_once('*').map_or((q, 1.0), |(q, k)| (q, k.trim().parse().unwrap()));
					let (q, plus) = q.split_once('+').map_or((q, 0.0), |(q, k)| (q, k.trim().parse().unwrap()));
					Past { socket: s.trim().into(), props: q.split(',').map(|q| q.trim().to_string()).collect(), times, plus }
				});
				r.past.insert(format!("CompositorNode{}", id.trim()), l.collect());
				continue;
			}
			let (id, kind) = parts.next().and_then(|p| p.split_once('=')).unwrap_or_else(|| panic!("data/nodes.txt: {line}"));
			let mut n = Rule { kind: kind.trim().into(), ..Default::default() };
			for p in parts {
				let (verb, rest) = p.split_once(' ').unwrap_or_else(|| panic!("data/nodes.txt: {line}"));
				let two = || rest.split_once('=').map(|(a, b)| (a.trim().to_string(), b.trim().to_string())).unwrap_or_else(|| panic!("data/nodes.txt: {p}"));
				match verb {
					"set" => drop(n.set.insert(two().0, two().1)),
					"take" => n.take.push(two()),
					"fix" => n.fix.push(two()),
					"in" => drop(n.inputs.insert(two().0, two().1)),
					"split" => drop(n.split.insert(two().0, two().1.split(',').map(|s| s.trim().to_string()).collect())),
					"by" => n.by.push((two().0, two().1.parse().unwrap_or_else(|_| panic!("data/nodes.txt: {p}")))),
					"out" => drop(n.outputs.insert(two().0, two().1)),
					"say" => {
						let (p, l) = rest.split_once(':').unwrap_or_else(|| panic!("data/nodes.txt: {p}"));
						n.say.extend(pairs(l).into_iter().map(|(a, b)| ((p.trim().to_string(), tidy(&a)), b)));
					}
					"tell" => {
						let (q, text) = two();
						let (a, b) = q.split_once('/').unwrap_or_else(|| panic!("data/nodes.txt: {p}"));
						n.tell.push((a.into(), b.into(), text));
					}
					"none" => drop(n.none.insert(rest.trim().into())),
					"skip" => n.skip.extend(rest.split_whitespace().map(String::from)),
					_ => panic!("data/nodes.txt: {verb}"),
				}
			}
			r.nodes.insert(id.trim().into(), n);
		}
		r
	})
}
impl Rules {
	pub fn get(&self, id: &str) -> Option<&Rule> {
		self.nodes.get(id)
	}
	pub fn past(&self, id: &str) -> &[Past] {
		self.past.get(id).map_or(&[], |l| l)
	}
	/// Their word for a choice as one of ours.
	pub fn word(&self, rule: Option<&Rule>, p: &r3d_core::PropDef, theirs: &str) -> Option<String> {
		let w = tidy(theirs);
		let has = |s: &str| p.options.iter().any(|o| o.0 == s);
		if let Some(o) = rule.and_then(|r| r.say.get(&(p.name.clone(), w.clone()))) {
			return Some(o.clone());
		}
		if has(&w) {
			return Some(w);
		}
		let same = |o: &&(String, String)| tidy(&o.1) == w;
		self.words.get(&w).filter(|o| has(o)).cloned().or_else(|| p.options.iter().find(same).map(|o| o.0.clone())).or_else(|| Some(w.replace("negative_", "-")).filter(|w| has(w)))
	}
	/// Is this setting of theirs without any effect?
	pub fn skips(&self, rule: Option<&Rule>, p: &str) -> bool {
		SHOW.contains(&p) || rule.is_some_and(|r| r.skip.contains(p))
	}
}
/// `Scale To Fit` -> `scale_to_fit`
pub fn tidy(s: &str) -> String {
	s.trim().to_lowercase().replace(',', "").replace([' ', '-'], "_")
}

/// Where nodes of the compositor kept their settings before 5.0 and what a new node had there (tools/blend_old.py).
pub fn old(id: &str) -> Option<&'static serde_json::Map<String, Json>> {
	static T: OnceLock<serde_json::Map<String, Json>> = OnceLock::new();
	T.get_or_init(|| serde_json::from_str(include_str!("../../data/blend_old.json")).expect("table of old nodes")).get(id)?.as_object()
}

/// What is true of a node nobody has changed.
pub struct Fresh {
	pub label: String,
	pub props: serde_json::Map<String, Json>,
	pub inputs: serde_json::Map<String, Json>,
	menus: serde_json::Map<String, Json>,
	/// for sockets, links and interfaces: where they keep their switches
	pub places: serde_json::Map<String, Json>,
}
pub fn fresh(id: &str) -> Option<&'static Fresh> {
	static F: OnceLock<FxHashMap<String, Fresh>> = OnceLock::new();
	F.get_or_init(|| {
		let j: serde_json::Map<String, Json> = serde_json::from_str(include_str!("../../data/blend_nodes.json")).expect("table of nodes");
		j.into_iter()
			.map(|(k, mut v)| {
				let mut m = |n: &str| v.get_mut(n).and_then(Json::as_object_mut).map(std::mem::take).unwrap_or_default();
				let f = Fresh { props: m("props"), inputs: m("in"), menus: m("menus"), places: m("places"), label: v["label"].as_str().unwrap_or("").into() };
				(k, f)
			})
			.collect()
	})
	.get(id)
}
impl Fresh {
	/// Numbers and words of a menu.
	pub fn menu(&self, socket: &str) -> impl Iterator<Item = (i64, String)> {
		self.menus.get(socket).and_then(Json::as_object).into_iter().flatten().filter_map(|(k, v)| Some((k.parse().ok()?, v.as_str()?.to_string())))
	}
}
/// A switch of a socket (`@NodeSocket`), a link or an interface.
pub fn place(what: &str, p: &str) -> Option<&'static Json> {
	fresh(what)?.places.get(p)
}
fn near(a: f64, b: f64) -> bool {
	(a - b).abs() <= 1e-5 * a.abs().max(b.abs()).max(1.0)
}
/// Is a setting still what it was at the beginning?
pub fn untouched(g: &Got, d: &Json) -> bool {
	match (g, d) {
		(Got::Bool(a), Json::Bool(b)) => a == b,
		(Got::Int(a), d) => d.as_f64().is_some_and(|d| near(*a as f64, d)),
		(Got::Num(a), d) => d.as_f64().is_some_and(|d| near(*a, d)),
		(Got::Nums(a), Json::Array(b)) => a.iter().zip(b).all(|(a, b)| b.as_f64().is_some_and(|b| near(*a, b))),
		(Got::Bools(a), Json::Array(b)) => a.iter().zip(b).all(|(a, b)| b.as_bool() == Some(*a)),
		(Got::Word(a), Json::String(b)) | (Got::Text(a), Json::String(b)) => a == b,
		(Got::Words(a), Json::Array(b)) => a.len() == b.len() && a.iter().all(|a| b.iter().any(|b| b.as_str() == Some(a))),
		(Got::Ref(a), _) => *a == 0,
		(Got::Text(a), _) => a.is_empty(),
		_ => false,
	}
}

#[cfg(test)]
mod tests {
	#[test]
	fn table_is_sound() {
		r3d_nodes::init();
		r3d_geonodes::init();
		r3d_comp::init();
		let r = super::rules();
		assert!(r.nodes.len() > 100);
		let mut open: Vec<String> = Vec::new();
		for (id, n) in &r.nodes {
			let base = id.split('/').next().unwrap();
			let Some(f) = super::fresh(base) else {
				// nodes of versions before the one that was measured
				if !["ShaderNodeBsdfGlossy", "ShaderNodeMixRGB", "ShaderNodeSeparateRGB", "ShaderNodeCombineRGB", "ShaderNodeVectTransform"].contains(&base) && super::old(base).is_none() && !base.starts_with("CompositorNodeSep") && !base.starts_with("CompositorNodeComb") && !["CompositorNodeValToRGB", "CompositorNodeCurveVec", "CompositorNodeGamma"].contains(&base) {
					open.push(format!("{id} is not in blend_nodes.json"));
				}
				continue;
			};
			for q in n.set.values().chain(&n.skip).filter(|q| !super::SHOW.contains(&q.as_str())) {
				if !f.props.contains_key(q) && !super::old(base).is_some_and(|o| o.contains_key(q)) && !["ies", "text", "collection", "image", "material", "object", "font"].contains(&q.as_str()) {
					open.push(format!("{id} has no setting {q}"));
				}
			}
			let d = r3d_core::defs::def(r3d_core::defs::DefKind::Node, &n.kind).unwrap_or_else(|| panic!("{id}: there is no {}", n.kind));
			for (p, w) in &n.fix {
				assert!(w == "true" || w == "false" || d.prop(p).is_some_and(|p| p.options.iter().any(|o| o.0 == *w)), "{id}: {p} = {w}");
			}
			for p in n.set.keys().filter(|p| d.prop(p).is_none()) {
				open.push(format!("{id}: {} has no setting {p}", n.kind));
			}
			for ((p, _), w) in &n.say {
				if !d.prop(p).is_some_and(|p| p.options.is_empty() || p.options.iter().any(|o| o.0 == *w)) {
					open.push(format!("{id}: {p} cannot be {w}"));
				}
			}
			for (p, s) in &n.take {
				let p = d.prop(p).unwrap_or_else(|| panic!("{id}: {} has no {p}", n.kind));
				let strange = f.menu(s).filter(|w| !["Grease Pencil", "Layer"].contains(&w.1.as_str()) && r.word(Some(n), p, &w.1).is_none());
				open.extend(strange.map(|w| format!("{id}: {} has no word for {}", p.name, w.1)));
			}
			for (q, _, _) in &n.tell {
				if ![">", "<"].contains(&q.as_str()) && !f.props.contains_key(q) {
					open.push(format!("{id} has no setting {q}"));
				}
			}
			for s in n.split.values().flatten().chain(n.by.iter().map(|b| &b.0)).filter(|s| !d.inputs.iter().any(|i| i.name == **s)) {
				open.push(format!("{id}: {} has no input {s}", n.kind));
			}
			let told = n.tell.iter().filter(|t| t.0 == "<").map(|t| t.1.split(':').next().unwrap().to_string());
			for s in n.take.iter().map(|t| t.1.clone()).chain(n.none.iter().cloned()).chain(n.split.keys().cloned()).chain(told) {
				// a geometry has no value and is not in the list
				if !f.inputs.contains_key(&s) && s != "Profile" {
					open.push(format!("{id} has no input {s}"));
				}
			}
		}
		for (id, l) in &r.past {
			let (o, f) = (super::old(id).unwrap_or_else(|| panic!("no old {id}")), super::fresh(id));
			for p in l {
				if f.is_some_and(|f| !f.inputs.contains_key(&p.socket)) {
					open.push(format!("{id} has no input {}", p.socket));
				}
				open.extend(p.props.iter().filter(|q| !o.contains_key(*q)).map(|q| format!("{id} had no setting {q}")));
			}
		}
		assert!(open.is_empty(), "{open:#?}");
	}
}
