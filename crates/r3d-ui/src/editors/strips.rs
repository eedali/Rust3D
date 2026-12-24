//! Everything that can be set about a strip of the video editor, for its sidebar.
use super::timeline;
use crate::cx::Cx;
use crate::i18n::{tr, trf};
use crate::props::{self, Num, labelled};
use crate::theme;
use egui::{Color32, Rect, RichText, ScrollArea, TextEdit, Ui};
use egui_phosphor::regular as icon;
use r3d_comp::seq::{self, defs, media, sound, time::Timing};
use r3d_core::defs::{DefKind, def, list};
use r3d_core::reflect::seg;
use r3d_core::{Document, Strip, Value};
use serde_json::{Value as Json, json};
use std::path::Path;

/// Colours for `tag` 1 to 9.
const TAGS: [Color32; 9] = [
	Color32::from_rgb(168, 60, 60),
	Color32::from_rgb(178, 104, 46),
	Color32::from_rgb(164, 142, 48),
	Color32::from_rgb(92, 136, 62),
	Color32::from_rgb(52, 130, 118),
	Color32::from_rgb(58, 104, 168),
	Color32::from_rgb(108, 82, 164),
	Color32::from_rgb(160, 76, 132),
	Color32::from_rgb(112, 92, 78),
];
pub fn color_of(s: &Strip) -> Color32 {
	if let Some(c) = (s.tag as usize).checked_sub(1).and_then(|i| TAGS.get(i)) {
		return *c;
	}
	match s.kind.as_str() {
		"movie" => Color32::from_rgb(62, 86, 128),
		"image" | "images" => Color32::from_rgb(106, 82, 124),
		"sound" => Color32::from_rgb(46, 106, 88),
		"scene" => Color32::from_rgb(92, 112, 58),
		"drawing" => Color32::from_rgb(124, 98, 56),
		"text" => Color32::from_rgb(134, 72, 92),
		"color" => Color32::from_rgb(78, 78, 78),
		"adjustment" => Color32::from_rgb(72, 84, 100),
		"meta" => Color32::from_rgb(52, 104, 110),
		"multicam" => Color32::from_rgb(86, 78, 132),
		k if defs::transition(k) => Color32::from_rgb(142, 92, 62),
		_ => Color32::from_rgb(112, 74, 112),
	}
}
pub fn icon_of(kind: &str) -> &'static str {
	match kind {
		"movie" => icon::FILM_STRIP,
		"image" | "images" => icon::IMAGE,
		"sound" => icon::SPEAKER_HIGH,
		"scene" => icon::FILM_SLATE,
		"drawing" => icon::PENCIL,
		"text" => icon::TEXT_T,
		"color" => icon::PALETTE,
		"adjustment" => icon::SLIDERS,
		"meta" => icon::PACKAGE,
		"multicam" => icon::VIDEO_CAMERA,
		"speed" => icon::GAUGE,
		k if defs::transition(k) => icon::ARROWS_LEFT_RIGHT,
		_ => icon::SPARKLE,
	}
}
/// What it shows does not exist.
pub fn missing(s: &Strip, d: &Document, base: Option<&Path>) -> bool {
	let no = |p: &str| p.is_empty() || media::file(&seq::place(base, p)).is_none();
	match s.kind.as_str() {
		"movie" | "image" => no(&s.path),
		"images" => {
			let first = defs::Set(s).f("first") as i64;
			let n = first + Timing::new(s).at(0.0).max(0.0) as i64;
			media::file(&seq::numbered(&seq::place(base, &s.path), n)).is_none()
		}
		"sound" => no(d.get(s.sound).map_or(s.path.as_str(), |x| if s.path.is_empty() { &x.path } else { &s.path })),
		"scene" => d.get(s.scene).is_none(),
		"drawing" => d.get(s.drawing).is_none(),
		_ => s.sources.iter().any(|n| !d.active_scene().strips.iter().any(|x| x.name == *n)),
	}
}
/// The strip whose settings are shown.
pub fn active(d: &Document) -> Option<&Strip> {
	let s = d.active_scene();
	s.strips.iter().find(|x| x.name == s.active_strip && x.selected).or_else(|| s.strips.iter().find(|x| x.selected && x.meta == s.open_meta))
}
/// The sidebar over the right end of the timeline.
pub fn side(cx: &mut Cx, ui: &mut Ui, r: Rect) {
	egui::Area::new(ui.scope_id().with("side")).fixed_pos(r.min).constrain_to(r).show(ui.ctx(), |ui| {
		crate::widgets::shelf().show(ui, |ui| {
			ui.set_width(r.width() - 12.0);
			ui.set_height(r.height() - 10.0);
			ScrollArea::vertical().id_salt("side").show(ui, |ui| {
				ui.set_width(r.width() - 22.0);
				match active(&cx.s.doc).cloned() {
					Some(s) => {
						ui.push_id(&s.name, |ui| fields(cx, ui, &s));
					}
					None => {
						ui.label(RichText::new(tr("Select a strip to see its settings")).color(theme::DIM));
						props::panel(ui, "Edit", true, |ui| {
							props::rows(cx, ui, "scene", &["volume"]);
							props::rows(cx, ui, "scene/render", &["use_sequencer"]);
						});
					}
				}
			});
		});
	});
}
/// A number that a command sets while it is dragged, each time from the state before.
fn num(cx: &mut Cx, ui: &mut Ui, label: &str, v: f64, n: Num, id: &str, p: impl Fn(f64) -> Json) {
	let mut x = v;
	if labelled(ui, tr(label), |ui, w| n.show(ui, &mut x, w)).0.changed() {
		cx.live_anew(tr("Change Strip"), id, p(x));
	}
}
fn fields(cx: &mut Cx, ui: &mut Ui, s: &Strip) {
	let path = format!("scene/strips/{}", seg(&s.name));
	let me = json!([s.name]);
	let seen = s.kind != "sound";
	let d = def(DefKind::Strip, &s.kind);
	let base = seq::play::base(&cx.s.path);
	// ---- what it is
	ui.horizontal(|ui| {
		ui.label(RichText::new(icon_of(&s.kind)).color(theme::ACTIVE).size(15.0)).on_hover_text(d.as_ref().map_or(s.kind.clone(), |d| format!("{}\n{}", tr(&d.label), tr(&d.desc))));
		let mut n = s.name.clone();
		let w = ui.available_width() - 100.0;
		if props::text(ui, "name", &mut n, w).1 && !n.trim().is_empty() {
			cx.run("strip.rename", json!({ "strip": s.name, "name": n }));
		}
		for (id, on, a, b, tip) in [("strip.mute", s.mute, icon::EYE_SLASH, icon::EYE, "Mute"), ("strip.lock", s.locked, icon::LOCK, icon::LOCK_OPEN, "Lock")] {
			if ui.selectable_label(on, if on { a } else { b }).on_hover_text(tr(tip)).clicked() {
				cx.run(id, json!({ "strips": me, "on": !on }));
			}
		}
		let t = crate::widgets::menu(ui, RichText::new(icon::TAG).color(props::blend(color_of(s), Color32::WHITE, 0.3)), |ui| {
			ui.horizontal(|ui| {
				for i in 0..=TAGS.len() {
					let c = if i == 0 { theme::FAINT } else { TAGS[i - 1] };
					if ui.button(RichText::new(if i == 0 { icon::PROHIBIT } else { icon::TAG }).color(c)).clicked() {
						cx.run("strip.set", json!({ "values": { "tag": i } }));
						ui.close();
					}
				}
			});
		});
		t.response.on_hover_text(tr("Colour in the timeline"));
	});
	if missing(s, &cx.s.doc, base.as_deref()) {
		ui.colored_label(theme::ERROR, format!("{}  {}", icon::WARNING, tr("What it shows is missing")));
	}
	let clip = |k: &str| matches!(k, "movie" | "image" | "images" | "sound");
	// ---- its own settings
	if s.kind == "text" {
		props::panel(ui, "Text", true, |ui| {
			let mut t = defs::Set(s).s("text");
			if ui.add(TextEdit::multiline(&mut t).desired_rows(2).desired_width(f32::INFINITY)).changed() {
				cx.live(tr("Edit Text"), "strip.set", json!({ "strips": me, "values": { "params/text": t } }));
			}
			let mut d = (*def(DefKind::Strip, "text").unwrap()).clone();
			d.props.retain(|p| p.name != "text");
			props::params(cx, ui, &format!("{path}/params"), &d);
		});
	} else if s.kind == "meta" {
		// where its inside begins is its own business
	} else if let Some(d) = d.as_ref().filter(|d| !d.props.is_empty() || !s.sources.is_empty() || defs::inputs(&s.kind).is_some()) {
		props::panel(ui, &d.label, true, |ui| {
			let n = defs::inputs(&s.kind).unwrap_or(0);
			let mut l: Vec<String> = cx.s.doc.active_scene().strips.iter().filter(|x| x.meta == s.meta && x.name != s.name && x.kind != "sound").map(|x| x.name.clone()).collect();
			l.sort();
			for i in 0..n {
				let now = s.sources.get(i).cloned().unwrap_or_default();
				let t = ["Works on", "And on"][i.min(1)];
				if let Some(v) = labelled(ui, tr(t), |ui, w| props::pick_name(ui, &format!("source{i}"), &now, l.clone(), w)).0.1 {
					let mut to = s.sources.clone();
					to.resize(n.max(to.len()), String::new());
					to[i] = v.unwrap_or_default();
					cx.run("strip.set", json!({ "strips": me, "values": { "sources": to } }));
				}
			}
			props::params(cx, ui, &format!("{path}/params"), d);
		});
	}
	if s.kind == "scene" {
		props::panel(ui, "Scene", true, |ui| _ = props::rows(cx, ui, &path, &["scene", "camera"]));
	}
	if s.kind == "drawing" {
		props::panel(ui, "Drawing", true, |ui| _ = props::rows(cx, ui, &path, &["drawing"]));
	}
	if seen {
		props::panel(ui, "Compositing", true, |ui| _ = props::rows(cx, ui, &path, &["blend", "opacity"]));
	}
	let heard = !seen || s.kind == "meta" || s.kind == "scene" && defs::choice(s, "input") == "sequencer";
	if heard {
		props::panel(ui, "Sound", true, |ui| {
			props::rows(cx, ui, &path, &["volume", "pan"]);
			if !seen {
				props::rows(cx, ui, &path, &["keep_pitch", "delay"]);
			}
		});
	}
	// ---- time
	props::panel(ui, "Time", true, |ui| {
		let whole = |v: f64| Num { int: v.fract() == 0.0, step: Some(0.25), ..Default::default() };
		let all = json!([s.name]);
		num(cx, ui, "Start", s.start, whole(s.start), "strip.move", |x| json!({ "strips": all, "to": x, "overlap": "shuffle" }));
		num(cx, ui, "End", s.end(), whole(s.end()), "strip.trim", |x| json!({ "strips": all, "edge": "right", "to": x }));
		num(cx, ui, "Length", s.length, Num { min: Some(1.0), ..whole(s.length) }, "strip.trim", |x| json!({ "strips": all, "edge": "right", "to": s.start + x }));
		num(cx, ui, "Channel", s.channel as f64, Num { int: true, min: Some(1.0), step: Some(0.03), ..Default::default() }, "strip.move", |x| json!({ "strips": all, "channel": x as i64 }));
		if defs::timed(&s.kind) {
			if s.retime.is_empty() {
				num(cx, ui, "Slip", s.offset, whole(s.offset), "strip.slip", |x| json!({ "strips": all, "frames": (x - s.offset) / if s.speed.abs() < 1e-6 { 1.0 } else { s.speed } }));
				num(cx, ui, "Speed", s.speed * 100.0, Num { unit: "percent", min: Some(-10000.0), max: Some(10000.0), step: Some(0.5), ..Default::default() }, "strip.speed", |x| json!({ "strips": all, "speed": x * 0.01, "keep_pitch": s.keep_pitch }));
			} else {
				ui.horizontal(|ui| {
					ui.label(RichText::new(trf("{} changes of speed", &[&s.retime.len()])).color(theme::DIM));
					if ui.button(tr("Even Speed")).clicked() {
						cx.run("strip.retime_key", json!({ "strips": me, "reset": true }));
					}
				});
			}
			props::rows(cx, ui, &path, if seen { &["strobe"] } else { &[] });
		}
		props::rows(cx, ui, &path, &["fade_in", "fade_out", "fade_curve"]);
		let t = timeline::clock(s.length / cx.s.doc.active_scene().fps.max(0.01));
		ui.label(RichText::new(format!("{t}   {}", trf("{} frames", &[&s.length]))).color(theme::DIM).size(11.0));
	});
	// ---- place
	if seen && s.kind != "adjustment" {
		props::panel(ui, "Transform", true, |ui| {
			props::rows(cx, ui, &path, &["fit", "position", "scale", "rotation", "mirror_x", "mirror_y"]);
			if ui.button(tr("Reset")).clicked() {
				cx.run("strip.transform", json!({ "strips": me, "reset": true }));
			}
		});
		props::panel(ui, "Crop", false, |ui| {
			for (i, t) in ["Left", "Right", "Bottom", "Top"].into_iter().enumerate() {
				let q = format!("{path}/crop/{i}");
				let mut v = s.crop[i] as f64;
				let r = labelled(ui, tr(t), |ui, w| Num { min: Some(0.0), step: Some(1.0), fill: props::tint(cx.curve_of(&q)), ..Default::default() }.show(ui, &mut v, w)).0;
				if r.changed() {
					cx.set(&q, &Value::Float(v));
				}
				props::context(cx, &r, &q, &format!("{path}/crop"));
			}
		});
		props::panel(ui, "Details", false, |ui| _ = props::rows(cx, ui, &path, &["pivot", "filter"]));
	}
	if seen {
		props::panel(ui, "Color", true, |ui| _ = props::rows(cx, ui, &path, &["saturation", "gain"]));
	}
	// ---- modifiers
	props::panel(ui, if seen { "Modifiers" } else { "Sound Effects" }, true, |ui| modifiers(cx, ui, s, &path));
	// ---- the file
	if clip(&s.kind) {
		props::panel(ui, "Source", false, |ui| {
			props::rows(cx, ui, &path, if s.path.is_empty() { &["sound"] } else { &["path"] });
			let p = seq::place(base.as_deref(), if s.path.is_empty() { cx.s.doc.get(s.sound).map_or("", |x| x.path.as_str()) } else { &s.path });
			// only what is known already: opening files is for the threads beside the window
			let there = if s.kind == "sound" { sound::waveform(&p, 0.0, 1.0, 0).is_some() } else { media::file(&p).is_some() };
			if there && let Ok(i) = media::info(&p) {
				let mut l = Vec::new();
				if i.width > 0 {
					l.push(format!("{} x {}", i.width, i.height));
				}
				if i.fps > 0.0 {
					l.push(trf("{} pictures per second", &[&props::number((i.fps * 1000.0).round() / 1000.0)]));
				}
				if i.duration > 0.0 {
					l.push(timeline::clock(i.duration));
				}
				if let Some((r, c)) = i.sound {
					l.push(trf("{} kHz, {} channels", &[&props::number(r as f64 / 1000.0), &c]));
				}
				ui.label(RichText::new(l.join("\n")).color(theme::DIM).size(11.0));
			}
			ui.horizontal_wrapped(|ui| {
				if ui.button(tr("Replace...")).clicked()
					&& let Some(Some(mut q)) = cx.s.reg.clone().get("strip.replace").and_then(|c| crate::menus::file_params(cx, c))
				{
					q["strips"] = me.clone();
					cx.run("strip.replace", q);
				}
				if s.kind == "movie" {
					if media::proxy(&p).is_some() {
						ui.label(RichText::new(format!("{}  {}", icon::CHECK, tr("small copy"))).color(theme::DIM));
					} else if ui.button(tr("Make Small Copy")).on_hover_text(tr("The preview works with it, the finished film does not")).clicked() {
						cx.run("strip.make_proxies", json!({ "strips": me }));
					}
				}
				if s.kind == "sound" && ui.button(tr("Normalize")).on_hover_text(tr("Make it as loud as usual on the web: -14 LUFS")).clicked() {
					cx.run("strip.normalize", json!({ "strips": me }));
				}
			});
		});
	}
}
fn modifiers(cx: &mut Cx, ui: &mut Ui, s: &Strip, path: &str) {
	let me = json!([s.name]);
	let sound = s.kind == "sound";
	crate::widgets::menu(ui, format!("{}  {}", icon::PLUS, tr("Add")), |ui| {
		ui.set_min_width(170.0);
		crate::menus::scroll(ui, |ui| {
			let l = list(DefKind::StripModifier);
			for c in ["Color", "Picture", "Sound"] {
				if (c == "Sound") != sound {
					continue;
				}
				if !sound {
					ui.label(RichText::new(tr(c)).color(theme::DIM));
				}
				for d in l.iter().filter(|d| d.category == c) {
					let r = ui.button(tr(&d.label));
					let r = if d.desc.is_empty() { r } else { r.on_hover_text(tr(&d.desc)) };
					if r.clicked() {
						cx.run("strip.add_modifier", json!({ "strips": me, "kind": d.id }));
						ui.close();
					}
				}
			}
		});
	});
	let n = s.modifiers.len();
	for (i, m) in s.modifiers.iter().enumerate() {
		let p = format!("{path}/modifiers/{}", seg(&m.name));
		let d = def(DefKind::StripModifier, &m.kind);
		egui::Frame::new().fill(theme::CARD).corner_radius(4).inner_margin(egui::Margin::symmetric(5, 3)).show(ui, |ui| {
			ui.set_width(ui.available_width());
			ui.horizontal(|ui| {
				ui.spacing_mut().item_spacing.x = 2.0;
				if ui.add(egui::Button::new(if m.expanded { icon::CARET_DOWN } else { icon::CARET_RIGHT }).frame(false)).clicked() {
					cx.set(&format!("{p}/expanded"), &Value::Bool(!m.expanded));
				}
				ui.add(egui::Label::new(&m.name).truncate()).on_hover_text(d.as_ref().map_or(m.kind.clone(), |d| tr(&d.label).to_string()));
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
					ui.spacing_mut().item_spacing.x = 1.0;
					if crate::widgets::icon_button(ui, icon::X, false).on_hover_text(tr("Remove")).clicked() {
						cx.run("strip.remove_modifier", json!({ "strips": me, "name": m.name }));
					}
					if ui.add_enabled(i + 1 < n, egui::Button::new(icon::CARET_DOWN)).clicked() {
						cx.run("strip.move_modifier", json!({ "strips": me, "name": m.name, "by": 1 }));
					}
					if ui.add_enabled(i > 0, egui::Button::new(icon::CARET_UP)).clicked() {
						cx.run("strip.move_modifier", json!({ "strips": me, "name": m.name, "by": -1 }));
					}
					if ui.selectable_label(m.show_render, if m.show_render { icon::EYE } else { icon::EYE_SLASH }).clicked() {
						cx.set(&format!("{p}/show_render"), &Value::Bool(!m.show_render));
					}
				});
			});
			if m.expanded && let Some(d) = d {
				props::params(cx, ui, &format!("{p}/params"), &d);
			}
		});
	}
}
