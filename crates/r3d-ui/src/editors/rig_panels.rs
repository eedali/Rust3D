//! Panels for armatures, bones, shape keys, vertex groups and the actions of an object: in the properties editor and at
//! the side of the 3D view.
use super::{dopesheet, nla, properties, view3d};
use crate::cx::Cx;
use crate::i18n::{tr, trf};
use crate::menus;
use crate::props::{self, Num, labelled, panel, rows};
use crate::theme;
use egui::{Color32, Id as Ui32, RichText, ScrollArea, Sense, Ui, Vec2 as V2};
use egui_phosphor::regular as icon;
use r3d_core::reflect::seg;
use r3d_core::{Armature, DataKind, DataRef, Id, Mesh, Mode, Object, RotationMode, Value};
use serde_json::{Value as Json, json};

pub fn register() {
	properties::register_panel("object", "Animation", |_, o| o.is_some(), animation);
	properties::register_panel("data", "Shape Keys", |cx, o| mesh_of(cx, o).is_some(), shapes);
	properties::register_panel("data", "Vertex Groups", |cx, o| mesh_of(cx, o).is_some(), groups);
	for m in [Mode::Object, Mode::Edit] {
		view3d::register_panel_if(m, "Shape Keys", |cx| mesh_of(cx, cx.active()).is_some_and(|(_, m)| cx.s.doc.meshes.get(m).is_some_and(|m| !m.shape_keys.is_empty())), |cx, ui| shapes(cx, ui, cx.active()));
	}
	for m in [Mode::Edit, Mode::Pose] {
		view3d::register_panel_if(m, "Bone Collections", |cx| armature_of(cx, cx.active()).is_some(), |cx, ui| collections(cx, ui, cx.active()));
	}
}
fn mesh_of(cx: &Cx, o: Option<Id<Object>>) -> Option<(Id<Object>, Id<Mesh>)> {
	Some((o?, cx.s.doc.objects.get(o?)?.data_id::<Mesh>()?))
}
fn armature_of(cx: &Cx, o: Option<Id<Object>>) -> Option<(Id<Object>, Id<Armature>)> {
	Some((o?, cx.s.doc.objects.get(o?)?.data_id::<Armature>()?))
}
fn name_of(cx: &Cx, o: Id<Object>) -> String {
	cx.s.doc.objects.get(o).map(|o| o.name.clone()).unwrap_or_default()
}
/// A name as the pattern that only it fits.
fn exact(n: &str) -> String {
	n.replace('*', "?")
}

/// What a text property can name: bones or vertex groups of the thing next to it.
fn mesh_at<'a>(d: &'a r3d_core::Document, path: &str) -> Option<&'a Mesh> {
	d.meshes.get(d.objects.get(d.resolve(path).ok()?.0.id()?)?.data_id::<Mesh>()?)
}
pub fn names_for(cx: &Cx, path: &str) -> Option<Vec<String>> {
	let (base, last) = path.rsplit_once('/')?;
	let d = &cx.s.doc;
	let parts = |o: Id<Object>| {
		let o = d.objects.get(o)?;
		if let Some(a) = o.data_id::<Armature>() {
			return d.armatures.get(a).map(|a| a.bones.iter().map(|b| b.name.clone()).collect::<Vec<_>>());
		}
		o.data_id::<Mesh>().and_then(|m| d.meshes.get(m)).map(|m| m.group_names())
	};
	let side = |n: &str| d.get_value(&format!("{base}/{n}")).ok()?.as_ref()?.id::<Object>();
	let arm = || d.resolve(path).ok()?.0.id::<Armature>().and_then(|a| d.armatures.get(a));
	let mut l = match last {
		"subtarget" => parts(side("target")?)?,
		"pole_subtarget" => parts(side("pole_target")?)?,
		"space_subtarget" => parts(side("space_object")?)?,
		"parent_bone" => parts(side("parent")?)?,
		"uv_layer" => mesh_at(d, path)?.uv_names(),
		"attribute" => mesh_at(d, path)?.attrs.iter().filter(|(n, a)| a.domain == r3d_core::Domain::Vertex && !n.starts_with('.')).map(|(n, _)| n.clone()).collect(),
		n if n.contains("vertex_group") || matches!(n, "pin_group" | "length_group" | "density_group") => match d.resolve(path).ok()?.0 {
			r if r.kind == DataKind::Object => parts(r.id()?)?,
			r => d.meshes.get(r.id()?)?.group_names(),
		},
		"relative_to" => d.meshes.get(d.resolve(path).ok()?.0.id()?)?.shape_keys.iter().map(|k| k.name.clone()).collect(),
		"parent" | "handle_in" | "handle_out" | "active_bone" => arm()?.bones.iter().map(|b| b.name.clone()).collect(),
		"collection" => arm()?.collections.iter().map(|c| c.name.clone()).collect(),
		_ => return None,
	};
	l.sort_by_key(|n| n.to_lowercase());
	Some(l)
}

