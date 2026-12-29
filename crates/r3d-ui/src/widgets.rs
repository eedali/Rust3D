//! Small parts that everything in the window is made of: quiet buttons, switches, segments, tabs, menus, what floats.
use crate::i18n::tr;
use crate::theme::{self, ACCENT, DIM, FAINT, TEXT};
use egui::containers::menu::{MenuButton, MenuConfig, SubMenuButton, is_in_menu};
use egui::{Align, Align2, Button, Color32, ComboBox, CornerRadius, FontId, Frame, InnerResponse, IntoAtoms, Layout, Margin, Popup, Rect, Response, RichText, Sense, Shadow, Stroke, StrokeKind, Style, Ui, UiKind, UiStackInfo, Vec2, WidgetInfo, pos2};
use egui_phosphor::regular as icon;

/// Side of a button that has only an icon, and the size of the icon in it.
pub const SIDE: f32 = 26.0;
pub const ICON: f32 = 15.0;

// ---- menus
/// Entries of menus: no ground until the pointer is on them, with room on both sides.
pub fn menu_look(s: &mut Style) {
	s.spacing.button_padding = Vec2::new(8.0, 3.0);
	s.spacing.item_spacing.y = 1.0;
	s.spacing.interact_size.y = 25.0;
	let w = &mut s.visuals.widgets;
	(w.inactive.weak_bg_fill, w.inactive.bg_fill) = (Color32::TRANSPARENT, theme::FIELD);
}
fn config() -> MenuConfig {
	MenuConfig::new().style(menu_look).submenu_gap(4.0)
}
/// What a menu tells the menus it opens: how they look.
pub fn menu_info() -> UiStackInfo {
	UiStackInfo::new(UiKind::Menu).with_tag_value(MenuConfig::MENU_CONFIG_TAG, config())
}
/// A button that opens a menu. In a menu it opens another one beside it.
pub fn menu<'a, R>(ui: &mut Ui, text: impl IntoAtoms<'a>, add: impl FnOnce(&mut Ui) -> R) -> InnerResponse<Option<R>> {
	menu_from(ui, Button::new(text).frame_when_inactive(false), add)
}
/// The same with a button that looks as the caller wants.
pub fn menu_from<'a, R>(ui: &mut Ui, b: Button<'a>, add: impl FnOnce(&mut Ui) -> R) -> InnerResponse<Option<R>> {
	let (r, i) = if is_in_menu(ui) { SubMenuButton::from_button(b.right_text(RichText::new(icon::CARET_RIGHT).size(11.0).color(DIM))).ui(ui, add) } else { MenuButton::from_button(b).config(config()).ui(ui, add) };
	InnerResponse::new(i.map(|i| i.inner), r)
}
/// The menu of the right mouse button.
pub trait RightMenu {
	fn right_menu(&self, add: impl FnOnce(&mut Ui)) -> Option<InnerResponse<()>>;
}
impl RightMenu for Response {
	fn right_menu(&self, add: impl FnOnce(&mut Ui)) -> Option<InnerResponse<()>> {
		Popup::context_menu(self).style(menu_look).info(menu_info()).show(add)
	}
}
/// A menu below something that is drawn by hand.
pub fn menu_on(r: &Response, add: impl FnOnce(&mut Ui)) {
	Popup::menu(r).style(menu_look).gap(4.0).info(menu_info()).show(add);
}
/// Settings below a button. They stay until one clicks beside them.
pub fn drop_on(r: &Response, add: impl FnOnce(&mut Ui)) {
	Popup::menu(r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).style(menu_look).gap(4.0).info(menu_info()).show(|ui| egui::ScrollArea::vertical().max_height((ui.ctx().content_rect().height() * 0.7).max(120.0)).show(ui, add));
}
/// A list to choose from, with the sign this window has for it.
pub fn combo(id: impl egui::AsIdSalt) -> ComboBox<'static> {
	ComboBox::from_id_salt(id).icon(|ui, r, v, _| caret(ui.painter(), r.center(), v.fg_stroke.color.gamma_multiply(0.7))).popup_style(egui::style::StyleModifier::new(menu_look))
}
/// A small arrow that points down.
pub fn caret(p: &egui::Painter, c: egui::Pos2, k: Color32) {
	p.add(egui::Shape::line(vec![c + Vec2::new(-3.5, -1.8), c + Vec2::new(0.0, 1.8), c + Vec2::new(3.5, -1.8)], Stroke::new(1.3, k)));
}

