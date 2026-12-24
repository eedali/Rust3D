//! What painting weights has of its own beside the brush: vertex groups, bones that are clicked, the colours of weights.
use super::bones;
use super::brush::{self, Kit};
use super::view3d;
use crate::cx::Cx;
use crate::i18n::tr;
use crate::pick::Vp;
use crate::props;
use crate::theme;
use egui::{Color32, Pos2, RichText, Stroke as Line, Ui, Vec2 as V2};
use egui_phosphor::regular as icon;
use r3d_core::{Id, Mesh, Mode, Object};
use r3d_paint::live::Under;
use r3d_render::view::warmth;
use serde_json::{Map, Value as Json, json};

pub fn register() {
	view3d::register_panel(Some(Mode::WeightPaint), "Vertex Groups", |cx, ui| super::rig_panels::groups(cx, ui, cx.active()));
	view3d::register_panel(Some(Mode::WeightPaint), "Weights", settings);
}

fn painted(cx: &Cx) -> Option<(Id<Object>, &Mesh)> {
	let o = cx.active().filter(|_| cx.s.mode == Mode::WeightPaint)?;
	Some((o, cx.s.doc.meshes.get(cx.s.doc.objects.get(o)?.data_id()?)?))
}
/// Object and attribute the view shows as heat.
pub fn heat(cx: &Cx) -> Option<(Id<Object>, String)> {
	let (o, m) = painted(cx)?;
	Some((o, format!("group:{}", m.active_group)))
}
/// The last touch to the parameters of a stroke: without any group, one is made.
pub fn finish(cx: &Cx, mut p: Map<String, Json>) -> Map<String, Json> {
	if painted(cx).is_some_and(|(_, m)| m.group_names().is_empty()) && bones::mover(cx).is_none() {
		p.insert("group".into(), json!("Group"));
	}
	p
}
pub fn keys(cx: &mut Cx, hit: Option<Under>) {
	if cx.press("Shift+X") && let Some(u) = hit {
		sample(cx, u);
	}
	cx.hint = tr("Left: paint, Shift: blur, Ctrl: take away, F: size, Shift+F: strength, Ctrl+F: weight, Shift+X: pick a weight, Alt+click: group of a bone").into();
}
/// Take over the weight under the pointer.
fn sample(cx: &mut Cx, u: Under) {
	let Some((o, _)) = painted(cx) else { return };
	let s = cx.scene();
	let Some(x) = s.instances.iter().find(|i| i.object == o) else { return };
	let m = &x.mesh.whole();
	let near = m.face_verts(u.face as usize).iter().copied().min_by(|a, b| m.positions[*a as usize].distance_squared(u.p).total_cmp(&m.positions[*b as usize].distance_squared(u.p)));
	if let Some(w) = near.and_then(|i| m.group(&m.active_group)?.get(i as usize).copied()) {
		brush::put(cx, Kit::Weight, "weight", json!(w));
		cx.say(format!("{} {}", tr("Weight"), props::number(w as f64)));
	}
}
/// The group of the bone that was clicked.
pub fn bone(cx: &mut Cx, vp: &Vp, at: Pos2) {
	let s = cx.scene();
	let Some(k) = bones::mover(cx).and_then(|a| bones::Shown::new(cx, &s, a)) else { return };
	let Some(i) = bones::hit(&k, vp, at, 9.0) else { return };
	let n = k.rig.names[i].clone();
	let has = painted(cx).is_some_and(|(_, m)| m.group(&n).is_some());
	cx.run(if has { "weights.set_active" } else { "weights.add_group" }, json!({ "group": n }));
}
pub fn tone(w: f32) -> Color32 {
	let c = (warmth(w) * 255.0).to_array();
	Color32::from_rgb(c[0] as u8, c[1] as u8, c[2] as u8)
}
/// The group and the weight in the bar at the bottom of the view.
pub fn bar(cx: &mut Cx, ui: &mut Ui) {
	let (names, active) = painted(cx).map(|(_, m)| (m.group_names(), m.active_group.clone())).unwrap_or_default();
	let mut w = brush::value(cx, Kit::Weight, "weight").as_f64().unwrap_or(1.0);
	let (r, _) = ui.allocate_exact_size(V2::new(14.0, 19.0), egui::Sense::hover());
	ui.painter().circle(r.center(), 6.0, tone(w as f32), Line::new(1.0, Color32::BLACK));
	if names.is_empty() {
		ui.label(RichText::new(tr("No vertex groups yet: painting makes one")).color(theme::DIM));
	} else {
		let l: Vec<(String, String)> = names.iter().map(|n| (n.clone(), n.clone())).collect();
		if let (_, Some(g)) = props::choice(ui, "group", &active, &l, 116.0) {
			cx.run("weights.set_active", json!({ "group": g }));
		}
	}
	if brush::number(ui, &mut w, tr("Weight"), 1.0, 104.0) {
		brush::put(cx, Kit::Weight, "weight", json!(w));
	}
}
fn settings(cx: &mut Cx, ui: &mut Ui) {
	bones::extra_bool(cx, ui, "auto_normalize", "Auto Normalize", false);
	ui.horizontal_wrapped(|ui| {
		for (id, i, t) in [("weights.smooth", icon::WAVES, "Smooth"), ("weights.normalize_all", icon::EQUALS, "Normalize All"), ("weights.mirror", icon::FLIP_HORIZONTAL, "Mirror")] {
			if ui.button(format!("{i}  {}", tr(t))).clicked() {
				cx.run(id, json!({}));
			}
		}
	});
}
