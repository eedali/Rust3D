//! What add-ons show in the window: panels drawn from the list their functions return, and their place in the preferences.
use crate::cx::Cx;
use crate::i18n::{message, tr, tr_in, trf};
use crate::props;
use crate::theme;
use egui::{RichText, TextEdit, Ui};
use egui_phosphor::regular as icon;
use r3d_addon::{Addon, Place};
use r3d_core::reflect::seg;
use serde_json::{Map, Value as Json, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// What add-ons were told about last.
#[derive(Default)]
pub(crate) struct Told {
	frame: Option<f64>,
	/// render jobs that are not done
	jobs: BTreeSet<u32>,
	/// project whose add-ons were announced, with their names, and the version of the list
	project: (Option<PathBuf>, String),
	list: u64,
	/// what is wrong with add-ons
	wrong: Vec<String>,
}

/// Once per frame: take in what is new, and call handlers of events.
pub fn tend(cx: &mut Cx) {
	r3d_addon::tend(&mut cx.s);
	let Some(h) = r3d_addon::of(&cx.s) else { return };
	if std::mem::replace(&mut cx.told.list, h.version()) != h.version() {
		announce(cx, &h);
	}
	if cx.busy() {
		return;
	}
	let f = cx.s.doc.active_scene().frame;
	if !cx.playing() && cx.told.frame.replace(f).is_some_and(|o| o != f) {
		cx.s.event("frame");
	}
	let jobs = cx.s.ext::<r3d_render::Studio>().jobs.clone();
	let (mut on, mut done) = (BTreeSet::new(), false);
	for j in jobs {
		let p = j.progress.lock();
		if !p.finished {
			on.insert(j.id);
		} else if cx.told.jobs.contains(&j.id) && p.error.is_none() {
			// bakes are jobs too, but they make no pictures
			done |= p.picture.is_some() || p.done.iter().any(|d| d.1.is_some());
		}
	}
	cx.told.jobs = on;
	if done {
		cx.s.event("render_done");
	}
	if let Some(e) = r3d_addon::event(&cx.s) {
		cx.run("addon.event", e);
		// what a handler does to the playhead is not news
		cx.told.frame = Some(cx.s.doc.active_scene().frame);
	}
}
/// Say once that a project has add-ons that want to run, or that one does not work.
fn announce(cx: &mut Cx, h: &r3d_addon::Host) {
	let l = h.list();
	let wrong: Vec<String> = l.iter().filter(|a| a.on && !a.error.is_empty()).map(|a| format!("{}: {}", a.key(), a.error)).collect();
	let old = std::mem::replace(&mut cx.told.wrong, wrong.clone());
	wrong.iter().filter(|w| !old.contains(w)).for_each(|w| cx.fail(w));
	let l: Vec<String> = l.into_iter().filter(|a| a.place == Place::Project && !a.on).map(|a| a.name).collect();
	let now = (cx.s.path.clone(), l.join(", "));
	if !now.1.is_empty() && cx.told.project != now {
		cx.say(trf("Add-ons of this project want to run: {}. Look at them in the Preferences", &[&now.1]));
	}
	cx.told.project = now;
}

/// Tabs add-ons have in the side panel of the 3D view.
pub fn tabs(cx: &Cx) -> Vec<String> {
	let Some(h) = r3d_addon::of(&cx.s) else { return Vec::new() };
	let mut l: Vec<String> = Vec::new();
	for (_, p) in h.panels(&cx.s, "view3d") {
		if !l.contains(&p.tab) {
			l.push(p.tab);
		}
	}
	l
}
/// The panels of a tab of the 3D view or of the properties.
pub fn panels(cx: &mut Cx, ui: &mut Ui, editor: &str, tab: &str) {
	let Some(h) = r3d_addon::of(&cx.s) else { return };
	for (key, p) in h.panels(&cx.s, editor).into_iter().filter(|p| p.1.tab == tab) {
		let x = h.panel(&cx.s, &key, &p.title);
		ui.push_id((&key, "add-on"), |ui| {
			props::panel(ui, &p.title, true, |ui| {
				if let Some(e) = &x.error {
					ui.label(RichText::new(e).color(theme::ERROR));
				}
				draw(cx, ui, &x.items);
			});
		});
	}
}
fn draw(cx: &mut Cx, ui: &mut Ui, l: &[Json]) {
	for (n, i) in l.iter().enumerate() {
		ui.push_id(n, |ui| one(cx, ui, i));
	}
}
fn one(cx: &mut Cx, ui: &mut Ui, i: &Json) {
	let text = i["text"].as_str();
	if let Some(t) = i["label"].as_str() {
		ui.add(egui::Label::new(message(t)).wrap());
	} else if let Some(p) = i["prop"].as_str() {
		let info = p.rsplit_once('/').and_then(|(up, last)| cx.s.doc.describe(up).ok()?.into_iter().find(|i| seg(&i.name) == last));
		match info {
			Some(mut info) => {
				if let Some(t) = text {
					info.label = t.into();
				}
				props::row(cx, ui, p, &info);
			}
			// the panel is a moment behind, or the path is wrong
			None => drop(ui.label(RichText::new(p).color(theme::DIM)).on_hover_text(tr("There is no such property"))),
		}
	} else if let Some(id) = i["button"].as_str() {
		run(cx, ui, id, text, i["params"].clone());
	} else if let Some(id) = i["fields"].as_str() {
		let reg = cx.s.reg.clone();
		let Some(c) = reg.get(id) else { return run(cx, ui, id, text, Json::Null) };
		// what was typed stays until the add-on begins with something else
		let at = egui::Id::unique(("fields", id));
		let first = Cx::map(&i["params"]);
		let (was, mut now): (Map<String, Json>, Map<String, Json>) = ui.data(|d| d.get_temp(at)).unwrap_or_default();
		for (k, v) in first.iter().filter(|(k, v)| was.get(*k) != Some(v)) {
			now.insert(k.clone(), v.clone());
		}
		props::offer(cx, &c.schema);
		props::form(ui, &c.schema, &mut now);
		run(cx, ui, id, text, Json::Object(now.clone()));
		ui.data_mut(|d| d.insert_temp(at, (first, now)));
	} else if let Some(l) = i["row"].as_array().filter(|l| !l.is_empty()) {
		ui.columns(l.len(), |c| {
			for (c, i) in c.iter_mut().zip(l) {
				one(cx, c, i);
			}
		});
	} else if let Some(l) = i["box"].as_array() {
		match text {
			Some(t) => props::panel(ui, t, true, |ui| draw(cx, ui, l)),
			None => drop(ui.group(|ui| draw(cx, ui, l))),
		}
	} else if i.get("line").is_some() {
		ui.separator();
	}
}
/// A button for a command.
fn run(cx: &mut Cx, ui: &mut Ui, id: &str, text: Option<&str>, params: Json) {
	let reg = cx.s.reg.clone();
	let c = reg.get(id);
	let label = text.map(tr).or(c.map(|c| tr_in("command", c.label))).unwrap_or(id);
	let why = c.map_or(Some(trf("there is no command {}", &[&id])), |c| c.available(&cx.s).err());
	let r = ui.with_layout(egui::Layout::top_down_justified(egui::Align::Center), |ui| ui.add_enabled(why.is_none(), egui::Button::new(label).truncate())).inner;
	let r = match (&why, c) {
		(Some(w), _) => r.on_disabled_hover_text(message(w)),
		(None, Some(c)) => r.on_hover_text(tr(c.doc)),
		_ => r,
	};
	if r.clicked() {
		cx.invoke_with(id, params);
	}
}

/// The part of the preferences about add-ons.
pub fn preferences(cx: &mut Cx, ui: &mut Ui) {
	let Some(h) = r3d_addon::of(&cx.s) else { return drop(ui.label(tr("Add-ons are not in use here"))) };
	// new files show up while one looks
	let id = ui.scope_id().with("looked");
	let now = ui.input(|i| i.time);
	if ui.data(|d| d.get_temp::<f64>(id)).is_none_or(|t| now - t > 1.0) {
		ui.data_mut(|d| d.insert_temp(id, now));
		h.look();
	}
	ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
	let l = h.list();
	for (place, title) in [(Place::Project, "Beside This Project"), (Place::User, "Yours"), (Place::Shipped, "Came With the Program")] {
		let l: Vec<&Addon> = l.iter().filter(|a| a.place == place).collect();
		if l.is_empty() {
			continue;
		}
		ui.label(RichText::new(tr(title)).color(theme::DIM));
		if place == Place::Project && l.iter().any(|a| !a.on) {
			ui.add(egui::Label::new(tr("They came with the project and may be from somebody else. An add-on can do everything you can do on this computer: read it before you allow it.")).wrap());
		}
		for a in l {
			ui.push_id(a.key(), |ui| entry(cx, ui, a));
		}
		ui.add_space(4.0);
	}
	ui.horizontal(|ui| {
		let at = ui.scope_id().with("new");
		let mut name: String = ui.data(|d| d.get_temp(at)).unwrap_or_default();
		let r = ui.add(TextEdit::singleline(&mut name).hint_text(tr("Name of a new one")).desired_width(150.0));
		cx.spot("add-on name", r.rect);
		if ui.add_enabled(!name.trim().is_empty(), egui::Button::new(tr("New Add-on"))).on_hover_text(tr("Write a small add-on that works, with everything explained, and switch it on. Change its file then.")).clicked() {
			cx.run("addon.new", json!({ "name": name.trim() }));
			name.clear();
		}
		ui.data_mut(|d| d.insert_temp(at, name));
		if let Some(f) = h.folder()
			&& ui.button(tr("Open Folder")).on_hover_text(f.display().to_string()).clicked()
		{
			let _ = std::fs::create_dir_all(&f);
			reveal(cx, &f);
		}
	});
	let mut p = h.settings().python;
	let (r, done) = props::labelled(ui, tr("Python"), |ui, w| props::text(ui, "python", &mut p, w)).0;
	r.on_hover_text(tr("Program that runs add-ons, for example one with NumPy. Empty: the one that is found"));
	if done {
		cx.run("addon.python", json!({ "program": p }));
	}
	if let Some(p) = h.python() {
		ui.label(RichText::new(p).color(theme::DIM));
	}
}
fn entry(cx: &mut Cx, ui: &mut Ui, a: &Addon) {
	let name = a.key();
	ui.horizontal(|ui| {
		if a.place == Place::Project && !a.on {
			let r = ui.button(tr("Allow"));
			cx.spot(&format!("allow {}", a.name), r.rect);
			if r.clicked() {
				cx.run("addon.allow", json!({ "name": name, "hash": a.hash }));
			}
		} else {
			let mut on = a.on;
			let r = crate::widgets::check(ui, &mut on, "");
			cx.spot(&format!("add-on {name}"), r.rect);
			if r.changed() {
				cx.run(if on { "addon.enable" } else { "addon.disable" }, json!({ "name": name }));
			}
		}
		ui.label(RichText::new(tr(&props::nice(&a.name))).strong());
		if let Some(m) = &a.manifest {
			ui.label(RichText::new(&m.version).color(theme::DIM));
		}
		ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
			if crate::widgets::small_icon(ui, icon::FOLDER_OPEN, false).on_hover_text(a.path.display().to_string()).clicked() {
				reveal(cx, &a.path);
			}
			if a.on && crate::widgets::small_icon(ui, icon::ARROWS_CLOCKWISE, false).on_hover_text(tr("Read the file again")).clicked() {
				cx.run("addon.reload", json!({ "name": name }));
			}
		});
	});
	ui.indent("more", |ui| {
		if let Some(m) = a.manifest.as_ref().filter(|m| !m.about.is_empty()) {
			ui.add(egui::Label::new(RichText::new(tr(&m.about)).color(theme::DIM)).wrap());
		}
		if a.on && !a.error.is_empty() {
			ui.add(egui::Label::new(RichText::new(message(&a.error)).color(theme::ERROR)).wrap()).on_hover_text(&a.trace);
		}
		for n in &a.notes {
			ui.add(egui::Label::new(RichText::new(message(n)).color(theme::ACTIVE)).wrap());
		}
	});
}
/// Show a file or a folder in the program the system has for it.
fn reveal(cx: &mut Cx, p: &Path) {
	let dir = if p.is_file() { p.parent().unwrap_or(p) } else { p };
	let program = if cfg!(windows) { "explorer" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
	if let Err(e) = std::process::Command::new(program).arg(dir).spawn() {
		cx.fail(e);
	}
}
