//! Bones in the 3D view: how they are drawn and picked, where the tools take hold of them, and the ways things move
//! along.
use super::view3d::{self, Region};
use crate::cx::Cx;
use crate::i18n::tr;
use crate::pick::{self, Vp};
use crate::props::{Num, labelled};
use crate::theme;
use egui::{Align2, Color32, FontId, Pos2, Ui, Vec2 as V2};
use egui_phosphor::regular as icon;
use glam::{Mat3, Mat4, Vec3};
use r3d_core::defs::{self, DefKind};
use r3d_core::{Armature, Constraint, DataKind, Document, Id, Mesh, Mode, Object, Value};
use r3d_eval::EvalScene;
use r3d_render::view::{Look, Overlay, rgba};
use r3d_rig::bone_edit as be;
use r3d_rig::bones::{NONE, Rig, rig_of};
use rustc_hash::FxHasher;
use serde_json::{Value as Json, json};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock};

pub fn register() {
	view3d::register_marks(draw);
	view3d::register_front(texts);
	view3d::register_hook(Mode::Edit, extrude_to);
	view3d::register_select(Mode::Edit, select);
	view3d::register_select(Mode::Pose, select);
	view3d::register_tool(Mode::Edit, "bone.extrude", icon::ARROW_LINE_UP);
	pick::register_points(Mode::Edit, DataKind::Armature, points);
	pick::register_points(Mode::Pose, DataKind::Armature, points);
	view3d::register_panel_if(Mode::Object, "Motion Paths", |_| true, path_panel);
	view3d::register_panel_if(Mode::Pose, "Motion Paths", |_| true, path_panel);
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State {
	Object,
	Edit,
	Pose,
	/// seen while the weights of its mesh are painted
	Paint,
}
/// An armature as it stands in the view.
pub struct Shown<'a> {
	pub id: Id<Object>,
	pub x: &'a Object,
	pub arm: &'a Armature,
	pub rig: Arc<Rig>,
	pub state: State,
	/// bones that are not hidden
	pub on: Vec<bool>,
	world: Mat4,
	pose: &'a [Mat4],
	skin: &'a [Mat4],
}
/// Armature object that moves the active mesh.
pub fn mover(cx: &Cx) -> Option<Id<Object>> {
	let d = &cx.s.doc;
	let x = d.objects.get(cx.active()?)?;
	let is = |o: Id<Object>| d.objects.get(o).is_some_and(|o| o.data_id::<Armature>().is_some());
	x.modifiers.iter().filter(|m| m.kind == "armature").find_map(|m| m.params.get("object")?.as_ref()?.id::<Object>()).filter(|o| is(*o)).or(Some(x.parent).filter(|o| is(*o)))
}
impl<'a> Shown<'a> {
	pub fn new(cx: &Cx, s: &'a EvalScene, id: Id<Object>) -> Option<Shown<'a>> {
		let x = s.doc.objects.get(id)?;
		let a = x.data_id::<Armature>()?;
		let arm = s.doc.armatures.get(a)?;
		let state = match cx.s.mode {
			Mode::Edit if cx.active() == Some(id) => State::Edit,
			Mode::Pose if cx.active() == Some(id) => State::Pose,
			Mode::WeightPaint if mover(cx) == Some(id) => State::Paint,
			_ => State::Object,
		};
		let away: Vec<&str> = arm.collections.iter().filter(|c| c.hidden).map(|c| c.name.as_str()).collect();
		let on = arm.bones.iter().map(|b| !b.hidden && !away.contains(&b.collection.as_str())).collect();
		let p = s.world.poses.get(&id).filter(|p| p.bones.len() == arm.bones.len() && state != State::Edit);
		Some(Shown { id, x, arm, rig: rig_of(&s.doc, a)?, state, on, world: s.world.matrix(id), pose: p.map_or(&[], |p| &p.bones), skin: p.map_or(&[], |p| &p.skin) })
	}
	/// The armature that is worked on, in edit or pose mode.
	pub fn working(cx: &Cx, s: &'a EvalScene) -> Option<Shown<'a>> {
		matches!(cx.s.mode, Mode::Edit | Mode::Pose).then(|| Shown::new(cx, s, cx.active()?)).flatten()
	}
	pub fn matrix(&self, i: usize) -> Mat4 {
		self.world * self.pose.get(i).copied().unwrap_or(self.rig.rest[i])
	}
	pub fn ends(&self, i: usize) -> (Vec3, Vec3) {
		let m = self.matrix(i);
		(m.w_axis.truncate(), m.transform_point3(Vec3::Y * self.rig.length[i]))
	}
	/// Matrices of a bendy bone at its joints; empty for a straight one.
	fn joints(&self, i: usize) -> Vec<Mat4> {
		let Some(b) = self.rig.bendy.iter().find(|b| b.bone == i as u32) else { return Vec::new() };
		let from = self.rig.first[i] as usize + 1;
		b.rest_inv.iter().enumerate().map(|(k, r)| { let rest = r.inverse(); self.world * self.skin.get(from + k).map_or(rest, |s| *s * rest) }).collect()
	}
	/// Half the thickness of a bone at a place along it, 0 at the head and 1 at the tail.
	fn thick(&self, i: usize, t: f32) -> f32 {
		let l = self.rig.length[i];
		match self.arm.display.as_str() {
			"stick" | "wire" => 0.0,
			"bbone" => l * 0.06,
			"envelope" => { let e = &self.rig.envelope[i]; e[0] + (e[1] - e[0]) * t }
			_ => l * 0.1 * if t < 0.1 { t * 10.0 } else { (1.0 - t) / 0.9 },
		}
	}
	/// Selected as a whole.
	pub fn chosen(&self, cx: &Cx, i: usize, tips: &[bool], heads: &[usize]) -> bool {
		match self.state {
			State::Edit => tips[heads[i]] && tips[i],
			State::Pose => self.x.pose.get(&self.rig.names[i]).is_some_and(|p| p.selected),
			State::Paint => active_group(cx).is_some_and(|g| *g == self.rig.names[i]),
			State::Object => false,
		}
	}
	/// What moves a bone besides its own channels: 1 = constraints, 2 = part of a chain, 3 = its end.
	fn moved(&self) -> Vec<u8> {
		let mut l = vec![0u8; self.rig.len()];
		for (n, p) in self.x.pose.iter().filter(|p| !p.1.constraints.is_empty()) {
			let Some(i) = self.rig.bone(n) else { continue };
			for c in p.constraints.iter().filter(|c| !c.mute && c.influence > 0.0) {
				if matches!(c.kind.as_str(), "ik" | "spline_ik") {
					self.rig.chain(i, chain_count(c)).iter().for_each(|k| l[*k as usize] = l[*k as usize].max(2));
					l[i] = 3;
				} else {
					l[i] = l[i].max(1);
				}
			}
		}
		l
	}
}
fn active_group(cx: &Cx) -> Option<&String> {
	let d = &cx.s.doc;
	d.objects.get(cx.active()?)?.data_id::<Mesh>().and_then(|m| d.meshes.get(m)).map(|m| &m.active_group).filter(|g| !g.is_empty())
}
fn param(c: &Constraint, n: &str) -> Option<Value> {
	c.params.get(n).cloned().or_else(|| defs::def(DefKind::Constraint, &c.kind)?.prop(n).map(|p| p.default.clone()))
}
fn chain_count(c: &Constraint) -> usize {
	param(c, "chain_count").and_then(|v| v.as_i64()).unwrap_or(0).max(0) as usize
}
/// All armatures that are visible, the one that is worked on last.
fn shown<'a>(cx: &Cx, s: &'a EvalScene) -> Vec<Shown<'a>> {
	let mut l: Vec<Shown> = r3d_eval::visible_objects(&s.doc, false).into_iter().filter(|(o, _)| s.doc.objects.get(*o).is_some_and(|o| o.data.is_some_and(|d| d.kind == DataKind::Armature))).filter_map(|(o, _)| Shown::new(cx, s, o)).collect();
	l.sort_by_key(|k| k.state != State::Object);
	l
}

