//! Menus, the command palette, dialogs and messages, all made from the command registry.
use crate::cx::{Cx, Then};
use crate::i18n::{self, fold, tr, tr_in, trf};
use crate::keys;
use crate::theme::{self, DIM};
use crate::widgets;
use egui::{Align2, Color32, Context, FontId, Frame, Key, Margin, Rect, RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2, pos2};
use egui_phosphor::regular as icon;
use r3d_core::Command;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

/// Letters of every command: what people read first, then the rest; without capitals and marks.
type Index = Vec<(&'static str, String, String, String)>;
/// Commands that fit what was typed, the best first. English names are found in every language.
pub fn find<'a>(reg: &'a r3d_core::Registry, q: &str) -> Vec<&'a Command> {
	static INDEX: parking_lot::Mutex<Option<(u8, u64, Index)>> = parking_lot::Mutex::new(None);
	let mut index = INDEX.lock();
	if index.as_ref().is_none_or(|i| (i.0, i.1) != (i18n::language(), reg.stamp())) {
		let l = reg.iter().map(|c| {
			let choices: String = crate::props::all_choices(&c.schema).iter().map(|x| format!(" {x} {}", tr(&crate::props::nice(x)))).collect();
			let menu: String = c.menu.split('/').map(|m| format!(" {}", tr(m))).collect();
			(c.id, fold(tr_in("command", c.label)), fold(&format!("{} {}{menu}", c.label, c.id)), fold(&format!("{} {}{choices}", c.doc, tr(c.doc))))
		});
		*index = Some((i18n::language(), reg.stamp(), l.collect()));
	}
	let q = fold(q);
	let words: Vec<&str> = q.split(|c: char| c.is_whitespace() || c == '.').filter(|w| !w.is_empty()).collect();
	// at the beginning of a word is better than inside
	let hit = |t: &str, w: &str| t.match_indices(w).map(|(i, _)| if i == 0 { 3 } else if t[..i].ends_with([' ', '.', '_', '(']) { 2 } else { 1 }).max().unwrap_or(0);
	let mut l: Vec<(i32, &str)> = index.iter().flat_map(|i| &i.2).filter_map(|(id, name, more, rest)| {
		let mut score = 0;
		for w in &words {
			let n = (hit(name, w) * 4).max(hit(more, w) * 3).max(rest.contains(w) as i32);
			if n == 0 {
				return None;
			}
			score += n;
		}
		Some((name.chars().count() as i32 - score * 100, *id))
	}).collect();
	l.sort();
	l.into_iter().filter_map(|x| reg.get(x.1)).collect()
}
/// Shortcut of a command as the user has it.
pub fn shortcut(cx: &Cx, c: &Command) -> String {
	crate::widgets::key_names(&cx.prefs.keys.get(c.id).map(|k| keys::shown(&[k])).unwrap_or_else(|| keys::shown(&c.keys)))
}
/// An entry of a menu that is put together by hand.
#[derive(Clone, Copy, Debug)]
pub enum Entry {
	/// text (empty: that of the command), command, parameters as JSON
	Do(&'static str, &'static str, &'static str),
	/// another menu; its text is the last part of the path
	Sub(&'static str),
	/// what the view does itself for a key: text, key
	Key(&'static str, &'static str),
	Line,
	/// commands filed under a path that no menu of this context lists
	Rest(&'static str),
}
static MADE: parking_lot::RwLock<Vec<(&'static str, &'static str, &'static [Entry])>> = parking_lot::RwLock::new(Vec::new());
/// Menus of a context (`edit`, `curve` ...; empty = everywhere) by path.
pub fn register_menus(context: &'static str, l: &'static [(&'static str, &'static [Entry])]) {
	MADE.write().extend(l.iter().map(|(p, e)| (context, *p, *e)));
}
/// Every menu made by hand: context, path, entries.
pub fn made_menus() -> Vec<(&'static str, &'static str, &'static [Entry])> {
	crate::editors::register();
	MADE.read().clone()
}
fn made(cx: &Cx, path: &str) -> Option<&'static [Entry]> {
	let c = if cx.own.is_some() { "node" } else { crate::editors::view3d::context(cx) };
	let l = MADE.read();
	l.iter().find(|m| m.1 == path && m.0 == c).or_else(|| l.iter().find(|m| m.1 == path && m.0.is_empty())).map(|m| m.2)
}
/// Belongs to another kind of data than the one being worked on, and could not run.
pub fn foreign(cx: &Cx, c: &Command) -> bool {
	const OWN: [&str; 9] = ["mesh", "uv", "curve", "bone", "armature", "pose", "lattice", "text", "text3d"];
	let k = c.category();
	let mine = match crate::editors::view3d::context(cx) {
		"edit" => ["mesh", "uv"].contains(&k),
		"armature" => ["bone", "armature"].contains(&k),
		"pose" => ["pose", "bone"].contains(&k),
		"object" => k == "object",
		"text" => k == "text3d",
		x => k == x,
	};
	// adding a node belongs to the editors of nodes, which finish their commands themselves
	cx.own.is_none() && c.keys.iter().any(|k| k.starts_with("node:")) || OWN.contains(&k) && !mine && c.available(&cx.s).is_err()
}
/// Entries that other parts put at the top of a menu.
type Extra = fn(&mut Cx, &mut Ui);
static EXTRA: parking_lot::RwLock<Vec<(&'static str, Extra)>> = parking_lot::RwLock::new(Vec::new());
pub fn register_extra(path: &'static str, f: Extra) {
	EXTRA.write().push((path, f));
}
/// Entries of a menu: `Object` lists everything filed under it, with deeper paths as submenus.
pub fn menu(cx: &mut Cx, ui: &mut Ui, path: &str) {
	ui.set_min_width(190.0);
	let extra: Vec<Extra> = EXTRA.read().iter().filter(|e| e.0 == path).map(|e| e.1).collect();
	for f in extra {
		f(cx, ui);
		ui.separator();
	}
	let Some(l) = made(cx, path) else { return filed(cx, ui, path, false) };
	for e in l {
		entry(cx, ui, e, None);
	}
}
/// Text of an entry; None where its command does not exist.
fn text_of(cx: &Cx, e: &Entry) -> Option<String> {
	match e {
		Entry::Do(t, id, _) => cx.s.reg.get(id).map(|c| tr(if t.is_empty() { c.label } else { t }).to_string()),
		Entry::Key(t, _) => Some(tr(t).to_string()),
		Entry::Sub(p) => exists(cx, p).then(|| tr(p.rsplit('/').next().unwrap_or(p)).to_string()),
		_ => None,
	}
}
/// Run an entry the way a click on it does.
fn choose(cx: &mut Cx, e: &Entry) {
	match e {
		Entry::Do(_, id, p) => cx.invoke_with(id, serde_json::from_str(if p.is_empty() { "{}" } else { p }).unwrap_or_default()),
		Entry::Key(_, k) => match cx.area {
			Some(a) => cx.asked = Some((a, "key", Some(json!(k)))),
			None => cx.send = Some(k),
		},
		_ => {}
	}
}
/// `letter`: number of the character that is underlined, because its key picks the entry.
fn entry(cx: &mut Cx, ui: &mut Ui, e: &Entry, letter: Option<usize>) {
	let text = match e {
		Entry::Line => {
			ui.separator();
			return;
		}
		Entry::Rest(p) => return filed(cx, ui, p, true),
		e => match text_of(cx, e) {
			Some(t) => t,
			None => return,
		},
	};
	let line = |ui: &Ui| {
		let mut j = egui::text::LayoutJob::default();
		let f = egui::TextStyle::Button.resolve(ui.style());
		let at = |on: bool| egui::TextFormat { font_id: f.clone(), color: Color32::PLACEHOLDER, underline: if on { egui::Stroke::new(1.0, theme::FAINT) } else { egui::Stroke::NONE }, ..Default::default() };
		for (i, c) in text.chars().enumerate() {
			j.append(c.encode_utf8(&mut [0; 4]), 0.0, at(Some(i) == letter));
		}
		j
	};
	match e {
		Entry::Sub(p) => {
			widgets::menu(ui, line(ui), |ui| scroll(ui, |ui| menu(cx, ui, p)));
		}
		Entry::Key(_, k) => {
			if ui.add(egui::Button::new(line(ui)).shortcut_text(RichText::new(crate::widgets::key_names(k)).color(DIM))).clicked() {
				ui.close();
				choose(cx, e);
			}
		}
		Entry::Do(t, id, p) => {
			let reg = cx.s.reg.clone();
			let Some(c) = reg.get(id) else { return };
			let why = c.available(&cx.s).err();
			let key = if p.is_empty() { shortcut(cx, c) } else { String::new() };
			let r = ui.add_enabled(why.is_none(), egui::Button::new(line(ui)).shortcut_text(RichText::new(key).color(DIM)));
			let r = if t.is_empty() || p.is_empty() { r.on_hover_text(tr(c.doc)) } else { r.on_hover_text(tr_in("command", c.label)) };
			let r = match why {
				Some(w) => r.on_disabled_hover_text(i18n::message(&w)),
				None => r,
			};
			if r.clicked() {
				ui.close();
				choose(cx, e);
			}
			keep_or_drop(cx, &r, t, id, p);
		}
		_ => {}
	}
}
/// What the commands themselves say about where they belong. `rest`: only what no menu made by hand has.
fn filed(cx: &mut Cx, ui: &mut Ui, path: &str, rest: bool) {
	let reg = cx.s.reg.clone();
	let (mut ids, mut paths): (Vec<&str>, Vec<&str>) = Default::default();
	if rest {
		let c = crate::editors::view3d::context(cx);
		let l: Vec<_> = MADE.read().iter().filter(|m| m.0 == c || m.0.is_empty() && !m.1.starts_with("UV Editor")).copied().collect();
		paths.extend(l.iter().map(|m| m.1));
		for e in l.iter().flat_map(|m| m.2) {
			match e {
				Entry::Do(_, id, _) => ids.push(id),
				Entry::Rest(p) | Entry::Sub(p) => paths.push(p),
				_ => {}
			}
		}
	}
	let mut sub: BTreeMap<&str, ()> = BTreeMap::new();
	let mut items: Vec<&Command> = Vec::new();
	for c in reg.iter().filter(|c| !c.menu.is_empty() && !ids.contains(&c.id) && !foreign(cx, c)) {
		if c.menu == path {
			items.push(c);
		} else if let Some(r) = c.menu.strip_prefix(path).and_then(|r| r.strip_prefix('/')) {
			let n = r.split('/').next().unwrap_or(r);
			if !paths.iter().any(|p| p.strip_prefix(path).and_then(|p| p.strip_prefix('/')) == Some(n)) {
				sub.insert(n, ());
			}
		}
	}
	for c in items {
		item(cx, ui, c);
	}
	if !sub.is_empty() {
		ui.separator();
	}
	for s in sub.keys() {
		widgets::menu(ui, tr(s), |ui| scroll(ui, |ui| menu(cx, ui, &format!("{path}/{s}"))));
	}
}
/// Room for a menu that may be long. One opened near the lower edge moves up instead of becoming short.
pub fn scroll(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
	let h = (ui.ctx().content_rect().height() - 60.0).min(900.0);
	ScrollArea::vertical().max_height(h).min_scrolled_height(h).show(ui, add);
}
pub fn item(cx: &mut Cx, ui: &mut Ui, c: &Command) {
	let why = c.available(&cx.s).err();
	let b = egui::Button::new(tr_in("command", c.label)).shortcut_text(RichText::new(shortcut(cx, c)).color(DIM));
	let r = ui.add_enabled(why.is_none(), b).on_hover_text(tr(c.doc));
	let r = match why {
		Some(w) => r.on_disabled_hover_text(i18n::message(&w)),
		None => r,
	};
	if r.clicked() {
		ui.close();
		cx.invoke(c.id);
	}
	keep_or_drop(cx, &r, "", c.id, "");
}
pub const FAVORITES: &str = "Quick Favorites";
/// The right button puts an entry of a menu among the favourites, or takes it out again.
fn keep_or_drop(cx: &mut Cx, r: &egui::Response, text: &str, id: &str, params: &str) {
	if !r.secondary_clicked() {
		return;
	}
	let f = [text, id, params].map(String::from);
	let l = &mut cx.prefs.favorites;
	let had = l.contains(&f);
	if had { l.retain(|x| *x != f) } else { l.push(f) }
	cx.say(tr(if had { "Removed from Quick Favorites" } else { "Added to Quick Favorites (Q)" }));
}
/// What Q opens.
pub fn favorites(cx: &mut Cx, ui: &mut Ui) {
	let reg = cx.s.reg.clone();
	for [t, id, p] in cx.prefs.favorites.clone() {
		let Some(c) = reg.get(&id) else { continue };
		let why = c.available(&cx.s).err();
		let r = ui.add_enabled(why.is_none(), egui::Button::new(tr(if t.is_empty() { c.label } else { &t })));
		let r = match why {
			Some(w) => r.on_disabled_hover_text(w),
			None => r.on_hover_text(tr(c.doc)),
		};
		if r.clicked() {
			ui.close();
			cx.invoke_with(&id, serde_json::from_str(&p).unwrap_or_else(|_| json!({})));
		}
		keep_or_drop(cx, &r, &t, &id, &p);
	}
	if cx.prefs.favorites.is_empty() {
		ui.label(RichText::new(tr("Right-click an entry of a menu to put it here")).color(DIM));
	}
}
/// Which menus exist below the top level, for the header of an editor.
pub fn exists(cx: &Cx, path: &str) -> bool {
	// commands that are in no menu have an empty path, which is no menu
	!path.is_empty() && (made(cx, path).is_some() || cx.s.reg.iter().any(|c| c.menu == path || c.menu.starts_with(path) && c.menu.as_bytes().get(path.len()) == Some(&b'/')))
}

/// The menus of the program itself: File, Edit, Render, Window, Help.
pub fn main(cx: &mut Cx, ui: &mut Ui, name: &str) {
	ui.set_min_width(200.0);
	match name {
		"File" => {
			// what the entries send as keys is for the window, not for the editor drawn last
			cx.area = None;
			if !cx.prefs.recent.is_empty() {
				widgets::menu(ui, tr("Open Recent"), |ui| recent(cx, ui));
			}
			let kept = cx.s.autosaves();
			if !kept.is_empty() {
				widgets::menu(ui, tr("Automatic Saves"), |ui| {
					for (p, t) in kept.iter().take(10) {
						let ago = t.elapsed().map_or(0, |d| d.as_secs() / 60);
						let ago = if ago < 120 { trf("{} min", &[&ago]) } else { trf("{} h", &[&(ago / 60)]) };
						let name = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
						if ui.add(egui::Button::new(name).shortcut_text(RichText::new(ago).color(DIM))).on_hover_text(p.display().to_string()).clicked() {
							cx.leave = Some(Then::Run("file.recover", json!({ "path": p })));
						}
					}
				});
			}
			menu(cx, ui, "File");
		}
		"Edit" => {
			cx.area = None;
			menu(cx, ui, "Edit");
		}
		"Render" => menu(cx, ui, "Render"),
		"Window" => {
			if let Some(k) = widgets::editor_list(ui, "") {
				cx.show_editor = Some(k);
				ui.close();
			}
			ui.separator();
			window_looks(cx, ui);
		}
		_ => {
			if ui.button(format!("{}  {}", icon::ROCKET_LAUNCH, tr("Start Page"))).clicked() {
				cx.greet = true;
			}
			if ui.button(format!("{}  {}", icon::KEYBOARD, tr("Shortcuts"))).clicked() {
				cx.show_editor = Some("shortcuts");
			}
			if ui.button(format!("{}  {}", icon::INFO, tr("About"))).clicked() {
				cx.say(format!("{} {} — {}", r3d_core::APP_NAME, r3d_core::VERSION, cx.gpu.info.name));
			}
		}
	}
}
/// What the window has round its editors.
pub fn window_looks(cx: &mut Cx, ui: &mut Ui) {
	widgets::check(ui, &mut cx.prefs.all_tabs, tr("Tabs Everywhere")).on_hover_text(tr("Shows the names of all editors as tabs, so that they can be moved with the mouse"));
	if widgets::check(ui, &mut cx.prefs.system_title, tr("Title Bar of the System")).changed() {
		ui.send_viewport_cmd(egui::ViewportCommand::Decorations(cx.prefs.system_title));
	}
}
/// Files that were open before.
pub fn recent(cx: &mut Cx, ui: &mut Ui) {
	for p in cx.prefs.recent.clone() {
		let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
		if ui.button(name).on_hover_text(p.display().to_string()).clicked() {
			cx.leave = Some(Then::Run("file.open", json!({ "path": p })));
		}
	}
}

/// Commands that read or write files get their path from a dialog. None: not such a command. Some(None): cancelled.
pub fn file_params(cx: &Cx, c: &Command) -> Option<Option<Json>> {
	let need = c.schema["properties"].get("path").is_some() && (c.id.starts_with("file.") || c.id.starts_with("svg.") || c.id.starts_with("lottie.") || c.id == "drawing.export_image" || c.schema["required"].as_array().is_some_and(|r| r.iter().any(|x| x == "path")));
	let strip = ["add_files", "add_movie", "add_sound", "add_image", "add_subtitles", "replace", "picture", "mixdown", "export"].iter().any(|k| c.id.strip_prefix("strip.") == Some(k));
	if !need && !strip {
		return None;
	}
	if c.id == "file.save" && cx.s.path.is_some() {
		return Some(Some(json!({})));
	}
	let save = c.id.contains("save") || c.id.contains("export") || matches!(c.id, "strip.picture" | "strip.mixdown");
	let mut d = crate::dialog::Files::new(tr_in("command", c.label));
	if let Some(p) = cx.s.path.as_ref().and_then(|p| p.parent()) {
		d = d.directory(p);
	}
	let list: &[(&str, &[&str])] = match c.id {
		"file.open" | "file.save" | "file.save_copy" | "file.append" => &[("Rust3D", &["r3d"])],
		"svg.import" | "svg.export" => &[("SVG", &["svg"])],
		id if id.starts_with("lottie.") => &[("Lottie", &["json"])],
		"drawing.export_image" | "strip.picture" => &[("PNG", &["png"])],
		"strip.add_files" | "strip.replace" => &[("Films, pictures, sounds", &["mp4", "mov", "mkv", "avi", "webm", "m4v", "wmv", "png", "jpg", "jpeg", "webp", "tif", "tiff", "exr", "hdr", "tga", "bmp", "wav", "mp3", "ogg", "flac", "m4a", "aac", "wma"]), ("*", &["*"])],
		"strip.add_movie" => &[("Films", &["mp4", "mov", "mkv", "avi", "webm", "m4v", "wmv"]), ("*", &["*"])],
		"strip.add_sound" => &[("Sounds", &["wav", "mp3", "ogg", "flac", "m4a", "aac", "wma", "mp4"]), ("*", &["*"])],
		"strip.add_image" => &[("Pictures", &["png", "jpg", "jpeg", "webp", "tif", "tiff", "exr", "hdr", "tga", "bmp"]), ("*", &["*"])],
		"strip.add_subtitles" => &[("Subtitles", &["srt"])],
		"strip.mixdown" => &[("WAV", &["wav"])],
		"strip.export" => &[("MP4", &["mp4"])],
		id if id.contains("json") => &[("JSON", &["json"])],
		"file.import" => &[("3D", &["blend", "glb", "gltf", "vrm", "fbx", "usd", "usda", "usdc", "usdz", "abc", "obj", "stl", "3mf", "ply", "r3d"]), ("*", &["*"])],
		id if id.contains("svg") => &[("SVG", &["svg"])],
		"file.export_game" => &[("GLB (Godot, web)", &["glb"]), ("FBX (Unity, Unreal)", &["fbx"]), ("glTF", &["gltf"])],
		id if id.contains("export") => &[("GLB", &["glb"]), ("glTF", &["gltf"]), ("OBJ", &["obj"]), ("FBX", &["fbx"]), ("BLEND", &["blend"]), ("STL", &["stl"]), ("3MF", &["3mf"]), ("PLY", &["ply"]), ("USD", &["usdc"]), ("USD text", &["usda"]), ("USDZ", &["usdz"]), ("Alembic", &["abc"])],
		_ => &[("*", &["*"])],
	};
	for (n, e) in list {
		d = d.filter(tr(n), e);
	}
	if c.id == "strip.add_files" {
		return Some(d.open_many().map(|l| json!({ "paths": l })));
	}
	let p = if save {
		let ext = list[0].1[0];
		let name = cx.s.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or("untitled".into());
		d.name(if ext == "*" { name } else { format!("{name}.{ext}") }).save()
	} else {
		d.open()
	};
	Some(p.map(|p| json!({ "path": p })))
}

#[derive(Default)]
pub struct Palette {
	query: String,
	at: usize,
}
/// F3: type a few letters of any command.
pub fn palette(cx: &mut Cx, ctx: &Context) {
	let Some(mut p) = cx.palette.take() else { return };
	let reg = cx.s.reg.clone();
	let mut list: Vec<&Command> = if p.query.is_empty() {
		cx.s.log.iter().rev().filter_map(|l| reg.get(&l.id)).filter(|c| c.id != "prop.set").fold(Vec::new(), |mut v: Vec<&Command>, c| {
			if v.len() < 12 && !v.iter().any(|x| x.id == c.id) {
				v.push(c);
			}
			v
		})
	} else {
		find(&reg, &p.query)
	};
	// what cannot be done now comes last and says why
	let mut off: Vec<(&Command, String)> = Vec::new();
	list.retain(|c| c.available(&cx.s).map_err(|e| off.push((c, e))).is_ok());
	off.truncate(if p.query.is_empty() { 0 } else { 12 });
	let used = !list.is_empty();
	if p.query.is_empty() && !used {
		// a new window: what most work begins with
		list.extend(["object.add_mesh", "object.add_light", "modifier.add", "material.new", "anim.insert_key", "file.import", "render.still"].iter().filter_map(|id| reg.get(id)).filter(|c| c.available(&cx.s).is_ok()));
	}
	list.truncate(60);
	let (mut run, mut close) = (None, false);
	ctx.input_mut(|i| {
		if i.consume_key(egui::Modifiers::NONE, Key::ArrowDown) {
			p.at += 1;
		}
		if i.consume_key(egui::Modifiers::NONE, Key::ArrowUp) {
			p.at = p.at.saturating_sub(1);
		}
		close = i.key_pressed(Key::Escape);
		if i.key_pressed(Key::Enter) {
			run = list.get(p.at).map(|c| c.id);
			close = true;
		}
	});
	p.at = p.at.min(list.len().saturating_sub(1));
	let all = ctx.content_rect();
	let w = egui::Area::new(egui::Id::unique("palette")).order(egui::Order::Foreground).anchor(Align2::CENTER_TOP, Vec2::new(0.0, (all.height() * 0.13).min(120.0))).show(ctx, |ui| Frame::window(ui.style()).inner_margin(0).show(ui, |ui| {
		ui.set_width(560.0f32.min(all.width() - 40.0));
		ui.spacing_mut().item_spacing.y = 0.0;
		let head = ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 46.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
			ui.add_space(14.0);
			ui.label(RichText::new(icon::MAGNIFYING_GLASS).size(17.0).color(DIM));
			let r = ui.add_sized([ui.available_width() - 56.0, 46.0], TextEdit::singleline(&mut p.query).hint_text(tr("What do you want to do?")).font(FontId::proportional(15.0)).frame(Frame::NONE).align(egui::Align2::LEFT_CENTER));
			r.request_focus();
			if r.changed() {
				p.at = 0;
			}
			widgets::keycaps(ui, "Esc");
		}).response.rect;
		ui.painter().hline(ui.max_rect().x_range(), head.bottom(), Stroke::new(1.0, theme::LINE));
		if p.query.is_empty() || list.is_empty() && off.is_empty() {
			ui.add_space(8.0);
			ui.horizontal(|ui| {
				ui.add_space(14.0);
				ui.label(RichText::new(tr(if list.is_empty() { "Nothing has this name" } else if used { "Used Last" } else { "To Begin With" })).size(11.0).color(theme::FAINT));
			});
			ui.add_space(if list.is_empty() { 8.0 } else { 2.0 });
		}
		let high = (all.height() * 0.55).clamp(120.0, 420.0);
		ScrollArea::vertical().max_height(high).min_scrolled_height(high).show(ui, |ui| {
			Frame::new().inner_margin(Margin::symmetric(6, 5)).show(ui, |ui| {
				for (i, c) in list.iter().enumerate() {
					let r = found(cx, ui, c, i == p.at, true);
					if i == p.at && ctx.input(|i| i.key_down(Key::ArrowDown) || i.key_down(Key::ArrowUp)) {
						r.scroll_to_me(None);
					}
					if r.on_hover_text(tr(c.doc)).clicked() {
						run = Some(c.id);
						close = true;
					}
				}
				for (c, why) in &off {
					found(cx, ui, c, false, false).on_hover_text(i18n::message(why));
				}
			});
		});
	}));
	if ctx.input(|i| i.pointer.any_pressed())
		&& !ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| w.response.rect.contains(p))
	{
		close = true;
	}
	if !close {
		cx.palette = Some(p);
	}
	if let Some(id) = run {
		cx.invoke(id);
	}
}
/// A line of the palette: where the command belongs, its name, its key.
fn found(cx: &Cx, ui: &mut Ui, c: &Command, on: bool, ready: bool) -> egui::Response {
	let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
	resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, c.label));
	if !ui.is_rect_visible(r) {
		return resp;
	}
	if on || ready && resp.hovered() {
		ui.painter().rect_filled(r, theme::ROUND, if on { theme::TINT } else { theme::FIELD });
	}
	let place = c.menu.split('/').next().filter(|m| !m.is_empty()).unwrap_or(c.category());
	ui.painter().text(pos2(r.left() + 17.0, r.center().y), Align2::CENTER_CENTER, sign(c), FontId::proportional(15.0), if on { theme::ACCENT } else if ready { DIM } else { theme::FAINT });
	let key = shortcut(cx, c);
	let mut right = r.right() - 9.0;
	if !key.is_empty() {
		right -= widgets::caps_width(ui, &key);
		let mut k = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(right, r.top()), r.max)).layout(egui::Layout::left_to_right(egui::Align::Center)));
		widgets::keycaps(&mut k, &key);
	}
	let p = ui.painter();
	let place = tr(&crate::props::nice(place)).to_string();
	let g = p.layout_no_wrap(place, FontId::proportional(11.0), theme::FAINT);
	let at = right.min(r.right() - 110.0) - g.size().x - 10.0;
	p.with_clip_rect(Rect::from_min_max(r.min, pos2(at - 8.0, r.bottom())).intersect(ui.clip_rect())).text(pos2(r.left() + 34.0, r.center().y), Align2::LEFT_CENTER, tr_in("command", c.label), FontId::proportional(13.0), if on { theme::BRIGHT } else if ready { theme::TEXT } else { theme::FAINT });
	p.galley(pos2(at, r.center().y - g.size().y * 0.5), g, theme::FAINT);
	resp
}
/// Sign of a command by what it works on.
pub fn sign(c: &Command) -> &'static str {
	match c.category() {
		"object" | "collection" | "data" | "lattice" => icon::CUBE,
		"mesh" | "shape_key" | "multires" => icon::POLYGON,
		"curve" | "shape" => icon::BEZIER_CURVE,
		"text" | "text3d" | "font" | "callout" => icon::TEXT_T,
		"modifier" => icon::WRENCH,
		"material" | "palette" => icon::SPHERE,
		"node" | "nodes" => icon::GRAPH,
		"uv" => icon::GRID_NINE,
		"sculpt" => icon::HAND_GRABBING,
		"paint" | "weights" => icon::PAINT_BRUSH,
		"anim" | "action" | "driver" | "nla" | "marker" | "frame" | "motion" => icon::DIAMONDS_FOUR,
		"armature" | "bone" | "pose" | "constraint" | "rig" => icon::BONE,
		"physics" | "force" | "sim" | "rigid" | "fluid" => icon::WIND,
		"render" | "view" => icon::VIDEO_CAMERA,
		"comp" => icon::STACK,
		"strip" => icon::FILM_STRIP,
		"track" => icon::CROSSHAIR,
		"drawing" | "stroke" | "svg" | "lottie" | "layer" => icon::PENCIL,
		"asset" | "library" => icon::BOOKS,
		"file" => icon::FILE,
		"edit" => icon::ARROW_U_UP_LEFT,
		"scene" | "world" => icon::FILM_SLATE,
		"image" | "bake" => icon::IMAGE,
		"mode" => icon::SWAP,
		"addon" => icon::CODE,
		_ => icon::COMMAND,
	}
}

