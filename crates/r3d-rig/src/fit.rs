//! Finding the joints of a standing figure from its surface alone: planes are laid through it, and what they cut
//! shows where legs, neck and arms begin. Works for figures in T and A pose; what it is not sure of is left out.
use glam::{Vec2, Vec3};
use rayon::prelude::*;
use std::collections::BTreeMap;

pub struct Fit {
	/// Angle about Z from a figure that looks along -Y to this one
	pub facing: f32,
	/// Point on the ground between the feet
	pub ground: Vec3,
	pub height: f32,
	/// Joints relative to `ground`, for a figure that looks along -Y; the left side and the middle
	pub points: BTreeMap<String, Vec3>,
}
/// One connected part of a cut: its box in the plane. `x` is the axis the parts are told apart on.
#[derive(Clone, Copy, Debug)]
struct Piece {
	lo: Vec2,
	hi: Vec2,
}
impl Piece {
	fn mid(&self) -> Vec2 {
		(self.lo + self.hi) * 0.5
	}
	fn size(&self) -> Vec2 {
		self.hi - self.lo
	}
	fn has(&self, x: f32) -> bool {
		self.lo.x <= x && self.hi.x >= x
	}
}
type Tri = [Vec3; 3];
/// The parts a plane cuts out, in rising order. Cut by Z: x is X and y is Y. Cut by X: x is Z and y is Y.
fn cut(tris: &[Tri], axis: usize, at: f32) -> Vec<Piece> {
	let flat = |p: Vec3| if axis == 2 { Vec2::new(p.x, p.y) } else { Vec2::new(p.z, p.y) };
	let mut l: Vec<Piece> = Vec::new();
	for t in tris {
		let d = t.map(|p| p[axis] - at);
		if d.iter().all(|d| *d > 0.0) || d.iter().all(|d| *d <= 0.0) {
			continue;
		}
		let mut s = Piece { lo: Vec2::MAX, hi: Vec2::MIN };
		for i in 0..3 {
			let j = (i + 1) % 3;
			if (d[i] > 0.0) != (d[j] > 0.0) {
				let p = flat(t[i].lerp(t[j], d[i] / (d[i] - d[j])));
				(s.lo, s.hi) = (s.lo.min(p), s.hi.max(p));
			}
		}
		l.push(s);
	}
	l.sort_by(|a, b| a.lo.x.total_cmp(&b.lo.x));
	let mut out: Vec<Piece> = Vec::new();
	for s in l {
		match out.last_mut() {
			Some(o) if s.lo.x <= o.hi.x + 1e-6 => (o.lo, o.hi) = (o.lo.min(s.lo), o.hi.max(s.hi)),
			_ => out.push(s),
		}
	}
	out
}
fn bounds(t: &[Tri]) -> (Vec3, Vec3) {
	t.iter().flatten().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(*p), b.max(*p)))
}
fn spin(p: Vec3, quarter: i32) -> Vec3 {
	match quarter.rem_euclid(4) {
		1 => Vec3::new(-p.y, p.x, p.z),
		2 => Vec3::new(-p.x, -p.y, p.z),
		3 => Vec3::new(p.y, -p.x, p.z),
		_ => p,
	}
}

