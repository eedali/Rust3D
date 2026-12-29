//! Colours, type and spacing: near black with a breath of blue, thin lines instead of boxes, one accent.
use egui::{Color32, CornerRadius, FontData, FontFamily, FontId, FontTweak, Margin, RichText, Shadow, Stroke, TextStyle, Vec2};
use std::sync::Arc;

/// Behind everything, between the areas.
pub const BG: Color32 = Color32::from_rgb(11, 13, 16);
/// Bars: title, status, tabs, headers of editors.
pub const HEADER: Color32 = Color32::from_rgb(17, 20, 24);
pub const PANEL: Color32 = Color32::from_rgb(20, 24, 28);
/// Something that lies on a panel.
pub const CARD: Color32 = Color32::from_rgb(26, 31, 36);
/// Where things are drawn and laid out: timelines, graphs, sheets.
pub const WELL: Color32 = Color32::from_rgb(15, 18, 21);
pub const FIELD: Color32 = Color32::from_rgb(34, 40, 47);
pub const FIELD_HOT: Color32 = Color32::from_rgb(45, 53, 61);
pub const INPUT: Color32 = Color32::from_rgb(13, 16, 19);
/// Thin lines between parts, and the edge of cards and fields.
pub const LINE: Color32 = Color32::from_rgb(36, 42, 49);
pub const EDGE: Color32 = Color32::from_rgb(50, 58, 67);
/// The colour of the mark. For lines, letters and small marks; dark letters on it where it fills something.
pub const ACCENT: Color32 = crate::logo::MINT;
pub const ACCENT_HOT: Color32 = Color32::from_rgb(134, 250, 220);
pub const ON_ACCENT: Color32 = Color32::from_rgb(6, 32, 26);
/// Ground of what is chosen; its letters are in the accent.
pub const TINT: Color32 = Color32::from_rgb(20, 58, 51);
pub const TINT_HOT: Color32 = Color32::from_rgb(25, 73, 64);
/// How far a field between two limits is filled.
pub const BAR: Color32 = Color32::from_rgb(28, 84, 73);
pub const TEXT: Color32 = Color32::from_rgb(222, 227, 232);
pub const BRIGHT: Color32 = Color32::from_rgb(246, 248, 250);
pub const DIM: Color32 = Color32::from_rgb(138, 149, 161);
pub const FAINT: Color32 = Color32::from_rgb(92, 102, 113);
pub const SELECT: Color32 = Color32::from_rgb(52, 196, 163);
pub const ACTIVE: Color32 = Color32::from_rgb(110, 250, 214);
/// a value moved by an animation curve, one with a key at this frame, one computed by a driver
pub const ANIMATED: Color32 = Color32::from_rgb(29, 62, 96);
pub const KEYED: Color32 = Color32::from_rgb(104, 77, 26);
pub const DRIVEN: Color32 = Color32::from_rgb(76, 54, 118);
pub const ERROR: Color32 = Color32::from_rgb(255, 107, 107);
/// Worth a look, but nothing is broken.
pub const WARN: Color32 = Color32::from_rgb(255, 190, 92);
pub const AXES: [Color32; 3] = [Color32::from_rgb(255, 92, 105), Color32::from_rgb(140, 214, 82), Color32::from_rgb(76, 148, 255)];
/// Ground of what floats over a picture.
pub const FLOAT: Color32 = Color32::from_rgba_premultiplied(18, 21, 25, 240);

/// Shape of small things (buttons, fields), of cards, and of what floats.
pub const ROUND: u8 = 6;
pub const ROUND_CARD: u8 = 8;
pub const ROUND_FLOAT: u8 = 10;

