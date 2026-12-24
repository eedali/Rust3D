//! Pictures of drawings on the screen. Small ones are painted at once; heavy ones on other threads, while the last
//! picture stays and follows the view.
use super::Flat;
use egui::{Color32, ColorImage, Context, Mesh, Painter, Pos2, Rect, Shape, TextureHandle, TextureOptions};
use parking_lot::Mutex;
use r3d_2d::Picture;
use rayon::prelude::*;
use std::sync::{Arc, LazyLock};
use std::time::Instant;

/// Slower pictures than this (milliseconds) are painted beside the window.
const PATIENCE: f32 = 22.0;

struct Done {
	key: u64,
	flat: Option<Flat>,
	rect: Rect,
	image: Arc<ColorImage>,
	ms: f32,
}
#[derive(Default)]
pub struct Paper {
	tex: Option<TextureHandle>,
	/// what the picture was made from, where it lay
	have: Option<(u64, Option<Flat>, Rect)>,
	job: Option<Arc<Mutex<Option<Done>>>>,
	ms: f32,
	pub image: Option<Arc<ColorImage>>,
}
static CURVE: LazyLock<Vec<u8>> = LazyLock::new(|| (0..=8192).map(|i| (r3d_render::film::srgb(i as f32 / 8192.0) * 255.0 + 0.5) as u8).collect());
/// Linear light to what the interface draws: encoded, then multiplied by the coverage.
pub fn image(p: &Picture) -> ColorImage {
	let k = &*CURVE;
	let px = p
		.px
		.par_iter()
		.with_min_len(4096)
		.map(|c| {
			let a = c.w.clamp(0.0, 1.0);
			if a <= 0.0 {
				return Color32::TRANSPARENT;
			}
			let f = |v: f32| k[((v / a).clamp(0.0, 1.0) * 8192.0) as usize];
			let (r, g, b) = (f(c.x), f(c.y), f(c.z));
			if a >= 1.0 { Color32::from_rgb(r, g, b) } else { let m = |v: u8| (v as f32 * a + 0.5) as u8; Color32::from_rgba_premultiplied(m(r), m(g), m(b), (a * 255.0 + 0.5) as u8) }
		})
		.collect();
	ColorImage::new([p.width, p.height], px)
}

impl Paper {
	/// The picture shown is the one wanted, not one from a moment ago.
	pub fn ready(&self, key: u64) -> bool {
		self.have.as_ref().is_some_and(|h| h.0 == key)
	}
	pub fn milliseconds(&self) -> f32 {
		self.ms
	}
	/// Bring the picture up to date if `key` changed. `now`: wait for it however long it takes.
	#[allow(clippy::too_many_arguments)]
	pub fn update(&mut self, ctx: &Context, name: &str, key: u64, flat: Option<Flat>, rect: Rect, now: bool, paint: impl FnOnce() -> Picture + Send + 'static) {
		let done = self.job.as_ref().and_then(|j| j.lock().take());
		if let Some(d) = done {
			self.job = None;
			self.take(ctx, name, d);
		}
		if self.ready(key) || (self.job.is_some() && !now) {
			return;
		}
		let make = move || {
			let t = Instant::now();
			let image = Arc::new(image(&paint()));
			Done { key, flat, rect, image, ms: t.elapsed().as_secs_f32() * 1e3 }
		};
		if now || self.ms < PATIENCE {
			self.job = None;
			let d = make();
			self.take(ctx, name, d);
			return;
		}
		let slot = Arc::new(Mutex::new(None));
		self.job = Some(slot.clone());
		let ctx = ctx.clone();
		rayon::spawn(move || {
			*slot.lock() = Some(make());
			ctx.request_repaint();
		});
	}
	fn take(&mut self, ctx: &Context, name: &str, d: Done) {
		match &mut self.tex {
			Some(t) => t.set(d.image.clone(), TextureOptions::LINEAR),
			None => self.tex = Some(ctx.load_texture(name, d.image.clone(), TextureOptions::LINEAR)),
		}
		self.image = Some(d.image);
		self.have = Some((d.key, d.flat, d.rect));
		self.ms = d.ms;
	}
	/// Draw it where it belongs now, even if it was made for another view.
	pub fn draw(&self, p: &Painter, flat: Option<Flat>, rect: Rect) {
		let (Some(t), Some((_, was, at))) = (&self.tex, &self.have) else { return };
		let uv = [Pos2::ZERO, Pos2::new(1.0, 0.0), Pos2::new(1.0, 1.0), Pos2::new(0.0, 1.0)];
		let old = [at.left_top(), at.right_top(), at.right_bottom(), at.left_bottom()];
		let new = match (was, flat) {
			(Some(a), Some(b)) if *a != b || *at != rect => old.map(|q| b.to(a.from(q))),
			_ => [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()],
		};
		let mut m = Mesh::with_texture(t.id());
		m.vertices.extend(new.iter().zip(uv).map(|(p, uv)| egui::epaint::Vertex { pos: *p, uv, color: Color32::WHITE }));
		m.indices.extend([0, 1, 2, 0, 2, 3]);
		p.add(Shape::mesh(m));
	}
	/// Draw it where it was made for.
	pub fn there(&self, p: &Painter) {
		if let Some(h) = &self.have {
			self.draw(p, None, h.2);
		}
	}
	pub fn colors(&self) -> Option<super::Colors> {
		Some(super::Colors { image: self.image.clone()?, rect: self.have.as_ref()?.2 })
	}
	pub fn clear(&mut self) {
		(self.have, self.job) = (None, None);
	}
	pub fn empty(&self) -> bool {
		self.have.is_none()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use glam::{Vec2, Vec4};
	#[test]
	fn colours_for_the_interface() {
		let mut p = Picture::new(3, 1);
		p.px = vec![Vec4::new(0.5, 0.0, 1.0, 1.0), Vec4::new(0.25, 0.0, 0.0, 0.5), Vec4::ZERO];
		let i = image(&p);
		assert_eq!(i.pixels()[0], Color32::from_rgb(188, 0, 255));
		// half covered: the same colour, half as strong
		assert_eq!(i.pixels()[1], Color32::from_rgba_premultiplied(94, 0, 0, 128));
		assert_eq!(i.pixels()[2], Color32::TRANSPARENT);
	}
	#[test]
	fn the_canvas_there_and_back() {
		for mirror in [false, true] {
			let f = Flat { mid: Pos2::new(300.0, 200.0), center: Vec2::new(1.0, 2.0), scale: 80.0, turn: 0.7, mirror };
			let p = Vec2::new(-0.4, 3.1);
			assert!((f.from(f.to(p)) - p).length() < 1e-5);
			// the painter agrees
			let v = r3d_2d::View::turned(f.center, 160.0, f.turn, mirror, 1200, 800);
			let q = v.pixel(p.extend(0.0)).unwrap();
			assert!((q.x / 2.0 - f.to(p).x).abs() < 0.01 && (q.y / 2.0 - f.to(p).y).abs() < 0.01, "{q} {:?}", f.to(p));
		}
	}
}
