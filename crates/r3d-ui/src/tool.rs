//! Modal tools: move, turn, scale, and any command whose parameter the mouse can drive. The command runs again from the
//! same start for every movement, so what is seen is exactly what a script with these parameters would do.
use crate::cx::Cx;
use crate::i18n::tr;
use crate::keys::Press;
use crate::pick::{self, Sight, Vp};
use crate::props::number;
use egui::{Key, Pos2, Vec2 as V2};
use glam::{Mat3, Quat, Vec3};
use r3d_core::{DataKind, Document, Drag, Id, Mesh, Mode, Object};
use r3d_render::view::Overlay;
use r3d_render::view::rgba;
use rustc_hash::FxHashSet;
use serde_json::{Map, Value as Json, json};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
	Move,
	Turn,
	/// turn freely with both directions of the mouse
	Ball,
	Scale,
	Command(&'static str),
}
/// A tool somebody asked for; the view under the pointer starts it.
#[derive(Clone, Debug)]
pub struct Start {
	pub what: What,
	pub axis: Option<usize>,
	pub plane: bool,
	pub basis: Option<Mat3>,
	/// ends when the mouse button comes up
	pub hold: bool,
	pub params: Json,
}
impl Start {
	pub fn new(what: What) -> Start {
		Start { what, axis: None, plane: false, basis: None, hold: false, params: json!({}) }
	}
}

pub struct Tool {
	pub what: What,
	id: &'static str,
	drag: Option<Drag>,
	wheel: Option<&'static str>,
	/// state the command is run on every time
	base: (Document, Mode),
	/// what undo goes back to
	before: (Document, Mode),
	steps: usize,
	params: Map<String, Json>,
	pub center: Vec3,
	basis: Mat3,
	pub axis: Option<usize>,
	pub plane: bool,
	/// 0 = as given at the start, 1 = the other axes
	space: u8,
	start: Pos2,
	/// where the pointer would be without Shift slowing it down
	now: Pos2,
	raw: Pos2,
	turned: f32,
	last_angle: f32,
	typed: [String; 3],
	field: usize,
	wheel_n: Option<i64>,
	hold: bool,
	pub sight: Option<Sight>,
	skip: FxHashSet<u32>,
	pub snapped: Option<Vec3>,
	result: Option<Json>,
	seen: Option<String>,
	objects: Vec<Id<Object>>,
	label: String,
	error: Option<String>,
	/// the angle it drives is in degrees
	degrees: bool,
	/// what is driven started with this value
	from: f32,
	rail: Option<crate::modal::Rail>,
}
pub enum State {
	Going,
	Done,
	Cancelled,
}

fn transform_id(cx: &Cx) -> Option<&'static str> {
	let kind = cx.active().and_then(|a| cx.s.doc.objects.get(a)).and_then(|o| o.data).map(|d| d.kind);
	let id = match (cx.s.mode, kind) {
		(Mode::Object, _) => "object.transform",
		(Mode::Pose, _) => "pose.transform",
		(Mode::Edit, Some(DataKind::Mesh)) => "mesh.transform",
		(Mode::Edit, Some(DataKind::Curve)) => "curve.transform",
		(Mode::Edit, Some(DataKind::Armature)) => "armature.transform",
		(Mode::Edit, Some(DataKind::Lattice)) => "lattice.move",
		(Mode::Edit | Mode::Draw, Some(DataKind::Drawing)) => "drawing.transform",
		_ => return None,
	};
	cx.s.reg.get(id).map(|c| c.id)
}

