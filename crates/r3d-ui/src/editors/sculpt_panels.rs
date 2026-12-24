//! What sculpting shows beside its brushes: what brushes leave alone, masks and face sets, filters for the whole mesh,
//! dynamic topology, the remesher and the levels of the multires modifier.
use super::brush::{self, Kit, fields};
use super::view3d;
use crate::cx::{Ask, Cx};
use crate::i18n::{tr, trf};
use crate::menus;
use crate::props::{self, Num, labelled};
use crate::theme;
use crate::tool::{Start, What};
use egui::{RichText, Ui};
use egui_phosphor::regular as icon;
use r3d_core::Mode;
use r3d_paint::sculpt::ops::{FILTERS, HIDES, MASK_OPS, SETS_FROM};
use serde_json::{Value as Json, json};

pub fn register() {
	for (t, f) in [("Auto-Masking", auto as fn(&mut Cx, &mut Ui)), ("Mask and Face Sets", sets), ("Mesh Filter", filters), ("Dynamic Topology", dynamic), ("Voxel Remesh", remesh), ("Multiresolution", multires)] {
		view3d::register_folded(Mode::Sculpt, t, f);
	}
	menus::register_extra("Mask", |cx, ui| {
		for (id, t) in MASK_OPS {
			if ui.button(tr(t)).clicked() {
				cx.run("sculpt.mask", json!({ "op": id }));
			}
		}
	});
	menus::register_extra("Face Sets", |cx, ui| {
		for (id, t) in SETS_FROM {
			if ui.button(trf("From {}", &[&tr(t)])).clicked() {
				cx.run("sculpt.face_sets", json!({ "from": id }));
			}
		}
		ui.separator();
		for (id, t) in HIDES.iter().filter(|h| !matches!(h.0, "set" | "others")) {
			let t = if matches!(*id, "nothing" | "invert") { tr(t).to_string() } else { trf("Hide {}", &[&tr(t)]) };
			if ui.button(t).clicked() {
				cx.run("sculpt.hide", json!({ "what": id }));
			}
		}
	});
}
fn dim(ui: &mut Ui, t: &str) {
	ui.add(egui::Label::new(RichText::new(tr(t)).color(theme::DIM).size(11.5)).wrap());
}

