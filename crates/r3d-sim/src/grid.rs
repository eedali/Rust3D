//! What gas and liquid share: boxes of cells, the pressure solver, sampling, surfaces from distances.
//!
//! Velocities stand on faces (Harlow & Welch 1965): number `i` of the x velocities is the face between cell `i - 1` and
//! cell `i`. Every box has a border of one cell that is never solved, so that no loop has to look for its end.
//!
//! Sums go slice by slice and the slices are added in order: the number of threads changes no bit.
use glam::Vec3;
use rayon::prelude::*;

/// Size of a box, border included.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Dim(pub [usize; 3]);
impl Dim {
	pub fn len(&self) -> usize {
		self.0[0] * self.0[1] * self.0[2]
	}
	pub fn is_empty(&self) -> bool {
		self.len() == 0
	}
	pub fn slice(&self) -> usize {
		self.0[0] * self.0[1]
	}
	#[inline]
	pub fn at(&self, x: usize, y: usize, z: usize) -> usize {
		x + self.0[0] * (y + self.0[1] * z)
	}
	pub fn steps(&self) -> [usize; 3] {
		[1, self.0[0], self.slice()]
	}
	pub fn cell(&self, i: usize) -> [usize; 3] {
		[i % self.0[0], i / self.0[0] % self.0[1], i / self.slice()]
	}
	pub fn vec(&self) -> Vec3 {
		Vec3::new(self.0[0] as f32, self.0[1] as f32, self.0[2] as f32)
	}
	/// Fill an array, slices in parallel.
	pub fn fill<T: Send + Default + Clone>(&self, f: impl Fn(usize, usize, usize) -> T + Sync) -> Vec<T> {
		let mut v = vec![T::default(); self.len()];
		self.change(&mut v, |x, y, z, o| *o = f(x, y, z));
		v
	}
	pub fn change<T: Send>(&self, v: &mut [T], f: impl Fn(usize, usize, usize, &mut T) + Sync) {
		let nx = self.0[0].max(1);
		v.par_chunks_mut(self.slice().max(1)).with_min_len(least(self.slice(), 4096)).enumerate().for_each(|(z, s)| s.chunks_mut(nx).enumerate().for_each(|(y, r)| r.iter_mut().enumerate().for_each(|(x, o)| f(x, y, z, o))));
	}
	/// Only the cells inside the border.
	pub fn inner<T: Send>(&self, v: &mut [T], f: impl Fn(usize, usize, usize, &mut T) + Sync) {
		let [nx, ny, nz] = self.0;
		v.par_chunks_mut(self.slice().max(1)).with_min_len(least(self.slice(), 4096)).enumerate().filter(|(z, _)| *z > 0 && *z + 1 < nz).for_each(|(z, s)| {
			for y in 1..ny - 1 {
				for (x, o) in s[y * nx + 1..(y + 1) * nx - 1].iter_mut().enumerate() {
					f(x + 1, y, z, o);
				}
			}
		});
	}
}
/// Slices for one thread: small grids are quicker without company, above all on a busy machine.
fn least(slice: usize, cells: usize) -> usize {
	(cells / slice.max(1)).max(1)
}
/// Sum over all cells, in the same order whatever happens.
pub fn total(d: &Dim, f: impl Fn(usize) -> f64 + Sync) -> f64 {
	let s = d.slice();
	let l: Vec<f64> = (0..d.0[2]).into_par_iter().with_min_len(least(s, 16384)).map(|z| (z * s..(z + 1) * s).map(&f).sum::<f64>()).collect();
	l.iter().sum()
}
pub fn most(v: &[f32]) -> f32 {
	v.par_chunks(1 << 16).map(|c| c.iter().fold(0.0f32, |a, x| a.max(x.abs()))).reduce(|| 0.0, f32::max)
}

