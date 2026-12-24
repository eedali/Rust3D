//! Export for game engines in one step: reduce, levels of detail, collision shapes under the names an engine looks for,
//! small pictures. The work is done on a copy with the commands of the modelling crate; the scene stays as it is.
use crate::common::{Take, bodies};
use crate::{fbx, gltf_out};
use anyhow::{Result, ensure};
use r3d_core::{DataKind, Document, Id, Material, Modifier, Object, Session, Value};
use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value as Json, json};

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Engine {
	Godot,
	Unity,
	Unreal,
	/// No special names
	Web,
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
pub struct Export {
	/// File to write: glb or gltf (Godot, web), fbx (Unity, Unreal)
	path: String,
	/// Names and habits of this engine
	engine: Engine,
	/// Only what is selected
	selected: bool,
	/// Further levels of detail with half the triangles each. Godot makes its own on import, so leave 0 there
	lods: usize,
	/// Triangles of every level as a share of the one before
	lod_ratio: f32,
	/// none, box, oriented_box, sphere, capsule, hull, parts (several hulls), mesh (never moves)
	collision: String,
	/// Reduce everything together to this many triangles. 0 = as it is
	max_triangles: usize,
	/// Largest side of pictures; 0 = as they are. 1024 suits a headset
	max_picture: u32,
	/// jpeg: pictures without transparency get much smaller (glb, gltf)
	pictures: String,
	animation: bool,
	/// Lights and cameras too
	scene: bool,
}
impl Default for Export {
	fn default() -> Self {
		Export { path: String::new(), engine: Engine::Godot, selected: false, lods: 0, lod_ratio: 0.5, collision: "none".into(), max_triangles: 0, max_picture: 0, pictures: String::new(), animation: true, scene: false }
	}
}

fn count(d: &Document, selected: bool) -> Result<FxHashMap<String, usize>> {
	let mut c: FxHashMap<String, usize> = FxHashMap::default();
	for b in bodies(d, &Take { selected, modifiers: true, frame: None })? {
		*c.entry(b.name).or_default() += b.mesh.triangles();
	}
	Ok(c)
}

pub fn export(s: &mut Session, a: &Export) -> Result<Json> {
	let p = s.abs_path(&a.path);
	let end = crate::ending(&p);
	ensure!(matches!(end.as_str(), "glb" | "gltf" | "fbx"), "engines take glb, gltf or fbx, not .{end}");
	let mut notes: Vec<String> = Vec::new();
	let shapes = !a.collision.is_empty() && a.collision != "none";
	if a.engine == Engine::Unreal && end != "fbx" && shapes {
		notes.push("Unreal looks for collision names only in fbx files".into());
	}
	let mut w = Session::new(s.reg.clone());
	w.doc = s.doc.clone();
	let solid = |o: &Object| o.data.is_some_and(|d| !matches!(d.kind, DataKind::Light | DataKind::Camera | DataKind::Armature));
	let list: Vec<(Id<Object>, String)> = r3d_eval::visible_objects(&w.doc, true).into_iter().map(|x| x.0).filter_map(|i| Some((i, w.doc.objects.get(i)?))).filter(|(_, o)| (!a.selected || o.selected) && solid(o)).map(|(i, o)| (i, o.name.clone())).collect();
	ensure!(!list.is_empty(), "{}", if a.selected { "nothing with a surface is selected" } else { "there is nothing with a surface in the scene" });
	let sum: usize = count(&w.doc, a.selected)?.values().sum();
	let slots: std::collections::BTreeSet<(String, Id<Material>)> = bodies(&w.doc, &Take { selected: a.selected, modifiers: true, frame: None })?.into_iter().flat_map(|b| b.materials.clone().into_iter().flatten().map(move |m| (b.name.clone(), m))).collect();

	// ---- the shapes are worked on as they are at rest
	let mut bones: FxHashMap<Id<Object>, Modifier> = FxHashMap::default();
	for (i, _) in &list {
		let o = w.doc.objects.get_mut(*i).unwrap();
		if let Some(k) = o.modifiers.iter().position(|m| m.kind == "armature") {
			bones.insert(*i, o.modifiers.remove(k));
		}
	}
	// collision shapes come from the full surface and keep the name without a level
	let mut hulls: Vec<Id<Object>> = Vec::new();
	if shapes {
		let of: Vec<&String> = list.iter().filter(|(i, _)| !bones.contains_key(i)).map(|x| &x.1).collect();
		for (_, n) in list.iter().filter(|x| bones.contains_key(&x.0)) {
			notes.push(format!("'{n}' bends with a skeleton, so it got no collision shape; use shapes on the bones"));
		}
		if !of.is_empty() {
			let before: Vec<Id<Object>> = w.doc.objects.iter().map(|o| o.0).collect();
			let naming = match a.engine { Engine::Godot => "godot", Engine::Unreal => "unreal", _ => "plain" };
			w.run("mesh.collision", json!({ "objects": of, "shape": a.collision, "naming": naming }))?;
			hulls = w.doc.objects.iter().map(|o| o.0).filter(|o| !before.contains(o)).collect();
			for h in &hulls {
				let o = w.doc.objects.get_mut(*h).unwrap();
				(o.hide_render, o.selected) = (false, true);
			}
			if a.engine == Engine::Unity {
				notes.push("Unity has no names for collision shapes: give the '_collision_' objects a Mesh Collider and switch their renderers off".into());
			}
		}
	}
	let fit = if a.max_triangles > 0 { a.max_triangles as f64 / sum.max(1) as f64 } else { 1.0 };
	if fit < 1.0 {
		for (i, _) in &list {
			let mut m = Modifier { kind: "decimate".into(), name: "Fit".into(), ..Default::default() };
			m.params.insert("ratio".into(), Value::Float(fit));
			w.doc.objects.get_mut(*i).unwrap().modifiers.push(m);
		}
	}
	let mut levels: Vec<Vec<String>> = vec![list.iter().map(|x| x.1.clone()).collect()];
	if a.lods > 0 {
		let r = w.run("mesh.lod", json!({ "objects": levels[0], "levels": a.lods, "ratio": a.lod_ratio, "parent": false }))?;
		levels = vec![vec![]; a.lods + 1];
		for o in r["objects"].as_array().into_iter().flatten() {
			let name = o["name"].as_str().unwrap_or("").to_string();
			let full = w.doc.find::<Object>(&name);
			let bone = full.and_then(|f| bones.get(&f)).cloned();
			for (k, l) in o["levels"].as_array().into_iter().flatten().enumerate() {
				let l = l["name"].as_str().unwrap_or("").to_string();
				if let Some(x) = w.doc.find::<Object>(&l).and_then(|i| w.doc.objects.get_mut(i)) {
					x.selected = true;
					x.modifiers.extend(bone.clone());
				}
				levels[k + 1].push(l);
			}
			levels[0].push(name);
		}
	}
	let sizes = count(&w.doc, a.selected)?;
	for (i, m) in bones {
		w.doc.objects.get_mut(i).unwrap().modifiers.push(m);
	}
	// ---- things engines stumble over
	for (i, name) in &list {
		let m = w.doc.world_matrix(*i);
		let (sc, ..) = m.to_scale_rotation_translation();
		if m.determinant() < 0.0 {
			notes.push(format!("'{name}' is mirrored by a negative scale; apply the scale first"));
		} else if shapes && sc.max_element() / sc.min_element().max(1e-9) > 1.001 {
			notes.push(format!("'{name}' is scaled unevenly, which collision shapes do not like; apply the scale first"));
		}
	}
	let set = gltf_out::Settings { take: Take { selected: a.selected, modifiers: true, frame: None }, animation: a.animation, tolerance: 1e-4, lights: a.scene, cameras: a.scene, scale: 1.0, jpeg: a.pictures == "jpeg", max_picture: a.max_picture, plain: end == "fbx", z_up: false };
	let r = if end == "fbx" { fbx::write(&w.doc, &p, &set)? } else { gltf_out::write(&w.doc, &p, &set)? };
	let of = |l: &Vec<String>| l.iter().map(|n| sizes.get(n).copied().unwrap_or(0)).sum::<usize>();
	let tris: Vec<usize> = levels.iter().map(of).collect();
	if a.max_triangles > 0 && tris[0] > a.max_triangles * 21 / 20 {
		notes.push(format!("{} triangles are left, more than the {} asked for: small parts cannot be reduced further", tris[0], a.max_triangles));
	}
	notes.extend(r.notes);
	Ok(json!({ "path": p, "bytes": std::fs::metadata(&p)?.len(), "objects": list.len(), "triangles": tris, "triangles_before": sum, "collision_shapes": hulls.len(), "draw_calls": slots.len().max(list.len()), "animations": r.animations, "notes": notes }))
}
