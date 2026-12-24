//! The add-ons that come with the program, used from the command line and by an agent on the real program.
use serde_json::{Value as Json, json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn python() -> bool {
	let there = [("py", vec!["-3"]), ("python3", vec![]), ("python", vec![])].into_iter().any(|(p, a)| Command::new(p).args(a).args(["-c", "import sys; sys.exit(sys.version_info < (3, 9))"]).output().is_ok_and(|o| o.status.success()));
	if !there {
		eprintln!("SKIPPED: this test needs Python 3.9 or newer, and none was found");
	}
	there
}
fn folder(n: &str) -> PathBuf {
	let d = std::env::temp_dir().join(format!("r3d-addons-app-{n}-{}", std::process::id()));
	let _ = std::fs::remove_dir_all(&d);
	std::fs::create_dir_all(&d).unwrap();
	d
}
/// What the program writes, and whether it went well.
fn r3d(dir: &Path, a: &[&str]) -> (String, bool) {
	let o = Command::new(env!("CARGO_BIN_EXE_r3d")).args(a).env("R3D_DATA", dir).output().unwrap();
	(format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)), o.status.success())
}
fn good(dir: &Path, a: &[&str]) -> String {
	let (t, ok) = r3d(dir, a);
	assert!(ok, "{a:?}: {t}");
	t
}

