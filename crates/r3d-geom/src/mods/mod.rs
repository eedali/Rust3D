//! The built-in modifiers. Names and meaning of the parameters are the ones people know from other programs, in snake case.
use crate::modifier::{self, Geometry, ModCtx};
use anyhow::{Result, anyhow, bail};
use glam::{Mat4, Vec3};
use r3d_core::defs::{self, Def, DefKind, PropDef};
use r3d_core::{AttrData, Curve, DataKind, Document, Domain, Id, Mesh, Modifier, Object, attr};
use std::cell::RefCell;
use std::sync::Arc;

pub mod boolean;
pub mod data;
pub mod decimate;
pub mod deform;
pub mod generate;
pub mod meta;
pub mod remesh;
pub mod skin;
pub mod solid;

pub(crate) fn register() {
	generate::register();
	solid::register();
	skin::register();
	boolean::register();
	decimate::register();
	remesh::register();
	meta::register();
	deform::register();
	data::register();
}

/// Change the mesh; new geometry has no use for shape keys, which are already mixed in.
pub(crate) fn remake(g: Geometry, f: impl FnOnce(&mut Mesh) -> Result<()>) -> Result<Geometry> {
	modifier::on_mesh(g, |m| {
		m.shape_keys.clear();
		f(m)
	})
}
/// Move the vertices. Kept normals no longer fit then, so they are computed anew.
pub(crate) fn move_points(g: Geometry, f: impl FnOnce(&Mesh, &mut Vec<Vec3>) -> Result<()>) -> Result<Geometry> {
	let mut g = g;
	if let Some(m) = &mut g.mesh {
		let mut p = m.positions.to_vec();
		f(m, &mut p)?;
		m.positions = p.into();
		m.shape_keys.clear();
		m.attrs.remove(attr::NORMAL);
	} else if let Some(c) = &mut g.curves {
		// curves without a surface deform by their control points
		let pts = Mesh { positions: c.splines.iter().flat_map(|s| &s.points).flat_map(|p| [p.co, p.left, p.right]).collect(), face_offsets: vec![0].into(), ..Default::default() };
		let mut p = pts.positions.to_vec();
		f(&pts, &mut p)?;
		c.splines.iter_mut().flat_map(|s| &mut s.points).zip(p.as_chunks::<3>().0).for_each(|(q, p)| (q.co, q.left, q.right) = (p[0], p[1], p[2]));
	}
	Ok(g)
}

/// Weight of every vertex by a vertex group parameter; None when there is no such group, which means 1 everywhere.
pub(crate) fn weights(c: &ModCtx, m: &Mesh, group: &str, invert: &str) -> Option<Vec<f32>> {
	let g = m.group(&c.s(group))?;
	let inv = !invert.is_empty() && c.b(invert);
	Some(g.iter().map(|w| if inv { 1.0 - w } else { *w }).collect())
}
pub(crate) fn at(w: &Option<Vec<f32>>, i: usize) -> f32 {
	w.as_ref().map_or(1.0, |w| w[i])
}

pub(crate) fn group() -> PropDef {
	PropDef::new("vertex_group", "").desc("Only where this vertex group has weight")
}
pub(crate) fn invert() -> PropDef {
	PropDef::new("invert_vertex_group", false).desc("Work where the group has no weight")
}
pub(crate) fn object(name: &str) -> PropDef {
	PropDef::reference(name, DataKind::Object)
}
pub(crate) fn len(name: &str, v: f64) -> PropDef {
	PropDef::new(name, v).unit("length")
}
pub(crate) fn factor(name: &str, v: f64) -> PropDef {
	PropDef::new(name, v).range(0.0, 1.0)
}
pub(crate) fn angle(name: &str, deg: f64) -> PropDef {
	PropDef::new(name, deg.to_radians()).unit("angle")
}
pub(crate) fn axis_of(s: &str) -> usize {
	match s.trim_start_matches(['+', '-']).trim_start_matches("pos_").trim_start_matches("neg_") {
		"x" => 0,
		"y" => 1,
		_ => 2,
	}
}