/// Ask for parameters a command cannot do without. `there`: it asked already when the frame began, so that Enter is an answer
/// to it and not what has opened it.
pub fn ask(cx: &mut Cx, ctx: &Context, there: bool) {
	let Some(mut a) = cx.ask.take() else { return };
	let reg = cx.s.reg.clone();
	let Some(c) = reg.get(a.id) else { return };
	let mut p = Cx::map(&a.params);
	crate::props::offer(cx, &c.schema);
	let (mut go, mut stop) = (false, false);
	let r = egui::Modal::new(egui::Id::unique("ask")).show(ctx, |ui| {
		ui.set_width(340.0);
		ui.horizontal(|ui| {
			ui.label(RichText::new(sign(c)).size(18.0).color(theme::ACCENT));
			ui.label(theme::title(tr_in("command", c.label), 15.0));
		});
		ui.label(RichText::new(tr(c.doc)).color(DIM));
		ui.add_space(8.0);
		crate::props::form(ui, &c.schema, &mut p);
		ui.add_space(10.0);
		ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
			go = widgets::main_button(ui, tr("OK")).clicked() || there && ui.input(|i| i.key_pressed(Key::Enter));
			stop = ui.add(egui::Button::new(tr("Cancel")).min_size(Vec2::new(0.0, 28.0))).clicked();
		});
	});
	a.params = Json::Object(p);
	if go {
		cx.run(a.id, a.params);
	} else if !stop && !r.should_close() {
		cx.ask = Some(a);
	}
}

