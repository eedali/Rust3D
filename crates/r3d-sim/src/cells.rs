//! Points sorted into cells of a grid without borders: who is near whom.
use glam::{IVec3, Vec3};
use rayon::prelude::*;

pub struct Cells {
	inv: f32,
	mask: u32,
	at: Vec<u32>,
	/// cell and number of each point, by bucket; its place beside it so that a search stays in one stretch of memory
	key: Vec<u64>,
	pub order: Vec<u32>,
	pub place: Vec<Vec3>,
}
fn cell(p: Vec3, inv: f32) -> IVec3 {
	(p * inv).floor().as_ivec3()
}
fn pack(c: IVec3) -> u64 {
	let f = |x: i32| (x as i64 & 0x1f_ffff) as u64;
	f(c.x) | f(c.y) << 21 | f(c.z) << 42
}
fn bucket(k: u64, mask: u32) -> u32 {
	(k.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 32) as u32 & mask
}
impl Cells {
	pub fn new(p: &[Vec3], size: f32) -> Cells {
		let inv = 1.0 / size.max(1e-9);
		let mask = (p.len().max(8).next_power_of_two() - 1) as u32;
		let mut l: Vec<(u32, u32)> = p.par_iter().with_min_len(4096).enumerate().map(|(i, p)| (bucket(pack(cell(*p, inv)), mask), i as u32)).collect();
		// number after bucket: the order is the same every time
		l.par_sort_unstable();
		let mut at = vec![0u32; mask as usize + 2];
		l.iter().for_each(|x| at[x.0 as usize + 1] += 1);
		(0..=mask as usize).for_each(|i| at[i + 1] += at[i]);
		let place: Vec<Vec3> = l.par_iter().with_min_len(4096).map(|x| p[x.1 as usize]).collect();
		let key = place.par_iter().with_min_len(4096).map(|p| pack(cell(*p, inv))).collect();
		Cells { inv, mask, at, key, order: l.par_iter().with_min_len(4096).map(|x| x.1).collect(), place }
	}
	/// Every point within `r` of `q`, with the square of its distance.
	#[inline]
	pub fn each(&self, q: Vec3, r: f32, mut f: impl FnMut(u32, Vec3, f32)) {
		let (a, b) = (cell(q - r, self.inv), cell(q + r, self.inv));
		let r2 = r * r;
		for z in a.z..=b.z {
			for y in a.y..=b.y {
				for x in a.x..=b.x {
					let k = pack(IVec3::new(x, y, z));
					let c = bucket(k, self.mask) as usize;
					for i in self.at[c] as usize..self.at[c + 1] as usize {
						if self.key[i] == k {
							let d = self.place[i].distance_squared(q);
							if d <= r2 {
								f(self.order[i], self.place[i], d);
							}
						}
					}
				}
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn finds_all_neighbours_once() {
		let p: Vec<Vec3> = (0..2000).map(|i| { let f = i as f32; Vec3::new((f * 0.731).sin(), (f * 1.137).cos(), (f * 0.377).sin()) * 3.0 }).collect();
		let c = Cells::new(&p, 0.4);
		for (i, q) in p.iter().enumerate().step_by(37) {
			for r in [0.2, 0.4, 0.9] {
				let mut a = Vec::new();
				c.each(*q, r, |j, _, _| a.push(j));
				a.sort();
				let b: Vec<u32> = (0..p.len() as u32).filter(|j| p[*j as usize].distance_squared(*q) <= r * r).collect();
				assert_eq!(a, b, "{i} {r}");
			}
		}
	}
}
