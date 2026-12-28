//! UV editor: the map of the mesh over an image or a checker, with its own selection or that of the mesh. Everything it
//! changes goes through commands; while something is moved, big maps are only moved on the graphics card and the command
//! runs once at the end.
use super::image::{Canvas, Shown};
use super::uv_draw::{self, Look};
use super::{Editor, bones, dopesheet};
use crate::cx::{Cx, Held, LastOp};
use crate::i18n::tr;
use crate::keys::Press;
use crate::menus::{self, Entry, Entry::*};
use crate::props::{self, Num, labelled, number};
use crate::theme;
use egui::{Align2, Color32, FontId, Key, Modifiers, PointerButton, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, Ui, Vec2 as V2};
use egui_phosphor::regular as icon;
use glam::Vec2;
use r3d_core::{DataKind, Document, Id, Mesh, Mode, Object, Value, attr};
use r3d_geom::uv::{self, Work};
use r3d_geom::uv::chart::{meet, next};
use rayon::prelude::*;
use serde_json::{Value as Json, json};
use std::hash::{Hash, Hasher};

/// Corners a map may have to be moved in the document, and so in the 3D view, with every movement of the mouse.
const LIVE: usize = 120_000;
/// Pixels round the pointer in which something is taken.
const REACH: f32 = 12.0;
const BORDER: u32 = 1 << 31;

