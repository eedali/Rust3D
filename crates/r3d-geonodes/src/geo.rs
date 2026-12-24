//! Geometry as nodes see it: parts that are shared and never changed in place, each with what was computed from it.
use crate::bvh::Bvh;
use crate::cols::*;
use crate::spline::Curves;
use crate::same_col;
use glam::{Mat3, Mat4, Quat, Vec3, Vec4};
use r3d_core::{AttrData, Buf, Domain, Id, Material, Mesh, Object, Volume, attr, newell};
use r3d_nodes::field::{Arr, Cell, Col, Space};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::any::Any;
use std::ops::Deref;
use std::sync::Arc;

/// A mesh with its neighbourhoods, normals and search tree, all made on demand.
#[derive(Clone, Default)]
pub struct Shape {
	pub mesh: Mesh,
	links: Arc<Links>,
	vnormal: Lazy<Buf<Vec3>>,
	fnormal: Lazy<Buf<Vec3>>,
	cnormal: Lazy<Buf<Vec3>>,
	tris: Lazy<(Vec<[u32; 3]>, Vec<u32>)>,
	pub(crate) bvh: Lazy<Bvh>,
	edge_bvh: Lazy<Bvh>,
	point_bvh: Lazy<Bvh>,
}
/// What depends on the topology alone.
#[derive(Default)]
struct Links {
	vert_edges: Lazy<Csr>,
	vert_corners: Lazy<Csr>,
	edge_corners: Lazy<Csr>,
	corner_face: Lazy<Vec<u32>>,
}
impl Deref for Shape {
	type Target = Mesh;
	fn deref(&self) -> &Mesh {
		&self.mesh
	}
}
impl From<Mesh> for Shape {
	fn from(mesh: Mesh) -> Shape {
		Shape { mesh, ..Default::default() }
	}
}
impl Shape {
	/// The same faces with vertices elsewhere: what is known about the topology stays.
	pub fn moved(&self, positions: Buf<Vec3>) -> Shape {
		let mut mesh = self.mesh.clone();
		mesh.positions = positions;
		mesh.attrs.remove(attr::NORMAL);
		mesh.shape_keys.clear();
		Shape { mesh, links: self.links.clone(), ..Default::default() }
	}
	/// The same topology with other attributes.
	pub fn with(&self, f: impl FnOnce(&mut Mesh)) -> Shape {
		let mut mesh = self.mesh.clone();
		f(&mut mesh);
		Shape { mesh, links: self.links.clone(), ..Default::default() }
	}
	pub fn vert_edges(&self) -> &Csr {
		self.links.vert_edges.get(|| Csr::new(self.verts(), || self.edges.iter().enumerate().flat_map(|(i, e)| [(e[0], i as u32), (e[1], i as u32)])))
	}
	pub fn vert_corners(&self) -> &Csr {
		self.links.vert_corners.get(|| Csr::new(self.verts(), || self.corner_verts.iter().enumerate().map(|(i, v)| (*v, i as u32))))
	}
	/// Corners whose edge (towards the next corner) this is: one per face.
	pub fn edge_corners(&self) -> &Csr {
		self.links.edge_corners.get(|| Csr::new(self.edges.len(), || self.corner_edges.iter().enumerate().map(|(i, v)| (*v, i as u32))))
	}
	pub fn corner_face(&self) -> &[u32] {
		self.links.corner_face.get(|| pieces(&(0..self.faces()).map(|f| self.face_range(f).len() as u32).collect::<Vec<_>>(), |f, o| o.fill(f as u32)))
	}
	pub fn next(&self, c: usize) -> usize {
		let r = self.face_range(self.corner_face()[c] as usize);
		if c + 1 == r.end { r.start } else { c + 1 }
	}
	pub fn prev(&self, c: usize) -> usize {
		let r = self.face_range(self.corner_face()[c] as usize);
		if c == r.start { r.end - 1 } else { c - 1 }
	}
	pub fn face_normals(&self) -> &Buf<Vec3> {
		self.fnormal.get(|| par(self.faces(), |f| self.mesh.face_normal(f)).into())
	}
	/// Normals of vertices: faces around weighted by their angle; loose vertices point away from the middle.
	pub fn vertex_normals(&self) -> &Buf<Vec3> {
		self.vnormal.get(|| {
			let n = self.face_normals();
			let p = &self.positions;
			let part = pieces(&(0..self.faces()).map(|f| self.face_range(f).len() as u32).collect::<Vec<_>>(), |f, o: &mut [Vec3]| {
				let v = self.face_verts(f);
				let k = v.len();
				let mut a = (p[v[k - 1] as usize] - p[v[0] as usize]).normalize_or_zero();
				for i in 0..k {
					let b = (p[v[if i + 1 == k { 0 } else { i + 1 }] as usize] - p[v[i] as usize]).normalize_or_zero();
					o[i] = n[f] * acos_fast(a.dot(b));
					a = -b;
				}
			});
			let mut acc = vec![Vec3::ZERO; self.verts()];
			for (v, x) in self.corner_verts.iter().zip(&part) {
				acc[*v as usize] += *x;
			}
			let mid = || self.bounds().map(|(a, b)| (a + b) * 0.5).unwrap_or_default();
			let mid = if self.faces() == 0 { mid() } else { Vec3::ZERO };
			acc.par_iter_mut().with_min_len(4096).enumerate().for_each(|(i, a)| *a = a.try_normalize().unwrap_or_else(|| (p[i] - mid).normalize_or(Vec3::Z)));
			acc.into()
		})
	}
	/// Normals of corners as they are shaded.
	pub fn corner_normals(&self) -> &Buf<Vec3> {
		self.cnormal.get(|| match r3d_geom::normals::corner_normals(&self.mesh) {
			Some(n) => n.into(),
			None => adapt(self, &Col::Vec(self.face_normals().clone()), Domain::Face, Domain::Corner).vecs(),
		})
	}
	/// Triangles as corners, with their faces.
	pub fn tris(&self) -> &(Vec<[u32; 3]>, Vec<u32>) {
		self.tris.get(|| self.mesh.tris())
	}
	pub fn tri(&self, t: usize) -> [Vec3; 3] {
		self.tris().0[t].map(|c| self.positions[self.corner_verts[c as usize] as usize])
	}
	pub fn bvh(&self) -> &Bvh {
		self.bvh.get(|| {
			let t = self.tris();
			Bvh::new(par(t.0.len(), |i| self.tri(i)))
		})
	}
	pub fn edge_bvh(&self) -> &Bvh {
		self.edge_bvh.get(|| {
			Bvh::new(par(self.edges.len(), |i| {
				let e = self.edges[i].map(|v| self.positions[v as usize]);
				[e[0], e[1], e[1]]
			}))
		})
	}
	pub fn point_bvh(&self) -> &Bvh {
		self.point_bvh.get(|| Bvh::points(&self.positions))
	}
	pub fn face_area(&self, f: usize) -> f32 {
		newell(self.face_verts(f).iter().map(|&v| self.positions[v as usize])).length() * 0.5
	}
	pub fn face_center(&self, f: usize) -> Vec3 {
		let v = self.face_verts(f);
		v.iter().map(|&v| self.positions[v as usize]).sum::<Vec3>() / v.len().max(1) as f32
	}
	/// An attribute by the name nodes use.
	pub fn column(&self, name: &str) -> Option<(Domain, Col)> {
		if let Some(a) = self.attrs.get(name) {
			return Some((a.domain, col_of(&a.data)));
		}
		self.group(name).map(|g| (Domain::Vertex, Col::Float(g.clone())))
	}
}
pub trait AsVecs {
	fn vecs(&self) -> Buf<Vec3>;
}
impl AsVecs for Col {
	fn vecs(&self) -> Buf<Vec3> {
		Arr::Many(self.clone()).typed::<Vec3>().buf(self.len())
	}
}