// ---- buttons
/// A button with an icon alone. Chosen, its icon is in the accent.
pub fn icon_button(ui: &mut Ui, i: &str, on: bool) -> Response {
	sized_icon(ui, i, on, Vec2::splat(SIDE), ICON)
}
pub fn sized_icon(ui: &mut Ui, i: &str, on: bool, size: Vec2, z: f32) -> Response {
	let (r, resp) = ui.allocate_exact_size(size, Sense::click());
	resp.widget_info(|| WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), on, i));
	if ui.is_rect_visible(r) {
		let hot = resp.hovered() || resp.has_focus();
		let fill = if on { if hot { theme::TINT_HOT } else { theme::TINT } } else if hot { theme::FIELD_HOT } else { Color32::TRANSPARENT };
		let c = if on { ACCENT } else if hot { theme::BRIGHT } else { ui.visuals().override_text_color.unwrap_or(TEXT).gamma_multiply(0.86) };
		let c = if ui.is_enabled() { c } else { FAINT };
		ui.painter().rect_filled(r, theme::ROUND, fill);
		ui.painter().text(r.center(), Align2::CENTER_CENTER, i, FontId::proportional(z), c);
	}
	resp
}
/// The same for something that is on or off.
pub fn flip(ui: &mut Ui, on: &mut bool, i: &str) -> Response {
	let mut r = icon_button(ui, i, *on);
	if r.clicked() {
		*on = !*on;
		r.mark_changed();
	}
	r
}
/// The same a little smaller, for the first line of a card.
pub fn small_icon(ui: &mut Ui, i: &str, on: bool) -> Response {
	sized_icon(ui, i, on, Vec2::splat(22.0), 14.0)
}
/// The narrow button beside another one that opens what else there is to it.
pub fn more(ui: &mut Ui) -> Response {
	let (r, resp) = ui.allocate_exact_size(Vec2::new(13.0, SIDE), Sense::click());
	resp.widget_info(|| WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), "more"));
	let hot = resp.hovered();
	ui.painter().rect_filled(r, theme::ROUND, if hot { theme::FIELD_HOT } else { Color32::TRANSPARENT });
	caret(ui.painter(), r.center(), if hot { theme::BRIGHT } else { DIM });
	resp
}
/// The arrow that opens and closes a card.
pub fn fold_arrow(ui: &mut Ui, open: bool) -> Response {
	let (r, resp) = ui.allocate_exact_size(Vec2::new(16.0, 22.0), Sense::click());
	resp.widget_info(|| WidgetInfo::selected(egui::Role::Button, true, open, "fold"));
	crate::props::arrow(ui.painter(), r.center(), open as u8 as f32, if resp.hovered() { TEXT } else { DIM });
	resp
}
/// What else can be done with a card, behind three dots.
pub fn dots(ui: &mut Ui, add: impl FnOnce(&mut Ui)) -> Response {
	let r = small_icon(ui, icon::DOTS_THREE_VERTICAL, false);
	menu_on(&r, |ui| {
		ui.set_min_width(180.0);
		add(ui);
	});
	r
}
/// The line between the first line of a card and what is in it.
pub fn inside(ui: &mut Ui) {
	let w = ui.available_width();
	let (r, _) = ui.allocate_exact_size(Vec2::new(w, 3.0), Sense::hover());
	ui.painter().hline(r.expand2(Vec2::new(5.0, 0.0)).x_range(), r.top(), Stroke::new(1.0, theme::LINE));
}
/// The one thing to do here: filled with the accent.
pub fn main_button(ui: &mut Ui, text: &str) -> Response {
	let b = Button::new(RichText::new(text).font(FontId::new(12.5, theme::semibold())).color(theme::ON_ACCENT));
	ui.scope(|ui| {
		let w = &mut ui.visuals_mut().widgets;
		(w.inactive.weak_bg_fill, w.hovered.weak_bg_fill, w.active.weak_bg_fill) = (ACCENT, theme::ACCENT_HOT, theme::SELECT);
		ui.spacing_mut().button_padding.x = 14.0;
		ui.add(b.min_size(Vec2::new(0.0, 28.0)))
	})
	.inner
}
/// Buttons of which exactly one is chosen, in one shape. Gives the one that was clicked.
pub fn segments<T: PartialEq + Copy>(ui: &mut Ui, now: T, l: &[(T, &str, &str)]) -> Option<T> {
	let mut hit = None;
	Frame::new().fill(theme::INPUT).corner_radius(theme::ROUND + 1).inner_margin(2).show(ui, |ui| {
		ui.horizontal(|ui| {
			ui.spacing_mut().item_spacing.x = 1.0;
			ui.spacing_mut().interact_size.y = 22.0;
			ui.spacing_mut().button_padding = Vec2::new(8.0, 2.0);
			for (v, i, t) in l {
				let on = *v == now;
				let text = if i.is_empty() { tr(t).to_string() } else if t.is_empty() { i.to_string() } else { format!("{i}  {}", tr(t)) };
				if ui.add(Button::selectable(on, text)).clicked() && !on {
					hit = Some(*v);
				}
			}
		});
	});
	hit
}

