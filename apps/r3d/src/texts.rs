//! Every text a person can see is in the Turkish table: those of commands and definitions, of properties, and what is
//! written out in the sources of the window. The other tables may lag behind: what they lack is shown in English.
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use r3d_core::PropKind;
use r3d_core::defs::{self, DefKind};
use r3d_ui::i18n;
use serde_json::Value as Json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Default)]
struct Found {
	/// text, places where it was seen
	list: BTreeMap<String, Vec<String>>,
}
impl Found {
	fn add(&mut self, t: &str, at: impl Into<String>) {
		if t.chars().any(char::is_alphabetic) {
			let (l, at) = (self.list.entry(t.into()).or_default(), at.into());
			if l.len() < 3 && !l.contains(&at) {
				l.push(at);
			}
		}
	}
	/// A name such as `edge_length` the way fields show it.
	fn name(&mut self, t: &str, at: &str) {
		self.add(&r3d_ui::props::nice(t), at);
	}
}

fn schema(j: &Json, at: &str, out: &mut Found) {
	match j {
		Json::Object(o) => {
			for (k, v) in o {
				match (k.as_str(), v) {
					("properties", Json::Object(p)) => p.iter().for_each(|(n, v)| {
						out.name(n, &format!("parameter of {at}"));
						schema(v, &format!("{at} {n}"), out);
					}),
					("enum", Json::Array(l)) => l.iter().filter_map(Json::as_str).for_each(|s| out.name(s, &format!("choice of {at}"))),
					("const", Json::String(s)) => out.name(s, &format!("choice of {at}")),
					("description", Json::String(s)) => {
						out.add(s, format!("about {at}"));
						r3d_ui::props::words(s).iter().for_each(|w| out.name(w, &format!("choice of {at}")));
					}
					("default" | "examples", _) => {}
					_ => schema(v, at, out),
				}
			}
		}
		Json::Array(l) => l.iter().for_each(|v| schema(v, at, out)),
		_ => {}
	}
}
fn commands(out: &mut Found) {
	let reg = crate::cli::registry();
	for c in reg.iter() {
		out.add(c.label, format!("command {}", c.id));
		out.add(c.doc, format!("about {}", c.id));
		c.menu.split('/').for_each(|m| out.add(m, format!("menu {}", c.menu)));
		out.name(c.category(), &format!("category of {}", c.id));
		schema(&c.schema, c.id, out);
	}
	for (c, p, l) in r3d_ui::menus::made_menus() {
		p.split('/').for_each(|m| out.add(m, format!("menu {c} {p}")));
		for e in l {
			match e {
				r3d_ui::menus::Entry::Do(t, id, _) => out.add(t, format!("menu {p}: {id}")),
				r3d_ui::menus::Entry::Key(t, k) => out.add(t, format!("menu {p}: key {k}")),
				r3d_ui::menus::Entry::Sub(s) => s.split('/').for_each(|m| out.add(m, format!("menu {p}"))),
				_ => {}
			}
		}
	}
}
fn info(i: &r3d_core::PropInfo, at: &str, out: &mut Found) {
	out.add(&i.label, format!("property {at}"));
	out.add(&i.desc, format!("about {at}"));
	if let PropKind::Enum(o) = &i.kind {
		o.iter().for_each(|o| out.add(&o.1, format!("choice of {at}")));
	}
	r3d_ui::props::words(&i.desc).iter().for_each(|w| out.name(w, &format!("choice of {at}")));
}
fn definitions(out: &mut Found) {
	use DefKind::*;
	for k in [Modifier, Constraint, Node, FModifier, Effect, Strip, StripModifier, Physics, Brush, Shape] {
		for d in defs::list(k) {
			let at = format!("{k:?} {}", d.id).to_lowercase();
			out.add(&d.desc, format!("about {at}"));
			if k == Node {
				// what is written on nodes stays English: tutorials, files and scripts call it so
				d.props.iter().for_each(|p| out.add(&p.desc, format!("about {at} {}", p.name)));
				d.inputs.iter().chain(&d.outputs).for_each(|s| out.add(&s.desc, format!("about socket {} of {at}", s.name)));
				continue;
			}
			out.add(&d.label, at.clone());
			d.category.split('/').for_each(|c| out.name(c, &format!("category of {at}")));
			for p in &d.props {
				let mut i = p.info();
				if i.label.to_lowercase() == p.name.replace('_', " ") {
					i.label = r3d_ui::props::nice(&p.name);
				}
				info(&i, &format!("{at} {}", p.name), out);
			}
			for (s, side) in d.inputs.iter().map(|s| (s, "input")).chain(d.outputs.iter().map(|s| (s, "output"))) {
				out.add(&s.label, format!("{side} of {at}"));
				out.add(&s.desc, format!("about {side} {} of {at}", s.name));
			}
		}
	}
}

