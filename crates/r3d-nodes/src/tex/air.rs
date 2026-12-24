//! Daylight through real air: one ray per direction with single scattering (Nishita 1993), light that is scattered again
//! after Hillaire (2020), 13 wavelengths. Free values were fitted to measured skies.
use glam::Vec3;
use parking_lot::Mutex;
use rayon::prelude::*;
use std::f32::consts::PI;
use std::sync::Arc;

const GROUND: f32 = 6_360_000.0;
const TOP: f32 = 6_420_000.0;
const N: usize = 13;
type Spec = [f32; N];
/// Columns (angle from the sun round the zenith) and rows (up and down) of the table.
const SIZE: (usize, usize) = (40, 96);
/// Numbers in front of the picture.
pub const HEAD: usize = 13;

/// What a sky is made of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Air {
	pub multiple: bool,
	pub elevation: f32,
	pub altitude: f32,
	pub air: f32,
	pub aerosol: f32,
	pub ozone: f32,
}

struct Model {
	ray: Spec,
	mie: f32,
	extinct: f32,
	ozone: Spec,
	high: (f32, f32),
	g: f32,
	albedo: f32,
	sun: Spec,
	rgb: [Spec; 3],
	gain: Vec3,
}

fn wave(i: usize) -> f32 {
	400.0 + 25.0 * i as f32
}

impl Model {
	fn new(a: &Air) -> Self {
		// ozone's Chappuis band, 1e-20 cm2 per molecule, 400 to 700 nm by 20
		const O3: [f32; 16] = [0.001, 0.004, 0.013, 0.035, 0.071, 0.122, 0.176, 0.290, 0.389, 0.466, 0.500, 0.394, 0.276, 0.182, 0.12, 0.08];
		let (ray, mie, extinct, high, g, column, albedo, gain) = if a.multiple {
			(1.4939e-6, 7.1022e-5, 1.02678, (6247.7, 285.9), 0.79943, 316.76, 0.25555, Vec3::new(0.97614, 1.12643, 1.15211))
		} else {
			(1.24062e-6, 2.0e-5, 1.11, (8000.0, 1200.0), 0.76, 300.0, 0.0, Vec3::ONE)
		};
		let bell = |x: f32, m: f32, l: f32, r: f32| (-0.5 * ((x - m) / if x < m { l } else { r }).powi(2)).exp();
		let mut m = Self {
			ray: [0.0; N],
			mie: mie * a.aerosol,
			extinct,
			ozone: [0.0; N],
			high,
			g,
			albedo,
			sun: [0.0; N],
			rgb: [[0.0; N]; 3],
			gain,
		};
		for i in 0..N {
			let l = wave(i);
			m.ray[i] = ray * (l * 1e-3).powi(-4) * a.air;
			let q = (l - 400.0) / 20.0;
			let k = (q as usize).min(14);
			m.ozone[i] = (O3[k] + (O3[k + 1] - O3[k]) * (q - k as f32)) * 1e-20 * column * 2.6867e16 / 15000.0 * a.ozone;
			// a black body of 5778 K seen under 6.794e-5 sr, W/m2/nm, times 100
			let lm = l as f64 * 1e-9;
			m.sun[i] = (2.0 * 6.626e-34 * 2.998e8f64.powi(2) / lm.powi(5) / ((6.626e-34 * 2.998e8 / (lm * 1.381e-23 * 5778.0)).exp() - 1.0) * 6.794e-5 * 1e-7) as f32;
			// the eye, after Wyman, Sloan and Shirley (2013)
			let x = 1.056 * bell(l, 599.8, 37.9, 31.0) + 0.362 * bell(l, 442.0, 16.0, 26.7) - 0.065 * bell(l, 501.1, 20.4, 26.2);
			let y = 0.821 * bell(l, 568.8, 46.9, 40.5) + 0.286 * bell(l, 530.9, 16.3, 31.1);
			let z = 1.217 * bell(l, 437.0, 11.8, 36.0) + 0.681 * bell(l, 459.0, 26.0, 13.8);
			let k = 25.0 / 106.857;
			m.rgb[0][i] = (3.240_454 * x - 1.537_138 * y - 0.498_531 * z) * k;
			m.rgb[1][i] = (-0.969_266 * x + 1.876_011 * y + 0.041_556 * z) * k;
			m.rgb[2][i] = (0.055_643 * x - 0.204_026 * y + 1.057_225 * z) * k;
		}
		m
	}
	/// How much air, haze and ozone there is.
	fn dense(&self, h: f32) -> Vec3 {
		let h = h.max(0.0);
		Vec3::new((-h / self.high.0).exp(), (-h / self.high.1).exp(), (1.0 - (h - 25_000.0).abs() / 15_000.0).max(0.0))
	}
	fn pass(&self, d: Vec3) -> Spec {
		std::array::from_fn(|i| (-(d.x * self.ray[i] + d.y * self.mie * self.extinct + d.z * self.ozone[i])).exp())
	}
	/// Matter up to the edge of the air; none when the ground is in the way.
	fn depth(&self, h: f32, mu: f32, n: usize) -> Option<Vec3> {
		let t = match way(h, mu) {
			(_, true) => return None,
			(t, _) => t,
		};
		let w = t / n as f32;
		Some((0..n).map(|k| self.dense(height(h, mu, (k as f32 + 0.5) * w))).sum::<Vec3>() * w)
	}
	fn colour(&self, s: &Spec) -> Vec3 {
		Vec3::from_array(self.rgb.map(|r| r.iter().zip(s).zip(&self.sun).map(|((a, b), c)| a * b * c).sum()))
	}
}

