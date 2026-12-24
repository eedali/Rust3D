//! Grids on links. A grid is a field that gives its value at a place; what is worked out from grids can be worked out
//! again for all their cells. The value of cell i belongs to the place `base * i`.
use super::attributes::{item_list, item_sockets};
use super::volume::{cells, distance_from, surface};
use super::*;
use glam::{IVec3, Mat3, Mat4, UVec3, Vec3};
use r3d_core::{Buf, Grid};
use r3d_nodes::field::{Col, Input, Places, Space, items};
use rayon::prelude::*;
use std::any::Any;

#[derive(Clone)]
pub struct Cells {
	pub dims: UVec3,
	/// number of the first cell
	pub origin: IVec3,
	/// cell numbers to places
	pub base: Mat4,
}
impl Cells {
	fn len(&self) -> usize {
		self.dims.x as usize * self.dims.y as usize * self.dims.z as usize
	}
	fn at(&self, i: usize) -> IVec3 {
		let (x, y) = (self.dims.x as usize, self.dims.y as usize);
		self.origin + IVec3::new((i % x) as i32, (i / x % y) as i32, (i / x / y) as i32)
	}
	fn index(&self, c: IVec3) -> Option<usize> {
		let q = c - self.origin;
		let d = self.dims.as_ivec3();
		(q.cmpge(IVec3::ZERO).all() && q.cmplt(d).all()).then(|| ((q.z * d.y + q.y) as usize) * d.x as usize + q.x as usize)
	}
	fn like(&self, o: &Cells) -> bool {
		self.base.abs_diff_eq(o.base, 1e-6 * self.base.x_axis.length().max(1e-12))
	}
	/// Size of a cell.
	fn size(&self) -> f32 {
		self.base.determinant().abs().cbrt().max(1e-12)
	}
	/// As stored volumes have it: cell i covers i to i + 1.
	fn stored(&self) -> Mat4 {
		self.base * Mat4::from_translation(self.origin.as_vec3() - 0.5)
	}
}
#[derive(Clone)]
pub struct Vox {
	pub cells: Cells,
	pub kind: Kind,
	/// one or three numbers per cell
	pub data: Buf<f32>,
	/// value of everything around it
	pub back: Vec3,
	/// signed distance: inside is below zero
	pub sdf: bool,
	/// every cell counts, whatever its value
	pub all: bool,
}
impl Vox {
	fn channels(&self) -> usize {
		if self.kind == Kind::Vec { 3 } else { 1 }
	}
	fn cell(&self, i: usize) -> Vec3 {
		if self.kind == Kind::Vec { Vec3::new(self.data[i * 3], self.data[i * 3 + 1], self.data[i * 3 + 2]) } else { Vec3::splat(self.data[i]) }
	}
	fn get(&self, c: IVec3) -> Vec3 {
		self.cells.index(c).map_or(self.back, |i| self.cell(i))
	}
	fn active(&self, i: usize) -> bool {
		self.all || if self.sdf { self.data[i].abs() < self.back.x.abs() * 0.9999 } else { self.cell(i) != self.back }
	}
	/// Value at a place given in numbers of cells.
	fn sample(&self, q: Vec3, how: How) -> Vec3 {
		match how {
			How::Nearest => self.get((q + 0.5).floor().as_ivec3()),
			How::Linear => {
				let c = q.floor();
				let (f, c) = (q - c, c.as_ivec3());
				let x = |y, z| self.get(c + IVec3::new(0, y, z)).lerp(self.get(c + IVec3::new(1, y, z)), f.x);
				x(0, 0).lerp(x(1, 0), f.y).lerp(x(0, 1).lerp(x(1, 1), f.y), f.z)
			}
			How::Quadratic => {
				// quadratic B-spline weights, sharpened so that the values in the middle of cells stay
				let c = (q + 0.5).floor();
				let f = q - c;
				let w = |f: f32| [f * (f - 1.0) * 0.5, 1.0 - f * f, f * (f + 1.0) * 0.5];
				let (a, b, d, c) = (w(f.x), w(f.y), w(f.z), c.as_ivec3());
				let mut s = Vec3::ZERO;
				for z in 0..3 {
					for y in 0..3 {
						for x in 0..3 {
							s += self.get(c + IVec3::new(x as i32 - 1, y as i32 - 1, z as i32 - 1)) * a[x] * b[y] * d[z];
						}
					}
				}
				s
			}
		}
	}
	/// The same cells with other values.
	fn with(&self, kind: Kind, back: Vec3, sdf: bool, f: impl Fn(IVec3, usize) -> Vec3 + Sync) -> Vox {
		let n = self.cells.len();
		let v = par(n, |i| f(self.cells.at(i), i));
		Vox { cells: Cells { dims: self.cells.dims, origin: self.cells.origin, base: self.cells.base }, kind, data: pack(kind, v), back, sdf, all: self.all }
	}
	fn grid(&self) -> Grid {
		Grid { dims: self.cells.dims, channels: self.channels() as u32, data: self.data.clone(), transform: self.cells.stored() }
	}
	fn of(g: &Grid, kind: Kind, back: f32, sdf: bool) -> Vox {
		// the first cell gets the number that keeps the place of cell zero near the origin
		let m = Mat3::from_mat4(g.transform);
		let origin = if m.determinant().abs() > 1e-30 { (m.inverse() * g.transform.w_axis.truncate() + 0.5).round().clamp(Vec3::splat(-1e9), Vec3::splat(1e9)).as_ivec3() } else { IVec3::ZERO };
		let have = g.channels.max(1) as usize;
		let n = g.dims.x as usize * g.dims.y as usize * g.dims.z as usize;
		let data = if have == 1 && kind != Kind::Vec {
			g.data.clone()
		} else {
			pack(kind, par(n, |i| if have >= 3 { let v = Vec3::from_slice(&g.data[i * have..]); if kind == Kind::Vec { v } else { Vec3::splat(v.element_sum() / 3.0) } } else { Vec3::splat(g.data[i * have]) }))
		};
		Vox { cells: Cells { dims: g.dims, origin, base: g.transform * Mat4::from_translation(0.5 - origin.as_vec3()) }, kind, data, back: Vec3::splat(back), sdf, all: false }
	}
}
fn pack(kind: Kind, v: Vec<Vec3>) -> Buf<f32> {
	if kind == Kind::Vec { v.into_iter().flat_map(|v| v.to_array()).collect::<Vec<_>>().into() } else { v.into_iter().map(|v| v.x).collect::<Vec<_>>().into() }
}
#[derive(Clone, Copy, PartialEq)]
enum How {
	Nearest,
	Linear,
	Quadratic,
}
/// Cells as a space: fields are asked for each of them.
struct Room {
	cells: Cells,
	places: Buf<Vec3>,
}
impl Space for Room {
	fn len(&self) -> usize {
		self.cells.len()
	}
	fn named(&self, name: &str) -> Option<Arr> {
		(name == "position").then(|| Arr::Many(Col::Vec(self.places.clone())))
	}
	fn any(&self) -> &dyn Any {
		self
	}
}
/// Far away from every grid.
struct Beyond;
impl Space for Beyond {
	fn len(&self) -> usize {
		1
	}
	fn named(&self, _: &str) -> Option<Arr> {
		None
	}
	fn any(&self) -> &dyn Any {
		self
	}
}
struct GridInput(Arc<Vox>);
fn typed(kind: Kind, v: Vec<Vec3>) -> Arr {
	match kind {
		Kind::Vec => v.into(),
		Kind::Int => v.into_iter().map(|v| v.x.round() as i32).collect::<Vec<_>>().into(),
		Kind::Bool => v.into_iter().map(|v| v.x > 0.5).collect::<Vec<_>>().into(),
		_ => v.into_iter().map(|v| v.x).collect::<Vec<f32>>().into(),
	}
}
impl Input for GridInput {
	fn column(&self, at: &dyn Space) -> Arr {
		let g = &*self.0;
		if at.any().is::<Beyond>() {
			return typed(g.kind, vec![g.back]);
		}
		if let Some(r) = at.any().downcast_ref::<Room>()
			&& r.cells.like(&g.cells)
		{
			if r.cells.origin == g.cells.origin && r.cells.dims == g.cells.dims && g.kind == Kind::Float {
				return Arr::Many(Col::Float(g.data.clone()));
			}
			return typed(g.kind, par(r.cells.len(), |i| g.get(r.cells.at(i))));
		}
		let Some(p) = at.named("position") else { return typed(g.kind, vec![g.back]).get(0).col(at.len()).into_arr() };
		sampled(g, &p.typed::<Vec3>().buf(at.len()), How::Linear)
	}
	fn key(&self) -> String {
		format!("grid {:p}", Arc::as_ptr(&self.0))
	}
	fn thing(&self) -> Option<Arc<dyn Any + Send + Sync>> {
		Some(self.0.clone())
	}
}
trait IntoArr {
	fn into_arr(self) -> Arr;
}
impl IntoArr for Col {
	fn into_arr(self) -> Arr {
		Arr::Many(self)
	}
}
fn sampled(g: &Vox, p: &[Vec3], how: How) -> Arr {
	let inv = g.cells.base.inverse();
	let how = if g.kind == Kind::Bool { How::Nearest } else { how };
	typed(g.kind, par(p.len(), |i| g.sample(inv.transform_point3(p[i]), how)))
}
pub fn grid_field(g: Vox) -> Field {
	Field::input(g.kind, GridInput(Arc::new(g)))
}
/// All cells that several grids have, when they lie on the same lattice; else those of the first.
fn union(l: &[Arc<Vox>]) -> Cells {
	let a = &l[0].cells;
	let (mut lo, mut hi) = (a.origin, a.origin + a.dims.as_ivec3());
	for g in &l[1..] {
		if g.cells.like(a) {
			lo = lo.min(g.cells.origin);
			hi = hi.max(g.cells.origin + g.cells.dims.as_ivec3());
		}
	}
	Cells { dims: (hi - lo).as_uvec3(), origin: lo, base: a.base }
}
fn room(cells: Cells) -> Result<Room> {
	limit(cells.dims.x as f64 * cells.dims.y as f64 * cells.dims.z as f64, 4e8, "cells")?;
	let places = par(cells.len(), |i| cells.base.transform_point3(cells.at(i).as_vec3()));
	Ok(Room { cells, places: places.into() })
}
fn floats(k: Kind, a: &Arr, n: usize) -> Buf<f32> {
	match k {
		Kind::Vec => a.typed::<Vec3>().buf(n).iter().flat_map(|v| v.to_array()).collect::<Vec<_>>().into(),
		_ => a.typed::<f32>().buf(n),
	}
}
/// A field made of grids as one grid; nothing when there is no grid in it.
fn settle(f: &Field, k: Kind) -> Result<Option<Arc<Vox>>> {
	if let Some(g) = f.itself::<Vox>().filter(|g| g.kind == k) {
		return Ok(Some(g));
	}
	let l = f.things::<Vox>();
	if l.is_empty() {
		return Ok(None);
	}
	let f = f.to(k);
	let r = room(union(&l))?;
	let back = eval::<Vec3>(&Beyond, &f).at(0);
	let v = evaluate(&r, &[&f]).pop().unwrap();
	let n = r.cells.len();
	let mut data = floats(k, &v, n);
	// distances stay inside of their band
	let sdf = l.iter().any(|g| g.sdf) && k == Kind::Float;
	if sdf && !back.x.is_finite() {
		data = data.iter().map(|x| if x.is_finite() { *x } else { 0.0 }).collect::<Vec<_>>().into();
	}
	Ok(Some(Arc::new(Vox { cells: r.cells, kind: k, data, back, sdf, all: l.iter().any(|g| g.all) })))
}
fn grid(r: &mut Run, n: &Node, s: &str, k: Kind) -> Result<Option<Arc<Vox>>> {
	let f = r.field(n, s, k)?;
	let g = settle(&f, k)?;
	if g.is_none() && r.linked(n, s) {
		r.warn(n, format!("{s}: there is no grid here"));
	}
	Ok(g)
}
fn chosen(r: &mut Run, n: &Node) -> Kind {
	match Kind::parse(&r.ps(n, "data_type")) {
		k @ (Kind::Int | Kind::Bool | Kind::Vec) => k,
		_ => Kind::Float,
	}
}
fn grid_types(l: &[&str]) -> PropDef {
	PropDef::choice("data_type", l)
}
const ALL: &[&str] = &["float", "int", "bool", "vector"];
fn dense(kind: Kind, back: f32, sdf: bool, g: &Grid) -> Vox {
	Vox::of(g, kind, back, sdf)
}

