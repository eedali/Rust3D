//! What a view shows on top of the mesh that is being edited: marks of edges, normals, lengths, angles and areas.
use super::measure::{area, length};
use super::view3d;
use crate::cx::Cx;
use crate::i18n::tr;
use crate::pick::{self, Vp};
use crate::props::{Num, labelled};
use egui::{Align2, Color32, FontId, Pos2, Ui, Vec2 as V2};
use glam::{Mat3, Mat4, Vec3};
use r3d_core::{Mesh, attr};
use r3d_eval::EvalScene;
use r3d_render::view::{Overlay, Segment, rgba};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// Kept with every view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Show {
	pub seams: bool,
	pub sharp: bool,
	pub creases: bool,
	pub bevels: bool,
	pub vert_normals: bool,
	pub split_normals: bool,
	pub face_normals: bool,
	/// length in world units
	pub normal_size: f32,
	pub edge_length: bool,
	pub edge_angle: bool,
	pub face_area: bool,
	pub face_angle: bool,
	pub indices: bool,
	/// the edited mesh tinted, in front of what it lies on
	pub retopology: bool,
	pub retopology_offset: f32,
	/// 0 = none, 1 = of the selected points, 2 = all
	pub handles: u8,
	pub curve_normals: bool,
	pub curve_normal_size: f32,
}
impl Default for Show {
	fn default() -> Self {
		Show {
			seams: true,
			sharp: true,
			creases: true,
			bevels: true,
			vert_normals: false,
			split_normals: false,
			face_normals: false,
			normal_size: 0.1,
			edge_length: false,
			edge_angle: false,
			face_area: false,
			face_angle: false,
			indices: false,
			retopology: false,
			retopology_offset: 0.02,
			handles: 1,
			curve_normals: false,
			curve_normal_size: 0.1,
		}
	}
}
impl Show {
	/// Flags for the drawing of the edited mesh.
	pub fn bits(&self) -> u32 {
		(self.retopology as u32) << 3 | (!self.seams as u32) << 4 | (!self.sharp as u32) << 5 | (!self.creases as u32) << 6 | (!self.bevels as u32) << 7
	}
}
pub fn register() {
	view3d::register_marks(normals);
	view3d::register_front(sizes);
}
/// The mesh being edited and where it stands.
pub fn edited<'a>(cx: &'a Cx, s: &EvalScene) -> Option<(&'a Mesh, Mat4)> {
	(view3d::context(cx) == "edit").then(|| cx.s.active_mesh().ok()).flatten().and_then(|(o, m)| Some((cx.s.doc.meshes.get(m)?, s.world.matrix(o))))
}

type Kept = (Vec<usize>, Vec<Segment>);
static LINES: parking_lot::Mutex<Option<Kept>> = parking_lot::Mutex::new(None);
fn normals(cx: &Cx, s: &EvalScene, _: &Vp, o: &mut Overlay) {
	let k = &cx.show;
	if !(k.vert_normals || k.split_normals || k.face_normals) {
		return;
	}
	let Some((m, w)) = edited(cx, s) else { return };
	let mut key: Vec<usize> = vec![m.positions.key(), m.corner_verts.key(), k.normal_size.to_bits() as usize, k.vert_normals as usize | (k.split_normals as usize) << 1 | (k.face_normals as usize) << 2];
	key.extend(m.attrs.values().map(|a| a.data.key()));
	key.extend(w.to_cols_array().iter().map(|x| x.to_bits() as usize));
	let mut g = LINES.lock();
	if g.as_ref().is_none_or(|g| g.0 != key) {
		let nm = Mat3::from_mat4(w).inverse().transpose();
		let line = |p: Vec3, n: Vec3, c: u32| {
			let a = w.transform_point3(p);
			Segment { a: a.to_array(), color: c, b: (a + (nm * n).normalize_or_zero() * k.normal_size).to_array(), width: 1.2 }
		};
		let mut l: Vec<Segment> = Vec::new();
		let away = |n: &str, i: usize| pick::on(m.bools(n), i);
		if k.vert_normals {
			let n = r3d_geom::normals::vertex_normals(m);
			l.par_extend((0..m.verts()).into_par_iter().filter(|v| !away(attr::HIDE_VERT, *v)).map(|v| line(m.positions[v], n[v], rgba(70, 120, 235, 255))));
		}
		let faces = |f: &usize| !away(attr::HIDE_FACE, *f);
		if k.split_normals {
			let n = r3d_geom::normals::corner_normals(m).unwrap_or_else(|| { let v = r3d_geom::normals::vertex_normals(m); m.corner_verts.iter().map(|c| v[*c as usize]).collect() });
			l.par_extend((0..m.faces()).into_par_iter().filter(faces).flat_map_iter(|f| m.face_range(f).map(move |c| (f, c))).map(|(_, c)| line(m.positions[m.corner_verts[c] as usize], n[c], rgba(225, 80, 225, 255))));
		}
		if k.face_normals {
			l.par_extend((0..m.faces()).into_par_iter().filter(faces).map(|f| line(middle(m, m.face_verts(f)), m.face_normal(f), rgba(70, 215, 225, 255))));
		}
		*g = Some((key, l));
	}
	o.lines.extend_from_slice(&g.as_ref().unwrap().1);
}
fn middle(m: &Mesh, v: &[u32]) -> Vec3 {
	v.iter().map(|v| m.positions[*v as usize]).sum::<Vec3>() / v.len().max(1) as f32
}

