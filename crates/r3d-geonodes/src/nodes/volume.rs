//! Volumes. A cell with number i covers i to i + 1 in the space of its grid; `density` grids hold smoke, `distance` grids
//! the signed distance to a surface, negative inside.
use super::*;
use glam::{IVec3, Mat4, UVec3, Vec3};
use r3d_core::{Buf, Grid, Mesh, Volume};
use r3d_nodes::field::Places;
use rayon::prelude::*;

pub const DENSITY: &str = "density";
pub const DISTANCE: &str = "distance";
const MOST: f64 = 4e8;

/// A grid that can be asked anywhere.
pub struct Probe<'a> {
	g: &'a Grid,
	inv: Mat4,
	outside: f32,
}
impl<'a> Probe<'a> {
	pub fn new(g: &'a Grid, outside: f32) -> Self {
		Probe { inv: g.transform.inverse(), g, outside }
	}
	fn cell(&self, c: IVec3) -> f32 {
		let d = self.g.dims.as_ivec3();
		if c.cmplt(IVec3::ZERO).any() || c.cmpge(d).any() {
			return self.outside;
		}
		self.g.data[(((c.z * d.y + c.y) * d.x + c.x) as u32 * self.g.channels.max(1)) as usize]
	}
	/// Between the middles of the cells, in the space of the object.
	pub fn at(&self, p: Vec3) -> f32 {
		let q = self.inv.transform_point3(p) - 0.5;
		if q.cmplt(Vec3::NEG_ONE).any() || q.cmpge(self.g.dims.as_vec3()).any() {
			return self.outside;
		}
		let c = q.floor();
		let (f, c) = (q - c, c.as_ivec3());
		let x = |y, z| {
			let a = self.cell(c + IVec3::new(0, y, z));
			a + (self.cell(c + IVec3::new(1, y, z)) - a) * f.x
		};
		let (a, b) = (x(0, 0) + (x(1, 0) - x(0, 0)) * f.y, x(0, 1) + (x(1, 1) - x(0, 1)) * f.y);
		a + (b - a) * f.z
	}
}
/// A grid whose cells are filled by a function of their middle.
pub fn grid(lo: Vec3, size: f32, dims: UVec3, f: impl Fn(Vec3) -> f32 + Sync) -> Grid {
	let n = dims.x as usize * dims.y as usize;
	let mut data = vec![0.0f32; n * dims.z as usize];
	data.par_chunks_mut(dims.x.max(1) as usize).enumerate().for_each(|(i, row)| {
		let (y, z) = (i as u32 % dims.y, i as u32 / dims.y);
		for (x, o) in row.iter_mut().enumerate() {
			*o = f(lo + (UVec3::new(x as u32, y, z).as_vec3() + 0.5) * size);
		}
	});
	Grid { dims, channels: 1, data: data.into(), transform: Mat4::from_translation(lo) * Mat4::from_scale(Vec3::splat(size)) }
}
pub fn volume_of(name: &str, g: Grid) -> Volume {
	Volume { grids: [(name.to_string(), g)].into_iter().collect(), ..Default::default() }
}
/// Cells of this size around a box.
pub(super) fn cells(lo: Vec3, hi: Vec3, size: f32, pad: f32) -> Result<(Vec3, UVec3)> {
	let a = ((lo - pad) / size).floor();
	let d = (((hi + pad) / size).ceil() - a).max(Vec3::ONE);
	limit(d.x as f64 * d.y as f64 * d.z as f64, MOST, "cells")?;
	Ok((a * size, d.as_uvec3()))
}