/// What becomes of unsaved work. None: that is not said yet. `there`: the question was on the screen before this frame.
pub fn unsaved(cx: &Cx, ctx: &Context, there: bool) -> Option<Unsaved> {
	let name = cx.s.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or(tr("untitled").into());
	let mut said = None;
	let r = egui::Modal::new(egui::Id::unique("unsaved")).show(ctx, |ui| {
		ui.set_width(360.0);
		ui.horizontal(|ui| {
			ui.label(RichText::new(icon::FLOPPY_DISK).size(18.0).color(theme::ACCENT));
			ui.label(theme::title(tr("Save the changes first?"), 15.0));
		});
		ui.label(RichText::new(trf("What changed in {} since it was last saved is lost otherwise.", &[&name])).color(DIM));
		ui.add_space(12.0);
		ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
			// Enter presses the button that Tab went to
			let enter = there && ui.input(|i| i.key_pressed(Key::Enter)) && ui.memory(|m| m.focused().is_none());
			let small = |ui: &mut Ui, t| ui.add(egui::Button::new(t).min_size(Vec2::new(0.0, 28.0))).clicked();
			if widgets::main_button(ui, tr("Save")).clicked() || enter {
				said = Some(Unsaved::Save);
			}
			if small(ui, tr("Don't Save")) {
				said = Some(Unsaved::Drop);
			}
			if small(ui, tr("Cancel")) {
				said = Some(Unsaved::Stay);
			}
		});
	});
	said.or((there && r.should_close()).then_some(Unsaved::Stay))
}
pub enum Unsaved {
	Save,
	Drop,
	Stay,
}