/// Value between eight neighbours; `p` counts from the first value.
#[inline]
pub fn tri(a: &[f32], d: &Dim, p: Vec3) -> f32 {
	let (i, f) = place(d, p);
	mix8(&corners(a, d, i), f)
}
#[inline]
pub fn place(d: &Dim, p: Vec3) -> (usize, Vec3) {
	let q = p.clamp(Vec3::ZERO, d.vec() - 1.001);
	let b = q.floor();
	(b.x as usize + d.0[0] * (b.y as usize + d.0[1] * b.z as usize), q - b)
}
#[inline]
pub fn corners(a: &[f32], d: &Dim, i: usize) -> [f32; 8] {
	let (sy, sz) = (d.0[0], d.slice());
	let (p, q) = (&a[i..i + sy + 2], &a[i + sz..i + sz + sy + 2]);
	[p[0], p[1], p[sy], p[sy + 1], q[0], q[1], q[sy], q[sy + 1]]
}
#[inline]
pub fn mix8(c: &[f32; 8], f: Vec3) -> f32 {
	let l = |a: f32, b: f32, k: f32| a + (b - a) * k;
	let x = [l(c[0], c[1], f.x), l(c[2], c[3], f.x), l(c[4], c[5], f.x), l(c[6], c[7], f.x)];
	l(l(x[0], x[1], f.y), l(x[2], x[3], f.y), f.z)
}
pub type Faces = [Vec<f32>; 3];
/// Velocity at a place counted in cells.
#[inline]
pub fn flow(u: &Faces, d: &Dim, p: Vec3) -> Vec3 {
	Vec3::new(tri(&u[0], d, p - Vec3::new(0.0, 0.5, 0.5)), tri(&u[1], d, p - Vec3::new(0.5, 0.0, 0.5)), tri(&u[2], d, p - Vec3::new(0.5, 0.5, 0.0)))
}
/// Where the values of an array stand in their cell: on the face of an axis, or in the middle.
pub fn spot(axis: Option<usize>) -> Vec3 {
	let mut v = Vec3::splat(0.5);
	if let Some(a) = axis {
		v[a] = 0.0;
	}
	v
}

/// Give faces without a value one from their neighbours, `n` layers deep. `known` grows along.
pub fn spread(d: &Dim, u: &mut Vec<f32>, known: &mut Vec<u8>, n: usize) {
	let s = d.steps();
	for _ in 0..n {
		let (a, k) = (&*u, &*known);
		let mut out = a.clone();
		let mut now = k.clone();
		let slice = d.slice();
		out.par_chunks_mut(slice).zip(now.par_chunks_mut(slice)).with_min_len(least(slice, 16384)).enumerate().filter(|(z, _)| *z > 0 && *z + 1 < d.0[2]).for_each(|(z, (o, w))| {
			for y in 1..d.0[1] - 1 {
				for x in 1..d.0[0] - 1 {
					let j = x + y * d.0[0];
					let i = j + z * slice;
					if k[i] == 0 {
						let (mut t, mut m) = (0.0, 0u32);
						for s in s {
							for q in [i - s, i + s] {
								if k[q] != 0 {
									t += a[q];
									m += 1;
								}
							}
						}
						if m > 0 {
							o[j] = t / m as f32;
							w[j] = 1;
						}
					}
				}
			}
		});
		*u = out;
		*known = now;
	}
}