/// Length of a ray from height h to the edge of the air or the ground, and whether it is the ground.
fn way(h: f32, mu: f32) -> (f32, bool) {
	// written so that nothing of size GROUND squared is subtracted
	let b = (GROUND + h) * mu;
	let down = b * b - h * (2.0 * GROUND + h);
	if mu < 0.0 && down > 0.0 {
		return ((-b - down.sqrt()).max(0.0), true);
	}
	let up = b * b + (TOP - GROUND - h) * (TOP + GROUND + h);
	(-b + up.max(0.0).sqrt(), false)
}
fn height(h: f32, mu: f32, t: f32) -> f32 {
	let r = GROUND + h;
	h + (t * t + 2.0 * r * mu * t) / ((r * r + t * t + 2.0 * r * mu * t).max(0.0).sqrt() + r)
}

/// Light that reaches a place after two or more scatterings, over height and the sun's angle.
struct Again {
	v: Vec<Spec>,
}
impl Again {
	const S: usize = 16;
	fn new(m: &Model) -> Self {
		let s = Self::S;
		let v = (0..s * s)
			.into_par_iter()
			.map(|c| {
				let h = (c / s) as f32 / (s - 1) as f32 * (TOP - GROUND) * 0.999 + 10.0;
				let mu = (c % s) as f32 / (s - 1) as f32 * 2.0 - 1.0;
				let sun = Vec3::new(0.0, (1.0 - mu * mu).max(0.0).sqrt(), mu);
				let (mut light, mut part) = ([0.0f32; N], [0.0f32; N]);
				for k in 0..64 {
					let z = 1.0 - 2.0 * (k as f32 + 0.5) / 64.0;
					let (q, a) = ((1.0 - z * z).max(0.0).sqrt(), PI * 3.236_068 * (k as f32 + 0.5));
					let d = Vec3::new(a.cos() * q, a.sin() * q, z);
					let (t, ground) = way(h, z);
					let w = t / 12.0;
					let mut tau = Vec3::ZERO;
					for i in 0..12 {
						let at = (i as f32 + 0.5) * w;
						let e = m.dense(height(h, z, at));
						let p = Vec3::Z * (GROUND + h) + d * at;
						let through = m.pass(tau + e * w * 0.5);
						let shine = m.depth(p.length() - GROUND, p.normalize().dot(sun), 8).map(|x| m.pass(x));
						for l in 0..N {
							let s = (e.x * m.ray[l] + e.y * m.mie) * through[l] * w;
							part[l] += s;
							light[l] += shine.map_or(0.0, |x| x[l]) * s / (4.0 * PI);
						}
						tau += e * w;
					}
					if ground && m.albedo > 0.0 {
						let up = (Vec3::Z * (GROUND + h) + d * t).normalize();
						let c = up.dot(sun).max(0.0);
						if let Some(x) = m.depth(1.0, c, 16).filter(|_| c > 0.0) {
							let (x, through) = (m.pass(x), m.pass(tau));
							for l in 0..N {
								light[l] += through[l] * x[l] * c * m.albedo / PI;
							}
						}
					}
				}
				std::array::from_fn(|l| light[l] / 64.0 / (1.0 - part[l] / 64.0))
			})
			.collect();
		Self { v }
	}
	fn at(&self, h: f32, mu: f32) -> Spec {
		let s = Self::S;
		let x = ((h - 10.0) / ((TOP - GROUND) * 0.999) * (s - 1) as f32).clamp(0.0, s as f32 - 1.001);
		let y = ((mu + 1.0) * 0.5 * (s - 1) as f32).clamp(0.0, s as f32 - 1.001);
		let (i, j) = (x as usize, y as usize);
		let (fx, fy) = (x - i as f32, y - j as f32);
		let v = |i: usize, j: usize| &self.v[i * s + j];
		let (a, b, c, d) = (v(i, j), v(i + 1, j), v(i, j + 1), v(i + 1, j + 1));
		std::array::from_fn(|l| (a[l] * (1.0 - fx) + b[l] * fx) * (1.0 - fy) + (c[l] * (1.0 - fx) + d[l] * fx) * fy)
	}
}

