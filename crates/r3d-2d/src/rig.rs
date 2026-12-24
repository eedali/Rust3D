//! Bending drawings: bones with blended weights, lattices, cages, puppet pins, bending along a path.
use crate::eval::Ctx;
use crate::geo;
use r3d_core::glam::{Mat4, Vec2, Vec3, Vec3Swizzles, Vec4Swizzles};
use r3d_core::{Armature, Document, Id, Lattice, Object, Stroke};
use rustc_hash::FxHashMap;

/// Movement of a posed bone away from its rest, in armature space.
pub fn bone_change(c: &Ctx, o: Id<Object>, bone: &str) -> Option<Mat4> {
	let arm = c.doc.armatures.get(c.doc.objects.get(o)?.data_id::<Armature>()?)?;
	let b = arm.bone(bone)?;
	if arm.rest_position {
		return Some(Mat4::IDENTITY);
	}
	if let Some(m) = c.world.and_then(|w| w.poses.get(&o)).and_then(|p| p.get(bone)) {
		return Some(*m * b.rest().inverse());
	}
	Some(posed(c.doc, o, arm, bone, 0) * b.rest().inverse())
}
/// Plain forward kinematics, for when nobody has solved the pose with its constraints.
fn posed(doc: &Document, o: Id<Object>, a: &Armature, bone: &str, depth: u32) -> Mat4 {
	let Some(b) = a.bone(bone).filter(|_| depth < 256) else { return Mat4::IDENTITY };
	let own = doc.objects.get(o).and_then(|x| x.pose.get(bone)).map_or(Mat4::IDENTITY, |p| p.matrix());
	let up = if b.parent.is_empty() { Mat4::IDENTITY } else { a.bone(&b.parent).map_or(Mat4::IDENTITY, |p| posed(doc, o, a, &b.parent, depth + 1) * p.rest().inverse()) };
	up * b.rest() * own
}

/// One bone as the drawing sees it.
pub struct Limb {
	pub name: String,
	pub head: Vec2,
	pub tail: Vec2,
	/// movement in the space of the drawing
	pub m: Mat4,
	turn: Vec2,
	shift: Vec2,
	stretch: [Vec2; 2],
}
/// Deforming bones of an armature; `to` leads from the armature to the space the points are in.
pub fn limbs(c: &Ctx, o: Id<Object>, to: Mat4) -> Vec<Limb> {
	let Some(arm) = c.doc.objects.get(o).and_then(|x| x.data_id::<Armature>()).and_then(|a| c.doc.armatures.get(a)) else { return Vec::new() };
	let back = to.inverse();
	arm.bones
		.iter()
		.filter(|b| b.deform)
		.map(|b| {
			let m = to * bone_change(c, o, &b.name).unwrap_or(Mat4::IDENTITY) * back;
			let (x, y) = (m.x_axis.xy(), m.y_axis.xy());
			// nearest turn in the plane, and what is left of the matrix as stretch
			let turn = Vec2::new(x.x + y.y, x.y - y.x).normalize_or(Vec2::X);
			let un = |v: Vec2| Vec2::new(turn.dot(v), turn.perp_dot(v));
			Limb { name: b.name.clone(), head: to.transform_point3(b.head).xy(), tail: to.transform_point3(b.tail).xy(), m, turn, shift: m.w_axis.xy(), stretch: [un(x), un(y)] }
		})
		.collect()
}
/// Weights from the distance to the bones: the nearest wins, neighbours share the joint. At most three bones per point.
pub fn auto_weights(p: Vec2, limbs: &[Limb], falloff: f32) -> Vec<f32> {
	let mut d: Vec<f32> = limbs.iter().map(|l| geo::seg_dist(p, l.head, l.tail).0).collect();
	let mut sorted = d.clone();
	sorted.sort_by(f32::total_cmp);
	let near = sorted[0].max(1e-6);
	let last = sorted.get(3).copied().unwrap_or(f32::MAX);
	d.iter_mut().for_each(|x| *x = if *x >= last { 0.0 } else { (near / x.max(near)).powf(falloff.max(0.5)) });
	let sum: f32 = d.iter().sum::<f32>().max(1e-12);
	d.iter_mut().for_each(|x| *x /= sum);
	d
}
/// Blend of bone movements at a point. Turning is blended about its true centre (dual complex numbers: Matsuda and
/// Kaji, "Anti-commutative dual complex numbers and 2D rigid transformation", 2014), so that joints do not collapse.
pub fn skin(p: Vec3, limbs: &[Limb], w: &dyn Fn(usize) -> f32, keep_volume: bool) -> Vec3 {
	let mut sum = 0.0;
	if !keep_volume {
		let mut q = Vec3::ZERO;
		for (i, l) in limbs.iter().enumerate() {
			let w = w(i);
			if w > 0.0 {
				q += l.m.transform_point3(p) * w;
				sum += w;
			}
		}
		return if sum > 1e-6 { q / sum } else { p };
	}
	let half = |t: Vec2| {
		let h = Vec2::new(1.0 + t.x, t.y);
		if h.length_squared() > 1e-12 { h.normalize() } else { Vec2::Y }
	};
	let conj = |z: Vec2| Vec2::new(z.x, -z.y);
	let (mut z, mut e, mut s) = (Vec2::ZERO, Vec2::ZERO, [Vec2::ZERO; 2]);
	let mut first: Option<Vec2> = None;
	for (i, l) in limbs.iter().enumerate() {
		let w = w(i);
		if w <= 0.0 {
			continue;
		}
		let mut h = half(l.turn);
		match first {
			Some(f) if f.dot(h) < 0.0 => h = -h,
			None => first = Some(h),
			_ => {}
		}
		z += h * w;
		e += l.shift.rotate(conj(h)) * w;
		s[0] += l.stretch[0] * w;
		s[1] += l.stretch[1] * w;
		sum += w;
	}
	let n = z.length_squared();
	if sum <= 1e-6 || n <= 1e-12 {
		return p;
	}
	let q = (s[0] * p.x + s[1] * p.y) / sum;
	let r = z.rotate(z) / n;
	(q.rotate(r) + e.rotate(z) / n).extend(p.z)
}