/// A menu at the pointer (Shift+A and the like).
pub fn popup(cx: &mut Cx, ctx: &Context) {
	let Some((path, at)) = cx.popup.clone() else {
		cx.popup_area = None;
		return;
	};
	cx.area = cx.popup_area;
	let id = egui::Id::unique("popup menu");
	let mut keep = true;
	// letters pick entries, as the underlines say; Enter takes what was taken last time
	let list = made(cx, &path).unwrap_or_default();
	let mut used: Vec<char> = Vec::new();
	let letters: Vec<Option<usize>> = list.iter().map(|e| text_of(cx, e).and_then(|t| t.chars().enumerate().find(|(_, c)| c.is_ascii_alphanumeric() && !used.contains(&c.to_ascii_lowercase())).map(|(i, c)| { used.push(c.to_ascii_lowercase()); i }))).collect();
	let mut hit = None;
	for p in std::mem::take(&mut cx.menu_keys) {
		if p.key == Key::Enter {
			hit = cx.taken.iter().find(|t| t.0 == path).map(|t| t.1);
		} else if !p.mods.ctrl && !p.mods.alt {
			let c = p.key.symbol_or_name().chars().next().map(|c| c.to_ascii_lowercase());
			hit = hit.or(used.iter().position(|u| Some(*u) == c && p.key.symbol_or_name().chars().count() == 1).and_then(|n| letters.iter().enumerate().filter(|l| l.1.is_some()).nth(n)).map(|l| l.0));
		}
	}
	if let Some((i, e)) = hit.and_then(|i| list.get(i).map(|e| (i, e))) {
		if let Entry::Sub(p) = e {
			cx.popup = Some((p.to_string(), at));
			ctx.request_repaint();
			return;
		}
		cx.popup = None;
		cx.taken.retain(|t| t.0 != path);
		cx.taken.push((path, i));
		return choose(cx, e);
	}
	let r = egui::Popup::new(id, ctx.clone(), at, egui::LayerId::new(egui::Order::Foreground, id)).open(true).kind(egui::PopupKind::Menu).layout(egui::Layout::top_down_justified(egui::Align::Min)).style(widgets::menu_look).info(widgets::menu_info()).close_behavior(egui::PopupCloseBehavior::IgnoreClicks).show(|ui| {
		title(ui, tr(path.rsplit('/').next().unwrap_or(&path)));
		ui.separator();
		if list.is_empty() {
			menu(cx, ui, &path);
		} else {
			ui.set_min_width(190.0);
			for (e, l) in list.iter().zip(&letters) {
				entry(cx, ui, e, *l);
			}
			// what depends on the scene comes below
			let more: Vec<Extra> = EXTRA.read().iter().filter(|e| e.0 == path).map(|e| e.1).collect();
			more.iter().for_each(|f| f(cx, ui));
		}
		// the frame inside is not what an entry closes
		keep = !ui.will_parent_close();
	});
	if !keep || r.is_some_and(|r| left(ctx, r.response.rect)) || ctx.input(|i| i.key_pressed(Key::Escape)) || cx.popup.as_ref().is_some_and(|p| p.0 != path) {
		cx.popup = None;
	}
}
/// The mouse was pressed beside a menu at the pointer that covers `r`, and not in one of its submenus or the list of a box in it:
/// they lie above everything else, and egui counts submenus nowhere.
pub fn left(ctx: &Context, r: Rect) -> bool {
	let Some(p) = ctx.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos())) else { return false };
	!p.is_some_and(|p| r.expand(4.0).contains(p) || ctx.layer_id_at(p).is_some_and(|l| l.order == egui::Order::Foreground)) && !egui::Popup::is_any_open(ctx)
}
/// First line of a menu that opens at the pointer: what it is about.
pub fn title(ui: &mut Ui, t: &str) {
	ui.horizontal(|ui| {
		ui.add_space(8.0);
		ui.label(RichText::new(t).font(FontId::new(11.5, theme::medium())).color(DIM));
	});
}
/// A menu at a place on the screen. False when it was closed: something was chosen, a click beside it, Esc.
pub fn open_at(ctx: &Context, id: egui::Id, at: egui::Pos2, add: impl FnOnce(&mut Ui)) -> bool {
	let mut open = true;
	egui::Popup::new(id, ctx.clone(), at, egui::LayerId::new(egui::Order::Foreground, id))
		.kind(egui::PopupKind::Menu)
		.layout(egui::Layout::top_down_justified(egui::Align::Min))
		.style(widgets::menu_look)
		.info(widgets::menu_info())
		.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
		.open_bool(&mut open)
		.show(add);
	open
}