// ---- on and off
/// A switch with its text. In a row of other things it stands before the text, else at the right edge.
pub fn check(ui: &mut Ui, on: &mut bool, text: impl Into<String>) -> Response {
	let text: String = text.into();
	let (w, h) = (26.0, ui.spacing().interact_size.y);
	let row = ui.layout().is_horizontal();
	let font = egui::TextStyle::Body.resolve(ui.style());
	let room = if row { f32::INFINITY } else { (ui.available_width() - w - 8.0).max(20.0) };
	let mut job = egui::text::LayoutJob::simple(text.clone(), font, Color32::PLACEHOLDER, room);
	job.wrap.max_rows = 1;
	let g = ui.painter().layout_job(job);
	let gap = if text.is_empty() { 0.0 } else { 7.0 };
	let size = Vec2::new(if row || text.is_empty() { w + gap + g.size().x } else { ui.available_width().max(w + gap + g.size().x.min(room)) }, h);
	let (r, mut resp) = ui.allocate_exact_size(size, Sense::click());
	if resp.clicked() {
		*on = !*on;
		resp.mark_changed();
	}
	let v = *on;
	resp.widget_info(|| WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), v, &text));
	if ui.is_rect_visible(r) {
		let hot = resp.hovered() || resp.has_focus();
		let k = ui.ctx().animate_bool_with_time(resp.id, v, 0.09);
		let c = if row { r.left() + w * 0.5 } else { r.right() - w * 0.5 };
		let s = Rect::from_center_size(pos2(c, r.center().y), Vec2::new(w, 14.0));
		let p = ui.painter();
		let off = if hot { theme::EDGE } else { theme::FIELD_HOT };
		p.rect_filled(s, 7.0, off.lerp_to_gamma(if hot { theme::ACCENT_HOT } else { ACCENT }, k));
		p.circle_filled(pos2(egui::lerp(s.left() + 7.0..=s.right() - 7.0, k), s.center().y), 5.0, theme::TEXT.lerp_to_gamma(theme::ON_ACCENT, k));
		let t = pos2(if row { s.right() + gap } else { r.left() }, r.center().y - g.size().y * 0.5);
		let c = ui.visuals().override_text_color.unwrap_or(if hot { theme::BRIGHT } else { TEXT });
		p.galley(t, g, c);
	}
	resp
}

