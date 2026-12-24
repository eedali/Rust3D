//! The nodes themselves, by family.
mod attributes;
mod curves;
mod curves_make;
mod extra;
mod geometry;
mod grids;
mod input;
mod instances;
mod mesh_make;
mod mesh_ops;
mod mesh_edit;
mod paths;
mod points;
pub(crate) mod reshape;
mod sample;
mod text;
mod things;
mod topology;
mod utility;
mod volume;
pub mod zones;

pub use extra::{Loader, load, register_loader, spectrum, svd, table};
pub use grids::{Cells, Vox, field_of, grid_field};
pub use mesh_edit::{Extrude, extrude};
pub use points::{poisson, scatter};
pub use things::{Bundle, List, Things, list_field};
pub use volume::{DENSITY, DISTANCE, Probe, distance_to, grid, surface, volume_of};

use crate::cols::*;
use crate::geo::*;
use anyhow::{Result, anyhow};
use r3d_core::defs::{self, Def, DefKind, PropDef, SocketDef, SocketKind};
use r3d_core::{Document, Id, Node, NodeTree, Object, TreeKind};
use r3d_nodes::field::{Arr, Cell, Emit, Field, Host, Kind, Run, Val, eval, evaluate};
use r3d_nodes::graph::{self, Sockets};
use std::sync::Arc;

use SocketDef as S;
use SocketKind as K;

pub(crate) fn init() {
	input::init();
	geometry::init();
	sample::init();
	instances::init();
	mesh_make::init();
	mesh_ops::init();
	mesh_edit::init();
	paths::init();
	topology::init();
	curves_make::init();
	curves::init();
	points::init();
	volume::init();
	attributes::init();
	utility::init();
	text::init();
	things::init();
	extra::init();
	grids::init();
	zones::init();
}

fn node(id: &str, label: &str, category: &str) -> Def {
	Def::new(id, label, category)
}
fn reg(d: Def, f: Emit) {
	r3d_nodes::field::register(&d.id, f);
	// sockets without a kind take the one chosen in `data_type`
	if d.inputs.iter().chain(&d.outputs).any(|s| s.kind == K::Any) && d.prop("data_type").is_some() && !graph::is_dynamic(&d.id) {
		graph::register_dynamic(&d.id, typed_sockets);
	}
	let mut trees = if d.category == "utility" || d.category == "rotation" || d.category == "matrix" || d.id == "scene_time" { vec![TreeKind::Geometry, TreeKind::Compositor] } else { vec![TreeKind::Geometry] };
	if r3d_nodes::shader::works(&d.id) {
		trees.push(TreeKind::Shader);
	}
	defs::register(DefKind::Node, d.trees(&trees));
}
fn typed_sockets(_: &Document, _: &NodeTree, n: &Node) -> Sockets {
	let Some(d) = defs::def(DefKind::Node, &n.kind) else { return Sockets::default() };
	let k = data_type(&d, n);
	let fix = |l: &[SocketDef]| {
		l.iter()
			.map(|s| {
				if s.kind != K::Any {
					return s.clone();
				}
				let mut s = SocketDef { kind: k, ..s.clone() };
				if s.default == r3d_core::Value::None && !s.implicit {
					s.default = graph::start_value(k);
				}
				s
			})
			.collect()
	};
	Sockets { inputs: fix(&d.inputs), outputs: fix(&d.outputs) }
}
fn data_type(d: &Def, n: &Node) -> K {
	d.get(&n.params, "data_type").as_str().map(|s| if s == "vector2" { "vector" } else { s }).and_then(K::from_name).unwrap_or_default()
}
/// The choice of a kind of value.
fn types() -> PropDef {
	PropDef::choice("data_type", &["float", "int", "bool", "vector", "color", "rotation", "matrix"])
}
/// Everything that can travel, for switches.
fn all_types() -> PropDef {
	PropDef::choice("data_type", &["float", "int", "bool", "vector", "color", "rotation", "matrix", "string", "menu", "geometry", "object", "collection", "material", "image", "font", "sound", "bundle", "closure"])
}
/// For the nodes that material trees have, too.
fn with_shader(mut p: PropDef) -> PropDef {
	p.options.push(("shader".into(), "Shader".into()));
	p
}
fn domains(first: &str, without: &[&str]) -> PropDef {
	let mut l: Vec<&str> = vec![first];
	l.extend(Dom::NAMES.iter().filter(|x| **x != first && !without.contains(x)));
	PropDef::choice("domain", &l)
}
fn any(name: &str) -> S {
	S::new(name, K::Any, r3d_core::Value::None)
}
fn geo_in(name: &str) -> S {
	S::plain(name, K::Geometry)
}
fn selection() -> S {
	S::bool("Selection", true).desc("Which elements; all by default")
}
fn float(name: &str) -> S {
	S::float(name, 0.0)
}
fn vector(name: &str) -> S {
	S::vector(name, [0.0; 3])
}
/// A field that has a meaning of its own when nothing is plugged in.
fn implied(name: &str, k: K) -> S {
	S::plain(name, k)
}
fn turn(name: &str) -> S {
	S::new(name, K::Rotation, [0.0f32; 3])
}