/// How much further from the centre the pointer is than it was at the start, negative on the other side. A start very close to the centre counts as a little way off, or every pixel would double the size.
pub fn ratio(now: V2, start: V2) -> f32 {
	const NEAR: f32 = 40.0;
	if start.length() < NEAR {
		return 1.0 + (now.length() - start.length()) / NEAR;
	}
	now.length() / start.length() * if now.dot(start) < 0.0 { -1.0 } else { 1.0 }
}
impl Tool {
	/// Begin. None when there is nothing to work on.
	pub fn start(cx: &mut Cx, vp: &Vp, at: Pos2, mut s: Start) -> Option<Tool> {
		cx.commit();
		let middle = crate::modal::prepare(cx, vp, &mut s);
		let before = cx.s.snapshot();
		// animated channels hold the values of the last edit; start from what is seen
		let t = cx.time();
		if !cx.eval.plan(&cx.s.doc).is_empty() {
			cx.s.doc = cx.eval.animated(&cx.s.doc, t);
		}
		let scene = cx.scene();
		let (id, drag, wheel, label) = match s.what {
			What::Command(id) => {
				let c = cx.s.reg.get(id)?;
				(c.id, c.drag, c.wheel, c.label.to_string())
			}
			w => (transform_id(cx)?, None, None, match w { What::Move => "Move", What::Turn | What::Ball => "Rotate", _ => "Scale" }.to_string()),
		};
		let center = match middle.or_else(|| pick::center(cx, &scene)) {
			Some(c) => c,
			None if matches!(s.what, What::Command(_)) => vp.plane(at, Vec3::ZERO, vp.forward()).unwrap_or(Vec3::ZERO),
			None => {
				cx.s.restore(before);
				return None;
			}
		};
		let o = cx.s.doc.active_scene().tools.orientation.clone();
		let basis = s.basis.unwrap_or_else(|| pick::basis(cx, &scene, vp, &o));
		let skip = match cx.active().filter(|_| cx.s.mode == Mode::Edit).and_then(|a| cx.s.doc.objects.get(a)).and_then(|o| o.data_id::<Mesh>()).and_then(|m| cx.s.doc.meshes.get(m)) {
			Some(m) => pick::picked(m).into_iter().collect(),
			None => Default::default(),
		};
		let c = vp.at(center).unwrap_or(vp.rect.center());
		let mut t = Tool {
			what: s.what,
			id,
			drag,
			wheel,
			base: cx.s.snapshot(),
			before,
			steps: cx.s.history().0.len(),
			params: Cx::map(&s.params),
			center,
			basis,
			axis: s.axis,
			plane: s.plane,
			space: 0,
			start: at,
			now: at,
			raw: at,
			turned: 0.0,
			last_angle: (at - c).angle(),
			typed: Default::default(),
			field: 0,
			wheel_n: None,
			hold: s.hold,
			sight: None,
			skip,
			snapped: None,
			result: None,
			seen: None,
			objects: cx.s.doc.selected(),
			label,
			error: None,
			degrees: matches!(drag, Some(Drag::Angle(n)) if cx.s.reg.get(id).and_then(|c| c.schema["properties"][n]["description"].as_str()).is_some_and(|d| d.contains("egrees"))),
			from: crate::modal::from(cx, id),
			rail: None,
		};
		if id == "curve.transform"
			&& let Some(g) = crate::editors::curves::grip(cx)
		{
			t.params.insert("handle".into(), if g.2 { "right" } else { "left" }.into());
		}
		t.rail = crate::modal::rail(cx, vp, id, at, &t.params, &t.base);
		t.apply(cx, vp, false, false);
		// an extrusion goes along the normal of what was extruded
		if let Some(Drag::Vector(_)) = t.drag
			&& let Some(n) = t.result.as_ref().and_then(|r| r["normal"].as_array()).filter(|n| n.len() == 3)
		{
			let n = Vec3::new(n[0].as_f64()? as f32, n[1].as_f64()? as f32, n[2].as_f64()? as f32);
			if let Some(n) = n.try_normalize() {
				(t.basis, t.axis, t.seen) = (pick::frame_of(n), Some(2), None);
			}
		}
		if let Some(e) = t.error.take() {
			cx.fail(e);
			cx.s.restore(t.before);
			return None;
		}
		Some(t)
	}
	pub fn sees_all(&self) -> bool {
		self.what == What::Move || matches!(self.drag, Some(Drag::Vector(_) | Drag::Point(_)))
	}
	/// Things the snapping must not see: what is being moved.
	pub fn moving(&self, cx: &Cx) -> FxHashSet<Id<Object>> {
		if cx.s.mode == Mode::Object { self.objects.iter().copied().collect() } else { Default::default() }
	}
	fn wants_snap(cx: &Cx, ctrl: bool) -> bool {
		cx.s.doc.active_scene().tools.snap != ctrl
	}
	/// True while the tool needs a picture without the moved objects.
	pub fn needs_sight(&self, cx: &Cx, ctrl: bool) -> bool {
		self.sight.is_none() && matches!(self.drag, Some(Drag::Point(_))) || self.sight.is_none() && self.sees_all() && Self::wants_snap(cx, ctrl) && !matches!(cx.s.doc.active_scene().tools.snap_to.as_str(), "increment" | "grid" | "")
	}

