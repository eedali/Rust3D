//! Surfaces for what has none of its own: strands become thin tubes, loose points balls, and a volume gets the box that
//! rays enter it through.
use glam::{Mat3, Quat, Vec2, Vec3};
use r3d_core::random::{jenkins, unit};
use r3d_core::{AttrData, Domain, Hair, Mesh, Volume};
use r3d_geom::TriMesh;
use rayon::prelude::*;

/// Triangles that all strands, or all points, of one object may have together.
const BUDGET: usize = 6_000_000;

/// Edges for a surface that is only looked at: a very big one does without.
fn edges(m: &mut Mesh) {
	if m.corners() < 3_000_000 {
		m.rebuild_edges(&[]);
	} else {
		m.edges = vec![[0, 1]].into();
		m.corner_edges = vec![0; m.corners()].into();
	}
}
/// Tubes along the strands, thinner towards the tip, with what the Curves Info node reads.
pub fn strands(h: &Hair) -> Option<Mesh> {
	let n = h.offsets.len().saturating_sub(1);
	let total: usize = (0..n).map(|i| (h.offsets[i + 1] - h.offsets[i]) as usize).filter(|c| *c > 1).sum();
	if total == 0 {
		return None;
	}
	let sides = if total * 12 < BUDGET / 8 { 6 } else if total * 8 < BUDGET { 4 } else { 3 };
	struct Part {
		at: Vec<Vec3>,
		tangent: Vec<Vec3>,
		along: Vec<f32>,
		thick: Vec<f32>,
		length: f32,
		root: Vec2,
	}
	let made: Vec<Part> = (0..n)
		.into_par_iter()
		.filter_map(|i| {
			let r = h.offsets[i] as usize..h.offsets[i + 1] as usize;
			let p = &h.points[r.clone()];
			if p.len() < 2 {
				return None;
			}
			let own = h.radii.len() == h.points.len();
			let last = (p.len() - 1) as f32;
			let radius = |k: usize| if own { h.radii[r.start + k] } else { h.root_radius + (h.tip_radius - h.root_radius) * k as f32 / last }.max(0.0);
			let mut m = Part { at: Vec::with_capacity(p.len() * sides), tangent: Vec::with_capacity(p.len()), along: Vec::with_capacity(p.len()), thick: Vec::with_capacity(p.len()), length: 0.0, root: h.roots.get(i).copied().unwrap_or(Vec2::ZERO) };
			let mut x = Vec3::ZERO;
			let mut before = Vec3::ZERO;
			for k in 0..p.len() {
				let t = (p[(k + 1).min(p.len() - 1)] - p[k.saturating_sub(1)]).try_normalize().unwrap_or(if k > 0 { before } else { Vec3::Z });
				// the ring is carried along without spinning
				x = if k == 0 { t.any_orthonormal_vector() } else { Quat::from_rotation_arc(before, t) * x };
				x = (x - t * t.dot(x)).normalize_or(t.any_orthonormal_vector());
				let f = Mat3::from_cols(x, t.cross(x), t);
				if k > 0 {
					m.length += p[k].distance(p[k - 1]);
				}
				let r = radius(k);
				for s in 0..sides {
					let (b, a) = (s as f32 / sides as f32 * std::f32::consts::TAU).sin_cos();
					m.at.push(p[k] + f * Vec3::new(a * r, b * r, 0.0));
				}
				m.tangent.push(t);
				m.along.push(m.length);
				m.thick.push(r * 2.0);
				before = t;
			}
			Some(m)
		})
		.collect();
	let rings: usize = made.iter().map(|m| m.along.len()).sum();
	let quads = (rings - made.len()) * sides;
	let (mut at, mut verts, mut uv) = (Vec::with_capacity(rings * sides), Vec::with_capacity(quads * 4), Vec::with_capacity(quads * 4));
	let (mut tangent, mut along, mut thick, mut length, mut random) = (Vec::with_capacity(rings * sides), Vec::with_capacity(rings * sides), Vec::with_capacity(rings * sides), Vec::with_capacity(rings * sides), Vec::with_capacity(rings * sides));
	for (i, m) in made.iter().enumerate() {
		let base = at.len() as u32;
		at.extend_from_slice(&m.at);
		let rnd = unit(jenkins([i as u32, 0]));
		for k in 0..m.along.len() {
			for _ in 0..sides {
				tangent.push(m.tangent[k]);
				along.push(m.along[k] / m.length.max(1e-20));
				thick.push(m.thick[k]);
				length.push(m.length);
				random.push(rnd);
			}
		}
		let s = sides as u32;
		for k in 0..m.along.len() as u32 - 1 {
			for q in 0..s {
				let (a, b) = (base + k * s + q, base + k * s + (q + 1) % s);
				verts.extend([a, b, b + s, a + s]);
				uv.extend([m.root; 4]);
			}
		}
	}
	let mut m = Mesh { name: "Strands".into(), positions: at.into(), face_offsets: (0..=quads as u32).map(|i| i * 4).collect::<Vec<_>>().into(), corner_verts: verts.into(), materials: h.materials.clone(), ..Default::default() };
	if h.roots.len() == n {
		m.set_attr("UVMap", Domain::Corner, AttrData::Vec2(uv.into()));
	}
	m.set_attr("hair_tangent", Domain::Vertex, AttrData::Vec3(tangent.into()));
	m.set_attr("hair_intercept", Domain::Vertex, AttrData::F32(along.into()));
	m.set_attr("hair_thickness", Domain::Vertex, AttrData::F32(thick.into()));
	m.set_attr("hair_length", Domain::Vertex, AttrData::F32(length.into()));
	m.set_attr("hair_random", Domain::Vertex, AttrData::F32(random.into()));
	edges(&mut m);
	Some(m)
}