// ---- drawing
const DARK: Vec3 = Vec3::new(0.06, 0.06, 0.06);
fn pack(c: Vec3, a: u8) -> u32 {
	let c = (c.clamp(Vec3::ZERO, Vec3::ONE) * 255.0).round();
	rgba(c.x as u8, c.y as u8, c.z as u8, a)
}
/// Light on flat sides, from above over the shoulder of the viewer.
struct Brush<'a> {
	o: &'a mut Overlay,
	eye: Option<Vec3>,
	fwd: Vec3,
	light: Vec3,
	edges: Vec<(u8, u8, bool)>,
}
impl Brush<'_> {
	/// A convex body: only the sides that face the viewer, and their edges. `open`: edges of these corners are left out.
	fn solid(&mut self, p: &[Vec3], faces: &[[u8; 4]], open: &[[u8; 4]], fill: Vec3, alpha: u8, line: u32, width: f32) {
		let mid = p.iter().sum::<Vec3>() / p.len() as f32;
		self.edges.clear();
		for f in faces {
			let q = f.map(|i| p[i as usize]);
			let c = (q[0] + q[1] + q[2] + q[3]) * 0.25;
			let n = (q[1] - q[0]).cross(q[2] - q[0]).normalize_or_zero();
			let n = if n.dot(c - mid) < 0.0 { -n } else { n };
			let seen = n.dot(self.eye.map_or(-self.fwd, |e| e - c)) > 0.0;
			if seen {
				let k = pack(fill * (0.42 + 0.58 * n.dot(self.light).max(0.0)), alpha);
				self.o.tri([q[0], q[1], q[2]], k);
				if f[2] != f[3] {
					self.o.tri([q[0], q[2], q[3]], k);
				}
			}
			for i in 0..4 {
				let (a, b) = (f[i].min(f[(i + 1) % 4]), f[i].max(f[(i + 1) % 4]));
				if a == b {
					continue;
				}
				match self.edges.iter_mut().find(|e| (e.0, e.1) == (a, b)) {
					Some(e) => e.2 |= seen,
					None => self.edges.push((a, b, seen)),
				}
			}
		}
		for (a, b, _) in self.edges.iter().filter(|e| e.2 && !open.iter().any(|r| r.contains(&e.0) && r.contains(&e.1))) {
			self.o.line(p[*a as usize], p[*b as usize], line, width);
		}
	}
}
fn octahedron(m: &Mat4, l: f32) -> [Vec3; 6] {
	let r = l * 0.1;
	[Vec3::ZERO, Vec3::new(r, r, 0.0), Vec3::new(0.0, r, r), Vec3::new(-r, r, 0.0), Vec3::new(0.0, r, -r), Vec3::Y * l].map(|p| m.transform_point3(p))
}
const OCTA: [[u8; 4]; 8] = [[0, 1, 2, 2], [0, 2, 3, 3], [0, 3, 4, 4], [0, 4, 1, 1], [5, 1, 2, 2], [5, 2, 3, 3], [5, 3, 4, 4], [5, 4, 1, 1]];