/// Which cells lie inside a closed mesh: rays along the three axes count surfaces, and two of three win, so that a hole or
/// an edge met exactly does not leave a streak.
fn inside(m: &Shape, lo: Vec3, size: f32, d: UVec3) -> Vec<bool> {
	let bvh = m.bvh();
	let votes: Vec<Vec<bool>> = (0..3usize)
		.map(|a| {
			let (b, c) = ((a + 1) % 3, (a + 2) % 3);
			let (na, nb, nc) = (d[a] as usize, d[b] as usize, d[c] as usize);
			let mut line = vec![false; na * nb * nc];
			line.par_chunks_mut(na).enumerate().for_each(|(i, row)| {
				let mut o = lo;
				o[a] = lo[a] - size;
				// a little beside the middle, where no modelled edge runs
				o[b] += ((i % nb) as f32 + 0.500_37) * size;
				o[c] += ((i / nb) as f32 + 0.499_19) * size;
				let mut dir = Vec3::ZERO;
				dir[a] = 1.0;
				let mut hits = Vec::new();
				bvh.cast(o, dir, f32::MAX, |h| {
					hits.push(h.t);
					false
				});
				if hits.is_empty() {
					return;
				}
				hits.sort_by(f32::total_cmp);
				let mut at = 0;
				for (k, o) in row.iter_mut().enumerate() {
					let t = (k as f32 + 1.5) * size;
					while at < hits.len() && hits[at] < t {
						at += 1;
					}
					*o = at % 2 == 1;
				}
			});
			line
		})
		.collect();
	par((d.x * d.y * d.z) as usize, |i| {
		let c = [i % d.x as usize, i / d.x as usize % d.y as usize, i / (d.x * d.y) as usize];
		(0..3)
			.filter(|a| {
				let (b, e) = ((a + 1) % 3, (a + 2) % 3);
				votes[*a][(c[e] * d[b] as usize + c[b]) * d[*a] as usize + c[*a]]
			})
			.count() >= 2
	})
}
/// Signed distance to a closed mesh, exact within `band` of the surface and clamped to it further away.
pub fn distance_to(m: &Shape, size: f32, band: f32) -> Result<Grid> {
	distance_from(m, size, band, 0.0)
}
/// The same with all cells moved back by a share of their size.
pub(super) fn distance_from(m: &Shape, size: f32, band: f32, shift: f32) -> Result<Grid> {
	let (a, b) = m.bounds().ok_or_else(|| anyhow!("the mesh is empty"))?;
	let (lo, d) = cells(a + shift * size, b + shift * size, size, band.min(size * 3.0))?;
	let lo = lo - shift * size;
	let ins = inside(m, lo, size, d);
	let bvh = m.bvh();
	let mut g = grid(lo, size, d, |p| bvh.nearest(p, band, |_| true).map_or(band, |n| n.dist2.sqrt()));
	g.data.make_mut().par_iter_mut().zip(&ins).for_each(|(x, i)| {
		if *i {
			*x = -*x;
		}
	});
	Ok(g)
}

