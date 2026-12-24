//! Editing meshes in the 3D view: picking parts of the mesh, the keys and menus of the mode, and the tools that are more
//! than one command driven by the mouse: loop cut, knife, bisect.
use super::view3d;
use crate::cx::Cx;
use crate::i18n::tr;
use crate::keys::{self, Press};
use crate::modal::{self, Modal};
use crate::pick::{self, Sight, Vp};
use crate::tool::{Start, State, What};
use egui::{Key, Modifiers, PointerButton, Pos2, Ui, Vec2 as V2};
use egui_phosphor::regular as icon;
use glam::{Mat4, Vec3};
use r3d_core::{Document, Mesh, Mode, attr};
use r3d_geom::topo::Topo;
use r3d_render::view::{Overlay, Renderer, View, rgba};
use rayon::prelude::*;
use serde_json::{Value as Json, json};
use std::sync::Arc;

pub fn register() {
	super::edit_menus::register();
	view3d::register_keys(keys);
	view3d::register_hook(Mode::Edit, hook);
	modal::register_modal(begin);
	for (id, i) in [
		("mesh.extrude", icon::ARROW_FAT_LINES_UP),
		("mesh.extrude_normals", icon::ARROWS_OUT),
		("mesh.extrude_faces", icon::ARROWS_OUT_LINE_VERTICAL),
		("mesh.inset", icon::FRAME_CORNERS),
		("mesh.bevel", icon::CORNERS_OUT),
		("mesh.loop_cut", icon::SQUARE_SPLIT_VERTICAL),
		("mesh.offset_edge_loops", icon::COLUMNS),
		("mesh.knife", icon::KNIFE),
		("mesh.bisect", icon::SCISSORS),
		("mesh.spin", icon::SPIRAL),
		("mesh.smooth", icon::WAVES),
		("mesh.randomize", icon::DICE_FIVE),
		("mesh.edge_slide", icon::ARROWS_LEFT_RIGHT),
		("mesh.vert_slide", icon::ARROWS_IN_LINE_HORIZONTAL),
		("mesh.shrink_fatten", icon::ARROWS_VERTICAL),
		("mesh.push_pull", icon::ARROWS_IN),
		("mesh.shear", icon::PARALLELOGRAM),
		("mesh.bend", icon::RAINBOW),
		("mesh.to_sphere", icon::CIRCLE_DASHED),
		("mesh.rip", icon::ARROWS_SPLIT),
	] {
		view3d::register_tool(Mode::Edit, id, i);
	}
}

/// Part of the edited mesh under the pointer: 1 vertex, 2 edge, 4 face, and its number. Vertices win over edges and
/// edges over faces when they are near.
pub fn under(cx: &Cx, v: &View, vp: &Vp, p: Pos2, r: f32, bits: u32) -> Option<(u32, u32)> {
	let q = pick::near(&cx.draw, v, vp, p, r, bits)?;
	let far = |i: usize| V2::new((i as u32 % q.w) as f32 - q.w as f32 * 0.5, (i as u32 / q.w) as f32 - q.h as f32 * 0.5).length() / vp.ppp;
	let late = |k: u32| match k { 1 => 0.0, 2 => 4.0, _ => r };
	(0..q.ids.len()).filter_map(|i| Renderer::element(v, q.ids[i]).map(|e| (e, far(i) + late(e.0)))).min_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0)
}
fn bits(cx: &Cx) -> u32 {
	let t = &cx.s.doc.active_scene().tools;
	(t.select_vert as u32 | (t.select_edge as u32) << 1 | (t.select_face as u32) << 2).max(1)
}
fn mesh(cx: &Cx) -> Option<&Mesh> {
	cx.s.active_mesh().ok().and_then(|m| cx.s.doc.meshes.get(m.1))
}

pub fn click(cx: &mut Cx, vp: &Vp, v: &View, p: Pos2, m: Modifiers) {
	let action = if m.shift { "toggle" } else { "set" };
	// the shift key adds to what is there, whatever the click means
	let id = keys::clicked(&cx.s.reg, PointerButton::Primary, Modifiers { shift: false, ..m }, "edit");
	if let Some(id @ ("mesh.select_loop" | "mesh.select_ring")) = id {
		let Some((2, e)) = under(cx, v, vp, p, 20.0, 2) else { return };
		cx.run(id, json!({ "edge": e, "action": action }));
		return;
	}
	let Some((k, i)) = under(cx, v, vp, p, 14.0, bits(cx)) else {
		if !m.shift && !m.command {
			cx.run("mesh.select_none", json!({}));
		}
		return;
	};
	if id == Some("mesh.select_path") && mesh(cx).is_some_and(|m| !pick::picked(m).is_empty()) {
		cx.run("mesh.select_path", json!({ "to": i, "fill": m.shift }));
		return;
	}
	let name = match k { 1 => "verts", 2 => "edges", _ => "faces" };
	cx.run("mesh.select", json!({ name: [i], "action": action }));
}
/// The menu of the right button.
pub fn context_menu(cx: &Cx) -> &'static str {
	match view3d::context(cx) {
		"edit" => match bits(cx) { b if b & 1 != 0 => "Context/Vertex", b if b & 2 != 0 => "Context/Edge", _ => "Context/Face" },
		"curve" => "Context/Curve",
		_ => "",
	}
}