/// Row 0..1 to the angle above the horizon: most rows lie close to the horizon.
fn angle(v: f32) -> f32 {
	let q = v * 2.0 - 1.0;
	q * q.abs() * PI * 0.5
}

fn picture(a: &Air) -> Vec<f32> {
	let m = Model::new(a);
	let again = a.multiple.then(|| Again::new(&m));
	let sun = Vec3::new(0.0, a.elevation.cos(), a.elevation.sin());
	let h = a.altitude.clamp(1.0, TOP - GROUND - 1.0);
	let (w, rows) = SIZE;
	let px: Vec<Vec3> = (0..w * rows)
		.into_par_iter()
		.map(|c| {
			let e = angle((c / w) as f32 / (rows - 1) as f32);
			if e < 0.0 && !a.multiple && way(h, e.sin()).1 {
				return Vec3::ZERO;
			}
			let az = ((c % w) as f32 / (w - 1) as f32).powi(2) * PI;
			let d = Vec3::new(e.cos() * az.sin(), e.cos() * az.cos(), e.sin());
			let (t, ground) = way(h, d.z);
			let mu = d.dot(sun);
			let g = m.g;
			let pr = 3.0 / (16.0 * PI) * (1.0 + mu * mu);
			let pm = 3.0 / (8.0 * PI) * (1.0 - g * g) * (1.0 + mu * mu) / ((2.0 + g * g) * (1.0 + g * g - 2.0 * g * mu).powf(1.5));
			let (mut light, mut tau) = ([0.0f32; N], Vec3::ZERO);
			const STEPS: usize = 40;
			for k in 0..STEPS {
				let u = |k: usize| (k as f32 / STEPS as f32).powi(2);
				let (at, step) = ((u(k) + u(k + 1)) * 0.5 * t, (u(k + 1) - u(k)) * t);
				let p = Vec3::Z * (GROUND + h) + d * at;
				let (up, x) = (p.normalize(), height(h, d.z, at));
				let e = m.dense(x);
				let through = m.pass(tau + e * step * 0.5);
				let shine = m.depth(x.max(0.0), up.dot(sun), 20).map(|x| m.pass(x));
				let more = again.as_ref().map(|q| q.at(x, up.dot(sun)));
				for l in 0..N {
					let (r, q) = (e.x * m.ray[l], e.y * m.mie);
					light[l] += ((r * pr + q * pm) * shine.map_or(0.0, |s| s[l]) + (r + q) * more.map_or(0.0, |s| s[l])) * through[l] * step;
				}
				tau += e * step;
			}
			m.colour(&light).max(Vec3::ZERO) * m.gain * if ground { 0.46 } else { 1.0 }
		})
		.collect();
	px.into_iter().flat_map(|c| c.to_array()).collect()
}

