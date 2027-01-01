//! The 3D view: looking around, selecting, tools, shading, overlays.
use super::Editor;
use crate::widgets::{self, RightMenu as _, pill};
use crate::cx::Cx;
use crate::gizmo::{self, Nav, Pie};
use crate::i18n::{message, tr};
use crate::menus;
use crate::pick::{self, Sight, Vp};
use crate::props::{self, Num, labelled};
use crate::theme;
use crate::tool::{Start, State, Tool, What};
use egui::{Align2, Color32, CursorIcon, FontId, Key, PointerButton, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, Vec2 as V2};
use egui_phosphor::regular as icon;
use glam::{Mat4, Quat, Vec2, Vec3};
use r3d_core::{Camera, CameraKind, DataKind, Document, Engine, Id, Lens, Mesh, Mode, Object, Value};
use r3d_eval::EvalScene;
use r3d_render::view::nav::{Orbit, bounds};
use r3d_render::view::{Behind, Editing, Film, Input, Look, Overlay, Paint, Renderer, View, marks};
use r3d_render::live::Live;
use r3d_render::steady::Steady;
use r3d_render::{Job, Tracer};
use rustc_hash::{FxHashSet, FxHasher};
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::hash::{Hash, Hasher};
use std::time::Instant;

/// Tab of the side panel that shows what an add-on has.
const ADDON: u8 = 9;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Shading {
	Wire,
	#[default]
	Solid,
	Material,
	Rendered,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Opts {
	pub orbit: Orbit,
	pub camera: bool,
	pub camera_zoom: f32,
	pub camera_shift: [f32; 2],
	pub lock_camera: bool,
	pub shading: Shading,
	pub overlays: bool,
	pub grid: bool,
	pub origins: bool,
	pub parents: bool,
	pub cursor: bool,
	pub outline: bool,
	pub stats: bool,
	pub names: bool,
	pub gizmo: bool,
	pub ball: bool,
	pub xray: bool,
	pub xray_alpha: f32,
	pub cavity: f32,
	pub ao: f32,
	pub wires: f32,
	pub light: u32,
	pub paint: u32,
	pub single: [f32; 3],
	pub face_orientation: bool,
	pub panel: bool,
	pub toolbar: bool,
	pub tab: u8,
	/// name of the tab when it is one of an add-on
	pub page: String,
	pub tool: String,
	/// parts of a second the picture may take: 1 = full resolution
	pub trace_scale: u32,
	/// clean the grain of the traced picture
	pub clean: bool,
	/// the graph of the compositor over the rendered view: 0 never, 1 through the camera, 2 always
	pub compositor: u32,
	/// marks and numbers on what is being edited
	pub edit: super::overlays::Show,
}
impl Default for Opts {
	fn default() -> Self {
		Opts {
			orbit: Orbit::default(),
			camera: false,
			camera_zoom: 0.9,
			camera_shift: [0.0; 2],
			lock_camera: false,
			shading: Shading::Solid,
			overlays: true,
			grid: true,
			origins: true,
			parents: false,
			cursor: true,
			outline: true,
			stats: true,
			names: false,
			gizmo: true,
			ball: true,
			xray: false,
			xray_alpha: 0.5,
			cavity: 0.5,
			ao: 0.0,
			wires: 0.0,
			light: 0,
			paint: 0,
			single: [0.8; 3],
			face_orientation: false,
			panel: false,
			toolbar: true,
			tab: 0,
			page: String::new(),
			tool: "select".into(),
			trace_scale: 1,
			clean: true,
			compositor: 1,
			edit: Default::default(),
		}
	}
}
struct Glide {
	from: Orbit,
	to: Orbit,
	begin: Instant,
}
struct Traced {
	tracer: Tracer,
	run: Option<r3d_render::TraceSession>,
	seen: u64,
	/// batches sent per picture of the interface
	pace: u32,
	moved: Instant,
	scale: u32,
	live: Live,
	steady: Steady,
	/// number of the run, what the scene was then, and the quiet picture of it
	runs: u64,
	was: (u64, u64, bool),
	lit_now: bool,
	quiet: Option<egui_wgpu::wgpu::Buffer>,
	/// the scene in the light of the material preview, and what it was made from
	lit: Option<((u64, bool), Document)>,
	/// what the light depends on, and the graph over the picture
	cause: r3d_render::live::Cause,
	pane: parking_lot::Mutex<r3d_comp::comp::Pane>,
}
#[derive(Clone, Copy, PartialEq)]
enum Purpose {
	Select,
	/// the part of the picture that is rendered
	Render,
	Zoom,
}
enum Rubber {
	Box(Pos2),
	Lasso(Vec<Pos2>),
	/// painting a selection
	Circle,
}
#[derive(Clone, Copy, PartialEq)]
enum Move {
	Turn,
	Pan,
	Zoom,
}

/// Tools of the shelf that put something down where the button is pressed.
const AT_PRESS: [&str; 5] = ["mesh.knife", "mesh.loop_cut", "mesh.bisect", "curve.draw", super::measure::TOOL];

/// What a mode does with the mouse before the view gets to it: brushes, drawing. True when it took the input.
pub type Hook = fn(&mut Cx, &mut Ui, &egui::Response, &Vp, &View) -> bool;
static HOOKS: parking_lot::RwLock<Vec<(Mode, Hook)>> = parking_lot::RwLock::new(Vec::new());
pub fn register_hook(m: Mode, f: Hook) {
	HOOKS.write().push((m, f));
}
/// What is painted over the finished picture: names, brush cursors.
pub type Front = fn(&mut Cx, &mut Ui, &egui::Response, &Vp, &EvalScene);
static FRONT: parking_lot::RwLock<Vec<Front>> = parking_lot::RwLock::new(Vec::new());
pub fn register_front(f: Front) {
	FRONT.write().push(f);
}
/// Keys a mode wants before the view and the shortcuts of commands get them.
pub type KeysOf = fn(&mut Cx, &Ui, &Vp, Option<&View>, Pos2);
static KEYS: parking_lot::RwLock<Vec<KeysOf>> = parking_lot::RwLock::new(Vec::new());
pub fn register_keys(f: KeysOf) {
	KEYS.write().push(f);
}
/// Extra buttons of the toolbar by mode: command, icon.
static TOOLS: parking_lot::RwLock<Vec<(Mode, &'static str, &'static str)>> = parking_lot::RwLock::new(Vec::new());
pub fn register_tool(m: Mode, command: &'static str, icon: &'static str) {
	TOOLS.write().push((m, command, icon));
}
/// Tools that are no commands: name, icon, label, and whether they are there now.
type Own = (&'static str, &'static str, &'static str, fn(&Cx) -> bool);
static OWN: parking_lot::RwLock<Vec<Own>> = parking_lot::RwLock::new(Vec::new());
pub fn register_own_tool(id: &'static str, icon: &'static str, label: &'static str, when: fn(&Cx) -> bool) {
	OWN.write().push((id, icon, label, when));
}
/// Extra panels in the sidebar, by mode.
type Panel = fn(&mut Cx, &mut Ui);
type When = fn(&Cx) -> bool;
static PANELS: parking_lot::RwLock<Vec<(Option<Mode>, &'static str, When, Panel, bool)>> = parking_lot::RwLock::new(Vec::new());
pub fn register_panel(m: Option<Mode>, title: &'static str, f: Panel) {
	PANELS.write().push((m, title, |_| true, f, true));
}
/// The same, closed at first.
pub fn register_folded(m: Mode, title: &'static str, f: Panel) {
	PANELS.write().push((Some(m), title, |_| true, f, false));
}
/// The same for a panel that is only there when it has something to show.
pub fn register_panel_if(m: Mode, title: &'static str, when: When, f: Panel) {
	PANELS.write().push((Some(m), title, when, f, true));
}

/// Counting a million vertices in every frame would be felt.
#[derive(Default)]
struct Counted {
	/// stamp of the document: objects, chosen parts of the mesh
	doc: Option<(u64, Mode)>,
	objects: usize,
	chosen: Option<[usize; 3]>,
	/// the evaluated scene: vertices, faces, triangles
	scene: Option<(usize, u64, u64)>,
	parts: [usize; 3],
}
impl Counted {
	fn fresh(&mut self, cx: &Cx, s: &EvalScene) {
		let doc = (cx.s.doc.stamp(), cx.s.mode);
		if self.doc.replace(doc) != Some(doc) {
			self.objects = r3d_eval::visible_objects(&cx.s.doc, false).len();
			let edited = if View3d::edits(cx) { cx.s.active_mesh().ok() } else { None };
			self.chosen = edited.and_then(|(_, m)| cx.s.doc.meshes.get(m)).map(|m| [r3d_core::attr::SEL_VERT, r3d_core::attr::SEL_EDGE, r3d_core::attr::SEL_FACE].map(|a| m.bools(a).map_or(0, |b| b.iter().filter(|x| **x != 0).count())));
		}
		let scene = (std::ptr::from_ref(s) as usize, doc.0, s.time.to_bits());
		if self.scene.replace(scene) != Some(scene) {
			self.parts = s.instances.iter().fold([0; 3], |n, i| [n[0] + i.mesh.verts(), n[1] + i.mesh.src.faces(), n[2] + i.mesh.indices.len()]);
		}
	}
}
pub struct View3d {
	id: u64,
	o: Opts,
	glide: Option<Glide>,
	view: Option<View>,
	tex: crate::shown::Shown,
	traced: Option<Traced>,
	rubber: Option<Rubber>,
	/// the next left drag draws a box
	/// waiting for a box to be drawn, and what for
	boxing: Option<Purpose>,
	purpose: Purpose,
	circle: f32,
	pie: Option<Pie>,
	dragging: Option<Move>,
	hot: Option<gizmo::Handle>,
	stamp: u64,
	vp: Option<Vp>,
	framed: bool,
	/// which file it was framed for
	file: u64,
	/// what floated over the picture last time
	pills: Vec<Rect>,
	/// the tools at the bottom, and how wide the switches in the corner are
	dock: Option<Rect>,
	corner: f32,
	/// the numbers in the corner, and what they were counted in
	counted: Counted,
	/// brushes bring their own tab of the sidebar
	mode: Mode,
}
impl Default for View3d {
	fn default() -> Self {
		static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
		View3d {
			id: N.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
			o: Opts::default(),
			glide: None,
			view: None,
			tex: Default::default(),
			traced: None,
			rubber: None,
			boxing: None,
			purpose: Purpose::Select,
			circle: 28.0,
			pills: Vec::new(),
			dock: None,
			corner: 0.0,
			counted: Counted::default(),
			pie: None,
			dragging: None,
			hot: None,
			stamp: 0,
			vp: None,
			framed: false,
			file: 0,
			mode: Mode::Object,
		}
	}
}
pub fn context(cx: &Cx) -> &'static str {
	match cx.s.mode {
		Mode::Object => "object",
		Mode::Edit => match cx.active().and_then(|a| cx.s.doc.objects.get(a)).and_then(|o| o.data).map(|d| d.kind) {
			Some(DataKind::Curve) if writing(cx).is_some() => "text",
			Some(DataKind::Curve) => "curve",
			Some(DataKind::Armature) => "armature",
			Some(DataKind::Lattice) => "lattice",
			Some(DataKind::Drawing) => "draw",
			_ => "edit",
		},
		Mode::Pose => "pose",
		Mode::Sculpt => "sculpt",
		Mode::WeightPaint => "weight",
		Mode::VertexPaint => "vertex",
		Mode::TexturePaint => "texture",
		Mode::Draw => "draw",
		Mode::ParticleEdit => "hair",
	}
}
/// How what is moved with the selection follows less and less.
const FALLOFF: &[(&str, &str)] = &[("smooth", "Smooth"), ("sphere", "Sphere"), ("root", "Root"), ("inverse_square", "Inverse Square"), ("sharp", "Sharp"), ("linear", "Linear"), ("constant", "Constant"), ("random", "Random")];
/// The 3D text that is active.
pub fn writing(cx: &Cx) -> Option<Id<r3d_core::Curve>> {
	let c = cx.s.doc.objects.get(cx.active()?)?.data_id::<r3d_core::Curve>()?;
	cx.s.doc.curves.get(c).filter(|c| c.text.enabled).map(|_| c)
}
/// Menus shown for a mode, by the first part of the menu paths of commands.
fn menu_names(cx: &Cx) -> &'static [&'static str] {
	match context(cx) {
		"object" => &["Select", "Add", "Object"],
		"edit" => &["Select", "Add", "Mesh", "Vertex", "Edge", "Face", "UV"],
		"curve" => &["Select", "Add", "Curve"],
		"armature" => &["Select", "Add", "Armature"],
		"lattice" => &["Select", "Lattice"],
		"text" => &["Text"],
		"pose" => &["Select", "Pose"],
		"sculpt" => &["Sculpt", "Mask", "Face Sets"],
		"weight" => &["Weights"],
		"draw" => &["Stroke", "Shape", "Text", "Layer", "Frame", "Callout", "Motion"],
		_ => &["Paint"],
	}
}
fn modes(cx: &Cx) -> Vec<(Mode, &'static str, &'static str)> {
	let k = cx.active().and_then(|a| cx.s.doc.objects.get(a)).and_then(|o| o.data).map(|d| d.kind);
	let mut l = vec![(Mode::Object, "Object", icon::CUBE)];
	match k {
		Some(DataKind::Mesh) => l.extend([
			(Mode::Edit, "Edit", icon::POLYGON),
			(Mode::Sculpt, "Sculpt", icon::HAND_GRABBING),
			(Mode::VertexPaint, "Vertex Paint", icon::PAINT_BRUSH_BROAD),
			(Mode::WeightPaint, "Weight Paint", icon::GRADIENT),
			(Mode::TexturePaint, "Texture Paint", icon::PAINT_BRUSH),
		]),
		Some(DataKind::Curve | DataKind::Lattice | DataKind::Text) => l.push((Mode::Edit, "Edit", icon::POLYGON)),
		Some(DataKind::Armature) => l.extend([(Mode::Edit, "Edit", icon::POLYGON), (Mode::Pose, "Pose", icon::PERSON_SIMPLE_RUN)]),
		Some(DataKind::Drawing) => l.extend([(Mode::Edit, "Edit", icon::POLYGON), (Mode::Draw, "Draw", icon::PENCIL)]),
		Some(DataKind::Hair) => l.push((Mode::ParticleEdit, "Comb", icon::WAVES)),
		_ => {}
	}
	l
}
fn set_mode(cx: &mut Cx, m: Mode) {
	cx.run("mode.set", json!({ "mode": m.as_str() }));
	// a new shape is selected as a whole when it is edited for the first time
	if cx.s.mode == Mode::Edit
		&& let Some(i) = cx.fresh.iter().position(|o| Some(*o) == cx.active())
	{
		cx.fresh.swap_remove(i);
		let c = match context(cx) { "edit" => "mesh.select_all", "curve" => "curve.select_all", _ => return };
		let _ = cx.s.quiet(c, json!({}));
	}
}
fn hash(f: impl FnOnce(&mut FxHasher)) -> u64 {
	let mut h = FxHasher::default();
	f(&mut h);
	h.finish()
}
fn lens_bits(l: &Lens, h: &mut FxHasher) {
	l.matrix.to_cols_array().iter().chain([&l.tan, &l.shift.x, &l.shift.y, &l.focus, &l.aperture, &l.near, &l.far]).for_each(|v| v.to_bits().hash(h));
	(l.kind as u32).hash(h);
}

impl Editor for View3d {
	fn rest(&mut self) {
		(self.view, self.traced, self.tex) = (None, None, Default::default());
	}
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		if cx.view == 0 {
			cx.view = self.id;
		}
		let rect = ui.available_rect_before_wrap();
		if rect.width() < 8.0 || rect.height() < 8.0 {
			return;
		}
		cx.views.push((self.id, rect));
		if self.mode != cx.s.mode {
			self.mode = cx.s.mode;
			if super::brush::kit(self.mode).is_some() {
				self.o.tab = 1;
			}
		}
		if let Some(t) = cx.tab {
			(self.o.tab, self.o.panel) = (t, true);
		}
		if let Some(s) = &cx.shading {
			self.o.shading = serde_json::from_value(json!(s)).unwrap_or_default();
		}
		if let Some(t) = &cx.pick_tool {
			self.o.tool.clone_from(t);
		}
		if let Some(Json::Object(l)) = &cx.overlays {
			let mut o = self.save();
			for (k, v) in l {
				if o.get(k).is_some() {
					o[k.as_str()] = v.clone();
				} else {
					o["edit"][k.as_str()] = v.clone();
				}
			}
			self.load(&o);
		}
		self.body(cx, ui, rect);
	}
	fn save(&self) -> Json {
		serde_json::to_value(&self.o).unwrap_or_default()
	}
	fn load(&mut self, j: &Json) {
		if let Ok(o) = serde_json::from_value(j.clone()) {
			self.o = o;
			self.framed = true;
		}
	}
}

