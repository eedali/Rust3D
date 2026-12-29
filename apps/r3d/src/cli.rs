//! The program without its window.
use anyhow::{Context, Result, bail};
use crate::args::Args;
use r3d_core::{Registry, Session};
use r3d_render::{Event, studio};
use serde_json::{Value as Json, json};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// Every command of every part of the program.
pub fn registry() -> Arc<Registry> {
	r3d_nodes::init();
	r3d_geonodes::init();
	r3d_geom::init();
	r3d_rig::init();
	r3d_paint::init();
	r3d_2d::init();
	r3d_io::init();
	r3d_sim::init();
	r3d_comp::init();
	r3d_comp::comp::attach();
	r3d_comp::seq::render::attach();
	let mut r = Registry::default();
	r3d_core::commands::register(&mut r);
	r3d_render::register(&mut r);
	r3d_mcp::register(&mut r);
	r3d_addon::register(&mut r);
	r3d_geom::register(&mut r);
	r3d_rig::register(&mut r);
	r3d_paint::register(&mut r);
	r3d_2d::register(&mut r);
	r3d_sim::register(&mut r);
	r3d_comp::register(&mut r);
	r3d_track::register(&mut r);
	r3d_nodes::register(&mut r);
	r3d_geonodes::register(&mut r);
	r3d_io::register(&mut r);
	Arc::new(r)
}

/// An empty project with everything the program can do, add-ons too.
fn session() -> Session {
	let mut s = Session::new(registry());
	r3d_addon::start(&mut s, None);
	for a in r3d_addon::of(&s).iter().flat_map(|h| h.list()).filter(|a| a.on && !a.error.is_empty()) {
		eprintln!("add-on {}: {}", a.key(), a.error);
	}
	s
}

const RENDER: &str = "\
r3d render <file.r3d> [options]
--frames 1-250     or 1,5,9 or 1-250:2; default: the range of the scene
--out PATTERN      folder/, name_####.png, or a file for one frame; default: the setting in the file
--size WxH  --samples N  --engine path_tracer|realtime|solid
--set PATH=VALUE   change a property first (may be repeated)
--share            make the frames together with others that run the same line: on another card, or on another computer
                   that sees the same folder. Frames that are there are left alone
--gpu N|NAME|all   which graphics card; all: one program for each of them, sharing the frames";

/// The same line once more for every graphics card. Returns when all of them are done.
fn on_all_cards(a: &[String]) -> Result<()> {
	let cards = r3d_gpu::Gpu::cards();
	let cards = cards.iter().enumerate().filter(|c| c.1.device_type != r3d_gpu::wgpu::DeviceType::Cpu);
	let mut args: Vec<&String> = Vec::new();
	let mut i = 0;
	while i < a.len() {
		if a[i] == "--gpu" {
			i += 2;
		} else {
			args.push(&a[i]);
			i += 1;
		}
	}
	let exe = std::env::current_exe()?;
	let mut l = Vec::new();
	for (i, c) in cards {
		println!("card {i}: {}", c.name);
		l.push((c.name.clone(), std::process::Command::new(&exe).arg("render").args(&args).arg("--share").env("R3D_GPU", i.to_string()).spawn()?));
	}
	let (all, mut bad) = (l.len(), Vec::new());
	for (n, mut c) in l {
		if !c.wait()?.success() {
			bad.push(n);
		}
	}
	anyhow::ensure!(all > bad.len(), "rendering failed");
	// the others made what one of them could not
	bad.iter().for_each(|n| println!("problem: {n} gave up"));
	Ok(())
}

pub fn render(a: &[String]) -> Result<()> {
	let line = a;
	let a = Args::new(a, &["share"]);
	let Some(file) = a.fixed.first().filter(|f| *f != "help") else {
		println!("{RENDER}");
		return Ok(());
	};
	a.only(&["frames", "out", "size", "samples", "engine", "set", "gpu", "share"])?;
	match a.get("gpu") {
		Some("all") => return on_all_cards(line),
		// SAFETY: no other thread is running yet
		#[allow(unsafe_code)]
		Some(g) => unsafe { std::env::set_var("R3D_GPU", g) },
		None => {}
	}
	let mut s = session();
	s.open(Path::new(file)).with_context(|| file.clone())?;
	a.set(&mut s.doc)?;
	if let Some(e) = a.get("engine") {
		s.doc.set_json("scene/render/engine", &e.into()).map_err(|e| anyhow::anyhow!("{e}"))?;
	}
	if a.has("share") {
		s.doc.active_scene_mut().render.share = true;
	}
	let sc = s.doc.active_scene();
	let list = match a.get("frames") {
		Some(f) => studio::frames(f)?,
		None => (sc.frame_start..=sc.frame_end).step_by(sc.frame_step.max(1) as usize).collect(),
	};
	let n = list.len();
	let mut rq = studio::request(&s, list, a.get("out").unwrap_or(""));
	rq.size = a.size()?;
	rq.samples = a.number("samples")?;
	let k = std::sync::atomic::AtomicUsize::new(0);
	let problems = std::sync::Mutex::new(Vec::new());
	let on = |e: Event| {
		if let Event::Frame(f) = e {
			let k = 1 + k.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
			r3d_render::studio::note(&mut problems.lock().unwrap(), &f.problems);
			println!("{k}/{n} frame {} {} ({:.2} s per frame)", f.frame, f.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default(), f.seconds / k as f64);
		}
	};
	s.ext::<r3d_render::Studio>().run(rq, &on, &AtomicBool::new(false))?;
	s.event("render_done");
	problems.into_inner().unwrap().iter().for_each(|p: &String| println!("problem: {p}"));
	Ok(())
}

