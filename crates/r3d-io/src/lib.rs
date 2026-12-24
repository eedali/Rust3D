//! Files of other programs.
pub mod abc;
mod blend;
pub mod common;
pub mod fbx;
pub mod game;
pub mod glb;
pub mod gltf_in;
pub mod gltf_out;
pub mod obj;
pub mod ply;
pub mod stl;
pub mod usd;
pub mod vdb;
mod volume;

use anyhow::{Result, bail};
use common::{Space, Take};
use r3d_core::{Document, Id, Material, Mesh, Object, Registry, Session};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use std::path::{Path, PathBuf};

#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Import {
	/// File; the ending tells the format
	path: String,
	/// Join vertices that files split at seams (glTF)
	merge_vertices: bool,
	/// Actions, pose and shape key motion
	animation: bool,
	/// Extra scale
	scale: f32,
	/// Axis that points up in the file: y or z. Empty: what is usual for the format
	up: String,
	/// One object per `o` or `g` of an OBJ
	split: bool,
	/// Numbered VDB files as one moving volume: yes, no. Empty: yes when the file has a neighbour with the next number
	sequence: String,
	/// Name of a collection for what comes in. Empty: beside everything else
	collection: String,
}
impl Default for Import {
	fn default() -> Self {
		Import { path: String::new(), merge_vertices: true, animation: true, scale: 1.0, up: String::new(), split: true, sequence: String::new(), collection: String::new() }
	}
}
#[derive(Deserialize, JsonSchema)]
#[serde(default)]
struct Export {
	/// File; the ending tells the format: fbx, glb, gltf, usd, usda, usdc, usdz, abc, obj, stl, ply, vdb (volumes; # in the name writes one file per frame)
	path: String,
	/// Only what is selected
	selected: bool,
	/// Apply modifiers (glTF keeps the armature and shape keys apart from that)
	modifiers: bool,
	/// Movement of the frame range (glTF)
	animation: bool,
	/// Every animated object is written with one key per frame, then keys that say nothing are dropped. Largest error allowed
	tolerance: f32,
	/// Lights and cameras (glTF)
	lights: bool,
	cameras: bool,
	/// Extra scale
	scale: f32,
	/// Axis that points up in the file: y or z. Empty: what is usual for the format
	up: String,
	/// Text instead of binary (PLY)
	ascii: bool,
	/// none, jpeg: how pictures without transparency are written (glTF)
	pictures: String,
	/// Largest side of pictures; 0 = as they are (glTF)
	max_picture: u32,
	/// 16 bits per number (VDB)
	half: bool,
	/// Pack the numbers (VDB)
	pack: bool,
}
impl Default for Export {
	fn default() -> Self {
		Export { path: String::new(), selected: false, modifiers: true, animation: true, tolerance: 1e-4, lights: true, cameras: true, scale: 1.0, up: String::new(), ascii: false, pictures: String::new(), max_picture: 0, half: false, pack: true }
	}
}

fn ending(p: &Path) -> String {
	p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}
/// Metres of the file to units of the scene. STL and OBJ have no unit: one of theirs is one of ours.
fn space(up: &str, y_usual: bool, scale: f32) -> Result<Space> {
	Ok(Space {
		y_up: match up.to_lowercase().as_str() {
			"" => y_usual,
			"y" => true,
			"z" => false,
			o => bail!("up: y or z, not {o}"),
		},
		scale,
	})
}
fn put(doc: &mut Document, list: Vec<(Mesh, Vec<Id<Material>>)>) -> Vec<Id<Object>> {
	list.into_iter()
		.map(|(mut m, l)| {
			m.materials = l;
			let name = m.name.clone();
			let id = doc.add(m);
			doc.spawn(Object::new(&name, Some(id.into())), None)
		})
		.collect()
}

