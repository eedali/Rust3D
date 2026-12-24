//! Physics tab of the properties, force fields and fluid boxes in the view, and which frames are worked out in the time line.
use super::view3d;
use crate::pick::Vp;
use crate::cx::Cx;
use crate::i18n::{message, tr, tr_in, trf};
use crate::props::{self, panel};
use crate::theme;
use egui::{Color32, Pos2, Rect, RichText, Stroke, Ui, Vec2};
use egui_phosphor::regular as icon;
use glam::{Mat4, Vec3};
use r3d_core::defs::{self, DefKind};
use r3d_core::{DataKind, Id, Modifier, Object};
use r3d_eval::EvalScene;
use r3d_render::view::{Dot, Overlay, Segment, rgba};
use r3d_sim::commands::Bakes;
use rayon::prelude::*;
use r3d_sim::engine::{Base, Engine, Status};
use serde_json::json;
use std::sync::atomic::Ordering::Relaxed;

pub fn register() {
	view3d::register_marks(marks);
	super::properties::register_panel("scene", "Simulation", |_, _| true, |cx, ui, _| world(cx, ui));
}
pub fn sign(kind: &str) -> &'static str {
	match kind {
		"rigid_body" => icon::CUBE,
		"joint" => icon::LINK,
		"collision" => icon::SHIELD,
		"force" => icon::WIND,
		"flow" => icon::PIPE,
		"brush" => icon::PAINT_BRUSH,
		"cloth" => icon::T_SHIRT,
		"soft_body" => icon::EGG,
		"particles" => icon::SPARKLE,
		"hair_growth" => icon::PLANT,
		"fluid" => icon::DROP,
		"ocean" => icon::WAVES,
		"dynamic_paint" => icon::PAINT_BUCKET,
		_ => icon::ATOM,
	}
}
fn simulates(m: &Modifier) -> bool {
	defs::def(DefKind::Modifier, &m.kind).is_some_and(|d| d.category == r3d_eval::PHYSICS)
}
/// What the simulations of the scene have ready.
fn states(cx: &Cx) -> Vec<Status> {
	Base::of(&cx.eval, &cx.s.doc).map(|b| Engine::get().status(&b)).unwrap_or_default()
}

