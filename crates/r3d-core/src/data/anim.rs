//! Animation data: F-curves in actions, drivers, NLA. Evaluation lives in r3d-anim.
use crate::{Buf, Id, PropMap, Shared, datablock};
use r3d_derive::{Reflect, ReflectEnum};
use serde::{Deserialize, Serialize};

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Interp {
	Constant,
	Linear,
	#[default]
	Bezier,
	/// Monotone cubic through the keys: never overshoots, no handles to tune
	Monotone,
	Sine,
	Quad,
	Cubic,
	Quart,
	Quint,
	Expo,
	Circ,
	Back,
	Bounce,
	Elastic,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Easing {
	#[default]
	Auto,
	EaseIn,
	EaseOut,
	EaseInOut,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HandleType {
	Free,
	Aligned,
	Vector,
	Auto,
	#[default]
	AutoClamped,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Extrapolation {
	#[default]
	Constant,
	Linear,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CurveSpace {
	#[default]
	Linear,
	/// Interpolate the logarithm: even zooms, even exposure changes
	Log,
}

/// How the dope sheet draws a key, and what breakdown tools treat as a pose.
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum KeyKind {
	#[default]
	Keyframe,
	Breakdown,
	Extreme,
	Jitter,
	MovingHold,
	Generated,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Keyframe {
	#[prop(unit = "time")]
	pub frame: f64,
	pub value: f64,
	pub interp: Interp,
	pub easing: Easing,
	pub left_type: HandleType,
	pub right_type: HandleType,
	/// handles relative to the key: frames, value
	pub left_x: f64,
	pub left_y: f64,
	pub right_x: f64,
	pub right_y: f64,
	#[prop(desc = "Overshoot of the Back easing")]
	pub back: f32,
	pub amplitude: f32,
	pub period: f32,
	pub kind: KeyKind,
	pub selected: bool,
	pub selected_left: bool,
	pub selected_right: bool,
}
impl Default for Keyframe {
	fn default() -> Self {
		Keyframe {
			frame: 0.0,
			value: 0.0,
			interp: Interp::Bezier,
			easing: Easing::Auto,
			left_type: HandleType::AutoClamped,
			right_type: HandleType::AutoClamped,
			left_x: -1.0,
			left_y: 0.0,
			right_x: 1.0,
			right_y: 0.0,
			back: 1.70158,
			amplitude: 0.0,
			period: 0.0,
			kind: KeyKind::Keyframe,
			selected: false,
			selected_left: false,
			selected_right: false,
		}
	}
}
impl Keyframe {
	pub fn new(frame: f64, value: f64) -> Self {
		Keyframe { frame, value, ..Default::default() }
	}
	pub fn with(frame: f64, value: f64, interp: Interp) -> Self {
		Keyframe { frame, value, interp, ..Default::default() }
	}
}

/// Dense motion from a simulation, a capture or another program: linear between samples.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Samples {
	pub grid: Buf<f64>,
	pub values: Buf<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct FModifier {
	pub name: String,
	#[prop(desc = "cycles | noise | generator | function | envelope | limits | stepped | sine")]
	pub kind: String,
	pub mute: bool,
	#[prop(min = 0.0, max = 1.0)]
	pub influence: f32,
	pub params: PropMap,
}
impl Default for FModifier {
	fn default() -> Self {
		FModifier { name: "Modifier".into(), kind: "cycles".into(), mute: false, influence: 1.0, params: PropMap::new() }
	}
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct FCurve {
	/// property path inside the datablock that owns the action, component included: `location/0`
	#[prop(readonly)]
	pub path: String,
	pub group: String,
	pub mute: bool,
	pub locked: bool,
	pub selected: bool,
	#[prop(desc = "Not drawn in the graph editor")]
	pub hidden: bool,
	pub extrapolation: Extrapolation,
	pub space: CurveSpace,
	#[prop(desc = "Slope at the first key of a Monotone curve, as a share of the segment slope")]
	pub ease_start: f32,
	pub ease_end: f32,
	/// copied only when it is written to: an action may hold a million keys
	#[serde(with = "crate::keys")]
	pub keys: Shared<Keyframe>,
	pub modifiers: Vec<FModifier>,
	#[prop(skip)]
	pub samples: Option<Samples>,
}
impl Default for FCurve {
	fn default() -> Self {
		FCurve {
			path: String::new(),
			group: String::new(),
			mute: false,
			locked: false,
			selected: false,
			hidden: false,
			extrapolation: Extrapolation::Constant,
			space: CurveSpace::Linear,
			ease_start: 0.35,
			ease_end: 0.35,
			keys: Shared::default(),
			modifiers: Vec::new(),
			samples: None,
		}
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Action {
	pub name: String,
	pub curves: Vec<FCurve>,
	#[prop(desc = "Repeat over the frame range (walk cycles)")]
	pub cyclic: bool,
	pub use_range: bool,
	pub frame_start: f64,
	pub frame_end: f64,
	pub props: PropMap,
}
datablock!(Action, Action, actions);
impl Default for Action {
	fn default() -> Self {
		Action { name: "Action".into(), curves: Vec::new(), cyclic: false, use_range: false, frame_start: 0.0, frame_end: 0.0, props: PropMap::new() }
	}
}
impl Action {
	pub fn curve(&self, path: &str) -> Option<&FCurve> {
		self.curves.iter().find(|c| c.path == path)
	}
	pub fn curve_mut(&mut self, path: &str) -> &mut FCurve {
		let i = match self.curves.iter().position(|c| c.path == path) {
			Some(i) => i,
			None => {
				self.curves.push(FCurve { path: path.into(), ..Default::default() });
				self.curves.len() - 1
			}
		};
		&mut self.curves[i]
	}
	pub fn range(&self) -> Option<(f64, f64)> {
		if self.use_range {
			return Some((self.frame_start, self.frame_end));
		}
		let ends = |c: &FCurve| match &c.samples {
			Some(s) if !s.grid.is_empty() => Some((s.grid[0], s.grid[s.grid.len() - 1])),
			_ => Some((c.keys.first()?.frame, c.keys.last()?.frame)),
		};
		self.curves.iter().filter_map(ends).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
	}
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct DriverVar {
	pub name: String,
	/// full property path: `objects/Rig/rotation_euler/2`
	pub path: String,
	#[prop(desc = "property | distance | rotation_difference | transform")]
	pub kind: String,
	#[prop(desc = "Second object or bone of distance and rotation_difference")]
	pub other: String,
	#[prop(desc = "What `transform` reads: loc_x loc_y loc_z rot_x rot_y rot_z rot_w scale_x scale_y scale_z scale_avg swing_x swing_y swing_z twist_x twist_y twist_z")]
	pub channel: String,
	#[prop(desc = "Space of `transform`: world | transform (own channels, constraints left out) | local (constraints counted)")]
	pub space: String,
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Driver {
	/// driven property inside this datablock, component included
	pub path: String,
	#[prop(desc = "Expression over the variables, `frame` and `time`: sin(a) * 2 + b")]
	pub expression: String,
	pub vars: Vec<DriverVar>,
	pub mute: bool,
}

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum NlaBlend {
	#[default]
	Replace,
	Combine,
	Add,
	Subtract,
	Multiply,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum NlaExtend {
	#[default]
	Hold,
	HoldForward,
	Nothing,
}

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum NlaKind {
	/// Plays an action
	#[default]
	Clip,
	/// Blends from the strip before it to the strip after it
	Transition,
	/// Holds other strips
	Meta,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct NlaStrip {
	pub name: String,
	pub kind: NlaKind,
	#[prop(desc = "Strips inside a meta strip, in timeline frames")]
	pub strips: Vec<NlaStrip>,
	#[prop(desc = "Curves over timeline frames that take the place of `influence` and `time` (action frame)")]
	pub curves: Vec<FCurve>,
	pub action: Id<Action>,
	pub start: f64,
	pub end: f64,
	pub action_start: f64,
	pub action_end: f64,
	#[prop(min = 0.0001)]
	pub scale: f64,
	#[prop(min = 0.1)]
	pub repeat: f64,
	pub blend: NlaBlend,
	pub extend: NlaExtend,
	#[prop(min = 0.0, max = 1.0)]
	pub influence: f32,
	#[prop(min = 0.0)]
	pub blend_in: f64,
	#[prop(min = 0.0)]
	pub blend_out: f64,
	pub reversed: bool,
	pub mute: bool,
	pub selected: bool,
}
impl Default for NlaStrip {
	fn default() -> Self {
		NlaStrip {
			name: "Strip".into(),
			kind: NlaKind::Clip,
			strips: Vec::new(),
			curves: Vec::new(),
			action: Id::NONE,
			start: 1.0,
			end: 100.0,
			action_start: 1.0,
			action_end: 100.0,
			scale: 1.0,
			repeat: 1.0,
			blend: NlaBlend::Replace,
			extend: NlaExtend::Hold,
			influence: 1.0,
			blend_in: 0.0,
			blend_out: 0.0,
			reversed: false,
			mute: false,
			selected: false,
		}
	}
}
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct NlaTrack {
	pub name: String,
	pub mute: bool,
	pub solo: bool,
	pub locked: bool,
	pub strips: Vec<NlaStrip>,
}

/// Tweak mode: `AnimData::action` is the action of a strip, seen through the strip's timing.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct NlaTweak {
	pub track: String,
	pub strip: String,
	/// the active action from before
	pub stash: Id<Action>,
}

/// What drives the properties of a datablock.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct AnimData {
	pub action: Id<Action>,
	pub drivers: Vec<Driver>,
	#[prop(desc = "Tracks from bottom to top; the action plays on top of them")]
	pub nla: Vec<NlaTrack>,
	pub tweak: Option<NlaTweak>,
}
impl AnimData {
	pub fn is_empty(&self) -> bool {
		self.action == Id::NONE && self.drivers.is_empty() && self.nla.is_empty()
	}
}