/// Shift of a point by a lattice, in the lattice's own space (a cube of side 1).
pub fn lattice(l: &Lattice, p: Vec3) -> Vec3 {
	let d = l.dims();
	if l.points.len() != d[0] * d[1] * d[2] {
		return Vec3::ZERO;
	}
	let kind = match l.interpolation.as_str() {
		"linear" => 0,
		"cardinal" => 1,
		"catmull_rom" => 2,
		_ => 3,
	};
	let along = |x: f32, n: usize| -> ([f32; 4], isize) {
		if n < 2 {
			return ([0.0, 1.0, 0.0, 0.0], 0);
		}
		let t = ((x + 0.5) * (n - 1) as f32).clamp(0.0, (n - 1) as f32);
		let i = (t.floor() as usize).min(n - 2);
		let u = t - i as f32;
		let (u2, u3) = (u * u, u * u * u);
		let hermite = |k: f32| [-k * u3 + 2.0 * k * u2 - k * u, (2.0 - k) * u3 + (k - 3.0) * u2 + 1.0, (k - 2.0) * u3 + (3.0 - 2.0 * k) * u2 + k * u, k * u3 - k * u2];
		let w = match kind {
			0 => [0.0, 1.0 - u, u, 0.0],
			1 => hermite(0.71),
			2 => hermite(0.5),
			_ => [(1.0 - u).powi(3) / 6.0, (3.0 * u3 - 6.0 * u2 + 4.0) / 6.0, (-3.0 * u3 + 3.0 * u2 + 3.0 * u + 1.0) / 6.0, u3 / 6.0],
		};
		(w, i as isize - 1)
	};
	let p = p / l.extent.max(Vec3::splat(1e-6));
	let (x, y, z) = (along(p.x, d[0]), along(p.y, d[1]), along(p.z, d[2]));
	let clip = |i: isize, n: usize| i.clamp(0, n as isize - 1) as usize;
	let mut out = Vec3::ZERO;
	for c in 0..4 {
		for b in 0..4 {
			let wyz = y.0[b] * z.0[c];
			if wyz == 0.0 {
				continue;
			}
			for a in 0..4 {
				let w = x.0[a] * wyz;
				if w != 0.0 {
					let (i, j, k) = (clip(x.1 + a as isize, d[0]), clip(y.1 + b as isize, d[1]), clip(z.1 + c as isize, d[2]));
					out += (l.points[i + d[0] * (j + d[1] * k)] - l.rest_point(i, j, k)) * w;
				}
			}
		}
	}
	out
}

