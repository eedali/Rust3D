//! Chains that reach for a point. Two bones have a closed solution; longer free chains bend more or less in the shape
//! they have; chains with limits, locks or stiffness use damped least squares.
use crate::constraint::arc;
use glam::{Mat3, Quat, Vec3};

/// New joints and how far every bone turned from where it was.
pub struct Reached {
	pub joints: Vec<Vec3>,
	pub turns: Vec<Quat>,
}
#[derive(Clone, Copy, Debug)]
pub struct Pole {
	pub at: Vec3,
	pub angle: f32,
}

/// Distance the end goes to: eased in before the chain is straight, so that it does not snap.
pub fn soften(d: f32, total: f32, soft: f32) -> f32 {
	let s = soft.clamp(0.0, 1.0) * total;
	if s <= 1e-9 {
		return d.min(total);
	}
	let a = total - s;
	if d <= a { d } else { a + s * (1.0 - (-(d - a) / s).exp()) }
}

/// Free chain. `joints` has one point more than there are bones; `len` are the lengths to use (they may be stretched);
/// `hinge` is the axis a straight chain bends about.
pub fn free(joints: &[Vec3], len: &[f32], goal: Vec3, pole: Option<Pole>, hinge: Vec3, soft: f32, iterations: usize) -> Reached {
	let n = len.len();
	let root = joints[0];
	let total: f32 = len.iter().sum();
	let way = goal - root;
	let dir = way.try_normalize().or((joints[n] - root).try_normalize()).unwrap_or(Vec3::Y);
	let old: Vec<Vec3> = (0..n).map(|i| (joints[i + 1] - joints[i]).normalize_or(Vec3::Y)).collect();
	// first turn the whole chain towards the goal
	let aim = match (joints[n] - root).try_normalize() {
		Some(e) => arc(e, dir, hinge),
		None => Quat::IDENTITY,
	};
	let mut dirs: Vec<Vec3> = old.iter().map(|d| aim * *d).collect();
	// the plane it bends in
	let mut normal = Vec3::ZERO;
	for i in 1..n {
		normal += dirs[i - 1].cross(dirs[i]);
	}
	let straight = normal.length() < 1e-4 && dirs.iter().all(|d| d.dot(dir) > 0.9999);
	let normal = if straight || normal.length() < 1e-6 { aim * hinge } else { normal };
	let normal = (normal - dir * dir.dot(normal)).normalize_or(dir.any_orthonormal_vector());
	let c = soften(way.length(), total, soft);
	if n == 2 {
		let (a, b) = (len[0], len[1]);
		let c = c.clamp((a - b).abs(), a + b).max(1e-6);
		let x = ((a * a + c * c - b * b) / (2.0 * c)).clamp(-a, a);
		let y = (a * a - x * x).max(0.0).sqrt();
		let mid = dir * x + dir.cross(normal) * y;
		dirs[0] = mid.normalize_or(dir);
		dirs[1] = (dir * c - mid).normalize_or(dir);
	} else if n > 2 {
		if c >= total * (1.0 - 1e-6) {
			dirs.fill(dir);
		} else {
			bend(&mut dirs, len, c, dir, normal, straight, iterations);
		}
	} else {
		dirs[0] = dir;
	}
	let mut turns = Vec::with_capacity(n);
	let mut q = aim;
	for i in 0..n {
		q = (arc(q * old[i], dirs[i], normal) * q).normalize();
		turns.push(q);
	}
	if let Some(p) = pole {
		let mut side = Vec3::ZERO;
		let mut at = Vec3::ZERO;
		for i in 0..n - 1 {
			at += dirs[i] * len[i];
			side += at - dir * dir.dot(at);
		}
		let side = if side.length() > 1e-5 * total { side } else { dir.cross(normal) };
		let want = p.at - root;
		let want = want - dir * dir.dot(want);
		if want.length() > 1e-6 * total && n > 1 {
			let r = Quat::from_axis_angle(dir, dir.dot(side.cross(want)).atan2(side.dot(want)) + p.angle);
			dirs.iter_mut().for_each(|d| *d = r * *d);
			turns.iter_mut().for_each(|t| *t = r * *t);
		}
	}
	let mut out = vec![root];
	for i in 0..n {
		out.push(out[i] + dirs[i] * len[i]);
	}
	Reached { joints: out, turns }
}
/// Bend every joint more or less by one factor until the end is `c` away from the root, then turn the end onto `dir`.
fn bend(dirs: &mut [Vec3], len: &[f32], c: f32, dir: Vec3, normal: Vec3, straight: bool, iterations: usize) {
	let n = dirs.len();
	let mut axes = vec![(Vec3::X, 0f32); n];
	for i in 1..n {
		// in the frame of the bone before, which is turned along
		let (axis, a) = if straight { (normal, 0.1) } else { Quat::from_rotation_arc(dirs[i - 1], dirs[i]).to_axis_angle() };
		axes[i] = (axis, a);
	}
	let first = dirs[0];
	let shape = |s: f32, out: &mut [Vec3]| -> Vec3 {
		let mut q = Quat::IDENTITY;
		// what undoes the chain up to here, so that axes can be used as they were measured
		let mut p = first * len[0];
		out[0] = first;
		for i in 1..n {
			let (a, w) = axes[i];
			// q takes the old frame of bone i-1 to its new one
			let axis = q * a;
			let d_old = if straight { q * first } else { q * dirs_at(&axes, first, i) };
			let d = Quat::from_axis_angle(axis, w * s - if straight { 0.0 } else { w }) * d_old;
			q = Quat::from_axis_angle(axis, w * s - if straight { 0.0 } else { w }) * q;
			out[i] = d.normalize_or(first);
			p += out[i] * len[i];
		}
		p
	};
	let widest = axes[1..].iter().map(|a| a.1.abs()).fold(1e-6, f32::max);
	let mut tmp = vec![Vec3::ZERO; n];
	let (mut lo, mut hi) = (0.0, if straight { std::f32::consts::TAU / (n as f32 * widest) } else { std::f32::consts::PI / widest });
	// the first factor that is bent enough: the shape nearest to straight
	let mut found = false;
	let steps = 24;
	let mut last = 0.0;
	for k in 1..=steps {
		let s = hi * k as f32 / steps as f32;
		if shape(s, &mut tmp).length() <= c {
			(lo, hi) = (last, s);
			found = true;
			break;
		}
		last = s;
	}
	if found {
		for _ in 0..40 {
			let m = 0.5 * (lo + hi);
			if shape(m, &mut tmp).length() > c { lo = m } else { hi = m }
		}
		let e = shape(0.5 * (lo + hi), &mut tmp);
		let r = arc(e.normalize_or(dir), dir, normal);
		dirs.iter_mut().zip(&tmp).for_each(|(d, t)| *d = r * *t);
		return;
	}
	fabrik(dirs, len, dir * c, iterations.max(64));
}
fn dirs_at(axes: &[(Vec3, f32)], first: Vec3, i: usize) -> Vec3 {
	let mut d = first;
	for a in &axes[1..=i] {
		d = Quat::from_axis_angle(a.0, a.1) * d;
	}
	d
}
/// Aristidou and Lasenby, "FABRIK: A fast, iterative solver for the Inverse Kinematics problem", 2011.
fn fabrik(dirs: &mut [Vec3], len: &[f32], goal: Vec3, iterations: usize) {
	let n = dirs.len();
	let mut p = vec![Vec3::ZERO; n + 1];
	for i in 0..n {
		p[i + 1] = p[i] + dirs[i] * len[i];
	}
	let total: f32 = len.iter().sum();
	for _ in 0..iterations {
		if p[n].distance(goal) < 1e-6 * total {
			break;
		}
		p[n] = goal;
		for i in (0..n).rev() {
			p[i] = p[i + 1] + (p[i] - p[i + 1]).normalize_or(dirs[i]) * len[i];
		}
		p[0] = Vec3::ZERO;
		for i in 0..n {
			p[i + 1] = p[i] + (p[i + 1] - p[i]).normalize_or(dirs[i]) * len[i];
		}
	}
	for i in 0..n {
		dirs[i] = (p[i + 1] - p[i]).normalize_or(dirs[i]);
	}
}

