//! The picture of the edit at the playhead. It is put together beside the window: while the edit plays, a few frames
//! ahead, and those that come too late are left out. Pictures are moved, scaled, turned and cropped in place.
use super::Editor;
use crate::widgets::RightMenu as _;
use super::dopesheet::{header, hint, toggle};
use super::image::Canvas;
use super::timeline;
use crate::cx::{Cx, Held, LastOp, Motion};
use crate::i18n::{message, messages, tr};
use crate::menus;
use crate::props;
use crate::theme;
use egui::{Align2, Color32, ColorImage, CursorIcon, FontId, Key, PointerButton, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2};
use egui_phosphor::regular as icon;
use glam::{DAffine2, DVec2};
use parking_lot::{Condvar, Mutex};
use r3d_comp::seq::{self, Ctx, Outline, media};
use r3d_core::reflect::seg;
use r3d_core::{Document, Mode};
use serde_json::{Value as Json, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Everything a picture depends on besides its frame.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Kind {
	stamp: u64,
	size: (usize, usize),
	draft: bool,
}
struct Want {
	doc: Document,
	base: Option<PathBuf>,
	kind: Kind,
	/// the one wanted now first, then those that come next
	frames: Vec<f64>,
	/// frames between two of them
	step: f64,
}
#[derive(Clone)]
struct Made {
	kind: Kind,
	frame: f64,
	/// for playing, and maybe not for this moment
	ahead: bool,
	image: Arc<ColorImage>,
	problems: Vec<String>,
	ms: f32,
}
#[derive(Default)]
struct Desk {
	want: Option<Arc<Want>>,
	made: Vec<Made>,
	up: bool,
}
fn make(w: &Want, frame: f64) -> Made {
	let begin = Instant::now();
	let scenes = seq::scenes();
	let mut scene = |s: &seq::Shot| scenes(s);
	let mut c = Ctx { draft: w.kind.draft, quick: true, ..Ctx::new(w.base.as_deref(), &mut scene) };
	let p = seq::frame(&w.doc, frame, w.kind.size, &mut c);
	let image = ColorImage::from_rgba_premultiplied([p.width, p.height], &p.rgba8());
	Made { kind: w.kind, frame, ahead: w.step != 0.0, image: Arc::new(image), problems: c.problems, ms: begin.elapsed().as_secs_f32() * 1e3 }
}
fn work(desk: Arc<(Mutex<Desk>, Condvar)>, ctx: egui::Context) {
	loop {
		let mut d = desk.0.lock();
		let next = d.want.clone().and_then(|w| w.frames.iter().copied().find(|f| !d.made.iter().any(|m| m.kind == w.kind && m.frame == *f)).map(|f| (w, f)));
		let Some((w, f)) = next else {
			// the editor is gone
			if desk.1.wait_for(&mut d, Duration::from_secs(2)).timed_out() && Arc::strong_count(&desk) == 1 {
				return;
			}
			continue;
		};
		drop(d);
		if w.step != 0.0 {
			seq::ahead(&w.doc, f, 14, w.step, w.kind.size, w.base.as_deref(), w.kind.draft);
		}
		let Ok(m) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make(&w, f))) else {
			let mut d = desk.0.lock();
			(d.up, d.want) = (false, None);
			return;
		};
		let mut d = desk.0.lock();
		if d.made.len() >= 10 {
			d.made.remove(0);
		}
		d.made.push(m);
		drop(d);
		ctx.request_repaint();
	}
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum How {
	Move,
	Scale,
	/// along one side of the picture: 0 = across, 1 = up
	Stretch(usize),
	Turn,
	/// left, right, bottom, top
	Crop(usize),
}
/// Pictures are being moved.
struct Grab {
	how: How,
	before: (Document, Mode),
	/// the same with animated values as they are at this frame
	base: (Document, Mode),
	steps: usize,
	/// places in pixels of the final picture
	from: DVec2,
	now: DVec2,
	raw: Pos2,
	line: Outline,
	/// strips and the paths of theirs that have curves
	names: Vec<String>,
	keyed: Vec<String>,
	hold: bool,
	typed: String,
	axis: Option<usize>,
	params: Json,
	/// lines it is attached to: across, up
	stuck: [Option<f64>; 2],
}
pub struct Preview {
	canvas: Canvas,
	/// small copies of films
	draft: bool,
	/// 1 = as sharp as the screen, 2 = half of it, 4 = a quarter
	coarse: u8,
	safe: bool,
	frames: bool,
	crop: bool,
	scope: u8,
	tex: Option<TextureHandle>,
	/// what is shown
	have: Option<(Kind, f64)>,
	problems: Vec<String>,
	ms: f32,
	desk: Arc<(Mutex<Desk>, Condvar)>,
	grab: Option<Grab>,
	scopes: Scopes,
}
impl Default for Preview {
	fn default() -> Self {
		Preview { canvas: Canvas::default(), draft: true, coarse: 1, safe: false, frames: true, crop: false, scope: 0, tex: None, have: None, problems: Vec::new(), ms: 0.0, desk: Default::default(), grab: None, scopes: Scopes::default() }
	}
}
fn v2(p: Vec2) -> DVec2 {
	DVec2::new(p.x as f64, p.y as f64)
}