/// One command with different parameters to choose from.
pub struct Choices {
	pub title: String,
	/// text, command, parameters
	pub list: Vec<(String, &'static str, Json)>,
	pub at: egui::Pos2,
	/// chosen with the arrow keys
	pub cursor: Option<usize>,
	/// the editor that runs it
	pub owner: egui::Id,
}
pub fn choices(cx: &mut Cx, ctx: &Context) {
	let Some(mut c) = cx.choices.take() else { return };
	let id = egui::Id::unique("choices");
	let n = c.list.len();
	let (up, down, enter, esc, pressed) = ctx.input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown), i.key_pressed(Key::Enter), i.key_pressed(Key::Escape), i.pointer.any_pressed()));
	if down {
		c.cursor = Some(c.cursor.map_or(0, |i| (i + 1) % n));
	}
	if up {
		c.cursor = Some(c.cursor.map_or(n - 1, |i| (i + n - 1) % n));
	}
	let mut hit = c.cursor.filter(|_| enter);
	let r = egui::Popup::new(id, ctx.clone(), c.at, egui::LayerId::new(egui::Order::Foreground, id)).open(true).kind(egui::PopupKind::Menu).layout(egui::Layout::top_down_justified(egui::Align::Min)).style(widgets::menu_look).close_behavior(egui::PopupCloseBehavior::IgnoreClicks).show(|ui| {
		ui.set_min_width(130.0);
		title(ui, &c.title);
		ui.separator();
		ScrollArea::vertical().max_height(480.0).show(ui, |ui| {
			for (i, x) in c.list.iter().enumerate() {
				if ui.selectable_label(c.cursor == Some(i), &x.0).clicked() {
					hit = Some(i);
				}
			}
		});
	});
	if let Some(i) = hit {
		let x = c.list.swap_remove(i);
		cx.asked = Some((c.owner, x.1, Some(x.2)));
		ctx.request_repaint();
		return;
	}
	let outside = pressed && r.is_some_and(|r| !ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| r.response.rect.expand(4.0).contains(p)));
	if !esc && !outside {
		cx.choices = Some(c);
	}
}

