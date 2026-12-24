//! Every call of a command that is written out in the sources: the command exists and takes these parameters.
use serde_json::json;
use std::path::{Path, PathBuf};

fn sources(d: &Path, out: &mut Vec<PathBuf>) {
	for e in std::fs::read_dir(d).unwrap().flatten() {
		let p = e.path();
		if p.is_dir() {
			if !p.ends_with("target") {
				sources(&p, out);
			}
		} else if p.extension().is_some_and(|x| x == "rs") {
			out.push(p);
		}
	}
}
/// The keys of the object that starts here (after its opening bracket).
fn keys(t: &str) -> Vec<&str> {
	let b = t.as_bytes();
	let (mut depth, mut i, mut out) = (1, 0, Vec::new());
	while i < b.len() && depth > 0 {
		match b[i] {
			b'{' | b'[' | b'(' => depth += 1,
			b'}' | b']' | b')' => depth -= 1,
			b'"' => {
				let a = i + 1;
				i = a;
				while i < b.len() && b[i] != b'"' {
					i += 1 + (b[i] == b'\\') as usize;
				}
				if depth == 1 && t.get(i + 1..).is_some_and(|r| r.trim_start().starts_with(':')) {
					out.push(&t[a..i]);
				}
			}
			_ => {}
		}
		i += 1;
	}
	out
}

#[test]
fn calls_in_the_sources_fit_the_commands() {
	let reg = crate::cli::registry();
	let mut files = Vec::new();
	let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
	["crates", "apps"].iter().for_each(|d| sources(&root.join(d), &mut files));
	let (mut seen, mut bad) = (0, Vec::new());
	for f in files {
		let text = std::fs::read_to_string(&f).unwrap();
		for c in reg.iter() {
			let open = c.schema.get("additionalProperties").is_some_and(|a| a != false);
			let known = c.schema["properties"].as_object();
			for (at, m) in text.match_indices(&format!("\"{}\"", c.id)) {
				let rest = text[at + m.len()..].trim_start().trim_start_matches(".into()").trim_start().trim_start_matches(',').trim_start();
				let Some(o) = ["json!({", "\"params\": {"].iter().find_map(|s| rest.strip_prefix(s)) else { continue };
				seen += 1;
				for k in keys(o).into_iter().filter(|k| !open && !known.is_some_and(|a| a.contains_key(*k))) {
					bad.push(format!("{}:{}: {} has no parameter '{k}'", f.display(), text[..at].lines().count(), c.id));
				}
			}
		}
	}
	// what looks like a command in the window and in the tools is one
	let kinds: std::collections::HashSet<&str> = reg.iter().map(|c| c.category()).collect();
	let mut files = Vec::new();
	["crates/r3d-ui/src", "crates/r3d-mcp/src"].iter().for_each(|d| sources(&root.join(d), &mut files));
	for f in files {
		let text = std::fs::read_to_string(&f).unwrap();
		for (n, l) in text.lines().enumerate() {
			for w in l.split('"').skip(1).step_by(2) {
				let Some((a, b)) = w.split_once('.') else { continue };
				// beginnings of names, files, and a tool of its own
				if ["object.add", "object.add_", "node.item", "curve.draw"].contains(&w) || ["png", "npy", "wgsl"].contains(&b) {
					continue;
				}
				if kinds.contains(a) && !b.is_empty() && b.chars().all(|c| c.is_ascii_lowercase() || c == '_' || c.is_ascii_digit()) && reg.get(w).is_none() {
					bad.push(format!("{}:{}: there is no command {w}", f.display(), n + 1));
				}
			}
		}
	}
	assert!(seen > 300, "only {seen} calls found");
	assert!(bad.is_empty(), "{} calls:\n{}", bad.len(), bad.join("\n"));
}