/// How a joint may turn, about its own rest axes (angles in the order X, Y, Z).
#[derive(Clone, Copy, Debug)]
pub struct Joint {
	/// the joint before it, which has a smaller number; `usize::MAX` for the first
	pub parent: usize,
	/// place in the frame of the joint before; for the first its place in space
	pub at: Vec3,
	/// rest turn relative to the joint before; for the first its turn in space
	pub rest: Quat,
	/// present turn from rest
	pub now: Quat,
	pub lock: [bool; 3],
	pub limit: Option<(Vec3, Vec3)>,
	pub stiffness: Vec3,
}
impl Joint {
	fn angles(&self) -> bool {
		self.limit.is_some() || self.lock.iter().any(|l| *l)
	}
}
/// A point fixed to a joint, and where it should go.
#[derive(Clone, Copy, Debug)]
pub struct End {
	pub joint: usize,
	pub arm: Vec3,
	pub goal: Vec3,
}
/// Places and turned frames of all joints.
pub fn frames(joints: &[Joint], now: impl Fn(usize) -> Quat) -> Vec<(Vec3, Quat)> {
	let mut out: Vec<(Vec3, Quat)> = Vec::with_capacity(joints.len());
	for (i, j) in joints.iter().enumerate() {
		let (p, f) = if j.parent == usize::MAX { (Vec3::ZERO, Quat::IDENTITY) } else { out[j.parent] };
		out.push((p + f * j.at, f * j.rest * now(i)));
	}
	out
}
/// Damped least squares on the joint angles (Wampler 1986; Buss 2004), for any number of ends on a tree of joints, with
/// angles kept inside their limits. Returns the turns from rest.
pub fn limited(joints: &[Joint], ends: &[End], iterations: usize) -> Vec<Quat> {
	let (n, m) = (joints.len(), 3 * ends.len());
	let total: f32 = (joints.iter().filter(|j| j.parent != usize::MAX).map(|j| j.at.length()).sum::<f32>() + ends.iter().map(|e| e.arm.length()).sum::<f32>()).max(1e-6);
	let turn = |e: Vec3| Quat::from_rotation_z(e.z) * Quat::from_rotation_y(e.y) * Quat::from_rotation_x(e.x);
	let mut now: Vec<Quat> = joints.iter().map(|j| j.now).collect();
	let mut e: Vec<Vec3> = joints.iter().map(|j| r3d_core::mat_euler(Mat3::from_quat(j.now), r3d_core::RotationMode::Xyz)).collect();
	let clamp = |j: &Joint, e: &mut Vec3| {
		if let Some((lo, hi)) = j.limit {
			for a in 0..3 {
				if !j.lock[a] {
					e[a] = e[a].clamp(lo[a], hi[a].max(lo[a]));
				}
			}
		}
	};
	for i in 0..n {
		if joints[i].angles() {
			clamp(&joints[i], &mut e[i]);
			now[i] = turn(e[i]);
		}
	}
	// which ends a joint moves
	let moves: Vec<Vec<bool>> = ends
		.iter()
		.map(|x| {
			let mut on = vec![false; n];
			let mut k = x.joint;
			while k != usize::MAX {
				on[k] = true;
				k = joints[k].parent;
			}
			on
		})
		.collect();
	let mut best = (f32::MAX, now.clone());
	let mut damp = 0.05 * total;
	let mut stuck = 0;
	let mut a = vec![0f32; m * m];
	let mut col: Vec<(usize, usize, f32)> = Vec::with_capacity(3 * n);
	let mut num: Vec<f32> = Vec::with_capacity(3 * n * m);
	for it in 0..=iterations {
		let f = frames(joints, |i| now[i]);
		let tips: Vec<Vec3> = ends.iter().map(|x| f[x.joint].0 + f[x.joint].1 * x.arm).collect();
		let errs: Vec<Vec3> = ends.iter().zip(&tips).map(|(x, p)| x.goal - *p).collect();
		let d = errs.iter().map(|e| e.length_squared()).sum::<f32>().sqrt();
		if d < best.0 {
			stuck = if best.0 - d < 1e-4 * best.0 { stuck + 1 } else { 0 };
			best = (d, now.clone());
			damp = (damp * 0.6).max(1e-4 * total);
		} else {
			damp = (damp * 2.0).min(total);
			stuck += 1;
		}
		if d < 1e-5 * total || stuck > 12 || it == iterations {
			break;
		}
		let err: Vec<f32> = errs.iter().flat_map(|e| e.clamp_length_max(0.4 * total).to_array()).collect();
		// columns of the Jacobian, each with its weight
		col.clear();
		num.clear();
		for (i, j) in joints.iter().enumerate() {
			let (o, turned) = f[i];
			let axes = if j.angles() {
				let base = turned * now[i].inverse();
				let z = Quat::from_rotation_z(e[i].z);
				[base * (z * (Quat::from_rotation_y(e[i].y) * Vec3::X)), base * (z * Vec3::Y), base * Vec3::Z]
			} else {
				[turned * Vec3::X, turned * Vec3::Y, turned * Vec3::Z]
			};
			for k in 0..3 {
				if j.lock[k] {
					continue;
				}
				let from = num.len();
				for (x, p) in tips.iter().enumerate() {
					num.extend(if moves[x][i] { axes[k].cross(*p - o) } else { Vec3::ZERO }.to_array());
				}
				if let Some((lo, hi)) = j.limit {
					let g: f32 = num[from..].iter().zip(&err).map(|(a, b)| a * b).sum();
					if (e[i][k] <= lo[k] + 1e-6 && g < 0.0) || (e[i][k] >= hi[k] - 1e-6 && g > 0.0) {
						num.truncate(from);
						continue;
					}
				}
				col.push((i, k, (1.0 - j.stiffness[k].clamp(0.0, 0.999)).powi(2)));
			}
		}
		a.fill(0.0);
		for (c, (_, _, w)) in num.chunks_exact(m).zip(&col) {
			for r in 0..m {
				let v = c[r] * w;
				for k in 0..=r {
					a[r * m + k] += v * c[k];
				}
			}
		}
		(0..m).for_each(|r| a[r * m + r] += damp * damp);
		let Some(y) = cholesky(&mut a, m, err) else { break };
		let mut step = vec![Vec3::ZERO; n];
		for (c, (i, k, w)) in num.chunks_exact(m).zip(&col) {
			step[*i][*k] = (w * c.iter().zip(&y).map(|(a, b)| a * b).sum::<f32>()).clamp(-0.6, 0.6);
		}
		for i in 0..n {
			if joints[i].angles() {
				e[i] += step[i];
				clamp(&joints[i], &mut e[i]);
				now[i] = turn(e[i]);
			} else if step[i] != Vec3::ZERO {
				now[i] = (now[i] * Quat::from_scaled_axis(step[i])).normalize();
			}
		}
	}
	best.1
}
/// Solve a small symmetric system in place; only the lower half of `a` is read.
fn cholesky(a: &mut [f32], n: usize, mut b: Vec<f32>) -> Option<Vec<f32>> {
	for j in 0..n {
		for i in j..n {
			let s: f32 = (0..j).map(|k| a[i * n + k] * a[j * n + k]).sum();
			let v = a[i * n + j] - s;
			a[i * n + j] = if i == j {
				if v <= 0.0 || !v.is_finite() {
					return None;
				}
				v.sqrt()
			} else {
				v / a[j * n + j]
			};
		}
	}
	for i in 0..n {
		let s: f32 = (0..i).map(|k| a[i * n + k] * b[k]).sum();
		b[i] = (b[i] - s) / a[i * n + i];
	}
	for i in (0..n).rev() {
		let s: f32 = (i + 1..n).map(|k| a[k * n + i] * b[k]).sum();
		b[i] = (b[i] - s) / a[i * n + i];
	}
	Some(b)
}