/// Ctrl + right click: draw the selection out to the pointer, or put a vertex there when nothing is selected.
fn hook(cx: &mut Cx, ui: &mut Ui, resp: &egui::Response, vp: &Vp, _: &View) -> bool {
	let m = ui.input(|i| i.modifiers);
	if view3d::context(cx) != "edit" || !m.command || m.shift || m.alt || !resp.clicked_by(PointerButton::Secondary) {
		return false;
	}
	let Some(at) = resp.interact_pointer_pos() else { return false };
	let s = cx.scene();
	let c = pick::center(cx, &s).filter(|_| mesh(cx).is_some_and(|m| !pick::picked(m).is_empty()));
	let Some(q) = vp.plane(at, c.unwrap_or(cx.s.doc.active_scene().cursor.location), vp.forward()) else { return true };
	match c {
		Some(c) => cx.run("mesh.extrude", json!({ "translate": q - c })),
		None => cx.run("object.add_mesh", json!({ "kind": "point", "location": q })),
	};
	true
}
fn keys(cx: &mut Cx, _: &Ui, vp: &Vp, v: Option<&View>, at: Pos2) {
	if view3d::context(cx) != "edit" {
		return;
	}
	for (k, m) in [("M", "Merge"), ("P", "Separate"), ("Alt+E", "Extrude"), ("Ctrl+E", "Edge"), ("Ctrl+F", "Face"), ("Ctrl+V", "Vertex"), ("U", "UV"), ("Alt+N", "Normals"), ("Alt+M", "Split"), ("Ctrl+G", "Mesh/Vertex Groups")] {
		if cx.press(k) {
			cx.popup = Some((m.into(), at));
		}
	}
	if cx.press("Shift+G") {
		cx.popup = Some((match bits(cx) { b if b & 1 != 0 => "Vertex/Similar", b if b & 2 != 0 => "Edge/Similar", _ => "Face/Similar" }.into(), at));
	}
	for (k, m) in [("1", "vert"), ("2", "edge"), ("3", "face")] {
		if cx.press(&format!("Shift+{k}")) {
			cx.run("mesh.select_mode", json!({ "mode": m, "extend": true }));
		}
		if cx.press(&format!("Ctrl+{k}")) {
			cx.run("mesh.select_mode", json!({ "mode": m, "expand": true }));
		}
	}
	if cx.press("Shift+H") {
		cx.run("mesh.hide", json!({ "unselected": true }));
	}
	if cx.press("Shift+Ctrl+N") {
		cx.run("mesh.recalc_normals", json!({ "inside": true }));
	}
	if cx.press("Ctrl+Shift+B") {
		cx.invoke_with("mesh.bevel", json!({ "affect": "vertices" }));
	}
	if cx.press("Shift+K") {
		cx.invoke_with("mesh.knife", json!({ "only_selected": true }));
	}
	for (k, action) in [("L", "add"), ("Shift+L", "remove")] {
		if !cx.press(k) {
			continue;
		}
		let faces = bits(cx) == 4;
		let Some((kind, i)) = v.and_then(|v| under(cx, v, vp, at, 30.0, 7)) else { continue };
		let mut p = match kind {
			1 => json!({ "verts": [i] }),
			2 => json!({ "verts": mesh(cx).map(|m| m.edges[i as usize]).unwrap_or_default() }),
			_ => json!({ "faces": [i] }),
		};
		p["action"] = action.into();
		if faces {
			p["delimit"] = json!(["seam"]);
		}
		cx.run("mesh.select_linked", p);
	}
}

