//! 2D drawings: layers of keyframed strokes, vector shapes and text, placed in 3D like any other object.
use crate::reflect::{PropInfo, PropKind, Reflect as Reflected};
use crate::{AnimData, Buf, Easing, Id, Image, Interp, Material, Modifier, Object, PropError, PropMap, Value, datablock};
use glam::{Vec2, Vec3, Vec4};
use r3d_derive::{Reflect, ReflectEnum};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

/// Copied only when written to. A drawing with thousands of frames is cloned by every undo step and every evaluated
/// frame; this way only the frame that changes is.
#[derive(Clone, Default, PartialEq)]
pub struct Shared<T>(Arc<T>);
impl<T> Shared<T> {
	pub fn new(t: T) -> Self {
		Shared(Arc::new(t))
	}
	/// Address of the storage: equal means unchanged.
	pub fn key(&self) -> usize {
		Arc::as_ptr(&self.0) as usize
	}
	pub fn same(&self, o: &Self) -> bool {
		Arc::ptr_eq(&self.0, &o.0)
	}
}
impl<T: Clone> Shared<T> {
	pub fn take(self) -> T {
		Arc::try_unwrap(self.0).unwrap_or_else(|a| (*a).clone())
	}
}
impl<T> From<T> for Shared<T> {
	fn from(t: T) -> Self {
		Shared::new(t)
	}
}
impl<T> Deref for Shared<T> {
	type Target = T;
	fn deref(&self) -> &T {
		&self.0
	}
}
impl<T: Clone> DerefMut for Shared<T> {
	fn deref_mut(&mut self) -> &mut T {
		Arc::make_mut(&mut self.0)
	}
}
impl<T: std::fmt::Debug> std::fmt::Debug for Shared<T> {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		self.0.fmt(f)
	}
}
impl<T: Serialize> Serialize for Shared<T> {
	fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
		self.0.serialize(s)
	}
}
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Shared<T> {
	fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
		T::deserialize(d).map(Shared::new)
	}
}
impl<T: Reflected + Clone> Reflected for Shared<T> {
	fn kind(&self) -> PropKind {
		self.0.kind()
	}
	fn value(&self) -> Value {
		self.0.value()
	}
	fn assign(&mut self, v: &Value) -> Result<(), PropError> {
		Arc::make_mut(&mut self.0).assign(v)
	}
	fn child(&self, key: &str) -> Option<&dyn Reflected> {
		self.0.child(key)
	}
	fn child_mut(&mut self, key: &str) -> Option<&mut dyn Reflected> {
		// a miss must not copy
		self.0.child(key)?;
		Arc::make_mut(&mut self.0).child_mut(key)
	}
	fn fields(&self) -> Vec<PropInfo> {
		self.0.fields()
	}
}

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BlendMode {
	#[default]
	Normal,
	Multiply,
	Screen,
	Overlay,
	Add,
	Subtract,
	Darken,
	Lighten,
	ColorDodge,
	ColorBurn,
	HardLight,
	SoftLight,
	Difference,
	Exclusion,
	Hue,
	Saturation,
	Color,
	Luminosity,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CapStyle {
	#[default]
	Round,
	Butt,
	Square,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum JoinStyle {
	#[default]
	Round,
	Miter,
	Bevel,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FrameKind {
	#[default]
	Keyframe,
	Breakdown,
	Extreme,
	Jitter,
	MovingHold,
}

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FillRule {
	/// Inside where the outline winds round
	#[default]
	#[prop(label = "Non-Zero")]
	NonZero,
	/// Overlaps become holes
	#[prop(label = "Even-Odd")]
	EvenOdd,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PaintKind {
	/// The plain colour of the stroke or fill
	#[default]
	Solid,
	Linear,
	Radial,
	Conic,
	Image,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Spread {
	#[default]
	Pad,
	Repeat,
	Reflect,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ColorMix {
	/// Even to the eye: no grey or dark middle between two strong colours
	#[default]
	Oklab,
	#[prop(label = "sRGB")]
	Srgb,
	/// Like light
	Linear,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum LoopMode {
	#[default]
	None,
	Loop,
	PingPong,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DrawingShading {
	/// Painted over the render with its own colours
	#[default]
	Ink,
	/// Becomes a surface in the scene: takes light and casts shadows
	Surface,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct GradientStop {
	#[prop(min = 0.0, max = 1.0)]
	pub position: f32,
	#[prop(color)]
	pub color: Vec4,
}
impl Default for GradientStop {
	fn default() -> Self {
		GradientStop { position: 0.0, color: Vec4::ONE }
	}
}
/// What fills a shape or a line besides a plain colour. Three handles place it: `start`, `end` and `side`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Paint {
	pub kind: PaintKind,
	pub stops: Vec<GradientStop>,
	#[prop(desc = "Start of a linear gradient, centre of a radial or conic one, lower left corner of an image")]
	pub start: Vec2,
	#[prop(desc = "End, edge, or lower right corner")]
	pub end: Vec2,
	#[prop(desc = "From the start to the third handle: the other radius of an ellipse, the left edge of an image. 0 = square to the end")]
	pub side: Vec2,
	#[prop(desc = "Bright spot of a radial gradient, away from the centre, in radii")]
	pub focus: Vec2,
	#[prop(desc = "Handles are shares of the shape's box instead of units")]
	pub relative: bool,
	pub spread: Spread,
	pub mix: ColorMix,
	pub image: Id<Image>,
}
impl Default for Paint {
	fn default() -> Self {
		Paint { kind: PaintKind::Solid, stops: Vec::new(), start: Vec2::ZERO, end: Vec2::X, side: Vec2::ZERO, focus: Vec2::ZERO, relative: true, spread: Spread::Pad, mix: ColorMix::Oklab, image: Id::NONE }
	}
}

/// A stroke or a closed shape. Points are flat arrays so that long drawings stay fast.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Stroke {
	pub name: String,
	/// id of a shape definition (`rectangle`, `text`, `callout`, ...) whose settings in `params` make the points, or empty
	#[prop(readonly)]
	pub kind: String,
	pub visible: bool,
	#[prop(min = 0.0, max = 1.0, desc = "Opacity of the whole stroke")]
	pub alpha: f32,
	#[prop(unit = "length")]
	pub location: Vec3,
	#[prop(unit = "angle")]
	pub rotation: f32,
	pub scale: Vec2,
	#[prop(unit = "length", desc = "Point that turning and scaling leave in place")]
	pub pivot: Vec3,
	#[prop(skip)]
	pub points: Buf<Vec3>,
	/// pen pressure per point, or empty
	#[prop(skip)]
	pub pressure: Buf<f32>,
	#[prop(skip)]
	pub opacity: Buf<f32>,
	/// vertex colours, or empty
	#[prop(skip)]
	pub colors: Buf<Vec4>,
	/// Bezier handles (left, right per point, as positions), or empty for a polyline
	#[prop(skip)]
	pub handles: Buf<[f32; 6]>,
	/// start of each further contour (holes), or empty
	#[prop(skip)]
	pub contours: Buf<u32>,
	pub cyclic: bool,
	#[prop(unit = "length", min = 0.0)]
	pub width: f32,
	pub cap: CapStyle,
	pub join: JoinStyle,
	#[prop(min = 0.0, max = 1.0)]
	pub hardness: f32,
	#[prop(min = 1.0, desc = "Longest miter, in line widths")]
	pub miter_limit: f32,
	pub stroke: bool,
	#[prop(color)]
	pub stroke_color: Vec4,
	pub stroke_paint: Paint,
	pub fill: bool,
	#[prop(color)]
	pub fill_color: Vec4,
	pub fill_paint: Paint,
	pub fill_rule: FillRule,
	#[prop(desc = "Dash, gap, dash, gap, ... in units")]
	pub dash: Vec<f32>,
	pub dash_offset: f32,
	#[prop(min = 0.0, max = 1.0, desc = "Drawn part of the line, for write-on effects")]
	pub trim_start: f32,
	#[prop(min = 0.0, max = 1.0)]
	pub trim_end: f32,
	#[prop(desc = "Moves the drawn part along, in lengths of the line")]
	pub trim_offset: f32,
	pub material: i32,
	/// live shape parameters: text, sizes, corner radii
	pub params: PropMap,
	/// path operators and text animators, applied from top to bottom
	pub modifiers: Vec<Modifier>,
	/// weights per point, by bone or group
	#[prop(skip)]
	pub groups: BTreeMap<String, Buf<f32>>,
	pub selected: bool,
	#[prop(skip)]
	pub point_selected: Buf<u8>,
}
impl Default for Stroke {
	fn default() -> Self {
		Stroke {
			name: String::new(),
			kind: String::new(),
			visible: true,
			alpha: 1.0,
			location: Vec3::ZERO,
			rotation: 0.0,
			scale: Vec2::ONE,
			pivot: Vec3::ZERO,
			points: Buf::default(),
			pressure: Buf::default(),
			opacity: Buf::default(),
			colors: Buf::default(),
			handles: Buf::default(),
			contours: Buf::default(),
			cyclic: false,
			width: 0.02,
			cap: CapStyle::Round,
			join: JoinStyle::Round,
			hardness: 1.0,
			miter_limit: 4.0,
			stroke: true,
			stroke_color: Vec4::new(0.0, 0.0, 0.0, 1.0),
			stroke_paint: Paint::default(),
			fill: false,
			fill_color: Vec4::new(0.5, 0.5, 0.5, 1.0),
			fill_paint: Paint::default(),
			fill_rule: FillRule::NonZero,
			dash: Vec::new(),
			dash_offset: 0.0,
			trim_start: 0.0,
			trim_end: 1.0,
			trim_offset: 0.0,
			material: 0,
			params: PropMap::new(),
			modifiers: Vec::new(),
			groups: BTreeMap::new(),
			selected: false,
			point_selected: Buf::default(),
		}
	}
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct DrawingFrame {
	#[prop(desc = "For cues that call a drawing by name: mouth shapes, hands")]
	pub name: String,
	pub frame: i32,
	pub kind: FrameKind,
	#[prop(desc = "How it changes into the next drawing; constant = holds until then")]
	pub tween: Interp,
	pub easing: Easing,
	pub strokes: Shared<Vec<Stroke>>,
	pub selected: bool,
}
impl Default for DrawingFrame {
	fn default() -> Self {
		DrawingFrame { name: String::new(), frame: 0, kind: FrameKind::Keyframe, tween: Interp::Constant, easing: Easing::Auto, strokes: Shared::default(), selected: false }
	}
}
/// From this frame on, show the drawing with this name.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Cue {
	pub frame: f32,
	pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct DrawingLayer {
	pub name: String,
	#[prop(desc = "Name of the group layer above")]
	pub parent: String,
	#[prop(desc = "A folder for other layers")]
	pub group: bool,
	pub visible: bool,
	pub solo: bool,
	pub locked: bool,
	#[prop(min = 0.0, max = 1.0)]
	pub opacity: f32,
	pub blend: BlendMode,
	pub location: Vec3,
	#[prop(unit = "angle")]
	pub rotation: Vec3,
	pub scale: Vec3,
	pub pivot: Vec3,
	#[prop(unit = "length", desc = "Distance behind (+) or before (-) the drawing plane, for multiplane camera moves")]
	pub depth: f32,
	#[prop(color)]
	pub tint: Vec3,
	#[prop(min = 0.0, max = 1.0)]
	pub tint_factor: f32,
	#[prop(desc = "Layers that limit where this one shows")]
	pub masks: Vec<String>,
	pub invert_mask: bool,
	#[prop(desc = "Mask with the brightness of the mask layers instead of their opacity")]
	pub mask_luma: bool,
	#[prop(desc = "Not shown itself, only used as a mask by others")]
	pub mask_only: bool,
	pub use_onion_skin: bool,
	#[prop(desc = "Moves with this object")]
	pub follow: Id<Object>,
	pub follow_bone: String,
	#[prop(unit = "time", desc = "Starts this many frames later")]
	pub time_offset: f32,
	#[prop(desc = "Playing speed")]
	pub time_scale: f32,
	pub time_loop: LoopMode,
	#[prop(unit = "time", desc = "Frames that repeat; both 0 = from the first to the last drawing")]
	pub loop_start: f32,
	pub loop_end: f32,
	#[prop(desc = "Show the frame in `time`, which can be keyed freely")]
	pub use_time: bool,
	#[prop(unit = "time")]
	pub time: f32,
	pub cues: Vec<Cue>,
	/// ascending by frame; each holds until the next
	pub frames: Vec<DrawingFrame>,
	/// change the strokes: noise, smooth, repeater, armature ...
	pub modifiers: Vec<Modifier>,
	/// change the painted layer: blur, glow, shadow, outline ...
	pub effects: Vec<Modifier>,
}
impl Default for DrawingLayer {
	fn default() -> Self {
		DrawingLayer {
			name: "Layer".into(),
			parent: String::new(),
			group: false,
			visible: true,
			solo: false,
			locked: false,
			opacity: 1.0,
			blend: BlendMode::Normal,
			location: Vec3::ZERO,
			rotation: Vec3::ZERO,
			scale: Vec3::ONE,
			pivot: Vec3::ZERO,
			depth: 0.0,
			tint: Vec3::ZERO,
			tint_factor: 0.0,
			masks: Vec::new(),
			invert_mask: false,
			mask_luma: false,
			mask_only: false,
			use_onion_skin: true,
			follow: Id::NONE,
			follow_bone: String::new(),
			time_offset: 0.0,
			time_scale: 1.0,
			time_loop: LoopMode::None,
			loop_start: 0.0,
			loop_end: 0.0,
			use_time: false,
			time: 0.0,
			cues: Vec::new(),
			frames: Vec::new(),
			modifiers: Vec::new(),
			effects: Vec::new(),
		}
	}
}
impl DrawingLayer {
	/// The drawing shown at a time.
	pub fn at(&self, frame: f64) -> Option<&DrawingFrame> {
		self.frames.iter().rev().find(|f| f.frame as f64 <= frame)
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Drawing {
	pub name: String,
	/// bottom to top
	pub layers: Vec<DrawingLayer>,
	pub active_layer: String,
	pub materials: Vec<Id<Material>>,
	#[prop(desc = "Draw flat on the screen. Units are pixels of `canvas`, stretched to the height of the picture; the middle is 0, 0")]
	pub screen_space: bool,
	#[prop(desc = "Draw in front of 3D objects")]
	pub in_front: bool,
	pub shading: DrawingShading,
	#[prop(desc = "Mix see-through colours the way browsers and design programs do, not like light")]
	pub screen_mixing: bool,
	#[prop(desc = "Line widths lie in the drawing plane and get narrow when it turns away; off = they always face the camera")]
	pub flat_lines: bool,
	pub onion_before: i32,
	pub onion_after: i32,
	#[prop(color)]
	pub onion_color_before: Vec3,
	#[prop(color)]
	pub onion_color_after: Vec3,
	#[prop(min = 0.0, max = 1.0)]
	pub onion_opacity: f32,
	#[prop(color, desc = "Paper colour in the 2D editor")]
	pub paper: Vec4,
	#[prop(desc = "Size of the picture in the 2D editor, and of the screen for `screen_space`")]
	pub canvas: Vec2,
	#[prop(skip)]
	pub anim: AnimData,
	pub props: PropMap,
}
datablock!(Drawing, Drawing, drawings);
impl Default for Drawing {
	fn default() -> Self {
		Drawing {
			name: "Drawing".into(),
			layers: Vec::new(),
			active_layer: String::new(),
			materials: Vec::new(),
			screen_space: false,
			in_front: false,
			shading: DrawingShading::Ink,
			screen_mixing: false,
			flat_lines: false,
			onion_before: 1,
			onion_after: 1,
			onion_color_before: Vec3::new(0.15, 0.42, 0.14),
			onion_color_after: Vec3::new(0.13, 0.08, 0.53),
			onion_opacity: 0.5,
			paper: Vec4::ONE,
			canvas: Vec2::new(1920.0, 1080.0),
			anim: AnimData::default(),
			props: PropMap::new(),
		}
	}
}
impl Drawing {
	pub fn layer(&self, name: &str) -> Option<&DrawingLayer> {
		self.layers.iter().find(|l| l.name == name)
	}
	pub fn layer_index(&self, name: &str) -> Option<usize> {
		self.layers.iter().position(|l| l.name == name)
	}
}
