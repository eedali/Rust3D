//! Shader graphs to WGSL. One graph becomes one function `mat_N(s, m) -> Surf`; the same text serves the path tracer and
//! the viewport. Values are either literals (final renders) or read from a parameter heap (interactive: no recompiling
//! while a slider moves).
mod color;
mod finish;
mod flow;
mod input;
mod libgen;
mod more;
mod nodes;
mod surface;
mod textures;

use anyhow::{Result, anyhow, bail};
use parking_lot::RwLock;
use r3d_core::defs::{self, Def, DefKind, SocketDef, SocketKind};
use r3d_core::{Document, Id, Image, Node, NodeTree, TreeKind, Value};
use rustc_hash::FxHashMap;
use std::collections::BTreeSet;
use std::fmt::Write;
use std::sync::{Arc, LazyLock};

pub use flow::works;
pub use finish::{finish_material, watch_finishes};
pub use surface::lobe;
pub use textures::{ies_source, ies_table, sky_air, sky_gain, sky_table, udim_tiles};
pub(crate) use color::VECTOR_OPS;
pub(crate) use nodes::OPS as MATH_OPS;

/// Lobes and services a program uses; the kernel is built with only these.
pub mod uses {
	pub const DIFFUSE: u32 = 1;
	pub const METAL: u32 = 2;
	pub const DIELECTRIC: u32 = 4;
	pub const GLASS: u32 = 8;
	pub const COAT: u32 = 16;
	pub const SHEEN: u32 = 32;
	pub const SSS: u32 = 64;
	pub const EMIT: u32 = 128;
	pub const ALPHA: u32 = 256;
	pub const VOLUME: u32 = 512;
	pub const EDGES: u32 = 1024;
	pub const IMAGES: u32 = 2048;
	/// surfaces of their own kind (`Surf.lobe`): translucent, refraction, toon, hair, holdout
	pub const EXTRA: u32 = 4096;
	pub const HAIR: u32 = 8192;
	/// diffuse with roughness (`Surf.diff_r`)
	pub const ROUGH: u32 = 1 << 14;
	/// scattering under the skin with a direction (`Surf.sss_g`)
	pub const SSS_G: u32 = 1 << 15;
	/// calls `occlusion(s, normal, distance, inside, only_local) -> f32`
	pub const AO: u32 = 1 << 16;
	/// calls `path_count(which) -> f32`: 0 all, 1 diffuse, 2 glossy, 3 transmission, 4 transparent
	pub const PATH: u32 = 1 << 17;
	/// glass with a thin film, Beckmann's facets, light going on between the facets or a coloured reflection
	pub const GLASS_PLUS: u32 = 1 << 18;
	/// single surfaces with the facets of Beckmann or of Ashikhmin and Shirley
	pub const FACETS: u32 = 1 << 19;
	/// volumes that do not scatter by Henyey and Greenstein (`Vol.ph`)
	pub const PHASE: u32 = 1 << 20;
	/// sheen of upright fibres or velvet (`Surf.cloth`)
	pub const CLOTH: u32 = 1 << 21;
	/// rays that go on somewhere else
	pub const PORTAL: u32 = 1 << 22;
	/// calls `shader_ray(s, from, direction, length, only_local) -> Cast`
	pub const RAYCAST: u32 = 1 << 23;
	/// layers that reflect by the full rule of Fresnel (`Surf.exact`)
	pub const FRESNEL: u32 = 1 << 24;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct Options {
	/// constants in the code instead of the parameter heap: faster, but every change means a new kernel
	pub inline: bool,
	/// blend mixed shaders by parameters instead of picking one at random
	pub blend: bool,
}

/// A compiled surface.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
	/// text of the functions, with `@@` where the program number goes; equal text means equal program
	pub code: String,
	/// what AOV Output nodes hand out: `fn aov_@@(s: ptr<function, Sh>, m: u32, id: u32) -> vec4f`, ids by `aov_key`; empty without them
	pub aov: String,
	/// values for the parameter heap
	pub params: Vec<f32>,
	/// (parameter slot, image): the renderer writes the texture number there
	pub images: Vec<(usize, Id<Image>)>,
	pub libs: BTreeSet<String>,
	pub uses: u32,
	/// how far from an edge a triangle must know about it, 0 = never
	pub edge_radius: f32,
	/// names of mesh attributes, addressed by `attr_key`
	pub attrs: BTreeSet<String>,
	/// the same, wanted on every mesh of the scene: a ray sent from the shader may meet any of them
	pub far: BTreeSet<String>,
	/// values of the object (`o:name`) and of what placed it (`i:name`), addressed by `attr_key`; see `own_value`
	pub own: BTreeSet<String>,
	pub errors: Vec<String>,
}

pub fn attr_key(name: &str) -> u32 {
	name.bytes().fold(0x811c9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x01000193))
}

/// A custom property or a field of an object, as an Attribute node sees it: a number is grey, and all but colours are solid.
pub fn own_value(o: &r3d_core::Object, name: &str) -> Option<[f32; 4]> {
	let name = name.strip_prefix("[\"").and_then(|n| n.strip_suffix("\"]")).unwrap_or(name);
	let solid = |v: r3d_core::glam::Vec3| Some(v.extend(1.0).to_array());
	number(o.props.get(name)).or_else(|| match name {
		"color" => Some(o.color.to_array()),
		"location" => solid(o.location),
		"scale" => solid(o.scale),
		"pass_index" => Some([o.pass_index as f32, o.pass_index as f32, o.pass_index as f32, 1.0]),
		_ => None,
	})
}
/// A value of any sort as a colour with its cover.
fn number(v: Option<&Value>) -> Option<[f32; 4]> {
	Some(match v? {
		v @ (Value::Float(_) | Value::Int(_) | Value::Bool(_)) => {
			let f = if let Value::Bool(b) = v { *b as u8 as f32 } else { v.f32() };
			[f, f, f, 1.0]
		}
		Value::Vec3(v) => v.extend(1.0).to_array(),
		Value::Vec4(v) => v.to_array(),
		Value::List(l) if matches!(l.len(), 3 | 4) => {
			let f: Vec<f32> = l.iter().map(Value::f32).collect();
			[f[0], f[1], f[2], f.get(3).copied().unwrap_or(1.0)]
		}
		_ => return None,
	})
}