fn begin(cx: &mut Cx, vp: &Vp, v: Option<&View>, at: Pos2, id: &str, s: &Start) -> Option<Box<dyn Modal>> {
	if !["mesh.loop_cut", "mesh.knife", "mesh.bisect", "uv.project_from_view"].contains(&id) || view3d::context(cx) != "edit" {
		return None;
	}
	cx.commit();
	let scene = cx.scene();
	let w = scene.world.matrix(cx.s.active_mesh().ok()?.0);
	match id {
		"mesh.loop_cut" if !s.hold && s.params.get("edge").is_none() => Some(Box::new(LoopCut { topo: Arc::new(Topo::new(mesh(cx)?)), w, cuts: s.params["cuts"].as_u64().unwrap_or(1) as usize, typed: String::new(), edge: None, ring: Vec::new() })),
		"mesh.knife" => {
			let mut k = Knife { topo: Arc::new(Topo::new(mesh(cx)?)), w, segs: Vec::new(), last: None, live: None, through: s.params["cut_through"] == true, chosen: s.params["only_selected"] == true, turn: false, axis: None, lens: None, sight: None };
			if s.hold {
				k.look(cx, vp, v);
				k.follow(cx, vp, v, at, Modifiers::NONE);
				k.put(vp);
			}
			Some(Box::new(k))
		}
		"mesh.bisect" => {
			if !mesh(cx).is_some_and(|m| m.bools(attr::SEL_FACE).is_some_and(|b| b.iter().any(|x| *x != 0))) {
				cx.fail(tr("Select the faces to cut first"));
				return Some(Box::new(Nothing));
			}
			let c = pick::center(cx, &scene).unwrap_or(Vec3::ZERO);
			Some(Box::new(Bisect { base: cx.s.snapshot(), params: s.params.clone(), from: s.hold.then_some(at), c, now: at, shown: None }))
		}
		"uv.project_from_view" => {
			let mut p = Cx::map(&s.params);
			p.insert("matrix".into(), json!(modal::projection(vp).to_cols_array()));
			if cx.s.reg.get(id).is_some_and(|c| c.schema["properties"].get("aspect").is_some()) {
				p.insert("aspect".into(), json!(vp.rect.width() / vp.rect.height().max(1.0)));
			}
			cx.run(id, Json::Object(p));
			Some(Box::new(Nothing))
		}
		_ => None,
	}
}
/// Everything was done at once.
pub struct Nothing;
impl Modal for Nothing {
	fn update(&mut self, _: &mut Cx, _: &mut Ui, _: &Vp, _: Option<&View>) -> State {
		State::Done
	}
}

/// What the mouse did in this frame, for tools of their own.
pub struct Mouse {
	pub at: Pos2,
	pub pressed: bool,
	pub released: bool,
	pub down: bool,
	pub double: bool,
	pub right: bool,
	pub wheel: f32,
	pub mods: Modifiers,
}
pub fn mouse(ui: &Ui) -> Mouse {
	ui.input(|i| Mouse {
		at: i.pointer.latest_pos().unwrap_or_default(),
		pressed: i.pointer.primary_pressed(),
		released: i.pointer.primary_released(),
		down: i.pointer.primary_down(),
		double: i.pointer.button_double_clicked(PointerButton::Primary),
		right: i.pointer.secondary_pressed(),
		wheel: i.events.iter().filter_map(|e| if let egui::Event::MouseWheel { delta, .. } = e { Some(delta.y.signum()) } else { None }).sum(),
		mods: i.modifiers,
	})
}
fn digit(p: &Press) -> Option<char> {
	let n = p.key.name();
	(n.len() == 1).then(|| n.chars().next()).flatten().filter(|c| c.is_ascii_digit())
}
const LINE: u32 = rgba(134, 250, 220, 255);

