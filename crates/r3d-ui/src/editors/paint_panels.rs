//! What painting shows beside its brushes: colours and palettes, the maps a stroke changes, layers, colour attributes and
//! baking.
use super::brush::{self, Kit, fields};
use super::{properties, view3d};
use crate::cx::Cx;
use crate::i18n::{tr, trf};
use crate::menus;
use crate::props::{self, Num, labelled};
use crate::theme;
use egui::{Color32, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2 as V2};
use egui_phosphor::regular as icon;
use glam::Vec4;
use r3d_core::{AttrData, DataKind, Id, LayerKind, MAPS, Material, Mode, Object, attr, map_kind};
use r3d_paint::{bake, paint};
use serde_json::{Map, Value as Json, json};

pub fn register() {
	for m in [Mode::VertexPaint, Mode::TexturePaint] {
		view3d::register_panel(Some(m), "Color", color);
		view3d::register_folded(m, "Masking", |cx, ui| fields(cx, ui, Kit::Paint, &["use_mask", "selected", "auto_face_sets", "auto_topology", "auto_cavity", "lock_alpha"]));
	}
	view3d::register_panel(Some(Mode::TexturePaint), "Layers", layers);
	view3d::register_panel(Some(Mode::TexturePaint), "Maps", maps);
	view3d::register_panel(Some(Mode::VertexPaint), "Color Attributes", |cx, ui| attributes(cx, ui, cx.active()));
	for m in [Mode::VertexPaint, Mode::TexturePaint] {
		view3d::register_folded(m, "Bake", bakes);
	}
	properties::register_panel("render", "Bake", |cx, _| cx.s.active_mesh().is_ok(), |cx, ui, _| bakes(cx, ui));
	properties::register_panel("material", "Paint Layers", |cx, o| o == cx.active() && cx.s.active_mesh().is_ok(), |cx, ui, _| layers(cx, ui));
	properties::register_panel("data", "Color Attributes", |cx, o| o.and_then(|o| cx.s.doc.objects.get(o)?.data).is_some_and(|d| d.kind == DataKind::Mesh), attributes);
}
fn dim(ui: &mut Ui, t: &str) {
	ui.add(egui::Label::new(RichText::new(tr(t)).color(theme::DIM).size(11.5)).wrap());
}
fn small(ui: &mut Ui, i: &str, tip: &str) -> bool {
	ui.add(egui::Button::new(i).min_size(V2::splat(21.0))).on_hover_text(tr(tip)).clicked()
}

