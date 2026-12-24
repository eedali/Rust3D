//! The tree of what is in the scene, or of everything in the file.
use super::Editor;
use crate::widgets::RightMenu as _;
use crate::cx::Cx;
use crate::i18n::{fold, tr, trf};
use crate::theme::{self, ACCENT, DIM, FAINT, TEXT};
use crate::{menus, widgets};
use egui::{Align2, FontId, Key, Pos2, Rect, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2};
use egui_phosphor::regular as icon;
use r3d_core::{Collection, DataKind, DataRef, Id, Object};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value as Json, json};

/// Height of a row, and how far a child stands to the right of its parent.
const ROW: f32 = 25.0;
const STEP: f32 = 15.0;

#[derive(Default)]
pub struct Outliner {
	query: String,
	file: bool,
	closed: FxHashSet<String>,
	opened: FxHashSet<String>,
	rename: Option<(DataRef, String)>,
	/// last object that was clicked, for ranges with Shift
	last: Option<Id<Object>>,
	active: Option<Id<Object>>,
}
#[derive(Clone)]
enum What {
	Collection(Id<Collection>, bool),
	Object(Id<Object>),
	Data(DataRef),
	Kind(DataKind),
}
struct Row {
	what: What,
	depth: usize,
	key: String,
	kids: bool,
}
pub fn kind_icon(k: DataKind) -> &'static str {
	match k {
		DataKind::Mesh => icon::POLYGON,
		DataKind::Curve => icon::BEZIER_CURVE,
		DataKind::Light => icon::LIGHTBULB,
		DataKind::Camera => icon::VIDEO_CAMERA,
		DataKind::Armature => icon::PERSON,
		DataKind::Material => icon::SPHERE,
		DataKind::Image => icon::IMAGE,
		DataKind::World => icon::GLOBE_HEMISPHERE_WEST,
		DataKind::Action => icon::DIAMONDS_FOUR,
		DataKind::NodeGroup => icon::GRAPH,
		DataKind::Text => icon::TEXT_T,
		DataKind::Collection => icon::FOLDER,
		DataKind::Object => icon::CUBE,
		DataKind::Scene => icon::FILM_SLATE,
		DataKind::Drawing => icon::PENCIL,
		DataKind::Lattice => icon::GRID_NINE,
		DataKind::Hair => icon::WAVES,
		DataKind::Sound => icon::SPEAKER_HIGH,
		_ => icon::CIRCLE,
	}
}
impl Outliner {
	fn is_open(&self, key: &str, by_default: bool) -> bool {
		if by_default { !self.closed.contains(key) } else { self.opened.contains(key) }
	}
	fn toggle(&mut self, key: &str, by_default: bool) {
		let s = if by_default { &mut self.closed } else { &mut self.opened };
		if !s.remove(key) {
			s.insert(key.into());
		}
	}
	fn rows(&self, cx: &Cx) -> Vec<Row> {
		let d = &cx.s.doc;
		let mut out = Vec::new();
		let q = fold(&self.query);
		if self.file {
			for (k, root) in DataKind::ALL.iter() {
				let mut l = d.refs(*k);
				if !q.is_empty() {
					l.retain(|r| d.name_of(*r).is_some_and(|n| fold(n).contains(&q)));
				}
				if l.is_empty() {
					continue;
				}
				let key = format!("kind/{root}");
				let open = !q.is_empty() || self.is_open(&key, false);
				out.push(Row { what: What::Kind(*k), depth: 0, key, kids: true });
				if open {
					l.sort_by_key(|r| d.name_of(*r).unwrap_or("").to_lowercase());
					out.extend(l.into_iter().map(|r| Row { what: What::Data(r), depth: 1, key: String::new(), kids: false }));
				}
			}
			return out;
		}
		let mut kids: FxHashMap<Id<Object>, Vec<Id<Object>>> = FxHashMap::default();
		for (i, o) in d.objects.iter().filter(|o| o.1.parent != Id::NONE) {
			kids.entry(o.parent).or_default().push(i);
		}
		let root = d.active_scene().collection;
		if !q.is_empty() {
			let mut l: Vec<_> = d.scene_objects(d.scene).into_iter().filter(|o| d.objects.get(*o).is_some_and(|o| fold(&o.name).contains(&q))).collect();
			l.sort_by_key(|o| d.objects.get(*o).map(|o| o.name.to_lowercase()));
			return l.into_iter().map(|o| Row { what: What::Object(o), depth: 0, key: String::new(), kids: false }).collect();
		}
		self.collection(cx, root, 0, true, &kids, &mut out);
		out
	}
	fn collection(&self, cx: &Cx, c: Id<Collection>, depth: usize, root: bool, kids: &FxHashMap<Id<Object>, Vec<Id<Object>>>, out: &mut Vec<Row>) {
		let d = &cx.s.doc;
		let Some(k) = d.collections.get(c) else { return };
		if depth > 60 {
			return;
		}
		let key = format!("c{}", c.idx);
		out.push(Row { what: What::Collection(c, root), depth, key: key.clone(), kids: !k.children.is_empty() || !k.objects.is_empty() });
		if !self.is_open(&key, true) {
			return;
		}
		for x in &k.children {
			self.collection(cx, *x, depth + 1, false, kids, out);
		}
		let here: FxHashSet<_> = k.objects.iter().copied().collect();
		let mut l: Vec<_> = k.objects.iter().copied().filter(|o| d.objects.get(*o).is_some_and(|o| !here.contains(&o.parent))).collect();
		l.sort_by_key(|o| d.objects.get(*o).map(|o| o.name.to_lowercase()));
		for o in l {
			self.object(cx, o, depth + 1, &here, kids, out);
		}
	}
	fn object(&self, cx: &Cx, o: Id<Object>, depth: usize, here: &FxHashSet<Id<Object>>, kids: &FxHashMap<Id<Object>, Vec<Id<Object>>>, out: &mut Vec<Row>) {
		let d = &cx.s.doc;
		let Some(x) = d.objects.get(o) else { return };
		let mut sub: Vec<_> = kids.get(&o).into_iter().flatten().copied().filter(|k| here.contains(k)).collect();
		let key = format!("o{}", o.idx);
		out.push(Row { what: What::Object(o), depth, key: key.clone(), kids: !sub.is_empty() || x.data.is_some() });
		if depth > 60 || !self.is_open(&key, false) {
			return;
		}
		if let Some(r) = x.data {
			out.push(Row { what: What::Data(r), depth: depth + 1, key: String::new(), kids: false });
			for m in (0..64).map_while(|i| d.material_in(x, i)) {
				out.push(Row { what: What::Data(m.into()), depth: depth + 2, key: String::new(), kids: false });
			}
		}
		sub.sort_by_key(|o| d.objects.get(*o).map(|o| o.name.to_lowercase()));
		for k in sub {
			self.object(cx, k, depth + 1, here, kids, out);
		}
	}
	/// Open every branch that leads to an object.
	fn reveal(&mut self, cx: &Cx, o: Id<Object>) {
		let d = &cx.s.doc;
		let mut p = d.objects.get(o).map(|o| o.parent);
		while let Some(q) = p.filter(|q| *q != Id::NONE) {
			self.opened.insert(format!("o{}", q.idx));
			p = d.objects.get(q).map(|o| o.parent);
		}
		for (c, k) in d.collections.iter() {
			if k.objects.contains(&o) {
				self.closed.remove(&format!("c{}", c.idx));
			}
		}
	}
}

