//! A small set of tools with a long reach: commands and properties cover everything else.
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use r3d_core::{AttrData, Command, PropKind, Session, Undo};
use serde_json::{Map, Value as Json, json};

struct Tool {
	name: &'static str,
	doc: &'static str,
	/// JSON schema of the properties, and which are required
	props: fn() -> Json,
	need: &'static [&'static str],
	run: fn(&mut Session, &Json) -> Result<Vec<Json>>,
}
fn text(v: impl Into<String>) -> Vec<Json> {
	vec![json!({ "type": "text", "text": v.into() })]
}
fn data(v: Json) -> Vec<Json> {
	text(match v {
		Json::Null => "done".into(),
		Json::String(s) => s,
		v => serde_json::to_string(&v).unwrap_or_default(),
	})
}
fn s(d: &str) -> Json {
	json!({ "type": "string", "description": d })
}
fn n(d: &str) -> Json {
	json!({ "type": "number", "description": d })
}
fn b(d: &str) -> Json {
	json!({ "type": "boolean", "description": d })
}
fn any(d: &str) -> Json {
	json!({ "description": d })
}
fn obj(d: &str) -> Json {
	json!({ "type": "object", "description": d })
}
fn arr(d: &str, items: Json) -> Json {
	json!({ "type": "array", "description": d, "items": items })
}