/// Signed distance to the nearest of many balls, at most `band`.
pub(super) fn balls(balls: &[(Vec3, f32)], lo: Vec3, size: f32, d: UVec3, band: f32) -> Grid {
	// balls by the layers of cells they reach
	let layers = Csr::new(d.z as usize, || {
		balls.iter().enumerate().flat_map(|(i, (p, k))| {
			let z = |z: f32| (((z - lo.z) / size) as i64).clamp(0, d.z as i64 - 1) as u32;
			(z(p.z - k - band)..=z(p.z + k + band)).map(move |z| (z, i as u32))
		})
	});
	let mut data = vec![band; d.x as usize * d.y as usize * d.z as usize];
	data.par_chunks_mut((d.x * d.y) as usize).enumerate().for_each(|(z, o)| {
		for i in layers.row(z) {
			let (p, k) = balls[*i as usize];
			let c = (p - lo) / size - 0.5;
			let reach = (k + band) / size;
			let span = |c: f32, n: u32| ((c - reach).ceil().max(0.0) as u32)..((c + reach).floor().min(n as f32 - 1.0) + 1.0).max(0.0) as u32;
			let dz = (z as f32 - c.z) * size;
			for y in span(c.y, d.y) {
				let dy = (y as f32 - c.y) * size;
				for x in span(c.x, d.x) {
					let dx = (x as f32 - c.x) * size;
					let v = &mut o[(y * d.x + x) as usize];
					*v = v.min((dx * dx + dy * dy + dz * dz).sqrt() - k);
				}
			}
		}
	});
	Grid { dims: d, channels: 1, data: data.into(), transform: Mat4::from_translation(lo) * Mat4::from_scale(Vec3::splat(size)) }
}
/// Surface where a grid crosses a value: one point in every cell the surface passes, a quad around every crossed edge
/// (naive surface nets after Gibson 1998). `below`: the inside is where values are smaller.
pub fn surface(g: &Grid, at: f32, below: bool, outside: f32) -> Mesh {
	let d = g.dims.as_ivec3();
	let ch = g.channels.max(1) as usize;
	let get = |x: i32, y: i32, z: i32| {
		let v = if x < 0 || y < 0 || z < 0 || x >= d.x || y >= d.y || z >= d.z { outside } else { g.data[((z * d.y + y) * d.x + x) as usize * ch] };
		if below { at - v } else { v - at }
	};
	// cells between the middles of the grid's cells, one more on every side so that the surface is closed
	let e = d + 1;
	let row = e.x as usize;
	struct Layer {
		id: Vec<u32>,
		pos: Vec<Vec3>,
	}
	let layers: Vec<Layer> = (0..e.z)
		.into_par_iter()
		.map(|z| {
			let mut l = Layer { id: Vec::new(), pos: Vec::new() };
			for y in 0..e.y {
				let mut left = [0.0f32; 4];
				for (k, v) in left.iter_mut().enumerate() {
					*v = get(-1, y - 1 + (k as i32 & 1), z - 1 + (k as i32 >> 1));
				}
				for x in 0..e.x {
					let mut right = [0.0f32; 4];
					for (k, v) in right.iter_mut().enumerate() {
						*v = get(x, y - 1 + (k as i32 & 1), z - 1 + (k as i32 >> 1));
					}
					let v = [left[0], right[0], left[1], right[1], left[2], right[2], left[3], right[3]];
					left = right;
					let k = v.iter().filter(|v| **v > 0.0).count();
					if k == 0 || k == 8 {
						continue;
					}
					let (mut s, mut n) = (Vec3::ZERO, 0.0);
					for (a, b) in [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)] {
						let (p, q): (f32, f32) = (v[a], v[b]);
						if (p > 0.0) != (q > 0.0) {
							let c = |i: usize| Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32);
							s += c(a).lerp(c(b), (p / (p - q)).clamp(0.001, 0.999));
							n += 1.0;
						}
					}
					if l.id.is_empty() {
						l.id = vec![u32::MAX; row * e.y as usize];
					}
					l.id[y as usize * row + x as usize] = l.pos.len() as u32;
					l.pos.push(g.transform.transform_point3(Vec3::new(x as f32, y as f32, z as f32) - 0.5 + s / n));
				}
			}
			l
		})
		.collect();
	let first = offsets(layers.iter().map(|l| l.pos.len() as u32));
	let turned = g.transform.determinant() < 0.0;
	let faces: Vec<Vec<[u32; 4]>> = (0..e.z)
		.into_par_iter()
		.map(|z| {
			let mut out = Vec::new();
			let l = &layers[z as usize];
			if l.pos.is_empty() {
				return out;
			}
			let id = |x: i32, y: i32, dz: i32| {
				let k = (z - dz) as usize;
				first[k] + layers[k].id[y as usize * row + x as usize]
			};
			let mut quad = |a: f32, b: f32, q: &dyn Fn() -> [u32; 4]| {
				if (a > 0.0) != (b > 0.0) {
					let q = q();
					out.push(if (a > 0.0) != turned { q } else { [q[3], q[2], q[1], q[0]] });
				}
			};
			for y in 0..e.y {
				for x in 0..e.x {
					if l.id[y as usize * row + x as usize] == u32::MAX {
						continue;
					}
					// the edges along the three axes that start at the first corner of this cell
					if y > 0 && z > 0 {
						quad(get(x - 1, y - 1, z - 1), get(x, y - 1, z - 1), &|| [id(x, y - 1, 1), id(x, y, 1), id(x, y, 0), id(x, y - 1, 0)]);
					}
					if x > 0 && z > 0 {
						quad(get(x - 1, y - 1, z - 1), get(x - 1, y, z - 1), &|| [id(x - 1, y, 1), id(x - 1, y, 0), id(x, y, 0), id(x, y, 1)]);
					}
					if x > 0 && y > 0 {
						quad(get(x - 1, y - 1, z - 1), get(x - 1, y - 1, z), &|| [id(x - 1, y - 1, 0), id(x, y - 1, 0), id(x, y, 0), id(x - 1, y, 0)]);
					}
				}
			}
			out
		})
		.collect();
	let pos: Vec<Vec3> = layers.into_iter().flat_map(|l| l.pos).collect();
	let faces: Vec<[u32; 4]> = faces.into_iter().flatten().collect();
	Mesh::from_faces("Mesh", pos, &faces)
}

