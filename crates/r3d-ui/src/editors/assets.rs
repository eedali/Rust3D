//! The asset library: ready materials, node groups and objects as pictures. A double click puts one into the scene, and
//! it can be dragged into the 3D view: a material onto the object under the pointer, an object to that place.
use super::Editor;
use crate::widgets::RightMenu as _;
use super::dopesheet::{header, hint};
use crate::cx::{Ask, Cx};
use crate::i18n::{finds, fold, node, tr};
use crate::pick::{self, Vp};
use crate::{props, theme, widgets};
use egui::{Align2, Color32, ColorImage, FontId, Id, LayerId, Order, Pos2, Rect, ScrollArea, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2};
use egui_phosphor::regular as icon;
use glam::Vec3;
use r3d_core::assets::{self, Asset, Picture};
use r3d_render::view::View;
use rustc_hash::FxHashMap;
use serde_json::{Value as Json, json};
use std::path::PathBuf;
use std::time::{Instant, SystemTime};

/// What is dragged out of the library.
pub struct Dragged(Asset);
/// A picture on its texture.
type Part = (TextureHandle, Rect);
const ALL: Rect = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));

pub struct Assets {
	list: Vec<Asset>,
	/// when the folders were read, and how many commands had run
	read: Option<(Instant, usize)>,
	query: String,
	kind: String,
	/// beginning of the ids that are shown; empty = all
	within: String,
	size: f32,
	side: f32,
	chosen: String,
	sheets: FxHashMap<&'static str, Option<(TextureHandle, u32)>>,
	files: FxHashMap<PathBuf, (Option<SystemTime>, Option<TextureHandle>)>,
}
impl Default for Assets {
	fn default() -> Self {
		Assets { list: Vec::new(), read: None, query: String::new(), kind: String::new(), within: String::new(), size: 84.0, side: 160.0, chosen: String::new(), sheets: FxHashMap::default(), files: FxHashMap::default() }
	}
}
fn picture(bytes: &[u8]) -> Option<ColorImage> {
	let i = image::load_from_memory(bytes).ok()?.into_rgba8();
	Some(ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], i.as_raw()))
}
/// Materials of the program have names in the language of the person, as in the material tab. Groups keep theirs, like
/// all nodes, and what someone made is called what they called it.
fn shown(a: &Asset) -> &str {
	match (&a.file, a.kind.as_str()) {
		(Some(_), _) => &a.name,
		(_, "material") => tr(&a.name),
		_ => node(&a.name),
	}
}
/// Every word is in the names, the kind or the description, in English or as it is shown.
fn fits(a: &Asset, folded: &str) -> bool {
	folded.split_whitespace().all(|w| finds(w, &a.name) || finds(w, &a.description) || finds(w, &props::nice(&a.kind)) || a.id.split('/').any(|p| finds(w, &props::nice(p))) || a.tags.iter().any(|t| finds(w, t)))
}
fn kind_icon(k: &str) -> &'static str {
	match k {
		"object" => icon::CUBE,
		"collection" => icon::FOLDER,
		"material" => icon::SPHERE,
		"node_group" => icon::GRAPH,
		"world" => icon::GLOBE,
		"action" => icon::PERSON_SIMPLE_RUN,
		_ => icon::FILE,
	}
}