/// Weights of a point for the corners of any polygon: mean value coordinates (Hormann and Floater, "Mean value
/// coordinates for arbitrary planar polygons", 2006).
pub fn mean_value(q: Vec2, poly: &[Vec2]) -> Vec<f32> {
	let n = poly.len();
	let mut w = vec![0f64; n];
	let s: Vec<(f64, f64)> = poly.iter().map(|v| ((v.x - q.x) as f64, (v.y - q.y) as f64)).collect();
	let r: Vec<f64> = s.iter().map(|v| v.0.hypot(v.1)).collect();
	for i in 0..n {
		let j = (i + 1) % n;
		if r[i] < 1e-9 {
			w[i] = 1.0;
			return w.iter().map(|x| *x as f32).collect();
		}
		let (cross, dot) = (s[i].0 * s[j].1 - s[i].1 * s[j].0, s[i].0 * s[j].0 + s[i].1 * s[j].1);
		if cross.abs() < 1e-12 && dot < 0.0 {
			// on the edge
			w[i] = r[j] / (r[i] + r[j]);
			w[j] = r[i] / (r[i] + r[j]);
			return w.iter().map(|x| *x as f32).collect();
		}
	}
	for i in 0..n {
		let j = (i + 1) % n;
		let (cross, dot) = (s[i].0 * s[j].1 - s[i].1 * s[j].0, s[i].0 * s[j].0 + s[i].1 * s[j].1);
		let den = r[i] * r[j] + dot;
		// tangent of half the angle under which the edge is seen
		let t = if den.abs() > 1e-300 { cross / den } else { 0.0 };
		w[i] += t / r[i];
		w[j] += t / r[j];
	}
	let sum: f64 = w.iter().sum();
	if sum.abs() < 1e-300 {
		return vec![1.0 / n as f32; n];
	}
	w.iter().map(|x| (*x / sum) as f32).collect()
}