/// Number of a picture an AOV Output node writes; colours and numbers of one name are two pictures.
pub fn aov_key(name: &str, float: bool) -> u32 {
	attr_key(name) ^ if float { 0x9e37_79b9 } else { 0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ty {
	Float,
	Vec,
	Shader,
	Bool,
	/// a bundle or a closure, only known while the code is written
	Thing,
	/// a colour with its cover, in pictures
	Rgba,
}
impl Ty {
	fn of(k: SocketKind) -> Ty {
		match k {
			SocketKind::Float | SocketKind::Int | SocketKind::Any => Ty::Float,
			SocketKind::Bool => Ty::Bool,
			SocketKind::Shader | SocketKind::Volume => Ty::Shader,
			SocketKind::Bundle | SocketKind::Closure => Ty::Thing,
			_ => Ty::Vec,
		}
	}
}

pub type Emit = fn(&mut Ctx, &Node) -> Result<()>;
static EMIT: LazyLock<RwLock<FxHashMap<String, Emit>>> = LazyLock::new(Default::default);

/// Add a shader node: its definition for the interface and the function that writes its code.
pub fn register(d: Def, e: Emit) {
	EMIT.write().insert(d.id.clone(), e);
	defs::register(DefKind::Node, if d.trees.is_empty() { d.trees(&[TreeKind::Shader]) } else { d });
}
/// Code for a node that is defined elsewhere.
pub fn give(kind: &str, e: Emit) {
	EMIT.write().insert(kind.into(), e);
}
/// Can this node be written as code?
pub fn known(kind: &str) -> bool {
	EMIT.read().contains_key(kind)
}
pub(crate) fn init() {
	nodes::register_all();
	finish::register_all();
	color::register_all();
	textures::register_all();
	input::register_all();
	surface::register_all();
	more::register_all();
	flow::register_all();
}

static LIB: LazyLock<RwLock<FxHashMap<String, (Vec<String>, String)>>> = LazyLock::new(|| {
	let mut l = split_lib(include_str!("lib.wgsl"));
	for (k, v) in split_lib(include_str!("tex.wgsl")).into_iter().chain(split_lib(&libgen::generate())) {
		assert!(l.insert(k, v).is_none(), "two library pieces share a name");
	}
	RwLock::new(l)
});
/// More library pieces: `//@ name: needs` before each.
pub fn add_library(src: &str) {
	LIB.write().extend(split_lib(src));
}
fn split_lib(src: &str) -> FxHashMap<String, (Vec<String>, String)> {
	src.replace('\r', "")
		.split("\n//@ ")
		.skip(1)
		.map(|p| {
			let (head, body) = p.split_once('\n').unwrap_or((p, ""));
			let (name, deps) = head.split_once(':').unwrap_or((head, ""));
			(name.trim().to_string(), (deps.split_whitespace().map(String::from).collect(), body.to_string()))
		})
		.collect()
}
/// Text of library pieces with everything they need, each once.
pub fn library(want: impl IntoIterator<Item = String>) -> Result<String> {
	let lib = LIB.read();
	let mut done = BTreeSet::new();
	let mut stack: Vec<String> = want.into_iter().collect();
	while let Some(n) = stack.pop() {
		let (deps, _) = lib.get(&n).ok_or_else(|| anyhow!("no shader library piece '{n}'"))?;
		if done.insert(n) {
			stack.extend(deps.iter().cloned());
		}
	}
	Ok(done.iter().map(|n| lib[n].1.as_str()).collect::<Vec<_>>().join("\n"))
}
pub const SURF: &str = include_str!("surf.wgsl");

#[derive(Clone)]
struct Frame<'a> {
	tree: &'a NodeTree,
	/// the group node that opened this frame, and the path that tells equal nodes of different calls apart
	call: Option<Node>,
	path: String,
	/// rounds of zones that are being written, the outermost first
	zones: Vec<flow::Zone<'a>>,
}
type Cache = FxHashMap<(String, u32, String), (String, Ty)>;

pub struct Ctx<'a> {
	pub doc: &'a Document,
	pub opt: Options,
	frames: Vec<Frame<'a>>,
	body: String,
	funcs: String,
	scopes: Vec<Cache>,
	/// equal expressions, computed once
	memo: Vec<FxHashMap<String, String>>,
	busy: Vec<(String, u32)>,
	/// an output that is looked at without a link
	sight: Option<(u32, String)>,
	prog: Program,
	n: usize,
	/// name of the pointer to the shading point in the present function
	pub sh: String,
	animated: bool,
	target: Target,
	things: Vec<flow::Thing<'a>>,
	deep: usize,
	/// how many nodes scatter light in this volume, and whether one of them has a direction
	dust: (u32, bool),
}

/// What is being compiled: decides what a shader link carries and what coordinates mean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
	Surface,
	Volume,
	World,
	Light,
	/// pixels of the compositor: colours carry their cover
	Picture,
}

pub fn float(v: f32) -> String {
	if v.is_finite() { format!("{v:?}") } else { "0.0".into() }
}

