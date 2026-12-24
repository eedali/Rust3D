//! What the node kinds of the compositor are beyond their definition: passes of their own, inputs that are looked at far
//! from the pixel, pictures they need without a socket.
use super::run::Exec;
use super::Inputs;
use anyhow::Result;
use parking_lot::RwLock;
use r3d_core::defs::{self, Def, DefKind};
use r3d_core::{Node, TreeKind};
use r3d_nodes::shader::{self, Emit};
use rustc_hash::{FxHashMap, FxHasher};
use std::sync::LazyLock;

/// A picture given from outside.
pub const PLATE: &str = "comp_plate";
/// Work of a node with passes of its own: read inputs, `Exec::set` the outputs.
pub type Work = fn(&mut Exec, usize) -> Result<()>;
pub type Hidden = fn(&Node, &Inputs) -> Vec<(String, String)>;
pub type Outside = fn(&Node, &Inputs, &mut FxHasher);

#[derive(Clone, Copy, Default)]
pub struct Kind {
	pub work: Option<Work>,
	/// inputs that are sampled anywhere, not only at the pixel itself
	pub far: &'static [&'static str],
	/// differs from place to place without any picture
	pub spatial: bool,
	/// differs from frame to frame
	pub timed: bool,
	/// sockets nobody sees and the names of the pictures that arrive there
	pub hidden: Option<Hidden>,
	/// what else the result depends on
	pub outside: Option<Outside>,
}
static KINDS: LazyLock<RwLock<FxHashMap<String, Kind>>> = LazyLock::new(Default::default);

fn get(k: &str) -> Kind {
	KINDS.read().get(k).copied().unwrap_or_default()
}
pub fn known(k: &str) -> bool {
	KINDS.read().contains_key(k) || shader::known(k)
}
pub fn is_work(k: &str) -> bool {
	get(k).work.is_some()
}
pub fn work(k: &str) -> Option<Work> {
	get(k).work
}
pub fn far(k: &str) -> &'static [&'static str] {
	get(k).far
}
pub fn timed(k: &str) -> bool {
	get(k).timed
}
/// One value for the whole picture as long as its inputs are.
pub fn uniform(k: &str) -> bool {
	let k = get(k);
	k.work.is_none() && !k.spatial && k.far.is_empty()
}
pub fn hidden(k: &str, n: &Node, i: &Inputs) -> Vec<(String, String)> {
	get(k).hidden.map(|f| f(n, i)).unwrap_or_default()
}
pub fn outside(n: &Node, i: &Inputs, h: &mut FxHasher) {
	if let Some(f) = get(&n.kind).outside {
		f(n, i, h);
	}
}

fn define(d: Def) {
	defs::register(DefKind::Node, if d.trees.is_empty() { d.trees(&[TreeKind::Compositor]) } else { d });
}
/// A node that works pixel by pixel; it is written into one kernel with its neighbours.
pub fn pixel(d: Def, e: Emit) {
	shader::register(d.trees(&[TreeKind::Compositor]), e);
}
/// The same with more to say about it.
pub fn pixel_with(d: Def, k: Kind, e: Emit) {
	KINDS.write().insert(d.id.clone(), k);
	pixel(d, e);
}
/// A node with passes of its own.
pub fn passes(d: Def, f: Work) {
	passes_with(d, Kind::default(), f);
}
pub fn passes_with(d: Def, k: Kind, f: Work) {
	KINDS.write().insert(d.id.clone(), Kind { work: Some(f), ..k });
	define(d);
}
/// A node that is only read by the walk through the graph, or ends it.
pub fn plain(d: Def) {
	KINDS.write().insert(d.id.clone(), Kind { work: Some(|_, _| Ok(())), ..Default::default() });
	define(d);
}
