//! A solution knows neither up nor down nor its size. Here it is put on its feet.
use crate::linear::eigen;
use glam::{DMat3, DVec3, Mat3, Mat4};
use r3d_core::Tracking;

/// `p -> s * r * p + t`
#[derive(Clone, Copy, Debug)]
pub struct Similar {
	pub r: DMat3,
	pub s: f64,
	pub t: DVec3,
}
impl Similar {
	pub const NONE: Similar = Similar { r: DMat3::IDENTITY, s: 1.0, t: DVec3::ZERO };
	pub fn on(&self, p: DVec3) -> DVec3 {
		self.r * p * self.s + self.t
	}
	/// First `b`, then this one.
	fn after(&self, b: &Similar) -> Similar {
		Similar { r: self.r * b.r, s: self.s * b.s, t: self.on(b.t) }
	}
	pub fn apply(&self, t: &mut Tracking) {
		for c in t.cameras.iter_mut() {
			let r = self.r.as_mat3() * Mat3::from_mat4(c.matrix);
			c.matrix = Mat4::from_translation(self.on(c.matrix.w_axis.truncate().as_dvec3()).as_vec3()) * Mat4::from_mat3(r);
		}
		for t in t.tracks.iter_mut().filter(|t| t.solved) {
			t.place = self.on(t.place.as_dvec3()).as_vec3();
		}
	}
}
/// A turn that makes `up` the Z axis and `ahead`, seen from above, the Y axis.
fn stand(up: DVec3, ahead: DVec3) -> DMat3 {
	let z = up.normalize();
	let y = (ahead - z * ahead.dot(z)).try_normalize().unwrap_or_else(|| z.any_orthonormal_vector());
	DMat3::from_cols(y.cross(z), y, z).transpose()
}
/// Middle and normal of the plane through points.
pub fn plane(l: &[DVec3]) -> Option<(DVec3, DVec3)> {
	if l.len() < 3 {
		return None;
	}
	let c = l.iter().sum::<DVec3>() / l.len() as f64;
	let mut m = [[0.0; 3]; 3];
	for p in l {
		let d = (*p - c).to_array();
		(0..3).for_each(|i| (0..3).for_each(|j| m[i][j] += d[i] * d[j]));
	}
	let (v, e) = eigen(m);
	(v[1] > v[2] * 1e-9).then(|| (c, DVec3::from(e[0])))
}
struct Seen {
	place: DVec3,
	x: DVec3,
	y: DVec3,
	ahead: DVec3,
}
fn cameras(t: &Tracking) -> Vec<Seen> {
	t.cameras.iter().map(|c| { let m = c.matrix.as_dmat4(); Seen { place: m.w_axis.truncate(), x: m.x_axis.truncate(), y: m.y_axis.truncate(), ahead: -m.z_axis.truncate() } }).collect()
}
fn points(t: &Tracking) -> Vec<DVec3> {
	t.tracks.iter().filter(|t| t.solved).map(|t| t.place.as_dvec3()).collect()
}
fn middle(mut l: Vec<f64>) -> f64 {
	l.sort_by(f64::total_cmp);
	l.get(l.len() / 2).copied().unwrap_or(1.0)
}
/// Heights in metres that a film is likely to have been taken from.
const EYES: f64 = 1.6;
/// Which way is up: cameras are seldom held askew, so what lies across them is level.
fn up(c: &[Seen]) -> DVec3 {
	let mean = c.iter().map(|c| c.y).sum::<DVec3>().normalize_or(DVec3::Y);
	let mut m = [[0.0; 3]; 3];
	let k = c.len() as f64 * 0.003;
	for i in 0..3 {
		for j in 0..3 {
			m[i][j] = c.iter().map(|c| c.x[i] * c.x[j]).sum::<f64>() + k * (if i == j { 1.0 } else { 0.0 } - mean[i] * mean[j]);
		}
	}
	let u = DVec3::from(eigen(m).1[0]);
	let u = if u.dot(mean) < 0.0 { -u } else { u };
	// more than half a quarter turn away from what the cameras call up is no better guess than theirs
	if u.dot(mean) > 0.7 { u } else { mean }
}
/// The largest level surface that most of the cameras are above of.
fn floor(p: &[DVec3], c: &[Seen], up: DVec3) -> Option<(DVec3, DVec3)> {
	if p.len() < 6 {
		return None;
	}
	let place = c.iter().map(|c| c.place).sum::<DVec3>() / c.len() as f64;
	let thick = middle(p.iter().map(|q| q.distance(place)).collect()) * 0.012;
	let mut seed = 5u64;
	let mut roll = || { seed = seed.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f); ((seed >> 33) as usize) % p.len() };
	let on = |o: DVec3, n: DVec3| p.iter().copied().filter(|q| (*q - o).dot(n).abs() < thick).collect::<Vec<_>>();
	let mut best: (f64, Vec<DVec3>) = (0.0, Vec::new());
	for _ in 0..600 {
		let (a, b, d) = (p[roll()], p[roll()], p[roll()]);
		let Some(n) = (b - a).cross(d - a).try_normalize() else { continue };
		let n = if n.dot(up) < 0.0 { -n } else { n };
		if n.dot(up) < 0.9 || (place - a).dot(n) < thick * 3.0 {
			continue;
		}
		let l = on(a, n);
		let below = p.iter().filter(|q| (**q - a).dot(n) < -thick * 2.0).count();
		// a floor has things on it, not under it
		let s = l.len() as f64 - below as f64 * 1.5;
		if s > best.0 {
			best = (s, l);
		}
	}
	if best.1.len() < 5 || best.0 < p.len() as f64 * 0.12 {
		return None;
	}
	let (c, n) = plane(&best.1)?;
	let n = if n.dot(up) < 0.0 { -n } else { n };
	(n.dot(up) > 0.9).then_some((c, n))
}
/// On its feet by a guess: up from how the camera was held, the floor where most points lie level, the size from the
/// height people hold cameras at. True when there is a floor.
pub fn guess(t: &Tracking, tripod: bool) -> (Similar, bool) {
	let (c, p) = (cameras(t), points(t));
	if c.is_empty() {
		return (Similar::NONE, false);
	}
	let u = up(&c);
	let ahead = c[c.len() / 2].ahead;
	let place = c.iter().map(|c| c.place).sum::<DVec3>() / c.len() as f64;
	if tripod {
		let r = stand(u, ahead);
		return (Similar { r, s: 1.0, t: DVec3::Z * EYES - r * place }, false);
	}
	match floor(&p, &c, u) {
		Some((o, n)) => {
			let r = stand(n, ahead);
			let s = EYES / (r * (place - o)).z.max(1e-9);
			(Similar { r, s, t: -(r * o * s) }, true)
		}
		None => {
			let r = stand(u, ahead);
			let s = 5.0 / middle(p.iter().map(|q| q.distance(place)).collect()).max(1e-9);
			let mut z: Vec<f64> = p.iter().map(|q| (r * *q).z).collect();
			z.sort_by(f64::total_cmp);
			// (not the mean: one point that hardly moves in the film may lie a million units away)
			let mid = |f: fn(DVec3) -> f64| middle(p.iter().map(|q| f(r * *q)).collect());
			let mid = DVec3::new(mid(|q| q.x), mid(|q| q.y), 0.0);
			let low = z.get(z.len() / 20).copied().unwrap_or(0.0);
			(Similar { r, s, t: DVec3::new(mid.x, mid.y, low) * -s }, false)
		}
	}
}
/// What somebody knows about the place.
#[derive(Default)]
pub struct Known {
	/// three or more points on the floor
	pub floor: Vec<DVec3>,
	pub origin: Option<DVec3>,
	/// from the origin to here is this axis: 0 = x, 1 = y
	pub axis: Option<(DVec3, usize)>,
	/// two points and how far they are from each other
	pub length: Option<(DVec3, DVec3, f64)>,
}
pub fn settle(t: &Tracking, k: &Known) -> Result<Similar, String> {
	let mut m = Similar::NONE;
	if !k.floor.is_empty() {
		let (c, n) = plane(&k.floor).ok_or("the floor needs three points that are not in one line")?;
		let above = cameras(t).iter().filter(|c2| (c2.place - c).dot(n) > 0.0).count() * 2 >= t.cameras.len();
		let n = if above { n } else { -n };
		// what looked ahead still does
		let r = stand(n, DVec3::Y);
		m = Similar { r, s: 1.0, t: DVec3::Z * -(r * c).z };
	}
	if let Some((a, b, d)) = k.length {
		let now = m.on(a).distance(m.on(b));
		if now < 1e-9 || d <= 0.0 {
			return Err("the two points for the length are the same".into());
		}
		m = Similar { r: DMat3::IDENTITY, s: d / now, t: DVec3::ZERO }.after(&m);
	}
	if let Some(o) = k.origin {
		m = Similar { t: -m.on(o), ..Similar::NONE }.after(&m);
	}
	if let Some((p, axis)) = k.axis {
		let d = m.on(p) - k.origin.map_or(DVec3::ZERO, |o| m.on(o));
		let angle = d.y.atan2(d.x);
		if d.truncate().length() < 1e-9 {
			return Err("the point for the axis is right above the origin".into());
		}
		let want = if axis == 0 { 0.0 } else { std::f64::consts::FRAC_PI_2 };
		m = Similar { r: DMat3::from_rotation_z(want - angle), ..Similar::NONE }.after(&m);
	}
	Ok(m)
}

