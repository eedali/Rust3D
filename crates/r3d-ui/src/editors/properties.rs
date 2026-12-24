//! Everything that can be set about the scene and the active object, in tabs.
use super::Editor;
use super::nodes::{Thumbs, panels};
use crate::cx::Cx;
use crate::i18n::{tr, tr_in, trf};
use crate::props::{self, panel, rows};
use crate::theme::{self, ACCENT, DIM, TEXT};
use crate::widgets;
use egui::{Align2, FontId, RichText, ScrollArea, Sense, Ui, Vec2, pos2};
use egui_phosphor::regular as icon;
use r3d_core::{Constraint, DataKind, DefKind, Id, Mode, Object, RotationMode, attr, defs};
use serde_json::{Value as Json, json};

/// The three questions it answers: what about the thing that is chosen, what about the tool, what about the scene.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
	Thing,
	Tool,
	Scene,
}
fn part_of(tab: &str) -> Part {
	match tab {
		"tool" => Part::Tool,
		"render" | "output" | "scene" | "world" => Part::Scene,
		_ => Part::Thing,
	}
}
pub struct Properties {
	tab: String,
	/// what was open last in the part of the thing and in that of the scene
	last: [String; 2],
	pinned: Option<Id<Object>>,
	thumbs: Thumbs,
	/// brushes bring their settings to the front, and take them away again
	mode: Option<Mode>,
	loaded: bool,
}
impl Default for Properties {
	fn default() -> Self {
		Properties { tab: "object".into(), last: ["object".into(), "render".into()], pinned: None, thumbs: Thumbs::default(), mode: None, loaded: false }
	}
}
/// Tabs and panels other parts add: tab, title, condition, content.
pub type Panel = fn(&mut Cx, &mut Ui, Option<Id<Object>>);
static MORE: parking_lot::RwLock<Vec<(&'static str, &'static str, fn(&Cx, Option<Id<Object>>) -> bool, Panel)>> = parking_lot::RwLock::new(Vec::new());
/// `tab` is one of render, output, scene, world, object, modifiers, constraints, physics, bone, data, material.
pub fn register_panel(tab: &'static str, title: &'static str, when: fn(&Cx, Option<Id<Object>>) -> bool, f: Panel) {
	let mut l = MORE.write();
	l.retain(|m| (m.0, m.1) != (tab, title));
	l.push((tab, title, when, f));
}

