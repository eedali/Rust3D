//! Commands for models that go into a game: levels of detail, an order the graphics card likes, collision shapes.
use crate::objects::{as_mesh, names, own_mesh, put_mesh};
use crate::parts::{self, Options};
use crate::{lod, prim, voxel};
use anyhow::{Result, bail};
use glam::Vec3;
use r3d_core::commands::set_world;
use r3d_core::{DisplayType, Id, Mesh, Object, ReflectEnum, Registry, Session, attr};
use rayon::prelude::*;
use serde_json::{Value as Json, json};

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Form {
	/// along the axes of the object
	Box,
	/// turned to be as small as possible
	OrientedBox,
	Sphere,
	Capsule,
	/// one convex hull
	Hull,
	/// several convex hulls
	#[default]
	Parts,
	/// the surface itself with fewer triangles, for things that never move
	Mesh,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Naming {
	/// Name_collision_01
	#[default]
	Plain,
	/// UBX_, USP_, UCP_ and UCX_Name_01, read by Unreal
	Unreal,
	/// Name_01-convcolonly and Name-colonly, read by Godot
	Godot,
}

params! {
	struct Lod {
		/// Object names. Empty: the selected objects.
		objects: Vec<String>,
		/// How many smaller versions to make
		levels: usize = 3,
		/// Triangles of each level as a share of the one before
		ratio: f32 = 0.5,
		/// Triangles of every level, instead of `levels` and `ratio`
		triangles: Vec<usize>,
		/// Stop reducing a level where the surface would move farther than this share of the size; 0 = no limit
		error: f32,
		/// How firmly UVs are held
		uv_weight: f32 = 1.0,
		/// Keep open borders in place, so that neighbouring pieces still fit
		lock_border: bool,
		/// Let small loose pieces disappear
		prune: bool = true,
		/// Order triangles for the graphics card
		optimize: bool = true,
		/// Rename the object itself to Name_LOD0
		rename: bool = true,
		/// Levels hang on the object; off = they stand beside it with the same parent
		parent: bool = true,
		/// Do not show the levels in the viewport
		hide: bool,
	}
	struct Optimize {
		/// Object names. Empty: the selected objects.
		objects: Vec<String>,
	}
	struct Collision {
		/// Object names. Empty: the selected objects.
		objects: Vec<String>,
		/// box, oriented_box, sphere, capsule, hull, parts (several hulls) or mesh
		shape: Form,
		/// Most hulls, for `parts`
		parts: usize = 16,
		/// Empty room a hull may enclose, as a share of the whole; smaller = more parts
		error: f32 = 0.01,
		/// Most corners of a hull. Engines take up to 255, small numbers are faster.
		vertices: usize = 64,
		/// Cells of the grid on which parts are found; more see finer details
		cells: usize = 200_000,
		/// Share of the triangles that stay, for `mesh`
		ratio: f32 = 0.1,
		/// Make everything thicker by this length
		margin: f32,
		/// plain, unreal or godot: how the new objects are called
		naming: Naming,
		/// Remove collision shapes made before
		replace: bool = true,
	}
}

/// A new object that hangs on another, or a copy beside it.
fn put(s: &mut Session, of: Id<Object>, m: Mesh, name: &str, child: bool) -> Id<Object> {
	let w = s.doc.world_matrix(of);
	let homes: Vec<_> = s.doc.collections.iter().filter(|c| c.1.objects.contains(&of)).map(|c| c.0).collect();
	let id = s.doc.add(m);
	let o = s.doc.objects.get(of).unwrap();
	let mut n = Object::new(name, Some(id.into()));
	n.material_slots = o.material_slots.clone();
	n.color = o.color;
	n.pass_index = o.pass_index;
	n.parent = if child { of } else { o.parent };
	let n = s.doc.objects.add(n);
	for h in homes {
		s.doc.collections.get_mut(h).unwrap().objects.push(n);
	}
	if !child {
		set_world(&mut s.doc, n, w);
	}
	n
}

fn levels(s: &mut Session, a: Lod) -> Result<Json> {
	if a.triangles.is_empty() && !(a.ratio > 0.0 && a.ratio < 1.0) {
		bail!("the ratio must lie between 0 and 1");
	}
	let mut out = Vec::new();
	for o in s.targets(&a.objects)? {
		let name = s.doc.objects.get(o).unwrap().name.clone();
		let base = name.strip_suffix("_LOD0").unwrap_or(&name).to_string();
		let Ok(m) = as_mesh(s, o) else { continue };
		let n = m.triangles();
		if n < 2 {
			continue;
		}
		let goals: Vec<usize> = if a.triangles.is_empty() { (1..=a.levels.clamp(1, 12)).map(|i| ((n as f64 * (a.ratio as f64).powi(i as i32)).round() as usize).max(1)).collect() } else { a.triangles.clone() };
		// each from the full mesh: errors do not add up
		let made: Vec<(Mesh, f32)> = goals
			.par_iter()
			.map(|&t| {
				let (r, _) = lod::reduce(&m, &lod::Reduce { triangles: t, error: a.error, lock_border: a.lock_border, prune: a.prune, uv_weight: a.uv_weight, ..Default::default() });
				let far = lod::distance(&r, &m).max(lod::distance(&m, &r));
				(if a.optimize { lod::optimize(&r) } else { r }, far)
			})
			.collect();
		if a.rename {
			let free = format!("{base}_LOD0");
			if name != free && s.doc.objects.iter().all(|x| x.1.name != free) {
				s.doc.objects.get_mut(o).unwrap().name = free;
			}
		}
		let size = m.bounds().map_or(1.0, |(a, b)| (b - a).length()).max(1e-20);
		let mut list = Vec::new();
		for (i, (mut r, far)) in made.into_iter().enumerate() {
			let name = format!("{base}_LOD{}", i + 1);
			r.name = name.clone();
			let faces = r.faces();
			let old = s.doc.objects.iter().find(|x| x.1.name == name && x.1.data_id::<Mesh>().is_some()).map(|x| x.0);
			let id = match old {
				Some(x) => {
					put_mesh(s, x, r);
					x
				}
				None => put(s, o, r, &name, a.parent),
			};
			let x = s.doc.objects.get_mut(id).unwrap();
			x.hide_viewport = a.hide;
			list.push(json!({ "name": x.name, "triangles": faces, "error": far, "relative_error": far / size }));
		}
		out.push(json!({ "name": s.doc.objects.get(o).unwrap().name, "triangles": n, "levels": list }));
	}
	if out.is_empty() { bail!("no mesh is selected") } else { Ok(json!({ "objects": out })) }
}

fn optimize(s: &mut Session, a: Optimize) -> Result<Json> {
	let mut out = Vec::new();
	let mut done = Vec::new();
	for o in s.targets(&a.objects)? {
		let Ok(id) = own_mesh(s, o) else { continue };
		if done.contains(&id) {
			continue;
		}
		done.push(id);
		let m = s.doc.meshes.get(id).unwrap();
		let n = lod::optimize(m);
		out.push(json!({ "name": s.doc.objects.get(o).unwrap().name, "cache_misses": [lod::cache_misses(m), lod::cache_misses(&n)] }));
		*s.doc.meshes.get_mut(id).unwrap() = n;
	}
	if out.is_empty() { bail!("no mesh is selected") } else { Ok(json!({ "objects": out })) }
}

fn hull_mesh(p: Vec<Vec3>, margin: f32, least: f32) -> Option<Mesh> {
	let mut p = parts::thicken(p, least);
	if margin > 0.0 {
		let mid = p.iter().sum::<Vec3>() / p.len() as f32;
		p.iter_mut().for_each(|q| *q += (*q - mid).normalize_or_zero() * margin);
	}
	crate::hull::mesh("Hull", &p)
}
fn collision(s: &mut Session, a: Collision) -> Result<Json> {
	const MARK: &str = "collision_of";
	let mut out = Vec::new();
	for o in s.targets(&a.objects)? {
		if s.doc.objects.get(o).unwrap().props.contains_key(MARK) {
			continue;
		}
		let Ok(m) = as_mesh(s, o) else { continue };
		if m.faces() == 0 {
			continue;
		}
		// balls stay round in the world when the object is scaled
		let w = s.doc.world_matrix(o);
		let k = Vec3::new(w.x_axis.truncate().length(), w.y_axis.truncate().length(), w.z_axis.truncate().length()).max(Vec3::splat(1e-9));
		let (tris, _) = voxel::vert_tris(&m);
		let mut on = vec![false; m.verts()];
		tris.iter().flatten().for_each(|&v| on[v as usize] = true);
		let all: Vec<Vec3> = m.positions.iter().map(|p| *p * k).collect();
		let p: Vec<Vec3> = all.iter().zip(&on).filter(|x| *x.1).map(|x| *x.0).collect();
		let (lo, hi) = p.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(*p), b.max(*p)));
		let least = (hi - lo).max_element() * 0.01;
		let g = a.margin.max(0.0);
		let (made, info): (Vec<Mesh>, Json) = match a.shape {
			Form::Box | Form::OrientedBox => {
				let (t, c, h) = if a.shape == Form::Box { (glam::Mat3::IDENTITY, (lo + hi) * 0.5, (hi - lo) * 0.5) } else { parts::small_box(&p) };
				let h = (h + g).max(Vec3::splat(least * 0.5));
				let mut b = prim::cube(2.0);
				b.positions.make_mut().iter_mut().for_each(|q| *q = t * (*q * h) + c);
				(vec![b], json!({ "size": (h * 2.0).to_array() }))
			}
			Form::Sphere => {
				let (c, r) = parts::small_ball(&p);
				let mut b = prim::ico_sphere(r + g, 3);
				b.positions.make_mut().iter_mut().for_each(|q| *q += c);
				(vec![b], json!({ "radius": r + g }))
			}
			Form::Capsule => {
				let (x, y, r) = parts::small_capsule(&p);
				let mut b = prim::capsule(r + g, x.distance(y), 24, 12);
				let turn = glam::Quat::from_rotation_arc(Vec3::Z, (y - x).normalize_or(Vec3::Z));
				b.positions.make_mut().iter_mut().for_each(|q| *q = turn * *q + (x + y) * 0.5);
				(vec![b], json!({ "radius": r + g, "length": x.distance(y) }))
			}
			Form::Hull => (hull_mesh(parts::fewer(&p, a.vertices), g, least).into_iter().collect(), Json::Null),
			Form::Parts => {
				let l = parts::split(&all, &tris, &Options { parts: a.parts.clamp(1, 1024), error: a.error, cells: a.cells, verts: a.vertices })?;
				(l.into_iter().filter_map(|p| hull_mesh(p, g, least)).collect(), Json::Null)
			}
			Form::Mesh => {
				let (mut r, _) = lod::reduce(&m, &lod::Reduce { triangles: ((m.triangles() as f32 * a.ratio.clamp(0.0, 1.0)) as usize).max(12), error: 0.1, prune: true, ..Default::default() });
				r.positions.make_mut().iter_mut().for_each(|q| *q *= k);
				(vec![Mesh::from_faces("Collision", r.positions.to_vec(), &voxel::vert_tris(&r).0)], Json::Null)
			}
		};
		if made.is_empty() {
			bail!("{} is a line; there is nothing to collide with", s.doc.objects.get(o).unwrap().name);
		}
		let name = s.doc.objects.get(o).unwrap().name.clone();
		if a.replace {
			let old: Vec<_> = s.doc.objects.iter().filter(|x| x.1.parent == o && x.1.props.contains_key(MARK)).map(|x| x.0).collect();
			for x in old {
				let data = s.doc.objects.get(x).unwrap().data;
				s.doc.delete_object(x);
				if let Some(d) = data
					&& s.doc.objects.iter().all(|y| y.1.data != Some(d))
				{
					s.doc.remove_ref(d);
				}
			}
		}
		let mut l = Vec::new();
		let (mut volume, mut corners) = (0.0, 0);
		for (i, mut b) in made.into_iter().enumerate() {
			volume += parts::volume(&b.positions, &voxel::vert_tris(&b).0);
			corners += b.verts();
			b.positions.make_mut().iter_mut().for_each(|q| *q /= k);
			b.attrs.remove(attr::UV);
			let i = i + 1;
			let new = match (a.naming, a.shape) {
				(Naming::Plain, _) => format!("{name}_collision_{i:02}"),
				(Naming::Unreal, Form::Box | Form::OrientedBox) => format!("UBX_{name}_{i:02}"),
				(Naming::Unreal, Form::Sphere) => format!("USP_{name}_{i:02}"),
				(Naming::Unreal, Form::Capsule) => format!("UCP_{name}_{i:02}"),
				(Naming::Unreal, _) => format!("UCX_{name}_{i:02}"),
				(Naming::Godot, Form::Mesh) => format!("{name}-colonly"),
				(Naming::Godot, _) => format!("{name}_{i:02}-convcolonly"),
			};
			b.name = new.clone();
			let x = put(s, o, b, &new, true);
			let ob = s.doc.objects.get_mut(x).unwrap();
			ob.material_slots.clear();
			ob.display_type = DisplayType::Wire;
			ob.hide_render = true;
			ob.props.insert(MARK.into(), name.as_str().into());
			l.push(x);
		}
		out.push(json!({ "name": name, "shapes": names(s, &l), "volume": volume, "vertices": corners, "measures": info }));
	}
	if out.is_empty() { bail!("no mesh is selected") } else { Ok(json!({ "objects": out })) }
}

