//! Every place of the window with every kind of thing open: drawn, clicked, typed at. Nothing may fail, and no text may
//! be cut off or lie over another one.
use super::*;
use r3d_ui::headless::Headless;

const SIZE: [f32; 2] = [1500.0, 900.0];

fn window(reg: &std::sync::Arc<Registry>, st: &State) -> Headless {
	let mut h = Headless::new(reg.clone(), None, SIZE, 1.0).unwrap();
	h.silent();
	speak();
	open(&mut h, st);
	h
}
/// `R3D_LANGUAGE=de` looks at the window in another language, whose words are longer.
fn speak() {
	if let Some(l) = std::env::var("R3D_LANGUAGE").ok().and_then(|l| r3d_ui::i18n::by_code(&l)) {
		r3d_ui::i18n::set_language(l);
	}
}
fn open(h: &mut Headless, st: &State) {
	let s = h.session();
	s.reset(st.doc.clone(), None);
	s.mode = st.mode;
	h.frames(3);
	h.errors();
}
/// Goes through `f` and says what broke, instead of ending there.
fn guarded(h: &mut Headless, f: impl FnOnce(&mut Headless)) -> Vec<String> {
	let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(h)));
	let mut l: Vec<String> = h.errors().into_iter().filter(|e| e.contains("internal error")).collect();
	if let Err(p) = r {
		l.push(format!("the window broke: {}", p.downcast_ref::<String>().cloned().or(p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default()));
	}
	l
}
/// Texts that cannot be read as they should: cut off at a side, or under another one.
fn unreadable(h: &Headless) -> Vec<String> {
	unreadable_in(h, SIZE)
}
fn unreadable_in(h: &Headless, size: [f32; 2]) -> Vec<String> {
	let words = h.words();
	let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size.into());
	let mut out = Vec::new();
	for (t, r, clip) in words.iter().filter(|w| !w.0.trim().is_empty()) {
		let c = clip.intersect(screen);
		// scrolled out below is fine, half a word at the side is not
		if c.is_positive() && r.intersects(c) && r.center().y > c.top() && r.center().y < c.bottom() && (r.right() > c.right() + 1.5 || r.left() < c.left() - 1.5) {
			out.push(format!("cut: '{}' {:.0}..{:.0} in {:.0}..{:.0}", short_text(t), r.left(), r.right(), c.left(), c.right()));
		}
	}
	let seen: Vec<_> = words.iter().map(|(t, r, c)| (t, r.intersect(*c).shrink(1.5))).filter(|x| x.1.is_positive()).collect();
	for (i, (a, x)) in seen.iter().enumerate() {
		for (b, y) in &seen[i + 1..] {
			let o = x.intersect(*y);
			// a shadow is the same text again
			if a != b && o.is_positive() && o.area() > 0.25 * x.area().min(y.area()) {
				out.push(format!("over each other: '{}' and '{}' at {:.0},{:.0}", short_text(a), short_text(b), o.center().x, o.center().y));
			}
		}
	}
	out
}
fn short_text(t: &str) -> String {
	t.chars().take(40).collect::<String>().replace('\n', " ")
}
fn keep(h: &mut Headless, name: &str) {
	let Ok(to) = std::env::var("PICTURES") else { return };
	let (w, hh, px) = h.picture().unwrap();
	let p = std::path::Path::new(&to).join(format!("{}.png", name.replace([' ', '/', ':'], "_")));
	::image::RgbImage::from_raw(w as u32, hh as u32, px).unwrap().save(p).unwrap();
}

/// Editors that show something of their own for a kind of thing; the others are looked at once.
fn spots(st: &str) -> Vec<&'static str> {
	match st {
		"scene" => r3d_ui::editors::LIST.iter().map(|e| e.id).collect(),
		"material nodes" => vec!["shader", "view3d", "properties"],
		"geometry nodes" => vec!["geometry", "view3d", "properties"],
		"compositor" => vec!["compositor", "image"],
		"strips" => vec!["sequencer", "preview", "properties"],
		"moving" => vec!["timeline", "dopesheet", "graph", "drivers", "nla", "view3d"],
		"drawing" => vec!["canvas", "view3d", "dopesheet", "properties"],
		"texture paint" => vec!["image", "view3d", "properties"],
		"edit mesh" | "edit part" => vec!["uv", "view3d", "properties"],
		_ => vec!["view3d", "properties", "outliner"],
	}
}