impl Editor for Outliner {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		egui::Frame::new().inner_margin(egui::Margin { left: 8, right: 6, top: 8, bottom: 6 }).show(ui, |ui| {
			ui.horizontal(|ui| {
				ui.spacing_mut().item_spacing.x = 3.0;
				widgets::pane_title(ui);
				let w = (ui.available_width() - 2.0 * (widgets::SIDE + 3.0)).max(40.0);
				let hint = if self.file { tr("Search the file") } else { tr("Search the scene") };
				ui.add_sized([w, 26.0], TextEdit::singleline(&mut self.query).hint_text(format!("{}  {hint}", icon::MAGNIFYING_GLASS)).align(Align2::LEFT_CENTER));
				let r = widgets::icon_button(ui, icon::DATABASE, self.file);
				if widgets::tip(r, tr("File Data"), "", tr("Everything the file has: meshes, materials, pictures, also what no scene uses")).clicked() {
					self.file = !self.file;
				}
				let r = widgets::icon_button(ui, icon::PLUS, false);
				widgets::menu_on(&r, |ui| {
					menus::menu(cx, ui, "Add");
					ui.separator();
					if ui.button(format!("{}  {}", icon::FOLDER_PLUS, tr("New Collection"))).clicked() {
						cx.run("collection.new", json!({}));
					}
				});
				if !egui::Popup::is_any_open(ui.ctx()) {
					widgets::tip(r, tr("Add"), "Shift+A", tr("Shapes, lights, cameras and more"));
				}
			});
		});
		let now = cx.active();
		let mut scroll_to = None;
		if now != self.active {
			self.active = now;
			if let Some(a) = now
				&& self.last != Some(a)
			{
				self.reveal(cx, a);
				scroll_to = Some(a);
			}
		}
		let rows = self.rows(cx);
		let h = ROW;
		let foot = if self.file { 0.0 } else { 24.0 };
		let mut area = ScrollArea::vertical().auto_shrink(false).max_height((ui.available_height() - foot).max(20.0));
		if let Some(i) = scroll_to.and_then(|a| rows.iter().position(|r| matches!(r.what, What::Object(o) if o == a))) {
			let id = ui.scope_id().with("tree");
			let seen = egui::scroll_area::State::load(ui.ctx(), ui.make_persistent_id(id)).map_or(0.0, |s| s.unclamped_offset().y);
			let y = i as f32 * h;
			if y < seen || y > seen + ui.available_height() - 40.0 {
				area = area.vertical_scroll_offset((y - ui.available_height() * 0.4).max(0.0));
			}
		}
		ui.spacing_mut().item_spacing.y = 0.0;
		let mods = ui.input(|i| i.modifiers);
		let out = area.id_salt("tree").show_rows(ui, h, rows.len(), |ui, range| {
			for i in range {
				self.row(cx, ui, &rows, i, h, mods);
			}
		});
		if !self.file {
			let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), foot), Sense::hover());
			let d = &cx.s.doc;
			let (n, sel) = (d.scene_objects(d.scene).len(), d.selected().len());
			let t = if sel > 0 { trf("{} objects, {} selected", &[&n, &sel]) } else { trf("{} objects", &[&n]) };
			ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, theme::LINE));
			ui.painter().text(Pos2::new(r.left() + 12.0, r.center().y), Align2::LEFT_CENTER, t, FontId::proportional(11.0), FAINT);
		}
		// keys while the pointer is over the tree
		if ui.rect_contains_pointer(out.inner_rect) && !ui.ctx().text_edit_focused() {
			if cx.press("X") || cx.press("Delete") {
				cx.run("object.delete", json!({}));
			}
			if cx.press("H") {
				cx.run("object.hide", json!({}));
			}
			if cx.press("Alt+H") {
				cx.run("object.show", json!({}));
			}
			if cx.press("A") {
				cx.run("object.select", json!({ "action": "all" }));
			}
			if cx.press("F2")
				&& let Some(a) = now
			{
				self.rename = Some((a.into(), cx.s.doc.objects.get(a).unwrap().name.clone()));
			}
		}
	}
	fn save(&self) -> Json {
		json!({ "file": self.file })
	}
	fn load(&mut self, j: &Json) {
		self.file = j["file"].as_bool().unwrap_or(false);
	}
}
impl Outliner {
	fn row(&mut self, cx: &mut Cx, ui: &mut Ui, rows: &[Row], i: usize, h: f32, mods: egui::Modifiers) {
		let r = &rows[i];
		let d = &cx.s.doc;
		let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::click_and_drag());
		let p = ui.painter_at(rect);
		let data: Option<DataRef> = match &r.what {
			What::Object(o) => Some((*o).into()),
			What::Collection(c, _) => Some((*c).into()),
			What::Data(x) => Some(*x),
			What::Kind(_) => None,
		};
		let (mut text, mut mark, mut on) = (TEXT, DIM, false);
		let (ic, name) = match &r.what {
			What::Object(o) => {
				let Some(x) = d.objects.get(*o) else { return };
				if x.selected {
					on = true;
					(text, mark) = if d.active() == Some(*o) { (ACCENT, ACCENT) } else { (theme::BRIGHT, theme::SELECT) };
				}
				if x.hide_viewport {
					(text, mark) = (text.gamma_multiply(0.5), mark.gamma_multiply(0.6));
				}
				(x.data.map_or(icon::CROSSHAIR_SIMPLE, |k| kind_icon(k.kind)), x.name.clone())
			}
			What::Collection(c, root) => {
				let k = d.collections.get(*c).unwrap();
				if k.hide_viewport {
					text = text.gamma_multiply(0.5);
				}
				(if *root { icon::FILM_SLATE } else { icon::FOLDER }, if *root { d.active_scene().name.clone() } else { k.name.clone() })
			}
			What::Data(x) => {
				text = DIM;
				(kind_icon(x.kind), d.name_of(*x).unwrap_or("").to_string())
			}
			What::Kind(k) => (kind_icon(*k), format!("{} ({})", tr(&crate::props::nice(k.root())), d.refs(*k).len())),
		};
		let body = Rect::from_min_max(Pos2::new(rect.left() + 5.0, rect.top()), Pos2::new(rect.right() - 5.0, rect.bottom()));
		let hot = resp.hovered() || ui.rect_contains_pointer(rect);
		if on {
			// neighbours that are chosen as well grow together
			let chosen = |j: Option<usize>| j.and_then(|j| rows.get(j)).is_some_and(|r| matches!(r.what, What::Object(o) if d.objects.get(o).is_some_and(|o| o.selected)));
			let (up, down) = (if chosen(i.checked_sub(1)) { 0 } else { theme::ROUND }, if chosen(Some(i + 1)) { 0 } else { theme::ROUND });
			p.rect_filled(body, egui::CornerRadius { nw: up, ne: up, sw: down, se: down }, if hot { theme::TINT_HOT } else { theme::TINT });
		} else if hot {
			p.rect_filled(body, theme::ROUND, theme::FIELD);
		}
		let base_x = rect.left() + 9.0;
		for k in 0..r.depth {
			let x = base_x + 5.5 + k as f32 * STEP;
			p.vline(x, rect.y_range(), Stroke::new(1.0, theme::LINE));
		}
		let mut x = base_x + r.depth as f32 * STEP;
		let by_default = matches!(r.what, What::Collection(..));
		if r.kids {
			let open = self.is_open(&r.key, by_default);
			let hit = Rect::from_center_size(Pos2::new(x + 5.5, rect.center().y), Vec2::new(17.0, ROW));
			let b = ui.interact(hit, ui.scope_id().with(("fold", i)), Sense::click());
			crate::props::arrow(&p, hit.center(), open as u8 as f32, if b.hovered() { TEXT } else { FAINT });
			if b.clicked() {
				self.toggle(&r.key, by_default);
			}
		} else if r.depth > 0 {
			p.hline((x - STEP + 5.5)..=(x + 4.0), rect.center().y, Stroke::new(1.0, theme::LINE));
		}
		x += 23.0;
		p.text(Pos2::new(x, rect.center().y), Align2::CENTER_CENTER, ic, FontId::proportional(14.5), mark);
		x += 13.0;
		let switches = matches!(r.what, What::Object(_) | What::Collection(_, false));
		let base = data.map(|t| d.path_of(t)).unwrap_or_default();
		// sign when it is on, sign when it is off; the eye is always there, the others when they say something
		let marks: Vec<(&str, &str, &str, &str, bool)> = [("hide_viewport", icon::EYE, icon::EYE_CLOSED, "Seen in the views"), ("hide_render", icon::CAMERA, icon::CAMERA_SLASH, "Seen in the picture"), ("hide_select", icon::CURSOR, icon::LOCK_SIMPLE, "Can be selected in the views")]
			.into_iter()
			.filter(|_| switches)
			.map(|(f, on, off, t)| (f, on, off, t, d.get_value(&format!("{base}/{f}")).ok().and_then(|v| v.as_bool()).unwrap_or(false)))
			.filter(|m| hot || m.4 || m.0 == "hide_viewport")
			.collect();
		let right = body.right() - 4.0 - marks.len() as f32 * 20.0;
		// ---- renaming in place
		if let Some((t, s)) = &mut self.rename
			&& Some(*t) == data
			&& data.is_some()
		{
			let e = ui.put(Rect::from_min_max(Pos2::new(x - 4.0, rect.top() + 1.0), Pos2::new(right, rect.bottom() - 1.0)), TextEdit::singleline(s).margin(egui::Margin::symmetric(4, 0)).align(Align2::LEFT_CENTER));
			if !e.has_focus() && !e.lost_focus() {
				e.request_focus();
			}
			if e.lost_focus() {
				let (t, s) = self.rename.take().unwrap();
				if !ui.input(|i| i.key_pressed(Key::Escape)) && !s.is_empty() && cx.s.doc.name_of(t) != Some(&s) {
					let path = cx.s.doc.path_of(t);
					cx.run("data.rename", json!({ "target": path, "name": s }));
				}
			}
			return;
		}
		p.with_clip_rect(Rect::from_min_max(rect.min, Pos2::new(right, rect.bottom()))).text(Pos2::new(x, rect.center().y), Align2::LEFT_CENTER, &name, FontId::proportional(12.5), text);
		// ---- switches at the right
		for (k, (f, on, off, tip, v)) in marks.into_iter().enumerate() {
			let hit = Rect::from_center_size(Pos2::new(body.right() - 13.0 - k as f32 * 20.0, rect.center().y), Vec2::new(20.0, ROW));
			let b = ui.interact(hit, ui.scope_id().with((f, i)), Sense::click());
			let c = if b.hovered() { theme::BRIGHT } else if v { FAINT } else { DIM };
			p.text(hit.center(), Align2::CENTER_CENTER, if v { off } else { on }, FontId::proportional(13.5), c);
			if b.on_hover_text(tr(tip)).clicked() {
				cx.run("prop.set", json!({ "path": format!("{base}/{f}"), "value": !v }));
			}
		}
		// ---- selecting
		match &r.what {
			What::Object(o) => {
				let o = *o;
				if resp.clicked() {
					let act = if mods.command { if cx.s.doc.objects.get(o).is_some_and(|x| x.selected) { "remove" } else { "add" } } else if mods.shift { "add" } else { "set" };
					let mut names = vec![name.clone()];
					if mods.shift
						&& let Some(a) = self.last
					{
						let at = |o| rows.iter().position(|r| matches!(r.what, What::Object(x) if x == o));
						if let (Some(a), Some(b)) = (at(a), at(o)) {
							names = rows[a.min(b)..=a.max(b)].iter().filter_map(|r| if let What::Object(o) = r.what { cx.s.doc.objects.get(o).map(|o| o.name.clone()) } else { None }).collect();
						}
					}
					self.last = Some(o);
					self.active = Some(o);
					cx.run("object.select", json!({ "objects": names, "action": act }));
				}
				if resp.drag_started() {
					resp.dnd_set_drag_payload(o);
				}
				if let Some(q) = resp.dnd_release_payload::<Id<Object>>().filter(|q| **q != o) {
					let l = dragged(cx, *q);
					cx.run("object.parent", json!({ "parent": name, "objects": l }));
				}
			}
			What::Collection(c, root) => {
				if let Some(q) = resp.dnd_release_payload::<Id<Object>>() {
					let l = dragged(cx, *q);
					let n = cx.s.doc.collections.get(*c).unwrap().name.clone();
					let _ = root;
					cx.run("collection.move_to", json!({ "collection": n, "objects": l }));
				}
				if resp.clicked() {
					let k = cx.s.doc.collections.get(*c).unwrap();
					let l: Vec<String> = k.objects.iter().filter_map(|o| cx.s.doc.objects.get(*o)).map(|o| o.name.clone()).collect();
					if !l.is_empty() {
						cx.run("object.select", json!({ "objects": l }));
					}
				}
			}
			What::Kind(_) => {
				if resp.clicked() {
					self.toggle(&r.key, false);
				}
			}
			What::Data(_) => {}
		}
		if resp.dnd_hover_payload::<Id<Object>>().is_some() {
			p.rect_stroke(body, theme::ROUND, Stroke::new(1.5, ACCENT), egui::StrokeKind::Inside);
		}
		if resp.double_clicked()
			&& let Some(t) = data.filter(|_| !matches!(r.what, What::Collection(_, true)))
		{
			self.rename = Some((t, name.clone()));
		}
		resp.right_menu(|ui| {
			let Some(t) = data else { return };
			if ui.button(tr("Rename")).clicked() {
				self.rename = Some((t, name.clone()));
			}
			if ui.button(tr("Copy Property Path")).clicked() {
				ui.ctx().copy_text(base.clone());
			}
			match &r.what {
				What::Object(_) => {
					ui.separator();
					for id in ["object.duplicate", "object.delete", "object.hide", "object.show", "object.copy"] {
						if let Some(c) = cx.s.reg.clone().get(id) {
							crate::menus::item(cx, ui, c);
						}
					}
					if ui.button(tr("Clear Parent")).clicked() {
						cx.run("object.parent", json!({ "parent": "-", "objects": [name] }));
					}
				}
				What::Collection(..) => {
					if ui.button(tr("New Collection")).clicked() {
						cx.run("collection.new", json!({ "parent": name }));
					}
					if !matches!(r.what, What::Collection(_, true)) && ui.button(tr("Delete")).clicked() {
						cx.run("data.delete", json!({ "target": base }));
					}
				}
				_ => {
					if ui.button(tr("Duplicate")).clicked() {
						cx.run("data.duplicate", json!({ "target": base }));
					}
					if ui.button(tr("Delete")).clicked() {
						cx.run("data.delete", json!({ "target": base }));
					}
				}
			}
		});
	}
}
/// What a drag moves: the whole selection when it began on a selected object.
fn dragged(cx: &Cx, o: Id<Object>) -> Vec<String> {
	let d = &cx.s.doc;
	let l = if d.objects.get(o).is_some_and(|o| o.selected) { d.selected() } else { vec![o] };
	l.into_iter().filter_map(|o| d.objects.get(o)).map(|o| o.name.clone()).collect()
}
