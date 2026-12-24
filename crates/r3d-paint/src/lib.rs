//! Brushes on surfaces: sculpting, painting colours and textures, and baking them.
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

pub mod aim;
pub mod bake;
pub mod files;
pub mod live;
pub mod multires;
pub mod paint;
pub mod pictures;
pub mod pool;
pub mod sculpt;
pub mod shape;
pub mod skin;
pub mod stroke;
#[cfg(test)]
mod testing;

use r3d_core::Registry;

/// All commands of this crate.
pub fn register(r: &mut Registry) {
	sculpt::cmd::register(r);
	multires::register(r);
	paint::cmd::register(r);
	bake::register(r);
	files::register(r);
	pictures::register(r);
}
/// Definitions that documents refer to.
pub fn init() {
	multires::init();
	r3d_core::session::register_change_hook(paint::compose::follow);
}