fn sized(scale: f32) -> Result<()> {
	anyhow::ensure!(scale > 0.0 && scale.is_finite(), "a scale of {scale} leaves nothing to see: give a number above 0");
	Ok(())
}
fn import(s: &mut Session, a: &Import) -> Result<serde_json::Value> {
	sized(a.scale)?;
	let p = s.abs_path(&a.path);
	let mut notes = Vec::new();
	let made = match ending(&p).as_str() {
		"glb" | "gltf" | "vrm" => gltf_in::read(&mut s.doc, &p, &gltf_in::Settings { merge: a.merge_vertices, animation: a.animation, scale: a.scale })?,
		"obj" => {
			let l = obj::read(&mut s.doc, &p, &space(&a.up, true, a.scale)?, a.split)?;
			put(&mut s.doc, l)
		}
		"stl" => {
			let m = stl::read(&std::fs::read(&p)?, &common::stem(&p), &space(&a.up, false, a.scale)?)?;
			put(&mut s.doc, vec![(m, vec![])])
		}
		"ply" => {
			let m = ply::read(&std::fs::read(&p)?, &common::stem(&p), &space(&a.up, false, a.scale)?, a.merge_vertices)?;
			put(&mut s.doc, vec![(m, vec![])])
		}
		"blend" => {
			// an empty document takes over everything, otherwise the objects come beside what is there
			let scene = s.doc.objects.is_empty();
			let r = blend::read(&mut s.doc, &p, &blend::Settings { animation: a.animation, scene, scale: a.scale })?;
			notes = r.notes;
			r.objects
		}
		"fbx" => {
			let (l, n) = fbx::read(&mut s.doc, &p, &gltf_in::Settings { merge: a.merge_vertices, animation: a.animation, scale: a.scale })?;
			notes = n;
			l
		}
		"usd" | "usda" | "usdc" | "usdz" | "abc" => {
			let read = if ending(&p) == "abc" { abc::read } else { usd::read };
			let (l, n) = read(&mut s.doc, &p, &gltf_in::Settings { merge: a.merge_vertices, animation: a.animation, scale: a.scale })?;
			notes = n;
			l
		}
		"vdb" => {
			let (o, n) = volume::import(&mut s.doc, &p, &a.sequence, space(&a.up, false, a.scale)?.basis())?;
			notes = n;
			vec![o]
		}
		"r3d" => return s.quiet("file.append", json!({ "path": p })),
		e => bail!("cannot read .{e} files; there are blend, fbx, glb, gltf, usd, abc, obj, stl, ply, vdb and r3d"),
	};
	if !a.collection.is_empty() {
		let c = s.doc.find::<r3d_core::Collection>(&a.collection).unwrap_or_else(|| {
			let c = s.doc.add(r3d_core::Collection { name: a.collection.clone(), ..Default::default() });
			let root = s.doc.active_scene().collection;
			if let Some(r) = s.doc.collections.get_mut(root) {
				r.children.push(c);
			}
			c
		});
		let all: Vec<_> = s.doc.collections.iter().map(|c| c.0).collect();
		for k in all {
			if s.doc.collections.get(k).is_some_and(|x| x.objects.iter().any(|o| made.contains(o))) {
				s.doc.collections.get_mut(k).unwrap().objects.retain(|o| !made.contains(o));
			}
		}
		s.doc.collections.get_mut(c).unwrap().objects.extend(&made);
	}
	s.doc.select_only(&made);
	let names: Vec<&String> = made.iter().filter_map(|o| s.doc.objects.get(*o)).map(|o| &o.name).collect();
	Ok(json!({ "objects": names, "count": made.len(), "notes": notes }))
}
fn export(s: &mut Session, a: &Export) -> Result<serde_json::Value> {
	sized(a.scale)?;
	let p: PathBuf = s.abs_path(&a.path);
	let take = Take { selected: a.selected, modifiers: a.modifiers, frame: None };
	match ending(&p).as_str() {
		e @ ("glb" | "gltf" | "fbx" | "usd" | "usda" | "usdc" | "usdz" | "abc") => {
			let set = gltf_out::Settings { take, animation: a.animation, tolerance: a.tolerance, lights: a.lights, cameras: a.cameras, scale: a.scale, jpeg: a.pictures == "jpeg", max_picture: a.max_picture, plain: !e.starts_with("gl"), z_up: e.starts_with("usd") };
			let r = match e { "fbx" => fbx::write(&s.doc, &p, &set)?, "glb" | "gltf" => gltf_out::write(&s.doc, &p, &set)?, "abc" => abc::write(&s.doc, &p, &set)?, _ => usd::write(&s.doc, &p, &set)? };
			return Ok(json!({ "path": p, "bytes": std::fs::metadata(&p)?.len(), "nodes": r.nodes, "triangles": r.triangles, "animations": r.animations, "notes": r.notes }));
		}
		"vdb" => return volume::export(&s.doc, &p, a.selected, space(&a.up, false, a.scale)?.basis().inverse(), &vdb::Settings { half: a.half, zip: a.pack }),
		"obj" => obj::write(&s.doc, &common::bodies(&s.doc, &take)?, &space(&a.up, true, a.scale)?, &p)?,
		"stl" => common::write(&p, &stl::write(&common::bodies(&s.doc, &take)?, &space(&a.up, false, a.scale)?))?,
		"ply" => common::write(&p, &ply::write(&common::bodies(&s.doc, &take)?, &space(&a.up, false, a.scale)?, a.ascii))?,
		e => bail!("cannot write .{e} files; there are fbx, glb, gltf, usd, usda, usdc, usdz, abc, obj, stl, ply and vdb"),
	}
	Ok(json!({ "path": p, "bytes": std::fs::metadata(&p)?.len() }))
}