/// Values of one mesh domain on another: numbers are averaged; true needs all of what an element is made of, or any of
/// what it is part of.
pub fn adapt(m: &Shape, c: &Col, from: Domain, to: Domain) -> Col {
	use Domain::*;
	if from == to {
		return c.clone();
	}
	let n = m.domain_len(to);
	fn mean<T: Blend>(b: &[T], n: usize, any: bool, f: impl Fn(usize, &mut dyn FnMut(usize)) + Sync) -> Vec<T> {
		let bools = T::KIND == r3d_nodes::field::Kind::Bool;
		par(n, |i| {
			let mut list = smallvec();
			f(i, &mut |k| list.push(k));
			if bools {
				let t = |k: &usize| b[*k] != T::default();
				let on = if any { list.iter().any(t) } else { !list.is_empty() && list.iter().all(t) };
				return list.iter().map(|k| b[*k]).find(|v| (*v != T::default()) == on).unwrap_or_default();
			}
			T::mean(list.iter().map(|k| (b[*k], 1.0)))
		})
	}
	fn smallvec() -> Vec<usize> {
		Vec::with_capacity(8)
	}
	match (from, to) {
		(Vertex, Corner) => c.gather(&m.corner_verts),
		(Face, Corner) => c.gather(m.corner_face()),
		(Vertex, Edge) => match c {
			Col::Vec(b) => Col::Vec(par(n, |i| (b[m.edges[i][0] as usize] + b[m.edges[i][1] as usize]) * 0.5).into()),
			Col::Bool(b) => Col::Bool(par(n, |i| m.edges[i].iter().all(|v| b[*v as usize])).into()),
			c => same_col!(c, b => par(n, |i| Blend::blend(m.edges[i].iter().map(|v| (b[*v as usize], 1.0))))),
		},
		(Vertex, Face) => same_col!(c, b => mean(b, n, false, |i, o| m.face_verts(i).iter().for_each(|v| o(*v as usize)))),
		(Corner, Face) => same_col!(c, b => mean(b, n, false, |i, o| m.face_range(i).for_each(o))),
		(Edge, Face) => same_col!(c, b => mean(b, n, false, |i, o| m.face_range(i).for_each(|k| o(m.corner_edges[k] as usize)))),
		(Edge, Corner) => same_col!(c, b => mean(b, n, false, |i, o| {
			o(m.corner_edges[i] as usize);
			o(m.corner_edges[m.prev(i)] as usize);
		})),
		(Edge, Vertex) => {
			let k = m.vert_edges();
			same_col!(c, b => mean(b, n, true, |i, o| k.row(i).iter().for_each(|e| o(*e as usize))))
		}
		(Face, Vertex) => {
			let (k, f) = (m.vert_corners(), m.corner_face());
			same_col!(c, b => mean(b, n, true, |i, o| k.row(i).iter().for_each(|c| o(f[*c as usize] as usize))))
		}
		(Corner, Vertex) => {
			let k = m.vert_corners();
			same_col!(c, b => mean(b, n, false, |i, o| k.row(i).iter().for_each(|c| o(*c as usize))))
		}
		(Face, Edge) => {
			let (k, f) = (m.edge_corners(), m.corner_face());
			same_col!(c, b => mean(b, n, true, |i, o| k.row(i).iter().for_each(|c| o(f[*c as usize] as usize))))
		}
		(Corner, Edge) => {
			let k = m.edge_corners();
			same_col!(c, b => mean(b, n, false, |i, o| k.row(i).iter().for_each(|c| {
				o(*c as usize);
				o(m.next(*c as usize));
			})))
		}
		(Vertex, Vertex) | (Edge, Edge) | (Face, Face) | (Corner, Corner) => c.clone(),
	}
}

/// Loose points.
#[derive(Clone, Default)]
pub struct Points {
	pub positions: Buf<Vec3>,
	pub attrs: Attrs,
	pub materials: Vec<Id<Material>>,
	pub(crate) bvh: Lazy<Bvh>,
}
impl Points {
	pub fn new(positions: impl Into<Buf<Vec3>>) -> Points {
		Points { positions: positions.into(), ..Default::default() }
	}
	pub fn len(&self) -> usize {
		self.positions.len()
	}
	pub fn is_empty(&self) -> bool {
		self.positions.is_empty()
	}
	pub fn gather(&self, map: &[u32]) -> Points {
		Points { positions: r3d_nodes::field::gather(&self.positions, map).into(), attrs: gather_attrs(&self.attrs, map), materials: self.materials.clone(), ..Default::default() }
	}
	pub fn bvh(&self) -> &Bvh {
		self.bvh.get(|| Bvh::points(&self.positions))
	}
}

/// What an instance shows.
#[derive(Clone)]
pub enum Source {
	Geo(Arc<Geo>),
	Object(Id<Object>),
}
impl Source {
	pub fn same(&self, o: &Source) -> bool {
		match (self, o) {
			(Source::Geo(a), Source::Geo(b)) => Arc::ptr_eq(a, b),
			(Source::Object(a), Source::Object(b)) => a == b,
			_ => false,
		}
	}
}
/// Attribute of instances: the number a copy is known by when it is not its place in the list.
pub const COPY: &str = ".copy";
#[derive(Clone, Default)]
pub struct Instances {
	pub what: Vec<Source>,
	/// entry of `what` per instance
	pub index: Buf<u32>,
	pub matrix: Buf<Mat4>,
	pub attrs: Attrs,
}
impl Instances {
	pub fn len(&self) -> usize {
		self.index.len()
	}
	pub fn is_empty(&self) -> bool {
		self.index.is_empty()
	}
	pub fn gather(&self, map: &[u32]) -> Instances {
		Instances { what: self.what.clone(), index: r3d_nodes::field::gather(&self.index, map).into(), matrix: r3d_nodes::field::gather(&self.matrix, map).into(), attrs: gather_attrs(&self.attrs, map) }
	}
	pub fn one(what: Source, matrix: Mat4) -> Instances {
		Instances { what: vec![what], index: vec![0].into(), matrix: vec![matrix].into(), attrs: Attrs::new() }
	}
}

#[derive(Clone, Default)]
pub struct Geo {
	pub mesh: Option<Arc<Shape>>,
	pub curves: Option<Arc<Curves>>,
	pub points: Option<Arc<Points>>,
	pub inst: Option<Arc<Instances>>,
	pub volume: Option<Arc<Volume>>,
	/// named values that travel with it
	pub bundle: Option<Arc<crate::nodes::Bundle>>,
	pub name: String,
}
macro_rules! from_part {
	($($t:ty, $f:ident);*) => { $(impl From<$t> for Geo {
		fn from(v: $t) -> Geo {
			Geo { $f: Some(Arc::new(v)), ..Default::default() }
		}
	})* };
}
from_part!(Shape, mesh; Curves, curves; Points, points; Instances, inst; Volume, volume);
impl From<Mesh> for Geo {
	fn from(m: Mesh) -> Geo {
		Shape::from(m).into()
	}
}