/// Ready-made things: materials, node groups, cloths.
fn libraries(out: &mut Found) {
	for p in r3d_nodes::commands::library::presets() {
		let at = format!("material {}", p.name);
		out.name(&p.name, &at);
		out.name(&p.category, &at);
		out.add(&p.doc, at);
	}
	for g in r3d_geonodes::library::list() {
		let at = format!("node group {}", g.name);
		out.add(&g.doc, at.clone());
		let t = r3d_geonodes::library::tree(&Default::default(), g).unwrap();
		t.interface.iter().for_each(|i| out.add(&i.desc, format!("input {} of {at}", i.name)));
	}
	for a in r3d_core::assets::all().iter().filter(|a| a.file.is_none()) {
		let at = format!("asset {}", a.id);
		out.add(&a.source, at.clone());
		a.category.split('/').chain([a.kind.as_str()]).for_each(|w| out.name(w, &at));
		a.tags.iter().chain([&a.description]).for_each(|t| out.add(t, at.clone()));
	}
	out.add("My Library", "library of the user");
	r3d_sim::cloth::PRESETS.iter().for_each(|p| out.name(p.0, "preset of a cloth"));
}

fn sources(d: &Path, out: &mut Vec<PathBuf>) {
	for e in std::fs::read_dir(d).unwrap().flatten() {
		let p = e.path();
		if p.is_dir() {
			if !["target", "tests", "benches"].iter().any(|n| p.ends_with(n)) {
				sources(&p, out);
			}
		} else if p.extension().is_some_and(|x| x == "rs") {
			out.push(p);
		}
	}
}
/// Labels and descriptions of `#[derive(Reflect)]` and `#[derive(ReflectEnum)]`.
fn reflected(f: &syn::File, out: &mut Found) {
	fn title(s: &str) -> String {
		s.split('_').map(|w| { let mut c = w.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() }).collect::<Vec<_>>().join(" ")
	}
	let derives = |a: &[syn::Attribute], n: &str| a.iter().any(|a| a.path().is_ident("derive") && a.meta.require_list().is_ok_and(|l| l.tokens.clone().into_iter().any(|t| t.to_string() == n)));
	// label, description, left out
	let of = |l: &[syn::Attribute]| {
		let (mut label, mut desc, mut doc, mut skip) = (None, None, String::new(), false);
		for a in l {
			if let syn::Meta::NameValue(v) = &a.meta
				&& a.path().is_ident("doc")
				&& let syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }) = &v.value
			{
				doc = format!("{doc} {}", s.value().trim()).trim().into();
			} else if a.path().is_ident("prop") {
				let _ = a.parse_nested_meta(|m| {
					let s = m.value().ok().and_then(|v| v.parse::<syn::Expr>().ok()).and_then(|e| if let syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }) = e { Some(s.value()) } else { None });
					match m.path.get_ident().map(|i| i.to_string()).as_deref() {
						Some("label") => label = s,
						Some("desc") => desc = s,
						Some("skip") => skip = true,
						_ => {}
					}
					Ok(())
				});
			}
		}
		(label, desc.unwrap_or(doc), skip)
	};
	for i in &f.items {
		match i {
			syn::Item::Struct(s) if derives(&s.attrs, "Reflect") => {
				for f in &s.fields {
					let n = f.ident.as_ref().unwrap().to_string();
					let (label, desc, skip) = of(&f.attrs);
					if skip {
						continue;
					}
					let n = n.trim_start_matches("r#");
					out.add(&label.unwrap_or_else(|| title(n)), format!("property {}.{n}", s.ident));
					out.add(&desc, format!("about {}.{n}", s.ident));
					r3d_ui::props::words(&desc).iter().for_each(|w| out.name(w, &format!("choice of {}.{n}", s.ident)));
				}
			}
			syn::Item::Enum(e) if derives(&e.attrs, "ReflectEnum") => {
				for v in &e.variants {
					let raw = v.ident.to_string();
					let mut key = String::new();
					for (i, c) in raw.chars().enumerate() {
						let before = i.checked_sub(1).map(|i| raw.as_bytes()[i]);
						if c.is_uppercase() && before.is_some_and(|b| !b.is_ascii_uppercase() && !b.is_ascii_digit()) {
							key.push('_');
						}
						key.extend(c.to_lowercase());
					}
					out.add(&of(&v.attrs).0.unwrap_or_else(|| title(&key)), format!("choice of {}", e.ident));
				}
			}
			syn::Item::Mod(m) => {
				if let Some((_, items)) = &m.content {
					reflected(&syn::File { shebang: None, attrs: Vec::new(), items: items.clone() }, out);
				}
			}
			_ => {}
		}
	}
}
/// Literals that look like something to read.
fn literals(t: TokenStream, at: &str, out: &mut Found) {
	let l: Vec<TokenTree> = t.into_iter().collect();
	let text = |t: &TokenTree| match t {
		TokenTree::Literal(l) => syn::parse_str::<syn::LitStr>(&l.to_string()).ok().map(|s| s.value()),
		_ => None,
	};
	let word = |i: usize| match l.get(i) {
		Some(TokenTree::Ident(w)) => w.to_string(),
		Some(TokenTree::Punct(p)) => p.as_char().to_string(),
		_ => String::new(),
	};
	let mut i = 0;
	while i < l.len() {
		match &l[i] {
			// attributes; tests come last
			TokenTree::Punct(p) if p.as_char() == '#' => {
				// `#![doc]` as well
				i += (word(i + 1) == "!") as usize;
				if let Some(TokenTree::Group(g)) = l.get(i + 1)
					&& g.delimiter() == Delimiter::Bracket
				{
					if g.stream().to_string().replace(' ', "") == "cfg(test)" {
						return;
					}
					i += 1;
				}
			}
			TokenTree::Group(g) => {
				let (a, b) = (if i > 0 { word(i - 1) } else { String::new() }, if i > 1 { word(i - 2) } else { String::new() });
				if a == "tr" && g.delimiter() == Delimiter::Parenthesis {
					// whatever is asked for, long or short
					let inner: Vec<TokenTree> = g.stream().into_iter().collect();
					if let Some(s) = inner.first().and_then(text) {
						out.add(&s, at);
					}
				}
				let quiet = a == "!" && ["json", "panic", "assert", "assert_eq", "unreachable", "eprintln", "println", "include_str", "matches", "warn", "info", "error", "debug"].contains(&b.as_str()) || ["expect", "starts_with", "ends_with", "strip_prefix", "strip_suffix", "unique", "id_salt", "from_id_salt", "with", "spot", "buffer", "attribute"].contains(&a.as_str()) || a == "new" && i > 3 && word(i - 4) == "Grid";
				if !quiet {
					literals(g.stream(), at, out);
				}
			}
			t => {
				if let Some(s) = text(t) {
					let first = s.chars().find(|c| c.is_alphabetic());
					let word = |c: char| c.is_alphanumeric() || c == '_';
					// `{name}` alone is no text
					let bare: String = s.split('{').enumerate().map(|(i, p)| if i == 0 { p } else { p.split_once('}').map_or("", |p| p.1) }).collect();
					if bare.chars().any(char::is_alphabetic) && (first.is_some_and(char::is_uppercase) && s.len() > 1 || s.trim().contains(' ')) && !(s.contains('_') && s.chars().all(word)) {
						out.add(&s, at);
					}
				}
			}
		}
		i += 1;
	}
}
fn window(out: &mut Found) {
	let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
	let mut files = Vec::new();
	sources(&root.join("crates"), &mut files);
	files.sort();
	for f in files {
		let text = std::fs::read_to_string(&f).unwrap();
		let at = f.strip_prefix(&root).unwrap().display().to_string().replace('\\', "/");
		if text.contains("Reflect") && !at.contains("r3d-derive") {
			reflected(&syn::parse_file(&text).unwrap(), out);
		}
		if at.starts_with("crates/r3d-ui/") {
			literals(text.parse().unwrap(), at.trim_start_matches("crates/r3d-ui/src/"), out);
		}
	}
}

