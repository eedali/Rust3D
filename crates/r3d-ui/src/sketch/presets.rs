//! Ready-made motion graphics with small pictures. The pictures are made by running each preset in a scene of its own
//! on another thread; under the pointer they move.
use super::paper::image;
use super::*;
use crate::i18n::tr;
use crate::theme;
use egui::{Align2, Color32, ColorImage, FontId, RichText, Sense, Stroke as Line, StrokeKind, TextureHandle, TextureOptions, Ui};
use parking_lot::Mutex;
use r3d_core::{Registry, Session};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

const SIZE: (usize, usize) = (212, 120);
/// pictures of a moving preset
const COUNT: usize = 20;

#[derive(Default, Clone)]
struct Shots {
	still: Option<Arc<ColorImage>>,
	moving: Vec<Arc<ColorImage>>,
}
static DONE: LazyLock<Mutex<BTreeMap<&'static str, Shots>>> = LazyLock::new(Default::default);
static STARTED: AtomicBool = AtomicBool::new(false);
static MOVING: AtomicBool = AtomicBool::new(false);

/// All presets: command, name, what it is.
fn all(reg: &Registry) -> Vec<(&'static str, &'static str, &'static str, String)> {
	reg.iter().filter(|c| c.id.starts_with("motion.")).map(|c| (c.id, c.label, c.doc, c.menu.to_string())).collect()
}
/// What a preset starts with, for those that are nothing without words or numbers. The panel of the last command
/// changes them.
fn sample(id: &str) -> Json {
	match id.strip_prefix("motion.").unwrap_or(id) {
		"bar_chart" => json!({ "values": [12, 30, 22, 41], "labels": ["A", "B", "C", "D"], "highlight": 3 }),
		"line_chart" => json!({ "values": [3, 5, 4, 9, 12, 17], "labels": ["A", "B", "C", "D", "E", "F"], "dots": true }),
		"pie_chart" => json!({ "values": [50, 30, 20], "labels": ["A", "B", "C"] }),
		"timeline" => json!({ "events": [{ "date": "1994", "text": tr("Beginning") }, { "date": "2010", "text": tr("Middle") }, { "date": "2026", "text": tr("Today") }] }),
		"stats" => json!({ "stats": [{ "value": 98, "label": "A" }, { "value": 42, "label": "B" }, { "value": 12, "label": "C" }] }),
		"versus" => json!({ "left": tr("Before"), "right": tr("After"), "left_value": 30, "right_value": 70 }),
		"list_reveal" => json!({ "items": [tr("First"), tr("Second"), tr("Third")] }),
		"key_press" => json!({ "keys": ["Ctrl", "S"] }),
		"counter" => json!({ "to": 100 }),
		"progress_ring" | "progress_bar" => json!({ "value": 72 }),
		_ => json!({}),
	}
}
/// A scene with nothing but the preset in it.
struct Stage {
	doc: Document,
	d: Id<Drawing>,
	o: Id<Object>,
	/// everything is to be seen
	shown: f64,
	/// middle and pixels per unit
	view: (Vec2, f32),
}
fn stage(reg: &Arc<Registry>, id: &str) -> Option<Stage> {
	let mut s = Session::new(reg.clone());
	s.run("drawing.add", json!({ "name": "Stage", "screen": true, "canvas": [1920, 1080] })).ok()?;
	let (o, d) = { let o = s.doc.active()?; (o, s.doc.objects.get(o)?.data_id::<Drawing>()?) };
	s.doc.drawings.get_mut(d)?.paper = glam::Vec4::new(0.022, 0.028, 0.04, 1.0);
	let mut r = s.run(id, sample(id));
	if r.is_err() {
		// some work on what is there
		let l = [json!({ "kind": "rectangle", "at": [-380, 0], "params": { "width": 520, "height": 380 }, "fill": "#e8743b", "color": "none" }), json!({ "kind": "star", "at": [380, 0], "params": { "radius": 260, "inner": 0.5 }, "fill": "#5899da", "color": "#ffffff", "line_width": 14 })];
		for p in l {
			s.run("shape.add", p).ok()?;
		}
		s.run("stroke.select", json!({ "how": "all" })).ok()?;
		r = s.run(id, sample(id));
	}
	let r = r.ok()?;
	// a transition covers everything in the middle and is best seen on its way
	let passing = matches!(id, "motion.transition" | "motion.burst" | "motion.click" | "motion.countdown");
	let shown = if passing { r["start"].as_f64().unwrap_or(1.0) + 6.0 } else { r["shown"].as_f64().unwrap_or_else(|| length(&s.doc)) + 1.0 };
	let whole = SIZE.1 as f32 / 1080.0;
	let now = r3d_eval::Evaluator::new().at(&s.doc, shown);
	let b = r3d_2d::paint::bounds(&Ctx { object: o, ..Ctx::new(&now, now.drawings.get(d)?, shown) });
	// small things from near
	let view = b.filter(|_| id != "motion.transition").map_or((Vec2::ZERO, whole), |(a, b)| {
		let (a, b) = (a.truncate(), b.truncate());
		let size = (b - a).max(Vec2::splat(1.0)) * if passing { 1.8 } else { 1.25 };
		((a + b) * 0.5, (SIZE.0 as f32 / size.x).min(SIZE.1 as f32 / size.y).clamp(whole, whole * 4.0))
	});
	let view = if view.1 < whole * 1.2 { (Vec2::ZERO, whole) } else { view };
	Some(Stage { doc: s.doc, d, o, shown, view })
}
impl Stage {
	fn shot(&self, e: &r3d_eval::Evaluator, t: f64) -> Arc<ColorImage> {
		let doc = e.at(&self.doc, t);
		let mut k = r3d_2d::Canvas::new(SIZE.0, SIZE.1, self.view.0, self.view.1);
		k.paper = true;
		Arc::new(image(&r3d_2d::paint_drawing(&doc, self.d, self.o, t, &k)))
	}
}
/// Last frame at which something is keyed.
fn length(doc: &Document) -> f64 {
	doc.actions.iter().flat_map(|a| &a.1.curves).flat_map(|c| &c.keys).fold(0.0, |a: f64, k| a.max(k.frame)).clamp(1.0, 400.0)
}
fn begin(ctx: &egui::Context, reg: Arc<Registry>) {
	if STARTED.swap(true, Ordering::Relaxed) {
		return;
	}
	let ctx = ctx.clone();
	std::thread::spawn(move || {
		for (id, ..) in all(&reg) {
			let still = stage(&reg, id).map(|s| s.shot(&r3d_eval::Evaluator::new(), s.shown));
			DONE.lock().entry(id).or_default().still = still;
			ctx.request_repaint();
		}
	});
}
fn animate(ctx: &egui::Context, reg: Arc<Registry>, id: &'static str) {
	if MOVING.swap(true, Ordering::Relaxed) {
		return;
	}
	let ctx = ctx.clone();
	std::thread::spawn(move || {
		if let Some(s) = stage(&reg, id) {
			let e = r3d_eval::Evaluator::new();
			let end = length(&s.doc).max(s.shown);
			let l = (0..COUNT).map(|i| s.shot(&e, (end * i as f64 / (COUNT - 1) as f64).round())).collect();
			DONE.lock().entry(id).or_default().moving = l;
		}
		MOVING.store(false, Ordering::Relaxed);
		ctx.request_repaint();
	});
}
/// Pictures are ready: for tests and for pictures of the interface.
fn ready(reg: &Registry) -> bool {
	DONE.lock().len() >= all(reg).len()
}
/// How many presets were tried, and those that could not be shown.
pub fn tried() -> (usize, Vec<&'static str>) {
	let d = DONE.lock();
	(d.len(), d.iter().filter(|s| s.1.still.is_none()).map(|s| *s.0).collect())
}

