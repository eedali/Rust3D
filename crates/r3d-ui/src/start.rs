//! What a new window shows before anything is opened: ways to begin, and the files that were open before.
use crate::i18n::{tr, trf};
use crate::logo::{self, Part};
use crate::theme::{self, DIM, FAINT, TEXT};
use crate::widgets::{self, tip};
use crate::{App, dock, title};
use egui::{Align, Align2, Color32, Context, FontId, Layout, Pos2, Rect, Response, RichText, Sense, Ui, UiBuilder, Vec2, WidgetInfo, pos2};
use egui_phosphor::regular as icon;
use serde_json::{Value as Json, json};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const SIZE: Vec2 = Vec2::new(640.0, 412.0);
const HEAD: f32 = 88.0;
const FOOT: f32 = 44.0;

pub(crate) struct Welcome {
	/// what it goes away with: a command by anybody, another workspace
	log: usize,
	at: usize,
	files: Vec<PathBuf>,
	/// work that was not saved, when it is from the last day
	kept: Option<(PathBuf, SystemTime)>,
}
/// Name, workspace, what is in the new file.
const NEW: [(&str, &str, &str); 5] = [
	("3D Scene", "Layout", "A cube, a light and a camera"),
	("Sculpture", "Sculpting", "A ball of clay and the brushes"),
	("Drawing", "2D", "Paper to draw and animate on"),
	("Film", "Video Editing", "Cut films, sound and titles"),
	("Empty File", "Layout", "Nothing at all"),
];
enum Act {
	New(usize),
	Open(PathBuf),
	Ask,
	Recover(PathBuf),
	Keys,
}