#[test]
fn every_place_is_drawn_and_can_be_read() {
	let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
	let (reg, states) = setting();
	let r = Report::new();
	let mut said: BTreeMap<String, String> = BTreeMap::new();
	for st in &states {
		let mut h = window(&reg, st);
		for w in h.workspaces() {
			let l = guarded(&mut h, |h| {
				h.workspace(&w);
				h.frames(3);
			});
			l.into_iter().for_each(|e| r.bad(&w, e, format!("workspace with '{}'", st.name)));
			unreadable(&h).into_iter().for_each(|e| { said.entry(e).or_insert(format!("{w}, '{}'", st.name)); });
			keep(&mut h, &format!("{} - {w}", st.name));
		}
		for e in spots(st.name) {
			let l = guarded(&mut h, |h| {
				h.only(e, json!({}));
				h.frames(3);
			});
			l.into_iter().for_each(|x| r.bad(e, x, format!("alone with '{}'", st.name)));
			unreadable(&h).into_iter().for_each(|x| { said.entry(x).or_insert(format!("{e} alone, '{}'", st.name)); });
			keep(&mut h, &format!("{} = {e}", st.name));
		}
	}
	if std::env::var("PICTURES").is_ok() {
		said.iter().for_each(|(k, v)| println!("{k} [{v}]"));
	}
	r.end();
}

/// All tabs of the properties with every panel open.
#[test]
fn every_panel_can_be_read() {
	let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
	let (reg, states) = setting();
	let r = Report::new();
	let mut said: BTreeMap<String, String> = BTreeMap::new();
	let size = [440.0, 2600.0];
	let mut h = Headless::new(reg.clone(), None, size, 1.0).unwrap();
	h.silent();
	speak();
	h.unfold();
	for (i, st) in states.iter().enumerate() {
		open(&mut h, st);
		for t in ["render", "output", "scene", "world", "object", "modifiers", "constraints", "physics", "bone", "data", "material"] {
			// what belongs to the scene is the same everywhere
			if i > 1 && matches!(t, "render" | "output" | "scene" | "world") {
				continue;
			}
			let l = guarded(&mut h, |h| {
				h.only("properties", json!(t));
				h.frames(3);
			});
			l.into_iter().for_each(|x| r.bad(t, x, format!("tab with '{}'", st.name)));
			unreadable_in(&h, size).into_iter().for_each(|x| { said.entry(x).or_insert(format!("{t}, '{}'", st.name)); });
			keep(&mut h, &format!("tab {} {t}", st.name));
		}
	}
	if std::env::var("PICTURES").is_ok() {
		said.iter().for_each(|(k, v)| println!("{k} [{v}]"));
	}
	r.end();
}

/// A click on everything that can be clicked, each from the same start.
#[test]
#[ignore = "minutes"]
fn every_button_is_pressed() {
	let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
	let (reg, states) = setting();
	let r = Report::new();
	let begin = Instant::now();
	let mut said: BTreeMap<String, String> = BTreeMap::new();
	let mut n = 0;
	// what is the same everywhere is pressed once: the bar at the top, and an entry of a menu in every mode and editor
	let mut done = std::collections::HashSet::new();
	for (i, st) in states.iter().filter(|s| std::env::var("STATE").map_or(true, |w| w.split(',').any(|w| s.name == w))).enumerate() {
		let mut h = window(&reg, st);
		for (j, e) in spots(st.name).into_iter().filter(|e| std::env::var("EDITOR").map_or(true, |w| *e == w)).enumerate() {
			h.only(e, json!({}));
			open(&mut h, st);
			let l = h.buttons();
			// the rows of a long list are all alike
			for (_, b, text) in l.iter().take(if ["shortcuts", "info", "history"].contains(&e) { 45 } else { 400 }).filter(|b| i + j == 0 || b.1.top() > r3d_ui::title::HEIGHT).filter(|b| std::env::var("PRESS").map_or(true, |w| b.2.contains(&w))) {
				n += 1;
				let p = b.center();
				let how = format!("'{}' in {e} with '{}'", short_text(text), st.name);
				let mut bad = guarded(&mut h, |h| {
					h.click(p.x, p.y);
					h.frames(2);
				});
				for x in unreadable(&h) {
					if loud() && !said.contains_key(&x) {
						eprintln!("SAID {x} [{how}]");
					}
					said.entry(x).or_insert(how.clone());
				}
				keep(&mut h, &format!("open {} {e} {:.0} {:.0}", st.name, p.x, p.y));
				// what opened is looked at as well
				let more: Vec<_> = h.buttons().into_iter().filter(|x| !l.iter().any(|y| y.0 == x.0) && done.insert((st.mode, e, text.clone(), if x.2.is_empty() { format!("{:.0}", x.1.center()) } else { x.2.clone() }))).take(60).collect();
				bad.extend(sound(&h.session().doc).err());
				for (_, q, t) in &more {
					n += 1;
					if std::env::var("PRESS").is_ok() {
						let t0 = Instant::now();
						let _ = r3d_render::Gpu::shared().unwrap().wait(None);
						println!("  {n} '{}' at {:.0} {:.0}: {} MB, the card was {:.0} ms behind", short_text(t), q.center().x, q.center().y, taken(), t0.elapsed().as_secs_f64() * 1e3);
						assert!(taken() < 3000, "it takes more and more");
					}
					let q = q.center();
					bad.extend(guarded(&mut h, |h| {
						h.click(q.x, q.y);
						h.frames(2);
						h.keys(&["Esc", "Esc"]);
					}).into_iter().map(|e| format!("then '{}': {e}", short_text(t))));
					bad.extend(sound(&h.session().doc).err().map(|e| format!("then '{}': {e}", short_text(t))));
					h.only(e, json!({}));
					open(&mut h, st);
					h.click(p.x, p.y);
					h.frames(2);
				}
				if bad.iter().any(|b| b.contains("broke")) {
					h = window(&reg, st);
				}
				bad.into_iter().for_each(|b| r.bad(e, b, how.clone()));
				if std::env::var("PICTURES").is_ok() {
					println!("{how}: {} opened, {n} so far, {:.0} s", more.len(), begin.elapsed().as_secs_f32());
				}
				h.keys(&["Esc", "Esc"]);
				h.only(e, json!({}));
				open(&mut h, st);
			}
		}
		println!("{}: {n} buttons, {:.0} s", st.name, begin.elapsed().as_secs_f32());
	}
	said.iter().for_each(|(k, v)| println!("{k} [{v}]"));
	r.end();
}

