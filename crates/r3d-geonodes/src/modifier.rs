//! The `nodes` modifier: a node group run on the geometry of an object.
use crate::cols::*;
use crate::geo::*;
use crate::nodes::{geo_of, val_of, zones::Place};
use crate::spline::Curves;
use crate::watch::Watch;
use anyhow::{Result, anyhow, bail};
use glam::Mat4;
use parking_lot::Mutex;
use r3d_core::defs::{Def, PropDef, SocketKind};
use r3d_core::{AttrData, Curve, DataKind, Document, Domain, Hair, Id, Material, Mesh, Modifier, NodeGroup, NodeTree, Object, PropMap, TreeKind, Value, attr};
use r3d_geom::modifier::{Geometry, ModCtx, Placed, Source as Shown};
use r3d_nodes::field::{Host, Kind, Run, Val, Warning, evaluate, val_from};
use rustc_hash::FxHashMap;
use std::any::Any;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};

pub const KIND: &str = "nodes";
/// Setting that holds the node group. All other settings are inputs of the group by name.
pub const GROUP: &str = "group";
/// In front of an output's name: the attribute it is written to.
pub const OUT: &str = "out.";

/// What came of the last run of a modifier.
#[derive(Clone, Debug, Default)]
pub struct Report {
	pub warnings: Vec<Warning>,
	/// seconds per node (`Group/Node`), with everything it had to ask for; empty unless `MEASURE` is on
	pub times: Vec<(String, f64)>,
	pub seconds: f64,
}
/// Take the time of every node.
pub static MEASURE: AtomicBool = AtomicBool::new(false);
type Reports = FxHashMap<(Id<Object>, String), Report>;
static REPORTS: LazyLock<Mutex<Reports>> = LazyLock::new(Default::default);
/// Warnings and times of the last run of a modifier of an object.
pub fn report(o: Id<Object>, modifier: &str) -> Option<Report> {
	REPORTS.lock().get(&(o, modifier.to_string())).cloned()
}

