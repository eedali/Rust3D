//! Keys and pop-up menus of object mode, as hands know them.
use crate::cx::Cx;
use crate::i18n::tr;
use crate::menus::{Entry, Entry::*, register_extra, register_menus};
use crate::pick::Vp;
use crate::theme;
use egui::{Pos2, Ui};
use egui_phosphor::regular as icon;
use r3d_core::*;
use r3d_render::view::View;
use serde_json::json;

type Menus = &'static [(&'static str, &'static [Entry])];
const MENUS: Menus = &[
	("Set Parent To", &[Do("Object", "object.parent", ""), Do("Object (Without Inverse)", "object.parent", r#"{"keep_transform":false}"#), Line]),
	("Clear Parent", &[Do("Clear Parent", "object.parent", r#"{"parent":"-","keep_transform":false}"#), Do("Clear and Keep Transformation", "object.parent", r#"{"parent":"-"}"#)]),
	("Apply", &[
		Do("Location", "object.apply_transform", r#"{"location":true}"#), Do("Rotation", "object.apply_transform", r#"{"rotation":true}"#), Do("Scale", "object.apply_transform", r#"{"scale":true}"#),
		Do("All Transforms", "object.apply_transform", r#"{"location":true,"rotation":true,"scale":true}"#), Do("Rotation & Scale", "object.apply_transform", r#"{"rotation":true,"scale":true}"#), Line,
		Do("Visual Transform", "object.apply_visual", ""), Do("Visual Geometry to Mesh", "object.convert", r#"{"target":"mesh"}"#),
	]),
	("Select Grouped", &[
		Do("Children", "object.select_grouped", r#"{"by":"children_recursive"}"#), Do("Immediate Children", "object.select_grouped", r#"{"by":"children"}"#), Do("Parent", "object.select_grouped", r#"{"by":"parent"}"#), Do("Siblings", "object.select_grouped", r#"{"by":"siblings"}"#),
		Do("Type", "object.select_grouped", r#"{"by":"type"}"#), Do("Collection", "object.select_grouped", r#"{"by":"collection"}"#), Do("Pass Index", "object.select_grouped", r#"{"by":"pass"}"#), Do("Color", "object.select_grouped", r#"{"by":"color"}"#), Do("Moved by This Armature", "object.select_grouped", r#"{"by":"armature"}"#),
	]),
	("Select Linked", &[
		Do("Object Data", "object.select_linked", r#"{"by":"data"}"#), Do("Material", "object.select_linked", r#"{"by":"material"}"#), Do("Modifiers", "object.select_linked", r#"{"by":"modifiers"}"#), Do("Action", "object.select_linked", r#"{"by":"action"}"#), Do("Instanced Collection", "object.select_linked", r#"{"by":"instance"}"#),
	]),
	("Transfer Data", &[
		Do("Link Object Data", "object.link_data", r#"{"what":"data"}"#), Do("Link Materials", "object.link_data", r#"{"what":"materials"}"#), Do("Link Animation Data", "object.link_data", r#"{"what":"animation"}"#), Do("Link Collections", "object.link_data", r#"{"what":"collections"}"#), Do("Link Instance Collection", "object.link_data", r#"{"what":"instance"}"#), Line,
		Do("Copy Modifiers", "object.link_data", r#"{"what":"modifiers"}"#), Do("Copy Constraints", "object.link_data", r#"{"what":"constraints"}"#), Do("Copy Physics", "object.link_data", r#"{"what":"physics"}"#), Line,
		Do("Transfer Weights", "weights.transfer", ""), Do("Transfer Shape Keys", "shape_key.transfer", ""), Do("Copy Modifiers of the Active", "modifier.copy_to", ""),
	]),
	("Make Single User", &[
		Do("Object & Data", "object.single_user", ""), Do("Object & Data & Materials", "object.single_user", r#"{"materials":true}"#), Do("Materials", "object.single_user", r#"{"data":false,"materials":true}"#), Do("Object Animation", "object.single_user", r#"{"data":false,"animation":true}"#),
	]),
	("Mirror", &[
		Do("X Global", "object.mirror", r#"{"axis":"x"}"#), Do("Y Global", "object.mirror", r#"{"axis":"y"}"#), Do("Z Global", "object.mirror", r#"{"axis":"z"}"#), Line,
		Do("X Local", "object.mirror", r#"{"axis":"x","local":true}"#), Do("Y Local", "object.mirror", r#"{"axis":"y","local":true}"#), Do("Z Local", "object.mirror", r#"{"axis":"z","local":true}"#),
	]),
	("Insert Keyframe", &[
		Do("Location", "anim.insert_key", r#"{"set":"location"}"#), Do("Rotation", "anim.insert_key", r#"{"set":"rotation"}"#), Do("Scale", "anim.insert_key", r#"{"set":"scale"}"#), Line,
		Do("Location & Rotation", "anim.insert_key", r#"{"set":"loc_rot"}"#), Do("Location, Rotation & Scale", "anim.insert_key", r#"{"set":"loc_rot_scale"}"#), Do("Location & Scale", "anim.insert_key", r#"{"set":"loc_scale"}"#), Do("Rotation & Scale", "anim.insert_key", r#"{"set":"rot_scale"}"#), Line,
		Do("Visual Location, Rotation & Scale", "anim.insert_key", r#"{"set":"visual_loc_rot_scale"}"#),
	]),
	("Select", &[
		Key("All", "A"), Key("None", "Alt+A"), Key("Invert", "Ctrl+I"), Line,
		Key("Box Select", "B"), Key("Circle Select", "C"), Line,
		Sub("Select/All by Type"), Sub("Select Grouped"), Sub("Select Linked"), Line,
		Key("Parent", "["), Key("Children", "]"), Key("With Parent", "Shift+["), Key("With Children", "Shift+]"),
	]),
	("Select/All by Type", &[
		Do("Mesh", "object.select", r#"{"kind":"mesh"}"#), Do("Curve", "object.select", r#"{"kind":"curve"}"#), Do("Text", "object.select", r#"{"kind":"text"}"#), Do("Drawing", "object.select", r#"{"kind":"drawing"}"#), Do("Armature", "object.select", r#"{"kind":"armature"}"#),
		Do("Lattice", "object.select", r#"{"kind":"lattice"}"#), Do("Empty", "object.select", r#"{"kind":"empty"}"#), Do("Light", "object.select", r#"{"kind":"light"}"#), Do("Camera", "object.select", r#"{"kind":"camera"}"#),
	]),
	("Object", &[
		Sub("Object/Transform"), Sub("Object/Set Origin"), Sub("Mirror"), Sub("Object/Clear"), Sub("Apply"), Line,
		Do("", "object.duplicate", ""), Key("Duplicate Linked", "Alt+D"), Do("", "object.join", ""), Do("", "object.separate", ""), Line,
		Do("", "object.copy", ""), Do("", "object.paste", ""), Line,
		Sub("Object/Parent"), Sub("Object/Collection"), Sub("Object/Constraints"), Sub("Object/Modifiers"), Sub("Object/Physics"), Sub("Object/Shape Keys"), Line,
		Sub("Transfer Data"), Sub("Make Single User"), Line,
		Do("", "object.shade_smooth", ""), Do("", "object.shade_auto", ""), Do("", "object.shade_flat", ""), Line,
		Sub("Object/Convert"), Sub("Object/Mesh"), Sub("Object/Game"), Line,
		Sub("Object/Show"), Do("", "object.delete", ""), Rest("Object"),
	]),
	("Object/Transform", &[Key("Move", "G"), Key("Rotate", "R"), Key("Scale", "S"), Line, Do("", "object.align", ""), Do("", "object.distribute", ""), Do("By Numbers", "object.transform", "")]),
	("Object/Set Origin", &[
		Do("Geometry to Origin", "object.origin_set", r#"{"type":"geometry_to_origin"}"#), Do("Origin to Geometry", "object.origin_set", r#"{"type":"origin_to_geometry"}"#), Do("Origin to 3D Cursor", "object.origin_set", r#"{"type":"origin_to_cursor"}"#),
		Do("Origin to Center of Mass (Surface)", "object.origin_set", r#"{"type":"origin_to_mass_surface"}"#), Do("Origin to Center of Mass (Volume)", "object.origin_set", r#"{"type":"origin_to_mass_volume"}"#), Do("Origin to Bottom", "object.origin_set", r#"{"type":"origin_to_bottom"}"#),
	]),
	("Object/Clear", &[Do("Location", "object.clear_transform", r#"{"location":true}"#), Do("Rotation", "object.clear_transform", r#"{"rotation":true}"#), Do("Scale", "object.clear_transform", r#"{"scale":true}"#), Line, Do("All Transforms", "object.clear_transform", "")]),
	("Object/Parent", &[Sub("Set Parent To"), Sub("Clear Parent"), Rest("Object/Parent")]),
	("Object/Collection", &[Sub("Move to Collection"), Sub("Link to Collection"), Rest("Object/Collection")]),
	("Object/Convert", &[Do("Mesh", "object.convert", r#"{"target":"mesh"}"#), Do("Curve", "object.convert", r#"{"target":"curve"}"#), Rest("Object/Convert")]),
	("Object/Mesh", &[Do("", "object.boolean", ""), Do("", "object.remesh", ""), Do("", "object.decimate", ""), Line, Do("", "object.measure", ""), Do("", "curve.measure", "")]),
	("Object/Show", &[Do("", "object.hide", ""), Key("Hide Unselected", "Shift+H"), Do("", "object.show", ""), Line, Key("Local View", "Numpad/"), Rest("Object/Show")]),
	("Move to Collection", &[]),
	("Link to Collection", &[]),
];

/// What the active object is decides how else the others can hang on it.
fn parents(cx: &mut Cx, ui: &mut Ui) {
	let Some(o) = cx.active().and_then(|a| cx.s.doc.objects.get(a)) else { return };
	let l: &[(&str, &str, &str)] = match o.data.map(|d| d.kind) {
		Some(DataKind::Armature) => &[
			("With Automatic Weights", "armature.bind", r#"{"method":"heat"}"#),
			("With Envelope Weights", "armature.bind", r#"{"method":"envelope"}"#),
			("With Empty Groups", "armature.bind", r#"{"method":"empty"}"#),
			("Armature Deform", "armature.bind", r#"{"method":"keep"}"#),
			("Bone", "object.parent_to_bone", ""),
		],
		Some(DataKind::Curve) => &[("Follow Path", "object.follow_path", "")],
		_ => return,
	};
	for (t, id, p) in l {
		if ui.button(tr(t)).clicked() {
			ui.close();
			cx.run(id, serde_json::from_str(if p.is_empty() { "{}" } else { p }).unwrap());
		}
	}
}
fn collections(cx: &mut Cx, ui: &mut Ui, link: bool) {
	let mut l: Vec<(String, usize)> = Vec::new();
	fn go(d: &Document, c: Id<Collection>, depth: usize, l: &mut Vec<(String, usize)>) {
		let Some(x) = d.collections.get(c).filter(|_| depth < 32) else { return };
		l.push((x.name.clone(), depth));
		x.children.iter().for_each(|k| go(d, *k, depth + 1, l));
	}
	go(&cx.s.doc, cx.s.doc.active_scene().collection, 0, &mut l);
	for (n, depth) in l {
		if ui.button(format!("{}{}  {n}", "    ".repeat(depth), icon::FOLDER)).clicked() {
			ui.close();
			cx.run("collection.move_to", json!({ "collection": n, "link": link }));
		}
	}
	ui.separator();
	if ui.button(format!("{}  {}", icon::PLUS, tr("New Collection"))).clicked() {
		ui.close();
		let before = cx.s.snapshot();
		let steps = cx.s.history().0.len();
		if let Some(r) = cx.run("collection.new", json!({}))
			&& cx.run("collection.move_to", json!({ "collection": r["name"], "link": link })).is_some()
		{
			cx.s.merge(steps, tr("Move to Collection"), before);
		}
	}
}

fn keys(cx: &mut Cx, _: &Ui, _: &Vp, _: Option<&View>, at: Pos2) {
	if cx.press("Numpad/") {
		local_view(cx);
	}
	if cx.press("Shift+R") && !matches!(cx.s.mode, Mode::Sculpt | Mode::WeightPaint | Mode::VertexPaint | Mode::TexturePaint) {
		match cx.last.as_ref().filter(|l| !l.id.contains(".select")).map(|l| (l.id, l.params.clone())).or(cx.repeat.clone()) {
			Some((id, p)) => {
				cx.run(id, p);
			}
			None => cx.say(tr("There is nothing to repeat")),
		}
	}
	if cx.s.mode != Mode::Object || super::view3d::context(cx) == "draw" {
		return;
	}
	for (k, m) in [
		("Ctrl+P", "Set Parent To"),
		("Alt+P", "Clear Parent"),
		("Ctrl+A", "Apply"),
		("Shift+G", "Select Grouped"),
		("Shift+L", "Select Linked"),
		("Ctrl+L", "Transfer Data"),
		("U", "Make Single User"),
		("Ctrl+M", "Mirror"),
		("K", "Insert Keyframe"),
		("M", "Move to Collection"),
		("Shift+M", "Link to Collection"),
	] {
		if cx.press(k) {
			cx.popup = Some((m.into(), at));
		}
	}
	if cx.press("Alt+D") {
		cx.invoke_with("object.duplicate", json!({ "linked": true }));
	}
	if cx.press("Shift+H") {
		cx.run("object.hide", json!({ "unselected": true }));
	}
	for i in 0..=5u32 {
		if cx.press(&format!("Ctrl+{i}")) {
			cx.run("object.subdivision_set", json!({ "level": i }));
		}
	}
	for (k, c, e) in [("[", false, false), ("]", true, false), ("Shift+[", false, true), ("Shift+]", true, true)] {
		if cx.press(k) {
			cx.run("object.select_hierarchy", json!({ "children": c, "extend": e }));
		}
	}
}
/// Only what is selected, until the key is pressed again.
pub fn local_view(cx: &mut Cx) {
	if cx.local.is_some() {
		cx.set_local(None);
		return;
	}
	let l = cx.s.doc.selected();
	if l.is_empty() {
		return cx.say(tr("Select the objects to look at first"));
	}
	cx.set_local(Some(l));
	cx.send = Some("Numpad.");
}
/// Says so while only a part of the scene is shown.
fn note(cx: &mut Cx, ui: &mut Ui, _: &egui::Response, vp: &Vp, _: &r3d_eval::EvalScene) {
	if cx.local.is_some() {
		let at = egui::pos2(vp.rect.center().x, vp.rect.top() + 34.0);
		ui.painter().text(at, egui::Align2::CENTER_CENTER, format!("{}  (Numpad /)", tr("Local View")), egui::FontId::proportional(13.0), theme::ACTIVE);
	}
}

pub fn register() {
	register_menus("object", MENUS);
	register_extra("Set Parent To", parents);
	register_extra("Move to Collection", |cx, ui| collections(cx, ui, false));
	register_extra("Link to Collection", |cx, ui| collections(cx, ui, true));
	super::view3d::register_keys(keys);
	super::view3d::register_front(note);
}