/// Parameters of the last command, to be changed afterwards.
pub fn adjust(cx: &mut Cx, ui: &mut Ui, area: egui::Rect) {
	let Some(l) = &cx.last else { return };
	let reg = cx.s.reg.clone();
	let Some(c) = reg.get(l.id) else { return };
	if c.schema["properties"].as_object().is_none_or(|p| p.is_empty()) {
		return;
	}
	let mut p = Cx::map(&l.params);
	crate::props::offer(cx, &c.schema);
	let mut changed = false;
	let mut at = None;
	egui::Area::new(ui.scope_id().with("adjust")).fixed_pos(area.left_bottom()).pivot(Align2::LEFT_BOTTOM).constrain_to(area).show(ui.ctx(), |ui| {
		widgets::float().inner_margin(Margin::symmetric(10, 5)).show(ui, |ui| {
			ui.set_width(240.0);
			// one command moves, turns and scales
			let title = if c.id.ends_with(".transform") { if p.contains_key("translate") { "Move" } else if p.contains_key("scale") { "Scale" } else { "Rotate" } } else { c.label };
			let id = ui.make_persistent_id("adjust");
			let mut st = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
			if let Some(on) = cx.unfold.take() {
				st.set_open(on);
			}
			let (h, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::click());
			if r.clicked() {
				st.toggle(ui);
			}
			let hot = r.hovered();
			let k = st.openness(ui.ctx());
			let q = ui.painter();
			q.text(pos2(h.left() + 7.0, h.center().y), Align2::CENTER_CENTER, sign(c), FontId::proportional(14.0), theme::ACCENT);
			q.text(pos2(h.left() + 21.0, h.center().y), Align2::LEFT_CENTER, tr(title), FontId::new(12.5, theme::medium()), if hot { theme::BRIGHT } else { theme::TEXT });
			crate::props::arrow(q, pos2(h.right() - 7.0, h.center().y), k, DIM);
			widgets::tip(r, tr("Adjust Last Operation"), "F9", tr(c.doc));
			st.show_body_unindented(ui, |ui| {
				ui.add_space(4.0);
				ScrollArea::vertical().max_height((area.height() * 0.5).max(80.0)).show(ui, |ui| changed = crate::props::form(ui, &c.schema, &mut p));
				ui.add_space(4.0);
			});
			cx.unfolded = k > 0.5;
			at = Some(h);
		});
	});
	if let Some(r) = at {
		cx.spot("adjust", r);
	}
	if changed {
		cx.redo_last(Json::Object(p));
	}
}

