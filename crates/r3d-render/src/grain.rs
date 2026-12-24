//! Random numbers for grain and dither. The stream is that of NumPy's `default_rng(seed)`, so pictures developed by the
//! older Python darkroom and by this one carry the same grain.
use std::sync::LazyLock;

pub struct Rng {
	state: u128,
	inc: u128,
	spare: Option<u32>,
}
const MULT: u128 = 0x2360_ed05_1fc6_5da4_4385_df64_9fcc_f645;

impl Rng {
	pub fn new(seed: u64) -> Rng {
		// seed sequence with a pool of four words
		let mut k: u32 = 0x43b0_d7e5;
		let mut hash = |v: u32| {
			let mut v = v ^ k;
			k = k.wrapping_mul(0x931e_8875);
			v = v.wrapping_mul(k);
			v ^ (v >> 16)
		};
		let words = [seed as u32, (seed >> 32) as u32, 0, 0];
		let mut pool = words.map(&mut hash);
		for a in 0..4 {
			for b in 0..4 {
				if a != b {
					let h = hash(pool[a]);
					let r = 0xca01_f9ddu32.wrapping_mul(pool[b]).wrapping_sub(0x4973_f715u32.wrapping_mul(h));
					pool[b] = r ^ (r >> 16);
				}
			}
		}
		let mut k: u32 = 0x8b51_f9dd;
		let w: [u64; 8] = std::array::from_fn(|i| {
			let mut v = pool[i % 4] ^ k;
			k = k.wrapping_mul(0x58f3_8ded);
			v = v.wrapping_mul(k);
			(v ^ (v >> 16)) as u64
		});
		let q = |i: usize| (w[i * 2] | w[i * 2 + 1] << 32) as u128;
		let (init, seq) = (q(0) << 64 | q(1), q(2) << 64 | q(3));
		let mut r = Rng { state: 0, inc: seq << 1 | 1, spare: None };
		r.step();
		r.state = r.state.wrapping_add(init);
		r.step();
		r
	}
	fn step(&mut self) {
		self.state = self.state.wrapping_mul(MULT).wrapping_add(self.inc);
	}
	pub fn next64(&mut self) -> u64 {
		self.step();
		let s = self.state;
		((s >> 64) as u64 ^ s as u64).rotate_right((s >> 122) as u32)
	}
	#[inline]
	pub fn next32(&mut self) -> u32 {
		match self.spare.take() {
			Some(v) => v,
			None => {
				let v = self.next64();
				self.spare = Some((v >> 32) as u32);
				v as u32
			}
		}
	}
	/// Even over [0, 1).
	#[inline]
	pub fn uniform(&mut self) -> f32 {
		(self.next32() >> 8) as f32 * (1.0 / 16_777_216.0)
	}
	/// Bell curve of width 1 (ziggurat).
	#[inline]
	pub fn normal(&mut self) -> f32 {
		let t = &*TABLES;
		loop {
			let r = self.next32();
			let i = (r & 0xff) as usize;
			let m = (r >> 9) & 0x7f_ffff;
			let x = m as f32 * t.w[i];
			let x = if r >> 8 & 1 != 0 { -x } else { x };
			if m < t.k[i] {
				return x;
			}
			if i == 0 {
				loop {
					let a = -(1.0 / R as f32) * (-self.uniform()).ln_1p();
					let b = -(-self.uniform()).ln_1p();
					if b + b > a * a {
						return if m >> 8 & 1 != 0 { -(R as f32 + a) } else { R as f32 + a };
					}
				}
			} else if (t.f[i - 1] - t.f[i]) * self.uniform() + t.f[i] < (-0.5 * x as f64 * x as f64).exp() as f32 {
				return x;
			}
		}
	}
}

const R: f64 = 3.6541528853610088;
struct Tables {
	k: [u32; 256],
	w: [f32; 256],
	f: [f32; 256],
}
static TABLES: LazyLock<Tables> = LazyLock::new(|| {
	let area = 0.00492867323399;
	let m = (1u64 << 23) as f64;
	let bell = |x: f64| (-0.5 * x * x).exp();
	let mut t = Tables { k: [0; 256], w: [0.0; 256], f: [0.0; 256] };
	let q = area / bell(R);
	t.k[0] = (R / q * m) as u32;
	t.w[0] = (q / m) as f32;
	t.w[255] = (R / m) as f32;
	t.f[0] = 1.0;
	t.f[255] = bell(R) as f32;
	let (mut d, mut last) = (R, R);
	for i in (1..255).rev() {
		d = (-2.0 * (area / d + bell(d)).ln()).sqrt();
		t.k[i + 1] = (d / last * m) as u32;
		last = d;
		t.f[i] = bell(d) as f32;
		t.w[i] = (d / m) as f32;
	}
	t
});

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn same_stream_as_numpy() {
		// numpy.random.default_rng(52): standard_normal(1_000_000, float32), then random(4, float32)
		let mut r = Rng::new(52);
		let v: Vec<f32> = (0..1_000_000).map(|_| r.normal()).collect();
		let sum: f64 = v.iter().map(|x| *x as f64).sum();
		let (lo, hi) = v.iter().fold((0f32, 0f32), |a, x| (a.0.min(*x), a.1.max(*x)));
		assert_eq!(v[..4], [-0.860439658164978, 0.4540557265281677, 0.10487707704305649, 0.9777045249938965]);
		assert!((sum - 1710.920563670139).abs() < 1e-3, "{sum}");
		assert_eq!((lo, hi), (-5.1080666, 4.6470747));
		assert_eq!([r.uniform(), r.uniform(), r.uniform(), r.uniform()], [0.2638092637062073, 0.04848819971084595, 0.9739742279052734, 0.3407207131385803]);
	}
}