/// Average over a box, axis by axis.
fn blurred(g: &Vox, w: i32) -> Vox {
	let mut v = g.with(g.kind, g.back, g.sdf, |_, i| g.cell(i));
	for a in [IVec3::X, IVec3::Y, IVec3::Z] {
		v = v.with(v.kind, v.back, v.sdf, |c, _| (-w..=w).map(|k| v.get(c + a * k)).sum::<Vec3>() / (2 * w + 1) as f32);
	}
	v
}
fn median(g: &Vox, w: i32) -> Vox {
	g.with(g.kind, g.back, g.sdf, |c, _| {
		let mut l: Vec<Vec3> = Vec::with_capacity(((2 * w + 1) as usize).pow(3));
		for z in -w..=w {
			for y in -w..=w {
				for x in -w..=w {
					l.push(g.get(c + IVec3::new(x, y, z)));
				}
			}
		}
		let m = l.len() / 2;
		let mut one = |a: usize| {
			l.select_nth_unstable_by(m, |p, q| p[a].total_cmp(&q[a]));
			l[m][a]
		};
		if g.kind == Kind::Vec { Vec3::new(one(0), one(1), one(2)) } else { Vec3::splat(one(0)) }
	})
}
/// Differences over two cells along the three axes of the grid, turned into places: rows of the derivative.
fn slope(g: &Vox, c: IVec3) -> [Vec3; 3] {
	let d = |a: IVec3| (g.get(c + a) - g.get(c - a)) * 0.5;
	let along = [d(IVec3::X), d(IVec3::Y), d(IVec3::Z)];
	let inv = Mat3::from_mat4(g.cells.base).inverse();
	// d/dx_i = sum over k of d/dc_k * dc_k/dx_i
	std::array::from_fn(|i| along[0] * inv.col(i).x + along[1] * inv.col(i).y + along[2] * inv.col(i).z)
}
fn laplace(g: &Vox, c: IVec3) -> f32 {
	let s = [g.cells.base.x_axis, g.cells.base.y_axis, g.cells.base.z_axis].map(|a| a.truncate().length_squared().max(1e-20));
	let m = g.get(c).x;
	[IVec3::X, IVec3::Y, IVec3::Z].iter().zip(s).map(|(a, s)| (g.get(c + *a).x + g.get(c - *a).x - 2.0 * m) / s).sum()
}
/// Mean curvature times the length of the slope.
fn curvature(g: &Vox, c: IVec3) -> f32 {
	let h = g.cells.size();
	let v = |x: i32, y: i32, z: i32| g.get(c + IVec3::new(x, y, z)).x;
	let m = v(0, 0, 0);
	let d = Vec3::new(v(1, 0, 0) - v(-1, 0, 0), v(0, 1, 0) - v(0, -1, 0), v(0, 0, 1) - v(0, 0, -1)) * 0.5;
	let (xx, yy, zz) = (v(1, 0, 0) + v(-1, 0, 0) - 2.0 * m, v(0, 1, 0) + v(0, -1, 0) - 2.0 * m, v(0, 0, 1) + v(0, 0, -1) - 2.0 * m);
	let xy = (v(1, 1, 0) + v(-1, -1, 0) - v(1, -1, 0) - v(-1, 1, 0)) * 0.25;
	let xz = (v(1, 0, 1) + v(-1, 0, -1) - v(1, 0, -1) - v(-1, 0, 1)) * 0.25;
	let yz = (v(0, 1, 1) + v(0, -1, -1) - v(0, 1, -1) - v(0, -1, 1)) * 0.25;
	let l = d.length_squared();
	if l < 1e-12 * h * h {
		return 0.0;
	}
	let q = d.x * d.x * (yy + zz) + d.y * d.y * (xx + zz) + d.z * d.z * (xx + yy) - 2.0 * (d.x * d.y * xy + d.x * d.z * xz + d.y * d.z * yz);
	q / l / (h * h)
}
/// Exact distances again after a change that is larger than the band.
fn again(g: &Vox, back: f32) -> Result<Vox> {
	let m: Shape = surface(&g.grid(), 0.0, true, g.back.x.abs()).into();
	if m.faces() == 0 {
		return Ok(g.with(Kind::Float, g.back, true, |_, i| g.cell(i)));
	}
	Ok(dense(Kind::Float, back, true, &distance_from(&m, g.cells.size(), back, 0.5)?))
}
fn put_grid(r: &mut Run, n: &Node, s: &str, g: Vox) {
	r.out(n, s, grid_field(g));
}
type Change = fn(&mut Run, &Node, &Vox) -> Result<Vox>;
/// A node that turns one grid into another.
fn change(d: Def, k: Option<Kind>, out: S, f: Change) {
	CHANGES.write().insert(d.id.clone(), (k, f));
	let d = d.outputs([out]);
	reg(d, |r, n| {
		let (k, f) = CHANGES.read()[&n.kind];
		let k = match k {
			Some(k) => k,
			None => chosen(r, n),
		};
		let out = r.sockets(n).outputs.last().unwrap().name.clone();
		if let Some(g) = grid(r, n, "Grid", k)? {
			let g = f(r, n, &g)?;
			put_grid(r, n, &out, g);
		}
		Ok(())
	});
}
type Changes = rustc_hash::FxHashMap<String, (Option<Kind>, Change)>;
static CHANGES: std::sync::LazyLock<parking_lot::RwLock<Changes>> = std::sync::LazyLock::new(Default::default);
fn whole(name: &str, v: i64) -> S {
	S::int(name, v)
}
fn number(name: &str) -> S {
	S::plain(name, K::Float)
}