/// Text on a dark plate, so that it can be read on anything.
pub fn write(p: &egui::Painter, q: Pos2, t: &str, size: f32, c: Color32) {
	let g = p.layout_no_wrap(t.to_string(), FontId::proportional(size), c);
	let r = Align2::CENTER_CENTER.anchor_size(q, g.size());
	p.rect_filled(r.expand2(V2::new(3.0, 0.0)), 3.0, Color32::from_black_alpha(165));
	p.galley(r.min, g, c);
}
/// No view needs more texts than this; beyond it nobody could read them.
const MOST: usize = 1500;
fn sizes(cx: &mut Cx, ui: &mut Ui, _: &egui::Response, vp: &Vp, s: &EvalScene) {
	let k = cx.show.clone();
	if !(k.edge_length || k.edge_angle || k.face_area || k.face_angle || k.indices) {
		return;
	}
	let Some((m, w)) = edited(cx, s) else { return };
	let p = ui.painter_at(vp.rect);
	let q: Vec<Vec3> = m.positions.iter().map(|p| w.transform_point3(*p)).collect();
	let on = |n: &str, i: usize| pick::on(m.bools(n), i);
	let mut left = MOST;
	let mut put = |at: Vec3, t: String, up: f32, c: Color32| {
		if let Some(q) = vp.at(at).filter(|q| vp.rect.contains(*q) && left > 0) {
			left -= 1;
			write(&p, q - V2::new(0.0, up), &t, 11.0, c);
		}
	};
	let picked: Vec<usize> = (0..m.edges.len()).filter(|e| on(attr::SEL_EDGE, *e)).take(MOST).collect();
	if k.edge_length {
		for e in &picked {
			let [a, b] = m.edges[*e].map(|v| q[v as usize]);
			put((a + b) * 0.5, length(cx, a.distance(b) as f64), 0.0, Color32::from_rgb(255, 190, 130));
		}
	}
	if k.edge_angle && !picked.is_empty() {
		let mut sides: rustc_hash::FxHashMap<u32, Vec<u32>> = picked.iter().map(|e| (*e as u32, Vec::new())).collect();
		for f in 0..m.faces() {
			for c in m.face_range(f) {
				if let Some(l) = sides.get_mut(&m.corner_edges[c]) {
					l.push(f as u32);
				}
			}
		}
		for e in &picked {
			if let [a, b] = sides[&(*e as u32)][..] {
				let n = |f: u32| r3d_core::newell(m.face_verts(f as usize).iter().map(|v| q[*v as usize])).normalize_or_zero();
				let [x, y] = m.edges[*e].map(|v| q[v as usize]);
				put((x + y) * 0.5, format!("{:.1}°", n(a).angle_between(n(b)).to_degrees()), if k.edge_length { 13.0 } else { 0.0 }, Color32::from_rgb(190, 235, 130));
			}
		}
	}
	let faces: Vec<usize> = (0..m.faces()).filter(|f| on(attr::SEL_FACE, *f)).take(MOST).collect();
	for f in &faces {
		let v = m.face_verts(*f);
		let c = middle(m, v);
		if k.face_area {
			let a = r3d_core::newell(v.iter().map(|v| q[*v as usize])).length() * 0.5;
			put(w.transform_point3(c), area(cx, a as f64), 0.0, Color32::from_rgb(130, 220, 255));
		}
		if k.face_angle {
			let n = v.len();
			for i in 0..n {
				let [a, b, d] = [v[(i + n - 1) % n], v[i], v[(i + 1) % n]].map(|v| q[v as usize]);
				let t = (a - b).angle_between(d - b).to_degrees();
				put(b.lerp(w.transform_point3(c), 0.18), format!("{t:.1}°"), 0.0, Color32::from_rgb(235, 235, 150));
			}
		}
	}
	if k.indices {
		let t = &cx.s.doc.active_scene().tools;
		if t.select_vert {
			(0..m.verts()).filter(|v| on(attr::SEL_VERT, *v)).take(MOST).for_each(|v| put(q[v], v.to_string(), 9.0, Color32::WHITE));
		}
		if t.select_edge {
			picked.iter().for_each(|e| { let [a, b] = m.edges[*e].map(|v| q[v as usize]); put((a + b) * 0.5, e.to_string(), 9.0, Color32::WHITE) });
		}
		if t.select_face {
			faces.iter().for_each(|f| put(w.transform_point3(middle(m, m.face_verts(*f))), f.to_string(), 9.0, Color32::WHITE));
		}
	}
}

