use crate::{AnimData, Buf, Id, Material, Object, PropMap, datablock};
use glam::{Vec2, Vec3};
use r3d_derive::Reflect;
use serde::{Deserialize, Serialize};

/// Hair, fur, grass: many thin curves.
#[derive(Clone, Debug, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Hair {
	pub name: String,
	#[prop(skip)]
	pub points: Buf<Vec3>,
	/// `strands + 1` entries
	#[prop(skip)]
	pub offsets: Buf<u32>,
	/// radius per point, or empty
	#[prop(skip)]
	pub radii: Buf<f32>,
	/// UV of each root on the surface
	#[prop(skip)]
	pub roots: Buf<Vec2>,
	pub surface: Id<Object>,
	#[prop(unit = "length", min = 0.0)]
	pub root_radius: f32,
	#[prop(unit = "length", min = 0.0)]
	pub tip_radius: f32,
	pub materials: Vec<Id<Material>>,
	#[prop(skip)]
	pub anim: AnimData,
	pub props: PropMap,
}
datablock!(Hair, Hair, hairs);
impl Default for Hair {
	fn default() -> Self {
		Hair { name: "Hair".into(), points: Buf::default(), offsets: vec![0].into(), radii: Buf::default(), roots: Buf::default(), surface: Id::NONE, root_radius: 0.005, tip_radius: 0.0, materials: Vec::new(), anim: AnimData::default(), props: PropMap::new() }
	}
}
