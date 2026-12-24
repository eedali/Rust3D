use crate::{AnimData, Buf, PropMap, datablock};
use r3d_derive::Reflect;
use serde::{Deserialize, Serialize};

/// A sound file. An object with a sound as its data is a speaker: it is heard from the place of the camera.
#[derive(Clone, Debug, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Sound {
	pub name: String,
	pub path: String,
	#[prop(readonly)]
	pub sample_rate: i32,
	#[prop(readonly)]
	pub channels: i32,
	/// interleaved samples once loaded
	#[prop(skip)]
	#[serde(skip)]
	pub samples: Buf<f32>,
	#[prop(min = 0.0, desc = "Loudness of the speaker at its distance")]
	pub volume: f32,
	#[prop(desc = "The speaker is silent")]
	pub mute: bool,
	#[prop(min = 0.01, max = 100.0, desc = "Speed of the sound: 2 is an octave higher. The value at the beginning counts; keys on it do nothing")]
	pub pitch: f32,
	#[prop(desc = "Frames at which the sound begins, one after another or on top of each other")]
	pub starts: Vec<f32>,
	#[prop(desc = "Begin again at the end, from the first start on")]
	pub cyclic: bool,
	#[prop(unit = "length", min = 0.0, desc = "Up to this distance it is as loud as it gets; twice as far it has half the loudness")]
	pub distance: f32,
	#[prop(unit = "length", min = 0.0, desc = "Farther away it does not get quieter any more")]
	pub max_distance: f32,
	#[prop(min = 0.0, desc = "How fast it gets quieter with the distance: 0 not at all, 1 as in the open air")]
	pub falloff: f32,
	#[prop(unit = "angle", min = 0.0, max = std::f32::consts::TAU, desc = "Full width of the cone in which it is loud. It speaks along its -Z axis, as cameras look")]
	pub cone_inner: f32,
	#[prop(unit = "angle", min = 0.0, max = std::f32::consts::TAU, desc = "Full width of the cone outside of which it is as quiet as it gets")]
	pub cone_outer: f32,
	#[prop(min = 0.0, max = 1.0, desc = "What is left of the loudness outside of the cone")]
	pub cone_volume: f32,
	pub display_size: f32,
	#[prop(skip)]
	pub anim: AnimData,
	pub props: PropMap,
}
datablock!(Sound, Sound, sounds);
impl Default for Sound {
	fn default() -> Self {
		Sound {
			name: "Sound".into(),
			path: String::new(),
			sample_rate: 0,
			channels: 0,
			samples: Buf::default(),
			volume: 1.0,
			mute: false,
			pitch: 1.0,
			starts: vec![1.0],
			cyclic: false,
			distance: 1.0,
			max_distance: 1e6,
			falloff: 1.0,
			cone_inner: std::f32::consts::TAU,
			cone_outer: std::f32::consts::TAU,
			cone_volume: 0.0,
			display_size: 1.0,
			anim: AnimData::default(),
			props: PropMap::new(),
		}
	}
}