impl Properties {
	fn open(&mut self, tab: &str) {
		match part_of(&self.tab) {
			Part::Thing => self.last[0].clone_from(&self.tab),
			Part::Scene => self.last[1].clone_from(&self.tab),
			Part::Tool => {}
		}
		self.tab = tab.into();
	}
	/// A mode that works with a brush is about the brush.
	fn follow(&mut self, m: Mode) {
		let old = self.mode.replace(m);
		let brush = |m: Mode| m == Mode::Draw || super::brush::kit(m).is_some();
		let old = old.unwrap_or(if self.loaded { m } else { Mode::Object });
		if brush(m) && !brush(old) && self.tab != "tool" {
			self.open("tool");
		} else if !brush(m) && brush(old) && self.tab == "tool" {
			self.tab.clone_from(&self.last[0].clone());
		}
	}
}
impl Editor for Properties {
	fn ui(&mut self, cx: &mut Cx, ui: &mut Ui) {
		self.follow(cx.s.mode);
		let o = self.pinned.filter(|o| cx.s.doc.objects.get(*o).is_some()).or(cx.active());
		let data = o.and_then(|o| cx.s.doc.objects.get(o)).and_then(|o| o.data);
		let solid = data.is_some_and(|d| matches!(d.kind, DataKind::Mesh | DataKind::Curve | DataKind::Text | DataKind::Hair | DataKind::Volume | DataKind::Drawing));
		let mut things = Vec::new();
		if o.is_some() {
			things.push(("object", icon::CUBE, "Object".to_string()));
			if solid || data.is_some_and(|d| d.kind == DataKind::Lattice) {
				things.push(("modifiers", icon::WRENCH, "Modifiers".into()));
			}
			if solid {
				things.push(("material", icon::SPHERE, "Material".into()));
			}
			if let Some(d) = data {
				things.push(("data", super::outliner::kind_icon(d.kind), format!("{:?}", d.kind)));
			}
			if super::rig_panels::has_bone(cx, o) {
				things.push(("bone", icon::BONE, "Bone".into()));
			}
			things.push(("constraints", icon::LINK, "Constraints".into()));
			things.push(("physics", icon::ATOM, "Physics".into()));
		}
		let scenes = [("render", icon::CAMERA, "Render"), ("output", icon::EXPORT, "Output"), ("scene", icon::FILM_SLATE, "Scene"), ("world", icon::GLOBE_HEMISPHERE_WEST, "World")].map(|t| (t.0, t.1, t.2.to_string()));
		if let Some(t) = cx.pick_tab.clone().or(cx.turn_to.take().map(String::from)) {
			self.open(&t);
		}
		// what was chosen comes back as soon as something has it again
		let part = part_of(&self.tab);
		let tab = if part != Part::Thing || things.iter().any(|t| t.0 == self.tab) { self.tab.clone() } else { "object".into() };
		// ---- which part
		let mut hit = None;
		egui::Frame::new().fill(theme::HEADER).inner_margin(egui::Margin { left: 6, right: 6, top: 0, bottom: 0 }).show(ui, |ui| {
			ui.set_width(ui.available_width());
			ui.horizontal(|ui| {
				ui.spacing_mut().item_spacing.x = 0.0;
				let l = [(Part::Thing, tr("Selection").to_string()), (Part::Tool, tr("Tool").to_string()), (Part::Scene, tr("Scene").to_string())];
				hit = widgets::tabs(ui, part, &l, 34.0);
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
					widgets::pane_dots(ui);
				});
			});
		});
		match hit {
			Some(Part::Thing) => self.open(&self.last[0].clone()),
			Some(Part::Tool) => self.open("tool"),
			Some(Part::Scene) => self.open(&self.last[1].clone()),
			None => {}
		}
		let pad = egui::Margin { left: 10, right: 10, top: 8, bottom: 0 };
		if part == Part::Thing && o.is_none() {
			widgets::empty(ui, icon::CURSOR_CLICK, tr("Nothing is selected"), tr("Click something in the view or in the list of the scene"));
			return;
		}
		// ---- what it is about, and its sides
		egui::Frame::new().inner_margin(if part == Part::Tool { egui::Margin::ZERO } else { pad }).show(ui, |ui| {
			ui.set_width(ui.available_width());
			ui.spacing_mut().item_spacing.y = 6.0;
			if let Some(o) = o.filter(|_| part == Part::Thing) {
				let x = cx.s.doc.objects.get(o).unwrap();
				let (mut name, sign) = (x.name.clone(), x.data.map_or(icon::CROSSHAIR_SIMPLE, |d| super::outliner::kind_icon(d.kind)));
				ui.horizontal(|ui| {
					ui.spacing_mut().item_spacing.x = 4.0;
					let (r, _) = ui.allocate_exact_size(Vec2::new(18.0, 24.0), Sense::hover());
					ui.painter().text(r.center(), Align2::CENTER_CENTER, sign, FontId::proportional(16.0), ACCENT);
					let (r, new) = props::name(ui, &format!("name-{}", o.idx), &mut name, ui.available_width() - 28.0);
					r.on_hover_text(tr("Name. Click to change it."));
					if new && !name.trim().is_empty() {
						let target = cx.path(o);
						cx.run("data.rename", json!({ "target": target, "name": name }));
					}
					let on = self.pinned.is_some();
					let r = widgets::icon_button(ui, icon::PUSH_PIN, on);
					if widgets::tip(r, tr("Keep showing this object"), "", tr("Whatever is selected next, this one stays here")).clicked() {
						self.pinned = if on { None } else { Some(o) };
					}
				});
			}
			let l: &[(&str, &str, String)] = match part {
				Part::Thing => &things,
				Part::Scene => &scenes,
				Part::Tool => &[],
			};
			if let Some(t) = sides(ui, &tab, l) {
				self.open(t);
			}
		});
		egui::CentralPanel::default().frame(egui::Frame::new().fill(theme::PANEL).inner_margin(egui::Margin { left: 10, right: 4, top: 8, bottom: 0 })).show(ui, |ui| {
			ScrollArea::vertical().id_salt(&tab).auto_shrink(false).show(ui, |ui| {
				ui.set_width(ui.available_width() - 6.0);
				ui.spacing_mut().item_spacing.y = 5.0;
				match tab.as_str() {
					"tool" => {
						super::view3d::tool_panels(cx, ui);
						ui.add_space(30.0);
						return;
					}
					"render" => render(cx, ui),
					"output" => output(cx, ui),
					"scene" => scene(cx, ui),
					"world" => world(cx, ui, &mut self.thumbs),
					"object" => object(cx, ui, o.unwrap()),
					"modifiers" => super::modifiers::show(cx, ui, o.unwrap()),
					"constraints" => constraints(cx, ui, o.unwrap()),
					"physics" => super::physics::show(cx, ui, o.unwrap()),
					"bone" => super::rig_panels::bone(cx, ui, o.unwrap()),
					"data" => object_data(cx, ui, o.unwrap(), &mut self.thumbs),
					_ => panels::material(cx, ui, o.unwrap(), &mut self.thumbs),
				}
				let more: Vec<_> = MORE.read().iter().filter(|m| m.0 == tab && (m.2)(cx, o)).copied().collect();
				for (_, t, _, f) in more {
					panel(ui, t, true, |ui| f(cx, ui, o));
				}
				crate::addons::panels(cx, ui, "properties", &self.tab);
				ui.add_space(30.0);
			});
		});
	}
	fn save(&self) -> Json {
		json!(self.tab)
	}
	fn load(&mut self, j: &Json) {
		if let Some(t) = j.as_str() {
			self.open(t);
			self.loaded = true;
		}
	}
}
/// The sides of a thing as cells of the same size: sign and name. Gives the one that was clicked.
fn sides<'a>(ui: &mut Ui, now: &str, l: &[(&'a str, &str, String)]) -> Option<&'a str> {
	if l.is_empty() {
		return None;
	}
	let mut hit = None;
	let gap = 4.0;
	let room = ui.available_width();
	let font = FontId::proportional(12.0);
	let need = l.iter().map(|t| ui.painter().layout_no_wrap(tr(&t.2).into(), font.clone(), TEXT).size().x + 34.0).fold(0.0, f32::max);
	// rows of the same length look calmer than one that is nearly full
	let fit = (((room + gap) / (need + gap)) as usize).clamp(1, l.len());
	let n = l.len().div_ceil(l.len().div_ceil(fit));
	let w = ((room + gap) / n as f32 - gap).floor();
	ui.spacing_mut().item_spacing = Vec2::splat(gap);
	for row in l.chunks(n) {
		ui.horizontal(|ui| {
			for (id, i, t) in row {
				let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 26.0), Sense::click());
				let (on, hot) = (now == *id, resp.hovered());
				resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, tr(t)));
				ui.painter().rect_filled(r, theme::ROUND, if on { theme::TINT } else if hot { theme::FIELD } else { theme::CARD });
				widgets::edge(ui, r, theme::ROUND, false, hot && !on);
				let c = if on { ACCENT } else if hot { TEXT } else { DIM };
				ui.painter().text(pos2(r.left() + 15.0, r.center().y), Align2::CENTER_CENTER, *i, FontId::proportional(14.0), c);
				ui.painter().with_clip_rect(r.shrink(2.0).intersect(ui.clip_rect())).text(pos2(r.left() + 27.0, r.center().y), Align2::LEFT_CENTER, tr(t), font.clone(), c);
				if resp.clicked() {
					hit = Some(*id);
				}
			}
		});
	}
	hit
}