#[test]
fn the_command_line_has_them() {
	if !python() {
		return;
	}
	let d = folder("cli");
	let l: Json = serde_json::from_str(&good(&d, &["run", "addon.list"])).unwrap();
	let names: Vec<&str> = l["addons"].as_array().unwrap().iter().map(|a| a["name"].as_str().unwrap()).collect();
	assert_eq!(names, ["gear", "rename_many", "scatter"], "{l}");
	assert!(!r3d(&d, &["run", "gear.add"]).1);
	good(&d, &["run", "addon.enable", "{\"name\": \"gear\"}"]);
	let how = good(&d, &["commands", "gear.add"]);
	assert!(how.contains("Add a gear with involute teeth") && how.contains("slope of the flanks"), "{how}");
	let file = d.join("a.r3d").to_string_lossy().into_owned();
	let r: Json = serde_json::from_str(&good(&d, &["run", "gear.add", "{\"teeth\": 14, \"helix\": 0.3}", "--save", &file])).unwrap();
	assert_eq!(r["object"], "Gear");
	let r: Json = serde_json::from_str(&good(&d, &["run", "gear.mate", "{\"teeth\": 7}", "--open", &file, "--save", &file])).unwrap();
	assert_eq!((&r["object"], &r["ratio"]), (&json!("Gear Mate"), &json!(2.0)));
	let q: Json = serde_json::from_str(&good(&d, &["run", "scene.query", "{\"details\": true}", "--open", &file])).unwrap();
	assert_eq!(q["count"], 2, "{q}");
	let (t, ok) = r3d(&d, &["run", "gear.add", "{\"teeth\": 2}"]);
	assert!(!ok && t.contains("teeth: 2 is not at least 5"), "{t}");
	// one that is on and does not work says why its commands are missing
	std::fs::create_dir_all(d.join("addons")).unwrap();
	std::fs::write(d.join("addons/bad.py"), "import r3d\nr3d.nothing\n").unwrap();
	assert!(!r3d(&d, &["run", "addon.enable", "{\"name\": \"bad\"}"]).1);
	let (t, ok) = r3d(&d, &["run", "bad.go"]);
	assert!(!ok && t.contains("add-on bad: bad.py:2: ") && t.contains("no command 'bad.go'"), "{t}");
	std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn an_agent_uses_and_writes_them() {
	if !python() {
		return;
	}
	let d = folder("mcp");
	let mut p = Command::new(env!("CARGO_BIN_EXE_r3d")).arg("mcp").env("R3D_DATA", &d).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
	let (mut to, mut from, mut n) = (p.stdin.take().unwrap(), BufReader::new(p.stdout.take().unwrap()), 0);
	let mut tool = |name: &str, a: Json| -> (Json, bool) {
		n += 1;
		writeln!(to, "{}", json!({ "jsonrpc": "2.0", "id": n, "method": "tools/call", "params": { "name": name, "arguments": a } })).unwrap();
		let mut l = String::new();
		from.read_line(&mut l).unwrap();
		let r: Json = serde_json::from_str(&l).unwrap_or_else(|e| panic!("{e}: {l}"));
		assert_eq!(r["id"], n, "every line is an answer");
		let t = r["result"]["content"][0]["text"].as_str().unwrap_or("null");
		(serde_json::from_str(t).unwrap_or_else(|_| t.into()), r["result"]["isError"] != json!(true))
	};
	let mut run = |id: &str, a: Json| {
		let (r, ok) = tool("command_run", json!({ "id": id, "params": a }));
		assert!(ok, "{id}: {r}");
		r
	};
	for a in ["scatter", "rename_many"] {
		run("addon.enable", json!({ "name": a }));
	}
	// copies on a sphere stand on its surface and look away from it
	run("object.add_mesh", json!({ "kind": "uv_sphere", "name": "Ball", "radius": 2.0 }));
	run("object.add_empty", json!({ "name": "Tree" }));
	run("object.select", json!({ "objects": ["Ball"] }));
	let r = run("scatter.selection", json!({ "what": "Tree", "count": 30, "seed": 3 }));
	assert_eq!(r["objects"], 30);
	let q = run("scene.query", json!({}));
	let l: Vec<&Json> = q["objects"].as_array().unwrap().iter().filter(|o| o["name"].as_str().unwrap().starts_with("Tree.")).collect();
	assert_eq!(l.len(), 30, "{q}");
	for o in &l {
		let r = o["location"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap().powi(2)).sum::<f64>().sqrt();
		assert!((1.9..2.01).contains(&r), "{o}");
	}
	assert_eq!(run("edit.undo", json!({}))["undone"], "Scatter on Selection");
	assert_eq!(run("scene.query", json!({}))["count"], 2);
	// names
	run("object.select", json!({ "objects": ["Ball", "Tree"] }));
	assert_eq!(run("rename.selection", json!({ "find": "e+", "expression": true, "replace": "u", "prefix": "My " })), json!({ "objects": ["My Ball", "My Tru"] }));
	// one of its own, found by words, that prints: nothing gets between the answers
	let f = d.join("addons/agent.py");
	std::fs::create_dir_all(f.parent().unwrap()).unwrap();
	std::fs::write(&f, "import os, sys, r3d\n@r3d.command('agent.sum', label='Add Up')\ndef s(app, a: int, b: int = 2):\n    'Add two numbers.'\n    print('adding'); os.write(1, b'raw words\\n'); print('to stderr', file=sys.stderr)\n    return a + b\n").unwrap();
	run("addon.enable", json!({ "name": "agent" }));
	assert_eq!(run("agent.sum", json!({ "a": 5 })), 7);
	assert_eq!(run("addon.log", json!({})), json!(["adding", "to stderr"]));
	assert!(tool("command_list", json!({ "query": "add two numbers" })).0.to_string().contains("agent.sum"));
	let (e, ok) = tool("command_run", json!({ "id": "agent.sum", "params": {} }));
	assert!(!ok && e.as_str().unwrap().contains("agent.sum needs 'a'"), "{e}");
	let (r, ok) = tool("command_batch", json!({ "commands": [{ "id": "agent.sum", "params": { "a": 1 } }, { "id": "agent.sum", "params": { "a": "$0" } }] }));
	assert!(ok && r == json!([3, 5]), "{r}");
	// the one agents learn from
	let guide = include_str!("../../../skills/r3d/SKILL.md");
	let text = guide.split("```python").nth(1).and_then(|t| t.split("```").next()).unwrap();
	std::fs::write(d.join("addons/fence.py"), text).unwrap();
	let mut run = |id: &str, a: Json| {
		let (r, ok) = tool("command_run", json!({ "id": id, "params": a }));
		assert!(ok, "{id}: {r}");
		r
	};
	let r = run("addon.enable", json!({ "name": "fence" }));
	assert_eq!((&r["panels"], &r["events"]), (&json!(["Fence"]), &json!(["save"])));
	run("fence.posts", json!({ "count": 3, "paint": "Wood" }));
	run("file.save", json!({ "path": d.join("f.r3d") }));
	assert!(run("addon.log", json!({})).to_string().contains("written"));
	drop(to);
	p.wait().unwrap();
	std::fs::remove_dir_all(&d).unwrap();
}