pub fn show(cx: &mut Cx, ui: &mut Ui, o: Id<Object>) {
	let x = cx.s.doc.objects.get(o).unwrap();
	let (object, base) = (x.name.clone(), cx.path(o));
	let mesh = x.data.is_some_and(|d| d.kind == DataKind::Mesh);
	let have: Vec<String> = x.physics.iter().map(|m| m.kind.clone()).chain(x.modifiers.iter().filter(|m| simulates(m)).map(|m| m.kind.clone())).collect();
	// ---- one button for each kind: there or not
	let kinds: Vec<_> = defs::list(DefKind::Physics).into_iter().filter(|d| d.id != "world").chain(defs::list(DefKind::Modifier).into_iter().filter(|d| d.category == r3d_eval::PHYSICS && mesh)).collect();
	let w = ((ui.available_width() - 3.0) / 2.0).max(80.0);
	egui::Grid::new("physics kinds").num_columns(2).spacing(Vec2::splat(3.0)).show(ui, |ui| {
		for (i, d) in kinds.iter().enumerate() {
			let on = have.contains(&d.id);
			let r = ui.add_sized([w, 21.0], egui::Button::selectable(on, format!("{} {}", sign(&d.id), tr(&d.label)))).on_hover_text(tr(&d.desc));
			cx.spot(&format!("physics {}", d.id), r.rect);
			if r.clicked() {
				let c = if on { "physics.remove" } else { "physics.add" };
				cx.run(c, json!({ "objects": [object], "kind": d.id }));
			}
			if i % 2 == 1 {
				ui.end_row();
			}
		}
	});
	let states = states(cx);
	let wrong: Vec<String> = cx.scene().errors.iter().filter(|e| e.0 == o).flat_map(|e| e.1.lines().map(String::from).collect::<Vec<_>>()).collect();
	// ---- what it is to the simulations
	let l: Vec<(String, String, bool, bool)> = cx.s.doc.objects.get(o).unwrap().physics.iter().map(|m| (m.name.clone(), m.kind.clone(), m.expanded, m.show_viewport)).collect();
	for (i, (name, kind, open, on)) in l.iter().enumerate() {
		card(cx, ui, &object, &format!("{base}/physics/{i}"), name, kind, DefKind::Physics, *open, *on, &[], None);
	}
	// ---- and what it makes
	let l: Vec<(usize, String, String, bool, bool)> = cx.s.doc.objects.get(o).unwrap().modifiers.iter().enumerate().filter(|m| simulates(m.1)).map(|(i, m)| (i, m.name.clone(), m.kind.clone(), m.expanded, m.show_viewport)).collect();
	for (i, name, kind, open, on) in &l {
		let bad: Vec<String> = wrong.iter().filter_map(|e| e.strip_prefix(name.as_str())?.strip_prefix(": ").map(String::from)).collect();
		let st = states.iter().find(|s| s.name == format!("{object} / {name}"));
		card(cx, ui, &object, &format!("{base}/modifiers/{i}"), name, kind, DefKind::Modifier, *open, *on, &bad, st);
	}
	if have.iter().any(|k| k == "rigid_body") {
		let st = states.iter().find(|s| s.kind == "rigid_body");
		panel(ui, "Rigid Bodies of the Scene", true, |ui| {
			if let Some(s) = st {
				state(cx, ui, s, Some(&object));
			}
			ui.horizontal_wrapped(|ui| {
				for (t, c, i) in [("Connect", "rigid.connect", icon::LINK), ("Calculate Mass", "rigid.mass", icon::SCALES), ("Fracture", "rigid.fracture", icon::ARROWS_OUT), ("To Keyframes", "sim.to_keyframes", icon::KEY)] {
					if ui.button(format!("{i}  {}", tr(t))).clicked() {
						cx.invoke(c);
					}
				}
			});
		});
	}
	bakes(cx, ui);
}
/// Settings of one entry, as in the modifier tab.
#[allow(clippy::too_many_arguments)]
fn card(cx: &mut Cx, ui: &mut Ui, object: &str, p: &str, name: &str, kind: &str, of: DefKind, open: bool, on: bool, bad: &[String], st: Option<&Status>) {
	let d = defs::def(of, kind);
	let edge = if bad.is_empty() { Stroke::NONE } else { Stroke::new(1.0, theme::ERROR) };
	egui::Frame::new().fill(theme::CARD).stroke(edge).corner_radius(4).inner_margin(egui::Margin::symmetric(5, 3)).show(ui, |ui| {
		ui.set_width(ui.available_width());
		ui.horizontal(|ui| {
			ui.spacing_mut().item_spacing.x = 2.0;
			if ui.add(egui::Button::new(if open { icon::CARET_DOWN } else { icon::CARET_RIGHT }).frame(false)).clicked() {
				cx.set(&format!("{p}/expanded"), &r3d_core::Value::Bool(!open));
			}
			ui.label(RichText::new(sign(kind)).color(theme::ACTIVE)).on_hover_text(d.as_ref().map_or(kind.to_string(), |d| format!("{}\n{}", tr(&d.label), tr(&d.desc))));
			ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
				ui.spacing_mut().item_spacing.x = 1.0;
				let r = crate::widgets::icon_button(ui, icon::X, false).on_hover_text(tr("Remove"));
				cx.spot(&format!("physics {name} remove"), r.rect);
				if r.clicked() {
					cx.run("physics.remove", json!({ "objects": [object], "kind": name }));
				}
				let more = crate::widgets::menu(ui, icon::CARET_DOWN, |ui| {
					ui.set_min_width(170.0);
					if ui.button(tr("Copy to Selected")).clicked() {
						cx.run("physics.copy", json!({ "from": object, "kinds": [kind] }));
					}
					if st.is_some() {
						if matches!(kind, "cloth" | "soft_body") && ui.button(tr("Start from Here")).on_hover_text(tr("Its present shape becomes the one it starts from")).clicked() {
							cx.run("sim.apply", json!({ "objects": [object] }));
						}
						if matches!(kind, "cloth" | "soft_body") && ui.button(tr("To Shape Keys")).clicked() {
							cx.run("sim.to_shape_keys", json!({ "objects": [object] }));
						}
					}
				});
				cx.spot(&format!("physics {name} menu"), more.response.rect);
				let r = crate::widgets::icon_button(ui, icon::MONITOR, on).on_hover_text(tr("On"));
				if r.clicked() {
					cx.run("prop.set", json!({ "path": format!("{p}/show_viewport"), "value": !on }));
				}
				let mut s = name.to_string();
				let w = ui.available_width();
				let (_, new) = props::text(ui, p, &mut s, w);
				if new && !s.is_empty() {
					cx.run("prop.set", json!({ "path": format!("{p}/name"), "value": s }));
				}
			});
		});
		for e in bad {
			ui.add(egui::Label::new(RichText::new(format!("{} {}", icon::WARNING, message(e))).color(theme::ERROR)).wrap());
		}
		if !open {
			return;
		}
		let presets: Vec<&str> = r3d_sim::cloth::PRESETS.iter().filter(|x| x.1 == kind).map(|x| x.0).collect();
		if !presets.is_empty() {
			ui.horizontal(|ui| {
				let r = crate::widgets::menu(ui, format!("{}  {}", icon::PALETTE, tr("Material")), |ui| {
					for t in presets {
						if ui.button(tr(&props::nice(t))).clicked() {
							cx.run("physics.preset", json!({ "objects": [object], "preset": t }));
						}
					}
				});
				cx.spot(&format!("physics {name} preset"), r.response.rect);
			});
		}
		if let Some(d) = &d {
			props::params(cx, ui, &format!("{p}/params"), d);
		}
		if let Some(s) = st {
			state(cx, ui, s, Some(object));
		}
	});
}
fn spans(l: &[(i32, i32)]) -> String {
	let mut t = l.iter().take(4).map(|(a, b)| if a == b { a.to_string() } else { format!("{a}-{b}") }).collect::<Vec<_>>().join(", ");
	if l.len() > 4 {
		t += " ...";
	}
	t
}
/// Which frames there are, what they cost, and the buttons to keep them.
fn state(cx: &mut Cx, ui: &mut Ui, s: &Status, object: Option<&str>) {
	ui.add_space(2.0);
	let t = if !s.baked.is_empty() {
		format!("{}  {}", icon::HARD_DRIVES, trf("Baked {}", &[&s.baked]))
	} else if s.have.is_empty() {
		format!("{}  {}", icon::DATABASE, tr("Nothing worked out yet"))
	} else {
		format!("{} {}, {:.0} MB, {:.1} ms", icon::DATABASE, trf("Frames {}", &[&spans(&s.have)]), s.bytes as f64 / 1048576.0, s.ms_per_frame)
	};
	ui.label(RichText::new(t).color(theme::DIM).size(11.5));
	if let Some(e) = &s.error {
		ui.add(egui::Label::new(RichText::new(format!("{} {}", icon::WARNING, message(e))).color(theme::ERROR)).wrap());
	}
	ui.horizontal(|ui| {
		let of = object.map(|o| vec![o.to_string()]).unwrap_or_default();
		if ui.button(format!("{}  {}", icon::FLOPPY_DISK, tr("Bake"))).on_hover_text(tr("Work out all frames and keep them on disk")).clicked() {
			cx.run("sim.bake", json!({ "objects": of, "wait": false }));
		}
		if ui.button(format!("{}  {}", icon::ERASER, tr_in("bake", "Free"))).on_hover_text(tr("Throw away what was worked out or baked")).clicked() {
			cx.run("sim.free", json!({ "objects": of }));
		}
	});
}
/// Bakes that are running, each with a way to stop it.
fn bakes(cx: &mut Cx, ui: &mut Ui) {
	let l = cx.s.ext::<Bakes>().jobs.clone();
	for j in l.iter().filter(|j| !j.finished.load(Relaxed)) {
		ui.horizontal(|ui| {
			let n = j.done.load(Relaxed);
			let w = (ui.available_width() - 28.0).max(40.0);
			ui.add(egui::ProgressBar::new(n as f32 / j.total.max(1) as f32).desired_width(w).text(format!("{} {n}/{}", j.name, j.total)));
			if crate::widgets::icon_button(ui, icon::X, false).on_hover_text(tr("Stop")).clicked() {
				j.stop.store(true, Relaxed);
			}
		});
	}
}
/// What all simulations of the scene share.
fn world(cx: &mut Cx, ui: &mut Ui) {
	let Some(d) = defs::def(DefKind::Physics, "world") else { return };
	props::rows(cx, ui, "scene", &["gravity"]);
	props::params(cx, ui, "scene/simulation", &d);
	let l = states(cx);
	for s in &l {
		ui.label(RichText::new(&s.name).strong());
		state(cx, ui, s, None);
	}
	bakes(cx, ui);
}