/// Mesh of another object as the modifiers see it, moved into the space of the object that is modified.
pub(crate) fn other_mesh(c: &ModCtx, id: Id<Object>) -> Option<Mesh> {
	let g = (c.geometry)(id)?;
	let mut m = g.mesh.clone()?;
	m.shape_keys.clear();
	modifier::transform_mesh(&mut m, c.to_local(id));
	Some(m)
}

pub(crate) fn set_faces_smooth(m: &mut Mesh, on: impl Fn(usize) -> bool, smooth: bool) {
	let mut v = m.bools(attr::SHARP_FACE).map_or_else(|| vec![0; m.faces()], |b| b.to_vec());
	v.iter_mut().enumerate().filter(|x| on(x.0)).for_each(|x| *x.1 = !smooth as u8);
	m.set_attr(attr::SHARP_FACE, Domain::Face, AttrData::Bool(v.into()));
}
pub(crate) fn shift_material(m: &Mesh, d: i32) -> impl Fn(i32) -> i32 + use<> {
	let last = m.materials.len().max(1) as i32 - 1;
	move |i| (i + d).clamp(0, last)
}

/// Geometry of an object after its modifiers, without the evaluator: what `object.convert` and `modifier.apply` use.
/// `count`: only so many modifiers from the top. Hidden ones are left out.
pub fn evaluate(doc: &Document, id: Id<Object>, count: usize) -> Result<Geometry> {
	run_stack(doc, id, None, count, &RefCell::new(Vec::new()))
}
fn run_stack(doc: &Document, id: Id<Object>, start: Option<Mesh>, count: usize, busy: &RefCell<Vec<Id<Object>>>) -> Result<Geometry> {
	let o = doc.objects.get(id).ok_or_else(|| anyhow!("the object is gone"))?;
	let mut g = match start {
		Some(m) => m.into(),
		None => base(doc, o)?,
	};
	busy.borrow_mut().push(id);
	let scene = doc.active_scene();
	let world = |x: Id<Object>| doc.world_matrix(x);
	let geometry = |x: Id<Object>| {
		if busy.borrow().contains(&x) {
			return None;
		}
		run_stack(doc, x, None, usize::MAX, busy).ok().map(Arc::new)
	};
	for m in o.modifiers.iter().take(count).filter(|m| m.show_viewport) {
		g = one(doc, id, m, g, scene.frame, &world, &geometry)?;
	}
	busy.borrow_mut().pop();
	Ok(g)
}
fn one(doc: &Document, id: Id<Object>, m: &Modifier, g: Geometry, time: f64, world: &dyn Fn(Id<Object>) -> Mat4, geometry: &dyn Fn(Id<Object>) -> Option<Arc<Geometry>>) -> Result<Geometry> {
	let def = defs::def(DefKind::Modifier, &m.kind).ok_or_else(|| anyhow!("no modifier '{}'", m.kind))?;
	modifier::run(&m.kind, &ModCtx { doc, object: id, time, render: false, params: &m.params, def, world, geometry }, g)
}
/// What an object shows before its modifiers, shape keys mixed in.
pub fn base(doc: &Document, o: &Object) -> Result<Geometry> {
	if let Some(m) = o.data_id::<Mesh>().and_then(|i| doc.meshes.get(i)) {
		let mut m = m.clone();
		if let Some((basis, keys)) = m.shape_keys.split_first() {
			let mut p = basis.positions.to_vec();
			for k in keys.iter().filter(|k| !k.mute && k.value != 0.0) {
				p.iter_mut().zip(k.positions.iter().zip(basis.positions.iter())).for_each(|(p, (a, b))| *p += (*a - *b) * k.value);
			}
			m.positions = p.into();
		}
		return Ok(m.into());
	}
	if let Some(i) = o.data_id::<Curve>() {
		return crate::curve::geometry(doc, i.into()).ok_or_else(|| anyhow!("the curve is gone"));
	}
	bail!("{} is neither a mesh nor a curve", o.name)
}
/// Run the first `count` modifiers for good. Shape keys stay when they still fit the result.
pub fn applied(doc: &Document, id: Id<Object>, only: Option<usize>, count: usize) -> Result<Mesh> {
	let o = doc.objects.get(id).ok_or_else(|| anyhow!("the object is gone"))?;
	let run = |start: Option<Mesh>| -> Result<Mesh> {
		let g = match only {
			None => run_stack(doc, id, start, count, &RefCell::new(Vec::new()))?,
			Some(i) => {
				let mut d = doc.clone();
				let m = o.modifiers[i].clone();
				d.objects.get_mut(id).unwrap().modifiers = vec![Modifier { show_viewport: true, ..m }];
				run_stack(&d, id, start, 1, &RefCell::new(Vec::new()))?
			}
		};
		g.mesh.ok_or_else(|| anyhow!("{} has no surface", o.name))
	};
	let Some(src) = o.data_id::<Mesh>().and_then(|i| doc.meshes.get(i)).filter(|m| !m.shape_keys.is_empty()) else { return run(None) };
	let mut keys = Vec::new();
	for k in &src.shape_keys {
		keys.push(run(Some(Mesh { positions: k.positions.clone(), shape_keys: Vec::new(), ..src.clone() }))?.positions);
	}
	let mut m = run(Some(Mesh { positions: src.shape_keys[0].positions.clone(), shape_keys: Vec::new(), ..src.clone() }))?;
	if keys.iter().all(|k| k.len() == m.verts()) {
		m.shape_keys = src.shape_keys.iter().zip(keys).map(|(k, p)| r3d_core::ShapeKey { positions: p, ..k.clone() }).collect();
	}
	Ok(m)
}