impl<'a> Ctx<'a> {
	fn tree(&self) -> &'a NodeTree {
		self.frames.last().unwrap().tree
	}
	pub fn lib(&mut self, n: &str) {
		self.prog.libs.insert(n.into());
	}
	pub fn uses(&mut self, f: u32) {
		self.prog.uses |= f;
	}
	/// One more node that scatters light in a volume by its Anisotropy. Several that differ are kept apart.
	pub(super) fn scatters(&mut self, n: &Node) {
		self.dust.0 += 1;
		self.dust.1 |= self.linked(n, "Anisotropy") || self.constant(n, "Anisotropy").f32() != 0.0;
		if self.dust.0 > 1 && self.dust.1 {
			self.uses(uses::PHASE);
		}
	}
	pub fn need_edges(&mut self, radius: f32) {
		self.prog.uses |= uses::EDGES;
		self.prog.edge_radius = self.prog.edge_radius.max(radius);
	}
	pub fn line(&mut self, s: &str) {
		self.body.push('\t');
		self.body.push_str(s);
		self.body.push('\n');
	}
	pub fn fresh(&mut self, p: &str) -> String {
		self.n += 1;
		format!("{p}{}", self.n)
	}
	/// A number the user can change: literal or heap slot.
	pub fn num(&mut self, v: f32) -> String {
		if self.opt.inline && !self.animated {
			return float(v);
		}
		self.prog.params.push(v);
		format!("mp(m + {}u)", self.prog.params.len() - 1)
	}
	pub fn vec(&mut self, v: [f32; 3]) -> String {
		if self.opt.inline && !self.animated {
			return format!("vec3f({}, {}, {})", float(v[0]), float(v[1]), float(v[2]));
		}
		let i = self.prog.params.len();
		self.prog.params.extend(v);
		format!("mp3(m + {i}u)")
	}
	/// Four numbers: a colour with its cover.
	pub fn rgba(&mut self, v: [f32; 4]) -> String {
		if self.opt.inline && !self.animated {
			return format!("vec4f({}, {}, {}, {})", float(v[0]), float(v[1]), float(v[2]), float(v[3]));
		}
		let i = self.prog.params.len();
		self.prog.params.extend(v);
		format!("mp4(m + {i}u)")
	}
	/// `let` for an expression, shared by everyone who asks for the same one.
	pub fn share(&mut self, expr: String) -> String {
		if let Some(v) = self.memo.iter().rev().find_map(|m| m.get(&expr)) {
			return v.clone();
		}
		let v = self.fresh("x");
		self.line(&format!("let {v} = {expr};"));
		self.memo.last_mut().unwrap().insert(expr, v.clone());
		v
	}
	/// Numbers in the parameter heap, whatever the options say; returns the address of the first.
	pub fn table(&mut self, t: &[f32]) -> String {
		let i = self.prog.params.len();
		self.prog.params.extend(t);
		format!("(m + {i}u)")
	}
	/// Is anything plugged into this output?
	pub fn used(&self, n: &Node, socket: &str) -> bool {
		self.tree().links.iter().any(|l| l.from == n.id && l.from_socket == socket) || self.sight.as_ref().is_some_and(|s| s.0 == n.id && s.1 == socket)
	}
	pub fn volume(&self) -> bool {
		self.target == Target::Volume
	}
	/// A pixel of the compositor, not a place in the scene.
	pub fn picture(&self) -> bool {
		self.target == Target::Picture
	}
	pub fn world(&self) -> bool {
		self.target == Target::World
	}
	/// Is there an object this is the surface or the inside of?
	pub fn has_place(&self) -> bool {
		matches!(self.target, Target::Surface | Target::Volume)
	}
	/// A new variable that holds nothing at all: no light, no matter.
	pub fn empty(&mut self) -> String {
		let v = self.fresh("s");
		let l = if self.volume() { format!("var {v} = vol_new();") } else { format!("var {v} = surf_new((*{}).N); {v}.alpha = 0.; {v}.thru = vec3f(0.);", self.sh) };
		self.line(&l);
		v
	}
	/// Value of a grid of the volume at this place; zero on surfaces.
	pub fn grid(&mut self, name: &str) -> String {
		if self.volume() {
			self.prog.attrs.insert(name.into());
			format!("vol_grid({}, {}u)", self.sh, attr_key(name))
		} else {
			"vec4f(0.)".into()
		}
	}
	/// The material the tree belongs to.
	pub fn material(&self) -> Option<&'a r3d_core::Material> {
		self.doc.materials.iter().map(|m| m.1).find(|m| std::ptr::eq(&m.nodes, self.frames[0].tree))
	}
	/// Does this output carry a direction or place (and not a colour)?
	fn directional(&self, id: u32, socket: &str) -> bool {
		let (mut id, mut socket) = (id, socket.to_string());
		for _ in 0..64 {
			let Some(n) = self.tree().node(id) else { return false };
			let iface = |t: &NodeTree, out: bool| t.interface.iter().any(|i| i.output == out && i.name == socket && i.kind == "vector");
			match n.kind.as_str() {
				"group" => return self.doc.node_groups.get(n.group).is_some_and(|g| iface(&g.nodes, true)),
				"group_input" => return iface(self.tree(), false),
				"reroute" => match self.tree().links.iter().find(|l| l.to == id) {
					Some(l) => (id, socket) = (l.from, l.from_socket.clone()),
					None => return false,
				},
				k => return defs::def(DefKind::Node, k).is_some_and(|d| d.outputs.iter().any(|o| o.name == socket && o.kind == SocketKind::Vector)),
			}
		}
		false
	}
	/// Texture number of an image, or None when there is no picture to show.
	pub fn image(&mut self, id: Id<Image>) -> Option<String> {
		self.doc.images.get(id)?;
		self.uses(uses::IMAGES);
		self.prog.images.push((self.prog.params.len(), id));
		self.prog.params.push(0.0);
		Some(format!("bitcast<u32>(mp(m + {}u))", self.prog.params.len() - 1))
	}
	/// The present place in the space of another object. Its matrix is data, so that the shader stays the same when it moves.
	pub fn space_of(&mut self, r: r3d_core::DataRef) -> Option<String> {
		let id = r.id()?;
		self.doc.objects.get(id)?;
		let m = self.doc.world_matrix(id).inverse();
		if !m.is_finite() {
			return None;
		}
		let i = self.prog.params.len();
		self.prog.params.extend([m.x_axis, m.y_axis, m.z_axis, m.w_axis].iter().flat_map(|v| v.truncate().to_array()));
		let p = format!("(*{}).P", self.sh);
		Some(format!("(mp3(m + {i}u) * {p}.x + mp3(m + {}u) * {p}.y + mp3(m + {}u) * {p}.z + mp3(m + {}u))", i + 3, i + 6, i + 9))
	}
	pub fn attribute(&mut self, name: &str) -> String {
		if self.volume() {
			return self.grid(name);
		}
		if matches!(self.target, Target::World | Target::Light) {
			return "vec4f(0.)".into();
		}
		self.lib("attr");
		self.prog.attrs.insert(name.into());
		format!("attr4({}, {}u)", self.sh, attr_key(name))
	}

	/// An attribute a ray sent from here may look up on any mesh.
	pub fn need_far(&mut self, name: &str) {
		self.prog.far.insert(name.into());
	}
	/// A value of the object, or (`placed`) of what placed it.
	pub fn own(&mut self, name: &str, placed: bool) -> String {
		let k = format!("{}:{name}", if placed { "i" } else { "o" });
		self.lib("own_attr");
		let e = format!("own_attr({}, {}u)", self.sh, attr_key(&k));
		self.prog.own.insert(k);
		e
	}
	/// A value of the scene, of the moment the shader is compiled: a custom property, or a field by the name it has in .blend files.
	pub fn of_scene(&mut self, name: &str) -> String {
		let s = self.doc.active_scene();
		let r = &s.render;
		let f = |v: f64| Some([v as f32, v as f32, v as f32, 1.0]);
		let key = name.strip_prefix("[\"").and_then(|n| n.strip_suffix("\"]")).unwrap_or(name);
		let v = number(s.props.get(key)).or_else(|| match name {
			"frame_current" | "frame" => f(s.frame),
			"frame_start" => f(s.frame_start as f64),
			"frame_end" => f(s.frame_end as f64),
			"render.fps" | "fps" => f(s.fps),
			"render.resolution_x" => f(r.width as f64),
			"render.resolution_y" => f(r.height as f64),
			n => self.doc.objects.get(s.camera).and_then(|c| own_value(c, n.strip_prefix("camera.")?)),
		});
		let [r, g, b, a] = v.unwrap_or_default();
		let (c, a) = (self.vec([r, g, b]), self.num(a));
		format!("vec4f({c}, {a})")
	}

	pub fn param(&self, n: &Node, name: &str) -> Value {
		n.params.get(name).cloned().or_else(|| defs::def(DefKind::Node, &n.kind)?.prop(name).map(|p| p.default.clone())).unwrap_or_default()
	}
	pub fn pf(&self, n: &Node, name: &str) -> f32 {
		self.param(n, name).f32()
	}
	pub fn ps(&self, n: &Node, name: &str) -> String {
		self.param(n, name).as_str().unwrap_or_default().to_string()
	}
	pub fn pb(&self, n: &Node, name: &str) -> bool {
		self.param(n, name).as_bool().unwrap_or(false)
	}
	/// A parameter that is a plain number, as code.
	pub fn pn(&mut self, n: &Node, name: &str) -> String {
		let v = self.pf(n, name);
		self.num(v)
	}
	/// The node that is plugged into a socket.
	pub fn source(&self, n: &Node, socket: &str) -> Option<&'a Node> {
		self.tree().input_link(n.id, socket).and_then(|l| self.tree().node(l.from))
	}
	pub fn linked(&self, n: &Node, socket: &str) -> bool {
		self.tree().input_link(n.id, socket).is_some()
	}
	fn def_socket(&self, n: &Node, socket: &str) -> Option<SocketDef> {
		defs::def(DefKind::Node, &n.kind)?.inputs.iter().find(|s| s.name == socket).cloned()
	}
	/// Value of an unplugged socket.
	pub fn constant(&self, n: &Node, socket: &str) -> Value {
		n.inputs.get(socket).cloned().filter(|v| *v != Value::None).or_else(|| self.def_socket(n, socket).map(|s| s.default)).unwrap_or_default()
	}

	fn coerce(&mut self, e: String, from: Ty, to: Ty) -> String {
		match (from, to) {
			(a, b) if a == b => e,
			(Ty::Rgba, Ty::Vec) => format!("({e}).rgb"),
			(Ty::Rgba, _) => self.coerce(format!("({e}).rgb"), Ty::Vec, to),
			(Ty::Vec, Ty::Rgba) => format!("vec4f({e}, 1.)"),
			(_, Ty::Rgba) => {
				let v = self.coerce(e, from, Ty::Vec);
				format!("vec4f({v}, 1.)")
			}
			(Ty::Float, Ty::Vec) => format!("vec3f({e})"),
			(Ty::Vec, Ty::Float) => format!("dot({e}, vec3f(.2126, .7152, .0722))"),
			(Ty::Float, Ty::Bool) => format!("({e} > 0.)"),
			(Ty::Bool, Ty::Float) => format!("select(0., 1., {e})"),
			(Ty::Bool, Ty::Vec) => format!("vec3f(select(0., 1., {e}))"),
			(Ty::Vec, Ty::Bool) => format!("(length({e}) > 0.)"),
			(Ty::Thing, _) => self.zero(to),
			(_, Ty::Shader) if self.volume() => {
				let c = self.coerce(e, from, Ty::Vec);
				let v = self.empty();
				self.line(&format!("{v}.emit = {c};"));
				v
			}
			// a colour plugged into a surface glows
			(_, Ty::Shader) => {
				self.uses(uses::EMIT);
				let v = self.fresh("s");
				let c = self.coerce(e, from, Ty::Vec);
				let sh = self.sh.clone();
				self.line(&format!("var {v} = surf_new((*{sh}).N); {v}.emit = {c}; {v}.alpha = 0.; {v}.thru = vec3f(0.);"));
				v
			}
			(Ty::Shader, _) => "0.".into(),
			(_, Ty::Thing) => self.zero(to),
			_ => e,
		}
	}
	/// Code for the value that arrives at a socket.
	pub fn input(&mut self, n: &Node, socket: &str, ty: Ty) -> Result<String> {
		if let Some(l) = self.tree().input_link(n.id, socket).cloned() {
			let (e, t) = self.output(l.from, &l.from_socket)?;
			// colours become brightness, directions their mean
			if (t, ty) == (Ty::Vec, Ty::Float) && self.directional(l.from, &l.from_socket) {
				return Ok(format!("dot({e}, vec3f(1. / 3.))"));
			}
			return Ok(self.coerce(e, t, ty));
		}
		let d = self.def_socket(n, socket);
		if d.as_ref().is_some_and(|d| d.implicit) {
			match (n.inputs.get(socket), ty) {
				(Some(Value::Str(w)), Ty::Vec) => return Ok(self.place(&w.clone())),
				// a direction that somebody typed in
				(Some(Value::Vec3(v)), Ty::Vec) => return Ok(self.vec(v.to_array())),
				_ => {}
			}
			return Ok(match (socket, ty) {
				("Normal" | "Edge Normal" | "Coat Normal", _) => format!("(*{}).N", self.sh),
				("Tangent", _) => "vec3f(0.)".into(),
				("Vector", _) => self.default_vector(n)?,
				(_, Ty::Shader | Ty::Thing) => self.zero(ty),
				(_, Ty::Float) => "0.".into(),
				(_, Ty::Bool) => "false".into(),
				(_, Ty::Rgba) => "vec4f(0.)".into(),
				_ => "vec3f(0.)".into(),
			});
		}
		let v = self.constant(n, socket);
		Ok(match ty {
			Ty::Float => self.num(v.f32()),
			Ty::Bool => v.as_bool().unwrap_or(v.f32() > 0.0).to_string(),
			Ty::Vec => {
				let c = v.vec3();
				self.vec(c.to_array())
			}
			Ty::Rgba => {
				let c = v.vec4();
				self.rgba(c.to_array())
			}
			Ty::Shader | Ty::Thing => self.zero(ty),
		})
	}
	/// Coordinates by one of the words in `graph::PLACES`.
	pub fn place(&mut self, word: &str) -> String {
		let s = self.sh.clone();
		let outside = matches!(self.target, Target::World | Target::Light);
		match word {
			"generated" if !outside => format!("generated({s})"),
			"uv" => format!("vec3f((*{s}).uv, 0.)"),
			"position" if self.target != Target::World => format!("(*{s}).P"),
			"normal" => format!("(*{s}).N"),
			"radial" if !outside => {
				self.lib("round_tangent");
				format!("round_tangent({s}, generated({s}) - .5, 2u)")
			}
			_ => format!("(*{s}).Po"),
		}
	}
	/// Textures without coordinates use the UV map for images and the object's own space for everything else.
	fn default_vector(&mut self, n: &Node) -> Result<String> {
		Ok(if self.target == Target::Picture { format!("(*{}).Po", self.sh) } else if n.kind.starts_with("tex_image") { format!("vec3f((*{}).uv, 0.)", self.sh) } else { format!("(*{}).Po", self.sh) })
	}
	pub fn f(&mut self, n: &Node, socket: &str) -> Result<String> {
		self.input(n, socket, Ty::Float)
	}
	pub fn v(&mut self, n: &Node, socket: &str) -> Result<String> {
		self.input(n, socket, Ty::Vec)
	}
	pub fn s(&mut self, n: &Node, socket: &str) -> Result<String> {
		self.input(n, socket, Ty::Shader)
	}
	fn key(&self, n: u32, socket: &str) -> (String, u32, String) {
		let f = self.frames.last().unwrap();
		let mut path = f.path.clone();
		f.zones.iter().filter(|z| z.holds(n)).for_each(|z| path.push_str(&z.path));
		(path, n, socket.to_string())
	}
	/// Publish an output of the node being written.
	pub fn out(&mut self, n: &Node, socket: &str, ty: Ty, expr: &str) {
		let v = if expr.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
			expr.to_string()
		} else {
			let v = self.fresh("v");
			self.line(&format!("let {v} = {expr};"));
			v
		};
		let k = self.key(n.id, socket);
		self.scopes.last_mut().unwrap().insert(k, (v, ty));
	}
	fn output(&mut self, id: u32, socket: &str) -> Result<(String, Ty)> {
		let k = self.key(id, socket);
		if let Some(v) = self.scopes.iter().rev().find_map(|s| s.get(&k)) {
			return Ok(v.clone());
		}
		let n = self.tree().node(id).ok_or_else(|| anyhow!("a link starts at a missing node"))?.clone();
		if n.kind == "reroute" {
			let mut at = id;
			for _ in 0..256 {
				let l = self.tree().input_link(at, "Input").ok_or_else(|| anyhow!("a reroute leads nowhere"))?.clone();
				if self.tree().node(l.from).is_none_or(|m| m.kind != "reroute") {
					return self.output(l.from, &l.from_socket);
				}
				at = l.from;
			}
			bail!("reroutes run in a circle");
		}
		let b = (k.0.clone(), id);
		if self.busy.contains(&b) {
			bail!("the graph runs in a circle at '{}'", n.name);
		}
		self.busy.push(b);
		let r = self.node(&n);
		self.busy.pop();
		r.map_err(|e| anyhow!("{}: {e}", n.name))?;
		self.scopes.iter().rev().find_map(|s| s.get(&k)).cloned().ok_or_else(|| anyhow!("node '{}' has no output '{socket}'", n.name))
	}
	fn node(&mut self, n: &Node) -> Result<()> {
		if n.mute || n.kind == "missing" {
			return self.pass_through(n);
		}
		match n.kind.as_str() {
			"group" => return self.group(n),
			"group_input" => return self.group_input(n),
			_ => {}
		}
		let e = *EMIT.read().get(&n.kind).ok_or_else(|| anyhow!("node type '{}' does not work in a shader", n.kind))?;
		// a surface in a volume socket is nothing, and the other way round
		let vol = n.kind.starts_with("volume_") && n.kind != "volume_info";
		let surf = matches!(n.kind.as_str(), "holdout" | "background" | "thin_guide") || n.kind.starts_with("bsdf_");
		if if self.volume() { surf } else { vol } {
			let d = defs::def(DefKind::Node, &n.kind).unwrap();
			for o in &d.outputs {
				let v = self.empty();
				self.out(n, &o.name, Ty::Shader, &v);
			}
			return Ok(());
		}
		e(self, n)?;
		if self.target == Target::Picture {
			self.cover(n)?;
		}
		Ok(())
	}
	/// Nodes that know nothing of cover hand on that of their first colour.
	fn cover(&mut self, n: &Node) -> Result<()> {
		let Some(d) = defs::def(DefKind::Node, &n.kind) else { return Ok(()) };
		for o in d.outputs.iter().filter(|o| o.kind == SocketKind::Color) {
			let k = self.key(n.id, &o.name);
			let Some((v, Ty::Vec)) = self.scopes.last().unwrap().get(&k).cloned() else { continue };
			let own = self.key(n.id, "Alpha");
			let a = match self.scopes.last().unwrap().get(&own).cloned() {
				Some((a, Ty::Float)) => a,
				_ => match d.inputs.iter().find(|i| i.kind == SocketKind::Color) {
					Some(i) => {
						let a = self.input(n, &i.name, Ty::Rgba)?;
						if n.kind == "mix" && self.ps(n, "blend") == "mix" {
							let (b, f) = (self.input(n, "B", Ty::Rgba)?, self.f(n, "Fac")?);
							format!("mix(({a}).a, ({b}).a, clamp({f}, 0., 1.))")
						} else {
							format!("({a}).a")
						}
					}
					None => "1.".into(),
				},
			};
			self.scopes.last_mut().unwrap().remove(&k);
			self.out(n, &o.name, Ty::Rgba, &format!("vec4f({v}, {a})"));
		}
		Ok(())
	}
	/// Muted node: hand the first fitting input on.
	fn pass_through(&mut self, n: &Node) -> Result<()> {
		let d = crate::graph::sockets(self.doc, self.tree(), n);
		for o in &d.outputs {
			let ty = Ty::of(o.kind);
			let from = d.inputs.iter().find(|i| i.kind == o.kind && self.linked(n, &i.name)).or_else(|| d.inputs.iter().find(|i| Ty::of(i.kind) == ty));
			let e = match from {
				Some(i) => self.input(n, &i.name, ty)?,
				None => match ty {
					Ty::Float => "0.0".into(),
					Ty::Bool => "false".into(),
					Ty::Vec => "vec3f(0.)".into(),
					Ty::Rgba => "vec4f(0.)".into(),
					Ty::Shader => self.coerce("vec3f(0.)".into(), Ty::Vec, Ty::Shader),
					Ty::Thing => self.no_thing(),
				},
			};
			self.out(n, &o.name, ty, &e);
		}
		Ok(())
	}
	/// An output deep in groups by the names on the way there: `Rust/Edges/Noise.Fac`.
	pub fn far(&mut self, path: &str) -> Result<(String, Ty)> {
		let (way, socket) = path.rsplit_once('.').ok_or_else(|| anyhow!("'{path}' names no output"))?;
		// names have dots of their own: `Noise.001.Fac`
		let depth = self.frames.len();
		let mut r = Err(anyhow!("nothing is called '{path}'"));
		for (k, name) in way.split('/').enumerate() {
			let last = k == way.matches('/').count();
			let Some(n) = self.tree().find(name).cloned() else { break };
			if last {
				self.sight = Some((n.id, socket.into()));
				r = self.output(n.id, socket);
				self.sight = None;
				break;
			}
			let Some(g) = self.doc.node_groups.get(n.group).filter(|_| n.kind == "group") else { break };
			let f = self.inside(&n, &g.nodes);
			self.frames.push(f);
		}
		self.frames.truncate(depth);
		r
	}
	fn inside(&self, n: &Node, tree: &'a NodeTree) -> Frame<'a> {
		Frame { tree, call: Some(n.clone()), path: format!("{}/{}", self.key(n.id, "").0, n.id), zones: Vec::new() }
	}
	fn group(&mut self, n: &Node) -> Result<()> {
		let g = self.doc.node_groups.get(n.group).ok_or_else(|| anyhow!("no group chosen"))?;
		if self.frames.len() > 32 {
			bail!("groups are nested too deeply");
		}
		let f = self.inside(n, &g.nodes);
		self.frames.push(f);
		let mut got = Vec::new();
		let mut fail = None;
		if let Some(o) = g.nodes.by_kind("group_output").cloned() {
			for i in g.nodes.interface.iter().filter(|i| i.output) {
				let ty = Ty::of(SocketKind::from_name(&i.kind).unwrap_or_default());
				let r = if self.linked(&o, &i.name) {
					self.input(&o, &i.name, ty)
				} else {
					let v = i.default.clone();
					Ok(match ty {
						Ty::Float => self.num(v.f32()),
						Ty::Bool => v.as_bool().unwrap_or(false).to_string(),
						Ty::Vec | Ty::Rgba => self.vec(v.vec3().to_array()),
						Ty::Shader => self.coerce("vec3f(0.)".into(), Ty::Vec, Ty::Shader),
						Ty::Thing => self.no_thing(),
					})
				};
				match r {
					Ok(e) => got.push((i.name.clone(), ty, e)),
					Err(e) => fail = Some(e),
				}
			}
		}
		self.frames.pop();
		if let Some(e) = fail {
			return Err(e);
		}
		for (name, ty, e) in got {
			self.out(n, &name, ty, &e);
		}
		Ok(())
	}
	fn group_input(&mut self, n: &Node) -> Result<()> {
		let inner = self.frames.pop().ok_or_else(|| anyhow!("group input outside a group"))?;
		let Some(call) = inner.call.clone() else {
			self.frames.push(inner);
			bail!("group input outside a group");
		};
		let mut got = Vec::new();
		let mut fail = None;
		for i in inner.tree.interface.iter().filter(|i| !i.output) {
			let ty = Ty::of(SocketKind::from_name(&i.kind).unwrap_or_default());
			let r = if self.linked(&call, &i.name) {
				self.input(&call, &i.name, ty)
			} else {
				let v = call.inputs.get(&i.name).cloned().filter(|v| *v != Value::None).unwrap_or(i.default.clone());
				if v == Value::None && ty == Ty::Vec {
					Ok(if i.name.contains("Normal") { format!("(*{}).N", self.sh) } else { format!("(*{}).Po", self.sh) })
				} else {
					Ok(match ty {
						Ty::Float => self.num(v.f32()),
						Ty::Bool => v.as_bool().unwrap_or(false).to_string(),
						Ty::Vec | Ty::Rgba => self.vec(v.vec3().to_array()),
						Ty::Shader => self.coerce("vec3f(0.)".into(), Ty::Vec, Ty::Shader),
						Ty::Thing => self.no_thing(),
					})
				}
			};
			match r {
				Ok(e) => got.push((i.name.clone(), ty, e)),
				Err(e) => fail = Some(e),
			}
		}
		self.frames.push(inner);
		if let Some(e) = fail {
			return Err(e);
		}
		for (name, ty, e) in got {
			self.out(n, &name, ty, &e);
		}
		Ok(())
	}
	/// Write code into its own `{ }`: what is computed there is not visible outside.
	pub fn block(&mut self, open: &str, f: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
		self.line(&format!("{open} {{"));
		self.scopes.push(Cache::default());
		self.memo.push(Default::default());
		let r = f(self);
		self.scopes.pop();
		self.memo.pop();
		self.line("}");
		r
	}
	/// A socket as a function of the shading point, for nodes that look at it in several places (bump).
	pub fn function(&mut self, n: &Node, socket: &str, ty: Ty) -> Result<String> {
		let name = format!("{}_@@", self.fresh("fn"));
		let body = std::mem::take(&mut self.body);
		let scopes = std::mem::replace(&mut self.scopes, vec![Cache::default()]);
		let memo = std::mem::replace(&mut self.memo, vec![Default::default()]);
		let sh = std::mem::replace(&mut self.sh, "s".into());
		let e = self.input(n, socket, ty);
		let inner = std::mem::replace(&mut self.body, body);
		self.scopes = scopes;
		self.memo = memo;
		self.sh = sh;
		let t = match ty {
			Ty::Float => "f32",
			Ty::Rgba => "vec4f",
			_ => "vec3f",
		};
		let _ = writeln!(self.funcs, "fn {name}(s: ptr<function, Sh>, m: u32) -> {t} {{\n{inner}\treturn {};\n}}", e?);
		Ok(name)
	}
}