// ---- colours
/// A field with all colours, the two colours of the brush and a palette.
pub fn color(cx: &mut Cx, ui: &mut Ui) {
	let now = brush::color(cx);
	let c = brush::paint_color(now);
	let mut x = c;
	ui.scope(|ui| {
		ui.spacing_mut().slider_width = (ui.available_width() - 6.0).min(218.0);
		egui::color_picker::color_picker_color32(ui, &mut x, egui::color_picker::Alpha::Opaque);
	});
	if x != c {
		let v = r3d_paint::stroke::decode(Vec4::new(x.r() as f32, x.g() as f32, x.b() as f32, 255.0) / 255.0);
		brush::put(cx, Kit::Paint, "color", json!([v.x, v.y, v.z, now[3]]));
	}
	ui.horizontal(|ui| {
		let mut c = brush::color(cx);
		if brush::swatch(ui, &mut c, 78.0) {
			brush::put(cx, Kit::Paint, "color", json!(c));
		}
		if small(ui, icon::ARROWS_LEFT_RIGHT, "Swap Colors (X)") {
			brush::swap(cx);
		}
		let mut c = cx.prefs.brushes.second;
		if brush::swatch(ui, &mut c, 78.0) {
			cx.prefs.brushes.second = c;
		}
		if small(ui, icon::EYEDROPPER, "Pick Color") {
			cx.once = Some("#pick");
		}
	});
	palette(cx, ui);
}
fn palette(cx: &mut Cx, ui: &mut Ui) {
	let l = paint::cmd::palettes(&cx.s.doc);
	if !l.iter().any(|p| p.0 == cx.prefs.brushes.palette) {
		cx.prefs.brushes.palette = l.first().map(|p| p.0.clone()).unwrap_or_default();
	}
	let name = cx.prefs.brushes.palette.clone();
	let at = if name.is_empty() { "Palette".to_string() } else { name.clone() };
	ui.horizontal(|ui| {
		let names: Vec<(String, String)> = l.iter().map(|p| (p.0.clone(), p.0.clone())).collect();
		let w = ui.available_width() - 78.0;
		if let (_, Some(n)) = props::choice(ui, "palette", if name.is_empty() { tr("Palette") } else { &name }, &names, w) {
			cx.prefs.brushes.palette = n;
		}
		if small(ui, icon::PLUS, "Add Color") {
			let c = brush::color(cx);
			cx.run("paint.palette", json!({ "op": "add", "name": at, "color": c }));
		}
		crate::widgets::menu(ui, icon::DOTS_THREE, |ui| {
			if ui.button(tr("New Palette")).clicked() {
				let n = r3d_core::rename::unique("Palette", |n| l.iter().any(|p| p.0 == n));
				cx.run("paint.palette", json!({ "op": "set", "name": n }));
				cx.prefs.brushes.palette = n;
			}
			crate::widgets::menu(ui, tr("From Image"), |ui| {
				for n in cx.s.doc.names(DataKind::Image) {
					if ui.button(&n).clicked() {
						cx.run("paint.palette", json!({ "op": "from_image", "name": at, "image": n }));
					}
				}
			});
			if !name.is_empty() && ui.button(tr("Delete Palette")).clicked() {
				cx.run("paint.palette", json!({ "op": "delete", "name": name }));
			}
		});
	});
	let Some((_, colors)) = l.iter().find(|p| p.0 == name) else { return };
	let mut out = None;
	ui.horizontal_wrapped(|ui| {
		ui.spacing_mut().item_spacing = V2::splat(2.0);
		for (i, c) in colors.iter().enumerate() {
			let (r, resp) = ui.allocate_exact_size(V2::splat(19.0), Sense::click());
			ui.painter().rect_filled(r, 3.0, brush::paint_color(c.to_array()));
			if resp.hovered() {
				ui.painter().rect_stroke(r, 3.0, Stroke::new(1.5, Color32::WHITE), StrokeKind::Inside);
			}
			let resp = resp.on_hover_text(tr("Click: use it, right click: remove"));
			if resp.clicked() {
				brush::put(cx, Kit::Paint, "color", json!(c.to_array()));
			}
			if resp.clicked_by(egui::PointerButton::Secondary) {
				out = Some(i);
			}
		}
	});
	if let Some(i) = out {
		cx.run("paint.palette", json!({ "op": "remove", "name": name, "index": i }));
	}
}