const TOOLS: &[Tool] = &[
	Tool {
		name: "command_list",
		doc: "Find commands by words (\"bevel edge\", \"keyframe\"), or list a category (object, mesh, uv, anim, render, ...). Without arguments: all categories with their size.",
		props: || json!({ "query": s("Words to look for"), "category": s("First part of the command id"), "limit": n("Most results (40)") }),
		need: &[],
		run: |x, a| {
			let reg = x.reg.clone();
			let limit = a["limit"].as_u64().unwrap_or(40) as usize;
			let line = |c: &Command| format!("{} — {}: {}", c.id, c.label, c.doc);
			if let Some(q) = a["query"].as_str().filter(|q| !q.is_empty()) {
				let l: Vec<String> = reg.search(q).into_iter().filter(|c| a["category"].as_str().is_none_or(|k| c.category() == k)).take(limit).map(line).collect();
				return Ok(text(if l.is_empty() { format!("nothing matches '{q}'; try fewer words or a category") } else { l.join("\n") }));
			}
			if let Some(k) = a["category"].as_str() {
				return Ok(text(reg.iter().filter(|c| c.category() == k).take(a["limit"].as_u64().unwrap_or(400) as usize).map(line).collect::<Vec<_>>().join("\n")));
			}
			let mut m: std::collections::BTreeMap<&str, usize> = Default::default();
			reg.iter().for_each(|c| *m.entry(c.category()).or_default() += 1);
			Ok(text(m.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n")))
		},
	},
	Tool {
		name: "command_describe",
		doc: "Parameters of one or more commands as JSON schema, with shortcuts and menu.",
		props: || json!({ "ids": arr("Command ids", json!({ "type": "string" })), "id": s("One command id") }),
		need: &[],
		run: |x, a| {
			let reg = x.reg.clone();
			let ids: Vec<&str> = a["ids"].as_array().map(|l| l.iter().filter_map(|i| i.as_str()).collect()).or_else(|| a["ids"].as_str().or(a["id"].as_str()).map(|i| vec![i])).unwrap_or_default();
			anyhow::ensure!(!ids.is_empty(), "name the commands, for example {{\"ids\": [\"object.add_mesh\"]}}; command_list finds them");
			let l: Result<Vec<Json>> = ids
				.iter()
				.map(|i| {
					let c = reg.get(i).ok_or_else(|| anyhow!("no command '{i}'; look with command_list"))?;
					Ok(json!({ "id": c.id, "label": c.label, "doc": c.doc, "parameters": c.schema, "keys": c.keys, "menu": c.menu, "undoable": c.undo == Undo::Step, "available": c.available(x).err().unwrap_or("yes".into()) }))
				})
				.collect();
			Ok(data(Json::Array(l?)))
		},
	},
	Tool {
		name: "command_run",
		doc: "Run a command. On failure nothing changes and the message says why.",
		props: || json!({ "id": s("Command id"), "params": obj("Its parameters") }),
		need: &["id"],
		run: |x, a| Ok(data(x.run(a["id"].as_str().context("id")?, a.get("params").cloned().unwrap_or(json!({})))?)),
	},
	Tool {
		name: "command_batch",
		doc: "Run several commands in order as one undo step. If one fails, all of them are taken back. In params, \"$0\", \"$1/name\" stand for the result of an earlier command (or a field of it).",
		props: || json!({ "commands": arr("Commands in order", json!({ "type": "object", "properties": { "id": s("Command id"), "params": obj("Its parameters") }, "required": ["id"] })), "label": s("Name of the undo step") }),
		need: &["commands"],
		run: |x, a| {
			let l = a["commands"].as_array().context("commands")?;
			let before = x.snapshot();
			let steps = x.history().0.len();
			let mut out: Vec<Json> = Vec::new();
			for (i, c) in l.iter().enumerate() {
				let Some(id) = c["id"].as_str() else {
					x.rewind(steps, before);
					bail!("command {i} is no {{\"id\": \"object.add_mesh\", \"params\": {{...}}}}");
				};
				let r = fill(c.get("params").cloned().unwrap_or(json!({})), &out).and_then(|p| x.run(id, p));
				match r {
					Ok(v) => out.push(v),
					Err(e) => {
						x.rewind(steps, before);
						return Err(e.context(format!("command {i} ({id}) failed; nothing was changed")));
					}
				}
			}
			x.merge(steps, a["label"].as_str().unwrap_or("Agent"), before);
			Ok(data(Json::Array(out)))
		},
	},
	Tool {
		name: "scene_query",
		doc: "What is in the scene: objects with type, place, size, parent, data, modifiers, materials; and camera, frames, render settings. Filter by name pattern or type.",
		props: || json!({ "pattern": s("Object names, with * and ?"), "kind": s("mesh, curve, light, camera, armature, empty, drawing ..."), "selected": b("Only the selection"), "details": b("More about each object") }),
		need: &[],
		run: |x, a| {
			let mut p = clean(a);
			if let Some(n) = p.as_object_mut().unwrap().remove("pattern") {
				p["objects"] = json!([n]);
			}
			Ok(data(x.run("scene.query", p)?))
		},
	},
	Tool {
		name: "property_get",
		doc: "Read property paths: objects/Cube/location, materials/Steel/nodes/Metal/inputs/Roughness, scene/render/samples.",
		props: || json!({ "paths": arr("Property paths", json!({ "type": "string" })), "path": s("Instead of paths: only one") }),
		need: &[],
		run: |x, a| {
			let mut m = Map::new();
			let mut l = strings(&a["paths"]);
			l.extend(a["path"].as_str().map(String::from));
			if l.is_empty() {
				bail!("paths is missing");
			}
			for p in l {
				m.insert(p.clone(), x.doc.get_json(&p).unwrap_or_else(|e| json!({ "error": e.to_string() })));
			}
			Ok(data(Json::Object(m)))
		},
	},
	Tool {
		name: "property_describe",
		doc: "What can be read and set below a path: names, types, units, limits, present values. Start with `scene`, `objects/<name>`, `materials/<name>`, `materials/<name>/nodes/<node>/inputs`.",
		props: || json!({ "path": s("Property path") }),
		need: &["path"],
		run: |x, a| {
			let p = a["path"].as_str().context("path")?;
			let l = x.doc.describe(p).map_err(|e| anyhow!("{e}"))?;
			let mut out = String::new();
			for i in l {
				let v = x.doc.get_json(&format!("{p}/{}", r3d_core::reflect::seg(&i.name))).unwrap_or(Json::Null);
				let v = v.to_string();
				out += &format!("{}: {}", i.name, i.kind.name());
				if !matches!(i.kind, PropKind::Struct | PropKind::List | PropKind::Map) || v.len() < 120 {
					out += &format!(" = {}", v.chars().take(160).collect::<String>());
				}
				if !i.unit.is_empty() {
					out += &format!(" [{}]", i.unit);
				}
				if let (Some(a), Some(b)) = (i.min, i.max) {
					out += &format!(" {a}..{b}");
				}
				if i.readonly {
					out += " (read only)";
				}
				if !i.desc.is_empty() {
					out += &format!(" — {}", i.desc);
				}
				out.push('\n');
			}
			Ok(text(if out.is_empty() { format!("{p} = {}", x.doc.get_json(p).map_err(|e| anyhow!("{e}"))?) } else { out }))
		},
	},
	Tool {
		name: "property_set",
		doc: "Set properties as one undo step: {\"objects/Cube/location\": [0, 0, 1], \"objects/Cube/data\": \"meshes/Gear\"}. Datablocks are given by name; null clears a reference.",
		props: || json!({ "values": obj("Path to value") }),
		need: &["values"],
		run: |x, a| {
			let m = a["values"].as_object().context("values: an object of path and value")?;
			x.batch("Set Properties", m.iter().map(|(k, v)| ("prop.set".to_string(), json!({ "path": k, "value": v }))).collect())?;
			Ok(text(format!("{} set", m.len())))
		},
	},
	Tool {
		name: "keyframe",
		doc: "Animate properties: a list of {path, frame, value, interpolation}. Without a value the present one is keyed. interpolation: bezier, linear, constant, monotone, sine, quad, cubic, quart, quint, expo, circ, back, bounce, elastic.",
		props: || json!({ "keys": arr("Keys to set", json!({ "type": "object", "properties": { "path": s("Property path"), "frame": n("Frame"), "value": any("Value at that frame"), "interpolation": s("Way to the next key") }, "required": ["path", "frame"] })), "remove": b("Remove keys at these frames instead") }),
		need: &["keys"],
		run: |x, a| {
			let del = a["remove"].as_bool().unwrap_or(false);
			let l = a["keys"].as_array().context("keys")?;
			let one = |k: &Json| if del { ("anim.delete_key".to_string(), json!({ "paths": [k["path"]], "frame": k["frame"] })) } else {
				let mut p = json!({ "paths": [k["path"]], "frame": k["frame"] });
				for (from, to) in [("value", "value"), ("interpolation", "interp")] {
					if let Some(v) = k.get(from).filter(|v| !v.is_null()) {
						p[to] = v.clone();
					}
				}
				("anim.insert_key".to_string(), p)
			};
			x.batch("Keyframes", l.iter().map(one).collect())?;
			Ok(text(format!("{} keys", l.len())))
		},
	},
	Tool {
		name: "node_graph_edit",
		doc: "Write or change a node graph in one go, as one undo step; returns the graph as it is then, with what is wrong in it. target: materials/Steel, worlds/World, lights/Key, node_groups/Scatter, scene (compositor); a material or group that does not exist is made. nodes: {\"n\": [\"tex_noise\", {\"Scale\": 5}], \"Principled BSDF\": {\"set\": {\"Roughness\": \"@n.Fac\"}}} - name: [kind, {settings and inputs}], \"@node.Socket\" makes a link, a name without a kind changes a node that is there. Kinds and their sockets: command node.catalog, or node.describe {\"kind\": \"tex_noise\"}.",
		props: || json!({ "target": s("Holder of the graph"), "clear": b("Throw everything away first"), "nodes": obj("Nodes to make or change, by name"), "links": arr("Further links: \"Noise.Fac -> Ramp.Fac\"", json!({ "type": "string" })), "unlink": arr("Links to cut: \"Noise.Fac -> Ramp.Fac\"", json!({ "type": "string" })), "set": obj("Inputs and settings: {\"Principled BSDF/Roughness\": 0.3} or {\"Principled BSDF\": {\"Roughness\": 0.3}}"), "remove": arr("Names of nodes to delete", json!({ "type": "string" })), "interface": arr("Sockets of a node group: {name, kind, default, min, max, output}", obj("Socket")), "kind": s("Kind of a group that is made: shader, geometry, compositor") }),
		need: &["target"],
		run: node_graph_edit,
	},
	Tool {
		name: "mesh_read",
		doc: "Vertices, edges, faces and attributes of a mesh as numbers, or only its counts and bounds.",
		props: || json!({ "object": s("Mesh object; empty = the active one"), "what": arr("Of: counts, positions, edges, faces, or attribute names (UVMap, material_index, .select_vert ...). Default: counts", json!({ "type": "string" })), "evaluated": b("After modifiers and animation") }),
		need: &[],
		run: mesh_read,
	},
	Tool {
		name: "mesh_write",
		doc: "Create or replace a mesh from numbers. Existing objects keep their place, modifiers and materials. attributes: {\"UVMap\": {\"domain\": \"corner\", \"data\": [[u, v], ...]}}. For more than some thousand vertices use command mesh.from_arrays with .npy files.",
		props: || json!({ "object": s("Object name; created when it does not exist"), "positions": arr("[x, y, z] each", json!({ "type": "array", "items": { "type": "number" } })), "faces": arr("Vertex numbers of each face, counter-clockwise from outside", json!({ "type": "array", "items": { "type": "integer" } })), "edges": arr("Loose edges", json!({ "type": "array", "items": { "type": "integer" } })), "attributes": obj("Attributes by name"), "smooth": b("Smooth shading") }),
		need: &["object", "positions"],
		run: mesh_write,
	},
	Tool {
		name: "viewport_image",
		doc: "See the scene, quickly, from anywhere. view: front, back, left, right, top, bottom, iso, camera; or azimuth and elevation in degrees. objects: frame these. shading: solid, wire, xray, material, rendered.",
		props: || json!({ "view": s("Named view"), "azimuth": n("Degrees round the scene, 0 = front"), "elevation": n("Degrees above the horizon"), "objects": arr("Frame these objects", json!({ "type": "string" })), "target": arr("Look at this point", json!({ "type": "number" })), "distance": n("Distance to it"), "ortho": b("No perspective"), "shading": s("Default solid"), "samples": n("For rendered (32)"), "frame": n("Default: the present frame"), "width": n("960"), "height": n("540"), "overlays": b("Grid, lights, outlines (yes)") }),
		need: &[],
		run: |x, a| image(x.run("view.picture", clean(a))?),
	},
	Tool {
		name: "render_still",
		doc: "Render the scene camera in final quality and look at the result. Large pictures are written at full size and shown smaller.",
		props: || json!({ "path": s("File to write (png, jpg, webp, exr)"), "frame": n("Default: the present frame"), "width": n("Default: render settings"), "height": n(""), "samples": n("Default: render settings"), "camera": s("Another camera"), "denoise": b("") }),
		need: &[],
		run: |x, a| image(x.run("render.still", clean(a))?),
	},
	Tool {
		name: "render_job",
		doc: "Render a frame range to files in the background. Returns the job number.",
		props: || json!({ "frames": s("1-250, 1,5,9 or 1-250:2; empty = the scene's range"), "output": s("//render/shot_####, a folder, or empty for the setting"), "width": n(""), "height": n(""), "samples": n("") }),
		need: &[],
		run: |x, a| Ok(data(x.run("render.animation", clean(a))?)),
	},
	Tool {
		name: "job_status",
		doc: "Progress of a render job; stop: true ends it.",
		props: || json!({ "job": n("Job number; default the latest"), "stop": b("End the job") }),
		need: &[],
		run: |x, a| {
			let p = a.get("job").map_or(json!({}), |j| json!({ "job": j }));
			if a["stop"].as_bool() == Some(true) {
				x.run("render.stop", p.clone())?;
			}
			Ok(data(x.run("render.status", p)?))
		},
	},
	Tool {
		name: "undo",
		doc: "Take back the last steps, or with redo: true bring them back. steps: how many (1). Returns the history.",
		props: || json!({ "steps": n("1"), "redo": b("Forward instead") }),
		need: &[],
		run: |x, a| {
			let mut l = Vec::new();
			for _ in 0..a["steps"].as_u64().unwrap_or(1).clamp(1, 200) {
				match if a["redo"].as_bool() == Some(true) { x.redo() } else { x.undo() } {
					Some(s) => l.push(s),
					None => break,
				}
			}
			let (u, r) = x.history();
			Ok(data(json!({ "done": l, "undo": u.iter().rev().take(12).collect::<Vec<_>>(), "redo": r.iter().take(12).collect::<Vec<_>>() })))
		},
	},
	Tool {
		name: "file",
		doc: "new (empty; with options {\"empty\": false} a cube, a camera and a light), open, save, import or export. The ending tells the format: .r3d projects; import and export take .glb, .gltf, .obj, .fbx, .stl, .ply, .usd, .svg, .blend (import) as far as the build has them.",
		props: || json!({ "action": s("new | open | save | import | export"), "path": s("File"), "options": obj("Further parameters of the command") }),
		need: &["action"],
		run: |x, a| {
			let act = a["action"].as_str().unwrap_or("");
			let mut p = a["options"].as_object().cloned().unwrap_or_default();
			if let Some(f) = a["path"].as_str() {
				p.insert("path".into(), f.into());
			}
			let id = match act {
				"new" => {
					// a program knows what it wants to put there
					p.entry("empty").or_insert(true.into());
					"file.new".into()
				}
				"open" | "save" | "import" | "export" => format!("file.{act}"),
				_ => bail!("action: new, open, save, import or export"),
			};
			Ok(data(x.run(&id, Json::Object(p))?))
		},
	},
	Tool {
		name: "script_run",
		doc: "Run a small program of commands with variables, loops and conditions where one batch is not enough: lines of `let x = expr`, `id {json with ${expr}}`, `for i in 0..10`, `if expr`, `end`. Expressions know sin, cos, pi, random(seed) and earlier variables. One undo step.",
		props: || json!({ "script": s("The program") }),
		need: &["script"],
		run: |x, a| script(x, a["script"].as_str().context("script")?),
	},
];

pub fn list() -> Vec<Json> {
	TOOLS.iter().map(|t| json!({ "name": t.name, "description": t.doc, "inputSchema": { "type": "object", "properties": (t.props)(), "required": t.need } })).collect()
}
pub fn call(s: &mut Session, name: &str, args: Json) -> Result<Vec<Json>> {
	let t = TOOLS.iter().find(|t| t.name == name).ok_or_else(|| anyhow!("no tool '{name}'"))?;
	for k in t.need {
		if args.get(k).is_none_or(|v| v.is_null()) {
			bail!("{name}: '{k}' is missing");
		}
	}
	let known = (t.props)();
	if let Some(k) = args.as_object().into_iter().flatten().map(|x| x.0).find(|k| known.get(k.as_str()).is_none()) {
		bail!("{name} has no parameter '{k}'; it takes {}", known.as_object().unwrap().keys().cloned().collect::<Vec<_>>().join(", "));
	}
	let was = std::mem::replace(&mut s.agent, true);
	let r = (t.run)(s, &args);
	s.agent = was;
	r
}

/// Agents like to send null for "not given".
fn clean(a: &Json) -> Json {
	Json::Object(a.as_object().map(|m| m.iter().filter(|(_, v)| !v.is_null()).map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default())
}
fn strings(v: &Json) -> Vec<String> {
	match v {
		Json::String(s) => vec![s.clone()],
		Json::Array(l) => l.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
		_ => Vec::new(),
	}
}
/// Put results of earlier commands where `$n` or `$n/field` stands.
fn fill(v: Json, done: &[Json]) -> Result<Json> {
	Ok(match v {
		Json::String(s) if s.starts_with('$') && s[1..].starts_with(|c: char| c.is_ascii_digit()) => {
			let (i, rest) = s[1..].split_once('/').unwrap_or((&s[1..], ""));
			let i: usize = i.parse().with_context(|| s.clone())?;
			let r = done.get(i).with_context(|| format!("{s}: there is no result {i} yet"))?;
			if rest.is_empty() { r.clone() } else { r.pointer(&format!("/{rest}")).cloned().with_context(|| format!("{s}: the result is {r}"))? }
		}
		Json::Array(l) => Json::Array(l.into_iter().map(|x| fill(x, done)).collect::<Result<_>>()?),
		Json::Object(m) => Json::Object(m.into_iter().map(|(k, x)| Ok((k, fill(x, done)?))).collect::<Result<_>>()?),
		v => v,
	})
}
/// A picture file as something the agent sees.
fn image(r: Json) -> Result<Vec<Json>> {
	let mut out = data(r.clone());
	let Some(p) = r["path"].as_str() else { return Ok(out) };
	let Ok(img) = image::open(p) else { return Ok(out) };
	let small = if img.width().max(img.height()) > 1280 { img.thumbnail(1280, 1280) } else { img };
	let mut b = std::io::Cursor::new(Vec::new());
	small.to_rgb8().write_to(&mut b, image::ImageFormat::Png)?;
	out.insert(0, json!({ "type": "image", "mimeType": "image/png", "data": base64::engine::general_purpose::STANDARD.encode(b.into_inner()) }));
	Ok(out)
}

fn attr_json(a: &AttrData) -> Json {
	match a {
		AttrData::Bool(b) => json!(b.iter().map(|x| *x != 0).collect::<Vec<_>>()),
		AttrData::I32(b) => json!(b[..]),
		AttrData::F32(b) => json!(b[..]),
		AttrData::Vec2(b) => json!(b.iter().map(|v| v.to_array()).collect::<Vec<_>>()),
		AttrData::Vec3(b) => json!(b.iter().map(|v| v.to_array()).collect::<Vec<_>>()),
		AttrData::Vec4(b) => json!(b.iter().map(|v| v.to_array()).collect::<Vec<_>>()),
	}
}
fn node_graph_edit(x: &mut Session, a: &Json) -> Result<Vec<Json>> {
	let tree = a["target"].as_str().context("target")?;
	let full = |k: &str| a.get(k).is_some_and(|v| v.as_array().is_some_and(|l| !l.is_empty()) || v.as_object().is_some_and(|l| !l.is_empty()));
	let clear = a["clear"].as_bool().unwrap_or(false);
	let mut l: Vec<(String, Json)> = Vec::new();
	if full("remove") {
		l.push(("node.delete".into(), json!({ "tree": tree, "nodes": a["remove"] })));
	}
	if full("unlink") {
		l.push(("node.unlink".into(), json!({ "tree": tree, "links": a["unlink"] })));
	}
	if clear || full("nodes") || full("links") || full("interface") {
		l.push(("node.build".into(), json!({ "tree": tree, "clear": clear, "nodes": a["nodes"], "links": a["links"], "interface": a["interface"], "kind": a["kind"].as_str().unwrap_or("") })));
	}
	if full("set") {
		let mut m = Map::new();
		for (k, v) in a["set"].as_object().context("set: an object of node/input and value")? {
			// `Metal/Roughness` and `Metal/inputs/Roughness` as in property paths, or an object per node
			let (n, v) = match k.split_once('/') {
				Some((n, i)) => (n, json!({ i.trim_start_matches("inputs/").trim_start_matches("params/"): v })),
				None => (k.as_str(), v.clone()),
			};
			let to = m.entry(n).or_insert(json!({})).as_object_mut().unwrap();
			to.extend(v.as_object().with_context(|| format!("set/{k}: inputs and values, or write {k}/<input>"))?.clone());
		}
		l.push(("node.set".into(), json!({ "tree": tree, "nodes": m })));
	}
	if !l.is_empty() {
		x.batch("Edit Nodes", l)?;
	}
	Ok(data(x.run("node.describe", json!({ "tree": tree }))?))
}
fn mesh_read(x: &mut Session, a: &Json) -> Result<Vec<Json>> {
	let m = crate::arrays::mesh_of(x, a["object"].as_str().unwrap_or(""), a["evaluated"].as_bool() == Some(true))?;
	let mut out = Map::new();
	let what = strings(&a["what"]);
	for w in if what.is_empty() { vec!["counts".into()] } else { what } {
		let v = match w.as_str() {
			"counts" => {
				let (lo, hi) = m.bounds().unwrap_or_default();
				json!({ "vertices": m.verts(), "edges": m.edges.len(), "faces": m.faces(), "triangles": m.triangles(), "min": lo.to_array(), "max": hi.to_array(), "attributes": m.attrs.iter().map(|(k, a)| format!("{k} ({})", format!("{:?}", a.domain).to_lowercase())).collect::<Vec<_>>() })
			}
			"positions" => json!(m.positions.iter().map(|p| p.to_array()).collect::<Vec<_>>()),
			"edges" => json!(m.edges[..]),
			"faces" => json!((0..m.faces()).map(|f| m.face_verts(f).to_vec()).collect::<Vec<_>>()),
			n => attr_json(&m.attrs.get(n).with_context(|| format!("no attribute '{n}'; besides counts, positions, edges and faces there are {}", m.attrs.keys().cloned().collect::<Vec<_>>().join(", ")))?.data),
		};
		out.insert(w, v);
	}
	Ok(data(Json::Object(out)))
}
fn mesh_write(x: &mut Session, a: &Json) -> Result<Vec<Json>> {
	x.run("mesh.from_data", clean(a)).map(data)
}
mod script_impl {
	use super::*;
	use r3d_anim::expr;
	use std::collections::BTreeMap;

	enum Line<'a> {
		Let(&'a str, &'a str),
		For(&'a str, &'a str, &'a str),
		If(&'a str),
		Else,
		End,
		Run(&'a str, String),
	}
	/// `id {json}`, control words, comments with `#`. JSON may span lines until its brackets close.
	fn parse(src: &str) -> Result<Vec<(usize, Line<'_>)>> {
		let mut out = Vec::new();
		let mut lines = src.lines().enumerate();
		while let Some((k, l)) = lines.next() {
			let t = l.trim();
			if t.is_empty() || t.starts_with('#') || t.starts_with("//") {
				continue;
			}
			let (w, rest) = t.split_once(char::is_whitespace).unwrap_or((t, ""));
			let rest = rest.trim();
			let e = || anyhow!("line {}: {t}", k + 1);
			out.push((
				k + 1,
				match w {
					"let" => {
						let (n, v) = rest.split_once('=').ok_or_else(e)?;
						Line::Let(n.trim(), v.trim())
					}
					"for" => {
						let (n, r) = rest.split_once(" in ").ok_or_else(e)?;
						let (a, b) = r.split_once("..").ok_or_else(e)?;
						Line::For(n.trim(), a.trim(), b.trim())
					}
					"if" => Line::If(rest),
					"else" => Line::Else,
					"end" => Line::End,
					id => {
						let mut p = rest.to_string();
						while p.matches(['{', '[']).count() > p.matches(['}', ']']).count() {
							let Some((_, more)) = lines.next() else { bail!("line {}: brackets are not closed", k + 1) };
							p.push_str(more);
						}
						Line::Run(id, p)
					}
				},
			));
		}
		Ok(out)
	}
	struct Vm<'a> {
		x: &'a mut Session,
		vars: BTreeMap<String, f64>,
		results: Vec<Json>,
		steps: usize,
	}
	impl Vm<'_> {
		fn eval(&self, e: &str) -> Result<f64> {
			expr::eval(e, &|n: &str| self.vars.get(n).copied()).map_err(|m| anyhow!("{e}: {m}"))
		}
		/// `${...}` becomes a number.
		fn text(&self, s: &str) -> Result<String> {
			let mut out = String::new();
			let mut rest = s;
			while let Some(i) = rest.find("${") {
				let j = rest[i..].find('}').context("${ without }")? + i;
				out += &rest[..i];
				let v = self.eval(&rest[i + 2..j])?;
				// whole numbers serve as names and counts
				out += &if v.fract() == 0.0 && v.abs() < 1e15 { (v as i64).to_string() } else { json!(v).to_string() };
				rest = &rest[j + 1..];
			}
			Ok(out + rest)
		}
		fn block(&mut self, l: &[(usize, Line)], mut i: usize, on: bool) -> Result<usize> {
			while i < l.len() {
				self.steps += 1;
				if self.steps > 200_000 {
					bail!("the script does not come to an end");
				}
				let at = |e: anyhow::Error| e.context(format!("line {}", l[i].0));
				match &l[i].1 {
					Line::End | Line::Else => return Ok(i),
					Line::Let(n, e) => {
						if on {
							let v = self.eval(e).map_err(at)?;
							self.vars.insert(n.to_string(), v);
						}
						i += 1;
					}
					Line::For(n, a, b) => {
						let (a, b) = if on { (self.eval(a).map_err(at)?, self.eval(b).map_err(at)?) } else { (0.0, 0.0) };
						let mut k = a;
						let mut end = if k < b { 0 } else { self.block(l, i + 1, false)? };
						while k < b {
							self.vars.insert(n.to_string(), k);
							end = self.block(l, i + 1, true)?;
							k += 1.0;
						}
						i = end + 1;
					}
					Line::If(e) => {
						let yes = on && self.eval(e).map_err(at)? != 0.0;
						let mut e = self.block(l, i + 1, yes)?;
						if matches!(l.get(e), Some((_, Line::Else))) {
							e = self.block(l, e + 1, on && !yes)?;
						}
						i = e + 1;
					}
					Line::Run(id, p) => {
						if on {
							let p = self.text(p).map_err(at)?;
							let p: Json = if p.is_empty() { json!({}) } else { serde_json::from_str(&p).with_context(|| format!("line {}: {p}", l[i].0))? };
							let r = self.x.run(id, p).map_err(at)?;
							self.results.push(r);
						}
						i += 1;
					}
				}
			}
			Ok(i)
		}
	}
	pub fn script(x: &mut Session, src: &str) -> Result<Vec<Json>> {
		let l = parse(src)?;
		let before = x.snapshot();
		let steps = x.history().0.len();
		let mut vm = Vm { x, vars: BTreeMap::new(), results: Vec::new(), steps: 0 };
		let r = vm.block(&l, 0, true);
		let results = vm.results;
		if let Err(e) = r {
			x.rewind(steps, before);
			return Err(e.context("nothing was changed"));
		}
		x.merge(steps, "Script", before);
		let n = results.len();
		Ok(data(json!({ "commands": n, "last": results.last() })))
	}
}
pub use script_impl::script;
