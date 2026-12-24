//! Scenes: what is rendered, when, how, and how the film responds.
use crate::buf::Shared;
use crate::{AnimData, Camera, Id, NodeTree, Object, PropMap, Strip, StripChannel, TreeKind, Value, World, datablock};
use glam::{Vec3, Vec4};
use r3d_derive::{Reflect, ReflectEnum};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Collection {
	pub name: String,
	pub objects: Vec<Id<Object>>,
	pub children: Vec<Id<Collection>>,
	pub hide_viewport: bool,
	pub hide_render: bool,
	pub hide_select: bool,
	#[prop(desc = "Colour tag in the outliner, 0 = none")]
	pub color_tag: i32,
	pub props: PropMap,
}
datablock!(Collection, Collection, collections);

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Engine {
	/// The path tracer with few samples, short light paths and the fast denoiser: a few frames a second at full size
	#[prop(label = "Realtime")]
	Realtime,
	#[default]
	#[prop(label = "Path Tracer")]
	PathTracer,
	#[prop(label = "Solid")]
	Solid,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FileFormat {
	#[default]
	Png,
	Png16,
	Jpeg,
	Exr,
	#[prop(label = "EXR Multilayer")]
	ExrMultilayer,
	Webp,
	#[prop(label = "MP4 (H.264)")]
	Mp4,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PixelFilter {
	Tent,
	Box,
	Gaussian,
	#[default]
	BlackmanHarris,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct RenderSettings {
	pub engine: Engine,
	#[prop(min = 1, max = 65536)]
	pub width: i32,
	#[prop(min = 1, max = 65536)]
	pub height: i32,
	#[prop(min = 1, max = 400, unit = "percent")]
	pub scale: i32,
	#[prop(desc = "Render only a part of the picture")]
	pub use_region: bool,
	#[prop(min = 0.0, max = 1.0, desc = "Left, top, width and height of the part, as shares of the picture")]
	pub region: Vec4,
	#[prop(desc = "Keep only the part instead of leaving the rest black")]
	pub crop_to_region: bool,
	#[prop(min = 1, max = 1048576, desc = "Samples per pixel of a final frame")]
	pub samples: i32,
	#[prop(min = 1, max = 1048576)]
	pub preview_samples: i32,
	#[prop(desc = "Stop early where the picture is clean; 0 = never")]
	pub noise_threshold: f32,
	#[prop(min = 0, max = 1024, desc = "How often light is thrown on after the first surface; 0 = direct light only")]
	pub max_bounces: i32,
	#[prop(min = 0, max = 1024)]
	pub diffuse_bounces: i32,
	#[prop(min = 0, max = 1024)]
	pub glossy_bounces: i32,
	#[prop(min = 0, max = 1024)]
	pub transmission_bounces: i32,
	#[prop(min = 0, max = 1024, desc = "How often light is scattered on inside smoke and fog; 0 is quick, clouds need more")]
	pub volume_bounces: i32,
	#[prop(min = 0.0, desc = "Brightest light a bounced ray may bring back; 0 = no limit")]
	pub clamp_indirect: f32,
	#[prop(min = 0.0)]
	pub clamp_direct: f32,
	#[prop(min = 0.0, max = 1.0, desc = "Roughness floor of later metal bounces: removes sparkle noise")]
	pub regularize: f32,
	#[prop(min = 0.0, max = 100.0, desc = "Blurs shiny and clear surfaces that light meets after it was scattered widely: bright spots behind glass and metal appear with much less noise; 0 = never")]
	pub filter_glossy: f32,
	#[prop(min = 0.0, desc = "Share of the world's side colour added where a path is cut off")]
	pub ambient_fill: f32,
	#[prop(unit = "length", min = 0.0, desc = "Distance a new ray starts off the surface")]
	pub ray_epsilon: f32,
	#[prop(desc = "Shadows on smooth surfaces follow the smooth form, not its flat triangles")]
	pub smooth_shadows: bool,
	pub filter: PixelFilter,
	#[prop(min = 0.01, max = 10.0, desc = "How far a pixel looks to each side, in pixels")]
	pub filter_width: f32,
	pub motion_blur: bool,
	#[prop(min = 0.0, max = 2.0, desc = "Open shutter, in frames")]
	pub shutter: f32,
	#[prop(min = -1.0, max = 1.0, desc = "-1 opens at the frame, 0 is centred, 1 ends at the frame")]
	pub shutter_position: f32,
	pub seed: i32,
	#[prop(desc = "New noise pattern every frame; off = still grain for slow motion")]
	pub animate_seed: bool,
	pub denoise: bool,
	pub transparent: bool,
	pub use_compositor: bool,
	pub use_sequencer: bool,
	#[prop(desc = "Folder or file; //name is next to the project")]
	pub output: String,
	#[prop(min = 1, max = 100, desc = "Quality of films, 1 to 100")]
	pub video_quality: i32,
	pub format: FileFormat,
	#[prop(min = 0, max = 100)]
	pub quality: i32,
	#[prop(desc = "Leave frames alone that are already on disk")]
	pub skip_existing: bool,
	#[prop(desc = "Several programs, graphics cards or computers make the pictures together: each claims a frame before it begins it, and leaves those alone that are on disk")]
	pub share: bool,
	#[prop(desc = "Extra pictures: albedo normal depth position motion object_index material_index emission ao cryptomatte")]
	pub passes: Vec<String>,
}
impl Default for RenderSettings {
	fn default() -> Self {
		RenderSettings {
			engine: Engine::PathTracer,
			width: 1920,
			height: 1080,
			scale: 100,
			use_region: false,
			region: Vec4::new(0.0, 0.0, 1.0, 1.0),
			crop_to_region: false,
			samples: 256,
			preview_samples: 32,
			noise_threshold: 0.0,
			max_bounces: 12,
			diffuse_bounces: 4,
			glossy_bounces: 4,
			transmission_bounces: 12,
			volume_bounces: 0,
			clamp_indirect: 14.0,
			clamp_direct: 0.0,
			regularize: 0.018,
			filter_glossy: 1.0,
			ambient_fill: 0.0,
			ray_epsilon: 0.0001,
			smooth_shadows: true,
			filter: PixelFilter::BlackmanHarris,
			filter_width: 1.5,
			motion_blur: false,
			shutter: 0.5,
			shutter_position: 0.0,
			seed: 0,
			animate_seed: true,
			denoise: true,
			transparent: false,
			use_compositor: true,
			use_sequencer: true,
			output: "//render/".into(),
			video_quality: 90,
			format: FileFormat::Png,
			quality: 90,
			skip_existing: false,
			share: false,
			passes: Vec::new(),
		}
	}
}

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ViewTransform {
	#[default]
	#[prop(label = "AgX")]
	Agx,
	/// AgX with the film controls below: slope, power, saturation, split tone, grain
	#[prop(label = "Film (AgX)")]
	Film,
	/// a short formula close to ACES 1
	#[prop(label = "ACES (fast)")]
	Aces,
	Filmic,
	#[prop(label = "Khronos PBR Neutral")]
	Neutral,
	Standard,
	Raw,
	#[prop(label = "ACES 1.3")]
	Aces13,
	#[prop(label = "ACES 2.0")]
	Aces2,
	/// stops round middle grey as colours
	#[prop(label = "False Color")]
	FalseColor,
}
/// Contrast and strength of colour before the view.
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GradeLook {
	#[default]
	None,
	VeryLowContrast,
	LowContrast,
	MediumLowContrast,
	MediumHighContrast,
	HighContrast,
	VeryHighContrast,
	Punchy,
	Greyscale,
}
/// The screen a picture is made for.
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DisplaySpace {
	#[default]
	#[prop(label = "sRGB")]
	Srgb,
	#[prop(label = "Display P3")]
	DisplayP3,
	#[prop(label = "Rec.1886 (television)")]
	Rec1886,
	#[prop(label = "P3-D65 Gamma 2.6")]
	P3D65,
	#[prop(label = "Rec.2020")]
	Rec2020,
	#[prop(label = "Rec.2100 PQ")]
	Rec2100Pq,
	#[prop(label = "Rec.2100 HLG")]
	Rec2100Hlg,
}

/// From scene light to picture: exposure, lens glow, film curve, tone, grain.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Grade {
	pub view: ViewTransform,
	pub look: GradeLook,
	pub display: DisplaySpace,
	#[prop(min = 100, max = 10000, unit = "nits", desc = "Brightest light of a PQ or HLG screen")]
	pub peak: f32,
	#[prop(unit = "stops")]
	pub exposure: f32,
	#[prop(unit = "stops", desc = "Slow exposure change on top, meant to be keyed")]
	pub iris: f32,
	pub gamma: f32,
	#[prop(min = 0.0)]
	pub slope: f32,
	#[prop(min = 0.0)]
	pub power: f32,
	#[prop(min = 0.0)]
	pub saturation: f32,
	#[prop(min = 0.0, desc = "Veiling glow round real highlights")]
	pub glow: f32,
	#[prop(min = 0.0)]
	pub glow_threshold: f32,
	#[prop(min = 0.0, max = 1.0)]
	pub vignette: f32,
	#[prop(desc = "Split tone: cool floor, warm shoulder")]
	pub tone: f32,
	#[prop(min = 0.0)]
	pub grain: f32,
	pub white_balance: bool,
	#[prop(unit = "temperature")]
	pub temperature: f32,
	pub tint: f32,
	#[prop(desc = "A .cube file")]
	pub lut: String,
	#[prop(desc = "What the table takes: empty = the finished picture, else a colour space such as logc3, acescct, slog3 or linear, and then the table takes the place of the view")]
	pub lut_space: String,
	#[prop(min = 0.0, max = 1.0)]
	pub lut_strength: f32,
	pub dither: bool,
}
impl Default for Grade {
	fn default() -> Self {
		Grade {
			view: ViewTransform::Agx,
			look: GradeLook::None,
			display: DisplaySpace::Srgb,
			peak: 1000.0,
			exposure: 0.0,
			iris: 0.0,
			gamma: 1.0,
			slope: 1.05,
			power: 1.22,
			saturation: 1.18,
			glow: 0.0,
			glow_threshold: 1.1,
			vignette: 0.0,
			tone: 0.0,
			grain: 0.0,
			white_balance: false,
			temperature: 6500.0,
			tint: 10.0,
			lut: String::new(),
			lut_space: String::new(),
			lut_strength: 1.0,
			dither: true,
		}
	}
}

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum UnitSystem {
	None,
	#[default]
	Metric,
	Imperial,
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Marker {
	pub name: String,
	pub frame: f64,
	#[prop(desc = "Switch to this camera at the marker")]
	pub camera: Id<Object>,
	pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Cursor {
	pub location: Vec3,
	pub rotation: Vec3,
}
impl Default for Cursor {
	fn default() -> Self {
		Cursor { location: Vec3::ZERO, rotation: Vec3::ZERO }
	}
}

/// Editing settings that belong to the scene: snapping, pivot, proportional editing, brushes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct ToolSettings {
	#[prop(desc = "median | bounds | cursor | individual | active")]
	pub pivot: String,
	#[prop(desc = "global | local | normal | gimbal | view | cursor | parent")]
	pub orientation: String,
	pub snap: bool,
	#[prop(desc = "increment | grid | vertex | edge | face | volume | edge_midpoint")]
	pub snap_to: String,
	#[prop(min = 0.0)]
	pub snap_increment: f32,
	#[prop(unit = "angle")]
	pub snap_angle: f32,
	pub proportional: bool,
	#[prop(desc = "smooth | sphere | root | inverse_square | sharp | linear | constant | random")]
	pub proportional_falloff: String,
	pub proportional_size: f32,
	pub proportional_connected: bool,
	pub auto_merge: bool,
	pub merge_distance: f32,
	pub auto_keyframe: bool,
	#[prop(desc = "Vertex, edge and face selection in edit mode")]
	pub select_vert: bool,
	pub select_edge: bool,
	pub select_face: bool,
	pub mirror_x: bool,
	pub mirror_y: bool,
	pub mirror_z: bool,
	#[prop(desc = "Brush settings by mode: sculpt, weight, texture, vertex, drawing")]
	pub brushes: PropMap,
	pub extra: PropMap,
}
impl Default for ToolSettings {
	fn default() -> Self {
		ToolSettings {
			pivot: "median".into(),
			orientation: "global".into(),
			snap: false,
			snap_to: "increment".into(),
			snap_increment: 1.0,
			snap_angle: 5f32.to_radians(),
			proportional: false,
			proportional_falloff: "smooth".into(),
			proportional_size: 1.0,
			proportional_connected: false,
			auto_merge: false,
			merge_distance: 0.0001,
			auto_keyframe: false,
			select_vert: true,
			select_edge: false,
			select_face: false,
			mirror_x: false,
			mirror_y: false,
			mirror_z: false,
			brushes: PropMap::new(),
			extra: PropMap::new(),
		}
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Scene {
	pub name: String,
	pub collection: Id<Collection>,
	pub camera: Id<Object>,
	pub world: Id<World>,
	pub active: Id<Object>,
	#[prop(unit = "time")]
	pub frame: f64,
	pub frame_start: i32,
	pub frame_end: i32,
	#[prop(min = 1)]
	pub frame_step: i32,
	#[prop(min = 0.01)]
	pub fps: f64,
	pub use_preview_range: bool,
	pub preview_start: i32,
	pub preview_end: i32,
	pub units: UnitSystem,
	#[prop(desc = "Metres per unit: 0.001 = one unit is a millimetre")]
	pub unit_scale: f64,
	pub gravity: Vec3,
	pub render: RenderSettings,
	pub grade: Grade,
	pub cursor: Cursor,
	pub tools: ToolSettings,
	pub markers: Vec<Marker>,
	pub compositor: NodeTree,
	#[prop(desc = "The video sequencer: films, sounds, scenes and titles cut together")]
	pub strips: Shared<Strip>,
	#[prop(desc = "Rows of the sequencer; the first entry is channel 1")]
	pub channels: Vec<StripChannel>,
	#[prop(desc = "Strip whose settings are shown")]
	pub active_strip: String,
	#[prop(desc = "Meta strip whose inside is being edited; empty = the whole edit")]
	pub open_meta: String,
	#[prop(min = 0.0, desc = "Loudness of everything that is heard")]
	pub volume: f32,
	#[prop(min = 1.0, desc = "Speed of sound in units of length per second, for speakers")]
	pub speed_of_sound: f32,
	#[prop(min = 0.0, desc = "How strongly speakers that come nearer or go away change their pitch: 1 as in nature, 0 not at all")]
	pub doppler: f32,
	#[prop(desc = "Settings of the realtime renderer")]
	pub realtime: PropMap,
	#[prop(desc = "Speed, substeps, frames and memory of the simulations")]
	pub simulation: PropMap,
	#[prop(skip)]
	pub anim: AnimData,
	pub props: PropMap,
}
datablock!(Scene, Scene, scenes);
impl Default for Scene {
	fn default() -> Self {
		Scene {
			name: "Scene".into(),
			collection: Id::NONE,
			camera: Id::NONE,
			world: Id::NONE,
			active: Id::NONE,
			frame: 1.0,
			frame_start: 1,
			frame_end: 250,
			frame_step: 1,
			fps: 30.0,
			use_preview_range: false,
			preview_start: 1,
			preview_end: 250,
			units: UnitSystem::Metric,
			unit_scale: 1.0,
			gravity: Vec3::new(0.0, 0.0, -9.81),
			render: RenderSettings::default(),
			grade: Grade::default(),
			cursor: Cursor::default(),
			tools: ToolSettings::default(),
			markers: Vec::new(),
			compositor: NodeTree::new(TreeKind::Compositor),
			strips: Shared::default(),
			channels: Vec::new(),
			active_strip: String::new(),
			open_meta: String::new(),
			volume: 1.0,
			speed_of_sound: 343.0,
			doppler: 1.0,
			realtime: PropMap::from([("samples".to_string(), Value::Int(16)), ("bounces".to_string(), Value::Int(4))]),
			simulation: PropMap::new(),
			anim: AnimData::default(),
			props: PropMap::from([("author".to_string(), Value::Str(String::new()))]),
		}
	}
}
#[allow(dead_code)]
fn _camera_is_object_data(_: Id<Camera>) {}