// ---- loop cut
struct LoopCut {
	topo: Arc<Topo>,
	w: Mat4,
	cuts: usize,
	typed: String,
	edge: Option<u32>,
	/// both ends of every edge the cut goes over, all in the same direction; pairs of neighbours
	ring: Vec<[[Vec3; 2]; 2]>,
}
impl LoopCut {
	/// The edges a cut through `e` crosses, as the steps from one to the next.
	fn trace(&self, e: u32) -> Vec<[[Vec3; 2]; 2]> {
		let t = &self.topo;
		let l = r3d_geom::edit::cut::ring_from(t, e, t.ev[e as usize][0]);
		let from: rustc_hash::FxHashMap<u32, u32> = l.iter().copied().collect();
		let ends = |e: u32| {
			let [a, b] = t.ev[e as usize];
			let l = if from[&e] == a { [a, b] } else { [b, a] };
			l.map(|v| self.w.transform_point3(t.co[v as usize]))
		};
		let mut out = Vec::new();
		for &(e, _) in &l {
			for c in t.corners_of(e) {
				if let Some(o) = t.across(c).map(|o| t.ce[o as usize]).filter(|o| *o > e && from.contains_key(o)) {
					out.push([ends(e), ends(o)]);
				}
			}
		}
		if out.is_empty() {
			out.push([ends(e), ends(e)]);
		}
		out
	}
	fn n(&self) -> usize {
		self.cuts.clamp(1, 1000)
	}
}
impl Modal for LoopCut {
	fn update(&mut self, cx: &mut Cx, ui: &mut Ui, vp: &Vp, v: Option<&View>) -> State {
		let m = mouse(ui);
		let mut go = false;
		for p in std::mem::take(&mut cx.presses) {
			match p.key {
				Key::Escape => return State::Cancelled,
				Key::Enter | Key::Space => go = true,
				Key::PageUp | Key::Plus | Key::Equals => self.cuts += 1,
				Key::PageDown | Key::Minus => self.cuts = self.cuts.saturating_sub(1).max(1),
				Key::Backspace => {
					self.typed.pop();
					self.cuts = self.typed.parse().unwrap_or(1);
				}
				_ => {
					if let Some(c) = digit(&p) {
						self.typed.push(c);
						self.cuts = self.typed.parse().unwrap_or(1).min(1000);
					}
				}
			}
		}
		if m.right {
			cx.muted = true;
			return State::Cancelled;
		}
		self.cuts = (self.cuts as i64 + m.wheel as i64).clamp(1, 1000) as usize;
		let e = v.filter(|_| vp.rect.contains(m.at)).and_then(|v| under(cx, v, vp, m.at, 45.0, 2)).map(|e| e.1).filter(|e| (*e as usize) < self.topo.ev.len());
		if e != self.edge {
			self.edge = e;
			self.ring = e.map(|e| self.trace(e)).unwrap_or_default();
		}
		cx.hint = format!("{}   {}: {}      {}", tr("Loop Cut and Slide"), tr("Cuts"), self.n(), tr("Click: cut, then slide, wheel or digits: number of cuts, Enter: cut in the middle, Esc: cancel"));
		let Some(e) = self.edge.filter(|_| go || m.pressed) else { return State::Going };
		let p = json!({ "edge": e, "cuts": self.n() });
		if go {
			cx.run("mesh.loop_cut", p);
		} else {
			// the button that went down now also ends the sliding when it is held and moved
			cx.start = Some(Start { params: p, ..Start::new(What::Command("mesh.loop_cut")) });
		}
		State::Done
	}
	fn marks(&self, _: &Cx, _: &Vp, o: &mut Overlay) {
		o.front = true;
		for i in 0..self.n() {
			let k = (i + 1) as f32 / (self.n() + 1) as f32;
			for [a, b] in &self.ring {
				o.line(a[0].lerp(a[1], k), b[0].lerp(b[1], k), LINE, 2.0);
			}
		}
		o.front = false;
	}
	fn wheel(&self) -> bool {
		true
	}
}