impl App {
	pub(crate) fn greet(&mut self) {
		let s = &self.cx.s;
		let day = |t: &SystemTime| t.elapsed().is_ok_and(|d| d.as_secs() < 86400);
		let files = self.cx.prefs.recent.iter().filter(|p| p.is_file()).cloned().collect();
		self.welcome = Some(Welcome { log: s.log.len(), at: self.at, files, kept: s.autosaves().into_iter().next().filter(|a| day(&a.1)) });
	}
	pub(crate) fn welcome(&mut self, ctx: &Context) {
		let Some(w) = self.welcome.take().filter(|w| w.log == self.cx.s.log.len() && w.at == self.at) else { return };
		// any other key does its work as well
		if self.cx.press("Esc") || !self.cx.presses.is_empty() {
			return;
		}
		let all = ctx.content_rect();
		let under = Rect::from_min_max(pos2(all.left(), all.top() + title::HEIGHT), all.max);
		let away = egui::Area::new(egui::Id::unique("behind the start")).order(egui::Order::Foreground).fixed_pos(under.min).show(ctx, |ui| {
			ui.painter().rect_filled(under, 0.0, Color32::from_black_alpha(110));
			ui.allocate_rect(under, Sense::click()).clicked()
		});
		let size = SIZE.min(under.size() - Vec2::splat(24.0));
		let mut act = None;
		let card = egui::Area::new(egui::Id::unique("start")).order(egui::Order::Foreground).fixed_pos(under.center() - size * 0.5).show(ctx, |ui| {
			widgets::float().fill(theme::PANEL).inner_margin(0).show(ui, |ui| {
				ui.set_min_size(size);
				ui.set_max_size(size);
				self.start_page(ui, &w, &mut act);
			});
		});
		ctx.move_to_top(card.response.layer_id);
		match act {
			None if away.inner => {}
			None => self.welcome = Some(w),
			Some(a) => self.begin(a),
		}
	}
	fn start_page(&mut self, ui: &mut Ui, w: &Welcome, act: &mut Option<Act>) {
		let r = ui.max_rect();
		let head = Rect::from_min_size(r.min, Vec2::new(r.width(), HEAD));
		let round = egui::CornerRadius { nw: theme::ROUND_FLOAT, ne: theme::ROUND_FLOAT, ..Default::default() };
		ui.painter().rect_filled(head, round, theme::HEADER);
		// the mark once more, large and faint, cut off by the head
		let mut big = ui.new_child(UiBuilder::new().max_rect(head));
		big.set_clip_rect(head.intersect(ui.clip_rect()));
		logo::paint(&big, Part::Mark, pos2(head.right() - 214.0, head.top() - 22.0), 132.0, logo::MINT.gamma_multiply(0.05));
		const H: f32 = 27.0;
		let at = pos2(head.left() + 26.0, head.center().y - H * 0.5);
		let m = logo::paint(ui, Part::Mark, at, H, logo::MINT);
		logo::paint(ui, Part::Word, pos2(m.right() + 14.0, at.y + H * 0.174), H * 0.674, theme::BRIGHT);
		ui.painter().text(pos2(head.right() - 22.0, head.center().y), Align2::RIGHT_CENTER, r3d_core::VERSION, FontId::proportional(12.0), DIM);
		widgets::line_below(ui, head);
		let foot = Rect::from_min_max(pos2(r.left(), r.bottom() - FOOT), r.max);
		let body = Rect::from_min_max(pos2(r.left() + 14.0, head.bottom() + 14.0), pos2(r.right() - 14.0, foot.top() - 6.0));
		let part = |a: f32, b: f32| UiBuilder::new().max_rect(Rect::from_min_max(pos2(a, body.top()), pos2(b, body.bottom()))).layout(Layout::top_down(Align::Min));
		let half = body.width() * 0.5;
		let mut l = ui.new_child(part(body.left(), body.left() + half - 8.0));
		caption(&mut l, tr("Begin With"));
		for (i, (name, space, text)) in NEW.iter().enumerate() {
			let sign = if *name == "Empty File" { icon::FILE_DASHED } else { dock::look(space).0 };
			if entry(&mut l, sign, tr(name), tr(text), "", true).clicked() {
				*act = Some(Act::New(i));
			}
		}
		let mut l = ui.new_child(part(body.left() + half + 8.0, body.right()));
		caption(&mut l, tr("Open Recent"));
		let room = if w.kept.is_some() { 4 } else { 5 };
		for p in w.files.iter().take(room) {
			let name = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
			let dir = p.parent().map(|d| d.display().to_string()).unwrap_or_default();
			let r = entry(&mut l, icon::FILE, &name, &dir, "", false);
			if tip(r, &name, "", &p.display().to_string()).clicked() {
				*act = Some(Act::Open(p.clone()));
			}
		}
		if w.files.is_empty() {
			l.horizontal(|ui| {
				ui.add_space(8.0);
				ui.label(RichText::new(tr("Files you open or save are listed here.")).color(DIM));
			});
		}
		if let Some((p, t)) = &w.kept {
			let min = t.elapsed().map_or(0, |d| d.as_secs() / 60);
			let ago = if min < 120 { trf("{} min", &[&min]) } else { trf("{} h", &[&(min / 60)]) };
			let name = from(p).unwrap_or_else(|| tr("untitled").into());
			let r = entry(&mut l, icon::CLOCK_COUNTER_CLOCKWISE, tr("Automatic Save"), &name, &ago, false);
			if tip(r, tr("Automatic Save"), "", tr("Opens the last copy the program saved by itself, as unsaved work")).clicked() {
				*act = Some(Act::Recover(p.clone()));
			}
		}
		ui.painter().hline(foot.x_range(), foot.top(), egui::Stroke::new(1.0, theme::LINE));
		let mut f = ui.new_child(UiBuilder::new().max_rect(foot.shrink2(Vec2::new(16.0, 0.0))).layout(Layout::left_to_right(Align::Center)));
		widgets::check(&mut f, &mut self.cx.prefs.welcome, tr("Start Page When the Program Starts"));
		f.with_layout(Layout::right_to_left(Align::Center), |ui| {
			if tip(widgets::main_button(ui, tr("Open...")), tr("Open..."), "Ctrl+O", tr("Files of Rust3D")).clicked() {
				*act = Some(Act::Ask);
			}
			if ui.add(egui::Button::new(format!("{}  {}", icon::KEYBOARD, tr("Shortcuts"))).frame_when_inactive(false)).clicked() {
				*act = Some(Act::Keys);
			}
		});
	}
	fn begin(&mut self, a: Act) {
		let ask = |me: &mut App| !me.cx.s.dirty() || me.cx.sure();
		match a {
			Act::Ask => self.cx.invoke("file.open"),
			Act::Keys => self.cx.show_editor = Some("shortcuts"),
			Act::Open(p) if ask(self) => drop(self.cx.run("file.open", json!({ "path": p }))),
			Act::Recover(p) if ask(self) => drop(self.cx.run("file.recover", json!({ "path": p }))),
			Act::New(i) if ask(self) => {
				let (name, space, _) = NEW[i];
				self.cx.run("file.new", json!({ "empty": name != "3D Scene" }));
				let first: Option<(&str, Json)> = match name {
					"Sculpture" => Some(("object.add_mesh", json!({ "kind": "ico_sphere", "subdivisions": 6, "radius": 1.0, "name": "Clay", "shade": "smooth" }))),
					"Drawing" => Some(("drawing.add", json!({}))),
					_ => None,
				};
				if let Some((id, p)) = first {
					self.cx.run(id, p);
					// what the file begins with is not work that could be lost
					self.cx.last = None;
					self.cx.s.reset(self.cx.s.doc.clone(), None);
				}
				if let Some(i) = self.spaces.iter().position(|s| s.name == space) {
					self.go_to(i);
				}
			}
			_ => {}
		}
	}
}
/// The name of the file an automatic save was made from.
fn from(p: &Path) -> Option<String> {
	let of = std::fs::read_to_string(p.with_extension("from")).ok()?;
	Some(Path::new(of.trim()).file_name()?.to_string_lossy().into_owned())
}
fn caption(ui: &mut Ui, t: &str) {
	ui.horizontal(|ui| {
		ui.add_space(8.0);
		ui.label(RichText::new(t).font(FontId::new(12.0, theme::medium())).color(DIM));
	});
	ui.add_space(2.0);
}
/// A line with an icon, a name and what is to say about it below.
fn entry(ui: &mut Ui, i: &str, name: &str, text: &str, end: &str, strong: bool) -> Response {
	ui.spacing_mut().item_spacing.y = 2.0;
	let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 43.0), Sense::click());
	resp.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, name));
	let hot = resp.hovered() || resp.has_focus();
	let p = ui.painter();
	if hot {
		p.rect_filled(r, theme::ROUND, theme::FIELD);
	}
	let tile = Rect::from_center_size(Pos2::new(r.left() + 22.0, r.center().y), Vec2::splat(28.0));
	p.rect_filled(tile, theme::ROUND, if strong { theme::TINT } else { theme::FIELD });
	p.text(tile.center(), Align2::CENTER_CENTER, i, FontId::proportional(15.0), if strong { theme::ACCENT } else { TEXT });
	let end = p.text(pos2(r.right() - 10.0, r.center().y), Align2::RIGHT_CENTER, end, FontId::proportional(11.0), FAINT);
	let left = tile.right() + 10.0;
	let line = |t: &str, f: FontId, c: Color32| {
		let mut j = egui::text::LayoutJob::simple(t.into(), f, c, (end.left() - 8.0 - left).max(20.0));
		j.wrap.max_rows = 1;
		j.wrap.break_anywhere = true;
		p.layout_job(j)
	};
	p.galley(pos2(left, r.top() + 5.0), line(name, FontId::new(12.5, theme::medium()), if hot { theme::BRIGHT } else { TEXT }), TEXT);
	p.galley(pos2(left, r.top() + 22.0), line(text, FontId::proportional(11.5), DIM), DIM);
	resp
}