// ---- pressure
/// Black and white cells apart, as on a chess board: a cell reads only the other colour, so one colour can be done in
/// parallel, eight at a time. Cell (x, y, z) is number x / 2 of its row.
type Two = [Vec<f32>; 2];
struct Level {
	/// half a row, rows, slices
	n: [usize; 3],
	/// strength of the tie to the cell before, along each axis
	c: [Two; 3],
	/// one over the sum of all ties; 0 = not solved
	inv: Two,
	diag: Two,
	/// ties to something that is 0
	open: Two,
	x: Two,
	b: Two,
	r: Two,
}
/// `sum of ties * p - ties * neighbours = b`, by conjugate gradients with one multigrid cycle as preconditioner (McAdams et
/// al. 2010). Transfers are plain sums over blocks of 2³ cells; the ties of a coarse cell are half the sum of the fine
/// ones, which is what the same equation gives on the coarse grid.
pub struct Poisson {
	d: Dim,
	l: Vec<Level>,
}
fn two(n: usize) -> Two {
	[vec![0.0; n], vec![0.0; n]]
}
fn parted(d: &Dim, n: [usize; 3], a: &[f32]) -> Two {
	let [h, ny, _] = n;
	let mut out = two(h * ny * n[2]);
	for (c, o) in out.iter_mut().enumerate() {
		o.par_chunks_mut(h * ny).with_min_len(least(h * ny, 16384)).enumerate().take(d.0[2]).for_each(|(z, s)| {
			for y in 0..d.0[1] {
				let row = &a[d.at(0, y, z)..d.at(0, y, z) + d.0[0]];
				let first = (y + z + c) & 1;
				for (o, v) in s[y * h..(y + 1) * h].iter_mut().zip(row[first.min(row.len())..].iter().step_by(2)) {
					*o = *v;
				}
			}
		});
	}
	out
}
fn dot(a: &Two, b: &Two, slice: usize) -> f64 {
	let l: Vec<f64> = a[0].par_chunks(slice).zip(b[0].par_chunks(slice)).zip(a[1].par_chunks(slice).zip(b[1].par_chunks(slice))).with_min_len(least(slice, 16384)).map(|((a, b), (c, d))| dot8(a, b) + dot8(c, d)).collect();
	l.iter().sum()
}
/// Eight sums side by side: fast, and the same on every machine.
fn dot8(a: &[f32], b: &[f32]) -> f64 {
	let mut s = [0.0f64; 8];
	for (a, b) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0) {
		for k in 0..8 {
			s[k] += a[k] as f64 * b[k] as f64;
		}
	}
	let n = a.len() / 8 * 8;
	s.iter().sum::<f64>() + a[n..].iter().zip(&b[n..]).map(|(a, b)| *a as f64 * *b as f64).sum::<f64>()
}
fn axpy(a: &mut Two, k: f32, b: &Two, slice: usize) {
	for (a, b) in a.iter_mut().zip(b) {
		a.par_chunks_mut(slice).zip(b.par_chunks(slice)).with_min_len(least(slice, 32768)).for_each(|(a, b)| a.iter_mut().zip(b).for_each(|(a, b)| *a += k * b));
	}
}
impl Level {
	fn slice(&self) -> usize {
		self.n[0] * self.n[1]
	}
	/// For each row of a colour: what the neighbours give it.
	#[inline]
	fn row(&self, c: usize, o: usize, first: usize, x: &[f32], out: &mut [f32; ROW]) {
		let h = self.n[0];
		let s = self.slice();
		let (own, other) = (c, 1 - c);
		let cut = |a: &Vec<f32>, i: usize| -> *const f32 { a[i..i + h].as_ptr() };
		// lower neighbours are tied by the own number, upper ones by theirs
		let lo = [(o + first - 1, cut(&self.c[0][own], o)), (o - h, cut(&self.c[1][own], o)), (o - s, cut(&self.c[2][own], o))].map(|(i, c)| (cut2(x, i, h), c));
		let hi = [(0, o + first), (1, o + h), (2, o + s)].map(|(a, i)| (cut2(x, i, h), cut(&self.c[a][other], i)));
		#[allow(unsafe_code)]
		// SAFETY: every pointer was cut from a slice of h values just above
		unsafe {
			for (k, out) in out[..h].iter_mut().enumerate() {
				let f = |(x, c): (*const f32, *const f32)| *x.add(k) * *c.add(k);
				*out = (f(lo[0]) + f(hi[0])) + (f(lo[1]) + f(hi[1])) + (f(lo[2]) + f(hi[2]));
			}
		}
	}
	/// Solve one colour from the other.
	fn relax(&mut self, c: usize) {
		let mut own = std::mem::take(&mut self.x[c]);
		let (h, ny, nz) = (self.n[0], self.n[1], self.n[2]);
		let slice = self.slice();
		let l = &*self;
		let work = |z: usize, s: &mut [f32]| {
			let mut t = [0.0f32; ROW];
			for y in 1..ny - 1 {
				let o = (y + z * ny) * h;
				l.row(c, o, (y + z + c) & 1, &l.x[1 - c], &mut t);
				let (b, i) = (&l.b[c][o..o + h], &l.inv[c][o..o + h]);
				for (((x, t), b), i) in s[y * h..(y + 1) * h].iter_mut().zip(&t).zip(b).zip(i) {
					*x = (b + t) * i;
				}
			}
		};
		each_slice(&mut own, slice, nz, work);
		self.x[c] = own;
	}
	/// `ties * x`, of any vector
	fn apply(&self, x: &Two, out: &mut Two) {
		let (h, ny, nz) = (self.n[0], self.n[1], self.n[2]);
		for (c, out) in out.iter_mut().enumerate() {
			each_slice(out, self.slice(), nz, |z, s| {
				let mut t = [0.0f32; ROW];
				for y in 1..ny - 1 {
					let o = (y + z * ny) * h;
					self.row(c, o, (y + z + c) & 1, &x[1 - c], &mut t);
					let (d, x) = (&self.diag[c][o..o + h], &x[c][o..o + h]);
					for (((q, t), d), x) in s[y * h..(y + 1) * h].iter_mut().zip(&t).zip(d).zip(x) {
						*q = d * x - t;
					}
				}
			});
		}
	}
}
/// Longest half row; rows live on the stack.
const ROW: usize = 1024;
#[inline]
fn cut2(a: &[f32], i: usize, h: usize) -> *const f32 {
	a[i..i + h].as_ptr()
}
/// Slices inside the border; small grids are not worth the threads.
fn each_slice(v: &mut [f32], slice: usize, nz: usize, f: impl Fn(usize, &mut [f32]) + Sync) {
	if v.len() < 32768 {
		v.chunks_mut(slice).enumerate().take(nz - 1).skip(1).for_each(|(z, s)| f(z, s));
	} else {
		v.par_chunks_mut(slice).enumerate().take(nz - 1).skip(1).with_min_len(least(slice, 16384)).for_each(|(z, s)| f(z, s));
	}
}
/// Longest row a grid may have.
pub const LONGEST: usize = ROW * 2;