/// Once per frame: finished bakes go into the document. True while one is running.
pub fn tend(cx: &mut Cx) -> bool {
	for j in r3d_sim::commands::finish(&mut cx.s) {
		match j.error.lock().clone() {
			Some(e) => cx.fail(format!("{}: {e}", j.name)),
			None => cx.say(format!("{}: {}", j.name, tr("baked"))),
		}
	}
	!cx.s.ext::<Bakes>().jobs.is_empty()
}

/// Below the frame numbers: which frames of the active object are worked out, or of all when it has none.
pub fn strip(cx: &Cx, ui: &Ui, ruler: Rect, x: impl Fn(f64) -> f32) {
	let l = states(cx);
	if l.is_empty() {
		return;
	}
	let own = cx.active().and_then(|o| cx.s.doc.objects.get(o));
	let mine = |s: &&Status| own.is_some_and(|o| s.name.starts_with(&format!("{} / ", o.name)) || s.kind == "rigid_body" && o.physics.iter().any(|p| p.kind == "rigid_body"));
	let some = l.iter().any(|s| mine(&s));
	let p = ui.painter_at(ruler);
	for s in l.iter().filter(|s| !some || mine(s)) {
		let c = if s.baked.is_empty() { Color32::from_rgb(214, 140, 60) } else { Color32::from_rgb(90, 150, 225) };
		for (a, b) in &s.have {
			let r = Rect::from_min_max(Pos2::new(x(*a as f64), ruler.bottom() - 2.5), Pos2::new(x(*b as f64 + 1.0), ruler.bottom()));
			if r.right() > ruler.left() && r.left() < ruler.right() {
				p.rect_filled(r, 0.0, c);
			}
		}
	}
}

