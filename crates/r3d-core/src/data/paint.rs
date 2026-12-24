//! Painted layers of a material: every layer may change several maps (colour, roughness, height, ...) at once. The
//! images of the set hold the result, so everything that shows textures needs to know nothing about layers.
use crate::{BlendMode, Buf, Id, Image, Material};
use glam::Vec4;
use r3d_derive::{Reflect, ReflectEnum};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

/// A map a layer can paint.
pub struct MapKind {
	pub id: &'static str,
	pub label: &'static str,
	/// a colour, else one number
	pub color: bool,
	/// where nothing is painted
	pub empty: Vec4,
}
pub const MAPS: &[MapKind] = &[
	MapKind { id: "base_color", label: "Base Color", color: true, empty: Vec4::new(0.8, 0.8, 0.8, 1.0) },
	MapKind { id: "metallic", label: "Metallic", color: false, empty: Vec4::new(0.0, 0.0, 0.0, 1.0) },
	MapKind { id: "roughness", label: "Roughness", color: false, empty: Vec4::new(0.5, 0.5, 0.5, 1.0) },
	MapKind { id: "height", label: "Height", color: false, empty: Vec4::new(0.5, 0.5, 0.5, 1.0) },
	MapKind { id: "emission", label: "Emission", color: true, empty: Vec4::new(0.0, 0.0, 0.0, 1.0) },
	MapKind { id: "alpha", label: "Alpha", color: false, empty: Vec4::new(1.0, 1.0, 1.0, 1.0) },
];
pub fn map_kind(id: &str) -> Option<&'static MapKind> {
	MAPS.iter().find(|m| m.id == id)
}

/// Pixels in squares of `SIDE`, only where something was painted. Colours are 8 bit sRGB with straight alpha, numbers are
/// 16 bit with 16 bit alpha (little endian), masks have one byte.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Tiles(pub BTreeMap<u32, Buf<u8>>);
impl Tiles {
	pub const SIDE: u32 = 64;
	/// Key of the square at column x and row y.
	pub fn key(x: u32, y: u32) -> u32 {
		x | y << 16
	}
}

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LayerKind {
	#[default]
	Paint,
	Fill,
	Group,
}
/// What a layer does to one map.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct LayerMap {
	#[prop(readonly)]
	pub name: String,
	#[prop(label = "Active", desc = "Does the layer change this map?")]
	pub on: bool,
	#[prop(color, desc = "Value of a fill layer; numbers use the first component")]
	pub value: Vec4,
	#[prop(min = 0.0, max = 1.0)]
	pub opacity: f32,
	#[prop(desc = "Image that gives the values of a fill layer")]
	pub image: Id<Image>,
	#[prop(skip)]
	pub tiles: Tiles,
}
impl Default for LayerMap {
	fn default() -> Self {
		LayerMap { name: String::new(), on: true, value: Vec4::ONE, opacity: 1.0, image: Id::NONE, tiles: Tiles::default() }
	}
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct PaintLayer {
	pub name: String,
	#[prop(readonly)]
	pub kind: LayerKind,
	#[prop(desc = "Name of the group this layer is in; empty = none")]
	pub group: String,
	pub visible: bool,
	#[prop(min = 0.0, max = 1.0)]
	pub opacity: f32,
	pub blend: BlendMode,
	pub maps: Vec<LayerMap>,
	#[prop(desc = "Material whose colours a fill layer takes")]
	pub material: Id<Material>,
	#[prop(desc = "Size of the pattern of a fill layer", min = 0.001)]
	pub scale: f32,
	#[prop(desc = "Show the layer only where its mask is light")]
	pub masked: bool,
	#[prop(desc = "Mask where nothing was painted on it", min = 0.0, max = 1.0)]
	pub mask_value: f32,
	#[prop(skip)]
	pub mask: Tiles,
}
impl Default for PaintLayer {
	fn default() -> Self {
		PaintLayer {
			name: "Layer".into(),
			kind: LayerKind::Paint,
			group: String::new(),
			visible: true,
			opacity: 1.0,
			blend: BlendMode::Normal,
			maps: Vec::new(),
			material: Id::NONE,
			scale: 1.0,
			masked: false,
			mask_value: 1.0,
			mask: Tiles::default(),
		}
	}
}
/// A map of the set and the image with the result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect, Default)]
#[serde(default)]
pub struct SetMap {
	#[prop(readonly)]
	pub name: String,
	#[prop(readonly)]
	pub image: Id<Image>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct PaintSet {
	#[prop(readonly)]
	pub width: i32,
	#[prop(readonly)]
	pub height: i32,
	#[prop(desc = "UV map the layers are painted on; empty = the active one")]
	pub uv: String,
	#[prop(desc = "How far paint goes over the edges of UV islands, in pixels", min = 0, max = 64)]
	pub margin: i32,
	#[prop(desc = "How deep the height map looks in the normal map made from it")]
	pub depth: f32,
	pub maps: Vec<SetMap>,
	/// bottom to top
	pub layers: Vec<PaintLayer>,
	#[prop(desc = "Name of the layer that brushes work on")]
	pub active: String,
	#[prop(desc = "Brushes work on the mask of the layer")]
	pub edit_mask: bool,
	/// The set as it was when its images were made.
	#[prop(skip)]
	#[serde(skip)]
	pub made: Option<Arc<PaintSet>>,
}
impl Default for PaintSet {
	fn default() -> Self {
		PaintSet { width: 0, height: 0, uv: String::new(), margin: 8, depth: 4.0, maps: Vec::new(), layers: Vec::new(), active: String::new(), edit_mask: false, made: None }
	}
}
impl PaintSet {
	pub fn is_empty(&self) -> bool {
		self.maps.is_empty()
	}
	pub fn layer(&self, name: &str) -> Option<&PaintLayer> {
		self.layers.iter().find(|l| l.name == name)
	}
	pub fn image(&self, map: &str) -> Option<Id<Image>> {
		self.maps.iter().find(|m| m.name == map).map(|m| m.image)
	}
}