/// Where the size of a cell comes from.
fn cell_size(r: &mut Run, n: &Node, b: (Vec3, Vec3)) -> Result<f32> {
	Ok(if r.ps(n, "resolution_mode") == "amount" {
		(b.1 - b.0).max_element().max(1e-6) / r.one::<f32>(n, "Voxel Amount")?.max(1.0)
	} else {
		r.one::<f32>(n, "Voxel Size")?.max(1e-5)
	})
}
fn sizes(modes: &[&str], amount: f64, size: f64) -> (PropDef, [S; 2]) {
	(PropDef::choice("resolution_mode", modes), [S::float("Voxel Amount", amount).min(0.0).show_if("resolution_mode=amount").desc("Cells along the longest side"), S::float("Voxel Size", size).min(0.0).show_if("resolution_mode=size")])
}
fn first<'a>(v: &'a Volume, name: &str) -> Option<(&'a str, &'a Grid)> {
	v.grids.get_key_value(name).or_else(|| v.grids.iter().next()).map(|(k, g)| (k.as_str(), g))
}
fn put_volume(r: &mut Run, n: &Node, name: &str, g: Grid, from: &Geo) {
	let mut v = volume_of(name, g);
	v.materials = from.mesh.as_ref().map(|m| m.mesh.materials.clone()).or_else(|| from.points.as_ref().map(|p| p.materials.clone())).unwrap_or_default();
	put(r, n, "Volume", v);
}
/// The distance grid at a socket.
fn distance(r: &mut Run, n: &Node, s: &str) -> Result<Option<Grid>> {
	let g = geo(r, n, s)?;
	let d = g.volume.as_ref().and_then(|v| v.grids.get(DISTANCE)).cloned();
	if d.is_none() && !g.is_empty() {
		r.warn(n, format!("{s}: there is no distance grid here"));
	}
	Ok(d)
}
/// What lies beyond a distance grid: as far away as the farthest cell.
fn beyond(g: &Grid) -> f32 {
	g.data.par_iter().copied().reduce(|| 0.0, f32::max)
}

