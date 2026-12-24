//! What tools need to know about the commands they drive: which ones wait for the mouse, their extra keys, what they
//! begin with in this view, and rails for things that slide. Tools with a life of their own implement `Modal`.
use crate::cx::Cx;
use crate::pick::{self, Vp};
use crate::tool::{Start, State, What};
use egui::{Key, Painter, Pos2, Ui, Vec2 as V2};
use glam::{Mat4, Vec3};
use r3d_core::{Command, Document, Drag, Mesh, Mode};
use r3d_render::view::{Overlay, View};
use serde_json::{Value as Json, json};

/// A tool that is more than one command driven by the mouse. It has the mouse and the keys until it is done.
pub trait Modal {
	fn update(&mut self, cx: &mut Cx, ui: &mut Ui, vp: &Vp, view: Option<&View>) -> State;
	/// Drawn into the picture.
	fn marks(&self, _: &Cx, _: &Vp, _: &mut Overlay) {}
	/// Drawn over the picture.
	fn front(&self, _: &Cx, _: &Vp, _: &Painter) {}
	/// The mouse wheel belongs to the tool instead of zooming.
	fn wheel(&self) -> bool {
		false
	}
	fn cursor(&self) -> egui::CursorIcon {
		egui::CursorIcon::Crosshair
	}
}
/// Makes such a tool for a command, or for a tool of the shelf by its name. None: it does not know it.
pub type Begin = fn(&mut Cx, &Vp, Option<&View>, Pos2, &str, &Start) -> Option<Box<dyn Modal>>;
static BEGIN: parking_lot::RwLock<Vec<Begin>> = parking_lot::RwLock::new(Vec::new());
pub fn register_modal(f: Begin) {
	BEGIN.write().push(f);
}
pub fn begin(cx: &mut Cx, vp: &Vp, view: Option<&View>, at: Pos2, id: &str, s: &Start) -> Option<Box<dyn Modal>> {
	let l: Vec<Begin> = BEGIN.read().clone();
	l.iter().find_map(|f| f(cx, vp, view, at, id, s))
}

/// Without the mouse they cannot know what to do.
const NEED_VIEW: &[&str] = &["mesh.knife", "mesh.bisect", "uv.project_from_view"];
/// Could be driven by the mouse, but have a good answer without it: a menu runs them at once, their settings can be
/// changed afterwards. From the tool shelf the mouse drives them.
const AT_ONCE: &[&str] = &[
	"mesh.merge_by_distance", "mesh.dissolve_limited", "mesh.decimate", "mesh.smooth", "mesh.laplacian_smooth", "mesh.randomize", "mesh.flatten", "mesh.to_circle", "mesh.space_evenly", "mesh.straighten", "mesh.make_planar",
	"mesh.set_normals", "mesh.solidify", "mesh.wireframe", "mesh.poke", "mesh.spin", "mesh.warp", "uv.stitch",
];
pub fn with_mouse(c: &Command) -> bool {
	NEED_VIEW.contains(&c.id) || c.drag.is_some() && !AT_ONCE.contains(&c.id)
}

