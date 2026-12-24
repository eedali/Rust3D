//! Panels for drawings: tools and their settings, colours and palettes, layers with modifiers and effects, the selected
//! stroke, ready-made motion graphics, the paper.
use super::over::shown;
use crate::widgets::RightMenu as _;
use super::work::TOOLS;
use super::*;
use crate::editors::{properties, view3d};
use crate::i18n::{tr, tr_in, trf};
use crate::props::{self, Num, choice, labelled, nice, panel, params, rows};
use crate::theme;
use egui::{Align, Align2, Button, Color32, FontId, Layout, RichText, ScrollArea, Sense, Stroke as Line, StrokeKind, Ui};
use egui_phosphor::regular as icon;
use r3d_core::defs::{self, DefKind};
use r3d_core::reflect::seg;
use r3d_core::{DrawingLayer, Mode, PropDef, PropKind};

type Part = (&'static str, fn(&mut Cx, &mut Ui));
/// Everything there is to set, in the order of the sidebar of the canvas.
pub const TOOL: &[Part] = &[("Tool", settings), ("Colors", colors), ("Snapping", snapping)];
pub const LAYERS: &[Part] = &[("Layers", layers), ("Layer", layer), ("Mask", masks), ("Modifiers", modifiers), ("Effects", effects), ("Layer Time", timing)];
pub const STROKE: &[Part] = &[("Stroke", stroke), ("Shape", shape), ("Path Operators", operators), ("Arrange", arrange)];
pub const MOTION: &[Part] = &[("Motion Graphics", super::presets::panel)];
pub const PAPER: &[Part] = &[("Canvas", canvas), ("Onion Skin", onion)];

pub fn register() {
	for (t, f) in [TOOL, LAYERS, STROKE, MOTION].concat() {
		view3d::register_panel(Some(Mode::Draw), t, f);
		view3d::register_panel_if(Mode::Edit, t, |cx| active(cx).is_some(), f);
	}
	properties::register_panel("data", "Canvas", drawn, |cx, ui, _| canvas(cx, ui));
	properties::register_panel("data", "Onion Skin", drawn, |cx, ui, _| onion(cx, ui));
	properties::register_panel("data", "Layers", drawn, |cx, ui, _| layers(cx, ui));
	properties::register_panel("data", "Layer", drawn, |cx, ui, _| layer(cx, ui));
	properties::register_panel("data", "Mask", drawn, |cx, ui, _| masks(cx, ui));
	properties::register_panel("data", "Modifiers", drawn, |cx, ui, _| modifiers(cx, ui));
	properties::register_panel("data", "Effects", drawn, |cx, ui, _| effects(cx, ui));
	properties::register_panel("data", "Layer Time", drawn, |cx, ui, _| timing(cx, ui));
	properties::register_panel("data", "Stroke", drawn, |cx, ui, _| stroke(cx, ui));
	properties::register_panel("data", "Shape", drawn, |cx, ui, _| shape(cx, ui));
}
/// The panel is about the active drawing.
fn drawn(cx: &Cx, o: Option<Id<Object>>) -> bool {
	active(cx).is_some_and(|a| Some(a.0) == o)
}
pub fn show(cx: &mut Cx, ui: &mut Ui, l: &[Part]) {
	for (t, f) in l {
		panel(ui, t, true, |ui| f(cx, ui));
	}
}

// ---- small fields for settings that are not part of the document
fn slide(ui: &mut Ui, t: &str, v: &mut f32, lo: f64, hi: f64) -> bool {
	let mut x = *v as f64;
	let c = labelled(ui, tr(t), |ui, w| Num { min: Some(lo), max: Some(hi), ..Default::default() }.show(ui, &mut x, w)).0.changed();
	if c {
		*v = x as f32;
	}
	c
}
fn tick(ui: &mut Ui, t: &str, v: &mut bool) -> bool {
	crate::widgets::check(ui, v, tr(t)).changed()
}
fn list(l: &[(&str, &str)]) -> Vec<(String, String)> {
	l.iter().map(|x| (x.0.into(), x.1.into())).collect()
}
fn pick(ui: &mut Ui, t: &str, v: &mut String, l: &[(&str, &str)]) -> bool {
	let n = labelled(ui, tr(t), |ui, w| choice(ui, t, v, &list(l), w)).0.1;
	n.map(|n| *v = n).is_some()
}
fn buttons(cx: &mut Cx, ui: &mut Ui, l: &[(&str, &str, Json)]) {
	ui.horizontal_wrapped(|ui| {
		ui.spacing_mut().item_spacing = V2::splat(2.0);
		for (i, id, p) in l {
			let Some((label, doc, why)) = cx.s.reg.get(id).map(|c| (c.label, c.doc, c.available(&cx.s).err())) else { continue };
			let tip = p.as_object().and_then(|o| o.values().next()).map_or(String::new(), |v| format!(": {}", tr(&nice(v.as_str().unwrap_or("")))));
			let small = i.chars().count() == 1;
			let b = Button::new(RichText::new(if small { i.to_string() } else { tr(i).to_string() }).size(if small { 15.0 } else { 12.0 }));
			if ui.add_enabled(why.is_none(), if small { b.min_size(V2::splat(24.0)) } else { b }).on_hover_text(format!("{}{tip}\n{}", tr(label), tr(doc))).on_disabled_hover_text(why.unwrap_or_default()).clicked() {
				cx.run(id, p.clone());
			}
		}
	});
}
/// Fields for settings described by a definition, kept anywhere. Gives what was changed.
fn fields(ui: &mut Ui, d: &Def, now: &PropMap) -> Option<(String, Value)> {
	let all: PropMap = d.props.iter().map(|p| (p.name.clone(), now.get(&p.name).unwrap_or(&p.default).clone())).collect();
	let mut out = None;
	for p in d.props.iter().filter(|p| p.visible(&all)) {
		if let Some(v) = field(ui, p, &all[&p.name]) {
			out = Some((p.name.clone(), v));
		}
	}
	out
}
fn field(ui: &mut Ui, p: &PropDef, v: &Value) -> Option<Value> {
	let i = p.info();
	let label = tr(&i.label);
	match &i.kind {
		PropKind::Bool => {
			let mut b = v.as_bool().unwrap_or(false);
			crate::widgets::check(ui, &mut b, label).on_hover_text(tr(&i.desc)).changed().then_some(Value::Bool(b))
		}
		PropKind::Int | PropKind::Float => {
			let mut x = v.as_f64().unwrap_or(0.0);
			let r = labelled(ui, label, |ui, w| Num::of(&i).show(ui, &mut x, w)).0.on_hover_text(tr(&i.desc));
			r.changed().then(|| if i.kind == PropKind::Int { Value::Int(x as i64) } else { Value::Float(x) })
		}
		PropKind::Enum(l) => {
			let l: Vec<(String, String)> = l.iter().map(|x| (x.0.to_string(), x.1.to_string())).collect();
			labelled(ui, label, |ui, w| choice(ui, &p.name, v.as_str().unwrap_or(""), &l, w)).0.1.map(Value::Str)
		}
		PropKind::Vec(n) if i.color => labelled(ui, label, |ui, w| props::color(ui, v.vec4().to_array(), *n == 4, w)).0.1.map(|c| if *n == 4 { Value::Vec4(c.into()) } else { Value::Vec3(Vec3::new(c[0], c[1], c[2])) }),
		_ => None,
	}
}

// ---- tools
/// The tools in a row at the bottom of a page, and the colours of line and fill.
pub fn toolbar(cx: &mut Cx, ui: &mut Ui, all: Rect, at: Pos2) -> Rect {
	crate::widgets::pill(ui, "tools", at, egui::Align2::CENTER_BOTTOM, all, |ui| {
		ui.vertical(|ui| {
			ui.spacing_mut().item_spacing = V2::splat(2.0);
			// two rows when the page is narrow
			let n = if all.width() > TOOLS.len() as f32 * 28.0 + 80.0 { TOOLS.len() } else { TOOLS.len().div_ceil(2) };
			for (row, l) in TOOLS.chunks(n).enumerate() {
				ui.horizontal(|ui| {
					for t in l {
						if n == TOOLS.len() && matches!(t.0, "pen" | "drop") {
							crate::widgets::gap(ui);
						}
						let r = crate::widgets::icon_button(ui, t.1, cx.prefs.draw.tool == t.0);
						if r.clicked() {
							cx.prefs.draw.tool = t.0.into();
						}
						crate::widgets::tip(r, tr(t.2), t.3, tr(t.4));
					}
					if row > 0 || n == TOOLS.len() {
						both(cx, ui);
					}
				});
			}
		});
	})
}
fn both(cx: &mut Cx, ui: &mut Ui) {
	crate::widgets::gap(ui);
	let (r, s) = ui.allocate_exact_size(V2::splat(26.0), Sense::click());
	let st = &mut cx.prefs.draw;
	let (a, b) = (Rect::from_min_size(r.min, V2::splat(16.0)), Rect::from_min_size(r.min + V2::splat(9.0), V2::splat(16.0)));
	swatch(ui, b, st.fill);
	swatch(ui, a, st.line);
	if s.clicked() {
		std::mem::swap(&mut st.line, &mut st.fill);
	}
	crate::widgets::tip(s, tr("Line and Fill"), "", tr("The colours in use. A click swaps them"));
}
fn swatch(ui: &Ui, r: Rect, c: [f32; 4]) {
	let p = ui.painter();
	if c[3] < 1.0 {
		// see-through colours lie on a chequered ground
		for (i, k) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
			let h = r.size() * 0.5;
			p.rect_filled(Rect::from_min_size(r.min + V2::new(h.x * i as f32, h.y * k as f32), h), 0.0, if (i + k) % 2 == 0 { Color32::from_gray(200) } else { Color32::from_gray(120) });
		}
	}
	p.rect(r, 2.0, shown(c), Line::new(1.0, theme::BG), StrokeKind::Inside);
}
fn settings(cx: &mut Cx, ui: &mut Ui) {
	let t = super::work::tool(&cx.prefs.draw.tool);
	ui.label(RichText::new(format!("{}  {}", t.1, tr(t.2))).strong());
	ui.add_space(2.0);
	match t.0 {
		"pen" => {
			brushes(cx, ui);
			let st = &mut cx.prefs.draw;
			tick(ui, "Fill What Is Drawn", &mut st.pen_fill);
			tick(ui, "Behind the Rest", &mut st.behind);
			tick(ui, "Speed as Pressure", &mut st.speed);
			let flat = cx.sketch.pages.iter().all(|p| matches!(p.see, See::Flat(_)));
			if !flat {
				pick(ui, "Placement", &mut cx.prefs.draw.place, &[("plane", "Drawing Plane"), ("surface", "Surface"), ("cursor", "3D Cursor"), ("view", "View")]);
			}
		}
		"path" => {
			line_and_fill(cx, ui);
			tick(ui, "Behind the Rest", &mut cx.prefs.draw.behind);
		}
		"erase" => {
			let st = &mut cx.prefs.draw;
			pick(ui, "Mode", &mut st.eraser, &[("point", "Exact"), ("stroke", "Whole Strokes"), ("soft", "Soft")]);
			slide(ui, "Size", &mut st.eraser_size, 1.0, 500.0);
			if st.eraser == "soft" {
				slide(ui, "Strength", &mut st.eraser_strength, 0.0, 1.0);
			}
			tick(ui, "All Layers", &mut st.all_layers);
		}
		"fill" => {
			let st = &mut cx.prefs.draw;
			slide(ui, "Close Gaps", &mut st.gap, 0.0, 10.0);
			slide(ui, "Expand", &mut st.expand, -1.0, 1.0);
		}
		"shape" => {
			shapes(cx, ui);
			line_and_fill(cx, ui);
		}
		"text" => {
			let l = r3d_2d::text::font::families(&cx.s.doc);
			let mut f = cx.prefs.draw.font.clone();
			if labelled(ui, tr("Font"), |ui, w| font(ui, "font", &mut f, &l, w)).0 {
				cx.prefs.draw.font = f;
			}
			slide(ui, "Size", &mut cx.prefs.draw.text_size, 0.01, 1000.0);
			ui.label(RichText::new(tr("Click to type, drag for a column of text")).color(theme::DIM));
		}
		"callout" => {
			pick(ui, "Kind", &mut cx.prefs.draw.callout, &[("callout", "Callout"), ("badge", "Badge"), ("highlight", "Highlight"), ("dimension", "Dimension")]);
			let mut l: Vec<String> = c2::callout::LOOKS.iter().map(|s| s.to_string()).collect();
			if let Some(Value::Map(m)) = cx.s.doc.active_scene().props.get("callout_styles") {
				l.extend(m.keys().cloned());
			}
			let l: Vec<(String, String)> = l.into_iter().map(|n| (n.clone(), nice(&n))).collect();
			if let Some(n) = labelled(ui, tr("Look"), |ui, w| choice(ui, "look", &cx.prefs.draw.look, &l, w)).0.1 {
				if first(cx).is_some_and(|a| chosen(cx, a).is_some_and(|s| is_label(&s.kind))) {
					cx.run("callout.apply_style", json!({ "look": n }));
				}
				cx.prefs.draw.look = n;
			}
			buttons(cx, ui, &[("Arrange", "callout.arrange", json!({})), ("Animate", "callout.animate", json!({}))]);
			ui.label(RichText::new(tr("Drag from a thing in the scene to where its label goes")).color(theme::DIM));
		}
		"points" => {
			buttons(cx, ui, &[("Smooth", "stroke.set_handles", json!({ "kind": "auto" })), ("Sharp", "stroke.set_handles", json!({ "kind": "corner" })), ("Aligned", "stroke.set_handles", json!({ "kind": "aligned" }))]);
			buttons(cx, ui, &[("To Curves", "stroke.to_bezier", json!({})), ("To Points", "stroke.to_polyline", json!({})), ("Simplify", "stroke.simplify", json!({})), ("Smooth Line", "stroke.smooth", json!({})), ("Subdivide", "stroke.subdivide", json!({})), ("Split", "stroke.split", json!({}))]);
		}
		"rig" => {
			let mut arms: Vec<String> = cx.s.doc.objects.iter().filter(|o| o.1.data.is_some_and(|d| d.kind == r3d_core::DataKind::Armature)).map(|o| o.1.name.clone()).collect();
			arms.sort();
			crate::widgets::menu(ui, format!("{}  {}", icon::BONE, tr("Bind to Armature")), |ui| {
				if arms.is_empty() {
					ui.label(tr("There is no armature"));
				}
				for n in arms {
					if ui.button(&n).clicked() {
						cx.run("drawing.bind_armature", json!({ "armature": n }));
					}
				}
			});
			buttons(cx, ui, &[("Add Cage", "drawing.add_cage", json!({}))]);
			ui.label(RichText::new(tr("Click sets a pin. With automatic keys on, moving one is an animation")).color(theme::DIM));
		}
		_ => {
			arrange(cx, ui);
		}
	}
}
/// Looks of shapes and vector lines.
fn line_and_fill(cx: &mut Cx, ui: &mut Ui) {
	let st = &mut cx.prefs.draw;
	labelled(ui, "", |ui, _| {
		crate::widgets::check(ui, &mut st.use_line, tr("Line"));
		crate::widgets::check(ui, &mut st.use_fill, tr("Fill"));
	});
	if slide(ui, "Line Width", &mut st.line_width, 0.0, 100.0) {
		let (w, k) = (st.line_width, active(cx).and_then(|a| cx.s.doc.drawings.get(a.1)).map_or(1.0, unit));
		if first(cx).is_some() {
			cx.live(tr("Line Width"), "stroke.set", json!({ "line_width": num(w * k) }));
		}
	}
}
fn brushes(cx: &mut Cx, ui: &mut Ui) {
	ui.horizontal_wrapped(|ui| {
		ui.spacing_mut().item_spacing = V2::splat(2.0);
		for d in r3d_2d::pen::definitions() {
			if ui.selectable_label(cx.prefs.draw.brush == d.id, tr_in("Brush", &d.label)).on_hover_text(tr(&d.desc)).clicked() {
				cx.prefs.draw.brush = d.id.clone();
			}
		}
	});
	ui.add_space(3.0);
	let st = &mut cx.prefs.draw;
	let d = st.brush();
	let own = st.brushes.get(&d.id).cloned().unwrap_or_default();
	if let Some((n, v)) = fields(ui, &d, &own) {
		st.set_brush(&n, v);
	}
	if !own.is_empty() && ui.button(tr("Reset Brush")).clicked() {
		st.brushes.remove(&d.id);
	}
}
/// Shapes to choose from, with their outlines as pictures.
fn shapes(cx: &mut Cx, ui: &mut Ui) {
	let all = r3d_2d::shape::definitions();
	let l: Vec<_> = all.iter().filter(|d| d.id != "text" && d.category != "callout" && d.id != "image").collect();
	ui.horizontal_wrapped(|ui| {
		ui.spacing_mut().item_spacing = V2::splat(2.0);
		for d in l {
			let on = cx.prefs.draw.shape == d.id;
			let r = ui.add(Button::selectable(on, "").min_size(V2::splat(30.0)));
			outline(ui, r.rect.shrink(5.0), d);
			if r.on_hover_text(format!("{}\n{}", tr(&d.label), tr(&d.desc))).clicked() {
				cx.prefs.draw.shape = d.id.clone();
			}
		}
	});
}
/// The outline of a shape, worked out once.
fn outline(ui: &Ui, r: Rect, d: &Def) {
	type Lines = std::sync::Arc<Vec<(Vec<Vec2>, bool)>>;
	let id = egui::Id::unique(("shape outline", &d.id));
	let l: Lines = ui.data(|m| m.get_temp(id)).unwrap_or_else(|| {
		let s = c2::settled(&r3d_core::Stroke { kind: d.id.clone(), ..Default::default() });
		let mut l = Vec::new();
		if let Some((a, b)) = geo::tight(&s) {
			let (mid, k) = ((a + b).truncate() * 0.5, (b - a).max_element().max(1e-6));
			geo::each_line(&s, k * 0.01, &mut |x| l.push((x.p.iter().map(|p| (p.truncate() - mid) / k).collect(), x.closed)));
		}
		let l = std::sync::Arc::new(l);
		ui.data_mut(|m| m.insert_temp(id, Lines::clone(&l)));
		l
	});
	for (p, closed) in l.iter() {
		let p: Vec<Pos2> = p.iter().map(|p| r.center() + V2::new(p.x, -p.y) * r.width()).collect();
		let s = Line::new(1.3, ui.visuals().text_color());
		ui.painter().add(if *closed { egui::Shape::closed_line(p, s) } else { egui::Shape::line(p, s) });
	}
}
/// Font family with a search field. True when it was changed.
fn font(ui: &mut Ui, id: &str, v: &mut String, l: &[String], w: f32) -> bool {
	match props::pick_name(ui, id, v, l.to_vec(), w).1 {
		Some(n) => {
			*v = n.unwrap_or_default();
			true
		}
		None => false,
	}
}
fn snapping(cx: &mut Cx, ui: &mut Ui) {
	let st = &mut cx.prefs.draw;
	tick(ui, "Snap (hold Ctrl to invert)", &mut st.snap);
	tick(ui, "To the Grid", &mut st.snap_grid);
	tick(ui, "To Guides and the Canvas", &mut st.snap_guides);
	tick(ui, "To Other Strokes", &mut st.snap_shapes);
	tick(ui, "Show the Grid", &mut st.grid);
	slide(ui, "Grid Step", &mut st.grid_step, 0.001, 1000.0);
}

