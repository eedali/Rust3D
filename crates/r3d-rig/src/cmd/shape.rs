//! Shape keys. The first key is the basis; the mesh keeps the positions of the basis.
use super::weights::moved_by as moved;
use super::{armature, mesh, need_mesh};
use crate::keys::{self, Slot};
use crate::weights as wt;
use crate::{names, skin};
use anyhow::{Result, anyhow, bail};
use glam::{Mat4, Vec3};
use r3d_core::*;
use r3d_eval::World;
use rayon::prelude::*;
use serde_json::{Value as Json, json};

params! {
	Add {
		/// Mesh object. Default: the active one
		object: String,
		/// Name
		name: String = "Key".into(),
		/// Start with the shape that is seen now, not with the basis
		from_mix: bool,
		/// Value of the new key
		value: f32,
	}
	Names {
		/// Mesh object. Default: the active one
		object: String,
		/// Keys by name or pattern. Default: the active one
		names: Vec<String>,
	}
	Remove {
		/// Mesh object. Default: the active one
		object: String,
		/// Keys by name or pattern. Default: the active one
		names: Vec<String>,
		/// All keys
		all: bool,
		/// Keep the shape that is seen now in the mesh (with `all`)
		apply: bool,
	}
	Set {
		/// Mesh object. Default: the active one
		object: String,
		/// Key. Default: the active one
		name: String,
		/// Value
		value: Option<f32>,
		/// New name; animation and drivers follow
		rename: String,
		/// Smallest value
		min: Option<f32>,
		/// Largest value
		max: Option<f32>,
		/// Does nothing
		mute: Option<bool>,
		/// Key it is measured from; empty = the basis
		relative_to: Option<String>,
		/// Vertex group that limits it; empty = none
		vertex_group: Option<String>,
		/// Place in time of absolute keys
		frame: Option<f32>,
	}
	Move {
		/// Mesh object. Default: the active one
		object: String,
		/// Key. Default: the active one
		name: String,
		/// Places up (negative) or down
		by: i32,
		/// top | bottom, instead of `by`. The first key is the basis
		to: String,
	}
	Blend {
		/// Mesh object. Default: the active one
		object: String,
		/// Key that is changed. Default: the active one
		name: String,
		/// Key to take the shape from
		from: String,
		/// How much
		factor: f32 = 1.0,
		/// Add what `from` changes about the basis; off = go towards it
		add: bool,
		/// Only selected vertices
		selected: bool,
	}
	Part {
		/// Mesh object. Default: the active one
		object: String,
		/// Key. Default: the active one
		name: String,
		/// Only selected vertices
		selected: bool,
	}
	Mirror {
		/// Mesh object. Default: the active one
		object: String,
		/// Key. Default: the active one
		name: String,
		/// Make a new key with the mirror image, named for the other side, instead of changing this one
		copy: bool,
		/// x | y | z in object space
		axis: String = "x".into(),
		/// How far a vertex may be from its mirror image
		tolerance: f32 = 0.001,
	}
	Split {
		/// Mesh object. Default: the active one
		object: String,
		/// Key. Default: the active one
		name: String,
		/// Width of the strip in the middle where both sides mix
		blend: f32 = 0.1,
		/// Keep the key itself
		keep: bool,
	}
	Join {
		/// Mesh objects whose shapes become keys of the active one. Default: the other selected ones
		objects: Vec<String>,
		/// Mesh object that gets the keys. Default: the active one
		into: String,
		/// Take the shape as modifiers and poses show it
		visual: bool,
		/// Count the places of the vertices in the world, not in each object
		world: bool,
	}
	Transfer {
		/// Mesh object with the keys. Default: the active one
		from: String,
		/// Mesh objects that get them. Default: the other selected ones
		objects: Vec<String>,
		/// Keys by name or pattern. Default: all
		names: Vec<String>,
	}
	Absolute {
		/// Mesh object. Default: the active one
		object: String,
		/// On: the keys follow each other along `shape_time`. Off: their values add up
		on: bool = true,
		/// Frames from key to key
		spacing: f32 = 10.0,
		/// Let `shape_time` run with the scene, starting at this frame
		start: Option<f64>,
	}
	Drive {
		/// Mesh object. Default: the active one
		object: String,
		/// Key. Default: the active one
		name: String,
		/// Armature object. Default: the one that moves the mesh
		armature: String,
		/// Bone that drives the key
		bone: String,
		/// loc_x .. scale_z, rot_x .. twist_z; auto = the angle that is turned most now
		channel: String = "auto".into(),
		/// Value of the channel at which the key is 0, degrees for angles
		from: f32,
		/// Value at which the key is 1. Default: the present one
		to: Option<f32>,
	}
	Corrective {
		/// Mesh object that follows the armature. Default: the active one
		object: String,
		/// Mesh object with the wanted shape in the present pose: a copy from shape_key.posed_copy, corrected by hand
		from: String,
		/// Name of the key
		name: String = "Corrective".into(),
		/// Bone that switches it on, by how far it is turned now. Empty = no driver
		bone: String,
		/// Channel of the bone; auto = the angle that is turned most now
		channel: String = "auto".into(),
	}
	Copy {
		/// Mesh object. Default: the active one
		object: String,
		/// Name of the copy
		name: String,
	}
}