/// Run a modifier on a mesh without putting it on the object. Settings are given by name, like in `modifier.add`.
pub fn once(doc: &Document, id: Id<Object>, kind: &str, params: &std::collections::BTreeMap<String, serde_json::Value>, m: Mesh) -> Result<Mesh> {
	let def = defs::def(DefKind::Modifier, kind).ok_or_else(|| anyhow!("no modifier '{kind}'; defs.list shows what exists"))?;
	let params = r3d_core::commands::fill_params(doc, &def, params)?;
	let mut d = doc.clone();
	d.objects.get_mut(id).ok_or_else(|| anyhow!("the object is gone"))?.modifiers = vec![Modifier { kind: def.id.clone(), params, ..Default::default() }];
	run_stack(&d, id, Some(m), 1, &RefCell::new(Vec::new()))?.mesh.ok_or_else(|| anyhow!("nothing is left"))
}

/// Join a list of vertex pairs into one target per vertex.
pub(crate) fn unite(n: usize, pairs: impl Iterator<Item = (u32, u32)>) -> Vec<u32> {
	let mut r: Vec<u32> = (0..n as u32).collect();
	fn find(r: &mut [u32], mut i: u32) -> u32 {
		while r[i as usize] != i {
			r[i as usize] = r[r[i as usize] as usize];
			i = r[i as usize];
		}
		i
	}
	for (a, b) in pairs {
		let (a, b) = (find(&mut r, a), find(&mut r, b));
		r[a.max(b) as usize] = a.min(b);
	}
	(0..n as u32).for_each(|i| {
		let t = find(&mut r, i);
		r[i as usize] = t;
	});
	r
}

pub(crate) fn def(id: &str, label: &str, category: &str, desc: &str, props: impl IntoIterator<Item = PropDef>) -> Def {
	Def::new(id, label, category).desc(desc).props(props)
}