/// A place held by a puppet pin.
#[derive(Clone, Copy, Debug)]
pub struct Pin {
	pub rest: Vec2,
	pub to: Vec2,
	/// turn of the neighbourhood, when the pin sets one
	pub angle: Option<f32>,
}
/// Grid over some artwork that bends as rigidly as possible: O. Sorkine and M. Alexa, "As-Rigid-As-Possible Surface
/// Modeling", 2007, in the plane.
pub struct Puppet {
	lo: Vec2,
	cell: f32,
	nx: usize,
	node: FxHashMap<(i32, i32), u32>,
	rest: Vec<Vec2>,
	now: Vec<Vec2>,
	links: Vec<[u32; 2]>,
}
impl Puppet {
	/// `dots` are places on the artwork; `across` cells along its longer side.
	pub fn new(dots: &[Vec2], areas: &[Vec<Vec2>], across: usize) -> Option<Puppet> {
		let (lo, hi) = dots.iter().chain(areas.iter().flatten()).fold((Vec2::MAX, Vec2::MIN), |b, p| (b.0.min(*p), b.1.max(*p)));
		if !(lo.is_finite() && hi.is_finite()) {
			return None;
		}
		let cell = ((hi - lo).max_element() / across.clamp(4, 80) as f32).max(1e-6);
		let lo = lo - cell * 0.5;
		let (nx, ny) = (((hi.x - lo.x) / cell) as usize + 2, ((hi.y - lo.y) / cell) as usize + 2);
		let mut on = vec![false; nx * ny];
		let at = |p: Vec2| (((p.x - lo.x) / cell) as usize).min(nx - 1) + (((p.y - lo.y) / cell) as usize).min(ny - 1) * nx;
		dots.iter().for_each(|p| on[at(*p)] = true);
		for y in 0..ny {
			for x in 0..nx {
				let q = lo + (Vec2::new(x as f32, y as f32) + 0.5) * cell;
				on[y * nx + x] |= areas.iter().map(|a| geo::winding(a, q)).sum::<i32>() != 0;
			}
		}
		let mut p = Puppet { lo, cell, nx, node: FxHashMap::default(), rest: Vec::new(), now: Vec::new(), links: Vec::new() };
		// nodes row by row: neighbours stay close in number, the matrix stays narrow
		for y in 0..=ny {
			for x in 0..=nx {
				let used = [(0, 0), (1, 0), (0, 1), (1, 1)].iter().any(|(a, b)| x >= *a && y >= *b && x - a < nx && y - b < ny && on[(y - b) * nx + x - a]);
				if used {
					p.node.insert((x as i32, y as i32), p.rest.len() as u32);
					p.rest.push(lo + Vec2::new(x as f32, y as f32) * cell);
				}
			}
		}
		for y in 0..ny {
			for x in 0..nx {
				if on[y * nx + x] {
					let n = |a: usize, b: usize| p.node[&((x + a) as i32, (y + b) as i32)];
					p.links.extend([[n(0, 0), n(1, 0)], [n(0, 1), n(1, 1)], [n(0, 0), n(0, 1)], [n(1, 0), n(1, 1)], [n(0, 0), n(1, 1)], [n(1, 0), n(0, 1)]]);
				}
			}
		}
		p.now = p.rest.clone();
		Some(p)
	}
	/// Corners of the cell a point is in, with their shares.
	fn place(&self, q: Vec2) -> [(u32, f32); 4] {
		let g = (q - self.lo) / self.cell;
		let (x, y) = (g.x.floor(), g.y.floor());
		let (u, v) = (g.x - x, g.y - y);
		let id = |a: i32, b: i32| self.node.get(&(x as i32 + a, y as i32 + b)).copied();
		if let (Some(a), Some(b), Some(c), Some(d)) = (id(0, 0), id(1, 0), id(0, 1), id(1, 1)) {
			return [(a, (1.0 - u) * (1.0 - v)), (b, u * (1.0 - v)), (c, (1.0 - u) * v), (d, u * v)];
		}
		let near = (0..self.rest.len()).min_by(|a, b| self.rest[*a].distance_squared(q).total_cmp(&self.rest[*b].distance_squared(q))).unwrap_or(0) as u32;
		[(near, 1.0), (near, 0.0), (near, 0.0), (near, 0.0)]
	}
	pub fn at(&self, q: Vec2) -> Vec2 {
		let c = self.place(q);
		let (r, n) = c.iter().fold((Vec2::ZERO, Vec2::ZERO), |o, (i, w)| (o.0 + self.rest[*i as usize] * *w, o.1 + self.now[*i as usize] * *w));
		n + (q - r)
	}
	pub fn nodes(&self) -> usize {
		self.rest.len()
	}
	pub fn solve(&mut self, pins: &[Pin], rounds: usize) {
		let n = self.rest.len();
		if pins.is_empty() || n == 0 {
			return;
		}
		if pins.len() == 1 && pins[0].angle.is_none() {
			let d = pins[0].to - pins[0].rest;
			self.now.iter_mut().zip(&self.rest).for_each(|(q, r)| *q = *r + d);
			return;
		}
		let mut near: Vec<Vec<u32>> = vec![Vec::new(); n];
		for l in &self.links {
			near[l[0] as usize].push(l[1]);
			near[l[1] as usize].push(l[0]);
		}
		// normal equations: Laplacian plus heavy springs to the pins
		let hold = 200.0f64;
		let band = 2 * (self.nx + 3);
		let mut m = Banded::new(n, band.min(n));
		for (i, l) in near.iter().enumerate() {
			m.add(i, i, l.len() as f64 + 1e-7);
			l.iter().filter(|j| (**j as usize) < i).for_each(|j| m.add(i, *j as usize, -1.0));
		}
		let mut springs: Vec<([(u32, f32); 4], Vec2)> = Vec::new();
		for p in pins {
			let mut hang = |rest: Vec2, to: Vec2| springs.push((self.place(rest), to));
			hang(p.rest, p.to);
			if let Some(a) = p.angle {
				// four more places round the pin that turn with it
				for d in [Vec2::X, Vec2::Y, Vec2::NEG_X, Vec2::NEG_Y] {
					let d = d * self.cell * 1.5;
					hang(p.rest + d, p.to + d.rotate(Vec2::from_angle(a)));
				}
			}
		}
		for (c, _) in &springs {
			for (i, w) in c {
				for (j, v) in c {
					if j <= i {
						m.add(*i as usize, *j as usize, hold * (*w * *v) as f64);
					}
				}
			}
		}
		m.factor();
		// start from the similarity that fits the pins best
		let k = pins.len() as f32;
		let (a, b) = (pins.iter().map(|p| p.rest).sum::<Vec2>() / k, pins.iter().map(|p| p.to).sum::<Vec2>() / k);
		let z = pins.iter().fold(Vec2::ZERO, |o, p| o + Vec2::new((p.rest - a).dot(p.to - b), (p.rest - a).perp_dot(p.to - b))).normalize_or(Vec2::from_angle(pins[0].angle.unwrap_or(0.0)));
		self.now = self.rest.iter().map(|r| (*r - a).rotate(z) + b).collect();
		let mut turn = vec![z; n];
		for _ in 0..rounds {
			for i in 0..n {
				let mut s = Vec2::ZERO;
				for j in &near[i] {
					let (r, q) = (self.rest[*j as usize] - self.rest[i], self.now[*j as usize] - self.now[i]);
					s += Vec2::new(r.dot(q), r.perp_dot(q));
				}
				turn[i] = s.normalize_or(turn[i]);
			}
			let mut bx = vec![0f64; n];
			let mut by = vec![0f64; n];
			for i in 0..n {
				let mut s = Vec2::ZERO;
				for j in &near[i] {
					s += (self.rest[i] - self.rest[*j as usize]).rotate((turn[i] + turn[*j as usize]) * 0.5);
				}
				bx[i] = s.x as f64 + 1e-7 * self.now[i].x as f64;
				by[i] = s.y as f64 + 1e-7 * self.now[i].y as f64;
			}
			for (c, to) in &springs {
				for (i, w) in c {
					bx[*i as usize] += hold * *w as f64 * to.x as f64;
					by[*i as usize] += hold * *w as f64 * to.y as f64;
				}
			}
			m.solve(&mut bx);
			m.solve(&mut by);
			let mut moved = 0.0f32;
			for i in 0..n {
				let q = Vec2::new(bx[i] as f32, by[i] as f32);
				moved = moved.max(q.distance_squared(self.now[i]));
				self.now[i] = q;
			}
			if moved.sqrt() < self.cell * 1e-4 {
				break;
			}
		}
	}
}
/// Cholesky for symmetric matrices with everything near the diagonal.
struct Banded {
	n: usize,
	b: usize,
	/// row by row, the last entry is the diagonal
	v: Vec<f64>,
}
impl Banded {
	fn new(n: usize, b: usize) -> Banded {
		Banded { n, b, v: vec![0.0; n * (b + 1)] }
	}
	fn ix(&self, i: usize, j: usize) -> usize {
		i * (self.b + 1) + self.b + j - i
	}
	fn add(&mut self, i: usize, j: usize, x: f64) {
		if i - j <= self.b {
			let k = self.ix(i, j);
			self.v[k] += x;
		}
	}
	fn factor(&mut self) {
		let w = self.b + 1;
		for i in 0..self.n {
			let a = i.saturating_sub(self.b);
			for j in a..=i {
				let k0 = a.max(j.saturating_sub(self.b));
				let (ri, rj) = (i * w + self.b - i, j * w + self.b - j);
				let dot: f64 = (k0..j).map(|k| self.v[ri + k] * self.v[rj + k]).sum();
				let s = self.v[ri + j] - dot;
				self.v[ri + j] = if i == j { s.max(1e-12).sqrt() } else { s / self.v[rj + j] };
			}
		}
	}
	fn solve(&self, x: &mut [f64]) {
		let w = self.b + 1;
		for i in 0..self.n {
			let r = i * w + self.b - i;
			let s: f64 = (i.saturating_sub(self.b)..i).map(|k| self.v[r + k] * x[k]).sum();
			x[i] = (x[i] - s) / self.v[r + i];
		}
		for i in (0..self.n).rev() {
			let r = i * w + self.b - i;
			x[i] /= self.v[r + i];
			let v = x[i];
			for k in i.saturating_sub(self.b)..i {
				x[k] -= self.v[r + k] * v;
			}
		}
	}
}