/// Lists of values and patterns such as `add | remove`, `linear, smooth, ...` and `[x, y]`: they are what one types.
fn values(t: &str) -> bool {
	let word = |w: &str| !w.is_empty() && w.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_.*+- ".contains(c));
	let one = |w: &str| w == "..." || w.trim_end_matches(" ...").chars().all(|c| c.is_ascii_lowercase() || c == '_');
	// a pattern for numbers, units and keys
	let bare: String = t.split('{').enumerate().map(|(i, p)| if i == 0 { p } else { p.split_once('}').map_or("", |p| p.1) }).collect();
	free(&bare) || t.starts_with(['[', '"']) || t.contains(" | ") && t.split(" | ").all(word) || t.contains(", ") && t.split(", ").all(one)
}
#[test]
fn everything_has_a_translation() {
	let _one = LANGUAGE.lock().unwrap_or_else(|e| e.into_inner());
	let mut l = Found::default();
	// the menus of the editors come with the window
	drop(Window::new(crate::cli::registry(), None, [640.0, 360.0], 1.0).unwrap());
	commands(&mut l);
	definitions(&mut l);
	libraries(&mut l);
	window(&mut l);
	if let Some(f) = std::env::var_os("R3D_TEXTS") {
		let t: String = l.list.iter().map(|(t, at)| format!("{}\t{}\n", t.replace('\n', "\\n"), at.join("; "))).collect();
		std::fs::write(f, t).unwrap();
	}
	// menus are named by paths in the sources, their parts are texts
	let reg = crate::cli::registry();
	let menus: Vec<&str> = reg.iter().map(|c| c.menu).chain(r3d_ui::menus::made_menus().iter().map(|m| m.1)).collect();
	let path = |t: &str| t.contains('/') && menus.iter().any(|m| m.starts_with(t.split('{').next().unwrap()));
	i18n::set_language(i18n::by_code("tr").unwrap());
	let bad: Vec<String> = l.list.iter().filter(|(t, _)| !i18n::has(t) && !values(t) && !path(t) && !t.starts_with("claude mcp add")).map(|(t, at)| format!("{t}   ({})", at.join("; "))).collect();
	i18n::set_language(0);
	assert!(bad.is_empty(), "{} of {} texts have no line in crates/r3d-ui/lang/tr.txt:\n{}", bad.len(), l.list.len(), bad.join("\n"));
}