/// Kinds of elements as a person chooses them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Dom {
	Point,
	Edge,
	Face,
	Corner,
	Curve,
	Instance,
}
impl Dom {
	pub const NAMES: [&'static str; 6] = ["point", "edge", "face", "corner", "curve", "instance"];
	pub fn parse(s: &str) -> Dom {
		[Dom::Point, Dom::Edge, Dom::Face, Dom::Corner, Dom::Curve, Dom::Instance][Self::NAMES.iter().position(|x| *x == s).unwrap_or(0)]
	}
}
/// Elements of one part of a geometry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum On {
	Mesh(Domain),
	/// control points
	Point,
	Spline,
	Cloud,
	Instance,
}

impl Geo {
	pub fn is_empty(&self) -> bool {
		self.mesh.is_none() && self.curves.is_none() && self.points.is_none() && self.inst.is_none() && self.volume.is_none()
	}
	pub fn at(&self, on: On) -> At {
		At { geo: self.clone(), on }
	}
	/// Every part that has elements of this kind.
	pub fn places(&self, d: Dom) -> Vec<At> {
		let mut v = Vec::new();
		let mesh = |x| self.mesh.as_ref().map(|_| self.at(On::Mesh(x)));
		match d {
			Dom::Point => {
				v.extend(mesh(Domain::Vertex));
				v.extend(self.curves.as_ref().map(|_| self.at(On::Point)));
				v.extend(self.points.as_ref().map(|_| self.at(On::Cloud)));
			}
			Dom::Edge => v.extend(mesh(Domain::Edge)),
			Dom::Face => v.extend(mesh(Domain::Face)),
			Dom::Corner => v.extend(mesh(Domain::Corner)),
			Dom::Curve => v.extend(self.curves.as_ref().map(|_| self.at(On::Spline))),
			Dom::Instance => v.extend(self.inst.as_ref().map(|_| self.at(On::Instance))),
		}
		v
	}
	/// First part with elements of this kind.
	pub fn place(&self, d: Dom) -> Option<At> {
		let mut v = self.places(d);
		(!v.is_empty()).then(|| v.swap_remove(0))
	}
	/// Do something to this geometry and to whatever its instances show, each thing once.
	pub fn deep(&self, f: &mut dyn FnMut(&Geo) -> Geo) -> Geo {
		let mut g = f(self);
		if let Some(i) = &g.inst
			&& i.what.iter().any(|w| matches!(w, Source::Geo(_)))
		{
			let mut i = (**i).clone();
			for w in &mut i.what {
				if let Source::Geo(x) = w {
					*w = Source::Geo(Arc::new(x.deep(f)));
				}
			}
			g.inst = Some(Arc::new(i));
		}
		g
	}
	/// Store a column under a name; what has a meaning goes where it belongs.
	pub fn store(&self, on: On, name: &str, c: Col) -> Geo {
		let mut g = self.clone();
		let vec = |c: &Col| c.vecs();
		match on {
			On::Mesh(d) => {
				let Some(m) = &self.mesh else { return g };
				g.mesh = Some(Arc::new(match name {
					"position" => m.moved(adapt(m, &c, d, Domain::Vertex).vecs()),
					_ => {
						let data = match name {
							attr::MATERIAL => Arr::Many(c.clone()).to(r3d_nodes::field::Kind::Int).col(c.len()),
							attr::SHARP_FACE | attr::SHARP_EDGE | attr::SEAM => Arr::Many(c.clone()).to(r3d_nodes::field::Kind::Bool).col(c.len()),
							_ => c.clone(),
						};
						let flat = d == Domain::Corner && matches!(c, Col::Vec(_)) && (name == m.active_uv || name.starts_with("UV") || m.vec2s(name).is_some());
						let data = if flat { Some(flat2(&c)) } else { data_of(&data) };
						m.with(|m| {
							if let Some(data) = data {
								let group = format!("{}{name}", attr::GROUP);
								match (m.attrs.contains_key(&group), &data) {
									(true, AttrData::F32(_)) if d == Domain::Vertex => m.set_attr(&group, d, data),
									_ => m.set_attr(name, d, data),
								}
							}
						})
					}
				}));
			}
			On::Point | On::Spline => {
				let Some(m) = &self.curves else { return g };
				let mut m = (**m).clone();
				if name == "position" && on == On::Point {
					m = m.moved(vec(&c));
				} else if on == On::Point {
					m.curve.remove(name);
					m.point.insert(name.into(), c);
				} else {
					m.point.remove(name);
					m.curve.insert(name.into(), c);
				}
				g.curves = Some(Arc::new(m));
			}
			On::Cloud => {
				let Some(m) = &self.points else { return g };
				let mut m = (**m).clone();
				if name == "position" {
					m.positions = vec(&c);
				} else {
					m.attrs.insert(name.into(), c);
				}
				g.points = Some(Arc::new(m));
			}
			On::Instance => {
				let Some(m) = &self.inst else { return g };
				let mut m = (**m).clone();
				match (name, &c) {
					("position", c) => {
						let p = vec(c);
						m.matrix = par(p.len(), |i| {
							let mut x = m.matrix[i];
							x.w_axis = p[i].extend(1.0);
							x
						})
						.into();
					}
					("transform", Col::Mat(b)) => m.matrix = b.clone(),
					_ => {
						m.attrs.insert(name.into(), c);
					}
				}
				g.inst = Some(Arc::new(m));
			}
		}
		g
	}
	/// Remove attributes for which this says yes, down to the last instance.
	pub fn strip(&self, drop: &dyn Fn(&str) -> bool) -> Geo {
		self.deep(&mut |g| {
			let mut g = g.clone();
			if let Some(m) = g.mesh.as_ref().filter(|m| m.attrs.keys().any(|k| drop(k))) {
				g.mesh = Some(Arc::new(m.with(|m| m.attrs.retain(|k, _| !drop(k)))));
			}
			if let Some(c) = g.curves.as_ref().filter(|m| m.point.keys().chain(m.curve.keys()).any(|k| drop(k))) {
				let mut c = (**c).clone();
				c.point.retain(|k, _| !drop(k));
				c.curve.retain(|k, _| !drop(k));
				g.curves = Some(Arc::new(c));
			}
			if let Some(c) = g.points.as_ref().filter(|m| m.attrs.keys().any(|k| drop(k))) {
				let mut c = (**c).clone();
				c.attrs.retain(|k, _| !drop(k));
				g.points = Some(Arc::new(c));
			}
			if let Some(c) = g.inst.as_ref().filter(|m| m.attrs.keys().any(|k| drop(k))) {
				let mut c = (**c).clone();
				c.attrs.retain(|k, _| !drop(k));
				g.inst = Some(Arc::new(c));
			}
			g
		})
	}
	pub fn transform(&self, t: Mat4) -> Geo {
		if t == Mat4::IDENTITY {
			return self.clone();
		}
		let mut g = self.clone();
		if let Some(m) = &self.mesh {
			let mut n = m.moved(moved(&m.positions, t));
			if let Some(c) = m.attrs.get(attr::NORMAL) {
				let k = Mat3::from_mat4(t).inverse().transpose();
				let c = remap(&c.data, |c| {
					let v = c.vecs();
					Col::Vec(par(v.len(), |i| (k * v[i]).normalize_or_zero()).into())
				});
				n = n.with(|x| x.set_attr(attr::NORMAL, m.attrs[attr::NORMAL].domain, c));
			}
			if t.determinant() < 0.0 {
				r3d_core::commands::flip_faces(&mut n.mesh);
				n = n.mesh.into();
			}
			g.mesh = Some(Arc::new(n));
		}
		if let Some(c) = &self.curves {
			g.curves = Some(Arc::new(c.transform(t)));
		}
		if let Some(p) = &self.points {
			g.points = Some(Arc::new(Points { positions: moved(&p.positions, t), attrs: p.attrs.clone(), materials: p.materials.clone(), ..Default::default() }));
		}
		if let Some(p) = &self.inst {
			let mut p = (**p).clone();
			p.matrix = par(p.len(), |i| t * p.matrix[i]).into();
			g.inst = Some(Arc::new(p));
		}
		if let Some(v) = &self.volume {
			let mut v = (**v).clone();
			v.grids.values_mut().for_each(|x| x.transform = t * x.transform);
			g.volume = Some(Arc::new(v));
		}
		g
	}
	/// Box around everything, instances included. Objects are asked from `look`.
	pub fn bounds(&self, look: &dyn Fn(Id<Object>) -> Option<Arc<Geo>>) -> Option<(Vec3, Vec3)> {
		self.bounds_with(look, false)
	}
	/// The same; with `thick`, points and curves are as wide as their radius.
	pub fn bounds_with(&self, look: &dyn Fn(Id<Object>) -> Option<Arc<Geo>>, thick: bool) -> Option<(Vec3, Vec3)> {
		let mut b: Option<(Vec3, Vec3)> = None;
		let mut grow = |p: Vec3, r: f32| b = Some(b.map_or((p - r, p + r), |(x, y)| (x.min(p - r), y.max(p + r))));
		if let Some(m) = &self.mesh {
			m.positions.iter().for_each(|p| grow(*p, 0.0));
		}
		if let Some(m) = &self.curves {
			let e = m.evaluated();
			match m.point.get("radius").filter(|_| thick).map(|c| e.src.col(c)) {
				Some(Col::Float(r)) => e.positions.iter().zip(r.iter()).for_each(|(p, r)| grow(*p, *r)),
				// what .blend files expect for curves nobody gave a radius
				_ => e.positions.iter().for_each(|p| grow(*p, if thick { 0.01 } else { 0.0 })),
			}
		}
		if let Some(m) = &self.points {
			match m.attrs.get("radius").filter(|_| thick) {
				Some(Col::Float(r)) => m.positions.iter().zip(r.iter()).for_each(|(p, r)| grow(*p, *r)),
				_ => m.positions.iter().for_each(|p| grow(*p, 0.0)),
			}
		}
		if let Some(v) = &self.volume {
			for g in v.grids.values() {
				corners((Vec3::ZERO, g.dims.as_vec3())).iter().for_each(|p| grow(g.transform.transform_point3(*p), 0.0));
			}
		}
		if let Some(i) = &self.inst {
			let inner: Vec<_> = i
				.what
				.iter()
				.map(|w| match w {
					Source::Geo(g) => g.bounds_with(look, thick),
					Source::Object(o) => look(*o).and_then(|g| g.bounds_with(look, thick)),
				})
				.collect();
			for k in 0..i.len() {
				if let Some(b) = inner[i.index[k] as usize] {
					corners(b).iter().for_each(|p| grow(i.matrix[k].transform_point3(*p), 0.0));
				}
			}
		}
		b
	}
	/// Is everything as long as it should be, down to the last instance?
	pub fn check(&self) -> Result<(), String> {
		let cols = |what: &str, a: &Attrs, n: usize| match a.iter().find(|c| c.1.len() != n) {
			Some((k, c)) => Err(format!("{what} attribute {k} has {} values for {n}", c.len())),
			None => Ok(()),
		};
		if let Some(m) = &self.mesh {
			m.check()?;
			for f in 0..m.faces() {
				let r = m.face_range(f);
				for c in r.clone() {
					let (a, b) = (m.corner_verts[c], m.corner_verts[if c + 1 == r.end { r.start } else { c + 1 }]);
					let e = m.edges[m.corner_edges[c] as usize];
					if e != [a, b] && e != [b, a] {
						return Err(format!("corner {c} of face {f} goes from {a} to {b}, its edge is {e:?}"));
					}
				}
			}
		}
		if let Some(c) = &self.curves {
			if c.offsets.first() != Some(&0) || c.offsets.windows(2).any(|w| w[0] >= w[1]) || *c.offsets.last().unwrap() as usize != c.positions.len() {
				return Err(format!("curve offsets are wrong: {:?} for {}", &c.offsets[..c.offsets.len().min(10)], c.positions.len()));
			}
			cols("curve point", &c.point, c.positions.len())?;
			cols("curve", &c.curve, c.curves())?;
		}
		if let Some(p) = &self.points {
			cols("point", &p.attrs, p.len())?;
		}
		if let Some(i) = &self.inst {
			cols("instance", &i.attrs, i.len())?;
			if i.matrix.len() != i.len() || i.index.iter().any(|k| *k as usize >= i.what.len()) {
				return Err("instances show nothing".into());
			}
			for w in &i.what {
				if let Source::Geo(g) = w {
					g.check()?;
				}
			}
		}
		if let Some((k, _)) = self.volume.iter().flat_map(|v| &v.grids).find(|(_, g)| g.data.len() != (g.dims.x * g.dims.y * g.dims.z * g.channels.max(1)) as usize) {
			return Err(format!("grid {k} has the wrong size"));
		}
		Ok(())
	}
	/// Vertices, edges, faces, corners, curve points, curves, points, instances.
	pub fn element_counts(&self) -> [usize; 8] {
		let m = self.mesh.as_deref();
		let c = self.curves.as_deref();
		[
			m.map_or(0, |m| m.verts()),
			m.map_or(0, |m| m.edges.len()),
			m.map_or(0, |m| m.faces()),
			m.map_or(0, |m| m.corners()),
			c.map_or(0, |c| c.positions.len()),
			c.map_or(0, |c| c.curves()),
			self.points.as_ref().map_or(0, |p| p.len()),
			self.inst.as_ref().map_or(0, |p| p.len()),
		]
	}
}
fn moved(p: &Buf<Vec3>, t: Mat4) -> Buf<Vec3> {
	par(p.len(), |i| t.transform_point3(p[i])).into()
}
pub fn corners(b: (Vec3, Vec3)) -> [Vec3; 8] {
	std::array::from_fn(|i| Vec3::new(if i & 1 == 0 { b.0.x } else { b.1.x }, if i & 2 == 0 { b.0.y } else { b.1.y }, if i & 4 == 0 { b.0.z } else { b.1.z }))
}

