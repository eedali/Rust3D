//! Strokes that are fed point by point, from a mouse or a pen, and what lies under the pointer. The points a stroke was
//! fed with, given to its command, make the same stroke again.
use crate::paint::{self, Painting};
use crate::sculpt::brush::{self as clay, Running};
use crate::sculpt::{self, Sculpt, ops};
use crate::shape::{Hit, Shape};
use anyhow::Result;
use glam::{Vec2, Vec3};
use r3d_core::{Document, Id, Mesh, Mode, Object, Session};
use r3d_geom::prim;
use rayon::prelude::*;

pub enum Live {
	Clay(Box<(Sculpt, Running)>),
	Paint(Box<Painting>),
}
impl Live {
	/// `a` needs no points yet.
	pub fn sculpt(s: &mut Session, a: &clay::Stroke) -> Result<Live> {
		let (o, id) = sculpt::target(s, &a.object)?;
		if a.tip.detail > 0.0 {
			ops::triangles(s, id);
		}
		let mut m = Sculpt::open(s, o, id)?;
		match Running::new(&s.doc, &mut m, &a.tip, &a.way) {
			Ok(r) => Ok(Live::Clay(Box::new((m, r)))),
			Err(e) => {
				m.close(s);
				Err(e)
			}
		}
	}
	pub fn paint(s: &mut Session, a: &paint::Stroke) -> Result<Live> {
		Ok(Live::Paint(Box::new(Painting::new(s, &a.target, &a.tip, &a.way)?)))
	}
	/// Place on the surface along a ray. `flat`: the ray belongs to a view without perspective and may begin anywhere.
	pub fn hit(&self, o: Vec3, d: Vec3, flat: bool) -> Option<Hit> {
		match self {
			Live::Clay(x) => x.0.shape.ray(outside(&x.0.shape, o, d, flat), d, x.1.layered()),
			Live::Paint(p) => p.work.shape.as_ref().and_then(|s| s.ray(outside(s, o, d, flat), d, false)),
		}
	}
	pub fn radius(&self) -> f32 {
		match self {
			Live::Clay(x) => x.1.aim.r,
			Live::Paint(p) => p.aim.r,
		}
	}
	pub fn feed(&mut self, p: Vec3, pressure: f32) {
		match self {
			Live::Clay(x) => {
				let (m, r) = &mut **x;
				r.feed(m, p, pressure);
			}
			Live::Paint(x) => x.feed(p, pressure),
		}
	}
	/// Bring the document up to date while the stroke goes on.
	pub fn show(&mut self, s: &mut Session) {
		match self {
			Live::Clay(x) => x.0.write(&mut s.doc, false),
			Live::Paint(p) => p.write(&mut s.doc, false),
		}
	}
	/// The end of the stroke. Number of dabs.
	pub fn finish(self, s: &mut Session) -> u32 {
		match self {
			Live::Clay(x) => {
				let (mut m, mut r) = *x;
				r.finish(&mut m);
				m.write(&mut s.doc, true);
				m.close(s);
				r.dabs
			}
			Live::Paint(mut p) => {
				p.finish();
				p.write(&mut s.doc, true);
				p.dabs
			}
		}
	}
	/// Give up; the caller puts the document back.
	pub fn cancel(self, s: &mut Session) {
		if let Live::Clay(x) = self {
			x.0.close(s);
		}
	}
}

/// Where a ray begins: for a view without perspective before everything there is.
fn outside(s: &Shape, o: Vec3, d: Vec3, flat: bool) -> Vec3 {
	if !flat || s.leaves.is_empty() {
		return o;
	}
	o + d * ((s.leaves[0].lo - o).dot(d) - 2.0 * s.size())
}

/// What a brush would touch.
#[derive(Clone, Copy, Debug)]
pub struct Under {
	pub p: Vec3,
	pub n: Vec3,
	pub face: u32,
	/// number of its face set
	pub set: i32,
}
/// The surface under a ray in the space of an object, as the brushes of the present mode see it. `flat` as in `hit`.
pub fn under(s: &mut Session, o: Id<Object>, from: Vec3, d: Vec3, flat: bool) -> Option<Under> {
	let id = s.doc.objects.get(o)?.data_id::<Mesh>()?;
	let of = |sh: &Shape| sh.ray(outside(sh, from, d, flat), d, false).map(|h| Under { p: h.p, n: sh.face_cross(h.face).normalize_or(Vec3::Z), face: h.face, set: sh.set_of(h.face) });
	match s.mode {
		Mode::Sculpt => {
			let m = Sculpt::open(s, o, id).ok()?;
			let r = of(&m.shape);
			m.close(s);
			r
		}
		Mode::VertexPaint => {
			let m = s.doc.meshes.get(id)?.clone();
			(m.faces() > 0).then(|| paint::shape(s, &m)).and_then(|sh| of(&sh))
		}
		_ => {
			let m = paint::evaluated(s, o).ok()?;
			of(&paint::shape(s, &m))
		}
	}
}