fn need_keys(s: &Session, object: &str) -> Result<(Id<Object>, Id<Mesh>)> {
	let (o, id) = mesh(s, object)?;
	if s.doc.meshes.get(id).unwrap().shape_keys.is_empty() {
		bail!("'{}' has no shape keys yet; shape_key.add makes one", s.doc.objects.get(o).unwrap().name);
	}
	Ok((o, id))
}
fn all_names(m: &Mesh) -> Vec<String> {
	m.shape_keys.iter().map(|k| k.name.clone()).collect()
}
/// A key by name, else the active one, else the last.
fn at(m: &Mesh, name: &str) -> Result<usize> {
	let n = if name.is_empty() { &m.active_shape } else { name };
	match m.shape_keys.iter().position(|k| k.name == n) {
		Some(i) => Ok(i),
		None if name.is_empty() && !m.shape_keys.is_empty() => Ok(m.shape_keys.len() - 1),
		None => bail!("no shape key '{n}'; there are {}", if m.shape_keys.is_empty() { "none".into() } else { all_names(m).join(", ") }),
	}
}
/// The same, but not the basis.
fn above(m: &Mesh, name: &str) -> Result<usize> {
	match at(m, name)? {
		0 => bail!("'{}' is the basis, the shape without any key; choose another key", m.shape_keys[0].name),
		i => Ok(i),
	}
}
/// Positions as the keys mix now.
pub fn mixed(m: &Mesh) -> Buf<Vec3> {
	let mut c = Mesh { positions: m.positions.clone(), shape_keys: m.shape_keys.clone(), shape_absolute: m.shape_absolute, shape_time: m.shape_time, ..Default::default() };
	for k in &m.shape_keys {
		if let Some(a) = m.attrs.get(&format!("{}{}", attr::GROUP, k.vertex_group)) {
			c.attrs.insert(format!("{}{}", attr::GROUP, k.vertex_group), a.clone());
		}
	}
	r3d_eval::shape_keys(&mut c);
	c.positions
}
fn selection(m: &Mesh, on: bool) -> Result<Option<Buf<u8>>> {
	if !on {
		return Ok(None);
	}
	m.bools(attr::SEL_VERT).cloned().filter(|b| b.contains(&1)).map(Some).ok_or_else(|| anyhow!("no vertex is selected"))
}
/// The mesh itself holds the basis.
fn settle(m: &mut Mesh) {
	if let Some(k) = m.shape_keys.first()
		&& !k.positions.same(&m.positions)
	{
		m.positions = k.positions.clone();
		m.attrs.remove(attr::NORMAL);
	}
}
/// Make a key; the basis comes first.
pub fn add_key(m: &mut Mesh, name: &str, positions: Buf<Vec3>, value: f32) -> String {
	let last = m.shape_keys.iter().map(|k| k.frame).fold(f32::MIN, f32::max);
	if m.shape_keys.is_empty() {
		m.shape_keys.push(ShapeKey { name: "Basis".into(), slider_max: 1.0, positions: m.positions.clone(), ..Default::default() });
	}
	let name = names::unique(name, |n| m.shape_keys.iter().any(|k| k.name == n));
	m.shape_keys.push(ShapeKey { name: name.clone(), value, slider_max: 1.0, frame: if last == f32::MIN { 10.0 } else { last + 10.0 }, positions, ..Default::default() });
	m.active_shape = name.clone();
	name
}
/// What names a key besides paths: other keys, and which one is active.
fn renamed(d: &mut Document, r: DataRef, old: &str, new: &str) -> bool {
	let Some(m) = r.id::<Mesh>().and_then(|m| d.meshes.get_mut(m)) else { return false };
	for k in m.shape_keys.iter_mut().filter(|k| k.relative_to == old) {
		k.relative_to = new.into();
	}
	if m.active_shape == old {
		m.active_shape = new.into();
	}
	false
}
pub(crate) fn register_renamer() {
	r3d_core::rename::register_renamer(DataKind::Mesh, "shape_keys", renamed);
}
/// Without keys that are gone, their animation goes too.
fn prune(s: &mut Session, id: Id<Mesh>) {
	let m = s.doc.meshes.get(id).unwrap();
	let all = all_names(m);
	let gone = |p: &str| {
		let l = reflect::split(p);
		l.first().is_some_and(|x| x == "shape_keys") && l.get(1).is_none_or(|n| !all.contains(n))
	};
	let act = m.anim.action;
	if m.anim.drivers.iter().any(|d| gone(&d.path)) {
		s.doc.meshes.get_mut(id).unwrap().anim.drivers.retain(|d| !gone(&d.path));
	}
	if s.doc.actions.get(act).is_some_and(|a| a.curves.iter().any(|c| gone(&c.path))) && s.doc.meshes.iter().filter(|m| m.1.anim.action == act).count() == 1 {
		s.doc.actions.get_mut(act).unwrap().curves.retain(|c| !gone(&c.path));
	}
}
fn remove(s: &mut Session, a: Remove) -> Result<Json> {
	let (_, id) = need_keys(s, &a.object)?;
	let m = s.doc.meshes.get(id).unwrap();
	if a.all {
		let p = if a.apply { mixed(m) } else { m.shape_keys[0].positions.clone() };
		let n = m.shape_keys.len();
		let m = s.doc.meshes.get_mut(id).unwrap();
		if !m.positions.same(&p) {
			m.positions = p;
			m.attrs.remove(attr::NORMAL);
		}
		m.shape_keys.clear();
		m.active_shape.clear();
		prune(s, id);
		return Ok(json!({ "keys": n }));
	}
	let l = if a.names.is_empty() { vec![m.shape_keys[at(m, "")?].name.clone()] } else { pick(m, &a.names)? };
	let m = s.doc.meshes.get_mut(id).unwrap();
	let k = at(m, &l[0])?;
	let base = m.shape_keys[0].positions.clone();
	m.shape_keys.retain(|k| !l.contains(&k.name));
	for k in &mut m.shape_keys {
		if l.contains(&k.relative_to) {
			k.relative_to.clear();
		}
	}
	m.active_shape = m.shape_keys.get(k.saturating_sub(1)).map(|k| k.name.clone()).unwrap_or_default();
	if m.shape_keys.is_empty() {
		m.positions = base;
	}
	settle(m);
	prune(s, id);
	Ok(json!({ "keys": l }))
}
fn pick(m: &Mesh, want: &[String]) -> Result<Vec<String>> {
	let all = all_names(m);
	if let Some(w) = want.iter().find(|w| !all.iter().any(|a| a == *w || commands::wild(w, a))) {
		bail!("no shape key '{w}'; there are {}", all.join(", "));
	}
	Ok(all.into_iter().filter(|a| want.iter().any(|w| a == w || commands::wild(w, a))).collect())
}
fn set(s: &mut Session, a: Set) -> Result<Json> {
	let (_, id) = need_keys(s, &a.object)?;
	let m = s.doc.meshes.get(id).unwrap();
	let i = at(m, &a.name)?;
	if let Some(r) = a.relative_to.as_ref().filter(|r| !r.is_empty()) {
		let mut k = at(m, r)?;
		for _ in 0..=m.shape_keys.len() {
			if k == i {
				bail!("'{}' would be measured from itself", m.shape_keys[i].name);
			}
			match m.shape_keys.iter().position(|x| x.name == m.shape_keys[k].relative_to) {
				Some(n) => k = n,
				None => break,
			}
		}
	}
	if let Some(g) = a.vertex_group.as_ref().filter(|g| !g.is_empty() && m.group(g).is_none()) {
		bail!("no vertex group '{g}'; there are {}", m.group_names().join(", "));
	}
	let mut name = m.shape_keys[i].name.clone();
	if !a.rename.is_empty() && a.rename != name {
		let p = format!("{}/shape_keys/{i}/name", s.doc.path_of(id.into()));
		s.doc.set_value(&p, &a.rename.as_str().into())?;
		name = s.doc.meshes.get(id).unwrap().shape_keys[i].name.clone();
	}
	let k = &mut s.doc.meshes.get_mut(id).unwrap().shape_keys[i];
	(k.slider_min, k.slider_max) = (a.min.unwrap_or(k.slider_min), a.max.unwrap_or(k.slider_max));
	if k.slider_max <= k.slider_min {
		bail!("the largest value has to be above the smallest one");
	}
	k.mute = a.mute.unwrap_or(k.mute);
	k.frame = a.frame.unwrap_or(k.frame);
	if let Some(r) = a.relative_to {
		k.relative_to = r;
	}
	if let Some(g) = a.vertex_group {
		k.vertex_group = g;
	}
	let mut n = 0;
	if let Some(v) = a.value {
		k.value = v.clamp(k.slider_min, k.slider_max);
		let v = k.value as f64;
		if keys::auto_on(&s.doc) {
			let frame = s.doc.active_scene().frame;
			let slot = Slot { of: id.into(), path: format!("shape_keys/{}/value", reflect::seg(&name)) };
			n = keys::put(&mut s.doc, &[(slot, v)], &keys::How { frame, ..Default::default() })?.0;
		}
	}
	Ok(json!({ "name": name, "keys": n }))
}
fn mirror(s: &mut Session, a: Mirror) -> Result<Json> {
	let (_, id) = need_keys(s, &a.object)?;
	let m = s.doc.meshes.get(id).unwrap();
	let i = above(m, &a.name)?;
	let axis = ["x", "y", "z"].iter().position(|x| *x == a.axis).ok_or_else(|| anyhow!("axis: '{}' is not one of x, y, z", a.axis))?;
	let (base, key) = (&m.shape_keys[0].positions, &m.shape_keys[i].positions);
	let map = wt::mirror_map(base, axis, a.tolerance);
	let miss = map.iter().filter(|m| m.is_none()).count();
	let new: Vec<Vec3> = map
		.iter()
		.enumerate()
		.map(|(v, j)| {
			let Some(j) = j.map(|j| j as usize) else { return base[v] };
			let mut d = key[j] - base[j];
			d[axis] = -d[axis];
			base[v] + d
		})
		.collect();
	let old = m.shape_keys[i].clone();
	let m = s.doc.meshes.get_mut(id).unwrap();
	let mut name = old.name.clone();
	if a.copy {
		name = add_key(m, &names::flip(&old.name), new.into(), old.value);
		let k = m.shape_keys.last_mut().unwrap();
		(k.slider_min, k.slider_max) = (old.slider_min, old.slider_max);
		let g = names::flip(&old.vertex_group);
		k.vertex_group = if m.attrs.contains_key(&format!("{}{g}", attr::GROUP)) { g } else { String::new() };
	} else {
		m.shape_keys[i].positions = new.into();
	}
	Ok(json!({ "name": name, "without_image": miss }))
}
fn join(s: &mut Session, a: Join) -> Result<Json> {
	let (o, id) = mesh(s, &a.into)?;
	let l: Vec<Id<Object>> = s.targets(&a.objects)?.into_iter().filter(|x| *x != o && s.doc.objects.get(*x).unwrap().data_id::<Mesh>().is_some()).collect();
	if l.is_empty() {
		bail!("select other meshes too, or name them with `objects`");
	}
	let w = World::new(&s.doc);
	let n = s.doc.meshes.get(id).unwrap().verts();
	let mut out = Vec::new();
	for x in l {
		let b = s.doc.objects.get(x).unwrap();
		let name = b.name.clone();
		let mut p = if a.visual {
			let e = r3d_eval::Evaluator::new();
			let g = e.geometry(&s.doc, &w, x, &options(&s.doc)).ok_or_else(|| anyhow!("'{name}' shows no mesh"))?;
			g.mesh.as_ref().map(|m| m.positions.clone()).unwrap_or_default()
		} else {
			mixed(s.doc.meshes.get(b.data_id().unwrap()).unwrap())
		};
		if p.len() != n {
			bail!("'{name}' has {} vertices, not {n}: only copies of the same mesh can be joined as shapes (shape_key.transfer works for others)", p.len());
		}
		if a.world {
			let m = w.matrix(o).inverse() * w.matrix(x);
			p = p.iter().map(|p| m.transform_point3(*p)).collect();
		}
		out.push(add_key(s.doc.meshes.get_mut(id).unwrap(), &name, p, 0.0));
	}
	Ok(json!({ "keys": out }))
}
fn options(doc: &Document) -> r3d_eval::Options {
	r3d_eval::Options { time: doc.active_scene().frame, render: false, aspect: 1.0, camera: Id::NONE }
}
fn transfer(s: &mut Session, a: Transfer) -> Result<Json> {
	let (src, from) = need_keys(s, &a.from)?;
	let l: Vec<Id<Object>> = s.targets(&a.objects)?.into_iter().filter(|x| *x != src && s.doc.objects.get(*x).unwrap().data_id::<Mesh>().is_some_and(|m| m != from)).collect();
	if l.is_empty() {
		bail!("select the meshes that should get the keys, or name them with `objects`");
	}
	let m = s.doc.meshes.get(from).unwrap().clone();
	let names: Vec<String> = if a.names.is_empty() { all_names(&m)[1..].to_vec() } else { pick(&m, &a.names)? };
	let w = World::new(&s.doc);
	let base = Mesh { positions: m.shape_keys[0].positions.clone(), ..m.clone() };
	let mut n = 0;
	for x in l {
		let id = s.doc.objects.get(x).unwrap().data_id::<Mesh>().unwrap();
		let t = s.doc.meshes.get(id).unwrap();
		let to = w.matrix(src).inverse() * w.matrix(x);
		let back = to.inverse();
		let have = t.shape_keys.first().map_or(&t.positions, |k| &k.positions).clone();
		let ks: Vec<&ShapeKey> = m.shape_keys.iter().skip(1).filter(|k| names.contains(&k.name)).collect();
		// offsets as three columns each, so that they go the way of weights
		let cols: Vec<Vec<f32>> = ks.iter().flat_map(|k| (0..3).map(|c| k.positions.iter().zip(base.positions.iter()).map(|(a, b)| a[c] - b[c]).collect())).collect();
		let refs: Vec<&[f32]> = cols.iter().map(|c| &c[..]).collect();
		let got = if have.len() == base.verts() && t.corner_verts == m.corner_verts { cols } else { wt::transfer(&base, &refs, &have, to, false, f32::MAX) };
		let t = s.doc.meshes.get_mut(id).unwrap();
		for (k, c) in ks.iter().zip(got.chunks(3)) {
			let p: Vec<Vec3> = have.iter().enumerate().map(|(i, p)| *p + back.transform_vector3(Vec3::new(c[0][i], c[1][i], c[2][i]))).collect();
			add_key(t, &k.name, p.into(), k.value);
			let last = t.shape_keys.last_mut().unwrap();
			(last.slider_min, last.slider_max) = (k.slider_min, k.slider_max);
			n += 1;
		}
	}
	Ok(json!({ "keys": n }))
}
/// A driver that goes from 0 to 1 while a channel of a bone goes from one value to another.
fn drive(s: &mut Session, id: Id<Mesh>, key: &str, arm: Id<Object>, bone: &str, channel: &str, from: f32, to: Option<f32>) -> Result<Json> {
	let x = s.doc.objects.get(arm).unwrap();
	if !keys::bone_names(&s.doc, arm).iter().any(|b| b == bone) {
		bail!("no bone '{bone}' in '{}'", x.name);
	}
	let path = format!("objects/{}/pose/{}", reflect::seg(&x.name), reflect::seg(bone));
	let m = x.pose.get(bone).map_or(Mat4::IDENTITY, PoseBone::matrix);
	let read = |c: &str| r3d_anim::plan::channel(m, c);
	let channel = if channel == "auto" { ["rot_x", "rot_y", "rot_z"].into_iter().max_by(|a, b| read(a).abs().total_cmp(&read(b).abs())).unwrap() } else { channel };
	if !r3d_anim::plan::TRANSFORM_CHANNELS.contains(&channel) {
		bail!("channel: '{channel}' is not one of auto, {}", r3d_anim::plan::TRANSFORM_CHANNELS.join(", "));
	}
	let angle = ["rot", "swing", "twist"].iter().any(|p| channel.starts_with(p));
	let unit = |v: f32| if angle { v.to_radians() as f64 } else { v as f64 };
	let (a, b) = (unit(from), to.map_or(read(channel), unit));
	if (b - a).abs() < 1e-4 {
		bail!("bone '{bone}' is not moved on {channel}; pose it first, or give `to`");
	}
	let vars = vec![DriverVar { name: "var".into(), path, kind: "transform".into(), channel: channel.into(), space: "transform".into(), ..Default::default() }];
	let d = Driver { path: format!("shape_keys/{}/value", reflect::seg(key)), expression: format!("clamp((var - {a:.5}) / {:.5}, 0, 1)", b - a), vars, ..Default::default() };
	r3d_anim::plan::check_driver(&s.doc, id.into(), &d).map_err(|e| anyhow!("{e}"))?;
	let m = s.doc.meshes.get_mut(id).unwrap();
	m.anim.drivers.retain(|o| o.path != d.path);
	let e = d.expression.clone();
	m.anim.drivers.push(d);
	let f = s.doc.active_scene().frame;
	s.go_to_frame(f);
	Ok(json!({ "channel": channel, "expression": e }))
}
fn corrective(s: &mut Session, a: Corrective) -> Result<Json> {
	let (o, id) = mesh(s, &a.object)?;
	let x = s.doc.objects.get(o).unwrap();
	let k = x.modifiers.iter().find(|m| m.kind == "armature").ok_or_else(|| anyhow!("'{}' has no armature modifier (armature.bind)", x.name))?;
	let (f, _) = mesh(s, &a.from)?;
	if f == o || a.from.is_empty() {
		bail!("name the object with the corrected shape with `from`; shape_key.posed_copy makes one to work on");
	}
	let w = World::new(&s.doc);
	let want = mixed(s.doc.meshes.get(s.doc.objects.get(f).unwrap().data_id().unwrap()).unwrap());
	let m = s.doc.meshes.get(id).unwrap();
	if want.len() != m.verts() {
		bail!("'{}' has {} vertices, not {}", s.doc.objects.get(f).unwrap().name, want.len(), m.verts());
	}
	let now = mixed(m);
	let to = w.matrix(o).inverse() * w.matrix(f);
	let mats = skin::Mover::new(&s.doc, &w, o, k, None)?.matrices(&now);
	let base = m.shape_keys.first().map_or(&m.positions, |k| &k.positions);
	// back through the skin, vertex by vertex; what is seen already is not corrected again
	let p: Vec<Vec3> = (0..want.len())
		.into_par_iter()
		.map(|i| {
			let d = mats[i].inverse().transform_point3(to.transform_point3(want[i])) - now[i];
			if d.is_finite() && d.length() > 1e-6 { base[i] + d } else { base[i] }
		})
		.collect();
	let n = p.iter().zip(base.iter()).filter(|x| x.0 != x.1).count();
	let arm = moved(&s.doc, o).map(|a| a.0);
	let name = add_key(s.doc.meshes.get_mut(id).unwrap(), &a.name, p.into(), 1.0);
	let mut j = json!({ "name": name, "vertices": n });
	if !a.bone.is_empty() {
		j["driver"] = drive(s, id, &name, arm.ok_or_else(|| anyhow!("the armature modifier has no armature"))?, &a.bone, &a.channel, 0.0, None)?;
	}
	Ok(j)
}