/// `facing`: direction the figure looks in, in radians from -Y; found from its feet when it is not given.
pub fn fit(mut tris: Vec<Tri>, facing: Option<f32>) -> Option<Fit> {
	let (lo, hi) = bounds(&tris);
	let h = hi.z - lo.z;
	if !(h > 0.0 && h.is_finite()) {
		return None;
	}
	let angle = match facing {
		Some(a) => {
			let q = glam::Quat::from_rotation_z(-a);
			tris.iter_mut().flatten().for_each(|p| *p = q * *p);
			a
		}
		None => {
			// the arms spread along X, and the toes point forwards
			let mut turned = 0;
			if hi.y - lo.y > (hi.x - lo.x) * 1.15 {
				tris.iter_mut().flatten().for_each(|p| *p = spin(*p, -1));
				turned = 1;
			}
			let deep = |z: f32| {
				let c = cut(&tris, 2, lo.z + z * h);
				let b = c.iter().fold((f32::MAX, f32::MIN), |b, p| (b.0.min(p.lo.y), b.1.max(p.hi.y)));
				(!c.is_empty()).then_some(b)
			};
			if let (Some(foot), Some(leg)) = (deep(0.012), deep(0.075))
				&& foot.0 + foot.1 - leg.0 - leg.1 > 0.02 * h
			{
				tris.iter_mut().flatten().for_each(|p| *p = spin(*p, 2));
				turned += 2;
			}
			turned as f32 * std::f32::consts::FRAC_PI_2
		}
	};
	let (lo, hi) = bounds(&tris);
	// the head is in the middle whatever the hands do: the first cut from above that is one part, below ears and horns
	let one = (0..18).find_map(|i| Some(cut(&tris, 2, lo.z + (0.97 - 0.01 * i as f32) * h)).filter(|c| c.len() == 1 && c[0].size().x > 0.05 * h));
	let half = (lo.x + hi.x) * 0.5;
	let top = one.unwrap_or_else(|| cut(&tris, 2, lo.z + 0.95 * h));
	let cx = top.iter().find(|p| p.has(half)).or(top.iter().max_by(|a, b| a.size().x.total_cmp(&b.size().x))).map_or(half, |p| p.mid().x);
	const N: usize = 256;
	let step = h / N as f32;
	let rows: Vec<Vec<Piece>> = (0..N).into_par_iter().map(|i| cut(&tris, 2, lo.z + (i as f32 + 0.5) * step)).collect();
	let row = |z: f32| &rows[((z * N as f32) as usize).min(N - 1)];
	let middle = |i: usize| rows[i].iter().find(|p| p.has(cx)).copied();
	let mut pts: BTreeMap<String, Vec3> = BTreeMap::new();
	let mut cy = (lo.y + hi.y) * 0.5;
	let at = |x: f32, y: f32, z: f32| Vec3::new(x - cx, y, z * h);

	// neck: going down, the head gets wider, then thinner, and the shoulders end it
	let mut most = 0f32;
	let mut neck: Option<(usize, f32)> = None;
	for i in (N / 3..N - 2).rev() {
		let Some(p) = middle(i) else { continue };
		let w = p.size().x;
		match neck {
			Some((_, t)) if w > t * 1.35 => break,
			Some((_, t)) if w >= t => {}
			_ if w < most * 0.92 => neck = Some((i, w)),
			_ => most = most.max(w),
		}
	}
	if let Some((i, _)) = neck {
		let p = middle(i).unwrap();
		let z = i as f32 / N as f32;
		// thin over some height: the lower end of it is where it bends
		let low = (0..i).rev().take_while(|k| middle(*k).is_some_and(|q| q.size().x < p.size().x * 1.15)).last().map_or(z, |k| k as f32 / N as f32);
		let base = low.min(z).max(z - 0.05);
		pts.insert("neck".into(), at(cx, p.mid().y + 0.1 * p.size().y, base));
		pts.insert("head".into(), at(cx, p.mid().y, z + 0.022));
		pts.insert("top".into(), at(cx, p.mid().y, 1.0));
	}
	// legs: two parts until they meet
	let leg = |z: f32| row(z).iter().filter(|p| p.lo.x > cx - 0.004 * h && p.mid().x - cx < 0.25 * h).min_by(|a, b| a.lo.x.total_cmp(&b.lo.x)).copied();
	let apart = |i: usize| !rows[i].iter().any(|p| p.lo.x < cx - 0.008 * h && p.hi.x > cx + 0.008 * h);
	let crotch = (N / 5..N * 3 / 4).find(|i| !apart(*i)).map(|i| i as f32 / N as f32).filter(|z| *z > 0.28 && *z < 0.62);
	// short legs under a big body; not thighs that touch, above which there would be too much of a body
	let crotch = crotch.or_else(|| {
		let c = (N / 10..N * 7 / 25).rev().find(|i| apart(*i)).map(|i| (i + 1) as f32 / N as f32)?;
		neck.filter(|n| n.0 as f32 / N as f32 - c < 0.48).map(|_| c)
	});
	if let (Some(c), Some(shank)) = (crotch, leg(0.075)) {
		// the thinnest place above the foot
		let thin = (10..36).filter_map(|i| Some((i, leg((i as f32 + 0.5) / N as f32)?))).min_by(|a, b| (a.1.size().x * a.1.size().y).total_cmp(&(b.1.size().x * b.1.size().y)));
		let ankle_z = thin.map_or(0.05, |t| (t.0 as f32 / N as f32).clamp(0.035, 0.065));
		let a = leg(ankle_z.max(0.045)).unwrap_or(shank).mid();
		cy = a.y;
		pts.insert("ankle".into(), at(a.x, a.y, ankle_z));
		if let Some(t) = leg(c - 0.03) {
			let z = c + 0.03;
			pts.insert("hips".into(), at(cx, middle((z * N as f32) as usize).map_or(a.y, |p| p.mid().y), c + 0.055));
			pts.insert("hip".into(), at(t.mid().x, t.mid().y, z));
			let kz = ankle_z + (z - ankle_z) * 0.51;
			if let Some(k) = leg(kz) {
				// the joint is a little in front of the middle
				pts.insert("knee".into(), at(k.mid().x, k.mid().y - 0.008 * h, kz));
			}
		}
		if let Some(f) = leg(0.012) {
			let long = f.size().y;
			if long > 0.06 * h {
				let (x, front) = (f.mid().x, f.lo.y);
				pts.insert("ball".into(), at(x, front + 0.3 * long, 0.014));
				pts.insert("toe".into(), at(x, front + 0.02 * long, 0.01));
				pts.insert("heel".into(), at(x, f.hi.y, 0.0));
			}
		}
	}
	// arms: from the finger tips inwards until the body begins
	const M: usize = 160;
	let reach = hi.x - cx;
	if reach > 0.25 * h {
		let cols: Vec<Vec<Piece>> = (0..M).into_par_iter().map(|i| cut(&tris, 0, cx + reach * (i as f32 + 0.5) / M as f32)).collect();
		let mut line: Vec<(f32, Piece)> = Vec::new();
		for i in (0..M - 1).rev() {
			let x = reach * (i as f32 + 0.5) / M as f32;
			let next = match line.last() {
				None => cols[i].iter().max_by(|a, b| a.size().x.total_cmp(&b.size().x)),
				Some((_, l)) => cols[i].iter().filter(|p| p.lo.x < l.hi.x + 0.02 * h && p.hi.x > l.lo.x - 0.02 * h).min_by(|a, b| (a.mid().x - l.mid().x).abs().total_cmp(&(b.mid().x - l.mid().x).abs())),
			};
			let Some(p) = next else { break };
			let usual = {
				let mut s: Vec<f32> = line.iter().rev().take(M / 3).map(|l| l.1.size().x).collect();
				s.sort_by(f32::total_cmp);
				s.get(s.len() / 2).copied().unwrap_or(f32::MAX)
			};
			if line.len() > M / 4 && p.size().x > usual * 1.9 {
				break;
			}
			line.push((x, *p));
		}
		line.reverse();
		let way: Vec<Vec3> = line.iter().map(|(x, p)| Vec3::new(*x, p.mid().y, p.mid().x - lo.z)).collect();
		let mut len = vec![0f32];
		way.windows(2).for_each(|w| len.push(len.last().unwrap() + w[0].distance(w[1])));
		let total = *len.last().unwrap();
		if total > 0.25 * h && total < 0.7 * h {
			let spot = |d: f32| {
				let i = len.partition_point(|l| *l < d).clamp(1, way.len() - 1);
				way[i - 1].lerp(way[i], ((d - len[i - 1]) / (len[i] - len[i - 1]).max(1e-9)).clamp(0.0, 1.0))
			};
			let thick = |i: usize| line[i].1.size().x * line[i].1.size().y;
			// the joint is above the armpit; the wrist is where the arm is thinnest
			let wrist = (0..way.len()).filter(|i| (0.66..0.84).contains(&(len[*i] / total))).min_by(|a, b| thick(*a).total_cmp(&thick(*b))).map_or(0.756 * total, |i| len[i]);
			let wrist = if thick(len.partition_point(|l| *l < wrist).min(way.len() - 1)) < 0.9 * thick(len.partition_point(|l| *l < 0.6 * total).min(way.len() - 1)) { wrist } else { 0.756 * total };
			for (n, d) in [("elbow", 0.02 * total + (wrist - 0.02 * total) * 0.53), ("wrist", wrist), ("tip", total)] {
				pts.insert(n.into(), spot(d));
			}
			// the cuts near the body are lopsided: go on in a straight line from the clean part of the arm
			let (a, b) = (spot(0.32 * total), spot(0.14 * total));
			pts.insert("shoulder".into(), b + (b - a).normalize_or(Vec3::ZERO) * 0.07 * total);
		}
	}
	let ground = Vec3::new(cx, cy, lo.z);
	pts.values_mut().for_each(|p| p.y -= cy);
	Some(Fit { facing: angle, ground: glam::Quat::from_rotation_z(angle) * ground, height: h, points: pts })
}