// ---- colours
/// A new colour for the line or the fill; what is selected takes it too.
fn paint(cx: &mut Cx, c: [f32; 4], fill: bool, live: bool) {
	let st = &mut cx.prefs.draw;
	if fill { st.fill = c } else { st.line = c }
	let tool = st.tool.clone();
	if matches!(tool.as_str(), "pen" | "fill" | "erase") {
		return;
	}
	let Some(a) = first(cx) else { return };
	// text is a fill, whatever is asked for
	let text = chosen(cx, a).is_some_and(|s| s.kind == "text");
	let p = json!({ if fill || text { "fill" } else { "color" }: color(c) });
	if live {
		cx.live(tr("Colour"), "stroke.set", p);
	} else {
		cx.run("stroke.set", p);
	}
}
fn colors(cx: &mut Cx, ui: &mut Ui) {
	let st = &cx.prefs.draw;
	let (line, fill) = (st.line, st.fill);
	ui.horizontal(|ui| {
		let w = (ui.available_width() - 30.0) * 0.5;
		for (c, f, t) in [(line, false, "Line"), (fill, true, "Fill")] {
			let (r, n) = props::color(ui, c, true, w - 4.0);
			r.on_hover_text(tr(t));
			if let Some(n) = n {
				paint(cx, n, f, true);
			}
		}
		if crate::widgets::icon_button(ui, icon::SWAP, false).on_hover_text(tr("Swap")).clicked() {
			let st = &mut cx.prefs.draw;
			std::mem::swap(&mut st.line, &mut st.fill);
		}
	});
	let recent = cx.prefs.draw.recent.clone();
	let all = c2::palette::palettes(&cx.s.doc);
	if !recent.is_empty() || !all.is_empty() {
		ui.label(RichText::new(tr("Click: line, right click: fill")).color(theme::DIM).size(11.0));
	}
	let cells = |cx: &mut Cx, ui: &mut Ui, l: &[[f32; 4]], own: Option<&str>| {
		let mut gone = None;
		ui.horizontal_wrapped(|ui| {
			ui.spacing_mut().item_spacing = V2::splat(2.0);
			for (i, c) in l.iter().enumerate() {
				let (r, s) = ui.allocate_exact_size(V2::splat(19.0), Sense::click());
				swatch(ui, r, *c);
				if s.hovered() {
					ui.painter().rect_stroke(r.expand(1.0), 3.0, Line::new(1.5, Color32::WHITE), StrokeKind::Inside);
				}
				let c8 = shown(*c);
				let s = s.on_hover_text(format!("#{:02x}{:02x}{:02x}", c8.r(), c8.g(), c8.b()));
				if s.clicked() && ui.input(|i| i.modifiers.alt) && own.is_some() {
					gone = Some(i);
				} else if s.clicked() || s.secondary_clicked() {
					paint(cx, *c, s.secondary_clicked(), false);
				}
			}
		});
		if let (Some(i), Some(n)) = (gone, own) {
			cx.run("palette.remove_color", json!({ "palette": n, "index": i }));
		}
	};
	cells(cx, ui, &recent, None);
	ui.add_space(4.0);
	// ---- palettes of the scene
	let mut now = cx.prefs.draw.palette.clone();
	if !all.contains_key(&now) {
		now = all.keys().next().cloned().unwrap_or_default();
	}
	ui.horizontal(|ui| {
		let mut names: Vec<(String, String)> = all.iter().map(|p| (p.0.clone(), p.0.clone())).collect();
		if names.is_empty() {
			names.push((String::new(), tr("No Palette").into()));
		}
		let w = (ui.available_width() - 104.0).max(50.0);
		if let Some(n) = choice(ui, "palette", &now, &names, w).1 {
			cx.prefs.draw.palette = n;
		}
		if crate::widgets::icon_button(ui, icon::PLUS, false).on_hover_text(tr("Keep the colour of the line")).clicked() {
			let c = color(cx.prefs.draw.line);
			if now.is_empty() { cx.run("palette.add", json!({ "name": "Palette", "colors": [c] })) } else { cx.run("palette.add_color", json!({ "palette": now, "color": c })) };
		}
		crate::widgets::menu(ui, icon::CARET_DOWN, |ui| {
			if ui.button(tr("New Palette")).clicked()
				&& let Some(r) = cx.run("palette.add", json!({ "name": "Palette" }))
			{
				cx.prefs.draw.palette = r["name"].as_str().unwrap_or("").into();
			}
			if ui.button(tr("Palette from Drawing")).clicked()
				&& let Some(r) = cx.run("palette.from_drawing", json!({}))
			{
				cx.prefs.draw.palette = r["name"].as_str().unwrap_or("").into();
			}
			if ui.add_enabled(!now.is_empty(), Button::new(tr("Delete Palette"))).clicked() {
				cx.run("palette.delete", json!({ "name": now }));
			}
		});
	});
	if let Some(p) = all.get_key_value(&now) {
		let l: Vec<[f32; 4]> = p.1.iter().map(|c| c.to_array()).collect();
		cells(cx, ui, &l, Some(p.0));
		if !l.is_empty() {
			ui.label(RichText::new(tr("Alt+click takes a colour out")).color(theme::DIM).size(11.0));
		}
	}
}