pub(super) fn init() {
	reg(
		node("volume_cube", "Volume Cube", "volume")
			.desc("A box of smoke whose density is a field of the place")
			.inputs([S::float("Density", 1.0), S::float("Background", 0.0), S::vector("Min", [-1.0; 3]), S::vector("Max", [1.0; 3]), S::int("Resolution X", 32).min(2.0), S::int("Resolution Y", 32).min(2.0), S::int("Resolution Z", 32).min(2.0)])
			.outputs([geo_in("Volume")]),
		|r, n| {
			let f = r.field(n, "Density", Kind::Float)?;
			let (a, b) = (r.one::<Vec3>(n, "Min")?, r.one::<Vec3>(n, "Max")?);
			let (a, b) = (a.min(b), a.max(b));
			let d = UVec3::new(r.one::<i32>(n, "Resolution X")?.max(1) as u32, r.one::<i32>(n, "Resolution Y")?.max(1) as u32, r.one::<i32>(n, "Resolution Z")?.max(1) as u32);
			let total = limit(d.x as f64 * d.y as f64 * d.z as f64, MOST, "cells")?;
			let size = (b - a) / d.as_vec3();
			let layer = (d.x * d.y) as usize;
			let at_once = ((1usize << 20) / layer).max(1) * layer;
			let mut data = Vec::with_capacity(total);
			while data.len() < total {
				let (from, k) = (data.len(), at_once.min(total - data.len()));
				let mut p = Places { n: k, ..Default::default() };
				let spot = par(k, |i| {
					let i = (from + i) as u32;
					a + (UVec3::new(i % d.x, i / d.x % d.y, i / d.x / d.y).as_vec3() + 0.5) * size
				});
				p.columns.insert("position".into(), Arr::from(spot));
				let v = eval::<f32>(&p, &f);
				data.extend_from_slice(&v.buf(k));
			}
			put(r, n, "Volume", volume_of(DENSITY, Grid { dims: d, channels: 1, data: data.into(), transform: Mat4::from_translation(a) * Mat4::from_scale(size) }));
			Ok(())
		},
	);
	let (p, s) = sizes(&["amount", "size"], 64.0, 0.1);
	reg(
		node("mesh_to_volume", "Mesh to Volume", "volume").desc("Smoke in the shape of a closed mesh").props([p]).inputs([geo_in("Mesh"), S::float("Density", 1.0).min(0.0)]).inputs(s).inputs([S::float("Interior Band Width", 0.2).min(0.0).desc("Depth over which the density rises")]).outputs([geo_in("Volume")]),
		|r, n| {
			let g = realize_all(&geo(r, n, "Mesh")?, &look(r.host));
			let Some(m) = g.mesh.as_ref().filter(|m| m.faces() > 0) else {
				put(r, n, "Volume", Geo::default());
				return Ok(());
			};
			let size = cell_size(r, n, m.bounds().unwrap())?;
			let (k, band) = (r.one::<f32>(n, "Density")?, r.one::<f32>(n, "Interior Band Width")?.max(size));
			let mut d = distance_to(m, size, band)?;
			d.data.make_mut().par_iter_mut().for_each(|x| *x = (-*x / band).clamp(0.0, 1.0) * k);
			put_volume(r, n, DENSITY, d, &g);
			Ok(())
		},
	);
	let (p, s) = sizes(&["amount", "size"], 64.0, 0.1);
	reg(
		node("mesh_to_sdf", "Mesh to SDF Volume", "volume").desc("Signed distance to a closed mesh, for shape operations").props([p]).inputs([geo_in("Mesh")]).inputs(s).inputs([S::int("Band Width", 3).min(1.0).desc("Exact distances up to this many cells from the surface")]).outputs([geo_in("Volume")]),
		|r, n| {
			let g = realize_all(&geo(r, n, "Mesh")?, &look(r.host));
			let Some(m) = g.mesh.as_ref().filter(|m| m.faces() > 0) else {
				put(r, n, "Volume", Geo::default());
				return Ok(());
			};
			let size = cell_size(r, n, m.bounds().unwrap())?;
			let d = distance_to(m, size, r.one::<i32>(n, "Band Width")?.max(1) as f32 * size)?;
			put_volume(r, n, DISTANCE, d, &g);
			Ok(())
		},
	);
	let (p, s) = sizes(&["amount", "size"], 64.0, 0.1);
	reg(
		node("points_to_volume", "Points to Volume", "volume")
			.props([p, PropDef::choice("grid", &[DENSITY, DISTANCE]).desc("distance: a grid for shape operations")])
			.inputs([geo_in("Points"), S::float("Density", 1.0).min(0.0).show_if("grid=density")])
			.inputs(s)
			.inputs([S::float("Radius", 0.5).min(0.0)])
			.outputs([geo_in("Volume")]),
		|r, n| {
			let g = geo(r, n, "Points")?;
			let f = r.field(n, "Radius", Kind::Float)?;
			let mut balls: Vec<(Vec3, f32)> = Vec::new();
			for at in g.places(Dom::Point) {
				let (p, k) = (at.positions(), vals::<f32>(&at, &f));
				balls.extend(p.iter().copied().zip(k.iter().copied()).filter(|b| b.1 > 0.0));
			}
			if balls.is_empty() {
				put(r, n, "Volume", Geo::default());
				return Ok(());
			}
			let (a, b) = balls.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(a, b), (p, k)| (a.min(*p - *k), b.max(*p + *k)));
			let size = cell_size(r, n, (a, b))?;
			let (lo, d) = cells(a, b, size, size * 3.0)?;
			let mut v = self::balls(&balls, lo, size, d, size * 3.0);
			let sdf = r.ps(n, "grid") == DISTANCE;
			if !sdf {
				let k = r.one::<f32>(n, "Density")?;
				v.data.make_mut().par_iter_mut().for_each(|x| *x = (0.5 - *x / (2.0 * size)).clamp(0.0, 1.0) * k);
			}
			put_volume(r, n, if sdf { DISTANCE } else { DENSITY }, v, &g);
			Ok(())
		},
	);
	let (p, s) = sizes(&["grid", "amount", "size"], 64.0, 0.1);
	reg(
		node("volume_to_mesh", "Volume to Mesh", "volume")
			.desc("The surface where the density passes a value; of a distance grid, the surface itself")
			.props([p, PropDef::new("smooth", true)])
			.inputs([geo_in("Volume")])
			.inputs(s)
			.inputs([S::float("Threshold", 0.1)])
			.outputs([geo_in("Mesh")]),
		|r, n| {
			let g = geo(r, n, "Volume")?;
			let Some(v) = g.volume.clone() else {
				if !g.is_empty() {
					r.warn(n, "there is no volume in this geometry");
				}
				put(r, n, "Mesh", Geo::default());
				return Ok(());
			};
			let Some((name, d)) = first(&v, DENSITY) else {
				put(r, n, "Mesh", Geo::default());
				return Ok(());
			};
			let sdf = name == DISTANCE;
			let out = if sdf { beyond(d).max(1e-6) } else { 0.0 };
			let mut at = r.one::<f32>(n, "Threshold")?;
			if sdf && !r.linked(n, "Threshold") && !n.inputs.contains_key("Threshold") {
				at = 0.0;
			}
			if !sdf && at <= 0.0 {
				r.warn(n, "the threshold must be above zero");
				at = 1e-4;
			}
			let mut m = if r.ps(n, "resolution_mode") == "grid" {
				surface(d, at, sdf, out)
			} else {
				let (a, b) = corners((Vec3::ZERO, d.dims.as_vec3())).iter().map(|c| d.transform.transform_point3(*c)).fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(a, b), p| (a.min(p), b.max(p)));
				let size = cell_size(r, n, (a, b))?;
				let (lo, k) = cells(a, b, size, size)?;
				let p = Probe::new(d, out);
				surface(&grid(lo, size, k, |x| p.at(x)), at, sdf, out)
			};
			m.materials = v.materials.clone();
			if !r.pb(n, "smooth") {
				r3d_geom::prim::shade(&mut m, false);
			}
			put(r, n, "Mesh", if m.faces() == 0 { Geo::default() } else { m.into() });
			Ok(())
		},
	);
	reg(
		node("sample_volume", "Sample Volume", "volume").desc("Value of a grid at a place").props([PropDef::new("grid", DENSITY)]).inputs([geo_in("Volume"), implied("Position", K::Vector)]).outputs([S::plain("Value", K::Float)]),
		|r, n| {
			let g = geo(r, n, "Volume")?;
			let p = r.field_or(n, "Position", Field::position, Kind::Vec)?;
			let name = r.ps(n, "grid");
			let Some(v) = g.volume.clone().filter(|v| !v.grids.is_empty()) else {
				r.out(n, "Value", 0.0f32);
				return Ok(());
			};
			let (name, out) = {
				let (k, g) = first(&v, &name).unwrap();
				(k.to_string(), if k == DISTANCE { beyond(g) } else { 0.0 })
			};
			let f = Field::kernel(Kind::Float, vec![p], move |a, o| {
				let pr = Probe::new(&v.grids[&name], out);
				let (p, o) = (a.get::<Vec3>(0), <f32 as r3d_nodes::field::Elem>::block(o));
				o.iter_mut().zip(p).for_each(|(o, p)| *o = pr.at(*p));
			});
			r.out(n, "Value", f);
			Ok(())
		},
	);
	reg(
		node("sdf_boolean", "SDF Grid Boolean", "volume")
			.desc("Join, cut or intersect shapes as distance grids; smooth blends them")
			.props([PropDef::choice("operation", &["union", "difference", "intersect"])])
			.inputs([geo_in("Grid 1"), geo_in("Grid 2"), S::float("Smooth", 0.0).min(0.0).desc("Width of the blend")])
			.outputs([geo_in("Volume")]),
		|r, n| {
			let from = geo(r, n, "Grid 1")?;
			let (a, b) = (distance(r, n, "Grid 1")?, distance(r, n, "Grid 2")?);
			let k = r.one::<f32>(n, "Smooth")?.max(0.0);
			let op = r.ps(n, "operation");
			let (a, b) = match (a, b) {
				(Some(a), Some(b)) => (a, b),
				(Some(a), None) if op != "intersect" => {
					put_volume(r, n, DISTANCE, a, &from);
					return Ok(());
				}
				(None, Some(b)) if op == "union" => {
					put_volume(r, n, DISTANCE, b, &from);
					return Ok(());
				}
				_ => {
					put(r, n, "Volume", Geo::default());
					return Ok(());
				}
			};
			let edge = |g: &Grid| corners((Vec3::ZERO, g.dims.as_vec3())).map(|c| g.transform.transform_point3(c)).into_iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(a, b), p| (a.min(p), b.max(p)));
			let size = |g: &Grid| g.transform.x_axis.truncate().length();
			let (x, y) = (edge(&a), edge(&b));
			let (lo, hi) = match op.as_str() {
				"union" => (x.0.min(y.0) - k, x.1.max(y.1) + k),
				"intersect" => (x.0.max(y.0), x.1.min(y.1).max(x.0.max(y.0))),
				_ => x,
			};
			let (lo, d) = cells(lo, hi, size(&a), 0.0)?;
			let (oa, ob) = (beyond(&a), beyond(&b));
			let (pa, pb) = (Probe::new(&a, oa), Probe::new(&b, ob));
			// polynomial smooth minimum (Quilez)
			let least = |a: f32, b: f32| {
				if k <= 0.0 {
					return a.min(b);
				}
				let h = (k - (a - b).abs()).max(0.0) / k;
				a.min(b) - h * h * k * 0.25
			};
			let g = grid(lo, size(&a), d, |p| {
				let (a, b) = (pa.at(p), pb.at(p));
				match op.as_str() {
					"union" => least(a, b),
					"intersect" => -least(-a, -b),
					_ => -least(-a, b),
				}
			});
			put_volume(r, n, DISTANCE, g, &from);
			Ok(())
		},
	);
	reg(node("sdf_offset", "SDF Grid Offset", "volume").desc("Grow or shrink a shape").inputs([geo_in("Volume"), S::float("Distance", 0.1)]).outputs([geo_in("Volume")]), |r, n| {
		let from = geo(r, n, "Volume")?;
		let k = r.one::<f32>(n, "Distance")?;
		match distance(r, n, "Volume")? {
			Some(g) => {
				let out = beyond(&g);
				let size = g.transform.x_axis.truncate().length();
				let g = if k > 0.0 {
					// room for the grown shape
					let c = corners((Vec3::ZERO, g.dims.as_vec3())).map(|c| g.transform.transform_point3(c));
					let (a, b) = c.iter().fold((c[0], c[0]), |(a, b), p| (a.min(*p), b.max(*p)));
					let (lo, d) = cells(a, b, size, k)?;
					let p = Probe::new(&g, out);
					// beyond the band the distance goes on from the edge of the grid
					grid(lo, size, d, |x| {
						let q = x.clamp(a + size * 0.51, b - size * 0.51);
						p.at(q) + x.distance(q) - k
					})
				} else {
					Grid { data: Buf::from(par(g.data.len(), |i| g.data[i] - k)), ..g }
				};
				put_volume(r, n, DISTANCE, g, &from);
			}
			None => put(r, n, "Volume", from),
		}
		Ok(())
	});
	reg(node("sdf_smooth", "SDF Grid Smooth", "volume").desc("Round off a shape by averaging neighbours").inputs([geo_in("Volume"), S::int("Iterations", 1).range(0.0, 100.0)]).outputs([geo_in("Volume")]), |r, n| {
		let from = geo(r, n, "Volume")?;
		let k = r.one::<i32>(n, "Iterations")?.clamp(0, 1000);
		match distance(r, n, "Volume")? {
			Some(mut g) => {
				let d = g.dims.as_ivec3();
				for _ in 0..k {
					for step in [IVec3::X, IVec3::Y, IVec3::Z] {
						let v = &g.data;
						let get = |c: IVec3| v[((c.z * d.y + c.y) * d.x + c.x) as usize];
						let o = par(v.len(), |i| {
							let i = i as i32;
							let c = IVec3::new(i % d.x, i / d.x % d.y, i / d.x / d.y);
							(get((c - step).max(IVec3::ZERO)) + 2.0 * get(c) + get((c + step).min(d - 1))) * 0.25
						});
						g.data = o.into();
					}
				}
				put_volume(r, n, DISTANCE, g, &from);
			}
			None => put(r, n, "Volume", from),
		}
		Ok(())
	});
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn ball_in_and_out() {
		let (lo, size) = (Vec3::splat(-1.5), 0.1);
		let g = grid(lo, size, UVec3::splat(30), |p| p.length() - 1.0);
		let m = surface(&g, 0.0, true, 1.0);
		m.check().unwrap();
		assert!(m.positions.iter().all(|p| (p.length() - 1.0).abs() < 0.02));
		// outside is out, and it is closed
		assert!((0..m.faces()).all(|f| m.face_normal(f).dot(m.positions[m.face_verts(f)[0] as usize]) > 0.0));
		assert_eq!(m.verts() as i64 - m.edges.len() as i64 + m.faces() as i64, 2);
		// a mesh to distances and back
		let s: Shape = m.into();
		let d = distance_to(&s, 0.07, 0.3).unwrap();
		let p = Probe::new(&d, 0.3);
		for x in [Vec3::new(0.9, 0.0, 0.0), Vec3::new(0.0, -1.1, 0.1), Vec3::new(0.5, 0.5, 0.5), Vec3::ZERO] {
			let want = (x.length() - 1.0).clamp(-0.3, 0.3);
			assert!((p.at(x) - want).abs() < 0.03, "{x} {} {want}", p.at(x));
		}
	}
}