// ---- there and back
fn remap(list: &[Id<Material>], base: &[Id<Material>]) -> Option<(Vec<Id<Material>>, Vec<i32>)> {
	if list.is_empty() || (list.len() >= base.len() && list[..base.len()] == *base) {
		return None;
	}
	let mut out = base.to_vec();
	if out.is_empty() {
		out.push(Id::NONE);
	}
	let map = list
		.iter()
		.enumerate()
		.map(|(i, m)| {
			if *m == Id::NONE {
				return if i < base.len() { i as i32 } else { 0 };
			}
			if base.get(i) == Some(m) {
				return i as i32;
			}
			out.iter().position(|x| x == m).unwrap_or_else(|| {
				out.push(*m);
				out.len() - 1
			}) as i32
		})
		.collect();
	Some((out, map))
}
/// Hand a geometry to the rest of the program. `base` are the materials of the object: its slots win over whatever a mesh
/// says, so they come first and all others behind them.
pub fn to_geometry(g: &Geo, base: &[Id<Material>], curves: bool) -> Geometry {
	fn go(g: &Geo, base: &[Id<Material>], curves: bool, made: &mut FxHashMap<usize, Arc<Geometry>>) -> Geometry {
		let mut o = Geometry::default();
		if let Some(m) = &g.mesh {
			let mut m = m.mesh.clone();
			if let Some((l, map)) = remap(&m.materials, base) {
				let n = m.faces();
				let v = par(n, |i| map.get(m.material_of(i)).copied().unwrap_or(0));
				if v.iter().any(|x| *x != 0) {
					m.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(v.into()));
				} else {
					m.attrs.remove(attr::MATERIAL);
				}
				m.materials = l;
			}
			o.mesh = Some(m);
		}
		if let Some(c) = &g.curves {
			let map = remap(&c.materials, base);
			let c = match map {
				Some((l, map)) => {
					let old = c.of_curve::<i32>("material_index");
					let v = (0..c.curves()).map(|i| map.get(old.at(i).max(0) as usize).copied().unwrap_or(0)).collect::<Vec<_>>();
					Arc::new(c.edit(|c| {
						c.materials = l;
						c.curve.insert("material_index".into(), r3d_nodes::field::Col::Int(v.into()));
					}))
				}
				None => c.clone(),
			};
			if curves {
				o.curves = Some(c.to_data());
			} else {
				o.hair = Some(hair(&c));
			}
		}
		if let Some(p) = &g.points {
			let mut m = Mesh { positions: p.positions.clone(), materials: remap(&p.materials, base).map_or_else(|| p.materials.clone(), |x| x.0), ..Default::default() };
			for (k, c) in &p.attrs {
				if let Some(d) = data_of(c) {
					m.set_attr(k, Domain::Vertex, d);
				}
			}
			if !p.attrs.contains_key("radius") {
				m.set_attr("radius", Domain::Vertex, AttrData::F32(vec![0.05; p.len()].into()));
			}
			o.points = Some(m);
		}
		o.volume = g.volume.as_deref().cloned();
		if let Some(i) = &g.inst {
			let what: Vec<Shown> = i
				.what
				.iter()
				.map(|w| match w {
					Source::Object(o) => Shown::Object(*o),
					Source::Geo(g) => {
						let k = Arc::as_ptr(g) as usize;
						if !made.contains_key(&k) {
							let x = Arc::new(go(g, base, curves, made));
							made.insert(k, x);
						}
						Shown::Geometry(made[&k].clone())
					}
				})
				.collect();
			let id = i.attrs.get(crate::geo::COPY).or_else(|| i.attrs.get("id")).map(|c| r3d_nodes::field::Arr::Many(c.clone()).typed::<i32>());
			o.instances = par(i.len(), |k| Placed { what: what[i.index[k] as usize].clone(), matrix: i.matrix[k], id: id.as_ref().map_or(k as u32, |v| v.at(k) as u32) });
			o.instance_attrs = Arc::new(i.attrs.iter().filter(|(n, _)| *n != "id" && *n != crate::geo::COPY).filter_map(|(n, c)| Some((n.clone(), data_of(c)?))).collect());
		}
		o
	}
	go(g, base, curves, &mut FxHashMap::default())
}
/// Curves as strands, which is how they are drawn unless they belong to a curve object.
fn hair(c: &Curves) -> Hair {
	let e = c.evaluated();
	let f = c.flattened();
	let r = c.point.contains_key("radius").then(|| f.of_point::<f32>("radius"));
	let (mut points, mut offsets, mut radii) = (Vec::with_capacity(e.positions.len()), vec![0u32], Vec::new());
	for i in 0..c.curves() {
		let l = e.range(i);
		points.extend_from_slice(&e.positions[l.clone()]);
		if let Some(r) = &r {
			radii.extend(l.clone().map(|k| r.at(k)));
		}
		if e.cyclic[i] && l.len() > 2 {
			points.push(e.positions[l.start]);
			if let Some(r) = &r {
				radii.push(r.at(l.start));
			}
		}
		offsets.push(points.len() as u32);
	}
	let n = c.curves();
	Hair { points: points.into(), offsets: offsets.into(), radii: radii.into(), roots: vec![glam::Vec2::ZERO; n].into(), materials: c.materials.clone(), tip_radius: 0.005, ..Default::default() }
}
/// `materials`: what the slots of the object really hold.
pub fn from_geometry(g: &Geometry, materials: Option<&[Id<Material>]>) -> Geo {
	let mut made: FxHashMap<usize, u32> = FxHashMap::default();
	let set = |own: &[Id<Material>]| match materials {
		Some(m) => m.iter().copied().chain(own.iter().copied().skip(m.len())).collect(),
		None => own.to_vec(),
	};
	let mut o = Geo::default();
	if let Some(m) = &g.mesh {
		let mut m = m.clone();
		m.materials = set(&m.materials);
		o.mesh = (m.verts() > 0).then(|| Arc::new(m.into()));
	}
	if let Some(c) = &g.curves {
		let mut c = Curves::from(c);
		c.materials = set(&c.materials);
		o.curves = (c.curves() > 0).then(|| Arc::new(c));
	}
	if let Some(h) = &g.hair
		&& o.curves.is_none()
		&& h.offsets.len() > 1
	{
		let mut c = Curves::new(h.points.to_vec(), h.offsets.to_vec());
		let r = if h.radii.len() == h.points.len() {
			h.radii.clone()
		} else {
			// from root to tip
			pieces(&c.sizes(), |_, o: &mut [f32]| {
				let n = (o.len().max(2) - 1) as f32;
				o.iter_mut().enumerate().for_each(|(i, o)| *o = h.root_radius + (h.tip_radius - h.root_radius) * i as f32 / n);
			})
			.into()
		};
		c.point.insert("radius".into(), r3d_nodes::field::Col::Float(r));
		if h.roots.len() == c.curves() {
			c.curve.insert("surface_uv".into(), r3d_nodes::field::Col::Vec(h.roots.iter().map(|u| u.extend(0.0)).collect()));
		}
		c.materials = set(&h.materials);
		o.curves = Some(Arc::new(c));
	}
	if let Some(p) = &g.points {
		let mut x = Points::new(p.positions.clone());
		x.attrs = p.attrs.iter().map(|(k, a)| (k.clone(), col_of(&a.data))).collect();
		x.materials = set(&p.materials);
		o.points = (!x.is_empty()).then(|| Arc::new(x));
	}
	if let Some(v) = &g.volume {
		let mut v = v.clone();
		v.materials = set(&v.materials);
		o.volume = Some(Arc::new(v));
	}
	if !g.instances.is_empty() {
		let mut i = Instances::default();
		let mut index = Vec::with_capacity(g.instances.len());
		for p in &g.instances {
			let k = match &p.what {
				Shown::Object(o) => o.idx as usize ^ usize::MAX,
				Shown::Geometry(g) => Arc::as_ptr(g) as usize,
			};
			index.push(*made.entry(k).or_insert_with(|| {
				i.what.push(match &p.what {
					Shown::Object(o) => Source::Object(*o),
					Shown::Geometry(g) => Source::Geo(Arc::new(from_geometry(g, materials))),
				});
				i.what.len() as u32 - 1
			}));
		}
		i.index = index.into();
		i.matrix = g.instances.iter().map(|p| p.matrix).collect();
		i.attrs.insert("id".into(), r3d_nodes::field::Col::Int(g.instances.iter().map(|p| p.id as i32).collect()));
		o.inst = Some(Arc::new(i));
	}
	o
}
/// What an object wears, slot by slot.
pub fn worn(doc: &Document, o: Id<Object>) -> Vec<Id<Material>> {
	let Some(x) = doc.objects.get(o) else { return Vec::new() };
	let data = match x.data {
		Some(r) if r.kind == DataKind::Mesh => r.id().and_then(|m| doc.meshes.get(m)).map_or(0, |m| m.materials.len()),
		Some(r) if r.kind == DataKind::Curve => r.id().and_then(|m| doc.curves.get(m)).map_or(0, |m| m.materials.len()),
		Some(r) if r.kind == DataKind::Hair => r.id().and_then(|m| doc.hairs.get(m)).map_or(0, |m| m.materials.len()),
		Some(r) if r.kind == DataKind::Volume => r.id().and_then(|m| doc.volumes.get(m)).map_or(0, |m| m.materials.len()),
		_ => 0,
	};
	(0..data.max(x.material_slots.len())).map(|i| doc.material_in(x, i).unwrap_or(Id::NONE)).collect()
}