/// The part of the overlay menu that belongs to edit mode.
pub fn menu(cx: &Cx, ui: &mut Ui, k: &mut Show) {
	let num = |ui: &mut Ui, t: &str, v: &mut f32, max: f64| {
		let mut x = *v as f64;
		if labelled(ui, tr(t), |ui, w| Num { min: Some(0.0), max: Some(max), ..Default::default() }.show(ui, &mut x, w)).0.changed() {
			*v = x as f32;
		}
	};
	match view3d::context(cx) {
		"edit" => {
			ui.separator();
			ui.label(egui::RichText::new(tr("Mesh Edit Mode")).color(crate::theme::DIM));
			ui.horizontal(|ui| {
				crate::widgets::check(ui, &mut k.seams, tr("Seams"));
				crate::widgets::check(ui, &mut k.sharp, tr("Sharp"));
			});
			ui.horizontal(|ui| {
				crate::widgets::check(ui, &mut k.creases, tr("Creases"));
				crate::widgets::check(ui, &mut k.bevels, tr("Bevel Weights"));
			});
			ui.label(egui::RichText::new(tr("Normals")).color(crate::theme::DIM));
			ui.horizontal(|ui| {
				crate::widgets::check(ui, &mut k.vert_normals, tr("Vertices"));
				crate::widgets::check(ui, &mut k.split_normals, tr("Corners"));
				crate::widgets::check(ui, &mut k.face_normals, tr("Faces"));
			});
			num(ui, "Length", &mut k.normal_size, 10.0);
			ui.label(egui::RichText::new(tr("Measurements")).color(crate::theme::DIM));
			ui.horizontal(|ui| {
				crate::widgets::check(ui, &mut k.edge_length, tr("Edge Length"));
				crate::widgets::check(ui, &mut k.edge_angle, tr("Edge Angle"));
			});
			ui.horizontal(|ui| {
				crate::widgets::check(ui, &mut k.face_area, tr("Face Area"));
				crate::widgets::check(ui, &mut k.face_angle, tr("Face Angle"));
			});
			crate::widgets::check(ui, &mut k.indices, tr("Indices"));
			crate::widgets::check(ui, &mut k.retopology, tr("Retopology")).on_hover_text(tr("Tint the edited mesh and show it in front of what it lies on"));
			if k.retopology {
				num(ui, "Offset", &mut k.retopology_offset, 1.0);
			}
		}
		"curve" => {
			ui.separator();
			ui.label(egui::RichText::new(tr("Curve Edit Mode")).color(crate::theme::DIM));
			ui.horizontal(|ui| {
				ui.label(tr("Handles"));
				for (i, t) in ["None", "Selected", "All"].iter().enumerate() {
					ui.selectable_value(&mut k.handles, i as u8, tr(t));
				}
			});
			crate::widgets::check(ui, &mut k.curve_normals, tr("Normals"));
			if k.curve_normals {
				num(ui, "Length", &mut k.curve_normal_size, 10.0);
			}
		}
		_ => {}
	}
}