/// A ball for every loose point, as round as their number allows.
pub fn balls(p: &Mesh, old: Option<&TriMesh>) -> TriMesh {
	let n = p.verts();
	let ball = if n * 20 <= BUDGET {
		let level = (0..4).rev().find(|l| n * (20 << (2 * l)) <= BUDGET / 2).unwrap_or(0);
		r3d_geom::prim::ico_sphere(1.0, level + 1)
	} else {
		grain(n * 8 <= BUDGET)
	};
	TriMesh::cloud(p, &ball, old)
}

/// Eight or four sides for points so many that each is a pixel. As large as the ball: the mean silhouette of a body without
/// hollows is a quarter of its surface (Cauchy).
fn grain(eight: bool) -> Mesh {
	if eight {
		let r = 1.347;
		let v = [Vec3::X, -Vec3::X, Vec3::Y, -Vec3::Y, Vec3::Z, -Vec3::Z].map(|v| v * r);
		return Mesh::from_faces("Grain", v.to_vec(), &[[0, 2, 4], [2, 1, 4], [1, 3, 4], [3, 0, 4], [2, 0, 5], [1, 2, 5], [3, 1, 5], [0, 3, 5]]);
	}
	let r = 1.649 / 3f32.sqrt();
	Mesh::from_faces("Grain", vec![Vec3::new(r, r, r), Vec3::new(-r, -r, r), Vec3::new(-r, r, -r), Vec3::new(r, -r, -r)], &[[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]])
}

/// The box round everything in the grids that is not empty.
pub fn hull(v: &Volume) -> Option<Mesh> {
	let first = v.grids.values().next()?;
	let back = first.transform.inverse();
	let (mut lo, mut hi) = (Vec3::MAX, Vec3::MIN);
	for g in v.grids.values().filter(|g| g.dims.min_element() > 0) {
		let (nx, ny) = (g.dims.x as usize, g.dims.y as usize);
		let c = g.channels.max(1) as usize;
		// rows that hold something, plane by plane
		let some = g
			.data
			.par_chunks(nx * ny * c)
			.enumerate()
			.map(|(z, s)| {
				let (mut a, mut b) = (Vec3::MAX, Vec3::MIN);
				for (y, r) in s.chunks(nx * c).enumerate() {
					if let (Some(l), Some(h)) = (r.iter().position(|v| *v != 0.0), r.iter().rposition(|v| *v != 0.0)) {
						// what is stored in a cell reaches to the middles of the cells next to it
						a = a.min(Vec3::new((l / c) as f32 - 0.5, y as f32 - 0.5, z as f32 - 0.5));
						b = b.max(Vec3::new((h / c) as f32 + 1.5, y as f32 + 1.5, z as f32 + 1.5));
					}
				}
				(a, b)
			})
			.reduce(|| (Vec3::MAX, Vec3::MIN), |x, y| (x.0.min(y.0), x.1.max(y.1)));
		if some.0.x > some.1.x {
			continue;
		}
		let m = back * g.transform;
		for k in 0..8 {
			let q = m.transform_point3(Vec3::new([some.0.x, some.1.x][k & 1], [some.0.y, some.1.y][k >> 1 & 1], [some.0.z, some.1.z][k >> 2]));
			(lo, hi) = (lo.min(q), hi.max(q));
		}
	}
	if lo.x >= hi.x {
		return None;
	}
	let mut m = r3d_geom::prim::cube(1.0);
	let flip = first.transform.determinant() < 0.0;
	m.positions = m.positions.iter().map(|p| first.transform.transform_point3(lo + (*p + 0.5) * (hi - lo))).collect::<Vec<_>>().into();
	if flip {
		// a mirrored grid would show the inside of the box
		let o = m.face_offsets.to_vec();
		let c = m.corner_verts.make_mut();
		o.windows(2).for_each(|w| c[w[0] as usize..w[1] as usize].reverse());
	}
	m.attrs.clear();
	m.materials = v.materials.clone();
	Some(m)
}

