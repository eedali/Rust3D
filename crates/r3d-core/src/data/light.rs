//! Lights and the world around the scene.
use crate::{AnimData, Id, Image, NodeTree, PropMap, TreeKind, datablock};
use glam::Vec3;
use r3d_derive::{Reflect, ReflectEnum};
use serde::{Deserialize, Serialize};

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LightKind {
	#[default]
	Point,
	Sun,
	Spot,
	Area,
	/// Studio silk: a feathered soft box that lights and reflects but never blocks or shows itself to the lens
	Card,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum AreaShape {
	#[default]
	Rectangle,
	Disk,
}

#[derive(Clone, Debug, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Light {
	pub name: String,
	pub kind: LightKind,
	#[prop(color)]
	pub color: Vec3,
	#[prop(desc = "Use a black body colour instead")]
	pub use_temperature: bool,
	#[prop(unit = "temperature", min = 800.0, max = 20000.0)]
	pub temperature: f32,
	#[prop(unit = "power", min = 0.0, desc = "Watts for point, spot and area; W/m2 for sun; radiance for card")]
	pub power: f32,
	#[prop(desc = "Extra power in stops")]
	pub exposure: f32,
	#[prop(unit = "length", min = 0.0, desc = "Size of the source of point and spot; soft shadows")]
	pub radius: f32,
	#[prop(desc = "Point and spot: a disc that always faces what it lights, so that nothing near the lamp burns out; off = a ball")]
	pub soft_falloff: bool,
	#[prop(unit = "angle", min = 0.0, desc = "Apparent size of the sun")]
	pub angle: f32,
	pub shape: AreaShape,
	#[prop(unit = "length", min = 0.0, desc = "Full width of area and card")]
	pub size_x: f32,
	#[prop(unit = "length", min = 0.0)]
	pub size_y: f32,
	#[prop(desc = "Area: does not shine, but marks an opening through which the light of the world comes in: less noise indoors")]
	pub portal: bool,
	#[prop(unit = "angle", min = 0.0)]
	pub spread: f32,
	#[prop(unit = "angle", min = 0.0)]
	pub spot_size: f32,
	#[prop(min = 0.0, max = 1.0)]
	pub spot_blend: f32,
	#[prop(min = 0.0, max = 1.0, desc = "Card: soft share of the edge")]
	pub feather: f32,
	#[prop(min = 0.0, max = 1.0, desc = "Card: hotter in the middle, like silk with a head behind it")]
	pub core: f32,
	pub cast_shadow: bool,
	pub visible_camera: bool,
	#[prop(min = 0.0)]
	pub diffuse_factor: f32,
	#[prop(min = 0.0)]
	pub specular_factor: f32,
	#[prop(min = 0.0)]
	pub volume_factor: f32,
	pub display_size: f32,
	/// shapes the light: what `output_light` gets is multiplied onto it. Empty = nothing to do
	pub nodes: NodeTree,
	#[prop(skip)]
	pub anim: AnimData,
	pub props: PropMap,
}
datablock!(Light, Light, lights);
impl Default for Light {
	fn default() -> Self {
		Light {
			name: "Light".into(),
			kind: LightKind::Point,
			color: Vec3::ONE,
			use_temperature: false,
			temperature: 6500.0,
			power: 100.0,
			exposure: 0.0,
			radius: 0.1,
			soft_falloff: true,
			angle: 0.00918,
			shape: AreaShape::Rectangle,
			size_x: 1.0,
			size_y: 1.0,
			portal: false,
			spread: std::f32::consts::PI,
			spot_size: 0.785,
			spot_blend: 0.15,
			feather: 0.5,
			core: 1.0,
			cast_shadow: true,
			visible_camera: false,
			diffuse_factor: 1.0,
			specular_factor: 1.0,
			volume_factor: 1.0,
			display_size: 1.0,
			nodes: NodeTree::new(TreeKind::Shader),
			anim: AnimData::default(),
			props: PropMap::new(),
		}
	}
}
impl Light {
	pub fn tint(&self) -> Vec3 {
		let c = if self.use_temperature { self.color * blackbody(self.temperature) } else { self.color };
		c * self.exposure.exp2()
	}
}

