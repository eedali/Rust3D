//! What was done (every action as the command it was), the undo history, and scripts.
use super::Editor;
use crate::cx::Cx;
use crate::i18n::{tr, tr_in};
use crate::theme;
use egui::{FontId, RichText, ScrollArea, TextEdit, Ui};
use egui_phosphor::regular as icon;
use r3d_core::{DataKind, Text};
use serde_json::{Value as Json, json};

#[derive(Default)]
pub struct Info {
	query: String,
}
impl Editor for Info {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		crate::widgets::bar(ui, |ui| {
			crate::widgets::search(ui, &mut self.query, 170.0);
			if ui.button(tr("Copy as Script")).clicked() {
				let t: String = cx.s.log.iter().filter(|l| l.error.is_none() && cx.s.reg.get(&l.id).is_some()).map(|l| format!("{} {}\n", l.id, l.params)).collect();
				ui.ctx().copy_text(t);
			}
			if ui.button(tr("Clear")).clicked() {
				cx.s.log.clear();
			}
		});
		let l: Vec<usize> = (0..cx.s.log.len()).filter(|i| self.query.is_empty() || cx.s.log[*i].id.contains(&self.query)).collect();
		ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show_rows(ui, 16.0, l.len(), |ui, r| {
			for i in r {
				let e = &cx.s.log[l[i]];
				// what add-ons print is text, not a command
				let line = e.params.as_str().filter(|_| e.id == "print").map_or_else(|| format!("{} {}", e.id, e.params), Into::into);
				let short: String = line.chars().take(400).collect();
				let mut t = RichText::new(short).font(FontId::monospace(11.5));
				if let Some(e) = &e.error {
					t = t.color(theme::ERROR);
					ui.add(egui::Label::new(t).truncate().sense(egui::Sense::click())).on_hover_text(e);
				} else if ui.add(egui::Label::new(t).truncate().sense(egui::Sense::click())).on_hover_text(tr("Click to copy")).clicked() {
					ui.ctx().copy_text(line);
				}
			}
		});
	}
}
pub struct History;
impl Editor for History {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		crate::widgets::bar(ui, |_| {});
		let (undo, redo) = cx.s.history();
		ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
			let mut back = None;
			if ui.selectable_label(undo.is_empty(), RichText::new(tr("Original")).color(if undo.is_empty() { theme::TEXT } else { theme::DIM })).clicked() {
				back = Some(undo.len() as i32);
			}
			for (i, l) in undo.iter().enumerate() {
				if ui.selectable_label(i + 1 == undo.len(), tr_in("command", l)).clicked() {
					back = Some((undo.len() - 1 - i) as i32);
				}
			}
			for (i, l) in redo.iter().rev().enumerate() {
				if ui.selectable_label(false, RichText::new(tr_in("command", l)).color(theme::DIM)).clicked() {
					back = Some(-(i as i32 + 1));
				}
			}
			for _ in 0..back.unwrap_or(0).unsigned_abs() {
				if back > Some(0) { cx.s.undo() } else { cx.s.redo() };
			}
		});
	}
}

/// Scripts: one command per line with JSON parameters, variables, loops.
#[derive(Default)]
pub struct Script {
	name: String,
	text: String,
	out: String,
	bad: bool,
	/// it runs beside the window
	waits: bool,
}
impl Editor for Script {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		let mut run = false;
		crate::widgets::bar(ui, |ui| {
			let l = cx.s.doc.names(DataKind::Text);
			crate::widgets::combo("text").width(130.0).selected_text(&self.name).show_ui(ui, |ui| {
				for n in l {
					if ui.selectable_label(n == self.name, &n).clicked() {
						self.text = cx.s.doc.find::<Text>(&n).and_then(|t| cx.s.doc.texts.get(t)).map(|t| t.body.clone()).unwrap_or_default();
						self.name = n;
					}
				}
			});
			if crate::widgets::icon_button(ui, icon::FLOPPY_DISK, false).on_hover_text(tr("Keep in the file")).clicked() {
				if self.name.is_empty() {
					self.name = "Script".into();
				}
				let id = cx.s.doc.find::<Text>(&self.name).unwrap_or_else(|| cx.s.doc.add(Text { name: self.name.clone(), ..Default::default() }));
				self.name = cx.s.doc.texts.get(id).map(|t| t.name.clone()).unwrap_or_default();
				cx.run("prop.set", json!({ "path": format!("{}/body", cx.path(id)), "value": self.text }));
			}
			if crate::widgets::icon_button(ui, icon::FOLDER_OPEN, false).on_hover_text(tr("Open...")).clicked()
				&& let Some(t) = crate::dialog::Files::new(tr("Open...")).filter("Text", &["txt", "r3ds"]).open().and_then(|f| std::fs::read_to_string(f).ok())
			{
				self.text = t;
			}
			run = ui.button(format!("{}  {}", icon::PLAY, tr("Run Script"))).on_hover_text("Alt+P").clicked();
		});
		run |= ui.input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::P));
		let h = ui.available_height();
		let foot = if self.out.is_empty() { 0.0 } else { (h * 0.3).max(50.0) };
		ScrollArea::both().id_salt("src").max_height(h - foot - 4.0).auto_shrink(false).show(ui, |ui| {
			ui.add(
				TextEdit::multiline(&mut self.text)
					.code_editor()
					.desired_width(f32::INFINITY)
					.min_size(egui::Vec2::new(0.0, h - foot - 4.0))
					.hint_text("let n = 6\nfor i in 0..n\n  object.add_empty {\"name\": \"P${i}\", \"location\": [${i * 2}, 0, 0]}\nend"),
			);
		});
		if foot > 0.0 {
			ScrollArea::vertical().id_salt("out").auto_shrink(false).show(ui, |ui| {
				ui.label(RichText::new(&self.out).font(FontId::monospace(11.5)).color(if self.bad { theme::ERROR } else { theme::DIM }));
			});
		}
		let mut came = if self.waits { cx.answer.take() } else { None };
		if run {
			cx.commit();
			if !cx.patient && r3d_addon::meant(&cx.s.reg, &json!(self.text)) {
				cx.work_script(self.text.clone());
				self.waits = true;
			} else {
				came = Some(r3d_mcp::call(&mut cx.s, "script_run", json!({ "script": self.text })).map(Json::Array));
			}
		}
		if let Some(r) = came {
			self.waits = false;
			match r {
				Ok(l) => {
					self.out = l.as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n");
					self.bad = false;
				}
				Err(e) => (self.out, self.bad) = (format!("{e:#}"), true),
			}
		}
	}
	fn save(&self) -> Json {
		json!({ "name": self.name, "text": self.text })
	}
	fn load(&mut self, j: &Json) {
		self.name = j["name"].as_str().unwrap_or("").into();
		self.text = j["text"].as_str().unwrap_or("").into();
	}
}
