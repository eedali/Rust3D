//! 2D drawings, captions and callouts on top of the finished picture: their colours stay as they were chosen, whatever the
//! film curve does to the scene.
use crate::film::{linear, srgb};
use glam::{Vec3, Vec4};
use r3d_2d::{Depth, DepthKind, Options, View};
use r3d_core::{CameraKind, DataKind, Document, Lens};
use r3d_eval::World;
use rayon::prelude::*;

/// Everything that is needed to draw on a frame later, away from the card.
pub struct Ink {
	pub doc: Document,
	pub lens: Lens,
	pub time: f64,
	/// the whole picture
	pub size: (usize, usize),
	/// where the pixels at hand lie in it
	pub at: (usize, usize),
	/// only what lies on the screen: in the viewport the rest is there as surfaces
	pub screen: bool,
	pub render: bool,
}
/// Whether there is anything to draw.
pub fn wanted(doc: &Document, render: bool) -> bool {
	!doc.drawings.is_empty() && r3d_eval::visible_objects(doc, render).iter().any(|(o, _)| doc.objects.get(*o).and_then(|o| o.data).is_some_and(|d| d.kind == DataKind::Drawing))
}
impl Ink {
	/// Draw on premultiplied linear light, `w` pixels a row. `depth`: along the view, infinite where nothing is.
	pub fn over(&self, w: usize, h: usize, depth: Option<&[f32]>, px: &mut [Vec4]) {
		let (fw, fh) = self.size;
		let view = View::of(&self.lens, fw, fh);
		let world = World::new(&self.doc);
		let o = Options { render: self.render, screen_only: self.screen || self.lens.kind == CameraKind::Panoramic, ..Default::default() };
		let kind = DepthKind::Planar;
		if (w, h) == (fw, fh) {
			return r3d_2d::paint_over(&self.doc, &world, self.time, &view, depth.map(|values| Depth { values, kind }), &o, px);
		}
		// a part of the picture: draw on the whole and take the part out again
		let mut all = vec![Vec4::ZERO; fw * fh];
		let mut far = vec![f32::INFINITY; fw * fh];
		let row = |y: usize| (self.at.1 + y) * fw + self.at.0;
		for y in 0..h {
			all[row(y)..row(y) + w].copy_from_slice(&px[y * w..(y + 1) * w]);
			if let Some(d) = depth {
				far[row(y)..row(y) + w].copy_from_slice(&d[y * w..(y + 1) * w]);
			}
		}
		r3d_2d::paint_over(&self.doc, &world, self.time, &view, depth.map(|_| Depth { values: &far, kind }), &o, &mut all);
		for y in 0..h {
			px[y * w..(y + 1) * w].copy_from_slice(&all[row(y)..row(y) + w]);
		}
	}
	/// Draw on a picture that is ready for the screen. Pixels without ink keep their exact values.
	pub fn on_screen(&self, w: usize, h: usize, depth: Option<&[f32]>, rgb: &mut [f32], alpha: Option<&mut [f32]>) {
		let before: Vec<Vec4> = match &alpha {
			Some(a) => rgb.par_chunks_exact(3).zip(a.par_iter()).map(|(c, a)| Vec3::from_slice(c).map(linear).extend(*a)).collect(),
			None => rgb.par_chunks_exact(3).map(|c| Vec3::from_slice(c).map(linear).extend(1.0)).collect(),
		};
		let mut px = before.clone();
		self.over(w, h, depth, &mut px);
		let back = |c: &mut [f32], p: &Vec4, b: &Vec4| {
			if p != b {
				p.truncate().map(srgb).clamp(Vec3::ZERO, Vec3::ONE).write_to_slice(c);
			}
		};
		match alpha {
			Some(a) => rgb.par_chunks_exact_mut(3).zip(a.par_iter_mut()).zip(px.par_iter().zip(&before)).for_each(|((c, a), (p, b))| {
				back(c, p, b);
				*a = p.w;
			}),
			None => rgb.par_chunks_exact_mut(3).zip(px.par_iter().zip(&before)).for_each(|(c, (p, b))| back(c, p, b)),
		}
	}
}