/// What a key does while a command is driven.
#[derive(Clone, Copy, Debug)]
pub enum Aux {
	/// on and off
	Flip(&'static str),
	/// one word after the other
	Cycle(&'static str, &'static [&'static str]),
	/// the mouse drives something else from now on
	Drive(Drag),
}
type Keys = &'static [(Key, &'static str, Aux)];
const SLIDE: Keys = &[(Key::E, "even", Aux::Flip("even")), (Key::C, "clamp", Aux::Flip("clamp"))];
const NORMAL: Keys = &[(Key::S, "even", Aux::Flip("even"))];
const TILT: Keys = &[(Key::X, "along X", Aux::Cycle("axis", &["x"])), (Key::Y, "along Y", Aux::Cycle("axis", &["y"])), (Key::Z, "along Z", Aux::Cycle("axis", &["z"]))];
const AUX: &[(&str, Keys)] = &[
	(
		"mesh.bevel",
		&[
			(Key::A, "width", Aux::Drive(Drag::Length("offset"))),
			(Key::P, "profile", Aux::Drive(Drag::Factor("profile"))),
			(Key::V, "vertices", Aux::Cycle("affect", &["edges", "vertices"])),
			(Key::M, "measure", Aux::Cycle("offset_type", &["offset", "width", "depth"])),
			(Key::C, "clamp", Aux::Flip("clamp_overlap")),
			(Key::H, "harden", Aux::Flip("harden_normals")),
			(Key::U, "seam", Aux::Flip("mark_seam")),
			(Key::K, "sharp", Aux::Flip("mark_sharp")),
		],
	),
	("mesh.bevel_verts", &[(Key::A, "width", Aux::Drive(Drag::Length("offset"))), (Key::P, "profile", Aux::Drive(Drag::Factor("profile"))), (Key::C, "clamp", Aux::Flip("clamp_overlap"))]),
	("mesh.inset", &[(Key::O, "outset", Aux::Flip("outset")), (Key::I, "individual", Aux::Flip("individual")), (Key::B, "borders", Aux::Flip("boundary")), (Key::D, "depth", Aux::Drive(Drag::Length("depth"))), (Key::T, "width", Aux::Drive(Drag::Length("thickness")))]),
	("mesh.loop_cut", &[(Key::E, "even", Aux::Flip("even")), (Key::F, "other side", Aux::Flip("flipped"))]),
	("mesh.edge_slide", SLIDE),
	("mesh.vert_slide", SLIDE),
	("mesh.shrink_fatten", NORMAL),
	("mesh.extrude_normals", NORMAL),
	("mesh.extrude_faces", NORMAL),
	("mesh.shear", TILT),
	("mesh.bend", TILT),
	("mesh.offset_edge_loops", &[(Key::C, "clamp", Aux::Flip("clamp"))]),
	("mesh.poke", &[(Key::R, "relative", Aux::Flip("offset_relative"))]),
];
pub fn aux(id: &str) -> Keys {
	AUX.iter().find(|a| a.0 == id).map_or(&[], |a| a.1)
}
/// Up on the screen is more, instead of away from the middle.
pub fn vertical(id: &str) -> bool {
	["mesh.shrink_fatten", "mesh.push_pull", "mesh.extrude_normals", "mesh.extrude_faces", "mesh.poke", "mesh.solidify"].contains(&id)
}
/// To the side on the screen turns, instead of round the middle.
pub fn sideways(id: &str) -> bool {
	["mesh.shear", "mesh.dissolve_limited"].contains(&id)
}
/// There is no such thing as a negative one.
pub fn positive(id: &str) -> bool {
	["mesh.bevel", "mesh.bevel_verts", "mesh.inset", "mesh.merge_by_distance", "mesh.randomize"].contains(&id)
}
/// Commands that let what is near follow.
pub fn soft(id: &str) -> bool {
	["mesh.shrink_fatten", "mesh.push_pull", "mesh.to_sphere", "mesh.shear"].contains(&id)
}

/// Values that are multiplied: the mouse drives them by its distance from the middle.
pub fn ratio(id: &str) -> bool {
	["curve.radius", "mesh.skin_resize"].contains(&id)
}
/// What a driven value begins with: marks on edges and vertices with what they have.
pub fn from(cx: &Cx, id: &str) -> f32 {
	use r3d_core::attr::*;
	let (name, sel) = match id {
		"mesh.crease" => (CREASE, SEL_EDGE),
		"mesh.vert_crease" => (CREASE_VERT, SEL_VERT),
		"mesh.bevel_weight" => (BEVEL_EDGE, SEL_EDGE),
		"mesh.vert_bevel_weight" => (BEVEL_VERT, SEL_VERT),
		_ => return 0.0,
	};
	let Some(m) = cx.s.active_mesh().ok().and_then(|m| cx.s.doc.meshes.get(m.1)) else { return 0.0 };
	let (Some(v), Some(b)) = (m.floats(name), m.bools(sel)) else { return 0.0 };
	let l: Vec<f32> = v.iter().zip(b.iter()).filter(|x| *x.1 != 0).map(|x| *x.0).collect();
	l.iter().sum::<f32>() / l.len().max(1) as f32
}

/// World axis nearest to a direction, and whether it points the other way.
fn axis_of(d: Vec3, but: Option<usize>) -> (usize, bool) {
	let a = (0..3).filter(|i| Some(*i) != but).max_by(|a, b| d[*a].abs().total_cmp(&d[*b].abs())).unwrap();
	(a, d[a] < 0.0)
}
pub const AXES: [&str; 3] = ["x", "y", "z"];
/// Matrix of the picture: world to -1..1, for projections.
pub fn projection(vp: &Vp) -> Mat4 {
	vp.lens.projection(vp.rect.width() / vp.rect.height().max(1.0)) * vp.lens.view()
}
/// Fill in what depends on the view a command is started in. Returns where its middle is, if not at the selection.
pub fn prepare(cx: &Cx, vp: &Vp, s: &mut Start) -> Option<Vec3> {
	let What::Command(id) = s.what else { return None };
	let mut put = |k: &str, v: Json| {
		if s.params.get(k).is_none() {
			s.params[k] = v;
		}
	};
	match id {
		"mesh.shear" => {
			let (a, _) = axis_of(vp.right(), None);
			let (b, _) = axis_of(vp.up(), Some(a));
			put("axis", AXES[a].into());
			put("axis_ortho", AXES[b].into());
		}
		"mesh.bend" => {
			let (a, _) = axis_of(vp.right(), None);
			let (b, _) = axis_of(vp.forward(), Some(a));
			put("axis", AXES[a].into());
			put("about", AXES[b].into());
		}
		"mesh.spin" => {
			put("axis", json!((-vp.forward()).to_array()));
			return Some(cx.s.doc.active_scene().cursor.location);
		}
		_ => {}
	}
	None
}
/// Whether the axes of a command look the other way than the pointer goes.
pub fn turns_back(vp: &Vp, id: &str, p: &serde_json::Map<String, Json>) -> bool {
	let axis = |k: &str, or: usize| p.get(k).and_then(|a| a.as_str()).and_then(|a| AXES.iter().position(|x| *x == a)).unwrap_or(or);
	match id {
		"mesh.bend" => vp.forward()[axis("about", 2)] > 0.0,
		"mesh.shear" => (vp.right()[axis("axis", 0)] < 0.0) != (vp.up()[axis("axis_ortho", 2)] < 0.0),
		_ => false,
	}
}

/// Ways on the screen along which things slide, so that they stay under the pointer.
#[derive(Clone, Debug, Default)]
pub struct Rail {
	/// way for the full factor, the sign of that factor, the direction in the world a command wants to know
	ways: Vec<(V2, f32, Option<Vec3>)>,
	last: usize,
}
impl Rail {
	/// Factor for a movement of the pointer.
	pub fn at(&mut self, d: V2) -> (f32, Option<Vec3>) {
		let along = |w: &(V2, f32, Option<Vec3>)| d.dot(w.0) / w.0.length().max(1e-3);
		let best = (0..self.ways.len()).max_by(|a, b| along(&self.ways[*a]).total_cmp(&along(&self.ways[*b])));
		if let Some(b) = best
			&& along(&self.ways[b]) > along(&self.ways[self.last]) + 2.0
		{
			self.last = b;
		}
		let w = &self.ways[self.last];
		((along(w) / w.0.length().max(1e-3)).max(0.0) * w.1, w.2)
	}
}
/// Rails for the commands that slide. `run` runs the command with a factor.
pub fn rail(cx: &mut Cx, vp: &Vp, id: &str, at: Pos2, params: &serde_json::Map<String, Json>, base: &(Document, Mode)) -> Option<Rail> {
	let name = match id {
		"mesh.edge_slide" | "mesh.vert_slide" => "factor",
		"mesh.loop_cut" => "slide",
		_ => return None,
	};
	let (o, m) = cx.s.active_mesh().ok()?;
	let w = cx.last_scene()?.world.matrix(o);
	if id == "mesh.vert_slide" {
		let m = base.0.meshes.get(m)?;
		let on = pick::picked(m);
		let v = nearest(vp, w, m, on.iter().copied(), at)?;
		let p = w.transform_point3(m.positions[v as usize]);
		let q = vp.at(p)?;
		let ways: Vec<_> = m.edges.iter().filter(|e| e.contains(&v)).filter_map(|e| { let t = w.transform_point3(m.positions[(if e[0] == v { e[1] } else { e[0] }) as usize]); Some((vp.at(t)? - q, 1.0, Some(t - p))) }).filter(|w| w.0.length() > 1.0).collect();
		return (!ways.is_empty()).then_some(Rail { ways, last: 0 });
	}
	let mut run = |f: f32| -> Option<Mesh> {
		cx.s.restore(base.clone());
		let mut p = params.clone();
		p.insert(name.into(), json!(f));
		cx.s.quiet(id, Json::Object(p)).ok()?;
		cx.s.doc.meshes.get(m).cloned()
	};
	let (a, b, c) = (run(-0.5), run(0.0), run(0.5));
	cx.s.restore(base.clone());
	let (a, b, c) = (a?, b?, c?);
	let v = nearest(vp, w, &b, (0..b.verts() as u32).filter(|v| { let v = *v as usize; b.positions[v] != a.positions[v] || b.positions[v] != c.positions[v] }), at)? as usize;
	let on = |m: &Mesh| vp.at(w.transform_point3(m.positions[v]));
	let q = on(&b)?;
	let ways: Vec<_> = [(on(&c)?, 1.0), (on(&a)?, -1.0)].into_iter().map(|(p, s)| ((p - q) * 2.0, s, None)).filter(|w: &(V2, f32, _)| w.0.length() > 1.0).collect();
	(!ways.is_empty()).then_some(Rail { ways, last: 0 })
}
fn nearest(vp: &Vp, w: Mat4, m: &Mesh, l: impl Iterator<Item = u32>, at: Pos2) -> Option<u32> {
	l.filter_map(|v| Some((v, vp.at(w.transform_point3(m.positions[v as usize]))?.distance(at)))).min_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0)
}