const RUN: &str = "\
r3d run <command> [json] [--open file.r3d] [--save file.r3d]
r3d run --script file.txt [--open ...] [--save ...]
r3d run --batch file.json ...      a list of {\"id\": ..., \"params\": {...}}
Prints the result as JSON.";

pub fn run(a: &[String]) -> Result<()> {
	let a = Args::new(a, &[]);
	a.only(&["open", "save", "script", "batch"])?;
	let mut s = session();
	if let Some(f) = a.get("open") {
		s.open(Path::new(f)).with_context(|| f.to_string())?;
	}
	let read = |f: &str| std::fs::read_to_string(f).with_context(|| f.to_string());
	let tool = |s: &mut Session, name: &str, p: Json| -> Result<()> {
		for c in r3d_mcp::call(s, name, p)? {
			if let Some(t) = c["text"].as_str() {
				println!("{t}");
			}
		}
		Ok(())
	};
	if let Some(f) = a.get("script") {
		tool(&mut s, "script_run", json!({ "script": read(f)? }))?;
	} else if let Some(f) = a.get("batch") {
		tool(&mut s, "command_batch", json!({ "commands": serde_json::from_str::<Json>(&read(f)?)? }))?;
	} else {
		let Some(id) = a.fixed.first().filter(|f| *f != "help") else {
			println!("{RUN}");
			return Ok(());
		};
		let p = a.fixed.get(1).map_or(Ok(json!({})), |p| serde_json::from_str(p)).context("parameters are not JSON")?;
		println!("{}", s.run(id, p)?);
	}
	if let Some(f) = a.get("save") {
		s.save(Path::new(f))?;
	}
	Ok(())
}

pub fn commands(a: &[String]) -> Result<()> {
	let mut s = session();
	let q = a.join(" ");
	let exact = s.reg.get(&q).is_some();
	let r = if exact { r3d_mcp::call(&mut s, "command_describe", json!({ "ids": [q] }))? } else { r3d_mcp::call(&mut s, "command_list", if q.is_empty() { json!({}) } else { json!({ "query": q, "limit": 400 }) })? };
	for c in r {
		println!("{}", c["text"].as_str().unwrap_or(""));
	}
	Ok(())
}

pub fn mcp(a: &[String]) -> Result<()> {
	if a.iter().any(|x| x == "--bridge") {
		return r3d_mcp::serve_bridge(a.iter().filter_map(|x| x.parse().ok()).next());
	}
	let mut s = session();
	if let Some(f) = a.iter().find(|x| !x.starts_with("--")) {
		s.open(Path::new(f))?;
	}
	r3d_mcp::serve(&mut s)
}

const PICTURE_TAKES: [&str; 19] = ["--open", "--empty", "--space", "--size", "--scale", "--shading", "--language", "--show", "--tool", "--tab", "--wheel", "--overlay", "--run", "--keys", "--point", "--click", "--drag", "--hold", "--drop"];
const PICTURE: &str = "\
r3d picture <out.png> [options]      what the window looks like, without opening it
--open FILE       a file to show; without one the scene of a new file, --empty: nothing
--space NAME      workspace: Layout, Modeling, Shading ...
--size WxH        1600x950      --scale S  size of everything (1)
--shading S       Wire, Solid, Material or Rendered
--language de     the texts in German; also cs es fi fr hu it ja ko nl pl pt-br ro ru sv tr uk vi zh
these happen in the given order, before the picture is taken:
--show ID         an editor to bring to the front: graph, nla, drivers, dopesheet ... or start: the start page
--tool ID         a tool of the shelf: move, mesh.knife, measure ...
--tab NAME        a tab of the properties: object, modifiers, data, material ...
--wheel N         turn the mouse wheel
--overlay A,B     switch on what the views can show: face_normals, edge_length, stats ...
--run 'ID {...}'  a command with its parameters, such as mode.set '{\"mode\": \"pose\"}'
--keys \"G X 2 Enter\"  keys to press, over the 3D view or where the pointer was put
--point X,Y  --click X,Y  --drag X,Y,X2,Y2   the mouse, in points of the picture
--hold X,Y,X2,Y2  drag without letting go
--drop FILE       a file let go where the pointer is";
pub fn picture(a: &[String]) -> Result<()> {
	let Some(out) = a.first().filter(|x| *x != "help" && !x.starts_with('-')) else {
		println!("{PICTURE}");
		return Ok(());
	};
	if let Some(x) = a.iter().find(|x| x.starts_with("--") && !PICTURE_TAKES.contains(&x.as_str())) {
		bail!("no option {x}\n\n{PICTURE}");
	}
	let get = |k: &str| a.iter().position(|x| x == k).and_then(|i| a.get(i + 1));
	let (w, h) = get("--size").and_then(|s| s.split_once('x')).and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))).unwrap_or((1600.0, 950.0));
	let scale: f32 = get("--scale").and_then(|s| s.parse().ok()).unwrap_or(1.0);
	let mut u = r3d_ui::headless::Headless::new(registry(), get("--open").map(Into::into), [w, h], scale)?;
	u.addons(None);
	let language = get("--language");
	r3d_ui::i18n::set_language(match &language {
		Some(l) => r3d_ui::i18n::by_code(l).with_context(|| format!("no language '{l}'; there are {}", r3d_ui::i18n::LANGUAGES.iter().map(|l| l.code).collect::<Vec<_>>().join(" ")))?,
		None => 0,
	});
	if get("--open").is_none() && !a.iter().any(|x| x == "--empty") {
		u.start_scene();
	}
	if let Some(s) = get("--space")
		&& !u.workspace(s)
	{
		bail!("no workspace '{s}'; there are {}", u.workspaces().join(", "));
	}
	if let Some(s) = get("--shading") {
		u.shading(s);
	}
	let mut placed = false;
	for w in a.windows(2) {
		let at: Vec<f32> = w[1].split(',').filter_map(|x| x.trim().parse().ok()).collect();
		match (w[0].as_str(), &at[..]) {
			("--show", _) if w[1] == "start" => u.greet(),
			("--show", _) => {
				let id = r3d_ui::editors::LIST.iter().find(|e| e.id == w[1]).map(|e| e.id).with_context(|| format!("no editor '{}'; there are {}", w[1], r3d_ui::editors::LIST.iter().map(|e| e.id).collect::<Vec<_>>().join(", ")))?;
				u.show(id);
			}
			("--tool", _) => u.tool(&w[1]),
			("--tab", _) => u.properties(&w[1]),
			("--wheel", &[n]) => u.wheel(n),
			("--overlay", _) => u.overlays(&w[1].split(',').map(|k| (k.trim().to_string(), true.into())).collect::<serde_json::Map<_, _>>().into()),
			("--run", _) => {
				let (id, p) = w[1].split_once(' ').unwrap_or((&w[1], "{}"));
				u.session().run(id, serde_json::from_str(p).with_context(|| format!("{id}: parameters are not JSON"))?)?;
				u.frames(2);
			}
			("--keys", _) => {
				if let Some(p) = u.view().or(u.page().map(|r| r.center())).filter(|_| !placed) {
					u.point(p.x, p.y);
				}
				w[1].split_whitespace().for_each(|k| u.key(k));
			}
			("--drop", _) => {
				let p = u.pointer();
				u.drop_files(&[w[1].as_str().into()], p);
			}
			("--point", &[x, y]) => {
				u.point(x, y);
				placed = true;
			}
			("--click", &[x, y]) => {
				u.click(x, y);
				placed = true;
			}
			("--drag", &[x, y, x2, y2]) => {
				u.drag((x, y).into(), (x2, y2).into(), r3d_ui::headless::LEFT);
				placed = true;
			}
			("--hold", &[x, y, x2, y2]) => {
				u.carry((x, y).into(), (x2, y2).into(), r3d_ui::headless::LEFT);
				placed = true;
			}
			("--point" | "--click" | "--drag" | "--hold", _) => bail!("{}: '{}' is not a list of numbers", w[0], w[1]),
			_ => {}
		}
	}
	// what runs beside the interface gets a moment
	u.frames(3);
	std::thread::sleep(std::time::Duration::from_millis(250));
	u.settle();
	let (w, h, rgb) = u.picture()?;
	r3d_render::studio::save_rgb(std::path::Path::new(out), w, h, &rgb, r3d_core::FileFormat::Png)?;
	for e in u.errors() {
		eprintln!("error: {e}");
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	/// What the help of `r3d picture` names is taken, and what is taken is in the help.
	#[test]
	fn the_help_tells_the_truth() {
		let named: Vec<_> = super::PICTURE.split_whitespace().map(|w| w.trim_end_matches([',', ':', '.'])).filter(|w| w.starts_with("--")).collect();
		for n in &named {
			assert!(super::PICTURE_TAKES.contains(n), "{n} is in the help and not taken");
		}
		for t in super::PICTURE_TAKES {
			assert!(named.contains(&t), "{t} is taken and not in the help");
		}
	}
	/// Two parts of the program must not use the same name, and every command says what it does.
	#[test]
	fn commands_have_one_meaning() {
		let r = super::registry();
		let l: Vec<_> = r.iter().collect();
		assert!(l.len() > 500, "{}", l.len());
		for c in l {
			assert!(!c.label.is_empty() && !c.doc.is_empty(), "{} explains nothing", c.id);
		}
	}
}