// ---- maps
fn set_of(cx: &Cx) -> Option<Id<Material>> {
	paint::layers::material(&cx.s, "").ok()
}
/// What a stroke changes beside the colour, and which map the view shows.
fn maps(cx: &mut Cx, ui: &mut Ui) {
	let Some(m) = set_of(cx) else { return dim(ui, "Without layers only the colour is painted") };
	let set = cx.s.doc.get(m).unwrap().paint.clone();
	let has: Vec<&str> = set.maps.iter().map(|m| m.name.as_str()).filter(|n| map_kind(n).is_some()).collect();
	for k in MAPS.iter().filter(|k| has.contains(&k.id)) {
		let color = k.id == "base_color";
		let old = cx.prefs.brushes.maps.get(k.id).cloned().unwrap_or((color, if k.color { json!([k.empty.x, k.empty.y, k.empty.z]) } else { json!(k.empty.x) }));
		let mut v = old.clone();
		ui.horizontal(|ui| {
			ui.allocate_ui(V2::new(96.0, 19.0), |ui| {
				ui.set_width(96.0);
				crate::widgets::check(ui, &mut v.0, tr(k.label));
			});
			let w = ui.available_width() - 4.0;
			if color {
				let mut c = brush::color(cx);
				if brush::swatch(ui, &mut c, w) {
					brush::put(cx, Kit::Paint, "color", json!(c));
				}
			} else if k.color {
				let c: [f32; 3] = serde_json::from_value(v.1.clone()).unwrap_or([1.0; 3]);
				let mut c = [c[0], c[1], c[2], 1.0];
				if brush::swatch(ui, &mut c, w) {
					v = (true, json!([c[0], c[1], c[2]]));
				}
			} else {
				let mut x = v.1.as_f64().unwrap_or(0.0);
				if (Num { min: Some(0.0), max: Some(1.0), ..Default::default() }).show(ui, &mut x, w).changed() {
					v = (true, json!(x));
				}
			}
		});
		if v != old {
			cx.prefs.brushes.maps.insert(k.id.into(), v);
		}
	}
	let mut l = vec![(String::new(), "Base Color".to_string())];
	l.extend(set.maps.iter().filter(|m| m.name != "base_color").map(|m| (m.name.clone(), map_kind(&m.name).map_or_else(|| props::nice(&m.name), |k| k.label.into()))));
	if !l.iter().any(|x| x.0 == cx.prefs.brushes.shown) {
		cx.prefs.brushes.shown.clear();
	}
	ui.separator();
	if let Some(n) = labelled(ui, tr("Show"), |ui, w| props::choice(ui, "shown", &cx.prefs.brushes.shown, &l, w)).0.1 {
		cx.prefs.brushes.shown = n;
	}
	ui.horizontal(|ui| {
		let title = cx.s.doc.get(m).unwrap().name.clone();
		crate::widgets::menu(ui, tr("Add Map"), |ui| {
			for k in MAPS.iter().filter(|k| !has.contains(&k.id)) {
				if ui.button(tr(k.label)).clicked() {
					cx.run("paint.map_add", json!({ "material": title, "map": k.id }));
				}
			}
		});
		crate::widgets::menu(ui, tr("Remove Map"), |ui| {
			for k in MAPS.iter().filter(|k| has.contains(&k.id)) {
				if ui.button(tr(k.label)).clicked() {
					cx.run("paint.map_remove", json!({ "material": title, "map": k.id }));
				}
			}
		});
	});
}

