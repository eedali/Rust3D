//! Mesh primitives.
use super::*;
use glam::{Vec2, Vec3};
use r3d_core::{AttrData, Domain, Mesh, attr};
use r3d_geom::prim;
use rustc_hash::FxHashMap;
use std::f32::consts::{PI, TAU};

/// A grid of `nx` by `ny` vertices round the origin, numbered along y first: graphs read places from the index.
pub fn grid(sx: f32, sy: f32, nx: u32, ny: u32) -> Mesh {
	let (nx, ny) = (nx.max(1) as usize, ny.max(1) as usize);
	let (fx, fy) = (nx - 1, ny - 1);
	let at = |i: usize, n: usize| if n < 2 { 0.5 } else { i as f32 / (n - 1) as f32 };
	let positions = par(nx * ny, |k| Vec3::new((at(k / ny, nx) - 0.5) * sx, (at(k % ny, ny) - 0.5) * sy, 0.0));
	// edges along y first, then along x
	let ey = fy * nx;
	let edges = par(ey + ny * fx, |e| {
		if e < ey {
			let v = (e / fy * ny + e % fy) as u32;
			[v, v + 1]
		} else {
			let v = ((e - ey) % fx * ny + (e - ey) / fx) as u32;
			[v, v + ny as u32]
		}
	});
	let faces = fx * fy;
	let corner = |c: usize| {
		let f = c / 4;
		(f / fy, f % fy, c % 4)
	};
	let corner_verts = par(faces * 4, |c| {
		let (i, j, k) = corner(c);
		(i * ny + j + [0, ny, ny + 1, 1][k]) as u32
	});
	let corner_edges = par(faces * 4, |c| {
		let (i, j, k) = corner(c);
		(match k {
			0 => ey + j * fx + i,
			1 => (i + 1) * fy + j,
			2 => ey + (j + 1) * fx + i,
			_ => i * fy + j,
		}) as u32
	});
	let uv = par(faces * 4, |c| {
		let (i, j, k) = corner(c);
		Vec2::new(at(i + [0, 1, 1, 0][k], nx), at(j + [0, 0, 1, 1][k], ny))
	});
	let mut m = Mesh { name: "Grid".into(), positions: positions.into(), edges: edges.into(), face_offsets: (0..=faces as u32).map(|f| f * 4).collect(), corner_verts: corner_verts.into(), corner_edges: corner_edges.into(), ..Default::default() };
	if faces > 0 {
		m.set_attr(attr::UV, Domain::Corner, AttrData::Vec2(uv.into()));
	}
	m
}
/// Icosahedron that stands on a corner, its triangles cut into `2^(level - 1)` pieces per side. The order of its parts is the one people know:
/// corners, points along the edges, points inside the faces from the last to the first.
pub fn ico(radius: f32, level: u32) -> Mesh {
	const EDGES: [[u32; 2]; 30] = [[2, 0], [0, 1], [1, 2], [5, 1], [0, 5], [3, 0], [2, 3], [4, 0], [3, 4], [4, 5], [10, 1], [5, 10], [6, 2], [1, 6], [7, 3], [2, 7], [8, 4], [3, 8], [9, 5], [4, 9], [10, 6], [6, 7], [7, 8], [8, 9], [9, 10], [11, 6], [10, 11], [11, 7], [11, 8], [11, 9]];
	const FACES: [[u32; 3]; 20] = [[0, 1, 2], [1, 0, 5], [0, 2, 3], [0, 3, 4], [0, 4, 5], [1, 5, 10], [2, 1, 6], [3, 2, 7], [4, 3, 8], [5, 4, 9], [1, 10, 6], [2, 6, 7], [3, 7, 8], [4, 8, 9], [5, 9, 10], [6, 10, 11], [7, 6, 11], [8, 7, 11], [9, 8, 11], [10, 9, 11]];
	const MAP: [[(u8, u8); 3]; 20] = [[(2, 0), (3, 1), (1, 1)], [(3, 1), (4, 0), (5, 1)], [(10, 0), (11, 1), (9, 1)], [(8, 0), (9, 1), (7, 1)], [(6, 0), (7, 1), (5, 1)], [(3, 1), (5, 1), (4, 2)], [(1, 1), (3, 1), (2, 2)], [(9, 1), (11, 1), (10, 2)], [(7, 1), (9, 1), (8, 2)], [(5, 1), (7, 1), (6, 2)], [(3, 1), (4, 2), (2, 2)], [(1, 1), (2, 2), (0, 2)], [(9, 1), (10, 2), (8, 2)], [(7, 1), (8, 2), (6, 2)], [(5, 1), (6, 2), (4, 2)], [(2, 2), (4, 2), (3, 3)], [(0, 2), (2, 2), (1, 3)], [(8, 2), (10, 2), (9, 3)], [(6, 2), (8, 2), (7, 3)], [(4, 2), (6, 2), (5, 3)]];
	let n = 1u32 << (level.clamp(1, 9) - 1);
	let ring = |i: u32, z: f32| (Vec2::from_angle((i as f32 * 2.0 - 1.0) * PI / 5.0) * 0.8f32.sqrt() * if z < 0.0 { 1.0 } else { -1.0 }).extend(z);
	let mut c = vec![-Vec3::Z];
	c.extend((0..5).map(|i| ring((5 - i) % 5, -0.2f32.sqrt())));
	c.extend((0..5).map(|i| ring((7 - i) % 5, 0.2f32.sqrt())));
	c.push(Vec3::Z);
	let mut p = c.clone();
	for e in EDGES {
		p.extend((1..n).map(|i| c[e[0] as usize].lerp(c[e[1] as usize], i as f32 / n as f32)));
	}
	for f in FACES.iter().rev() {
		for z in (1..n.saturating_sub(1)).rev() {
			p.extend((1..n - z).map(|y| c[f[0] as usize] * (n - z - y) as f32 + c[f[1] as usize] * y as f32 + c[f[2] as usize] * z as f32));
		}
	}
	p.iter_mut().for_each(|p| *p = p.normalize() * radius);
	let side: FxHashMap<[u32; 2], u32> = EDGES.iter().enumerate().map(|(i, e)| (*e, i as u32)).collect();
	let inner = (n - 1) * n.saturating_sub(2) / 2;
	// a point of face f by its shares of the three corners
	let along = |a: u32, b: u32, i: u32| match side.get(&[a, b]) {
		Some(e) => 12 + e * (n - 1) + i - 1,
		None => 12 + side[&[b, a]] * (n - 1) + n - i - 1,
	};
	let at = |f: usize, [x, y, z]: [u32; 3]| {
		let t = FACES[f];
		match [x, y, z] {
			[_, 0, 0] => t[0],
			[0, _, 0] => t[1],
			[0, 0, _] => t[2],
			[_, _, 0] => along(t[0], t[1], y),
			[0, _, _] => along(t[1], t[2], z),
			[_, 0, _] => along(t[2], t[0], x),
			_ => 12 + 30 * (n - 1) + (19 - f as u32) * inner + (n - 1 - z) * (n - 2 - z) / 2 + y - 1,
		}
	};
	let (mut edges, mut verts, mut uv) = (Vec::new(), Vec::new(), Vec::new());
	edges.extend(EDGES.iter().map(|e| [if n > 1 { along(e[0], e[1], n - 1) } else { e[0] }, e[1]]));
	for e in EDGES.iter().filter(|_| n > 1) {
		edges.push([e[0], along(e[0], e[1], 1)]);
		edges.extend((1..n - 1).map(|i| [along(e[0], e[1], i), along(e[0], e[1], i + 1)]));
	}
	let mut face = |f: usize, t: [[u32; 3]; 3]| {
		for w in t {
			verts.push(at(f, w));
			let m = (0..3).map(|k| Vec2::new(MAP[f][k].0 as f32 / 11.0, MAP[f][k].1 as f32 * 0.15745) * w[k] as f32).sum::<Vec2>() / n as f32;
			uv.push(m);
		}
	};
	(0..20).for_each(|f| face(f, if n > 1 { [[n, 0, 0], [n - 1, 1, 0], [n - 1, 0, 1]] } else { [[1, 0, 0], [0, 1, 0], [0, 0, 1]] }));
	for f in (0..20).rev().filter(|_| n > 1) {
		for z in (1..n).rev() {
			face(f, [[n - z, 0, z], [n - z - 1, 1, z], [n - z - 1, 0, z + 1]]);
			let row = |y: u32| [at(f, [n - z - y, y, z]), at(f, [n - z - y - 1, y + 1, z])];
			edges.push(row(n - z - 1));
			edges.extend((0..n - z - 1).map(row));
		}
		for z in (1..n).rev() {
			for y in 0..n - z {
				let x = n - z - y;
				let (a, b, up) = ([x, y, z], [x - 1, y + 1, z], [x, y + 1, z - 1]);
				face(f, [a, up, b]);
				face(f, [up, [x - 1, y + 2, z - 1], b]);
				edges.extend([[at(f, a), at(f, up)], [at(f, b), at(f, up)]]);
			}
		}
	}
	let known: FxHashMap<[u32; 2], u32> = edges.iter().enumerate().map(|(i, e)| ([e[0].min(e[1]), e[0].max(e[1])], i as u32)).collect();
	let corner_edges = par(verts.len(), |c| {
		let (a, b) = (verts[c], verts[if c % 3 == 2 { c - 2 } else { c + 1 }]);
		known[&[a.min(b), a.max(b)]]
	});
	let mut m = Mesh { name: "Ico Sphere".into(), positions: p.into(), edges: edges.into(), face_offsets: (0..=verts.len() as u32 / 3).map(|f| f * 3).collect(), corner_verts: verts.into(), corner_edges: corner_edges.into(), ..Default::default() };
	m.set_attr(attr::UV, Domain::Corner, AttrData::Vec2(uv.into()));
	m
}
/// A box with `n` vertices along every axis; one vertex makes it flat there. UVs are the box unfolded into a cross.
fn cuboid(size: Vec3, n: [u32; 3]) -> Mesh {
	let one = |a: usize| n[a] < 2;
	let turned = |mut m: Mesh, f: &dyn Fn(Vec3) -> Vec3| {
		m.positions = m.positions.iter().map(|p| f(*p)).collect();
		m
	};
	match [one(0), one(1), one(2)] {
		[false, false, false] => {}
		[_, _, true] => return grid(size.x, size.y, n[0], n[1]),
		[_, true, _] => return turned(grid(size.x, size.z, n[0], n[2]), &|p| Vec3::new(p.x, 0.0, p.y)),
		_ => return turned(grid(size.z, size.y, n[2], n[1]), &|p| Vec3::new(0.0, p.y, -p.x)),
	}
	let (nx, ny, nz) = (n[0] as usize, n[1] as usize, n[2] as usize);
	let (fx, fy, fz) = (nx - 1, ny - 1, nz - 1);
	// layers from below; those between only have a rim
	let (full, rim) = (nx * ny, 2 * nx + 2 * ny - 4);
	let id = |x: usize, y: usize, z: usize| -> u32 {
		(if z == 0 {
			y * nx + x
		} else if z == fz {
			full + (fz - 1) * rim + y * nx + x
		} else {
			let k = if y == 0 { x } else if y == fy { nx + 2 * (fy - 1) + x } else { nx + 2 * (y - 1) + (x > 0) as usize };
			full + (z - 1) * rim + k
		}) as u32
	};
	let mut p = vec![Vec3::ZERO; 2 * full + (fz - 1) * rim];
	for z in 0..nz {
		for y in 0..ny {
			let inner = z > 0 && z < fz && y > 0 && y < fy;
			for x in (0..nx).step_by(if inner { fx } else { 1 }) {
				p[id(x, y, z) as usize] = (Vec3::new(x as f32 / fx as f32, y as f32 / fy as f32, z as f32 / fz as f32) - 0.5) * size;
			}
		}
	}
	let (mut verts, mut uv) = (Vec::new(), Vec::new());
	let mut side = |n: [usize; 2], first: [usize; 2], at: &dyn Fn(usize, usize) -> [usize; 3], map: &dyn Fn(f32, f32) -> Vec2| {
		for j in 0..n[1] {
			for i in 0..n[0] {
				// round the face, along `first` in the beginning
				for (i, j) in [(i, j), (i + first[0], j + first[1]), (i + 1, j + 1), (i + first[1], j + first[0])] {
					let [x, y, z] = at(i, j);
					verts.push(id(x, y, z));
					uv.push(map(i as f32 / n[0] as f32, j as f32 / n[1] as f32));
				}
			}
		}
	};
	let q = |a: f32, b: f32| Vec2::new(a, b) / 8.0;
	side([fx, fy], [0, 1], &|x, y| [x, y, 0], &|x, y| q(2.0 + 2.0 * x, 3.0 - 2.0 * y));
	side([fx, fz], [1, 0], &|x, z| [x, 0, z], &|x, z| q(2.0 + 2.0 * x, 3.0 + 2.0 * z));
	side([fx, fy], [1, 0], &|x, y| [x, y, fz], &|x, y| q(2.0 + 2.0 * x, 5.0 + 2.0 * y));
	side([fx, fz], [0, 1], &|x, z| [x, fy, z], &|x, z| q(8.0 - 2.0 * x, 3.0 + 2.0 * z));
	side([fy, fz], [0, 1], &|y, z| [0, y, z], &|y, z| q(2.0 - 2.0 * y, 3.0 + 2.0 * z));
	side([fy, fz], [1, 0], &|y, z| [fx, y, z], &|y, z| q(4.0 + 2.0 * y, 3.0 + 2.0 * z));
	// edges in the order in which the faces meet them, the last one of every face first
	let mut known: FxHashMap<[u32; 2], u32> = FxHashMap::with_capacity_and_hasher(verts.len() / 2, Default::default());
	let (mut edges, mut corner_edges) = (Vec::with_capacity(verts.len() / 2), vec![0; verts.len()]);
	for f in (0..verts.len()).step_by(4) {
		for k in [3, 0, 1, 2] {
			let (a, b) = (verts[f + k], verts[f + (k + 1) % 4]);
			let e = [a.min(b), a.max(b)];
			corner_edges[f + k] = *known.entry(e).or_insert_with(|| {
				edges.push(e);
				edges.len() as u32 - 1
			});
		}
	}
	let mut m = Mesh { name: "Cube".into(), positions: p.into(), edges: edges.into(), face_offsets: (0..=verts.len() as u32 / 4).map(|f| f * 4).collect(), corner_verts: verts.into(), corner_edges: corner_edges.into(), ..Default::default() };
	m.set_attr(attr::UV, Domain::Corner, AttrData::Vec2(uv.into()));
	m
}
const TOP: usize = usize::MAX;
const BOTTOM: usize = usize::MAX - 1;
/// Things turned round z, from the top down.
struct Lathe<'a> {
	/// radius, height; a radius of 0 is a pole
	rings: Vec<(f32, f32)>,
	seg: u32,
	/// angle of the first point
	from: f32,
	/// a face over the first and the last ring
	caps: bool,
	/// Every fan starts at its pole.
	ball: bool,
	/// The UV of a corner: the number of the band (`TOP`, `BOTTOM`: a cap), whether it lies on the lower ring, how far
	/// round (0..1).
	uv: &'a dyn Fn(usize, bool, f32) -> Vec2,
}
impl Lathe<'_> {
	/// The mesh, and the band under every face: a cap belongs to the band next to it.
	fn make(&self) -> (Mesh, Vec<u32>) {
		let (n, r) = (self.seg, &self.rings);
		let pole = |k: usize| r[k].0 <= 0.0;
		let bands = r.len() - 1;
		let (mut p, mut first): (Vec<Vec3>, Vec<u32>) = Default::default();
		for (k, (rad, z)) in r.iter().enumerate() {
			first.push(p.len() as u32);
			p.extend((0..if pole(k) { 1 } else { n }).map(|i| (Vec2::from_angle(self.from + TAU * i as f32 / n as f32) * *rad).extend(*z)));
		}
		let at = |k: usize, i: u32| if pole(k) { first[k] } else { first[k] + i % n };
		// the edges of a ring, then those down to the next one
		let mut edges = Vec::new();
		let (mut round, mut down) = (Vec::new(), Vec::new());
		for k in 0..=bands {
			round.push(edges.len() as u32);
			if !pole(k) {
				edges.extend((0..n).map(|i| [at(k, i), at(k, i + 1)]));
			}
			down.push(edges.len() as u32);
			if k < bands {
				let lines = if pole(k) && pole(k + 1) { 1 } else { n };
				edges.extend((0..lines).map(|i| if self.ball && pole(k + 1) { [at(k + 1, i), at(k, i)] } else { [at(k, i), at(k + 1, i)] }));
			}
		}
		let (mut verts, mut ce, mut uv, mut off, mut band) = (Vec::new(), Vec::new(), Vec::new(), vec![0], Vec::new());
		let t = |i: u32| i as f32 / n as f32;
		if self.caps && !pole(0) {
			for i in 0..n {
				verts.push(at(0, i));
				ce.push(round[0] + i);
				uv.push((self.uv)(TOP, false, t(i)));
			}
			off.push(n);
			band.push(0);
		}
		for k in (0..bands).filter(|k| !(pole(*k) && pole(k + 1))) {
			for i in 0..n {
				let (a, b, c, d) = ((k, i), (k + 1, i), (k + 1, i + 1), (k, i + 1));
				let (left, right, above, below) = (down[k] + i, down[k] + (i + 1) % n, round[k] + i, round[k + 1] + i);
				let l: &[((usize, u32), u32)] = match (pole(k), pole(k + 1), self.ball) {
					(true, _, false) => &[(b, below), (c, right), (a, left)],
					(true, _, true) => &[(a, left), (b, below), (c, right)],
					(_, true, false) => &[(a, left), (b, right), (d, above)],
					(_, true, true) => &[(b, right), (d, above), (a, left)],
					_ => &[(a, left), (b, below), (c, right), (d, above)],
				};
				for ((ring, j), e) in l {
					verts.push(at(*ring, *j));
					ce.push(*e);
					uv.push((self.uv)(k, *ring > k, if pole(*ring) { t(i) + 0.5 / n as f32 } else { t(*j) }));
				}
				off.push(verts.len() as u32);
				band.push(k as u32);
			}
		}
		if self.caps && !pole(bands) {
			for i in (0..n).rev() {
				verts.push(at(bands, i));
				ce.push(round[bands] + (i + n - 1) % n);
				uv.push((self.uv)(BOTTOM, false, t(i)));
			}
			off.push(verts.len() as u32);
			band.push(bands as u32 - 1);
		}
		let mut m = Mesh { name: "Mesh".into(), positions: p.into(), edges: edges.into(), face_offsets: off.into(), corner_verts: verts.into(), corner_edges: ce.into(), ..Default::default() };
		m.set_attr(attr::UV, Domain::Corner, AttrData::Vec2(uv.into()));
		(m, band)
	}
}
/// Points in a row, joined by edges.
fn line(p: Vec<Vec3>) -> Mesh {
	let n = p.len() as u32;
	Mesh { name: "Line".into(), positions: p.into(), edges: (1..n).map(|i| [i - 1, i]).collect(), ..Default::default() }
}
fn done(r: &mut Run, n: &Node, mut m: Mesh, marks: &[(&str, Vec<bool>)]) {
	prim::shade(&mut m, false);
	let mut g = Geo::from(m);
	for (s, v) in marks {
		if r.used(n, s) {
			let name = secret(r, n, s);
			g = g.store(On::Mesh(Domain::Face), &name, r3d_nodes::field::Col::Bool(v.clone().into()));
			r.out(n, s, attribute(Kind::Bool, &name));
		}
	}
	put(r, n, "Mesh", g);
	r.out(n, "UV Map", Field::named(Kind::Vec, "uv"));
}
/// A number of parts; `None` and a warning if there are too few for a shape.
fn count(r: &mut Run, n: &Node, s: &str, min: i32) -> Result<Option<u32>> {
	let v = r.one::<i32>(n, s)?;
	if v < min {
		r.warn(n, format!("{s} must be at least {min}"));
	}
	Ok((v >= min).then_some(v as u32))
}
fn fill() -> PropDef {
	PropDef::choice("fill", &["ngon", "triangle_fan", "none"])
}
fn mesh_out() -> [S; 2] {
	[geo_in("Mesh"), S::plain("UV Map", K::Vector)]
}