/// A part of a card that folds away.
pub fn fold(title: impl IntoAtoms<'static>) -> egui::CollapsingHeader<'static> {
	egui::CollapsingHeader::new(title).icon(|ui, k, r| crate::props::arrow(ui.painter(), r.rect.center(), k, if r.hovered() { TEXT } else { DIM }))
}

// ---- keys
/// Room the caps of these keys need.
pub fn caps_width(ui: &Ui, keys: &str) -> f32 {
	split_keys(keys).iter().map(|k| cap(ui, k).1 + 3.0).sum::<f32>() - 3.0
}
fn cap(ui: &Ui, k: &str) -> (std::sync::Arc<egui::Galley>, f32) {
	let g = ui.painter().layout_no_wrap(crate::i18n::key(k).to_string(), FontId::new(10.5, theme::medium()), DIM);
	let w = (g.size().x + 9.0).max(17.0);
	(g, w)
}
/// A key as it is printed on the keyboard; `Ctrl+Shift+S` becomes three of them.
pub fn keycaps(ui: &mut Ui, keys: &str) {
	ui.spacing_mut().item_spacing.x = 3.0;
	// the parts of a mouse have names, keys are called what stands on them
	let keys = if keys.ends_with("Middle") || keys == "Wheel" { tr(keys) } else { keys };
	for k in split_keys(keys) {
		let (g, w) = cap(ui, k);
		let (r, _) = ui.allocate_exact_size(Vec2::new(w, 16.0), Sense::hover());
		ui.painter().rect(r, 4.0, theme::FIELD, Stroke::new(1.0, theme::EDGE), StrokeKind::Inside);
		ui.painter().galley(r.center() - g.size() * 0.5, g, DIM);
	}
}
/// The same in one text, `Strg+Umschalt+S`.
pub fn key_names(keys: &str) -> String {
	split_keys(keys).into_iter().map(crate::i18n::key).collect::<Vec<_>>().join("+")
}
/// The plus between keys divides them, the plus key does not.
fn split_keys(keys: &str) -> Vec<&str> {
	let mut l = Vec::new();
	let mut rest = keys.trim();
	while let Some(i) = rest.char_indices().skip(1).find(|c| c.1 == '+' && c.0 + 1 < rest.len()).map(|c| c.0) {
		l.push(rest[..i].trim());
		rest = rest[i + 1..].trim();
	}
	if !rest.is_empty() {
		l.push(rest);
	}
	// always in the order people read them, however they were written down
	l.sort_by_key(|k| ["Ctrl", "Shift", "Alt"].iter().position(|m| m == k).unwrap_or(3));
	l
}
/// What stands under the pointer after a moment: name, key, what it is good for.
pub fn tip(r: Response, name: &str, keys: &str, text: &str) -> Response {
	r.on_hover_ui(|ui| tip_ui(ui, name, keys, text))
}
pub fn tip_ui(ui: &mut Ui, name: &str, keys: &str, text: &str) {
	ui.set_max_width(300.0);
	ui.horizontal(|ui| {
		ui.label(RichText::new(name).font(FontId::new(12.5, theme::medium())).color(theme::BRIGHT));
		if !keys.is_empty() {
			ui.add_space(6.0);
			keycaps(ui, keys);
		}
	});
	if !text.is_empty() && text != name {
		ui.label(RichText::new(text).color(DIM));
	}
}

// ---- frames
/// What lies over a picture: thin edge, soft shadow.
pub fn float() -> Frame {
	Frame::new().fill(theme::FLOAT).stroke(Stroke::new(1.0, theme::LINE)).corner_radius(theme::ROUND_FLOAT).inner_margin(Margin::symmetric(4, 4)).shadow(Shadow { offset: [0, 3], blur: 12, spread: 0, color: Color32::from_black_alpha(80) })
}
/// A field to search in.
pub fn search(ui: &mut Ui, text: &mut String, w: f32) -> Response {
	let r = ui.add_sized([w, 24.0], egui::TextEdit::singleline(text).hint_text(format!("{}  {}", icon::MAGNIFYING_GLASS, tr("Search"))).align(Align2::LEFT_CENTER));
	if r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
		text.clear();
	}
	r
}
/// Something that floats in the view, with its buttons in a row. Gives where it is.
pub fn pill(ui: &Ui, name: &str, at: egui::Pos2, pivot: Align2, all: Rect, add: impl FnOnce(&mut Ui)) -> Rect {
	egui::Area::new(ui.scope_id().with(name))
		.fixed_pos(at)
		.pivot(pivot)
		.constrain_to(all)
		.show(ui.ctx(), |ui| {
			float().show(ui, |ui| {
				ui.spacing_mut().item_spacing.x = 2.0;
				ui.spacing_mut().interact_size.y = SIDE;
				ui.horizontal(add);
			});
		})
		.response
		.rect
}
pub fn shelf() -> Frame {
	Frame::new().fill(theme::PANEL).stroke(Stroke::new(1.0, theme::LINE)).corner_radius(theme::ROUND_FLOAT).inner_margin(Margin::same(8))
}
pub fn card() -> Frame {
	Frame::new().fill(theme::CARD).stroke(Stroke::new(1.0, theme::LINE)).corner_radius(theme::ROUND_CARD).inner_margin(Margin::symmetric(10, 6))
}
/// The first line of an editor: its name, then what belongs to it. What does not fit is reached with the wheel, and a
/// shade tells that there is more.
pub fn bar<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
	let r = Frame::new().fill(theme::HEADER).inner_margin(Margin::symmetric(8, 4)).show(ui, |ui| {
		ui.set_width(ui.available_width());
		row(ui, |ui| {
			pane_title(ui);
			add(ui)
		})
	});
	line_below(ui, r.response.rect);
	r.inner
}
/// The far end of a `bar`. Where the room is too small for it, it follows the rest and the wheel leads there.
pub fn far_end(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
	let id = ui.scope_id().with("far end");
	let before = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
	let layout = if ui.available_width() < before { Layout::left_to_right(Align::Center) } else { Layout::right_to_left(Align::Center) };
	let now = ui.with_layout(layout, |ui| {
		add(ui);
		ui.min_rect().width()
	}).inner;
	if (now - before).abs() > 0.5 {
		ui.data_mut(|d| d.insert_temp(id, now));
		ui.ctx().request_repaint();
	}
}
/// The same along the bottom of an editor, in a place that is already taken.
pub fn foot<R>(ui: &mut Ui, r: Rect, add: impl FnOnce(&mut Ui) -> R) -> R {
	ui.painter().rect_filled(r, 0.0, theme::HEADER);
	ui.painter().hline(r.x_range(), r.top() + 0.5, Stroke::new(1.0, theme::LINE));
	row(&mut ui.new_child(egui::UiBuilder::new().id_salt("foot").max_rect(r.shrink2(Vec2::new(8.0, ((r.height() - SIDE) * 0.5).max(0.0))))), add)
}
/// Height of what `foot` draws.
pub const FOOT: f32 = 35.0;
fn row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
	let s = egui::ScrollArea::horizontal().id_salt("bar").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
		ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), SIDE), Layout::left_to_right(Align::Center), |ui| {
			ui.set_min_height(SIDE);
			ui.set_max_height(SIDE);
			ui.spacing_mut().item_spacing.x = 4.0;
			add(ui)
		})
		.inner
	});
	let (r, left) = (s.inner_rect, s.state.clamped_offset().x);
	for (more, x, way) in [(left > 1.0, r.left(), 1.0), (s.content_size.x - left > r.width() + 1.0, r.right(), -1.0)] {
		if more {
			let mut m = egui::Mesh::default();
			for (d, k) in [(0.0, theme::HEADER), (18.0, theme::HEADER), (44.0, Color32::TRANSPARENT)] {
				for y in [r.top(), r.bottom()] {
					m.colored_vertex(pos2(x + way * d, y), k);
				}
			}
			for i in [0, 2] {
				m.add_triangle(i, i + 1, i + 2);
				m.add_triangle(i + 1, i + 2, i + 3);
			}
			ui.painter().add(m);
			let c = pos2(x + way * 6.0, r.center().y);
			ui.painter().add(egui::Shape::line(vec![c + Vec2::new(1.8 * way, -3.5), c - Vec2::new(1.8 * way, 0.0), c + Vec2::new(1.8 * way, 3.5)], Stroke::new(1.3, DIM)));
		}
	}
	s.inner
}
pub fn line_below(ui: &Ui, r: Rect) {
	ui.painter().hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, theme::LINE));
}
/// A thin line between groups of a bar.
pub fn gap(ui: &mut Ui) {
	let (r, _) = ui.allocate_exact_size(Vec2::new(9.0, 16.0), Sense::hover());
	ui.painter().vline(r.center().x, r.y_range(), Stroke::new(1.0, theme::EDGE));
}