fn render(cx: &mut Cx, ui: &mut Ui) {
	widgets::card().show(ui, |ui| {
		ui.set_width(ui.available_width());
		ui.horizontal(|ui| {
			ui.spacing_mut().item_spacing.x = 4.0;
			let size = [(ui.available_width() - 4.0) * 0.5, 26.0];
			let r = ui.add_sized(size, egui::Button::new(format!("{}  {}", icon::IMAGE, crate::i18n::tr_in("workspace", "Picture"))));
			if widgets::tip(r, tr("Render Image"), "F12", tr("Make the picture the camera sees")).clicked() {
				cx.invoke("render.still");
			}
			let r = ui.add_sized(size, egui::Button::new(format!("{}  {}", icon::FILM_STRIP, tr("Animation"))));
			if widgets::tip(r, tr("Render Animation"), "Ctrl+F12", tr("Every frame from the first to the last")).clicked() {
				let (a, b) = cx.range();
				let st = cx.s.doc.active_scene().frame_step.max(1) as usize;
				cx.render((a..=b).step_by(st).collect());
			}
		});
		ui.add_space(2.0);
		rows(cx, ui, "scene/render", &["engine"]);
	});
	panel(ui, "Sampling", true, |ui| {
		rows(cx, ui, "scene/render", &["samples", "preview_samples", "noise_threshold", "denoise", "seed", "animate_seed"]);
	});
	panel(ui, "Light Paths", false, |ui| {
		rows(cx, ui, "scene/render", &["max_bounces", "diffuse_bounces", "glossy_bounces", "transmission_bounces", "volume_bounces", "clamp_direct", "clamp_indirect", "filter_glossy", "regularize", "ambient_fill", "ray_epsilon", "smooth_shadows"]);
	});
	panel(ui, "Motion Blur", false, |ui| {
		rows(cx, ui, "scene/render", &["motion_blur", "shutter", "shutter_position"]);
	});
	panel(ui, "Film", false, |ui| {
		rows(cx, ui, "scene/render", &["transparent", "filter", "filter_width"]);
	});
	panel(ui, "Color Management", true, |ui| {
		let (film, white) = (cx.s.doc.active_scene().grade.view == r3d_core::ViewTransform::Film, cx.s.doc.active_scene().grade.white_balance);
		rows(cx, ui, "scene/grade", &["view", "look", "exposure", "iris", "gamma"]);
		if film {
			rows(cx, ui, "scene/grade", &["slope", "power", "saturation"]);
		}
		rows(cx, ui, "scene/grade", &["white_balance"]);
		if white {
			rows(cx, ui, "scene/grade", &["temperature", "tint"]);
		}
		rows(cx, ui, "scene/grade", &["dither"]);
	});
	panel(ui, "Display and LUT", false, |ui| {
		rows(cx, ui, "scene/grade", &["display", "peak", "lut", "lut_space", "lut_strength"]);
	});
	panel(ui, "Film Effects", false, |ui| {
		rows(cx, ui, "scene/grade", &["glow", "glow_threshold", "vignette", "tone", "grain"]);
	});
	panel(ui, "Realtime", false, |ui| {
		props::all(cx, ui, "scene/realtime", &[]);
	});
}
fn output(cx: &mut Cx, ui: &mut Ui) {
	panel(ui, "Format", true, |ui| {
		ui.horizontal_wrapped(|ui| {
			for (n, w, h) in [("1080p", 1920, 1080), ("4K", 3840, 2160), ("9:16", 1080, 1920), ("1:1", 1080, 1080), ("720p", 1280, 720)] {
				if ui.small_button(n).clicked() {
					cx.batch(tr("Resolution"), vec![json!({ "id": "prop.set", "params": { "path": "scene/render/width", "value": w } }), json!({ "id": "prop.set", "params": { "path": "scene/render/height", "value": h } })]);
				}
			}
		});
		rows(cx, ui, "scene/render", &["width", "height", "scale"]);
		rows(cx, ui, "scene", &["fps"]);
	});
	panel(ui, "Frame Range", true, |ui| {
		rows(cx, ui, "scene", &["frame_start", "frame_end", "frame_step"]);
	});
	panel(ui, "Output", true, |ui| {
		rows(cx, ui, "scene/render", &["output", "format", "quality", "skip_existing", "use_compositor", "use_sequencer"]);
	});
	panel(ui, "Passes", false, |ui| {
		let v: Vec<String> = cx.s.doc.active_scene().render.passes.clone();
		for (p, help) in r3d_render::passes::LIST {
			let p = *p;
			let mut on = v.iter().any(|x| x == p);
			if widgets::check(ui, &mut on, tr(&props::nice(p))).on_hover_text(tr(help)).changed() {
				let mut n = v.clone();
				if on { n.push(p.into()) } else { n.retain(|x| x != p) }
				cx.run("prop.set", json!({ "path": "scene/render/passes", "value": n }));
			}
		}
		// light of the lamps, things and worlds that carry the same name
		let doc = &cx.s.doc;
		let mut groups: Vec<String> = doc.objects.iter().map(|o| &o.1.light_group).chain(doc.worlds.iter().map(|w| &w.1.light_group)).filter(|g| !g.is_empty()).cloned().collect();
		groups.extend(v.iter().filter_map(|w| w.strip_prefix("group:").map(String::from)));
		groups.sort();
		groups.dedup();
		if !groups.is_empty() {
			ui.label(tr("Light Groups"));
		}
		for g in groups {
			let word = format!("group:{g}");
			let mut on = v.contains(&word);
			if widgets::check(ui, &mut on, &g).changed() {
				let n: Vec<String> = v.iter().filter(|x| **x != word).cloned().chain(on.then(|| word.clone())).collect();
				cx.run("prop.set", json!({ "path": "scene/render/passes", "value": n }));
			}
		}
		// what AOV Output nodes of materials hand out
		ui.label(tr("Pictures of materials (AOV)"));
		for a in v.iter().filter(|a| a.starts_with("aov:")) {
			ui.horizontal(|ui| {
				if crate::widgets::small_icon(ui, icon::X, false).on_hover_text(tr("Remove")).clicked() {
					cx.run("prop.set", json!({ "path": "scene/render/passes", "value": v.iter().filter(|x| *x != a).collect::<Vec<_>>() }));
				}
				let (n, number) = a[4..].strip_suffix(":float").map_or((&a[4..], false), |n| (n, true));
				ui.label(if number { format!("{n} ({})", tr("number")) } else { n.to_string() });
			});
		}
		let id = ui.scope_id().with("aov");
		let (mut name, mut number): (String, bool) = ui.data_mut(|d| d.get_temp(id)).unwrap_or_default();
		ui.horizontal(|ui| {
			ui.add(egui::TextEdit::singleline(&mut name).desired_width(110.0).hint_text(tr("Name")));
			widgets::check(ui, &mut number, tr("Number"));
			if ui.add_enabled(!name.trim().is_empty(), egui::Button::new(icon::PLUS)).clicked() {
				let new = format!("aov:{}{}", name.trim(), if number { ":float" } else { "" });
				cx.run("prop.set", json!({ "path": "scene/render/passes", "value": v.iter().cloned().chain([new]).collect::<Vec<_>>() }));
				name.clear();
			}
		});
		ui.data_mut(|d| d.insert_temp(id, (name, number)));
	});
}
fn scene(cx: &mut Cx, ui: &mut Ui) {
	panel(ui, "Scene", true, |ui| {
		// gravity stands with the simulation
		rows(cx, ui, "scene", &["camera", "world"]);
	});
	panel(ui, "Units", true, |ui| {
		rows(cx, ui, "scene", &["units", "unit_scale"]);
	});
	panel(ui, "Sound", false, |ui| {
		rows(cx, ui, "scene", &["volume", "speed_of_sound", "doppler"]);
	});
	panel(ui, "Custom Properties", false, |ui| custom(cx, ui, "scene/props"));
}
fn world(cx: &mut Cx, ui: &mut Ui, thumbs: &mut Thumbs) {
	rows(cx, ui, "scene", &["world"]);
	let w = cx.s.doc.active_scene().world;
	let Some(kind) = cx.s.doc.worlds.get(w).map(|w| w.kind) else { return };
	use r3d_core::WorldKind;
	let p = cx.path(w);
	panels::nodes(cx, ui, w.into(), "Surface", thumbs);
	if !super::nodes::has_nodes(&cx.s.doc, w.into()) {
		panel(ui, "Surface", true, |ui| {
			rows(cx, ui, &p, &["kind"]);
			rows(cx, ui, &p, match kind {
				WorldKind::Color => &["color", "strength"],
				WorldKind::Studio => &["top", "side", "low", "strength"],
				WorldKind::Hdri => &["image", "strength", "rotation"],
				WorldKind::Sky => &["sun_elevation", "sun_rotation", "sun_intensity", "turbidity", "strength", "rotation"],
				WorldKind::Nodes => &["strength"],
			});
		});
	}
	panel(ui, "Backdrop", false, |ui| {
		rows(cx, ui, &p, &["use_backdrop", "backdrop", "backdrop_tilt", "halo"]);
	});
	panel(ui, "Fog", false, |ui| {
		rows(cx, ui, &p, &["fog_density", "fog_color", "fog_anisotropy"]);
	});
	panel(ui, "Passes", false, |ui| {
		rows(cx, ui, &p, &["mist_start", "mist_depth", "mist_falloff", "ao_distance", "light_group"]);
	});
}
pub fn transform(cx: &mut Cx, ui: &mut Ui, p: &str, o: Id<Object>) {
	let mode = cx.s.doc.objects.get(o).map(|o| o.rotation_mode).unwrap_or_default();
	let r = match mode {
		RotationMode::Quaternion => "rotation_quaternion",
		RotationMode::AxisAngle => "rotation_axis_angle",
		_ => "rotation_euler",
	};
	rows(cx, ui, p, &["location", r, "rotation_mode", "scale"]);
}
fn object(cx: &mut Cx, ui: &mut Ui, o: Id<Object>) {
	let p = cx.path(o);
	let Some((kind, empty, parent)) = cx.s.doc.objects.get(o).map(|o| (o.instance_kind, o.data.is_none(), o.parent)) else { return };
	panel(ui, "Transform", true, |ui| transform(cx, ui, &p, o));
	panel(ui, "Delta Transform", false, |ui| {
		rows(cx, ui, &p, &["delta_location", "delta_rotation", "delta_scale"]);
	});
	panel(ui, "Relations", false, |ui| {
		rows(cx, ui, &p, &["parent"]);
		if cx.s.doc.objects.get(parent).and_then(|o| o.data).is_some_and(|d| d.kind == DataKind::Armature) {
			rows(cx, ui, &p, &["parent_bone"]);
		}
		rows(cx, ui, &p, &["pass_index", "light_group"]);
	});
	panel(ui, "Visibility", false, |ui| {
		rows(cx, ui, &p, &["hide_viewport", "hide_render", "hide_select", "opacity", "visible_camera", "visible_diffuse", "visible_glossy", "visible_transmission", "visible_volume", "visible_shadow", "shadow_catcher", "holdout"]);
	});
	panel(ui, "Instancing", false, |ui| {
		use r3d_core::InstanceKind::*;
		rows(cx, ui, &p, &["instance_kind"]);
		rows(cx, ui, &p, match kind {
			None => &[],
			Collection => &["instance_collection"],
			Vertices => &["instance_align"],
			Faces => &["instance_scaled", "instance_scale"],
		});
		if kind != None {
			rows(cx, ui, &p, &["show_instancer_viewport", "show_instancer_render"]);
		}
	});
	panel(ui, "Viewport Display", false, |ui| {
		rows(cx, ui, &p, &["display_type", "color", "show_name", "show_axis", "show_wire", "show_in_front"]);
		if empty {
			rows(cx, ui, &p, &["empty_shape", "empty_size"]);
		}
	});
	panel(ui, "Custom Properties", false, |ui| custom(cx, ui, &format!("{p}/props")));
}
/// Free properties: name, value, remove, add.
pub fn custom(cx: &mut Cx, ui: &mut Ui, p: &str) {
	props::all(cx, ui, p, &[]);
	let id = ui.scope_id().with(p);
	let mut n: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
	ui.horizontal(|ui| {
		ui.add(egui::TextEdit::singleline(&mut n).hint_text(tr("Name")).desired_width(110.0));
		if ui.button(tr("Add")).clicked() && !n.is_empty() {
			cx.run("prop.set", json!({ "path": format!("{p}/{}", r3d_core::reflect::seg(&n)), "value": 0.0 }));
			n.clear();
		}
	});
	ui.data_mut(|d| d.insert_temp(id, n));
}