impl Assets {
	/// The folders are read again when an asset command ran, and now and then for what others put there.
	fn refresh(&mut self, cx: &Cx) {
		let n = cx.s.log.len();
		let old = match self.read {
			None => true,
			Some((t, k)) => t.elapsed().as_secs() > 20 || cx.s.log.get(k.min(n)..).is_some_and(|l| l.iter().any(|x| x.id.starts_with("asset."))),
		};
		if old {
			self.list = assets::all();
			self.read = Some((Instant::now(), n));
		} else if let Some(r) = &mut self.read {
			r.1 = n;
		}
	}
	/// `room`: how many more files may be read in this frame.
	fn part(&mut self, ctx: &egui::Context, a: &Asset, room: &mut u32) -> Option<Part> {
		match a.picture.as_ref()? {
			Picture::Part { sheet, index } => {
				let s = self.sheets.entry(sheet).or_insert_with(|| {
					let (b, w) = assets::sheet(sheet)?;
					Some((ctx.load_texture(*sheet, picture(b)?, TextureOptions::LINEAR), w))
				});
				let (t, w) = s.as_ref()?;
				let (size, w) = (t.resolution(), *w as usize);
				let across = (size[0] / w).max(1);
				let at = Vec2::new((*index as usize % across * w) as f32, (*index as usize / across * w) as f32);
				let whole = t.resolution_vec2();
				// half a pixel inside, so that the neighbours do not shine through
				let r = Rect::from_min_size(at.to_pos2(), Vec2::splat(w as f32)).shrink(0.5);
				(r.bottom() <= whole.y).then(|| (t.clone(), Rect::from_min_max((r.min.to_vec2() / whole).to_pos2(), (r.max.to_vec2() / whole).to_pos2())))
			}
			Picture::File(p) => {
				let age = std::fs::metadata(p).ok().and_then(|m| m.modified().ok());
				if self.files.get(p).is_none_or(|f| f.0 != age) {
					if *room == 0 {
						ctx.request_repaint();
						return None;
					}
					*room -= 1;
					let t = std::fs::read(p).ok().and_then(|b| picture(&b)).map(|i| ctx.load_texture(p.to_string_lossy(), i, TextureOptions::LINEAR));
					self.files.insert(p.clone(), (age, t));
				}
				self.files.get(p)?.1.clone().map(|t| (t, ALL))
			}
		}
	}
	/// Sources and their categories at the left.
	fn tree(&mut self, cx: &mut Cx, ui: &mut Ui) {
		let mut l: Vec<(String, usize)> = Vec::new();
		for a in &self.list {
			for (i, _) in a.id.match_indices('/') {
				let p = &a.id[..i];
				match l.iter_mut().find(|x| x.0 == p) {
					Some(x) => x.1 += 1,
					None => l.push((p.into(), 1)),
				}
			}
		}
		l.sort_by(|a, b| a.0.split('/').cmp(b.0.split('/')));
		ScrollArea::vertical().id_salt("places").auto_shrink(false).show(ui, |ui| {
			ui.spacing_mut().item_spacing.y = 0.0;
			let n = self.list.len();
			for (p, n) in std::iter::once((String::new(), n)).chain(l) {
				let deep = if p.is_empty() { 0 } else { p.matches('/').count() + 1 };
				let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 23.0), Sense::click());
				let on = self.within == p;
				if on || resp.hovered() {
					ui.painter().rect_filled(r, theme::ROUND, if on { theme::TINT } else { theme::FIELD });
				}
				let name = if p.is_empty() { tr("All").to_string() } else { p.rsplit('/').next().map(|n| if deep == 1 { tr(n).to_string() } else { tr(&props::nice(n)).to_string() }).unwrap_or_default() };
				let q = ui.painter_at(r);
				q.text(Pos2::new(r.left() + 6.0 + deep.saturating_sub(1) as f32 * 11.0, r.center().y), Align2::LEFT_CENTER, name, FontId::proportional(12.5), if on { theme::ACCENT } else { theme::TEXT });
				q.text(Pos2::new(r.right() - 6.0, r.center().y), Align2::RIGHT_CENTER, n.to_string(), FontId::proportional(10.5), theme::FAINT);
				cx.spot(&format!("asset-place:{p}"), r);
				if resp.clicked() {
					self.within = p;
				}
			}
		});
	}
	fn cell(&mut self, cx: &mut Cx, ui: &mut Ui, a: &Asset, room: &mut u32) {
		let (r, resp) = ui.allocate_exact_size(Vec2::new(self.size, self.size + 20.0), Sense::click_and_drag());
		cx.spot(&format!("asset:{}", a.id), r);
		let on = self.chosen == a.id;
		let pic = Rect::from_min_size(r.min, Vec2::splat(self.size)).shrink(4.0);
		let p = ui.painter_at(r);
		p.rect_filled(r, theme::ROUND_CARD, if on { theme::TINT } else if resp.hovered() { theme::FIELD } else { theme::CARD });
		widgets::edge(ui, r, theme::ROUND_CARD, on, resp.hovered());
		let part = self.part(ui.ctx(), a, room);
		match &part {
			Some((t, uv)) => drop(p.add(egui::epaint::RectShape::filled(pic, 5.0, Color32::WHITE).with_texture(t.id(), *uv))),
			None => drop(p.text(pic.center(), Align2::CENTER_CENTER, kind_icon(&a.kind), FontId::proportional((self.size * 0.26).min(26.0)), theme::DIM)),
		}
		let c = if on { theme::ACCENT } else { theme::TEXT };
		let mut j = egui::text::LayoutJob::simple(shown(a).to_string(), FontId::proportional(11.0), c, r.width() - 8.0);
		(j.wrap.max_rows, j.wrap.break_anywhere) = (1, true);
		let g = p.layout_job(j);
		p.galley(Pos2::new(r.center().x - g.size().x * 0.5, r.bottom() - 18.0), g, c);
		if resp.clicked() || resp.drag_started() {
			self.chosen.clone_from(&a.id);
		}
		if resp.double_clicked() {
			cx.run("asset.add", json!({ "asset": a.id }));
		}
		if resp.drag_started() {
			resp.dnd_set_drag_payload(Dragged(a.clone()));
		}
		if resp.dragged()
			&& let Some(at) = ui.ctx().pointer_latest_pos()
		{
			let q = ui.ctx().layer_painter(LayerId::new(Order::Tooltip, Id::unique("asset")));
			let to = Rect::from_min_size(at + Vec2::new(10.0, 10.0), Vec2::splat(56.0));
			match &part {
				Some((t, uv)) => drop(q.add(egui::epaint::RectShape::filled(to, 4.0, Color32::from_white_alpha(225)).with_texture(t.id(), *uv))),
				None => drop(q.text(to.center(), Align2::CENTER_CENTER, kind_icon(&a.kind), FontId::proportional(24.0), theme::TEXT)),
			}
			q.rect_stroke(to, 4.0, Stroke::new(1.0, theme::ACCENT), StrokeKind::Outside);
		}
		let resp = resp.on_hover_ui(|ui| {
			ui.set_max_width(300.0);
			ui.strong(shown(a));
			if !a.description.is_empty() {
				ui.label(tr(&a.description));
			}
			ui.weak(format!("{} · {}", tr(&props::nice(&a.kind)), a.id));
			if !a.tags.is_empty() {
				ui.weak(a.tags.iter().map(|t| tr(t)).collect::<Vec<_>>().join(", "));
			}
		});
		resp.right_menu(|ui| {
			if ui.button(tr("Add to Scene")).clicked() {
				cx.run("asset.add", json!({ "asset": a.id }));
			}
			if a.file.is_some() && !a.item.is_empty() && ui.button(tr("Link to Scene")).on_hover_text(tr("Follow the file of the asset instead of copying it")).clicked() {
				cx.run("asset.add", json!({ "asset": a.id, "link": true }));
			}
			if ui.button(tr("Copy Id")).clicked() {
				ui.ctx().copy_text(a.id.clone());
			}
			if a.file.is_some() {
				ui.separator();
				if ui.button(tr("New Picture")).clicked() {
					cx.run("asset.picture", json!({ "asset": a.id }));
				}
				if ui.button(tr("Delete")).clicked() {
					cx.run("asset.delete", json!({ "asset": a.id }));
				}
			}
		});
	}
}
impl Editor for Assets {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		self.refresh(cx);
		// in the narrow place beside the scene the categories are a list to open, not a column
		let slim = ui.available_width() < 420.0;
		let mut kinds: Vec<String> = self.list.iter().map(|a| a.kind.clone()).collect();
		kinds.sort_unstable();
		kinds.dedup();
		let name = |k: &str| if k.is_empty() { tr("Everything").to_string() } else { tr(&props::nice(k)).to_string() };
		let search = |me: &mut Self, ui: &mut Ui, w: f32| {
			ui.add_sized([w, 26.0], egui::TextEdit::singleline(&mut me.query).hint_text(format!("{}  {}", icon::MAGNIFYING_GLASS, tr("Search"))).align(Align2::LEFT_CENTER));
			if !me.query.is_empty() && widgets::icon_button(ui, icon::X, false).clicked() {
				me.query.clear();
			}
		};
		let more = |me: &mut Self, cx: &mut Cx, ui: &mut Ui| {
			let r = widgets::icon_button(ui, icon::DOTS_THREE_VERTICAL, false);
			widgets::menu_on(&r, |ui| {
				ui.set_min_width(200.0);
				if ui.button(format!("{}  {}", icon::FLOPPY_DISK, tr("Save as Asset"))).on_hover_text(tr("Keep the active object, or something else of this project, for every project")).clicked() {
					let item = cx.active().map(|o| cx.path(o)).unwrap_or_default();
					cx.ask = Some(Ask { id: "asset.save", params: json!({ "item": item }) });
				}
				if ui.button(format!("{}  {}", icon::FOLDER_PLUS, tr("Add a Folder"))).on_hover_text(tr("Add a folder whose .r3d files become assets")).clicked()
					&& let Some(p) = crate::dialog::Files::new(tr("Choose a Folder")).folder()
				{
					cx.run("asset.folders", json!({ "add": p }));
				}
				ui.separator();
				ui.horizontal(|ui| {
					ui.label(tr("Size of the pictures"));
					ui.spacing_mut().slider_width = 80.0;
					ui.add(egui::Slider::new(&mut me.size, 56.0..=200.0).show_value(false));
				});
			});
		};
		let kind = |me: &mut Self, ui: &mut Ui, w: f32| {
			widgets::combo("kind").width(w).selected_text(name(&me.kind)).show_ui(ui, |ui| {
				for k in std::iter::once(String::new()).chain(kinds.iter().cloned()) {
					let t = name(&k);
					ui.selectable_value(&mut me.kind, k, t);
				}
			});
		};
		let body = if slim {
			egui::Frame::new().inner_margin(egui::Margin { left: 8, right: 6, top: 8, bottom: 4 }).show(ui, |ui| {
				ui.spacing_mut().item_spacing = Vec2::new(3.0, 5.0);
				ui.horizontal(|ui| {
					widgets::pane_title(ui);
					let w = ui.available_width() - (widgets::SIDE + 3.0) * if self.query.is_empty() { 1.0 } else { 2.0 };
					search(self, ui, w.max(40.0));
					more(self, cx, ui);
				});
				ui.horizontal(|ui| {
					let w = (ui.available_width() - 3.0) * 0.5;
					let now = self.within.rsplit('/').next().map(|n| if n.is_empty() { tr("All").to_string() } else { tr(&props::nice(n)).to_string() }).unwrap_or_default();
					let r = widgets::combo("place").width(w).truncate().selected_text(now).height(420.0).show_ui(ui, |ui| {
						ui.set_min_width(190.0);
						self.tree(cx, ui);
					});
					cx.spot("asset-places", r.response.rect);
					kind(self, ui, w);
				});
			});
			ui.available_rect_before_wrap()
		} else {
			header(ui, |ui| {
				search(self, ui, 170.0);
				kind(self, ui, 110.0);
				more(self, cx, ui);
			});
			let all = ui.available_rect_before_wrap();
			self.side = self.side.min(all.width() * 0.5).max(60.0);
			let left = Rect::from_min_max(all.min, Pos2::new(all.left() + self.side, all.bottom()));
			let body = Rect::from_min_max(Pos2::new(left.right() + 5.0, all.top()), all.max);
			let mut l = ui.new_child(egui::UiBuilder::new().max_rect(left.shrink(4.0)).id_salt("left"));
			self.tree(cx, &mut l);
			super::dopesheet::splitter(ui, Rect::from_min_max(left.right_top(), Pos2::new(body.left(), all.bottom())), &mut self.side);
			body
		};
		if body.width() < 40.0 || body.height() < 20.0 {
			return;
		}
		let words = fold(&self.query);
		let show: Vec<Asset> = self.list.iter().filter(|a| (self.kind.is_empty() || a.kind == self.kind) && (self.within.is_empty() || a.id.strip_prefix(&self.within).is_some_and(|r| r.starts_with('/'))) && fits(a, &words)).cloned().collect();
		let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(body.shrink(4.0)).id_salt("grid"));
		if show.is_empty() {
			hint(ui.painter(), body, tr(if self.list.is_empty() { "Nothing is here yet" } else { "Nothing of this name or kind is here" }));
			return;
		}
		let gap = 5.0;
		let room = ui.available_width() - 8.0;
		let across = (((room + gap) / (self.size + gap)) as usize).max(1);
		// in a narrow place the pictures fill the rows
		let own = self.size;
		if slim {
			self.size = ((room + gap) / across as f32 - gap).floor().max(40.0);
		}
		ui.spacing_mut().item_spacing = Vec2::splat(gap);
		let mut room = 4;
		ScrollArea::vertical().id_salt("pictures").auto_shrink(false).show_rows(&mut ui, self.size + 20.0, show.len().div_ceil(across), |ui, rows| {
			for r in rows {
				ui.horizontal(|ui| {
					for a in show.iter().skip(r * across).take(across) {
						self.cell(cx, ui, a, &mut room);
					}
				});
			}
		});
		self.size = own;
	}
	fn save(&self) -> Json {
		json!({ "size": self.size, "side": self.side, "within": self.within, "kind": self.kind })
	}
	fn load(&mut self, j: &Json) {
		let f = |k: &str, or: f32| j[k].as_f64().map_or(or, |v| v as f32);
		(self.size, self.side) = (f("size", self.size).clamp(56.0, 200.0), f("side", self.side));
		let s = |k: &str| j[k].as_str().unwrap_or_default().to_string();
		(self.within, self.kind) = (s("within"), s("kind"));
	}
}

