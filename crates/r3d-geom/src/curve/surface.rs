//! NURBS surfaces (Piegl and Tiller, "The NURBS Book"): a net of weighted points becomes a grid of faces.
use super::Knots;
use crate::flat;
use glam::{Vec3, Vec4};
use r3d_core::Mesh;

#[derive(Clone, Debug, Default)]
pub struct Net {
	/// place and weight, u first
	pub points: Vec<Vec4>,
	pub count: [usize; 2],
	pub order: [usize; 2],
	pub cyclic: [bool; 2],
	/// run up to the first and the last points
	pub endpoint: [bool; 2],
	/// made of pieces that share their ends
	pub bezier: [bool; 2],
	/// steps for every point
	pub resolution: [usize; 2],
}
/// For every step along one side: the first point that counts, and the weights of `order` points from there.
fn steps(s: &Net, a: usize) -> Vec<(usize, Vec<f32>)> {
	let (n, cyclic) = (s.count[a], s.cyclic[a]);
	let Some(kn) = Knots::new(n, s.order[a], cyclic, s.endpoint[a], s.bezier[a]) else { return (0..n).map(|i| (i, vec![1.0])).collect() };
	let count = (n * s.resolution[a].max(1)).max(2);
	(0..count)
		.map(|i| {
			let mut w = vec![0.0; kn.k];
			(kn.weights(i as f32 / (if cyclic { count } else { count - 1 }) as f32, &mut w), w)
		})
		.collect()
}
/// The surface as smooth quads.
pub fn mesh(s: &Net) -> Option<Mesh> {
	let [nu, nv] = s.count;
	if nu < 2 || nv < 2 || s.points.len() != nu * nv {
		return None;
	}
	let [u, v] = [0, 1].map(|a| steps(s, a));
	let mut p = Vec::with_capacity(u.len() * v.len());
	for (j0, wv) in &v {
		// the row of the net at this height
		let row: Vec<Vec4> = (0..nu).map(|i| wv.iter().enumerate().map(|(j, w)| { let c = s.points[i + nu * ((j0 + j) % nv)]; (c.truncate() * c.w).extend(c.w) * *w }).sum()).collect();
		for (i0, wu) in &u {
			let c: Vec4 = wu.iter().enumerate().map(|(i, w)| row[(i0 + i) % nu] * *w).sum();
			p.push(if c.w.abs() > 1e-20 { c.truncate() / c.w } else { Vec3::ZERO });
		}
	}
	let (cu, cv) = (u.len(), v.len());
	let mut corners = Vec::new();
	for y in 0..cv - !s.cyclic[1] as usize {
		for x in 0..cu - !s.cyclic[0] as usize {
			let at = |x: usize, y: usize| (x % cu + cu * (y % cv)) as u32;
			corners.extend([at(x, y), at(x, y + 1), at(x + 1, y + 1), at(x + 1, y)]);
		}
	}
	let mut m = Mesh { positions: p.into(), face_offsets: (0..=corners.len() as u32 / 4).map(|i| 4 * i).collect(), corner_verts: corners.into(), ..Default::default() };
	let (e, ce) = flat::find_edges(m.verts(), &m.face_offsets, &m.corner_verts, &[]);
	(m.edges, m.corner_edges) = (e.into(), ce.into());
	Some(m)
}

#[cfg(test)]
mod tests {
	use super::*;
	/// A quarter of a cylinder is exact with the weights of the book, and its ends lie on the corner points.
	#[test]
	fn circles_are_round() {
		let k = std::f32::consts::FRAC_1_SQRT_2;
		let points = [0.0, 1.0].iter().flat_map(|z| [Vec4::new(1.0, 0.0, *z, 1.0), Vec4::new(1.0, 1.0, *z, k), Vec4::new(0.0, 1.0, *z, 1.0)]).collect();
		let m = mesh(&Net { points, count: [3, 2], order: [3, 2], endpoint: [true; 2], resolution: [6, 2], ..Default::default() }).unwrap();
		assert_eq!((m.verts(), m.faces()), (18 * 4, 17 * 3));
		assert!(m.positions.iter().all(|p| (p.truncate().length() - 1.0).abs() < 1e-5));
		assert!((m.positions[0] - Vec3::X).length() < 1e-6 && (m.positions[17] - Vec3::Y).length() < 1e-6);
	}
}