impl Preview {
	/// Get the picture of this moment, now or soon.
	fn update(&mut self, cx: &mut Cx, size: (usize, usize)) {
		let t = cx.time();
		let kind = Kind { stamp: cx.s.doc.stamp(), size, draft: self.draft };
		let fresh = self.have != Some((kind, t));
		if cx.patient {
			if fresh {
				let w = Want { doc: cx.s.doc.clone(), base: seq::play::base(&cx.s.path), kind, frames: vec![t], step: 0.0 };
				self.take(cx, make(&w, t));
			}
			return;
		}
		let playing = cx.playing();
		let mut d = self.desk.0.lock();
		// the newest one that is not from the future
		let best = |m: &Made| m.kind == kind && (m.frame - t).abs() < 1e-6;
		let late = |m: &Made| playing && m.kind == kind && m.frame <= t && t - m.frame < 100.0;
		let i = d.made.iter().position(best).or_else(|| (0..d.made.len()).filter(|i| late(&d.made[*i])).max_by(|a, b| d.made[*a].frame.total_cmp(&d.made[*b].frame))).or_else(|| if playing { None } else { d.made.iter().rposition(|m| !m.ahead) });
		let got = i.filter(|i| fresh && self.have != Some((d.made[*i].kind, d.made[*i].frame))).map(|i| d.made[i].clone());
		// pictures of another state are of no use any more
		d.made.retain(|m| m.kind == kind && (playing || (m.frame - t).abs() < 1e-6));
		let same = d.want.as_ref().is_some_and(|w| w.kind == kind && w.frames.first() == Some(&t) && (w.step != 0.0) == playing);
		if !same {
			let (a, b) = cx.range();
			let n = (b - a + 1).max(1) as f64;
			let frames = if playing { (0..5).map(|i| a as f64 + (t + i as f64 - a as f64).rem_euclid(n)).collect() } else { vec![t] };
			d.want = Some(Arc::new(Want { doc: cx.s.doc.clone(), base: seq::play::base(&cx.s.path), kind, frames, step: if playing { 1.0 } else { 0.0 } }));
			if !d.up {
				let (desk, ctx) = (self.desk.clone(), cx.ctx.clone());
				d.up = std::thread::Builder::new().name("preview".into()).spawn(move || work(desk, ctx)).is_ok();
			}
			self.desk.1.notify_one();
		}
		drop(d);
		if let Some(m) = got {
			self.take(cx, m);
		}
	}
	fn take(&mut self, cx: &Cx, m: Made) {
		self.have = Some((m.kind, m.frame));
		self.problems = m.problems;
		self.ms = m.ms;
		if self.scope > 0 {
			self.scopes.look(&cx.ctx, self.scope, &m.image);
		}
		let o = TextureOptions { magnification: egui::TextureFilter::Nearest, minification: egui::TextureFilter::Linear, mipmap_mode: None, ..Default::default() };
		match &mut self.tex {
			Some(t) => t.set(m.image, o),
			None => self.tex = Some(cx.ctx.load_texture("preview", m.image, o)),
		}
	}
	/// Selected strips with a picture at the playhead.
	fn lines(&self, cx: &Cx) -> Vec<(String, Outline)> {
		let (t, base) = (cx.time(), seq::play::base(&cx.s.path));
		let s = cx.s.doc.active_scene();
		s.strips.iter().filter(|x| x.selected && !x.mute && x.meta == s.open_meta && t >= x.start && t < x.end()).filter_map(|x| Some((x.name.clone(), seq::outline(&cx.s.doc, &x.name, t, base.as_deref())?))).collect()
	}
	/// The topmost strip at a place of the picture.
	fn under(&self, cx: &Cx, p: DVec2) -> Option<String> {
		let (t, base) = (cx.time(), seq::play::base(&cx.s.path));
		let s = cx.s.doc.active_scene();
		let mut l: Vec<_> = s.strips.iter().filter(|x| !x.mute && x.meta == s.open_meta && t >= x.start && t < x.end() && !matches!(x.kind.as_str(), "sound" | "adjustment")).collect();
		l.sort_by_key(|x| -x.channel);
		l.into_iter().find(|x| seq::outline(&cx.s.doc, &x.name, t, base.as_deref()).is_some_and(|o| inside(&o, p))).map(|x| x.name.clone())
	}
	fn begin(&mut self, cx: &mut Cx, how: How, at: Pos2, p: DVec2, hold: bool) {
		let l = self.lines(cx);
		let act = cx.s.doc.active_scene().active_strip.clone();
		let Some(line) = l.iter().find(|x| x.0 == act).or(l.first()).map(|x| x.1) else {
			return cx.say(tr("Select a strip with a picture at the playhead"));
		};
		cx.commit();
		cx.play(false, false);
		let before = cx.s.snapshot();
		let used: &[&str] = match how {
			How::Move => &["position"],
			How::Scale | How::Stretch(_) => &["scale"],
			How::Turn => &["rotation"],
			How::Crop(_) => &["crop"],
		};
		let auto = cx.s.doc.active_scene().tools.auto_keyframe;
		let shown = cx.placed();
		let mut keyed = Vec::new();
		for (n, _) in &l {
			for k in used {
				let q = format!("scene/strips/{}/{k}", seg(n));
				let moves = matches!(cx.curve_of(&q), Some(Motion::Animated | Motion::Keyed));
				if moves && let Ok(v) = shown.doc.get_value(&q) {
					let _ = cx.s.doc.set_value(&q, &v);
				}
				if moves || auto {
					keyed.push(q);
				}
			}
		}
		let base = cx.s.snapshot();
		self.grab = Some(Grab { how, before, base, steps: cx.s.history().0.len(), from: p, now: p, raw: at, line, names: l.into_iter().map(|x| x.0).collect(), keyed, hold, typed: String::new(), axis: None, params: Json::Null, stuck: [None; 2] });
	}
	/// Parameters for the command, from where the pointer is.
	fn wanted(&self, g: &mut Grab, full: DVec2, ctrl: bool) -> (&'static str, Json) {
		let n = |v: f64| json!((v * 1e6).round() / 1e6);
		let typed = r3d_anim::expr::eval(g.typed.trim_end_matches(['.', '/']), &|_| None).ok().filter(|_| !g.typed.is_empty() && g.typed != "-");
		g.stuck = [None; 2];
		let d = g.now - g.from;
		let (a, b) = (g.from - g.line.pivot, g.now - g.line.pivot);
		let ratio = |x: f64, y: f64| if y.abs() < 1.0 { 1.0 + x / 100.0 } else { x / y };
		let round = |v: f64| if ctrl { (v * 10.0).round() / 10.0 } else { v };
		match g.how {
			How::Move => {
				let mut o = match (typed, g.axis) {
					(Some(v), Some(1)) => DVec2::new(0.0, -v),
					(Some(v), _) => DVec2::new(v, 0.0),
					_ => d,
				};
				if typed.is_none() {
					let c = g.line.corners;
					let (lo, hi) = c.iter().fold((c[0], c[0]), |(l, h), p| (l.min(*p), h.max(*p)));
					for k in 0..2 {
						if g.axis.is_some_and(|x| x != k) {
							o[k] = 0.0;
							continue;
						}
						// the frame and its middle attract edges and the middle of the picture
						let reach = 7.0 / self.canvas.zoom.max(1e-6) as f64;
						let to = [0.0, full[k] * 0.5, full[k]];
						let best = [lo[k], (lo[k] + hi[k]) * 0.5, hi[k]].into_iter().flat_map(|e| to.map(|t| (t - e, t))).filter(|x| (x.0 - o[k]).abs() < reach).min_by(|x, y| (x.0 - o[k]).abs().total_cmp(&(y.0 - o[k]).abs()));
						if let Some(x) = best.filter(|_| !ctrl) {
							(o[k], g.stuck[k]) = (x.0, Some(x.1));
						} else {
							o[k] = o[k].round();
						}
					}
				}
				("strip.transform", json!({ "strips": g.names, "offset": [n(o.x), n(-o.y)] }))
			}
			How::Scale => {
				let k = typed.unwrap_or_else(|| round(ratio(b.length() * if a.dot(b) < 0.0 { -1.0 } else { 1.0 }, a.length())));
				let k = match g.axis { Some(0) => [k, 1.0], Some(_) => [1.0, k], None => [k, k] };
				("strip.transform", json!({ "strips": g.names, "scale": [n(k[0]), n(k[1])] }))
			}
			How::Stretch(i) => {
				let axis = if i == 0 { g.line.at.matrix2.x_axis } else { g.line.at.matrix2.y_axis }.normalize_or_zero();
				let k = typed.unwrap_or_else(|| round(ratio(b.dot(axis), a.dot(axis))));
				("strip.transform", json!({ "strips": g.names, "scale": if i == 0 { [n(k), n(1.0)] } else { [n(1.0), n(k)] } }))
			}
			How::Turn => {
				let v = typed.map(f64::to_radians).unwrap_or_else(|| {
					let v = a.angle_to(b);
					// the picture counts downwards, angles upwards
					-if ctrl { (v.to_degrees() / 15.0).round().mul_add(15.0, 0.0).to_radians() } else { v }
				});
				("strip.transform", json!({ "strips": g.names, "angle": n(v) }))
			}
			How::Crop(i) => {
				let m = DAffine2 { translation: DVec2::ZERO, ..g.line.at };
				let q = if m.matrix2.determinant().abs() < 1e-12 { DVec2::ZERO } else { m.inverse().transform_point2(d) };
				let v = typed.unwrap_or([q.x, -q.x, -q.y, q.y][i]).round();
				let mut by = [0.0; 4];
				by[i] = v;
				("strip.crop", json!({ "strips": g.names, "by": by }))
			}
		}
	}
	/// One frame of the tool. True while it goes on.
	fn moving(&mut self, cx: &mut Cx, ui: &Ui, full: DVec2, pic: Rect) -> bool {
		let Some(mut g) = self.grab.take() else { return false };
		let (pos, shift, ctrl, click, right, up) = ui.input(|i| (i.pointer.latest_pos(), i.modifiers.shift, i.modifiers.command, i.pointer.primary_pressed(), i.pointer.secondary_pressed(), i.pointer.primary_released()));
		if let Some(p) = pos {
			g.now += v2(p - g.raw) / self.canvas.zoom as f64 * if shift { 0.1 } else { 1.0 };
			g.raw = p;
		}
		let (mut done, mut stop) = ((click && !g.hold) || (up && g.hold), right);
		for p in std::mem::take(&mut cx.presses) {
			match p.key {
				Key::Escape => stop = true,
				Key::Enter | Key::Space => done = true,
				Key::X => g.axis = if g.axis == Some(0) { None } else { Some(0) },
				Key::Y => g.axis = if g.axis == Some(1) { None } else { Some(1) },
				Key::Backspace => _ = g.typed.pop(),
				Key::Minus => if let Some(r) = g.typed.strip_prefix('-') { g.typed = r.into() } else { g.typed.insert(0, '-') },
				Key::Period | Key::Comma => g.typed.push('.'),
				Key::Slash => g.typed.push('/'),
				k => g.typed.extend(k.name().chars().filter(|c| c.is_ascii_digit() && k.name().len() == 1)),
			}
		}
		cx.held = None;
		if stop {
			cx.muted = right;
			cx.s.restore(g.before);
			return true;
		}
		let (id, params) = self.wanted(&mut g, full, ctrl);
		let run = |cx: &mut Cx, from: &(Document, Mode)| {
			cx.s.restore(from.clone());
			let r = cx.s.quiet(id, params.clone()).and_then(|_| if g.keyed.is_empty() { Ok(Json::Null) } else { cx.s.quiet("anim.insert_key", json!({ "paths": g.keyed, "frame": cx.time() })) });
			if let Err(e) = r {
				cx.fail(format!("{e:#}"));
			}
		};
		if done {
			let label = tr(match g.how { How::Move => "Move Strips", How::Scale | How::Stretch(_) => "Scale Strips", How::Turn => "Turn Strips", How::Crop(_) => "Crop Strips" });
			if g.now == g.from && g.typed.is_empty() {
				cx.s.restore(g.before);
			} else if g.keyed.is_empty() {
				cx.s.restore(g.before.clone());
				if cx.run(id, params.clone()).is_some() {
					cx.last = Some(LastOp { id, params, steps: g.steps, before: g.before, stamp: cx.s.doc.stamp() });
				}
			} else {
				run(cx, &g.base);
				cx.s.commit(label, g.before);
			}
			return true;
		}
		if g.params != params {
			run(cx, &g.base);
			g.params = params;
		}
		let p = &g.params;
		let show = match g.how {
			How::Move => format!("X {}  Y {}", p["offset"][0], p["offset"][1]),
			How::Scale | How::Stretch(_) => format!("X {}  Y {}", p["scale"][0], p["scale"][1]),
			How::Turn => format!("{:.1}°", p["angle"].as_f64().unwrap_or(0.0).to_degrees()),
			How::Crop(i) => format!("{}", p["by"][i]),
		};
		let typed = if g.typed.is_empty() { String::new() } else { format!("   [{}]", g.typed) };
		cx.hint = format!("{show}{typed}      {}", tr("X Y: axis, Shift: precise, Ctrl: other steps, numbers, Enter: confirm, Esc: cancel"));
		let q = ui.painter_at(pic.expand(2000.0).intersect(ui.clip_rect()));
		for (k, s) in g.stuck.iter().enumerate() {
			let Some(s) = s else { continue };
			let line = Stroke::new(1.0, Color32::from_rgb(120, 220, 240));
			let at = |v: f64, o: f32| o + v as f32 * self.canvas.zoom;
			if k == 0 { q.vline(at(*s, pic.left()), pic.y_range(), line) } else { q.hline(pic.x_range(), at(*s, pic.top()), line) };
		}
		cx.held = Some(Held { alive: true, before: g.before.clone() });
		self.grab = Some(g);
		ui.ctx().request_repaint();
		true
	}
	/// The frame round what is selected, with its handles. Returns what lies under the pointer.
	fn handles(&self, cx: &mut Cx, p: &egui::Painter, pic: Rect, at: Option<Pos2>) -> Option<How> {
		let to = |v: DVec2| pic.min + Vec2::new(v.x as f32, v.y as f32) * self.canvas.zoom;
		let l = self.lines(cx);
		let act = cx.s.doc.active_scene().active_strip.clone();
		let mut hit = None;
		for (n, o) in &l {
			let c = o.corners.map(to);
			let main = *n == act || l.len() == 1;
			p.add(Shape::closed_line(c.to_vec(), Stroke::new(3.0, Color32::from_black_alpha(90))));
			p.add(Shape::closed_line(c.to_vec(), Stroke::new(1.3, if self.crop { Color32::from_rgb(120, 220, 140) } else if main { theme::ACTIVE } else { theme::SELECT })));
			if !main {
				continue;
			}
			let near = |q: Pos2| at.is_some_and(|a| a.distance(q) < 9.0);
			if at.is_some_and(|a| inside(o, v2(a - pic.min) / self.canvas.zoom as f64)) {
				hit = Some(How::Move);
			}
			let mid = |i: usize| c[i] + (c[(i + 1) % 4] - c[i]) * 0.5;
			let dot = |q: Pos2, hot: bool| {
				p.rect(Rect::from_center_size(q, Vec2::splat(if hot { 9.0 } else { 7.0 })), 1.5, if hot { theme::ACTIVE } else { Color32::WHITE }, Stroke::new(1.0, Color32::BLACK), StrokeKind::Outside);
			};
			// sides: top, right, bottom, left
			for (i, how) in [(0, 3), (1, 1), (2, 2), (3, 0)] {
				let q = mid(i);
				if near(q) {
					hit = Some(if self.crop { How::Crop(how) } else { How::Stretch(if i % 2 == 0 { 1 } else { 0 }) });
				}
				dot(q, near(q));
				cx.spot(&format!("preview {}", ["top", "right", "bottom", "left"][i]), Rect::from_center_size(q, Vec2::splat(8.0)));
			}
			if self.crop {
				continue;
			}
			for (i, q) in c.into_iter().enumerate() {
				if near(q) {
					hit = Some(How::Scale);
				}
				dot(q, near(q));
				cx.spot(&format!("preview corner {i}"), Rect::from_center_size(q, Vec2::splat(8.0)));
			}
			// above the upper side
			let up = (mid(0) - mid(2)).normalized();
			let up = if up.is_finite() { up } else { Vec2::new(0.0, -1.0) };
			let q = mid(0) + up * 24.0;
			p.line_segment([mid(0), q], Stroke::new(1.0, theme::ACTIVE));
			p.circle(q, if near(q) { 5.5 } else { 4.5 }, if near(q) { theme::ACTIVE } else { Color32::WHITE }, Stroke::new(1.0, Color32::BLACK));
			cx.spot("preview turn", Rect::from_center_size(q, Vec2::splat(8.0)));
			if near(q) {
				hit = Some(How::Turn);
			}
			let c = to(o.pivot);
			p.circle_stroke(c, 3.5, Stroke::new(1.2, theme::ACTIVE));
		}
		hit
	}
	fn keys(&mut self, cx: &mut Cx, at: Pos2, p: DVec2) {
		for (k, how) in [("G", How::Move), ("S", How::Scale), ("R", How::Turn)] {
			if cx.press(k) {
				return self.begin(cx, how, at, p, false);
			}
		}
		if cx.press("C") {
			self.crop = !self.crop;
		}
		if cx.press("Shift+A") {
			cx.popup = Some(("Sequencer/Add".into(), at));
		}
		if cx.press("1") || cx.press("Numpad1") {
			self.canvas = Canvas { zoom: 1.0 / cx.ctx.pixels_per_point(), shift: Vec2::ZERO, fit: false };
		}
		if cx.s.doc.active_scene().strips.is_empty() {
			return;
		}
		for (k, id, v) in [
			("Alt+G", "strip.set", json!({ "values": { "position": [0, 0] } })),
			("Alt+S", "strip.set", json!({ "values": { "scale": [1, 1] } })),
			("Alt+R", "strip.set", json!({ "values": { "rotation": 0 } })),
			("A", "strip.select_all", json!({})),
			("Alt+A", "strip.select_all", json!({ "action": "deselect" })),
			("H", "strip.mute", json!({})),
			("X", "strip.delete", json!({})),
			("Del", "strip.delete", json!({})),
		] {
			if cx.press(k) {
				cx.run(id, v);
			}
		}
		if cx.press("I") {
			let l: Vec<String> = self.lines(cx).iter().flat_map(|l| ["position", "scale", "rotation"].map(|k| format!("scene/strips/{}/{k}", seg(&l.0)))).collect();
			if !l.is_empty() {
				let f = cx.time();
				cx.run("anim.insert_key", json!({ "paths": l, "frame": f }));
			}
		}
	}
	fn head(&mut self, cx: &mut Cx, ui: &mut Ui) {
		header(ui, |ui| {
			if crate::widgets::icon_button(ui, icon::CORNERS_OUT, false).on_hover_text(tr("Fit (Home)")).clicked() {
				self.canvas.fit = true;
			}
			if ui.button("1:1").on_hover_text(tr("Pixel for pixel (1)")).clicked() {
				self.canvas = Canvas { zoom: 1.0 / ui.ctx().pixels_per_point(), shift: Vec2::ZERO, fit: false };
			}
			let o: Vec<(String, String)> = [("1", "Sharp"), ("2", "Half"), ("4", "Quarter")].map(|(a, b)| (a.to_string(), b.to_string())).to_vec();
			let (r, n) = props::choice(ui, "coarse", &self.coarse.to_string(), &o, 76.0);
			r.on_hover_text(tr("How finely the preview is made. The finished film does not change"));
			if let Some(n) = n.and_then(|n| n.parse().ok()) {
				self.coarse = n;
			}
			toggle(ui, &mut self.draft, icon::LIGHTNING, "Work with the small copies of films, where there are some");
			ui.separator();
			toggle(ui, &mut self.frames, icon::BOUNDING_BOX, "Frame for moving, scaling and turning (G, S, R)");
			toggle(ui, &mut self.crop, icon::CROP, "The handles crop (C)");
			toggle(ui, &mut self.safe, icon::FRAME_CORNERS, "Safe areas for titles and action");
			let o: Vec<(String, String)> = [("0", "No Scope"), ("1", "Histogram"), ("2", "Waveform"), ("3", "Vectorscope")].map(|(a, b)| (a.to_string(), b.to_string())).to_vec();
			if let Some(n) = props::choice(ui, "scope", &self.scope.to_string(), &o, 96.0).1.and_then(|n| n.parse().ok()) {
				(self.scope, self.have) = (n, None);
			}
			if crate::widgets::icon_button(ui, icon::FLOPPY_DISK, false).on_hover_text(tr("Save this picture")).clicked() {
				let reg = cx.s.reg.clone();
				if let Some(Some(mut p)) = reg.get("strip.picture").and_then(|c| menus::file_params(cx, c)) {
					p["frame"] = json!(cx.time());
					if cx.run("strip.picture", p).is_some() {
						cx.say(tr("Saved"));
					}
				}
			}
			if !self.problems.is_empty() {
				ui.colored_label(theme::ERROR, format!("{} {}", icon::WARNING, self.problems.len())).on_hover_text(messages(&self.problems));
			}
			if cx.playing() {
				ui.label(egui::RichText::new(format!("{:.0} ms", self.ms)).color(theme::DIM));
			}
		});
	}
}
fn inside(o: &Outline, p: DVec2) -> bool {
	let c = o.corners;
	let s = [0, 1, 2, 3].map(|i| (c[(i + 1) % 4] - c[i]).perp_dot(p - c[i]));
	s.iter().all(|v| *v >= 0.0) || s.iter().all(|v| *v <= 0.0)
}