// ---- knife
#[derive(Clone, Copy, Debug)]
struct Spot {
	/// in the space of the object
	p: Vec3,
	/// 0 = beside the mesh, 1 = vertex, 2 = edge, 4 = face, 8 = a point or line of the knife itself
	kind: u32,
	of: u32,
}
struct Seg {
	a: Spot,
	b: Spot,
	/// where the line passes visible edges, in order, with the edge
	over: Vec<(Vec3, u32)>,
	/// the line goes on from the one before
	joined: bool,
	/// where it was drawn from: the eye in perspective, and the direction of view
	from: (Option<Vec3>, Vec3),
}
struct Knife {
	topo: Arc<Topo>,
	w: Mat4,
	segs: Vec<Seg>,
	/// where the next line begins, and whether a line leads there
	last: Option<(Spot, bool)>,
	live: Option<(Spot, Vec<(Vec3, u32)>)>,
	through: bool,
	chosen: bool,
	/// only directions in steps on the screen
	turn: bool,
	axis: Option<usize>,
	lens: Option<[f32; 16]>,
	sight: Option<Sight>,
}
impl Knife {
	/// Remember what the view shows, for telling what is hidden.
	fn look(&mut self, cx: &Cx, vp: &Vp, v: Option<&View>) {
		let l = (vp.lens.projection(vp.rect.width() / vp.rect.height().max(1.0)) * vp.lens.view()).to_cols_array();
		if self.lens != Some(l) {
			// the picture of this frame is not drawn yet
			(self.lens, self.sight) = (Some(l), None);
		} else if self.sight.is_none() {
			self.sight = v.and_then(|v| Sight::new(&cx.draw, v));
		}
	}
	fn world(&self, p: Vec3) -> Vec3 {
		self.w.transform_point3(p)
	}
	fn eye(&self, vp: &Vp) -> Option<Vec3> {
		(!vp.ortho()).then(|| vp.lens.position())
	}
	fn spot(&self, cx: &Cx, vp: &Vp, v: Option<&View>, p: Pos2, m: Modifiers) -> Spot {
		let inv = self.w.inverse();
		let free = m.command;
		// points and lines of the knife itself
		let on = |q: Vec3| vp.at(self.world(q));
		if !free {
			let own = self.segs.iter().flat_map(|s| [s.a.p, s.b.p]).chain(self.last.map(|l| l.0.p));
			if let Some((_, q)) = own.filter_map(|q| Some((on(q)?.distance(p), q))).filter(|x| x.0 < 9.0).min_by(|a, b| a.0.total_cmp(&b.0)) {
				return Spot { p: q, kind: 8, of: 0 };
			}
			for s in &self.segs {
				if let (Some(a), Some(b)) = (on(s.a.p), on(s.b.p)) {
					let d = b - a;
					let k = ((p - a).dot(d) / d.length_sq().max(1e-6)).clamp(0.0, 1.0);
					if (a + d * k).distance(p) < 6.0 && s.a.kind != 0 && s.b.kind != 0 && s.over.is_empty() {
						let (a, b) = (self.world(s.a.p), self.world(s.b.p));
						return Spot { p: inv.transform_point3(along_edge(vp, a, b, p)), kind: 8, of: 0 };
					}
				}
			}
		}
		let t = &self.topo;
		let Some(v) = v else { return self.beside(vp, p) };
		if !free && self.axis.is_none() && !self.turn && let Some((1, i)) = under(cx, v, vp, p, 10.0, 1).filter(|e| (e.1 as usize) < t.co.len()) {
			return Spot { p: t.co[i as usize], kind: 1, of: i };
		}
		if !free && let Some((2, e)) = under(cx, v, vp, p, 8.0, 2).filter(|e| (e.1 as usize) < t.ev.len()) {
			let [a, b] = t.ev[e as usize].map(|v| self.world(t.co[v as usize]));
			let mut q = if m.shift { (a + b) * 0.5 } else { along_edge(vp, a, b, p) };
			// on a line with a fixed direction only the crossing is on it
			if let Some((l, _)) = self.last.filter(|_| self.turn || self.axis.is_some())
				&& let Some((_, x)) = crossing(vp, self.world(l.p), vp.ray(p), a, b)
			{
				q = x;
			}
			return Spot { p: inv.transform_point3(q), kind: 2, of: e };
		}
		match under(cx, v, vp, p, 0.0, 4) {
			Some((4, f)) if (f as usize) < t.fsel.len() => {
				let (o, n) = (self.world(t.face_center(f)), (self.w.inverse().transpose().transform_vector3(t.face_normal(f))).normalize_or_zero());
				let q = vp.plane(p, o, n).unwrap_or(o);
				Spot { p: inv.transform_point3(q), kind: 4, of: f }
			}
			_ => self.beside(vp, p),
		}
	}
	/// A point next to the mesh, as deep in the view as the mesh is.
	fn beside(&self, vp: &Vp, p: Pos2) -> Spot {
		let c = self.last.map_or(self.w.w_axis.truncate(), |l| self.world(l.0.p));
		Spot { p: self.w.inverse().transform_point3(vp.plane(p, c, vp.forward()).unwrap_or(c)), kind: 0, of: 0 }
	}
	/// Visible places where the line on the screen between two points passes edges.
	fn over(&self, vp: &Vp, a: Spot, b: Spot) -> Vec<(Vec3, u32)> {
		let (wa, wb) = (self.world(a.p), self.world(b.p));
		let (Some(pa), Some(pb)) = (vp.at(wa), vp.at(wb)) else { return Vec::new() };
		if pa.distance(pb) < 1.0 {
			return Vec::new();
		}
		let t = &self.topo;
		let ends = |s: Spot, e: u32| s.kind == 2 && s.of == e || s.kind == 1 && t.ev[e as usize].contains(&s.of);
		let ray = vp.ray(pb);
		let inv = self.w.inverse();
		let d = pb - pa;
		// edges right behind the one an end is snapped to are not passed
		let slack = |s: Spot| if self.through || s.kind == 0 || s.kind == 4 { 0.0 } else { 1.0 / d.length() };
		let (from, to) = (slack(a), 1.0 - slack(b));
		let mut l: Vec<(f32, Vec3, u32)> = (0..t.ev.len() as u32)
			.into_par_iter()
			.filter(|&e| t.ehide[e as usize] == 0 && !ends(a, e) && !ends(b, e))
			.filter_map(|e| {
				let [x, y] = t.ev[e as usize].map(|v| self.world(t.co[v as usize]));
				let (_, q) = crossing(vp, wa, ray, x, y)?;
				let s = (vp.at(q)? - pa).dot(d) / d.length_sq();
				(s > from && s < to && (self.through || self.sight.as_ref().is_none_or(|s| s.sees(vp, q)))).then(|| (s, inv.transform_point3(q), e))
			})
			.collect();
		l.sort_by(|a, b| a.0.total_cmp(&b.0));
		if !self.through {
			// at the outline of the mesh an edge can lie right behind another one
			let deep = |p: Vec3| (self.world(p) - vp.lens.position()).dot(vp.forward());
			l.dedup_by(|b, a| {
				let same = (b.0 - a.0) * d.length() < 0.75 && deep(a.1) != deep(b.1) && self.apart(a.2, b.2);
				if same && deep(b.1) < deep(a.1) {
					*a = *b;
				}
				same
			});
		}
		l.into_iter().map(|x| (x.1, x.2)).collect()
	}
	/// Two edges without a face in common.
	fn apart(&self, a: u32, b: u32) -> bool {
		!self.topo.faces_of(a).any(|f| self.topo.faces_of(b).any(|g| f == g))
	}
	fn follow(&mut self, cx: &Cx, vp: &Vp, v: Option<&View>, at: Pos2, m: Modifiers) {
		let mut p = at;
		if let Some(c) = self.last.and_then(|l| vp.at(self.world(l.0.p))) {
			let mut dirs: Vec<V2> = Vec::new();
			if let Some(a) = self.axis {
				let l = self.world(self.last.unwrap().0.p);
				let u = vp.unit(l) * 100.0;
				dirs.extend(vp.at(l + Vec3::AXES[a] * u).map(|q| q - c));
			} else if self.turn {
				let step = cx.s.doc.active_scene().tools.snap_angle.max(0.02);
				dirs.push(V2::angled(((p - c).angle() / step).round() * step));
			}
			if let Some(d) = dirs.first().filter(|d| d.length() > 1e-3).map(|d| d.normalized()) {
				p = c + d * (p - c).dot(d);
			}
		}
		let s = self.spot(cx, vp, v, p, m);
		let over = self.last.map(|l| self.over(vp, l.0, s)).unwrap_or_default();
		self.live = Some((s, over));
	}
	fn put(&mut self, vp: &Vp) {
		let Some((s, over)) = self.live.take() else { return };
		if let Some((a, joined)) = self.last {
			if a.p.distance(s.p) < 1e-7 {
				return;
			}
			self.segs.push(Seg { a, b: s, over, joined, from: (self.eye(vp), vp.forward()) });
			self.last = Some((s, true));
		} else {
			self.last = Some((s, false));
		}
	}
	/// The lines as the command wants them, only what lies on the mesh: for every view something was drawn in.
	fn calls(&self) -> Vec<Json> {
		let mut out: Vec<Json> = Vec::new();
		let mut i = 0;
		while i < self.segs.len() {
			let from = self.segs[i].from;
			let n = self.segs[i..].iter().take_while(|s| s.from == from).count();
			let l = self.lines(&self.segs[i..i + n]);
			i += n;
			if l.is_empty() {
				continue;
			}
			let mut p = json!({ "points": l[0], "cut_through": self.through, "only_selected": self.chosen });
			if l.len() > 1 {
				p["more"] = json!(&l[1..]);
			}
			match from.0 {
				Some(e) => p["eye"] = json!(e),
				None => p["direction"] = json!(from.1),
			}
			out.push(p);
		}
		out
	}
	fn lines(&self, segs: &[Seg]) -> Vec<Vec<Vec3>> {
		let t = &self.topo;
		let faces = |s: (Option<u32>, Spot)| -> Vec<u32> {
			match (s.0, s.1) {
				(Some(e), _) => t.faces_of(e).collect(),
				(_, Spot { kind: 1, of, .. }) => t.corners_at(of).map(|c| t.cf[c as usize]).collect(),
				(_, Spot { kind: 2, of, .. }) => t.faces_of(of).collect(),
				(_, Spot { kind: 4, of, .. }) => vec![of],
				_ => Vec::new(),
			}
		};
		let mut out: Vec<Vec<Vec3>> = Vec::new();
		let mut open = false;
		for s in segs {
			if !open || !s.joined {
				out.push(Vec::new());
			}
			if self.through {
				let l = out.last_mut().unwrap();
				if l.is_empty() {
					l.push(s.a.p);
				}
				l.push(s.b.p);
				open = true;
				continue;
			}
			// everything the line passes, one after the other
			let mut l: Vec<(Vec3, Vec<u32>, bool)> = Vec::new();
			let end = |x: Spot| (x.p, faces((None, x)), x.kind == 8);
			if s.a.kind != 0 {
				l.push(end(s.a));
			}
			l.extend(s.over.iter().map(|x| (x.0, faces((Some(x.1), s.a)), false)));
			if s.b.kind != 0 {
				l.push(end(s.b));
			}
			let near = |a: &(Vec3, Vec<u32>, bool), b: &(Vec3, Vec<u32>, bool)| a.2 || b.2 || a.1.iter().any(|f| b.1.contains(f));
			let whole = l.windows(2).all(|w| near(&w[0], &w[1]));
			let cur = out.last_mut().unwrap();
			if cur.is_empty() {
				cur.extend(l.first().map(|x| x.0));
			}
			if whole {
				// the command finds the way over the edges between the ends itself
				cur.extend(l.last().filter(|_| l.len() > 1).map(|x| x.0));
			} else {
				for w in l.windows(2) {
					if !near(&w[0], &w[1]) {
						out.push(vec![w[1].0]);
					} else {
						out.last_mut().unwrap().push(w[1].0);
					}
				}
			}
			open = s.b.kind != 0;
		}
		out.retain(|l| l.len() > 1);
		out
	}
}
/// The place on an edge in the world that is seen at a point of the screen, or next to it.
fn along_edge(vp: &Vp, a: Vec3, b: Vec3, p: Pos2) -> Vec3 {
	let (o, r) = vp.ray(p);
	let e = b - a;
	let n = r.cross(e).cross(r);
	let k = if n.dot(e).abs() > 1e-12 { ((o - a).dot(n) / n.dot(e)).clamp(0.0, 1.0) } else { 0.0 };
	a + e * k
}
/// Where an edge passes the plane through the eye, a point and a ray.
fn crossing(vp: &Vp, p: Vec3, ray: (Vec3, Vec3), a: Vec3, b: Vec3) -> Option<(f32, Vec3)> {
	let to = if vp.ortho() { ray.0 - p } else { p - vp.lens.position() };
	let n = ray.1.cross(to).try_normalize()?;
	let (da, db) = ((a - p).dot(n), (b - p).dot(n));
	((da > 0.0) != (db > 0.0)).then(|| { let k = da / (da - db); (k, a + (b - a) * k) })
}
impl Modal for Knife {
	fn update(&mut self, cx: &mut Cx, ui: &mut Ui, vp: &Vp, v: Option<&View>) -> State {
		let m = mouse(ui);
		self.look(cx, vp, v);
		let mut done = false;
		for p in std::mem::take(&mut cx.presses) {
			match p.key {
				Key::Escape => return State::Cancelled,
				Key::Enter | Key::Space => done = true,
				Key::Z if p.mods.command => self.back(),
				Key::Backspace => self.back(),
				Key::C if !p.mods.command => {
					self.through = !self.through;
					self.live = None;
				}
				Key::A => (self.turn, self.axis) = (!self.turn, None),
				Key::X | Key::Y | Key::Z => {
					let a = [Key::X, Key::Y, Key::Z].iter().position(|k| *k == p.key);
					(self.axis, self.turn) = (if self.axis == a { None } else { a }, false);
				}
				Key::E => (self.last, self.live) = (None, None),
				_ => {}
			}
		}
		if m.right {
			cx.muted = true;
			// the line that is being drawn ends; without one the knife is put away
			if self.last.take().is_none() {
				if self.segs.is_empty() {
					return State::Cancelled;
				}
				done = true;
			}
		}
		if vp.rect.contains(m.at) {
			self.follow(cx, vp, v, m.at, m.mods);
			if m.double && self.segs.len() > 1 {
				// back to where the line began
				let first = self.segs.iter().rposition(|s| !s.joined).map(|i| self.segs[i].a);
				if let (Some(f), Some(l)) = (first, self.last) {
					let over = self.over(vp, l.0, f);
					self.live = Some((f, over));
					self.put(vp);
					(self.last, self.live) = (None, None);
				}
			} else if m.pressed {
				let ring = self.live.as_ref().is_some_and(|l| l.0.kind == 8);
				self.put(vp);
				// a line that comes back to its beginning is complete
				let first = self.segs.iter().rposition(|s| !s.joined).map(|i| self.segs[i].a.p);
				if ring && self.segs.last().is_some_and(|s| Some(s.b.p) == first) {
					(self.last, self.live) = (None, None);
				}
			}
		}
		if done {
			let l = self.calls();
			match l.len() {
				0 => return State::Cancelled,
				1 => { cx.run("mesh.knife", l[0].clone()); }
				_ => cx.batch(tr("Knife"), l.into_iter().map(|p| json!({ "id": "mesh.knife", "params": p })).collect()),
			}
			return State::Done;
		}
		let on = |b: bool| tr(if b { "on" } else { "off" });
		cx.hint = format!("{}      {}   C: {} ({})   A: {} ({})   X Y Z: {}", tr("Knife"), tr("Click: point, double-click: close, E: new line, Ctrl+Z: take back, Enter: cut, Shift: middle of the edge, Ctrl: no snapping"), tr("cut through"), on(self.through), tr("fixed angles"), on(self.turn), tr("axis"));
		State::Going
	}
	fn marks(&self, _: &Cx, vp: &Vp, o: &mut Overlay) {
		o.front = true;
		let dot = |s: &Spot, o: &mut Overlay| match s.kind {
			0 => {}
			1 => o.dot(self.world(s.p), LINE, 11.0, 1),
			2 => o.dot(self.world(s.p), LINE, 9.0, 2),
			8 => o.dot(self.world(s.p), rgba(120, 220, 255, 255), 10.0, 0),
			_ => o.dot(self.world(s.p), LINE, 7.0, 0),
		};
		let line = |a: &Spot, b: &Spot, over: &[(Vec3, u32)], c: u32, o: &mut Overlay| {
			o.line(self.world(a.p), self.world(b.p), c, 1.6);
			over.iter().for_each(|x| o.dot(self.world(x.0), rgba(230, 70, 60, 255), 6.0, 1));
		};
		for s in &self.segs {
			line(&s.a, &s.b, &s.over, LINE, o);
			dot(&s.a, o);
			dot(&s.b, o);
		}
		if let (Some((a, _)), Some((b, over))) = (&self.last, &self.live) {
			line(a, b, over, rgba(134, 250, 220, 190), o);
			dot(a, o);
		}
		if let Some((s, _)) = &self.live {
			dot(s, o);
		}
		if let (Some(a), Some((l, _))) = (self.axis, &self.last) {
			let p = self.world(l.p);
			let d = Vec3::AXES[a] * vp.unit(p) * 4000.0;
			o.line(p - d, p + d, [rgba(222, 64, 80, 160), rgba(124, 190, 58, 160), rgba(62, 134, 232, 160)][a], 1.0);
		}
		o.front = false;
	}
	fn front(&self, _: &Cx, vp: &Vp, p: &egui::Painter) {
		if let Some(q) = self.live.as_ref().and_then(|l| vp.at(self.world(l.0.p))).filter(|_| self.last.is_none()) {
			p.circle_stroke(q, 7.0, egui::Stroke::new(1.0, egui::Color32::from_white_alpha(140)));
		}
	}
}
impl Knife {
	fn back(&mut self) {
		self.live = None;
		self.last = match self.segs.pop() {
			Some(s) => Some((s.a, s.joined)),
			None => None,
		};
	}
}