fn context<'a>(doc: &'a Document, tree: &'a NodeTree, opt: Options, animated: bool, target: Target) -> Ctx<'a> {
	crate::init();
	Ctx {
		doc,
		opt,
		frames: vec![Frame { tree, call: None, path: String::new(), zones: Vec::new() }],
		body: String::new(),
		funcs: String::new(),
		scopes: vec![Cache::default()],
		memo: vec![Default::default()],
		busy: Vec::new(),
		sight: None,
		prog: Program::default(),
		n: 0,
		sh: "s".into(),
		animated,
		target,
		things: Vec::new(),
		deep: 0,
		dust: (0, false),
	}
}

/// Compile the surface of a tree. A broken graph gives a magenta surface and says why in `errors`.
/// The code has one entry, `fn mat_@@(s: ptr<function, Sh>, m: u32) -> Surf`.
pub fn compile(doc: &Document, tree: &NodeTree, opt: Options, animated: bool) -> Program {
	compile_socket(doc, tree, opt, animated, "Surface")
}
pub fn compile_socket(doc: &Document, tree: &NodeTree, opt: Options, animated: bool, socket: &str) -> Program {
	surface(context(doc, tree, opt, animated, Target::Surface), socket)
}
/// The node a tree ends in for a target.
pub fn output_node(tree: &NodeTree, target: Target) -> Option<&Node> {
	// of several the first one that is not switched off
	let of = |k: &str| tree.nodes.iter().find(|n| n.kind == k && !n.mute && n.params.get("active").and_then(Value::as_bool).unwrap_or(true)).or_else(|| tree.by_kind(k));
	match target {
		Target::Light => of("output_light"),
		Target::World => of("output_world"),
		_ => of("output_material").or_else(|| of("output_world")),
	}
}
fn surface(mut c: Ctx, socket: &str) -> Program {
	let out = output_node(c.tree(), c.target).cloned();
	let r = match &out {
		Some(o) if c.linked(o, socket) => {
			if c.target == Target::Surface && socket == "Surface" && c.linked(o, "Displacement") && c.material().is_none_or(|m| m.displacement != r3d_core::DisplacementMode::Displacement) {
				bend(&mut c, o).and_then(|_| c.s(o, socket))
			} else {
				c.s(o, socket)
			}
		}
		// only a volume: the shell itself is not there
		Some(o) if c.target == Target::Surface && c.linked(o, "Volume") => {
			c.uses(uses::ALPHA);
			c.line("var s0 = surf_new((*s).N); s0.alpha = 0.;");
			Ok("s0".into())
		}
		Some(_) => Err(anyhow!("nothing is connected to the output")),
		// no graph at all: a plain grey surface
		None if c.target == Target::Surface => {
			c.uses(uses::DIFFUSE | uses::DIELECTRIC);
			c.line("var s0 = surf_new((*s).N); s0.base = vec3f(.8); s0.spec = .04;");
			Ok("s0".into())
		}
		None => Err(anyhow!("the tree has no output")),
	};
	let ret = r.unwrap_or_else(|e| {
		c.prog = Program { errors: vec![format!("{e:#}")], uses: uses::EMIT, ..Default::default() };
		c.funcs.clear();
		c.body = "\tvar s0 = surf_new((*s).N); s0.emit = vec3f(1., 0., 1.); s0.alpha = 0.; s0.thru = vec3f(0.);\n".into();
		"s0".into()
	});
	let code = format!("{}fn mat_@@(s: ptr<function, Sh>, m: u32) -> Surf {{\n{}\treturn {ret};\n}}\n", c.funcs, c.body);
	let aov = if socket == "Surface" && c.target == Target::Surface && c.prog.errors.is_empty() { hand_out(&mut c) } else { String::new() };
	Program { code, aov, ..c.prog }
}
/// The functions behind AOV Output nodes.
fn hand_out(c: &mut Ctx) -> String {
	c.funcs.clear();
	let mut cases = String::new();
	let mut seen = Vec::new();
	for n in c.tree().nodes.iter().filter(|n| n.kind == "output_aov" && !n.mute).cloned().collect::<Vec<_>>() {
		let name = c.ps(&n, "name");
		for float in [false, true] {
			let k = aov_key(&name, float);
			if seen.contains(&k) {
				continue;
			}
			seen.push(k);
			let (socket, ty) = if float { ("Value", Ty::Float) } else { ("Color", Ty::Vec) };
			match c.function(&n, socket, ty) {
				Ok(f) => cases += &if float { format!("\t\tcase {k}u: {{ return vec4f({f}(s, m), 0., 0., 1.); }}\n") } else { format!("\t\tcase {k}u: {{ return vec4f({f}(s, m), 1.); }}\n") },
				Err(e) => c.prog.errors.push(format!("{}: {e:#}", n.name)),
			}
		}
	}
	if cases.is_empty() {
		return cases;
	}
	format!("{}fn aov_@@(s: ptr<function, Sh>, m: u32, id: u32) -> vec4f {{\n\tswitch (id) {{\n{cases}\t\tdefault: {{ return vec4f(0.); }}\n\t}}\n}}\n", c.funcs)
}
/// Displacement as a bent normal: the slope of the moved surface, from three places next to each other.
fn bend(c: &mut Ctx, o: &Node) -> Result<()> {
	let f = c.function(o, "Displacement", Ty::Vec)?;
	c.block("", |c| {
		c.line("let n = (*s).N; let x = any_tangent(n); let y = cross(n, x); let e = bump_step(s);");
		c.line(&format!("let d0 = {f}(s, m); var a = sh_move(s, x * e); let d1 = {f}(&a, m); var b = sh_move(s, y * e); let d2 = {f}(&b, m);"));
		c.line("let g = cross(x * e + d1 - d0, y * e + d2 - d0); if (dot(g, g) > 0.) { (*s).N = normalize(g); }");
		Ok(())
	})
}