pub fn medium() -> FontFamily {
	FontFamily::Name("medium".into())
}
pub fn semibold() -> FontFamily {
	FontFamily::Name("semibold".into())
}
/// A title: heavier than the text round it.
pub fn title(t: impl Into<String>, size: f32) -> RichText {
	RichText::new(t).font(FontId::new(size, semibold())).color(BRIGHT)
}
/// Faces for Chinese, Japanese and Korean, that of the language on show first: they share signs that each writes in its
/// own way. Names of files and things can be in any of them.
fn eastern() -> [&'static str; 3] {
	match crate::i18n::spoken().code {
		"ja" => ["noto-jp", "noto-sc", "noto-kr"],
		"ko" => ["noto-kr", "noto-sc", "noto-jp"],
		_ => ["noto-sc", "noto-jp", "noto-kr"],
	}
}
fn fonts() -> egui::FontDefinitions {
	let mut f = egui::FontDefinitions::default();
	egui_phosphor::add_to_fonts(&mut f, egui_phosphor::Variant::Regular);
	// what Inter does not have comes from the faces that were there before it
	let rest = f.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
	for (name, bytes, family) in [
		("inter", &include_bytes!("../assets/fonts/Inter-Regular.ttf")[..], FontFamily::Proportional),
		("inter-medium", &include_bytes!("../assets/fonts/Inter-Medium.ttf")[..], medium()),
		("inter-semibold", &include_bytes!("../assets/fonts/Inter-SemiBold.ttf")[..], semibold()),
	] {
		f.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes).tweak(FontTweak { scale: 0.965, ..Default::default() })));
		let mut l = vec![name.to_string()];
		l.extend(rest.iter().cloned());
		f.families.insert(family, l);
	}
	for (name, bytes) in [
		("noto-sc", &include_bytes!("../assets/fonts/NotoSansSC-Regular.otf")[..]),
		("noto-jp", &include_bytes!("../assets/fonts/NotoSansJP-Regular.otf")[..]),
		("noto-kr", &include_bytes!("../assets/fonts/NotoSansKR-Regular.otf")[..]),
	] {
		f.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes)));
	}
	for l in f.families.values_mut() {
		l.extend(eastern().map(String::from));
	}
	// words between lines of code
	f.families.entry(FontFamily::Monospace).or_default().push("inter".into());
	f
}
/// The faces follow the language, which can change at any time.
pub fn follow_language(ctx: &egui::Context) {
	let (id, now) = (egui::Id::unique("faces"), eastern()[0]);
	if ctx.data(|d| d.get_temp(id)) != Some(now) {
		ctx.data_mut(|d| d.insert_temp(id, now));
		ctx.set_fonts(fonts());
	}
}