pub fn panel(cx: &mut Cx, ui: &mut Ui) {
	begin(ui.ctx(), cx.s.reg.clone());
	if cx.patient {
		let t = std::time::Instant::now();
		while !ready(&cx.s.reg) && t.elapsed().as_secs() < 20 {
			std::thread::sleep(std::time::Duration::from_millis(5));
		}
	}
	let l = all(&cx.s.reg);
	let mut groups: Vec<&str> = l.iter().map(|x| x.3.as_str()).collect();
	groups.sort();
	groups.dedup();
	let mut run = None;
	for g in groups {
		ui.label(RichText::new(tr(g.rsplit('/').next().unwrap_or(g))).color(theme::DIM));
		let w = ((ui.available_width() - 4.0) * 0.5).floor();
		ui.horizontal_wrapped(|ui| {
			ui.spacing_mut().item_spacing = V2::splat(4.0);
			for (id, label, doc, _) in l.iter().filter(|x| x.3 == g) {
				let (r, resp) = ui.allocate_exact_size(V2::new(w, w * SIZE.1 as f32 / SIZE.0 as f32 + 15.0), Sense::click());
				if ui.is_rect_visible(r) {
					let pic = Rect::from_min_size(r.min, V2::new(w, r.height() - 15.0));
					card(cx, ui, id, pic, resp.hovered());
					let p = ui.painter();
					if resp.hovered() {
						p.rect_stroke(pic, 3.0, Line::new(1.5, theme::ACTIVE), StrokeKind::Inside);
					}
					p.with_clip_rect(r).text(Pos2::new(r.center().x, r.bottom() - 7.0), Align2::CENTER_CENTER, tr(label), FontId::proportional(11.0), theme::TEXT);
				}
				if resp.on_hover_text(tr(doc)).clicked() {
					run = Some(*id);
				}
			}
		});
	}
	if let Some(id) = run {
		cx.run(id, sample(id));
	}
}
fn card(cx: &Cx, ui: &Ui, id: &'static str, r: Rect, hot: bool) {
	let p = ui.painter();
	p.rect_filled(r, 3.0, Color32::from_rgb(38, 42, 50));
	let s = DONE.lock().get(id).cloned().unwrap_or_default();
	let now = ui.input(|i| i.time);
	let pic = if hot && !s.moving.is_empty() {
		ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
		// the end stands still for a moment
		let i = ((now * 14.0) as usize) % (COUNT + 8);
		Some((s.moving[i.min(COUNT - 1)].clone(), true))
	} else {
		if hot {
			animate(ui.ctx(), cx.s.reg.clone(), id);
		}
		s.still.map(|s| (s, false))
	};
	let Some((pic, moving)) = pic else { return };
	let key = egui::Id::unique(("motion picture", id, moving));
	let at = Arc::as_ptr(&pic) as usize;
	let t = match ui.data(|d| d.get_temp::<(usize, TextureHandle)>(key)) {
		Some((a, t)) if a == at => t,
		Some((_, mut t)) => {
			t.set(pic, TextureOptions::LINEAR);
			ui.data_mut(|d| d.insert_temp(key, (at, t.clone())));
			t
		}
		None => {
			let t = ui.ctx().load_texture(id, pic, TextureOptions::LINEAR);
			ui.data_mut(|d| d.insert_temp(key, (at, t.clone())));
			t
		}
	};
	p.image(t.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
}