// ---- layers
struct Row {
	name: String,
	depth: usize,
	group: bool,
	open: bool,
}
/// Layers from top to bottom as they are listed, those in closed groups left out.
fn tree(d: &Drawing, closed: &rustc_hash::FxHashSet<String>) -> Vec<Row> {
	fn below(d: &Drawing, parent: &str, depth: usize, closed: &rustc_hash::FxHashSet<String>, out: &mut Vec<Row>) {
		if depth > 32 {
			return;
		}
		let known = |p: &str| d.layers.iter().any(|g| g.group && g.name == p);
		for l in d.layers.iter().rev().filter(|l| l.parent == parent || parent.is_empty() && !known(&l.parent)) {
			let open = !closed.contains(&l.name);
			out.push(Row { name: l.name.clone(), depth, group: l.group, open });
			if l.group && open {
				below(d, &l.name, depth + 1, closed, out);
			}
		}
	}
	let mut v = Vec::new();
	below(d, "", 0, closed, &mut v);
	v
}
#[derive(Clone, Copy, PartialEq)]
enum Drop {
	Above,
	Below,
	Into,
}
fn layers(cx: &mut Cx, ui: &mut Ui) {
	let Some((_, id)) = active(cx) else { return };
	let state = egui::Id::unique(("closed layer groups", id.idx));
	let mut closed: rustc_hash::FxHashSet<String> = ui.data(|m| m.get_temp(state)).unwrap_or_default();
	let l = tree(cx.s.doc.drawings.get(id).unwrap(), &closed);
	buttons(cx, ui, &[
		(icon::PLUS, "layer.add", json!({})),
		(icon::FOLDER_PLUS, "layer.group", json!({})),
		(icon::COPY, "layer.duplicate", json!({})),
		(icon::ARROW_UP, "layer.move", json!({ "by": 1 })),
		(icon::ARROW_DOWN, "layer.move", json!({ "by": -1 })),
		(icon::ARROW_LINE_DOWN, "layer.merge_down", json!({})),
		(icon::TRASH, "layer.delete", json!({})),
	]);
	ui.add_space(2.0);
	let drag = egui::Id::unique("dragged layer");
	let held: Option<String> = ui.data(|m| m.get_temp(drag));
	let mut target: Option<(String, Drop)> = None;
	let (pointer, up) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.any_released()));
	ui.spacing_mut().item_spacing.y = 1.0;
	for x in &l {
		let i = cx.s.doc.drawings.get(id).unwrap().layer_index(&x.name).unwrap();
		let k = cx.s.doc.drawings.get(id).unwrap().layers[i].clone_head();
		let on = cx.s.doc.drawings.get(id).unwrap().active_layer == x.name;
		let (r, resp) = ui.allocate_exact_size(V2::new(ui.available_width(), 21.0), Sense::click_and_drag());
		let p = ui.painter().clone();
		let back = if on { theme::TINT } else if resp.hovered() { theme::FIELD } else { theme::CARD };
		p.rect_filled(r, 3.0, back);
		let mut left = r.left() + 4.0 + x.depth as f32 * 11.0;
		let dim = if k.visible { theme::TEXT } else { theme::DIM };
		let cell = |ui: &Ui, x: f32, key: &str, t: &str, c: Color32, tip: &str| {
			let q = Rect::from_center_size(Pos2::new(x, r.center().y), V2::new(17.0, 19.0));
			let s = ui.interact(q, resp.id.with(key), Sense::click());
			ui.painter().text(q.center(), Align2::CENTER_CENTER, t, FontId::proportional(13.5), if s.hovered() { Color32::WHITE } else { c });
			let hit = s.clicked();
			s.on_hover_text(tr(tip));
			hit
		};
		if x.group {
			if cell(ui, left + 5.0, "open", if x.open { icon::CARET_DOWN } else { icon::CARET_RIGHT }, theme::DIM, "Show what is inside") && !closed.remove(&x.name) {
				closed.insert(x.name.clone());
			}
			left += 13.0;
		}
		let mut right = r.right() - 11.0;
		let path = format!("{}/{}", cx.s.doc.path_of(id.into()), r3d_2d::keys::layer(&x.name));
		for (key, now, a, b, tip) in [("visible", k.visible, icon::EYE, icon::EYE_SLASH, "Show"), ("locked", k.locked, icon::LOCK, icon::LOCK_OPEN, "Lock"), ("solo", k.solo, icon::STAR, "", "Show only this"), ("mask_only", k.mask_only, icon::MASK_HAPPY, "", "Only a mask")] {
			// what is seldom used shows when it is on or the pointer is near
			let rare = matches!(key, "solo" | "mask_only");
			if rare && !now && !(key == "solo" && resp.hovered()) {
				continue;
			}
			let on = if key == "visible" { !now } else { now };
			if cell(ui, right, key, if now || b.is_empty() { a } else { b }, if on { theme::ACTIVE } else { theme::DIM }, tip) {
				cx.run("prop.set", json!({ "path": format!("{path}/{key}"), "value": !now }));
			}
			right -= 18.0;
		}
		let mut more = String::new();
		if k.opacity < 0.995 {
			more += &format!(" {:.0}%", k.opacity * 100.0);
		}
		if k.blend != r3d_core::BlendMode::Normal {
			more += &format!(" {}", tr(&nice(&props_name(&k.blend))));
		}
		if !k.masks.is_empty() {
			more += &format!(" {}", icon::INTERSECT);
		}
		if !k.modifiers.is_empty() {
			more += &format!(" {}", icon::WRENCH);
		}
		if !k.effects.is_empty() {
			more += &format!(" {}", icon::SPARKLE);
		}
		let g = p.text(Pos2::new(right + 6.0, r.center().y), Align2::RIGHT_CENTER, more, FontId::proportional(10.5), theme::DIM);
		let room = Rect::from_min_max(Pos2::new(left, r.top()), Pos2::new(g.left() - 3.0, r.bottom()));
		let mut editing = cx.sketch.rename.take();
		if let Some((n, text)) = editing.as_mut().filter(|e| e.0 == x.name) {
			let e = ui.put(room, egui::TextEdit::singleline(text));
			if !e.has_focus() && !e.lost_focus() {
				e.request_focus();
			}
			if e.lost_focus() {
				if !ui.input(|i| i.key_pressed(egui::Key::Escape)) && !text.is_empty() && text != n {
					cx.run("layer.rename", json!({ "layers": [n.clone()], "name": text.clone() }));
				}
				editing = None;
			}
		} else {
			let t = if x.group { format!("{} {}", icon::FOLDER, x.name) } else { x.name.clone() };
			p.with_clip_rect(room.intersect(ui.clip_rect())).text(Pos2::new(left, r.center().y), Align2::LEFT_CENTER, t, FontId::proportional(12.5), dim);
		}
		cx.sketch.rename = editing;
		if resp.double_clicked() {
			cx.sketch.rename = Some((x.name.clone(), x.name.clone()));
		} else if resp.clicked() && !on {
			cx.run("layer.activate", json!({ "layers": [x.name] }));
		}
		if resp.drag_started() {
			ui.data_mut(|m| m.insert_temp(drag, x.name.clone()));
		}
		resp.right_menu(|ui| {
			if !on {
				cx.run("layer.activate", json!({ "layers": [x.name] }));
			}
			ScrollArea::vertical().max_height(560.0).show(ui, |ui| crate::menus::menu(cx, ui, "Layer"));
		});
		if let (Some(h), Some(q)) = (&held, pointer.filter(|q| r.expand2(V2::new(0.0, 0.5)).contains(*q)))
			&& *h != x.name
		{
			let y = (q.y - r.top()) / r.height();
			let d = if x.group && (0.28..0.72).contains(&y) { Drop::Into } else if y < 0.5 { Drop::Above } else { Drop::Below };
			match d {
				Drop::Into => {
					p.rect_stroke(r, 3.0, Line::new(1.5, theme::ACTIVE), StrokeKind::Inside);
				}
				_ => {
					p.hline(r.x_range(), if d == Drop::Above { r.top() } else { r.bottom() }, Line::new(2.0, theme::ACTIVE));
				}
			}
			target = Some((x.name.clone(), d));
		}
	}
	if let Some(h) = held {
		ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
		if up {
			ui.data_mut(|m| m.remove::<String>(drag));
			match target {
				Some((t, Drop::Into)) => {
					cx.run("layer.move", json!({ "layers": [h], "parent": t }));
				}
				// the list runs from top to bottom: above here is above in the picture
				Some((t, d)) => {
					cx.run("layer.move", json!({ "layers": [h], if d == Drop::Above { "above" } else { "below" }: t }));
				}
				None => {}
			}
		}
	}
	ui.data_mut(|m| m.insert_temp(state, closed));
	if l.is_empty() {
		ui.label(RichText::new(tr("The first stroke makes a layer")).color(theme::DIM));
	}
}
fn props_name(b: &r3d_core::BlendMode) -> String {
	r3d_core::reflect::Reflect::value(b).as_str().unwrap_or("").to_string()
}
/// What the list shows of a layer, without its drawings.
struct Head {
	visible: bool,
	locked: bool,
	solo: bool,
	mask_only: bool,
	opacity: f32,
	blend: r3d_core::BlendMode,
	masks: Vec<String>,
	modifiers: Vec<()>,
	effects: Vec<()>,
}
trait CloneHead {
	fn clone_head(&self) -> Head;
}
impl CloneHead for DrawingLayer {
	fn clone_head(&self) -> Head {
		Head { visible: self.visible, locked: self.locked, solo: self.solo, mask_only: self.mask_only, opacity: self.opacity, blend: self.blend, masks: self.masks.clone(), modifiers: vec![(); self.modifiers.len()], effects: vec![(); self.effects.len()] }
	}
}
/// The active layer: its number, name and property path.
fn current(cx: &Cx) -> Option<(usize, String, String)> {
	let (_, id) = active(cx)?;
	let d = cx.s.doc.drawings.get(id)?;
	let i = d.layer_index(&d.active_layer).or(d.layers.len().checked_sub(1))?;
	let n = d.layers[i].name.clone();
	let p = format!("{}/{}", cx.s.doc.path_of(id.into()), r3d_2d::keys::layer(&n));
	Some((i, n, p))
}
fn none(ui: &mut Ui, t: &str) {
	ui.label(RichText::new(tr(t)).color(theme::DIM));
}
fn layer(cx: &mut Cx, ui: &mut Ui) {
	let Some((_, _, p)) = current(cx) else { return none(ui, "There is no layer yet") };
	rows(cx, ui, &p, &["opacity", "blend", "tint", "tint_factor", "use_onion_skin"]);
	crate::widgets::fold(tr("Transform")).id_salt("layer place").show(ui, |ui| {
		rows(cx, ui, &p, &["location", "rotation", "scale", "pivot", "depth", "follow", "follow_bone"]);
	});
}
fn masks(cx: &mut Cx, ui: &mut Ui) {
	let (Some((i, n, p)), Some((_, id))) = (current(cx), active(cx)) else { return none(ui, "There is no layer yet") };
	let d = cx.s.doc.drawings.get(id).unwrap();
	let own = d.layers[i].masks.clone();
	let rest: Vec<String> = d.layers.iter().rev().map(|l| l.name.clone()).filter(|x| *x != n && !own.contains(x)).collect();
	crate::widgets::menu(ui, format!("{}  {}", icon::PLUS, tr("Show Only Where")), |ui| {
		for x in rest {
			if ui.button(&x).clicked() {
				cx.run("layer.mask", json!({ "layers": [n], "by": [x] }));
			}
		}
	});
	for m in &own {
		ui.horizontal(|ui| {
			ui.label(m);
			ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
				if crate::widgets::small_icon(ui, icon::X, false).on_hover_text(tr("Remove")).clicked() {
					cx.run("layer.mask", json!({ "layers": [n], "by": [m], "remove": true }));
				}
			});
		});
	}
	rows(cx, ui, &p, if own.is_empty() { &["mask_only"] } else { &["invert_mask", "mask_luma", "mask_only"] });
}
fn timing(cx: &mut Cx, ui: &mut Ui) {
	let Some((i, _, p)) = current(cx) else { return none(ui, "There is no layer yet") };
	let Some(l) = active(cx).and_then(|a| cx.s.doc.drawings.get(a.1)).map(|d| (d.layers[i].use_time, d.layers[i].time_loop)) else { return };
	rows(cx, ui, &p, &["use_time"]);
	if l.0 {
		rows(cx, ui, &p, &["time"]);
		return;
	}
	rows(cx, ui, &p, &["time_offset", "time_scale", "time_loop"]);
	if l.1 != r3d_core::LoopMode::None {
		rows(cx, ui, &p, &["loop_start", "loop_end"]);
	}
}
/// Definitions to add, by category.
fn def_list(ui: &mut Ui, title: &str, k: DefKind, keep: fn(&Def) -> bool) -> Option<String> {
	let mut hit = None;
	crate::widgets::menu(ui, format!("{}  {}", icon::PLUS, tr(title)), |ui| {
		ScrollArea::vertical().max_height(520.0).show(ui, |ui| {
			for d in defs::list(k).iter().filter(|d| keep(d)) {
				if ui.button(tr(&d.label)).on_hover_text(tr(&d.desc)).clicked() {
					hit = Some(d.id.clone());
					ui.close();
				}
			}
		});
	});
	hit
}
fn modifiers(cx: &mut Cx, ui: &mut Ui) {
	let Some((_, n, p)) = current(cx) else { return none(ui, "There is no layer yet") };
	if let Some(k) = def_list(ui, "Add Modifier", DefKind::Modifier, |d| r3d_2d::modify::known(&d.id)) {
		cx.run("layer.add_modifier", json!({ "layers": [n], "kind": k }));
	}
	stack(cx, ui, &format!("{p}/modifiers"), DefKind::Modifier, &n);
}
fn effects(cx: &mut Cx, ui: &mut Ui) {
	let Some((_, n, p)) = current(cx) else { return none(ui, "There is no layer yet") };
	if let Some(k) = def_list(ui, "Add Effect", DefKind::Effect, |_| true) {
		cx.run("layer.add_effect", json!({ "layers": [n], "kind": k }));
	}
	stack(cx, ui, &format!("{p}/effects"), DefKind::Effect, &n);
}
/// Modifiers, effects or operators one below the other. `layer`: whose they are; empty for those of a stroke.
fn stack(cx: &mut Cx, ui: &mut Ui, base: &str, k: DefKind, layer: &str) {
	let n = cx.s.doc.describe(base).map_or(0, |l| l.len());
	let text = |cx: &Cx, p: &str| cx.s.doc.get_value(p).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
	for i in 0..n {
		let p = format!("{base}/{i}");
		let (name, kind) = (text(cx, &format!("{p}/name")), text(cx, &format!("{p}/kind")));
		let d = defs::def(k, &kind);
		egui::Frame::new().fill(theme::CARD).corner_radius(4).inner_margin(egui::Margin::symmetric(5, 3)).show(ui, |ui| {
			ui.set_width(ui.available_width());
			let id = ui.scope_id().with((base, &name));
			let mut open = ui.data(|d| d.get_temp(id)).unwrap_or(true);
			ui.horizontal(|ui| {
				ui.spacing_mut().item_spacing.x = 2.0;
				if ui.add(Button::new(if open { icon::CARET_DOWN } else { icon::CARET_RIGHT }).frame(false)).clicked() {
					open = !open;
					ui.data_mut(|d| d.insert_temp(id, open));
				}
				let r = ui.label(&name);
				if let Some(d) = &d {
					r.on_hover_text(format!("{}\n{}", tr(&d.label), tr(&d.desc)));
				}
				ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
					ui.spacing_mut().item_spacing.x = 1.0;
					if crate::widgets::icon_button(ui, icon::X, false).on_hover_text(tr("Remove")).clicked() {
						if layer.is_empty() { cx.run("stroke.remove_operator", json!({ "name": name })) } else { cx.run("layer.remove_item", json!({ "layers": [layer], "name": name })) };
					}
					if !layer.is_empty() {
						for (t, to, ok) in [(icon::CARET_DOWN, i + 1, i + 1 < n), (icon::CARET_UP, i.wrapping_sub(1), i > 0)] {
							if ui.add_enabled(ok, Button::new(t)).clicked() {
								cx.run("layer.move_item", json!({ "layers": [layer], "name": name, "index": to }));
							}
						}
					}
					let q = format!("{p}/show_viewport");
					let on = cx.s.doc.get_value(&q).ok().and_then(|v| v.as_bool()).unwrap_or(true);
					if ui.selectable_label(on, if on { icon::EYE } else { icon::EYE_SLASH }).on_hover_text(tr("Viewport")).clicked() {
						cx.run("prop.set", json!({ "path": q, "value": !on }));
					}
				});
			});
			if open {
				match &d {
					Some(d) => {
						params(cx, ui, &format!("{p}/params"), d);
					}
					None => {
						ui.colored_label(theme::ERROR, format!("{} {kind}", icon::WARNING));
					}
				}
			}
		});
	}
}

