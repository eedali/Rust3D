//! What is known about a film: points followed through its pictures, the camera that took it.
use crate::Shared;
use glam::{Mat4, Vec2, Vec3, Vec4};
use r3d_derive::{Reflect, ReflectEnum};
use serde::{Deserialize, Serialize};

/// How the surroundings of a point may change from picture to picture.
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TrackModel {
	/// it only moves
	Location,
	LocationRotation,
	LocationScale,
	/// it moves, turns and grows
	#[default]
	LocationRotationScale,
	/// and is slanted
	Affine,
}
/// What the point is compared with.
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TrackMatch {
	/// How it looked where it was set; it cannot drift away
	#[default]
	Start,
	/// How it looked in the picture before; it survives large changes
	Previous,
}
/// Where a point is in one picture.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TrackMarker {
	/// picture of the film, the first is 1
	pub frame: i32,
	/// share of the width from the left and of the height from the bottom
	pub at: Vec2,
	/// how its surroundings are turned and stretched against the first: x and y axis
	pub shape: Vec4,
	/// set by hand: what follows is compared with this one
	pub key: bool,
	/// the point cannot be seen here
	pub off: bool,
}
impl TrackMarker {
	pub fn new(frame: i32, at: Vec2) -> Self {
		TrackMarker { frame, at, shape: Vec4::new(1.0, 0.0, 0.0, 1.0), key: true, off: false }
	}
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Track {
	pub name: String,
	/// ordered by frame
	#[prop(skip)]
	pub markers: Shared<TrackMarker>,
	#[prop(min = 5.0, max = 201.0, desc = "Edge of the square round the point that is compared, in pixels")]
	pub pattern: f32,
	#[prop(min = 5.0, max = 1001.0, desc = "How far it may move from one picture to the next, in pixels")]
	pub search: f32,
	pub model: TrackModel,
	#[prop(desc = "What the point is compared with: how it looked at the start, or in the picture before")]
	pub compare: TrackMatch,
	#[prop(min = 0.0, max = 1.0, desc = "It stops when it looks less alike than this")]
	pub least: f32,
	#[prop(min = 0.0, max = 1.0, desc = "How much it counts when the camera is worked out")]
	pub weight: f32,
	#[prop(color)]
	pub color: Vec3,
	pub selected: bool,
	pub locked: bool,
	pub hide: bool,
	#[prop(readonly, desc = "The place of the point in the scene is known")]
	pub solved: bool,
	#[prop(readonly)]
	pub place: Vec3,
	#[prop(readonly, desc = "Mean distance between where it is and where it should be, in pixels")]
	pub error: f32,
}
impl Default for Track {
	fn default() -> Self {
		Track { name: "Track".into(), markers: Default::default(), pattern: 21.0, search: 71.0, model: TrackModel::default(), compare: TrackMatch::default(), least: 0.75, weight: 1.0, color: Vec3::new(1.0, 0.6, 0.1), selected: false, locked: false, hide: false, solved: false, place: Vec3::ZERO, error: 0.0 }
	}
}
impl Track {
	/// The marker of a picture, if there is one that can be seen.
	pub fn at(&self, frame: i32) -> Option<&TrackMarker> {
		self.markers.binary_search_by_key(&frame, |m| m.frame).ok().map(|i| &self.markers[i]).filter(|m| !m.off)
	}
	pub fn set(&mut self, m: TrackMarker) {
		match self.markers.binary_search_by_key(&m.frame, |m| m.frame) {
			Ok(i) => self.markers[i] = m,
			Err(i) => self.markers.insert(i, m),
		}
	}
	/// First and last picture it is seen in, and in how many.
	pub fn span(&self) -> Option<(i32, i32, usize)> {
		let mut l = self.markers.iter().filter(|m| !m.off).map(|m| m.frame);
		let first = l.next()?;
		let n = 1 + l.clone().count();
		Some((first, l.next_back().unwrap_or(first), n))
	}
}
/// Camera of one picture.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct FilmCamera {
	pub frame: i32,
	/// camera to world; looks along -Z
	pub matrix: Mat4,
	/// mean, in pixels
	pub error: f32,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Tracking {
	#[prop(desc = "Points followed through the film")]
	pub tracks: Shared<Track>,
	#[prop(min = 0.1, max = 1000.0, desc = "Width of the sensor of the film camera in millimetres")]
	pub sensor_width: f32,
	#[prop(min = 0.1, max = 10000.0, desc = "Focal length in millimetres")]
	pub lens: f32,
	#[prop(desc = "Where the lens points to, from the middle of the picture to the right and up, in shares of its width")]
	pub center: Vec2,
	#[prop(desc = "Distortion of the lens: how lines bend away from the middle, by the second, fourth and sixth power")]
	pub distortion: Vec3,
	/// ordered by frame
	#[prop(skip)]
	pub cameras: Shared<FilmCamera>,
	#[prop(readonly, desc = "Mean distance between where the points are and where they should be, in pixels")]
	pub error: f32,
	#[prop(readonly)]
	pub solved: bool,
	#[prop(desc = "Name of the track whose settings are shown")]
	pub active: String,
}
impl Default for Tracking {
	fn default() -> Self {
		Tracking { tracks: Default::default(), sensor_width: 36.0, lens: 35.0, center: Vec2::ZERO, distortion: Vec3::ZERO, cameras: Default::default(), error: 0.0, solved: false, active: String::new() }
	}
}
impl Tracking {
	pub fn is_empty(&self) -> bool {
		*self == Tracking::default()
	}
	pub fn find(&self, name: &str) -> Option<usize> {
		self.tracks.iter().position(|t| t.name == name)
	}
	pub fn camera(&self, frame: i32) -> Option<&FilmCamera> {
		self.cameras.binary_search_by_key(&frame, |c| c.frame).ok().map(|i| &self.cameras[i])
	}
}
