//! The commands.
use crate::bones::{Rig, rig_of};
use anyhow::{Result, anyhow, bail};
use glam::{Mat4, Vec3};
use r3d_anim::Plan;
use r3d_core::*;
use r3d_eval::World;
use std::sync::Arc;

/// Parameter structs with a default for every field.
macro_rules! params {
	($($(#[$d:meta])* $name:ident { $($(#[$f:meta])* $field:ident : $t:ty $(= $v:expr)?),* $(,)? })*) => { $(
		$(#[$d])*
		#[derive(Clone, Debug, serde::Deserialize, schemars::JsonSchema)]
		#[serde(default)]
		pub struct $name { $($(#[$f])* pub $field: $t),* }
		impl Default for $name {
			fn default() -> Self {
				$name { $($field: params!(@v $($v)?)),* }
			}
		}
	)* };
	(@v $v:expr) => { $v };
	(@v) => { Default::default() };
}

mod action;
mod anim;
mod armature;
mod constraint;
mod driver;
mod motion;
mod nla;
mod pose;
mod retarget;
mod rig;
mod shape;
mod weights;

pub use anim::motion_paths;

pub fn register(r: &mut Registry) {
	anim::register(r);
	action::register(r);
	nla::register(r);
	driver::register(r);
	armature::register(r);
	pose::register(r);
	constraint::register(r);
	weights::register(r);
	shape::register(r);
	rig::register(r);
	retarget::register(r);
	motion::register(r);
}

/// Bones and shape keys are known by name in more places than paths.
pub fn register_renamers() {
	shape::register_renamer();
	r3d_core::rename::register_renamer(DataKind::Armature, "bones", |d, r, old, new| {
		let Some(a) = r.id::<Armature>() else { return false };
		crate::bone_edit::rename(d, a, &[(old.to_string(), new.to_string())].into_iter().collect());
		true
	});
}

/// The document at another frame.
pub fn at_frame(plan: &Plan, doc: &Document, t: f64) -> Document {
	let mut d = doc.clone();
	d.active_scene_mut().frame = t;
	if !plan.is_empty() {
		plan.apply(&mut d, t);
	}
	d
}
/// Named armature object, else the active one, else the one that moves the active mesh.
pub fn armature(s: &Session, name: &str) -> Result<(Id<Object>, Id<Armature>)> {
	let o = s.object(name)?;
	let x = s.doc.objects.get(o).unwrap();
	if let Some(a) = x.data_id::<Armature>() {
		return Ok((o, a));
	}
	if let Some(r) = x.modifiers.iter().filter(|m| m.kind == "armature").find_map(|m| m.params.get("object")?.as_ref()?.id::<Object>())
		&& let Some(a) = s.doc.objects.get(r).and_then(Object::data_id::<Armature>)
	{
		return Ok((r, a));
	}
	bail!("'{}' is not an armature", x.name)
}
pub fn rig(s: &Session, a: Id<Armature>) -> Result<Arc<Rig>> {
	rig_of(&s.doc, a).ok_or_else(|| anyhow!("the armature is gone"))
}
/// Solved pose of an armature object as the document stands: its world matrix and the bones in armature space.
pub fn posed(doc: &Document, o: Id<Object>) -> (World, Mat4, Vec<Mat4>) {
	let w = World::new(doc);
	let m = w.matrix(o);
	let b = w.poses.get(&o).map(|p| p.bones.clone()).unwrap_or_default();
	(w, m, b)
}
/// In object mode no shortcut hangs on these, and a command may name an object that is not the active one.
fn exists(s: &Session, k: DataKind) -> bool {
	s.mode == Mode::Object && s.doc.objects.iter().any(|o| o.1.data.is_some_and(|d| d.kind == k))
}
pub fn need_armature(s: &Session) -> Result<(), String> {
	if exists(s, DataKind::Armature) || armature(s, "").is_ok() {
		return Ok(());
	}
	Err(if s.doc.armatures.is_empty() { "there is no armature yet; add one first" } else { "make an armature the active object first" }.into())
}
pub fn need_mesh(s: &Session) -> Result<(), String> {
	if exists(s, DataKind::Mesh) || s.active_mesh().is_ok() {
		return Ok(());
	}
	Err(if s.doc.meshes.is_empty() { "there is no mesh yet; add one first" } else { "make a mesh the active object first" }.into())
}
/// Named mesh object, else the active one.
pub fn mesh(s: &Session, name: &str) -> Result<(Id<Object>, Id<Mesh>)> {
	let o = s.object(name)?;
	let x = s.doc.objects.get(o).unwrap();
	Ok((o, x.data_id::<Mesh>().ok_or_else(|| anyhow!("'{}' is not a mesh", x.name))?))
}
pub fn v3(a: [f32; 3]) -> Vec3 {
	a.into()
}
pub fn list3(v: Vec3) -> [f32; 3] {
	v.to_array()
}
/// `objects/Cube`, `materials/Steel`, `scene`, a bare object name, or nothing for the active object.
pub fn block(s: &Session, path: &str) -> Result<DataRef> {
	if path.is_empty() {
		return Ok(s.active()?.into());
	}
	if !path.contains('/')
		&& path != "scene"
		&& let Some(o) = s.doc.find::<Object>(path)
	{
		return Ok(o.into());
	}
	let r = s.doc.resolve(path)?.0;
	if s.doc.anim(r).is_none() {
		bail!("{} cannot be animated", r.kind.root());
	}
	Ok(r)
}
pub fn action_named(s: &Session, name: &str) -> Result<Id<Action>> {
	s.doc.actions.find(name.strip_prefix("actions/").unwrap_or(name)).ok_or_else(|| {
		let all: Vec<String> = s.doc.actions.iter().map(|a| a.1.name.clone()).take(12).collect();
		anyhow!("no action '{name}'{}", if all.is_empty() { "; there are none yet".into() } else { format!("; there are {}", all.join(", ")) })
	})
}