#[cfg(test)]
mod tests {
	use super::*;
	fn chain(n: usize, bent: f32) -> (Vec<Vec3>, Vec<f32>) {
		let mut p = vec![Vec3::new(0.3, -0.2, 0.1)];
		let mut q = Quat::from_rotation_x(0.4);
		for i in 0..n {
			q *= Quat::from_rotation_x(if i > 0 { bent } else { 0.0 });
			p.push(p[i] + q * Vec3::Y * (1.0 + 0.2 * i as f32));
		}
		let l = (0..n).map(|i| p[i].distance(p[i + 1])).collect();
		(p, l)
	}
	fn check(r: &Reached, p: &[Vec3], l: &[f32], goal: Vec3, tol: f32) {
		let n = l.len();
		let total: f32 = l.iter().sum();
		assert_eq!(r.joints[0], p[0]);
		for i in 0..n {
			assert!((r.joints[i].distance(r.joints[i + 1]) - l[i]).abs() < 1e-4);
			let u = r.turns[i] * (p[i + 1] - p[i]).normalize();
			assert!(u.distance((r.joints[i + 1] - r.joints[i]).normalize()) < 2e-3, "bone {i} {u}");
		}
		let d = (goal - p[0]).length();
		let want = if d > total { p[0] + (goal - p[0]) / d * total } else { goal };
		assert!(r.joints[n].distance(want) < tol, "{} from the goal", r.joints[n].distance(want));
	}
	#[test]
	fn reaches_what_can_be_reached() {
		let h = |i: i64| r3d_anim::curve::hash(i) as f32;
		for n in 1..9 {
			for bent in [0.0, 0.3, -0.5, 1.2] {
				let (p, l) = chain(n, bent);
				let total: f32 = l.iter().sum();
				for k in 0..60 {
					let v = Vec3::new(h(k * 3), h(k * 3 + 1), h(k * 3 + 2)).normalize();
					let r = if n == 1 { l[0] * 2.0 } else { total * (0.35 + 0.8 * (h(k + 777) * 0.5 + 0.5)) };
					let goal = p[0] + v * r;
					let pole = (k % 2 == 0).then_some(Pole { at: p[0] + Vec3::new(3.0, -9.0, 4.0), angle: 0.0 });
					check(&free(&p, &l, goal, pole, Vec3::X, 0.0, 64), &p, &l, goal, 2e-3 * total);
				}
			}
		}
	}
	#[test]
	fn two_bones_follow_the_cosine_rule_and_the_pole() {
		let (p, l) = chain(2, 0.7);
		let goal = p[0] + Vec3::new(1.0, 0.5, 1.0);
		let pole = p[0] + Vec3::new(0.0, 0.0, 8.0);
		let r = free(&p, &l, goal, Some(Pole { at: pole, angle: 0.0 }), Vec3::X, 0.0, 1);
		let c = (goal - p[0]).length();
		let want = ((l[0] * l[0] + l[1] * l[1] - c * c) / (2.0 * l[0] * l[1])).acos();
		let got = (r.joints[0] - r.joints[1]).angle_between(r.joints[2] - r.joints[1]);
		assert!((want - got).abs() < 1e-4, "{want} {got}");
		// the knee lies in the plane of root, goal and pole, on the side of the pole
		let n = (goal - p[0]).cross(pole - p[0]).normalize();
		let k = r.joints[1] - p[0];
		assert!(k.dot(n).abs() < 1e-5 && k.dot(n.cross(goal - p[0])) > 0.0);
		// a quarter turn of the pole angle takes it out of the plane
		let q = free(&p, &l, goal, Some(Pole { at: pole, angle: std::f32::consts::FRAC_PI_2 }), Vec3::X, 0.0, 1);
		assert!((q.joints[1] - p[0]).dot(n).abs() > 0.3);
	}
	#[test]
	fn soft_goal_never_straightens() {
		assert_eq!(soften(0.5, 1.0, 0.2), 0.5);
		let mut last = 0.0;
		for i in 0..200 {
			let d = soften(i as f32 * 0.02, 1.0, 0.2);
			assert!(d >= last && d <= 1.0);
			last = d;
		}
	}
	fn joints(n: usize) -> Vec<Joint> {
		(0..n).map(|i| Joint { parent: i.wrapping_sub(1), at: if i > 0 { Vec3::Y } else { Vec3::ZERO }, rest: Quat::IDENTITY, now: Quat::from_rotation_x(0.1), lock: [false; 3], limit: None, stiffness: Vec3::ZERO }).collect()
	}
	fn solve(j: &[Joint], goal: Vec3, n: usize) -> (Vec<Quat>, Vec3) {
		let t = limited(j, &[End { joint: j.len() - 1, arm: Vec3::Y, goal }], n);
		let (p, f) = *frames(j, |i| t[i]).last().unwrap();
		(t, p + f * Vec3::Y)
	}
	#[test]
	fn limits_and_locks_hold() {
		let mut j = joints(4);
		let goal = Vec3::new(1.2, 1.5, 1.4);
		assert!(solve(&j, goal, 200).1.distance(goal) < 1e-3);
		// hinges about X only after a free root
		for k in &mut j[1..] {
			k.lock = [false, true, true];
			k.limit = Some((Vec3::splat(0.0), Vec3::new(1.0, 0.0, 0.0)));
		}
		let (t, p) = solve(&j, goal, 300);
		assert!(p.distance(goal) < 1e-2, "{p}");
		for t in &t[1..] {
			let (a, w) = t.to_axis_angle();
			assert!(w < 1e-3 || (a.x > 0.999 && w <= 1.0 + 1e-4), "{a} {w}");
		}
		// stiff joints move less
		let mut j = joints(3);
		j[0].stiffness = Vec3::splat(0.95);
		let (s, _) = solve(&j, Vec3::new(0.0, 1.8, 1.8), 200);
		j[0].stiffness = Vec3::ZERO;
		let (f, _) = solve(&j, Vec3::new(0.0, 1.8, 1.8), 200);
		assert!(s[0].angle_between(Quat::from_rotation_x(0.1)) < f[0].angle_between(Quat::from_rotation_x(0.1)));
	}
}