/// Move values along a flow (Stam 1999; Selle and others 2008 for the corrected ones).
fn advect(g: &Vox, v: &Field, dt: f32, scheme: &str, limiter: &str) -> Result<Vox> {
	let speed = |p: Vec<Vec3>| -> Buf<Vec3> {
		let n = p.len();
		let s = Places { n, columns: [("position".to_string(), Arr::from(p))].into_iter().collect() };
		eval::<Vec3>(&s, v).buf(n)
	};
	// room for what flows out of the grid
	let here = room(Cells { dims: g.cells.dims, origin: g.cells.origin, base: g.cells.base })?;
	let far = speed(here.places.to_vec()).par_iter().map(|v| v.length()).reduce(|| 0.0, f32::max) * dt.abs() / g.cells.size();
	let pad = (far.ceil() as i32).clamp(0, 64);
	let r = room(Cells { dims: g.cells.dims + 2 * pad as u32, origin: g.cells.origin - pad, base: g.cells.base })?;
	let p = r.places.clone();
	let step = |a: &[Vec3], v: &[Vec3], t: f32| -> Vec<Vec3> { a.par_iter().zip(v).map(|(a, v)| *a - *v * t).collect() };
	// where the value of every cell was before
	let trace = |dt: f32| -> Vec<Vec3> {
		let k1 = speed(p.to_vec());
		match scheme {
			"midpoint" => step(&p, &speed(step(&p, &k1, dt * 0.5)), dt),
			"runge_kutta_3" => {
				let k2 = speed(step(&p, &k1, dt * 0.5));
				let k3 = speed(p.par_iter().zip(&k1[..]).zip(&k2[..]).map(|((p, a), b)| *p - (*b * 2.0 - *a) * dt).collect());
				(0..p.len()).into_par_iter().map(|i| p[i] - (k1[i] + k2[i] * 4.0 + k3[i]) * (dt / 6.0)).collect()
			}
			"runge_kutta_4" => {
				let k2 = speed(step(&p, &k1, dt * 0.5));
				let k3 = speed(step(&p, &k2, dt * 0.5));
				let k4 = speed(step(&p, &k3, dt));
				(0..p.len()).into_par_iter().map(|i| p[i] - (k1[i] + k2[i] * 2.0 + k3[i] * 2.0 + k4[i]) * (dt / 6.0)).collect()
			}
			_ => step(&p, &k1, dt),
		}
	};
	let make = |data: Vec<Vec3>| Vox { cells: Cells { dims: r.cells.dims, origin: r.cells.origin, base: r.cells.base }, kind: g.kind, data: pack(g.kind, data), back: g.back, sdf: g.sdf, all: g.all };
	let inv = g.cells.base.inverse();
	let from = trace(dt);
	let pull = |g: &Vox, from: &[Vec3]| -> Vec<Vec3> { from.par_iter().map(|p| g.sample(inv.transform_point3(*p), How::Linear)).collect() };
	let first = pull(g, &from);
	if scheme != "maccormack" && scheme != "bfecc" {
		return Ok(make(first));
	}
	let there = make(first.clone());
	let back = pull(&there, &trace(-dt));
	let half: Vec<Vec3> = (0..p.len()).map(|i| (g.get(r.cells.at(i)) - back[i]) * 0.5).collect();
	let better: Vec<Vec3> = if scheme == "maccormack" {
		let e = make(half);
		let e = pull(&e, &from);
		first.iter().zip(e).map(|(a, e)| *a + e).collect()
	} else {
		pull(&make((0..p.len()).map(|i| g.get(r.cells.at(i)) + half[i]).collect()), &from)
	};
	// nothing may become larger or smaller than what it was made of
	Ok(make(
		(0..p.len())
			.into_par_iter()
			.map(|i| {
				let c = inv.transform_point3(from[i]).floor().as_ivec3();
				let (lo, hi) = (0..8).map(|k| g.get(c + IVec3::new(k & 1, k >> 1 & 1, k >> 2))).fold((Vec3::MAX, Vec3::MIN), |(a, b), v| (a.min(v), b.max(v)));
				match limiter {
					"clamp" => better[i].clamp(lo, hi),
					"revert" if better[i].cmplt(lo).any() || better[i].cmpgt(hi).any() => first[i],
					_ => better[i],
				}
			})
			.collect(),
	))
}

