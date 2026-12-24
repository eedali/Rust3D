//! Drawing with the mouse and the pen: the same tools straight on the canvas and in the 3D view.
//!
//! A `Page` says where the drawing lies on the screen. Tools work in the space of the drawing and end in one command,
//! which runs again from the same start while the mouse moves: what is seen is what a script would do.
pub mod over;
pub mod panels;
pub mod paper;
pub mod presets;
mod snap;
mod work;

use crate::cx::Cx;
use crate::pick::Vp;
use egui::{Pos2, Rect, Vec2 as V2};
use glam::{Mat4, Vec2, Vec3};
use r3d_2d::commands as c2;
use r3d_2d::eval::{self, Ctx};
use r3d_2d::{geo, rig};
use r3d_core::{Def, Document, Drawing, Id, Lens, Object, PropMap, Value};
use r3d_eval::EvalScene;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json, json};
use std::collections::BTreeMap;
pub use work::{Kind, Work, run};

/// How the next stroke, shape or cut will be. Kept with the settings of the program.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
	pub tool: String,
	pub brush: String,
	/// what differs from the defaults of a brush; lengths as in a scene, larger on a canvas measured in pixels
	pub brushes: BTreeMap<String, PropMap>,
	/// colours in linear light
	pub line: [f32; 4],
	pub fill: [f32; 4],
	/// shapes and vector lines get a line and a fill
	pub use_line: bool,
	pub use_fill: bool,
	/// the pen fills what it draws
	pub pen_fill: bool,
	/// width of the line of shapes, as in a scene
	pub line_width: f32,
	/// draw below the strokes that are there
	pub behind: bool,
	/// a mouse has no pressure: slow means strong
	pub speed: bool,
	pub eraser: String,
	/// radius on the screen
	pub eraser_size: f32,
	pub eraser_strength: f32,
	pub all_layers: bool,
	/// openings the bucket closes, as in a scene
	pub gap: f32,
	pub expand: f32,
	pub shape: String,
	/// size of new text, as in a scene
	pub text_size: f32,
	pub font: String,
	pub callout: String,
	pub look: String,
	/// where the pen puts its points in the 3D view: plane, surface, cursor, view
	pub place: String,
	pub snap: bool,
	pub snap_grid: bool,
	pub snap_guides: bool,
	pub snap_shapes: bool,
	pub grid: bool,
	/// distance of the lines of the grid, as in a scene
	pub grid_step: f32,
	pub palette: String,
	pub recent: Vec<[f32; 4]>,
}
impl Default for Settings {
	fn default() -> Self {
		Settings {
			tool: "pen".into(),
			brush: "draw_ink".into(),
			brushes: BTreeMap::new(),
			line: [0.0, 0.0, 0.0, 1.0],
			fill: [0.8, 0.15, 0.04, 1.0],
			use_line: true,
			use_fill: true,
			pen_fill: false,
			line_width: 0.02,
			behind: false,
			speed: false,
			eraser: "point".into(),
			eraser_size: 12.0,
			eraser_strength: 0.5,
			all_layers: false,
			gap: 0.0,
			expand: 0.0,
			shape: "rectangle".into(),
			text_size: 0.5,
			font: String::new(),
			callout: "callout".into(),
			look: "clean".into(),
			place: "plane".into(),
			snap: false,
			snap_grid: false,
			snap_guides: true,
			snap_shapes: true,
			grid: false,
			grid_step: 0.25,
			palette: String::new(),
			recent: Vec::new(),
		}
	}
}
impl Settings {
	pub fn brush(&self) -> Def {
		r3d_2d::pen::definition(&self.brush).unwrap_or_else(|| r3d_2d::pen::definitions().swap_remove(0))
	}
	/// Settings of the brush with lengths for a drawing whose unit is `k`.
	pub fn brush_params(&self, k: f32) -> (Def, PropMap) {
		let d = self.brush();
		let own = self.brushes.get(&d.id);
		let p = d
			.props
			.iter()
			.filter_map(|x| {
				let v = own.and_then(|o| o.get(&x.name)).unwrap_or(&x.default);
				let v = if x.unit == "length" { Value::from(v.f32() * k) } else { v.clone() };
				(v != x.default).then(|| (x.name.clone(), v))
			})
			.collect();
		(d, p)
	}
	pub fn brush_value(&self, name: &str) -> f32 {
		let d = self.brush();
		self.brushes.get(&d.id).and_then(|o| o.get(name)).cloned().unwrap_or_else(|| d.prop(name).map_or(Value::None, |p| p.default.clone())).f32()
	}
	pub fn set_brush(&mut self, name: &str, v: Value) {
		let d = self.brush();
		let same = d.prop(name).is_some_and(|p| p.default == v);
		let m = self.brushes.entry(d.id).or_default();
		if same {
			m.remove(name);
		} else {
			m.insert(name.into(), v);
		}
	}
	/// A colour was used: it comes to the front of the list.
	pub fn used(&mut self, c: [f32; 4]) {
		self.recent.retain(|x| x.iter().zip(&c).any(|(a, b)| (a - b).abs() > 1e-3));
		self.recent.insert(0, c);
		self.recent.truncate(16);
	}
	/// Looks of a new shape for a drawing whose unit is `k`.
	pub fn style(&self, k: f32, filled: bool) -> Map<String, Json> {
		let c = |on: bool, c: [f32; 4]| if on { color(c) } else { json!("none") };
		let fill = self.use_fill && filled;
		Cx::map(&json!({ "color": c(self.use_line || !fill, self.line), "fill": c(fill, self.fill), "line_width": num(self.line_width * k) }))
	}
}
/// Colour as a parameter: linear numbers, short enough to read.
pub fn color(c: [f32; 4]) -> Json {
	json!(c.map(|v| (v as f64 * 1e4).round() / 1e4))
}
pub fn num(v: f32) -> Json {
	json!(r3d_core::value::round_f32(v))
}
pub fn xy(v: Vec2) -> Json {
	json!([num(v.x), num(v.y)])
}