impl View3d {
	// ---- the camera
	fn camera(&self, cx: &Cx) -> Id<Object> {
		r3d_eval::camera_at(&cx.s.doc, cx.time())
	}
	/// Rectangle of the camera's picture on the screen.
	fn camera_frame(&self, cx: &Cx, rect: Rect) -> Rect {
		let a = cx.aspect();
		let fit = if rect.width() / rect.height() > a { V2::new(rect.height() * a, rect.height()) } else { V2::new(rect.width(), rect.width() / a) };
		Rect::from_center_size(rect.center() + V2::from(self.o.camera_shift) * rect.width(), fit * self.o.camera_zoom)
	}
	fn lens(&self, cx: &Cx, s: &EvalScene, rect: Rect) -> Lens {
		if self.o.camera
			&& let Some(l) = s.camera
		{
			let f = self.camera_frame(cx, rect);
			let (va, ca) = (rect.width() / rect.height(), cx.aspect());
			let k = f.width() / rect.width();
			let o = (f.center() - rect.center()) / rect.size() * 2.0;
			let sx = l.shift.x * k - o.x * 0.5;
			let sy = (l.shift.y * ca * f.height() / rect.height() + o.y * 0.5) / va;
			return Lens { tan: l.tan / k, shift: Vec2::new(sx, sy), ..l };
		}
		self.o.orbit.lens()
	}
	/// Stop looking through the camera, staying where it is.
	fn leave_camera(&mut self, s: &EvalScene) {
		if !self.o.camera {
			return;
		}
		self.o.camera = false;
		if let Some(l) = s.camera {
			let r = Quat::from_mat3(&r3d_core::decompose(l.matrix).1);
			let d = self.o.orbit.distance.max(1e-3);
			self.o.orbit.rotation = r;
			self.o.orbit.center = l.position() + l.forward() * d;
			self.o.orbit.ortho = l.kind == CameraKind::Orthographic;
		}
	}
	fn glide(&mut self, to: Orbit) {
		self.glide = Some(Glide { from: self.o.orbit, to, begin: Instant::now() });
	}
	fn frame(&mut self, cx: &mut Cx, all: bool, rect: Rect) {
		let s = cx.scene();
		let sel: FxHashSet<_> = cx.s.doc.selected().into_iter().collect();
		let f = |o: Id<Object>| sel.contains(&o);
		let b = if all || (sel.is_empty() && cx.s.mode == Mode::Object) {
			bounds(&s, None)
		} else if cx.s.mode == Mode::Object {
			bounds(&s, Some(&f))
		} else {
			let l = super::bones::extent(cx, &s).map_or_else(|| pick::points(cx, &s), |l| l.into_iter().map(|p| (p, glam::Mat3::IDENTITY)).collect());
			if l.is_empty() { cx.active().and_then(|a| bounds(&s, Some(&move |o| o == a))) } else { Some(l.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(a, b), p| (a.min(p.0), b.max(p.0)))) }
		};
		self.leave_camera(&s);
		if let Some(b) = b {
			let mut o = self.o.orbit;
			let one = (b.1 - b.0).length() < 1e-5;
			let d = o.distance;
			o.frame(b, rect.width() / rect.height());
			if one {
				o.distance = d.min(5.0);
			}
			self.glide(o);
		}
	}
	fn write_camera(&self, cx: &mut Cx, m: Mat4) {
		let c = self.camera(cx);
		cx.begin("Camera to View");
		if cx.s.doc.objects.get(c).is_some() {
			r3d_core::commands::set_world(&mut cx.s.doc, c, m);
			for p in ["location", "rotation_euler"] {
				if cx.motion_of(c.into(), p).is_some() {
					let p = format!("{}/{p}", cx.path(c));
					cx.key(&p);
				}
			}
		}
	}

	fn navigate(&mut self, cx: &mut Cx, ui: &Ui, resp: &egui::Response, rect: Rect) {
		let s = match cx.last_scene() {
			Some(s) => s,
			None => cx.scene(),
		};
		let (delta, mods, wheel, pinch, at) = ui.input(|i| {
			let w: f32 = i.events.iter().filter_map(|e| if let egui::Event::MouseWheel { unit, delta, .. } = e { Some(match unit { egui::MouseWheelUnit::Point => delta.y / 50.0, _ => delta.y }) } else { None }).sum();
			(i.pointer.delta(), i.modifiers, w, i.zoom_delta(), i.pointer.latest_pos())
		});
		let over = resp.contains_pointer();
		// a drag that began here goes on outside
		let middle = resp.dragged_by(PointerButton::Middle) || (cx.prefs.emulate_middle && mods.alt && resp.dragged_by(PointerButton::Primary));
		self.dragging = middle.then_some(if mods.command { Move::Zoom } else if mods.shift { Move::Pan } else { Move::Turn });
		let vp = Vp::new(self.lens(cx, &s, rect), rect, 1.0);
		let mut o = self.o.orbit;
		let mut touched = false;
		if let Some(m) = self.dragging.filter(|_| delta != V2::ZERO) {
			self.glide = None;
			ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
			if self.o.camera && !self.o.lock_camera {
				match m {
					Move::Turn => {
						self.leave_camera(&s);
						o = self.o.orbit;
					}
					Move::Pan => {
						self.o.camera_shift[0] += delta.x / rect.width();
						self.o.camera_shift[1] += delta.y / rect.width();
						return;
					}
					Move::Zoom => {
						self.o.camera_zoom = (self.o.camera_zoom * (1.0 - delta.y * 0.006)).clamp(0.05, 60.0);
						return;
					}
				}
			}
			if self.o.camera {
				// steer the camera itself
				let Some(l) = s.camera else { return };
				let mut c = o;
				c.rotation = Quat::from_mat3(&r3d_core::decompose(l.matrix).1);
				c.distance = l.focus.clamp(1e-3, 1e5);
				c.center = l.position() + l.forward() * c.distance;
				self.steer(cx, &mut c, m, delta, rect, &s);
				let p = c.center + c.rotation * Vec3::Z * c.distance;
				self.write_camera(cx, Mat4::from_rotation_translation(c.rotation, p));
				return;
			}
			self.steer(cx, &mut o, m, delta, rect, &s);
			touched = true;
		}
		let z = if over && cx.tool.is_none() && cx.modal.as_ref().is_none_or(|m| !m.wheel()) && !matches!(self.rubber, Some(Rubber::Circle)) { wheel } else { 0.0 };
		let by = 1.2f32.powf(z) * if over { pinch } else { 1.0 };
		if (by - 1.0).abs() > 1e-4 {
			self.glide = None;
			if self.o.camera {
				self.o.camera_zoom = (self.o.camera_zoom * by).clamp(0.05, 60.0);
			} else {
				let q = at.filter(|_| cx.prefs.zoom_to_mouse).and_then(|p| vp.plane(p, o.center, vp.forward()));
				o.zoom(by, q);
				touched = true;
			}
		}
		if touched {
			self.o.orbit = o;
			ui.ctx().request_repaint();
		}
	}
	fn steer(&self, cx: &Cx, o: &mut Orbit, m: Move, d: V2, rect: Rect, s: &EvalScene) {
		match m {
			Move::Turn => {
				let old = o.rotation;
				o.turn(Vec2::new(d.x, d.y) * 0.0065);
				if o.ortho && old.dot(o.rotation).abs() < 0.9999999 {
					// leaving a straight view of an axis goes back to perspective, as people expect
					if (Orbit { rotation: old, ..*o }).axis().is_some() {
						o.ortho = false;
					}
				}
				if cx.prefs.orbit_selection
					&& let Some(p) = pick::center(cx, s)
				{
					let q = o.rotation * old.inverse();
					o.center = p + q * (o.center - p);
				}
			}
			Move::Pan => o.pan(Vec2::new(d.x, d.y) / rect.width()),
			Move::Zoom => o.zoom(1.0 - d.y * 0.008, None),
		}
	}

	// ---- keys that belong to the view
	fn keys(&mut self, cx: &mut Cx, ui: &Ui, vp: &Vp, s: &EvalScene) {
		let at = ui.input(|i| i.pointer.latest_pos()).unwrap_or(vp.rect.center());
		for (k, n) in [("Numpad1", "front"), ("Ctrl+Numpad1", "back"), ("Numpad3", "right"), ("Ctrl+Numpad3", "left"), ("Numpad7", "top"), ("Ctrl+Numpad7", "bottom")] {
			if cx.press(k) {
				self.look(s, n);
			}
		}
		let step = 15f32.to_radians();
		for (k, d) in [("Numpad4", Vec2::new(step, 0.0)), ("Numpad6", Vec2::new(-step, 0.0)), ("Numpad8", Vec2::new(0.0, step)), ("Numpad2", Vec2::new(0.0, -step))] {
			if cx.press(k) {
				self.leave_camera(s);
				let mut o = self.o.orbit;
				o.turn(d);
				self.glide(o);
			}
		}
		if cx.press("Numpad9") {
			self.leave_camera(s);
			let mut o = self.o.orbit;
			o.turn(Vec2::new(std::f32::consts::PI, 0.0));
			self.glide(o);
		}
		if cx.press("Numpad5") {
			self.leave_camera(s);
			self.o.orbit.ortho = !self.o.orbit.ortho;
		}
		if cx.press("Numpad0") {
			self.o.camera = !self.o.camera && s.camera.is_some();
			(self.o.camera_zoom, self.o.camera_shift) = (0.9, [0.0; 2]);
			if s.camera.is_none() {
				cx.say(tr("The scene has no camera"));
			}
		}
		if cx.press("Ctrl+Numpad0")
			&& let Some(a) = cx.active()
			&& cx.s.doc.objects.get(a).is_some_and(|o| o.data_id::<Camera>().is_some())
		{
			let p = Json::from(cx.s.doc.objects.get(a).unwrap().name.clone());
			cx.run("prop.set", json!({ "path": "scene/camera", "value": p }));
			self.o.camera = true;
		}
		if cx.press("Ctrl+Alt+Numpad0") {
			let m = Mat4::from_rotation_translation(self.o.orbit.rotation, self.o.orbit.position());
			self.write_camera(cx, m);
			cx.commit();
			self.o.camera = true;
		}
		if cx.press("Numpad.") {
			self.frame(cx, false, vp.rect);
		}
		if cx.press("Home") {
			self.frame(cx, true, vp.rect);
		}
		if cx.press("Shift+C") {
			cx.set("scene/cursor/location", &Vec3::ZERO.into());
			self.frame(cx, true, vp.rect);
		}
		for (k, d) in [("Ctrl+Numpad4", (-0.1, 0.0)), ("Ctrl+Numpad6", (0.1, 0.0)), ("Ctrl+Numpad8", (0.0, -0.1)), ("Ctrl+Numpad2", (0.0, 0.1))] {
			if cx.press(k) {
				self.leave_camera(s);
				let mut o = self.glide.as_ref().map_or(self.o.orbit, |g| g.to);
				o.pan(-Vec2::new(d.0, d.1));
				self.glide(o);
			}
		}
		for (k, by) in [("NumpadAdd", 1.25), ("NumpadSubtract", 0.8)] {
			if !cx.press(k) {
			} else if self.o.camera {
				self.o.camera_zoom = (self.o.camera_zoom * by).clamp(0.05, 60.0);
			} else {
				let mut o = self.glide.as_ref().map_or(self.o.orbit, |g| g.to);
				o.zoom(by, None);
				self.glide(o);
			}
		}
		if cx.press("N") {
			self.o.panel = !self.o.panel;
		}
		if cx.press("T") {
			self.o.toolbar = !self.o.toolbar;
		}
		if cx.press("Alt+Z") {
			self.o.xray = !self.o.xray;
		}
		if cx.press("Shift+Alt+Z") {
			self.o.overlays = !self.o.overlays;
		}
		if cx.press("Shift+Z") {
			self.o.shading = if self.o.shading == Shading::Wire { Shading::Solid } else { Shading::Wire };
		}
		if cx.press("Z") {
			self.pie = Some(Pie::new("shading", at, Key::Z, &[("Wire", "Wireframe"), ("Solid", "Solid"), ("Material", "Material Preview"), ("Rendered", "Rendered")]));
		}
		if cx.press(".") {
			self.pie = Some(Pie::new("pivot", at, Key::Period, &[("individual", "Individual Origins"), ("median", "Median Point"), ("cursor", "3D Cursor"), ("bounds", "Bounding Box Center"), ("active", "Active Element")]));
		}
		if cx.press(",") {
			self.pie = Some(Pie::new("orientation", at, Key::Comma, &[("local", "Local"), ("global", "Global"), ("normal", "Normal"), ("view", "View"), ("gimbal", "Gimbal"), ("cursor", "Cursor"), ("parent", "Parent")]));
		}
		if cx.press("`") {
			self.pie = Some(Pie::new("view", at, Key::Backtick, &[("left", "Left"), ("right", "Right"), ("bottom", "Bottom"), ("top", "Top"), ("front", "Front"), ("back", "Back"), ("camera", "Camera"), ("selected", "Selected")]));
		}
		if cx.press("Shift+S") {
			self.pie = Some(Pie::new(
				"snap",
				at,
				Key::S,
				&[("sel_cursor", "Selection to Cursor"), ("cursor_sel", "Cursor to Selected"), ("cursor_origin", "Cursor to World Origin"), ("cursor_active", "Cursor to Active"), ("sel_grid", "Selection to Grid"), ("cursor_grid", "Cursor to Grid")],
			));
		}
		if cx.press("Tab") {
			let l = modes(cx);
			if cx.s.mode != Mode::Object {
				set_mode(cx, Mode::Object);
			} else if let Some(m) = l.get(1) {
				set_mode(cx, if m.0 == Mode::Edit && l.iter().any(|x| x.0 == Mode::Draw) { Mode::Draw } else { m.0 });
			}
		}
		if cx.press("Ctrl+Tab") {
			let l = modes(cx);
			if l.iter().any(|m| m.0 == Mode::Pose) {
				set_mode(cx, if cx.s.mode == Mode::Pose { Mode::Object } else { Mode::Pose });
			} else {
				let names: Vec<(&str, &str)> = l.iter().map(|m| (m.0.as_str(), m.1)).collect();
				self.pie = Some(Pie::new("mode", at, Key::Tab, &names));
			}
		}
		if cx.press("Shift+Tab") {
			let v = !cx.s.doc.active_scene().tools.snap;
			cx.set("scene/tools/snap", &Value::Bool(v));
		}
		if cx.press("O") {
			let v = !cx.s.doc.active_scene().tools.proportional;
			cx.set("scene/tools/proportional", &Value::Bool(v));
		}
		if cx.press("Shift+O") {
			self.pie = Some(Pie::new("falloff", at, Key::O, FALLOFF));
		}
		let sculpting = matches!(cx.s.mode, Mode::Sculpt | Mode::WeightPaint | Mode::VertexPaint | Mode::TexturePaint | Mode::Draw | Mode::ParticleEdit) || context(cx) == "draw";
		if !sculpting {
			for (k, w) in [("G", What::Move), ("R", What::Turn), ("S", What::Scale)] {
				if cx.press(k) {
					cx.start = Some(Start::new(w));
				}
			}
			if cx.press("W") {
				self.o.tool = "select".into();
			}
			if cx.press("B") {
				self.boxing = Some(Purpose::Select);
			}
			// in edit mode Ctrl+B is the bevel
			if cx.s.mode != Mode::Edit && cx.press("Ctrl+B") {
				if !self.o.camera {
					self.o.camera = cx.s.doc.objects.get(self.camera(cx)).is_some();
				}
				if self.o.camera {
					self.boxing = Some(Purpose::Render);
				}
			}
			if cx.press("Ctrl+Alt+B") {
				cx.set("scene/render/use_region", &Value::Bool(false));
			}
			if cx.press("Shift+B") {
				self.boxing = Some(Purpose::Zoom);
			}
			if cx.press("C") {
				self.rubber = Some(Rubber::Circle);
			}
			if cx.s.mode == Mode::Object {
				if cx.press("A") {
					cx.run("object.select", json!({ "action": "all" }));
				}
				if cx.press("Alt+A") {
					cx.run("object.select", json!({ "action": "none" }));
				}
				if cx.press("Ctrl+I") {
					cx.run("object.select", json!({ "action": "invert" }));
				}
				for (k, p) in [("Alt+G", json!({ "location": [0, 0, 0] })), ("Alt+R", json!({ "rotation_euler": [0, 0, 0], "rotation_quaternion": [0, 0, 0, 1] })), ("Alt+S", json!({ "scale": [1, 1, 1] }))] {
					if cx.press(k) {
						let l: Vec<Json> = cx.s.doc.selected().into_iter().flat_map(|o| { let q = cx.path(o); p.as_object().unwrap().iter().map(move |(k, v)| json!({ "id": "prop.set", "params": { "path": format!("{q}/{k}"), "value": v } })).collect::<Vec<_>>() }).collect();
						cx.batch(tr("Clear Transform"), l);
					}
				}
			}
			if cx.press("Shift+A") {
				cx.popup = Some(("Add".into(), at));
			}
			if cx.press("X") || cx.press("Delete") {
				let m = match context(cx) { "edit" => "Delete", "curve" => "Delete", "armature" => "Armature/Delete", _ => "" };
				if menus::exists(cx, m) {
					cx.popup = Some((m.into(), at));
				} else if cx.s.mode == Mode::Object {
					cx.run("object.delete", json!({}));
				}
			}
		}
	}
	fn look(&mut self, s: &EvalScene, n: &str) {
		self.leave_camera(s);
		// on the way somewhere the direction changes, not the place
		let mut o = self.glide.as_ref().map_or(self.o.orbit, |g| g.to);
		if o.preset(n) {
			o.ortho = true;
			self.glide(o);
		}
	}
	fn chosen(&mut self, cx: &mut Cx, kind: &str, v: &str, vp: &Vp) {
		let s = cx.scene();
		match kind {
			"falloff" => cx.set("scene/tools/proportional_falloff", &v.into()),
			"shading" => self.o.shading = match v { "Wire" => Shading::Wire, "Solid" => Shading::Solid, "Material" => Shading::Material, _ => Shading::Rendered },
			"pivot" => cx.set("scene/tools/pivot", &v.into()),
			"orientation" => cx.set("scene/tools/orientation", &v.into()),
			"mode" => {
				if let Some(m) = modes(cx).iter().find(|m| m.0.as_str() == v) {
					set_mode(cx, m.0);
				}
			}
			"view" => match v {
				"camera" => self.o.camera = s.camera.is_some(),
				"selected" => self.frame(cx, false, vp.rect),
				v => self.look(&s, v),
			},
			"snap" => {
				let c = pick::center(cx, &s);
				let cur = cx.s.doc.active_scene().cursor.location;
				let k = r3d_render::studio::grid_size(vp.unit(cur) * vp.rect.width() * 0.5);
				let grid = |p: Vec3| Vec3::new((p.x / k).round() * k, (p.y / k).round() * k, (p.z / k).round() * k);
				let to = match v {
					"cursor_origin" => Some(Vec3::ZERO),
					"cursor_sel" => c,
					"cursor_active" => cx.active().map(|a| s.world.matrix(a).w_axis.truncate()),
					"cursor_grid" => Some(grid(cur)),
					_ => None,
				};
				if let Some(p) = to {
					cx.run("prop.set", json!({ "path": "scene/cursor/location", "value": p.to_array() }));
				} else if let Some(c) = c {
					let d = if v == "sel_cursor" { cur } else { grid(c) } - c;
					crate::tool::shift(cx, d);
				}
			}
			_ => {}
		}
	}

	// ---- selecting
	fn show_bits(cx: &Cx) -> u32 {
		let t = &cx.s.doc.active_scene().tools;
		(t.select_vert as u32 | (t.select_edge as u32) << 1 | (t.select_face as u32) << 2).max(1)
	}
	fn edits(cx: &Cx) -> bool {
		context(cx) == "edit" && cx.s.reg.get("mesh.select").is_some()
	}
	fn click(&mut self, cx: &mut Cx, vp: &Vp, p: Pos2, m: egui::Modifiers, s: &EvalScene) {
		let Some(v) = &self.view else { return };
		if Self::edits(cx) {
			return super::modelling::click(cx, vp, v, p, m);
		}
		if select_with(cx, vp, s, &Region::Point(p), if m.shift { "toggle" } else { "set" }) {
			return;
		}
		if cx.s.mode != Mode::Object {
			return;
		}
		let q = pick::near(&cx.draw, v, vp, p, 5.0, 0);
		let mut marks = pick::marks(cx, s, vp, if self.o.camera { self.camera(cx) } else { Id::NONE });
		// bones inside a body are only found where they are seen
		let wall = q.as_ref().and_then(|q| q.nearest().map(|i| (q.points[i] - vp.lens.position()).dot(vp.forward())));
		marks.retain(|m| m.2 <= wall.unwrap_or(f32::MAX) * 1.0001 || cx.s.doc.objects.get(m.0).is_some_and(|o| o.show_in_front || o.data.is_none_or(|d| d.kind != DataKind::Armature)));
		let mark = pick::clicked_mark(&marks, p, 13.0);
		let solid = q.as_ref().and_then(|q| q.nearest().map(|i| q.ids[i])).and_then(|i| pick::object_of(cx, i)).filter(|o| cx.s.doc.objects.get(*o).is_some_and(|o| !o.hide_select));
		// a lamp in front of a wall is meant when the pointer is right on it
		match mark.or(solid) {
			Some(o) => {
				let x = cx.s.doc.objects.get(o).unwrap();
				let name = x.name.clone();
				let act = if m.shift { if x.selected && cx.active() == Some(o) { "remove" } else { "add" } } else { "set" };
				cx.run("object.select", json!({ "objects": [name], "action": act }));
			}
			None if !m.shift && !cx.s.doc.selected().is_empty() => {
				cx.run("object.select", json!({ "action": "none" }));
			}
			None => {}
		}
	}
	fn region(&mut self, cx: &mut Cx, vp: &Vp, r: &Region, action: &str, s: &EvalScene) {
		let Some(v) = &self.view else { return };
		let b = r.bounds();
		let through = self.o.xray || self.o.shading == Shading::Wire;
		if Self::edits(cx) {
			let bits = Self::show_bits(cx);
			let (mut vs, mut es, mut fs) = (Vec::new(), Vec::new(), Vec::new());
			if through {
				let Some((o, m)) = cx.s.active_mesh().ok().and_then(|(o, m)| Some((o, cx.s.doc.meshes.get(m)?))) else { return };
				let w = s.world.matrix(o);
				let on: Vec<Option<Pos2>> = m.positions.iter().map(|p| vp.at(w.transform_point3(*p))).collect();
				let hid = |n: &str, i: usize| pick::on(m.bools(n), i);
				let inside: Vec<bool> = on.iter().enumerate().map(|(i, p)| p.is_some_and(|p| r.has(p)) && !hid(r3d_core::attr::HIDE_VERT, i)).collect();
				if bits & 1 != 0 {
					vs = inside.iter().enumerate().filter(|x| *x.1).map(|x| x.0 as u32).collect();
				}
				if bits & 2 != 0 {
					es = m.edges.iter().enumerate().filter(|e| inside[e.1[0] as usize] && inside[e.1[1] as usize]).map(|e| e.0 as u32).collect();
				}
				if bits & 4 != 0 {
					fs = (0..m.faces()).filter(|&f| !hid(r3d_core::attr::HIDE_FACE, f)).filter(|&f| { let v = m.face_verts(f); vp.at(w.transform_point3(v.iter().map(|v| m.positions[*v as usize]).sum::<Vec3>() / v.len() as f32)).is_some_and(|p| r.has(p)) }).map(|f| f as u32).collect();
				}
			} else {
				let (x, y) = vp.pixel(b.min);
				let (x1, y1) = vp.pixel(b.max);
				let Ok(q) = cx.draw.probe(v, x, y, (x1 - x).max(1) as u32, (y1 - y).max(1) as u32, bits) else { return };
				let mut seen = FxHashSet::default();
				for (i, id) in q.ids.iter().enumerate() {
					let p = Pos2::new((q.x + i as u32 % q.w) as f32 / vp.ppp, (q.y + i as u32 / q.w) as f32 / vp.ppp) + vp.rect.min.to_vec2();
					if *id != 0 && !seen.contains(id) && r.has(p) {
						seen.insert(*id);
						match Renderer::element(v, *id) {
							Some((1, i)) => vs.push(i),
							Some((2, i)) => es.push(i),
							Some((_, i)) => fs.push(i),
							None => {}
						}
					}
				}
			}
			cx.run("mesh.select", json!({ "verts": vs, "edges": es, "faces": fs, "action": action }));
			return;
		}
		if select_with(cx, vp, s, r, action) {
			return;
		}
		if cx.s.mode != Mode::Object {
			return;
		}
		let (x, y) = vp.pixel(b.min);
		let (x1, y1) = vp.pixel(b.max);
		let Ok(q) = cx.draw.probe(v, x, y, (x1 - x).max(1) as u32, (y1 - y).max(1) as u32, 0) else { return };
		let mut hit: FxHashSet<Id<Object>> = FxHashSet::default();
		let mut seen = FxHashSet::default();
		for (i, id) in q.ids.iter().enumerate() {
			let p = Pos2::new((q.x + i as u32 % q.w) as f32 / vp.ppp, (q.y + i as u32 / q.w) as f32 / vp.ppp) + vp.rect.min.to_vec2();
			if *id != 0 && !seen.contains(id) && r.has(p) {
				seen.insert(*id);
				hit.extend(pick::object_of(cx, *id));
			}
		}
		hit.extend(pick::marks(cx, s, vp, Id::NONE).into_iter().filter(|m| r.has(m.1)).map(|m| m.0));
		let names: Vec<String> = hit.into_iter().filter_map(|o| cx.s.doc.objects.get(o)).filter(|o| !o.hide_select).map(|o| o.name.clone()).collect();
		if names.is_empty() {
			if action == "set" && !cx.s.doc.selected().is_empty() {
				cx.run("object.select", json!({ "action": "none" }));
			}
		} else {
			cx.run("object.select", json!({ "objects": names, "action": action }));
		}
	}

	// ---- the picture
	fn body(&mut self, cx: &mut Cx, ui: &mut Ui, rect: Rect) {
		let ctx = ui.ctx().clone();
		let ppp = ctx.pixels_per_point();
		let resp = ui.interact(rect, ui.scope_id().with("view"), Sense::click_and_drag());
		// keys mean the same over what floats in the view
		let near = resp.contains_pointer() || !egui::Popup::is_any_open(&ctx) && ctx.input(|i| i.pointer.latest_pos()).is_some_and(|p| self.pills.iter().any(|r| r.contains(p)));
		if near && cx.tool.is_none() {
			cx.view = self.id;
		}
		let mine = cx.view == self.id;
		if !self.framed || self.file != cx.file {
			let first = !self.framed;
			self.framed = true;
			self.file = cx.file;
			let s = cx.scene();
			// a new file begins with everything in sight, lamps and cameras too
			let b = if cx.s.path.is_none() { bounds(&s, Some(&|_| true)) } else { bounds(&s, None) };
			if let Some(b) = b {
				if !first {
					(self.o.camera, self.o.orbit, self.glide) = (false, Orbit { lens: self.o.orbit.lens, ..Orbit::default() }, None);
				}
				self.o.orbit.frame(b, rect.width() / rect.height());
			}
		}
		if let Some(g) = &self.glide {
			let t = (g.begin.elapsed().as_secs_f32() / 0.16).min(1.0);
			let k = t * t * (3.0 - 2.0 * t);
			let (a, b) = (g.from, g.to);
			self.o.orbit = Orbit { center: a.center.lerp(b.center, k), rotation: a.rotation.slerp(b.rotation, k), distance: a.distance * (b.distance / a.distance).powf(k), ortho: if t >= 1.0 { b.ortho } else { a.ortho }, lens: b.lens };
			if t >= 1.0 {
				self.o.orbit = b;
				self.glide = None;
			}
			ctx.request_repaint();
		}
		self.navigate(cx, ui, &resp, rect);
		let mut s = cx.scene();
		if self.o.camera && s.camera.is_none() {
			self.o.camera = false;
		}
		let vp = Vp::new(self.lens(cx, &s, rect), rect, ppp);
		cx.frame = self.o.camera.then(|| self.camera_frame(cx, rect));
		self.vp = Some(vp);
		cx.eyes.push(vp);
		let pointer = resp.hover_pos();
		super::assets::over(cx, ui, &vp, self.view.as_ref(), &resp);

		// ---- tools
		if mine && let Some(st) = cx.start.take() {
			let at = pointer.or(ctx.input(|i| i.pointer.latest_pos())).filter(|p| rect.contains(*p)).unwrap_or(rect.center());
			let mut st = st;
			self.under(cx, &vp, at, &mut st);
			self.start_tool(cx, &vp, at, st);
			cx.presses.clear();
		}
		cx.show = self.o.edit.clone();
		cx.shelf.clone_from(&self.o.tool);
		let working = mine && (cx.tool.is_some() || cx.modal.is_some());
		let mut sight = false;
		if working && let Some(mut t) = cx.tool.take() {
			let ctrl = ctx.input(|i| i.modifiers.command);
			match t.update(cx, &vp, &ctx) {
				State::Going => {
					sight = t.needs_sight(cx, ctrl);
					cx.tool = Some(t);
				}
				State::Done | State::Cancelled => {}
			}
			ctx.request_repaint();
			s = cx.scene();
		}
		if working && let Some(mut t) = cx.modal.take() {
			match t.update(cx, ui, &vp, self.view.as_ref()) {
				State::Going => cx.modal = Some(t),
				_ => cx.hint.clear(),
			}
			ctx.request_repaint();
			s = cx.scene();
		}
		let mut took = working;
		if let Some(p) = &mut self.pie {
			took = true;
			if let Some(r) = p.show(&ctx) {
				let k = p.kind;
				self.pie = None;
				if let Some(v) = r {
					self.chosen(cx, k, &v, &vp);
				}
			}
			cx.presses.clear();
		}
		if !took && near && !ctx.text_edit_focused() {
			let l: Vec<KeysOf> = KEYS.read().clone();
			let at = pointer.unwrap_or(rect.center());
			l.iter().for_each(|f| f(cx, ui, &vp, self.view.as_ref(), at));
			self.keys(cx, ui, &vp, &s);
			let c = context(cx);
			// curves and lattices are edited with the keys meshes are edited with
			let l = [c, if cx.s.mode == Mode::Edit { "edit" } else { "paint" }];
			cx.shortcuts(&l[..if cx.s.mode == Mode::Edit || matches!(c, "vertex" | "texture") { 2 } else { 1 }]);
			s = cx.scene();
		}
		let hooks: Vec<Hook> = HOOKS.read().iter().filter(|h| h.0 == cx.s.mode).map(|h| h.1).collect();
		if !took
			&& self.dragging.is_none()
			&& !hooks.is_empty()
			&& let Some(v) = &self.view
		{
			took = hooks.iter().any(|f| f(cx, ui, &resp, &vp, v));
			s = cx.scene();
		}
		if !took {
			self.mouse(cx, ui, &resp, &vp, &s);
			s = cx.scene();
		}
		self.picture(cx, ui, &vp, &s, sight);
		self.front(cx, ui, &resp, &vp, &s, took);
	}
	fn start_tool(&self, cx: &mut Cx, vp: &Vp, at: Pos2, st: Start) {
		if let What::Command(id) = st.what
			&& let Some(m) = crate::modal::begin(cx, vp, self.view.as_ref(), at, id, &st)
		{
			cx.modal = Some(m);
			return;
		}
		cx.tool = Tool::start(cx, vp, at, st);
	}
	/// Begin the tool chosen in the shelf, with the button held down.
	fn shelf(&self, cx: &mut Cx, vp: &Vp, at: Pos2) {
		let id = self.o.tool.clone();
		let mut st = Start::new(What::Command(cx.s.reg.get(&id).map_or("", |c| c.id)));
		st.hold = true;
		self.under(cx, vp, at, &mut st);
		if let Some(m) = crate::modal::begin(cx, vp, self.view.as_ref(), at, &id, &st) {
			cx.modal = Some(m);
		} else if st.what != What::Command("") && (id != "mesh.loop_cut" || st.params.get("edge").is_some()) {
			cx.tool = Tool::start(cx, vp, at, st);
		}
	}
	/// Fill in what a command wants to know about the thing under the pointer.
	fn under(&self, cx: &Cx, vp: &Vp, at: Pos2, st: &mut Start) {
		let What::Command(id) = st.what else { return };
		let Some(c) = cx.s.reg.get(id) else { return };
		let (Some(v), true) = (&self.view, Self::edits(cx)) else { return };
		// a loop cut shows first where it would go
		if c.schema["properties"].get("edge").is_some()
			&& (st.hold || id != "mesh.loop_cut")
			&& st.params.get("edge").is_none()
			&& let Some(q) = pick::near(&cx.draw, v, vp, at, 40.0, 2)
			&& let Some((2, i)) = q.nearest().and_then(|i| Renderer::element(v, q.ids[i]))
		{
			st.params["edge"] = i.into();
		}
	}
	/// A box was drawn that does not select.
	fn boxed(&mut self, cx: &mut Cx, vp: &Vp, r: Rect, s: &EvalScene) {
		if r.width() < 4.0 || r.height() < 4.0 {
			return;
		}
		if self.purpose == Purpose::Render {
			let f = self.camera_frame(cx, vp.rect);
			let c = r.intersect(f);
			if c.is_positive() {
				let v = [(c.left() - f.left()) / f.width(), (c.top() - f.top()) / f.height(), c.width() / f.width(), c.height() / f.height()];
				cx.batch(tr("Render Region"), vec![json!({ "id": "prop.set", "params": { "path": "scene/render/region", "value": v } }), json!({ "id": "prop.set", "params": { "path": "scene/render/use_region", "value": true } })]);
			}
			return;
		}
		// ---- zoom: what is in the middle of the box comes to the middle of the view
		self.leave_camera(s);
		let mut o = self.o.orbit;
		let d = (vp.rect.center() - r.center()) / vp.rect.width();
		o.pan(Vec2::new(d.x, d.y));
		o.zoom((vp.rect.width() / r.width()).min(vp.rect.height() / r.height()), None);
		self.glide(o);
	}
	fn mouse(&mut self, cx: &mut Cx, ui: &Ui, resp: &egui::Response, vp: &Vp, s: &EvalScene) {
		let m = ui.input(|i| i.modifiers);
		let at = ui.input(|i| i.pointer.latest_pos()).unwrap_or(vp.rect.center());
		let start = ui.input(|i| i.pointer.press_origin()).unwrap_or(at);
		let action = |m: egui::Modifiers| if m.command { "remove" } else if m.shift { "add" } else { "set" };
		// ---- painting a selection with the circle
		if let Some(Rubber::Circle) = self.rubber {
			let (wheel, down, take, stop) = ui.input(|i| (i.smooth_scroll_delta().y, i.pointer.primary_down(), i.pointer.middle_down(), i.pointer.secondary_pressed() || i.key_pressed(Key::Escape) || i.key_pressed(Key::Enter)));
			self.circle = (self.circle - wheel * 0.15).clamp(4.0, 400.0);
			if stop {
				(self.rubber, cx.muted) = (None, true);
				cx.commit();
			} else if (down || take) && resp.contains_pointer() {
				self.region(cx, vp, &Region::Circle(at, self.circle), if take || m.shift { "remove" } else { "add" }, s);
			}
			ui.ctx().request_repaint();
			return;
		}
		if let Some(r) = &mut self.rubber {
			let (up, cancel, right) = ui.input(|i| (i.pointer.any_released(), i.key_pressed(Key::Escape), i.pointer.secondary_released()));
			if let Rubber::Lasso(l) = r
				&& l.last().is_none_or(|p| p.distance(at) > 3.0)
			{
				l.push(at);
			}
			if cancel {
				self.rubber = None;
			} else if up {
				let r = match self.rubber.take() {
					Some(Rubber::Box(a)) if self.purpose != Purpose::Select => return self.boxed(cx, vp, Rect::from_two_pos(a, at), s),
					Some(Rubber::Box(a)) => Region::Box(Rect::from_two_pos(a, at)),
					Some(Rubber::Lasso(l)) => Region::Lasso(l),
					_ => return,
				};
				// Ctrl holds the lasso of the right button itself
				let how = if right { if m.shift { "remove" } else { "add" } } else { action(m) };
				self.region(cx, vp, &r, how, s);
			}
			return;
		}
		let alt_middle = cx.prefs.emulate_middle && m.alt;
		// these begin where the button goes down, not where the pointer is once it has moved
		if AT_PRESS.contains(&self.o.tool.as_str()) && self.hot.is_none() && self.boxing.is_none() && !alt_middle && (!m.command || self.o.tool == super::measure::TOOL) && !cx.muted {
			if resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed()) {
				self.shelf(cx, vp, at);
			}
			if resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down()) {
				return;
			}
		}
		if resp.drag_started_by(PointerButton::Primary) && !alt_middle && !cx.muted {
			let box_for = self.boxing.take();
			self.purpose = box_for.unwrap_or(Purpose::Select);
			if box_for.is_some() {
				self.rubber = Some(Rubber::Box(start));
				return;
			}
			if let Some(h) = self.hot {
				let b = self.basis(cx, s, vp);
				cx.tool = Tool::start(cx, vp, start, h.start(b));
				return;
			}
			match self.o.tool.as_str() {
				"select" => self.rubber = Some(Rubber::Box(start)),
				"lasso" => self.rubber = Some(Rubber::Lasso(vec![start])),
				"cursor" => self.put_cursor(cx, vp, at),
				"move" | "rotate" | "scale" | "transform" | "tweak" => {
					let w = match self.o.tool.as_str() { "rotate" => What::Turn, "scale" => What::Scale, _ => What::Move };
					let mut st = Start::new(w);
					st.hold = true;
					cx.tool = Tool::start(cx, vp, start, st);
				}
				_ => self.shelf(cx, vp, start),
			}
			return;
		}
		if self.o.tool == "cursor" && resp.dragged_by(PointerButton::Primary) {
			self.put_cursor(cx, vp, at);
			return;
		}
		if resp.drag_started_by(PointerButton::Secondary) && m.command {
			self.rubber = Some(Rubber::Lasso(vec![start]));
			return;
		}
		if m.shift && !m.command && (resp.drag_started_by(PointerButton::Secondary) || resp.dragged_by(PointerButton::Secondary) || resp.clicked_by(PointerButton::Secondary)) {
			self.put_cursor(cx, vp, at);
			return;
		}
		if resp.clicked() && !alt_middle && !cx.muted {
			self.boxing = None;
			if self.o.tool == "cursor" {
				self.put_cursor(cx, vp, at);
			} else {
				self.click(cx, vp, at, m, s);
			}
		}
		if resp.double_clicked() && Self::edits(cx) {
			cx.run("mesh.select_loop", json!({ "action": "set" }));
		}
		if !m.shift && !m.command && !cx.muted {
			resp.right_menu(|ui| {
				let c = context(cx);
				let n = match c { "object" => "Object", "edit" => "Mesh", "curve" => "Curve", "armature" => "Armature", "pose" => "Pose", "text" => "Text", "lattice" => "Lattice", "draw" => "Stroke", _ => "Select" };
				let own = super::modelling::context_menu(cx);
				let n = if menus::exists(cx, own) { own } else { n };
				let title = n.rsplit('/').next().unwrap_or(n);
				ui.label(RichText::new(tr(title)).color(theme::DIM));
				ui.separator();
				menus::scroll(ui, |ui| menus::menu(cx, ui, n));
			});
		}
	}
	fn put_cursor(&self, cx: &mut Cx, vp: &Vp, p: Pos2) {
		let hit = self.view.as_ref().and_then(|v| pick::near(&cx.draw, v, vp, p, 0.0, 0)).and_then(|q| q.nearest().map(|i| q.points[i]));
		let c = cx.s.doc.active_scene().cursor.location;
		let n = if vp.ortho() || vp.forward().z.abs() < 0.1 { vp.forward() } else { Vec3::Z };
		let q = hit.or_else(|| vp.plane(p, if vp.ortho() { c } else { Vec3::ZERO }, n));
		if let Some(q) = q {
			cx.begin("3D Cursor");
			cx.set("scene/cursor/location", &Value::from(q));
		}
	}
	fn basis(&self, cx: &Cx, s: &EvalScene, vp: &Vp) -> glam::Mat3 {
		pick::basis(cx, s, vp, &cx.s.doc.active_scene().tools.orientation)
	}

	fn look_of(&self, cx: &Cx, vp: &Vp) -> Look {
		let o = &self.o;
		let mut l = Look {
			wireframe: o.shading == Shading::Wire,
			light: o.light,
			paint: match o.paint { 1 => Paint::Object, 2 => Paint::Random, 3 => Paint::Single, 4 => Paint::Vertex, _ => Paint::Material },
			single: o.single.into(),
			xray: if o.xray && o.shading != Shading::Rendered { o.xray_alpha } else { 1.0 },
			cavity: o.cavity,
			ao: o.ao,
			wires: if o.overlays { o.wires } else { 0.0 },
			// a line round every stroke would only be in the way of the pen
			outline: o.overlays && o.outline && context(cx) != "draw",
			face_orientation: o.overlays && o.face_orientation,
			heat: super::weights::heat(cx),
			..Default::default()
		};
		super::brush::look(cx, &mut l);
		let half = vp.lens.tan * if vp.ortho() {
			1.0
		} else if self.o.camera {
			// how far the free view is from its middle says nothing here: to the ground, at most to the middle of the world
			let (p, f) = (vp.lens.position(), vp.forward());
			let ground = -p.z / f.z;
			if ground > 0.0 { ground.min(p.length()) } else { p.length() }.max(1e-4)
		} else {
			self.o.orbit.distance.max(1e-4)
		};
		l.grid = if o.overlays && o.grid && !o.camera || o.overlays && o.grid && o.shading != Shading::Rendered { r3d_render::studio::grid_size(half) } else { 0.0 };
		if vp.ortho() {
			let f = vp.forward().abs();
			l.plane = if f.y > 0.9999 { 1 } else if f.x > 0.9999 { 2 } else { 0 };
		}
		l
	}
	fn picture(&mut self, cx: &mut Cx, ui: &Ui, vp: &Vp, s: &EvalScene, sight: bool) {
		let size = ((vp.rect.width() * vp.ppp).round().max(1.0) as u32, (vp.rect.height() * vp.ppp).round().max(1.0) as u32);
		let look = self.look_of(cx, vp);
		let c = |v: Vec3| r3d_render::view::rgba((v.x * 255.0) as u8, (v.y * 255.0) as u8, (v.z * 255.0) as u8, 255);
		let mut o = Overlay::default();
		let none = FxHashSet::default();
		if !self.traced_look(cx) {
			super::physics::smoke(s, vp, &mut o);
		}
		if self.o.overlays {
			let through = if self.o.camera { self.camera(cx) } else { Id::NONE };
			marks::draw(&marks::Marks { scene: s, lens: vp.lens, hidden: &none, through, select: c(look.select), active: c(look.active), origins: self.o.origins, parents: self.o.parents, cursor: self.o.cursor }, &mut o);
			for f in MARKS.read().iter() {
				f(cx, s, vp, &mut o);
			}
		}
		if let Some(t) = &cx.tool {
			t.marks(cx, vp, &mut o);
		}
		if let Some(t) = cx.modal.as_ref().filter(|_| cx.view == self.id) {
			t.marks(cx, vp, &mut o);
		}
		let edit = Self::edits(cx).then(|| cx.s.active_mesh().ok()).flatten().and_then(|(o, m)| Some(Editing { object: o, mesh: cx.s.doc.meshes.get(m)?.clone(), matrix: s.world.matrix(o), show: Self::show_bits(cx) | if self.o.overlays { self.o.edit.bits() } else { 0xf0 }, offset: if self.o.overlays && self.o.edit.retopology { self.o.edit.retopology_offset } else { 0.0 } }));
		let stamp = hash(|h| {
			cx.s.doc.stamp().hash(h);
			(s as *const EvalScene as usize).hash(h);
			s.time.to_bits().hash(h);
			lens_bits(&vp.lens, h);
			size.hash(h);
			(self.o.origins, self.o.parents, self.o.cursor, self.o.overlays, cx.tool.is_some(), sight).hash(h);
			cx.s.mode.as_str().hash(h);
			(o.lines.len(), o.dots.len(), o.tints.len()).hash(h);
			// long lists come from the document or from the settings
			let few = |b: &[u8], h: &mut FxHasher| if b.len() < 200_000 { b.hash(h) } else { b.len().hash(h) };
			few(bytemuck::cast_slice(&o.lines), h);
			few(bytemuck::cast_slice(&o.dots), h);
			few(bytemuck::cast_slice(&o.front_lines), h);
			few(bytemuck::cast_slice(&o.front_dots), h);
			few(bytemuck::cast_slice(&o.front_tints), h);
			serde_json::to_string(&self.o.edit).unwrap_or_default().hash(h);
		});
		if self.view.is_none() {
			self.view = Some(cx.draw.view(size));
		}
		// ---- what a snapping tool sees: everything but the thing it moves
		if sight && let (Some(t), Some(v)) = (&mut cx.tool, &mut self.view) {
			let hide = if cx.s.mode == Mode::Object { cx.s.doc.selected().into_iter().collect() } else { FxHashSet::default() };
			let i = Input { scene: s, stamp: stamp ^ 1, lens: vp.lens, size, look: &look, overlay: &Overlay::default(), edit: None, film: None, hidden: &hide, behind: None };
			if cx.draw.draw(v, &i).is_ok() {
				t.sight = Sight::new(&cx.draw, v);
			}
		}
		// ---- the path traced picture
		let mut film_error = None;
		if self.traced_look(cx) {
			if let Err(e) = self.trace(cx, ui, vp, size, s) {
				film_error = Some(format!("{e:#}"));
			}
		} else {
			self.traced = None;
		}
		if let Some(e) = film_error {
			cx.fail(e);
			self.o.shading = Shading::Solid;
		}
		let doc = self.traced.as_ref().and_then(|t| t.lit.as_ref()).map_or(&s.doc, |l| &l.1);
		let mut grade = doc.active_scene().grade.clone();
		if grade.lut.starts_with("//") {
			grade.lut = cx.s.abs_path(&grade.lut).to_string_lossy().into_owned();
		}
		let transparent = doc.active_scene().render.transparent;
		let clean = self.traced.as_ref().filter(|_| self.o.clean).and_then(|t| {
			t.live.clean().filter(|c| c.key == t.seen)
		});
		let film = self.traced.as_ref().and_then(|t| {
			if let Some(c) = &clean {
				return Some(Film { sum: &c.buffer, samples: 1, width: c.width, height: c.height, clean: true, seen: c.key ^ c.samples as u64, scale: size.0 as f32 / c.width as f32, grade: &grade, transparent });
			}
			let r = t.run.as_ref().filter(|r| r.done > 0)?;
			if let Some(b) = t.quiet.as_ref().filter(|_| self.o.clean) {
				return Some(Film { sum: b, samples: 1, width: r.job.width, height: r.job.height, clean: true, seen: t.runs << 32 | r.done as u64, scale: size.0 as f32 / r.job.width as f32, grade: &grade, transparent });
			}
			Some(Film { sum: t.tracer.film(), samples: r.done, width: r.job.width, height: r.job.height, clean: false, seen: r.done as u64, scale: size.0 as f32 / r.job.width as f32, grade: &grade, transparent })
		});
		// ---- the compositor over it
		let mut composed = None;
		if self.composes(cx)
			&& let (Some(f), Some(t)) = (&film, &self.traced)
		{
			let (w, h) = (f.width as f32, f.height as f32);
			let c = cx.frame.unwrap_or(vp.rect);
			let k = V2::new(w / vp.rect.width(), h / vp.rect.height());
			let rect = [(c.min.x - vp.rect.min.x) * k.x, (c.min.y - vp.rect.min.y) * k.y, c.width() * k.x, c.height() * k.y];
			let last = t.live.clean();
			let p = r3d_comp::comp::Picture { buffer: f.sum, stride: if f.clean { 4 } else { 12 }, scale: 1.0 / f.samples.max(1) as f32, size: (f.width, f.height), seen: f.seen, rect, lens: s.camera.filter(|_| self.o.camera).or(Some(vp.lens)), frame: cx.time(), layers: last.as_ref().and_then(|c| c.layers.as_ref()) };
			let root = cx.s.path.as_ref().and_then(|p| p.parent()).map(|p| p.to_path_buf());
			composed = Some(t.pane.lock().show(&cx.gpu, &cx.s.doc, root, &p));
		}
		let composed = match composed {
			Some(Err(e)) => {
				cx.fail(format!("{e:#}"));
				self.o.compositor = 0;
				None
			}
			Some(Ok(b)) => b,
			None => None,
		};
		let film = match (film, &composed) {
			(Some(f), Some((b, seen))) => Some(Film { sum: b, samples: 1, clean: true, seen: *seen, ..f }),
			(f, _) => f,
		};
		let behind = self.o.camera.then(|| {
			let (f, r) = (self.camera_frame(cx, vp.rect), vp.rect);
			Behind::of(&s.doc, self.camera(cx), [(f.left() - r.left()) / r.width(), (f.top() - r.top()) / r.height(), f.width() / r.width(), f.height() / r.height()])
		}).flatten();
		let v = self.view.as_mut().unwrap();
		let i = Input { scene: s, stamp, lens: vp.lens, size, look: &look, overlay: &o, edit: edit.as_ref(), film, hidden: &none, behind };
		match cx.draw.draw(v, &i) {
			Ok(true) => ui.ctx().request_repaint(),
			Ok(false) => {}
			Err(e) => cx.fail(format!("{e:#}")),
		}
		self.stamp = stamp;
		// ---- hand it to the interface
		let id = self.tex.show(cx, &v.shown, v.epoch as u64, egui_wgpu::wgpu::FilterMode::Nearest);
		ui.painter().image(id, vp.rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
	}
	/// Rendered, or the material preview where the card can trace rays.
	fn traced_look(&self, cx: &Cx) -> bool {
		self.o.shading == Shading::Rendered || self.o.shading == Shading::Material && cx.gpu.ray
	}
	/// Does the graph of the compositor belong over the picture?
	fn composes(&self, cx: &Cx) -> bool {
		self.o.shading == Shading::Rendered && (self.o.compositor == 2 || self.o.compositor == 1 && self.o.camera) && r3d_comp::comp::active(cx.s.doc.active_scene())
	}
	fn trace(&mut self, cx: &mut Cx, ui: &Ui, vp: &Vp, size: (u32, u32), s: &EvalScene) -> anyhow::Result<()> {
		let needs = if self.composes(cx) { r3d_comp::comp::needs(&cx.s.doc) } else { Vec::new() };
		let passes = r3d_render::passes::Wish::new(&needs, false)?;
		if self.traced.is_none() {
			let ctx = ui.ctx().clone();
			self.traced = Some(Traced { tracer: Tracer::new(cx.gpu.clone(), cx.eval.clone())?, run: None, seen: 0, pace: 1, moved: Instant::now(), scale: 1, live: Live::new(cx.gpu.clone(), move || ctx.request_repaint())?, steady: Steady::new(&cx.gpu), runs: 0, was: (0, 0, false), lit_now: true, quiet: None, lit: None, cause: Default::default(), pane: Default::default() });
		}
		let t = self.traced.as_mut().unwrap();
		let material = self.o.shading == Shading::Material;
		// the light of the preview stands round what is in the scene
		let stamp = cx.s.doc.stamp();
		let fast = cx.s.doc.active_scene().render.engine == Engine::Realtime;
		if !material && !fast {
			t.lit = None;
		} else if !material {
			if t.lit.as_ref().is_none_or(|l| l.0 != (stamp, false)) {
				t.lit = Some(((stamp, false), r3d_render::live::realtime(&cx.s.doc)));
			}
		} else if t.lit.as_ref().is_none_or(|l| l.0 != (stamp, true)) {
			let (c, r) = bounds(s, None).map_or((Vec3::ZERO, 1.0), |(a, b)| ((a + b) * 0.5, (b - a).length() * 0.5));
			t.lit = Some(((stamp, true), r3d_render::live::preview(&cx.s.doc, c, r, 0.0)));
		}
		let doc = t.lit.as_ref().map_or(&cx.s.doc, |l| &l.1);
		// neither the graph of the compositor nor the grade is a change of the light
		let cause = t.cause.of(&cx.s.doc);
		let seen = hash(|h| {
			(cause, &needs).hash(h);
			cx.time().to_bits().hash(h);
			cx.late.hash(h);
			lens_bits(&vp.lens, h);
			size.hash(h);
			(self.o.trace_scale, material).hash(h);
		});
		let want = doc.active_scene().render.preview_samples.max(1) as u32;
		let job = |scale: u32, doc: &Document, time: f64| Job { width: (size.0 / scale).max(1), height: (size.1 / scale).max(1), samples: want, lens: Some(vp.lens), final_quality: false, batch: 1, slices: 1, guide: true, passes: passes.clone(), ..Job::of(doc, time) };
		if t.seen != seen || t.run.is_none() {
			let quick = t.moved.elapsed().as_millis() < 350;
			(t.seen, t.moved) = (seen, Instant::now());
			// while things move, fewer pixels keep it fluid where the card is not fast enough
			let dt = ui.input(|i| i.unstable_dt);
			let coarse = quick && if t.scale > self.o.trace_scale.max(1) { dt > 0.015 } else { t.pace == 1 && dt > 0.045 };
			t.scale = self.o.trace_scale.max(1) * if coarse { 2 } else { 1 };
			let mut j = job(t.scale, doc, cx.time());
			// other grain every time, so that it averages out
			t.runs += 1;
			j.grain = t.runs as u32;
			t.run = Some(t.tracer.start(doc, j)?);
			let now = (cause, cx.time().to_bits(), material);
			if now.2 != t.was.2 {
				t.steady.reset();
			}
			(t.lit_now, t.was) = (now != t.was, now);
		} else if t.scale > self.o.trace_scale.max(1) && t.moved.elapsed().as_millis() > 180 {
			// it came to rest: full resolution now
			t.scale = self.o.trace_scale.max(1);
			t.runs += 1;
			t.lit_now = false;
			t.run = Some(t.tracer.start(doc, Job { grain: t.runs as u32, ..job(t.scale, doc, cx.time()) })?);
		}
		let dt = ui.input(|i| i.unstable_dt);
		t.pace = if dt < 0.02 { (t.pace + 1).min(12) } else if dt > 0.034 { (t.pace / 2).max(1) } else { t.pace };
		let run = t.run.as_mut().unwrap();
		for _ in 0..t.pace {
			if t.tracer.step(run).is_none() {
				break;
			}
		}
		if self.o.clean || run.job.passes.is_some() {
			// at rest the better, slower way; until then what earlier pictures know. The passes come with it
			if t.moved.elapsed().as_millis() > 200 || run.done >= run.job.samples {
				t.live.send(&t.tracer, run, t.seen)?;
			}
			if self.o.clean && run.done > 0 && t.live.clean().is_none_or(|c| c.key != t.seen) {
				t.quiet = Some(t.steady.show(&t.tracer, run, &vp.lens, t.runs, t.lit_now)?);
			}
			cx.traced = t.live.error().is_some() || t.live.clean().is_some_and(|c| c.key == t.seen && c.samples >= run.job.samples);
		} else {
			cx.traced = run.done >= run.job.samples;
		}
		if run.done < run.job.samples || t.scale > self.o.trace_scale.max(1) {
			ui.ctx().request_repaint();
		}
		Ok(())
	}

	// ---- drawn over the picture
	fn front(&mut self, cx: &mut Cx, ui: &mut Ui, resp: &egui::Response, vp: &Vp, s: &EvalScene, took: bool) {
		let p = ui.painter_at(vp.rect);
		let rect = vp.rect;
		if self.o.camera {
			let f = self.camera_frame(cx, rect);
			crate::sketch::over::screen(cx, ui, self.id, f, rect);
			let cam = cx.s.doc.objects.get(self.camera(cx)).and_then(|o| o.data_id::<Camera>()).and_then(|c| cx.s.doc.cameras.get(c)).cloned().unwrap_or_default();
			if cam.show_passepartout {
				let k = Color32::from_black_alpha((cam.passepartout_alpha.clamp(0.0, 1.0) * 255.0) as u8);
				for r in [
					Rect::from_min_max(rect.min, Pos2::new(rect.right(), f.top())),
					Rect::from_min_max(Pos2::new(rect.left(), f.bottom()), rect.max),
					Rect::from_min_max(Pos2::new(rect.left(), f.top()), Pos2::new(f.left(), f.bottom())),
					Rect::from_min_max(Pos2::new(f.right(), f.top()), Pos2::new(rect.right(), f.bottom())),
				] {
					if r.is_positive() {
						p.rect_filled(r, 0.0, k);
					}
				}
			}
			let thin = Stroke::new(1.0, Color32::from_white_alpha(110));
			p.rect_stroke(f, 0.0, Stroke::new(1.0, theme::BG), StrokeKind::Outside);
			p.rect_stroke(f, 0.0, thin, StrokeKind::Inside);
			let rs = &cx.s.doc.active_scene().render;
			if rs.use_region {
				let g = rs.region;
				let a = f.min + V2::new(g.x * f.width(), g.y * f.height());
				let b = Rect::from_min_size(a, V2::new(g.z * f.width(), g.w * f.height()));
				let l = [b.left_top(), b.right_top(), b.right_bottom(), b.left_bottom(), b.left_top()];
				p.extend(egui::Shape::dashed_line(&l, Stroke::new(1.4, Color32::from_rgb(230, 90, 60)), 6.0, 4.0));
			}
			if cam.show_thirds {
				for i in 1..3 {
					let k = i as f32 / 3.0;
					p.vline(f.left() + f.width() * k, f.y_range(), thin);
					p.hline(f.x_range(), f.top() + f.height() * k, thin);
				}
			}
			if cam.show_center {
				p.line_segment([f.center() - V2::new(8.0, 0.0), f.center() + V2::new(8.0, 0.0)], thin);
				p.line_segment([f.center() - V2::new(0.0, 8.0), f.center() + V2::new(0.0, 8.0)], thin);
			}
			if cam.show_safe_areas {
				p.rect_stroke(f.shrink2(f.size() * 0.05), 0.0, thin, StrokeKind::Inside);
				p.rect_stroke(f.shrink2(f.size() * 0.1), 0.0, thin, StrokeKind::Inside);
			}
		}
		// ---- handles on the selection
		self.hot = None;
		let tools: &[What] = match self.o.tool.as_str() {
			"move" => &[What::Move],
			"rotate" => &[What::Turn],
			"scale" => &[What::Scale],
			"transform" => &[What::Move, What::Turn, What::Scale],
			_ => &[],
		};
		if self.o.gizmo && self.o.overlays && !tools.is_empty() && cx.tool.is_none() && matches!(cx.s.mode, Mode::Object | Mode::Edit | Mode::Pose)
			&& let Some(c) = pick::center(cx, s)
		{
			let b = self.basis(cx, s, vp);
			self.hot = gizmo::show(&p, vp, c, b, tools, resp.hover_pos().filter(|_| !took));
			if self.hot.is_some() {
				ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
			}
		}
		if let Some(t) = cx.tool.as_ref().filter(|_| cx.view == self.id) {
			if let Some([a, b]) = t.rope(vp) {
				p.extend(egui::Shape::dashed_line(&[a, b], Stroke::new(1.0, Color32::from_white_alpha(170)), 5.0, 4.0));
			}
			ui.ctx().set_cursor_icon(CursorIcon::Move);
		}
		if let Some(t) = cx.modal.as_ref().filter(|_| cx.view == self.id) {
			t.front(cx, vp, &p);
			ui.ctx().set_cursor_icon(t.cursor());
		}
		// ---- selecting
		let at = ui.input(|i| i.pointer.latest_pos()).unwrap_or(rect.center());
		match &self.rubber {
			Some(Rubber::Box(a)) => {
				let r = Rect::from_two_pos(*a, at);
				p.rect(r, 0.0, Color32::from_white_alpha(14), Stroke::new(1.0, Color32::from_white_alpha(200)), StrokeKind::Inside);
				ui.ctx().request_repaint();
			}
			Some(Rubber::Lasso(l)) => {
				p.add(egui::Shape::closed_line(l.clone(), Stroke::new(1.0, Color32::from_white_alpha(200))));
				ui.ctx().request_repaint();
			}
			Some(Rubber::Circle) => {
				p.circle_stroke(at, self.circle, Stroke::new(1.2, Color32::from_white_alpha(210)));
				cx.hint = tr("Left: select, middle or Shift: deselect, wheel: size, right or Esc: done").into();
			}
			None if self.boxing.is_some() => {
				p.hline(rect.x_range(), at.y, Stroke::new(1.0, Color32::from_white_alpha(90)));
				p.vline(at.x, rect.y_range(), Stroke::new(1.0, Color32::from_white_alpha(90)));
				if ui.input(|i| i.key_pressed(Key::Escape) || i.pointer.secondary_pressed()) {
					self.boxing = None;
				}
			}
			None => {}
		}
		if self.o.overlays {
			let l: Vec<Front> = FRONT.read().clone();
			l.iter().for_each(|f| f(cx, ui, resp, vp, s));
		}
		super::brush::front(cx, ui, resp, vp, s);
		// ---- texts
		if self.o.names {
			for (id, _) in r3d_eval::visible_objects(&cx.s.doc, false) {
				if let Some((o, q)) = cx.s.doc.objects.get(id).zip(vp.at(s.world.matrix(id).w_axis.truncate())) {
					p.text(q + V2::new(8.0, -8.0), Align2::LEFT_BOTTOM, &o.name, FontId::proportional(11.0), if o.selected { theme::ACTIVE } else { theme::TEXT });
				}
			}
		} else {
			for (_, o, m) in cx.s.doc.objects.iter().filter(|o| o.1.show_name && !o.1.hide_viewport).map(|(i, o)| (i, o, s.world.matrix(i))) {
				if let Some(q) = vp.at(m.w_axis.truncate()) {
					p.text(q + V2::new(8.0, -8.0), Align2::LEFT_BOTTOM, &o.name, FontId::proportional(11.0), theme::TEXT);
				}
			}
		}
		self.float(cx, ui, resp, vp, s);
	}

	// ---- what floats over the picture
	/// Where one looks from, in a word.
	fn direction(&self, vp: &Vp) -> &'static str {
		if self.o.camera {
			return "Camera";
		}
		let f = vp.forward();
		match self.o.orbit.axis() {
			Some(0) => if f.z < 0.0 { "Top" } else { "Bottom" },
			Some(1) => if f.y > 0.0 { "Front" } else { "Back" },
			Some(_) => if f.x < 0.0 { "Right" } else { "Left" },
			None if self.o.orbit.ortho => "Orthographic",
			None => "Perspective",
		}
	}
	/// The mode and the menus above, the tools below, how it looks and where one looks from in the corners.
	fn float(&mut self, cx: &mut Cx, ui: &mut Ui, resp: &egui::Response, vp: &Vp, s: &EvalScene) {
		let all = vp.rect;
		let mut rect = all.shrink(8.0);
		self.pills.clear();
		if self.o.panel {
			rect.max.x = self.sidebar(cx, ui, all, s).left() - 8.0;
		}
		if rect.width() < 150.0 || rect.height() < 90.0 {
			return;
		}
		let right = if self.o.ball && self.o.overlays && rect.width() > 320.0 && rect.height() > 230.0 { self.compass(cx, ui, vp, s, rect) } else { rect.right() };
		let now = self.direction(vp);
		let look = pill(ui, "look", Pos2::new(right, rect.top()), Align2::RIGHT_TOP, all, |ui| {
			let text = if rect.width() > 460.0 { format!("{}  {}", icon::EYE, tr(now)) } else { icon::EYE.to_string() };
			let r = ui.add(egui::Button::new(text).frame_when_inactive(false));
			widgets::drop_on(&r, |ui| self.view_menu(cx, ui));
			widgets::tip(r, tr("View"), "", tr("Where to look from, and what this view shows"));
		});
		self.above(cx, ui, all, rect.left_top(), look.left() - 6.0 - rect.left());
		let corner = pill(ui, "display", rect.right_bottom(), Align2::RIGHT_BOTTOM, all, |ui| self.display(cx, ui, rect.width() > 600.0));
		// ---- the tools, one row higher when there is no room beside the corner
		let half = self.dock.map_or(150.0, |d| d.width() * 0.5);
		let high = half + corner.width() + 14.0 > rect.width() * 0.5;
		let at = Pos2::new(rect.center().x, if high { corner.top() - 6.0 } else { rect.bottom() });
		let dock = match context(cx) {
			_ if super::brush::kit(cx.s.mode).is_some() => super::brush::bar(cx, ui, all, at, true, resp.id, self.o.toolbar),
			_ if !self.o.toolbar => None,
			"draw" => Some(crate::sketch::panels::toolbar(cx, ui, all, at)),
			"text" => None,
			_ => Some(self.toolbar(cx, ui, all, at, rect.width())),
		};
		if dock.map(|d| d.width()) != self.dock.map(|d| d.width()) || corner.width() != self.corner {
			ui.ctx().request_repaint();
		}
		(self.dock, self.corner) = (dock, corner.width());
		self.pills.extend([look, corner]);
		self.pills.extend(dock);
		// ---- numbers, and the last operation over them
		let under = |w: f32| {
			let mut y = rect.bottom();
			for o in [Some(corner), dock].into_iter().flatten().filter(|o| rect.left() + w > o.left() - 8.0) {
				y = y.min(o.top() - 8.0);
			}
			y
		};
		let mut foot = under(190.0);
		if self.o.overlays && rect.width() > 300.0 && rect.height() > 240.0 {
			foot = self.numbers(cx, ui, s, Pos2::new(rect.left() + 6.0, foot), rect.width() - 12.0) - 8.0;
		}
		if cx.tool.is_none() && cx.modal.is_none() && cx.view == self.id {
			let foot = foot.min(under(262.0));
			menus::adjust(cx, ui, Rect::from_min_max(rect.min + V2::new(0.0, 44.0), Pos2::new(rect.right(), foot.max(rect.top() + 100.0))));
		}
	}
	/// The axes and what one looks around with. Gives how far to the right the rest may go.
	fn compass(&mut self, cx: &mut Cx, ui: &mut Ui, vp: &Vp, s: &EvalScene, rect: Rect) -> f32 {
		let r = if self.o.camera { Quat::from_mat3(&r3d_core::decompose(vp.lens.matrix).1) } else { self.o.orbit.rotation };
		let (b, n) = gizmo::ball(ui, Pos2::new(rect.right() - 38.0, rect.top() + 40.0), r);
		match n {
			Some(Nav::Turn(d)) => {
				self.leave_camera(s);
				let mut o = self.o.orbit;
				self.steer(cx, &mut o, Move::Turn, d, vp.rect, s);
				self.o.orbit = o;
			}
			Some(Nav::Look(a)) => self.look(s, ["right", "back", "top", "left", "front", "bottom"][a]),
			None => {}
		}
		let y = b.rect.bottom() + 6.0;
		// short views keep the corner below free
		if y + 118.0 < rect.bottom() - 50.0 {
			let r = pill(ui, "around", Pos2::new(rect.right() - 21.0, y), Align2::CENTER_TOP, vp.rect, |ui| {
				ui.vertical(|ui| {
					ui.spacing_mut().item_spacing.y = 1.0;
					for (i, tip, key, text, k) in [
						(icon::MAGNIFYING_GLASS_PLUS, "Zoom", "Wheel", "Drag up or down", 0),
						(icon::HAND, "Move the View", "Shift+Middle", "Drag in any direction", 1),
						(icon::VIDEO_CAMERA, "Camera View", "Numpad 0", "Look through the camera of the scene", 2),
						(icon::PERSPECTIVE, "Perspective / Orthographic", "Numpad 5", "Without perspective, things far away are as big as near ones", 3),
					] {
						let on = k == 2 && self.o.camera || k == 3 && self.o.orbit.ortho && !self.o.camera;
						let r = widgets::sized_icon(ui, i, on, V2::splat(25.0), 14.0);
						let r = if k < 2 { r.interact(Sense::click_and_drag()) } else { r };
						let d = r.drag_delta();
						let mut o = self.o.orbit;
						match k {
							0 if d != V2::ZERO => self.steer(cx, &mut o, Move::Zoom, d, vp.rect, s),
							1 if d != V2::ZERO => self.steer(cx, &mut o, Move::Pan, d, vp.rect, s),
							2 if r.clicked() => self.o.camera = !self.o.camera && s.camera.is_some(),
							3 if r.clicked() => o.ortho = !o.ortho,
							_ => {}
						}
						self.o.orbit = o;
						widgets::tip(r, tr(tip), key, tr(text));
					}
				});
			});
			self.pills.push(r);
		}
		self.pills.push(b.rect);
		b.rect.left() - 4.0
	}
	/// The mode, what is selected in it, and its menus; shorter when there is little room.
	fn above(&mut self, cx: &mut Cx, ui: &mut Ui, all: Rect, at: Pos2, room: f32) {
		let l = modes(cx);
		let now = *l.iter().find(|m| m.0 == cx.s.mode).unwrap_or(&l[0]);
		let paints = |m: Mode| matches!(m, Mode::VertexPaint | Mode::WeightPaint | Mode::TexturePaint);
		let (brushes, main): (Vec<_>, Vec<_>) = l.iter().copied().partition(|m| paints(m.0));
		let names: Vec<&str> = menu_names(cx).iter().copied().filter(|m| menus::exists(cx, m)).collect();
		let parts = context(cx) == "edit";
		// ---- how much of it fits
		let font = egui::TextStyle::Button.resolve(ui.style());
		let wide = |t: &str| ui.painter().layout_no_wrap(tr(t).to_string(), font.clone(), theme::TEXT).size().x;
		let words = main.iter().map(|m| wide(m.1)).sum::<f32>() + if brushes.is_empty() { 0.0 } else { wide(if paints(now.0) { now.1 } else { "Paint" }) + 14.0 };
		let signs = (main.len() + !brushes.is_empty() as usize) as f32 * 39.0 + 10.0;
		let part = if parts { 96.0 } else { 0.0 };
		let list = names.iter().map(|m| wide(m) + 18.0).sum::<f32>() + 46.0;
		let short = wide("Menu") + 80.0;
		let level = [signs + words + part + list, signs + wide(now.1) + part + list, signs + wide(now.1) + part + short].iter().position(|w| *w + 12.0 <= room).unwrap_or(3);
		// ---- the mode
		let mut to = None;
		let r = pill(ui, "mode", at, Align2::LEFT_TOP, all, |ui| {
			if level == 3 {
				let r = ui.add(egui::Button::new(format!("{}  {}", now.2, tr(now.1))).frame_when_inactive(false).right_text(RichText::new(icon::CARET_DOWN).size(10.0).color(theme::DIM)));
				widgets::menu_on(&r, |ui| mode_list(cx, ui, &l, &mut to));
				return;
			}
			for m in &main {
				let on = m.0 == now.0;
				let r = ui.add(egui::Button::selectable(on, if level == 0 || on { format!("{}  {}", m.2, tr(m.1)) } else { m.2.to_string() }));
				if r.clicked() && !on {
					to = Some(m.0);
				}
				let (key, text) = about(m.0);
				widgets::tip(r, tr(m.1), key, tr(text));
			}
			if !brushes.is_empty() {
				let on = paints(now.0);
				let (i, t) = if on { (now.2, now.1) } else { (icon::PAINT_BRUSH, "Paint") };
				let text = if level == 0 || on { format!("{i}  {}", tr(t)) } else { i.to_string() };
				let r = ui.add(egui::Button::selectable(on, (text, RichText::new(icon::CARET_DOWN).size(10.0).color(theme::DIM))));
				widgets::menu_on(&r, |ui| mode_list(cx, ui, &brushes, &mut to));
				widgets::tip(r, tr("Paint"), "", tr("Colours of vertices, weights for bones, pictures on the surface"));
			}
		});
		if let Some(m) = to {
			set_mode(cx, m);
		}
		self.pills.push(r);
		let mut x = r.right() + 6.0;
		if parts {
			let r = pill(ui, "parts", Pos2::new(x, at.y), Align2::LEFT_TOP, all, |ui| {
				for (f, i, tip, key, id) in [("select_vert", icon::DOTS_THREE_OUTLINE, "Vertices", "1", "mesh.vertex_mode"), ("select_edge", icon::LINE_SEGMENT, "Edges", "2", "mesh.edge_mode"), ("select_face", icon::POLYGON, "Faces", "3", "mesh.face_mode")] {
					let p = format!("scene/tools/{f}");
					let on = cx.s.doc.get_value(&p).ok().and_then(|v| v.as_bool()).unwrap_or(false);
					let r = widgets::icon_button(ui, i, on);
					if r.clicked() {
						if ui.input(|i| i.modifiers.shift) {
							cx.set(&p, &Value::Bool(!on));
						} else {
							cx.run(id, json!({}));
						}
					}
					widgets::tip(r, tr(tip), key, tr("What a click selects. With Shift, more than one kind"));
				}
			});
			self.pills.push(r);
			x = r.right() + 6.0;
		}
		// ---- the menus
		let r = pill(ui, "menus", Pos2::new(x, at.y), Align2::LEFT_TOP, all, |ui| {
			let mut one = |ui: &mut Ui, m: &str| {
				let text = if m == "Add" { format!("{}  {}", icon::PLUS, tr(m)) } else { tr(m).to_string() };
				widgets::menu(ui, text, |ui| menus::scroll(ui, |ui| menus::menu(cx, ui, m)));
			};
			if level >= 2 && names.len() > 1 {
				widgets::menu(ui, tr("Menu"), |ui| names.iter().for_each(|m| one(ui, m)));
			} else {
				names.iter().for_each(|m| one(ui, m));
			}
			widgets::pane_dots(ui);
		});
		self.pills.push(r);
	}
	/// What is shown, and how.
	fn display(&mut self, cx: &mut Cx, ui: &mut Ui, wide: bool) {
		const LOOKS: [(Shading, &str, &str, &str); 4] = [
			(Shading::Wire, icon::GLOBE_SIMPLE, "Wireframe", "Edges alone"),
			(Shading::Solid, icon::CIRCLE, "Solid", "Shapes in a plain light, the fastest to work in"),
			(Shading::Material, icon::CIRCLE_HALF, "Material Preview", "Materials in the light of a studio"),
			(Shading::Rendered, icon::SUN, "Rendered", "The lights and materials of the scene, as in the final picture"),
		];
		if !wide {
			let now = LOOKS.iter().find(|l| l.0 == self.o.shading).unwrap_or(&LOOKS[1]);
			let r = widgets::icon_button(ui, now.1, true);
			widgets::drop_on(&r, |ui| {
				let l: Vec<(Shading, &str, &str)> = LOOKS.iter().map(|l| (l.0, l.1, "")).collect();
				if let Some(s) = widgets::segments(ui, self.o.shading, &l) {
					self.o.shading = s;
				}
				ui.add_space(4.0);
				self.shading_menu(cx, ui);
				ui.separator();
				widgets::check(ui, &mut self.o.gizmo, tr("Handles"));
				widgets::check(ui, &mut self.o.overlays, tr("Overlays"));
				widgets::check(ui, &mut self.o.xray, tr("X-Ray"));
				self.overlay_menu(cx, ui);
			});
			widgets::tip(r, tr("Shading"), "Z", tr("How this view is drawn"));
			return;
		}
		let r = widgets::icon_button(ui, icon::ARROWS_OUT_CARDINAL, self.o.gizmo);
		if r.clicked() {
			self.o.gizmo = !self.o.gizmo;
		}
		widgets::tip(r, tr("Handles"), "", tr("Arrows and rings on the selection while a tool is chosen"));
		let r = widgets::icon_button(ui, icon::STACK, self.o.overlays);
		if r.clicked() {
			self.o.overlays = !self.o.overlays;
		}
		widgets::tip(r, tr("Overlays"), "", tr("Everything that helps while working and is not in the final picture"));
		let r = widgets::more(ui);
		widgets::drop_on(&r, |ui| self.overlay_menu(cx, ui));
		widgets::tip(r, tr("Overlays"), "", tr("Choose what is drawn over the scene"));
		let r = widgets::icon_button(ui, icon::INTERSECT, self.o.xray);
		if r.clicked() {
			self.o.xray = !self.o.xray;
		}
		widgets::tip(r, tr("X-Ray"), "Alt+Z", tr("See and select through surfaces"));
		widgets::gap(ui);
		for (s, i, name, text) in LOOKS {
			let r = widgets::icon_button(ui, i, self.o.shading == s);
			if r.clicked() {
				self.o.shading = s;
			}
			widgets::tip(r, tr(name), "Z", tr(text));
		}
		let r = widgets::more(ui);
		widgets::drop_on(&r, |ui| self.shading_menu(cx, ui));
		widgets::tip(r, tr("Shading"), "", tr("Light, colours and depth of this view"));
	}
	/// What is active and how much there is, written upwards from a place. Gives where it ends.
	fn numbers(&mut self, cx: &Cx, ui: &Ui, s: &EvalScene, at: Pos2, room: f32) -> f32 {
		let p = ui.painter_at(ui.ctx().content_rect());
		let mut y = at.y - 2.0;
		let write = |x: f32, y: f32, t: String, size: f32, k: Color32| {
			let g = p.layout_no_wrap(t, FontId::proportional(size), k);
			let q = Pos2::new(x, y - g.size().y);
			let mut dark = egui::epaint::TextShape::new(q + V2::splat(1.0), g.clone(), k);
			dark.override_text_color = Some(Color32::from_black_alpha(170));
			p.add(dark);
			let w = g.size().x;
			p.galley(q, g, k);
			w
		};
		let mut l: Vec<(&str, String)> = Vec::new();
		if self.o.stats {
			self.counted.fresh(cx, s);
			let [v, f, t] = self.counted.parts;
			l.extend([("Objects", thousands(self.counted.objects)), ("Vertices", thousands(v)), ("Faces", thousands(f)), ("Triangles", thousands(t))]);
			if let Some([v, e, f]) = self.counted.chosen {
				l.push(("Selected", format!("{} / {} / {}", thousands(v), thousands(e), thousands(f))));
			}
		}
		if let Some(r) = self.traced.as_ref().and_then(|t| t.run.as_ref()).filter(|r| r.done > 0) {
			l.push(("Samples", format!("{}/{}", r.done.min(r.job.samples), r.job.samples)));
		}
		if let Some(r) = cx.rate() {
			l.push(("Frame Rate", format!("{r:.1}")));
		}
		let col = l.iter().map(|x| p.layout_no_wrap(tr(x.0).to_string(), FontId::proportional(11.5), theme::DIM).size().x).fold(0.0, f32::max) + 14.0;
		if !l.is_empty() && matches!(self.o.shading, Shading::Material | Shading::Rendered) {
			// a picture can be as light as the words
			let w = l.iter().map(|x| p.layout_no_wrap(x.1.clone(), FontId::proportional(11.5), theme::TEXT).size().x).fold(60.0, f32::max);
			let high = l.len() as f32 * 16.0 + 19.0;
			p.rect_filled(Rect::from_min_max(Pos2::new(at.x - 8.0, at.y - high - 6.0), Pos2::new(at.x + col + w + 10.0, at.y + 4.0)), theme::ROUND_CARD, theme::FLOAT.gamma_multiply(0.72));
		}
		for (n, v) in l.into_iter().rev() {
			write(at.x, y, tr(n).to_string(), 11.5, theme::DIM);
			write(at.x + col, y, v, 11.5, theme::TEXT);
			y -= 16.0;
		}
		let act = cx.active().and_then(|a| cx.s.doc.objects.get(a)).map(|o| o.name.clone()).unwrap_or_default();
		if !act.is_empty() {
			let w = write(at.x, y - 1.0, act, 12.5, theme::BRIGHT);
			write(at.x + w + 10.0, y - 1.0, format!("{} {:.0}", tr("Frame"), cx.time()), 11.5, theme::DIM);
			y -= 19.0;
		}
		for (o, e) in s.errors.iter().take(3) {
			let n = cx.s.doc.objects.get(*o).map(|o| o.name.clone()).unwrap_or_default();
			for e in e.lines().rev() {
				let g = p.layout(format!("{} {n}: {}", icon::WARNING, message(e)), FontId::proportional(11.5), theme::ERROR, room);
				y -= g.size().y + 2.0;
				p.galley(Pos2::new(at.x, y), g, theme::ERROR);
			}
		}
		y
	}

	fn view_menu(&mut self, cx: &mut Cx, ui: &mut Ui) {
		ui.set_min_width(220.0);
		let rect = self.vp.map_or(Rect::from_min_size(Pos2::ZERO, V2::new(800.0, 600.0)), |v| v.rect);
		let item = |ui: &mut Ui, i: &str, t: &str, k: &str| {
			let r = ui.add(egui::Button::new(format!("{i}  {}", tr(t))).shortcut_text(RichText::new(crate::widgets::key_names(k)).color(theme::DIM))).clicked();
			if r {
				ui.close();
			}
			r
		};
		if item(ui, icon::CORNERS_IN, "Frame Selected", "Numpad .") {
			self.frame(cx, false, rect);
		}
		if item(ui, icon::CORNERS_OUT, "Frame All", "Home") {
			self.frame(cx, true, rect);
		}
		ui.separator();
		let s = cx.scene();
		for (t, k, n) in [("Front", "Numpad 1", "front"), ("Right", "Numpad 3", "right"), ("Top", "Numpad 7", "top"), ("Back", "Ctrl+Numpad 1", "back"), ("Left", "Ctrl+Numpad 3", "left"), ("Bottom", "Ctrl+Numpad 7", "bottom")] {
			if item(ui, icon::CUBE_FOCUS, t, k) {
				self.look(&s, n);
			}
		}
		if item(ui, icon::PERSPECTIVE, "Perspective / Orthographic", "Numpad 5") {
			self.o.orbit.ortho = !self.o.orbit.ortho;
		}
		ui.separator();
		if item(ui, icon::VIDEO_CAMERA, "Camera View", "Numpad 0") {
			self.o.camera = !self.o.camera && s.camera.is_some();
		}
		if item(ui, icon::CAMERA_ROTATE, "Camera to View", "Ctrl+Alt+Numpad 0") {
			let m = Mat4::from_rotation_translation(self.o.orbit.rotation, self.o.orbit.position());
			self.write_camera(cx, m);
			self.o.camera = true;
		}
		widgets::check(ui, &mut self.o.lock_camera, tr("Lock Camera to View"));
		self.focal(ui);
		ui.separator();
		widgets::check(ui, &mut self.o.toolbar, tr("Toolbar"));
		widgets::check(ui, &mut self.o.panel, tr("Sidebar"));
		widgets::check(ui, &mut self.o.ball, tr("Navigation"));
	}
	fn overlay_menu(&mut self, cx: &Cx, ui: &mut Ui) {
		ui.set_min_width(220.0);
		let o = &mut self.o;
		for (b, t) in [(&mut o.grid, "Grid"), (&mut o.cursor, "3D Cursor"), (&mut o.origins, "Origins"), (&mut o.parents, "Relationship Lines"), (&mut o.outline, "Outline Selected"), (&mut o.names, "Names"), (&mut o.stats, "Statistics"), (&mut o.face_orientation, "Face Orientation")] {
			widgets::check(ui, b, tr(t));
		}
		slider(ui, "Wireframe", &mut o.wires);
		super::overlays::menu(cx, ui, &mut o.edit);
	}
	fn shading_menu(&mut self, cx: &mut Cx, ui: &mut Ui) {
		ui.set_width(270.0);
		let o = &mut self.o;
		if o.shading == Shading::Rendered || o.shading == Shading::Material && cx.gpu.ray {
			props::rows(cx, ui, "scene/render", &["preview_samples", "max_bounces"]);
			widgets::check(ui, &mut o.clean, tr("Denoise"));
			chips(ui, "Compositor", &mut o.compositor, &["Never", "Camera", "Always"]);
			let mut v = o.trace_scale as f64;
			if labelled(ui, tr("Pixel Size"), |ui, w| Num { int: true, min: Some(1.0), max: Some(8.0), ..Default::default() }.show(ui, &mut v, w)).0.changed() {
				o.trace_scale = v as u32;
			}
			return;
		}
		chips(ui, "Lighting", &mut o.light, &["Studio", "Flat", "Clay", "Chrome", "Jade", "Red Wax"]);
		chips(ui, "Color", &mut o.paint, &["Material", "Object", "Random", "Single", "Attribute"]);
		if o.paint == 3 {
			ui.color_edit_button_rgb(&mut o.single);
		}
		ui.add_space(4.0);
		slider(ui, "Cavity", &mut o.cavity);
		slider(ui, "Contact Shadow", &mut o.ao);
		slider(ui, "X-Ray", &mut o.xray_alpha);
	}
	/// The tools of the mode in one row at the bottom, and what they work by.
	fn toolbar(&mut self, cx: &mut Cx, ui: &mut Ui, all: Rect, at: Pos2, room: f32) -> Rect {
		const PICK: [(&str, &str, &str, &str); 4] = [
			("select", icon::SELECTION, "Select Box", "Click a thing, or drag a box over many"),
			("lasso", icon::LASSO, "Select Lasso", "Draw a line round what you want"),
			("tweak", icon::CURSOR, "Drag", "Click to select, and drag to move it at once"),
			("cursor", icon::CROSSHAIR_SIMPLE, "3D Cursor", "Click where new things and turns should have their middle"),
		];
		const MOVE: [(&str, &str, &str, &str); 4] = [("move", icon::ARROWS_OUT_CARDINAL, "Move", "G"), ("rotate", icon::ARROWS_CLOCKWISE, "Rotate", "R"), ("scale", icon::RESIZE, "Scale", "S"), ("transform", icon::BOUNDING_BOX, "Transform", "")];
		let own: Vec<_> = OWN.read().iter().filter(|t| t.3(cx)).copied().collect();
		let reg = cx.s.reg.clone();
		let more: Vec<_> = TOOLS.read().iter().filter(|t| t.0 == cx.s.mode).filter_map(|t| reg.get(t.1).map(|c| (c, t.2))).filter(|t| !menus::foreign(cx, t.0)).collect();
		// what does not fit stands behind the dots, but the chosen one is always in sight
		let fits = ((room - 370.0 - own.len() as f32 * 28.0) / 28.0).floor().clamp(0.0, 9.0) as usize;
		let mut shown: Vec<usize> = (0..more.len().min(fits)).collect();
		if let Some(i) = more.iter().position(|m| m.0.id == self.o.tool).filter(|i| !shown.contains(i)) {
			shown.pop();
			shown.push(i);
		}
		pill(ui, "tools", at, Align2::CENTER_BOTTOM, all, |ui| {
			let mut to: Option<String> = None;
			let now = self.o.tool.clone();
			let (id, i, name, text) = *PICK.iter().find(|p| p.0 == now).unwrap_or(&PICK[0]);
			let r = widgets::icon_button(ui, i, now == id);
			if r.clicked() {
				to = Some(id.into());
			}
			widgets::tip(r, tr(name), "", tr(text));
			let r = widgets::more(ui);
			widgets::menu_on(&r, |ui| {
				for (id, i, name, text) in PICK {
					if ui.selectable_label(now == id, format!("{i}  {}", tr(name))).on_hover_text(tr(text)).clicked() {
						to = Some(id.into());
					}
				}
			});
			widgets::tip(r, tr("Ways to Select"), "", "");
			widgets::gap(ui);
			for (id, i, name, key) in MOVE {
				let r = widgets::icon_button(ui, i, now == id);
				if r.clicked() {
					to = Some(id.into());
				}
				widgets::tip(r, tr(name), key, tr(if id == "transform" { "All handles at once" } else { "Drag an arrow or a ring, or press the key and move the mouse" }));
			}
			if !own.is_empty() || !more.is_empty() {
				widgets::gap(ui);
			}
			for (id, i, name, _) in &own {
				let r = widgets::icon_button(ui, i, now == *id);
				if r.clicked() {
					to = Some(id.to_string());
				}
				widgets::tip(r, tr(name), "", "");
			}
			for (c, i) in shown.iter().map(|i| more[*i]) {
				let r = widgets::icon_button(ui, i, now == c.id);
				if r.clicked() {
					to = Some(c.id.into());
				}
				widgets::tip(r, tr(c.label), &menus::shortcut(cx, c), tr(c.doc));
			}
			if shown.len() < more.len() {
				let r = widgets::icon_button(ui, icon::DOTS_THREE, false);
				widgets::menu_on(&r, |ui| {
					for (c, i) in &more {
						let b = egui::Button::selectable(now == c.id, format!("{i}  {}", tr(c.label))).shortcut_text(RichText::new(menus::shortcut(cx, c)).color(theme::DIM));
						if ui.add(b).on_hover_text(tr(c.doc)).clicked() {
							to = Some(c.id.into());
						}
					}
				});
				widgets::tip(r, tr("More Tools"), "", "");
			}
			widgets::gap(ui);
			self.rules(cx, ui);
			if let Some(t) = to {
				self.o.tool = t;
			}
		})
	}
	/// By which axes and round which middle things move, and what they catch on.
	fn rules(&mut self, cx: &mut Cx, ui: &mut Ui) {
		let t = cx.s.doc.active_scene().tools.clone();
		let pick = |ui: &mut Ui, r: &egui::Response, now: &str, l: &[(&str, &str)]| {
			let mut n = None;
			widgets::menu_on(r, |ui| {
				for (k, v) in l {
					if ui.selectable_label(*k == now, tr(v)).clicked() {
						n = Some(k.to_string());
					}
				}
			});
			let _ = ui;
			n
		};
		let word = |now: &str, l: &[(&'static str, &'static str)]| tr(l.iter().find(|x| x.0 == now).map_or("", |x| x.1)).to_string();
		const AXES: &[(&str, &str)] = &[("global", "Global"), ("local", "Local"), ("normal", "Normal"), ("gimbal", "Gimbal"), ("view", "View"), ("cursor", "Cursor"), ("parent", "Parent")];
		const MIDDLE: &[(&str, &str)] = &[("bounds", "Bounding Box Center"), ("cursor", "3D Cursor"), ("individual", "Individual Origins"), ("median", "Median Point"), ("active", "Active Element")];
		const CATCH: &[(&str, &str)] = &[("increment", "Increment"), ("grid", "Grid"), ("vertex", "Vertex"), ("edge", "Edge"), ("edge_midpoint", "Edge Center"), ("face", "Face"), ("volume", "Volume")];
		let r = widgets::icon_button(ui, icon::COMPASS, t.orientation != "global");
		if let Some(v) = pick(ui, &r, &t.orientation, AXES) {
			cx.set("scene/tools/orientation", &v.as_str().into());
		}
		widgets::tip(r, &format!("{}: {}", tr("Orientation"), word(&t.orientation, AXES)), "", tr("Which axes the handles and X, Y, Z follow"));
		let r = widgets::icon_button(ui, icon::CROSSHAIR, t.pivot != "median");
		if let Some(v) = pick(ui, &r, &t.pivot, MIDDLE) {
			cx.set("scene/tools/pivot", &v.as_str().into());
		}
		widgets::tip(r, &format!("{}: {}", tr("Pivot"), word(&t.pivot, MIDDLE)), "", tr("What turning and scaling go round"));
		let r = widgets::icon_button(ui, icon::MAGNET, t.snap);
		if r.clicked() {
			cx.set("scene/tools/snap", &Value::Bool(!t.snap));
		}
		widgets::tip(r, &format!("{}: {}", tr("Snap"), word(&t.snap_to, CATCH)), "Shift+Tab", tr("Things moved catch on others. Hold Ctrl to invert"));
		let r = widgets::more(ui);
		if let Some(v) = pick(ui, &r, &t.snap_to, CATCH) {
			cx.set("scene/tools/snap_to", &v.as_str().into());
		}
		widgets::tip(r, tr("Snap To"), "", "");
		let r = widgets::icon_button(ui, icon::CIRCLES_THREE, t.proportional);
		if r.clicked() {
			cx.set("scene/tools/proportional", &Value::Bool(!t.proportional));
		}
		widgets::tip(r, &format!("{}: {}", tr("Proportional Editing"), word(&t.proportional_falloff, FALLOFF)), "O", tr("What is near follows, less and less with the distance"));
		let r = widgets::more(ui);
		if let Some(v) = pick(ui, &r, &t.proportional_falloff, FALLOFF) {
			cx.set("scene/tools/proportional_falloff", &v.as_str().into());
		}
		widgets::tip(r, tr("Falloff"), "", "");
	}
	fn sidebar(&mut self, cx: &mut Cx, ui: &mut Ui, all: Rect, s: &EvalScene) -> Rect {
		let at = Rect::from_min_max(Pos2::new((all.right() - 262.0).max(all.left() + 8.0), all.top() + 8.0), all.max - V2::splat(8.0));
		egui::Area::new(ui.scope_id().with("side")).fixed_pos(at.min).constrain_to(all).show(ui.ctx(), |ui| {
			egui::Frame::new().fill(theme::PANEL).stroke(Stroke::new(1.0, theme::LINE)).corner_radius(theme::ROUND_FLOAT).inner_margin(egui::Margin::symmetric(8, 6)).show(ui, |ui| {
				ui.set_width(at.width() - 18.0);
				ui.set_height((at.height() - 14.0).max(20.0));
				let l: Vec<(u8, String)> = ["Item", "Tool", "View"].iter().enumerate().map(|(i, t)| (i as u8, tr(t).to_string())).collect();
				if let Some(t) = widgets::tabs(ui, self.o.tab, &l, 28.0) {
					self.o.tab = t;
				}
				let more = crate::addons::tabs(cx);
				if !more.is_empty() {
					ui.horizontal_wrapped(|ui| {
						for t in &more {
							if ui.selectable_label(self.o.tab == ADDON && self.o.page == *t, tr(t)).clicked() {
								(self.o.tab, self.o.page) = (ADDON, t.clone());
							}
						}
					});
				}
				ScrollArea::vertical().id_salt("side").auto_shrink(false).show(ui, |ui| {
					match self.o.tab {
						0 if super::rig_panels::item(cx, ui) => {}
						0 => {
							if let Some(a) = cx.active() {
								let p = cx.path(a);
								props::panel(ui, "Transform", true, |ui| super::properties::transform(cx, ui, &p, a));
								if let Some(b) = bounds(s, Some(&|o| o == a)) {
									let d = b.1 - b.0;
									props::panel(ui, "Dimensions", true, |ui| {
										for (n, v) in [("X", d.x), ("Y", d.y), ("Z", d.z)] {
											labelled(ui, n, |ui, _| ui.label(props::number(v as f64)));
										}
									});
								}
							}
						}
						1 => tool_panels(cx, ui),
						ADDON => crate::addons::panels(cx, ui, "view3d", &self.o.page),
						_ => {
							props::panel(ui, "View", true, |ui| {
								self.focal(ui);
								widgets::check(ui, &mut self.o.lock_camera, tr("Lock Camera to View"));
							});
							props::panel(ui, "3D Cursor", true, |ui| {
								props::rows(cx, ui, "scene/cursor", &["location", "rotation"]);
							});
						}
					}
				});
			});
		})
		.response
		.rect
	}
	fn focal(&mut self, ui: &mut Ui) {
		let mut f = self.o.orbit.lens as f64;
		if labelled(ui, tr("Focal Length"), |ui, w| Num { min: Some(1.0), max: Some(5000.0), ..Default::default() }.show(ui, &mut f, w)).0.changed() {
			self.o.orbit.lens = f as f32;
		}
	}
}
/// Settings of the tool in hand, by what is being worked on.
pub fn tool_panels(cx: &mut Cx, ui: &mut Ui) {
	let l: Vec<_> = PANELS.read().iter().filter(|p| p.0.is_none_or(|m| m == cx.s.mode) && p.2(cx)).copied().collect();
	for (_, t, _, f, open) in l {
		props::panel(ui, t, open, |ui| f(cx, ui));
	}
	if super::brush::kit(cx.s.mode).is_some() {
		return;
	}
	if let Some(t) = cx.s.reg.clone().get(&cx.shelf.clone()) {
		props::panel(ui, "Active Tool", true, |ui| {
			ui.label(theme::title(tr(t.label), 12.5));
			ui.add(egui::Label::new(RichText::new(tr(t.doc)).color(theme::DIM)).wrap());
		});
	}
	props::panel(ui, "Snapping", true, |ui| {
		props::rows(cx, ui, "scene/tools", &["snap_increment", "snap_angle", "auto_merge", "merge_distance", "auto_keyframe", "mirror_x", "mirror_y", "mirror_z"]);
	});
	props::panel(ui, "Proportional Editing", true, |ui| {
		props::rows(cx, ui, "scene/tools", &["proportional", "proportional_size", "proportional_connected"]);
	});
}
/// Key and purpose of a mode.
fn about(m: Mode) -> (&'static str, &'static str) {
	match m {
		Mode::Object => ("Tab", "Whole things: place, copy and arrange them"),
		Mode::Edit => ("Tab", "The parts of one thing: its points, edges and faces"),
		Mode::Sculpt => ("", "Shape the surface with brushes, as with clay"),
		Mode::VertexPaint => ("", "Paint colours into the points of the mesh"),
		Mode::WeightPaint => ("", "Paint how strongly bones pull on each part"),
		Mode::TexturePaint => ("", "Paint on the picture that lies on the surface"),
		Mode::Pose => ("Ctrl+Tab", "Move the bones that move the thing"),
		Mode::Draw => ("", "Draw strokes in space or on the screen"),
		Mode::ParticleEdit => ("", "Comb, cut and lengthen hair"),
	}
}
fn mode_list(cx: &Cx, ui: &mut Ui, l: &[(Mode, &'static str, &'static str)], to: &mut Option<Mode>) {
	ui.set_min_width(150.0);
	for m in l {
		let (key, text) = about(m.0);
		if ui.add(egui::Button::selectable(m.0 == cx.s.mode, format!("{}  {}", m.2, tr(m.1))).shortcut_text(RichText::new(crate::widgets::key_names(key)).color(theme::DIM))).on_hover_text(tr(text)).clicked() {
			*to = Some(m.0);
		}
	}
}
/// A part of the screen things are selected in.
pub enum Region {
	Point(Pos2),
	Box(Rect),
	Circle(Pos2, f32),
	Lasso(Vec<Pos2>),
}
impl Region {
	pub fn has(&self, p: Pos2) -> bool {
		match self {
			Region::Point(q) => q.distance(p) < 12.0,
			Region::Box(r) => r.contains(p),
			Region::Circle(c, r) => c.distance(p) <= *r,
			Region::Lasso(l) => pick::inside(l, p),
		}
	}
	pub fn bounds(&self) -> Rect {
		match self {
			Region::Point(q) => Rect::from_center_size(*q, V2::splat(24.0)),
			Region::Box(r) => *r,
			Region::Circle(c, r) => Rect::from_center_size(*c, V2::splat(2.0 * r)),
			Region::Lasso(l) => Rect::from_points(l),
		}
	}
}
/// Selecting in modes that other parts bring along: bones, curve points, strokes. True when it was dealt with.
pub type Select = fn(&mut Cx, &Vp, &EvalScene, &Region, &str) -> bool;
static SELECT: parking_lot::RwLock<Vec<(Mode, Select)>> = parking_lot::RwLock::new(Vec::new());
pub fn register_select(m: Mode, f: Select) {
	SELECT.write().push((m, f));
}
fn select_with(cx: &mut Cx, vp: &Vp, s: &EvalScene, r: &Region, action: &str) -> bool {
	let l: Vec<Select> = SELECT.read().iter().filter(|f| f.0 == cx.s.mode).map(|f| f.1).collect();
	l.iter().any(|f| f(cx, vp, s, r, action))
}
/// Extra marks drawn into the view.
pub type Marks = fn(&Cx, &EvalScene, &Vp, &mut Overlay);
static MARKS: parking_lot::RwLock<Vec<Marks>> = parking_lot::RwLock::new(Vec::new());
pub fn register_marks(f: Marks) {
	MARKS.write().push(f);
}