// ---- the selected stroke
fn is_label(kind: &str) -> bool {
	r3d_2d::shape::def(kind).is_some_and(|d| d.category == "callout")
}
fn chosen(cx: &Cx, a: (usize, usize, usize)) -> Option<&r3d_core::Stroke> {
	cx.s.doc.drawings.get(active(cx)?.1)?.layers.get(a.0)?.frames.get(a.1)?.strokes.get(a.2)
}
/// Paths of all selected strokes, the topmost first.
fn all_chosen(cx: &mut Cx) -> Vec<String> {
	let Some((_, id)) = active(cx) else { return Vec::new() };
	let t = cx.time();
	let d = cx.s.doc.drawings.get(id).unwrap();
	let mut out = Vec::new();
	for (i, l) in d.layers.iter().enumerate().rev().filter(|(_, l)| !l.group && !l.locked && eval::shows(d, l)) {
		if let Some((f, _)) = eval::drawing_at(l, t) {
			out.extend(l.frames[f].strokes.iter().enumerate().rev().filter(|s| s.1.selected).take(500).map(|s| path_of(&cx.s.doc, id, (i, f, s.0))));
		}
	}
	out
}
/// Rows for the first selected stroke; what is changed goes to all others too.
fn shared(cx: &mut Cx, ui: &mut Ui, l: &[String], names: &[&str]) {
	for n in names {
		if rows(cx, ui, &l[0], &[n])
			&& let Ok(v) = cx.s.doc.get_value(&format!("{}/{n}", l[0]))
		{
			for p in &l[1..] {
				cx.set(&format!("{p}/{n}"), &v);
			}
		}
	}
}
fn stroke(cx: &mut Cx, ui: &mut Ui) {
	let l = all_chosen(cx);
	let Some(s) = first(cx).and_then(|a| chosen(cx, a)) else { return none(ui, "Nothing is selected") };
	let (line, fill, plain) = (s.stroke, s.fill, s.kind != "text");
	ui.label(RichText::new(if l.len() > 1 { trf("{} strokes", &[&l.len()]) } else if s.name.is_empty() { tr("Stroke").into() } else { s.name.clone() }).strong());
	shared(cx, ui, &l, &["alpha", "stroke"]);
	if line {
		shared(cx, ui, &l, &["stroke_color", "width", "hardness", "cap", "join"]);
		gradient(cx, ui, &l, false);
	}
	shared(cx, ui, &l, &["fill"]);
	if fill {
		shared(cx, ui, &l, &["fill_color"]);
		gradient(cx, ui, &l, true);
		if plain {
			shared(cx, ui, &l, &["fill_rule"]);
		}
	}
	crate::widgets::fold(tr("Line")).id_salt("line more").show(ui, |ui| shared(cx, ui, &l, &["trim_start", "trim_end", "trim_offset", "miter_limit", "dash_offset", "cyclic"]));
	crate::widgets::fold(tr("Transform")).id_salt("stroke place").show(ui, |ui| {
		rows(cx, ui, &l[0], &["name", "location", "rotation", "scale", "pivot"]);
	});
}
/// Kind and stops of what paints a line or an area.
fn gradient(cx: &mut Cx, ui: &mut Ui, l: &[String], fill: bool) {
	let p = format!("{}/{}", l[0], if fill { "fill_paint" } else { "stroke_paint" });
	let kind = cx.s.doc.get_value(&format!("{p}/kind")).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
	let o = list(&[("solid", "Solid"), ("linear", "Linear"), ("radial", "Radial"), ("conic", "Conic")]);
	let n = labelled(ui, tr("Gradient"), |ui, w| choice(ui, ("gradient", fill), &kind, &o, w)).0.1;
	if let Some(n) = n {
		let key = if fill { "gradient" } else { "line_gradient" };
		let st = &cx.prefs.draw;
		let (a, b) = if fill { (st.fill, st.line) } else { (st.line, st.fill) };
		if n == "solid" {
			cx.run("prop.set", json!({ "path": format!("{p}/kind"), "value": "solid" }));
		} else if kind == "solid" {
			cx.run("stroke.set", json!({ key: { "kind": n, "stops": [{ "position": 0.0, "color": color(a) }, { "position": 1.0, "color": color(b) }] } }));
		} else {
			cx.run("prop.set", json!({ "path": format!("{p}/kind"), "value": n }));
		}
	}
	if matches!(kind.as_str(), "linear" | "radial" | "conic") {
		let n = cx.s.doc.describe(&format!("{p}/stops")).map_or(0, |l| l.len());
		for i in 0..n {
			let (a, b) = (format!("{p}/stops/{i}/color"), format!("{p}/stops/{i}/position"));
			let c = cx.s.doc.get_value(&a).map(|v| v.vec4().to_array()).unwrap_or_default();
			let mut x = cx.s.doc.get_value(&b).ok().and_then(|v| v.as_f64()).unwrap_or(0.0);
			ui.horizontal(|ui| {
				let w = ui.available_width() * 0.5 - 4.0;
				if let Some(c) = props::color(ui, c, true, w).1 {
					cx.set(&a, &Value::Vec4(c.into()));
				}
				if (Num { min: Some(0.0), max: Some(1.0), ..Default::default() }).show(ui, &mut x, w).changed() {
					cx.set(&b, &Value::Float(x));
				}
			});
		}
		rows(cx, ui, &p, &["start", "end", "spread", "mix"]);
	}
}
/// Settings of a live shape, a text or a label.
fn shape(cx: &mut Cx, ui: &mut Ui) {
	let Some(a) = first(cx) else { return none(ui, "Nothing is selected") };
	let l = all_chosen(cx);
	let (kind, had) = { let s = chosen(cx, a).unwrap(); (s.kind.clone(), s.params.clone()) };
	let Some(d) = r3d_2d::shape::def(&kind) else { return none(ui, "The stroke is made of points") };
	ui.label(RichText::new(tr(&d.label)).strong());
	let layer = active(cx).and_then(|x| cx.s.doc.drawings.get(x.1)).map(|d| d.layers[a.0].name.clone()).unwrap_or_default();
	if d.prop("text").is_some() {
		// words have room of their own
		let mut t = d.get(&had, "text").as_str().unwrap_or("").to_string();
		if ui.add(egui::TextEdit::multiline(&mut t).desired_rows(2).desired_width(f32::INFINITY)).changed() {
			let id = if kind == "text" { "text.set" } else { "shape.set" };
			cx.live(tr("Edit Text"), id, if kind == "text" { json!({ "layer": layer, "strokes": [a.2], "text": t }) } else { json!({ "layer": layer, "strokes": [a.2], "params": { "text": t } }) });
		}
	}
	let mut rest = (*d).clone();
	rest.props.retain(|p| p.name != "text" && p.name != "font");
	if d.prop("font").is_some() {
		let l = r3d_2d::text::font::families(&cx.s.doc);
		let mut f = d.get(&had, "font").as_str().unwrap_or("").to_string();
		if labelled(ui, tr("Font"), |ui, w| font(ui, "font", &mut f, &l, w)).0 {
			cx.run("shape.set", json!({ "layer": layer, "strokes": [a.2], "params": { "font": f } }));
		}
	}
	if params(cx, ui, &format!("{}/params", l[0]), &rest) && l.len() > 1 {
		// the same change for all others of this kind
		let new = chosen(cx, a).map(|s| s.params.clone()).unwrap_or_default();
		for (n, v) in new.iter().filter(|(n, v)| had.get(*n) != Some(v)) {
			for p in &l[1..] {
				if cx.s.doc.get_value(&format!("{p}/kind")).is_ok_and(|k| k.as_str() == Some(&kind)) {
					cx.set(&format!("{p}/params/{}", seg(n)), v);
				}
			}
		}
	}
	if kind == "text" {
		buttons(cx, ui, &[("Animate", "text.animate", json!({})), ("Count Up", "text.count", json!({}))]);
	}
	buttons(cx, ui, &[("Make Plain", "stroke.bake", json!({}))]);
}
fn operators(cx: &mut Cx, ui: &mut Ui) {
	let l = all_chosen(cx);
	let Some(p) = l.first() else { return none(ui, "Nothing is selected") };
	if let Some(k) = def_list(ui, "Add Path Operator", DefKind::Modifier, |d| r3d_2d::modify::known(&d.id)) {
		cx.run("stroke.add_operator", json!({ "kind": k }));
	}
	stack(cx, ui, &format!("{p}/modifiers"), DefKind::Modifier, "");
}
fn arrange(cx: &mut Cx, ui: &mut Ui) {
	let to = |v: &str| json!({ "to": v });
	buttons(cx, ui, &[
		(icon::ALIGN_LEFT, "stroke.align", to("left")),
		(icon::ALIGN_CENTER_HORIZONTAL, "stroke.align", to("center")),
		(icon::ALIGN_RIGHT, "stroke.align", to("right")),
		(icon::ALIGN_TOP, "stroke.align", to("top")),
		(icon::ALIGN_CENTER_VERTICAL, "stroke.align", to("middle")),
		(icon::ALIGN_BOTTOM, "stroke.align", to("bottom")),
	]);
	buttons(cx, ui, &[("Distribute", "stroke.distribute", json!({})), ("To Front", "stroke.order", to("front")), ("Forward", "stroke.order", to("forward")), ("Backward", "stroke.order", to("backward")), ("To Back", "stroke.order", to("back"))]);
	let op = |v: &str| json!({ "op": v });
	buttons(cx, ui, &[(icon::UNITE, "stroke.boolean", op("union")), (icon::SUBTRACT, "stroke.boolean", op("subtract")), (icon::INTERSECT, "stroke.boolean", op("intersect")), (icon::EXCLUDE, "stroke.boolean", op("exclude"))]);
	buttons(cx, ui, &[("Join", "stroke.join", json!({})), ("Close", "stroke.close", json!({})), ("Outline", "stroke.outline", json!({})), ("Offset", "stroke.offset", json!({}))]);
}

// ---- the drawing itself
fn canvas(cx: &mut Cx, ui: &mut Ui) {
	let Some((_, id)) = active(cx) else { return };
	let p = cx.s.doc.path_of(id.into());
	let screen = cx.s.doc.drawings.get(id).unwrap().screen_space;
	rows(cx, ui, &p, &["paper", "screen_space"]);
	if screen {
		rows(cx, ui, &p, &["canvas"]);
	} else {
		rows(cx, ui, &p, &["in_front", "shading", "flat_lines"]);
	}
	rows(cx, ui, &p, &["screen_mixing"]);
}
fn onion(cx: &mut Cx, ui: &mut Ui) {
	let Some((_, id)) = active(cx) else { return };
	let p = cx.s.doc.path_of(id.into());
	rows(cx, ui, &p, &["onion_before", "onion_after", "onion_color_before", "onion_color_after", "onion_opacity"]);
}