/// A small picture of what a brush does: a stroke with it over a piece of clay. RGB, `n` x `n`.
pub fn preview(brush: clay::Brush, n: usize) -> Vec<u8> {
	use clay::Brush::*;
	const N: usize = 72;
	let flat = matches!(brush, FaceSets | Mask | Density);
	let mut m = prim::grid(2.0, N as u32, N as u32);
	// brushes that take something away need something to take
	let bumps = matches!(brush, Smooth | Flatten | Fill | Scrape | MultiplaneScrape | Inflate);
	// those that move the surface along itself show it by lines on it
	let lines = matches!(brush, Relax | Pinch | Grab | ElasticGrab | SnakeHook | Thumb | Nudge | Rotate | Pose | Boundary | Cloth);
	m.positions.make_mut().iter_mut().for_each(|p| {
		let q = *p;
		if bumps {
			let f = if brush == Inflate { 12.0 } else { 20.0 };
			let rough = [(19.0, 7.0), (-9.0, 21.0), (13.0, -17.0), (24.0, 15.0)].iter().map(|k| (q.x * k.0 + q.y * k.1 + k.0).sin()).sum::<f32>();
			p.z = if brush == Smooth { 0.013 * rough } else { 0.7 / f * (q.x * f).sin() * (q.y * f).sin() };
		}
		match brush {
			Relax => *p += Vec3::new((q.y * 17.0).sin(), (q.x * 15.0).sin(), 0.0) * 0.05,
			// a limb
			Pose => p.y *= 0.3,
			// a round plate
			Boundary => *p = Vec3::new(q.x * (1.0 - q.y * q.y * 0.5).sqrt(), q.y * (1.0 - q.x * q.x * 0.5).sqrt(), 0.0) * 0.75,
			_ => {}
		}
	});
	let mut doc = Document::default();
	let id = doc.add(m);
	let ob = Object::new("Clay", Some(id.into()));
	let o = doc.add(ob);
	let (ob, m) = (doc.objects.get(o).unwrap(), doc.meshes.get(id).unwrap());
	let mut c = Sculpt::new(ob, o, id, m, sculpt::Goal::Base);
	let mut a = clay::Stroke::default();
	a.tip.brush = brush;
	a.way.radius = 0.34;
	a.way.strength = Some(if brush.preset().strength < 0.9 { 0.9 } else { 1.0 });
	a.way.sight = Some([0.0, 0.0, -1.0]);
	let line = |k: usize, f: &dyn Fn(f32) -> Vec3| (0..=k).map(|i| f(i as f32 / k as f32)).collect::<Vec<_>>();
	let snake = |t: f32| Vec3::new(t * 1.4 - 0.7, (t * std::f32::consts::TAU).sin() * 0.36, 0.0);
	let way = match brush {
		Grab => { a.way.radius = 0.55; vec![Vec3::new(-0.25, -0.25, 0.0), Vec3::new(0.3, 0.3, 0.35)] }
		Thumb => { a.way.radius = 0.6; vec![Vec3::new(-0.2, -0.2, 0.0), Vec3::new(0.05, 0.05, 0.0)] }
		Cloth => { a.way.radius = 0.6; line(24, &|t| Vec3::new(-0.5 + t * 0.8, -0.5 + t * 0.8, t * 0.4)) }
		Nudge => { a.way.strength = Some(0.35); line(12, &|t| Vec3::new(-0.6 + t * 1.1, -0.5 + t, 0.0)) }
		ElasticGrab => { a.way.radius = 0.5; vec![Vec3::new(-0.2, -0.2, 0.0), Vec3::new(0.4, 0.4, 0.5)] }
		SnakeHook => { a.way.radius = 0.4; line(12, &|t| Vec3::new(-0.6 + t * 1.1, -0.5 + t * t * 1.0, t * 0.25)) }
		Rotate => { a.way.radius = 0.8; line(8, &|t| Vec3::new((t * 1.8).cos(), (t * 1.8).sin(), 0.0) * if t > 0.0 { 0.4 } else { 0.0 }) }
		Pose => { a.way.radius = 0.9; vec![Vec3::new(0.95, 0.0, 0.0), Vec3::new(0.35, 0.8, 0.0)] }
		Boundary => { a.way.radius = 0.6; vec![Vec3::new(0.74, 0.0, 0.0), Vec3::new(0.5, 0.0, 0.3)] }
		Blob => { a.way.radius = 0.5; vec![Vec3::ZERO; 4] }
		Pinch => line(24, &|t| Vec3::new(t * 1.6 - 0.8, t * 0.8 - 0.4, 0.0)),
		_ => line(24, &snake),
	};
	if brush == Blob {
		a.way.method = crate::stroke::Method::Dots;
		a.tip.accumulate = Some(true);
	}
	a.tip.detail = if brush == Density { 0.1 } else { 0.0 };
	if brush != Density && let Ok(mut r) = Running::new(&doc, &mut c, &a.tip, &a.way) {
		way.iter().for_each(|p| r.feed(&mut c, *p, 1.0));
		r.finish(&mut c);
	}
	let sh = &c.shape;
	let cn: Vec<Vec3> = sh.nrm.clone();
	let base = [Vec3::new(0.63, 0.60, 0.57), Vec3::new(0.30, 0.55, 0.80)];
	let light = Vec3::new(-0.5, 0.62, 0.62).normalize();
	(0..n * n)
		.into_par_iter()
		.flat_map_iter(|i| {
			// a picture in a round tile; two by two places per pixel
			let mut sum = Vec3::ZERO;
			for k in 0..4 {
				let q = Vec2::new((i % n) as f32 + 0.25 + 0.5 * (k % 2) as f32, (i / n) as f32 + 0.25 + 0.5 * (k / 2) as f32) / n as f32 * 2.0 - 1.0;
				let v = Vec3::new(q.x, -q.y, 0.0) * 0.97;
				sum += match sh.ray(v + Vec3::Z * 9.0, -Vec3::Z, false) {
					Some(h) => {
						// smooth normal between the corners of the square under the place
						let mut nn = Vec3::ZERO;
						sh.face(h.face).iter().for_each(|c| nn += cn[*c as usize] / (sh.pos[*c as usize].distance_squared(h.p) + 1e-6));
						let nn = nn.normalize_or(Vec3::Z);
						let nn = if nn.z < 0.0 { -nn } else { nn };
						let mut col = base[(brush == FaceSets && sh.set_of(h.face) > 1) as usize];
						if brush == Mask && !sh.mask.is_empty() {
							col *= 1.0 - 0.8 * sh.mask[h.vert as usize];
						}
						if lines {
							let f = h.face as usize;
							col *= if (f % N + 4).is_multiple_of(9) || (f / N + 4).is_multiple_of(9) { 0.45 } else { 1.0 };
						}
						if brush == Density {
							// finer and finer squares
							let f = if v.x < 0.0 { 5.0 } else { 12.0 };
							let g = (v.truncate() * f).fract().abs();
							col *= if g.x < 0.12 || g.y < 0.12 { 0.55 } else { 1.0 };
						}
						let up = 1.0 + if flat { 0.0 } else { (h.p.z * 1.2).clamp(-0.35, 0.3) };
						col * (0.26 + 0.85 * nn.dot(light).max(0.0)) * up + Vec3::splat(0.25) * nn.dot((light + Vec3::Z).normalize()).max(0.0).powi(40)
					}
					None => Vec3::splat(0.2),
				};
			}
			(sum / 4.0 * 255.0).clamp(Vec3::ZERO, Vec3::splat(255.0)).to_array().map(|x| x as u8)
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;
	/// Every brush has a picture of its own. With R3D_SHOTS=folder they are written there side by side.
	#[test]
	fn pictures_of_brushes() {
		let n = 56;
		let l: Vec<Vec<u8>> = clay::BRUSHES.iter().map(|b| preview(b.brush, n)).collect();
		if let Some(d) = std::env::var_os("R3D_SHOTS") {
			let w = 7;
			let mut im = image::RgbImage::new((w * n) as u32, (l.len().div_ceil(w) * n) as u32);
			for (i, p) in l.iter().enumerate() {
				let one = image::RgbImage::from_raw(n as u32, n as u32, p.clone()).unwrap();
				image::imageops::replace(&mut im, &one, ((i % w) * n) as i64, ((i / w) * n) as i64);
			}
			im.save(std::path::Path::new(&d).join("brushes.png")).unwrap();
		}
		for (i, a) in l.iter().enumerate() {
			assert_eq!(a.len(), n * n * 3);
			for (j, b) in l[..i].iter().enumerate() {
				let far = a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 12).count();
				assert!(far > 100, "{} looks like {}", clay::BRUSHES[i].id, clay::BRUSHES[j].id);
			}
		}
	}
}