	/// One frame of the tool.
	pub fn update(&mut self, cx: &mut Cx, vp: &Vp, ctx: &egui::Context) -> State {
		let (pos, shift, ctrl, wheel, click, right, up) = ctx.input(|i| {
			let w: f32 = i.events.iter().filter_map(|e| if let egui::Event::MouseWheel { delta, .. } = e { Some(delta.y.signum()) } else { None }).sum();
			(i.pointer.latest_pos(), i.modifiers.shift, i.modifiers.command, w, i.pointer.primary_pressed(), i.pointer.secondary_pressed(), i.pointer.primary_released())
		});
		if let Some(p) = pos {
			self.now += (p - self.raw) * if shift { 0.1 } else { 1.0 };
			self.raw = p;
		}
		for p in std::mem::take(&mut cx.presses) {
			match self.key(cx, vp, &p) {
				State::Going => {}
				s => return self.finish(cx, vp, s, ctrl, shift),
			}
		}
		if wheel != 0.0 {
			if let Some(w) = self.wheel {
				let n = self.wheel_n.or_else(|| self.params.get(w).and_then(|v| v.as_i64())).or_else(|| cx.s.reg.get(self.id).and_then(|c| c.schema["properties"][w]["default"].as_i64())).unwrap_or(1);
				self.wheel_n = Some((n + wheel as i64).max(1));
				self.seen = None;
			} else if cx.s.doc.active_scene().tools.proportional {
				let z = &mut self.base.0.active_scene_mut().tools.proportional_size;
				*z = (*z * 1.12f32.powf(-wheel)).max(1e-4);
				let z = *z;
				self.before.0.active_scene_mut().tools.proportional_size = z;
				self.seen = None;
			}
		}
		if right {
			cx.muted = true;
			// the cut was made with the first click: only the sliding is dropped
			if self.id == "mesh.loop_cut" {
				self.typed[0] = "0".into();
				return self.finish(cx, vp, State::Done, ctrl, shift);
			}
			return self.finish(cx, vp, State::Cancelled, ctrl, shift);
		}
		// pressed for a while and moved: it ends when the button comes up
		if ctx.input(|i| i.pointer.primary_down()) && !click && !self.hold && self.moved().length() > 6.0 && self.id == "mesh.loop_cut" {
			self.hold = true;
		}
		if (click && !self.hold) || (up && self.hold) {
			// the click that ends the tool selects nothing
			cx.muted = click;
			return self.finish(cx, vp, State::Done, ctrl, shift);
		}
		self.apply(cx, vp, ctrl, shift);
		cx.hint = self.text();
		State::Going
	}
	/// Keys that mean something for this command only.
	fn special(&mut self, cx: &Cx, k: Key) -> bool {
		use crate::modal::Aux;
		let Some((_, _, a)) = crate::modal::aux(self.id).iter().find(|a| a.0 == k) else { return false };
		let default = |n: &str| cx.s.reg.get(self.id).map(|c| c.schema["properties"][n]["default"].clone()).unwrap_or_default();
		let now = |t: &Tool, n: &str| t.params.get(n).cloned().unwrap_or_else(|| default(n));
		match a {
			Aux::Flip(n) => {
				let v = now(self, n).as_bool().unwrap_or(false);
				self.params.insert(n.to_string(), (!v).into());
			}
			Aux::Cycle(n, l) => {
				let v = now(self, n);
				let i = l.iter().position(|x| v.as_str() == Some(x)).map_or(0, |i| (i + 1) % l.len());
				self.params.insert(n.to_string(), l[i].into());
			}
			Aux::Drive(d) => {
				// what was driven keeps its value
				let shown: Json = self.seen.as_ref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
				if let Some(Drag::Length(n) | Drag::Factor(n) | Drag::Angle(n)) = self.drag {
					self.params.insert(n.into(), shown[n].clone());
				}
				if let Drag::Length(n) | Drag::Factor(n) | Drag::Angle(n) = d {
					self.from = now(self, n).as_f64().unwrap_or(0.0) as f32;
				}
				(self.drag, self.start, self.typed, self.rail) = (Some(*d), self.now, Default::default(), None);
			}
		}
		self.seen = None;
		true
	}
	fn key(&mut self, cx: &mut Cx, vp: &Vp, p: &Press) -> State {
		if !p.mods.command && self.special(cx, p.key) {
			return State::Going;
		}
		let lockable = matches!(self.what, What::Move | What::Scale | What::Turn) || matches!(self.drag, Some(Drag::Vector(_)));
		match p.key {
			Key::Escape => return State::Cancelled,
			Key::Enter | Key::Space => return State::Done,
			Key::X | Key::Y | Key::Z if lockable && !p.mods.command => {
				let a = [Key::X, Key::Y, Key::Z].iter().position(|k| *k == p.key).unwrap();
				if self.axis == Some(a) && self.plane == p.mods.shift {
					// the same key again: along the object's own axes, then free
					self.space += 1;
					if self.space > 1 {
						(self.axis, self.space) = (None, 0);
					}
				} else {
					(self.axis, self.plane, self.space) = (Some(a), p.mods.shift, 0);
				}
				let own = cx.s.doc.active_scene().tools.orientation.clone();
				let which = if self.space == 0 { if matches!(self.drag, Some(Drag::Vector(_))) { "global" } else { own.as_str() } } else if own == "global" { if cx.s.mode == Mode::Edit && matches!(self.drag, Some(Drag::Vector(_))) { "normal" } else { "local" } } else { "global" };
				if let Some(s) = cx.last_scene() {
					self.basis = pick::basis(cx, &s, vp, which);
				}
				self.seen = None;
			}
			Key::R if self.what == What::Turn => (self.what, self.seen) = (What::Ball, None),
			Key::R if self.what == What::Ball => (self.what, self.seen) = (What::Turn, None),
			Key::G if self.what == What::Move && self.axis.is_none() && self.typed.iter().all(|t| t.is_empty()) && cx.s.mode == Mode::Edit && cx.s.active_mesh().is_ok() => {
				// a second G slides along the edges
				let m = cx.s.active_mesh().ok().and_then(|m| self.base.0.meshes.get(m.1));
				let edges = m.is_some_and(|m| m.bools(r3d_core::attr::SEL_EDGE).is_some_and(|b| b.iter().any(|x| *x != 0)));
				cx.start = Some(Start { hold: self.hold, ..Start::new(What::Command(if edges { "mesh.edge_slide" } else { "mesh.vert_slide" })) });
				return State::Cancelled;
			}
			Key::G if self.sees_all() => (self.what, self.axis, self.seen) = (self.what, None, None),
			Key::Tab => self.field = (self.field + 1) % self.fields().max(1),
			Key::Backspace => {
				self.typed[self.field].pop();
				self.seen = None;
			}
			Key::Minus => {
				let t = &mut self.typed[self.field];
				if let Some(r) = t.strip_prefix('-') { *t = r.into() } else { t.insert(0, '-') }
				self.seen = None;
			}
			k => {
				let c = match k {
					Key::Num0 => '0',
					Key::Num1 => '1',
					Key::Num2 => '2',
					Key::Num3 => '3',
					Key::Num4 => '4',
					Key::Num5 => '5',
					Key::Num6 => '6',
					Key::Num7 => '7',
					Key::Num8 => '8',
					Key::Num9 => '9',
					Key::Period | Key::Comma => '.',
					Key::Slash => '/',
					_ => return State::Going,
				};
				self.typed[self.field].push(c);
				self.seen = None;
			}
		}
		State::Going
	}
	/// Numbers that can be typed, one after the other with Tab.
	fn fields(&self) -> usize {
		match self.what {
			What::Move | What::Scale if self.axis.is_some() && self.plane => 2,
			What::Move if self.axis.is_none() => 3,
			What::Command(_) if matches!(self.drag, Some(Drag::Vector(_))) && self.axis.is_none() => 3,
			_ => 1,
		}
	}
	fn number(&self, i: usize) -> Option<f32> {
		let t = &self.typed[i];
		(!t.is_empty() && t != "-").then(|| r3d_anim::expr::eval(t.trim_end_matches(['.', '/']), &|_| None).ok().map(|v| v as f32)).flatten()
	}
	fn any_typed(&self) -> bool {
		(0..3).any(|i| self.number(i).is_some())
	}
	/// Vector along the axes of the basis.
	fn offset(&mut self, cx: &Cx, vp: &Vp, snap: bool) -> Vec3 {
		self.snapped = None;
		let c = self.center;
		let b = self.basis;
		if self.any_typed() {
			let n = [0, 1, 2].map(|i| self.number(i).unwrap_or(0.0));
			return match self.axis {
				Some(a) if !self.plane => { let mut v = Vec3::ZERO; v[a] = n[0]; v }
				Some(a) => { let mut v = Vec3::ZERO; let o = [(a + 1) % 3, (a + 2) % 3]; v[o[0].min(o[1])] = n[0]; v[o[0].max(o[1])] = n[1]; v }
				None => Vec3::from(n),
			};
		}
		let tools = &cx.s.doc.active_scene().tools;
		let mut world = match self.axis {
			Some(a) if !self.plane => {
				let ax = b.col(a);
				ax * (vp.along(self.now, c, ax) - vp.along(self.start, c, ax))
			}
			Some(a) => {
				let n = b.col(a);
				match (vp.plane(self.now, c, n), vp.plane(self.start, c, n)) {
					(Some(x), Some(y)) => x - y,
					_ => Vec3::ZERO,
				}
			}
			None => {
				let d = (self.now - self.start) * vp.unit(c);
				vp.right() * d.x - vp.up() * d.y
			}
		};
		if snap {
			match tools.snap_to.as_str() {
				"increment" | "" => {
					let k = tools.snap_increment.max(1e-6) * scale_step(vp, c, tools.snap_increment);
					let l = b.transpose() * world;
					let l = Vec3::new((l.x / k).round() * k, (l.y / k).round() * k, (l.z / k).round() * k);
					world = b * l;
				}
				"grid" => {
					let k = tools.snap_increment.max(1e-6) * scale_step(vp, c, tools.snap_increment);
					let q = c + world;
					let q = Vec3::new((q.x / k).round() * k, (q.y / k).round() * k, (q.z / k).round() * k);
					world = self.keep(b, q - c);
				}
				to => {
					if let (Some(s), Some(sc)) = (&self.sight, cx.last_scene())
						&& let Some(h) = s.snap(cx, &sc, vp, self.now, to, &self.skip)
					{
						self.snapped = Some(h.point);
						world = self.keep(b, h.point - c);
					}
				}
			}
		}
		b.transpose() * world
	}
	/// The part of a movement that the axis lock allows.
	fn keep(&self, b: Mat3, v: Vec3) -> Vec3 {
		match self.axis {
			Some(a) if !self.plane => b.col(a) * b.col(a).dot(v),
			Some(a) => v - b.col(a) * b.col(a).dot(v),
			None => v,
		}
	}
	fn build(&mut self, cx: &Cx, vp: &Vp, ctrl: bool, shift: bool) -> Map<String, Json> {
		let snap = Self::wants_snap(cx, ctrl);
		let mut p = self.params.clone();
		let c2 = vp.at(self.center).unwrap_or(vp.rect.center());
		let b = [self.basis.x_axis.to_array(), self.basis.y_axis.to_array(), self.basis.z_axis.to_array()];
		let plain = self.basis.abs_diff_eq(Mat3::IDENTITY, 1e-6);
		let tools = &cx.s.doc.active_scene().tools;
		let individual = tools.pivot == "individual";
		let step = tools.snap_angle.max(1e-4) * if shift { 0.2 } else { 1.0 };
		match self.what {
			What::Move => {
				let v = self.offset(cx, vp, snap);
				p.insert("translate".into(), vec(v));
				if !plain && v != Vec3::ZERO {
					p.insert("basis".into(), json!(b));
				}
			}
			What::Turn | What::Ball => {
				let a = (self.now - c2).angle();
				let mut d = a - self.last_angle;
				d -= (d / std::f32::consts::TAU).round() * std::f32::consts::TAU;
				self.last_angle = a;
				self.turned += d;
				let (axis, angle) = if self.what == What::Ball && !self.any_typed() {
					let d = (self.now - self.start) * 0.01;
					let q = Quat::from_axis_angle(vp.up(), d.x) * Quat::from_axis_angle(vp.right(), d.y);
					let (a, w) = q.to_axis_angle();
					(a, w)
				} else {
					let mut axis = self.axis.map_or(-vp.forward(), |a| self.basis.col(a));
					// clockwise on the screen turns clockwise, whichever way the axis points
					let mut s = -self.turned;
					let seen = -vp.forward();
					if axis.dot(seen) < 0.0 && self.axis.is_some() {
						s = -s;
					}
					if self.axis.is_none() {
						axis = seen;
					}
					(axis, s)
				};
				let mut deg = angle.to_degrees();
				if snap {
					deg = (deg.to_radians() / step).round() * step.to_degrees();
				}
				if let Some(n) = self.number(0) {
					deg = n;
				}
				p.insert("axis".into(), vec(axis));
				p.insert("angle".into(), num(deg));
			}
			What::Scale => {
				let k = ratio(self.now - c2, self.start - c2);
				let k = if snap { (k * 10.0).round() / 10.0 } else { k };
				let k = self.number(0).unwrap_or(k);
				let v = match self.axis {
					Some(a) if !self.plane => { let mut v = Vec3::ONE; v[a] = k; v }
					Some(a) => { let mut v = Vec3::splat(k); v[a] = 1.0; v }
					None => Vec3::splat(k),
				};
				p.insert("scale".into(), vec(v));
				if !plain && self.axis.is_some() {
					p.insert("basis".into(), json!(b));
				}
			}
			What::Command(_) => {
				if let Some(d) = self.drag {
					self.drive(cx, vp, d, snap, c2, &mut p);
				}
				if let (Some(w), Some(n)) = (self.wheel, self.wheel_n) {
					p.insert(w.into(), n.into());
				}
				return p;
			}
		}
		if self.what != What::Move {
			if individual {
				p.insert("pivot".into(), "individual".into());
			} else {
				p.insert("center".into(), vec(self.center));
			}
		}
		p
	}
	fn drive(&mut self, cx: &Cx, vp: &Vp, d: Drag, snap: bool, c2: Pos2, p: &mut Map<String, Json>) {
		match d {
			Drag::Length(n) => {
				let u = vp.unit(self.center);
				let mut v = if crate::modal::vertical(self.id) { (self.start.y - self.now.y) * u } else { ((self.now - c2).length() - (self.start - c2).length()) * u };
				// borders grow inwards
				if n == "thickness" && self.id == "mesh.inset" && !p.get("outset").is_some_and(|o| o == true) {
					v = -v;
				}
				// lengths are those of the object, not of the world
				if let Some(w) = cx.last_scene().zip(cx.active().filter(|_| cx.s.mode == Mode::Edit)).map(|(s, a)| s.world.matrix(a)) {
					v /= w.determinant().abs().cbrt().max(1e-9);
				}
				v += self.from;
				if snap {
					let k = scale_step(vp, self.center, 1.0) * 0.1;
					v = (v / k).round() * k;
				}
				if crate::modal::positive(self.id) && n != "depth" {
					v = v.max(0.0);
				}
				p.insert(n.into(), num(self.number(0).unwrap_or(v)));
			}
			Drag::Factor(n) => {
				let mut v = (self.now.x - self.start.x) / 300.0 + self.from;
				if let Some(r) = &mut self.rail {
					let (f, way) = r.at(self.now - self.start);
					v = f;
					if let Some(w) = way {
						p.insert("direction".into(), vec(w));
					}
					if !p.get("clamp").is_some_and(|c| c == false) {
						v = v.clamp(-1.0, 1.0);
					}
				} else if crate::modal::ratio(self.id) {
					v = ratio(self.now - c2, self.start - c2).abs();
				} else if self.from != 0.0 || matches!(n, "profile" | "value") {
					v = v.clamp(0.0, 1.0);
				}
				if snap {
					v = (v * 10.0).round() / 10.0;
				}
				p.insert(n.into(), num(self.number(0).unwrap_or(v)));
			}
			Drag::Angle(n) => {
				let a = (self.now - c2).angle();
				let mut d = a - self.last_angle;
				d -= (d / std::f32::consts::TAU).round() * std::f32::consts::TAU;
				self.last_angle = a;
				self.turned += d;
				let mut v = if crate::modal::sideways(self.id) { (self.now.x - self.start.x) * 0.005 } else { -self.turned };
				if crate::modal::turns_back(vp, self.id, p) {
					v = -v;
				}
				let step = cx.s.doc.active_scene().tools.snap_angle.max(1e-4);
				if snap {
					v = (v / step).round() * step;
				}
				v = self.number(0).map_or(v, |n| n.to_radians());
				p.insert(n.into(), num(if self.degrees { v.to_degrees() } else { v }));
			}
			Drag::Vector(n) => {
				let v = self.basis * self.offset(cx, vp, snap);
				p.insert(n.into(), vec(v));
			}
			Drag::Point(n) => {
				let q = self.sight.as_ref().zip(cx.last_scene()).and_then(|(s, sc)| s.snap(cx, &sc, vp, self.now, "face", &self.skip)).map(|h| h.point);
				let q = q.or_else(|| vp.plane(self.now, Vec3::ZERO, Vec3::Z)).unwrap_or(self.center);
				p.insert(n.into(), vec(q));
			}
		}
	}
	fn apply(&mut self, cx: &mut Cx, vp: &Vp, ctrl: bool, shift: bool) {
		let p = self.build(cx, vp, ctrl, shift);
		let key = Json::Object(p.clone()).to_string();
		if self.seen.as_ref() == Some(&key) {
			return;
		}
		self.seen = Some(key);
		cx.s.restore(self.base.clone());
		match cx.s.quiet(self.id, Json::Object(p)) {
			Ok(r) => {
				self.result = Some(r);
				self.error = None;
				self.keys(cx);
			}
			Err(e) => {
				cx.s.restore(self.base.clone());
				self.error = Some(format!("{e:#}"));
			}
		}
	}
	/// Moved things that are animated get keys, otherwise their curves would put them back at once.
	fn keys(&self, cx: &mut Cx) {
		if self.id == "pose.transform" {
			return crate::editors::bones::keys(cx, matches!(self.what, What::Scale));
		}
		if !matches!(self.id, "object.transform") || cx.s.reg.get("anim.insert_key").is_none() {
			return;
		}
		let auto = cx.s.doc.active_scene().tools.auto_keyframe;
		for o in &self.objects {
			let base = cx.path(*o);
			let rot = match cx.s.doc.objects.get(*o).map(|o| o.rotation_mode) {
				Some(r3d_core::RotationMode::Quaternion) => "rotation_quaternion",
				Some(r3d_core::RotationMode::AxisAngle) => "rotation_axis_angle",
				_ => "rotation_euler",
			};
			let list: &[&str] = match self.what {
				What::Move => &["location"],
				What::Scale => &["location", "scale"],
				_ => &["location", rot],
			};
			for c in list {
				if auto || cx.motion_of((*o).into(), c).is_some() {
					cx.key(&format!("{base}/{c}"));
				}
			}
		}
	}
	fn finish(&mut self, cx: &mut Cx, vp: &Vp, s: State, ctrl: bool, shift: bool) -> State {
		cx.hint.clear();
		if matches!(s, State::Cancelled) {
			cx.s.restore(self.before.clone());
			return s;
		}
		let p = self.build(cx, vp, ctrl, shift);
		cx.s.restore(self.base.clone());
		if let Some(e) = self.error.take() {
			cx.s.restore(self.before.clone());
			cx.fail(e);
			return State::Cancelled;
		}
		let label = tr(&self.label).to_string();
		let p = Json::Object(p);
		if cx.s.run(self.id, p.clone()).is_err() {
			cx.s.restore(self.before.clone());
			return State::Cancelled;
		}
		self.keys(cx);
		cx.s.merge(self.steps, &label, self.before.clone());
		cx.last = Some(crate::cx::LastOp { id: self.id, params: p, steps: self.steps, before: self.before.clone(), stamp: cx.s.doc.stamp() });
		State::Done
	}