/// Elements of a geometry as a space for fields.
#[derive(Clone)]
pub struct At {
	pub geo: Geo,
	pub on: On,
}
impl At {
	pub fn mesh(&self) -> Option<(&Shape, Domain)> {
		match self.on {
			On::Mesh(d) => Some((self.geo.mesh.as_deref()?, d)),
			_ => None,
		}
	}
	pub fn curves(&self) -> Option<&Curves> {
		matches!(self.on, On::Point | On::Spline).then_some(self.geo.curves.as_deref()?)
	}
	pub fn instances(&self) -> Option<&Instances> {
		(self.on == On::Instance).then_some(self.geo.inst.as_deref()?)
	}
	pub fn positions(&self) -> Buf<Vec3> {
		self.named("position").map(|a| a.typed::<Vec3>().buf(self.len())).unwrap_or_default()
	}
	/// Values made for these elements as values for others of the same part.
	pub fn adapt(&self, c: &Col, to: On) -> Col {
		match (self.on, to) {
			(On::Mesh(a), On::Mesh(b)) => adapt(self.geo.mesh.as_ref().unwrap(), c, a, b),
			(On::Point, On::Spline) => self.geo.curves.as_ref().unwrap().to_curves(c),
			(On::Spline, On::Point) => self.geo.curves.as_ref().unwrap().to_points(c),
			_ => c.clone(),
		}
	}
}
impl Space for At {
	fn len(&self) -> usize {
		match self.on {
			On::Mesh(d) => self.geo.mesh.as_ref().map_or(0, |m| m.domain_len(d)),
			On::Point => self.geo.curves.as_ref().map_or(0, |c| c.positions.len()),
			On::Spline => self.geo.curves.as_ref().map_or(0, |c| c.curves()),
			On::Cloud => self.geo.points.as_ref().map_or(0, |c| c.len()),
			On::Instance => self.geo.inst.as_ref().map_or(0, |c| c.len()),
		}
	}
	fn any(&self) -> &dyn Any {
		self
	}
	fn named(&self, name: &str) -> Option<Arr> {
		let n = self.len();
		if name == "id" {
			return Some(self.stored("id").map(|a| a.to(r3d_nodes::field::Kind::Int)).unwrap_or_else(|| Arr::from((0..n as i32).collect::<Vec<_>>())));
		}
		match self.on {
			On::Mesh(d) => {
				let m = self.geo.mesh.as_deref()?;
				let to = |c: &Col, from| Some(Arr::Many(adapt(m, c, from, d)));
				match name {
					"position" => to(&Col::Vec(m.positions.clone()), Domain::Vertex),
					"normal" => match d {
						Domain::Vertex => Some(Arr::Many(Col::Vec(m.vertex_normals().clone()))),
						Domain::Face => Some(Arr::Many(Col::Vec(m.face_normals().clone()))),
						Domain::Corner => Some(Arr::Many(Col::Vec(m.corner_normals().clone()))),
						Domain::Edge => {
							let v = m.vertex_normals();
							Some(par(n, |i| (v[m.edges[i][0] as usize] + v[m.edges[i][1] as usize]).normalize_or(Vec3::Z)).into())
						}
					},
					"uv" => m.uvs().and_then(|u| to(&Col::Vec(par(u.len(), |i| u[i].extend(0.0)).into()), Domain::Corner)),
					"generated" => {
						let (a, b) = m.bounds()?;
						let k = Vec3::ONE / (b - a).max(Vec3::splat(1e-6));
						let p = adapt(m, &Col::Vec(m.positions.clone()), Domain::Vertex, d).vecs();
						Some(par(n, |i| (p[i] - a) * k).into())
					}
					_ => self.stored(name),
				}
			}
			On::Point | On::Spline => {
				let c = self.geo.curves.as_deref()?;
				let to = |x: Col| Some(Arr::Many(if self.on == On::Spline { c.to_curves(&x) } else { x }));
				match name {
					"position" => to(Col::Vec(c.positions.clone())),
					"normal" => to(Col::Vec(c.point_normals().1.clone())),
					"tangent" => to(Col::Vec(c.point_normals().0.clone())),
					_ => self.stored(name),
				}
			}
			On::Cloud => {
				let p = self.geo.points.as_deref()?;
				match name {
					"position" => Some(Arr::Many(Col::Vec(p.positions.clone()))),
					_ => self.stored(name),
				}
			}
			On::Instance => {
				let p = self.geo.inst.as_deref()?;
				let m = &p.matrix;
				match name {
					"position" => Some(par(n, |i| m[i].w_axis.truncate()).into()),
					"transform" => Some(Arr::Many(Col::Mat(m.clone()))),
					"rotation" => Some(par(n, |i| split(m[i]).1).into()),
					"scale" => Some(par(n, |i| split(m[i]).2).into()),
					"normal" => Some(par(n, |i| m[i].z_axis.truncate().normalize_or(Vec3::Z)).into()),
					_ => self.stored(name),
				}
			}
		}
	}
}
impl At {
	/// Names of everything stored on these elements.
	pub fn names(&self) -> Vec<String> {
		let of = |a: &Attrs| a.keys().cloned().collect();
		match self.on {
			On::Mesh(d) => self.geo.mesh.iter().flat_map(|m| m.attrs.iter().filter(|a| a.1.domain == d).map(|a| a.0.trim_start_matches(attr::GROUP).to_string()).collect::<Vec<_>>()).collect(),
			On::Point => self.geo.curves.as_ref().map_or(vec![], |c| of(&c.point)),
			On::Spline => self.geo.curves.as_ref().map_or(vec![], |c| of(&c.curve)),
			On::Cloud => self.geo.points.as_ref().map_or(vec![], |c| of(&c.attrs)),
			On::Instance => self.geo.inst.as_ref().map_or(vec![], |c| of(&c.attrs)),
		}
	}
	/// An attribute that is really there, with the meaning a missing one would have when it is well known.
	pub fn stored(&self, name: &str) -> Option<Arr> {
		let known = || match name {
			"radius" => match self.on {
				On::Cloud => Some(Arr::from(0.05f32)),
				On::Point | On::Spline => Some(Arr::from(1.0f32)),
				_ => None,
			},
			_ => None,
		};
		match self.on {
			On::Mesh(d) => {
				let m = self.geo.mesh.as_deref()?;
				m.column(name).map(|(from, c)| Arr::Many(adapt(m, &c, from, d))).or_else(known)
			}
			On::Point | On::Spline => {
				let c = self.geo.curves.as_deref()?;
				let found = match self.on {
					On::Point => c.point.get(name).cloned().or_else(|| c.curve.get(name).map(|x| c.to_points(x))),
					_ => c.curve.get(name).cloned().or_else(|| c.point.get(name).map(|x| c.to_curves(x))),
				};
				found.map(Arr::Many).or_else(|| crate::spline::preset(name).map(Arr::One)).or_else(known)
			}
			On::Cloud => self.geo.points.as_deref()?.attrs.get(name).cloned().map(Arr::Many).or_else(known),
			On::Instance => self.geo.inst.as_deref()?.attrs.get(name).cloned().map(Arr::Many).or_else(known),
		}
	}
	pub fn has(&self, name: &str) -> bool {
		match self.on {
			On::Mesh(_) => self.geo.mesh.as_ref().is_some_and(|m| m.attrs.contains_key(name) || m.group(name).is_some()),
			On::Point | On::Spline => self.geo.curves.as_ref().is_some_and(|c| c.point.contains_key(name) || c.curve.contains_key(name)),
			On::Cloud => self.geo.points.as_ref().is_some_and(|c| c.attrs.contains_key(name)),
			On::Instance => self.geo.inst.as_ref().is_some_and(|c| c.attrs.contains_key(name)),
		}
	}
}
/// Place, turn and size of a matrix. Sizes are never negative.
pub fn split(m: Mat4) -> (Vec3, Quat, Vec3) {
	(m.w_axis.truncate(), r3d_nodes::field::turn_of(m), Vec3::new(m.x_axis.length(), m.y_axis.length(), m.z_axis.length()))
}

