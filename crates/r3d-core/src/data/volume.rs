use crate::{AnimData, Buf, Id, Material, PropMap, datablock};
use glam::{Mat4, UVec3};
use r3d_derive::{Reflect, ReflectEnum};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One dense scalar or vector field.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Grid {
	pub dims: UVec3,
	/// values per cell: 1 or 3
	pub channels: u32,
	pub data: Buf<f32>,
	/// cell index space to object space
	pub transform: Mat4,
}

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SequenceMode {
	/// nothing before the first and after the last file
	#[default]
	Clip,
	Extend,
	Repeat,
	PingPong,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum VelocityUnit {
	#[default]
	Frame,
	Second,
}
/// Smoke, fire, clouds, signed distance fields.
#[derive(Clone, Debug, Serialize, Deserialize, Reflect)]
#[serde(default)]
pub struct Volume {
	pub name: String,
	#[prop(desc = "VDB file that is read when there are no grids here; # stands for the number of a sequence")]
	pub path: String,
	#[prop(desc = "Frame of the scene that shows the first file of the sequence")]
	pub frame_start: i32,
	#[prop(min = 0, desc = "Files of the sequence that are used; 0 = as many as frames")]
	pub frame_duration: i32,
	#[prop(desc = "Added to the number of the file: the first one is this + 1")]
	pub frame_offset: i32,
	#[prop(desc = "What is shown before and after the sequence")]
	pub sequence_mode: SequenceMode,
	#[prop(skip)]
	pub grids: BTreeMap<String, Grid>,
	#[prop(min = 0.0)]
	pub step_size: f32,
	#[prop(desc = "Grid with the speed of the smoke, for motion blur; or the first part of the names of three grids that end in x, y and z")]
	pub velocity_grid: String,
	#[prop(desc = "The speeds are ways per frame or per second")]
	pub velocity_unit: VelocityUnit,
	#[prop(desc = "Strength of the motion blur")]
	pub velocity_scale: f32,
	pub materials: Vec<Id<Material>>,
	#[prop(skip)]
	pub anim: AnimData,
	pub props: PropMap,
}
datablock!(Volume, Volume, volumes);
impl Volume {
	/// The grid with the speeds, and what turns them into ways per frame.
	pub fn flow(&self, fps: f32) -> Option<(Grid, f32)> {
		let k = self.velocity_scale * if self.velocity_unit == VelocityUnit::Second { 1.0 / fps.max(0.01) } else { 1.0 };
		if k == 0.0 || self.velocity_grid.is_empty() {
			return None;
		}
		if let Some(g) = self.grids.get(&self.velocity_grid) {
			return (g.channels == 3 && g.dims.min_element() > 0).then(|| (g.clone(), k));
		}
		let part = |c: &str| ["", ".", "_"].iter().flat_map(|s| [format!("{}{s}{c}", self.velocity_grid), format!("{}{s}{}", self.velocity_grid, c.to_uppercase())]).find_map(|n| self.grids.get(&n)).filter(|g| g.channels == 1 && g.dims.min_element() > 0);
		let (x, y, z) = (part("x")?, part("y")?, part("z")?);
		if [y, z].iter().any(|g| g.dims != x.dims || g.transform != x.transform) {
			return None;
		}
		let data: Vec<f32> = x.data.iter().zip(y.data.iter()).zip(z.data.iter()).flat_map(|((x, y), z)| [*x, *y, *z]).collect();
		Some((Grid { dims: x.dims, channels: 3, data: data.into(), transform: x.transform }, k))
	}
}
impl Default for Volume {
	fn default() -> Self {
		Volume { name: "Volume".into(), path: String::new(), frame_start: 1, frame_duration: 0, frame_offset: 0, sequence_mode: SequenceMode::Clip, grids: BTreeMap::new(), step_size: 0.0, velocity_grid: "velocity".into(), velocity_unit: VelocityUnit::Frame, velocity_scale: 1.0, materials: Vec::new(), anim: AnimData::default(), props: PropMap::new() }
	}
}