impl Editor for Preview {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		self.head(cx, ui);
		let all = ui.available_rect_before_wrap();
		if all.width() < 40.0 || all.height() < 40.0 {
			return;
		}
		let rect = Rect::from_min_max(all.min, Pos2::new(all.right(), all.bottom() - crate::widgets::FOOT));
		let bar = Rect::from_min_max(rect.left_bottom(), all.max);
		crate::widgets::foot(ui, bar, |ui| timeline::transport(cx, ui));
		let resp = ui.interact(rect, ui.scope_id().with("preview"), Sense::click_and_drag());
		let p = ui.painter_at(rect);
		p.rect_filled(rect, 0.0, theme::WELL);
		let sc = cx.s.doc.active_scene();
		let (w, h) = seq::size_of(sc);
		if sc.strips.is_empty() {
			self.have = None;
			hint(&p, rect, tr("The edit is empty. Drop films, pictures and sounds into the video timeline"));
			return;
		}
		let size = Vec2::new(w as f32, h as f32);
		if self.grab.is_none() {
			self.canvas.navigate(cx, ui, &resp, rect, size, false);
			if self.canvas.fit {
				self.canvas.zoom = (rect.width() / size.x).min(rect.height() / size.y) * 0.96;
			}
		}
		let pic = self.canvas.rect(rect, size);
		let at = ui.input(|i| i.pointer.latest_pos());
		let zoom = self.canvas.zoom as f64;
		let place = |q: Pos2| v2(q - pic.min) / zoom;
		let busy = self.moving(cx, ui, DVec2::new(w as f64, h as f64), pic);
		let free = !busy && !cx.busy() && cx.choices.is_none() && !ui.text_edit_focused();
		if free && resp.contains_pointer() {
			let a = at.unwrap_or(rect.center());
			let q = place(a);
			self.keys(cx, a, q);
		}
		// ---- the picture, in steps, so that zooming does not make everything anew all the time
		let k = ((self.canvas.zoom * ui.ctx().pixels_per_point()).min(1.0) / self.coarse.max(1) as f32 * 16.0).ceil() / 16.0;
		let k = k.clamp(0.0625, 1.0);
		self.update(cx, (((w as f32 * k).round() as usize).max(16), ((h as f32 * k).round() as usize).max(16)));
		if let Some(t) = &self.tex {
			p.image(t.id(), pic, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
		}
		p.rect_stroke(pic, 0.0, Stroke::new(1.0, theme::EDGE), StrokeKind::Outside);
		if self.safe {
			// EBU R 95: action 3.5 %, titles 5 % from the edge
			for (m, c) in [(0.035, 120), (0.05, 170)] {
				p.rect_stroke(pic.shrink2(pic.size() * m), 0.0, Stroke::new(1.0, Color32::from_white_alpha(c)), StrokeKind::Inside);
			}
			let c = pic.center();
			p.line_segment([c - Vec2::new(10.0, 0.0), c + Vec2::new(10.0, 0.0)], Stroke::new(1.0, Color32::from_white_alpha(150)));
			p.line_segment([c - Vec2::new(0.0, 10.0), c + Vec2::new(0.0, 10.0)], Stroke::new(1.0, Color32::from_white_alpha(150)));
		}
		// ---- handles and the mouse
		let hot = if self.frames && !cx.playing() { self.handles(cx, &p, pic, at.filter(|a| free && resp.contains_pointer() && rect.contains(*a))) } else { None };
		match hot {
			Some(How::Move) => ui.ctx().set_cursor_icon(CursorIcon::Move),
			Some(How::Scale) => ui.ctx().set_cursor_icon(CursorIcon::ResizeNwSe),
			Some(How::Turn) => ui.ctx().set_cursor_icon(CursorIcon::Alias),
			Some(How::Stretch(0) | How::Crop(0 | 1)) => ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal),
			Some(_) => ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical),
			None => {}
		}
		if free && !cx.busy() {
			let start = ui.input(|i| i.pointer.press_origin()).or(at).unwrap_or(rect.center());
			if resp.drag_started_by(PointerButton::Primary) && self.frames {
				let hit = self.handles(cx, &ui.painter_at(Rect::NOTHING), pic, Some(start));
				if hit.is_none_or(|h| h == How::Move) {
					// the one under the pointer comes along, selected or not
					let n = self.under(cx, place(start));
					let on = hit.is_some();
					if let Some(n) = n.filter(|_| !on) {
						cx.run("strip.select", json!({ "strips": [n] }));
						self.begin(cx, How::Move, start, place(start), true);
					} else if on {
						self.begin(cx, How::Move, start, place(start), true);
					}
				} else if let Some(h) = hit {
					self.begin(cx, h, start, place(start), true);
				}
			} else if resp.clicked() {
				let how = if ui.input(|i| i.modifiers.shift) { "toggle" } else { "set" };
				match self.under(cx, place(start)) {
					Some(n) => _ = cx.run("strip.select", json!({ "strips": [n], "how": how, "linked": true })),
					None if how == "set" => _ = cx.run("strip.select", json!({ "strips": [] })),
					None => {}
				}
			}
			if !cx.muted {
				resp.right_menu(|ui| menus::scroll(ui, |ui| menus::menu(cx, ui, "Sequencer/Strip")));
			}
		}
		// ---- words
		let t = cx.time();
		let fps = cx.s.doc.active_scene().fps.max(0.01);
		let small = if self.draft && media::making().is_some() { "" } else { "   " };
		let t = format!("{w} x {h}   {:.0} %{small}{} {}   {}", self.canvas.zoom * ui.ctx().pixels_per_point() * 100.0, tr("Frame"), props::number(t), timeline::clock((t - cx.range().0 as f64).max(0.0) / fps));
		let q = rect.left_bottom() + Vec2::new(8.0, -6.0);
		p.text(q + Vec2::splat(1.0), Align2::LEFT_BOTTOM, &t, FontId::proportional(11.5), Color32::from_black_alpha(200));
		p.text(q, Align2::LEFT_BOTTOM, t, FontId::proportional(11.5), theme::TEXT);
		for (i, e) in self.problems.iter().take(3).enumerate() {
			p.text(rect.center_top() + Vec2::new(0.0, 10.0 + i as f32 * 15.0), Align2::CENTER_TOP, format!("{} {}", icon::WARNING, message(e)), FontId::proportional(11.5), theme::ERROR);
		}
		if cx.playing() && cx.prefs.sound && !cx.patient {
			let l = seq::play::level();
			for (i, v) in l.into_iter().enumerate() {
				// from -48 decibels up
				let k = (1.0 + 20.0 * v.max(1e-6).log10() / 48.0).clamp(0.0, 1.0);
				let r = Rect::from_min_size(Pos2::new(rect.right() - 16.0 + i as f32 * 6.0, rect.top() + 8.0), Vec2::new(4.0, rect.height() - 16.0));
				p.rect_filled(r, 1.0, Color32::from_black_alpha(140));
				let c = if v >= 1.0 { theme::ERROR } else if k > 0.875 { theme::ACTIVE } else { Color32::from_rgb(96, 190, 110) };
				p.rect_filled(Rect::from_min_max(Pos2::new(r.left(), r.bottom() - r.height() * k), r.max), 1.0, c);
			}
		}
		if self.scope > 0 {
			self.scopes.draw(&p, Rect::from_min_size(rect.right_top() + Vec2::new(-278.0, 10.0), Vec2::new(256.0, if self.scope == 3 { 256.0 } else { 140.0 })));
		}
		if cx.last.as_ref().is_some_and(|l| matches!(l.id, "strip.transform" | "strip.crop")) && !cx.busy() {
			menus::adjust(cx, ui, Rect::from_min_max(rect.min, rect.max - Vec2::new(0.0, 20.0)));
		}
	}
	fn save(&self) -> Json {
		json!({ "draft": self.draft, "coarse": self.coarse, "safe": self.safe, "frames": self.frames, "scope": self.scope })
	}
	fn load(&mut self, j: &Json) {
		for (k, v) in [("draft", &mut self.draft), ("safe", &mut self.safe), ("frames", &mut self.frames)] {
			*v = j[k].as_bool().unwrap_or(*v);
		}
		self.coarse = j["coarse"].as_u64().unwrap_or(1).clamp(1, 8) as u8;
		self.scope = j["scope"].as_u64().unwrap_or(0).min(3) as u8;
	}
}

