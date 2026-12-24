//! Titles and drawings as pictures, painted by the 2D part of the program at the size they are shown at.
use super::defs::Set;
use super::media::Cache;
use super::pic::Picture;
use super::tables::show;
use parking_lot::Mutex;
use r3d_core::glam::{Vec2, Vec3, Vec4};
use r3d_core::{Document, Drawing, DrawingFrame, DrawingLayer, Id, JoinStyle, Modifier, PropMap, Strip, Stroke, Value};
use rayon::prelude::*;
use rustc_hash::FxHasher;
use std::hash::{Hash, Hasher};
use std::sync::LazyLock;

/// A picture that is only a part of the frame: `at` = its upper left corner in pixels of the whole at this scale.
#[derive(Clone)]
pub struct Part {
	pub pic: Picture,
	pub at: (i64, i64),
}
static MADE: LazyLock<Mutex<Cache<u64, Part>>> = LazyLock::new(Default::default);

fn finish(p: r3d_2d::Picture) -> Picture {
	let px = p.px.into_par_iter().map(show).collect();
	Picture::floats(p.width, p.height, px)
}
/// `size` of the final picture; `k` = pixels to paint for one of its pixels.
pub fn title(doc: &Document, s: &Strip, time: f64, size: (f64, f64), k: f64) -> Option<Part> {
	let set = Set(s);
	let text = set.s("text");
	let fps = doc.active_scene().fps;
	let mut h = FxHasher::default();
	serde_json::to_string(&s.params).unwrap_or_default().hash(&mut h);
	(size.0.to_bits(), size.1.to_bits(), k.to_bits(), doc.fonts.stamp()).hash(&mut h);
	if text.contains('{') {
		(time.to_bits(), doc.stamp()).hash(&mut h);
	}
	let key = h.finish();
	if let Some(p) = MADE.lock().get(&key) {
		return Some(p);
	}
	let em = set.f("size").max(0.1);
	let mut p = PropMap::new();
	for n in ["text", "font", "size", "weight", "italic", "align", "leading", "tracking", "case", "reveal", "background", "background_color", "padding", "radius"] {
		p.insert(n.into(), set.v(n));
	}
	p.insert("valign".into(), Value::Str(set.s("anchor")));
	let wrap = set.f("wrap") * size.0;
	p.insert("box".into(), Vec2::new(wrap as f32, 0.0).into());
	let fill = set.v("color").vec4();
	let place = set.v("location").vec2();
	let location = Vec3::new(((place.x as f64 - 0.5) * size.0) as f32, ((place.y as f64 - 0.5) * size.1) as f32, 0.0);
	let base = Stroke { kind: "text".into(), name: "Text".into(), location, params: p.clone(), fill: true, fill_color: fill, stroke: false, ..Default::default() };
	let line = set.f("outline") as f32;
	let mut strokes = Vec::new();
	if line > 0.0 {
		let mut under = Stroke { stroke: true, stroke_color: set.v("outline_color").vec4(), width: line * 2.0, join: JoinStyle::Round, ..base.clone() };
		under.fill = false;
		strokes.push(under);
		// the panel belongs to the lowest one
		let mut top = base.clone();
		top.params.insert("background".into(), "none".into());
		strokes.push(top);
	} else {
		strokes.push(base);
	}
	let (dist, soft, turn) = (set.f("shadow"), set.f("shadow_blur"), set.f("shadow_angle"));
	let mut effects = Vec::new();
	if dist > 0.0 {
		let m = PropMap::from([("x".to_string(), (dist * turn.cos()).into()), ("y".into(), (dist * turn.sin()).into()), ("size".into(), soft.into()), ("color".into(), set.v("shadow_color"))]);
		effects.push(Modifier { name: "Shadow".into(), kind: "shadow".into(), params: m, ..Default::default() });
	}
	let (a, b) = r3d_2d::text::measure(doc, &p, time, fps);
	// what sticks out: line, shadow, panel, slanted letters
	let more = Vec2::splat((line as f64 + dist + soft * 3.0 + em * 0.4) as f32) + if set.s("background") == "none" { Vec2::ZERO } else { set.v("padding").vec2() * em as f32 };
	let (a, b) = (a + location.truncate() - more, b + location.truncate() + more);
	let px = |x: f64, y: f64| ((x + size.0 * 0.5) * k, (size.1 * 0.5 - y) * k);
	let ((x0, y1), (x1, y0)) = (px(a.x as f64, a.y as f64), px(b.x as f64, b.y as f64));
	// not much more than the frame can show, even when it is moved
	let (fw, fh) = (size.0 * k, size.1 * k);
	let (x0, x1) = (x0.max(-fw).floor(), x1.min(fw * 2.0).ceil());
	let (y0, y1) = (y0.max(-fh).floor(), y1.min(fh * 2.0).ceil());
	if x1 <= x0 || y1 <= y0 || text.trim().is_empty() {
		return None;
	}
	let layer = DrawingLayer { name: "Text".into(), frames: vec![DrawingFrame { frame: i32::MIN / 2, strokes: strokes.into(), ..Default::default() }], effects, ..Default::default() };
	let d = Drawing { name: "Title".into(), layers: vec![layer], active_layer: "Text".into(), screen_space: true, canvas: Vec2::new(size.0 as f32, size.1 as f32), ..Default::default() };
	let mut doc = doc.clone();
	let id = doc.add(d);
	let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
	let middle = Vec2::new(((x0 + x1) * 0.5 / k - size.0 * 0.5) as f32, (size.1 * 0.5 - (y0 + y1) * 0.5 / k) as f32);
	let c = r3d_2d::Canvas::new(w, h, middle, k as f32);
	let pic = finish(r3d_2d::paint_drawing(&doc, id, Id::NONE, time, &c));
	let part = Part { at: (x0 as i64, y0 as i64), pic };
	MADE.lock().put(key, part.clone(), part.pic.size_in_bytes(), 96 << 20);
	Some(part)
}
/// A drawing over the whole frame of `w` by `h` pixels.
pub fn drawing(doc: &Document, id: Id<Drawing>, time: f64, w: usize, h: usize, paper: bool) -> Option<Picture> {
	let d = doc.get(id)?;
	let mut key = FxHasher::default();
	(doc.drawings.slot(id)?.stamp, doc.actions.stamp(), doc.images.stamp(), doc.fonts.stamp(), time.to_bits(), w, h, paper).hash(&mut key);
	let key = key.finish();
	if let Some(p) = MADE.lock().get(&key) {
		return Some(p.pic);
	}
	let now = moved(doc, id, time);
	let doc = now.as_ref().unwrap_or(doc);
	let mut c = if d.screen_space {
		r3d_2d::Canvas::screen(d, w, h)
	} else {
		// drawings without a page: everything they begin with fills the frame
		let first = d.layers.iter().flat_map(|l| &l.frames).map(|f| f.frame).min().unwrap_or(0);
		r3d_2d::Canvas::fit(doc, id, first as f64, w, h)
	};
	c.paper = paper;
	let pic = finish(r3d_2d::paint_drawing(doc, id, Id::NONE, time, &c));
	MADE.lock().put(key, Part { at: (0, 0), pic: pic.clone() }, pic.size_in_bytes(), 96 << 20);
	Some(pic)
}
/// The document with the keys of the drawing at a time.
fn moved(doc: &Document, id: Id<Drawing>, time: f64) -> Option<Document> {
	static EVAL: LazyLock<r3d_eval::Evaluator> = LazyLock::new(r3d_eval::Evaluator::new);
	(!doc.get(id)?.anim.is_empty()).then(|| EVAL.at(doc, time))
}
/// A frame of colour, for paper and dips.
pub fn plain(c: Vec4) -> Vec4 {
	show((c.truncate() * c.w).extend(c.w))
}