// ---- running
/// The world around a graph, from the closures a modifier gets.
pub struct World<'a> {
	pub doc: &'a Document,
	pub object: Id<Object>,
	pub time: f64,
	pub render: bool,
	pub matrix: &'a dyn Fn(Id<Object>) -> Mat4,
	pub geometry: &'a dyn Fn(Id<Object>) -> Option<Arc<Geometry>>,
	pub place: Place,
	made: RefCell<FxHashMap<Id<Object>, Option<Val>>>,
}
impl<'a> World<'a> {
	pub fn new(doc: &'a Document, object: Id<Object>, time: f64, render: bool, matrix: &'a dyn Fn(Id<Object>) -> Mat4, geometry: &'a dyn Fn(Id<Object>) -> Option<Arc<Geometry>>) -> Self {
		World { doc, object, time, render, matrix, geometry, place: Place::default(), made: RefCell::default() }
	}
}
impl Host for World<'_> {
	fn object(&self) -> Id<Object> {
		self.object
	}
	fn time(&self) -> f64 {
		self.time
	}
	fn render(&self) -> bool {
		self.render
	}
	fn world(&self, o: Id<Object>) -> Mat4 {
		(self.matrix)(o)
	}
	fn geometry(&self, o: Id<Object>) -> Option<Val> {
		if let Some(v) = self.made.borrow().get(&o) {
			return v.clone();
		}
		let v = (self.geometry)(o).map(|g| val_of(from_geometry(&g, Some(&worn(self.doc, o)))));
		self.made.borrow_mut().insert(o, v.clone());
		v
	}
	fn any(&self) -> &dyn Any {
		&self.place
	}
}
/// A setting as an input: a value, or `{"attribute": name}`.
fn argument(v: &Value, k: SocketKind) -> Val {
	if let Value::Map(m) = v
		&& let Some(name) = m.get("attribute").and_then(|n| n.as_str())
		&& let Some(k) = Kind::of(k)
	{
		return crate::nodes::attribute(k, name).into();
	}
	val_from(v, k)
}
pub struct Outcome {
	pub geo: Geo,
	pub values: Vec<(String, Val)>,
	pub warnings: Vec<Warning>,
	pub times: Vec<(String, f64)>,
	/// geometry a viewer shows in place of the result
	pub shown: Option<Geo>,
}
/// Run a tree on a geometry. `params` are the inputs by name and the attributes for outputs.
pub fn run(doc: &Document, tree: &NodeTree, base: &Geo, params: &PropMap, host: &dyn Host) -> Result<Outcome> {
	if tree.kind != TreeKind::Geometry {
		bail!("this node group is not made for geometry");
	}
	let mut args: FxHashMap<String, Val> = FxHashMap::default();
	let mut first = true;
	for i in tree.interface.iter().filter(|i| !i.output) {
		let k = SocketKind::from_name(&i.kind).unwrap_or_default();
		if k == SocketKind::Geometry {
			args.insert(i.name.clone(), if std::mem::take(&mut first) { val_of(base.clone()) } else { Val::None });
		} else if let Some(v) = params.get(&i.name).filter(|v| **v != Value::None) {
			args.insert(i.name.clone(), argument(v, k));
		}
	}
	let mut r = Run::new(doc, tree, args, host);
	r.times = MEASURE.load(Ordering::Relaxed).then(Default::default);
	let values = r.results()?;
	let Some(at) = values.iter().position(|v| tree.interface.iter().any(|i| i.output && i.name == v.0 && i.kind == "geometry")) else { bail!("the group has no output for a geometry") };
	let mut g = geo_of(&values[at].1).unwrap_or_default();
	for (name, v) in &values {
		let (Some(to), Val::Field(f)) = (params.get(&format!("{OUT}{name}")), v) else { continue };
		let (to, dom) = match to {
			Value::Str(s) => (s.clone(), Dom::Point),
			Value::Map(m) => (m.get("attribute").and_then(|a| a.as_str()).unwrap_or_default().to_string(), Dom::parse(m.get("domain").and_then(|a| a.as_str()).unwrap_or("point"))),
			_ => continue,
		};
		if to.is_empty() {
			continue;
		}
		for p in g.places(dom) {
			let c = evaluate(&p, &[f]).pop().unwrap().col(r3d_nodes::field::Space::len(&p));
			g = g.store(p.on, &to, c);
		}
	}
	let mut times: Vec<(String, f64)> = r.times.take().map(|t| t.into_iter().collect()).unwrap_or_default();
	times.sort_by(|a, b| b.1.total_cmp(&a.1));
	Ok(Outcome { geo: g.strip(&|k| k.starts_with('@')), values, warnings: std::mem::take(&mut r.warnings), times, shown: r.shown.take().and_then(|v| geo_of(&v)) })
}

