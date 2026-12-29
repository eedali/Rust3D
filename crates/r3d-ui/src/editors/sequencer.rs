//! The video editor's timeline: strips on channels, channel 1 at the bottom, with pictures and waveforms.
use super::Editor;
use crate::widgets::RightMenu as _;
use super::channels::scroll_bar;
use super::dopesheet::{header, hint, markers, menu_bar, quad, splitter, toggle};
use super::strips::{self, icon_of};
use super::thumbs::Thumbs;
use super::timeline::{self, Scale};
use super::view3d::Region;
use crate::cx::{Ask, Cx};
use crate::flat::{self, Band, Begin, Caught, Flat, Ground, Plane, has};
use crate::i18n::tr;
use crate::menus::{self, Entry};
use crate::props;
use crate::theme;
use egui::epaint::Mesh;
use egui::{Align2, Color32, CursorIcon, FontId, PointerButton, Pos2, Rect, ScrollArea, Sense, Shape, Stroke, StrokeKind, Ui, Vec2};
use egui_phosphor::regular as icon;
use r3d_comp::seq::{self, defs, edit, media, time::Timing};
use r3d_core::{Command, Document, Shared, Strip};
use serde_json::{Value as Json, json};
use std::path::{Path, PathBuf};

/// Room for the markers below channel 1.
const FOOT: f32 = 17.0;
/// Height of the line with the name.
const HEAD: f32 = 15.0;
const HANDLE: f32 = 7.0;
/// Width of the sidebar.
const SIDE: f32 = 268.0;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Grip {
	Middle,
	Left,
	Right,
	/// the cut to the strip after it
	Cut,
	FadeIn,
	FadeOut,
	/// a change of speed
	Key(usize),
}
pub struct Sequencer {
	x: Scale,
	list: f32,
	row: f32,
	/// how far it is moved up, from the lowest channel
	scroll: f32,
	panel: bool,
	pictures: bool,
	waves: bool,
	magnet: bool,
	/// a click cuts
	blade: bool,
	overlap: String,
	thumbs: Thumbs,
	/// the document as it was seen last, and since when it is so
	rest: (u64, f64),
	band: Band,
	/// the view was fitted, with strips there or without; the file it was
	framed: Option<(bool, u64)>,
	body: Rect,
	/// what is shown right now
	strips: Shared<Strip>,
	meta: String,
	/// the playhead was on the screen while playing
	seen: bool,
}
impl Default for Sequencer {
	fn default() -> Self {
		Sequencer {
			x: Scale { left: 0.0, px: 4.0 },
			list: 116.0,
			row: 46.0,
			scroll: 0.0,
			panel: true,
			pictures: true,
			waves: true,
			magnet: true,
			blade: false,
			overlap: "shuffle".into(),
			thumbs: Thumbs::default(),
			rest: (0, 0.0),
			band: Band::default(),
			framed: None,
			body: Rect::NOTHING,
			strips: Shared::default(),
			meta: String::new(),
			seen: false,
		}
	}
}
const SELECT: &[Entry] = &[
	Entry::Do("All", "strip.select_all", ""),
	Entry::Key("None", "Alt+A"),
	Entry::Key("Invert", "Ctrl+I"),
	Entry::Line,
	Entry::Key("Box Select", "B"),
	Entry::Key("Circle Select", "C"),
	Entry::Line,
	Entry::Key("Everything on the Left", "["),
	Entry::Key("Everything on the Right", "]"),
	Entry::Do("At the Playhead", "strip.select_side", r#"{"side": "at"}"#),
	Entry::Line,
	Entry::Key("Linked", "L"),
	Entry::Do("Similar...", "strip.select_grouped", ""),
];
const VIEW: &[Entry] = &[
	Entry::Key("Show All", "Home"),
	Entry::Key("Show Selected", "."),
	Entry::Key("Go to the Playhead", "0"),
	Entry::Key("Next Cut", "ArrowUp"),
	Entry::Key("Previous Cut", "ArrowDown"),
	Entry::Key("Sidebar", "N"),
	Entry::Line,
	Entry::Rest("Sequencer/View"),
];
const ADD: &[Entry] = &[
	Entry::Do("Files...", "strip.add_files", ""),
	Entry::Do("Movie...", "strip.add_movie", ""),
	Entry::Do("Sound...", "strip.add_sound", ""),
	Entry::Do("Picture...", "strip.add_image", ""),
	Entry::Do("Subtitles...", "strip.add_subtitles", ""),
	Entry::Line,
	Entry::Do("Text", "strip.add", r#"{"kind": "text"}"#),
	Entry::Do("Color", "strip.add", r#"{"kind": "color"}"#),
	Entry::Do("Scene", "strip.add", r#"{"kind": "scene"}"#),
	Entry::Do("Drawing", "strip.add", r#"{"kind": "drawing"}"#),
	Entry::Do("Adjustment", "strip.add", r#"{"kind": "adjustment"}"#),
	Entry::Do("Multicam", "strip.add", r#"{"kind": "multicam"}"#),
	Entry::Line,
	Entry::Sub("Sequencer/Add/Transition"),
	Entry::Sub("Sequencer/Add/Effect"),
	Entry::Do("", "strip.sound_crossfade", ""),
];
const TRANSITION: &[Entry] = &[
	Entry::Do("Cross Dissolve", "strip.transition", r#"{"kind": "cross"}"#),
	Entry::Do("Gamma Cross", "strip.transition", r#"{"kind": "gamma_cross"}"#),
	Entry::Do("Wipe", "strip.transition", r#"{"kind": "wipe"}"#),
	Entry::Do("Dip to Color", "strip.transition", r#"{"kind": "dip"}"#),
	Entry::Do("Push", "strip.transition", r#"{"kind": "push"}"#),
	Entry::Do("Zoom", "strip.transition", r#"{"kind": "zoom"}"#),
];
const EFFECT: &[Entry] = &[
	Entry::Do("Glow", "strip.add", r#"{"kind": "glow"}"#),
	Entry::Do("Gaussian Blur", "strip.add", r#"{"kind": "blur"}"#),
	Entry::Do("Transform", "strip.add", r#"{"kind": "transform"}"#),
	Entry::Do("Speed Control", "strip.add", r#"{"kind": "speed"}"#),
	Entry::Line,
	Entry::Do("Alpha Over", "strip.add", r#"{"kind": "alpha_over"}"#),
	Entry::Do("Alpha Under", "strip.add", r#"{"kind": "alpha_under"}"#),
	Entry::Do("Add", "strip.add", r#"{"kind": "add"}"#),
	Entry::Do("Subtract", "strip.add", r#"{"kind": "subtract"}"#),
	Entry::Do("Multiply", "strip.add", r#"{"kind": "multiply"}"#),
	Entry::Do("Blend", "strip.add", r#"{"kind": "blend"}"#),
];
const FADES: &[Entry] = &[
	Entry::Do("Fade In to the Playhead", "strip.fade", r#"{"ends": "in", "to_frame": true}"#),
	Entry::Do("Fade Out from the Playhead", "strip.fade", r#"{"ends": "out", "to_frame": true}"#),
	Entry::Do("Fade Both Ends", "strip.fade", r#"{"fade_in": 12, "fade_out": 12}"#),
	Entry::Do("No Fades", "strip.fade", r#"{"fade_in": 0, "fade_out": 0}"#),
];
const STRIP: &[Entry] = &[
	Entry::Do("", "strip.move", ""),
	Entry::Do("", "strip.slip", ""),
	Entry::Do("", "strip.slide", ""),
	Entry::Do("", "strip.trim", ""),
	Entry::Do("", "strip.snap", ""),
	Entry::Do("", "strip.swap", ""),
	Entry::Line,
	Entry::Do("", "strip.split", ""),
	Entry::Do("Hard Cut", "strip.split", r#"{"hard": true}"#),
	Entry::Do("Split at Markers", "strip.split", r#"{"markers": true}"#),
	Entry::Do("", "strip.delete", ""),
	Entry::Do("Delete and Close the Gap", "strip.delete", r#"{"ripple": true}"#),
	Entry::Do("", "strip.close_gaps", ""),
	Entry::Do("Close All Gaps", "strip.close_gaps", r#"{"all": true, "frame": -1000000000}"#),
	Entry::Do("", "strip.insert_gap", ""),
	Entry::Line,
	Entry::Do("", "strip.copy", ""),
	Entry::Do("", "strip.paste", ""),
	Entry::Do("", "strip.duplicate", ""),
	Entry::Line,
	Entry::Sub("Sequencer/Strip/Speed"),
	Entry::Sub("Sequencer/Strip/Fades"),
	Entry::Sub("Sequencer/Add/Transition"),
	Entry::Do("", "strip.sound_crossfade", ""),
	Entry::Line,
	Entry::Do("", "strip.meta_make", ""),
	Entry::Do("", "strip.meta_break", ""),
	Entry::Do("", "strip.meta_open", ""),
	Entry::Line,
	Entry::Do("", "strip.mute", ""),
	Entry::Do("Mute the Others", "strip.mute", r#"{"others": true}"#),
	Entry::Do("", "strip.lock", ""),
	Entry::Do("", "strip.link", ""),
	Entry::Do("", "strip.rename", ""),
	Entry::Line,
	Entry::Rest("Sequencer/Strip"),
];

pub fn register() {
	menus::register_menus("", &[("Sequencer/Select", SELECT), ("Sequencer/View", VIEW), ("Sequencer/Add", ADD), ("Sequencer/Add/Transition", TRANSITION), ("Sequencer/Add/Effect", EFFECT), ("Sequencer/Strip/Fades", FADES), ("Sequencer/Strip", STRIP)]);
}

impl Sequencer {
	fn update(&mut self, cx: &Cx) {
		let s = cx.s.doc.active_scene();
		self.strips = s.strips.clone();
		self.meta.clone_from(&s.open_meta);
	}
	fn mine(&self) -> impl Iterator<Item = (usize, &Strip)> {
		self.strips.iter().enumerate().filter(|s| s.1.meta == self.meta)
	}
	fn chosen(&self) -> impl Iterator<Item = (usize, &Strip)> {
		self.mine().filter(|s| s.1.selected)
	}
	/// Upper edge of a channel.
	fn y(&self, channel: i32) -> f32 {
		self.body.bottom() - FOOT - channel as f32 * self.row + self.scroll
	}
	fn channel_at(&self, y: f32) -> i32 {
		(((self.body.bottom() - FOOT + self.scroll - y) / self.row).floor() as i32 + 1).max(1)
	}
	fn box_of(&self, s: &Strip) -> Rect {
		let y = self.y(s.channel);
		Rect::from_min_max(Pos2::new(self.x.x(self.body, s.start), y + 1.0), Pos2::new(self.x.x(self.body, s.end()), y + self.row - 1.0))
	}
	fn plane(&self) -> Plane {
		Plane { row: self.row, ..Plane::flat(self.x, self.body) }
	}
	/// Where the changes of speed can be taken hold of.
	fn key_line(r: Rect) -> f32 {
		r.bottom() - 6.0
	}
	fn hit(&self, p: Pos2) -> Option<(usize, Grip)> {
		if p.y > self.body.bottom() - FOOT + self.scroll {
			return None;
		}
		let c = self.channel_at(p.y);
		let row: Vec<(usize, &Strip, Rect)> = self.mine().filter(|s| s.1.channel == c).map(|(i, s)| (i, s, self.box_of(s))).filter(|s| p.x >= s.2.left() - 4.0 && p.x <= s.2.right() + 4.0).collect();
		// a strip under the pointer goes before one beside it
		let far = |r: &Rect| (r.left() - p.x).max(p.x - r.right()).max(0.0);
		let (i, s, r) = row.iter().min_by(|a, b| far(&a.2).total_cmp(&far(&b.2)).then((a.2.width()).total_cmp(&b.2.width()))).map(|x| (x.0, x.1, x.2))?;
		let edge = HANDLE.min(r.width() * 0.25).max(1.0);
		for (k, q) in s.retime.iter().enumerate().filter(|q| r.height() > 24.0 && q.1.at > 0.0 && q.1.at < s.length) {
			if (self.x.x(self.body, s.start + q.at) - p.x).abs() < 5.0 && (Self::key_line(r) - p.y).abs() < 6.0 {
				return Some((i, Grip::Key(k)));
			}
		}
		if s.selected && r.width() > 40.0 && r.height() > 24.0 && p.y < r.top() + 10.0 {
			let (a, b) = self.fade_dots(s, r);
			if (a - p.x).abs() < 6.0 {
				return Some((i, Grip::FadeIn));
			}
			if (b - p.x).abs() < 6.0 {
				return Some((i, Grip::FadeOut));
			}
		}
		if r.width() > 14.0 {
			// between two strips that follow each other
			let touch = |x: f32| (x - p.x).abs() <= 2.5;
			if touch(r.right()) && self.after(s).is_some() {
				return Some((i, Grip::Cut));
			}
			if touch(r.left())
				&& let Some((j, _)) = self.mine().find(|o| o.1.channel == c && (o.1.end() - s.start).abs() < 0.5 && o.0 != i)
			{
				return Some((j, Grip::Cut));
			}
		}
		Some((i, if p.x > r.right() - edge { Grip::Right } else if p.x < r.left() + edge { Grip::Left } else { Grip::Middle }))
	}
	fn after(&self, s: &Strip) -> Option<usize> {
		self.mine().find(|o| o.1.channel == s.channel && (o.1.start - s.end()).abs() < 0.5 && o.1.name != s.name).map(|o| o.0)
	}
	/// The two dots that pull fades, side by side in the head.
	fn fade_dots(&self, s: &Strip, r: Rect) -> (f32, f32) {
		let (a, b) = (self.x.x(self.body, s.start + s.fade_in), self.x.x(self.body, s.end() - s.fade_out));
		(a.clamp(r.left() + HANDLE + 5.0, r.right() - 12.0), b.clamp(r.left() + 12.0, r.right() - HANDLE - 5.0))
	}
	/// Frames that attract what is moved.
	fn targets(&self, cx: &Cx, skip: &[usize]) -> Vec<f64> {
		if !self.magnet {
			return Vec::new();
		}
		let mut l: Vec<f64> = self.mine().filter(|s| !skip.contains(&s.0)).flat_map(|s| [s.1.start, s.1.end()]).collect();
		let (a, b) = cx.range();
		l.extend([a as f64, b as f64 + 1.0, cx.time()]);
		l.extend(cx.s.doc.active_scene().markers.iter().map(|m| m.frame));
		// the nearest one is looked for again and again
		l.sort_by(f64::total_cmp);
		l.dedup();
		l
	}
	/// Linked strips whose edge lies at the same frame: a film and its sound are trimmed together.
	fn mates(&self, i: usize, left: bool, alone: bool) -> Vec<usize> {
		let s = &self.strips[i];
		let at = |s: &Strip| if left { s.start } else { s.end() };
		self.mine().filter(|o| o.0 == i || !alone && s.link != 0 && o.1.link == s.link && (at(o.1) - at(s)).abs() < 0.5).map(|o| o.0).collect()
	}
	fn names(&self, l: &[usize]) -> Vec<String> {
		l.iter().map(|i| self.strips[*i].name.clone()).collect()
	}
	/// What the sidebar leaves free.
	fn open(&self) -> Rect {
		let b = self.body;
		if self.panel && b.width() > 260.0 { Rect::from_min_max(b.min, Pos2::new(b.right() - SIDE.min(b.width() * 0.5), b.bottom())) } else { b }
	}
	fn frame(&mut self, cx: &Cx, sel: bool) {
		let l = || self.mine().filter(|s| !sel || s.1.selected).map(|s| s.1);
		let r = l().map(|s| (s.start, s.end())).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
		let top = l().map(|s| s.channel).max();
		let (a, b) = cx.range();
		if let Some((a, b)) = r.or_else(|| (!sel).then_some((a as f64, b as f64 + 1.0))) {
			self.x.fit(self.open(), a, b);
		}
		self.scroll = if sel { top.map_or(self.scroll, |c| (c as f32 * self.row - self.body.height() * 0.6).max(0.0)) } else { 0.0 };
	}
	/// The next cut from the playhead on.
	fn jump(&self, cx: &mut Cx, right: bool) {
		let t = cx.time();
		let l = self.mine().flat_map(|s| [s.1.start, s.1.end()]);
		let to = if right { l.filter(|f| *f > t + 0.01).min_by(f64::total_cmp) } else { l.filter(|f| *f < t - 0.01).max_by(f64::total_cmp) };
		if let Some(f) = to {
			cx.go(f.round());
		}
	}
	fn keys(&mut self, cx: &mut Cx, owner: egui::Id, at: Pos2) {
		if cx.press("Home") {
			self.frame(cx, false);
		}
		if cx.press("Numpad.") || cx.press(".") {
			self.frame(cx, true);
		}
		if cx.press("Numpad0") || cx.press("0") {
			self.x.left = cx.time() - self.open().width() as f64 * 0.5 / self.x.px;
		}
		if cx.press("N") {
			self.panel = !self.panel;
		}
		if cx.press("B") {
			self.band.box_next();
		}
		if cx.press("C") {
			self.band.circle();
		}
		if cx.press("P") {
			self.band.span_next();
		}
		if cx.press("Shift+Tab") {
			self.magnet = !self.magnet;
		}
		if self.blade && cx.press("Esc") {
			self.blade = false;
		}
		if cx.press("Alt+P") {
			cx.run("prop.set", json!({ "path": "scene/use_preview_range", "value": false }));
		}
		let t = cx.time();
		if cx.press("M") {
			cx.run("marker.add", json!({ "frame": t }));
		}
		if cx.press("Shift+A") {
			(cx.popup, cx.popup_area) = (Some(("Sequencer/Add".into(), at)), Some(owner));
		}
		if cx.press("ArrowUp") || cx.press("PageUp") {
			self.jump(cx, true);
		}
		if cx.press("ArrowDown") || cx.press("PageDown") {
			self.jump(cx, false);
		}
		for (k, id, p) in [
			("Alt+A", "strip.select_all", json!({ "action": "deselect" })),
			("Ctrl+I", "strip.select_all", json!({ "action": "invert" })),
			("L", "strip.select_grouped", json!({ "by": "linked" })),
			("[", "strip.select_side", json!({ "side": "left", "frame": t })),
			("]", "strip.select_side", json!({ "side": "right", "frame": t })),
			("Shift+K", "strip.split", json!({ "frame": t, "hard": true })),
			("Del", "strip.delete", json!({})),
			("Shift+X", "strip.delete", json!({ "ripple": true })),
			("Shift+Del", "strip.delete", json!({ "ripple": true })),
			("Alt+H", "strip.mute", json!({ "strips": ["*"], "on": false })),
			("Shift+H", "strip.mute", json!({ "others": true, "on": true })),
			("Shift+Backspace", "strip.close_gaps", json!({ "all": true, "frame": -1e9 })),
		] {
			if cx.press(k) && self.mine().next().is_some() {
				cx.run(id, p);
			}
		}
		if cx.press("Ctrl+X") && cx.run("strip.copy", json!({})).is_some() {
			cx.run("strip.delete", json!({}));
		}
	}
	/// Commands that are started another way here. True when that was done.
	fn own(&self, cx: &mut Cx, c: &Command, at: Pos2, owner: egui::Id) -> bool {
		if let Some(p) = menus::file_params(cx, c) {
			if let Some(mut p) = p {
				if has(c, "frame") {
					p["frame"] = json!(cx.time().round());
				}
				cx.run(c.id, p);
			}
			return true;
		}
		let l: Vec<usize> = self.chosen().map(|s| s.0).collect();
		let spans = || l.iter().flat_map(|i| [self.strips[*i].start, self.strips[*i].end()]).collect::<Vec<_>>();
		let edges = l.iter().any(|i| self.strips[*i].selected_left || self.strips[*i].selected_right);
		let begin = match c.id {
			"strip.rename" => {
				let n = cx.s.doc.active_scene().active_strip.clone();
				cx.ask = Some(Ask { id: c.id, params: json!({ "strip": n, "name": n }) });
				return true;
			}
			"strip.transform" => {
				cx.ask = Some(Ask { id: c.id, params: json!({}) });
				return true;
			}
			_ if l.is_empty() || c.drag.is_none() => return false,
			"strip.move" | "strip.trim" if edges || c.id == "strip.trim" => {
				let e = l.iter().map(|i| &self.strips[*i]).flat_map(|s| [(s.selected_left, s.start), (s.selected_right || !edges, s.end())]).filter(|e| e.0).map(|e| e.1).collect();
				let mut b = Begin::new("strip.trim", json!({ "edge": "selected" }));
				b.magnets = (self.targets(cx, &l), e);
				b
			}
			"strip.move" | "strip.duplicate" => Begin { magnets: (self.targets(cx, if c.id == "strip.move" { &l } else { &[] }), spans()), ..Begin::new(c.id, json!({ "overlap": self.overlap })) },
			"strip.slide" => Begin { magnets: (self.targets(cx, &l), spans()), ..Begin::new(c.id, json!({})) },
			// the picture goes with the mouse: to the right shows what is earlier
			"strip.slip" => Begin { edge: vec![("frames", 0.0, -1.0)], ..Begin::new(c.id, json!({})) },
			_ => return false,
		};
		Flat::start(cx, owner, &self.plane(), at, begin);
		true
	}
	/// Strips that need something to show ask for it. Takes what the menu asked.
	fn choose(&self, cx: &mut Cx, owner: egui::Id, at: Pos2) {
		let Some((o, "strip.add", Some(p))) = &cx.asked else { return };
		let kind = p["kind"].as_str().unwrap_or("").to_string();
		if *o != owner || !matches!(kind.as_str(), "scene" | "drawing") || p.get("source").is_some() {
			return;
		}
		let of = if kind == "scene" { r3d_core::DataKind::Scene } else { r3d_core::DataKind::Drawing };
		let me = cx.s.doc.active_scene().name.clone();
		let t = cx.time().round();
		let mut l = cx.s.doc.names(of);
		l.retain(|n| kind != "scene" || *n != me);
		l.sort();
		let list: Vec<(String, &'static str, Json)> = l.into_iter().map(|n| (n.clone(), "strip.add", json!({ "kind": kind, "source": n, "frame": t }))).collect();
		cx.asked = None;
		if list.is_empty() {
			return cx.say(tr(if kind == "scene" { "There is no other scene. Make one with the button at the upper right" } else { "There is no drawing in this file" }));
		}
		cx.choices = Some(menus::Choices { title: tr(if kind == "scene" { "Scene" } else { "Drawing" }).into(), list, at, cursor: None, owner });
	}
	fn pick(&self, cx: &mut Cx, l: Vec<String>, how: &str, part: &str, linked: bool) {
		cx.run("strip.select", json!({ "strips": l, "how": how, "part": part, "linked": linked }));
	}
	fn mouse(&mut self, cx: &mut Cx, ui: &Ui, resp: &egui::Response, owner: egui::Id, ruler: Rect) {
		match self.band.mouse(cx, ui, resp) {
			Some(Caught::Region(r, mode)) => {
				let b = r.bounds();
				let l: Vec<String> = self
					.mine()
					.filter(|s| {
						let q = self.box_of(s.1);
						match &r {
							Region::Box(_) => q.intersects(b),
							// the nearest point of the strip, or its middle for a lasso
							Region::Circle(c, k) => q.clamp(*c).distance(*c) <= *k,
							r => r.has(q.center()),
						}
					})
					.map(|s| s.1.name.clone())
					.collect();
				if !l.is_empty() || mode == "set" && self.chosen().next().is_some() {
					self.pick(cx, l, mode, "whole", false);
				}
				return;
			}
			Some(Caught::Span(a, b)) => return flat::preview(cx, self.x.frame(self.body, a), self.x.frame(self.body, b)),
			Some(Caught::Busy) => return,
			None => {}
		}
		let (at, start, m) = ui.input(|i| {
			let at = i.pointer.latest_pos().unwrap_or(self.body.center());
			(at, i.pointer.press_origin().unwrap_or(at), i.modifiers)
		});
		let cursor = m.shift && !m.command && (resp.dragged_by(PointerButton::Secondary) || resp.clicked_by(PointerButton::Secondary));
		if ruler.contains(start) && (resp.is_pointer_button_down_on() || resp.clicked() || resp.dragged()) || cursor {
			return timeline::scrub(cx, ui, resp, &self.x, cursor);
		}
		let hot = resp.hover_pos().and_then(|p| self.hit(p));
		if self.blade && resp.hovered() {
			ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
			if resp.clicked()
				&& let Some((i, _)) = self.hit(at)
			{
				let f = self.x.frame(self.body, at.x).round();
				let l = if m.alt { vec![i] } else { let s = &self.strips[i]; self.mine().filter(|o| o.0 == i || s.link != 0 && o.1.link == s.link).map(|o| o.0).collect() };
				cx.run("strip.split", json!({ "strips": self.names(&l), "frame": f, "hard": m.shift }));
			}
			if !resp.drag_started() {
				return;
			}
		}
		match hot.map(|h| h.1) {
			Some(Grip::Left | Grip::Right | Grip::FadeIn | Grip::FadeOut | Grip::Key(_)) => ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal),
			Some(Grip::Cut) => ui.ctx().set_cursor_icon(CursorIcon::ResizeColumn),
			_ => {}
		}
		if resp.drag_started_by(PointerButton::Primary) {
			let Some((i, g)) = self.hit(start) else {
				self.band.begin(start);
				return;
			};
			return self.pull(cx, owner, start, i, g, m);
		}
		if resp.double_clicked()
			&& let Some((i, Grip::Middle)) = self.hit(at)
		{
			let s = &self.strips[i];
			if s.kind == "meta" {
				cx.run("strip.meta_open", json!({ "strip": s.name }));
			} else {
				self.panel = true;
			}
			return;
		}
		if resp.clicked() {
			match self.hit(at) {
				Some((i, g)) => {
					let how = if m.shift { "toggle" } else { "set" };
					let (part, l) = match g {
						Grip::Left => ("left", self.mates(i, true, m.alt)),
						Grip::Right => ("right", self.mates(i, false, m.alt)),
						_ => ("whole", vec![i]),
					};
					self.pick(cx, self.names(&l), how, part, part == "whole" && !m.alt);
					if g == Grip::Cut
						&& let Some(j) = self.after(&self.strips[i])
					{
						// both edges of the cut
						self.pick(cx, self.names(&[i]), "set", "right", false);
						self.pick(cx, self.names(&[j]), "add", "left", false);
					}
				}
				None if !m.shift && self.chosen().next().is_some() => self.pick(cx, Vec::new(), "set", "whole", false),
				None => {}
			}
		}
		if resp.secondary_clicked()
			&& let Some((i, _)) = self.hit(at)
			&& !self.strips[i].selected
		{
			self.pick(cx, self.names(&[i]), "set", "whole", true);
		}
		if !m.shift && !m.command && !cx.muted {
			cx.area = Some(owner);
			let path = if self.chosen().next().is_some() { "Sequencer/Strip" } else { "Sequencer/Add" };
			resp.right_menu(|ui| {
				ScrollArea::vertical().max_height(560.0).show(ui, |ui| menus::menu(cx, ui, path));
			});
			cx.area = None;
		}
	}
	/// Something was taken hold of with the mouse.
	fn pull(&mut self, cx: &mut Cx, owner: egui::Id, at: Pos2, i: usize, g: Grip, m: egui::Modifiers) {
		let s = self.strips[i].clone();
		let plane = self.plane();
		let one = |l: Vec<usize>| (l.clone(), self.names(&l));
		let b = match g {
			Grip::Middle => {
				if !s.selected || self.strips.iter().any(|s| s.selected && (s.selected_left || s.selected_right)) {
					self.pick(cx, vec![s.name.clone()], if m.shift { "add" } else { "set" }, "whole", !m.alt);
					self.update(cx);
				}
				let l: Vec<usize> = self.chosen().map(|s| s.0).collect();
				if m.alt && s.selected {
					Begin { edge: vec![("frames", 0.0, -1.0)], ..Begin::new("strip.slip", json!({})) }
				} else {
					let e = l.iter().flat_map(|i| [self.strips[*i].start, self.strips[*i].end()]).collect();
					Begin { magnets: (self.targets(cx, &l), e), ..Begin::new("strip.move", json!({ "overlap": self.overlap })) }
				}
			}
			Grip::Left | Grip::Right => {
				let left = g == Grip::Left;
				let (l, n) = one(self.mates(i, left, false));
				let (edge, at) = if left { ("left", s.start) } else { ("right", s.end()) };
				self.pick(cx, n.clone(), "set", edge, false);
				Begin { magnets: (self.targets(cx, &l), vec![at]), ..Begin::new("strip.trim", json!({ "strips": n, "edge": edge, "ripple": m.alt })) }
			}
			Grip::Cut => {
				let (l, n) = one(self.mates(i, false, false));
				Begin { magnets: (self.targets(cx, &l), vec![s.end()]), ..Begin::new("strip.trim", json!({ "strips": n, "edge": "right", "roll": true })) }
			}
			Grip::FadeIn => Begin { edge: vec![("fade_in", s.fade_in, 1.0)], magnets: (self.targets(cx, &[]), vec![s.start + s.fade_in]), ..Begin::new("strip.fade", json!({ "strips": [s.name] })) },
			Grip::FadeOut => Begin { edge: vec![("fade_out", s.fade_out, -1.0)], magnets: (self.targets(cx, &[]), vec![s.end() - s.fade_out]), ..Begin::new("strip.fade", json!({ "strips": [s.name] })) },
			Grip::Key(k) => Begin { magnets: (self.targets(cx, &[]), vec![s.start + s.retime[k].at]), ..Begin::new("strip.retime_move", json!({ "strips": [s.name], "key": k, "ripple": m.alt })) },
		};
		Flat::start(cx, owner, &plane, at, b.held());
	}
	fn show(&mut self, cx: &mut Cx, ui: &mut Ui) {
		let owner = ui.scope_id().with("strips");
		let rect = ui.available_rect_before_wrap();
		if rect.height() < 30.0 || rect.width() < 60.0 {
			return;
		}
		let left = self.list.min(rect.width() * 0.5);
		let ruler = Rect::from_min_max(Pos2::new(rect.left() + left, rect.top()), Pos2::new(rect.right(), rect.top() + 19.0));
		let body = Rect::from_min_max(ruler.left_bottom(), rect.max);
		let list = Rect::from_min_max(Pos2::new(rect.left(), ruler.bottom()), Pos2::new(body.left(), rect.bottom()));
		self.body = body;
		cx.planes.push(("sequencer", self.plane()));
		self.thumbs.begin(ui.ctx());
		let mine = flat::update(cx, ui.ctx(), owner, &self.plane());
		self.update(cx);
		let some = self.mine().next().is_some();
		if self.framed.is_none_or(|f| f.1 != cx.file || !f.0 && some) {
			self.framed = Some((some, cx.file));
			self.frame(cx, false);
		}
		let resp = ui.interact(body.union(ruler), owner.with("time"), Sense::click_and_drag());
		let near_list = ui.rect_contains_pointer(list);
		if !cx.busy() && !self.band.is_circle() {
			let (m, w) = ui.input(|i| (i.modifiers, i.smooth_scroll_delta()));
			if m.command && (resp.contains_pointer() || near_list) {
				// rows grow round the pointer
				let y = ui.input(|i| i.pointer.latest_pos()).map_or(body.bottom(), |p| p.y);
				let c = (body.bottom() - FOOT + self.scroll - y) / self.row;
				let z = ui.input(|i| i.zoom_delta());
				let k = if z != 1.0 { z } else { (w.y * 0.004).exp() };
				self.row = (self.row * k).clamp(16.0, 200.0);
				self.scroll = c * self.row - (body.bottom() - FOOT - y);
			} else {
				self.x.navigate(ui, &resp);
				if near_list || resp.contains_pointer() && m.shift {
					self.scroll += w.y + if m.shift { w.x } else { 0.0 };
				}
			}
			if resp.dragged_by(PointerButton::Middle) {
				self.scroll += resp.drag_delta().y;
			}
		}
		// ---- the view follows the playhead
		let t = cx.time();
		let x = self.x.x(body, t);
		let open = self.open();
		if cx.playing() && self.seen && !open.x_range().contains(x) {
			self.x.left = t - body.width() as f64 * 0.08 / self.x.px;
		}
		self.seen = cx.playing() && open.x_range().contains(self.x.x(body, t));
		let free = !mine && !cx.busy() && cx.choices.is_none();
		let near = (resp.contains_pointer() || near_list) && !ui.text_edit_focused();
		let at = ui.input(|i| i.pointer.latest_pos()).filter(|p| body.contains(*p)).unwrap_or(body.center());
		if free && near {
			self.keys(cx, owner, at);
		}
		// a menu names the key of something that is done here
		if let Some((_, _, k)) = cx.asked.take_if(|a| a.0 == owner && a.1 == "key") {
			let k = k.and_then(|k| k.as_str().and_then(crate::keys::press));
			let rest = std::mem::replace(&mut cx.presses, k.into_iter().collect());
			self.keys(cx, owner, at);
			cx.presses = rest;
		}
		self.choose(cx, owner, at);
		{
			let scope = |cx: &mut Cx, c: &Command| if has(c, "frame") && c.id.starts_with("strip.") { json!({ "frame": cx.time().round() }) } else { json!({}) };
			let first = self.chosen().map(|s| s.1.start).reduce(f64::min).unwrap_or(t);
			let g = Ground { owner, plane: self.plane(), at, pivot: &|_| [first, 0.0], normalized: false, scope: &scope, own: &|cx, c| self.own(cx, c, at, owner) };
			flat::asked(cx, &g, &["sequencer"], free && near && !cx.busy());
		}
		if free {
			self.update(cx);
			self.mouse(cx, ui, &resp, owner, ruler);
		}
		self.update(cx);
		let top = self.mine().map(|s| s.1.channel).max().unwrap_or(0) as f32 + 1.0;
		let most = (top * self.row + FOOT - body.height()).max(0.0);
		self.scroll = self.scroll.clamp(0.0, most);
		self.paint(cx, ui, ruler);
		self.band.draw(ui, body);
		self.channels(cx, ui, list);
		ui.painter().rect_filled(Rect::from_min_max(rect.min, Pos2::new(body.left(), ruler.bottom())), 0.0, theme::HEADER);
		splitter(ui, Rect::from_min_max(Pos2::new(body.left() - 3.0, rect.top()), Pos2::new(body.left() + 3.0, rect.bottom())), &mut self.list);
		if most > 0.0 {
			// the bar counts from the top
			let mut down = most - self.scroll;
			scroll_bar(ui, body, &mut down, top * self.row + FOOT);
			self.scroll = most - down;
		}
		let open = self.open();
		if open.right() < body.right() {
			strips::side(cx, ui, Rect::from_min_max(open.right_top(), body.max));
		}
		if cx.last.as_ref().is_some_and(|l| l.id.starts_with("strip.") && l.id != "strip.select") && !cx.busy() && open.width() > 260.0 {
			menus::adjust(cx, ui, open);
		}
		self.thumbs.end(cx);
	}
	/// The column on the left.
	fn channels(&mut self, cx: &mut Cx, ui: &mut Ui, r: Rect) {
		let p = ui.painter_at(r);
		p.rect_filled(r, 0.0, theme::PANEL);
		let resp = ui.interact(r, ui.scope_id().with("channels"), Sense::click());
		let hover = resp.hover_pos();
		let (first, last) = (self.channel_at(r.bottom() - FOOT), self.channel_at(r.top()));
		let mut hit: Option<(i32, u8)> = None;
		let known = cx.s.doc.active_scene().channels.clone();
		for c in first..=last {
			let k = known.get(c as usize - 1);
			let b = Rect::from_min_size(Pos2::new(r.left(), self.y(c)), Vec2::new(r.width(), self.row));
			let over = hover.is_some_and(|h| b.contains(h));
			if over {
				hit = Some((c, 0));
			}
			p.rect_filled(b.shrink2(Vec2::new(0.0, 0.5)), 0.0, if over { theme::FIELD } else { theme::CARD });
			let mid = b.top() + (b.height() * 0.5).min(14.0);
			let mut right = b.right() - 4.0;
			let (mute, lock) = k.map_or((false, false), |k| (k.mute, k.lock));
			for (n, i, on, tip) in [(1, if lock { icon::LOCK } else { icon::LOCK_OPEN }, lock, "Lock"), (2, if mute { icon::EYE_SLASH } else { icon::EYE }, mute, "Mute: neither seen nor heard")] {
				let q = Rect::from_center_size(Pos2::new(right - 8.5, mid), Vec2::new(17.0, 20.0));
				let hot = over && hover.is_some_and(|h| q.contains(h));
				if hot {
					hit = Some((c, n));
					resp.clone().on_hover_text_at_pointer(tr(tip));
				}
				p.text(q.center(), Align2::CENTER_CENTER, i, FontId::proportional(13.0), if hot { Color32::WHITE } else if on { theme::ACTIVE } else { Color32::from_gray(if over { 150 } else { 96 }) });
				cx.spot(&format!("channel {c} {}", if n == 1 { "lock" } else { "mute" }), q);
				right -= 18.0;
			}
			let (left, end) = (b.left() + 8.0, right - 2.0);
			let write = |t: String| p.layout_no_wrap(t, FontId::proportional(12.0), if mute { theme::DIM } else { theme::TEXT });
			let name = match k.map(|k| &k.name).filter(|n| !n.is_empty()) {
				Some(n) => write(n.clone()),
				// the number alone where the word is too long
				None => Some(write(format!("{} {c}", tr("Channel")))).filter(|g| left + g.size().x <= end).unwrap_or_else(|| write(c.to_string())),
			};
			p.with_clip_rect(Rect::from_min_max(b.min, Pos2::new(end, b.bottom())).intersect(r)).galley(Pos2::new(left, mid - name.size().y * 0.5), name, theme::TEXT);
			if let Some(v) = k.map(|k| k.volume).filter(|v| *v != 1.0 && self.row > 36.0) {
				p.text(Pos2::new(b.left() + 8.0, mid + 15.0), Align2::LEFT_CENTER, format!("{} {:.0}%", icon::SPEAKER_HIGH, v * 100.0), FontId::proportional(10.5), theme::DIM);
			}
		}
		p.vline(r.right(), r.y_range(), Stroke::new(1.0, theme::BG));
		let Some((c, k)) = hit else { return };
		if resp.double_clicked() && k == 0 {
			let x = known.get(c as usize - 1).cloned().unwrap_or_default();
			cx.ask = Some(Ask { id: "strip.channel", params: json!({ "channel": c, "name": x.name, "volume": x.volume }) });
		} else if resp.clicked() && k > 0 {
			let f = if k == 1 { "lock" } else { "mute" };
			let v = !known.get(c as usize - 1).is_some_and(|x| if k == 1 { x.lock } else { x.mute });
			cx.run("strip.channel", json!({ "channel": c, f: v }));
		} else if resp.clicked() {
			let l: Vec<String> = self.mine().filter(|s| s.1.channel == c).map(|s| s.1.name.clone()).collect();
			let how = if ui.input(|i| i.modifiers.shift) { "add" } else { "set" };
			self.pick(cx, l, how, "whole", false);
		}
	}
	fn paint(&mut self, cx: &mut Cx, ui: &Ui, ruler: Rect) {
		let body = self.body;
		let p = ui.painter_at(body);
		p.rect_filled(body, 0.0, theme::WELL);
		let (first, last) = (self.channel_at(body.bottom() - FOOT), self.channel_at(body.top()));
		for c in (first..=last).filter(|c| c % 2 == 0) {
			p.rect_filled(Rect::from_min_size(Pos2::new(body.left(), self.y(c)), Vec2::new(body.width(), self.row)), 0.0, theme::PANEL);
		}
		self.x.ruler(ui, ruler, body, cx.range());
		let base = seq::play::base(&cx.s.path);
		let sc = cx.s.doc.active_scene();
		let (fps, channels, active) = (sc.fps.max(0.01), sc.channels.clone(), sc.active_strip.clone());
		let look = Look { base, fps, active };
		let strips = self.strips.clone();
		let l: Vec<(&Strip, Rect, bool)> = strips
			.iter()
			.filter(|s| s.meta == self.meta && (first..=last).contains(&s.channel))
			.map(|s| (s, self.box_of(s)))
			.filter(|(_, r)| r.right() > body.left() - 1.0 && r.left() < body.right() + 1.0)
			.map(|(s, r)| (s, r, s.mute || channels.get(s.channel as usize - 1).is_some_and(|c| c.mute)))
			.collect();
		for (s, r, off) in &l {
			self.back(&p, s, *r, *off);
		}
		// ---- pictures and sounds, all in two meshes
		let (mut pictures, mut waves) = (Mesh::default(), Mesh::default());
		let (now, stamp) = (ui.input(|i| i.time), cx.s.doc.stamp());
		if self.rest.0 != stamp {
			self.rest = (stamp, now);
		}
		let calm = cx.patient || !cx.busy() && now - self.rest.1 > 0.3;
		if !calm {
			ui.ctx().request_repaint_after(std::time::Duration::from_millis(320));
		}
		for (s, r, off) in &l {
			let head = if r.height() >= 34.0 { HEAD } else { 0.0 };
			let q = Rect::from_min_max(Pos2::new(r.left(), r.top() + head), Pos2::new(r.right(), r.bottom() - 1.0));
			let room = q.intersect(body);
			if room.width() < 3.0 || q.height() < 8.0 {
				continue;
			}
			match s.kind.as_str() {
				"movie" | "image" | "images" if self.pictures && head > 0.0 => self.film(&mut pictures, s, q, &look),
				"scene" | "drawing" | "text" if self.pictures && head > 0.0 => {
					let (x, start) = (self.x, s.start);
					self.thumbs.own(&mut pictures, &cx.s.doc, s, look.base.as_deref(), q, body, calm, &|a| x.frame(body, a) - start);
				}
				"sound" if self.waves => self.sound(&cx.s.doc, &mut waves, s, q, *off, &look, l.len()),
				_ => {}
			}
		}
		if !pictures.vertices.is_empty() {
			p.add(Shape::mesh(pictures));
		}
		p.add(Shape::mesh(waves));
		for (s, r, off) in &l {
			self.front(cx, &p, s, *r, *off, &look);
		}
		if self.mine().next().is_none() {
			hint(&p, body, tr(if self.meta.is_empty() { "Drop films, pictures and sounds here, or press Shift+A" } else { "This meta strip is empty. Tab goes back" }));
		}
		// what the active effect works on
		if let Some(s) = strips.iter().find(|s| s.name == look.active && s.selected && s.meta == self.meta) {
			for q in strips.iter().filter(|q| s.sources.contains(&q.name)) {
				p.rect_stroke(self.box_of(q), 3.0, Stroke::new(1.5, Color32::from_rgb(120, 200, 230)), StrokeKind::Inside);
			}
		}
		markers(cx, &p, body, &self.x);
		if let Some(f) = cx.flat.as_ref().and_then(|f| f.stuck()) {
			p.vline(self.x.x(body, f), body.y_range(), Stroke::new(1.0, Color32::from_rgb(120, 220, 240)));
		}
		self.x.playhead(ui, ruler, body, cx.time());
	}
	fn back(&self, p: &egui::Painter, s: &Strip, r: Rect, off: bool) {
		let base = strips::color_of(s);
		let mut fill = if s.selected { props::blend(base, Color32::WHITE, 0.14) } else { base };
		if off {
			fill = props::blend(fill, theme::CARD, 0.7);
		}
		p.rect_filled(r, 3.0, fill);
		if s.kind == "color" && r.height() >= 34.0 {
			let v = defs::Set(s).v("color").vec4();
			let q = Rect::from_min_max(Pos2::new(r.left() + 2.0, r.top() + HEAD), r.max - Vec2::splat(2.0));
			if q.width() > 2.0 {
				p.rect_filled(q, 2.0, Color32::from(egui::Rgba::from_rgb(v.x, v.y, v.z)));
			}
		}
		// ---- more than the file has
		let (lo, hi) = edit::reach(s);
		let x = |f: f64| self.x.x(self.body, s.start + f);
		for (a, b) in [(0.0, lo.min(s.length)), (hi.max(0.0), s.length)] {
			if b - a > 0.02 {
				let q = Rect::from_min_max(Pos2::new(x(a), r.top()), Pos2::new(x(b), r.bottom())).intersect(self.body);
				if q.width() > 1.0 {
					p.rect_filled(q, 0.0, Color32::from_rgba_unmultiplied(20, 20, 20, 150));
					let mut l = q.left() - q.height();
					while l < q.right() {
						p.with_clip_rect(q).line_segment([Pos2::new(l, q.bottom()), Pos2::new(l + q.height(), q.top())], Stroke::new(1.0, Color32::from_white_alpha(26)));
						l += 8.0;
					}
				}
			}
		}
		if defs::transition(&s.kind) && r.width() > 6.0 && r.height() > 10.0 {
			p.add(Shape::convex_polygon(vec![r.left_bottom(), r.right_top(), r.right_bottom()], Color32::from_white_alpha(30), Stroke::NONE));
		}
	}
	fn film(&mut self, mesh: &mut Mesh, s: &Strip, q: Rect, k: &Look) {
		let path = seq::place(k.base.as_deref(), &s.path);
		let (x, body) = (self.x, self.body);
		if s.kind == "images" {
			// a file for every picture: only some of them
			let w = (q.height() * 16.0 / 9.0).max(8.0);
			let first = defs::Set(s).f("first") as i64;
			let t = Timing::new(s);
			let mut a = q.left() + ((body.left() - q.left()) / w).floor().max(0.0) * w;
			while a < q.right().min(body.right()) {
				let n = first + t.at(x.frame(body, a) - s.start).floor().max(0.0) as i64;
				let r = Rect::from_min_max(Pos2::new(a, q.top()), Pos2::new((a + w).min(q.right()), q.bottom()));
				self.thumbs.strip(mesh, &seq::numbered(&path, n), r, body, &|_| 0.0);
				a += w;
			}
			return;
		}
		let t = Timing::new(s);
		let fps = k.fps;
		self.thumbs.strip(mesh, &path, q, body, &|a| t.at((x.frame(body, a) - s.start).max(0.0)) / fps);
	}
	#[allow(clippy::too_many_arguments)]
	fn sound(&mut self, doc: &Document, mesh: &mut Mesh, s: &Strip, q: Rect, off: bool, k: &Look, many: usize) {
		let path = if s.path.is_empty() { doc.get(s.sound).map(|d| d.path.clone()).unwrap_or_default() } else { s.path.clone() };
		if path.is_empty() {
			return;
		}
		let path = seq::place(k.base.as_deref(), &path);
		let see = q.intersect(self.body);
		let step = if many > 60 { 2.0 } else { 1.0f32 };
		let n = (see.width() / step).ceil() as usize;
		let t = Timing::new(s);
		let at = |x: f32| t.at(self.x.frame(self.body, x) - s.start) / k.fps - s.delay as f64;
		// stretches of even speed are asked for at once
		let part = if t.even().is_some() { n } else { 12 };
		let mid = q.center().y;
		let c = props::blend(strips::color_of(s), Color32::WHITE, if off { 0.2 } else { 0.55 });
		let mut i = 0;
		while i < n {
			let m = part.min(n - i);
			let a = see.left() + i as f32 * step;
			let (from, to) = (at(a), at(a + m as f32 * step));
			let Some(w) = self.thumbs.wave(&path, from, (to - from) / m as f64, m) else { return };
			for (j, v) in w.into_iter().enumerate() {
				let Some(v) = v else { continue };
				let x = a + j as f32 * step;
				let f = self.x.frame(self.body, x) - s.start;
				let g = s.volume * seq::sound::fade(s, f) as f32;
				let (lo, hi) = ((v[0] * g).clamp(-1.0, 1.0), (v[1] * g).clamp(-1.0, 1.0));
				let h = q.height() * 0.5 - 1.0;
				quad(mesh, Rect::from_min_max(Pos2::new(x, mid - hi * h - 0.4), Pos2::new((x + step).min(see.right()), mid - lo * h + 0.4)), c);
			}
			i += m;
		}
	}
	fn front(&self, cx: &mut Cx, p: &egui::Painter, s: &Strip, r: Rect, off: bool, k: &Look) {
		let x = |f: f64| self.x.x(self.body, s.start + f);
		let see = r.intersect(self.body);
		// ---- fades
		let line = Stroke::new(1.2, Color32::from_white_alpha(170));
		let shade = Color32::from_black_alpha(90);
		if s.fade_in > 0.0 && r.width() > 4.0 {
			let q = Pos2::new(x(s.fade_in), r.top());
			p.add(Shape::convex_polygon(vec![r.left_top(), q, r.left_bottom()], shade, Stroke::NONE));
			p.line_segment([r.left_bottom(), q], line);
		}
		if s.fade_out > 0.0 && r.width() > 4.0 {
			let q = Pos2::new(x(s.length - s.fade_out), r.top());
			p.add(Shape::convex_polygon(vec![q, r.right_top(), r.right_bottom()], shade, Stroke::NONE));
			p.line_segment([q, r.right_bottom()], line);
		}
		if off {
			p.rect_filled(see, 3.0, Color32::from_rgba_unmultiplied(40, 40, 40, 110));
		}
		let active = s.name == k.active && s.selected;
		let edge = if active { Stroke::new(1.8, Color32::WHITE) } else if s.selected { Stroke::new(1.6, theme::SELECT) } else { Stroke::new(1.0, theme::BG) };
		p.rect_stroke(r, 3.0, edge, StrokeKind::Inside);
		if r.width() < 9.0 {
			return;
		}
		// ---- its name
		let gone = strips::missing(s, &cx.s.doc, k.base.as_deref());
		let mut t = format!("{} {}", icon_of(&s.kind), s.name);
		if s.kind == "text" {
			t = format!("{} {}", icon_of("text"), defs::Set(s).s("text").replace('\n', " / "));
		}
		if gone {
			t = format!("{} {t}", icon::WARNING);
		}
		if s.locked {
			t = format!("{} {t}", icon::LOCK);
		}
		if s.retime.is_empty() && s.speed != 1.0 && defs::timed(&s.kind) {
			t += &format!("   {}%", props::number((s.speed * 1000.0).round() / 10.0));
		}
		if s.kind == "sound" && s.volume != 1.0 {
			t += &format!("   {:.0}%", s.volume * 100.0);
		} else if s.opacity < 1.0 {
			t += &format!("   {:.0}%", s.opacity * 100.0);
		}
		let tall = r.height() >= 34.0;
		let c = Rect::from_min_max(Pos2::new(see.left() + if s.selected && r.width() > 40.0 { HANDLE + 12.0 } else { 5.0 }, r.top()), Pos2::new(see.right() - 4.0, r.bottom()));
		if tall {
			p.rect_filled(Rect::from_min_max(Pos2::new(see.left() + 1.0, r.top() + 1.0), Pos2::new(see.right() - 1.0, r.top() + HEAD)), 2.0, Color32::from_black_alpha(if s.kind == "color" { 60 } else { 96 }));
		}
		if c.width() > 14.0 {
			let ink = if gone { Color32::from_rgb(255, 130, 110) } else if off { theme::DIM } else { Color32::WHITE };
			let at = if tall { Pos2::new(c.left(), r.top() + HEAD * 0.5 + 0.5) } else { c.left_center() };
			p.with_clip_rect(c.intersect(self.body)).text(at, Align2::LEFT_CENTER, t, FontId::proportional(11.0), ink);
		}
		if gone {
			p.rect_stroke(r, 3.0, Stroke::new(1.5, theme::ERROR), StrokeKind::Inside);
		}
		// ---- changes of speed
		if !s.retime.is_empty() && r.height() > 24.0 {
			let y = Self::key_line(r);
			let time = Timing::new(s);
			let mut l: Vec<_> = s.retime.iter().filter(|k| k.at > 0.0 && k.at < s.length).cloned().collect();
			l.sort_by(|a, b| a.at.total_cmp(&b.at));
			let mut at = vec![0.0];
			at.extend(l.iter().map(|k| k.at));
			at.push(s.length);
			for w in at.windows(2).filter(|w| w[1] - w[0] > 0.5) {
				let (a, b) = (x(w[0]).max(see.left()), x(w[1]).min(see.right()));
				if b - a > 36.0 {
					p.text(Pos2::new((a + b) * 0.5, y - 1.0), Align2::CENTER_CENTER, format!("{:.0}%", time.speed((w[0] + w[1]) * 0.5) * 100.0), FontId::proportional(10.0), Color32::from_rgb(180, 220, 255));
				}
			}
			for k in &l {
				let q = Pos2::new(x(k.at), y);
				p.add(Shape::convex_polygon(vec![q + Vec2::new(0.0, -4.5), q + Vec2::new(4.5, 0.0), q + Vec2::new(0.0, 4.5), q + Vec2::new(-4.5, 0.0)], Color32::from_rgb(140, 200, 255), Stroke::new(1.0, Color32::BLACK)));
			}
		}
		// ---- handles
		if s.selected && r.width() > 18.0 {
			for (left, on) in [(true, s.selected_left), (false, s.selected_right)] {
				let w = HANDLE.min(r.width() * 0.25);
				let q = if left { Rect::from_min_size(r.min, Vec2::new(w, r.height())) } else { Rect::from_min_size(Pos2::new(r.right() - w, r.top()), Vec2::new(w, r.height())) };
				p.rect_filled(q.shrink(1.0), 2.0, if on { theme::SELECT } else { Color32::from_white_alpha(70) });
			}
			if r.width() > 40.0 && r.height() > 24.0 {
				let (a, b) = self.fade_dots(s, r);
				for f in [a, b] {
					p.circle(Pos2::new(f, r.top() + 5.5), 3.2, Color32::from_white_alpha(210), Stroke::new(1.0, Color32::BLACK));
				}
			}
		}
		cx.spot(&format!("strip {}", s.name), r);
	}
}
/// What all strips need to be drawn.
struct Look {
	base: Option<PathBuf>,
	fps: f64,
	active: String,
}

/// Put files into the edit that were dropped on the window. Where: the frame and channel under the pointer if it is there.
pub fn dropped(cx: &mut Cx, l: &[PathBuf], at: Option<Pos2>) -> bool {
	let film = |p: &Path| media::is_sound(p) || p.extension().is_some_and(|e| ["mp4", "mov", "mkv", "avi", "webm", "m4v", "wmv", "mpg", "mpeg", "ts", "mts"].contains(&e.to_string_lossy().to_lowercase().as_str()));
	let plane = cx.planes.iter().find(|p| p.0 == "sequencer").map(|p| p.1);
	// pictures belong to it only when nothing else on the screen wants them
	let still = plane.is_some() && cx.views.is_empty();
	let mine: Vec<&PathBuf> = l.iter().filter(|p| film(p) || still && media::is_still(p)).collect();
	if mine.len() < l.len() || mine.is_empty() {
		return false;
	}
	let mut p = json!({ "paths": mine, "frame": cx.time().round() });
	if let (Some(pl), Some(at)) = (plane, at.filter(|a| plane.is_some_and(|p| p.body.contains(*a)))) {
		p["frame"] = json!(pl.frame(at).round().max(0.0));
	}
	if cx.run("strip.add_files", p).is_some() && plane.is_none() {
		cx.show_editor = Some("sequencer");
	}
	true
}

impl Editor for Sequencer {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		let owner = ui.scope_id().with("strips");
		header(ui, |ui| {
			menu_bar(cx, ui, owner, &[("Sequencer/Select", "Select"), ("Marker", "Marker"), ("Sequencer/Add", "Add"), ("Sequencer/Strip", "Strip"), ("Sequencer/View", "View")]);
			ui.separator();
			let open = cx.s.doc.active_scene().open_meta.clone();
			if !open.is_empty() && ui.button(format!("{} {open}", icon::ARROW_BEND_UP_LEFT)).on_hover_text(tr("Out of this meta strip (Tab)")).clicked() {
				cx.run("strip.meta_open", json!({ "strip": "-" }));
			}
			toggle(ui, &mut self.blade, icon::SCISSORS, "Cut with a click. Shift: hard cut, Alt: without linked strips");
			toggle(ui, &mut self.magnet, icon::MAGNET, "Snap to edges, markers and the playhead (Shift+Tab; hold Ctrl to invert)");
			let o: Vec<(String, String)> = [("shuffle", "Shuffle"), ("overwrite", "Overwrite"), ("insert", "Insert")].map(|(a, b)| (a.to_string(), b.to_string())).to_vec();
			let (r, n) = props::choice(ui, "overlap", &self.overlap, &o, 86.0);
			r.on_hover_text(tr("What happens where a moved strip meets another: it goes to a free place, takes its place, or pushes it away"));
			if let Some(n) = n {
				self.overlap = n;
			}
			ui.separator();
			toggle(ui, &mut self.pictures, icon::IMAGES, "Pictures on films");
			toggle(ui, &mut self.waves, icon::WAVEFORM, "Waveforms");
			let mut on = cx.s.doc.active_scene().render.use_sequencer;
			if toggle(ui, &mut on, icon::FILM_SLATE, "Renders show this edit") {
				cx.run("prop.set", json!({ "path": "scene/render/use_sequencer", "value": on }));
			}
			if let Some((f, k, more)) = media::making() {
				let n = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
				let more = if more > 0 { format!("  +{more}") } else { String::new() };
				ui.add(egui::ProgressBar::new(k as f32).desired_width(120.0).text(format!("{n}{more}"))).on_hover_text(tr("Small copies are being made"));
				if crate::widgets::icon_button(ui, icon::STOP, false).clicked() {
					media::stop_making();
				}
				ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
			}
			toggle(ui, &mut self.panel, icon::SIDEBAR, "Sidebar");
		});
		self.show(cx, ui);
	}
	fn save(&self) -> Json {
		json!({ "list": self.list, "row": self.row, "panel": self.panel, "pictures": self.pictures, "waves": self.waves, "magnet": self.magnet, "overlap": self.overlap })
	}
	fn load(&mut self, j: &Json) {
		self.list = j["list"].as_f64().map_or(self.list, |v| v as f32);
		self.row = j["row"].as_f64().map_or(self.row, |v| v as f32).clamp(16.0, 200.0);
		for (k, v) in [("panel", &mut self.panel), ("pictures", &mut self.pictures), ("waves", &mut self.waves), ("magnet", &mut self.magnet)] {
			*v = j[k].as_bool().unwrap_or(*v);
		}
		if let Some(o) = j["overlap"].as_str() {
			self.overlap = o.into();
		}
	}
}