/// Type chosen for a node.
fn kind_of(r: &mut Run, n: &Node) -> Kind {
	Kind::parse(&r.ps(n, "data_type"))
}
fn dom(r: &mut Run, n: &Node) -> Dom {
	Dom::parse(&r.ps(n, "domain"))
}
pub fn geo_of(v: &Val) -> Option<Geo> {
	if let Val::Ext(x) = v { x.downcast_ref::<Geo>().cloned() } else { None }
}
pub fn val_of(g: Geo) -> Val {
	Val::Ext(Arc::new(g))
}
fn geo(r: &mut Run, n: &Node, s: &str) -> Result<Geo> {
	Ok(geo_of(&r.input(n, s)?).unwrap_or_default())
}
fn put(r: &mut Run, n: &Node, s: &str, g: impl Into<Geo>) {
	r.out(n, s, val_of(g.into()));
}
fn sel(r: &mut Run, n: &Node) -> Result<Field> {
	r.field(n, "Selection", Kind::Bool)
}
/// Finished geometry of other objects.
pub fn look(h: &dyn Host) -> impl Fn(Id<Object>) -> Option<Arc<Geo>> + '_ {
	|o| {
		let Val::Ext(x) = h.geometry(o)? else { return None };
		x.downcast::<Geo>().ok()
	}
}
/// Name of an attribute that only this node knows; gone at the end of the modifier.
fn secret(r: &Run, n: &Node, s: &str) -> String {
	format!("@{:x}.{}.{s}", r.path(), n.id)
}
/// An attribute as a field, whatever it was stored as.
pub fn attribute(kind: Kind, name: &str) -> Field {
	let name = name.to_string();
	Field::fetch(kind, format!("attr {name}"), move |at| match at.named(&name) {
		Some(a) if kind == Kind::Mat && a.kind() != Kind::Mat && a.kind() != Kind::Rot => Arr::One(Cell::Mat(glam::Mat4::ZERO)),
		Some(a) => as_kind(a, kind),
		None => Arr::One(Cell::zero(kind)),
	})
}
/// A field that asks the geometry it is evaluated on.
fn asks(kind: Kind, key: impl Into<String>, f: impl Fn(&At) -> Option<Arr> + Send + Sync + 'static) -> Field {
	Field::fetch(kind, key, move |s| s.any().downcast_ref::<At>().and_then(&f).unwrap_or(Arr::One(Cell::zero(kind))))
}
/// A field of the vertices, edges, faces or corners of the mesh it is evaluated on; other places get averages.
fn of_mesh(kind: Kind, key: impl Into<String>, on: r3d_core::Domain, f: impl Fn(&Shape) -> Arr + Send + Sync + 'static) -> Field {
	asks(kind, key, move |at| {
		let (m, d) = at.mesh()?;
		Some(match f(m) {
			Arr::Many(c) => Arr::Many(adapt(m, &c, on, d)),
			a => a,
		})
	})
}
/// The elements of a kind that belong to the same part of the geometry, if it has any of that kind.
fn beside(at: &At, d: Dom) -> Option<At> {
	let on = match (at.on, d) {
		(On::Mesh(_), Dom::Point) => On::Mesh(r3d_core::Domain::Vertex),
		(On::Mesh(_), Dom::Edge) => On::Mesh(r3d_core::Domain::Edge),
		(On::Mesh(_), Dom::Face) => On::Mesh(r3d_core::Domain::Face),
		(On::Mesh(_), Dom::Corner) => On::Mesh(r3d_core::Domain::Corner),
		(On::Point | On::Spline, Dom::Curve) => On::Spline,
		(On::Point | On::Spline, Dom::Point) => On::Point,
		(On::Cloud, Dom::Point) | (On::Instance, Dom::Instance) => at.on,
		_ => return None,
	};
	Some(At { geo: at.geo.clone(), on })
}
/// Something worked out over all elements of one kind at once, brought back to where it is asked.
fn over(kind: Kind, d: Dom, fields: Vec<Field>, f: impl Fn(&At, Vec<Arr>) -> Arr + Send + Sync + 'static) -> Field {
	asks(kind, "", move |at| {
		let there = beside(at, d)?;
		let v = evaluate(&there, &fields.iter().collect::<Vec<_>>());
		Some(match f(&there, v) {
			Arr::Many(c) if there.on != at.on => Arr::Many(there.adapt(&c, at.on)),
			v => v,
		})
	})
}
/// Values of a field on one kind of elements, brought back to where they are asked.
fn field_on(d: Dom, f: Field) -> Field {
	over(f.kind(), d, vec![f], |_, mut v| v.pop().unwrap())
}
/// Values on a place, all the same length.
fn vals<T: r3d_nodes::field::Elem>(at: &At, f: &Field) -> r3d_core::Buf<T> {
	eval::<T>(at, f).buf(r3d_nodes::field::Space::len(at))
}
/// The mesh of the geometry at a socket and of everything its instances show, one after another.
fn each_mesh(r: &mut Run, n: &Node, s: &str, f: impl FnMut(&mut Run, &Geo, &Arc<Shape>) -> Result<Geo>) -> Result<Geo> {
	meshes(r, n, s, Geo::clone, f)
}
/// The same for nodes that make something else of a mesh: what was no mesh is not in the result.
fn out_of_mesh(r: &mut Run, n: &Node, s: &str, mut f: impl FnMut(&mut Run, &Geo, &Arc<Shape>) -> Result<Geo>) -> Result<Geo> {
	let bare = |g: &Geo| Geo { inst: g.inst.clone(), ..Default::default() };
	meshes(r, n, s, bare, |r, g, m| Ok(Geo { inst: g.inst.clone(), ..f(r, g, m)? }))
}
fn meshes(r: &mut Run, n: &Node, s: &str, rest: impl Fn(&Geo) -> Geo, mut f: impl FnMut(&mut Run, &Geo, &Arc<Shape>) -> Result<Geo>) -> Result<Geo> {
	let g = geo(r, n, s)?;
	let mut fail = None;
	let mut any = false;
	let out = g.deep(&mut |g| match &g.mesh {
		Some(m) if fail.is_none() => {
			any = true;
			f(r, g, m).unwrap_or_else(|e| {
				fail = Some(e);
				g.clone()
			})
		}
		_ => rest(g),
	});
	if !any && !g.is_empty() {
		r.warn(n, "there is no mesh in this geometry");
	}
	match fail {
		Some(e) => Err(e),
		None => Ok(out),
	}
}
/// Leave out what a node does not make, in instances too.
fn only(g: &Geo, f: impl Fn(&Geo) -> Geo) -> Geo {
	g.deep(&mut |g| Geo { inst: g.inst.clone(), ..f(g) })
}
fn each_curves(r: &mut Run, n: &Node, s: &str, mut f: impl FnMut(&mut Run, &Geo, &Arc<crate::spline::Curves>) -> Result<Geo>) -> Result<Geo> {
	let g = geo(r, n, s)?;
	let mut fail = None;
	let mut any = false;
	let out = g.deep(&mut |g| match &g.curves {
		Some(m) if fail.is_none() => {
			any = true;
			f(r, g, m).unwrap_or_else(|e| {
				fail = Some(e);
				g.clone()
			})
		}
		_ => g.clone(),
	});
	if !any && !g.is_empty() {
		r.warn(n, "there are no curves in this geometry");
	}
	match fail {
		Some(e) => Err(e),
		None => Ok(out),
	}
}
/// Too much is refused, so that a slip of the mouse does not take the program down.
fn limit(n: f64, max: f64, what: &str) -> Result<usize> {
	if n > max {
		return Err(anyhow!("{:.0} {what} are too many (at most {max:.0})", n));
	}
	Ok(n.max(0.0) as usize)
}
