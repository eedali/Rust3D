//! Light on surfaces, for writing into textures: every texel sends its paths from its own place on the surface.
use crate::passes::Wish;
use crate::tracer::{Job, Layers, Ray, Rays, Tracer};
use anyhow::Result;
use glam::Vec3;
use r3d_core::{Document, PixelFilter};
use std::sync::Arc;

impl Ray {
	/// Looks straight down at a point of a surface from `above` it. `right` and `down` are the steps to the points of the
	/// neighbouring texels, or zero.
	pub fn onto(at: Vec3, normal: Vec3, above: f32, right: Vec3, down: Vec3) -> Ray {
		let d = -normal.normalize_or_zero();
		Ray { from: (at - d * above).to_array(), to_x: d.x, right: right.to_array(), to_y: d.y, down: down.to_array(), to_z: d.z }
	}
}

/// What to bake. `Rays::only` keeps other things from getting in the way, `Rays::shadow` asks for the shadow alone.
#[derive(Clone, Debug)]
pub struct Order {
	pub rays: Arc<Rays>,
	pub width: u32,
	pub height: u32,
	pub frame: f64,
	pub samples: u32,
	/// words of [`crate::passes::LIST`], for example `diffuse glossy emission ao`
	pub passes: Vec<String>,
}

/// Light that leaves every place towards the start of its ray: `color` is everything together, `more` holds the passes,
/// `alpha` tells which share of the samples found the surface (or, for shadows, how dark the shadow is). Values are averages
/// over the samples that found it, so texels at the rim are not too dark.
pub fn light(t: &mut Tracer, doc: &Document, o: &Order, stop: &dyn Fn() -> bool) -> Result<Layers> {
	let mut d = doc.clone();
	let s = d.scene;
	if let Some(s) = d.scenes.get_mut(s) {
		s.render.filter = PixelFilter::Box;
		s.render.filter_width = 0.5;
		s.render.transparent = true;
		s.render.use_region = false;
	}
	let job = Job { width: o.width, height: o.height, samples: o.samples.max(1), passes: Wish::new(&o.passes, false)?, rays: Some(o.rays.clone()), ..Job::of(&d, o.frame) };
	let gpu = t.gpu.clone();
	let mut s = t.start(&d, job)?;
	t.run(&mut s, stop)?;
	let mut l = t.read(&s)?.wait(&gpu)?;
	if !o.rays.shadow {
		let whole = |v: &mut [f32], n: usize| {
			for (v, a) in v.chunks_exact_mut(n).zip(&l.alpha) {
				if *a > 0.0 && *a < 1.0 {
					v.iter_mut().for_each(|v| *v /= a);
				}
			}
		};
		whole(&mut l.color, 3);
		whole(&mut l.albedo, 3);
		whole(&mut l.normal, 3);
		for p in l.more.iter_mut().filter(|p| ["Diffuse", "Glossy", "Transmission", "Volume", "Emission", "Environment"].iter().any(|k| p.name.starts_with(k))) {
			whole(&mut p.data, p.channels.len());
		}
	}
	Ok(l)
}