/// A long command is at work: how far it is, and a way to stop it. Nothing else can be done meanwhile.
pub fn working(cx: &mut Cx, ctx: &Context) {
	let Some(w) = &cx.work else { return };
	if cx.presses.iter().any(|p| p.key == egui::Key::Escape) {
		r3d_core::progress::stop();
	}
	cx.presses.clear();
	ctx.request_repaint_after(std::time::Duration::from_millis(60));
	let all = ctx.content_rect();
	egui::Area::new(egui::Id::unique("work-shade")).order(egui::Order::Foreground).fixed_pos(all.min).show(ctx, |ui| {
		ui.allocate_rect(all, egui::Sense::click_and_drag());
		// short ones do not make the window flicker
		if w.since.elapsed().as_millis() > 250 {
			ui.painter().rect_filled(all, 0.0, Color32::from_black_alpha(110));
		}
	});
	if w.since.elapsed().as_millis() < 250 {
		return;
	}
	egui::Area::new(egui::Id::unique("work")).order(egui::Order::Tooltip).anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO).show(ctx, |ui| {
		Frame::window(ui.style()).inner_margin(16).show(ui, |ui| {
			ui.set_width(320.0);
			let part = r3d_core::progress::share();
			ui.horizontal(|ui| {
				ui.label(theme::title(tr(w.label), 13.5));
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(RichText::new(format!("{:.0} %", part * 100.0)).color(theme::ACCENT)));
			});
			ui.add_space(4.0);
			ui.add(egui::ProgressBar::new(part).desired_height(6.0).fill(theme::ACCENT).corner_radius(3));
			ui.add_space(6.0);
			ui.horizontal(|ui| {
				ui.label(egui::RichText::new(format!("{:.0} s", w.since.elapsed().as_secs_f32())).color(DIM));
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| if ui.button(tr("Stop")).on_hover_text("Esc").clicked() { r3d_core::progress::stop() });
			});
		});
	});
}
pub fn toasts(cx: &mut Cx, ctx: &Context) {
	cx.toasts.retain(|t| t.0.elapsed().as_secs_f32() < if t.1 { 7.0 } else { 3.0 });
	if cx.toasts.is_empty() {
		return;
	}
	ctx.request_repaint_after(std::time::Duration::from_millis(250));
	egui::Area::new(egui::Id::unique("toasts")).anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -66.0)).interactable(false).order(egui::Order::Tooltip).show(ctx, |ui| {
		for (_, bad, m) in cx.toasts.iter().rev().take(4).rev() {
			let c = if *bad { theme::ERROR } else { theme::ACCENT };
			widgets::float().stroke(Stroke::new(1.0, if *bad { theme::ERROR.gamma_multiply(0.6) } else { theme::EDGE })).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
				ui.set_max_width(620.0);
				ui.horizontal_top(|ui| {
					ui.label(RichText::new(if *bad { icon::WARNING_CIRCLE } else { icon::CHECK_CIRCLE }).size(15.0).color(c));
					ui.add(egui::Label::new(RichText::new(m).color(theme::BRIGHT)).wrap());
				});
			});
		}
	});
}