fn draw(cx: &Cx, s: &EvalScene, vp: &Vp, o: &mut Overlay) {
	paths(cx, s, vp, o);
	for k in shown(cx, s) {
		bones(cx, s, vp, &k, o);
	}
	o.front = false;
}
fn bones(cx: &Cx, s: &EvalScene, vp: &Vp, k: &Shown, o: &mut Overlay) {
	let l = Look::default();
	let (select, active) = match k.state {
		State::Pose | State::Paint => (Vec3::new(0.31, 0.78, 1.0), Vec3::new(0.66, 0.93, 1.0)),
		_ => (l.select, l.active),
	};
	let whole = match k.state {
		State::Object if k.x.selected => Some(if cx.active() == Some(k.id) { active } else { select }),
		_ => None,
	};
	o.front = k.x.show_in_front;
	let n = k.rig.len();
	let (heads, _) = be::joints(k.arm);
	let tips = if k.state == State::Edit { be::selected_joints(k.arm) } else { Vec::new() };
	let moved = if k.state == State::Edit { vec![0; n] } else { k.moved() };
	let color = |i: usize| k.arm.collections.iter().find(|c| c.name == k.arm.bones[i].collection).map(|c| c.color).filter(|c| *c != Vec3::ZERO);
	let eye = (!vp.ortho()).then(|| vp.lens.position());
	// what is far away first: the sides hide each other
	let mut order: Vec<(f32, usize)> = (0..n).filter(|i| k.on[*i]).map(|i| { let (a, b) = k.ends(i); (((a + b) * 0.5 - vp.lens.position()).dot(vp.forward()), i) }).filter(|d| vp.ortho() || d.0 > -k.rig.length[d.1]).collect();
	order.sort_by(|a, b| b.0.total_cmp(&a.0));
	let light = (vp.up() * 0.7 - vp.forward() * 0.65 - vp.right() * 0.35).normalize();
	let mut b = Brush { o, eye, fwd: vp.forward(), light, edges: Vec::new() };
	let see_through = if k.x.show_in_front { 235 } else { 255 };
	for &(_, i) in &order {
		let m = k.matrix(i);
		let len = k.rig.length[i];
		let (h, t) = k.ends(i);
		let Some([ph, pt]) = vp.line(h, t) else { continue };
		if !vp.rect.expand(60.0).intersects(egui::Rect::from_two_pos(ph, pt)) {
			continue;
		}
		let sel = k.chosen(cx, i, &tips, &heads);
		let act = k.state != State::Object && k.arm.active_bone == k.rig.names[i];
		let edge = whole.unwrap_or(if sel { if act { active } else { select } } else { color(i).map_or(DARK, |c| c * 0.35) });
		let grey = match moved[i] {
			3 => Vec3::new(0.80, 0.62, 0.16),
			2 => Vec3::new(0.66, 0.60, 0.36),
			1 => Vec3::new(0.35, 0.62, 0.38),
			_ => color(i).unwrap_or(Vec3::splat(0.60)),
		};
		let fill = if sel { grey.lerp(select, 0.35) } else { grey };
		let (line, wide) = (pack(edge, 255), if sel || whole.is_some() { 1.8 } else { 1.2 });
		let unit = vp.unit((h + t) * 0.5).max(1e-9);
		let px = ph.distance(pt).max(len * m.x_axis.truncate().length() / unit * 0.5);
		// where the ends are, seen from every kind of bone
		let up = k.rig.parent[i];
		let lone = k.arm.bones[i].connected && up != NONE && k.on[up as usize];
		if up != NONE && !k.arm.bones[i].connected && k.on[up as usize] && k.state != State::Object {
			b.o.line(k.ends(up as usize).1, h, rgba(140, 150, 160, 110), 1.0);
		}
		let own = k.x.pose.get(&k.rig.names[i]).filter(|_| k.state != State::Edit);
		if let Some(shape) = own.and_then(|p| s.doc.objects.get(p.custom_shape)).and_then(|x| x.data_id::<Mesh>()).and_then(|x| s.doc.meshes.get(x)) {
			let f = m * Mat4::from_scale(Vec3::splat(len));
			let q: Vec<Vec3> = shape.positions.iter().map(|p| f.transform_point3(*p)).collect();
			let c = pack(if sel || whole.is_some() { edge } else { grey }, 255);
			shape.edges.iter().for_each(|e| b.o.line(q[e[0] as usize], q[e[1] as usize], c, if sel { 2.2 } else { 1.5 }));
			continue;
		}
		if px < 9.0 {
			// too small for details
			b.o.line(h, t, pack(if sel || whole.is_some() { edge } else { grey }, 255), 2.2);
			continue;
		}
		let mut ball = (len * 0.09 * m.y_axis.truncate().length() / unit).clamp(4.5, 13.0);
		match k.arm.display.as_str() {
			"stick" => {
				let way: Vec<Vec3> = bent(k, i, h, t);
				b.o.path(&way, false, pack(if sel || whole.is_some() { edge * 0.55 } else { DARK }, 255), 6.0);
				b.o.path(&way, false, pack(if sel || whole.is_some() { edge } else { grey }, 255), 3.2);
				ball = ball.clamp(6.0, 8.0);
			}
			"wire" => {
				b.o.path(&bent(k, i, h, t), false, line, wide);
				ball = 0.0;
			}
			"bbone" => {
				let mut j = k.joints(i);
				if j.is_empty() {
					j = vec![m, m * Mat4::from_translation(Vec3::Y * len)];
				}
				let w = k.thick(i, 0.0);
				let last = j.len() - 2;
				for (a, q) in j.windows(2).enumerate() {
					let p: Vec<Vec3> = q.iter().flat_map(|m| [(w, w), (-w, w), (-w, -w), (w, -w)].map(|(x, z)| m.transform_point3(Vec3::new(x, 0.0, z)))).collect();
					let mut f = vec![[0, 1, 5, 4], [1, 2, 6, 5], [2, 3, 7, 6], [3, 0, 4, 7]];
					let mut open = Vec::new();
					if a == 0 { f.push([0, 1, 2, 3]) } else { open.push([0, 1, 2, 3]) }
					if a == last { f.push([4, 5, 6, 7]) } else { open.push([4, 5, 6, 7]) }
					b.solid(&p, &f, &open, fill, see_through, line, wide);
				}
				ball = 0.0;
			}
			"envelope" => {
				let size = m.x_axis.truncate().length();
				let [r0, r1, far, _] = k.rig.envelope[i].map(|r| r * size);
				let (x, y) = (vp.right(), vp.up());
				let d = (t - h) - vp.forward() * (t - h).dot(vp.forward());
				let side = d.cross(vp.forward()).normalize_or(x);
				let mut hull = |r0: f32, r1: f32, fill: Option<u32>, line: u32, w: f32| {
					let turn = |c: Vec3, r: f32, i: usize| { let (s, k) = (i as f32 / 24.0 * std::f32::consts::TAU).sin_cos(); c + (x * k + y * s) * r };
					let (a0, a1, b0, b1) = (h + side * r0, t + side * r1, h - side * r0, t - side * r1);
					if let Some(f) = fill {
						for i in 0..24 {
							b.o.tri([h, turn(h, r0, i), turn(h, r0, i + 1)], f);
							b.o.tri([t, turn(t, r1, i), turn(t, r1, i + 1)], f);
						}
						b.o.tri([a0, a1, b1], f);
						b.o.tri([a0, b1, b0], f);
					}
					b.o.circle(h, x * r0, y * r0, 28, line, w);
					b.o.circle(t, x * r1, y * r1, 28, line, w);
					b.o.line(a0, a1, line, w);
					b.o.line(b0, b1, line, w);
				};
				if k.arm.bones[i].deform && k.state != State::Object && (sel || k.state == State::Edit) {
					hull(r0 + far, r1 + far, Some(rgba(255, 255, 255, 14)), rgba(255, 255, 255, if sel { 130 } else { 50 }), 1.0);
				}
				hull(r0, r1, Some(pack(fill * 0.85, 170)), line, wide);
			}
			_ => b.solid(&octahedron(&m, len), &OCTA, &[], fill, see_through, line, wide),
		}
		if k.state == State::Edit {
			ball = ball.max(6.0);
		}
		if ball > 0.0 {
			let mut dot = |p: Vec3, on: bool| {
				let c = if k.state == State::Edit { if on { if act { active } else { select } } else { Vec3::splat(0.78) } } else { fill };
				b.o.dot(p, pack(if on || sel || whole.is_some() { edge * 0.45 } else { DARK }, 255), ball + 2.4, 0);
				b.o.dot(p, pack(c, 255), ball, 0);
			};
			if !lone {
				dot(h, k.state == State::Edit && tips[heads[i]]);
			}
			dot(t, k.state == State::Edit && tips[i]);
		}
		if k.arm.show_axes {
			let c = [rgba(222, 64, 80, 255), rgba(124, 190, 58, 255), rgba(62, 134, 232, 255)];
			let f = b.o.front;
			b.o.front = true;
			for (a, c) in c.into_iter().enumerate() {
				b.o.line(t, t + m.col(a).truncate() * len * 0.22, c, 1.6);
			}
			b.o.front = f;
		}
	}
	// ---- from the end of a chain to its root and to what it reaches for
	if k.state == State::Pose {
		b.o.front = true;
		for (n, p) in k.x.pose.iter().filter(|p| p.1.ik_limit && (p.1.selected || k.arm.active_bone == *p.0)) {
			if let Some(i) = k.rig.bone(n).filter(|i| k.on[*i]) {
				room(k, i, p, b.o);
			}
		}
		for (n, p) in &k.x.pose {
			let Some(i) = k.rig.bone(n).filter(|i| k.on[*i]) else { continue };
			for c in p.constraints.iter().filter(|c| c.kind == "ik" && !c.mute) {
				let strong = p.selected || k.arm.active_bone == *n;
				let col = |a| rgba(255, 170, 40, a);
				let tip = if param(c, "use_tail").and_then(|v| v.as_bool()).unwrap_or(true) { k.ends(i).1 } else { k.ends(i).0 };
				let root = k.rig.chain(i, chain_count(c));
				b.o.line(tip, k.ends(root[0] as usize).0, col(if strong { 200 } else { 70 }), 1.2);
				if strong && s.doc.objects.get(c.target).is_some() {
					let to = s.world.matrix(c.target);
					let to = s.world.poses.get(&c.target).and_then(|p| p.get(&c.subtarget)).map_or(to, |m| to * *m);
					b.o.line(tip, to.w_axis.truncate(), rgba(255, 90, 60, 200), 1.2);
				}
			}
		}
	}
}
/// Where inverse kinematics may turn a bone: the lines its tail can run along, red for turns about X and blue about Z,
/// and green at the tail how far it may roll.
fn room(k: &Shown, i: usize, p: &r3d_core::PoseBone, o: &mut Overlay) {
	let Some(pose) = k.pose.get(i) else { return };
	let base = k.rig.base(k.pose, i);
	let flat = |m: Mat4| Mat3::from_cols(m.x_axis.truncate().normalize_or_zero(), m.y_axis.truncate().normalize_or_zero(), m.z_axis.truncate().normalize_or_zero());
	let base = flat(base);
	let now = r3d_core::mat_euler(base.transpose() * flat(*pose), r3d_core::RotationMode::Xyz);
	let lock = [p.lock_ik_x, p.lock_ik_y, p.lock_ik_z];
	let lo = Vec3::from_array(std::array::from_fn(|a| if lock[a] { now[a] } else { p.ik_min[a] }));
	let hi = Vec3::from_array(std::array::from_fn(|a| if lock[a] { now[a] } else { p.ik_max[a].max(p.ik_min[a]) }));
	let (h, t) = k.ends(i);
	let len = h.distance(t);
	let world = flat(k.world) * base;
	let turn = |x: f32, y: f32, z: f32| world * (Mat3::from_rotation_z(z) * Mat3::from_rotation_y(y) * Mat3::from_rotation_x(x));
	let steps = |a: f32, b: f32| (((b - a) / 0.12).ceil() as usize).clamp(1, 52);
	let mut fan = |l: Vec<Vec3>, c: [u8; 3]| {
		l.windows(2).for_each(|w| o.tri([h, w[0], w[1]], rgba(c[0], c[1], c[2], 34)));
		o.path(&l, false, rgba(c[0], c[1], c[2], 230), 1.6);
		for e in [l[0], l[l.len() - 1]] {
			o.line(h, e, rgba(c[0], c[1], c[2], 120), 1.0);
		}
	};
	let ([red, green, blue], r) = (theme::AXES.map(|c| [c.r(), c.g(), c.b()]), len * 0.8);
	if hi.x - lo.x > 1e-4 {
		let n = steps(lo.x, hi.x);
		for z in if hi.z - lo.z > 1e-4 { vec![lo.z, hi.z] } else { vec![lo.z] } {
			fan((0..=n).map(|j| h + turn(lo.x + (hi.x - lo.x) * j as f32 / n as f32, now.y, z) * Vec3::Y * r).collect(), red);
		}
	}
	if hi.z - lo.z > 1e-4 {
		let n = steps(lo.z, hi.z);
		for x in if hi.x - lo.x > 1e-4 { vec![lo.x, hi.x] } else { vec![lo.x] } {
			fan((0..=n).map(|j| h + turn(x, now.y, lo.z + (hi.z - lo.z) * j as f32 / n as f32) * Vec3::Y * r).collect(), blue);
		}
	}
	if hi.y - lo.y > 1e-4 && hi.y - lo.y < std::f32::consts::TAU - 1e-3 {
		// round the bone as it stands, measured from where it would not be rolled
		let n = steps(lo.y, hi.y);
		let still = turn(now.x, 0.0, now.z);
		let ring = |y: f32| t + Mat3::from_axis_angle(still.y_axis.normalize(), y) * still.x_axis * len * 0.16;
		let l: Vec<Vec3> = (0..=n).map(|j| ring(lo.y + (hi.y - lo.y) * j as f32 / n as f32)).collect();
		o.path(&l, false, rgba(green[0], green[1], green[2], 230), 1.8);
		o.line(t, ring(now.y), rgba(green[0], green[1], green[2], 230), 1.4);
	}
}
/// The line a bone follows.
fn bent(k: &Shown, i: usize, h: Vec3, t: Vec3) -> Vec<Vec3> {
	let j = k.joints(i);
	if j.is_empty() { vec![h, t] } else { j.iter().map(|m| m.w_axis.truncate()).collect() }
}
fn texts(cx: &mut Cx, ui: &mut Ui, _: &egui::Response, vp: &Vp, s: &EvalScene) {
	let p = ui.painter_at(vp.rect);
	let write = |q: Pos2, t: &str, size: f32, c: Color32| {
		p.text(q + V2::splat(1.0), Align2::LEFT_CENTER, t, FontId::proportional(size), Color32::from_black_alpha(200));
		p.text(q, Align2::LEFT_CENTER, t, FontId::proportional(size), c);
	};
	for k in shown(cx, s).iter().filter(|k| k.arm.show_names) {
		let (heads, _) = be::joints(k.arm);
		let tips = if k.state == State::Edit { be::selected_joints(k.arm) } else { Vec::new() };
		for i in (0..k.rig.len()).filter(|i| k.on[*i]) {
			let (a, b) = k.ends(i);
			if let Some(q) = vp.at((a + b) * 0.5).filter(|q| vp.rect.contains(*q)) {
				write(q + V2::new(9.0, 0.0), &k.rig.names[i], 11.0, if k.chosen(cx, i, &tips, &heads) { theme::ACTIVE } else { theme::TEXT });
			}
		}
	}
	if let Some(w) = Way::of(cx) {
		let g = PATHS.lock();
		if g.who == w.who(cx) && w.numbers {
			for (l, keyed) in &g.lines {
				for ((q, f), _) in l.iter().zip(&g.list).zip(keyed).filter(|x| *x.1) {
					if let Some(q) = vp.at(*q) {
						write(q + V2::new(7.0, -7.0), &format!("{f:.0}"), 10.0, theme::TEXT);
					}
				}
			}
		}
	}
}