fn auto(cx: &mut Cx, ui: &mut Ui) {
	fields(cx, ui, Kit::Sculpt, &["auto_topology", "auto_face_sets", "auto_border", "auto_set_border", "auto_steps", "auto_cavity"]);
}
fn sets(cx: &mut Cx, ui: &mut Ui) {
	let b = &mut cx.prefs.brushes;
	for (t, v) in [("Show Mask", &mut b.mask), ("Show Face Sets", &mut b.sets)] {
		let mut x = *v as f64;
		if labelled(ui, tr(t), |ui, w| Num { min: Some(0.0), max: Some(1.0), ..Default::default() }.show(ui, &mut x, w)).0.changed() {
			*v = x as f32;
		}
	}
	ui.separator();
	ui.spacing_mut().item_spacing.x = 3.0;
	for l in MASK_OPS.chunks(3) {
		ui.columns(3, |c| {
			for (c, (id, t)) in c.iter_mut().zip(l) {
				let t = match *id { "more_contrast" => "Harder", "less_contrast" => "Softer", _ => t };
				if c.add_sized([c.available_width(), 20.0], egui::Button::new(tr(t)).truncate()).clicked() {
					cx.run("sculpt.mask", json!({ "op": id }));
				}
			}
		});
	}
	ui.horizontal_wrapped(|ui| {
		if ui.button(tr("From Cavity")).clicked() {
			cx.run("sculpt.mask_from_cavity", json!({}));
		}
		if ui.button(tr("Extract")).on_hover_text(tr("Make a new object of the masked part or of a face set, with a thickness.")).clicked() {
			cx.ask = Some(Ask { id: "sculpt.extract", params: json!({}) });
		}
	});
	ui.separator();
	let l: Vec<(String, String)> = SETS_FROM.iter().map(|s| (s.0.into(), s.1.into())).collect();
	if let Some(n) = labelled(ui, tr("Sets From"), |ui, w| props::choice(ui, "sets", "", &l, w)).0.1 {
		cx.run("sculpt.face_sets", json!({ "from": n }));
	}
	ui.horizontal_wrapped(|ui| {
		for (t, w) in [("Hide Masked", "masked"), ("Hide Unmasked", "unmasked"), ("Invert Visible", "invert"), ("Show All", "nothing")] {
			if ui.button(tr(t)).clicked() {
				cx.run("sculpt.hide", json!({ "what": w }));
			}
		}
	});
}
fn filters(cx: &mut Cx, ui: &mut Ui) {
	let s = brush::schema(cx, "sculpt.filter");
	let mut m = std::mem::take(&mut cx.prefs.brushes.filter);
	let kind = m.get("kind").and_then(|k| k.as_str()).unwrap_or(FILTERS[0].0).to_string();
	let l: Vec<(String, String)> = FILTERS.iter().map(|s| (s.0.into(), s.1.into())).collect();
	if let Some(n) = labelled(ui, tr("Filter"), |ui, w| props::choice(ui, "kind", &kind, &l, w)).0.1 {
		// for some it is a distance
		let size = cx.s.active_mesh().ok().and_then(|x| cx.s.doc.meshes.get(x.1)?.bounds()).map_or(1.0, |(a, b)| (b - a).length() as f64);
		m.insert("strength".into(), json!(match n.as_str() { "inflate" | "random" => (size * 2.0).round() / 200.0, "scale" => 0.1, _ => 1.0 }));
		m.insert("kind".into(), json!(n));
	}
	props::fields(ui, &s, &mut m, &["strength", "iterations", "auto_border", "auto_set_border", "auto_cavity"]);
	ui.horizontal(|ui| {
		if ui.button(format!("{}  {}", icon::CHECK, tr("Apply"))).clicked() {
			cx.run("sculpt.filter", Json::Object(m.clone()));
		}
		if ui.button(format!("{}  {}", icon::ARROWS_HORIZONTAL, tr("With the Mouse"))).on_hover_text(tr("Move the mouse to choose the strength, click to keep it")).clicked() {
			let mut p = m.clone();
			p.remove("strength");
			cx.start = Some(Start { params: Json::Object(p), ..Start::new(What::Command("sculpt.filter")) });
		}
	});
	cx.prefs.brushes.filter = m;
}
fn dynamic(cx: &mut Cx, ui: &mut Ui) {
	let mut on = cx.prefs.brushes.dynamic;
	if crate::widgets::check(ui, &mut on, tr("Refine under the brush")).changed() {
		brush::toggle_dynamic(cx);
	}
	fields(cx, ui, Kit::Sculpt, &["detail", "refine"]);
	if ui.button(tr("Flood Detail")).on_hover_text(tr("Give all triangles edges of this length")).clicked() {
		let (d, r) = (brush::value(cx, Kit::Sculpt, "detail"), brush::value(cx, Kit::Sculpt, "refine"));
		cx.run("sculpt.detail", if r.is_null() { json!({ "detail": d }) } else { json!({ "detail": d, "refine": r }) });
	}
	dim(ui, "The mesh becomes one of triangles. R: set the length of the edges with the mouse.");
}
fn remesh(cx: &mut Cx, ui: &mut Ui) {
	let s = brush::schema(cx, "sculpt.remesh");
	let mut m = std::mem::take(&mut cx.prefs.brushes.remesh);
	if m.get("voxel").and_then(|v| v.as_f64()).unwrap_or(0.0) <= 0.0
		&& let Some((a, b)) = cx.s.active_mesh().ok().and_then(|x| cx.s.doc.meshes.get(x.1)?.bounds())
	{
		m.insert("voxel".into(), json!(((b - a).length() as f64 * 1e3).round() / 1e5));
	}
	props::fields(ui, &s, &mut m, &["voxel", "project", "adaptivity"]);
	if ui.button(format!("{}  {}", icon::GRID_FOUR, tr("Remesh"))).clicked() {
		cx.run("sculpt.remesh", Json::Object(m.clone()));
	}
	cx.prefs.brushes.remesh = m;
}
fn multires(cx: &mut Cx, ui: &mut Ui) {
	let Some(o) = cx.active() else { return };
	let Some((now, n)) = brush::level(cx, o) else {
		dim(ui, "Sculpt on finer levels and still change the coarse shape");
		if ui.button(format!("{}  {}", icon::STACK_PLUS, tr("Subdivide"))).clicked() {
			cx.run("multires.subdivide", json!({}));
		}
		return;
	};
	let mut x = now as f64;
	if labelled(ui, tr("Sculpt Level"), |ui, w| Num { int: true, min: Some(0.0), max: Some(n as f64), ..Default::default() }.show(ui, &mut x, w)).0.changed() {
		brush::set_level(cx, o, x as i64);
	}
	labelled(ui, tr("Levels"), |ui, _| ui.label(n.to_string()));
	ui.horizontal_wrapped(|ui| {
		for (t, id, p, on) in [
			("Subdivide", "multires.subdivide", json!({}), true),
			("Subdivide Simple", "multires.subdivide", json!({ "mode": "simple" }), true),
			("Delete Higher", "multires.delete", json!({ "which": "higher" }), now < n),
			("Delete Lower", "multires.delete", json!({ "which": "lower" }), now > 0),
			("Apply to Coarse Mesh", "multires.apply_base", json!({}), n > 0),
		] {
			if ui.add_enabled(on, egui::Button::new(tr(t))).clicked() {
				cx.run(id, p);
			}
		}
	});
	dim(ui, "Page Up and Down: other levels, Ctrl+0 to 5: that level");
}
