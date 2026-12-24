//! Light written into textures: the path tracer sends its paths from every pixel's place on the surface.
use super::{Bake, Body, Job, What, dilate};
use crate::paint::texels::{self, SIDE, Texels};
use crate::skin::Spot;
use anyhow::{Context, Result, bail};
use glam::{Mat3, Vec2, Vec3, Vec4};
use parking_lot::Mutex;
use r3d_core::*;
use r3d_render::bake::{Order, light};
use r3d_render::denoise::{Lent, lend};
use r3d_render::{Layers, Ray, Rays, Studio};
use rayon::prelude::*;
use std::sync::Arc;

/// Paths begin at this many places in one go: a few seconds of work for the card, and little memory.
const ONCE: usize = 1 << 20;
const WIDE: usize = 1024;

pub struct Sun {
	what: What,
	direct: bool,
	indirect: bool,
	color: bool,
	denoise: bool,
	samples: u32,
	/// the scene as it is lit: what is baked on does not stand in front of what is baked from
	doc: Document,
	only: Vec<Id<Object>>,
	eye: Option<Vec3>,
	/// how far above its own surface a ray begins
	above: f32,
	clean: Mutex<Option<Lent>>,
	/// why the noise stayed
	pub note: Option<String>,
}
/// What came back to one place: light, colour of the surface, its direction.
#[derive(Clone, Copy, Default)]
struct Lit {
	light: Vec3,
	albedo: Vec3,
	normal: Vec3,
	hit: bool,
}

