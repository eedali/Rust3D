//! Open water: a sum of waves as wind makes them, worked out for any time at once by a Fourier transform (Tessendorf 2001).
//! Nothing is simulated, so there is nothing to bake and every frame stands for itself.
use crate::{p, rnd};
use anyhow::Result;
use glam::{Vec2, Vec3};
use parking_lot::Mutex;
use r3d_core::defs::{Def, PropDef};
use r3d_core::{AttrData, Document, Domain, Mesh};
use r3d_geom::modifier::{Geometry, ModCtx};
use rayon::prelude::*;
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

pub fn def() -> Def {
	Def::new("ocean", "Ocean", r3d_eval::PHYSICS).desc("Waves of open water, made by wind. Gives a new surface, or moves the mesh").props([
		PropDef::choice("mode", &["generate", "displace"]).desc("A new grid in place of the mesh, or the mesh itself moved"),
		p("detail", 8).range(4.0, 12.0).desc("Waves along one side as a power of two: 8 = 256. The vertices of a new grid as well"),
		p("size", 50.0).min(0.01).unit("length").desc("Side of the piece of water, which then repeats"),
		p("repeat_x", 1).range(1.0, 100.0).show_if("mode=generate"),
		p("repeat_y", 1).range(1.0, 100.0).show_if("mode=generate"),
		p("time", 0.0).unit("time").desc("Added to the time of the scene"),
		p("speed", 1.0).desc("How fast time goes for the waves; 0 lets `time` alone decide"),
		p("loop_after", 0.0).min(0.0).unit("time").desc("The waves are the same again after this many seconds; 0 = never"),
		PropDef::choice("spectrum", &["jonswap", "pierson_moskowitz", "phillips", "shallow"]).desc("jonswap: the wind has blown for a while over a limited stretch. pierson_moskowitz: for ever. phillips: rough and choppy. shallow: near the coast, uses the depth"),
		p("wind", 10.0).min(0.0).desc("Speed of the wind in m/s: 5 light, 10 fresh, 20 storm"),
		p("wind_angle", 0.0).unit("angle").desc("Where the wind blows to, from the X axis"),
		p("fetch", 120.0).min(0.1).desc("Kilometres of water the wind has blown over").show_if("spectrum=jonswap|shallow"),
		p("depth", 200.0).min(0.01).unit("length"),
		p("alignment", 0.3).range(0.0, 1.0).desc("0: waves run every way, 1: only with the wind"),
		p("smallest", 0.02).min(0.0).unit("length").desc("Shorter waves are left out"),
		p("height", 1.0).desc("Multiplies the height that the wind makes"),
		p("chop", 1.0).min(0.0).desc("How sharp the crests are; too much and they fold over"),
		p("seed", 0),
		p("foam", true).desc("Attribute `foam` where the crests break: 0 none, 1 thick"),
		p("foam_from", 0.45).range(-1.0, 1.0).desc("Foam where the surface is squeezed to less than this; more gives more foam").show_if("foam=true"),
		p("foam_trail", 1.5).min(0.0).unit("time").desc("Seconds foam stays behind").show_if("foam=true"),
	])
}
pub fn any(d: &Document) -> bool {
	d.objects.iter().any(|(_, o)| o.modifiers.iter().any(|m| m.kind == "ocean"))
}
pub fn init() {
	r3d_geom::modifier::register(def(), show);
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct C(f32, f32);
impl std::ops::Mul for C {
	type Output = C;
	fn mul(self, o: C) -> C {
		C(self.0 * o.0 - self.1 * o.1, self.0 * o.1 + self.1 * o.0)
	}
}
impl std::ops::Add for C {
	type Output = C;
	fn add(self, o: C) -> C {
		C(self.0 + o.0, self.1 + o.1)
	}
}
impl std::ops::Sub for C {
	type Output = C;
	fn sub(self, o: C) -> C {
		C(self.0 - o.0, self.1 - o.1)
	}
}
/// Sum of c[k] e^(i 2 pi j k / n), in place; n is a power of two.
fn turn(a: &mut [C], w: &[C]) {
	let n = a.len();
	let bits = n.trailing_zeros();
	for i in 0..n {
		let j = (i as u32).reverse_bits() as usize >> (32 - bits);
		if i < j {
			a.swap(i, j);
		}
	}
	let mut half = 1;
	while half < n {
		let step = n / (2 * half);
		for block in a.chunks_exact_mut(2 * half) {
			let (lo, hi) = block.split_at_mut(half);
			for (k, (a, b)) in lo.iter_mut().zip(hi).enumerate() {
				let t = *b * w[k * step];
				(*a, *b) = (*a + t, *a - t);
			}
		}
		half *= 2;
	}
}
fn turn2(a: &mut Vec<C>, n: usize) {
	let w: Vec<C> = (0..n / 2).map(|k| { let (s, c) = (TAU * k as f32 / n as f32).sin_cos(); C(c, s) }).collect();
	for _ in 0..2 {
		a.par_chunks_mut(n).with_min_len(16).for_each(|r| turn(r, &w));
		// on its side: the columns become rows
		let b = &*a;
		let t: Vec<C> = (0..n).into_par_iter().with_min_len(16).flat_map_iter(|y| (0..n).map(move |x| b[y + x * n])).collect();
		*a = t;
	}
}

#[derive(Clone, PartialEq, Debug)]
struct Sea {
	n: usize,
	size: f32,
	loops: f32,
	spectrum: String,
	wind: f32,
	angle: f32,
	fetch: f32,
	depth: f32,
	align: f32,
	smallest: f32,
	seed: u32,
	g: f32,
}
/// Amplitudes at time 0 and how fast each wave turns.
struct Waves {
	a: Vec<C>,
	w: Vec<f32>,
}
impl Sea {
	fn number(&self, i: usize) -> i32 {
		if i < self.n / 2 { i as i32 } else { i as i32 - self.n as i32 }
	}
	fn k(&self, x: usize, y: usize) -> Vec2 {
		Vec2::new(self.number(x) as f32, self.number(y) as f32) * (TAU / self.size)
	}
	fn turns(&self, k: f32) -> f32 {
		let w = (self.g * k * (k * self.depth).min(20.0).tanh()).sqrt();
		if self.loops > 0.0 {
			let one = TAU / self.loops;
			// never quite still
			(w / one).round().max(if w > 0.0 { 1.0 } else { 0.0 }) * one
		} else {
			w
		}
	}
	fn waves(&self) -> Waves {
		let (n, g) = (self.n, self.g);
		let dk = TAU / self.size;
		let u = self.wind.max(1e-3);
		// how the energy is spread over directions: cos^2s of half the angle
		let s = 30.0 * self.align * self.align;
		let round: f32 = (0..512).map(|i| ((i as f32 + 0.5) / 512.0 * PI - PI / 2.0).cos().powf(2.0 * s)).sum::<f32>() * (TAU / 512.0);
		let blow = Vec2::from_angle(self.angle);
		let fetch = self.fetch * 1000.0;
		let (alpha, peak, sharp) = match self.spectrum.as_str() {
			"pierson_moskowitz" | "phillips" => (0.0081, 0.855 * g / u, 1.0),
			_ => (0.076 * (u * u / (fetch * g)).powf(0.22), 22.0 * (g * g / (u * fetch)).cbrt(), 3.3f32),
		};
		// energy per area of wave numbers
		let power = |k: Vec2| -> f32 {
			let l = k.length();
			if l < 1e-9 || TAU / l < self.smallest {
				return 0.0;
			}
			let w = (g * l * (l * self.depth).min(20.0).tanh()).sqrt();
			let t = (l * self.depth).min(20.0);
			// change of w with k
			let dw = g * (t.tanh() + t / t.cosh().powi(2)) / (2.0 * w);
			let mut e = alpha * g * g / w.powi(5) * (-1.25 * (peak / w).powi(4)).exp();
			if self.spectrum == "phillips" {
				let big = u * u / g;
				e = 0.0081 * 0.5 / l.powi(3) * (-1.0 / (l * big).powi(2)).exp() / dw;
			} else if sharp > 1.0 {
				let z = if w <= peak { 0.07 } else { 0.09 };
				e *= sharp.powf((-(w - peak).powi(2) / (2.0 * z * z * peak * peak)).exp());
			}
			if self.spectrum == "shallow" {
				// Kitaigorodskii et al. 1975
				let q = w * (self.depth / g).sqrt();
				e *= if q < 1.0 { q * q * 0.5 } else if q < 2.0 { 1.0 - (2.0 - q).powi(2) * 0.5 } else { 1.0 };
			}
			let half = (k / l).dot(blow).clamp(-1.0, 1.0);
			let d = ((1.0 + half) * 0.5).max(0.0).powf(s) / round;
			e * dw / l * d
		};
		let a = (0..n * n)
			.into_par_iter()
			.with_min_len(4096)
			.map(|i| {
				let (x, y) = (i % n, i / n);
				if x == n / 2 || y == n / 2 {
					return C(0.0, 0.0);
				}
				let k = self.k(x, y);
				// the same large waves whatever the detail
				let id = ((self.number(x) + 4096) as u32) | ((self.number(y) + 4096) as u32) << 13;
				let r = (-2.0 * (rnd(self.seed, id, 0).max(1e-7)).ln()).sqrt();
				let (s, c) = (rnd(self.seed, id, 1) * TAU).sin_cos();
				let m = (power(k) * 0.5).sqrt() * dk * r;
				C(m * c * 0.5f32.sqrt(), m * s * 0.5f32.sqrt())
			})
			.collect();
		let w = (0..n * n).into_par_iter().with_min_len(4096).map(|i| self.turns(self.k(i % n, i / n).length())).collect();
		Waves { a, w }
	}
}
/// The last few seas: making one takes longer than using it.
static SEAS: Mutex<Vec<(Sea, Arc<Waves>)>> = Mutex::new(Vec::new());
fn waves(s: &Sea) -> Arc<Waves> {
	if let Some(w) = SEAS.lock().iter().find(|x| x.0 == *s) {
		return w.1.clone();
	}
	let w = Arc::new(s.waves());
	let mut l = SEAS.lock();
	if l.len() >= 4 {
		l.remove(0);
	}
	l.push((s.clone(), w.clone()));
	w
}
/// How far the water is from its place, for every point of the piece.
fn moved(s: &Sea, w: &Waves, t: f32) -> Vec<Vec3> {
	let n = s.n;
	let at = |i: usize| -> C {
		let (x, y) = (i % n, i / n);
		let j = (n - x) % n + (n - y) % n * n;
		let (sin, cos) = ((w.w[i] as f64 * t as f64) % std::f64::consts::TAU).sin_cos();
		let (sin, cos) = (sin as f32, cos as f32);
		let b = w.a[j];
		// waves run away from where they came: k x - w t
		w.a[i] * C(cos, -sin) + C(b.0, -b.1) * C(cos, sin)
	};
	// two real fields in one transform: a + i b
	let (mut hx, mut dy): (Vec<C>, Vec<C>) = (0..n * n)
		.into_par_iter()
		.with_min_len(4096)
		.map(|i| {
			let h = at(i);
			let k = s.k(i % n, i / n).normalize_or_zero();
			// i k h leans the water towards the crests
			let d = |k: f32| C(-h.1 * k, h.0 * k);
			let x = d(k.x);
			(h + C(-x.1, x.0), d(k.y))
		})
		.unzip();
	rayon::join(|| turn2(&mut hx, n), || turn2(&mut dy, n));
	hx.par_iter().zip(&dy).with_min_len(4096).map(|(a, b)| Vec3::new(a.1, b.0, a.0)).collect()
}
/// How much the surface is squeezed at each point: 1 not at all, below 0 folded over.
fn squeezed(d: &[Vec3], n: usize, cell: f32, chop: f32) -> Vec<f32> {
	let k = chop / (2.0 * cell);
	(0..n * n)
		.into_par_iter()
		.with_min_len(4096)
		.map(|i| {
			let (x, y) = (i % n, i / n);
			let (a, b) = (d[(x + 1) % n + y * n] - d[(x + n - 1) % n + y * n], d[x + (y + 1) % n * n] - d[x + (y + n - 1) % n * n]);
			(1.0 + a.x * k) * (1.0 + b.y * k) - a.y * k * b.x * k
		})
		.collect()
}

fn show(c: &ModCtx, mut g: Geometry) -> Result<Geometry> {
	let sc = c.doc.active_scene();
	let n = 1usize << c.i("detail").clamp(4, 12);
	let sea = Sea { n, size: c.f("size").max(0.01), loops: c.f("loop_after"), spectrum: c.s("spectrum"), wind: c.f("wind"), angle: c.f("wind_angle"), fetch: c.f("fetch").max(0.1), depth: c.f("depth").max(0.01), align: c.f("alignment"), smallest: c.f("smallest"), seed: c.i("seed") as u32, g: 9.81 };
	let w = waves(&sea);
	let t = ((c.time - sc.frame_start as f64) / sc.fps.max(0.01) * c.f("speed") as f64) as f32 + c.f("time");
	let (chop, high) = (c.f("chop"), c.f("height"));
	let d = moved(&sea, &w, t);
	let cell = sea.size / n as f32;
	let foam = c.b("foam").then(|| {
		let (from, trail) = (c.f("foam_from"), c.f("foam_trail"));
		let m = if trail > 0.0 { 6 } else { 1 };
		let mut f = vec![0.0f32; n * n];
		for j in 0..m {
			let left = 1.0 - j as f32 / m as f32;
			let old;
			let d = if j == 0 { &d } else { old = moved(&sea, &w, t - trail * j as f32 / m as f32); &old };
			let s = squeezed(d, n, cell, chop * high);
			f.par_iter_mut().zip(&s).with_min_len(8192).for_each(|(f, s)| *f = f.max(((from - s) * 2.0).clamp(0.0, 1.0) * left));
		}
		f
	});
	let lift = |d: Vec3| Vec3::new(d.x * chop * high, d.y * chop * high, d.z * high);
	let mut m;
	if c.s("mode") == "generate" {
		let (rx, ry) = (c.i("repeat_x").clamp(1, 100) as usize, c.i("repeat_y").clamp(1, 100) as usize);
		let (nx, ny) = (n * rx, n * ry);
		if nx as f64 * ny as f64 > 5e7 {
			anyhow::bail!("{nx} x {ny} faces are too many: less detail or fewer repeats");
		}
		let row = nx + 1;
		let start = Vec2::new(rx as f32, ry as f32) * (sea.size * -0.5);
		let p: Vec<Vec3> = (0..row * (ny + 1)).into_par_iter().with_min_len(4096).map(|i| { let (x, y) = (i % row, i / row); (start + Vec2::new(x as f32, y as f32) * cell).extend(0.0) + lift(d[x % n + y % n * n]) }).collect();
		let faces: Vec<[u32; 4]> = (0..nx * ny).into_par_iter().with_min_len(4096).map(|i| { let a = (i % nx + i / nx * row) as u32; [a, a + 1, a + row as u32 + 1, a + row as u32] }).collect();
		m = Mesh::from_faces("Ocean", p, &faces);
		m.materials = g.mesh.take().map(|m| m.materials).unwrap_or_default();
		let uv: Vec<Vec2> = m.corner_verts.iter().map(|v| { let (x, y) = (*v as usize % row, *v as usize / row); Vec2::new(x as f32 / n as f32, y as f32 / n as f32) }).collect();
		m.set_attr(r3d_core::attr::UV, Domain::Corner, AttrData::Vec2(uv.into()));
		if let Some(f) = foam {
			m.set_attr("foam", Domain::Vertex, AttrData::F32((0..row * (ny + 1)).map(|i| f[(i % row) % n + (i / row) % n * n]).collect::<Vec<_>>().into()));
		}
	} else {
		let Some(e) = g.mesh.take() else { return Ok(g) };
		m = e;
		let look = |p: Vec3| {
			let q = Vec2::new(p.x, p.y) / cell + n as f32 * 0.5;
			let b = q.floor();
			let f = q - b;
			let at = |x: i32, y: i32| (b.x as i32 + x).rem_euclid(n as i32) as usize + (b.y as i32 + y).rem_euclid(n as i32) as usize * n;
			[(at(0, 0), (1.0 - f.x) * (1.0 - f.y)), (at(1, 0), f.x * (1.0 - f.y)), (at(0, 1), (1.0 - f.x) * f.y), (at(1, 1), f.x * f.y)]
		};
		let old = m.positions.clone();
		m.positions = old.par_iter().with_min_len(1024).map(|p| *p + lift(look(*p).iter().map(|(i, w)| d[*i] * *w).sum())).collect::<Vec<_>>().into();
		if let Some(f) = foam {
			m.set_attr("foam", Domain::Vertex, AttrData::F32(old.par_iter().with_min_len(1024).map(|p| look(*p).iter().map(|(i, w)| f[*i] * w).sum::<f32>()).collect::<Vec<_>>().into()));
		}
	}
	g.mesh = Some(m);
	Ok(g)
}

#[cfg(test)]
mod tests {
	use super::*;
	fn sea(n: usize) -> Sea {
		Sea { n, size: 400.0, loops: 0.0, spectrum: "pierson_moskowitz".into(), wind: 10.0, angle: 0.0, fetch: 100.0, depth: 500.0, align: 0.5, smallest: 0.0, seed: 3, g: 9.81 }
	}
	#[test]
	fn the_transform_is_one() {
		let n = 16;
		let c: Vec<C> = (0..n).map(|i| C(rnd(1, i, 0), rnd(1, i, 1))).collect();
		let w: Vec<C> = (0..n / 2).map(|k| { let (s, c) = (TAU * k as f32 / n as f32).sin_cos(); C(c, s) }).collect();
		let mut a = c.clone();
		turn(&mut a, &w);
		for (j, a) in a.iter().enumerate() {
			let want = c.iter().enumerate().fold(C(0.0, 0.0), |s, (k, c)| { let (y, x) = (TAU * (j * k) as f32 / n as f32).sin_cos(); s + *c * C(x, y) });
			assert!((a.0 - want.0).abs() < 1e-4 && (a.1 - want.1).abs() < 1e-4);
		}
	}
	#[test]
	fn waves_are_as_high_as_the_wind_makes_them() {
		// four times the spread of the heights is 0.21 U² / g for a sea that has grown up (Pierson & Moskowitz 1964)
		let s = sea(256);
		let w = s.waves();
		let mut v = 0.0;
		for t in 0..8 {
			let d = moved(&s, &w, t as f32 * 7.0);
			v += d.iter().map(|d| (d.z * d.z) as f64).sum::<f64>() / d.len() as f64 / 8.0;
		}
		let high = 4.0 * v.sqrt() as f32;
		let want = 0.21 * 100.0 / 9.81;
		assert!((high / want - 1.0).abs() < 0.2, "{high} m, should be {want}");
	}
	#[test]
	fn it_comes_round_again_and_runs_with_the_wind() {
		let mut s = Sea { loops: 5.0, ..sea(64) };
		let w = s.waves();
		let (a, b, c) = (moved(&s, &w, 1.0), moved(&s, &w, 6.0), moved(&s, &w, 3.0));
		let off = |a: &[Vec3], b: &[Vec3]| a.iter().zip(b).map(|(a, b)| a.distance(*b)).fold(0.0, f32::max);
		assert!(off(&a, &b) < 1e-2 && off(&a, &c) > 0.1);
		// the pattern a little later is the pattern moved along x
		(s.loops, s.align) = (0.0, 1.0);
		let w = s.waves();
		let (a, b) = (moved(&s, &w, 0.0), moved(&s, &w, 0.5));
		let like = |k: usize| a.iter().enumerate().map(|(i, p)| p.z * b[(i % 64 + k) % 64 + i / 64 * 64].z).sum::<f32>();
		assert!(like(1) > like(63), "{} {}", like(1), like(63));
	}
	#[test]
	fn foam_is_where_it_is_squeezed() {
		let s = sea(128);
		let d = moved(&s, &s.waves(), 0.0);
		let q = squeezed(&d, 128, 400.0 / 128.0, 1.0);
		let high: f32 = d.iter().zip(&q).filter(|x| *x.1 < 0.8).map(|x| x.0.z).sum::<f32>() / q.iter().filter(|q| **q < 0.8).count().max(1) as f32;
		assert!(high > 0.2, "crests are squeezed, not valleys: {high}");
	}
}