// ---- layers
const SIZES: [u32; 6] = [512, 1024, 2048, 4096, 8192, 16384];
fn size_choice(ui: &mut Ui, now: u32, w: f32) -> Option<u32> {
	let l: Vec<(String, String)> = SIZES.iter().map(|s| (s.to_string(), format!("{s} x {s}"))).collect();
	props::choice(ui, "size", &now.to_string(), &l, w).1.and_then(|s| s.parse().ok())
}
fn layers(cx: &mut Cx, ui: &mut Ui) {
	let Some(mat) = set_of(cx) else { return begin(cx, ui) };
	let set = cx.s.doc.get(mat).unwrap().paint.clone();
	let title = cx.s.doc.get(mat).unwrap().name.clone();
	let change = |l: &str, p: Json| {
		let mut m = Cx::map(&p);
		m.insert("material".into(), json!(title));
		m.insert("layer".into(), json!(l));
		m
	};
	ui.horizontal(|ui| {
		ui.spacing_mut().item_spacing.x = 2.0;
		ui.spacing_mut().button_padding.x = 4.0;
		let one = json!({ "material": title });
		if small(ui, icon::PAINT_BRUSH, "Add Paint Layer") {
			cx.run("paint.layer_add", json!({ "material": title }));
		}
		if small(ui, icon::PAINT_BUCKET, "Add Fill Layer") {
			let c = brush::color(cx);
			cx.run("paint.layer_add", json!({ "material": title, "kind": "fill", "name": tr("Fill"), "color": c }));
		}
		if small(ui, icon::FOLDER_PLUS, "Add Group") {
			cx.run("paint.layer_add", json!({ "material": title, "kind": "group", "name": tr("Group") }));
		}
		if small(ui, icon::COPY, "Duplicate Layer") {
			cx.run("paint.layer_duplicate", one.clone());
		}
		if small(ui, icon::ARROW_UP, "Move Up") {
			cx.run("paint.layer_move", json!({ "material": title, "by": 1 }));
		}
		if small(ui, icon::ARROW_DOWN, "Move Down") {
			cx.run("paint.layer_move", json!({ "material": title, "by": -1 }));
		}
		if small(ui, icon::TRASH, "Remove Layer") {
			cx.run("paint.layer_remove", one.clone());
		}
		crate::widgets::menu(ui, icon::DOTS_THREE, |ui| menus::menu(cx, ui, "Paint/Layer"));
	});
	// ---- the list, topmost first
	for l in set.layers.iter().rev() {
		let depth = {
			let (mut n, mut g) = (0, &l.group);
			while let Some(p) = set.layer(g).filter(|_| n < 8) {
				(n, g) = (n + 1, &p.group);
			}
			n as f32
		};
		let on = l.name == set.active;
		let (r, resp) = ui.allocate_exact_size(V2::new(ui.available_width(), 23.0), Sense::click());
		let p = ui.painter_at(r);
		p.rect_filled(r, theme::ROUND, if on { theme::TINT } else if resp.hovered() { theme::EDGE } else { theme::FIELD });
		let text = |x: f32, t: &str, s: f32, c: Color32| {
			p.text(egui::pos2(x, r.center().y), egui::Align2::LEFT_CENTER, t, egui::FontId::proportional(s), c);
		};
		let x = r.left() + 5.0 + depth * 12.0;
		let bright = if l.visible && on { theme::ACCENT } else if l.visible { theme::TEXT } else { theme::DIM };
		let k = match l.kind { LayerKind::Paint => icon::PAINT_BRUSH, LayerKind::Fill => icon::PAINT_BUCKET, LayerKind::Group => icon::FOLDER };
		text(x, k, 13.0, bright);
		let mut left = x + 19.0;
		if l.kind == LayerKind::Fill && let Some(m) = l.maps.iter().find(|m| m.name == "base_color" && m.on) {
			p.rect_filled(Rect::from_min_size(egui::pos2(left, r.center().y - 6.0), V2::splat(12.0)), 2.0, brush::paint_color(m.value.to_array()));
			left += 17.0;
		}
		text(left, &l.name, 12.5, bright);
		// from the right: visible, mask, opacity
		let eye = Rect::from_center_size(egui::pos2(r.right() - 12.0, r.center().y), V2::splat(20.0));
		let er = ui.interact(eye, ui.scope_id().with(("eye", &l.name)), Sense::click()).on_hover_text(tr("Visible"));
		text(eye.left() + 3.0, if l.visible { icon::EYE } else { icon::EYE_CLOSED }, 14.0, bright);
		if er.clicked() {
			let m = change(&l.name, json!({ "visible": !l.visible }));
			cx.run("paint.layer_set", Json::Object(m));
		}
		let mut right = eye.left();
		if l.masked {
			let q = eye.translate(V2::new(-21.0, 0.0));
			let mr = ui.interact(q, ui.scope_id().with(("mask", &l.name)), Sense::click()).on_hover_text(tr("Paint on the mask of the layer"));
			let ed = on && set.edit_mask;
			if ed {
				p.rect_stroke(q.shrink(1.0), 3.0, Stroke::new(1.5, theme::ACTIVE), StrokeKind::Inside);
			}
			text(q.left() + 3.0, icon::MASK_HAPPY, 14.0, if ed { theme::ACTIVE } else { bright });
			if mr.clicked() {
				let m = change(&l.name, json!({ "edit_mask": !ed }));
				cx.run("paint.layer_set", Json::Object(m));
			}
			right = q.left();
		}
		if l.opacity < 0.995 {
			text(right - 26.0, &format!("{:.0}", l.opacity * 100.0), 11.0, theme::DIM);
		}
		if resp.clicked() && !er.hovered() && !on {
			let m = change(&l.name, json!({ "active": true }));
			cx.run("paint.layer_set", Json::Object(m));
		}
	}
	let Some(l) = set.layer(&set.active).cloned() else { return };
	ui.add_space(4.0);
	let run = |cx: &mut Cx, p: Json| { let m = change(&l.name, p); cx.run("paint.layer_set", Json::Object(m)); };
	let mut n = l.name.clone();
	if labelled(ui, tr("Name"), |ui, w| props::text(ui, "layer_name", &mut n, w)).0.1 && !n.trim().is_empty() {
		run(cx, json!({ "name": n }));
		return;
	}
	let mut x = l.opacity as f64;
	if labelled(ui, tr("Opacity"), |ui, w| Num { min: Some(0.0), max: Some(1.0), ..Default::default() }.show(ui, &mut x, w)).0.changed() {
		let m = change(&l.name, json!({ "opacity": x }));
		cx.live(tr("Change Layer"), "paint.layer_set", Json::Object(m));
	}
	let s = brush::schema(cx, "paint.stroke");
	let blends: Vec<(String, String)> = props::choices(&s, "blend").into_iter().map(|b| (b.clone(), props::nice(&b))).collect();
	let now = json!(l.blend);
	if let Some(b) = labelled(ui, tr("Blend"), |ui, w| props::choice(ui, "blend", now.as_str().unwrap_or("normal"), &blends, w)).0.1 {
		run(cx, json!({ "blend": b }));
	}
	let groups: Vec<(String, String)> = std::iter::once((String::new(), "None".to_string())).chain(set.layers.iter().filter(|g| g.kind == LayerKind::Group && g.name != l.name).map(|g| (g.name.clone(), g.name.clone()))).collect();
	if groups.len() > 1 && let Some(g) = labelled(ui, tr("Group"), |ui, w| props::choice(ui, "group", &l.group, &groups, w)).0.1 {
		run(cx, json!({ "group": g }));
	}
	if l.kind == LayerKind::Fill {
		fill(cx, ui, &l, &title);
	}
	if l.kind != LayerKind::Group {
		ui.horizontal_wrapped(|ui| {
			ui.spacing_mut().item_spacing.x = 3.0;
			for k in MAPS.iter().filter(|k| set.image(k.id).is_some()) {
				let on = l.maps.iter().any(|m| m.name == k.id && m.on);
				if ui.selectable_label(on, RichText::new(tr(k.label)).size(11.0)).on_hover_text(tr("Does the layer change this map?")).clicked() {
					run(cx, json!({ "map": k.id, "on": !on }));
				}
			}
		});
	}
	ui.horizontal(|ui| {
		let ops: &[(&str, &str)] = if l.masked { &[("invert", "Invert"), ("sculpt", "From Sculpt Mask"), ("selected", "From Selection"), ("remove", "Remove")] } else { &[("white", "Reveal All"), ("black", "Hide All"), ("sculpt", "From Sculpt Mask"), ("selected", "From Selection")] };
		crate::widgets::menu(ui, format!("{}  {}", icon::MASK_HAPPY, tr("Mask")), |ui| {
			for (id, t) in ops {
				if ui.button(tr(t)).clicked() {
					cx.run("paint.layer_mask", json!({ "material": title, "layer": l.name, "op": id }));
				}
			}
			crate::widgets::menu(ui, tr("From Image"), |ui| {
				for n in cx.s.doc.names(DataKind::Image) {
					if ui.button(&n).clicked() {
						cx.run("paint.layer_mask", json!({ "material": title, "layer": l.name, "op": "image", "image": n }));
					}
				}
			});
		});
		if ui.button(tr("Merge Down")).clicked() {
			cx.run("paint.layer_merge", json!({ "material": title, "layer": l.name }));
		}
	});
	if let Some(s) = labelled(ui, tr("Size"), |ui, w| size_choice(ui, set.width as u32, w)).0 {
		cx.run("paint.resize", json!({ "material": title, "width": s }));
	}
}
/// Values of a fill layer.
fn fill(cx: &mut Cx, ui: &mut Ui, l: &r3d_core::PaintLayer, title: &str) {
	for m in l.maps.iter().filter(|m| m.on) {
		let Some(k) = map_kind(&m.name) else { continue };
		let mut v = None;
		labelled(ui, tr(k.label), |ui, w| {
			if m.image != Id::NONE {
				ui.add(egui::Label::new(cx.s.doc.get(m.image).map_or("", |i| &i.name)).truncate());
			} else if k.color {
				let mut c = m.value.to_array();
				if brush::swatch(ui, &mut c, w) {
					v = Some(json!(c));
				}
			} else {
				let mut x = m.value.x as f64;
				if (Num { min: Some(0.0), max: Some(1.0), ..Default::default() }).show(ui, &mut x, w).changed() {
					v = Some(json!([x]));
				}
			}
		});
		if let Some(v) = v {
			cx.live(tr("Change Layer"), "paint.layer_set", json!({ "material": title, "layer": l.name, "map": k.id, "value": v }));
		}
	}
}
/// Nothing to paint on yet.
fn begin(cx: &mut Cx, ui: &mut Ui) {
	dim(ui, "Images for colour, metallic, roughness and height, in layers. The look of the material stays.");
	let s = brush::schema(cx, "paint.setup");
	let mut m = std::mem::take(&mut cx.prefs.brushes.setup);
	let now = m.get("width").and_then(|w| w.as_u64()).unwrap_or(2048) as u32;
	if let Some(n) = labelled(ui, tr("Size"), |ui, w| size_choice(ui, now, w)).0 {
		m.insert("width".into(), json!(n));
	}
	props::fields(ui, &s, &mut m, &["margin", "keep"]);
	if ui.button(format!("{}  {}", icon::STACK_PLUS, tr("Set Up Textures"))).clicked() {
		cx.run("paint.setup", Json::Object(m.clone()));
	}
	cx.prefs.brushes.setup = m;
}

