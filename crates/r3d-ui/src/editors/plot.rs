//! Curves as lines on the screen: as shapes while there are few, as a picture made on all cores when there are many.
use super::channels::Line;
use crate::flat::Plane;
use egui::{Color32, ColorImage, Pos2, Rect};
use r3d_anim::curve;
use r3d_core::{Document, FCurve, Interp, Keyframe, Shared};
use rayon::prelude::*;
use std::sync::{Arc, Mutex, OnceLock};

/// One curve to draw: how its values are brought to the height of the picture, and its colour.
#[derive(Clone, Copy, Debug)]
pub struct Item {
	pub line: Line,
	/// middle and half height; (0, 1) shows values as they are
	pub span: (f64, f64),
	pub color: Color32,
}
impl Item {
	pub fn value(&self, v: f64) -> f64 {
		(v - self.span.0) / self.span.1
	}
	pub fn at(&self, pl: &Plane, f: f64, v: f64) -> Pos2 {
		pl.at(self.line.time(f), self.value(v))
	}
}
/// Rough number of line pieces a curve needs between two places of the screen.
pub fn weight(c: &FCurve, l: &Line, pl: &Plane) -> usize {
	let r = pl.body;
	let (a, b) = (l.frame(pl.x.frame(r, r.left())), l.frame(pl.x.frame(r, r.right())));
	let (a, b) = (a.min(b), a.max(b));
	if c.modifiers.iter().any(|m| !m.mute) {
		return r.width() as usize / 3;
	}
	if let Some(s) = &c.samples {
		return s.grid.partition_point(|g| *g <= b) - s.grid.partition_point(|g| *g < a);
	}
	let n = c.keys.partition_point(|k| k.frame <= b) - c.keys.partition_point(|k| k.frame < a);
	(n * 6).min(r.width() as usize) + 8
}
/// Points of a curve between two places of the screen, from left to right.
pub fn points(c: &FCurve, it: &Item, pl: &Plane, x0: f32, x1: f32, out: &mut Vec<Pos2>) {
	let l = &it.line;
	let r = pl.body;
	let time = |x: f32| l.frame(pl.x.frame(r, x));
	let y = |v: f64| pl.y(it.value(v)).clamp(r.top() - 20000.0, r.bottom() + 20000.0);
	let x = |f: f64| pl.x.x(r, l.time(f));
	let plain = c.modifiers.iter().all(|m| m.mute);
	if !plain || l.slope < 0.0 {
		let n = ((x1 - x0) / 2.0).ceil().max(1.0) as usize;
		out.extend((0..=n).map(|i| x0 + (x1 - x0) * i as f32 / n as f32).map(|x| Pos2::new(x, y(curve::eval(c, time(x))))));
		return;
	}
	let (a, b) = (time(x0), time(x1));
	// many values on one pixel: its lowest and highest are enough
	let dense = |out: &mut Vec<Pos2>, n: usize, at: &dyn Fn(usize) -> (f64, f64)| {
		let (mut cell, mut lo, mut hi, mut last) = (i32::MIN, 0.0f32, 0.0f32, 0.0f32);
		for i in 0..n {
			let (f, v) = at(i);
			let (px, py) = (x(f), y(v));
			let q = px.floor() as i32;
			if q != cell {
				if cell != i32::MIN {
					let m = cell as f32 + 0.5;
					out.extend([Pos2::new(m, lo), Pos2::new(m, hi), Pos2::new(m, last)]);
				}
				(cell, lo, hi) = (q, py, py);
			}
			(lo, hi, last) = (lo.min(py), hi.max(py), py);
		}
		if cell != i32::MIN {
			let m = cell as f32 + 0.5;
			out.extend([Pos2::new(m, lo), Pos2::new(m, hi), Pos2::new(m, last)]);
		}
	};
	let wide = (x1 - x0) as usize;
	if let Some(s) = &c.samples {
		let (i, j) = (s.grid.partition_point(|g| *g < a), s.grid.partition_point(|g| *g <= b));
		out.push(Pos2::new(x0, y(curve::raw(c, a))));
		if j - i > wide * 2 {
			dense(out, j - i, &|k| (s.grid[i + k], s.values[i + k]));
		} else {
			out.extend((i..j).map(|k| Pos2::new(x(s.grid[k]), y(s.values[k]))));
		}
		out.push(Pos2::new(x1, y(curve::raw(c, b))));
		return;
	}
	let k: &[Keyframe] = &c.keys;
	if k.is_empty() {
		return;
	}
	let (i, j) = (k.partition_point(|k| k.frame < a), k.partition_point(|k| k.frame <= b));
	out.push(Pos2::new(x0, y(curve::raw(c, a))));
	if j - i > wide * 2 {
		dense(out, j - i, &|n| (k[i + n].frame, k[i + n].value));
		out.push(Pos2::new(x1, y(curve::raw(c, b))));
		return;
	}
	// from the key before the part to the one after it
	let mut from = x0;
	for n in i..=j {
		let to = if n < j { x(k[n].frame) } else { x1 };
		if let Some(p) = n.checked_sub(1).map(|p| &k[p]).filter(|_| n < k.len()) {
			match p.interp {
				Interp::Constant => out.push(Pos2::new(to, y(p.value))),
				Interp::Linear if c.space == r3d_core::CurveSpace::Linear => {}
				_ => {
					// flat pieces need no steps
					let (u, v) = (y(p.value), y(k[n].value));
					let still = p.value == k[n].value && (p.interp != Interp::Bezier || p.right_y == 0.0 && k[n].left_y == 0.0);
					let still = still && !matches!(p.interp, Interp::Elastic | Interp::Back | Interp::Bounce);
					let w = to - from;
					let steps = if still || (u - v).abs() < 0.3 && w < 8.0 { 1 } else { (w / 3.5).ceil().clamp(1.0, 400.0) as usize };
					out.extend((1..steps).map(|s| from + w * s as f32 / steps as f32).map(|q| Pos2::new(q, y(curve::raw(c, time(q))))));
				}
			}
		}
		if n < j {
			out.push(Pos2::new(to, y(k[n].value)));
			from = to;
		}
	}
	out.push(Pos2::new(x1, y(curve::raw(c, b))));
}
/// A picture of many curves, `scale` pixels for each point of the screen. Later ones lie over earlier ones.
pub fn raster(d: &Document, l: &[Item], pl: &Plane, scale: f32) -> ColorImage {
	let r = pl.body;
	let (w, h) = ((r.width() * scale).ceil().max(1.0) as usize, (r.height() * scale).ceil().max(1.0) as usize);
	const STRIP: usize = 48;
	let n = w.div_ceil(STRIP);
	let strips: Vec<Vec<Color32>> = (0..n)
		.into_par_iter()
		.map(|s| {
			let (a, b) = (s * STRIP, ((s + 1) * STRIP).min(w));
			let mut px = vec![Color32::TRANSPARENT; (b - a) * h];
			let mut pts: Vec<Pos2> = Vec::new();
			let (x0, x1) = (r.left() + a as f32 / scale, r.left() + b as f32 / scale);
			for it in l {
				let Some(c) = it.line.curve(d) else { continue };
				pts.clear();
				points(c, it, pl, x0, x1, &mut pts);
				for q in pts.windows(2) {
					stroke(&mut px, b - a, h, (q[0] - Pos2::new(x0, r.top())) * scale, (q[1] - Pos2::new(x0, r.top())) * scale, it.color);
				}
			}
			px
		})
		.collect();
	let mut out = vec![Color32::TRANSPARENT; w * h];
	out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
		for (s, px) in strips.iter().enumerate() {
			let a = s * STRIP;
			let k = STRIP.min(w - a);
			row[a..a + k].copy_from_slice(&px[y * k..(y + 1) * k]);
		}
	});
	ColorImage::new([w, h], out)
}
/// A soft line one pixel wide, column by column; `a` is left of `b`.
fn stroke(px: &mut [Color32], w: usize, h: usize, a: egui::Vec2, b: egui::Vec2, c: Color32) {
	let (x0, x1) = (a.x.max(0.0), b.x.min(w as f32));
	if x1 < x0 {
		return;
	}
	let slope = if b.x - a.x > 1e-4 { (b.y - a.y) / (b.x - a.x) } else { 0.0 };
	let upright = b.x - a.x <= 1e-4;
	for x in x0 as usize..=(x1.ceil() as usize).max(1) - 1 {
		if x >= w {
			break;
		}
		let (p, q) = ((x as f32).max(x0), ((x + 1) as f32).min(x1));
		if q <= p && !upright {
			continue;
		}
		let (mut u, mut v) = if upright { (a.y, b.y) } else { (a.y + (p - a.x) * slope, a.y + (q - a.x) * slope) };
		if u > v {
			(u, v) = (v, u);
		}
		// pieces shorter than a pixel cover their share of it
		let part = if upright { 1.0 } else { (q - p).max(if v - u > 1.0 { 1.0 } else { 0.0 }) };
		let (u, v) = (u - 0.5, v + 0.5);
		if v <= 0.0 || u >= h as f32 {
			continue;
		}
		for y in u.max(0.0) as usize..(v.ceil().min(h as f32)) as usize {
			let k = (v.min((y + 1) as f32) - u.max(y as f32)).clamp(0.0, 1.0) * part;
			if k > 0.004 {
				let i = y * w + x;
				px[i] = over(px[i], c, k);
			}
		}
	}
}
fn over(d: Color32, s: Color32, k: f32) -> Color32 {
	let a = (s.a() as f32 * k) as u32;
	let i = 255 - a;
	let f = |d: u8, s: u8| ((s as f32 * k) as u32 + d as u32 * i / 255).min(255) as u8;
	Color32::from_rgba_premultiplied(f(d.r(), s.r()), f(d.g(), s.g()), f(d.b(), s.b()), (a + d.a() as u32 * i / 255).min(255) as u8)
}
struct Made {
	seen: u64,
	view: Plane,
	image: ColorImage,
	/// keeps the lists alive, so that their addresses stay their own
	keep: Vec<Shared<Keyframe>>,
	took: f32,
}
fn make(d: &Document, l: &[Item], pl: &Plane, scale: f32, seen: u64) -> Made {
	let t = std::time::Instant::now();
	let image = raster(d, l, pl, scale);
	let keep = l.iter().filter_map(|i| i.line.curve(d)).map(|c| c.keys.clone()).collect();
	Made { seen, view: *pl, image, keep, took: t.elapsed().as_secs_f32() }
}
/// A picture of curves that is made anew only when one of them, or the view, has changed. When that takes long it
/// happens beside the interface, and the last picture is moved and stretched to where it belongs until then.
#[derive(Default)]
pub struct Layer {
	seen: u64,
	view: Option<Plane>,
	_keep: Vec<Shared<Keyframe>>,
	tex: Option<egui::TextureHandle>,
	/// seconds the last one took
	took: f32,
	job: Option<Arc<Mutex<Option<Made>>>>,
}
impl Layer {
	fn put(&mut self, ctx: &egui::Context, m: Made) {
		(self.seen, self.view, self._keep, self.took) = (m.seen, Some(m.view), m.keep, m.took);
		match &mut self.tex {
			Some(t) => t.set(m.image, egui::TextureOptions::NEAREST),
			None => self.tex = Some(ctx.load_texture("curves", m.image, egui::TextureOptions::NEAREST)),
		}
	}
	pub fn draw(&mut self, d: &Document, p: &egui::Painter, l: &[Item], pl: &Plane) {
		use std::hash::{Hash, Hasher};
		let mut h = rustc_hash::FxHasher::default();
		let scale = p.ctx().pixels_per_point();
		(pl.x.left.to_bits(), pl.x.px.to_bits(), pl.top.to_bits(), pl.py.to_bits(), scale.to_bits(), l.len()).hash(&mut h);
		[pl.body.left(), pl.body.top(), pl.body.right(), pl.body.bottom()].map(f32::to_bits).hash(&mut h);
		for i in l {
			let Some(c) = i.line.curve(d) else { continue };
			(c.keys.addr(), c.extrapolation as u8, c.space as u8, c.modifiers.len(), i.color.to_array(), i.span.0.to_bits(), i.span.1.to_bits(), i.line.shift.to_bits()).hash(&mut h);
			if !c.modifiers.is_empty() || c.samples.is_some() {
				// rare, and seldom many
				d.stamp().hash(&mut h);
			}
		}
		let want = h.finish();
		let done = self.job.as_ref().and_then(|j| j.lock().unwrap().take());
		if let Some(m) = done {
			self.job = None;
			self.put(p.ctx(), m);
		}
		if (self.seen != want || self.tex.is_none()) && self.job.is_none() {
			if self.tex.is_none() || self.took < 0.012 {
				self.put(p.ctx(), make(d, l, pl, scale, want));
			} else {
				// threads of its own: the interface must not wait in line behind it
				static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
				let pool = POOL.get_or_init(|| rayon::ThreadPoolBuilder::new().num_threads(rayon::current_num_threads().div_ceil(2)).build().expect("threads"));
				let job = Arc::new(Mutex::new(None));
				self.job = Some(job.clone());
				let (d, l, pl, ctx) = (d.clone(), l.to_vec(), *pl, p.ctx().clone());
				pool.spawn(move || {
					let m = make(&d, &l, &pl, scale, want);
					*job.lock().unwrap() = Some(m);
					ctx.request_repaint();
				});
			}
		}
		let (Some(t), Some(v)) = (&self.tex, &self.view) else { return };
		// where the corners of the picture are now
		let end = v.body.min + t.resolution_vec2() / scale;
		let at = |q: Pos2| pl.at(v.frame(q), v.value(q));
		p.image(t.id(), Rect::from_min_max(at(v.body.min), at(end)), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
	}
	/// Nothing to draw: give the memory back.
	pub fn clear(&mut self) {
		if self.tex.is_some() {
			*self = Layer::default();
		}
	}
}