#[cfg(test)]
mod tests {
	use super::*;
	use r3d_core::{FilmCamera, Track};
	/// A room in its own size and turned about; the camera walks and looks round.
	fn room() -> Tracking {
		let world = Similar { r: DMat3::from_euler(glam::EulerRot::XYZ, 0.8, -1.9, 0.4), s: 0.07, t: DVec3::new(5.0, 1.0, -3.0) };
		let mut t = Tracking::default();
		let mut n = 0u64;
		let mut roll = || { n = n.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f); (n >> 33) as f64 / (1u64 << 31) as f64 };
		for i in 0..80 {
			let p = if i < 35 { DVec3::new(roll() * 6.0, roll() * 6.0, 0.0) } else { DVec3::new(roll() * 6.0, roll() * 6.0, roll() * 2.0) };
			t.tracks.push(Track { name: format!("T{i}"), solved: true, place: world.on(p).as_vec3(), ..Default::default() });
		}
		for i in 0..40 {
			let k = i as f64 / 40.0;
			let r = DMat3::from_rotation_z(-0.4 + k) * DMat3::from_rotation_x(1.2 + 0.1 * (k * 9.0).sin());
			let p = world.on(DVec3::new(3.0 + k, -3.0, 1.6));
			let m = Mat4::from_translation(p.as_vec3()) * Mat4::from_mat3((world.r * r).as_mat3());
			t.cameras.push(FilmCamera { frame: i + 1, matrix: m, error: 0.0 });
		}
		t
	}
	#[test]
	fn a_room_stands_by_itself() {
		let mut t = room();
		let (m, floor) = guess(&t, false);
		m.apply(&mut t);
		assert!(floor);
		assert!(t.tracks[..35].iter().all(|t| t.place.z.abs() < 0.01), "{:?}", t.tracks[..5].iter().map(|t| t.place).collect::<Vec<_>>());
		assert!(t.cameras.iter().all(|c| (c.matrix.w_axis.z - 1.6).abs() < 0.02));
		// it looks along +Y in the middle of the film
		let y = -t.cameras[20].matrix.z_axis;
		assert!(y.y > 0.8 && y.x.abs() < 0.01, "{y}");
		// and says so after somebody has said more
		let p = |i: usize| t.tracks[i].place.as_dvec3();
		let k = Known { floor: vec![p(0), p(1), p(2), p(3)], origin: Some(p(4)), axis: Some((p(5), 0)), length: Some((p(4), p(5), 3.0)) };
		let m = settle(&t, &k).unwrap();
		m.apply(&mut t);
		assert!(t.tracks[4].place.length() < 1e-4 && (t.tracks[5].place - glam::Vec3::X * 3.0).length() < 1e-2, "{} {}", t.tracks[4].place, t.tracks[5].place);
	}
}
