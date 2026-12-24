//! Geometry: triangles for rendering, normals, primitives, modifiers and mesh editing.
/// Parameters of a command: a struct whose field comments are its documentation and whose defaults stand beside the fields.
macro_rules! params {
	(@d $d:expr) => { $d };
	(@d) => { Default::default() };
	($($(#[$m:meta])* $v:vis struct $n:ident { $($(#[$fm:meta])* $f:ident : $t:ty $(= $d:expr)?),* $(,)? })*) => {
		$(
			$(#[$m])*
			#[derive(serde::Deserialize, schemars::JsonSchema, Clone, Debug)]
			#[serde(default)]
			$v struct $n { $($(#[$fm])* pub $f: $t),* }
			impl Default for $n {
				fn default() -> Self {
					$n { $($f: params!(@d $($d)?)),* }
				}
			}
		)*
	};
}

#[cfg(test)]
mod bench;
pub mod bvh;
pub mod cloud;
pub mod coil;
pub mod curve;
pub mod curvemap;
pub mod edges;
pub mod edit;
pub mod flat;
pub mod game;
pub mod hull;
pub mod modifier;
pub mod lod;
pub mod mods;
pub mod noise;
pub mod normals;
pub mod objects;
pub mod parts;
pub mod prim;
pub mod relax;
pub mod skin;
pub mod solve;
pub mod subdiv;
pub mod testing;
pub mod topo;
pub mod tri;
pub mod uv;
pub mod voxel;

pub use modifier::{Geometry, ModCtx};
pub use topo::Topo;
pub use tri::TriMesh;

/// Register the built-in modifiers. Safe to call more than once.
pub fn init() {
	static ONCE: std::sync::Once = std::sync::Once::new();
	ONCE.call_once(modifier::register_all);
}

/// All commands of this crate.
pub fn register(r: &mut r3d_core::Registry) {
	init();
	edit::register(r);
	curve::edit::register(r);
	objects::register(r);
	uv::register(r);
	game::register(r);
}