/// Something from the library is over a 3D view, or is let go there.
pub fn over(cx: &mut Cx, ui: &Ui, vp: &Vp, view: Option<&View>, resp: &egui::Response) {
	let Some(x) = resp.dnd_hover_payload::<Dragged>().or_else(|| resp.dnd_release_payload::<Dragged>()) else { return };
	let Some(at) = ui.ctx().pointer_latest_pos() else { return };
	let a = &x.0;
	let q = view.and_then(|v| pick::near(&cx.draw, v, vp, at, 2.0, 0));
	let hit = q.as_ref().and_then(|q| q.nearest().map(|i| (q.ids[i], q.points[i])));
	let on = hit.and_then(|h| pick::object_of(cx, h.0)).and_then(|o| cx.s.doc.objects.get(o)).map(|o| o.name.clone());
	// a group that makes everything itself becomes an object of its own
	let wants = a.kind == "material" || a.kind == "node_group" && (a.file.is_some() || !a.tags.is_empty());
	if ui.input(|i| i.pointer.any_down()) {
		cx.hint = match (&on, wants) {
			(Some(o), true) => format!("{} → {o}", shown(a)),
			(None, true) => tr("Drop it on an object").into(),
			_ => shown(a).into(),
		};
		return;
	}
	cx.hint.clear();
	if wants {
		match on {
			Some(o) => drop(cx.run("asset.add", json!({ "asset": a.id, "objects": [o] }))),
			None => cx.fail(tr("Drop it on an object")),
		}
		return;
	}
	let n = if vp.ortho() || vp.forward().z.abs() < 0.1 { vp.forward() } else { Vec3::Z };
	let place = hit.map(|h| h.1).or_else(|| vp.plane(at, Vec3::ZERO, n));
	let mut j = json!({ "asset": a.id });
	if let Some(p) = place {
		j["location"] = json!(p.to_array());
	}
	cx.run("asset.add", j);
}
