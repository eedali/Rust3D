//! The datablocks. One file per domain; algorithms live in the other crates.
pub mod anim;
pub mod armature;
pub mod camera;
pub mod curve;
pub mod drawing;
pub mod hair;
pub mod image;
pub mod light;
pub mod material;
pub mod mesh;
pub mod nodes;
pub mod object;
pub mod paint;
pub mod scene;
pub mod sound;
pub mod strip;
pub mod tracking;
pub mod text;
pub mod volume;

pub use anim::*;
pub use armature::*;
pub use camera::*;
pub use curve::*;
pub use drawing::*;
pub use hair::*;
pub use image::*;
pub use light::*;
pub use material::*;
pub use mesh::*;
pub use nodes::*;
pub use object::*;
pub use paint::*;
pub use scene::*;
pub use sound::*;
pub use strip::*;
pub use tracking::*;
pub use text::*;
pub use volume::*;

#[macro_export]
macro_rules! datablock {
	($t:ident, $k:ident, $f:ident) => {
		impl $crate::Datablock for $t {
			const KIND: $crate::DataKind = $crate::DataKind::$k;
			fn name(&self) -> &str {
				&self.name
			}
			fn set_name(&mut self, n: String) {
				self.name = n
			}
			fn arena(d: &$crate::Document) -> &$crate::Arena<Self> {
				&d.$f
			}
			fn arena_mut(d: &mut $crate::Document) -> &mut $crate::Arena<Self> {
				&mut d.$f
			}
		}
	};
}