/// The canvas seen straight on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flat {
	/// place on the screen of ...
	pub mid: Pos2,
	/// ... this point of the drawing
	pub center: Vec2,
	/// points of the screen per unit
	pub scale: f32,
	/// counter-clockwise, in radians
	pub turn: f32,
	pub mirror: bool,
}
impl Flat {
	pub fn to(&self, p: Vec2) -> Pos2 {
		let d = (p - self.center) * Vec2::new(if self.mirror { -1.0 } else { 1.0 }, 1.0);
		let q = Vec2::from_angle(self.turn).rotate(d) * self.scale;
		Pos2::new(self.mid.x + q.x, self.mid.y - q.y)
	}
	pub fn from(&self, p: Pos2) -> Vec2 {
		let q = Vec2::new(p.x - self.mid.x, self.mid.y - p.y) / self.scale.max(1e-9);
		Vec2::from_angle(-self.turn).rotate(q) * Vec2::new(if self.mirror { -1.0 } else { 1.0 }, 1.0) + self.center
	}
}
#[derive(Clone, Copy)]
#[allow(clippy::large_enum_variant)] // copied a few times a frame
pub enum See {
	Flat(Flat),
	/// in the scene; the matrix takes the drawing to the world
	Space(Vp, Mat4),
}
/// A drawing as it lies on the screen.
#[derive(Clone, Copy)]
pub struct Page {
	/// number of the editor
	pub id: u64,
	pub rect: Rect,
	pub ppp: f32,
	pub object: Id<Object>,
	pub drawing: Id<Drawing>,
	pub see: See,
	/// how much larger lengths are than in a scene: canvases measured in pixels
	pub unit: f32,
	/// lies on the screen instead of in the scene
	pub screen: bool,
}
impl Page {
	/// From the space of the drawing to the screen.
	pub fn to(&self, p: Vec3) -> Option<Pos2> {
		match &self.see {
			See::Flat(f) => Some(f.to(p.truncate())),
			See::Space(vp, m) => vp.at(m.transform_point3(p)),
		}
	}
	pub fn to2(&self, p: Vec2) -> Pos2 {
		self.to(p.extend(0.0)).unwrap_or(Pos2::new(-1e5, -1e5))
	}
	/// Under a point of the screen, in the plane of a layer (`m`: layer to drawing), in its own space.
	pub fn on(&self, p: Pos2, m: &Mat4) -> Option<Vec2> {
		match &self.see {
			See::Flat(f) => Some(m.inverse().transform_point3(f.from(p).extend(0.0)).truncate()),
			See::Space(vp, w) => {
				let m = *w * *m;
				let q = vp.plane(p, m.w_axis.truncate(), m.z_axis.truncate().try_normalize()?)?;
				Some(m.inverse().transform_point3(q).truncate())
			}
		}
		.filter(|p| p.is_finite())
	}
	/// Under a point of the screen, in the plane of the drawing.
	pub fn from(&self, p: Pos2) -> Option<Vec2> {
		self.on(p, &Mat4::IDENTITY)
	}
	/// How long one point of the screen is in the drawing.
	pub fn px(&self, at: Vec2) -> f32 {
		match &self.see {
			See::Flat(f) => 1.0 / f.scale.max(1e-9),
			See::Space(vp, m) => vp.unit(m.transform_point3(at.extend(0.0))) / geo::plane_scale(m).max(1e-9),
		}
	}
	/// The view for a part of this page: `r` lies on whole pixels.
	pub fn window(&self, r: Rect) -> (r3d_2d::View, Mat4) {
		let (w, h) = (((r.width() * self.ppp).round() as usize).max(1), ((r.height() * self.ppp).round() as usize).max(1));
		match &self.see {
			See::Flat(f) => (r3d_2d::View::turned(f.from(r.center()), f.scale * self.ppp, f.turn, f.mirror, w, h), Mat4::IDENTITY),
			See::Space(vp, m) => {
				let all = vp.lens.projection(self.rect.width() / self.rect.height().max(1.0)) * vp.lens.view();
				let (k, d) = (self.rect.size() / r.size(), (r.center() - self.rect.center()) / self.rect.size() * 2.0);
				let crop = Mat4::from_scale(Vec3::new(k.x, k.y, 1.0)) * Mat4::from_translation(Vec3::new(-d.x, d.y, 0.0));
				(r3d_2d::View::new(crop * all, w, h), *m)
			}
		}
	}
	pub fn size(&self) -> (usize, usize) {
		((self.rect.width() * self.ppp).round().max(1.0) as usize, (self.rect.height() * self.ppp).round().max(1.0) as usize)
	}
}
/// Lengths of a drawing measured in pixels are this much larger.
pub fn unit(d: &Drawing) -> f32 {
	if d.screen_space { (d.canvas.y / 5.0).max(1.0) } else { 1.0 }
}
/// The active drawing.
pub fn active(cx: &Cx) -> Option<(Id<Object>, Id<Drawing>)> {
	let o = cx.active()?;
	let d = cx.s.doc.objects.get(o)?.data_id::<Drawing>()?;
	cx.s.doc.drawings.get(d).map(|_| (o, d))
}
/// Page of the active drawing in a 3D view. None when it lies on the screen and the view does not look through the camera.
pub fn page(cx: &mut Cx, vp: &Vp) -> Option<Page> {
	let (object, drawing) = active(cx)?;
	let d = cx.s.doc.drawings.get(drawing)?;
	let (unit, screen, h) = (unit(d), d.screen_space, d.canvas.y.max(1.0));
	let see = if screen {
		let f = cx.frame?;
		// its object can move, turn and scale it on the screen
		let m = cx.placed().world.matrix(object);
		let x = m.transform_vector3(Vec3::X).truncate();
		See::Flat(Flat { mid: f.center(), center: m.inverse().transform_point3(Vec3::ZERO).truncate(), scale: f.height() / h * x.length().max(1e-6), turn: x.y.atan2(x.x), mirror: false })
	} else {
		let s = cx.placed();
		See::Space(*vp, s.world.matrix(object))
	};
	Some(Page { id: cx.view, rect: vp.rect, ppp: vp.ppp, object, drawing, see, unit, screen })
}
/// The lens for a window onto the picture of a camera: middle and size of the window in heights of that picture.
pub fn window_lens(l: &Lens, aspect: f32, mid: Vec2, size: Vec2) -> Lens {
	let k = aspect / size.x;
	Lens { tan: l.tan / k, shift: Vec2::new(l.shift.x * k + mid.x / size.x, (l.shift.y * aspect + mid.y) / size.x), ..*l }
}
/// Matrix from a layer to its drawing at the present time.
pub fn layer_matrix(s: &EvalScene, pg: &Page, layer: usize) -> Mat4 {
	let Some(d) = s.doc.drawings.get(pg.drawing) else { return Mat4::IDENTITY };
	let c = Ctx { object: pg.object, world: Some(&s.world), ..Ctx::new(&s.doc, d, s.time) };
	d.layers.get(layer).map_or(Mat4::IDENTITY, |l| eval::layer_matrix(&c, l))
}
/// Give `f` what the evaluation of a drawing needs, the camera for labels included.
pub fn with<R>(s: &EvalScene, pg: &Page, f: impl FnOnce(&Ctx) -> R) -> Option<R> {
	let d = s.doc.drawings.get(pg.drawing)?;
	let view = c2::sight(&s.doc, &s.world, d, s.time);
	Some(f(&Ctx { object: pg.object, world: Some(&s.world), view: view.as_ref(), ..Ctx::new(&s.doc, d, s.time) }))
}