pub fn register(r: &mut Registry) {
	r.add::<Add, _, _>("shape_key.add", "Add Shape Key", "Remember a shape of the mesh under a name, to be mixed in later. The first one also makes the basis.", |s, a| {
		let (_, id) = mesh(s, &a.object)?;
		let m = s.doc.meshes.get_mut(id).unwrap();
		if m.verts() == 0 {
			bail!("the mesh has no vertices");
		}
		let p = if a.from_mix { mixed(m) } else { m.shape_keys.first().map_or(&m.positions, |k| &k.positions).clone() };
		Ok(json!({ "name": add_key(m, &a.name, p, a.value) }))
	})
	.menu("Object/Shape Keys")
	.poll(need_mesh);
	r.add::<Names, _, _>("shape_key.list", "List Shape Keys", "Names, values and settings of the shape keys.", |s, a| {
		let (_, id) = mesh(s, &a.object)?;
		let m = s.doc.meshes.get(id).unwrap();
		let l = if a.names.is_empty() { all_names(m) } else { pick(m, &a.names)? };
		let base = m.shape_keys.first().map(|k| k.positions.clone()).unwrap_or_default();
		let out: Vec<Json> = m.shape_keys.iter().filter(|k| l.contains(&k.name)).map(|k| json!({ "name": k.name, "value": k.value, "min": k.slider_min, "max": k.slider_max, "mute": k.mute, "relative_to": k.relative_to, "vertex_group": k.vertex_group, "frame": k.frame, "moved_vertices": k.positions.iter().zip(base.iter()).filter(|x| x.0 != x.1).count(), "driven": m.anim.drivers.iter().any(|d| d.path == format!("shape_keys/{}/value", reflect::seg(&k.name))) })).collect();
		Ok(json!({ "active": m.active_shape, "absolute": m.shape_absolute, "keys": out }))
	})
	.no_undo();
	r.add::<Remove, _, _>("shape_key.remove", "Remove Shape Keys", "Remove keys; or all, keeping the basis or the shape that is seen.", remove).menu("Object/Shape Keys").poll(need_mesh);
	r.add::<Part, _, _>("shape_key.apply", "Apply Shape Keys", "Make the shape that is seen the shape of the mesh and remove all keys.", |s, a| remove(s, Remove { object: a.object, all: true, apply: true, ..Default::default() })).menu("Object/Shape Keys").poll(need_mesh);
	r.add::<Set, _, _>("shape_key.set", "Change Shape Key", "Value, name, range, mask and other settings of a key.", set);
	r.add::<Names, _, _>("shape_key.set_active", "Set Active Shape Key", "Choose the key that is worked on.", |s, a| {
		let (_, id) = need_keys(s, &a.object)?;
		let m = s.doc.meshes.get(id).unwrap();
		let n = pick(m, &a.names)?.into_iter().next().ok_or_else(|| anyhow!("name a key with `names`"))?;
		s.doc.meshes.get_mut(id).unwrap().active_shape = n;
		Ok(())
	});
	r.add::<Names, _, _>("shape_key.clear", "Clear Shape Keys", "Set the values of all keys to zero.", |s, a| {
		let (_, id) = need_keys(s, &a.object)?;
		let m = s.doc.meshes.get(id).unwrap();
		let l = if a.names.is_empty() { all_names(m) } else { pick(m, &a.names)? };
		let m = s.doc.meshes.get_mut(id).unwrap();
		m.shape_keys.iter_mut().filter(|k| l.contains(&k.name)).for_each(|k| k.value = 0f32.clamp(k.slider_min, k.slider_max.max(k.slider_min)));
		Ok(())
	})
	.menu("Object/Shape Keys")
	.poll(need_mesh);
	r.add::<Move, _, _>("shape_key.move", "Move Shape Key", "Change the order of the keys. The first one is the basis.", |s, a| {
		let (_, id) = need_keys(s, &a.object)?;
		let m = s.doc.meshes.get_mut(id).unwrap();
		let i = at(m, &a.name)?;
		let n = m.shape_keys.len() as i32;
		let to = match a.to.as_str() {
			"" => (i as i32 + a.by).clamp(0, n - 1),
			"top" => 0,
			"bottom" => n - 1,
			t => bail!("to: '{t}' is not one of top, bottom"),
		};
		let k = m.shape_keys.remove(i);
		m.shape_keys.insert(to as usize, k);
		settle(m);
		Ok(json!({ "place": to }))
	})
	.menu("Object/Shape Keys")
	.poll(need_mesh);
	r.add::<Blend, _, _>("shape_key.blend_from", "Blend from Shape", "Mix the shape of another key into this one.", |s, a| {
		let (_, id) = need_keys(s, &a.object)?;
		let m = s.doc.meshes.get(id).unwrap();
		let (i, j) = (at(m, &a.name)?, at(m, &a.from)?);
		if a.from.is_empty() {
			bail!("name the key to take the shape from with `from`");
		}
		let sel = selection(m, a.selected)?;
		let base = m.shape_keys[j].relative_to.clone();
		let base = m.shape_keys.iter().find(|k| k.name == base).unwrap_or(&m.shape_keys[0]).positions.clone();
		let from = m.shape_keys[j].positions.clone();
		let m = s.doc.meshes.get_mut(id).unwrap();
		m.shape_keys[i].positions.make_mut().par_iter_mut().enumerate().filter(|(v, _)| sel.as_ref().is_none_or(|s| s[*v] != 0)).for_each(|(v, p)| *p += (from[v] - if a.add { base[v] } else { *p }) * a.factor);
		settle(m);
		Ok(json!({ "name": m.shape_keys[i].name }))
	})
	.menu("Mesh/Shape Keys")
	.drag(Drag::Factor("factor"))
	.poll(need_mesh);
	r.add::<Part, _, _>("shape_key.propagate", "Propagate to Shapes", "Give all other keys the places the vertices have in this one.", |s, a| {
		let (_, id) = need_keys(s, &a.object)?;
		let m = s.doc.meshes.get(id).unwrap();
		let i = at(m, &a.name)?;
		let sel = selection(m, a.selected)?;
		let from = m.shape_keys[i].positions.clone();
		let m = s.doc.meshes.get_mut(id).unwrap();
		for k in m.shape_keys.iter_mut().filter(|k| !k.positions.same(&from)) {
			match &sel {
				None => k.positions = from.clone(),
				Some(sel) => k.positions.make_mut().iter_mut().enumerate().filter(|x| sel[x.0] != 0).for_each(|(v, p)| *p = from[v]),
			}
		}
		settle(m);
		Ok(json!({ "keys": m.shape_keys.len() - 1 }))
	})
	.menu("Mesh/Shape Keys")
	.poll(need_mesh);
	r.add::<Part, _, _>("shape_key.reset", "Reset to Basis", "Take the change of a key back.", |s, a| {
		let (_, id) = need_keys(s, &a.object)?;
		let m = s.doc.meshes.get(id).unwrap();
		let i = above(m, &a.name)?;
		let sel = selection(m, a.selected)?;
		let base = m.shape_keys[0].positions.clone();
		let k = &mut s.doc.meshes.get_mut(id).unwrap().shape_keys[i];
		match sel {
			None => k.positions = base,
			Some(sel) => k.positions.make_mut().iter_mut().enumerate().filter(|x| sel[x.0] != 0).for_each(|(v, p)| *p = base[v]),
		}
		Ok(json!({ "name": k.name }))
	})
	.menu("Mesh/Shape Keys")
	.poll(need_mesh);
	r.add::<Mirror, _, _>("shape_key.mirror", "Mirror Shape Key", "The mirror image of a key: smile.L makes smile.R.", mirror).menu("Object/Shape Keys").poll(need_mesh);
	r.add::<Split, _, _>("shape_key.split", "Split Shape Key", "Make a left and a right key out of one. Together they give the old shape.", |s, a| {
		let (_, id) = need_keys(s, &a.object)?;
		let m = s.doc.meshes.get(id).unwrap();
		let i = above(m, &a.name)?;
		let (base, old) = (m.shape_keys[0].positions.clone(), m.shape_keys[i].clone());
		let b = a.blend.max(0.0) * 0.5;
		let m = s.doc.meshes.get_mut(id).unwrap();
		let mut out = Vec::new();
		for side in [1.0f32, -1.0] {
			let p: Vec<Vec3> = base
				.iter()
				.zip(old.positions.iter())
				.map(|(b0, k)| {
					let u = if b > 0.0 { ((b0.x * side + b) / (2.0 * b)).clamp(0.0, 1.0) } else if b0.x == 0.0 { 0.5 } else { (b0.x * side > 0.0) as u32 as f32 };
					*b0 + (*k - *b0) * (u * u * (3.0 - 2.0 * u))
				})
				.collect();
			out.push(add_key(m, &names::with_side(&old.name, side as i32), p.into(), old.value));
			let k = m.shape_keys.last_mut().unwrap();
			(k.slider_min, k.slider_max, k.vertex_group) = (old.slider_min, old.slider_max, old.vertex_group.clone());
		}
		if !a.keep {
			m.shape_keys.remove(i);
			prune(s, id);
		}
		Ok(json!({ "keys": out }))
	})
	.menu("Object/Shape Keys")
	.poll(need_mesh);
	r.add::<Join, _, _>("shape_key.join_shapes", "Join as Shapes", "Turn copies of a mesh with other shapes into keys of the active one.", join).menu("Object/Shape Keys").poll(need_mesh);
	r.add::<Transfer, _, _>("shape_key.transfer", "Transfer Shape Keys", "Give other meshes the keys of this one, by the place on the surface.", transfer).menu("Object/Shape Keys").poll(need_mesh);
	r.add::<Absolute, _, _>("shape_key.absolute", "Absolute Shape Keys", "Let the keys follow each other in time instead of adding up.", |s, a| {
		let (_, id) = need_keys(s, &a.object)?;
		let m = s.doc.meshes.get_mut(id).unwrap();
		m.shape_absolute = a.on;
		if a.on {
			m.shape_keys.iter_mut().enumerate().for_each(|(i, k)| k.frame = i as f32 * a.spacing);
		}
		let last = m.shape_keys.last().map_or(0.0, |k| k.frame);
		if let Some(f) = a.start.filter(|_| a.on) {
			let slot = Slot { of: id.into(), path: "shape_time".into() };
			for (t, v) in [(f, 0.0), (f + last as f64, last as f64)] {
				keys::put(&mut s.doc, &[(slot.clone(), v)], &keys::How { frame: t, interp: Some(Interp::Linear), ..Default::default() })?;
			}
			keys::refresh(&mut s.doc, [id.into()]);
		}
		Ok(json!({ "length": last }))
	})
	.menu("Object/Shape Keys")
	.poll(need_mesh);
	r.add::<Drive, _, _>("shape_key.drive", "Drive Shape Key", "Let a bone switch a key on while it turns or moves.", |s, a| {
		let (o, id) = need_keys(s, &a.object)?;
		let m = s.doc.meshes.get(id).unwrap();
		let key = m.shape_keys[above(m, &a.name)?].name.clone();
		let arm = if a.armature.is_empty() { moved(&s.doc, o).ok_or_else(|| anyhow!("name the armature with `armature`"))?.0 } else { armature(s, &a.armature)?.0 };
		drive(s, id, &key, arm, &a.bone, &a.channel, a.from, a.to)
	})
	.menu("Object/Shape Keys")
	.poll(need_mesh);
	r.add::<Copy, _, _>("shape_key.posed_copy", "Copy Posed Shape", "Make a copy of the mesh as the armature shows it now, to correct it by hand for shape_key.corrective.", |s, a| {
		let (o, id) = mesh(s, &a.object)?;
		let x = s.doc.objects.get(o).unwrap();
		let w = World::new(&s.doc);
		let mut m = s.doc.meshes.get(id).unwrap().clone();
		m.positions = mixed(&m);
		for k in x.modifiers.iter().filter(|k| k.kind == "armature") {
			m.positions = skin::Mover::new(&s.doc, &w, o, k, None)?.go(&m.positions).into();
		}
		m.shape_keys.clear();
		m.attrs.retain(|n, _| n != attr::NORMAL);
		m.anim = AnimData::default();
		let name = if a.name.is_empty() { format!("{} posed", x.name) } else { a.name.clone() };
		m.name = name.clone();
		let mut c = Object { material_slots: x.material_slots.clone(), ..Object::new(&name, None) };
		c.set_basis(w.matrix(o));
		c.data = Some(s.doc.meshes.add(m).into());
		commands::add_object(s, c)
	})
	.menu("Object/Shape Keys")
	.poll(need_mesh);
	r.add::<Corrective, _, _>("shape_key.corrective", "Add Corrective Shape Key", "Make a key that gives the mesh the wanted shape in the present pose, and let a bone switch it on.", corrective).menu("Object/Shape Keys").poll(need_mesh);
}