// ---- picking
/// Places on the screen by which an armature is found in object mode, with their depth.
pub fn spots(cx: &Cx, s: &EvalScene, vp: &Vp, id: Id<Object>) -> Vec<(Pos2, f32)> {
	let Some(k) = Shown::new(cx, s, id) else { return Vec::new() };
	let mut out = Vec::new();
	for i in (0..k.rig.len()).filter(|i| k.on[*i]) {
		let (a, b) = k.ends(i);
		let Some([p, q]) = vp.line(a, b) else { continue };
		let n = (p.distance(q) / 10.0).clamp(1.0, 200.0) as usize;
		for j in 0..=n {
			let w = a.lerp(b, j as f32 / n as f32);
			if let Some(p) = vp.at(w) {
				out.push((p, (w - vp.lens.position()).dot(vp.forward())));
			}
		}
	}
	out
}
/// The bone under the pointer.
pub fn hit(k: &Shown, vp: &Vp, p: Pos2, reach: f32) -> Option<usize> {
	let mut best: Option<(f32, f32, usize)> = None;
	for i in (0..k.rig.len()).filter(|i| k.on[*i]) {
		let (a, b) = k.ends(i);
		let Some([u, v]) = vp.line(a, b) else { continue };
		let d = v - u;
		let t = ((p - u).dot(d) / d.length_sq().max(1e-6)).clamp(0.0, 1.0);
		let w = a.lerp(b, t);
		let size = k.matrix(i).x_axis.truncate().length();
		// inside of the body everything is the bone; outside it, a few pixels
		let far = (p.distance(u + d * t) - k.thick(i, t) * size / vp.unit(w).max(1e-9)).max(0.0);
		let c = (far, (w - vp.lens.position()).dot(vp.forward()), i);
		if far <= reach && best.is_none_or(|x| (c.0, c.1) < (x.0, x.1)) {
			best = Some(c);
		}
	}
	best.map(|b| b.2)
}
fn names(k: &Shown, l: impl IntoIterator<Item = usize>) -> Vec<String> {
	// a name is taken as a pattern
	l.into_iter().map(|i| k.rig.names[i].replace('*', "?")).collect()
}
/// Calls that select joints: a joint is the tail of one bone and the head of those connected to it.
fn joints_calls(k: &Shown, l: &[usize], action: &str) -> Vec<Json> {
	let n = k.rig.len();
	let (heads, _) = be::joints(k.arm);
	let mut out = Vec::new();
	let mut add = |bones: Vec<String>, part: &str| {
		if !bones.is_empty() {
			let mode = if action == "set" && !out.is_empty() { "add" } else { action };
			out.push(json!({ "id": "bone.select", "params": { "bones": bones, "part": part, "mode": mode } }));
		}
	};
	add(names(k, l.iter().copied().filter(|j| *j < n)), "tail");
	// to let go of a joint, every bone that ends there has to
	add(names(k, if action == "remove" { (0..n).filter(|i| l.contains(&heads[*i])).collect() } else { l.iter().filter(|j| **j >= n).map(|j| j - n).collect::<Vec<_>>() }), "head");
	out
}
fn select(cx: &mut Cx, vp: &Vp, s: &EvalScene, r: &Region, action: &str) -> bool {
	let Some(k) = Shown::working(cx, s) else { return false };
	let n = k.rig.len();
	let (heads, _) = be::joints(k.arm);
	let edit = k.state == State::Edit;
	let place = |j: usize| if j < n { k.ends(j).1 } else { k.ends(j - n).0 };
	let there = |j: &usize| if *j < n { k.on[*j] } else { k.on[*j - n] && heads[*j - n] == *j };
	let tips = if edit { be::selected_joints(k.arm) } else { Vec::new() };
	let nothing = |cx: &mut Cx| {
		if action == "set" && (edit && tips.iter().any(|t| *t) || !edit && k.x.pose.values().any(|p| p.selected)) {
			cx.run("bone.select", json!({ "mode": "none" }));
		}
		true
	};
	if let Region::Point(p) = r {
		if edit {
			let j = (0..2 * n).filter(there).filter_map(|j| Some((j, vp.at(place(j))?.distance(*p)))).filter(|j| j.1 < 9.0).min_by(|a, b| a.1.total_cmp(&b.1));
			if let Some((j, _)) = j {
				let how = match action { "toggle" if tips[j] => "remove", "toggle" => "add", a => a };
				let l = joints_calls(&k, &[j], how);
				cx.batch(tr("Select Bones"), l);
				return true;
			}
		}
		let Some(i) = hit(&k, vp, *p, 9.0) else { return nothing(cx) };
		let name = &k.rig.names[i];
		let on = k.chosen(cx, i, &tips, &heads);
		let how = match action {
			// the second click takes it out, the first one makes it the active one
			"toggle" if on && k.arm.active_bone == *name => "remove",
			"toggle" => "add",
			a => a,
		};
		if edit && how == "remove" {
			let l = joints_calls(&k, &[i, heads[i]], how);
			cx.batch(tr("Select Bones"), l);
		} else {
			cx.run("bone.select", json!({ "bones": names(&k, [i]), "mode": how, "active": name }));
		}
		return true;
	}
	// ---- a part of the screen
	let touched = |i: &usize| {
		let (a, b) = k.ends(*i);
		let Some([p, q]) = vp.line(a, b) else { return false };
		let m = (p.distance(q) / 5.0).clamp(1.0, 400.0) as usize;
		(0..=m).any(|j| r.has(p.lerp(q, j as f32 / m as f32)))
	};
	if !edit {
		let l: Vec<usize> = (0..n).filter(|i| k.on[*i]).filter(touched).collect();
		if l.is_empty() {
			return nothing(cx);
		}
		if r_is_noop(&l, action, |i| k.chosen(cx, i, &tips, &heads)) {
			return true;
		}
		cx.run("bone.select", json!({ "bones": names(&k, l), "mode": action }));
		return true;
	}
	let ends: Vec<usize> = (0..2 * n).filter(there).filter(|j| vp.at(place(*j)).is_some_and(|p| r.has(p))).collect();
	let inside = |j: usize| ends.contains(&j);
	// a bone whose ends lie outside is taken as a whole
	let mid: Vec<usize> = (0..n).filter(|i| k.on[*i] && !inside(*i) && !inside(heads[*i])).filter(touched).collect();
	let mut l = joints_calls(&k, &ends, action);
	if !mid.is_empty() {
		let mode = if action == "set" && !l.is_empty() { "add" } else { action };
		l.push(json!({ "id": "bone.select", "params": { "bones": names(&k, mid), "mode": mode } }));
	}
	if l.is_empty() {
		return nothing(cx);
	}
	cx.batch(tr("Select Bones"), l);
	true
}
/// The circle runs over the same bones again and again; that must not fill the list of undo steps.
fn r_is_noop(l: &[usize], action: &str, on: impl Fn(usize) -> bool) -> bool {
	match action {
		"add" => l.iter().all(|i| on(*i)),
		"remove" => l.iter().all(|i| !on(*i)),
		_ => false,
	}
}