// ---- tabs
/// Texts in a row, the chosen one underlined. Gives the one that was clicked.
pub fn tabs<T: PartialEq + Copy>(ui: &mut Ui, now: T, l: &[(T, String)], h: f32) -> Option<T> {
	let mut hit = None;
	let r = ui.horizontal(|ui| {
		ui.spacing_mut().item_spacing.x = 0.0;
		for (v, t) in l {
			let on = *v == now;
			let g = ui.painter().layout_no_wrap(t.clone(), FontId::new(12.5, theme::medium()), Color32::PLACEHOLDER);
			let (r, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 20.0, h), Sense::click());
			resp.widget_info(|| WidgetInfo::selected(egui::Role::Tab, true, on, t));
			let c = if on { theme::BRIGHT } else if resp.hovered() { TEXT } else { DIM };
			ui.painter().galley(r.center() - g.size() * 0.5, g, c);
			if on {
				ui.painter().rect_filled(Rect::from_min_max(pos2(r.left() + 8.0, r.bottom() - 2.0), pos2(r.right() - 8.0, r.bottom())), 1.0, ACCENT);
			}
			if resp.clicked() && !on {
				hit = Some(*v);
			}
		}
	});
	ui.painter().hline(ui.max_rect().x_range(), r.response.rect.bottom() - 0.5, Stroke::new(1.0, theme::LINE));
	hit
}
/// Edge of a field or cell: thin, brighter under the pointer, in the accent when chosen.
pub fn edge(ui: &Ui, r: Rect, round: impl Into<CornerRadius>, on: bool, hot: bool) {
	let c = if on { ACCENT } else if hot { theme::EDGE } else { theme::LINE };
	ui.painter().rect_stroke(r, round, Stroke::new(1.0, c), StrokeKind::Inside);
}
/// Nothing is here yet: a sign, what is missing, and what to do about it.
pub fn empty(ui: &mut Ui, i: &str, title: &str, text: &str) {
	ui.vertical_centered(|ui| {
		ui.add_space((ui.available_height() * 0.28).clamp(12.0, 160.0));
		ui.label(RichText::new(i).size(24.0).color(FAINT));
		ui.add_space(2.0);
		ui.label(RichText::new(title).font(FontId::new(12.5, theme::medium())).color(TEXT));
		if !text.is_empty() {
			ui.label(RichText::new(text).color(DIM));
		}
	});
}

