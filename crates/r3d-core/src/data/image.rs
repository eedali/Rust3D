use crate::{AnimData, Buf, PropMap, Tracking, datablock};
use glam::Vec4;
use r3d_derive::{Reflect, ReflectEnum};
use serde::{Deserialize, Serialize};

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ColorSpace {
	#[default]
	#[prop(label = "sRGB")]
	Srgb,
	#[prop(label = "Linear Rec.709")]
	Linear,
	#[prop(label = "Non-Color")]
	Data,
	#[prop(label = "ACEScg")]
	Acescg,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ImageSource {
	#[default]
	File,
	Generated,
	Sequence,
	Movie,
	Tiled,
	Render,
}

/// Pixels of an image, rows from top to bottom.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pixels {
	None,
	/// RGBA, 8 bit, in the image's colour space
	U8(Buf<u8>),
	/// RGBA, 32 bit float, linear
	F32(Buf<f32>),
}

#[derive(Clone, Debug, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Image {
	pub name: String,
	pub path: String,
	pub source: ImageSource,
	pub color_space: ColorSpace,
	#[prop(readonly)]
	pub width: i32,
	#[prop(readonly)]
	pub height: i32,
	#[prop(color, desc = "Fill of a generated image")]
	pub generated_color: Vec4,
	#[prop(desc = "Keep the pixels inside the project file")]
	pub packed: bool,
	pub premultiplied: bool,
	#[prop(desc = "Painted since the last save")]
	pub dirty: bool,
	#[prop(skip)]
	pub pixels: Pixels,
	/// UDIM tiles beside 1001
	pub tiles: Vec<i32>,
	#[prop(desc = "Frame of the scene that shows the first picture of a film or of numbered pictures")]
	pub frame_start: i32,
	#[prop(desc = "Pictures of the film, or numbered pictures")]
	pub frame_count: i32,
	#[prop(desc = "Begin again after the last picture")]
	pub cyclic: bool,
	#[prop(desc = "Points followed through the film, and the camera that took it")]
	#[serde(skip_serializing_if = "Tracking::is_empty")]
	pub tracking: Tracking,
	#[prop(skip)]
	pub anim: AnimData,
	pub props: PropMap,
}
datablock!(Image, Image, images);
impl Default for Image {
	fn default() -> Self {
		Image {
			name: "Image".into(),
			path: String::new(),
			source: ImageSource::File,
			color_space: ColorSpace::Srgb,
			width: 0,
			height: 0,
			generated_color: Vec4::new(0.0, 0.0, 0.0, 1.0),
			packed: false,
			premultiplied: false,
			dirty: false,
			pixels: Pixels::None,
			tiles: Vec::new(),
			frame_start: 1,
			frame_count: 1,
			cyclic: false,
			tracking: Tracking::default(),
			anim: AnimData::default(),
			props: PropMap::new(),
		}
	}
}