/// A choice of a few words that are all in sight.
fn chips(ui: &mut Ui, title: &str, v: &mut u32, l: &[&str]) {
	ui.add_space(3.0);
	ui.label(RichText::new(tr(title)).color(theme::DIM));
	ui.horizontal_wrapped(|ui| {
		ui.spacing_mut().item_spacing = V2::splat(3.0);
		for (i, t) in l.iter().enumerate() {
			let on = *v == i as u32;
			if ui.add(egui::Button::selectable(on, tr(t)).frame_when_inactive(true)).clicked() {
				*v = i as u32;
			}
		}
	});
}
fn slider(ui: &mut Ui, t: &str, v: &mut f32) {
	let mut x = *v as f64;
	if labelled(ui, tr(t), |ui, w| Num { min: Some(0.0), max: Some(1.0), ..Default::default() }.show(ui, &mut x, w)).0.changed() {
		*v = x as f32;
	}
}
pub fn thousands(n: usize) -> String {
	let s = n.to_string();
	let mut o = String::new();
	for (i, c) in s.chars().enumerate() {
		if i > 0 && (s.len() - i).is_multiple_of(3) {
			o.push(' ');
		}
		o.push(c);
	}
	o
}
#[allow(dead_code)]
fn _mesh(_: &Mesh) {}
