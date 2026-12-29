//! Settings of the program itself, and its shortcuts.
use super::Editor;
use crate::cx::Cx;
use crate::i18n::{self, fold, tr, tr_in};
use crate::props::{Num, labelled, panel};
use crate::{keys, theme};
use egui::{RichText, ScrollArea, Ui};
use egui_phosphor::regular as icon;

pub struct Preferences;
impl Editor for Preferences {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		if crate::widgets::has_title(ui) {
			crate::widgets::bar(ui, |_| {});
		}
		egui::Frame::new().inner_margin(8).show(ui, |ui| {
			ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
				// a switch far from its text is hard to read
				ui.set_max_width(680.0);
				panel(ui, "Interface", true, |ui| {
					labelled(ui, tr("Language"), |ui, w| {
						crate::widgets::combo("language").width(w).height(300.0).selected_text(i18n::spoken().name).show_ui(ui, |ui| {
							// two columns: all of them are seen at once
							ui.columns(2, |c| {
								for (i, l) in i18n::LANGUAGES.iter().enumerate() {
									if c[2 * i / i18n::LANGUAGES.len()].selectable_label(l.number == i18n::language(), l.name).clicked() {
										i18n::set_language(l.number);
										cx.prefs.language = Some(l.number);
									}
								}
							});
						});
					});
					let mut s = cx.prefs.scale as f64;
					if labelled(ui, tr("Size"), |ui, w| Num { min: Some(0.6), max: Some(3.0), step: Some(0.01), ..Default::default() }.show(ui, &mut s, w)).0.changed() {
						cx.prefs.scale = s as f32;
						cx.ctx.set_zoom_factor(s as f32);
					}
					crate::widgets::check(ui, &mut cx.prefs.welcome, tr("Start Page When the Program Starts"));
					crate::menus::window_looks(cx, ui);
				});
				panel(ui, "Navigation", true, |ui| {
					crate::widgets::check(ui, &mut cx.prefs.orbit_selection, tr("Orbit Around Selection"));
					crate::widgets::check(ui, &mut cx.prefs.zoom_to_mouse, tr("Zoom to Mouse Position"));
					crate::widgets::check(ui, &mut cx.prefs.emulate_middle, tr("Alt + Left Mouse as Middle Mouse"));
					crate::widgets::check(ui, &mut cx.prefs.alt_right, tr("Alt + Right Mouse as Middle Mouse"));
				});
				panel(ui, "Files", true, |ui| {
					crate::widgets::check(ui, &mut cx.prefs.autosave, tr("Save a copy by itself every few minutes"));
				});
				panel(ui, "Agents", true, |ui| {
					crate::widgets::check(ui, &mut cx.prefs.agents, tr("Let agents on this computer work in this window"));
					ui.label(RichText::new(tr("Connect Claude Code with this command:")).color(theme::DIM));
					let exe = r3d_core::program().map(|p| p.display().to_string()).unwrap_or("r3d".into());
					let c = format!("claude mcp add rust3d -- \"{exe}\" mcp --bridge");
					ui.horizontal_wrapped(|ui| {
						ui.monospace(&c);
						if crate::widgets::icon_button(ui, icon::COPY, false).on_hover_text(tr("Copy")).clicked() {
							ui.ctx().copy_text(c.clone());
						}
					});
				});
				panel(ui, "Add-ons", true, |ui| crate::addons::preferences(cx, ui));
				panel(ui, "Graphics Card", true, |ui| {
					ui.label(format!("{} ({:?})", cx.gpu.info.name, cx.gpu.info.backend));
					ui.label(format!("{}: {}", tr("Hardware ray tracing"), tr(if cx.gpu.ray { "Yes" } else { "No" })));
				});
			});
		});
	}
}

#[derive(Default)]
pub struct Shortcuts {
	query: String,
	/// command waiting for a key
	wait: Option<&'static str>,
}
impl Editor for Shortcuts {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		crate::widgets::bar(ui, |ui| crate::widgets::search(ui, &mut self.query, 260.0));
		ui.add_space(4.0);
		if let Some(id) = self.wait {
			let hit = ui.input(|i| i.events.iter().find_map(|e| if let egui::Event::Key { key, pressed: true, modifiers, .. } = e { Some((*key, *modifiers)) } else { None }));
			if let Some((k, m)) = hit {
				if k == egui::Key::Backspace {
					cx.prefs.keys.remove(id);
				} else if k != egui::Key::Escape {
					let mut s = String::new();
					for (on, n) in [(m.command || m.ctrl, "Ctrl+"), (m.shift, "Shift+"), (m.alt, "Alt+")] {
						if on {
							s += n;
						}
					}
					cx.prefs.keys.insert(id.into(), s + k.name());
				}
				self.wait = None;
			}
			cx.presses.clear();
		}
		let reg = cx.s.reg.clone();
		let q = fold(&self.query);
		let l: Vec<&r3d_core::Command> = reg.iter().filter(|c| q.is_empty() || fold(&format!("{} {} {} {}", c.id, c.label, tr_in("command", c.label), c.keys.iter().map(|k| format!("{k} {}", crate::widgets::key_names(&keys::shown(&[k])))).collect::<Vec<_>>().join(" "))).contains(&q)).collect();
		ScrollArea::vertical().auto_shrink(false).show_rows(ui, 20.0, l.len(), |ui, r| {
			for i in r {
				let c = l[i];
				ui.horizontal(|ui| {
					let w = ui.available_width();
					let mut cell = |share: f32, t: RichText| ui.allocate_ui_with_layout([w * share, 18.0].into(), egui::Layout::left_to_right(egui::Align::Center).with_main_justify(true), |ui| ui.add(egui::Label::new(t).truncate().halign(egui::Align::Min))).inner;
					cell(0.42, tr_in("command", c.label).into()).on_hover_text(tr(c.doc));
					cell(0.28, RichText::new(c.id).color(theme::DIM));
					let own = cx.prefs.keys.get(c.id).cloned();
					let t = if self.wait == Some(c.id) { tr("Press a key...").to_string() } else { own.as_deref().map(crate::widgets::key_names).unwrap_or_else(|| {
						// the same key in several places is told once
						let mut l: Vec<String> = c.keys.iter().map(|k| crate::widgets::key_names(&keys::shown(&[k]))).collect();
						let mut seen = Vec::new();
						l.retain(|k| !seen.contains(k) && { seen.push(k.clone()); true });
						l.join(", ")
					}) };
					let mut b = RichText::new(t);
					if own.is_some() {
						b = b.color(theme::ACTIVE);
					}
					if ui.add_sized([ui.available_width() - 4.0, 18.0], egui::Button::new(b)).on_hover_text(tr("Click, then press the new key. Backspace: back to the default.")).clicked() {
						self.wait = Some(c.id);
					}
				});
			}
		});
	}
}
#[allow(dead_code)]
fn _k() -> bool {
	keys::parse("A").is_some()
}