fn modify(c: &ModCtx, g: Geometry) -> Result<Geometry> {
	let Some(id) = c.params.get(GROUP).and_then(|v| v.as_ref()).and_then(|r| r.id::<NodeGroup>()) else { return Ok(g) };
	let group = c.doc.node_groups.get(id).ok_or_else(|| anyhow!("the node group is gone"))?;
	let object = c.doc.objects.get(c.object);
	let me = object.and_then(|o| o.modifiers.iter().position(|m| m.kind == KIND && m.params == *c.params).map(|i| (i, &o.modifiers[i])));
	let mut w = World::new(c.doc, c.object, c.time, c.render, c.world, c.geometry);
	if let (Some((i, m)), Some(o)) = (me, object) {
		// a simulation starts anew when anything in front of it is edited, but not when it is animated
		let mut s = Watch::new(c.doc, true);
		for m in &o.modifiers[..=i] {
			std::hash::Hash::hash(&m.kind, &mut s.sum);
			for (k, v) in &m.params {
				std::hash::Hash::hash(k, &mut s.sum);
				if o.anim.is_empty() || matches!(v, Value::Ref(_) | Value::Str(_)) {
					s.value(v);
				}
			}
		}
		if let Some(m) = o.data_id::<Mesh>().and_then(|m| c.doc.meshes.get(m)) {
			std::hash::Hash::hash(&(m.positions.key(), m.corner_verts.key()), &mut s.sum);
		}
		w.place = Place { slot: hash(&m.name), sign: s.done() };
	}
	let slots = worn(c.doc, c.object);
	let start = std::time::Instant::now();
	let r = run(c.doc, &group.nodes, &from_geometry(&g, Some(&slots)), c.params, &w)?;
	if let Some((_, m)) = me {
		let mut l = REPORTS.lock();
		if l.len() > 10_000 {
			l.clear();
		}
		l.insert((c.object, m.name.clone()), Report { warnings: r.warnings, times: r.times, seconds: start.elapsed().as_secs_f64() });
	}
	let curves = object.and_then(|o| o.data).is_some_and(|d| d.kind == DataKind::Curve);
	Ok(to_geometry(r.shown.as_ref().unwrap_or(&r.geo), &slots, curves))
}
/// Everything a modifier reads beside its settings, for the cache of the evaluator.
fn watch(doc: &Document, m: &Modifier) -> (u64, bool) {
	let mut w = Watch::new(doc, false);
	m.params.values().for_each(|v| w.value(v));
	(w.done(), w.time)
}

pub(crate) fn init() {
	r3d_geom::modifier::register(
		Def::new(KIND, "Geometry Nodes", "nodes").desc("A node group; its inputs are settings of the modifier").props([PropDef::reference(GROUP, DataKind::NodeGroup)]),
		modify,
	);
	r3d_eval::register_watch(KIND, watch);
}

/// The curve a geometry shows, for objects that become curves.
pub fn curve_of(g: &Geo) -> Option<Curve> {
	g.curves.as_ref().map(|c| c.to_data())
}