	fn text(&self) -> String {
		let p = self.seen.as_ref().and_then(|s| serde_json::from_str::<Json>(s).ok()).unwrap_or_default();
		let mut o = tr(&self.label).to_string();
		let show = |v: &Json| match v {
			Json::Array(l) => l.iter().filter_map(|x| x.as_f64()).map(number).collect::<Vec<_>>().join("  "),
			Json::Number(n) if n.is_i64() || n.is_u64() => n.to_string(),
			Json::Number(n) => number(n.as_f64().unwrap_or(0.0)),
			v => v.to_string(),
		};
		match self.what {
			What::Move => o += &format!("   {}", show(&p["translate"])),
			What::Turn | What::Ball => o += &format!("   {}°", show(&p["angle"])),
			What::Scale => o += &format!("   {}", show(&p["scale"])),
			What::Command(_) => {
				for n in self.drag.iter().map(|d| match d { Drag::Length(n) | Drag::Factor(n) | Drag::Angle(n) | Drag::Vector(n) | Drag::Point(n) => *n }).chain(self.wheel) {
					if !p[n].is_null() {
						o += &format!("   {}: {}", tr(&crate::props::nice(n)), show(&p[n]));
					}
				}
			}
		}
		if self.typed.iter().any(|t| !t.is_empty()) {
			o += &format!("   [{}]", self.typed.join(" | ").trim_end_matches([' ', '|']));
		}
		if let Some(a) = self.axis {
			o += &format!("   {}{}", if self.plane { "⟂ " } else { "" }, ["X", "Y", "Z"][a]);
		}
		if let Some(e) = &self.error {
			o += &format!("   {}", crate::i18n::message(e));
		}
		for (k, n, a) in crate::modal::aux(self.id) {
			let on = match a {
				crate::modal::Aux::Flip(n) => p[n].as_bool().map(|b| tr(if b { "on" } else { "off" }).to_string()),
				crate::modal::Aux::Cycle(n, l) if l.len() > 1 => p[n].as_str().map(|s| crate::i18n::lower(tr(&crate::props::nice(s)))),
				_ => None,
			};
			o += &format!("   {}: {}{}", k.name(), tr(n), on.map_or(String::new(), |v| format!(" ({v})")));
		}
		if self.wheel.is_some() {
			o += &format!("   {}", tr("wheel: number"));
		}
		let lock = matches!(self.what, What::Move | What::Scale | What::Turn) || matches!(self.drag, Some(Drag::Vector(_)));
		o + "      " + tr(if lock { "X Y Z: axis, Shift: precise, Ctrl: snap, numbers, Enter: confirm, Esc: cancel" } else { "Shift: precise, Ctrl: snap, numbers, Enter: confirm, Esc: cancel" })
	}
	/// Guides drawn while it runs.
	pub fn marks(&self, cx: &Cx, vp: &Vp, o: &mut Overlay) {
		const C: [u32; 3] = [rgba(222, 64, 80, 220), rgba(124, 190, 58, 220), rgba(62, 134, 232, 220)];
		let far = vp.unit(self.center) * 4000.0;
		let mut line = |a: usize| {
			let d = self.basis.col(a) * far;
			o.front = true;
			o.line(self.center - d, self.center + d, C[a], 1.2);
			o.front = false;
		};
		match self.axis {
			Some(a) if self.plane => [(a + 1) % 3, (a + 2) % 3].into_iter().for_each(&mut line),
			Some(a) => line(a),
			None => {}
		}
		let t = &cx.s.doc.active_scene().tools;
		if t.proportional && (matches!(self.what, What::Move | What::Turn | What::Ball | What::Scale) || crate::modal::soft(self.id)) {
			o.front = true;
			o.circle(self.center, vp.right() * t.proportional_size, vp.up() * t.proportional_size, 64, rgba(230, 230, 230, 170), 1.2);
			o.front = false;
		}
		if let Some(p) = self.snapped {
			o.front = true;
			let r = vp.unit(p) * 7.0;
			o.circle(p, vp.right() * r, vp.up() * r, 20, rgba(255, 200, 80, 255), 1.6);
			o.front = false;
		}
	}
	/// A line from the middle to the pointer for turning and scaling.
	pub fn rope(&self, vp: &Vp) -> Option<[Pos2; 2]> {
		(matches!(self.what, What::Turn | What::Scale) || crate::modal::ratio(self.id) || matches!(self.drag, Some(Drag::Length(_) | Drag::Angle(_))) && !crate::modal::vertical(self.id) && !crate::modal::sideways(self.id)).then(|| vp.at(self.center).map(|c| [c, self.raw])).flatten()
	}
	pub fn moved(&self) -> V2 {
		self.raw - self.start
	}
}
/// Snapping steps get finer when zoomed in: the grid cell that is well visible.
fn scale_step(vp: &Vp, c: Vec3, step: f32) -> f32 {
	let seen = vp.unit(c) * 40.0 / step.max(1e-6);
	10f32.powf(seen.max(1e-9).log10().round()).clamp(1e-6, 1e6)
}
fn num(v: f32) -> Json {
	json!(r3d_core::value::round_f32(v))
}
fn vec(v: Vec3) -> Json {
	json!([num(v.x), num(v.y), num(v.z)])
}
/// Move the selection by a vector, as one step.
pub fn shift(cx: &mut Cx, d: Vec3) {
	if let Some(id) = transform_id(cx) {
		cx.run(id, json!({ "translate": vec(d) }));
	}
}
