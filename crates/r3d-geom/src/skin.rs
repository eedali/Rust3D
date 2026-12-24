//! Meshes that follow matrices: which matrix moves which vertex. A graphics card can do this on its own; here the
//! same is done when somebody on this side asks where the vertices are.
use glam::{Mat3, Mat4, Vec3};
use r3d_core::Buf;
use rayon::prelude::*;
use std::ops::Deref;
use std::sync::{Arc, OnceLock};

/// A value that is worked out when somebody looks at it for the first time.
pub struct Later<T>(Arc<(OnceLock<T>, Option<Make<T>>)>);
type Make<T> = Box<dyn Fn() -> T + Send + Sync>;
impl<T> Later<T> {
	pub fn new(f: impl Fn() -> T + Send + Sync + 'static) -> Later<T> {
		Later(Arc::new((OnceLock::new(), Some(Box::new(f)))))
	}
	/// Is it known already?
	pub fn ready(&self) -> bool {
		self.0.0.get().is_some()
	}
}
impl<T> Deref for Later<T> {
	type Target = T;
	fn deref(&self) -> &T {
		if let Some(v) = self.0.0.get() {
			return v;
		}
		// not made inside the lock: a thread that waits for others there could be given a task that wants the same
		let v = self.0.1.as_ref().expect("a value or a way to it")();
		self.0.0.get_or_init(|| v)
	}
}
impl<T> Clone for Later<T> {
	fn clone(&self) -> Self {
		Later(self.0.clone())
	}
}
impl<T> From<T> for Later<T> {
	fn from(v: T) -> Self {
		Later(Arc::new((OnceLock::from(v), None)))
	}
}
impl<T: std::fmt::Debug> std::fmt::Debug for Later<T> {
	fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
		match self.0.0.get() {
			Some(v) => v.fmt(f),
			None => f.write_str("(later)"),
		}
	}
}

/// Which matrices move which vertex: `slot[start[v]..start[v + 1]]`, strongest first, weights adding up to one. This and
/// the matrices are all a graphics card needs.
#[derive(Debug, Default)]
pub struct Binding {
	pub start: Vec<u32>,
	pub slot: Vec<u32>,
	pub weight: Vec<f32>,
	/// kept so that the addresses they are recognised by stay taken
	pub held: (Vec<Buf<f32>>, Buf<Vec3>),
}
/// Vertices at rest and what moves them: the part that stays from frame to frame.
#[derive(Debug)]
pub struct Rest {
	pub positions: Buf<Vec3>,
	pub binding: Arc<Binding>,
	/// what every matrix has to move: its number and the box round its vertices
	boxes: Vec<(u32, Vec3, Vec3)>,
	/// box round the vertices nothing moves
	still: Option<(Vec3, Vec3)>,
}
impl Rest {
	pub fn new(positions: Buf<Vec3>, binding: Arc<Binding>) -> Rest {
		let n = binding.slot.iter().max().map_or(0, |m| *m as usize + 1);
		let none = (Vec3::MAX, Vec3::MIN);
		let add = |b: &mut (Vec3, Vec3), p: Vec3| *b = (b.0.min(p), b.1.max(p));
		let l = positions
			.par_chunks(PART)
			.enumerate()
			.map(|(c, l)| {
				let mut out = vec![none; n + 1];
				for (i, p) in l.iter().enumerate() {
					let v = c * PART + i;
					let r = binding.start[v] as usize..binding.start[v + 1] as usize;
					if r.is_empty() {
						add(&mut out[n], *p);
					}
					binding.slot[r].iter().for_each(|k| add(&mut out[*k as usize], *p));
				}
				out
			})
			.reduce(|| vec![none; n + 1], |mut a, b| {
				a.iter_mut().zip(b).for_each(|(a, b)| *a = (a.0.min(b.0), a.1.max(b.1)));
				a
			});
		let some = |b: &(Vec3, Vec3)| b.0.x <= b.1.x;
		Rest { positions, binding, still: l.last().copied().filter(some), boxes: l[..n].iter().enumerate().filter(|b| some(b.1)).map(|(i, b)| (i as u32, b.0, b.1)).collect() }
	}
}
/// A mesh in one pose.
#[derive(Clone, Debug)]
pub struct Skin {
	pub rest: Arc<Rest>,
	pub matrices: Arc<Vec<Mat4>>,
}
impl Skin {
	pub fn positions(&self) -> Vec<Vec3> {
		let mut to = vec![Vec3::ZERO; self.rest.positions.len()];
		linear(&self.rest.binding, &self.matrices, &self.rest.positions, &mut to, None);
		to
	}
	/// A box round the mesh, a little too large at times: every vertex lies between the places its matrices give it.
	pub fn bounds(&self) -> (Vec3, Vec3) {
		let first = self.rest.still.unwrap_or((Vec3::MAX, Vec3::MIN));
		let b = self.rest.boxes.iter().fold(first, |b, (k, lo, hi)| {
			let m = &self.matrices[*k as usize];
			let (c, h) = (m.transform_point3((*lo + *hi) * 0.5), (*hi - *lo) * 0.5);
			let h = m.x_axis.truncate().abs() * h.x + m.y_axis.truncate().abs() * h.y + m.z_axis.truncate().abs() * h.z;
			(b.0.min(c - h), b.1.max(c + h))
		});
		if b.0.x > b.1.x { Default::default() } else { b }
	}
}