pub(super) fn init() {
	let any_grid = || any("Grid");
	let float_grid = || number("Grid");
	reg(node("get_named_grid", "Get Named Grid", "grid").desc("A grid of a volume by its name").props([grid_types(ALL)]).inputs([geo_in("Volume"), S::new("Name", K::String, ""), S::bool("Remove", true)]).outputs([geo_in("Volume"), any_grid()]), |r, n| {
		let (mut g, name, k) = (geo(r, n, "Volume")?, r.text(n, "Name")?, chosen(r, n));
		let found = g.volume.as_ref().and_then(|v| v.grids.get(&*name)).cloned();
		match &found {
			Some(d) => {
				let sdf = &*name == super::volume::DISTANCE;
				put_grid(r, n, "Grid", dense(k, if sdf { d.data.par_iter().copied().reduce(|| 0.0, f32::max) } else { 0.0 }, sdf, d));
			}
			None if !g.is_empty() => r.warn(n, format!("there is no grid '{name}' in this volume")),
			None => {}
		}
		if found.is_some() && r.one::<bool>(n, "Remove")? {
			let mut v = (**g.volume.as_ref().unwrap()).clone();
			v.grids.remove(&*name);
			g.volume = Some(Arc::new(v));
		}
		put(r, n, "Volume", g);
		Ok(())
	});
	reg(node("store_named_grid", "Store Named Grid", "grid").desc("Put a grid into a volume").props([grid_types(ALL)]).inputs([geo_in("Volume"), S::new("Name", K::String, ""), any_grid()]).outputs([geo_in("Volume")]), |r, n| {
		let (mut g, name, k) = (geo(r, n, "Volume")?, r.text(n, "Name")?, chosen(r, n));
		if name.is_empty() {
			r.warn(n, "the grid needs a name");
		} else if let Some(x) = grid(r, n, "Grid", k)? {
			let mut v = g.volume.as_deref().cloned().unwrap_or_default();
			v.grids.insert(name.to_string(), x.grid());
			g.volume = Some(Arc::new(v));
		}
		put(r, n, "Volume", g);
		Ok(())
	});
	reg(
		node("sample_grid", "Sample Grid", "grid").desc("Value of a grid at a place").props([grid_types(ALL), PropDef::choice("interpolation", &["trilinear", "nearest", "triquadratic"])]).inputs([any_grid(), implied("Position", K::Vector)]).outputs([any("Value")]),
		|r, n| {
			let k = chosen(r, n);
			let Some(g) = grid(r, n, "Grid", k)? else { return Ok(()) };
			let p = r.field_or(n, "Position", Field::position, Kind::Vec)?;
			let how = match r.ps(n, "interpolation").as_str() {
				"nearest" => How::Nearest,
				"triquadratic" => How::Quadratic,
				_ => How::Linear,
			};
			let inv = g.cells.base.inverse();
			let v = p.map(move |p: Vec3| g.sample(inv.transform_point3(p), if g.kind == Kind::Bool { How::Nearest } else { how }));
			r.out(n, "Value", as_kind_of(v, k));
			Ok(())
		},
	);
	reg(node("sample_grid_index", "Sample Grid Index", "grid").desc("Value of a cell by its numbers").props([grid_types(ALL)]).inputs([any_grid(), whole("X", 0), whole("Y", 0), whole("Z", 0)]).outputs([any("Value")]), |r, n| {
		let k = chosen(r, n);
		let Some(g) = grid(r, n, "Grid", k)? else { return Ok(()) };
		let c = [r.field(n, "X", Kind::Int)?, r.field(n, "Y", Kind::Int)?, r.field(n, "Z", Kind::Int)?];
		let v = Field::zip3(&c[0], &c[1], &c[2], move |x: i32, y: i32, z: i32| g.get(IVec3::new(x, y, z)));
		r.out(n, "Value", as_kind_of(v, k));
		Ok(())
	});
	graph::register_dynamic("field_to_grid", |doc, t, n| {
		let d = defs::def(DefKind::Node, &n.kind).unwrap();
		let l = item_sockets(&d.get(&n.params, "items"));
		let mut s = typed_sockets(doc, t, n);
		s.inputs.extend(l.iter().cloned());
		s.outputs.extend(l);
		s
	});
	reg(node("field_to_grid", "Field to Grid", "grid").desc("Fields worked out for every cell of another grid").props([grid_types(ALL), PropDef::new("items", item_list(&[("Value", "float")])).desc("Sockets: [[name, kind], ...]")]).inputs([any("Topology")]), |r, n| {
		let k = chosen(r, n);
		let Some(t) = grid(r, n, "Topology", k)? else { return Ok(()) };
		let l = items(&r.param(n, "items"));
		let room = room(Cells { dims: t.cells.dims, origin: t.cells.origin, base: t.cells.base })?;
		for (name, k) in l {
			let k = match Kind::of(k) {
				Some(k @ (Kind::Int | Kind::Bool | Kind::Vec)) => k,
				_ => Kind::Float,
			};
			let f = r.field(n, &name, k)?;
			let v = evaluate(&room, &[&f]).pop().unwrap();
			let data = floats(k, &v, room.cells.len());
			put_grid(r, n, &name, Vox { cells: Cells { dims: t.cells.dims, origin: t.cells.origin, base: t.cells.base }, kind: k, data, back: Vec3::ZERO, sdf: false, all: true });
		}
		Ok(())
	});
	reg(
		node("cube_grid_topology", "Cube Grid Topology", "grid")
			.desc("Cells of a box, for Field to Grid")
			.inputs([S::vector("Bounds Min", [-1.0; 3]), S::vector("Bounds Max", [1.0; 3]), whole("Resolution X", 32).min(1.0), whole("Resolution Y", 32).min(1.0), whole("Resolution Z", 32).min(1.0), whole("Min X", 0), whole("Min Y", 0), whole("Min Z", 0)])
			.outputs([S::plain("Topology", K::Bool)]),
		|r, n| {
			let (a, b) = (r.one::<Vec3>(n, "Bounds Min")?, r.one::<Vec3>(n, "Bounds Max")?);
			let mut get = |s: &str| r.one::<i32>(n, s);
			let d = IVec3::new(get("Resolution X")?, get("Resolution Y")?, get("Resolution Z")?).max(IVec3::ONE);
			let o = IVec3::new(get("Min X")?, get("Min Y")?, get("Min Z")?);
			let total = limit(d.x as f64 * d.y as f64 * d.z as f64, 4e8, "cells")?;
			let size = (b - a) / d.as_vec3();
			let base = Mat4::from_translation(a) * Mat4::from_scale(size) * Mat4::from_translation(-o.as_vec3());
			put_grid(r, n, "Topology", Vox { cells: Cells { dims: d.as_uvec3(), origin: o, base }, kind: Kind::Bool, data: vec![1.0; total].into(), back: Vec3::ZERO, sdf: false, all: true });
			Ok(())
		},
	);
	reg(node("grid_info", "Grid Info", "grid").props([grid_types(ALL)]).inputs([any_grid()]).outputs([S::plain("Transform", K::Matrix), any("Background Value")]), |r, n| {
		let k = chosen(r, n);
		if let Some(g) = grid(r, n, "Grid", k)? {
			r.out(n, "Transform", g.cells.base);
			r.out(n, "Background Value", as_kind_of(Field::from(g.back), k));
		}
		Ok(())
	});
	reg(node("voxel_index", "Voxel Index", "grid").desc("Numbers of the cell a field is worked out for").outputs([S::plain("X", K::Int), S::plain("Y", K::Int), S::plain("Z", K::Int), S::plain("Is Tile", K::Bool), S::plain("Extent X", K::Int), S::plain("Extent Y", K::Int), S::plain("Extent Z", K::Int)]), |r, n| {
		for (a, s) in ["X", "Y", "Z"].into_iter().enumerate() {
			let f = Field::fetch(Kind::Int, format!("voxel {a}"), move |s| s.any().downcast_ref::<Room>().map_or(Arr::One(Cell::Int(0)), |r| par(r.cells.len(), |i| r.cells.at(i)[a]).into()));
			r.out(n, s, f);
			r.out(n, &format!("Extent {s}"), Field::fetch(Kind::Int, "voxel extent", |s| Arr::One(Cell::Int(s.any().is::<Room>() as i32))));
		}
		r.out(n, "Is Tile", false);
		Ok(())
	});
	reg(node("grid_to_points", "Grid to Points", "grid").desc("A point for every cell that holds something").props([grid_types(ALL)]).inputs([any_grid()]).outputs([geo_in("Points"), any("Value"), S::plain("X", K::Int), S::plain("Y", K::Int), S::plain("Z", K::Int), S::plain("Is Tile", K::Bool), S::plain("Extent", K::Int)]), |r, n| {
		let k = chosen(r, n);
		let Some(g) = grid(r, n, "Grid", k)? else {
			put(r, n, "Points", Geo::default());
			return Ok(());
		};
		let l: Vec<u32> = (0..g.cells.len() as u32).into_par_iter().filter(|i| g.active(*i as usize)).collect();
		let mut p = Points::new(par(l.len(), |i| g.cells.base.transform_point3(g.cells.at(l[i] as usize).as_vec3())));
		let v = typed(k, par(l.len(), |i| g.cell(l[i] as usize))).col(l.len());
		let name = secret(r, n, "value");
		p.attrs.insert(name.clone(), v);
		r.out(n, "Value", attribute(k, &name));
		for (a, s) in ["X", "Y", "Z"].into_iter().enumerate() {
			let name = secret(r, n, s);
			p.attrs.insert(name.clone(), Col::Int(par(l.len(), |i| g.cells.at(l[i] as usize)[a]).into()));
			r.out(n, s, attribute(Kind::Int, &name));
		}
		r.out(n, "Is Tile", false);
		r.out(n, "Extent", 1i32);
		put(r, n, "Points", p);
		Ok(())
	});
	reg(node("grid_to_mesh", "Grid to Mesh", "grid").desc("Surface where a grid passes a value").inputs([float_grid(), S::float("Threshold", 0.1), S::float("Adaptivity", 0.0).range(0.0, 1.0).desc("Kept for files that have it; the mesh stays regular")]).outputs([geo_in("Mesh")]), |r, n| {
		let Some(g) = grid(r, n, "Grid", Kind::Float)? else {
			put(r, n, "Mesh", Geo::default());
			return Ok(());
		};
		let m = surface(&g.grid(), r.one::<f32>(n, "Threshold")?, g.sdf, g.back.x);
		put(r, n, "Mesh", if m.faces() == 0 { Geo::default() } else { m.into() });
		Ok(())
	});
	reg(
		node("distribute_points_in_grid", "Distribute Points in Grid", "grid")
			.props([PropDef::choice("mode", &["random", "grid"])])
			.inputs([float_grid(), S::float("Density", 1.0).min(0.0).show_if("mode=random"), S::int("Seed", 0).show_if("mode=random"), S::vector("Spacing", [0.3; 3]).show_if("mode=grid"), S::float("Threshold", 0.1).min(0.0).show_if("mode=grid")])
			.outputs([geo_in("Points")]),
		|r, n| {
			let p = match grid(r, n, "Grid", Kind::Float)? {
				Some(g) => super::points::points_in(r, n, &g.grid())?,
				None => Vec::new(),
			};
			put(r, n, "Points", if p.is_empty() { Geo::default() } else { Points::new(p).into() });
			Ok(())
		},
	);
	// ---- meshes and points to grids
	reg(node("mesh_to_density_grid", "Mesh to Density Grid", "grid").inputs([geo_in("Mesh"), S::float("Density", 1.0).min(0.0), S::float("Voxel Size", 0.3).min(0.0), S::float("Gradient Width", 0.2).min(0.0).desc("Depth over which the density rises")]).outputs([number("Density Grid")]), |r, n| {
		let g = realize_all(&geo(r, n, "Mesh")?, &look(r.host));
		if let Some(m) = g.mesh.as_ref().filter(|m| m.faces() > 0) {
			let size = r.one::<f32>(n, "Voxel Size")?.max(1e-5);
			let (k, w) = (r.one::<f32>(n, "Density")?, r.one::<f32>(n, "Gradient Width")?.max(size * 1e-3));
			let mut d = distance_from(m, size, w.max(size), 0.5)?;
			d.data.make_mut().par_iter_mut().for_each(|x| *x = (-*x / w).clamp(0.0, 1.0) * k);
			put_grid(r, n, "Density Grid", dense(Kind::Float, 0.0, false, &d));
		}
		Ok(())
	});
	reg(node("mesh_to_sdf_grid", "Mesh to SDF Grid", "grid").inputs([geo_in("Mesh"), S::float("Voxel Size", 0.3).min(0.0), S::int("Band Width", 3).range(1.0, 100.0)]).outputs([number("SDF Grid")]), |r, n| {
		let g = realize_all(&geo(r, n, "Mesh")?, &look(r.host));
		if let Some(m) = g.mesh.as_ref().filter(|m| m.faces() > 0) {
			let size = r.one::<f32>(n, "Voxel Size")?.max(1e-5);
			let band = r.one::<i32>(n, "Band Width")?.max(1) as f32 * size;
			put_grid(r, n, "SDF Grid", dense(Kind::Float, band, true, &distance_from(m, size, band, 0.5)?));
		}
		Ok(())
	});
	reg(node("points_to_sdf_grid", "Points to SDF Grid", "grid").inputs([geo_in("Points"), S::float("Radius", 0.5).min(0.0), S::float("Voxel Size", 0.3).min(0.0)]).outputs([number("SDF Grid")]), |r, n| {
		let g = geo(r, n, "Points")?;
		let f = r.field(n, "Radius", Kind::Float)?;
		let size = r.one::<f32>(n, "Voxel Size")?.max(1e-5);
		let balls: Vec<(Vec3, f32)> = g.places(Dom::Point).iter().flat_map(|at| at.positions().iter().copied().zip(vals::<f32>(at, &f).iter().copied()).collect::<Vec<_>>()).filter(|b| b.1 > 0.0).collect();
		if balls.is_empty() {
			return Ok(());
		}
		let (a, b) = balls.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(a, b), (p, k)| (a.min(*p - *k), b.max(*p + *k)));
		let band = size * 3.0;
		let (lo, d) = cells(a, b, size, band)?;
		let d = super::volume::balls(&balls, lo - size * 0.5, size, d, band);
		put_grid(r, n, "SDF Grid", dense(Kind::Float, band, true, &d));
		Ok(())
	});
	// ---- one grid to another
	let one = |id: &str, label: &str| node(id, label, "grid");
	let typed_grid = || any("Grid");
	change(one("set_grid_background", "Set Grid Background").props([grid_types(ALL)]).inputs([typed_grid(), any("Background"), S::bool("Update Inactive", false)]), None, typed_grid(), |r, n, g| {
		let b = r.field(n, "Background", g.kind)?;
		let b = eval::<Vec3>(&Places { n: 1, ..Default::default() }, &b.to(Kind::Vec)).at(0);
		let old = g.back;
		Ok(g.with(g.kind, b, g.sdf, |_, i| {
			let v = g.cell(i);
			if g.all {
				v
			} else if v == old {
				b
			} else if g.sdf && v == -old {
				-b
			} else {
				v
			}
		}))
	});
	reg(node("set_grid_transform", "Set Grid Transform", "grid").desc("Place of the cells").props([grid_types(ALL)]).inputs([any_grid(), S::plain("Transform", K::Matrix)]).outputs([S::plain("Is Valid", K::Bool), any_grid()]), |r, n| {
		let k = chosen(r, n);
		let m = r.one::<Mat4>(n, "Transform")?;
		let ok = m.determinant().abs() > 1e-20 && m.is_finite();
		if let Some(g) = grid(r, n, "Grid", k)? {
			let mut o = g.with(g.kind, g.back, g.sdf, |_, i| g.cell(i));
			if ok {
				o.cells.base = m;
			}
			put_grid(r, n, "Grid", o);
		}
		r.out(n, "Is Valid", ok);
		Ok(())
	});
	change(
		one("grid_clip", "Clip Grid").desc("Only the cells of a box").props([grid_types(ALL)]).inputs([typed_grid(), whole("Min X", 0), whole("Min Y", 0), whole("Min Z", 0), whole("Max X", 32), whole("Max Y", 32), whole("Max Z", 32)]),
		None,
		typed_grid(),
		|r, n, g| {
			let mut get = |s: &str| r.one::<i32>(n, s);
			let (a, b) = (IVec3::new(get("Min X")?, get("Min Y")?, get("Min Z")?), IVec3::new(get("Max X")?, get("Max Y")?, get("Max Z")?));
			Ok(g.with(g.kind, g.back, g.sdf, |c, i| if c.cmpge(a).all() && c.cmple(b).all() { g.cell(i) } else { g.back }))
		},
	);
	let numbers = || grid_types(&["float", "int", "vector"]);
	for (id, label) in [("grid_mean", "Grid Mean"), ("grid_median", "Grid Median")] {
		change(one(id, label).desc("Each cell from its neighbours").props([numbers()]).inputs([typed_grid(), whole("Width", 1).range(0.0, 16.0), whole("Iterations", 1).range(0.0, 1000.0)]), None, typed_grid(), smoothed);
	}
	for (id, label) in [("sdf_grid_mean", "SDF Grid Mean"), ("sdf_grid_median", "SDF Grid Median")] {
		change(one(id, label).desc("Smooth a shape").inputs([float_grid(), whole("Width", 1).range(0.0, 16.0), whole("Iterations", 1).range(0.0, 1000.0)]), Some(Kind::Float), number("Grid"), smoothed);
	}
	// what is about saving memory changes nothing here
	change(one("grid_prune", "Prune Grid").desc("Kept for files that have it; grids are whole here").props([grid_types(ALL), PropDef::choice("mode", &["threshold", "inactive", "sdf"])]).inputs([typed_grid(), any("Threshold")]), None, typed_grid(), same);
	change(one("grid_voxelize", "Voxelize Grid").desc("Kept for files that have it; grids are whole here").props([grid_types(ALL)]).inputs([typed_grid()]), None, typed_grid(), same);
	change(
		one("grid_dilate_and_erode", "Grid Dilate & Erode").desc("More or fewer cells that count, with the values they have").props([grid_types(ALL), PropDef::choice("connectivity", &["face", "edge", "vertex"]), PropDef::choice("tiles", &["preserve", "expand", "ignore"])]).inputs([typed_grid(), whole("Steps", 1)]),
		None,
		typed_grid(),
		|r, n, g| {
			let k = r.one::<i32>(n, "Steps")?.clamp(-64, 64);
			if k >= 0 {
				let c = &g.cells;
				let cells = Cells { dims: c.dims + 2 * k as u32, origin: c.origin - k, base: c.base };
				let data = pack(g.kind, par(cells.len(), |i| g.get(cells.at(i))));
				return Ok(Vox { cells, kind: g.kind, data, back: g.back, sdf: g.sdf, all: g.all });
			}
			let far = match r.ps(n, "connectivity").as_str() {
				"vertex" => |d: IVec3| d.abs().max_element(),
				"edge" => |d: IVec3| d.abs().max_element().max((d.abs().element_sum() + 1) / 2),
				_ => |d: IVec3| d.abs().element_sum(),
			};
			let mut on: Vec<bool> = par(g.cells.len(), |i| g.active(i));
			for _ in 0..-k {
				let old = on.clone();
				on = par(old.len(), |i| {
					let c = g.cells.at(i);
					old[i] && (0..27).map(|k| IVec3::new(k % 3 - 1, k / 3 % 3 - 1, k / 9 - 1)).filter(|d| far(*d) <= 1).all(|d| g.cells.index(c + d).is_some_and(|j| old[j]))
				});
			}
			let mut o = g.with(g.kind, g.back, g.sdf, |_, i| if on[i] { g.cell(i) } else { g.back });
			o.all = false;
			Ok(o)
		},
	);
	change(one("grid_gradient", "Grid Gradient").desc("Direction and speed of the rise").inputs([float_grid()]), Some(Kind::Float), S::plain("Gradient", K::Vector), |_, _, g| Ok(g.with(Kind::Vec, Vec3::ZERO, false, |c, _| Vec3::from_array(slope(g, c).map(|v| v.x)))));
	change(one("grid_laplacian", "Grid Laplacian").desc("Difference to the mean of the neighbours").inputs([float_grid()]), Some(Kind::Float), number("Laplacian"), |_, _, g| Ok(g.with(Kind::Float, Vec3::ZERO, false, |c, _| Vec3::splat(laplace(g, c)))));
	change(one("grid_divergence", "Grid Divergence").desc("How much flows out of each cell").inputs([S::plain("Grid", K::Vector)]), Some(Kind::Vec), number("Divergence"), |_, _, g| {
		Ok(g.with(Kind::Float, Vec3::ZERO, false, |c, _| {
			let s = slope(g, c);
			Vec3::splat(s[0].x + s[1].y + s[2].z)
		}))
	});
	change(one("grid_curl", "Grid Curl").desc("How the flow turns round each cell").inputs([S::plain("Grid", K::Vector)]), Some(Kind::Vec), S::plain("Curl", K::Vector), |_, _, g| {
		Ok(g.with(Kind::Vec, Vec3::ZERO, false, |c, _| {
			let s = slope(g, c);
			Vec3::new(s[1].z - s[2].y, s[2].x - s[0].z, s[0].y - s[1].x)
		}))
	});
	change(
		one("grid_advect", "Advect Grid")
			.desc("Let the values flow along a grid of velocities; a single velocity moves nothing")
			.props([numbers(), PropDef::choice("scheme", &["runge_kutta_3", "semi_lagrangian", "midpoint", "runge_kutta_4", "maccormack", "bfecc"]), PropDef::choice("limiter", &["clamp", "none", "revert"]).show_if("scheme=maccormack|bfecc")])
			.inputs([typed_grid(), vector("Velocity"), S::float("Time Step", 1.0)]),
		None,
		typed_grid(),
		|r, n, g| {
			let (v, dt) = (r.field(n, "Velocity", Kind::Vec)?, r.one::<f32>(n, "Time Step")?);
			// without cells of its own the velocity has no place to flow in
			if v.things::<Vox>().is_empty() {
				return Ok(g.clone());
			}
			let (s, l) = (r.ps(n, "scheme"), r.ps(n, "limiter"));
			advect(g, &v, dt, &s, &l)
		},
	);
	// ---- shapes
	reg(
		node("sdf_grid_boolean", "SDF Grid Boolean", "grid").desc("Join, cut or intersect shapes").props([PropDef::choice("operation", &["difference", "union", "intersect"])]).inputs([number("Grid 1"), number("Grid 2").many()]).outputs([number("Grid")]),
		|r, n| {
			let op = r.ps(n, "operation");
			let mut l: Vec<Arc<Vox>> = Vec::new();
			let first = grid(r, n, "Grid 1", Kind::Float)?;
			for v in r.inputs(n, "Grid 2")? {
				if let Val::Field(f) = v
					&& let Some(g) = settle(&f, Kind::Float)?
				{
					l.push(g);
				}
			}
			let cut = op == "difference";
			if cut && first.is_none() {
				return Ok(());
			}
			l.splice(0..0, first);
			if l.is_empty() {
				return Ok(());
			}
			let u = union(&l);
			let part: Vec<(bool, Mat4)> = l.iter().map(|g| (g.cells.like(&u), g.cells.base.inverse() * u.base)).collect();
			let get = |k: usize, c: IVec3| if part[k].0 { l[k].get(c).x } else { l[k].sample(part[k].1.transform_point3(c.as_vec3()), How::Linear).x };
			let back = l.iter().map(|g| g.back.x.abs()).fold(f32::MAX, f32::min);
			let data = par(u.len(), |i| {
				let c = u.at(i);
				let mut v = get(0, c);
				for k in 1..l.len() {
					let x = get(k, c);
					v = match op.as_str() {
						"union" => v.min(x),
						"intersect" => v.max(x),
						_ => v.max(-x),
					};
				}
				v
			});
			put_grid(r, n, "Grid", Vox { cells: u, kind: Kind::Float, data: data.into(), back: Vec3::splat(back), sdf: true, all: false });
			Ok(())
		},
	);
	change(one("sdf_grid_offset", "SDF Grid Offset").desc("Grow or shrink a shape").inputs([float_grid(), S::float("Distance", 0.1)]), Some(Kind::Float), number("Grid"), |r, n, g| {
		let d = r.one::<f32>(n, "Distance")?;
		let band = g.back.x.abs();
		// distances are only known near the surface
		let wide = if d.abs() > band - g.cells.size() || d > 0.0 { Some(again(g, band + d.abs())?) } else { None };
		let g = wide.as_ref().unwrap_or(g);
		Ok(g.with(Kind::Float, Vec3::splat(band), true, |_, i| Vec3::splat((g.data[i] - d).clamp(-band, band))))
	});
	for (id, label, desc) in [
		("sdf_grid_laplacian", "SDF Grid Laplacian", "Smooth a shape by the difference to its neighbours"),
		("sdf_grid_mean_curvature", "SDF Grid Mean Curvature", "Smooth a shape: what sticks out goes first"),
		("sdf_grid_fillet", "SDF Grid Fillet", "Fill inner corners"),
	] {
		change(one(id, label).desc(desc).inputs([float_grid(), whole("Iterations", 1).range(0.0, 1000.0)]), Some(Kind::Float), number("Grid"), |r, n, g| {
			let (h, band) = (g.cells.size(), g.back.x.abs());
			let mut o = g.with(Kind::Float, g.back, true, |_, i| g.cell(i));
			for _ in 0..r.one::<i32>(n, "Iterations")?.clamp(0, 1000) {
				let p = &o;
				o = p.with(Kind::Float, p.back, true, |c, i| {
					let v = p.data[i];
					// nothing happens where the distance is not known
					if v.abs() >= band * 0.9999 {
						return Vec3::splat(v);
					}
					let k = match n.kind.as_str() {
						"sdf_grid_laplacian" => laplace(p, c),
						"sdf_grid_fillet" => curvature(p, c).min(0.0),
						_ => curvature(p, c),
					};
					Vec3::splat((v + k * h * h / 6.0).clamp(-band, band))
				});
			}
			Ok(o)
		});
	}
}
fn smoothed(r: &mut Run, n: &Node, g: &Vox) -> Result<Vox> {
	let (w, k) = (r.one::<i32>(n, "Width")?.clamp(0, 16), r.one::<i32>(n, "Iterations")?.clamp(0, 1000));
	let mut o = g.with(g.kind, g.back, g.sdf, |_, i| g.cell(i));
	for _ in 0..k {
		o = if n.kind.ends_with("median") { median(&o, w) } else { blurred(&o, w) };
	}
	Ok(o)
}
fn same(_: &mut Run, _: &Node, g: &Vox) -> Result<Vox> {
	Ok(g.with(g.kind, g.back, g.sdf, |_, i| g.cell(i)))
}
/// Vectors as the kind of the grid they come from.
fn as_kind_of(v: Field, k: Kind) -> Field {
	match k {
		Kind::Vec => v,
		Kind::Int => v.map(|v: Vec3| v.x.round() as i32),
		Kind::Bool => v.map(|v: Vec3| v.x > 0.5),
		_ => v.map(|v: Vec3| v.x),
	}
}
/// A volume's grid as a field, for others.
pub fn field_of(g: &Grid, distance: bool) -> Field {
	let k = if g.channels >= 3 { Kind::Vec } else { Kind::Float };
	grid_field(dense(k, if distance { g.data.par_iter().copied().reduce(|| 0.0, f32::max) } else { 0.0 }, distance, g))
}