/// Write weights for the bones of an armature into the groups of a stroke. Its points are led to the drawing by `m`.
pub fn bind(s: &mut Stroke, m: &Mat4, limbs: &[Limb], falloff: f32) {
	let w: Vec<Vec<f32>> = s.points.iter().map(|p| auto_weights(m.transform_point3(*p).xy(), limbs, falloff)).collect();
	for (j, l) in limbs.iter().enumerate() {
		if w.iter().any(|w| w[j] > 1e-3) {
			s.groups.insert(l.name.clone(), w.iter().map(|w| if w[j] > 1e-3 { w[j] } else { 0.0 }).collect());
		} else {
			s.groups.remove(&l.name);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use r3d_core::{Bone, Drawing, PoseBone};
	#[test]
	fn mean_values_reproduce_places() {
		let poly = [Vec2::new(0.0, 0.0), Vec2::new(4.0, 0.0), Vec2::new(4.0, 3.0), Vec2::new(2.0, 1.0), Vec2::new(0.0, 3.0)];
		for q in [Vec2::new(1.0, 0.5), Vec2::new(3.5, 2.0), Vec2::new(5.0, 5.0), Vec2::new(2.0, 0.0), Vec2::new(4.0, 3.0)] {
			let w = mean_value(q, &poly);
			let p = poly.iter().zip(&w).fold(Vec2::ZERO, |o, (p, w)| o + *p * *w);
			assert!((w.iter().sum::<f32>() - 1.0).abs() < 1e-4 && p.distance(q) < 1e-3, "{q} {p}");
		}
	}
	#[test]
	fn puppet_moves_and_turns_rigidly() {
		let dots: Vec<Vec2> = (0..=60).flat_map(|i| (0..6).map(move |j| Vec2::new(i as f32 * 0.1, j as f32 * 0.1))).collect();
		let mut p = Puppet::new(&dots, &[], 30).unwrap();
		// everything turned by 90 degrees about the origin
		let (a, b) = (Vec2::new(0.5, 0.25), Vec2::new(5.5, 0.25));
		p.solve(&[Pin { rest: a, to: a.perp(), angle: None }, Pin { rest: b, to: b.perp(), angle: None }], 30);
		let q = Vec2::new(3.0, 0.4);
		assert!(p.at(q).distance(q.perp()) < 0.02, "{}", p.at(q));
		// bent: the length of the middle line survives
		p.solve(&[Pin { rest: a, to: a, angle: None }, Pin { rest: Vec2::new(3.0, 0.25), to: Vec2::new(3.0, 0.25), angle: None }, Pin { rest: b, to: Vec2::new(3.4, 2.7), angle: None }], 60);
		let l: f32 = (30..55).map(|i| p.at(Vec2::new(i as f32 * 0.1, 0.25)).distance(p.at(Vec2::new((i + 1) as f32 * 0.1, 0.25)))).sum();
		assert!((l - 2.5).abs() < 0.2, "{l}");
	}
	#[test]
	fn bones_turn_points_about_their_joint() {
		let mut doc = Document::new();
		let bones = vec![Bone { name: "Upper".into(), head: Vec3::ZERO, tail: Vec3::X, ..Default::default() }, Bone { name: "Lower".into(), parent: "Upper".into(), head: Vec3::X, tail: Vec3::X * 2.0, ..Default::default() }];
		let arm = doc.add(Armature { bones, ..Default::default() });
		let turn = PoseBone { rotation_mode: r3d_core::RotationMode::Xyz, rotation_euler: Vec3::new(0.0, 0.0, std::f32::consts::FRAC_PI_2), ..Default::default() };
		let o = doc.spawn(Object { data: Some(arm.into()), pose: [("Lower".to_string(), turn)].into(), ..Default::default() }, None);
		let d = Drawing::default();
		let c = Ctx::new(&doc, &d, 0.0);
		let l = limbs(&c, o, Mat4::IDENTITY);
		let tip = skin(Vec3::X * 2.0, &l, &|i| i as f32, true);
		assert!(tip.distance(Vec3::new(1.0, 1.0, 0.0)) < 1e-4, "{tip}");
		assert!(skin(Vec3::X * 2.0, &l, &|i| i as f32, false).distance(tip) < 1e-4);
		// half way at the joint the distance from it stays
		let p = Vec3::new(1.0, 0.2, 0.0);
		assert!((skin(p, &l, &|_| 0.5, true).distance(Vec3::X) - 0.2).abs() < 1e-4);
	}
	#[test]
	fn lattice_at_rest_does_nothing() {
		let mut l = Lattice { points_u: 4, points_v: 3, points_w: 1, ..Default::default() };
		l.points = (0..12).map(|i| l.rest_point(i % 4, i / 4, 0)).collect();
		assert!(lattice(&l, Vec3::new(0.2, -0.3, 0.0)).length() < 1e-6);
		l.points.make_mut().iter_mut().for_each(|p| p.x += 1.0);
		assert!(lattice(&l, Vec3::new(0.2, -0.3, 0.0)).distance(Vec3::X) < 1e-5);
	}
}