/// A command that was renamed leaves an entry behind that does nothing.
#[test]
fn every_menu_entry_names_a_command() {
	let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
	let (reg, _) = setting();
	let mut bad = Vec::new();
	let made = r3d_ui::menus::made_menus();
	for (context, path, l) in &made {
		for e in *l {
			if let r3d_ui::menus::Entry::Sub(s) = e
				&& !made.iter().any(|m| (m.0 == *context || m.0.is_empty()) && m.1 == *s)
				&& !reg.iter().any(|c| c.menu == *s)
			{
				bad.push(format!("{path}: no menu {s}"));
			}
			let r3d_ui::menus::Entry::Do(text, id, p) = e else { continue };
			let Some(c) = reg.get(id) else {
				bad.push(format!("{path}: '{text}' runs {id}, which is not there"));
				continue;
			};
			let p: Json = if p.is_empty() { json!({}) } else { serde_json::from_str(p).unwrap() };
			bad.extend(p.as_object().unwrap().keys().filter(|k| c.schema["properties"].get(k.as_str()).is_none()).map(|k| format!("{path}: '{text}': {id} takes no {k}")));
		}
	}
	assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Every key the program knows, in every editor with every kind of thing.
#[test]
#[ignore = "minutes"]
fn every_shortcut_is_typed() {
	let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
	let (reg, states) = setting();
	let r = Report::new();
	let mut keys: Vec<String> = reg.iter().flat_map(|c| c.keys.iter()).map(|k| k.split_once(':').filter(|(a, b)| !b.is_empty() && !a.contains('+')).map_or(*k, |x| x.1).to_string()).collect();
	for k in "ABCDEFGHIJKLMNOPQRSTUVWXYZ".chars() {
		keys.extend(["", "Shift+", "Ctrl+", "Alt+"].map(|m| format!("{m}{k}")));
	}
	keys.extend(["Tab", "Ctrl+Tab", "Home", "Delete", "F2", "F3", "F9", "Space", "Period", "Comma", "Slash", "Numpad0", "Numpad1", "Numpad3", "Numpad5", "Numpad7", "Numpad9", "NumpadPeriod", "NumpadSlash", "NumpadAdd", "NumpadSubtract", "Backtick", "1", "2", "3", "4", "Enter", "Esc", "Ctrl+Space"].map(String::from));
	keys.sort();
	keys.dedup();
	keys.retain(|k| k != "F12" && k != "Ctrl+F12");
	for st in states.iter().filter(|s| std::env::var("STATE").map_or(true, |w| s.name == w)) {
		let mut h = window(&reg, st);
		for e in spots(st.name) {
			h.only(e, json!({}));
			for k in &keys {
				open(&mut h, st);
				h.point(SIZE[0] * 0.5, SIZE[1] * 0.55);
				let mut bad = guarded(&mut h, |h| {
					h.key(k);
					h.frames(1);
					h.point(SIZE[0] * 0.55, SIZE[1] * 0.5);
					h.key("Enter");
					h.frames(1);
				});
				bad.extend(sound(&h.session().doc).err());
				if bad.iter().any(|b| b.contains("broke")) {
					h = window(&reg, st);
					h.only(e, json!({}));
				}
				bad.into_iter().for_each(|b| r.bad(e, b, format!("{k} with '{}'", st.name)));
				h.keys(&["Esc", "Esc"]);
			}
		}
	}
	r.end();
}

/// A second of film with a million particles, as the window plays it: simulated, evaluated, drawn.
#[test]
#[ignore = "a measurement"]
fn a_million_particles_play() {
	let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
	let (reg, _) = setting();
	let count: i64 = std::env::var("POINTS").ok().and_then(|v| v.parse().ok()).unwrap_or(1_000_000);
	let _ = log::set_logger(&crate::Log);
	log::set_max_level(if std::env::var_os("TALK").is_some() { log::LevelFilter::Debug } else { log::LevelFilter::Warn });
	for shading in ["Solid", "Rendered"].into_iter().filter(|s| std::env::var("SHADING").map_or(true, |w| w == *s)) {
		let mut h = Headless::new(reg.clone(), None, SIZE, 1.0).unwrap();
		h.silent();
		h.patient(true);
		h.start_scene();
		let s = h.session();
		for (id, p) in [
			("object.delete", json!({ "objects": ["Cube"] })),
			("object.add_mesh", json!({ "kind": "plane", "name": "Floor", "size": 20.0 })),
			("physics.add", json!({ "objects": ["Floor"], "kind": "collision" })),
			("object.add_mesh", json!({ "kind": "plane", "name": "Sky", "size": 2.0, "location": [0, 0, 3] })),
			("physics.add", json!({ "objects": ["Sky"], "kind": "particles", "params": { "count": count, "emit_start": 1, "emit_end": 40, "life": 0, "normal_speed": 1.0, "speed_random": 0.5, "size": 0.005 } })),
		] {
			s.run(id, p).unwrap();
		}
		h.shading(shading);
		h.frames(3);
		let gpu = r3d_render::Gpu::shared().unwrap();
		let mut times = Vec::new();
		for f in 2..=60 {
			let t = Instant::now();
			h.session().go_to_frame(f as f64);
			let eval = h.session().ext::<r3d_render::Studio>().eval.clone();
			eval.scene(&h.session().doc, &r3d_eval::Options { time: f as f64, render: false, aspect: 16.0 / 9.0, camera: r3d_core::Id::NONE });
			let step = t.elapsed();
			h.frame(Vec::new());
			let drawn = t.elapsed();
			gpu.wait(None).unwrap();
			times.push(t.elapsed().as_secs_f64() * 1e3);
			if f % 10 == 5 || times.last().is_some_and(|t| *t > 200.0) {
				println!("frame {f}: simulated {:.0}, window {:.0}, card {:.0} ms", step.as_secs_f64() * 1e3, (drawn - step).as_secs_f64() * 1e3, times.last().unwrap() - drawn.as_secs_f64() * 1e3);
			}
			if f % 10 == 0 {
				keep(&mut h, &format!("million {shading} {f}"));
			}
		}
		let mean = |l: &[f64]| l.iter().sum::<f64>() / l.len() as f64;
		println!("{shading}: frames 2-20 {:.0} ms, 21-40 {:.0} ms, 41-60 {:.0} ms", mean(&times[..19]), mean(&times[19..39]), mean(&times[39..]));
		assert!(h.errors().is_empty());
		keep(&mut h, &format!("million {shading}"));
	}
}

/// Memory this process has asked for, in MB. Where nobody has written how to ask it stays 0.
#[cfg(not(windows))]
fn taken() -> usize {
	let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
	s.lines().find_map(|l| l.strip_prefix("VmRSS:")).and_then(|l| l.trim().split(' ').next()?.parse::<usize>().ok()).unwrap_or(0) >> 10
}
#[cfg(windows)]
fn taken() -> usize {
	#[repr(C)]
	struct Info([u32; 2], [usize; 9]);
	#[allow(unsafe_code)]
	unsafe extern "system" {
		fn GetCurrentProcess() -> isize;
		fn K32GetProcessMemoryInfo(p: isize, i: *mut Info, n: u32) -> i32;
	}
	let mut i = Info([0; 2], [0; 9]);
	#[allow(unsafe_code)]
	unsafe {
		K32GetProcessMemoryInfo(GetCurrentProcess(), &mut i, std::mem::size_of::<Info>() as u32);
	}
	i.1[8] >> 20
}