// ---- joining
/// One thing that goes into a bigger one.
pub struct Piece<T> {
	pub what: Arc<T>,
	pub matrix: Option<Mat4>,
	/// the instance it comes from, whose attributes it takes along
	pub from: Option<(Arc<Instances>, u32)>,
}
struct Union {
	/// names with kind and which side they live on
	names: Vec<(String, u8, r3d_nodes::field::Kind)>,
}
type Look<'a, T> = &'a (dyn Fn(&T, &str, u8) -> Option<Col> + Sync);
/// Attributes of all pieces side by side, on one domain.
fn join_attr<T: Send + Sync>(list: &[Piece<T>], sizes: &[u32], name: &str, dom: u8, kind: r3d_nodes::field::Kind, look: Look<T>) -> Col {
	// what is used many times is converted once
	let mut made: FxHashMap<usize, Option<Col>> = FxHashMap::default();
	for p in list {
		made.entry(Arc::as_ptr(&p.what) as *const u8 as usize).or_insert_with(|| look(&p.what, name, dom).map(|c| { let n = c.len(); as_kind(Arr::Many(c), kind).col(n) }));
	}
	let mut inst: FxHashMap<usize, Option<Col>> = FxHashMap::default();
	for p in list {
		if let Some((i, _)) = &p.from {
			inst.entry(Arc::as_ptr(i) as usize).or_insert_with(|| i.attrs.get(name).map(|c| as_kind(Arr::Many(c.clone()), kind).col(c.len())));
		}
	}
	let one = if name == "radius" { Cell::Float(1.0) } else { Cell::zero(kind) };
	macro_rules! go {
		($($k:ident),*) => { match kind { $(r3d_nodes::field::Kind::$k => {
			let Cell::$k(zero) = one.to_kind(kind) else { unreachable!() };
			Col::$k(pieces(sizes, |i, o| {
				let p = &list[i];
				if let Some(Some(Col::$k(b))) = made.get(&(Arc::as_ptr(&p.what) as *const u8 as usize)) {
					o.copy_from_slice(b);
				} else if let Some((x, k)) = &p.from && let Some(Some(Col::$k(b))) = inst.get(&(Arc::as_ptr(x) as usize)) {
					o.fill(b[*k as usize]);
				} else {
					o.fill(zero);
				}
			}).into())
		}),* } };
	}
	go!(Float, Int, Bool, Vec, Color, Rot, Mat)
}
trait ToKind {
	fn to_kind(self, k: r3d_nodes::field::Kind) -> Cell;
}
impl ToKind for Cell {
	fn to_kind(self, k: r3d_nodes::field::Kind) -> Cell {
		r3d_nodes::field::convert(self, k)
	}
}
impl Union {
	fn of<T>(list: &[Piece<T>], point: u8, names: impl Fn(&T) -> Vec<(String, u8, r3d_nodes::field::Kind)>) -> Union {
		let mut seen: FxHashMap<usize, ()> = FxHashMap::default();
		let mut u = Union { names: Vec::new() };
		let mut inst: Vec<Arc<Instances>> = Vec::new();
		for p in list {
			if seen.insert(Arc::as_ptr(&p.what) as *const u8 as usize, ()).is_none() {
				for (n, d, k) in names(&p.what) {
					if !u.names.iter().any(|x| x.0 == n) {
						u.names.push((n, d, k));
					}
				}
			}
			if let Some((i, _)) = &p.from
				&& !inst.iter().rev().take(8).any(|x| Arc::ptr_eq(x, i))
			{
				inst.push(i.clone());
				for (n, c) in &i.attrs {
					if !u.names.iter().any(|x| x.0 == *n) {
						u.names.push((n.clone(), point, c.kind()));
					}
				}
			}
		}
		u
	}
}
/// All materials used, and for every thing where its slots went.
fn join_materials<T>(list: &[Piece<T>], of: impl Fn(&T) -> &Vec<Id<Material>>) -> (Vec<Id<Material>>, FxHashMap<usize, Vec<i32>>) {
	let mut all: Vec<Id<Material>> = Vec::new();
	let mut map: FxHashMap<usize, Vec<i32>> = FxHashMap::default();
	for p in list {
		map.entry(Arc::as_ptr(&p.what) as *const u8 as usize).or_insert_with(|| {
			let m = of(&p.what);
			// nothing assigned is a slot of its own, unless nothing has anything
			let m = if m.is_empty() { &vec![Id::NONE] } else { m };
			m.iter()
				.map(|x| match all.iter().position(|y| y == x) {
					Some(i) => i as i32,
					None => {
						all.push(*x);
						all.len() as i32 - 1
					}
				})
				.collect()
		});
	}
	if all == [Id::NONE] {
		all.clear();
	}
	(all, map)
}
pub fn join_meshes(list: &[Piece<Shape>]) -> Shape {
	if let [p] = list
		&& p.matrix.is_none()
		&& p.from.as_ref().is_none_or(|(i, _)| i.attrs.is_empty())
	{
		return (*p.what).clone();
	}
	let count = |d: Domain| -> Vec<u32> { list.iter().map(|p| p.what.domain_len(d) as u32).collect() };
	let sizes = [count(Domain::Vertex), count(Domain::Edge), count(Domain::Face), count(Domain::Corner)];
	let start: Vec<Vec<u32>> = sizes.iter().map(|s| offsets(s.iter().copied())).collect();
	let flip: Vec<bool> = list.iter().map(|p| p.matrix.is_some_and(|m| m.determinant() < 0.0)).collect();
	let positions = pieces(&sizes[0], |i, o: &mut [Vec3]| {
		let p = &list[i];
		match p.matrix {
			Some(t) => o.iter_mut().zip(p.what.positions.iter()).for_each(|(o, p)| *o = t.transform_point3(*p)),
			None => o.copy_from_slice(&p.what.positions),
		}
	});
	let edges = pieces(&sizes[1], |i, o: &mut [[u32; 2]]| {
		let k = start[0][i];
		o.iter_mut().zip(list[i].what.edges.iter()).for_each(|(o, e)| *o = [e[0] + k, e[1] + k]);
	});
	let mut off = vec![0u32];
	off.extend(pieces(&sizes[2], |i, o: &mut [u32]| {
		let k = start[3][i];
		o.iter_mut().zip(&list[i].what.face_offsets[1..]).for_each(|(o, e)| *o = e + k);
	}));
	let corner_verts = pieces(&sizes[3], |i, o: &mut [u32]| {
		let k = start[0][i];
		o.iter_mut().zip(list[i].what.corner_verts.iter()).for_each(|(o, e)| *o = e + k);
	});
	let corner_edges = pieces(&sizes[3], |i, o: &mut [u32]| {
		let k = start[1][i];
		o.iter_mut().zip(list[i].what.corner_edges.iter()).for_each(|(o, e)| *o = e + k);
	});
	let mut m = Mesh { positions: positions.into(), edges: edges.into(), face_offsets: off.into(), corner_verts: corner_verts.into(), corner_edges: corner_edges.into(), ..Default::default() };
	let doms = [Domain::Vertex, Domain::Edge, Domain::Face, Domain::Corner];
	let code = |d: Domain| doms.iter().position(|x| *x == d).unwrap() as u8;
	let u = Union::of(list, 0, |s: &Shape| s.attrs.iter().filter(|a| a.0 != attr::MATERIAL && a.0 != attr::NORMAL && !a.0.starts_with(".")).map(|(n, a)| (n.clone(), code(a.domain), col_of(&a.data.zeros_like(0)).kind())).collect());
	for (n, d, k) in u.names {
		let c = join_attr(list, &sizes[d as usize], &n, d, k, &|s: &Shape, n, d| s.attrs.get(n).map(|a| adapt(s, &col_of(&a.data), a.domain, doms[d as usize])));
		let two = list.iter().any(|p| matches!(p.what.attrs.get(&n), Some(a) if matches!(a.data, AttrData::Vec2(_))));
		if let Some(x) = if two { Some(flat2(&c)) } else { data_of(&c) } {
			m.set_attr(&n, doms[d as usize], x);
		}
	}
	let (all, map) = join_materials(list, |s: &Shape| &s.mesh.materials);
	if all.len() > 1 || list.iter().any(|p| p.what.attrs.contains_key(attr::MATERIAL)) {
		let slots = pieces(&sizes[2], |i, o: &mut [i32]| {
			let s = &list[i].what;
			let map = &map[&(Arc::as_ptr(s) as usize)];
			for (f, o) in o.iter_mut().enumerate() {
				let k = s.material_of(f);
				*o = map.get(k).copied().unwrap_or(k as i32);
			}
		});
		m.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(slots.into()));
	}
	m.materials = all;
	if let Some(p) = list.first() {
		m.active_uv = p.what.active_uv.clone();
		m.active_color = p.what.active_color.clone();
		m.name = p.what.name.clone();
	}
	for (i, _) in flip.iter().enumerate().filter(|x| *x.1) {
		flip_range(&mut m, start[2][i] as usize..start[2][i + 1] as usize);
	}
	m.into()
}
/// Turn some faces round; corner attributes follow.
pub fn flip_range(m: &mut Mesh, faces: impl IntoIterator<Item = usize>) {
	let mut order: Vec<u32> = (0..m.corners() as u32).collect();
	let ce = m.corner_edges.to_vec();
	for f in faces {
		let r = m.face_range(f);
		order[r.clone()].reverse();
		// the edge of a corner goes to the next one, which used to be the one before
		let k = r.len();
		let e = m.corner_edges.make_mut();
		for i in 0..k {
			e[r.start + i] = ce[r.start + (2 * k - 2 - i) % k];
		}
	}
	let v = r3d_nodes::field::gather(&m.corner_verts, &order);
	m.corner_verts = v.into();
	for a in m.attrs.values_mut().filter(|a| a.domain == Domain::Corner) {
		a.data = gather_data(&a.data, &order);
	}
}
pub fn join_points(list: &[Piece<Points>]) -> Points {
	let sizes: Vec<u32> = list.iter().map(|p| p.what.len() as u32).collect();
	let positions = pieces(&sizes, |i, o: &mut [Vec3]| {
		let t = list[i].matrix.unwrap_or(Mat4::IDENTITY);
		o.iter_mut().zip(list[i].what.positions.iter()).for_each(|(o, p)| *o = t.transform_point3(*p));
	});
	let u = Union::of(list, 0, |s: &Points| s.attrs.iter().map(|(n, c)| (n.clone(), 0, c.kind())).collect());
	let attrs = u.names.into_iter().map(|(n, d, k)| { let c = join_attr(list, &sizes, &n, d, k, &|s: &Points, n, _| s.attrs.get(n).cloned()); (n, c) }).collect();
	Points { positions: positions.into(), attrs, materials: join_materials(list, |s: &Points| &s.materials).0, ..Default::default() }
}
pub fn join_curves(list: &[Piece<Curves>]) -> Curves {
	if let [p] = list
		&& p.matrix.is_none()
		&& p.from.is_none()
	{
		return (*p.what).clone();
	}
	let sizes: Vec<u32> = list.iter().map(|p| p.what.positions.len() as u32).collect();
	let rows: Vec<u32> = list.iter().map(|p| p.what.curves() as u32).collect();
	let start = offsets(sizes.iter().copied());
	let positions = pieces(&sizes, |i, o: &mut [Vec3]| {
		let t = list[i].matrix.unwrap_or(Mat4::IDENTITY);
		o.iter_mut().zip(list[i].what.positions.iter()).for_each(|(o, p)| *o = t.transform_point3(*p));
	});
	let mut off = vec![0];
	off.extend(pieces(&rows, |i, o: &mut [u32]| o.iter_mut().zip(&list[i].what.offsets[1..]).for_each(|(o, k)| *o = k + start[i])));
	let u = Union::of(list, 1, |s: &Curves| s.point.iter().map(|(n, c)| (n.clone(), 0, c.kind())).chain(s.curve.iter().map(|(n, c)| (n.clone(), 1, c.kind()))).collect());
	let mut out = Curves { positions: positions.into(), offsets: off.into(), ..Default::default() };
	let (all, map) = join_materials(list, |s: &Curves| &s.materials);
	for (n, d, k) in u.names {
		let t = |p: &Piece<Curves>| p.matrix.unwrap_or(Mat4::IDENTITY);
		// a missing setting has a value of its own: a poly spline next to a Bézier one
		let look = |s: &Curves, n: &str, d: u8| -> Option<Col> {
			let at = Geo { curves: Some(Arc::new(s.clone())), ..Default::default() }.at(if d == 0 { On::Point } else { On::Spline });
			if d == 0 && (n == "handle_left" || n == "handle_right") {
				return s.point.get(n).cloned().or(Some(Col::Vec(s.positions.clone())));
			}
			at.stored(n).map(|a| a.col(at.len()))
		};
		let mut c = join_attr(list, if d == 0 { &sizes } else { &rows }, &n, d, k, &look);
		if let (true, Col::Vec(b)) = (n.starts_with("handle_") && d == 0, &c) {
			c = Col::Vec(pieces(&sizes, |i, o: &mut [Vec3]| { let (t, s) = (t(&list[i]), start[i] as usize); o.iter_mut().enumerate().for_each(|(k, o)| *o = t.transform_point3(b[s + k])) }).into());
		}
		if d == 0 { out.point.insert(n, c) } else { out.curve.insert(n, c) };
	}
	if all.len() > 1 || out.curve.contains_key("material_index") {
		let slots = pieces(&rows, |i, o: &mut [i32]| {
			let s = &list[i].what;
			let map = &map[&(Arc::as_ptr(s) as usize)];
			let own = s.curve.get("material_index").map(|c| Arr::Many(c.clone()).typed::<i32>());
			for (f, o) in o.iter_mut().enumerate() {
				let k = own.as_ref().map_or(0, |x| x.at(f));
				*o = map.get(k as usize).copied().unwrap_or(k);
			}
		});
		out.curve.insert("material_index".into(), Col::Int(slots.into()));
	}
	out.materials = all;
	out.base = list.iter().find_map(|p| p.what.base.clone());
	out
}
pub fn join_instances(list: &[Piece<Instances>]) -> Instances {
	let sizes: Vec<u32> = list.iter().map(|p| p.what.len() as u32).collect();
	let mut out = Instances::default();
	let mut known: FxHashMap<usize, Vec<u32>> = FxHashMap::default();
	for p in list {
		known.entry(Arc::as_ptr(&p.what) as usize).or_insert_with(|| {
			p.what
				.what
				.iter()
				.map(|w| match out.what.iter().rev().take(64).position(|x| x.same(w)) {
					Some(i) => (out.what.len() - 1 - i) as u32,
					None => {
						out.what.push(w.clone());
						out.what.len() as u32 - 1
					}
				})
				.collect()
		});
	}
	out.index = pieces(&sizes, |i, o: &mut [u32]| {
		let map = &known[&(Arc::as_ptr(&list[i].what) as usize)];
		o.iter_mut().zip(list[i].what.index.iter()).for_each(|(o, k)| *o = map[*k as usize]);
	})
	.into();
	out.matrix = pieces(&sizes, |i, o: &mut [Mat4]| {
		let t = list[i].matrix.unwrap_or(Mat4::IDENTITY);
		o.iter_mut().zip(list[i].what.matrix.iter()).for_each(|(o, k)| *o = t * *k);
	})
	.into();
	let u = Union::of(list, 0, |s: &Instances| s.attrs.iter().map(|(n, c)| (n.clone(), 0, c.kind())).collect());
	out.attrs = u.names.into_iter().map(|(n, d, k)| { let c = join_attr(list, &sizes, &n, d, k, &|s: &Instances, n, _| s.attrs.get(n).cloned()); (n, c) }).collect();
	out
}
fn plain<T>(l: Vec<Arc<T>>) -> Vec<Piece<T>> {
	l.into_iter().map(|what| Piece { what, matrix: None, from: None }).collect()
}
fn joined<T>(l: Vec<Piece<T>>, f: fn(&[Piece<T>]) -> T) -> Option<Arc<T>> {
	match &l[..] {
		[] => None,
		[p] if p.matrix.is_none() && p.from.is_none() => Some(p.what.clone()),
		l => Some(Arc::new(f(l))),
	}
}
pub fn join(list: &[Geo]) -> Geo {
	macro_rules! part {
		($f:ident, $j:expr) => {
			joined(plain(list.iter().filter_map(|g| g.$f.clone()).collect()), $j)
		};
	}
	let mut v: Vec<Arc<Volume>> = list.iter().filter_map(|g| g.volume.clone()).collect();
	let volume = if v.len() < 2 {
		v.pop()
	} else {
		let mut a = (*v[0]).clone();
		for o in &v[1..] {
			for (n, g) in &o.grids {
				let mut name = n.clone();
				let mut i = 1;
				while a.grids.contains_key(&name) {
					name = format!("{n}.{i:03}");
					i += 1;
				}
				a.grids.insert(name, g.clone());
			}
		}
		Some(Arc::new(a))
	};
	Geo { mesh: part!(mesh, join_meshes), curves: part!(curves, join_curves), points: part!(points, join_points), inst: part!(inst, join_instances), volume, bundle: list.iter().find_map(|g| g.bundle.clone()), name: list.iter().map(|g| &g.name).find(|n| !n.is_empty()).cloned().unwrap_or_default() }
}