#[cfg(test)]
mod tests {
	use super::*;
	use glam::{Mat4, UVec3};
	use r3d_core::Grid;
	#[test]
	fn strands_points_and_boxes() {
		let h = Hair { points: vec![Vec3::ZERO, Vec3::Z, Vec3::Z * 2.0, Vec3::X, Vec3::X + Vec3::Y].into(), offsets: vec![0, 3, 5].into(), root_radius: 0.1, tip_radius: 0.0, ..Default::default() };
		let m = strands(&h).unwrap();
		m.check().unwrap();
		assert_eq!((m.verts(), m.faces()), (30, 18));
		assert!((m.positions[0].truncate().length() - 0.1).abs() < 1e-6 && m.positions[12] == Vec3::Z * 2.0);
		// all faces look outwards
		assert!((0..12).all(|f| m.face_normal(f).dot(m.face_verts(f).iter().map(|v| m.positions[*v as usize]).sum::<Vec3>() * Vec3::new(1.0, 1.0, 0.0)) > 0.0));
		assert_eq!(m.floats("hair_length").unwrap()[0], 2.0);

		let mut p = Mesh { positions: vec![Vec3::ZERO, Vec3::X * 5.0].into(), ..Default::default() };
		p.set_attr("radius", Domain::Vertex, AttrData::F32(vec![1.0, 2.0].into()));
		let b = balls(&p, None).whole().into_owned();
		b.check().unwrap();
		assert!(b.positions[b.verts() - 1].distance(Vec3::X * 5.0) - 2.0 < 1e-5 && b.floats("radius").unwrap()[b.verts() - 1] == 2.0);

		for eight in [true, false] {
			let g = grain(eight);
			g.check().unwrap();
			let area: f32 = (0..g.faces()).map(|f| { let v = g.face_verts(f); let [a, b, c] = [0, 1, 2].map(|i| g.positions[v[i] as usize]); let n = (b - a).cross(c - a); assert!(n.dot(a + b + c) > 0.0); n.length() * 0.5 }).sum();
			assert!((area / 4.0 / std::f32::consts::PI - 1.0).abs() < 0.01, "{area}");
		}

		let mut d = vec![0.0; 64];
		d[1 + 4 + 16] = 1.0;
		let v = Volume { grids: [("density".to_string(), Grid { dims: UVec3::splat(4), channels: 1, data: d.into(), transform: Mat4::from_scale(Vec3::splat(2.0)) })].into(), ..Default::default() };
		let (lo, hi) = hull(&v).unwrap().bounds().unwrap();
		assert!(lo.abs_diff_eq(Vec3::splat(1.0), 1e-5) && hi.abs_diff_eq(Vec3::splat(5.0), 1e-5), "{lo} {hi}");
	}

	#[test]
	#[ignore = "a measurement"]
	fn a_million_points() {
		let n = 1_000_000;
		let mut p = Mesh { positions: (0..n).map(|i| Vec3::new((i % 100) as f32, (i / 100 % 100) as f32, (i / 10000) as f32)).collect::<Vec<_>>().into(), ..Default::default() };
		p.set_attr("radius", Domain::Vertex, AttrData::F32(vec![0.1; n].into()));
		p.set_attr("velocity", Domain::Vertex, AttrData::Vec3(vec![Vec3::X; n].into()));
		p.set_attr("age", Domain::Vertex, AttrData::F32(vec![0.1; n].into()));
		p.set_attr("id", Domain::Vertex, AttrData::I32(vec![1; n].into()));
		let mut old = None;
		for _ in 0..5 {
			let t = std::time::Instant::now();
			let b = balls(&p, old.as_ref());
			println!("{:?} {}", t.elapsed(), b.indices.len());
			old = Some(b);
		}
	}
}