// ---- for the tools
/// What is selected: heads of bones in pose mode, joints in edit mode. The active one comes first.
fn held(cx: &Cx, k: &Shown) -> Vec<(usize, Vec3)> {
	let n = k.rig.len();
	let at = |i: usize| k.rig.names[i] == k.arm.active_bone;
	let mut l: Vec<(usize, Vec3)> = if k.state == State::Edit {
		be::selected_joints(k.arm).iter().enumerate().filter(|j| *j.1).map(|(j, _)| if j < n { (j, k.ends(j).1) } else { (j - n, k.ends(j - n).0) }).collect()
	} else {
		let on: Vec<bool> = (0..n).map(|i| k.chosen(cx, i, &[], &[])).collect();
		// what hangs on a bone that moves comes along anyway
		(0..n).filter(|i| on[*i] && !k.rig.chain(*i, 0).iter().rev().skip(1).any(|p| on[*p as usize])).map(|i| (i, k.ends(i).0)).collect()
	};
	l.sort_by_key(|x| !at(x.0));
	l
}
fn points(cx: &Cx, s: &EvalScene) -> Option<Vec<(Vec3, Mat3)>> {
	let k = Shown::working(cx, s)?;
	Some(held(cx, &k).into_iter().map(|(i, p)| (p, r3d_core::decompose(k.matrix(i)).1)).collect())
}
/// Axes for the tools, when bones have their own idea of them.
pub fn axes(cx: &Cx, s: &EvalScene, which: &str) -> Option<Mat3> {
	let k = Shown::working(cx, s)?;
	let i = held(cx, &k).first()?.0;
	let of = |i: usize| r3d_core::decompose(k.matrix(i)).1;
	match which {
		"local" | "gimbal" | "normal" => Some(of(i)),
		"parent" => Some(if k.rig.parent[i] == NONE { r3d_core::decompose(k.world).1 } else { of(k.rig.parent[i] as usize) }),
		_ => None,
	}
}
/// Keys for the bones that were moved and are animated: their curves would put them back at once. New channels are
/// recorded by the command itself when auto keying is on.
pub fn keys(cx: &mut Cx, scaled: bool) {
	let Some(a) = cx.active() else { return };
	let Some(x) = cx.s.doc.objects.get(a) else { return };
	if x.anim.is_empty() || cx.s.doc.active_scene().tools.auto_keyframe {
		return;
	}
	let base = cx.path(a);
	let mut l = Vec::new();
	for (n, p) in x.pose.iter().filter(|p| p.1.selected) {
		let rot = match p.rotation_mode {
			r3d_core::RotationMode::Quaternion => "rotation_quaternion",
			r3d_core::RotationMode::AxisAngle => "rotation_axis_angle",
			_ => "rotation_euler",
		};
		for c in ["location", rot, "scale"].into_iter().filter(|c| scaled || *c != "scale") {
			let q = format!("pose/{}/{c}", r3d_core::reflect::seg(n));
			if matches!(cx.motion_of(a.into(), &q), Some(crate::cx::Motion::Animated | crate::cx::Motion::Keyed)) {
				l.push(format!("{base}/{q}"));
			}
		}
	}
	if !l.is_empty() {
		let f = cx.time();
		if let Err(e) = cx.s.quiet("anim.insert_key", json!({ "paths": l, "frame": f })) {
			cx.fail(format!("{e:#}"));
		}
	}
}
/// The active bone, for the pivot of that name.
pub fn active_point(cx: &Cx, s: &EvalScene) -> Option<Vec3> {
	let k = Shown::working(cx, s)?;
	Some(k.ends(k.rig.bone(&k.arm.active_bone)?).0)
}
/// Everything that is selected with both ends, for looking at it.
pub fn extent(cx: &Cx, s: &EvalScene) -> Option<Vec<Vec3>> {
	let k = Shown::working(cx, s)?;
	let (heads, _) = be::joints(k.arm);
	let tips = if k.state == State::Edit { be::selected_joints(k.arm) } else { Vec::new() };
	let whole: Vec<Vec3> = (0..k.rig.len()).filter(|i| k.on[*i] && k.chosen(cx, *i, &tips, &heads)).flat_map(|i| { let (a, b) = k.ends(i); [a, b] }).collect();
	let l = if whole.is_empty() { held(cx, &k).into_iter().map(|p| p.1).collect() } else { whole };
	Some(if l.is_empty() { (0..k.rig.len()).filter(|i| k.on[*i]).flat_map(|i| { let (a, b) = k.ends(i); [a, b] }).collect() } else { l })
}
/// Ctrl and a click: a new bone up to the pointer.
fn extrude_to(cx: &mut Cx, ui: &mut Ui, resp: &egui::Response, vp: &Vp, _: &r3d_render::view::View) -> bool {
	if view3d::context(cx) != "armature" || !resp.clicked() || !ui.input(|i| i.modifiers.command && !i.modifiers.shift) {
		return false;
	}
	let s = cx.scene();
	let Some(k) = Shown::working(cx, &s) else { return false };
	let Some(p) = resp.interact_pointer_pos() else { return false };
	let at = held(cx, &k).first().map(|h| h.1);
	match at {
		Some(at) => {
			if let Some(q) = vp.plane(p, at, vp.forward()) {
				cx.run("bone.extrude", json!({ "offset": (q - at).to_array() }));
			}
		}
		None => cx.say(tr("Select the end of a bone first")),
	}
	true
}