/// Turn instances into real geometry. `pick` says how deep to go for each of the top ones (0 = leave it).
pub fn realize(g: &Geo, pick: &dyn Fn(usize) -> u32, look: &dyn Fn(Id<Object>) -> Option<Arc<Geo>>) -> Geo {
	let Some(inst) = &g.inst else { return g.clone() };
	#[derive(Default)]
	struct All {
		mesh: Vec<Piece<Shape>>,
		curves: Vec<Piece<Curves>>,
		points: Vec<Piece<Points>>,
		inst: Vec<Piece<Instances>>,
	}
	fn walk(i: &Arc<Instances>, base: Mat4, pick: &dyn Fn(usize) -> u32, look: &dyn Fn(Id<Object>) -> Option<Arc<Geo>>, all: &mut All) {
		let inner: Vec<Option<Arc<Geo>>> = i
			.what
			.iter()
			.map(|w| match w {
				Source::Geo(g) => Some(g.clone()),
				Source::Object(o) => look(*o),
			})
			.collect();
		let mut keep = Vec::new();
		for k in 0..i.len() {
			let deep = pick(k);
			let Some(x) = inner[i.index[k] as usize].as_ref().filter(|_| deep > 0) else {
				keep.push(k as u32);
				continue;
			};
			let t = base * i.matrix[k];
			let from = Some((i.clone(), k as u32));
			if let Some(m) = &x.mesh {
				all.mesh.push(Piece { what: m.clone(), matrix: Some(t), from: from.clone() });
			}
			if let Some(m) = &x.curves {
				all.curves.push(Piece { what: m.clone(), matrix: Some(t), from: from.clone() });
			}
			if let Some(m) = &x.points {
				all.points.push(Piece { what: m.clone(), matrix: Some(t), from: from.clone() });
			}
			if let Some(m) = &x.inst {
				walk(m, t, &|_| deep - 1, look, all);
			}
		}
		if !keep.is_empty() {
			let rest = if keep.len() == i.len() { i.clone() } else { Arc::new(i.gather(&keep)) };
			all.inst.push(Piece { what: rest, matrix: (base != Mat4::IDENTITY).then_some(base), from: None });
		}
	}
	let mut all = All::default();
	if let Some(m) = &g.mesh {
		all.mesh.push(Piece { what: m.clone(), matrix: None, from: None });
	}
	if let Some(m) = &g.curves {
		all.curves.push(Piece { what: m.clone(), matrix: None, from: None });
	}
	if let Some(m) = &g.points {
		all.points.push(Piece { what: m.clone(), matrix: None, from: None });
	}
	walk(inst, Mat4::IDENTITY, pick, look, &mut all);
	Geo { mesh: joined(all.mesh, join_meshes), curves: joined(all.curves, join_curves), points: joined(all.points, join_points), inst: joined(all.inst, join_instances), volume: g.volume.clone(), bundle: g.bundle.clone(), name: g.name.clone() }
}
pub fn realize_all(g: &Geo, look: &dyn Fn(Id<Object>) -> Option<Arc<Geo>>) -> Geo {
	realize(g, &|_| 16, look)
}
pub fn unit4(v: Vec4) -> Vec4 {
	v.normalize_or_zero()
}