/// Menu of definitions by category. Returns the id that was picked.
pub fn def_menu(ui: &mut Ui, title: &str, k: DefKind) -> Option<String> {
	let mut hit = None;
	let b = egui::Button::new(format!("{}  {}", icon::PLUS, tr(title))).min_size(Vec2::new(ui.available_width(), 28.0));
	widgets::menu_from(ui, b, |ui| {
		let (l, place) = (defs::list(k), &format!("{k:?}"));
		let mut cats: Vec<String> = l.iter().map(|d| d.category.clone()).collect();
		cats.sort();
		cats.dedup();
		let mut some = |ui: &mut Ui, c: &str| {
			ScrollArea::vertical().max_height(560.0).show(ui, |ui| {
				for d in l.iter().filter(|d| d.category == c) {
					if ui.button(tr(&d.label)).on_hover_text(tr(&d.desc)).clicked() {
						hit = Some(d.id.clone());
						ui.close();
					}
				}
			});
		};
		if let [c] = &cats[..] {
			return some(ui, c);
		}
		for c in cats {
			widgets::menu(ui, tr_in(place, &props::nice(if c.is_empty() { "other" } else { &c })), |ui| some(ui, &c));
		}
	});
	hit
}
struct Item {
	name: String,
	kind: String,
	open: bool,
}
/// A stack of modifiers or constraints.
fn stack(cx: &mut Cx, ui: &mut Ui, o: Id<Object>, bone: &str, what: &'static str, k: DefKind, list: Vec<Item>, toggles: &[(&str, &str, &str)], own: &[&str]) {
	let base = if bone.is_empty() { cx.path(o) } else { format!("{}/pose/{}", cx.path(o), r3d_core::reflect::seg(bone)) };
	let object = cx.s.doc.objects.get(o).unwrap().name.clone();
	let me = |name: &str, index: Option<usize>| {
		let mut p = json!({ "object": object, "name": name });
		if !bone.is_empty() {
			p["bone"] = json!(bone);
		}
		if let Some(i) = index {
			p["index"] = json!(i);
		}
		p
	};
	let n = list.len();
	for (i, m) in list.into_iter().enumerate() {
		let p = format!("{base}/{what}s/{i}");
		let d = defs::def(k, &m.kind);
		widgets::card().inner_margin(egui::Margin::symmetric(6, 3)).show(ui, |ui| {
			ui.set_width(ui.available_width());
			ui.horizontal(|ui| {
				ui.spacing_mut().item_spacing.x = 1.0;
				let id = ui.scope_id().with((&p, &m.name));
				let mut open = ui.data(|d| d.get_temp(id)).unwrap_or(m.open);
				if widgets::fold_arrow(ui, open).clicked() {
					open = !open;
					ui.data_mut(|d| d.insert_temp(id, open));
				}
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
					ui.spacing_mut().item_spacing.x = 0.0;
					widgets::dots(ui, |ui| {
						for (id, t) in [("apply", "Apply"), ("duplicate", "Duplicate"), ("copy_to_selected", "Copy to Selected"), ("copy", "Copy to Selected"), ("set_inverse", "Set Inverse"), ("clear_inverse", "Clear Inverse")] {
							if id.ends_with("inverse") && m.kind != "child_of" {
								continue;
							}
							let id = format!("{what}.{id}");
							if cx.s.reg.get(&id).is_some() && ui.button(tr(t)).clicked() {
								cx.run(&id, me(&m.name, None));
							}
						}
						ui.separator();
						for (t, to, ok) in [("Move Up", i.wrapping_sub(1), i > 0), ("Move Down", i + 1, i + 1 < n), ("Move to First", 0, i > 0), ("Move to Last", n - 1, i + 1 < n)] {
							if ui.add_enabled(ok, egui::Button::new(tr(t))).clicked() {
								cx.run(&format!("{what}.move"), me(&m.name, Some(to)));
							}
						}
					});
					if widgets::small_icon(ui, icon::X, false).on_hover_text(tr("Remove")).clicked() {
						cx.run(&format!("{what}.remove"), me(&m.name, None));
					}
					for (f, i, tip) in toggles.iter().rev() {
						let q = format!("{p}/{f}");
						let v = cx.s.doc.get_value(&q).ok().and_then(|v| v.as_bool()).unwrap_or(false);
						let i = if *f != "mute" { *i } else if v { icon::EYE_SLASH } else { icon::EYE };
						if widgets::small_icon(ui, i, false).on_hover_text(tr(tip)).clicked() {
							cx.run("prop.set", json!({ "path": q, "value": !v }));
						}
					}
					let mut s = m.name.clone();
					let w = ui.available_width();
					let (r, new) = props::name(ui, &p, &mut s, w);
					let (kind, what) = d.as_ref().map_or((m.kind.as_str(), ""), |d| (tr(&d.label), tr(&d.desc)));
					r.on_hover_text(format!("{kind}\n{what}"));
					if new && !s.is_empty() {
						cx.run("prop.set", json!({ "path": format!("{p}/name"), "value": s }));
					}
				});
			});
			let id = ui.scope_id().with((&p, &m.name));
			if ui.data(|d| d.get_temp(id)).unwrap_or(m.open) {
				widgets::inside(ui);
				let whole = matches!(cx.s.doc.get_value(&format!("{p}/target")), Ok(r3d_core::Value::Ref(_)));
				let own: Vec<&str> = own.iter().copied().filter(|o| *o != "subtarget" || whole).collect();
				rows(cx, ui, &p, &own);
				match &d {
					Some(d) => {
						props::params(cx, ui, &format!("{p}/params"), d);
					}
					None => {
						ui.colored_label(theme::ERROR, format!("{} {}", icon::WARNING, m.kind));
					}
				}
			}
		});
	}
}
fn constraints(cx: &mut Cx, ui: &mut Ui, o: Id<Object>) {
	if super::rig_panels::bone_constraints(cx, ui, o) {
		panel(ui, "Object", false, |ui| constraint_stack(cx, ui, o, ""));
	} else {
		constraint_stack(cx, ui, o, "");
	}
}
/// Constraints of an object, or of one of its bones.
pub fn constraint_stack(cx: &mut Cx, ui: &mut Ui, o: Id<Object>, bone: &str) {
	if let Some(k) = def_menu(ui, "Add Constraint", DefKind::Constraint) {
		let n = cx.s.doc.objects.get(o).unwrap().name.clone();
		cx.run("constraint.add", if bone.is_empty() { json!({ "object": n, "kind": k }) } else { json!({ "object": n, "bone": bone, "kind": k }) });
	}
	let x = cx.s.doc.objects.get(o).unwrap();
	let l = if bone.is_empty() { &x.constraints[..] } else { x.pose.get(bone).map_or(&[][..], |p| &p.constraints) };
	let l: Vec<Item> = l.iter().map(|m: &Constraint| Item { name: m.name.clone(), kind: m.kind.clone(), open: true }).collect();
	stack(cx, ui, o, bone, "constraint", DefKind::Constraint, l, &[("mute", icon::EYE, "Mute")], &["target", "subtarget", "influence"]);
}
fn object_data(cx: &mut Cx, ui: &mut Ui, o: Id<Object>, thumbs: &mut Thumbs) {
	let p = cx.path(o);
	rows(cx, ui, &p, &["data"]);
	let Some(d) = cx.s.doc.objects.get(o).and_then(|o| o.data) else { return };
	let q = cx.s.doc.path_of(d);
	match d.kind {
		DataKind::Light => {
			let l = cx.s.doc.objects.get(o).and_then(|o| o.data_id::<r3d_core::Light>()).and_then(|l| cx.s.doc.lights.get(l)).cloned().unwrap_or_default();
			use r3d_core::LightKind::*;
			panel(ui, "Light", true, |ui| {
				rows(cx, ui, &q, &["kind", "color", "use_temperature"]);
				if l.use_temperature {
					rows(cx, ui, &q, &["temperature"]);
				}
				rows(cx, ui, &q, &["power", "exposure"]);
				match l.kind {
					Sun => rows(cx, ui, &q, &["angle"]),
					Spot => rows(cx, ui, &q, &["radius", "spot_size", "spot_blend"]),
					Area => rows(cx, ui, &q, &["shape", "size_x", "size_y", "spread"]),
					Card => rows(cx, ui, &q, &["size_x", "size_y", "feather", "core"]),
					_ => rows(cx, ui, &q, &["radius"]),
				};
			});
			panels::nodes(cx, ui, d, "Nodes", thumbs);
			panel(ui, "Influence", false, |ui| {
				rows(cx, ui, &q, &["cast_shadow", "visible_camera", "diffuse_factor", "specular_factor", "volume_factor", "display_size"]);
			});
		}
		DataKind::Camera => {
			panel(ui, "Lens", true, |ui| {
				use r3d_core::{CameraKind, PanoKind};
				let c = cx.s.doc.objects.get(o).and_then(|o| o.data_id::<r3d_core::Camera>()).and_then(|c| cx.s.doc.cameras.get(c)).map(|c| (c.kind, c.pano)).unwrap_or_default();
				rows(cx, ui, &q, &["kind"]);
				rows(cx, ui, &q, match c {
					(CameraKind::Perspective, _) => &["lens"],
					(CameraKind::Orthographic, _) => &["ortho_scale"],
					(_, PanoKind::Equirectangular | PanoKind::CubeMap | PanoKind::MirrorBall) => &["pano"],
					(_, PanoKind::FisheyeLens) => &["pano", "lens"],
					_ => &["pano", "fisheye_fov"],
				});
				rows(cx, ui, &q, &["shift", "clip_start", "clip_end"]);
			});
			panel(ui, "Depth of Field", true, |ui| {
				rows(cx, ui, &format!("{q}/dof"), &["enabled", "object", "distance", "fstop", "blades", "rotation", "ratio"]);
			});
			panel(ui, "Orbit Rig", false, |ui| {
				rows(cx, ui, &format!("{q}/orbit"), &["enabled", "azimuth", "elevation", "roll", "width", "aim", "focus", "blur"]);
			});
			panel(ui, "Sensor", false, |ui| {
				rows(cx, ui, &q, &["sensor_fit", "sensor_width", "sensor_height"]);
			});
			panel(ui, "Viewport Display", false, |ui| {
				rows(cx, ui, &q, &["show_passepartout", "passepartout_alpha", "show_thirds", "show_center", "show_safe_areas", "display_size", "background_image", "background_alpha"]);
			});
			if ui.button(tr("Make Active Camera")).clicked() {
				let n = cx.s.doc.objects.get(o).unwrap().name.clone();
				cx.run("prop.set", json!({ "path": "scene/camera", "value": n }));
			}
		}
		DataKind::Mesh => {
			if let Some(m) = cx.s.doc.objects.get(o).and_then(|o| o.data_id::<r3d_core::Mesh>()).and_then(|m| cx.s.doc.meshes.get(m)) {
				let t = trf("{} vertices   {} edges   {} faces", &[&super::view3d::thousands(m.verts()), &super::view3d::thousands(m.edges.len()), &super::view3d::thousands(m.faces())]);
				ui.label(RichText::new(t).color(DIM));
				let l: Vec<(String, String)> = m.attrs.iter().filter(|a| !a.0.starts_with('.') && !a.0.starts_with(attr::GROUP)).map(|(n, a)| (n.clone(), format!("{:?}", a.domain))).collect();
				panel(ui, "Attributes", false, |ui| {
					for (n, d) in l {
						ui.horizontal(|ui| {
							ui.label(n);
							ui.label(RichText::new(tr(&d)).color(DIM));
						});
					}
				});
			}
			panel(ui, "UV Maps", true, |ui| super::uv::maps(cx, ui, o));
			rest(cx, ui, &q, &["name", "materials", "shape_keys", "active_shape", "active_group", "shape_absolute", "shape_time", "active_uv", "active_color"]);
		}
		DataKind::Curve | DataKind::Text => {
			let words = cx.s.doc.objects.get(o).and_then(|o| o.data_id::<r3d_core::Curve>()).and_then(|c| cx.s.doc.curves.get(c)).filter(|c| c.text.enabled).map(|c| c.text.body.clone());
			if let Some(t) = words {
				panel(ui, "Text", true, |ui| {
					let id = ui.scope_id().with("words");
					let mut now: String = ui.data(|d| d.get_temp(id)).unwrap_or_else(|| t.clone());
					let r = ui.add(egui::TextEdit::multiline(&mut now).id(id.with("field")).desired_rows(2).desired_width(f32::INFINITY));
					if r.has_focus() {
						ui.data_mut(|d| d.insert_temp(id, now));
					} else {
						ui.data_mut(|d| d.remove::<String>(id));
						if r.lost_focus() && now != t {
							cx.run("prop.set", json!({ "path": format!("{q}/text/body"), "value": now }));
						}
					}
					rows(cx, ui, &format!("{q}/text"), &["font", "size", "align", "char_spacing", "word_spacing", "line_spacing", "shear", "box_width"]);
				});
			}
			panel(ui, "Geometry", true, |ui| {
				rows(cx, ui, &q, &["flat", "fill", "extrude", "offset", "fill_caps", "bevel_depth", "bevel_resolution", "bevel_object", "taper_object", "bevel_start", "bevel_end"]);
			});
			panel(ui, "Path", false, |ui| {
				rows(cx, ui, &q, &["path_duration", "twist_mode"]);
			});
		}
		DataKind::Armature => super::rig_panels::armature(cx, ui, o),
		DataKind::Sound => {
			panel(ui, "Speaker", true, |ui| {
				rows(cx, ui, &q, &["path", "mute", "volume", "pitch"]);
			});
			panel(ui, "Playback", true, |ui| {
				rows(cx, ui, &q, &["starts", "cyclic"]);
			});
			panel(ui, "Distance", true, |ui| {
				rows(cx, ui, &q, &["distance", "max_distance", "falloff"]);
			});
			panel(ui, "Cone", false, |ui| {
				rows(cx, ui, &q, &["cone_inner", "cone_outer", "cone_volume", "display_size"]);
			});
		}
		// panels of their own, see sketch/panels.rs
		DataKind::Drawing => {}
		_ => rest(cx, ui, &q, &["name", "materials"]),
	}
	panel(ui, "Custom Properties", false, |ui| custom(cx, ui, &format!("{q}/props")));
}
fn rest(cx: &mut Cx, ui: &mut Ui, p: &str, skip: &[&str]) {
	let mut l = skip.to_vec();
	l.push("props");
	if !cx.s.doc.describe(p).is_ok_and(|d| d.iter().any(|i| !i.readonly && !l.contains(&i.name.as_str()))) {
		return;
	}
	panel(ui, "Settings", true, |ui| {
		props::all(cx, ui, p, &l);
	});
}