const MENUS: &[(&str, &[Entry])] = &[
	("UV Editor/Select", &[
		Do("All", "uv.select_all", ""), Do("None", "uv.select_none", ""), Do("Invert", "uv.select_invert", ""), Line,
		Key("Box Select", "B"), Key("Circle Select", "C"), Line,
		Do("Linked", "uv.select_linked", ""), Key("Linked under the Mouse", "L"), Line,
		Do("More", "uv.select_more", ""), Do("Less", "uv.select_less", ""), Line,
		Do("Pinned", "uv.select_pinned", ""), Do("Overlapping", "uv.select_overlap", ""),
	]),
	("UV Editor/UV", &[
		Sub("UV Editor/Transform"), Sub("UV Editor/Mirror"), Sub("UV Editor/Snap"), Line,
		Sub("UV Editor/Unwrap"), Do("Pin", "uv.pin", ""), Do("Unpin", "uv.pin", r#"{"clear":true}"#), Do("Invert Pins", "uv.pin", r#"{"invert":true}"#), Line,
		Sub("UV Editor/Merge"), Sub("UV Editor/Align"), Do("", "uv.stitch", ""), Do("", "uv.rip", ""), Line,
		Do("", "uv.pack_islands", ""), Do("", "uv.average_islands_scale", ""), Do("", "uv.minimize_stretch", ""), Do("", "uv.texel_density", ""), Line,
		Sub("UV Editor/Seams"), Sub("UV Editor/Maps"), Line,
		Do("", "uv.reset", ""), Do("", "uv.stats", ""), Do("", "uv.export_layout", ""),
	]),
	("UV Editor/Transform", &[Key("Move", "G"), Key("Rotate", "R"), Key("Scale", "S"), Line, Do("Turn a Quarter to the Left", "uv.transform", r#"{"angle":90}"#), Do("Turn a Quarter to the Right", "uv.transform", r#"{"angle":-90}"#)]),
	("UV Editor/Mirror", &[Do("Left and Right", "uv.flip", r#"{"axis":"x"}"#), Do("Up and Down", "uv.flip", r#"{"axis":"y"}"#), Do("Only Flipped Islands", "uv.flip", r#"{"only_flipped":true}"#)]),
	("UV Editor/Snap", &[
		Do("Selected to Pixels", "uv.snap_selected", r#"{"to":"pixels"}"#), Do("Selected to Cursor", "uv.snap_selected", r#"{"to":"cursor"}"#), Do("Selected to Neighbors", "uv.snap_selected", r#"{"to":"nearest"}"#), Line,
		Do("Cursor to Selected", "uv.snap_cursor", r#"{"to":"selected"}"#), Do("Cursor to Pixels", "uv.snap_cursor", r#"{"to":"pixels"}"#), Do("Cursor to Origin", "uv.snap_cursor", r#"{"to":"origin"}"#),
	]),
	("UV Editor/Unwrap", &[
		Do("Unwrap", "uv.unwrap", ""), Do("Unwrap, Angle Based", "uv.unwrap", r#"{"method":"angle_based"}"#), Do("Unwrap, Conformal", "uv.unwrap", r#"{"method":"conformal"}"#), Line,
		Do("", "uv.smart_project", ""), Do("", "uv.lightmap_pack", ""), Do("", "uv.follow_active_quads", ""), Line,
		Do("", "uv.cube_project", ""), Do("", "uv.cylinder_project", ""), Do("", "uv.sphere_project", ""), Do("", "uv.project_from_view", ""),
	]),
	("UV Editor/Merge", &[Do("At Center", "uv.weld", ""), Do("By Distance", "uv.merge_by_distance", "")]),
	("UV Editor/Align", &[
		Do("Align Auto", "uv.align", ""), Do("Align X", "uv.align", r#"{"axis":"x"}"#), Do("Align Y", "uv.align", r#"{"axis":"y"}"#), Line,
		Do("Straighten", "uv.straighten", ""), Do("Straighten, Even Spacing", "uv.straighten", r#"{"spacing":"even"}"#), Do("Straighten, Spacing of the Mesh", "uv.straighten", r#"{"spacing":"geometry"}"#), Line,
		Do("Islands to the Left", "uv.align", r#"{"axis":"x","to":"min","islands":true}"#), Do("Islands to the Right", "uv.align", r#"{"axis":"x","to":"max","islands":true}"#), Do("Islands to the Top", "uv.align", r#"{"axis":"y","to":"max","islands":true}"#), Do("Islands to the Bottom", "uv.align", r#"{"axis":"y","to":"min","islands":true}"#),
	]),
	("UV Editor/Seams", &[Do("Mark Seam", "uv.mark_seam", ""), Do("Clear Seam", "uv.mark_seam", r#"{"clear":true}"#), Line, Do("", "uv.seams_from_islands", ""), Do("", "uv.auto_seams", "")]),
	("UV Editor/Maps", &[Do("", "uv.map_add", ""), Do("", "uv.map_remove", "")]),
	("UV Editor/Context", &[
		Sub("UV Editor/Unwrap"), Sub("UV Editor/Transform"), Sub("UV Editor/Mirror"), Sub("UV Editor/Snap"), Line,
		Do("Pin", "uv.pin", ""), Do("Unpin", "uv.pin", r#"{"clear":true}"#), Line,
		Sub("UV Editor/Merge"), Sub("UV Editor/Align"), Do("", "uv.stitch", ""), Do("", "uv.rip", ""), Line,
		Do("", "uv.pack_islands", ""), Do("", "uv.average_islands_scale", ""), Do("", "uv.minimize_stretch", ""), Sub("UV Editor/Seams"),
	]),
];
pub fn register() {
	menus::register_menus("", MENUS);
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
	Vert,
	Edge,
	Face,
	Island,
}
#[derive(Clone, Copy, PartialEq, Debug, Default, Hash)]
enum Stretch {
	#[default]
	Off,
	Angle,
	Area,
}
#[derive(Clone, Copy, PartialEq, Debug, Default)]
enum Kind {
	#[default]
	Select,
	Cursor,
	Move,
	Turn,
	Size,
}

fn word(cx: &Cx, k: &str, or: &str) -> String {
	cx.s.doc.active_scene().tools.extra.get(k).and_then(|v| v.as_str()).unwrap_or(or).to_string()
}
fn flag(cx: &Cx, k: &str) -> bool {
	cx.s.doc.active_scene().tools.extra.get(k).and_then(|v| v.as_bool()).unwrap_or(false)
}
fn put(cx: &mut Cx, k: &str, v: Value) {
	cx.set(&format!("scene/tools/extra/{k}"), &v);
}
fn part(cx: &Cx) -> Part {
	let own = word(cx, "uv_select", "vert");
	let t = &cx.s.doc.active_scene().tools;
	if flag(cx, "uv_sync") {
		return if t.select_vert { Part::Vert } else if t.select_edge { Part::Edge } else if own == "island" { Part::Island } else { Part::Face };
	}
	match own.as_str() {
		"edge" => Part::Edge,
		"face" => Part::Face,
		"island" => Part::Island,
		_ => Part::Vert,
	}
}

/// What a map on the screen was made from. The storage is kept, so equal numbers mean equal contents.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
struct Stamp {
	topo: [usize; 3],
	on: [usize; 2],
	sel: usize,
	pin: usize,
	uv: usize,
	pos: usize,
	how: (bool, bool, bool),
}
impl Stamp {
	fn of(m: &Mesh, edit: bool, synced: bool, face: bool) -> Stamp {
		let a = |n: &str| m.attrs.get(n).map_or(0, |a| a.data.key());
		Stamp {
			topo: [m.corner_verts.key(), m.face_offsets.key(), m.corner_edges.key()],
			on: [if edit && !synced { a(attr::SEL_FACE) } else { 0 }, a(attr::HIDE_FACE)],
			sel: if !edit { 0 } else if synced { a(if face { attr::SEL_FACE } else { attr::SEL_VERT }) } else { a(attr::SEL_UV) },
			pin: a(attr::PIN_UV),
			uv: m.vec2s(&m.active_uv).map_or(0, |b| b.key()),
			pos: m.positions.key(),
			how: (edit, synced, face),
		}
	}
}
/// The map of one mesh.
struct Sheet {
	object: Id<Object>,
	stamp: Stamp,
	w: Work,
	edit: bool,
	/// corners at the same vertex and place
	twin: Vec<u32>,
	/// corner pairs; the highest bit marks borders of islands
	lines: Vec<[u32; 2]>,
	tris: Vec<u32>,
	/// coordinates as they are shown
	uv: Vec<Vec2>,
	/// average length of an edge
	span: f32,
	points: usize,
	chosen: usize,
	heat: Stretch,
	gpu: uv_draw::Sheet,
}
fn tris_of(p: &[Vec2], at: u32, out: &mut Vec<u32>) {
	match p.len() {
		3 => out.extend([at, at + 1, at + 2]),
		4 => {
			let a = |i: usize, j: usize, k: usize| (p[j] - p[i]).perp_dot(p[k] - p[i]);
			out.extend(if a(0, 1, 2) * a(0, 2, 3) >= 0.0 { [at, at + 1, at + 2, at, at + 2, at + 3] } else { [at + 1, at + 2, at + 3, at + 1, at + 3, at] });
		}
		_ => r3d_core::EarClip::default().run(p.iter().map(|p| p.extend(0.0)), |t| out.extend(t.map(|i| at + i))),
	}
}
impl Sheet {
	fn new(cx: &Cx, o: Id<Object>, edit: bool, stamp: Stamp, old: Option<Sheet>) -> anyhow::Result<Sheet> {
		let w = if edit && stamp.how.1 { Work::with_mesh(&cx.s, o)? } else { Work::new(&cx.s, o, !edit)? };
		let same = |s: &Sheet| s.object == o && s.stamp.topo == stamp.topo && s.stamp.on == stamp.on && s.stamp.uv == stamp.uv && s.stamp.how == stamp.how;
		let mut s = match old {
			Some(old) if same(&old) => {
				let heat = if old.stamp.pos == stamp.pos { old.heat } else { Stretch::Off };
				Sheet { w, stamp, heat, ..old }
			}
			old => {
				let gpu = old.map_or_else(|| uv_draw::Sheet::new(&cx.gpu), |s| s.gpu);
				let mut s = Sheet { object: o, stamp, twin: Vec::new(), lines: Vec::new(), tris: Vec::new(), uv: w.uv.clone(), w, edit, span: 0.0, points: 0, chosen: 0, heat: Stretch::Off, gpu };
				s.shape(cx);
				s
			}
		};
		s.marks(cx);
		Ok(s)
	}
	/// Everything that depends on the coordinates and the faces.
	fn shape(&mut self, cx: &Cx) {
		let (w, uv) = (&self.w, &self.uv);
		let m = &w.m;
		self.twin = w.twins();
		self.tris = (0..m.faces()).into_par_iter().filter(|&f| w.on[f]).fold(Vec::new, |mut v, f| { let r = m.face_range(f); tris_of(&uv[r.clone()], r.start as u32, &mut v); v }).flatten().collect();
		self.lines = (0..m.corners())
			.into_par_iter()
			.filter(|&c| w.on[w.cf[c] as usize])
			.filter_map(|c| {
				let n = next(m, w.cf[c], c) as u32;
				match w.sides.pair(m, m.corner_edges[c] as usize) {
					Some([x, y]) if meet(m, &w.cf, uv, x, y) => (x == c).then_some([c as u32, n]),
					_ => Some([c as u32 | BORDER, n]),
				}
			})
			.collect();
		let sum: f64 = self.lines.par_iter().map(|l| uv[(l[0] & !BORDER) as usize].distance(uv[l[1] as usize]) as f64).sum();
		self.span = (sum / self.lines.len().max(1) as f64) as f32;
		self.heat = Stretch::Off;
		self.gpu.uv(&cx.gpu, &self.uv);
		self.gpu.list(&cx.gpu, 0, &self.tris);
	}
	/// Everything that depends on what is selected.
	fn marks(&mut self, cx: &Cx) {
		let w = &self.w;
		let mut f: Vec<u32> = (0..w.m.corners()).into_par_iter().map(|c| w.sel[c] as u32 | (w.pin[c] as u32) << 1).collect();
		(0..w.m.faces()).filter(|&i| w.on[i]).for_each(|i| {
			let r = w.m.face_range(i);
			if self.edit && r.clone().all(|c| w.sel[c]) {
				f[r].iter_mut().for_each(|x| *x |= 4);
			}
		});
		self.gpu.flags(&cx.gpu, &f);
		// what is selected lies on top
		let on = |l: &[u32; 2]| w.sel[(l[0] & !BORDER) as usize] && w.sel[l[1] as usize];
		let (mut a, b): (Vec<[u32; 2]>, Vec<[u32; 2]>) = self.lines.par_iter().partition(|l| !on(l));
		a.extend(b);
		self.gpu.list(&cx.gpu, 1, a.as_flattened());
		let (mut a, b): (Vec<u32>, Vec<u32>) = (0..w.m.corners() as u32).into_par_iter().filter(|&c| self.twin[c as usize] == c && w.on[w.cf[c as usize] as usize]).partition(|&c| !w.sel[c as usize]);
		(self.points, self.chosen) = (a.len() + b.len(), b.len());
		a.extend(b);
		self.gpu.list(&cx.gpu, 2, &a);
	}
	fn show(&mut self, cx: &Cx, uv: Vec<Vec2>) {
		self.uv = uv;
		self.heat = Stretch::Off;
		self.gpu.uv(&cx.gpu, &self.uv);
	}
	/// Points that are selected, each once.
	fn picked(&self) -> Vec<u32> {
		(0..self.uv.len() as u32).into_par_iter().filter(|&c| self.w.sel[c as usize] && self.twin[c as usize] == c).collect()
	}
	fn bounds(&self, chosen: bool) -> Option<(Vec2, Vec2)> {
		let b = (0..self.uv.len()).into_par_iter().filter(|&c| self.w.on[self.w.cf[c] as usize] && (!chosen || self.w.sel[c])).map(|c| (self.uv[c], self.uv[c])).reduce(|| (Vec2::MAX, Vec2::MIN), |a, b| (a.0.min(b.0), a.1.max(b.1)));
		(b.0.x <= b.1.x).then_some(b)
	}
	/// Warmth of every corner: 0 = like the surface, 1 = far from it.
	fn warm(&mut self, cx: &Cx, how: Stretch) {
		if how == Stretch::Off || self.heat == how {
			return;
		}
		let (w, uv) = (&self.w, &self.uv);
		let m = &w.m;
		let pos = |c: usize| m.positions[m.corner_verts[c] as usize];
		let flat = |r: std::ops::Range<usize>| { let l = &uv[r]; (0..l.len()).map(|i| l[i].perp_dot(l[(i + 1) % l.len()])).sum::<f32>().abs() * 0.5 };
		let solid = |f: usize| r3d_core::newell(m.face_verts(f).iter().map(|&v| m.positions[v as usize])).length() * 0.5;
		let (a2, a3) = if how == Stretch::Area { (0..m.faces()).into_par_iter().filter(|&f| w.on[f]).map(|f| (flat(m.face_range(f)) as f64, solid(f) as f64)).reduce(|| (0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1)) } else { (1.0, 1.0) };
		let even = (a3 / a2.max(1e-30)) as f32;
		let h: Vec<f32> = (0..m.faces())
			.into_par_iter()
			.flat_map_iter(|f| {
				let r = m.face_range(f);
				let n = r.len();
				let area = if how == Stretch::Area && w.on[f] { let (a, b) = (flat(r.clone()) * even, solid(f)); 1.0 - a.min(b) / a.max(b).max(1e-30) } else { 0.0 };
				let s = r.start;
				let on = w.on[f];
				(0..n).map(move |i| {
					if how == Stretch::Area || !on {
						return area;
					}
					let (a, b, c) = (s + (i + n - 1) % n, s + i, s + (i + 1) % n);
					let (x, y) = (uv[a] - uv[b], uv[c] - uv[b]);
					let flat = x.perp_dot(y).abs().atan2(x.dot(y));
					((pos(a) - pos(b)).angle_between(pos(c) - pos(b)) - flat).abs() / std::f32::consts::FRAC_PI_2
				})
			})
			.collect();
		self.gpu.heat(&cx.gpu, &h);
		self.heat = how;
	}
	/// Nearest point: corner and its distance in pixels. `k`: pixels per unit.
	fn point(&self, p: Vec2, k: Vec2, skip: bool) -> Option<(u32, f32)> {
		(0..self.uv.len() as u32)
			.into_par_iter()
			.filter(|&c| self.w.on[self.w.cf[c as usize] as usize] && !(skip && self.w.sel[c as usize]))
			.map(|c| (c, ((self.uv[c as usize] - p) * k).length_squared()))
			.min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
			.map(|x| (x.0, x.1.sqrt()))
	}
	fn edge(&self, p: Vec2, k: Vec2) -> Option<([u32; 2], f32)> {
		let far = |a: Vec2, b: Vec2| { let (a, d) = ((a - p) * k, (b - a) * k); (a + d * (-a.dot(d) / d.length_squared().max(1e-12)).clamp(0.0, 1.0)).length() };
		self.lines.par_iter().map(|l| [l[0] & !BORDER, l[1]]).map(|l| (l, far(self.uv[l[0] as usize], self.uv[l[1] as usize]))).min_by(|a, b| a.1.total_cmp(&b.1))
	}
	/// The face under the pointer; of several the smallest, or a selected one.
	fn face(&self, p: Vec2) -> Option<u32> {
		let m = &self.w.m;
		(0..m.faces())
			.into_par_iter()
			.filter(|&f| self.w.on[f])
			.filter_map(|f| {
				let l = &self.uv[m.face_range(f)];
				let n = l.len();
				let hit = (0..n).filter(|&i| { let (a, b) = (l[i], l[(i + 1) % n]); (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) }).count() % 2 == 1;
				hit.then(|| ((0..n).map(|i| l[i].perp_dot(l[(i + 1) % n])).sum::<f32>().abs(), f as u32))
			})
			.min_by(|a, b| a.0.total_cmp(&b.0))
			.map(|x| x.1)
	}
}

/// Moving, turning or scaling that is going on.
struct Grab {
	kind: Kind,
	id: &'static str,
	from: Pos2,
	raw: Pos2,
	now: Pos2,
	center: Vec2,
	/// middle for every corner, when each island turns about its own
	own: Option<Vec<Vec2>>,
	axis: Option<usize>,
	typed: [String; 2],
	field: usize,
	/// ends when the mouse button comes up
	hold: bool,
	/// coordinates before
	uv: Vec<Vec2>,
	/// selected point nearest to where it began
	anchor: Option<Vec2>,
	turned: f32,
	before: (Document, Mode),
	steps: usize,
	live: bool,
	unwrap: bool,
	seen: Option<(Vec2, f32, Vec2)>,
	/// milliseconds the command took
	cost: f32,
	last: std::time::Instant,
}
impl Grab {
	fn number(&self, i: usize) -> Option<f32> {
		let t = &self.typed[i];
		(!t.is_empty() && t != "-").then(|| r3d_anim::expr::eval(t.trim_end_matches(['.', '/']), &|_| None).ok()).flatten().map(|v| v as f32)
	}
	fn params(&self, (t, a, s): (Vec2, f32, Vec2)) -> Json {
		let n = |v: f32| (v as f64 * 1e7).round() / 1e7;
		if self.id == "uv.rip" {
			return json!({ "translate": [n(t.x), n(t.y)] });
		}
		let mut p = match self.kind {
			Kind::Turn => json!({ "angle": n(a.to_degrees()) }),
			Kind::Size => json!({ "scale": [n(s.x), n(s.y)] }),
			_ => return json!({ "translate": [n(t.x), n(t.y)] }),
		};
		if self.own.is_some() {
			p["individual"] = true.into();
		} else {
			p["center"] = json!([n(self.center.x), n(self.center.y)]);
		}
		p
	}
	fn place(&self, sel: &[bool], (t, a, s): (Vec2, f32, Vec2)) -> Vec<Vec2> {
		let r = Vec2::from_angle(a);
		self.uv.par_iter().enumerate().map(|(i, &p)| if !sel[i] { p } else { let c = self.own.as_ref().map_or(self.center, |o| o[i]); c + t + r.rotate((p - c) * s) }).collect()
	}
}
fn unwrap_pins(quick: bool) -> Json {
	json!({ "only_pinned": true, "pack": false, "auto_cut": false, "mark_seams": false, "iterations": if quick { 2 } else { 10 } })
}
enum Sweep {
	/// waiting for the first corner, or being drawn
	Box(Option<Pos2>),
	Circle { on: Option<bool> },
	Lasso(Vec<Pos2>),
}

#[derive(Default)]
pub struct UvEditor {
	canvas: Canvas,
	/// empty = a grid, `*` = checker, else the name of an image
	back: String,
	picture: Shown,
	checker: Option<egui::TextureHandle>,
	sheets: Vec<Sheet>,
	why: String,
	painter: Option<uv_draw::Painter>,
	tex: crate::shown::Shown,
	drawn: u64,
	/// counts changes of what lies on the card
	version: u64,
	grab: Option<Grab>,
	sweep: Option<Sweep>,
	radius: f32,
	stretch: Stretch,
	tiles: [i32; 2],
	side: bool,
	tool: Kind,
	stats: Option<Json>,
	/// how the picture lies: origin and points per unit
	at: (Pos2, Vec2),
	/// part of the map to fill the area with
	focus: Option<(Vec2, Vec2)>,
	/// drawn over the map: what tools show
	over: Vec<Shape>,
}
/// A test picture: numbered shades would need letters, so rows and columns differ in colour.
fn checker(ctx: &egui::Context) -> egui::TextureHandle {
	let n = 512usize;
	let px = (0..n * n)
		.map(|i| {
			let (x, y) = (i % n * 16 / n, i / n * 16 / n);
			let dark = (x + y) % 2 == 0;
			let c = egui::ecolor::Hsva::new((x / 2) as f32 / 8.0 * 0.9, 0.42, if dark { 0.30 } else { 0.62 } + (7 - y / 2) as f32 * 0.03, 1.0);
			let line = (i % n).is_multiple_of(n / 8) || (i / n).is_multiple_of(n / 8);
			if line { theme::WELL } else { c.into() }
		})
		.collect();
	ctx.load_texture("checker", egui::ColorImage::new([n, n], px), egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR })
}

impl UvEditor {
	fn to(&self, p: Vec2) -> Pos2 {
		self.at.0 + V2::new(p.x * self.at.1.x, -p.y * self.at.1.y)
	}
	fn of(&self, p: Pos2) -> Vec2 {
		let d = p - self.at.0;
		Vec2::new(d.x / self.at.1.x, -d.y / self.at.1.y)
	}
	/// Pixels of the image behind the map.
	fn pixels(&self, cx: &Cx) -> Vec2 {
		let i: Option<Id<r3d_core::Image>> = cx.s.doc.find(&self.back);
		i.and_then(|i| cx.s.doc.images.get(i)).filter(|i| i.width > 0 && i.height > 0).map_or(Vec2::splat(1024.0), |i| Vec2::new(i.width as f32, i.height as f32))
	}
	/// Bring the maps up to date with the document.
	fn update(&mut self, cx: &Cx) {
		let edit = cx.s.mode == Mode::Edit && cx.s.active_mesh().is_ok();
		let mut list: Vec<(Id<Object>, Id<Mesh>)> = Vec::new();
		if edit {
			list.extend(cx.s.active_mesh());
		} else {
			for o in cx.s.targets(&[]).unwrap_or_default() {
				if let Some(m) = cx.s.doc.objects.get(o).and_then(|o| o.data_id::<Mesh>())
					&& list.len() < 64
					&& !list.iter().any(|l| l.1 == m)
				{
					list.push((o, m));
				}
			}
		}
		let t = &cx.s.doc.active_scene().tools;
		let (synced, face) = (edit && uv::synced(&cx.s), t.select_face);
		self.why.clear();
		let mut old = std::mem::take(&mut self.sheets);
		let had = old.len();
		for (o, m) in list {
			let Some(m) = cx.s.doc.meshes.get(m) else { continue };
			let stamp = Stamp::of(m, edit, synced, face);
			let mut s = old.iter().position(|s| s.object == o && s.edit == edit).map(|i| old.swap_remove(i));
			if let Some(x) = &mut s {
				if x.stamp == stamp {
					self.sheets.push(s.unwrap());
					continue;
				}
				// while something is moved, only the coordinates change
				if let Some(g) = &self.grab
					&& (Stamp { uv: x.stamp.uv, sel: if g.id == "uv.rip" { x.stamp.sel } else { stamp.sel }, ..stamp }) == x.stamp
				{
					if g.unwrap && let Some(uv) = m.vec2s(&x.w.name) {
						x.show(cx, uv.to_vec());
						self.version += 1;
					}
					x.stamp = stamp;
					self.sheets.push(s.unwrap());
					continue;
				}
			}
			self.version += 1;
			match Sheet::new(cx, o, edit, stamp, s) {
				Ok(s) => self.sheets.push(s),
				Err(e) if edit => self.why = format!("{e:#}"),
				Err(_) => {}
			}
		}
		if self.sheets.len() != had {
			self.version += 1;
			self.stats = None;
		}
	}
	/// The map that is edited.
	fn sheet(&self) -> Option<&Sheet> {
		self.sheets.first().filter(|s| s.edit)
	}
	fn draw(&mut self, cx: &mut Cx, ui: &Ui, rect: Rect, part: Part) -> anyhow::Result<()> {
		if self.painter.is_none() {
			self.painter = Some(uv_draw::Painter::new(cx.gpu.clone())?);
		}
		for s in &mut self.sheets {
			s.warm(cx, self.stretch);
		}
		let k = ui.ctx().pixels_per_point();
		let size = ((rect.width() * k).round().max(1.0) as u32, (rect.height() * k).round().max(1.0) as u32);
		let edit = self.sheet().is_some();
		let dense = self.sheets.iter().map(|s| s.span).fold(f32::MAX, f32::min) * self.at.1.min_element();
		let o = (self.at.0 - rect.min) * k;
		let look = Look {
			scale: [self.at.1.x * k, -self.at.1.y * k],
			shift: [o.x, o.y],
			size: [size.0 as f32, size.1 as f32],
			line: 1.1 * k,
			dot: if dense > 14.0 { 2.6 } else { 1.8 } * k,
			dim: if dense.is_finite() { (dense / 5.0).clamp(0.12, 1.0) } else { 1.0 } * if edit { 1.0 } else { 0.7 },
			mode: edit as u32 | ((self.stretch != Stretch::Off) as u32) << 1 | ((part != Part::Vert) as u32) << 2,
			halo: if dense > 9.0 { k } else { 0.0 },
			pad: 0.0,
		};
		let what = [true, true, edit && part == Part::Vert && dense > 2.0];
		let mut h = rustc_hash::FxHasher::default();
		(bytemuck::bytes_of(&look), what, self.version, self.stretch).hash(&mut h);
		let p = self.painter.as_mut().unwrap();
		if h.finish() != self.drawn || self.tex.id().is_none() {
			let l: Vec<&uv_draw::Sheet> = self.sheets.iter().map(|s| &s.gpu).collect();
			p.draw(size, look, &l, what)?;
			self.drawn = h.finish();
			let v = p.shown().unwrap();
			self.tex.show(cx, v, p.epoch, egui_wgpu::wgpu::FilterMode::Nearest);
		}
		ui.painter_at(rect).image(self.tex.id().unwrap(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
		Ok(())
	}
	/// Image, checker or grid, tile by tile.
	fn backdrop(&mut self, cx: &mut Cx, ui: &Ui, rect: Rect) {
		let p = ui.painter_at(rect);
		p.rect_filled(rect, 0.0, theme::WELL);
		let image = !self.back.is_empty() && self.back != "*";
		let tex = if image {
			self.picture.image(cx, &self.back).map(|t| t.0)
		} else if self.back == "*" {
			Some(self.checker.get_or_insert_with(|| checker(ui.ctx())).id())
		} else {
			None
		};
		let more: Vec<i32> = cx.s.doc.find::<r3d_core::Image>(&self.back).and_then(|i| cx.s.doc.images.get(i)).map(|i| i.tiles.clone()).unwrap_or_default();
		let mut tiles: Vec<[i32; 2]> = (0..self.tiles[1].max(1)).flat_map(|y| (0..self.tiles[0].max(1)).map(move |x| [x, y])).collect();
		tiles.extend(more.iter().filter(|t| **t > 1001).map(|t| [(t - 1001) % 10, (t - 1001) / 10]));
		tiles.sort();
		tiles.dedup();
		let many = tiles.len() > 1;
		for [x, y] in tiles {
			let a = Vec2::new(x as f32, y as f32);
			let r = Rect::from_two_pos(self.to(a), self.to(a + 1.0));
			if !r.intersects(rect) {
				continue;
			}
			match tex {
				Some(t) if !image || (x, y) == (0, 0) || !many => {
					p.image(t, r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), if image { Color32::WHITE } else { theme::DIM });
				}
				_ => {
					p.rect_filled(r, 0.0, theme::CARD);
				}
			}
			if tex.is_none() {
				for (n, c) in [(self.cells(), 56u8), (self.cells() / 8, 72)] {
					if n > 1 {
						for i in 1..n {
							let t = i as f32 / n as f32;
							let q = self.to(a + t);
							p.vline(q.x, r.y_range(), Stroke::new(1.0, Color32::from_gray(c)));
							p.hline(r.x_range(), q.y, Stroke::new(1.0, Color32::from_gray(c)));
						}
					}
				}
			}
			p.rect_stroke(r, 0.0, Stroke::new(1.0, Color32::from_gray(if many { 130 } else { 95 })), StrokeKind::Middle);
			if many {
				p.text(r.left_bottom() + V2::new(5.0, -4.0), Align2::LEFT_BOTTOM, (1001 + x + 10 * y).to_string(), FontId::proportional(12.0), theme::DIM);
			}
		}
	}
	/// Cells of the grid along a square, by how near one looks: 1, 8, 64 ...
	fn cells(&self) -> i32 {
		let s = self.at.1.min_element();
		[512, 64, 8].into_iter().find(|n| s / *n as f32 >= 9.0).unwrap_or(1)
	}

	// ---- selecting
	/// Parameters that pick what is under the pointer.
	fn under(&self, p: Pos2, part: Part) -> Option<Json> {
		let s = self.sheet()?;
		let (q, k) = (self.of(p), self.at.1);
		Some(match part {
			Part::Vert => json!({ "corners": [s.point(q, k, false).filter(|x| x.1 < REACH)?.0] }),
			Part::Edge => json!({ "corners": s.edge(q, k).filter(|x| x.1 < REACH)?.0 }),
			Part::Face => json!({ "faces": [s.face(q)?] }),
			Part::Island => json!({ "faces": [s.face(q)?], "islands": true }),
		})
	}
	/// Is the pointer on something that is selected?
	fn on_selected(&self, p: Pos2, part: Part) -> bool {
		let (Some(s), Some(j)) = (self.sheet(), self.under(p, part)) else { return false };
		let l = |k: &str| j[k].as_array().into_iter().flatten().filter_map(|v| v.as_u64()).map(|v| v as usize).collect::<Vec<_>>();
		l("corners").iter().all(|&c| s.w.sel[c]) && l("faces").iter().all(|&f| s.w.m.face_range(f).all(|c| s.w.sel[c]))
	}
	fn sticky(cx: &Cx, mut p: Json) -> Json {
		match word(cx, "uv_sticky", "location").as_str() {
			"off" => p["sticky"] = false.into(),
			"vertex" => p["shared"] = true.into(),
			_ => {}
		}
		p
	}
	fn click(&self, cx: &mut Cx, p: Pos2, m: Modifiers, part: Part) {
		let action = if m.shift { "toggle" } else { "set" };
		if m.alt {
			let Some(e) = self.sheet().and_then(|s| s.edge(self.of(p), self.at.1)).filter(|x| x.1 < REACH * 1.5) else { return };
			cx.run("uv.select_loop", json!({ "corner": e.0[0], "ring": m.command, "action": action }));
			return;
		}
		match self.under(p, part) {
			Some(mut j) => {
				j["action"] = action.into();
				cx.run("uv.select", Self::sticky(cx, j));
			}
			None if !m.shift && !m.command && self.sheet().is_some_and(|s| s.chosen > 0) => {
				cx.run("uv.select_none", json!({}));
			}
			None => {}
		}
	}
	fn area(cx: &Cx, mut j: Json, part: Part, action: &str) -> Json {
		j["by"] = match part { Part::Vert => "point", Part::Edge => "edge", _ => "face" }.into();
		if part == Part::Island {
			j["islands"] = true.into();
		}
		j["action"] = action.into();
		Self::sticky(cx, j)
	}
	fn sweep(&mut self, cx: &mut Cx, ui: &Ui, rect: Rect, part: Part) {
		let Some(mut w) = self.sweep.take() else { return };
		let (pos, m, press, down, up, right, mid, wheel) = ui.input(|i| (i.pointer.latest_pos().unwrap_or_default(), i.modifiers, i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.primary_released(), i.pointer.secondary_pressed(), i.pointer.button_down(PointerButton::Middle), i.smooth_scroll_delta().y));
		let stop = cx.press("Esc") || right && !matches!(w, Sweep::Lasso(_));
		let action = if m.shift { "add" } else if m.command { "remove" } else { "set" };
		let line = Stroke::new(1.0, Color32::from_white_alpha(200));
		let mut keep = !stop;
		match &mut w {
			Sweep::Box(from) => {
				cx.hint = tr("Box: Shift adds, Ctrl removes, Esc: cancel").into();
				match from {
					None => {
						let thin = Stroke::new(1.0, Color32::from_white_alpha(70));
						self.over.extend([Shape::hline(rect.x_range(), pos.y, thin), Shape::vline(pos.x, rect.y_range(), thin)]);
						if press && rect.contains(pos) {
							*from = Some(pos);
						}
					}
					Some(a) => {
						let r = Rect::from_two_pos(*a, pos);
						self.over.extend([Shape::rect_filled(r, 0.0, Color32::from_white_alpha(14)), Shape::rect_stroke(r, 0.0, line, StrokeKind::Inside)]);
						if (up || !down) && keep {
							keep = false;
							let (a, b) = (self.of(r.left_bottom()), self.of(r.right_top()));
							cx.run("uv.select", Self::area(cx, json!({ "box": [a.x, a.y, b.x, b.y] }), part, action));
						}
					}
				}
			}
			Sweep::Circle { on } => {
				cx.hint = tr("Circle: left adds, middle or Shift removes, wheel: size, Esc or right: done").into();
				self.radius = (self.radius * (wheel * 0.004).exp()).clamp(3.0, 500.0);
				self.over.push(Shape::circle_stroke(pos, self.radius, line));
				if down || mid {
					let add = *on.get_or_insert(!(m.shift || mid));
					let c = self.of(pos);
					// a circle on the screen is one in the map only where the picture is square
					let r = self.radius / self.at.1.y;
					let j = if (self.at.1.x - self.at.1.y).abs() < 1e-3 { json!({ "circle": [c.x, c.y, r] }) } else { json!({ "polygon": (0..32).map(|i| { let a = Vec2::from_angle(i as f32 / 32.0 * std::f32::consts::TAU); [c.x + a.x * self.radius / self.at.1.x, c.y + a.y * r] }).collect::<Vec<_>>() }) };
					cx.live(tr("Circle Select"), "uv.select", Self::area(cx, j, part, if add { "add" } else { "remove" }));
				} else {
					*on = None;
				}
			}
			Sweep::Lasso(l) => {
				if l.last().is_none_or(|q| q.distance(pos) > 2.0) {
					l.push(pos);
				}
				self.over.push(Shape::closed_line(l.clone(), line));
				if !ui.input(|i| i.pointer.secondary_down()) {
					keep = false;
					if l.len() > 2 {
						let q: Vec<[f32; 2]> = l.iter().map(|p| self.of(*p).to_array()).collect();
						cx.run("uv.select", Self::area(cx, json!({ "polygon": q }), part, if m.shift { "remove" } else { "add" }));
					}
				}
			}
		}
		if keep {
			self.sweep = Some(w);
		} else {
			cx.muted = true;
		}
	}

	// ---- moving
	fn begin(&mut self, cx: &mut Cx, ui: &Ui, kind: Kind, id: &'static str, hold: bool) {
		cx.commit();
		let at = ui.input(|i| if hold { i.pointer.press_origin() } else { i.pointer.latest_pos() }).unwrap_or_default();
		if self.sheet().is_none_or(|s| s.chosen == 0) {
			return cx.fail(if self.why.is_empty() { tr("no coordinates are selected") } else { &self.why });
		}
		let before = cx.s.snapshot();
		let steps = cx.s.history().0.len();
		if id == "uv.rip" {
			if let Err(e) = cx.s.quiet(id, json!({})) {
				cx.s.restore(before);
				return cx.fail(format!("{e:#}"));
			}
			self.update(cx);
		}
		let of = self.of(at);
		let pivot = word(cx, "uv_pivot", "bounds");
		let cursor = uv::edit::cursor(&cx.s);
		let live = flag(cx, "uv_live");
		let Some(s) = self.sheet() else { return cx.s.restore(before) };
		let l = s.picked();
		let b = s.bounds(true).unwrap_or_default();
		let center = match pivot.as_str() {
			"cursor" => cursor,
			"median" => l.iter().map(|&c| s.uv[c as usize]).sum::<Vec2>() / l.len().max(1) as f32,
			_ => (b.0 + b.1) * 0.5,
		};
		let own = (pivot == "individual" && kind != Kind::Move).then(|| {
			let mut own = vec![Vec2::ZERO; s.uv.len()];
			let i = s.w.islands();
			for k in 0..i.faces.len() {
				let l: Vec<usize> = s.w.corners(&i, k).filter(|&c| s.w.sel[c]).collect();
				let b = l.iter().fold((Vec2::MAX, Vec2::MIN), |(a, b), &c| (a.min(s.uv[c]), b.max(s.uv[c])));
				l.iter().for_each(|&c| own[c] = (b.0 + b.1) * 0.5);
			}
			own
		});
		let k = self.at.1;
		let anchor = l.iter().map(|&c| s.uv[c as usize]).min_by(|a, b| ((*a - of) * k).length_squared().total_cmp(&((*b - of) * k).length_squared()));
		let unwrap = live && id == "uv.transform" && s.w.pin.iter().zip(&s.w.sel).any(|(p, s)| *p && *s);
		let live = unwrap || s.uv.len() <= LIVE;
		self.grab = Some(Grab { kind, id, from: at, raw: at, now: at, center, own, axis: None, typed: Default::default(), field: 0, hold, uv: s.uv.clone(), anchor, turned: 0.0, before, steps, live, unwrap, seen: None, cost: 0.0, last: std::time::Instant::now() });
	}
	/// What the pointer or the typed numbers ask for: movement, angle, scale.
	fn wanted(&self, cx: &Cx, g: &Grab, ctrl: bool) -> (Vec2, f32, Vec2) {
		let snap = flag(cx, "uv_snap") != ctrl;
		let (a, b) = (g.number(0), g.number(1));
		let only = |v: Vec2, or: f32| match g.axis { Some(0) => Vec2::new(v.x, or), Some(1) => Vec2::new(or, v.y), _ => v };
		match g.kind {
			Kind::Turn => {
				let t = a.map_or(g.turned, f32::to_radians);
				let step = cx.s.doc.active_scene().tools.snap_angle.to_radians().max(1e-3);
				(Vec2::ZERO, if a.is_none() && snap { (t / step).round() * step } else { t }, Vec2::ONE)
			}
			Kind::Size => {
				let c = self.to(g.center);
				let f = a.unwrap_or_else(|| {
					let f = crate::tool::ratio(g.now - c, g.from - c);
					if snap { (f * 10.0).round() / 10.0 } else { f }
				});
				(Vec2::ZERO, 0.0, only(Vec2::new(f, b.unwrap_or(f)), 1.0))
			}
			_ => {
				if a.is_some() || b.is_some() {
					let v = if g.axis == Some(1) { Vec2::new(0.0, a.unwrap_or(0.0)) } else { Vec2::new(a.unwrap_or(0.0), b.unwrap_or(0.0)) };
					return (only(v, 0.0), 0.0, Vec2::ONE);
				}
				let mut d = (g.now - g.from) / V2::new(self.at.1.x, -self.at.1.y);
				if snap {
					match word(cx, "uv_snap_to", "pixel").as_str() {
						"vertex" => {
							let p = self.of(g.now);
							if let (Some(a), Some(s)) = (g.anchor, self.sheet())
								&& let Some((c, far)) = s.point(p, self.at.1, true)
								&& far < 24.0
							{
								let t = s.uv[c as usize] - a;
								d = V2::new(t.x, t.y);
							}
						}
						"increment" => {
							let n = self.cells() as f32 * if self.cells() == 1 { 8.0 } else { 1.0 };
							d = (d * n).round() / n;
						}
						_ => {
							let n = self.pixels(cx);
							d = V2::new((d.x * n.x).round() / n.x, (d.y * n.y).round() / n.y);
						}
					}
				}
				(only(Vec2::new(d.x, d.y), 0.0), 0.0, Vec2::ONE)
			}
		}
	}
	/// One frame of moving. The document follows if that is quick enough.
	fn moving(&mut self, cx: &mut Cx, ui: &Ui, rect: Rect) {
		let Some(mut g) = self.grab.take() else { return };
		let (pos, m, click, right, up) = ui.input(|i| (i.pointer.latest_pos(), i.modifiers, i.pointer.primary_pressed(), i.pointer.secondary_pressed(), i.pointer.primary_released()));
		if let Some(p) = pos {
			let d = (p - g.raw) * if m.shift { 0.1 } else { 1.0 };
			let c = self.to(g.center);
			let (a, b) = (g.now - c, g.now + d - c);
			if g.kind == Kind::Turn && a.length() > 2.0 && b.length() > 2.0 {
				g.turned += -(a.x * b.y - a.y * b.x).atan2(a.dot(b));
			}
			g.now += d;
			g.raw = p;
		}
		let (mut done, mut stop) = ((click && !g.hold) || (up && g.hold), right);
		for p in std::mem::take(&mut cx.presses) {
			let f = &mut g.typed[g.field];
			match p.key {
				Key::Escape => stop = true,
				Key::Enter | Key::Space => done = true,
				Key::X => g.axis = if g.axis == Some(0) { None } else { Some(0) },
				Key::Y => g.axis = if g.axis == Some(1) { None } else { Some(1) },
				Key::Tab => g.field ^= 1,
				Key::Backspace => {
					f.pop();
				}
				Key::Minus => {
					if let Some(r) = f.strip_prefix('-') { *f = r.into() } else { f.insert(0, '-') }
				}
				Key::G | Key::R | Key::S if g.id == "uv.transform" => {
					g.kind = match p.key { Key::G => Kind::Move, Key::R => Kind::Turn, _ => Kind::Size };
					(g.from, g.now, g.turned, g.typed, g.axis) = (g.raw, g.raw, 0.0, Default::default(), None);
				}
				k => match k.symbol_or_name() {
					s if s.len() == 1 && s.chars().all(|c| c.is_ascii_digit() || "+*/.".contains(c)) => f.push_str(s),
					"Period" => f.push('.'),
					_ => {}
				},
			}
		}
		let v = self.wanted(cx, &g, m.command);
		let idle = v.0.abs().max_element() < 1e-9 && v.1.abs() < 1e-9 && (v.2 - 1.0).abs().max_element() < 1e-9 && g.id != "uv.rip";
		if stop || done && idle {
			cx.s.restore(g.before);
			cx.held = None;
			cx.muted = true;
			return;
		}
		if done {
			let p = g.params(v);
			cx.s.restore(g.before.clone());
			cx.held = None;
			cx.muted = !g.hold;
			if cx.run(g.id, p.clone()).is_some() && g.unwrap {
				if let Err(e) = cx.s.run("uv.unwrap", unwrap_pins(false)) {
					cx.fail(format!("{e:#}"));
				}
				cx.s.merge(g.steps, tr("Live Unwrap"), g.before.clone());
				cx.last = None;
			} else if cx.last.as_ref().is_some_and(|l| l.id == g.id) {
				cx.last = Some(LastOp { id: g.id, params: p, steps: g.steps, before: g.before, stamp: cx.s.doc.stamp() });
			}
			return;
		}
		if g.seen != Some(v) && !(g.unwrap && g.last.elapsed().as_secs_f32() * 1000.0 < g.cost) {
			g.seen = Some(v);
			let sel = self.sheet().map(|s| s.w.sel.clone()).unwrap_or_default();
			if g.live {
				let t = std::time::Instant::now();
				cx.s.restore(g.before.clone());
				let mut r = if idle { Ok(Json::Null) } else { cx.s.quiet(g.id, g.params(v)) };
				if r.is_ok() && g.unwrap {
					r = cx.s.quiet("uv.unwrap", unwrap_pins(true));
				}
				if let Err(e) = r {
					cx.hint = crate::i18n::message(&format!("{e:#}"));
				}
				g.cost = t.elapsed().as_secs_f32() * 1000.0;
				g.last = std::time::Instant::now();
				g.live = g.unwrap || g.cost < 40.0;
				if !g.live {
					cx.s.restore(g.before.clone());
				}
			}
			if !g.unwrap && let Some(s) = self.sheets.first_mut().filter(|s| s.w.sel.len() == g.uv.len()) {
				s.show(cx, g.place(&sel, v));
				self.version += 1;
			}
		} else if g.seen != Some(v) {
			ui.ctx().request_repaint();
		}
		let c = self.to(g.center);
		if g.kind != Kind::Move && g.own.is_none() {
			self.over.extend([Shape::line_segment([c, g.raw], Stroke::new(1.0, Color32::from_white_alpha(120))), Shape::circle_filled(c, 3.0, theme::ACTIVE)]);
		}
		match g.axis {
			Some(0) => self.over.push(Shape::hline(rect.x_range(), c.y, Stroke::new(1.0, theme::AXES[0]))),
			Some(_) => self.over.push(Shape::vline(c.x, rect.y_range(), Stroke::new(1.0, theme::AXES[1]))),
			None => {}
		}
		let what = match g.kind {
			Kind::Turn => format!("{}   {}°", tr("Rotate"), number(v.1.to_degrees() as f64)),
			Kind::Size => format!("{}   X: {}   Y: {}", tr("Scale"), number(v.2.x as f64), number(v.2.y as f64)),
			_ => { let n = self.pixels(cx); format!("{}   X: {}   Y: {}   ({} x {} px)", tr("Move"), number(v.0.x as f64), number(v.0.y as f64), number((v.0.x * n.x) as f64), number((v.0.y * n.y) as f64)) }
		};
		let typed = if g.typed.iter().any(|t| !t.is_empty()) { format!("   [{}]", g.typed.join(" | ").trim_end_matches([' ', '|'])) } else { String::new() };
		cx.hint = format!("{what}{typed}      {}", tr("X Y: axis, Shift: precise, Ctrl: snap, numbers, Enter: confirm, Esc: cancel"));
		cx.held = Some(Held { alive: true, before: g.before.clone() });
		self.grab = Some(g);
	}

	// ---- commands and keys
	/// Commands that menus and keys ask for.
	fn act(&mut self, cx: &mut Cx, ui: &Ui, id: &'static str, given: Option<Json>) {
		let mut p = given.unwrap_or_else(|| json!({}));
		if !id.starts_with("uv.") {
			return cx.invoke_with(id, p);
		}
		let n = self.pixels(cx);
		match id {
			"uv.rip" => return self.begin(cx, ui, Kind::Move, "uv.rip", false),
			"uv.project_from_view" => return cx.invoke_with(id, p),
			"uv.snap_selected" | "uv.snap_cursor" => p["size"] = json!(n.to_array()),
			"uv.unwrap" | "uv.pack_islands" => {
				if n.x != n.y && p.get("aspect").is_none() {
					p["aspect"] = json!(n.x / n.y);
				}
				let c = uv::edit::cursor(&cx.s).floor();
				if id == "uv.pack_islands" && c != Vec2::ZERO && c.min_element() >= 0.0 && c.x < self.tiles[0] as f32 && c.y < self.tiles[1] as f32 {
					p["tile"] = json!([c.x as i32, c.y as i32]);
				}
			}
			_ => {}
		}
		if id == "uv.stats" {
			self.stats = cx.run(id, p);
			self.side = true;
			return;
		}
		// some need a word first: file names, or what they cannot do without
		let reg = cx.s.reg.clone();
		let need = reg.get(id).is_some_and(|c| c.schema["required"].as_array().is_some_and(|r| r.iter().any(|r| p.get(r.as_str().unwrap_or("")).is_none())));
		if need { cx.invoke_with(id, p) } else { cx.run(id, p).map_or((), |_| ()) }
	}
	fn popup(&self, cx: &mut Cx, ui: &Ui, path: &str, at: Pos2) {
		cx.popup = Some((format!("UV Editor/{path}"), at));
		cx.popup_area = Some(owner(ui));
	}
	fn keys(&mut self, cx: &mut Cx, ui: &Ui, at: Pos2, part: Part) {
		for (k, kind) in [("G", Kind::Move), ("R", Kind::Turn), ("S", Kind::Size)] {
			if cx.press(k) {
				self.begin(cx, ui, kind, "uv.transform", false);
			}
		}
		if cx.press("B") {
			self.sweep = Some(Sweep::Box(None));
		}
		if cx.press("C") {
			self.sweep = Some(Sweep::Circle { on: None });
		}
		for (k, m) in [("U", "Unwrap"), ("M", "Merge"), ("Shift+S", "Snap"), ("Shift+W", "Align"), ("Ctrl+E", "Seams"), ("Ctrl+M", "Mirror")] {
			if cx.press(k) {
				self.popup(cx, ui, m, at);
			}
		}
		for (k, m) in [("1", "vert"), ("2", "edge"), ("3", "face"), ("4", "island")] {
			if cx.press(k) {
				set_part(cx, m);
			}
		}
		for (k, a) in [("L", "add"), ("Shift+L", "remove")] {
			if cx.press(k)
				&& let Some(mut j) = self.under(at, Part::Island).or_else(|| self.under(at, Part::Edge))
			{
				(j["islands"], j["action"]) = (true.into(), a.into());
				cx.run("uv.select", j);
			}
		}
		if cx.press("Alt+P") {
			cx.run("uv.pin", json!({ "clear": true }));
		}
		if cx.press("Shift+Tab") {
			let on = flag(cx, "uv_snap");
			put(cx, "uv_snap", Value::Bool(!on));
		}
		if cx.press("Numpad.") {
			self.frame(true);
		}
		if cx.press("N") {
			self.side = !self.side;
		}
		if flag(cx, "uv_sync") {
			for (k, id, p) in [("H", "mesh.hide", json!({})), ("Shift+H", "mesh.hide", json!({ "unselected": true })), ("Alt+H", "mesh.reveal", json!({}))] {
				if cx.press(k) {
					cx.run(id, p);
				}
			}
		}
		let _ = part;
		cx.area = Some(owner(ui));
		cx.shortcuts(&["uv"]);
		cx.area = None;
	}
	/// Fit what is selected, or everything.
	fn frame(&mut self, chosen: bool) {
		let b = self.sheets.iter().filter_map(|s| s.bounds(chosen && s.chosen > 0)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
		self.focus = Some(b.unwrap_or((Vec2::ZERO, Vec2::ONE)));
	}

	// ---- panels
	fn header(&mut self, cx: &mut Cx, ui: &mut Ui, part: Part) {
		let me = owner(ui);
		dopesheet::header(ui, |ui| {
			let sync = flag(cx, "uv_sync");
			if crate::widgets::icon_button(ui, icon::LINK_SIMPLE, sync).on_hover_text(tr("Select together with the mesh")).clicked() {
				put(cx, "uv_sync", Value::Bool(!sync));
			}
			ui.spacing_mut().item_spacing.x = 1.0;
			for (p, i, tip, k) in [(Part::Vert, icon::DOTS_THREE_OUTLINE, "Vertices", "vert"), (Part::Edge, icon::LINE_SEGMENT, "Edges", "edge"), (Part::Face, icon::SQUARE, "Faces", "face"), (Part::Island, icon::SQUARES_FOUR, "Islands", "island")] {
				if ui.selectable_label(part == p, i).on_hover_text(tr(tip)).clicked() {
					set_part(cx, k);
				}
			}
			ui.spacing_mut().item_spacing.x = 5.0;
			crate::widgets::menu(ui, tr("View"), |ui| self.view_menu(ui));
			dopesheet::menu_bar(cx, ui, me, &[("UV Editor/Select", "Select"), ("UV Editor/UV", "UV")]);
			ui.separator();
			let pick = |ui: &mut Ui, cx: &mut Cx, k: &str, or: &str, ic: &str, l: &[(&str, &str)]| {
				let now = word(cx, k, or);
				let name = l.iter().find(|x| x.0 == now).map_or("", |x| x.1);
				let r = if ic.is_empty() { crate::widgets::more(ui) } else { crate::widgets::icon_button(ui, ic, false) };
				crate::widgets::menu_on(&r, |ui| {
					for (v, t) in l {
						if ui.selectable_label(*v == now, tr(t)).clicked() {
							put(cx, k, Value::Str(v.to_string()));
						}
					}
				});
				crate::widgets::tip(r, tr(name), "", "");
			};
			pick(ui, cx, "uv_pivot", "bounds", icon::CROSSHAIR, &[("bounds", "Bounding Box Center"), ("median", "Median Point"), ("cursor", "2D Cursor"), ("individual", "Individual Origins")]);
			let snap = flag(cx, "uv_snap");
			if crate::widgets::icon_button(ui, icon::MAGNET, snap).on_hover_text(tr("Snap (hold Ctrl to invert)")).clicked() {
				put(cx, "uv_snap", Value::Bool(!snap));
			}
			pick(ui, cx, "uv_snap_to", "pixel", "", &[("pixel", "Pixels"), ("increment", "Increment"), ("vertex", "Vertex")]);
			let live = flag(cx, "uv_live");
			if crate::widgets::icon_button(ui, icon::PUSH_PIN, live).on_hover_text(tr("Live Unwrap: moving pins unwraps their island again")).clicked() {
				put(cx, "uv_live", Value::Bool(!live));
			}
			ui.separator();
			let mut l = cx.s.doc.names(DataKind::Image);
			l.sort();
			let now = match self.back.as_str() { "" => tr("Grid").to_string(), "*" => tr("Checker").to_string(), n => n.to_string() };
			crate::widgets::combo("back").width(120.0).selected_text(format!("{} {now}", icon::IMAGE)).show_ui(ui, |ui| {
				for (k, t) in [("", tr("Grid").to_string()), ("*", tr("Checker").to_string())].into_iter().map(|(k, t)| (k.to_string(), t)).chain(l.into_iter().map(|n| (n.clone(), n))) {
					if ui.selectable_label(k == self.back, t).clicked() {
						self.back = k;
					}
				}
			});
			if let Some((o, m)) = active(cx) {
				let (names, now) = (m.uv_names(), m.active_uv.clone());
				let name = cx.s.doc.objects.get(o).unwrap().name.clone();
				crate::widgets::combo("map").width(96.0).selected_text(format!("{} {now}", icon::MAP_TRIFOLD)).show_ui(ui, |ui| {
					for n in names {
						if ui.selectable_label(n == now, &n).clicked() && n != now {
							cx.run("uv.map_set_active", json!({ "objects": [name], "name": n }));
						}
					}
				});
			}
			crate::widgets::menu(ui, icon::GRADIENT, |ui| self.stretch_menu(ui)).response.on_hover_text(tr("Stretch"));
			crate::widgets::flip(ui, &mut self.side, icon::SIDEBAR_SIMPLE).on_hover_text(tr("Sidebar"));
		});
	}
	fn stretch_menu(&mut self, ui: &mut Ui) {
		for (s, t) in [(Stretch::Off, "No Stretch"), (Stretch::Angle, "Stretch of Angles"), (Stretch::Area, "Stretch of Areas")] {
			ui.radio_value(&mut self.stretch, s, tr(t));
		}
	}
	fn view_menu(&mut self, ui: &mut Ui) {
		let item = |ui: &mut Ui, t: &str, k: &str| ui.add(egui::Button::new(tr(t)).shortcut_text(crate::widgets::key_names(k))).clicked();
		if item(ui, "Frame Selected", "Numpad .") {
			self.frame(true);
		}
		if item(ui, "Frame All", "Home") {
			self.canvas.fit = true;
		}
		if item(ui, "Frame the Map", "") {
			self.frame(false);
		}
		ui.separator();
		self.stretch_menu(ui);
		ui.separator();
		if item(ui, "Sidebar", "N") {
			self.side = !self.side;
		}
	}
	fn shelf(&mut self, ui: &Ui, rect: Rect) {
		let at = Pos2::new(rect.center().x, rect.bottom() - 8.0);
		crate::widgets::pill(ui, "uv tools", at, egui::Align2::CENTER_BOTTOM, rect, |ui| {
			for (k, i, t, key) in [(Kind::Select, icon::SELECTION, "Select", ""), (Kind::Cursor, icon::CROSSHAIR_SIMPLE, "2D Cursor", ""), (Kind::Move, icon::ARROWS_OUT_CARDINAL, "Move", "G"), (Kind::Turn, icon::ARROWS_CLOCKWISE, "Rotate", "R"), (Kind::Size, icon::RESIZE, "Scale", "S")] {
				if k == Kind::Move {
					crate::widgets::gap(ui);
				}
				let r = crate::widgets::icon_button(ui, i, self.tool == k);
				if r.clicked() {
					self.tool = k;
				}
				crate::widgets::tip(r, tr(t), key, "");
			}
		});
	}
	fn sidebar(&mut self, cx: &mut Cx, ui: &mut Ui, rect: Rect) {
		egui::Area::new(ui.scope_id().with("uv side")).fixed_pos(Pos2::new(rect.right() - 258.0, rect.top() + 8.0)).constrain_to(rect).show(ui.ctx(), |ui| {
			egui::Frame::new().fill(theme::PANEL).stroke(egui::Stroke::new(1.0, theme::LINE)).corner_radius(theme::ROUND_FLOAT).inner_margin(8).show(ui, |ui| {
				ui.set_width(232.0);
				ui.set_height((rect.height() - 34.0).max(40.0));
				egui::ScrollArea::vertical().id_salt("side").show(ui, |ui| {
					props::panel(ui, "UV Maps", true, |ui| {
						if let Some(o) = active(cx).map(|a| a.0) {
							maps(cx, ui, o);
						}
					});
					props::panel(ui, "Selected", true, |ui| self.coordinates(cx, ui));
					props::panel(ui, "Editing", true, |ui| {
						let now = word(cx, "uv_sticky", "location");
						let l = [("location", "Shared Location"), ("vertex", "Shared Vertex"), ("off", "Off")].map(|(a, b)| (a.to_string(), b.to_string()));
						if let Some(v) = labelled(ui, tr("Sticky"), |ui, w| props::choice(ui, "sticky", &now, &l, w - 6.0)).0.1 {
							put(cx, "uv_sticky", Value::Str(v));
						}
						bones::extra_bool(cx, ui, "uv_live", "Live Unwrap", false);
						let mut c = uv::edit::cursor(&cx.s).to_array().map(|v| v as f64);
						for (i, t) in ["Cursor X", "Cursor Y"].into_iter().enumerate() {
							if labelled(ui, tr(t), |ui, w| Num { step: Some(0.01), ..Default::default() }.show(ui, &mut c[i], w)).0.changed() {
								put(cx, "uv_cursor", Value::Vec2(Vec2::new(c[0] as f32, c[1] as f32)));
							}
						}
					});
					props::panel(ui, "Tiles", true, |ui| {
						for (i, t) in ["Columns", "Rows"].into_iter().enumerate() {
							let mut n = self.tiles[i].max(1) as f64;
							if labelled(ui, tr(t), |ui, w| Num { min: Some(1.0), max: Some(10.0), step: Some(0.05), int: true, ..Default::default() }.show(ui, &mut n, w)).0.changed() {
								self.tiles[i] = n as i32;
							}
						}
						labelled(ui, tr("Move by"), |ui, _| ui.horizontal(|ui| {
							for (i, d) in [(icon::ARROW_LEFT, [-1, 0]), (icon::ARROW_RIGHT, [1, 0]), (icon::ARROW_UP, [0, 1]), (icon::ARROW_DOWN, [0, -1])] {
								if ui.small_button(i).clicked() {
									cx.run("uv.transform", json!({ "translate": d }));
								}
							}
						}));
					});
					props::panel(ui, "Stretch", true, |ui| self.stretch_menu(ui));
					props::panel(ui, "Statistics", self.stats.is_some(), |ui| {
						if ui.button(tr("Measure")).clicked() {
							self.stats = cx.run("uv.stats", json!({}));
						}
						for (k, v) in self.stats.as_ref().and_then(|s| s.as_object()).into_iter().flatten().filter(|x| x.1.is_number()) {
							labelled(ui, tr(&props::nice(k)), |ui, _| ui.label(number(v.as_f64().unwrap_or(0.0))));
						}
					});
				});
			});
		});
	}
	fn coordinates(&mut self, cx: &mut Cx, ui: &mut Ui) {
		let n = self.pixels(cx);
		let Some((s, b)) = self.sheet().and_then(|s| Some((s, s.bounds(true)?))) else {
			ui.label(RichText::new(tr("Nothing selected")).color(theme::DIM));
			return;
		};
		let c = (b.0 + b.1) * 0.5;
		labelled(ui, tr("Points"), |ui, _| ui.label(format!("{} / {}", s.chosen, s.points)));
		let mut v = c.to_array().map(|v| v as f64);
		for (i, t) in ["X", "Y"].into_iter().enumerate() {
			if labelled(ui, t, |ui, w| Num { step: Some(0.002), ..Default::default() }.show(ui, &mut v[i], w)).0.changed() {
				cx.live(tr("Move UVs"), "uv.transform", json!({ "to": v }));
			}
		}
		labelled(ui, tr("Size"), |ui, _| ui.label(format!("{} x {} px", number(((b.1 - b.0).x * n.x) as f64), number(((b.1 - b.0).y * n.y) as f64))));
	}
}
/// The UV maps of an object: choose, rename, add, remove.
pub fn maps(cx: &mut Cx, ui: &mut Ui, o: Id<Object>) {
	let Some(o) = cx.s.doc.objects.get(o) else { return };
	let Some(m) = o.data_id::<Mesh>().and_then(|m| cx.s.doc.meshes.get(m)) else { return };
	let (o, names, now) = (o.name.clone(), m.uv_names(), m.active_uv.clone());
	let id = ui.scope_id().with("rename a map");
	let mut rename: Option<(String, String)> = ui.data(|d| d.get_temp(id)).unwrap_or_default();
	for n in &names {
		ui.horizontal(|ui| {
			if let Some((_, t)) = rename.as_mut().filter(|r| r.0 == *n) {
				let r = ui.add(egui::TextEdit::singleline(t).desired_width(150.0));
				r.request_focus();
				let (enter, esc) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape)));
				if enter || esc || r.clicked_elsewhere() {
					let (a, b) = rename.take().unwrap();
					if !esc && a != b {
						cx.run("uv.map_rename", json!({ "objects": [o], "name": a, "new_name": b }));
					}
				}
				return;
			}
			let r = ui.selectable_label(*n == now, format!("{} {n}", if *n == now { icon::CHECK_CIRCLE } else { icon::CIRCLE }));
			if r.double_clicked() {
				rename = Some((n.clone(), n.clone()));
			} else if r.clicked() && *n != now {
				cx.run("uv.map_set_active", json!({ "objects": [o], "name": n }));
			}
		});
	}
	ui.horizontal(|ui| {
		if crate::widgets::small_icon(ui, icon::PLUS, false).on_hover_text(tr("Add UV Map")).clicked() {
			cx.run("uv.map_add", json!({ "objects": [o] }));
		}
		if ui.add_enabled(!names.is_empty(), egui::Button::new(icon::MINUS).small()).on_hover_text(tr("Remove UV Map")).clicked() {
			cx.run("uv.map_remove", json!({ "objects": [o] }));
		}
	});
	ui.data_mut(|d| d.insert_temp(id, rename));
}
fn owner(ui: &Ui) -> egui::Id {
	ui.scope_id().with("uv editor")
}
fn active(cx: &Cx) -> Option<(Id<Object>, &Mesh)> {
	let o = cx.active()?;
	Some((o, cx.s.doc.meshes.get(cx.s.doc.objects.get(o)?.data_id::<Mesh>()?)?))
}
fn set_part(cx: &mut Cx, k: &str) {
	put(cx, "uv_select", Value::Str(k.into()));
	if flag(cx, "uv_sync") {
		cx.run("mesh.select_mode", json!({ "mode": if k == "island" { "face" } else { k } }));
	}
}

impl Editor for UvEditor {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		if self.radius == 0.0 {
			(self.radius, self.tiles) = (28.0, [1, 1]);
		}
		let me = owner(ui);
		let part = part(cx);
		self.header(cx, ui, part);
		let rect = ui.available_rect_before_wrap();
		let resp = ui.interact(rect, ui.scope_id().with("uv"), Sense::click_and_drag());
		// ---- where the picture lies
		let n = self.pixels(cx);
		let unit = Vec2::new(n.x / n.y, 1.0);
		let size = V2::new(unit.x * self.tiles[0].max(1) as f32, self.tiles[1].max(1) as f32);
		let busy = cx.busy() && self.grab.is_none();
		if self.canvas.fit || !busy && !matches!(self.sweep, Some(Sweep::Circle { .. })) {
			self.canvas.navigate(cx, ui, &resp, rect, size, false);
		}
		if let Some((a, b)) = self.focus.take() {
			let d = ((b - a) * unit).max(Vec2::splat(1e-3));
			let zoom = (rect.width() / d.x).min(rect.height() / d.y) * 0.8;
			let mid = (a + b) * 0.5 * unit;
			self.canvas = Canvas { zoom, shift: V2::new(size.x * 0.5 - mid.x, mid.y - size.y * 0.5) * zoom, fit: false };
		}
		let r = self.canvas.rect(rect, size);
		self.at = (r.left_bottom(), unit * self.canvas.zoom);
		// ---- keys and the mouse
		self.update(cx);
		let at = resp.hover_pos().or(ui.input(|i| i.pointer.latest_pos())).unwrap_or(rect.center());
		if let Some((_, id, p)) = cx.asked.take_if(|a| a.0 == me) {
			if id == "key" {
				let k = p.and_then(|p| p.as_str().and_then(crate::keys::press));
				let rest: Vec<Press> = std::mem::replace(&mut cx.presses, k.into_iter().collect());
				self.keys(cx, ui, at, part);
				cx.presses = rest;
			} else {
				self.act(cx, ui, id, p);
			}
		}
		let m = ui.input(|i| i.modifiers);
		if self.grab.is_some() {
			self.moving(cx, ui, rect);
		} else if self.sweep.is_some() {
			self.sweep(cx, ui, rect, part);
		} else if !busy && cx.popup.is_none() {
			if resp.drag_started_by(PointerButton::Primary) && !cx.muted {
				let o = ui.input(|i| i.pointer.press_origin()).unwrap_or(at);
				let some = self.sheet().is_some_and(|s| s.chosen > 0);
				match self.tool {
					Kind::Cursor => {}
					Kind::Select if self.sheet().is_none() => {}
					Kind::Select => {
						// taking hold of a point or an edge moves it, on open ground a box begins
						let near = !m.any() && matches!(part, Part::Vert | Part::Edge) && self.under(o, part).is_some();
						if near && !self.on_selected(o, part) {
							self.click(cx, o, Modifiers::NONE, part);
							self.update(cx);
						}
						if near || !m.any() && self.on_selected(o, part) {
							self.begin(cx, ui, Kind::Move, "uv.transform", true);
						} else {
							self.sweep = Some(Sweep::Box(Some(o)));
						}
					}
					k if some => self.begin(cx, ui, k, "uv.transform", true),
					_ => {}
				}
			}
			if self.tool == Kind::Cursor && (resp.dragged_by(PointerButton::Primary) || resp.clicked()) || m.shift && (resp.secondary_clicked() || resp.dragged_by(PointerButton::Secondary)) {
				let mut c = self.of(at);
				if flag(cx, "uv_snap") != m.command {
					let n = self.pixels(cx);
					c = (c * n).round() / n;
				}
				put(cx, "uv_cursor", Value::Vec2(c));
			} else if resp.drag_started_by(PointerButton::Secondary) && m.command {
				self.sweep = Some(Sweep::Lasso(vec![at]));
			} else if resp.clicked() && !cx.muted && self.sheet().is_some() {
				self.click(cx, at, m, part);
			} else if resp.secondary_clicked() && !cx.muted && self.sheet().is_some() {
				self.popup(cx, ui, "Context", at);
			}
			if rect.contains(at) && ui.rect_contains_pointer(rect) {
				self.keys(cx, ui, at, part);
			}
		}
		// ---- the picture
		self.update(cx);
		self.backdrop(cx, ui, rect);
		if let Err(e) = self.draw(cx, ui, rect, part) {
			cx.fail(format!("{e:#}"));
		}
		let p = ui.painter_at(rect);
		if self.sheet().is_some() {
			let c = self.to(uv::edit::cursor(&cx.s));
			p.circle_stroke(c, 7.0, Stroke::new(1.5, Color32::from_rgb(230, 70, 70)));
			for d in [V2::X, V2::Y] {
				[-1.0, 1.0].iter().for_each(|s| { p.line_segment([c + d * *s * 4.0, c + d * *s * 11.0], Stroke::new(1.0, Color32::WHITE)); });
			}
		}
		p.extend(std::mem::take(&mut self.over));
		if self.sheets.is_empty() {
			let t = if cx.s.mode == Mode::Edit && cx.s.active_mesh().is_ok() { tr("Select faces in the 3D view, or let both select together") } else { tr("Select a mesh; Tab edits it") };
			p.text(rect.center_bottom() - V2::new(0.0, 20.0), Align2::CENTER_BOTTOM, t, FontId::proportional(12.5), theme::DIM);
		}
		if let Some(s) = self.sheets.first() {
			let name = cx.s.doc.objects.get(s.object).map_or("", |o| &o.name);
			let t = if s.edit { format!("{name}   {}   {} / {}", s.w.name, s.chosen, s.points) } else { format!("{name}   {}", s.w.name) };
			p.text(Pos2::new(rect.left() + 48.0, rect.top() + 8.0), Align2::LEFT_TOP, t, FontId::proportional(11.5), theme::DIM);
		}
		self.shelf(ui, rect);
		if self.side {
			self.sidebar(cx, ui, rect);
		}
		if cx.last.as_ref().is_some_and(|l| l.id.starts_with("uv.")) && self.grab.is_none() {
			menus::adjust(cx, ui, rect);
		}
		cx.sheet = Some((me, self.at));
	}
	fn save(&self) -> Json {
		json!({ "back": self.back, "tiles": self.tiles, "side": self.side, "stretch": match self.stretch { Stretch::Off => 0, Stretch::Angle => 1, Stretch::Area => 2 } })
	}
	fn load(&mut self, j: &Json) {
		self.back = j["back"].as_str().unwrap_or("").into();
		self.tiles = serde_json::from_value(j["tiles"].clone()).unwrap_or([1, 1]);
		self.side = j["side"].as_bool().unwrap_or(false);
		self.stretch = match j["stretch"].as_i64() { Some(1) => Stretch::Angle, Some(2) => Stretch::Area, _ => Stretch::Off };
		self.radius = 28.0;
	}
}
