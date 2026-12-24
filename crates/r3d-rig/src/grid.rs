//! Points sorted into cells, for "what is near here".
use glam::{IVec3, Vec3};
use r3d_core::Buf;
use rayon::prelude::*;
use std::sync::Arc;

pub struct Grid {
	cell: f32,
	/// cell key and point, sorted
	list: Vec<(u64, u32)>,
}
fn key(c: IVec3) -> u64 {
	let f = |v: i32| (v as i64 + (1 << 20)) as u64 & 0x1f_ffff;
	f(c.x) << 42 | f(c.y) << 21 | f(c.z)
}
impl Grid {
	pub fn new(p: &[Vec3], cell: f32) -> Grid {
		let cell = cell.max(1e-9);
		let mut list: Vec<(u64, u32)> = p.par_iter().enumerate().with_min_len(4096).map(|(i, p)| (key((*p / cell).floor().as_ivec3()), i as u32)).collect();
		list.par_sort_unstable();
		Grid { cell, list }
	}
	/// Cells of a size that holds a few points each.
	pub fn fitted(p: &[Vec3]) -> Grid {
		let (a, b) = p.iter().fold((Vec3::MAX, Vec3::MIN), |b, p| (b.0.min(*p), b.1.max(*p)));
		let d = if p.is_empty() { Vec3::ONE } else { b - a };
		// points of a mesh lie on a surface
		let area = 2.0 * (d.x * d.y + d.y * d.z + d.z * d.x);
		Grid::new(p, (2.0 * area / p.len().max(1) as f32).sqrt().max(d.max_element() * 1e-5))
	}
	/// Points in the box of cells about a ball; the caller tests the distance.
	pub fn near(&self, p: Vec3, r: f32, mut f: impl FnMut(u32)) {
		let (a, b) = (((p - r) / self.cell).floor().as_ivec3(), ((p + r) / self.cell).floor().as_ivec3());
		// (as decimal numbers: the box of a very large ball has more cells than whole numbers can count)
		let size = b.as_dvec3() - a.as_dvec3() + 1.0;
		if size.x * size.y * size.z > self.list.len() as f64 {
			self.list.iter().for_each(|x| f(x.1));
			return;
		}
		for x in a.x..=b.x {
			for y in a.y..=b.y {
				// cells along Z follow each other
				let (lo, hi) = (key(IVec3::new(x, y, a.z)), key(IVec3::new(x, y, b.z)));
				let i = self.list.partition_point(|l| l.0 < lo);
				self.list[i..].iter().take_while(|l| l.0 <= hi).for_each(|l| f(l.1));
			}
		}
	}
	/// Nearest point within `r`.
	pub fn nearest(&self, all: &[Vec3], p: Vec3, r: f32) -> Option<u32> {
		// mostly there is one close by, however far one may look
		let mut near = self.cell.min(r);
		loop {
			let mut best = (near * near, None);
			self.near(p, near, |i| {
				let d = all[i as usize].distance_squared(p);
				if d <= best.0 {
					best = (d, Some(i));
				}
			});
			if best.1.is_some() || near >= r || !r.is_finite() && near > 1e18 {
				return best.1;
			}
			near = (near * 4.0).min(r);
		}
	}
}
type Kept = Option<(Buf<Vec3>, Arc<Grid>)>;
static LAST: parking_lot::Mutex<Kept> = parking_lot::Mutex::new(None);
/// Grid of a mesh, kept for the next dab of the brush.
pub fn grid_of(p: &Buf<Vec3>) -> Arc<Grid> {
	if let Some((q, g)) = &*LAST.lock()
		&& q.same(p)
	{
		return g.clone();
	}
	let g = Arc::new(Grid::fitted(p));
	*LAST.lock() = Some((p.clone(), g.clone()));
	g
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn finds_what_a_search_through_all_finds() {
		let h = |i: i64| r3d_anim::curve::hash(i) as f32;
		let p: Vec<Vec3> = (0..2000).map(|i| Vec3::new(h(i * 3), h(i * 3 + 1), h(i * 3 + 2)) * 5.0).collect();
		let g = Grid::fitted(&p);
		for k in 0..100 {
			let q = Vec3::new(h(k * 3 + 90000), h(k * 3 + 90001), h(k * 3 + 90002)) * 5.0;
			let mut n = 0;
			g.near(q, 0.8, |i| n += (p[i as usize].distance(q) <= 0.8) as u32);
			assert_eq!(n, p.iter().filter(|p| p.distance(q) <= 0.8).count() as u32);
			let best = (0..p.len()).filter(|i| p[*i].distance(q) <= 0.8).min_by(|a, b| p[*a].distance(q).total_cmp(&p[*b].distance(q)));
			assert_eq!(g.nearest(&p, q, 0.8).map(|i| i as usize), best);
			let any = (0..p.len()).min_by(|a, b| p[*a].distance(q).total_cmp(&p[*b].distance(q)));
			assert_eq!(g.nearest(&p, q, 1e12).map(|i| i as usize), any);
		}
	}
}