// ---- colour attributes
fn attributes(cx: &mut Cx, ui: &mut Ui, o: Option<Id<Object>>) {
	let Some((o, m)) = o.and_then(|o| Some((o, cx.s.doc.objects.get(o)?.data_id::<r3d_core::Mesh>()?))) else { return };
	let Some(me) = cx.s.doc.meshes.get(m) else { return };
	let l: Vec<(String, bool)> = me.attrs.iter().filter(|a| matches!(a.1.data, AttrData::Vec4(_)) && !a.0.starts_with('.')).map(|a| (a.0.clone(), a.1.domain == r3d_core::Domain::Corner)).collect();
	let act = if me.active_color.is_empty() { attr::COLOR.to_string() } else { me.active_color.clone() };
	let (p, name) = (cx.path(m), cx.s.doc.objects.get(o).map(|o| o.name.clone()).unwrap_or_default());
	for (n, corner) in &l {
		if ui.add_sized([ui.available_width(), 21.0], egui::Button::selectable(*n == act, format!("{} {n}   {}", icon::PALETTE, tr(if *corner { "Corner" } else { "Vertex" })))).clicked() {
			cx.run("prop.set", json!({ "path": format!("{p}/active_color"), "value": n }));
		}
	}
	if l.is_empty() {
		dim(ui, "No colours yet: painting makes some");
	}
	ui.horizontal(|ui| {
		if small(ui, icon::PLUS, "Add Vertex Colors") {
			cx.run("paint.colors_add", json!({ "object": name }));
		}
		if ui.button(tr("Per Corner")).on_hover_text(tr("Every corner of a face can have its own colour")).clicked() {
			cx.run("paint.colors_add", json!({ "object": name, "corners": true }));
		}
	});
}