impl Poisson {
	/// `ties`: how strongly a cell hangs on the one before it; `open`: ties to something that is 0. `keep`: share of `open`
	/// that goes to coarser cells (0.5 for walls of pressure 0, 1 for something each cell has of its own).
	pub fn new(d: Dim, ties: &Faces, open: &[f32], keep: f32) -> Poisson {
		assert!(d.0[0] <= LONGEST);
		let n = [d.0[0].div_ceil(2), d.0[1], d.0[2]];
		let mut l = vec![Level::new(n, [0, 1, 2].map(|a| parted(&d, n, &ties[a])), parted(&d, n, open))];
		while l.len() < 10 {
			let f = l.last().unwrap();
			let n = f.n;
			if n[0] * n[1] * n[2] < 200 {
				break;
			}
			l.push(f.coarser(keep));
		}
		Poisson { d, l }
	}
	/// Down and up once: x from b on the first level.
	fn cycle(&mut self) {
		let n = self.l.len();
		for i in 0..n {
			let l = &mut self.l[i];
			l.x.iter_mut().for_each(|x| x.fill(0.0));
			let sweeps = if i + 1 == n { 12 } else { 2 };
			for _ in 0..sweeps {
				l.relax(0);
				l.relax(1);
			}
			if i + 1 < n {
				let mut r = std::mem::take(&mut l.r);
				l.apply(&l.x, &mut r);
				let slice = l.slice();
				for (r, b) in r.iter_mut().zip(&l.b) {
					r.par_chunks_mut(slice).zip(b.par_chunks(slice)).with_min_len(least(slice, 32768)).for_each(|(r, b)| r.iter_mut().zip(b).for_each(|(r, b)| *r = b - *r));
				}
				l.r = r;
				let (a, b) = self.l.split_at_mut(i + 1);
				a[i].down(&mut b[0]);
			}
		}
		for i in (0..n).rev() {
			if i + 1 < n {
				let (a, b) = self.l.split_at_mut(i + 1);
				b[0].up(&mut a[i]);
			}
			let l = &mut self.l[i];
			let sweeps = if i + 1 == n { 12 } else { 2 };
			for _ in 0..sweeps {
				l.relax(1);
				l.relax(0);
			}
		}
	}
	/// Says how many rounds it took and what share of the right side is left.
	pub fn solve(&mut self, b: &[f32], x: &mut Vec<f32>, most: usize, enough: f32) -> (usize, f32) {
		let d = self.d;
		let n = self.l[0].n;
		let slice = n[0] * n[1];
		let mut r = parted(&d, n, b);
		// cells that are not solved ask for nothing
		for (r, i) in r.iter_mut().zip(&self.l[0].inv) {
			r.par_iter_mut().zip(i).with_min_len(65536).for_each(|(r, i)| if *i == 0.0 { *r = 0.0 });
		}
		x.clear();
		x.resize(d.len(), 0.0);
		let mut p = two(slice * n[2]);
		let start = dot(&r, &r, slice);
		if start < 1e-30 {
			return (0, 0.0);
		}
		let mut sol = two(slice * n[2]);
		let mut q = two(slice * n[2]);
		let mut rz = 0.0f64;
		let mut left = 1.0f64;
		let mut done = 0;
		for k in 0..most {
			std::mem::swap(&mut self.l[0].b, &mut r);
			self.cycle();
			std::mem::swap(&mut self.l[0].b, &mut r);
			let z = &self.l[0].x;
			let now = dot(&r, z, slice);
			let beta = if k == 0 { 0.0 } else { (now / rz) as f32 };
			rz = now;
			for (p, z) in p.iter_mut().zip(z) {
				p.par_chunks_mut(slice).zip(z.par_chunks(slice)).with_min_len(least(slice, 32768)).for_each(|(p, z)| p.iter_mut().zip(z).for_each(|(p, z)| *p = z + beta * *p));
			}
			self.l[0].apply(&p, &mut q);
			let pq = dot(&p, &q, slice);
			if pq <= 0.0 || !pq.is_finite() {
				break;
			}
			let a = (rz / pq) as f32;
			axpy(&mut sol, a, &p, slice);
			axpy(&mut r, -a, &q, slice);
			done = k + 1;
			left = (dot(&r, &r, slice) / start).sqrt();
			if left < enough as f64 {
				break;
			}
		}
		let h = n[0];
		d.change(x, |x, y, z, o| *o = sol[(x + y + z) & 1][x / 2 + h * (y + n[1] * z)]);
		(done, left as f32)
	}
}
impl Level {
	fn new(n: [usize; 3], c: [Two; 3], open: Two) -> Level {
		let len = n[0] * n[1] * n[2];
		let mut l = Level { n, c, inv: two(len), diag: open.clone(), open, x: two(len), b: two(len), r: two(len) };
		// the sum of all ties of a cell
		let one = [vec![1.0f32; len], vec![1.0f32; len]];
		let mut diag = std::mem::take(&mut l.diag);
		for (c, out) in diag.iter_mut().enumerate() {
			let (h, ny, nz) = (n[0], n[1], n[2]);
			each_slice(out, h * ny, nz, |z, s| {
				let mut t = [0.0f32; ROW];
				for y in 1..ny - 1 {
					l.row(c, (y + z * ny) * h, (y + z + c) & 1, &one[1 - c], &mut t);
					s[y * h..(y + 1) * h].iter_mut().zip(&t).for_each(|(d, t)| *d += t);
				}
			});
		}
		for (i, d) in l.inv.iter_mut().zip(&diag) {
			i.par_iter_mut().zip(d).with_min_len(65536).for_each(|(i, d)| *i = if *d > 1e-12 { 1.0 / d } else { 0.0 });
		}
		l.diag = diag;
		l
	}
	/// Cell x of a coarse grid holds the fine cells 2x - 1 and 2x, so that borders stay borders.
	fn coarser(&self, keep: f32) -> Level {
		let [h, ny, nz] = self.n;
		let n = [(h + 1).div_ceil(2) + 1, ny.div_ceil(2) + 1, nz.div_ceil(2) + 1];
		let len = n[0] * n[1] * n[2];
		let get = |a: &Two, x: usize, y: usize, z: usize| if x / 2 < h && y < ny && z < nz { a[(x + y + z) & 1][x / 2 + h * (y + ny * z)] } else { 0.0 };
		let mut out = [two(len), two(len), two(len), two(len)];
		for (axis, o) in out.iter_mut().enumerate() {
			for (c, o) in o.iter_mut().enumerate() {
				o.par_chunks_mut(n[0] * n[1]).with_min_len(least(n[0] * n[1], 4096)).enumerate().skip(1).for_each(|(z, s)| {
					for y in 1..n[1] {
						for k in 0..n[0] {
							let x = 2 * k + ((y + z + c) & 1);
							if x == 0 {
								continue;
							}
							let mut t = 0.0;
							for i in 0..8usize {
								let q = [i & 1, i >> 1 & 1, i >> 2];
								let (x, y, z) = (2 * x - 1 + q[0], 2 * y - 1 + q[1], 2 * z - 1 + q[2]);
								if axis == 3 {
									t += get(&self.open, x, y, z) * keep;
								} else if q[axis] == 0 {
									// ties across the lower side of the block
									t += get(&self.c[axis], x, y, z) * 0.5;
								}
							}
							s[y * n[0] + k] = t;
						}
					}
				});
			}
		}
		let [a, b, c, open] = out;
		Level::new(n, [a, b, c], open)
	}
	/// What is left goes to the coarser grid.
	fn down(&self, to: &mut Level) {
		let [h, ny, nz] = self.n;
		let [ch, cy, cz] = to.n;
		let [a, b] = &mut to.b;
		let work = |z: usize, a: &mut [f32], b: &mut [f32]| {
			let mut row = [0.0f32; ROW * 2 + 2];
			for y in 1..cy - 1 {
				row[..ch * 2].fill(0.0);
				for z in [2 * z - 1, 2 * z].into_iter().filter(|z| *z < nz) {
					for y in [2 * y - 1, 2 * y].into_iter().filter(|y| *y < ny) {
						let o = h * (y + ny * z);
						for c in 0..2 {
							let s = (y + z + c) & 1;
							row[s..s + h].iter_mut().zip(&self.r[c][o..o + h]).for_each(|(a, r)| *a += r);
						}
					}
				}
				for (c, t) in [&mut *a, &mut *b].into_iter().enumerate() {
					let s = (y + z + c) & 1;
					t[y * ch..(y + 1) * ch].iter_mut().zip(row[s..].iter().step_by(2)).for_each(|(t, r)| *t = *r);
				}
			}
		};
		let slice = ch * cy;
		a.par_chunks_mut(slice).zip(b.par_chunks_mut(slice)).enumerate().take(cz - 1).skip(1).with_min_len(least(slice, 32768)).for_each(|(z, (a, b))| work(z, a, b));
	}
	/// What the coarser grid found goes back.
	fn up(&self, to: &mut Level) {
		let [ch, cy, _] = self.n;
		let [h, ny, nz] = to.n;
		let slice = h * ny;
		let (inv, x) = (&to.inv, &mut to.x);
		for (c, x) in x.iter_mut().enumerate() {
			x.par_chunks_mut(slice).enumerate().take(nz - 1).skip(1).with_min_len(least(slice, 32768)).for_each(|(z, x)| {
				let mut row = [0.0f32; ROW * 2 + 2];
				for y in 1..ny - 1 {
					let (yy, zz) = (y.div_ceil(2), z.div_ceil(2));
					let o = ch * (yy + cy * zz);
					for c in 0..2 {
						let s = (yy + zz + c) & 1;
						row[s..].iter_mut().step_by(2).zip(&self.x[c][o..o + ch]).for_each(|(a, x)| *a = *x);
					}
					let s = (y + z + c) & 1;
					let o = y * h;
					for ((x, r), i) in x[o..o + h].iter_mut().zip(&row[s..s + h]).zip(&inv[c][o + z * slice..o + z * slice + h]) {
						if *i != 0.0 {
							*x += r;
						}
					}
				}
			});
		}
	}
}

