//! Simulations: rigid bodies, cloth, soft bodies, particles, hair, smoke, fire, liquid, ocean, dynamic paint.
//!
//! ## Where the settings live
//!
//! In two lists of an object that already work alike - named entries of a kind with a property map, described by `Def` -
//! so panels, animation, drivers, property paths, copies and files need nothing new:
//!
//! - `Object::physics` holds what an object *is* to the simulations: `rigid_body`, `joint`, `collision`, `force`, and
//!   `flow` (feeds a fluid), `brush` (leaves marks on dynamic paint). None of them makes geometry, and their order does not matter. A rigid
//!   body moves the whole object, after parents and constraints, so it cannot be a step of the modifier stack.
//! - Modifiers of the category `physics` hold what *makes or bends* geometry: `cloth`, `soft_body`, `particles`,
//!   `hair_growth`, `fluid`, `ocean`, `dynamic_paint`. Here the place in the stack decides: an armature before the cloth
//!   moves what the cloth is pinned to, a subdivision after it smooths the result, a mirror before a fluid domain does
//!   nothing. Moving a panel would mean moving a modifier anyway, so it simply is one.
//!
//! What all of them share is in `Scene::simulation` (the definition `world`), gravity in `Scene::gravity`.
//!
//! `engine` works states out and keeps them; the rest of the crate is one file per kind.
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

pub mod bake;
pub mod body;
pub mod cells;
pub mod cloth;
pub mod collide;
pub mod commands;
pub mod engine;
pub mod fluid;
pub mod forces;
pub mod frame;
pub mod gas;
pub mod grid;
pub mod hair;
mod jobs;
pub mod liquid;
pub mod ocean;
pub mod paint;
pub mod particles;
pub mod pbd;
pub mod rigid;
mod sum;

use r3d_core::Registry;
use r3d_core::defs::{self, DefKind};

pub fn init() {
	r3d_geom::init();
	for d in [rigid::world_def(), rigid::def(), rigid::joint_def(), collide::def(), forces::def()] {
		defs::register(DefKind::Physics, d);
	}
	cloth::init();
	particles::init();
	hair::init();
	fluid::init();
	paint::init();
	ocean::init();
	engine::init();
}
pub fn register(r: &mut Registry) {
	commands::register(r);
	jobs::register(r);
}
/// Chance that is the same every time: number `k` for thing `i`, from 0 to just below 1.
pub(crate) fn rnd(seed: u32, i: u32, k: u32) -> f32 {
	let mut x = (seed as u64) << 32 | i as u64;
	x = x.wrapping_add(0x9e37_79b9_7f4a_7c15u64.wrapping_mul(k as u64 + 1));
	x = (x ^ x >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
	x = (x ^ x >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
	((x ^ x >> 31) >> 40) as f32 / 16_777_216.0
}
/// Shorthand for the tables of settings.
pub(crate) fn p(name: &str, default: impl Into<r3d_core::Value>) -> defs::PropDef {
	defs::PropDef::new(name, default)
}