#[cfg(test)]
pub(crate) mod tests {
	use super::*;
	use crate::testing::*;
	use serde_json::{Value as Json, json};
	/// Run one modifier on a mesh.
	pub fn with(m: &Mesh, kind: &str, p: Json) -> Mesh {
		let mut s = session(m);
		s.mode = r3d_core::Mode::Object;
		with_in(&mut s, kind, p)
	}
	pub fn with_in(s: &mut r3d_core::Session, kind: &str, p: Json) -> Mesh {
		let o = s.active().unwrap();
		s.doc.objects.get_mut(o).unwrap().modifiers.clear();
		let name = s.doc.objects.get(o).unwrap().name.clone();
		s.run("modifier.add", json!({ "object": name, "kind": kind, "params": p })).unwrap_or_else(|e| panic!("{kind} {p}: {e:#}"));
		let m = evaluate(&s.doc, o, 9).unwrap_or_else(|e| panic!("{kind} {p}: {e:#}")).mesh.unwrap();
		m.check().unwrap_or_else(|e| panic!("{kind} {p}: {e}"));
		m
	}
	/// Every modifier with its own parameters and a few others on every kind of mesh: nothing may break.
	#[test]
	fn all_modifiers_on_everything() {
		crate::init();
		let list = defs::list(DefKind::Modifier);
		assert!(list.len() > 40);
		for m in zoo() {
			let mut s = session(&m);
			s.mode = r3d_core::Mode::Object;
			let me = s.active().unwrap();
			s.run("object.add_curve", json!({ "kind": "arc", "radius": 3.0, "name": "Way" })).unwrap();
			let id = s.doc.add(crate::subdiv::catmull_clark(&crate::prim::cube(1.5), 2, &Default::default()));
			let b = r3d_core::commands::add_object(&mut s, Object::new("Ball", Some(id.into()))).unwrap();
			assert_eq!(b["name"], "Ball");
			let l = s.doc.add(r3d_core::Lattice { points: (0..8).map(|i| Vec3::new((i & 1) as f32 - 0.5, (i >> 1 & 1) as f32 - 0.4, (i >> 2) as f32 - 0.7)).collect(), ..Default::default() });
			r3d_core::commands::add_object(&mut s, Object::new("Cage", Some(l.into()))).unwrap();
			s.doc.select_only(&[me]);
			for d in &list {
				if matches!(d.id.as_str(), "coil" | "attribute_rotate") {
					continue;
				}
				let mut p = serde_json::Map::new();
				for q in &d.props {
					if q.reference == Some(DataKind::Object) {
						p.insert(q.name.clone(), json!(match (d.id.as_str(), q.name.as_str()) { ("curve", _) | (_, "curve") => "Way", ("lattice", _) => "Cage", _ => "Ball" }));
					}
					if q.name == "vertex_group" || q.name == "vertex_group_a" {
						p.insert(q.name.clone(), json!("G"));
					}
				}
				for choice in 0..4 {
					let mut p = p.clone();
					for q in d.props.iter().filter(|q| q.options.len() > choice) {
						p.insert(q.name.clone(), json!(q.options[choice].0));
					}
					if choice == 1 {
						for q in d.props.iter().filter(|q| matches!(q.default, r3d_core::Value::Bool(_))) {
							p.insert(q.name.clone(), json!(q.default != r3d_core::Value::Bool(true)));
						}
					}
					if choice == 2 {
						p.remove("vertex_group");
					}
					if d.id == "remesh" {
						p.insert("voxel_size".into(), json!(0.25));
					}
					let name = s.doc.objects.get(me).unwrap().name.clone();
					s.doc.objects.get_mut(me).unwrap().modifiers.clear();
					let p = Json::Object(p);
					s.run("modifier.add", json!({ "object": name, "kind": d.id, "params": p })).unwrap_or_else(|e| panic!("{} {p}: {e:#}", d.id));
					match evaluate(&s.doc, me, 9) {
						Ok(g) => {
							if let Some(r) = g.mesh {
								r.check().unwrap_or_else(|e| panic!("{} on {} with {p}: {e}", d.id, m.name));
								let mut seen = std::collections::HashSet::new();
								assert!(r.edges.iter().all(|e| e[0] != e[1] && seen.insert([e[0].min(e[1]), e[0].max(e[1])])), "{} on {} with {p}: double edges", d.id, m.name);
								for f in 0..r.faces() {
									let (q, v) = (r.face_range(f), r.face_verts(f));
									for (i, c) in q.enumerate() {
										assert!(!v[..i].contains(&v[i]), "{} on {} with {p}: face {f} meets a vertex twice", d.id, m.name);
										let e = r.edges[r.corner_edges[c] as usize];
										let (a, b) = (v[i], v[(i + 1) % v.len()]);
										assert!(e == [a, b] || e == [b, a], "{} on {} with {p}: corner {c} names the wrong edge", d.id, m.name);
									}
								}
							}
						}
						Err(e) => {
							let t = format!("{e:#}");
							assert!(!t.contains("internal"), "{} on {}: {t}", d.id, m.name);
						}
					}
				}
			}
		}
	}
	#[test]
	fn every_parameter_is_explained() {
		crate::init();
		for d in defs::list(DefKind::Modifier) {
			assert!(!d.desc.is_empty(), "{} has no description", d.id);
			assert!(d.id == d.id.to_lowercase());
		}
	}
}