// ---- baking
fn bakes(cx: &mut Cx, ui: &mut Ui) {
	let s = brush::schema(cx, "bake.run");
	let mut m = std::mem::take(&mut cx.prefs.brushes.bake);
	let what = m.get("what").and_then(|w| w.as_str()).unwrap_or("normal").to_string();
	let l: Vec<(String, String)> = bake::KINDS.iter().map(|k| (k.0.into(), k.1.into())).collect();
	if let Some(n) = labelled(ui, tr("Bake"), |ui, w| props::choice(ui, "what", &what, &l, w)).0.1 {
		m.insert("what".into(), json!(n));
		m.remove("distance");
	}
	if let Some(k) = bake::KINDS.iter().find(|k| k.0 == what) {
		dim(ui, k.2);
	}
	let own: &[&str] = match what.as_str() {
		"normal" => &["space", "directx", "bump"],
		"ao" => &["samples", "distance"],
		"thickness" => &["samples", "distance"],
		"curvature" | "cavity" => &["samples", "distance", "contrast"],
		"height" => &["distance"],
		"id" => &["ids"],
		"attribute" => &["attribute"],
		"image" => &["source_uv"],
		"combined" => &["samples", "direct", "indirect", "from_camera", "denoise"],
		"diffuse" | "glossy" | "transmitted" => &["samples", "direct", "indirect", "color", "from_camera", "denoise"],
		"emitted" => &["samples", "from_camera", "denoise"],
		"shadow" => &["samples"],
		_ => &[],
	};
	props::fields(ui, &s, &mut m, own);
	if what == "image" {
		let n = m.get("source").and_then(|v| v.as_str()).unwrap_or("").to_string();
		let l = cx.s.doc.names(DataKind::Image);
		if let Some(n) = labelled(ui, tr("Source"), |ui, w| props::pick_name(ui, "source", &n, l, w)).0.1 {
			m.insert("source".into(), json!(n.unwrap_or_default()));
		}
	}
	// ---- from other objects
	let act = cx.active();
	let others: Vec<String> = cx.s.doc.selected().into_iter().filter(|o| Some(*o) != act).filter_map(|o| cx.s.doc.objects.get(o)).filter(|o| o.data.is_some_and(|d| d.kind == DataKind::Mesh)).map(|o| o.name.clone()).collect();
	let mut from = m.get("selected").and_then(|v| v.as_bool()).unwrap_or(false);
	if crate::widgets::check(ui, &mut from, tr("From Selected Objects")).on_hover_text(tr("The active object gets what the other selected ones are")).changed() {
		m.insert("selected".into(), json!(from));
	}
	if from {
		dim(ui, &if others.is_empty() { tr("Select the detailed objects, then the simple one").to_string() } else { others.join(", ") });
		props::fields(ui, &s, &mut m, &["extrusion", "depth"]);
		let n = m.get("cage").and_then(|v| v.as_str()).unwrap_or("").to_string();
		let l: Vec<String> = cx.s.doc.objects.iter().filter(|o| o.1.data.is_some_and(|d| d.kind == DataKind::Mesh)).map(|o| o.1.name.clone()).collect();
		if let Some(n) = labelled(ui, tr("Cage"), |ui, w| props::pick_name(ui, "cage", &n, l, w)).0.1 {
			m.insert("cage".into(), json!(n.unwrap_or_default()));
		}
	}
	// ---- the image
	ui.separator();
	let now = m.get("width").and_then(|w| w.as_u64()).unwrap_or(1024) as u32;
	if let Some(n) = labelled(ui, tr("Size"), |ui, w| size_choice(ui, now, w)).0 {
		m.insert("width".into(), json!(n));
	}
	props::fields(ui, &s, &mut m, &["image", "margin", "antialias", "float", "connect"]);
	ui.horizontal(|ui| {
		let mut p: Map<String, Json> = m.iter().filter(|(k, _)| s["properties"].get(k.as_str()).is_some()).map(|(k, v)| (k.clone(), v.clone())).collect();
		if from {
			p.insert("from".into(), json!(others));
		} else {
			["cage", "extrusion", "depth"].iter().for_each(|k| drop(p.remove(*k)));
		}
		if ui.add_enabled(!from || !others.is_empty(), egui::Button::new(format!("{}  {}", icon::COOKING_POT, tr("Bake")))).clicked() {
			cx.run("bake.run", Json::Object(p.clone()));
		}
		if ui.button(tr("To Vertex Colors")).clicked() {
			let v = brush::schema(cx, "bake.to_vertices");
			let p = p.into_iter().filter(|(k, _)| v["properties"].get(k.as_str()).is_some() && k != "image").collect();
			cx.run("bake.to_vertices", Json::Object(p));
		}
	});
	cx.prefs.brushes.bake = m;
}
/// Bakes that ran beside the window are put into the scene when they are done, as one step to undo.
pub fn finish_bakes(cx: &mut Cx) {
	if cx.busy() {
		return;
	}
	let Some(j) = cx.s.ext::<bake::Bakes>().done() else { return };
	if let Some(r) = cx.run("bake.finish", json!({ "job": j })) {
		let n = r["images"][0].as_str().unwrap_or("").to_string();
		cx.say(trf("Baked {}", &[&n]));
		for k in ["problem", "note"] {
			if let Some(t) = r[k].as_str() {
				cx.say(t);
			}
		}
		cx.image = (!n.is_empty()).then_some(n);
	}
	// it cannot be adjusted by running it again
	cx.last = None;
}