/// Colour of a black body in linear Rec.709, luminance 1 (fit of the Planckian locus by Kang et al. 2002).
pub fn blackbody(k: f32) -> Vec3 {
	let t = 1000.0 / k.clamp(1667.0, 25000.0) as f64;
	let x = if k < 4000.0 {
		-0.2661239 * t * t * t - 0.2343589 * t * t + 0.8776956 * t + 0.179910
	} else {
		-3.0258469 * t * t * t + 2.1070379 * t * t + 0.2226347 * t + 0.240390
	};
	let y = if k < 2222.0 {
		-1.1063814 * x * x * x - 1.34811020 * x * x + 2.18555832 * x - 0.20219683
	} else if k < 4000.0 {
		-0.9549476 * x * x * x - 1.37418593 * x * x + 2.09137015 * x - 0.16748867
	} else {
		3.0817580 * x * x * x - 5.87338670 * x * x + 3.75112997 * x - 0.37001483
	};
	let (xx, zz) = (x / y, (1.0 - x - y) / y);
	let c = Vec3::new(
		(3.2404542 * xx - 1.5371385 - 0.4985314 * zz) as f32,
		(-0.9692660 * xx + 1.8760108 + 0.0415560 * zz) as f32,
		(0.0556434 * xx - 0.2040259 + 1.0572252 * zz) as f32,
	)
	.max(Vec3::ZERO);
	c / c.dot(Vec3::new(0.2126, 0.7152, 0.0722))
}

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WorldKind {
	#[default]
	Color,
	/// Top, side and low colours, plus a separate backdrop that only the lens sees
	Studio,
	Hdri,
	/// Sun and sky model
	Sky,
	Nodes,
}

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MistFalloff {
	#[default]
	Quadratic,
	Linear,
	InverseQuadratic,
}
#[derive(Clone, Debug, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct World {
	pub name: String,
	pub kind: WorldKind,
	#[prop(color)]
	pub color: Vec3,
	#[prop(min = 0.0)]
	pub strength: f32,
	#[prop(color)]
	pub top: Vec3,
	#[prop(color)]
	pub side: Vec3,
	#[prop(color)]
	pub low: Vec3,
	#[prop(desc = "The lens sees the backdrop colour instead of the light")]
	pub use_backdrop: bool,
	#[prop(color)]
	pub backdrop: Vec3,
	#[prop(desc = "Backdrop gets lighter upwards")]
	pub backdrop_tilt: f32,
	#[prop(min = 0.0, desc = "Soft pool of light on the backdrop behind the subject")]
	pub halo: f32,
	pub image: Id<Image>,
	#[prop(unit = "angle")]
	pub rotation: f32,
	#[prop(unit = "angle")]
	pub sun_elevation: f32,
	#[prop(unit = "angle")]
	pub sun_rotation: f32,
	#[prop(min = 0.0)]
	pub sun_intensity: f32,
	#[prop(min = 1.0, max = 10.0)]
	pub turbidity: f32,
	#[prop(min = 0.0, desc = "Density of an even haze in the whole scene")]
	pub fog_density: f32,
	#[prop(color)]
	pub fog_color: Vec3,
	#[prop(min = -0.99, max = 0.99)]
	pub fog_anisotropy: f32,
	#[prop(unit = "length", min = 0.0, desc = "The mist pass is 0 up to here")]
	pub mist_start: f32,
	#[prop(unit = "length", min = 0.0, desc = "Length over which it rises to 1")]
	pub mist_depth: f32,
	pub mist_falloff: MistFalloff,
	#[prop(unit = "length", min = 0.0, desc = "How far the open sky pass looks for things in the way")]
	pub ao_distance: f32,
	#[prop(desc = "Name under which the light of the world can be a picture of its own: pass `group:Name`")]
	pub light_group: String,
	pub nodes: NodeTree,
	#[prop(skip)]
	pub anim: AnimData,
	pub props: PropMap,
}
datablock!(World, World, worlds);
impl Default for World {
	fn default() -> Self {
		World {
			name: "World".into(),
			kind: WorldKind::Color,
			color: Vec3::splat(0.05),
			strength: 1.0,
			top: Vec3::splat(0.075),
			side: Vec3::splat(0.075),
			low: Vec3::splat(0.07),
			use_backdrop: false,
			backdrop: Vec3::new(0.018, 0.022, 0.03),
			backdrop_tilt: 0.0,
			halo: 0.0,
			image: Id::NONE,
			rotation: 0.0,
			sun_elevation: 0.7,
			sun_rotation: 0.0,
			sun_intensity: 1.0,
			turbidity: 2.2,
			fog_density: 0.0,
			fog_color: Vec3::ONE,
			fog_anisotropy: 0.0,
			mist_start: 5.0,
			mist_depth: 25.0,
			mist_falloff: MistFalloff::Quadratic,
			ao_distance: 10.0,
			light_group: String::new(),
			nodes: NodeTree::new(TreeKind::Shader),
			anim: AnimData::default(),
			props: PropMap::new(),
		}
	}
}
