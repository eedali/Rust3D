//! Tools for agents: a Model Context Protocol server over standard input and output, and the same requests over a local
//! socket for steering an open window.
mod arrays;
mod bridge;
mod tools;

use anyhow::{Context, Result};
pub use arrays::register;
pub use bridge::{Bridge, Pending, client, ports};
use r3d_core::Session;
use serde_json::{Value as Json, json};
use std::io::{BufRead, Write};
pub use tools::{call, list};

const GUIDE: &str = "\
Rust3D is a 3D and 2D studio: modelling, animation, shading, rendering. Everything a person can do in its window is a command.
Find commands with command_list (query words) and read their parameters with command_describe; run them with command_run, or
many at once with command_batch (one undo step, all or nothing). Every setting has a property path such as
objects/Cube/location, materials/Steel/nodes/Metal/inputs/Roughness, scene/render/samples: read with property_get, look
around with property_describe, change with property_set, animate with keyframe. scene_query shows what is there.
Look at your work often: viewport_image is quick, render_still is the final quality. Units are scene units, angles in
properties are radians (command parameters say when they are degrees), Z is up, frames start at 1.";

/// Answer one request. None for notifications.
pub fn answer(s: &mut Session, q: &Json) -> Option<Json> {
	let id = q.get("id").cloned()?;
	let p = q.get("params").cloned().unwrap_or(json!({}));
	let ok = |r: Json| Some(json!({ "jsonrpc": "2.0", "id": id, "result": r }));
	let bad = |code: i32, m: String| Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": m } }));
	match q["method"].as_str().unwrap_or("") {
		"initialize" => ok(json!({
			"protocolVersion": p["protocolVersion"].as_str().unwrap_or("2025-06-18"),
			"capabilities": { "tools": {} },
			"serverInfo": { "name": "rust3d", "title": r3d_core::APP_NAME, "version": r3d_core::VERSION },
			"instructions": GUIDE,
		})),
		"ping" => ok(json!({})),
		"tools/list" => ok(json!({ "tools": list() })),
		"tools/call" => {
			let name = p["name"].as_str().unwrap_or("").to_string();
			let args = p.get("arguments").cloned().unwrap_or(json!({}));
			match call(s, &name, args) {
				Ok(content) => ok(json!({ "content": content, "isError": false })),
				Err(e) => ok(json!({ "content": [{ "type": "text", "text": format!("{e:#}") }], "isError": true })),
			}
		}
		// plain access for scripts: {"method":"run","params":{"id":"object.delete","params":{}}}
		"run" => match s.run(p["id"].as_str().unwrap_or(""), p.get("params").cloned().unwrap_or(json!({}))) {
			Ok(v) => ok(v),
			Err(e) => bad(-32000, format!("{e:#}")),
		},
		"resources/list" => ok(json!({ "resources": [] })),
		"prompts/list" => ok(json!({ "prompts": [] })),
		m => bad(-32601, format!("no method {m}")),
	}
}

/// Serve this session on standard input and output until the other side closes.
pub fn serve(s: &mut Session) -> Result<()> {
	lines(|q| answer(s, q))
}
/// Pass everything on to the window that is open.
pub fn serve_bridge(port: Option<u16>) -> Result<()> {
	let mut c = client(port)?;
	lines(|q| match c.ask(q) {
		Ok(a) => a,
		Err(e) => q.get("id").map(|id| json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32001, "message": format!("the window does not answer: {e:#}") } })),
	})
}
fn lines(mut f: impl FnMut(&Json) -> Option<Json>) -> Result<()> {
	let input = std::io::stdin().lock();
	let mut out = std::io::stdout().lock();
	for l in input.lines() {
		let l = l.context("standard input")?;
		if l.trim().is_empty() {
			continue;
		}
		let a = match serde_json::from_str::<Json>(&l) {
			Ok(q) => f(&q),
			Err(e) => Some(json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e.to_string() } })),
		};
		if let Some(a) = a {
			writeln!(out, "{a}")?;
			out.flush()?;
		}
	}
	Ok(())
}