impl Sun {
	pub fn new(s: &Session, a: &Bake, on: &[Id<Object>], from: &[Id<Object>], job: &Job, size: f32) -> Result<Sun> {
		if !a.direct && !a.indirect && !(a.color && matches!(a.what, What::Diffuse | What::Glossy | What::Transmitted)) {
			bail!("with neither `direct` nor `indirect` light nothing is left to bake");
		}
		let mut doc = s.doc.clone();
		let t = doc.active_scene().frame;
		if !from.is_empty() {
			let cage = (!a.cage.is_empty()).then(|| s.object(&a.cage)).transpose()?;
			for o in on.iter().copied().chain(cage) {
				doc.objects.get_mut(o).context("gone")?.hide_render = true;
			}
		}
		// the rays stand still while the shutter is open
		doc.active_scene_mut().render.motion_blur = false;
		let eye = if a.from_camera {
			let c = r3d_eval::camera_at(&doc, t);
			let ev = r3d_eval::Evaluator::new();
			let d = ev.at(&doc, t);
			doc.objects.get(c).context("the scene has no camera to look from")?;
			Some(r3d_eval::World::new(&d).matrix(c).w_axis.truncate())
		} else {
			None
		};
		Ok(Sun {
			what: a.what,
			direct: a.direct,
			indirect: a.indirect,
			color: a.color,
			denoise: a.denoise && a.what != What::Shadow,
			samples: job.samples,
			doc,
			only: if from.is_empty() { on.to_vec() } else { from.to_vec() },
			eye,
			above: (size * 2e-4).max(1e-6),
			clean: Mutex::new(None),
			note: None,
		})
	}
	/// The passes the wanted light is put together from.
	fn passes(&self) -> &'static str {
		match self.what {
			What::Combined if self.direct && self.indirect => "",
			What::Combined => "diffuse glossy transmission volume emission",
			What::Diffuse => "diffuse",
			What::Glossy => "glossy",
			What::Transmitted => "transmission",
			What::Emitted => "emission",
			_ => "",
		}
	}
	fn ray(&self, job: &Job, b: &Body, s: &Spot, step: Vec2) -> (Ray, f32) {
		let (lp, ln) = (b.place(s), b.normal(s));
		// the neighbours lie where the texture goes on, so a sample can fall anywhere in its pixel
		let (right, down) = b.skin.tangents(s).map_or((Vec3::ZERO, Vec3::ZERO), |(u, v)| { let m = Mat3::from_mat4(b.m); (m * u * step.x, m * v * -step.y) });
		let (mut n, mut up, mut reach) = (ln, self.above, self.above * 2.5);
		if !job.own {
			(up, reach) = (job.extrusion, job.extrusion + job.depth);
			if let Some((p, cv)) = &job.cage {
				let q = p[cv[s.c[0] as usize] as usize] * s.w.x + p[cv[s.c[1] as usize] as usize] * s.w.y + p[cv[s.c[2] as usize] as usize] * s.w.z;
				let e = q - lp;
				if e.length_squared() > 1e-20 {
					(n, up) = (e.normalize(), e.length());
					reach = up * 2.0 + job.depth;
				}
			}
		} else if let Some(d) = self.eye.map(|e| (e - lp).normalize_or(ln)).filter(|d| d.dot(ln) > 0.05) {
			n = d;
		}
		(Ray::onto(lp, n, up, right, down), reach)
	}
	fn send(&self, s: &mut Session, list: Vec<Ray>, reach: f32, stop: &dyn Fn() -> bool) -> Result<Vec<Lit>> {
		let n = list.len();
		let mut list = list;
		let (w, h) = (WIDE.min(n), n.div_ceil(WIDE));
		list.resize(w * h, Ray::default());
		let shadow = self.what == What::Shadow;
		let o = Order {
			rays: Arc::new(Rays { list, reach, only: self.only.clone(), shadow }),
			width: w as u32,
			height: h as u32,
			frame: self.doc.active_scene().frame,
			samples: self.samples,
			passes: vec![self.passes().into()],
		};
		let l = light(s.ext::<Studio>().tracer()?, &self.doc, &o, stop)?;
		if stop() {
			bail!("stopped");
		}
		Ok(self.sum(&l, n))
	}
	fn sum(&self, l: &Layers, n: usize) -> Vec<Lit> {
		let get = |n: &str| l.more.iter().find(|p| p.name == n).map(|p| &p.data[..]);
		let at = |v: Option<&[f32]>, i: usize| v.map_or(Vec3::ZERO, |v| Vec3::from_slice(&v[i * 3..]));
		// direct, indirect, colour
		let trio = |k: &str| (get(&format!("{k} Direct")), get(&format!("{k} Indirect")), get(&format!("{k} Color")));
		let (d, g, t) = (trio("Diffuse"), trio("Glossy"), trio("Transmission"));
		let (vol, glow) = ((get("Volume Direct"), get("Volume Indirect")), get("Emission"));
		let part = |x: (Option<&[f32]>, Option<&[f32]>), i: usize| at(x.0, i) * self.direct as u32 as f32 + at(x.1, i) * self.indirect as u32 as f32;
		(0..n)
			.into_par_iter()
			.map(|i| {
				let albedo = at(Some(&l.albedo), i);
				let one = |x: (Option<&[f32]>, Option<&[f32]>, Option<&[f32]>)| {
					let c = at(x.2, i);
					match (self.direct || self.indirect, self.color) {
						(true, true) => (part((x.0, x.1), i) * c, c),
						(true, false) => (part((x.0, x.1), i), Vec3::ONE),
						_ => (c, c),
					}
				};
				let (light, albedo) = match self.what {
					What::Diffuse => one(d),
					What::Glossy => one(g),
					What::Transmitted => one(t),
					What::Emitted => (at(glow, i), albedo),
					What::Shadow => (Vec3::splat(1.0 - l.alpha[i]), albedo),
					_ if self.direct && self.indirect => (at(Some(&l.color), i), albedo),
					_ => ([d, g, t].iter().map(|x| part((x.0, x.1), i) * at(x.2, i)).sum::<Vec3>() + part(vol, i) + at(glow, i) * self.direct as u32 as f32, albedo),
				};
				Lit { light, albedo, normal: at(Some(&l.normal), i), hit: self.what == What::Shadow || l.alpha[i] > 0.0 }
			})
			.collect()
	}
	/// One texture. Returns how many pixels got something and how many found nothing.
	#[allow(clippy::too_many_arguments)]
	pub fn plate(&mut self, s: &mut Session, job: &Job, low: &[Body], tile: (i32, i32), (w, h): (usize, usize), px: &mut [Vec4], on: &mut [u8], margin: u32, tell: &(dyn Fn(f32) -> bool + Sync)) -> Result<(usize, usize)> {
		let mut guides = self.denoise.then(|| [vec![Vec4::ZERO; w * h], vec![Vec4::ZERO; w * h]]);
		let (mut covered, mut missed) = (0, 0);
		for (bi, b) in low.iter().enumerate() {
			let m = &b.skin.mesh;
			let t = Texels::new(m, &m.positions, b.skin.uv.as_ref().unwrap(), w, h, 0, tile, None);
			let cols = t.cols();
			let step = Vec2::new(1.0 / w as f32, 1.0 / h as f32);
			let mut made = 0;
			while made < t.boxes.len() {
				// so many tiles that the card is well filled
				let mut places: Vec<(usize, Ray, f32)> = Vec::new();
				while made < t.boxes.len() && places.len() < ONCE {
					let end = (made + 64).min(t.boxes.len());
					let l: Vec<Vec<(usize, Ray, f32)>> = (made..end)
						.into_par_iter()
						.map(|k| {
							let mut l = Vec::new();
							t.each(k, |i, tri, x, y| {
								let q = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
								let s = Spot { k: i as u32, c: t.corners[tri as usize], face: t.faces[tri as usize], w: texels::weights(&t.uv[tri as usize], q) };
								let (r, reach) = self.ray(job, b, &s, step);
								l.push((k % cols * SIDE + i % SIDE + (k / cols * SIDE + i / SIDE) * w, r, reach));
							});
							l
						})
						.collect();
					places.extend(l.into_iter().flatten());
					made = end;
				}
				if places.is_empty() {
					continue;
				}
				let part = |done: f32| (bi as f32 + done) / low.len() as f32;
				if !tell(part(made as f32 / t.boxes.len() as f32) * 0.95) {
					bail!("stopped");
				}
				let reach = places.iter().map(|p| p.2).fold(0.0, f32::max);
				let lit = self.send(s, places.iter().map(|p| p.1).collect(), reach, &|| !tell(part(made as f32 / t.boxes.len() as f32) * 0.95))?;
				for (p, l) in places.iter().zip(lit) {
					if !l.hit {
						missed += 1;
						continue;
					}
					covered += 1;
					(px[p.0], on[p.0]) = (l.light.extend(1.0), 1);
					if let Some([a, n]) = &mut guides {
						(a[p.0], n[p.0]) = (l.albedo.extend(1.0), l.normal.extend(1.0));
					}
				}
			}
		}
		if let Some(g) = guides
			&& covered > 0
		{
			self.quiet(px, on, g, w, h, margin);
		}
		Ok((covered, missed))
	}
	/// The denoiser sees the islands continued beyond their edges, so that nothing dark creeps in.
	fn quiet(&mut self, px: &mut [Vec4], on: &[u8], [mut a, mut n]: [Vec<Vec4>; 2], w: usize, h: usize, margin: u32) {
		let run = |d: &mut Option<Lent>, px: &mut [Vec4]| -> Result<()> {
			let d = match d {
				Some(d) => d,
				None => d.insert(lend(false)?),
			};
			let mut c = px.to_vec();
			for v in [&mut c, &mut a, &mut n] {
				dilate(v, &mut on.to_vec(), w, h, margin.clamp(8, 32) as usize);
			}
			let flat = |v: Vec<Vec4>| v.into_par_iter().flat_map_iter(|v| v.truncate().to_array()).collect::<Vec<f32>>();
			let out = d.run(w, h, &flat(c), &flat(a), &flat(n))?;
			px.par_iter_mut().zip(out.par_chunks_exact(3)).zip(on).for_each(|((p, c), on)| if *on != 0 { *p = Vec3::from_slice(c).max(Vec3::ZERO).extend(1.0) });
			Ok(())
		};
		if let Err(e) = run(self.clean.get_mut(), px) {
			self.note = Some(format!("the noise is left in: {e:#}"));
		}
	}
	/// Light at single places, for vertices.
	pub fn places(&mut self, s: &mut Session, job: &Job, b: &Body, l: &[Spot]) -> Result<Vec<Option<Vec4>>> {
		let mut out = Vec::with_capacity(l.len());
		for l in l.chunks(ONCE) {
			let r: Vec<(Ray, f32)> = l.par_iter().map(|p| self.ray(job, b, p, Vec2::ZERO)).collect();
			let reach = r.iter().map(|r| r.1).fold(0.0, f32::max);
			out.extend(self.send(s, r.into_iter().map(|r| r.0).collect(), reach, &|| false)?.into_iter().map(|l| l.hit.then(|| l.light.extend(1.0))));
		}
		Ok(out)
	}
}