// ---- the name of the editor in its own bar
/// What the menu at the name of an editor asks for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pane {
	/// another editor in this place
	Swap(&'static str),
	/// one more as a tab
	Add(&'static str),
	/// one more beside or below
	Right(&'static str),
	Down(&'static str),
	/// into a window of its own, and back
	Float,
	Back,
	Full,
	Close,
}
/// Set by the area before its editor is drawn: which editor it is, and whether it may be closed. The bar takes it, so that
/// only the first one an editor draws has the name.
#[derive(Clone, Copy)]
pub(crate) struct Named {
	pub id: u64,
	pub kind: &'static str,
	pub closes: bool,
	pub full: bool,
	/// it has a window of its own
	pub floats: bool,
}
fn named() -> egui::Id {
	egui::Id::unique("pane name")
}
fn wish() -> egui::Id {
	egui::Id::unique("pane wish")
}
pub(crate) fn name_next(ctx: &egui::Context, n: Option<Named>) {
	ctx.data_mut(|d| match n {
		Some(n) => {
			d.insert_temp(named(), n);
		}
		None => d.remove::<Named>(named()),
	});
}
fn take<T: 'static + Clone + Send + Sync>(ctx: &egui::Context, id: egui::Id) -> Option<T> {
	ctx.data_mut(|d| {
		let v = d.get_temp::<T>(id);
		if v.is_some() {
			d.remove::<T>(id);
		}
		v
	})
}
pub(crate) fn ask_for(ctx: &egui::Context, id: u64, p: Pane) {
	ctx.data_mut(|d| d.insert_temp(wish(), (id, p)));
}
/// What was asked for, and by which tab.
pub(crate) fn wished(ctx: &egui::Context) -> Option<(u64, Pane)> {
	take(ctx, wish())
}
/// The editor is alone in its place: its header has to tell what it is, there is no tab that does.
pub fn has_title(ui: &Ui) -> bool {
	ui.data(|d| d.get_temp::<Named>(named()).is_some())
}
pub fn pane_title(ui: &mut Ui) {
	let Some(n) = take::<Named>(ui.ctx(), named()) else { return };
	let d = crate::editors::def(n.kind);
	let text = RichText::new(format!("{}  {}", d.icon, tr(d.label))).font(FontId::new(12.5, theme::medium())).color(TEXT);
	let r = menu_from(ui, Button::new(text).sense(Sense::click_and_drag()).frame_when_inactive(false), |ui| pane_menu(ui, n));
	name_tip(r.response, n);
	gap(ui);
}
/// The same behind three dots, for an editor whose first line says what it shows already.
pub fn pane_dots(ui: &mut Ui) {
	let Some(n) = take::<Named>(ui.ctx(), named()) else { return };
	let r = menu_from(ui, Button::new(RichText::new(icon::DOTS_THREE_VERTICAL).size(ICON).color(DIM)).sense(Sense::click_and_drag()).frame_when_inactive(false), |ui| pane_menu(ui, n));
	name_tip(r.response, n);
}
fn name_tip(r: Response, n: Named) {
	crate::carry::handle(&r, n.id);
	if !crate::carry::carrying(&r.ctx) {
		tip(r, tr(crate::editors::def(n.kind).label), "", tr("Click: show something else here, divide this place, or close it. Drag: put it somewhere else."));
	}
}
/// All editors by what they are for. Gives the one that was clicked.
pub fn editor_list(ui: &mut Ui, now: &str) -> Option<&'static str> {
	let mut hit = None;
	crate::menus::scroll(ui, |ui| {
		for (t, l) in crate::editors::GROUPS {
			ui.add_space(3.0);
			ui.label(RichText::new(tr(t)).size(11.0).color(FAINT));
			for id in *l {
				let d = crate::editors::def(id);
				if ui.add(Button::selectable(*id == now, format!("{}  {}", d.icon, tr(d.label)))).clicked() {
					hit = Some(*id);
				}
			}
		}
	});
	hit
}
/// Everything that can be done with a place in the window.
pub(crate) fn pane_menu(ui: &mut Ui, n: Named) {
	let mut w = None;
	let list = |ui: &mut Ui, w: &mut Option<Pane>, f: fn(&'static str) -> Pane| {
		if let Some(k) = editor_list(ui, if matches!(f(""), Pane::Swap(_)) { n.kind } else { "" }) {
			*w = Some(f(k));
			ui.close();
		}
	};
	ui.set_min_width(190.0);
	menu(ui, format!("{}  {}", icon::SWAP, tr("Show Here")), |ui| list(ui, &mut w, Pane::Swap));
	if !n.full {
		menu(ui, format!("{}  {}", icon::TABS, tr("Add as a Tab")), |ui| list(ui, &mut w, Pane::Add));
		menu(ui, format!("{}  {}", icon::SQUARE_SPLIT_HORIZONTAL, tr("Add to the Right")), |ui| list(ui, &mut w, Pane::Right));
		menu(ui, format!("{}  {}", icon::SQUARE_SPLIT_VERTICAL, tr("Add Below")), |ui| list(ui, &mut w, Pane::Down));
	}
	ui.separator();
	let full = if n.full { (icon::ARROWS_IN, "Back to the Areas") } else { (icon::ARROWS_OUT, "Fill the Window") };
	if ui.add(Button::new(format!("{}  {}", full.0, tr(full.1))).shortcut_text(RichText::new(key_names("Ctrl+Space")).color(DIM))).clicked() {
		w = Some(Pane::Full);
		ui.close();
	}
	if n.floats && ui.button(format!("{}  {}", icon::ARROW_SQUARE_IN, tr("Put Back"))).clicked() {
		w = Some(Pane::Back);
		ui.close();
	}
	if n.closes && !n.full && !n.floats && ui.button(format!("{}  {}", icon::PICTURE_IN_PICTURE, tr("Float in a Window"))).clicked() {
		w = Some(Pane::Float);
		ui.close();
	}
	if n.closes && !n.full && ui.button(format!("{}  {}", icon::X, tr("Close"))).clicked() {
		w = Some(Pane::Close);
		ui.close();
	}
	if let Some(p) = w {
		ask_for(ui.ctx(), n.id, p);
	}
}

#[cfg(test)]
mod tests {
	#[test]
	fn keys_are_split_at_the_plus_between_them() {
		assert_eq!(super::split_keys("Ctrl+Shift+S"), ["Ctrl", "Shift", "S"]);
		assert_eq!(super::split_keys("Shift+Ctrl+B"), ["Ctrl", "Shift", "B"]);
		assert_eq!(super::split_keys("Ctrl++"), ["Ctrl", "+"]);
		assert_eq!(super::split_keys("+"), ["+"]);
		assert_eq!(super::split_keys("Ctrl+Numpad +"), ["Ctrl", "Numpad +"]);
	}
}