/// The numbers `sky_air` in tex.wgsl reads: sun, its disk (light at the lower and upper rim), size of the picture, picture.
pub fn table(a: &Air, rotation: f32, disk: f32, size: f32) -> Vec<f32> {
	static KEPT: Mutex<Vec<(Air, Arc<Vec<f32>>)>> = Mutex::new(Vec::new());
	let found = KEPT.lock().iter().find(|k| k.0 == *a).map(|k| k.1.clone());
	let px = found.unwrap_or_else(|| {
		let p = Arc::new(picture(a));
		let mut k = KEPT.lock();
		k.insert(0, (*a, p.clone()));
		k.truncate(8);
		p
	});
	let m = Model::new(a);
	let half = (size * 0.5).max(1e-4);
	let rim = |e: f32| {
		let s = m.depth(a.altitude.clamp(1.0, TOP - GROUND - 1.0), e.max(-0.02).sin(), 48).map_or([0.0; N], |x| m.pass(x));
		(m.colour(&s) * 0.96 * disk / (2.0 * PI * (1.0 - (half as f64).cos()) as f32)).max(Vec3::splat(1e-6))
	};
	let s = Vec3::new(a.elevation.cos() * rotation.sin(), a.elevation.cos() * rotation.cos(), a.elevation.sin());
	let mut o = Vec::with_capacity(HEAD + px.len());
	o.extend(s.to_array());
	o.push(if disk > 0.0 { 2.0 * (half * 0.5).sin() } else { 0.0 });
	o.extend(rim(a.elevation - half).to_array());
	o.extend(rim(a.elevation + half).to_array());
	o.extend([SIZE.0 as f32, SIZE.1 as f32, 0.0]);
	o.extend(px.iter());
	o
}

/// The same as `sky_air` on the graphics card.
pub fn look(v: Vec3, k: &[f32]) -> Vec3 {
	let d = v / v.length().max(1e-9);
	let s = Vec3::new(k[0], k[1], k[2]);
	let (w, h) = (k[10] as usize, k[11] as usize);
	let flat = |a: Vec3| a.truncate() / a.truncate().length().max(1e-9);
	let az = flat(d).dot(flat(s)).clamp(-1.0, 1.0).acos() / PI;
	let e = d.z.clamp(-1.0, 1.0).asin() / (PI * 0.5);
	let x = az.sqrt() * (w - 1) as f32;
	let y = (e.signum() * e.abs().sqrt() * 0.5 + 0.5) * (h - 1) as f32;
	let (i, j) = ((x as usize).min(w - 2), (y as usize).min(h - 2));
	let (fx, fy) = (x - i as f32, y - j as f32);
	let at = |i: usize, j: usize| Vec3::from_slice(&k[HEAD + (j * w + i) * 3..]);
	let c = at(i, j).lerp(at(i + 1, j), fx).lerp(at(i, j + 1).lerp(at(i + 1, j + 1), fx), fy);
	let r = (d - s).length() / k[3].max(1e-9);
	if r >= 1.0 || d.z < 0.0 {
		return c;
	}
	let (lo, hi) = (Vec3::from_slice(&k[4..]), Vec3::from_slice(&k[7..]));
	c + lo * (hi / lo).powf(((d.z - s.z) / k[3]).clamp(-1.0, 1.0) * 0.5 + 0.5) * rim_dark(r)
}
/// The sun is darker towards its rim (0.6), the mean stays 1.
fn rim_dark(r: f32) -> f32 {
	1.25 * (1.0 - 0.6 * (1.0 - (1.0 - r * r).max(0.0).sqrt()))
}