const PART: usize = 4096;
/// Move points by a weighted mean of matrices. `turns` gets what was done to directions.
pub fn linear(b: &Binding, skin: &[Mat4], from: &[Vec3], to: &mut [Vec3], turns: Option<&mut [Mat3]>) {
	let one = |v: usize, p: Vec3| -> ([f32; 16], Vec3) {
		let (s, e) = (b.start[v] as usize, b.start[v + 1] as usize);
		if s == e {
			return (Mat4::IDENTITY.to_cols_array(), p);
		}
		let mut a = [0f32; 16];
		for (k, w) in b.slot[s..e].iter().zip(&b.weight[s..e]) {
			let m = skin[*k as usize].as_ref();
			for i in 0..16 {
				a[i] += m[i] * w;
			}
		}
		(a, Vec3::new(a[0] * p.x + a[4] * p.y + a[8] * p.z + a[12], a[1] * p.x + a[5] * p.y + a[9] * p.z + a[13], a[2] * p.x + a[6] * p.y + a[10] * p.z + a[14]))
	};
	match turns {
		None => to.par_chunks_mut(PART).zip(from.par_chunks(PART)).enumerate().for_each(|(c, (to, from))| to.iter_mut().zip(from).enumerate().for_each(|(i, (t, p))| *t = one(c * PART + i, *p).1)),
		Some(turns) => to.par_chunks_mut(PART).zip(from.par_chunks(PART)).zip(turns.par_chunks_mut(PART)).enumerate().for_each(|(c, ((to, from), turns))| {
			for (i, p) in from.iter().enumerate() {
				let (a, q) = one(c * PART + i, *p);
				to[i] = q;
				turns[i] = Mat3::from_mat4(Mat4::from_cols_array(&a));
			}
		}),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn worked_out_once() {
		static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
		let a = Later::new(|| { N.fetch_add(1, std::sync::atomic::Ordering::Relaxed); 5 });
		let b = a.clone();
		assert!(!b.ready());
		assert_eq!((*a, *b), (5, 5));
		assert_eq!(N.load(std::sync::atomic::Ordering::Relaxed), 1);
	}
	#[test]
	fn boxes_hold_everything() {
		let mut r = crate::testing::Rng(4);
		let n = 5000;
		let mut v = || Vec3::new(r.f(), r.f(), r.f()) * 2.0 - 1.0;
		let p: Vec<Vec3> = (0..n).map(|_| v()).collect();
		let m: Vec<Mat4> = (0..5).map(|_| Mat4::from_scale_rotation_translation(v() + 1.5, glam::Quat::from_scaled_axis(v() * 2.0), v() * 3.0)).collect();
		let mut b = Binding { start: vec![0], ..Default::default() };
		for i in 0..n {
			if i % 7 != 0 {
				let w = (i % 10) as f32 * 0.1;
				b.slot.extend([i as u32 % 5, (i as u32 / 5) % 5]);
				b.weight.extend([w, 1.0 - w]);
			}
			b.start.push(b.slot.len() as u32);
		}
		let s = Skin { rest: Arc::new(Rest::new(p.into(), Arc::new(b))), matrices: Arc::new(m) };
		let (lo, hi) = s.bounds();
		let q = s.positions();
		assert!(q.iter().all(|p| p.cmpge(lo - 1e-5).all() && p.cmple(hi + 1e-5).all()));
		let real = q.iter().fold((Vec3::MAX, Vec3::MIN), |b, p| (b.0.min(*p), b.1.max(*p)));
		assert!((hi - lo).max_element() < (real.1 - real.0).max_element() * 2.0);
	}
}