// ---- in the view
const FORCE: [u8; 3] = [150, 205, 235];
fn marks(cx: &Cx, s: &EvalScene, vp: &Vp, o: &mut Overlay) {
	let _ = vp;
	let doc = &cx.s.doc;
	for id in doc.scene_objects(doc.scene) {
		let Some(x) = doc.objects.get(id) else { continue };
		let kind = |k: &'static str| x.physics.iter().filter(move |p| p.kind == k && p.show_viewport);
		if !x.physics.iter().any(|p| matches!(p.kind.as_str(), "force" | "flow" | "joint")) && !x.modifiers.iter().any(|m| matches!(m.kind.as_str(), "fluid" | "particles")) {
			continue;
		}
		let m = s.world.matrix(id);
		let sel = x.selected;
		let strong = if sel { 255 } else { 130 };
		for f in kind("force") {
			let Some(set) = r3d_sim::engine::Set::physics(f) else { continue };
			let k = set.s("type");
			let reach = if set.s("falloff") == "none" { 0.0 } else { set.f("max_distance") };
			let c = rgba(FORCE[0], FORCE[1], FORCE[2], strong);
			for l in r3d_sim::forces::lines(&k, 0.6, reach) {
				path(o, &Mat4::from_translation(m.w_axis.truncate()).mul_mat4(&Mat4::from_mat3(turn(m))), &l, c);
			}
		}
		// what feeds a fluid stands out, its colour says what comes
		for f in kind("flow") {
			let t = r3d_sim::engine::Set::physics(f).map(|s| s.s("type")).unwrap_or_default();
			let c = match t.as_str() {
				"liquid" => rgba(80, 150, 255, strong),
				"drain" => rgba(140, 90, 200, strong),
				"smoke" => rgba(190, 190, 190, strong),
				_ => rgba(255, 140, 50, strong),
			};
			if let Some((lo, hi)) = bounds(cx, x) {
				frame(o, &m, lo, hi, c);
			}
		}
		for j in kind("joint") {
			let Some(set) = r3d_sim::engine::Set::physics(j) else { continue };
			let at = m.w_axis.truncate();
			for n in ["object1", "object2"] {
				if let Some(p) = set.r::<Object>(n) {
					o.lines.push(Segment { a: at.to_array(), color: rgba(255, 200, 80, strong), b: s.world.matrix(p).w_axis.truncate().to_array(), width: 1.4 });
				}
			}
		}
		if x.modifiers.iter().any(|m| m.kind == "fluid" && m.show_viewport)
			&& let Some((lo, hi)) = bounds(cx, x)
		{
			frame(o, &m, lo, hi, rgba(120, 180, 235, strong));
		}
		// particles leave this way
		if let Some(p) = x.modifiers.iter().find(|m| m.kind == "particles" && m.show_viewport).filter(|_| sel)
			&& let Some(d) = defs::def(DefKind::Modifier, "particles")
			&& let Some(mesh) = x.data_id::<r3d_core::Mesh>().and_then(|m| doc.meshes.get(m))
		{
			let v = r3d_sim::engine::Set { def: d, params: &p.params };
			let (up, add) = (v.f("normal_speed"), v.v3("speed"));
			let n = mesh.faces().min(24);
			for i in 0..n {
				let f = i * mesh.faces() / n;
				let l = mesh.face_verts(f);
				let c = l.iter().map(|v| mesh.positions[*v as usize]).sum::<Vec3>() / l.len().max(1) as f32;
				let a = m.transform_point3(c);
				let v = (turn(m) * mesh.face_normal(f)).normalize_or_zero() * up + add;
				if v.length() > 1e-4 {
					arrow(o, a, a + v * 0.1, rgba(255, 225, 120, 220));
				}
			}
		}
	}
}
/// Smoke and fire where nothing is traced: soft discs, the farthest first. Few enough to stay quick.
pub fn smoke(s: &EvalScene, vp: &Vp, o: &mut Overlay) {
	const MOST: f32 = 14000.0;
	let mut all: Vec<(f32, Dot)> = Vec::new();
	let (eye, ahead) = (vp.lens.position(), vp.forward());
	for i in &s.instances {
		let Some(v) = &i.volume else { continue };
		let (dens, flame) = (v.grids.get("density").filter(|g| g.channels == 1), v.grids.get("flame"));
		let Some(g) = dens.or(flame).filter(|g| g.data.len() == g.dims.element_product() as usize) else { continue };
		let flame = flame.filter(|f| f.dims == g.dims && f.data.len() == g.data.len());
		let m = i.matrix * g.transform;
		let some = g.data.par_iter().with_min_len(1 << 14).filter(|d| **d > 0.01).count() as f32;
		let step = (some / MOST).cbrt().ceil().max(1.0) as usize;
		let cell = m.determinant().abs().cbrt() * step as f32;
		let (nx, ny, nz) = (g.dims.x as usize, g.dims.y as usize, g.dims.z as usize);
		let l: Vec<(f32, Dot)> = (0..nz.div_ceil(step))
			.into_par_iter()
			.flat_map_iter(|z| (0..ny.div_ceil(step)).flat_map(move |y| (0..nx.div_ceil(step)).map(move |x| [x, y, z].map(|c| c * step + step / 2))))
			.filter_map(|[x, y, z]| {
				if x >= nx || y >= ny || z >= nz {
					return None;
				}
				let k = x + nx * (y + ny * z);
				let (d, f) = (g.data[k], flame.map_or(0.0, |f| f.data[k]).clamp(0.0, 1.0));
				if d <= 0.01 && f <= 0.01 {
					return None;
				}
				let p = m.transform_point3(Vec3::new(x as f32, y as f32, z as f32) + 0.5);
				let far = (p - eye).dot(ahead);
				let c = Vec3::splat(205.0).lerp(Vec3::new(255.0, 130.0 + 90.0 * f, 40.0), (f * 1.5).min(1.0));
				let a = 1.0 - (-(d.max(0.0) * 0.35 + f * 0.8)).exp();
				Some((far, Dot { p: p.to_array(), color: rgba(c.x as u8, c.y as u8, c.z as u8, (a * 255.0) as u8), size: cell * 1.7 / vp.unit(p) * vp.ppp, shape: 0, pad: [0; 2] }))
			})
			.collect();
		all.extend(l);
	}
	all.sort_by(|a, b| b.0.total_cmp(&a.0));
	o.dots.extend(all.into_iter().map(|d| d.1));
}
fn turn(m: Mat4) -> glam::Mat3 {
	r3d_core::decompose(m).1
}
fn bounds(cx: &Cx, x: &Object) -> Option<(Vec3, Vec3)> {
	cx.s.doc.meshes.get(x.data_id::<r3d_core::Mesh>()?)?.bounds()
}
fn path(o: &mut Overlay, m: &Mat4, l: &[Vec3], c: u32) {
	for w in l.windows(2) {
		o.lines.push(Segment { a: m.transform_point3(w[0]).to_array(), color: c, b: m.transform_point3(w[1]).to_array(), width: 1.3 });
	}
}
fn frame(o: &mut Overlay, m: &Mat4, lo: Vec3, hi: Vec3, c: u32) {
	let p = |i: usize| Vec3::new(if i & 1 > 0 { hi.x } else { lo.x }, if i & 2 > 0 { hi.y } else { lo.y }, if i & 4 > 0 { hi.z } else { lo.z });
	for i in 0..8 {
		for b in [1, 2, 4] {
			if i & b == 0 {
				path(o, m, &[p(i), p(i | b)], c);
			}
		}
	}
}
fn arrow(o: &mut Overlay, a: Vec3, b: Vec3, c: u32) {
	let d = b - a;
	let side = d.any_orthogonal_vector().normalize_or_zero() * d.length() * 0.12;
	path(o, &Mat4::IDENTITY, &[a, b, b - d * 0.25 + side], c);
	path(o, &Mat4::IDENTITY, &[b, b - d * 0.25 - side], c);
}