/// The inside of a closed mesh: `fn vol_@@(s: ptr<function, Sh>, m: u32) -> Vol`, or None when the material has no volume.
/// The kernel must have `fn vol_grid(s: ptr<function, Sh>, name: u32) -> vec4f` for named grids.
pub fn compile_volume(doc: &Document, tree: &NodeTree, opt: Options, animated: bool) -> Option<Program> {
	let mut c = context(doc, tree, opt, animated, Target::Volume);
	let o = output_node(tree, Target::Volume)?.clone();
	if !c.linked(&o, "Volume") {
		return None;
	}
	c.lib("vol");
	let ret = c.s(&o, "Volume").unwrap_or_else(|e| {
		c.prog = Program { errors: vec![format!("{e:#}")], libs: ["vol".to_string()].into(), ..Default::default() };
		c.funcs.clear();
		c.body = "\tvar s0 = vol_new();\n".into();
		"s0".into()
	});
	c.uses(uses::VOLUME);
	let mut p = c.prog;
	p.code = format!("{}fn vol_@@(s: ptr<function, Sh>, m: u32) -> Vol {{\n{}\treturn {ret};\n}}\n", c.funcs, c.body);
	Some(p)
}
/// Light from outside: besides `mat_@@` the code has `fn world_@@(d: vec3f, kind: u32, m: u32) -> vec3f`, the radiance that
/// arrives from direction `d` for a ray of a kind (KIND_CAMERA, ...).
pub fn compile_world(doc: &Document, tree: &NodeTree, opt: Options, animated: bool) -> Program {
	let mut p = surface(context(doc, tree, opt, animated, Target::World), "Surface");
	p.code += "fn world_@@(d: vec3f, kind: u32, m: u32) -> vec3f {\n\tvar s: Sh; s.P = cams[cur].pos + d; s.Po = d; s.N = -d; s.Ng = -d; s.I = d; s.kind = kind; s.t = FAR; s.size = 1.; s.o2w = mat3x3f(1., 0., 0., 0., 1., 0., 0., 0., 1.);\n\tlet r = mat_@@(&s, m); return max(r.emit, vec3f(0.));\n}\n";
	p
}
/// The nodes of a lamp: `fn light_@@(s: ptr<function, Sh>, m: u32) -> vec3f`, what the lamp's own light is multiplied by. The
/// kernel fills `s`: the place on the lamp, the way the ray came, the matrix of the lamp; `s.mesh` = more numbers of the
/// lamp in the heap (nine of the matrix, one of the cone, colour with alpha, index, random), `s.tri` = 1 when a surface asks.
pub fn compile_light(doc: &Document, tree: &NodeTree, opt: Options, animated: bool) -> Program {
	let mut p = surface(context(doc, tree, opt, animated, Target::Light), "Surface");
	p.code += "fn light_@@(s: ptr<function, Sh>, m: u32) -> vec3f {\n\tlet r = mat_@@(s, m); return max(r.emit, vec3f(0.));\n}\n";
	p
}

/// One output of a node of a picture graph as `fn px_@@(s: ptr<function, Sh>, m: u32) -> vec4f`: colours with cover,
/// directions in xyz, numbers in x. The tree must be flat: no groups. Unlike the others this one fails.
pub fn compile_pixel(doc: &Document, tree: &NodeTree, opt: Options, node: u32, socket: &str) -> Result<Program> {
	let mut c = context(doc, tree, opt, false, Target::Picture);
	let (e, t) = c.output(node, socket)?;
	let e = match t {
		Ty::Rgba => e,
		Ty::Vec => format!("vec4f({e}, 1.)"),
		Ty::Float => format!("vec4f({e}, 0., 0., 1.)"),
		Ty::Bool => format!("vec4f(select(0., 1., {e}), 0., 0., 1.)"),
		Ty::Shader | Ty::Thing => bail!("a picture cannot be made of a surface"),
	};
	let mut p = c.prog;
	p.code = format!("{}fn px_@@(s: ptr<function, Sh>, m: u32) -> vec4f {{\n{}\treturn {e};\n}}\n", c.funcs, c.body);
	Ok(p)
}

pub type Shared = Arc<Program>;