/// Teaches the import nodes of geometry trees the formats that are plain geometry, and the evaluator volumes in files.
pub fn init() {
	use r3d_geonodes::{Geo, Instances, Source};
	static ONCE: std::sync::Once = std::sync::Once::new();
	const OWN: Space = Space { y_up: false, scale: 1.0 };
	ONCE.call_once(|| {
		r3d_geonodes::nodes::register_loader("obj", |p| {
			let l = obj::read(&mut Document::default(), Path::new(p), &Space { y_up: true, scale: 1.0 }, true)?;
			let what: Vec<Source> = l.into_iter().map(|(m, _)| Source::Geo(std::sync::Arc::new(m.into()))).collect();
			let n = what.len();
			Ok(Geo::from(Instances { what, index: (0..n as u32).collect::<Vec<_>>().into(), matrix: vec![glam::Mat4::IDENTITY; n].into(), ..Default::default() }))
		});
		r3d_geonodes::nodes::register_loader("ply", |p| Ok(ply::read(&std::fs::read(p)?, &common::stem(Path::new(p)), &OWN, false)?.into()));
		r3d_geonodes::nodes::register_loader("vdb", |p| Ok(Geo { volume: Some(volume::load(Path::new(p))?.0.into()), ..Default::default() }));
		r3d_eval::register_converter_at(r3d_core::DataKind::Volume, volume::convert);
		r3d_geonodes::nodes::register_loader("stl", |p| Ok(stl::read(&std::fs::read(p)?, &common::stem(Path::new(p)), &OWN)?.into()));
	});
}
pub fn register(r: &mut Registry) {
	r.add::<Import, _, _>("file.import", "Import", "Bring in a file of another program: blend, fbx, glb, gltf, usd (usda, usdc, usdz), Alembic (abc), obj, stl, ply, OpenVDB (vdb). Another .r3d project is appended.", |s, a| import(s, &a)).menu("File");
	r.add::<Export, _, _>("file.export", "Export", "Write the scene or the selection for another program or a game engine: fbx, glb, gltf, usd (usda, usdc, usdz), Alembic (abc, every frame baked), obj, stl, ply, OpenVDB (vdb, volumes only).", |s, a| export(s, &a)).no_undo().menu("File");
	r.add::<game::Export, _, _>("file.export_game", "Export for Game Engine", "Write glb or fbx for Godot, Unity, Unreal or the web: levels of detail, collision shapes with the names the engine looks for, a triangle limit, smaller pictures. Tells triangles per level and draw calls.", |s, a| game::export(s, &a)).no_undo().menu("File");
}