// ---- the ways things move along
#[derive(Default)]
struct Paths {
	/// what the lines were made from, and for whom
	key: u64,
	who: u64,
	busy: bool,
	list: Vec<f64>,
	/// points, and whether there is a key
	lines: Vec<(Vec<Vec3>, Vec<bool>)>,
}
static PATHS: LazyLock<parking_lot::Mutex<Paths>> = LazyLock::new(Default::default);
struct Way {
	tails: bool,
	numbers: bool,
	/// frames before and after the playhead; 0 = all
	span: i64,
}
const SHOW: &str = "motion_paths";
impl Way {
	fn of(cx: &Cx) -> Option<Way> {
		let x = &cx.s.doc.active_scene().tools.extra;
		let on = |n: &str, d: bool| x.get(n).and_then(Value::as_bool).unwrap_or(d);
		on(SHOW, false).then(|| Way { tails: on("motion_path_tails", false), numbers: on("motion_path_numbers", true), span: x.get("motion_path_span").and_then(Value::as_i64).unwrap_or(0) })
	}
	fn things(&self, cx: &Cx) -> Vec<(Id<Object>, Option<String>)> {
		let d = &cx.s.doc;
		if cx.s.mode == Mode::Pose
			&& let Some(a) = cx.active()
			&& let Some(x) = d.objects.get(a)
		{
			return x.pose.iter().filter(|p| p.1.selected).map(|p| (a, Some(p.0.clone()))).take(64).collect();
		}
		d.selected().into_iter().take(64).map(|o| (o, None)).collect()
	}
	fn who(&self, cx: &Cx) -> u64 {
		let mut h = FxHasher::default();
		(self.things(cx), self.tails).hash(&mut h);
		h.finish()
	}
}
/// Changes when anything does that could move something.
fn motion_stamp(d: &Document) -> u64 {
	let mut h = FxHasher::default();
	let ids: Vec<_> = d.objects.iter().map(|o| o.0).collect();
	ids.iter().filter_map(|i| d.objects.slot(*i)).for_each(|s| s.stamp.hash(&mut h));
	d.actions.iter().filter_map(|a| d.actions.slot(a.0)).for_each(|s| s.stamp.hash(&mut h));
	d.armatures.iter().filter_map(|a| d.armatures.slot(a.0)).for_each(|s| s.stamp.hash(&mut h));
	let s = d.active_scene();
	(s.frame_start, s.frame_end, s.fps.to_bits()).hash(&mut h);
	h.finish()
}
/// Frames at which something has a key.
fn keyed(d: &Document, (o, b): &(Id<Object>, Option<String>)) -> Vec<f64> {
	let Some(a) = d.objects.get(*o).and_then(|o| d.actions.get(o.anim.action)) else { return Vec::new() };
	let own = b.as_ref().map(|b| format!("pose/{}/", r3d_core::reflect::seg(b)));
	let mut l: Vec<f64> = a.curves.iter().filter(|c| own.as_ref().map_or(c.path.starts_with("location"), |p| c.path.starts_with(p.as_str()))).flat_map(|c| c.keys.iter().map(|k| k.frame)).collect();
	l.sort_by(f64::total_cmp);
	l.dedup();
	l
}
fn paths(cx: &Cx, s: &EvalScene, vp: &Vp, o: &mut Overlay) {
	let Some(w) = Way::of(cx) else { return };
	let who = w.who(cx);
	let sc = cx.s.doc.active_scene();
	let now = cx.time();
	let (mut a, mut b) = (sc.frame_start, sc.frame_end);
	if w.span > 0 {
		// in steps, so that not every frame needs new lines
		let c = now.round() as i32;
		(a, b) = (c - w.span as i32, c + w.span as i32);
	}
	b = b.clamp(a, a + 20_000);
	let mut h = FxHasher::default();
	(motion_stamp(&cx.s.doc), who, a, b).hash(&mut h);
	let key = h.finish();
	let mut g = PATHS.lock();
	if g.key != key && !g.busy {
		let things = w.things(cx);
		if things.is_empty() {
			(g.key, g.who) = (key, who);
			g.lines.clear();
		} else {
			// a long scene takes a moment: the old lines stay until the new ones are there
			g.busy = true;
			let (doc, ctx, tails) = (cx.s.doc.clone(), cx.ctx.clone(), w.tails);
			std::thread::spawn(move || {
				let list: Vec<f64> = (a..=b).map(f64::from).collect();
				let l = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| r3d_rig::cmd::motion_paths(&doc, &things, &list, tails))).unwrap_or_default();
				let lines = l.into_iter().zip(&things).map(|(l, t)| { let k = keyed(&doc, t); let on = list.iter().map(|f| k.binary_search_by(|x| x.total_cmp(f)).is_ok()).collect(); (l, on) }).collect();
				*PATHS.lock() = Paths { key, who, busy: false, list, lines };
				ctx.request_repaint();
			});
		}
	}
	if g.who != who {
		return;
	}
	let _ = s;
	o.front = true;
	for (l, on) in &g.lines {
		for (i, q) in l.windows(2).enumerate() {
			let c = if g.list[i] < now { rgba(255, 122, 84, 235) } else { rgba(96, 178, 255, 235) };
			o.line(q[0], q[1], c, 1.8);
		}
		// dots would run together where it moves slowly
		let mut last: Option<Pos2> = None;
		for (i, p) in l.iter().enumerate() {
			let Some(q) = vp.at(*p) else { continue };
			if on[i] {
				o.dot(*p, rgba(20, 20, 20, 255), 8.0, 2);
				o.dot(*p, rgba(255, 210, 70, 255), 6.0, 2);
			} else if last.is_none_or(|l| l.distance(q) > 4.0) {
				o.dot(*p, rgba(240, 240, 240, 200), 2.8, 0);
				last = Some(q);
			}
		}
		if let Some(i) = g.list.iter().position(|f| (*f - now).abs() < 0.5) {
			o.dot(l[i], rgba(255, 255, 255, 255), 8.0, 3);
		}
	}
	o.front = false;
}
/// A setting that lives among the free settings of the tools.
pub fn extra_bool(cx: &mut Cx, ui: &mut Ui, name: &str, label: &str, or: bool) {
	let mut on = cx.s.doc.active_scene().tools.extra.get(name).and_then(Value::as_bool).unwrap_or(or);
	if crate::widgets::check(ui, &mut on, tr(label)).changed() {
		cx.set(&format!("scene/tools/extra/{name}"), &Value::Bool(on));
	}
}
fn path_panel(cx: &mut Cx, ui: &mut Ui) {
	extra_bool(cx, ui, SHOW, "Show for Selected", false);
	let on = Way::of(cx);
	ui.add_enabled_ui(on.is_some(), |ui| {
		if cx.s.mode == Mode::Pose {
			extra_bool(cx, ui, "motion_path_tails", "Tails of Bones", false);
		}
		extra_bool(cx, ui, "motion_path_numbers", "Numbers at Keys", true);
		let mut v = on.map_or(0, |w| w.span) as f64;
		if labelled(ui, tr("Frames Around"), |ui, w| Num { int: true, min: Some(0.0), max: Some(10000.0), ..Default::default() }.show(ui, &mut v, w)).0.on_hover_text(tr("0 = the whole scene")).changed() {
			cx.set("scene/tools/extra/motion_path_span", &Value::Int(v as i64));
		}
	});
}
