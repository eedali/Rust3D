//! An agent that knows nothing but the tools makes a thing from start to end: model, coordinates, material, bones,
//! movement, picture, file for a game engine.
use serde_json::{Value as Json, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

struct Agent {
	p: Child,
	to: ChildStdin,
	from: BufReader<ChildStdout>,
	n: u32,
	used: std::collections::BTreeSet<String>,
}
impl Agent {
	fn new() -> Agent {
		let mut p = Command::new(env!("CARGO_BIN_EXE_r3d")).arg("mcp").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
		let (to, from) = (p.stdin.take().unwrap(), BufReader::new(p.stdout.take().unwrap()));
		Agent { p, to, from, n: 0, used: Default::default() }
	}
	fn ask(&mut self, method: &str, params: Json) -> Json {
		self.n += 1;
		writeln!(self.to, "{}", json!({ "jsonrpc": "2.0", "id": self.n, "method": method, "params": params })).unwrap();
		self.to.flush().unwrap();
		let mut l = String::new();
		self.from.read_line(&mut l).unwrap();
		let r: Json = serde_json::from_str(&l).unwrap_or_else(|e| panic!("{e}: {l}"));
		assert_eq!(r["id"], self.n);
		r["result"].clone()
	}
	/// What the tool gives back, and whether it went well.
	fn tried(&mut self, tool: &str, arguments: Json) -> (Json, bool) {
		self.used.insert(tool.into());
		let r = self.ask("tools/call", json!({ "name": tool, "arguments": arguments }));
		(r["content"].clone(), r["isError"] != json!(true))
	}
	fn call(&mut self, tool: &str, arguments: Json) -> Json {
		let (c, good) = self.tried(tool, arguments);
		assert!(good, "{tool}: {c}");
		let text = c.as_array().unwrap().iter().find(|c| c["type"] == "text").map(|c| c["text"].as_str().unwrap()).unwrap_or("null");
		serde_json::from_str(text).unwrap_or_else(|_| text.into())
	}
	fn run(&mut self, id: &str, params: Json) -> Json {
		self.call("command_run", json!({ "id": id, "params": params }))
	}
}
impl Drop for Agent {
	fn drop(&mut self) {
		let _ = self.p.kill();
		let _ = self.p.wait();
	}
}

#[test]
fn an_agent_makes_a_thing_from_start_to_end() {
	let dir = std::env::temp_dir().join(format!("r3d-agent-{}", std::process::id()));
	std::fs::create_dir_all(&dir).unwrap();
	let file = |n: &str| dir.join(n).to_string_lossy().replace('\\', "/");
	let mut a = Agent::new();

	// it learns from the program alone how it works
	let hello = a.ask("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } }));
	assert!(hello["instructions"].as_str().unwrap().contains("command_list"));
	let tools = a.ask("tools/list", json!({}));
	for t in tools["tools"].as_array().unwrap() {
		assert!(t["description"].as_str().unwrap().len() > 20 && t["inputSchema"]["type"] == "object", "{t}");
	}
	let found = a.call("command_list", json!({ "query": "extrude" }));
	assert!(found.to_string().contains("mesh.extrude"), "{found}");
	let how = a.call("command_describe", json!({ "ids": ["mesh.extrude"] }));
	assert!(how.to_string().contains("offset"), "{how}");

	// model: a post with a head
	a.run("object.add_mesh", json!({ "kind": "cube", "name": "Post", "size": 1.0 }));
	a.call("property_set", json!({ "values": { "objects/Post/scale": [0.4, 0.4, 2.0], "objects/Post/location": [0, 0, 1] } }));
	a.run("object.apply_transform", json!({}));
	let m = a.call("mesh_read", json!({ "object": "Post", "what": ["counts", "positions", "faces"] }));
	assert_eq!(m["counts"]["vertices"], 8, "{m}");
	let top = m["faces"].as_array().unwrap().iter().position(|f| f.as_array().unwrap().iter().all(|v| m["positions"][v.as_u64().unwrap() as usize][2].as_f64().unwrap() > 1.9)).expect("a face on top");
	a.call(
		"command_batch",
		json!({ "commands": [
			{ "id": "mode.set", "params": { "mode": "edit" } },
			{ "id": "mesh.select", "params": { "faces": [top] } },
			{ "id": "mesh.extrude", "params": { "offset": 0.1 } },
			{ "id": "mesh.inset", "params": { "thickness": -0.15 } },
			{ "id": "mesh.extrude", "params": { "offset": 0.3 } },
			{ "id": "mode.set", "params": { "mode": "object" } },
			{ "id": "modifier.add", "params": { "object": "Post", "kind": "bevel" } },
			{ "id": "uv.smart_project", "params": { "objects": ["Post"] } },
		] }),
	);
	let m = a.call("mesh_read", json!({ "object": "Post", "what": ["counts", "UVMap"] }));
	assert!(m["counts"]["vertices"].as_u64().unwrap() > 16, "{m}");
	assert!(!m["UVMap"].is_null(), "{}", m.as_object().unwrap().keys().cloned().collect::<Vec<_>>().join(" "));

	// what goes wrong says so and changes nothing
	let before = a.call("scene_query", json!({}));
	let (why, good) = a.tried("command_batch", json!({ "commands": [{ "id": "object.add_mesh", "params": { "kind": "cube", "name": "Never" } }, { "id": "mesh.no_such_thing", "params": {} }] }));
	assert!(!good && why.to_string().contains("no_such_thing"), "{why}");
	assert_eq!(a.call("scene_query", json!({})), before);

	// material
	a.run("material.assign", json!({ "material": "Paint", "objects": ["Post"] }));
	a.call("node_graph_edit", json!({ "target": "materials/Paint", "nodes": { "Spots": ["tex_noise", { "Scale": 6 }], "Principled BSDF": { "set": { "Roughness": "@Spots.Fac" } } }, "set": { "Principled BSDF/Base Color": [0.8, 0.1, 0.05] } }));
	let r = a.call("property_get", json!({ "path": "materials/Paint/nodes/Principled BSDF/inputs/Base Color" })).to_string();
	assert!(r.contains("0.8"), "{r}");
	let (why, good) = a.tried("node_graph_edit", json!({ "target": "materials/Paint", "add": [] }));
	assert!(!good && why.to_string().contains("nodes"), "{why}");

	// bones, weights, movement
	a.run("armature.create", json!({ "name": "Rig", "bones": [{ "name": "Low", "head": [0, 0, 0], "tail": [0, 0, 1.2] }, { "name": "High", "parent": "Low", "tail": [0, 0, 2.4] }] }));
	a.run("armature.bind", json!({ "meshes": ["Post"], "armature": "Rig" }));
	a.call("keyframe", json!({ "keys": [
		{ "path": "objects/Rig/pose/High/rotation_euler/0", "frame": 1, "value": 0.0 },
		{ "path": "objects/Rig/pose/High/rotation_euler/0", "frame": 20, "value": 0.9 },
	] }));
	a.call("keyframe", json!({ "keys": [{ "path": "objects/Rig/location/0", "frame": 7, "value": 3.0 }] }));
	a.call("keyframe", json!({ "keys": [{ "path": "objects/Rig/location/0", "frame": 7 }], "remove": true }));
	a.call("property_set", json!({ "values": { "scene/frame_end": 20, "scene/frame": 20 } }));

	// light, camera, look at it
	a.run("object.add_light", json!({ "kind": "area", "location": [3, -4, 5], "look_at": [0, 0, 1], "size": [2, 2], "power": 600 }));
	a.run("object.add_camera", json!({ "location": [4, -5, 3], "look_at": [0, 0, 1.2], "lens": 40 }));
	let (seen, good) = a.tried("viewport_image", json!({ "width": 160, "height": 120 }));
	assert!(good && seen.as_array().unwrap().iter().any(|c| c["type"] == "image" && c["data"].as_str().unwrap().len() > 500), "no picture");
	a.call("render_still", json!({ "path": file("post.png"), "width": 128, "height": 96, "samples": 16 }));
	let p = image::open(dir.join("post.png")).unwrap().to_rgb8();
	assert_eq!(p.dimensions(), (128, 96));
	assert!(p.pixels().filter(|p| p[0] as i32 > p[1] as i32 + 40).count() > 100, "the red post is not in the picture");

	// a film in the background
	let j = a.call("render_job", json!({ "frames": "1,10", "output": file("film/"), "width": 64, "height": 48, "samples": 2 }));
	for _ in 0..600 {
		let s = a.call("job_status", json!({ "job": j["job"] }));
		if s["finished"] == true || s["state"] == "done" || s["running"] == false {
			break;
		}
		std::thread::sleep(std::time::Duration::from_millis(50));
	}
	assert_eq!(std::fs::read_dir(dir.join("film")).unwrap().count(), 2);

	// numbers, a little program, and back again
	a.call("mesh_write", json!({ "object": "Sail", "positions": [[0, 0, 0], [1, 0, 0], [0, 0, 1]], "faces": [[0, 1, 2]] }));
	a.call("script_run", json!({ "script": "for i in 0..3\n  object.add_mesh {\"kind\": \"uv_sphere\", \"name\": \"Bead\", \"radius\": 0.1, \"location\": [${i * 0.5}, 0, 3]}\nend" }));
	let about = a.call("property_describe", json!({ "path": "objects/Sail" })).to_string();
	assert!(about.contains("location"), "{about}");
	assert!(a.call("scene_query", json!({ "pattern": "Bead*" })).to_string().contains("Bead.002"));
	a.call("undo", json!({ "steps": 2 }));
	assert!(!a.call("scene_query", json!({})).to_string().contains("Sail"));

	// for a game engine, and back
	a.run("file.export", json!({ "path": file("post.glb") }));
	a.call("file", json!({ "action": "save", "path": file("post.r3d") }));
	a.call("file", json!({ "action": "new" }));
	a.run("file.import", json!({ "path": file("post.glb") }));
	let back = a.call("scene_query", json!({})).to_string();
	assert!(back.contains("Post") && back.contains("Rig"), "{back}");
	a.call("file", json!({ "action": "open", "path": file("post.r3d") }));
	assert!(a.call("scene_query", json!({ "pattern": "Post", "details": true })).to_string().contains("Paint"));
	let all: std::collections::BTreeSet<String> = tools["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
	assert_eq!(a.used, all, "every tool has to be tried here");
	drop(a);
	let _ = std::fs::remove_dir_all(dir);
}