#[cfg(test)]
mod tests {
	use super::*;
	#[rustfmt::skip]
	const CASES: [(bool, f32, f32, f32, [f32; 3]); 20] = [
		(false, 0.5, -3.0980, 1.5272, [0.691, 1.088, 1.924]),
		(false, 0.5, -1.5272, 0.7418, [0.928, 1.460, 2.500]),
		(false, 0.5, 0.0436, 0.2182, [16.242, 15.524, 14.695]),
		(false, 0.5, 1.0908, 0.4800, [1.702, 2.528, 4.005]),
		(false, 0.5, -2.5744, 0.1309, [4.146, 5.772, 6.841]),
		(false, 1.3, -3.0980, 1.5272, [3.670, 3.969, 5.199]),
		(false, 1.3, -1.5272, 0.7418, [1.467, 2.170, 3.736]),
		(false, 1.3, 0.0436, 0.2182, [3.015, 4.318, 6.193]),
		(false, 1.3, 1.0908, 0.4800, [1.768, 2.653, 4.433]),
		(false, 1.3, -2.5744, 0.1309, [3.191, 4.436, 5.576]),
		(true, 0.5, -3.0980, 1.5272, [0.867, 1.766, 3.669]),
		(true, 0.5, -1.5272, 0.7418, [1.203, 2.419, 4.874]),
		(true, 0.5, 0.0436, 0.2182, [13.011, 16.796, 21.077]),
		(true, 0.5, 1.0908, 0.4800, [2.054, 3.922, 7.328]),
		(true, 0.5, -2.5744, 0.1309, [6.044, 9.833, 13.665]),
		(true, 1.3, -3.0980, 1.5272, [3.025, 4.704, 8.019]),
		(true, 1.3, -1.5272, 0.7418, [1.980, 3.849, 7.523]),
		(true, 1.3, 0.0436, 0.2182, [5.041, 8.848, 14.353]),
		(true, 1.3, 1.0908, 0.4800, [2.627, 5.034, 9.460]),
		(true, 1.3, -2.5744, 0.1309, [6.654, 10.747, 15.390]),
	];
	/// Values read from a render of a common renderer (sun at 0.5 rad, 100 m, all densities 1).
	#[test]
	fn like_a_measured_sky() {
		let at = |multiple: bool, elevation: f32, az: f32, e: f32| {
			let a = Air { multiple, elevation, altitude: 100.0, air: 1.0, aerosol: 1.0, ozone: 1.0 };
			look(Vec3::new(e.cos() * az.sin(), e.cos() * az.cos(), e.sin()), &table(&a, 0.0, 0.0, 0.01))
		};
		for (m, el, az, e, want) in CASES {
			let got = at(m, el, az, e);
			let q = got / Vec3::from_array(want);
			assert!(q.min_element() > 0.8 && q.max_element() < 1.25, "{m} {el} {az} {e}: {got} for {want:?}");
		}
	}
	#[test]
	fn the_sun_gives_its_light() {
		let a = Air { multiple: true, elevation: 0.5, altitude: 100.0, air: 1.0, aerosol: 1.0, ozone: 1.0 };
		let k = table(&a, 0.0, 1.0, 0.009512);
		let q = look(Vec3::new(0.0, 0.5f32.cos(), 0.5f32.sin()), &k) / Vec3::new(2608260.0, 2128553.0, 1498443.0);
		assert!(q.min_element() > 0.9 && q.max_element() < 1.1, "{q}");
	}
}