/// Surface where values at nodes change from below 0 to above: one vertex per cell, at the mean of the crossings of its
/// edges (Gibson 1998). Faces look towards larger values.
pub fn net(a: &[f32], d: &Dim) -> (Vec<Vec3>, Vec<[u32; 4]>) {
	let [nx, ny, nz] = d.0;
	let (sy, sz) = (nx, d.slice());
	const EDGES: [(usize, usize); 12] = [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)];
	let at = |i: usize| Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32);
	let found: Vec<Vec<(u32, Vec3)>> = (0..nz - 1)
		.into_par_iter()
		.with_min_len(least(sz, 8192))
		.map(|z| {
			let mut l = Vec::new();
			for y in 0..ny - 1 {
				let r = d.at(0, y, z);
				let rows = [r, r + sy, r + sz, r + sz + sy].map(|r| &a[r..r + nx]);
				let mut old = rows.iter().fold(0u32, |m, r| m << 1 | (r[0] < 0.0) as u32);
				for x in 0..nx - 1 {
					let new = rows.iter().fold(0u32, |m, r| m << 1 | (r[x + 1] < 0.0) as u32);
					let all = old << 4 | new;
					old = new;
					if all == 0 || all == 255 {
						continue;
					}
					let c = [rows[0][x], rows[0][x + 1], rows[1][x], rows[1][x + 1], rows[2][x], rows[2][x + 1], rows[3][x], rows[3][x + 1]];
					let (mut p, mut n) = (Vec3::ZERO, 0.0);
					for (i, j) in EDGES {
						if (c[i] < 0.0) != (c[j] < 0.0) {
							p += at(i).lerp(at(j), c[i] / (c[i] - c[j]));
							n += 1.0;
						}
					}
					l.push(((x + y * nx) as u32, Vec3::new(x as f32, y as f32, z as f32) + p / n));
				}
			}
			l
		})
		.collect();
	let mut first = vec![0u32; nz];
	for z in 0..nz - 1 {
		first[z + 1] = first[z] + found[z].len() as u32;
	}
	let mut id = vec![u32::MAX; d.len()];
	id.par_chunks_mut(sz).zip(&found).zip(&first).for_each(|((o, l), f)| l.iter().enumerate().for_each(|(i, l)| o[l.0 as usize] = f + i as u32));
	let quads: Vec<Vec<[u32; 4]>> = (1..nz - 1)
		.into_par_iter()
		.with_min_len(least(sz, 8192))
		.map(|z| {
			let mut l = Vec::new();
			for y in 1..ny - 1 {
				for x in 1..nx - 1 {
					let i = d.at(x, y, z);
					let here = a[i] < 0.0;
					// the four cells round the edge from here along each axis
					for (s, u, v) in [(1, sy, sz), (sy, sz, 1), (sz, 1, sy)] {
						if (a[i + s] < 0.0) != here {
							let q = [id[i - u - v], id[i - v], id[i], id[i - u]];
							l.push(if here { q } else { [q[3], q[2], q[1], q[0]] });
						}
					}
				}
			}
			l
		})
		.collect();
	(found.into_iter().flatten().map(|l| l.1).collect(), quads.concat())
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn a_net_round_a_ball_is_closed_and_as_large() {
		let d = Dim([30, 32, 34]);
		let c = Vec3::new(14.3, 15.1, 16.7);
		let (p, q) = net(&d.fill(|x, y, z| Vec3::new(x as f32, y as f32, z as f32).distance(c) - 9.0), &d);
		let vol: f32 = q.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).map(|t| { let [a, b, c] = t.map(|i| p[i as usize]); a.dot(b.cross(c)) / 6.0 }).sum();
		assert!((vol / (4.0 / 3.0 * std::f32::consts::PI * 729.0) - 1.0).abs() < 0.02, "{vol}");
		let mut edges: rustc_hash::FxHashMap<(u32, u32), i32> = Default::default();
		q.iter().for_each(|q| (0..4).for_each(|k| *edges.entry((q[k], q[(k + 1) % 4])).or_default() += 1));
		assert!(edges.iter().all(|(e, n)| edges.get(&(e.1, e.0)) == Some(n)));
		assert!(p.iter().all(|p| (p.distance(c) - 9.0).abs() < 0.1));
	}
	/// A box with a ball in it that is not solved, open at the top.
	fn problem(d: Dim) -> (Faces, Vec<f32>, Vec<f32>) {
		let c = d.vec() * Vec3::new(0.5, 0.4, 0.5);
		let r = d.vec().min_element() * 0.2;
		let solid = |x: usize, y: usize, z: usize| Vec3::new(x as f32, y as f32, z as f32).distance(c) < r;
		let inside = |x: usize, y: usize, z: usize| x > 0 && y > 0 && z > 0 && x + 1 < d.0[0] && y + 1 < d.0[1] && z + 1 < d.0[2] && !solid(x, y, z);
		let ties = [0, 1, 2].map(|a| d.fill(|x, y, z| { let mut q = [x, y, z]; if q[a] == 0 { return 0.0; } q[a] -= 1; (inside(x, y, z) && inside(q[0], q[1], q[2])) as u32 as f32 }));
		let open = d.fill(|x, y, z| (inside(x, y, z) && z + 2 == d.0[2]) as u32 as f32);
		let b = d.fill(|x, y, z| if inside(x, y, z) { crate::rnd(1, d.at(x, y, z) as u32, 0) - 0.3 } else { 0.0 });
		(ties, open, b)
	}
	#[test]
	fn pressure_solves_the_equation() {
		for d in [Dim([34, 30, 41]), Dim([67, 66, 66]), Dim([130, 40, 9]), Dim([5, 4, 7])] {
			let (ties, open, b) = problem(d);
			let mut x = Vec::new();
			let (rounds, left) = Poisson::new(d, &ties, &open, 0.5).solve(&b, &mut x, 40, 1e-5);
			println!("{d:?}: {rounds} rounds, {left}");
			assert!(left < 1e-5 && rounds < 20, "{rounds} rounds leave {left}");
			let s = d.steps();
			let mut worst = 0.0f32;
			for z in 1..d.0[2] - 1 {
				for y in 1..d.0[1] - 1 {
					for i in d.at(1, y, z)..d.at(d.0[0] - 1, y, z) {
						let mut t = open[i] * x[i];
						for a in 0..3 {
							t += ties[a][i] * (x[i] - x[i - s[a]]) + ties[a][i + s[a]] * (x[i] - x[i + s[a]]);
						}
						worst = worst.max((t - b[i]).abs());
					}
				}
			}
			assert!(worst < 2e-3, "{worst}");
		}
	}
	#[test]
	#[ignore = "a measurement"]
	fn pressure_takes_so_long() {
		let d = Dim([130, 130, 130]);
		let (ties, open, b) = problem(d);
		let mut x = Vec::new();
		for _ in 0..3 {
			let t = std::time::Instant::now();
			let mut p = Poisson::new(d, &ties, &open, 0.5);
			let a = t.elapsed();
			let r = p.solve(&b, &mut x, 40, 1e-4);
			println!("built {a:?}, all {:?}, {r:?}", t.elapsed());
		}
	}
	#[test]
	fn one_thread_and_many_solve_alike() {
		let d = Dim([40, 50, 60]);
		let (ties, open, b) = problem(d);
		let run = |n: usize| {
			rayon::ThreadPoolBuilder::new().num_threads(n).build().unwrap().install(|| {
				let mut x = Vec::new();
				Poisson::new(d, &ties, &open, 0.5).solve(&b, &mut x, 6, 0.0);
				x
			})
		};
		assert!(run(1) == run(7));
	}
}