pub fn apply(ctx: &egui::Context, scale: f32) {
	follow_language(ctx);
	ctx.set_theme(egui::Theme::Dark);
	ctx.set_zoom_factor(scale);
	ctx.all_styles_mut(|s| {
		let f = |z: f32| FontId::new(z, FontFamily::Proportional);
		s.text_styles = [(TextStyle::Body, f(12.5)), (TextStyle::Button, f(12.5)), (TextStyle::Small, f(11.0)), (TextStyle::Heading, FontId::new(15.0, semibold())), (TextStyle::Monospace, FontId::new(12.0, FontFamily::Monospace))].into();
		let p = &mut s.spacing;
		p.item_spacing = Vec2::new(6.0, 5.0);
		p.button_padding = Vec2::new(8.0, 3.0);
		p.interact_size = Vec2::new(24.0, 24.0);
		p.indent = 14.0;
		p.window_margin = Margin::same(12);
		p.menu_margin = Margin::same(6);
		p.menu_spacing = 4.0;
		p.combo_width = 60.0;
		p.combo_height = 440.0;
		p.icon_width = 14.0;
		p.tooltip_width = 340.0;
		p.scroll = egui::style::ScrollStyle::thin();
		// the wheel also moves bars that are too long
		s.always_scroll_the_only_direction = true;
		s.interaction.tooltip_delay = 0.45;
		s.interaction.selectable_labels = false;
		let v = &mut s.visuals;
		*v = egui::Visuals::dark();
		v.panel_fill = PANEL;
		v.window_fill = Color32::from_rgb(22, 26, 31);
		v.window_stroke = Stroke::new(1.0, EDGE);
		v.window_shadow = Shadow { offset: [0, 10], blur: 32, spread: 0, color: Color32::from_black_alpha(130) };
		v.popup_shadow = Shadow { offset: [0, 6], blur: 20, spread: 0, color: Color32::from_black_alpha(120) };
		v.window_corner_radius = CornerRadius::same(12);
		v.menu_corner_radius = CornerRadius::same(ROUND_CARD);
		v.extreme_bg_color = INPUT;
		v.faint_bg_color = CARD;
		v.selection.bg_fill = TINT;
		v.selection.stroke = Stroke::new(1.0, ACCENT);
		v.hyperlink_color = ACCENT;
		v.warn_fg_color = WARN;
		v.error_fg_color = ERROR;
		v.collapsing_header_frame = false;
		v.disabled_alpha = 0.42;
		let r = CornerRadius::same(ROUND);
		for (w, fill, text, line) in [
			(&mut v.widgets.noninteractive, PANEL, TEXT, LINE),
			(&mut v.widgets.inactive, FIELD, TEXT, Color32::TRANSPARENT),
			(&mut v.widgets.hovered, FIELD_HOT, BRIGHT, Color32::TRANSPARENT),
			(&mut v.widgets.active, TINT_HOT, ACCENT_HOT, Color32::TRANSPARENT),
			(&mut v.widgets.open, FIELD_HOT, BRIGHT, Color32::TRANSPARENT),
		] {
			w.bg_fill = fill;
			w.weak_bg_fill = fill;
			w.bg_stroke = if line == Color32::TRANSPARENT { Stroke::NONE } else { Stroke::new(1.0, line) };
			w.fg_stroke = Stroke::new(1.0, text);
			w.corner_radius = r;
			w.expansion = 0.0;
		}
	});
}
pub fn dock(ctx: &egui::Context) -> egui_dock::Style {
	let mut d = egui_dock::Style::from_egui(&ctx.global_style());
	d.separator.width = 1.0;
	d.separator.color_idle = LINE;
	d.separator.color_hovered = ACCENT;
	d.separator.color_dragged = ACCENT;
	d.separator.extra_interact_width = 7.0;
	d.tab_bar.bg_fill = HEADER;
	d.tab_bar.height = crate::carry::STRIP;
	d.tab_bar.hline_color = LINE;
	d.tab_bar.corner_radius = CornerRadius::ZERO;
	// the wheel moves tabs that do not fit
	d.tab_bar.show_scroll_bar_on_overflow = false;
	d.tab.tab_body.inner_margin = Margin::same(0);
	d.tab.tab_body.stroke = Stroke::NONE;
	d.tab.tab_body.bg_fill = PANEL;
	d.tab.tab_body.corner_radius = CornerRadius::ZERO;
	// areas with a single editor have no tabs; what can be done with them stands in their own menu
	d.tab.tab_body.hidden_tab_bar_drag_height = Some(0.0);
	d.buttons.show_tab_bar_size = 0.0;
	d.buttons.show_tab_bar_hover_expand = 0.0;
	d.buttons.show_tab_bar_color = Color32::TRANSPARENT;
	d.buttons.show_tab_bar_active_color = Color32::TRANSPARENT;
	d.buttons.add_tab_border_color = Color32::TRANSPARENT;
	d.buttons.add_tab_bg_fill = Color32::TRANSPARENT;
	d.buttons.add_tab_color = DIM;
	d.buttons.add_tab_active_color = ACCENT;
	d.buttons.add_tab_align = egui_dock::TabAddAlign::Left;
	d.overlay.selection_color = ACCENT.gamma_multiply(0.25);
	for (t, fg) in [
		(&mut d.tab.active, BRIGHT),
		(&mut d.tab.focused, BRIGHT),
		(&mut d.tab.inactive, DIM),
		(&mut d.tab.hovered, TEXT),
		(&mut d.tab.active_with_kb_focus, BRIGHT),
		(&mut d.tab.focused_with_kb_focus, BRIGHT),
		(&mut d.tab.inactive_with_kb_focus, DIM),
	] {
		t.bg_fill = Color32::TRANSPARENT;
		t.text_color = fg;
		t.outline_color = Color32::TRANSPARENT;
		t.corner_radius = CornerRadius::ZERO;
	}
	d.tab.spacing = 2.0;
	d.tab.hline_below_active_tab_name = true;
	d
}

#[cfg(test)]
mod tests {
	use super::*;
	/// No language has a letter that the faces of the window cannot draw.
	#[test]
	fn every_letter_can_be_drawn() {
		let ctx = egui::Context::default();
		apply(&ctx, 1.0);
		let _ = ctx.run_ui(Default::default(), |_| {});
		for l in &crate::i18n::LANGUAGES {
			let letters: std::collections::BTreeSet<char> = l.name.chars().chain(l.text.chars()).filter(|c| !c.is_control()).collect();
			for f in [FontFamily::Proportional, medium(), semibold(), FontFamily::Monospace] {
				let id = FontId::new(12.5, f);
				let bad: String = ctx.fonts_mut(|f| letters.iter().filter(|c| !f.has_glyph(&id, **c)).collect());
				assert!(bad.is_empty(), "{:?} cannot draw these letters of {}: {bad}", id.family, l.code);
			}
		}
	}
}