/// The language belongs to the whole program: one test after the other.
pub static LANGUAGE: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// Keys, units and names that are the same everywhere.
const FREE: &[&str] = &[
	"Ctrl", "Shift", "Alt", "Enter", "Esc", "Tab", "Space", "Home", "End", "Del", "Delete", "Insert", "Backspace", "Numpad", "Num", "PgUp", "PgDn", "PageUp", "PageDown", "Up", "Down", "Left", "Right", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "RightMouse",
	"Plus", "Minus", "Equals", "Period", "Comma", "Slash", "Backslash", "Backtick", "OpenBracket", "CloseBracket", "Quote", "Semicolon", "fps", "px", "mm", "cm", "km", "ft", "kg", "ms", "MB", "GB", "Hz", "kHz", "dB", "EV", "LUFS", "XYZ", "RGB", "RGBA", "HSV", "Hex", "UV",
	"UVMap", "Vulkan", "Rust",
];
/// Nothing in it that a language could say otherwise: numbers, units, keys, names of commands.
fn free(t: &str) -> bool {
	let id = |w: &str| w.contains(['.', '/', '_', '#']) && !w.ends_with(['.', '/']) || w.starts_with("//") || w.starts_with("F") && w[1..].parse::<u8>().is_ok();
	t.split_whitespace().all(|w| id(w) || w.split(|c: char| !c.is_alphabetic()).all(|w| w.chars().count() < 3 || w.starts_with("Numpad") || FREE.contains(&w) || i18n::LANGUAGES.iter().any(|l| l.name.contains(w))))
}
type Window = r3d_ui::headless::Headless;
/// Texts that were drawn as they are, and where.
#[derive(Default)]
struct Bare(BTreeMap<String, String>);
impl Bare {
	fn look(&mut self, h: &mut Window, at: &str) {
		// what people have named themselves stays as it is
		let doc = serde_json::to_string(&h.session().doc).unwrap();
		let info = r3d_gpu::Gpu::shared().unwrap().adapter.get_info();
		let (card, by) = (info.name.clone(), format!("{} ({:?})", info.name, info.backend));
		// the line at the bottom is drawn in parts, with signs between them
		let hints: String = r3d_ui::editors::LIST.iter().map(|e| r3d_ui::editors::hint(e.id)).collect();
		for t in h.written() {
			let mut deep = 0;
			let rest: String = t.replace(&by, "").replace(&card, "").chars().filter(|c| { match c { '⟦' => deep += 1, '⟧' => { deep -= 1; return false } _ => {} } deep == 0 }).collect();
			let named = |t: &str| doc.contains(&format!("\"{}\"", t.trim_matches(|c: char| !c.is_alphanumeric())));
			// lines to copy, a script, the log of commands
			let code = hints.contains(&format!(": {}", rest.trim())) || ["claude mcp add", "let n ="].iter().any(|c| rest.starts_with(c)) || rest.contains("{\"");
			if !code && !free(&rest) && !named(&rest) && !rest.split("  ").flat_map(|t| t.split(") ")).all(|t| free(t) || named(t)) {
				self.0.entry(t).or_insert_with(|| at.into());
			}
		}
	}
	/// Every menu that is open to a click, too.
	fn menus(&mut self, h: &mut Window, at: &str) {
		let mut l: Vec<&str> = r3d_ui::menus::made_menus().iter().map(|m| m.1).filter(|m| !m.contains('/')).chain(["File", "Edit", "Render", "Window", "Help", "untitled", "More"]).collect();
		l.sort();
		l.dedup();
		for m in l {
			if h.click_text(&format!("⟦{m}⟧")) {
				self.look(h, &format!("{at}, menu {m}"));
				h.key("Esc");
			}
		}
	}
}
#[test]
fn everything_on_the_screen_is_asked_for() {
	let _one = LANGUAGE.lock().unwrap_or_else(|e| e.into_inner());
	let mut h = Window::new(crate::cli::registry(), None, [1600.0, 3000.0], 1.0).unwrap();
	h.silent();
	i18n::set_language(i18n::MARKED);
	let mut l = Bare::default();
	let run = |h: &mut Window, id: &str, p: Json| h.session().run(id, p).unwrap_or_else(|e| panic!("{id}: {e:#}"));
	h.start_scene();
	run(&mut h, "material.new", serde_json::json!({}));
	run(&mut h, "strip.add", serde_json::json!({ "kind": "text" }));
	for e in r3d_ui::editors::LIST {
		h.only(e.id, Json::Null);
		h.frames(2);
		l.look(&mut h, e.id);
		l.menus(&mut h, e.id);
	}
	h.key("F3");
	l.look(&mut h, "palette");
	h.key("Esc");
	const TABS: [&str; 10] = ["render", "output", "scene", "world", "object", "modifiers", "physics", "constraints", "data", "material"];
	for (what, add) in [("mesh", "object.add_mesh"), ("light", "object.add_light"), ("camera", "object.add_camera"), ("curve", "object.add_curve"), ("text", "object.add_text"), ("empty", "object.add_empty"), ("lattice", "object.add_lattice"), ("drawing", "drawing.add")] {
		run(&mut h, add, serde_json::json!({}));
		h.only("properties", Json::Null);
		for tab in TABS {
			h.properties(tab);
			l.look(&mut h, &format!("properties of a {what}, {tab}"));
		}
		h.only("view3d", Json::Null);
		for i in 0..3 {
			h.tab(i);
			l.look(&mut h, &format!("3D view with a {what}, side panel {i}"));
		}
	}
	for m in ["edit", "sculpt", "vertex_paint", "weight_paint", "texture_paint"] {
		run(&mut h, "mode.set", serde_json::json!({ "mode": "object" }));
		run(&mut h, "object.add_mesh", serde_json::json!({}));
		run(&mut h, "mode.set", serde_json::json!({ "mode": m }));
		h.frames(3);
		l.look(&mut h, m);
		l.menus(&mut h, m);
		for i in 0..3 {
			h.tab(i);
			l.look(&mut h, &format!("{m}, side panel {i}"));
		}
	}
	run(&mut h, "mode.set", serde_json::json!({ "mode": "object" }));
	h.only("properties", Json::Null);
	for (k, tab, id) in [(DefKind::Modifier, "modifiers", "modifier.add"), (DefKind::Constraint, "constraints", "constraint.add"), (DefKind::Physics, "physics", "physics.add")] {
		for d in defs::list(k) {
			run(&mut h, "object.add_mesh", serde_json::json!({}));
			if h.session().run(id, serde_json::json!({ "kind": d.id })).is_ok() {
				h.properties(tab);
				l.look(&mut h, &format!("{k:?} {}", d.id));
			}
		}
	}
	i18n::set_language(0);
	let l: Vec<String> = l.0.iter().map(|(t, at)| format!("{}   ({at})", t.replace('\n', "\\n"))).collect();
	assert!(l.is_empty(), "{} texts did not go through tr():\n{}", l.len(), l.join("\n"));
}
#[test]
fn both_languages_are_searched() {
	let _one = LANGUAGE.lock().unwrap_or_else(|e| e.into_inner());
	let reg = crate::cli::registry();
	let first = |q: &str, id: &str| {
		let l: Vec<&str> = r3d_ui::menus::find(&reg, q).iter().take(8).map(|c| c.id).collect();
		assert!(l.contains(&id), "'{q}' finds {l:?}");
	};
	first("light", "object.add_light");
	i18n::set_language(1);
	["isik", "ışık", "IŞIK", "light", "ışık ekle", "add light"].iter().for_each(|q| first(q, "object.add_light"));
	["dondur", "Döndür", "rotate"].iter().for_each(|q| first(q, "node.rotate"));
	assert!(i18n::finds("isik", "Light") && i18n::finds("light", "Light") && !i18n::finds("isik", "Camera"));
	assert_eq!(i18n::lower("IŞIK İÇİN"), "ışık için");
	// what commands and files say
	assert_eq!(i18n::message("no object 'Cube'"), "'Cube' adlı nesne yok");
	assert_eq!(i18n::message("Bevel: the mesh is empty"), "Bevel: the mesh is empty".replace("the mesh is empty", "mesh boş"));
	assert_eq!(i18n::message("something nobody has translated"), "something nobody has translated");
	i18n::set_language(i18n::by_code("de").unwrap());
	["licht", "LICHT", "light", "licht hinzufügen", "licht hinzufugen"].iter().for_each(|q| first(q, "object.add_light"));
	assert!(i18n::finds("grosse", "Size") && i18n::finds(&i18n::fold("größe"), "Size") && i18n::finds("size", "Size"));
	assert_eq!((i18n::tr_in("scene/strips/A/blend", "Normal"), i18n::tr("Normal")), ("Normal", "Normale"));
	assert_eq!(i18n::message("no object 'Cube'"), "kein Objekt 'Cube' vorhanden");
	assert_eq!(i18n::message("Bevel: the mesh is empty"), "Bevel: das Mesh ist leer");
	i18n::set_language(0);
}
/// Chosen in the preferences, the other language is there with the next picture, and back again.
#[test]
fn the_language_changes_at_once() {
	let _one = LANGUAGE.lock().unwrap_or_else(|e| e.into_inner());
	let mut h = Window::new(crate::cli::registry(), None, [1600.0, 950.0], 1.0).unwrap();
	h.silent();
	h.show("preferences");
	let has = |h: &Window, t: &str| h.written().iter().any(|x| x == t);
	assert!(has(&h, "Search") && has(&h, "Navigation"));
	assert!(h.click_text("English") && h.click_text("Türkçe"));
	assert!(has(&h, "Ara") && has(&h, "Gezinme") && !has(&h, "Search"), "{:?}", h.written());
	assert!(h.click_text("Türkçe") && h.click_text("Deutsch"));
	assert!(has(&h, "Suchen") && has(&h, "Navigation") && !has(&h, "Ara"), "{:?}", h.written());
	assert!(h.click_text("Deutsch") && h.click_text("日本語"));
	assert!(!has(&h, "Suchen") && !has(&h, "Search"), "{:?}", h.written());
	assert!(h.click_text("日本語") && h.click_text("English"));
	assert!(has(&h, "Search") && !has(&h, "Ara"));
	i18n::set_language(0);
}
