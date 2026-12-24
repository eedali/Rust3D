//! The video sequencer: films, pictures, sounds and scenes cut together on channels. What a strip shows lies in its
//! fields; what only its kind has (text, a wipe's angle) in `params`, described by `DefKind::Strip`.
use crate::{BlendMode, Drawing, Id, Modifier, Object, PropMap, Scene, Sound};
use glam::{Vec2, Vec4};
use r3d_derive::{Reflect, ReflectEnum};
use serde::{Deserialize, Serialize};

/// How a picture of another size is put into the frame.
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StripFit {
	/// All of it shows
	#[default]
	Fit,
	/// It covers the frame
	Fill,
	Stretch,
	/// Pixel for pixel
	Original,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum StripFilter {
	/// Averages when smaller, smooth when larger
	#[default]
	Auto,
	Nearest,
	Linear,
	Cubic,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FadeCurve {
	#[default]
	Linear,
	Smooth,
	/// Two sounds that fade into each other stay equally loud
	ConstantPower,
}

/// At `at` frames after the beginning of the strip its source is at frame `source`; between keys it runs evenly.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct RetimeKey {
	#[prop(desc = "Frames after the beginning of the strip")]
	pub at: f64,
	#[prop(desc = "Frame of the source")]
	pub source: f64,
	#[prop(min = 0.0, desc = "Frames before and after the key over which the speed changes gradually")]
	pub ease: f64,
	pub selected: bool,
}

/// One strip of the video sequencer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Strip {
	pub name: String,
	#[prop(readonly, desc = "movie, image, images, sound, scene, drawing, color, text, adjustment, meta, or an effect such as cross, wipe, blur")]
	pub kind: String,
	#[prop(min = 1, desc = "Row; higher ones lie over lower ones")]
	pub channel: i32,
	#[prop(desc = "Name of the meta strip this one is in")]
	pub meta: String,
	#[prop(desc = "First frame it shows")]
	pub start: f64,
	#[prop(min = 1.0, desc = "Frames it lasts")]
	pub length: f64,
	#[prop(desc = "Frames of the source hidden before its beginning")]
	pub offset: f64,
	#[prop(min = 0.0, desc = "Frames the source has; 0 = no end")]
	pub source_length: f64,
	#[prop(min = 0.0, desc = "Frames at the beginning of the source that a hard cut took away")]
	pub source_first: f64,
	#[prop(min = -100.0, max = 100.0, desc = "2 = twice as fast, negative = backwards")]
	pub speed: f64,
	#[prop(desc = "Changes of speed; they replace offset and speed")]
	pub retime: Vec<RetimeKey>,
	#[prop(min = 1.0, desc = "Show only every so many frames")]
	pub strobe: f64,
	#[prop(desc = "File; //name is next to the project. Numbered pictures: name_####.png")]
	pub path: String,
	pub scene: Id<Scene>,
	#[prop(desc = "Camera of a scene strip; empty = the camera of the scene")]
	pub camera: Id<Object>,
	pub drawing: Id<Drawing>,
	pub sound: Id<Sound>,
	#[prop(desc = "Names of the strips an effect works on")]
	pub sources: Vec<String>,
	pub mute: bool,
	pub locked: bool,
	pub selected: bool,
	pub selected_left: bool,
	pub selected_right: bool,
	#[prop(min = 0, desc = "Strips with the same number are selected and moved together; 0 = by itself")]
	pub link: i32,
	#[prop(min = 0, max = 9, desc = "Colour of the strip in the timeline; 0 = by kind")]
	pub tag: i32,
	#[prop(min = 0.0, max = 1.0)]
	pub opacity: f32,
	#[prop(desc = "How it mixes with the channels below")]
	pub blend: BlendMode,
	#[prop(min = 0.0, desc = "Frames until it is fully there; for sounds too")]
	pub fade_in: f64,
	#[prop(min = 0.0)]
	pub fade_out: f64,
	pub fade_curve: FadeCurve,
	pub fit: StripFit,
	pub filter: StripFilter,
	#[prop(desc = "Pixels of the final picture, to the right and up")]
	pub position: Vec2,
	pub scale: Vec2,
	#[prop(unit = "angle")]
	pub rotation: f32,
	#[prop(desc = "Point it turns and grows round, as a share of the picture from its lower left corner")]
	pub pivot: Vec2,
	pub mirror_x: bool,
	pub mirror_y: bool,
	#[prop(min = 0.0, desc = "Pixels of the source cut off at the left, right, bottom and top")]
	pub crop: Vec4,
	#[prop(min = 0.0, max = 4.0)]
	pub saturation: f32,
	#[prop(min = 0.0, desc = "Brightness")]
	pub gain: f32,
	#[prop(min = 0.0)]
	pub volume: f32,
	#[prop(min = -1.0, max = 1.0)]
	pub pan: f32,
	#[prop(desc = "Sounds keep their pitch at other speeds")]
	pub keep_pitch: bool,
	#[prop(unit = "time", desc = "Seconds the sound comes later, to bring it in time with the picture")]
	pub delay: f32,
	pub params: PropMap,
	pub modifiers: Vec<Modifier>,
}
impl Default for Strip {
	fn default() -> Self {
		Strip {
			name: "Strip".into(),
			kind: "color".into(),
			channel: 1,
			meta: String::new(),
			start: 1.0,
			length: 30.0,
			offset: 0.0,
			source_length: 0.0,
			source_first: 0.0,
			speed: 1.0,
			retime: Vec::new(),
			strobe: 1.0,
			path: String::new(),
			scene: Id::NONE,
			camera: Id::NONE,
			drawing: Id::NONE,
			sound: Id::NONE,
			sources: Vec::new(),
			mute: false,
			locked: false,
			selected: false,
			selected_left: false,
			selected_right: false,
			link: 0,
			tag: 0,
			opacity: 1.0,
			blend: BlendMode::Normal,
			fade_in: 0.0,
			fade_out: 0.0,
			fade_curve: FadeCurve::Linear,
			fit: StripFit::Fit,
			filter: StripFilter::Auto,
			position: Vec2::ZERO,
			scale: Vec2::ONE,
			rotation: 0.0,
			pivot: Vec2::splat(0.5),
			mirror_x: false,
			mirror_y: false,
			crop: Vec4::ZERO,
			saturation: 1.0,
			gain: 1.0,
			volume: 1.0,
			pan: 0.0,
			keep_pitch: false,
			delay: 0.0,
			params: PropMap::new(),
			modifiers: Vec::new(),
		}
	}
}
impl Strip {
	/// First frame after it.
	pub fn end(&self) -> f64 {
		self.start + self.length
	}
}

/// Settings of a row of the sequencer: the first entry is channel 1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct StripChannel {
	pub name: String,
	pub mute: bool,
	pub lock: bool,
	#[prop(min = 0.0, desc = "Loudness of all sounds in it")]
	pub volume: f32,
}
impl Default for StripChannel {
	fn default() -> Self {
		StripChannel { name: String::new(), mute: false, lock: false, volume: 1.0 }
	}
}
