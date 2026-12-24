use crate::{AnimData, NodeTree, PropMap, TreeKind, datablock};
use glam::Vec4;
use r3d_derive::{Reflect, ReflectEnum};
use serde::{Deserialize, Serialize};

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AlphaMode {
	#[default]
	Opaque,
	Clip,
	Blend,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DisplacementMode {
	#[default]
	Bump,
	Displacement,
	Both,
}

/// A surface described by a shader graph. An empty graph means plain grey plastic.
#[derive(Clone, Debug, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Material {
	pub name: String,
	#[prop(color, desc = "Colour in solid view")]
	pub viewport_color: Vec4,
	#[prop(min = 0.0, max = 1.0)]
	pub viewport_metallic: f32,
	#[prop(min = 0.0, max = 1.0)]
	pub viewport_roughness: f32,
	pub alpha_mode: AlphaMode,
	#[prop(min = 0.0, max = 1.0)]
	pub alpha_clip: f32,
	pub backface_culling: bool,
	pub displacement: DisplacementMode,
	pub pass_index: i32,
	pub nodes: NodeTree,
	#[prop(desc = "2D stroke and fill settings when used on a drawing")]
	pub drawing: PropMap,
	#[prop(desc = "Painted layers that make the textures of the material")]
	pub paint: crate::PaintSet,
	#[prop(skip)]
	pub anim: AnimData,
	pub props: PropMap,
}
datablock!(Material, Material, materials);
impl Material {
	/// A material as a person expects a new one: a principled surface.
	pub fn new(name: &str) -> Self {
		let mut m = Material { name: name.into(), ..Default::default() };
		let make = |kind: &str, x: f32| {
			let d = crate::defs::def(crate::DefKind::Node, kind)?;
			Some(crate::Node { kind: d.id.clone(), name: d.label.clone(), params: d.defaults(), inputs: d.default_inputs(), location: glam::Vec2::new(x, 0.0), ..Default::default() })
		};
		if let (Some(p), Some(o)) = (make("bsdf_principled", -220.0), make("output_material", 0.0)) {
			let (p, o) = (m.nodes.add(p), m.nodes.add(o));
			m.nodes.link(p, "BSDF", o, "Surface", false);
		}
		m
	}
}
impl Default for Material {
	fn default() -> Self {
		Material {
			name: "Material".into(),
			viewport_color: Vec4::new(0.8, 0.8, 0.8, 1.0),
			viewport_metallic: 0.0,
			viewport_roughness: 0.4,
			alpha_mode: AlphaMode::Opaque,
			alpha_clip: 0.5,
			backface_culling: false,
			displacement: DisplacementMode::Bump,
			pass_index: 0,
			nodes: NodeTree::new(TreeKind::Shader),
			drawing: PropMap::new(),
			paint: Default::default(),
			anim: AnimData::default(),
			props: PropMap::new(),
		}
	}
}