/// Tools that hand their parameters on to a command take only what the command takes.
#[test]
fn tools_fit_the_commands_behind_them() {
	let reg = crate::cli::registry();
	let tools = r3d_mcp::list();
	for (tool, id) in [("viewport_image", "view.picture"), ("render_still", "render.still"), ("render_job", "render.animation"), ("job_status", "render.status")] {
		let t = tools.iter().find(|t| t["name"] == tool).unwrap();
		let c = &reg.get(id).unwrap_or_else(|| panic!("no command {id}")).schema["properties"];
		for k in t["inputSchema"]["properties"].as_object().unwrap().keys().filter(|k| *k != "stop") {
			assert!(!c[k].is_null(), "{tool} offers '{k}', {id} does not take it");
		}
	}
}

/// A modifier that fails leaves the object as it was; whoever asks for the picture is told.
#[test]
fn a_render_tells_what_went_wrong() {
	let mut s = r3d_core::Session::new(crate::cli::registry());
	let to = std::env::temp_dir().join(format!("r3d-problem-{}.png", std::process::id()));
	assert!(s.reg.search("cube").iter().any(|c| c.id == "object.add_mesh"));
	for (id, p) in [
		("object.add_mesh", json!({ "kind": "plane", "name": "Sheet" })),
		("object.add_mesh", json!({ "kind": "cube", "name": "Block" })),
		("modifier.add", json!({ "kind": "boolean", "params": { "object": "objects/Sheet" } })),
		("object.add_camera", json!({ "location": [0, -8, 1], "rotation": [90, 0, 0] })),
		("prop.set", json!({ "path": "scene/render/samples", "value": 1 })),
	] {
		s.run(id, p).unwrap();
	}
	let r = s.run("render.still", json!({ "path": to, "width": 32, "height": 32 })).unwrap();
	let _ = std::fs::remove_file(&to);
	let l = r["problems"].as_array().unwrap();
	assert_eq!(l.len(), 1, "{r}");
	assert!(l[0].as_str().unwrap().starts_with("Block: Boolean: 'Sheet' is not closed"), "{r}");
}

/// Examples in the guide for agents and in the documents work: the command, or the tool, exists and takes what is written.
#[test]
fn examples_in_the_guides_fit() {
	let reg = crate::cli::registry();
	let tools = r3d_mcp::list();
	let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
	let (mut seen, mut bad) = (0, Vec::new());
	for f in ["skills/r3d/SKILL.md", "docs/FEATURES.md", "docs/ARCHITECTURE.md", "README.md", "CLAUDE.md"] {
		let text = std::fs::read_to_string(root.join(f)).unwrap();
		let name = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.';
		for (at, _) in text.match_indices('{') {
			let before = &text[..at];
			// `name {...}`, or {"id": "name", "params": {...}}
			let id = match before.strip_suffix("\"params\": ") {
				Some(b) => b.rsplit('"').nth(1).unwrap_or_default(),
				None => before.strip_suffix(' ').map_or("", |b| &b[b.rfind(|c| !name(c)).map_or(0, |i| i + 1)..]),
			};
			let schema = match (reg.get(id), tools.iter().find(|t| t["name"] == id)) {
				(Some(c), _) => &c.schema,
				(_, Some(t)) => &t["inputSchema"],
				_ if id.contains('.') && !id.ends_with(".r3d") => {
					bad.push(format!("{f}: there is no command {id}"));
					continue;
				}
				_ => continue,
			};
			seen += 1;
			let known = schema["properties"].as_object();
			let open = schema.get("additionalProperties").is_some_and(|a| a != false);
			for k in keys(&text[at + 1..]).into_iter().filter(|k| !open && !known.is_some_and(|a| a.contains_key(*k))) {
				bad.push(format!("{f}: {id} has no parameter '{k}'"));
			}
		}
	}
	assert!(seen > 20, "only {seen} examples found");
	assert!(bad.is_empty(), "{} examples:\n{}", bad.len(), bad.join("\n"));
}