/// A box round what is selected: a corner and two edges, in the space of the drawing.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
	pub o: Vec2,
	pub x: Vec2,
	pub y: Vec2,
}
impl Frame {
	fn new(b: (Vec2, Vec2)) -> Frame {
		Frame { o: b.0, x: Vec2::new(b.1.x - b.0.x, 0.0), y: Vec2::new(0.0, b.1.y - b.0.y) }
	}
	pub fn at(&self, u: f32, v: f32) -> Vec2 {
		self.o + self.x * u + self.y * v
	}
	pub fn mid(&self) -> Vec2 {
		self.at(0.5, 0.5)
	}
	pub fn corners(&self) -> [Vec2; 4] {
		[self.at(0.0, 0.0), self.at(1.0, 0.0), self.at(1.0, 1.0), self.at(0.0, 1.0)]
	}
	/// Directions of its sides.
	pub fn axes(&self) -> (Vec2, Vec2) {
		let x = self.x.try_normalize().or_else(|| self.y.try_normalize().map(|y| -y.perp())).unwrap_or(Vec2::X);
		(x, x.perp() * if x.perp().dot(self.y) < 0.0 { -1.0 } else { 1.0 })
	}
	pub fn has(&self, p: Vec2) -> bool {
		let d = p - self.o;
		let f = |e: Vec2| { let l = e.length_squared(); if l > 0.0 { d.dot(e) / l } else { -1.0 } };
		(0.0..=1.0).contains(&f(self.x)) && (0.0..=1.0).contains(&f(self.y))
	}
}
/// A point with its handles, in the space of the drawing.
#[derive(Clone, Copy, Debug)]
pub struct Dot {
	pub p: Vec3,
	pub l: Vec3,
	pub r: Vec3,
	pub sel: bool,
}
/// A selected stroke.
pub struct Sel {
	pub layer: usize,
	pub index: usize,
	pub name: String,
	pub kind: String,
	/// its lines in the space of the drawing
	pub lines: Vec<(Vec<Vec3>, bool)>,
	pub dots: Vec<Dot>,
	pub curved: bool,
}
/// A bone the drawing hangs on.
pub struct Bone {
	pub armature: Id<Object>,
	pub name: String,
	pub head: Vec2,
	pub tail: Vec2,
}
/// What is selected and what can be pulled, worked out once for every state of the document.
#[derive(Default)]
pub struct Shown {
	key: Option<(u64, u64, Id<Drawing>)>,
	pub strokes: Vec<Sel>,
	pub frame: Option<Frame>,
	/// puppet pins or corners of the cage of the active layer
	pub pins: Vec<Vec2>,
	pub cage: bool,
	pub bones: Vec<Bone>,
	/// only single points are selected
	pub some: bool,
}
impl Shown {
	pub fn update(&mut self, cx: &mut Cx, pg: &Page) {
		let s = cx.placed();
		let key = Some((cx.s.doc.stamp(), s.time.to_bits(), pg.drawing));
		if self.key != key {
			*self = with(&s, pg, Shown::new).unwrap_or_default();
			self.key = key;
		}
	}
	fn new(c: &Ctx) -> Shown {
		let mut out = Shown::default();
		let d = c.drawing;
		let mut b: Option<(Vec2, Vec2)> = None;
		let mut add = |p: Vec2| b = Some(b.map_or((p, p), |b| (b.0.min(p), b.1.max(p))));
		let mut single = None;
		for (li, l) in d.layers.iter().enumerate().filter(|(_, l)| !l.group && !l.locked && eval::shows(d, l)) {
			let Some((fi, _)) = eval::drawing_at(l, c.time) else { continue };
			let v = &l.frames[fi].strokes;
			if !v.iter().any(|s| s.selected) {
				continue;
			}
			let m = eval::layer_matrix(c, l);
			// labels are where the camera puts them
			let live = v.iter().any(|s| s.selected && r3d_2d::shape::def(&s.kind).is_some_and(|d| d.category == "callout"));
			let sheet = live.then(|| eval::sheet(c, li));
			for (i, s) in v.iter().enumerate().filter(|x| x.1.selected) {
				let t = c2::settled(s);
				let tol = r3d_2d::boolean::extent(&t) * 2e-4;
				let mut x = Sel { layer: li, index: i, name: s.name.clone(), kind: s.kind.clone(), lines: Vec::new(), dots: Vec::new(), curved: !t.handles.is_empty() };
				let piece = |t: &r3d_core::Stroke, m: Mat4, x: &mut Sel| {
					geo::each_line(t, tol, &mut |l| x.lines.push((l.p.iter().map(|p| m.transform_point3(*p)).collect(), l.closed)));
				};
				let label = sheet.as_ref().filter(|_| r3d_2d::shape::def(&s.kind).is_some_and(|d| d.category == "callout"));
				if let Some(sh) = label {
					for p in sh.pieces.iter().filter(|p| p.from as usize == i) {
						let t = eval::plain(p.clone());
						piece(&t, sh.m, &mut x);
					}
				} else if s.kind == "text" {
					// a box says more than a hundred outlines of letters
					let (lo, hi) = r3d_2d::text::measure(c.doc, &s.params, c.time, c.fps());
					let w = m * eval::placement(s);
					let q = [lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)].map(|p| w.transform_point3(p.extend(0.0)));
					x.lines.push((q.to_vec(), true));
				} else {
					piece(&t, m, &mut x);
				}
				let some = s.kind.is_empty() && s.point_selected.contains(&0) && !s.point_selected.is_empty();
				if s.kind.is_empty() {
					for k in geo::paths(&t).iter().flat_map(|q| &q.knots) {
						let f = |p: Vec3| m.transform_point3(p);
						x.dots.push(Dot { p: f(k.p), l: f(k.l), r: f(k.r), sel: k.sel || s.point_selected.is_empty() });
					}
				}
				if some {
					out.some = true;
					x.dots.iter().filter(|d| d.sel).for_each(|d| add(d.p.truncate()));
				} else {
					x.lines.iter().flat_map(|l| &l.0).for_each(|p| add(p.truncate()));
				}
				single = if out.strokes.is_empty() && !s.kind.is_empty() && label.is_none() { Some((m * eval::placement(s), s.clone())) } else { None };
				out.strokes.push(x);
			}
		}
		out.frame = b.map(Frame::new);
		// the frame of one live shape is turned with it
		if let Some((m, s)) = single.filter(|_| out.strokes.len() == 1) {
			let bare = r3d_core::Stroke { location: Vec3::ZERO, rotation: 0.0, scale: Vec2::ONE, pivot: Vec3::ZERO, ..s.clone() };
			let b = if s.kind == "text" { Some(r3d_2d::text::measure(c.doc, &s.params, c.time, c.fps())) } else { geo::tight(&c2::settled(&bare)).map(|b| (b.0.truncate(), b.1.truncate())) };
			if let Some((lo, hi)) = b {
				let f = |p: Vec2| m.transform_point3(p.extend(0.0)).truncate();
				let o = f(lo);
				out.frame = Some(Frame { o, x: f(Vec2::new(hi.x, lo.y)) - o, y: f(Vec2::new(lo.x, hi.y)) - o });
			}
		}
		// ---- pins, cage and bones of the active layer
		let Some(l) = d.layer(&d.active_layer) else { return out };
		let m = eval::layer_matrix(c, l);
		let f = |p: Vec2| m.transform_point3(p.extend(0.0)).truncate();
		if let Some(k) = l.modifiers.iter().rfind(|k| matches!(k.kind.as_str(), "draw_pins" | "draw_cage")) {
			out.cage = k.kind == "draw_cage";
			out.pins = match (k.params.get("pins"), k.params.get("points")) {
				(Some(Value::Map(v)), _) if !out.cage => (1..=v.len()).filter_map(|i| if let Some(Value::Map(p)) = v.get(&i.to_string()) { p.get("at").map(|v| f(v.vec2())) } else { None }).collect(),
				(_, Some(Value::List(v))) if out.cage => v.iter().map(|v| f(v.vec2())).collect(),
				_ => Vec::new(),
			};
		}
		let mut arms: Vec<Id<Object>> = l.modifiers.iter().filter(|k| k.kind == "draw_armature").filter_map(|k| k.params.get("object")?.as_ref()?.id()).collect();
		arms.dedup();
		if let Some(w) = c.world {
			for a in arms {
				let to = w.matrix(c.object).inverse() * w.matrix(a);
				out.bones.extend(rig::limbs(c, a, to).into_iter().map(|b| Bone { armature: a, head: b.m.transform_point3(b.head.extend(0.0)).truncate(), tail: b.m.transform_point3(b.tail.extend(0.0)).truncate(), name: b.name }));
			}
		}
		out
	}
}