pub fn register(r: &mut Registry) {
	r.add::<Lod, _, _>("mesh.lod", "Levels of Detail", "Make versions with fewer triangles for the distance, named Name_LOD1, Name_LOD2 and so on. Running it again updates them.", levels).menu("Object/Game");
	r.add::<Optimize, _, _>("mesh.optimize", "Optimize for Drawing", "Put triangles and vertices into the order the graphics card draws fastest. The shape stays the same.", optimize).menu("Object/Game");
	r.add::<Collision, _, _>("mesh.collision", "Collision Shapes", "Make simple shapes round the objects for physics: boxes, balls, capsules, hulls, or several hulls that follow hollows.", collision).menu("Object/Game");
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::testing::*;
	#[test]
	fn levels_of_detail() {
		let mut s = session(&prim::uv_sphere(1.0, 64, 32));
		s.mode = r3d_core::Mode::Object;
		let r = run(&mut s, "mesh.lod", json!({ "levels": 3 }));
		let l = &r["objects"][0]["levels"];
		assert_eq!(l[2]["name"], "Thing_LOD3");
		let n: Vec<u64> = (0..3).map(|i| l[i]["triangles"].as_u64().unwrap()).collect();
		assert!(n[0] < 2000 && n[1] < 1000 && n[2] < 500 && n[2] > 100, "{n:?}");
		assert!(l[2]["error"].as_f64().unwrap() < 0.1);
		let count = s.doc.objects.iter().count();
		assert_eq!(count, 4);
		run(&mut s, "mesh.lod", json!({ "objects": ["Thing_LOD0"], "triangles": [300], "error": 0.5 }));
		assert_eq!(s.doc.objects.iter().count(), 4);
		let r = run(&mut s, "mesh.optimize", json!({ "objects": ["Thing_LOD0"] }));
		let c = &r["objects"][0]["cache_misses"];
		assert!(c[1].as_f64() < c[0].as_f64());
	}
	#[test]
	fn collision_shapes() {
		for (shape, v) in [("box", 8.0 * 2.0), ("oriented_box", 16.0), ("sphere", 57.0), ("capsule", 40.0), ("hull", 16.0), ("parts", 16.0), ("mesh", 16.0)] {
			for naming in ["plain", "unreal", "godot"] {
				let mut s = session(&prim::cube(2.0));
				s.mode = r3d_core::Mode::Object;
				run(&mut s, "object.transform", json!({ "scale": [1, 1, 2], "rotate": [0, 0, 30] }));
				let r = run(&mut s, "mesh.collision", json!({ "shape": shape, "naming": naming }));
				let got = r["objects"][0]["volume"].as_f64().unwrap();
				assert!(got > v * 0.9 && got < v * 1.2, "{shape}: {got}");
				let first = r["objects"][0]["shapes"][0].as_str().unwrap().to_string();
				let o = s.object(&first).unwrap();
				let w = s.doc.world_matrix(o);
				let me = s.doc.meshes.get(s.doc.objects.get(o).unwrap().data_id::<Mesh>().unwrap()).unwrap();
				let top = me.positions.iter().map(|p| w.transform_point3(*p).z).fold(0.0, f32::max);
				assert!(top > 1.95, "{shape} {top}");
				// a second run takes the place of the first
				run(&mut s, "mesh.collision", json!({ "objects": ["Thing"], "shape": shape, "naming": naming }));
				assert_eq!(s.doc.objects.iter().count(), 2);
			}
		}
		let mut s = session(&prim::torus(1.0, 0.25, 48, 16));
		s.mode = r3d_core::Mode::Object;
		let r = run(&mut s, "mesh.collision", json!({ "parts": 8, "vertices": 24 }));
		let l = r["objects"][0]["shapes"].as_array().unwrap().len();
		assert!((4..=8).contains(&l), "{l}");
		for m in zoo() {
			for shape in ["box", "oriented_box", "sphere", "capsule", "hull", "parts", "mesh"] {
				let mut s = session(&m);
				try_run(&mut s, "mesh.collision", json!({ "shape": shape, "cells": 5000, "margin": 0.01 }));
			}
		}
	}
}