// ---- bisect
struct Bisect {
	base: (Document, Mode),
	params: Json,
	from: Option<Pos2>,
	c: Vec3,
	now: Pos2,
	shown: Option<Json>,
}
impl Bisect {
	fn plane(&self, vp: &Vp) -> Option<Json> {
		let (a, b) = (self.from?, self.now);
		if a.distance(b) < 3.0 {
			return None;
		}
		let ((o, d), (o2, d2)) = (vp.ray(a), vp.ray(b));
		let n = if vp.ortho() { d.cross(o2 - o) } else { d.cross(d2) }.try_normalize()?;
		let mut p = self.params.clone();
		p["point"] = json!(vp.plane(a, self.c, vp.forward()).unwrap_or(o));
		p["normal"] = json!(n);
		Some(p)
	}
}
impl Modal for Bisect {
	fn update(&mut self, cx: &mut Cx, ui: &mut Ui, vp: &Vp, _: Option<&View>) -> State {
		let m = mouse(ui);
		self.now = m.at;
		if cx.presses.drain(..).any(|p| p.key == Key::Escape) || m.right {
			cx.muted = m.right;
			cx.s.restore(self.base.clone());
			return State::Cancelled;
		}
		if m.pressed && vp.rect.contains(m.at) {
			self.from = Some(m.at);
		}
		let p = self.plane(vp);
		if p != self.shown && let Some(p) = &p {
			cx.s.restore(self.base.clone());
			if cx.s.quiet("mesh.bisect", p.clone()).is_err() {
				cx.s.restore(self.base.clone());
			}
		}
		self.shown = p.clone();
		cx.hint = format!("{}      {}", tr("Bisect"), tr("Draw a line across the selected faces, Esc: cancel"));
		if m.released && self.from.is_some() {
			cx.s.restore(self.base.clone());
			let Some(p) = p else {
				self.from = None;
				return State::Going;
			};
			cx.run("mesh.bisect", p);
			return State::Done;
		}
		State::Going
	}
	fn front(&self, _: &Cx, _: &Vp, p: &egui::Painter) {
		if let Some(a) = self.from {
			let s = egui::Stroke::new(1.4, crate::theme::ACCENT_HOT);
			p.line_segment([a, self.now], s);
			p.circle_filled(a, 3.0, s.color);
		}
	}
}