/// What a canvas shows, for picking colours: the drawing and what lies below it.
#[derive(Clone)]
pub struct Colors {
	pub image: std::sync::Arc<egui::ColorImage>,
	pub rect: Rect,
}
impl Colors {
	/// Colour under a point of the screen in linear light, with its coverage.
	pub fn at(&self, q: Pos2) -> Option<[f32; 4]> {
		let [w, h] = self.image.resolution();
		let d = (q - self.rect.min) / self.rect.size();
		let (x, y) = ((d.x * w as f32).floor() as i64, (d.y * h as f32).floor() as i64);
		if x < 0 || y < 0 || x >= w as i64 || y >= h as i64 {
			return None;
		}
		let c = self.image.pixels()[y as usize * w + x as usize].to_srgba_unmultiplied();
		let f = |v: u8| r3d_2d::raster::ink::linear(v as f32 / 255.0);
		Some([f(c[0]), f(c[1]), f(c[2]), c[3] as f32 / 255.0])
	}
}
/// What the tools remember from one picture to the next.
#[derive(Default)]
pub struct State {
	pub work: Option<Work>,
	pub path: Option<work::PathPen>,
	pub typing: Option<work::Typing>,
	/// words of a label being typed: layer, stroke
	pub label: Option<work::Label>,
	pub shown: Shown,
	/// the surface that was used last
	pub page: u64,
	/// surfaces on the screen in this frame, and all of the frame before
	pub pages: Vec<Page>,
	pub last: Vec<Page>,
	/// what the pen draws, before it is part of the drawing
	pub ghost: paper::Paper,
	/// the picture of the drawing does not have the last stroke yet
	pub late: bool,
	/// pictures of the drawings that lie on the screen, by 3D view
	pub papers: BTreeMap<u64, paper::Paper>,
	/// pictures of canvases, for the eyedropper
	pub colors: BTreeMap<u64, Colors>,
	/// layer being renamed
	pub rename: Option<(String, String)>,
}
impl State {
	/// The mouse button or a key holds a tool.
	pub fn busy(&self) -> bool {
		self.work.is_some()
	}
	/// The wheel changes a number instead of the view.
	pub fn wheel_taken(&self) -> bool {
		self.work.as_ref().is_some_and(|w| matches!(w.kind, Kind::Drive { .. }))
	}
	/// Keys are letters now, not shortcuts.
	pub fn typing(&self) -> bool {
		self.typing.is_some() || self.label.is_some()
	}
}
/// Owner of the menus of drawings: what they run goes through the tools.
pub fn area() -> egui::Id {
	egui::Id::unique("sketch")
}
/// Commands that need a place or a movement in the plane of the drawing: its tools know them better than the scene.
pub fn owns(cx: &Cx, id: &str) -> bool {
	!cx.sketch.last.is_empty() && ["drawing.", "stroke.", "shape.", "text.", "callout.", "layer."].iter().any(|p| id.starts_with(p)) && !matches!(id, "drawing.add" | "drawing.export_image") && active(cx).is_some()
}
/// End the typing of words from outside.
pub fn finish(cx: &mut Cx) {
	let mut st = std::mem::take(&mut cx.sketch);
	st.end_text(cx);
	cx.sketch = st;
}
/// The strokes a command would work on, for panels: layer, stroke.
pub fn first(cx: &mut Cx) -> Option<(usize, usize, usize)> {
	let (_, id) = active(cx)?;
	let t = cx.time();
	let d = cx.s.doc.drawings.get(id)?;
	d.layers.iter().enumerate().rev().filter(|(_, l)| !l.group && !l.locked && eval::shows(d, l)).find_map(|(i, l)| {
		let (f, _) = eval::drawing_at(l, t)?;
		l.frames[f].strokes.iter().rposition(|s| s.selected).map(|s| (i, f, s))
	})
}
/// Property path of a stroke, by its name if it has one: curves know it by that.
pub fn path_of(doc: &Document, id: Id<Drawing>, at: (usize, usize, usize)) -> String {
	let l = &doc.drawings.get(id).unwrap().layers[at.0];
	let n = &l.frames[at.1].strokes[at.2].name;
	let own = if n.is_empty() { format!("{}/frames/{}/strokes/{}", r3d_2d::keys::layer(&l.name), at.1, at.2) } else { r3d_2d::keys::stroke(&l.name, at.1, n) };
	format!("{}/{own}", doc.path_of(id.into()))
}
pub fn rect_of(l: impl IntoIterator<Item = Pos2>) -> Rect {
	l.into_iter().fold(Rect::NOTHING, |r, p| r.union(Rect::from_min_size(p, V2::ZERO)))
}
pub fn register() {
	over::register();
	panels::register();
}