/// How the colours of the picture are spread, for grading.
#[derive(Default)]
struct Scopes {
	tex: Option<TextureHandle>,
}
impl Scopes {
	fn look(&mut self, ctx: &egui::Context, kind: u8, i: &ColorImage) {
		let (w, h) = (256usize, if kind == 3 { 256usize } else { 140 });
		let mut sum = vec![[0u32; 3]; w * h];
		// every so manyth pixel is enough
		let (iw, ih) = (i.width(), i.height());
		let n = ((iw * ih) as f32 / 120_000.0).sqrt().ceil().max(1.0) as usize;
		let mut seen = 0u32;
		let mut bars = [[0u32; 3]; 256];
		for y in (0..ih).step_by(n) {
			for x in (0..iw).step_by(n) {
				let c = i.pixels()[y * iw + x].to_array();
				seen += 1;
				match kind {
					1 => (0..3).for_each(|k| bars[c[k] as usize][k] += 1),
					// each column of the picture above its place
					2 => (0..3).for_each(|k| sum[(h - 1 - c[k] as usize * (h - 1) / 255) * w + x * w / iw][k] += 1),
					_ => {
						// Rec. 709 colour differences
						let [r, g, b] = [c[0], c[1], c[2]].map(|v| v as f32 / 255.0);
						let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
						let (u, v) = ((b - l) / 1.8556, (r - l) / 1.5748);
						let q = |v: f32| ((v + 0.5) * 255.0).clamp(0.0, 255.0) as usize;
						(0..3).for_each(|k| sum[(255 - q(v)) * w + q(u)][k] += c[k] as u32 / 4 + 40);
					}
				}
			}
		}
		let px = if kind == 1 {
			let most = (1..255).flat_map(|i| bars[i]).max().unwrap_or(1).max(1) as f32;
			(0..w * h).map(|i| { let (x, y) = (i % w, h - 1 - i / w); let on = |k: usize| if bars[x][k] as f32 / most * h as f32 > y as f32 { 200u8 } else { 24 }; Color32::from_rgb(on(0), on(1), on(2)) }).collect()
		} else {
			let k = if kind == 2 { 255.0 * 24.0 * w as f32 / seen.max(1) as f32 } else { 255.0 * 6.0 / (seen.max(1) as f32).sqrt() / 40.0 };
			sum.iter().map(|c| { let f = |v: u32| (24.0 + v as f32 * k).min(255.0) as u8; Color32::from_rgb(f(c[0]), f(c[1]), f(c[2])) }).collect()
		};
		let img = ColorImage::new([w, h], px);
		match &mut self.tex {
			Some(t) => t.set(img, TextureOptions::LINEAR),
			None => self.tex = Some(ctx.load_texture("scope", img, TextureOptions::LINEAR)),
		}
	}
	fn draw(&self, p: &egui::Painter, r: Rect) {
		let Some(t) = &self.tex else { return };
		p.image(t.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::from_white_alpha(235));
		p.rect_stroke(r, 0.0, Stroke::new(1.0, theme::FAINT), StrokeKind::Outside);
		if t.resolution()[1] == 256 {
			p.hline(r.x_range(), r.center().y, Stroke::new(1.0, Color32::from_white_alpha(40)));
			p.vline(r.center().x, r.y_range(), Stroke::new(1.0, Color32::from_white_alpha(40)));
			// where skin of every colour lies
			p.line_segment([r.center(), r.center() + Vec2::angled(-123f32.to_radians()) * 100.0], Stroke::new(1.0, Color32::from_rgb(200, 150, 110)));
		}
	}
}