// ---- a list with one active entry
/// Rows with a height of their own, scrolled when there are many. `add` draws the right side of a row, from the right.
fn list(ui: &mut Ui, id: &str, names: &[String], active: Option<usize>, mut add: impl FnMut(&mut Ui, usize)) -> Option<usize> {
	const H: f32 = 21.0;
	let mut hit = None;
	egui::Frame::new().fill(theme::INPUT).corner_radius(3).inner_margin(2).show(ui, |ui| {
		ui.set_width(ui.available_width());
		ui.spacing_mut().item_spacing.y = 0.0;
		let high = (names.len().max(3) as f32 * H).min(H * 9.0);
		ScrollArea::vertical().id_salt(id).max_height(high).min_scrolled_height(high).auto_shrink(false).show_rows(ui, H, names.len(), |ui, r| {
			for i in r {
				let (rect, resp) = ui.allocate_exact_size(V2::new(ui.available_width(), H), Sense::click());
				if active == Some(i) {
					ui.painter().rect_filled(rect, theme::ROUND, theme::TINT);
				} else if resp.hovered() {
					ui.painter().rect_filled(rect, theme::ROUND, theme::FIELD);
				}
				if resp.clicked() {
					hit = Some(i);
				}
				let mut u = ui.new_child(egui::UiBuilder::new().id_salt((id, i)).max_rect(rect.shrink2(V2::new(5.0, 1.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
				u.spacing_mut().item_spacing.x = 3.0;
				add(&mut u, i);
				u.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
					ui.add(egui::Label::new(RichText::new(&names[i]).color(if active == Some(i) { Color32::WHITE } else { theme::TEXT })).truncate().selectable(false));
				});
			}
		});
	});
	hit
}
fn mark(ui: &mut Ui, on: bool, yes: &str, no: &str, tip: &str) -> bool {
	ui.add(egui::Button::new(RichText::new(if on { yes } else { no }).color(if on { theme::TEXT } else { theme::DIM })).frame(false).min_size(V2::new(17.0, 17.0))).on_hover_text(tr(tip)).clicked()
}
fn hint(ui: &mut Ui, t: &str) {
	ui.label(RichText::new(tr(t)).color(theme::DIM));
}

// ---- shape keys
fn shapes(cx: &mut Cx, ui: &mut Ui, o: Option<Id<Object>>) {
	let Some((o, id)) = mesh_of(cx, o) else { return };
	let me = name_of(cx, o);
	let path = cx.path(id);
	let m = cx.s.doc.meshes.get(id).unwrap();
	let names: Vec<String> = m.shape_keys.iter().map(|k| k.name.clone()).collect();
	let info: Vec<(f32, bool, f32, f32)> = m.shape_keys.iter().map(|k| (k.value, k.mute, k.slider_min, k.slider_max)).collect();
	let (absolute, active) = (m.shape_absolute, m.active_shape.clone());
	let at = names.iter().position(|n| *n == active);
	let n = names.len();
	// alone: every other key is silent
	let alone = |i: usize| n > 2 && !info[i].1 && info.iter().enumerate().skip(1).all(|(k, x)| k == i || x.1);
	let mut say: Option<(usize, bool)> = None;
	let hit = list(ui, "shapes", &names, at, |ui, i| {
		if i == 0 && !absolute {
			return;
		}
		if mark(ui, !info[i].1, icon::EYE, icon::EYE_CLOSED, "Mute") {
			say = Some((i, false));
		}
		if n > 2 && mark(ui, alone(i), icon::STAR, icon::STAR, "Solo: silence all others") {
			say = Some((i, true));
		}
		if !absolute {
			let p = format!("{path}/shape_keys/{}/value", seg(&names[i]));
			let motion = cx.curve_of(&p);
			let mut v = props::current(cx, &p, motion).and_then(|v| v.as_f64()).unwrap_or(info[i].0 as f64);
			let r = Num { min: Some(info[i].2 as f64), max: Some(info[i].3 as f64), fill: props::tint(motion), ..Default::default() }.show(ui, &mut v, 74.0);
			if r.changed() {
				cx.set(&p, &Value::Float(v));
			}
			props::context(cx, &r, &p, &p);
		}
	});
	if let Some(i) = hit {
		cx.run("shape_key.set_active", json!({ "object": me, "names": [exact(&names[i])] }));
	}
	match say {
		Some((i, false)) => {
			cx.run("shape_key.set", json!({ "object": me, "name": names[i], "mute": !info[i].1 }));
		}
		Some((i, true)) => {
			let on = !alone(i);
			let l = (1..n).filter(|k| info[*k].1 != (on && *k != i)).map(|k| json!({ "id": "shape_key.set", "params": { "object": me, "name": names[k], "mute": on && k != i } })).collect();
			cx.batch(tr("Solo Shape Key"), l);
		}
		None => {}
	}
	ui.horizontal(|ui| {
		ui.spacing_mut().item_spacing.x = 2.0;
		if crate::widgets::icon_button(ui, icon::PLUS, false).on_hover_text(tr("Add Shape Key")).clicked() {
			cx.run("shape_key.add", json!({ "object": me }));
		}
		ui.add_enabled_ui(at.is_some(), |ui| {
			if crate::widgets::icon_button(ui, icon::MINUS, false).on_hover_text(tr("Remove Shape Key")).clicked() {
				cx.run("shape_key.remove", json!({ "object": me }));
			}
			for (i, t, by) in [(icon::CARET_UP, "Move Up", -1), (icon::CARET_DOWN, "Move Down", 1)] {
				if ui.button(i).on_hover_text(tr(t)).clicked() {
					cx.run("shape_key.move", json!({ "object": me, "by": by }));
				}
			}
		});
		crate::widgets::menu(ui, icon::DOTS_THREE, |ui| menus::menu(cx, ui, "Object/Shape Keys"));
	});
	let Some(i) = at else {
		if n == 0 {
			hint(ui, "The first key keeps the shape as it is; the next ones change it");
		}
		return;
	};
	let q = format!("{path}/shape_keys/{}", seg(&names[i]));
	rows(cx, ui, &q, &["name"]);
	if i > 0 && !absolute {
		rows(cx, ui, &q, &["slider_min", "slider_max", "relative_to", "vertex_group"]);
	}
	if absolute {
		rows(cx, ui, &q, &["frame"]);
	}
	rows(cx, ui, &path, &["shape_absolute"]);
}

// ---- vertex groups
pub fn groups(cx: &mut Cx, ui: &mut Ui, o: Option<Id<Object>>) {
	let Some((o, id)) = mesh_of(cx, o) else { return };
	let me = name_of(cx, o);
	let m = cx.s.doc.meshes.get(id).unwrap();
	let names = m.group_names();
	let held: Vec<bool> = {
		let l = match m.props.get("locked_groups") {
			Some(Value::List(l)) => l.clone(),
			_ => Vec::new(),
		};
		names.iter().map(|n| l.iter().any(|x| x.as_str() == Some(n))).collect()
	};
	let at = names.iter().position(|n| *n == m.active_group);
	let mut lock = None;
	let hit = list(ui, "groups", &names, at, |ui, i| {
		if mark(ui, held[i], icon::LOCK_SIMPLE, icon::LOCK_SIMPLE_OPEN, "Locked groups are not changed by any weight tool") {
			lock = Some(i);
		}
	});
	if let Some(i) = hit {
		cx.run("weights.set_active", json!({ "object": me, "group": exact(&names[i]) }));
	}
	if let Some(i) = lock {
		cx.run("weights.lock", json!({ "object": me, "groups": [exact(&names[i])], "mode": "toggle" }));
	}
	ui.horizontal(|ui| {
		ui.spacing_mut().item_spacing.x = 2.0;
		if crate::widgets::icon_button(ui, icon::PLUS, false).on_hover_text(tr("Add Vertex Group")).clicked() {
			cx.run("weights.add_group", json!({ "object": me, "group": "Group" }));
		}
		if ui.add_enabled(at.is_some(), egui::Button::new(icon::MINUS)).on_hover_text(tr("Remove Vertex Group")).clicked() {
			cx.run("weights.remove_group", json!({ "object": me, "groups": at.map(|i| vec![exact(&names[i])]) }));
		}
		crate::widgets::menu(ui, icon::DOTS_THREE, |ui| ScrollArea::vertical().max_height(480.0).show(ui, |ui| menus::menu(cx, ui, "Weights")));
	});
	if names.is_empty() {
		hint(ui, "Groups hold a weight per vertex: for bones, modifiers and particles");
		return;
	}
	if let Some(i) = at {
		let mut s = names[i].clone();
		if labelled(ui, tr("Name"), |ui, w| props::text(ui, "group_name", &mut s, w)).0.1 && !s.is_empty() {
			cx.run("weights.rename_group", json!({ "object": me, "group": exact(&names[i]), "name": s }));
		}
	}
	if cx.s.mode == Mode::Edit && cx.active() == Some(o) {
		let mut w = super::brush::value(cx, super::brush::Kit::Weight, "weight").as_f64().unwrap_or(1.0);
		if labelled(ui, tr("Weight"), |ui, x| Num { min: Some(0.0), max: Some(1.0), ..Default::default() }.show(ui, &mut w, x)).0.changed() {
			super::brush::put(cx, super::brush::Kit::Weight, "weight", json!(w));
		}
		ui.horizontal(|ui| {
			for (t, id, p) in [("Assign", "weights.assign", json!({ "object": me, "weight": w })), ("Remove", "weights.unassign", json!({ "object": me })), ("Select", "weights.select", json!({ "object": me })), ("Deselect", "weights.select", json!({ "object": me, "deselect": true }))] {
				if ui.button(tr(t)).clicked() {
					cx.run(id, p);
				}
			}
		});
	}
}

// ---- actions of an object
fn animation(cx: &mut Cx, ui: &mut Ui, o: Option<Id<Object>>) {
	let Some(o) = o else { return };
	let mut l: Vec<(DataRef, &str)> = vec![(o.into(), "Object")];
	if let Some(d) = cx.s.doc.objects.get(o).and_then(|o| o.data).filter(|d| cx.s.doc.anim(*d).is_some()) {
		l.push((d, if d.kind == DataKind::Mesh { "Shape Keys" } else { "Object Data" }));
	}
	for (r, t) in l {
		ui.push_id(t, |ui| {
			labelled(ui, tr(t), |ui, w| {
				ui.spacing_mut().item_spacing.x = 2.0;
				dopesheet::action_field(cx, ui, r, w)
			});
			let Some(a) = cx.s.doc.anim(r).cloned() else { return };
			let path = cx.s.doc.path_of(r);
			if !a.drivers.is_empty() {
				labelled(ui, tr("Drivers"), |ui, _| {
					if ui.button(format!("{}  {}", icon::FUNCTION, a.drivers.len())).on_hover_text(tr("Open the driver editor")).clicked() {
						cx.show_editor = Some("drivers");
					}
				});
			}
			for (i, k) in a.nla.iter().enumerate().rev() {
				ui.horizontal(|ui| {
					ui.spacing_mut().item_spacing.x = 3.0;
					if mark(ui, !k.mute, icon::EYE, icon::EYE_CLOSED, "Mute") {
						cx.run("nla.set_track", json!({ "path": path, "track": i, "mute": !k.mute }));
					}
					if mark(ui, k.solo, icon::STAR, icon::STAR, "Solo") {
						cx.run("nla.set_track", json!({ "path": path, "track": i, "solo": !k.solo }));
					}
					let on = k.strips.iter().any(|s| s.selected);
					ui.label(RichText::new(&k.name).color(if on { theme::ACTIVE } else { theme::TEXT }));
					hint(ui, &k.strips.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", "));
				});
			}
			if let Some(s) = a.nla.iter().flat_map(|k| &k.strips).find(|s| s.selected) {
				nla::strip_fields(cx, ui, r, s);
			}
		});
	}
}

// ---- armature
pub fn armature(cx: &mut Cx, ui: &mut Ui, o: Id<Object>) {
	let Some((_, id)) = armature_of(cx, Some(o)) else { return };
	let (q, p) = (cx.path(id), cx.path(o));
	let a = cx.s.doc.armatures.get(id).unwrap();
	let n = a.bones.len();
	hint(ui, &trf("{} bones", &[&n]));
	let rest = a.rest_position;
	ui.horizontal(|ui| {
		for (v, t) in [(false, "Pose Position"), (true, "Rest Position")] {
			if ui.selectable_label(rest == v, tr(t)).clicked() && rest != v {
				cx.run("prop.set", json!({ "path": format!("{q}/rest_position"), "value": v }));
			}
		}
	});
	panel(ui, "Viewport Display", true, |ui| {
		rows(cx, ui, &q, &["display", "show_names", "show_axes"]);
		rows(cx, ui, &p, &["show_in_front"]);
	});
	panel(ui, "Bone Collections", true, |ui| collections(cx, ui, Some(o)));
}
fn collections(cx: &mut Cx, ui: &mut Ui, o: Option<Id<Object>>) {
	let Some((o, id)) = armature_of(cx, o) else { return };
	let me = name_of(cx, o);
	let q = cx.path(id);
	let a = cx.s.doc.armatures.get(id).unwrap();
	let names: Vec<String> = a.collections.iter().map(|c| c.name.clone()).collect();
	let hidden: Vec<bool> = a.collections.iter().map(|c| c.hidden).collect();
	let key = Ui32::unique(("collection", id.idx));
	// without one that was picked, the collection of the active bone
	let now: String = ui.data(|d| d.get_temp(key)).filter(|n| names.contains(n)).or_else(|| a.bone(&a.active_bone).map(|b| b.collection.clone())).unwrap_or_default();
	let at = names.iter().position(|n| *n == now);
	let mut eye = None;
	let hit = list(ui, "collections", &names, at, |ui, i| {
		if mark(ui, !hidden[i], icon::EYE, icon::EYE_CLOSED, "Show or hide its bones") {
			eye = Some(i);
		}
	});
	if let Some(i) = hit {
		ui.data_mut(|d| d.insert_temp(key, names[i].clone()));
	}
	if let Some(i) = eye {
		cx.run("armature.set_collection", json!({ "armature": me, "collection": names[i], "hidden": !hidden[i] }));
	}
	let edits = matches!(cx.s.mode, Mode::Edit | Mode::Pose) && cx.active() == Some(o);
	ui.horizontal_wrapped(|ui| {
		ui.spacing_mut().item_spacing.x = 2.0;
		if crate::widgets::icon_button(ui, icon::PLUS, false).on_hover_text(tr("New Bone Collection")).clicked() {
			let n = r3d_rig::names::unique("Bones", |n| names.iter().any(|x| x == n));
			let mut l = cx.s.doc.get_json(&format!("{q}/collections")).unwrap_or(json!([]));
			if let Some(l) = l.as_array_mut() {
				l.push(json!({ "name": n }));
			}
			if cx.run("prop.set", json!({ "path": format!("{q}/collections"), "value": l })).is_some() {
				ui.data_mut(|d| d.insert_temp(key, n));
			}
		}
		if let Some(i) = at {
			if crate::widgets::icon_button(ui, icon::MINUS, false).on_hover_text(tr("Remove Bone Collection")).clicked() {
				cx.run("armature.set_collection", json!({ "armature": me, "collection": names[i], "remove": true }));
			}
			ui.add_enabled_ui(edits, |ui| {
				if ui.button(tr("Assign")).on_hover_text(tr("Put the selected bones into it")).clicked() {
					cx.run("bone.move_to_collection", json!({ "armature": me, "collection": names[i] }));
				}
				for (t, m) in [("Select", "add"), ("Deselect", "remove")] {
					if ui.button(tr(t)).clicked() {
						cx.run("bone.select", json!({ "armature": me, "collection": names[i], "mode": m }));
					}
				}
			});
		}
	});
	let Some(i) = at else {
		if names.is_empty() {
			hint(ui, "Collections show, hide and colour bones together");
		}
		return;
	};
	let mut s = names[i].clone();
	if labelled(ui, tr("Name"), |ui, w| props::text(ui, "collection_name", &mut s, w)).0.1
		&& !s.is_empty()
		&& cx.run("armature.set_collection", json!({ "armature": me, "collection": names[i], "name": s })).is_some()
	{
		ui.data_mut(|d| d.insert_temp(key, s));
		return;
	}
	rows(cx, ui, &format!("{q}/collections/{}", seg(&names[i])), &["color"]);
}

// ---- one bone
/// Armature object, its data and the active bone.
fn active_bone(cx: &Cx, o: Option<Id<Object>>) -> Option<(Id<Object>, Id<Armature>, String)> {
	let (o, a) = armature_of(cx, o)?;
	let x = cx.s.doc.armatures.get(a)?;
	x.bone(&x.active_bone)?;
	Some((o, a, x.active_bone.clone()))
}
pub fn has_bone(cx: &Cx, o: Option<Id<Object>>) -> bool {
	active_bone(cx, o).is_some()
}
fn pose_path(cx: &Cx, o: Id<Object>, b: &str) -> String {
	format!("{}/pose/{}", cx.path(o), seg(b))
}
/// The channels of a pose bone. One that was never touched has no entry yet.
fn channels(cx: &mut Cx, ui: &mut Ui, o: Id<Object>, b: &str) -> bool {
	let Some(m) = cx.s.doc.objects.get(o).and_then(|x| x.pose.get(b)).map(|p| p.rotation_mode) else {
		hint(ui, "At rest: select the bone in pose mode to move it");
		return false;
	};
	let r = match m {
		RotationMode::Quaternion => "rotation_quaternion",
		RotationMode::AxisAngle => "rotation_axis_angle",
		_ => "rotation_euler",
	};
	rows(cx, ui, &pose_path(cx, o, b), &["location", r]);
	// changing the mode converts the pose and its keys
	let mut l: Vec<(String, String)> = [("quaternion", "Quaternion"), ("axis_angle", "Axis Angle")].map(|x| (x.0.into(), x.1.into())).to_vec();
	l.splice(1..1, ["xyz", "xzy", "yxz", "yzx", "zxy", "zyx"].map(|x| (x.to_string(), x.to_uppercase())));
	if let Some(v) = labelled(ui, tr("Rotation Mode"), |ui, w| props::choice(ui, "rotation_mode", m.as_str(), &l, w)).0.1 {
		cx.run("pose.set_rotation_mode", json!({ "objects": [name_of(cx, o)], "bones": [exact(b)], "mode": v }));
	}
	rows(cx, ui, &pose_path(cx, o, b), &["scale"]);
	true
}
/// Where a bone lies at rest.
fn rest(cx: &mut Cx, ui: &mut Ui, o: Id<Object>, a: Id<Armature>, b: &str) {
	let me = name_of(cx, o);
	let Some(x) = cx.s.doc.armatures.get(a).and_then(|a| a.bone(b)).cloned() else { return };
	let set = |cx: &mut Cx, k: &str, v: Json| {
		let mut p = json!({ "armature": me, "bones": [exact(b)] });
		p[k] = v;
		cx.live(tr("Bone Settings"), "bone.set", p);
	};
	for (k, t, v) in [("head", "Head", x.head), ("tail", "Tail", x.tail)] {
		let mut v = v.to_array();
		for i in 0..3 {
			let mut n = v[i] as f64;
			if labelled(ui, if i == 0 { tr(t) } else { "" }, |ui, w| Num { prefix: ["X", "Y", "Z"][i], ..Default::default() }.show(ui, &mut n, w)).0.changed() {
				v[i] = n as f32;
				set(cx, k, json!(v));
			}
		}
	}
	let mut n = x.roll as f64;
	if labelled(ui, tr("Roll"), |ui, w| Num { unit: "angle", ..Default::default() }.show(ui, &mut n, w)).0.changed() {
		set(cx, "roll", json!(n.to_degrees()));
	}
	let mut n = x.length() as f64;
	if labelled(ui, tr("Length"), |ui, w| Num { min: Some(1e-4), ..Default::default() }.show(ui, &mut n, w)).0.changed() {
		set(cx, "length", json!(n));
	}
}
/// The first tab at the side of the 3D view while bones are worked on.
pub fn item(cx: &mut Cx, ui: &mut Ui) -> bool {
	if !matches!(cx.s.mode, Mode::Pose | Mode::Edit) || armature_of(cx, cx.active()).is_none() {
		return false;
	}
	let Some((o, a, b)) = active_bone(cx, cx.active()) else {
		hint(ui, "Click a bone");
		return true;
	};
	let title = format!("{}  {b}", icon::BONE);
	if cx.s.mode == Mode::Pose {
		panel(ui, &title, true, |ui| {
			channels(cx, ui, o, &b);
		});
		let p = pose_path(cx, o, &b);
		if cx.s.doc.describe(&format!("{p}/props")).is_ok_and(|l| !l.is_empty()) {
			panel(ui, "Properties", true, |ui| {
				props::all(cx, ui, &format!("{p}/props"), &[]);
			});
		}
	} else {
		panel(ui, &title, true, |ui| rest(cx, ui, o, a, &b));
	}
	true
}
/// Tab of the active bone in the properties editor.
pub fn bone(cx: &mut Cx, ui: &mut Ui, o: Id<Object>) {
	let Some((o, a, b)) = active_bone(cx, Some(o)) else { return };
	let me = name_of(cx, o);
	let (q, p) = (format!("{}/bones/{}", cx.path(a), seg(&b)), pose_path(cx, o, &b));
	let edit = cx.s.mode == Mode::Edit;
	rows(cx, ui, &q, &["name"]);
	panel(ui, "Transform", true, |ui| if edit { rest(cx, ui, o, a, &b) } else { let _ = channels(cx, ui, o, &b); });
	let posed = cx.s.doc.objects.get(o).is_some_and(|x| x.pose.contains_key(&b));
	panel(ui, "Relations", true, |ui| {
		let x = cx.s.doc.armatures.get(a).and_then(|a| a.bone(&b)).cloned().unwrap_or_default();
		let names: Vec<String> = cx.s.doc.armatures.get(a).unwrap().bones.iter().map(|x| x.name.clone()).filter(|n| *n != b).collect();
		if let Some(n) = labelled(ui, tr("Parent"), |ui, w| props::pick_name(ui, "parent", &x.parent, names, w)).0.1 {
			match n {
				Some(n) => cx.run("bone.parent", json!({ "armature": me, "bones": [exact(&b)], "parent": n })),
				None => cx.run("bone.unparent", json!({ "armature": me, "bones": [exact(&b)] })),
			};
		}
		let mut on = x.connected;
		if !x.parent.is_empty() && crate::widgets::check(ui, &mut on, tr("Connected")).changed() {
			if on {
				cx.run("bone.parent", json!({ "armature": me, "bones": [exact(&b)], "parent": x.parent, "connected": true }));
			} else {
				cx.run("bone.unparent", json!({ "armature": me, "bones": [exact(&b)], "disconnect_only": true }));
			}
		}
		rows(cx, ui, &q, &["collection", "inherit_rotation", "inherit_scale", "local_location"]);
	});
	panel(ui, "Deform", false, |ui| {
		rows(cx, ui, &q, &["deform", "envelope_distance", "envelope_weight", "head_radius", "tail_radius"]);
	});
	panel(ui, "Bendy Bone", false, |ui| {
		rows(cx, ui, &q, &["segments", "handle_in", "handle_out"]);
		rows(cx, ui, &p, &["bbone_curve_in", "bbone_curve_out", "bbone_ease_in", "bbone_ease_out", "bbone_roll_in", "bbone_roll_out", "bbone_scale_in", "bbone_scale_out"]);
	});
	if posed {
		panel(ui, "Inverse Kinematics", false, |ui| {
			rows(cx, ui, &p, &["ik_stretch", "ik_stiffness", "lock_ik_x", "lock_ik_y", "lock_ik_z", "ik_limit"]);
			if cx.s.doc.objects.get(o).is_some_and(|x| x.pose.get(&b).is_some_and(|p| p.ik_limit)) {
				rows(cx, ui, &p, &["ik_min", "ik_max"]);
			}
		});
		panel(ui, "Viewport Display", false, |ui| {
			rows(cx, ui, &p, &["custom_shape"]);
			rows(cx, ui, &q, &["hidden"]);
		});
		panel(ui, "Custom Properties", false, |ui| properties::custom(cx, ui, &format!("{p}/props")));
	}
}
/// The constraints of the active bone. True when there is one.
pub fn bone_constraints(cx: &mut Cx, ui: &mut Ui, o: Id<Object>) -> bool {
	if cx.s.mode != Mode::Pose {
		return false;
	}
	let Some((o, _, b)) = active_bone(cx, Some(o)) else { return false };
	panel(ui, &format!("{}  {b}", icon::BONE), true, |ui| properties::constraint_stack(cx, ui, o, &b));
	true
}