pub(super) fn init() {
	let sides = |v: i64| S::int("Vertices", v).min(3.0);
	reg(
		node("mesh_cube", "Cube", "mesh primitive").inputs([S::vector("Size", [1.0; 3]), S::int("Vertices X", 2).min(2.0), S::int("Vertices Y", 2).min(2.0), S::int("Vertices Z", 2).min(2.0)]).outputs(mesh_out()),
		|r, n| {
			let (Some(x), Some(y), Some(z)) = (count(r, n, "Vertices X", 1)?, count(r, n, "Vertices Y", 1)?, count(r, n, "Vertices Z", 1)?) else { return Ok(()) };
			let c = [x, y, z];
			limit(c[0] as f64 * c[1] as f64 + c[1] as f64 * c[2] as f64 + c[0] as f64 * c[2] as f64, 5e7, "vertices")?;
			let m = cuboid(r.one(n, "Size")?, c);
			done(r, n, m, &[]);
			Ok(())
		},
	);
	reg(
		node("mesh_grid", "Grid", "mesh primitive").inputs([S::float("Size X", 1.0), S::float("Size Y", 1.0), S::int("Vertices X", 3).min(1.0), S::int("Vertices Y", 3).min(1.0)]).outputs(mesh_out()),
		|r, n| {
			let (Some(x), Some(y)) = (count(r, n, "Vertices X", 1)?, count(r, n, "Vertices Y", 1)?) else { return Ok(()) };
			let c = [x, y];
			limit(c[0] as f64 * c[1] as f64, 2e8, "vertices")?;
			let m = grid(r.one(n, "Size X")?, r.one(n, "Size Y")?, c[0], c[1]);
			done(r, n, m, &[]);
			Ok(())
		},
	);
	reg(node("mesh_uv_sphere", "UV Sphere", "mesh primitive").inputs([S::int("Segments", 32).min(3.0), S::int("Rings", 16).min(2.0), S::float("Radius", 1.0)]).outputs(mesh_out()), |r, n| {
		let (Some(s), Some(k), rad) = (count(r, n, "Segments", 3)?, count(r, n, "Rings", 2)?, r.one::<f32>(n, "Radius")?) else { return Ok(()) };
		limit(s as f64 * k as f64, 5e7, "vertices")?;
		let rings = (0..=k)
			.map(|i| {
				let (y, x) = (PI * i as f32 / k as f32).sin_cos();
				(if i == 0 || i == k { 0.0 } else { y * rad.abs() }, x * rad.abs())
			})
			.collect();
		let uv = |b: usize, low: bool, u: f32| Vec2::new(u, (b + low as usize) as f32 / k as f32);
		let m = Lathe { rings, seg: s, from: TAU / s as f32, caps: false, ball: true, uv: &uv }.make().0;
		done(r, n, m, &[]);
		Ok(())
	});
	reg(node("mesh_ico_sphere", "Ico Sphere", "mesh primitive").inputs([S::float("Radius", 1.0), S::int("Subdivisions", 1).range(1.0, 9.0)]).outputs(mesh_out()), |r, n| {
		let m = ico(r.one(n, "Radius")?, r.one::<i32>(n, "Subdivisions")?.clamp(1, 9) as u32);
		done(r, n, m, &[]);
		Ok(())
	});
	let marks = || [S::bool("Top", false), S::bool("Bottom", false), S::bool("Side", false)];
	reg(
		node("mesh_cylinder", "Cylinder", "mesh primitive")
			.desc("Round z, its middle at the origin")
			.props([fill()])
			.inputs([sides(32), S::int("Side Segments", 1).min(1.0), S::int("Fill Segments", 1).min(1.0), S::float("Radius", 1.0).min(0.0), S::float("Depth", 2.0)])
			.outputs(mesh_out())
			.outputs(marks()),
		|r, n| {
			let k = r.one::<f32>(n, "Radius")?.max(1e-9);
			turned(r, n, k, k, 0.5)
		},
	);
	reg(
		node("mesh_cone", "Cone", "mesh primitive")
			.desc("Stands on the ground, round z")
			.props([fill()])
			.inputs([sides(32), S::int("Side Segments", 1).min(1.0), S::int("Fill Segments", 1).min(1.0), S::float("Radius Top", 0.0).min(0.0), S::float("Radius Bottom", 1.0).min(0.0), S::float("Depth", 2.0)])
			.outputs(mesh_out())
			.outputs(marks()),
		|r, n| {
			let (a, b) = (r.one::<f32>(n, "Radius Top")?.max(0.0), r.one::<f32>(n, "Radius Bottom")?.max(0.0));
			turned(r, n, a, b, 0.0)
		},
	);
	reg(node("mesh_circle", "Mesh Circle", "mesh primitive").props([PropDef::choice("fill", &["none", "ngon", "triangle_fan"])]).inputs([sides(32), S::float("Radius", 1.0).min(0.0)]).outputs(mesh_out()), |r, n| {
		let (Some(v), k) = (count(r, n, "Vertices", 3)?, r.one::<f32>(n, "Radius")?) else { return Ok(()) };
		limit(v as f64, 5e7, "vertices")?;
		let m = match r.ps(n, "fill").as_str() {
			"ngon" => prim::circle(k, v, true),
			"triangle_fan" => {
				let p: Vec<Vec3> = (0..v).map(|i| (Vec2::from_angle(TAU * i as f32 / v as f32) * k).extend(0.0)).chain([Vec3::ZERO]).collect();
				let (mut verts, mut ce) = (Vec::new(), Vec::new());
				for i in 0..v {
					verts.extend([i, (i + 1) % v, v]);
					ce.extend([i, v + (i + 1) % v, v + i]);
				}
				let uv: Vec<Vec2> = verts.iter().map(|i| p[*i as usize].truncate() / (2.0 * k.max(1e-9)) + 0.5).collect();
				let edges = (0..v).map(|i| [i, (i + 1) % v]).chain((0..v).map(|i| [v, i])).collect();
				let mut m = Mesh { name: "Circle".into(), positions: p.into(), edges, face_offsets: (0..=v).map(|f| f * 3).collect(), corner_verts: verts.into(), corner_edges: ce.into(), ..Default::default() };
				m.set_attr(attr::UV, Domain::Corner, AttrData::Vec2(uv.into()));
				m
			}
			_ => prim::circle(k, v, false),
		};
		done(r, n, m, &[]);
		Ok(())
	});
	reg(
		node("mesh_line", "Mesh Line", "mesh primitive")
			.props([PropDef::choice("mode", &["offset", "end_points"]), PropDef::choice("count_mode", &["total", "resolution"]).show_if("mode=end_points")])
			.inputs([S::int("Count", 10).min(1.0), S::float("Resolution", 1.0).min(1e-4).show_if("count_mode=resolution").desc("Distance of the points"), vector("Start Location"), S::vector("Offset", [0.0, 0.0, 1.0]).desc("From point to point, or the end")])
			.outputs([geo_in("Mesh")]),
		|r, n| {
			let (a, b) = (r.one::<Vec3>(n, "Start Location")?, r.one::<Vec3>(n, "Offset")?);
			let ends = r.ps(n, "mode") == "end_points";
			let c = if ends && r.ps(n, "count_mode") == "resolution" { (a.distance(b) / r.one::<f32>(n, "Resolution")?.max(1e-4)) as f64 + 1.0 } else { r.one::<i32>(n, "Count")?.max(0) as f64 };
			let c = limit(c, 1e8, "points")?;
			let step = if !ends { b } else if c > 1 { (b - a) / (c - 1) as f32 } else { Vec3::ZERO };
			put(r, n, "Mesh", line(par(c, |i| a + step * i as f32)));
			Ok(())
		},
	);
	reg(
		node("mesh_torus", "Torus", "mesh primitive").inputs([S::float("Major Radius", 1.0), S::float("Minor Radius", 0.25), S::int("Major Segments", 48).min(3.0), S::int("Minor Segments", 12).min(3.0)]).outputs(mesh_out()),
		|r, n| {
			let (Some(a), Some(b)) = (count(r, n, "Major Segments", 3)?, count(r, n, "Minor Segments", 3)?) else { return Ok(()) };
			limit(a as f64 * b as f64, 5e7, "vertices")?;
			let m = prim::torus(r.one(n, "Major Radius")?, r.one(n, "Minor Radius")?, a, b);
			done(r, n, m, &[]);
			Ok(())
		},
	);
}
/// Cylinders and cones, with marks for their sides.
fn turned(r: &mut Run, n: &Node, top: f32, bottom: f32, down: f32) -> Result<()> {
	let (Some(v), Some(side), Some(inner)) = (count(r, n, "Vertices", 3)?, count(r, n, "Side Segments", 1)?, count(r, n, "Fill Segments", 1)?) else { return Ok(()) };
	limit(v as f64 * (side as f64 + 2.0 * inner as f64), 5e7, "vertices")?;
	let (d, f) = (r.one::<f32>(n, "Depth")?, r.ps(n, "fill"));
	// caps may have rings of their own, and a middle
	let fan = f == "triangle_fan";
	let inner = if f == "none" { 0 } else { inner as usize - !fan as usize };
	let (over, under) = (if top > 0.0 { inner } else { 0 }, if bottom > 0.0 { inner } else { 0 });
	let part = |i: usize, n: usize| i as f32 / n as f32;
	let of = |k: usize| if fan { part(k, inner) } else { part(k + 1, inner + 1) };
	let mut rings: Vec<(f32, f32)> = (0..over).map(|i| (top * of(i), d)).collect();
	let side = side as usize;
	rings.extend((0..=side).map(|i| (top + (bottom - top) * part(i, side), d * part(side - i, side))));
	rings.extend((0..under).map(|i| (bottom * of(under - 1 - i), 0.0)));
	rings.iter_mut().for_each(|x| x.1 -= d * down);
	// caps are discs next to each other below the unrolled side; a tip makes the side a disc
	let disc = |x: f32, r: f32, u: f32| Vec2::new(x, 0.25) + Vec2::from_angle(TAU * u) * 0.225 * r;
	let last = over + side;
	let uv = |b: usize, low: bool, u: f32| {
		if b >= BOTTOM {
			let r = if (if b == TOP { over } else { under }) > 0 { of(0) } else { 1.0 };
			return disc(if b == TOP { 0.25 } else { 0.75 }, r, u);
		}
		let k = b + low as usize;
		let way = if b < over || b >= last { 0.0 } else { part(k - over, side) };
		if b < over {
			disc(0.25, if k == over { 1.0 } else { of(k) }, u)
		} else if b >= last {
			disc(0.75, if k == last { 1.0 } else { of(rings.len() - 1 - k) }, u)
		} else if top <= 0.0 {
			disc(0.25, way, u)
		} else if bottom <= 0.0 {
			disc(0.75, 1.0 - way, u)
		} else {
			Vec2::new(u, if f == "none" { way } else { 0.5 + 0.5 * way })
		}
	};
	let (m, band) = Lathe { rings: rings.clone(), seg: v, from: 0.0, caps: f == "ngon", ball: false, uv: &uv }.make();
	// a cap without rings of its own counts to the side next to it
	let total = band.len();
	let capped = |t: f32| f == "ngon" && t > 0.0;
	let (a, b) = (capped(top) as usize, total - capped(bottom) as usize);
	let is = |t: &dyn Fn(usize, usize) -> bool| band.iter().enumerate().map(|(i, k)| t(i, *k as usize)).collect::<Vec<_>>();
	let marks = [("Top", is(&|i, k| i < a || k < over)), ("Bottom", is(&|i, k| i >= b || k >= last)), ("Side", is(&|i, k| i >= a && i < b && k >= over && k < last))];
	done(r, n, m, &marks);
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Graphs read places from the numbers of vertices and edges, so the order is part of the result (measured in the reference).
	#[test]
	fn parts_have_the_usual_numbers() {
		let faces = |m: &Mesh| (0..m.faces()).map(|f| m.face_verts(f).to_vec()).collect::<Vec<_>>();
		let sound = |m: &Mesh| {
			m.check().unwrap();
			for f in 0..m.faces() {
				let v = m.face_verts(f);
				for (i, c) in m.face_range(f).enumerate() {
					let (e, a, b) = (m.edges[m.corner_edges[c] as usize], v[i], v[(i + 1) % v.len()]);
					assert!(e == [a, b] || e == [b, a], "{}: face {f}", m.name);
				}
			}
		};
		let m = grid(1.0, 1.0, 3, 4);
		sound(&m);
		assert_eq!(m.positions[1], Vec3::new(-0.5, 1.0 / 3.0 - 0.5, 0.0));
		assert_eq!(faces(&m)[..2], [vec![0, 4, 5, 1], vec![1, 5, 6, 2]]);
		assert_eq!((m.edges[2], m.edges[9], m.edges[10]), ([2, 3], [0, 4], [4, 8]));
		let m = cuboid(Vec3::ONE, [2; 3]);
		sound(&m);
		assert_eq!(faces(&m), [[0, 2, 3, 1], [0, 1, 5, 4], [4, 5, 7, 6], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]]);
		assert_eq!(m.edges[..], [[0, 1], [0, 2], [2, 3], [1, 3], [0, 4], [1, 5], [4, 5], [4, 6], [5, 7], [6, 7], [2, 6], [3, 7]]);
		sound(&cuboid(Vec3::ONE, [4, 3, 5]));
		assert_eq!((cuboid(Vec3::ONE, [1, 3, 2]).faces(), cuboid(Vec3::ONE, [1, 1, 3]).edges.len()), (2, 2));
		let uv = |_: usize, _: bool, _: f32| Vec2::ZERO;
		let lathe = |rings: &[(f32, f32)], caps, ball| Lathe { rings: rings.to_vec(), seg: 4, from: 0.0, caps, ball, uv: &uv }.make().0;
		let m = lathe(&[(1.0, 1.0), (1.0, 0.0)], true, false);
		sound(&m);
		assert_eq!((faces(&m)[0].clone(), faces(&m)[1].clone(), faces(&m)[5].clone()), (vec![0, 1, 2, 3], vec![0, 4, 5, 1], vec![7, 6, 5, 4]));
		assert_eq!((m.edges[3], m.edges[4], m.edges[8]), ([3, 0], [0, 4], [4, 5]));
		let m = lathe(&[(0.0, 1.0), (1.0, 0.0), (0.0, -1.0)], false, true);
		sound(&m);
		assert_eq!((faces(&m)[0].clone(), faces(&m)[4].clone()), (vec![0, 1, 2], vec![5, 2, 1]));
		sound(&lathe(&[(0.0, 1.0), (1.0, 0.0), (0.0, -1.0)], false, false));
		sound(&ico(1.0, 3));
	}
}
