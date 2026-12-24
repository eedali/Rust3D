//! Geometry of a view: from the world to the screen and back, what lies under the pointer, what is selected where.
use crate::cx::Cx;
use egui::{Pos2, Rect, Vec2 as V2};
use glam::{Mat3, Mat4, Vec3, Vec4};
use r3d_core::{CameraKind, DataKind, Id, Lens, Mesh, Mode, Object, attr};
use r3d_eval::EvalScene;
use r3d_render::view::{Probe, Renderer, View};

/// A view as it stands on the screen.
#[derive(Clone, Copy)]
pub struct Vp {
	pub lens: Lens,
	pub rect: Rect,
	/// pixels per point
	pub ppp: f32,
	m: Mat4,
	inv: Mat4,
}
impl Vp {
	pub fn new(lens: Lens, rect: Rect, ppp: f32) -> Vp {
		let m = lens.projection(rect.width() / rect.height().max(1.0)) * lens.view();
		Vp { lens, rect, ppp, m, inv: m.inverse() }
	}
	pub fn right(&self) -> Vec3 {
		self.lens.matrix.x_axis.truncate()
	}
	pub fn up(&self) -> Vec3 {
		self.lens.matrix.y_axis.truncate()
	}
	pub fn forward(&self) -> Vec3 {
		self.lens.forward()
	}
	/// From the world to the picture, whose sides are at -1 and 1.
	pub fn matrix(&self) -> Mat4 {
		self.m
	}
	pub fn ortho(&self) -> bool {
		self.lens.kind == CameraKind::Orthographic
	}
	fn ndc(&self, n: Vec4) -> Pos2 {
		Pos2::new(self.rect.left() + (n.x / n.w * 0.5 + 0.5) * self.rect.width(), self.rect.top() + (0.5 - n.y / n.w * 0.5) * self.rect.height())
	}
	/// Place on the screen; None behind the viewer.
	pub fn at(&self, p: Vec3) -> Option<Pos2> {
		let c = self.m * p.extend(1.0);
		(c.w > 1e-6).then(|| self.ndc(c))
	}
	/// A line on the screen, cut where it passes behind the viewer.
	pub fn line(&self, a: Vec3, b: Vec3) -> Option<[Pos2; 2]> {
		let (mut a, mut b) = (self.m * a.extend(1.0), self.m * b.extend(1.0));
		let e = 1e-4;
		if a.w < e && b.w < e {
			return None;
		}
		if a.w < e {
			a = a.lerp(b, (e - a.w) / (b.w - a.w));
		} else if b.w < e {
			b = b.lerp(a, (e - b.w) / (a.w - b.w));
		}
		Some([self.ndc(a), self.ndc(b)])
	}
	/// Origin and direction of what is seen at a point of the screen.
	pub fn ray(&self, p: Pos2) -> (Vec3, Vec3) {
		let x = (p.x - self.rect.left()) / self.rect.width() * 2.0 - 1.0;
		let y = 1.0 - (p.y - self.rect.top()) / self.rect.height() * 2.0;
		let q = self.inv * Vec4::new(x, y, 1.0, 1.0);
		let q = q.truncate() / q.w;
		if self.ortho() { (q, self.forward()) } else { (self.lens.position(), (q - self.lens.position()).normalize_or(self.forward())) }
	}
	/// World length of one point on the screen at the depth of `p`.
	pub fn unit(&self, p: Vec3) -> f32 {
		let k = if self.ortho() { 1.0 } else { (p - self.lens.position()).dot(self.forward()).max(1e-6) };
		2.0 * self.lens.tan * k / self.rect.width().max(1.0)
	}
	/// Where the ray through a screen point meets a plane.
	pub fn plane(&self, p: Pos2, c: Vec3, n: Vec3) -> Option<Vec3> {
		let (o, d) = self.ray(p);
		let k = d.dot(n);
		if k.abs() < 1e-4 {
			return None;
		}
		let t = (c - o).dot(n) / k;
		(t > 0.0 || self.ortho()).then(|| o + d * t)
	}
	/// How far along an axis through `c` the pointer is.
	pub fn along(&self, p: Pos2, c: Vec3, axis: Vec3) -> f32 {
		let (o, d) = self.ray(p);
		let b = axis.dot(d);
		let k = 1.0 - b * b;
		if k < 1e-3 {
			// looking down the axis: up and down on the screen moves
			return (self.at(c).unwrap_or(p).y - p.y) * self.unit(c);
		}
		let w = c - o;
		(b * d.dot(w) - axis.dot(w)) / k
	}
	/// Pixel of the picture under a point.
	pub fn pixel(&self, p: Pos2) -> (i64, i64) {
		let q = (p - self.rect.min) * self.ppp;
		(q.x as i64, q.y as i64)
	}
}

/// Look at the picture round a point: object ids or, with `elements`, parts of the edited mesh.
pub fn near(d: &Renderer, v: &View, vp: &Vp, p: Pos2, r: f32, elements: u32) -> Option<Probe> {
	let (x, y) = vp.pixel(p);
	let r = (r * vp.ppp).round() as i64;
	d.probe(v, x - r, y - r, 2 * r as u32 + 1, 2 * r as u32 + 1, elements).ok()
}
/// Object whose number the picture carries.
pub fn object_of(cx: &Cx, id: u32) -> Option<Id<Object>> {
	let i = id.checked_sub(1)?;
	cx.s.doc.objects.iter().map(|x| x.0).find(|o| o.idx == i)
}
/// Lights, cameras and empties have no surface: they are found by their place on the screen.
pub fn marks(cx: &Cx, s: &EvalScene, vp: &Vp, through: Id<Object>) -> Vec<(Id<Object>, Pos2, f32)> {
	r3d_eval::visible_objects(&cx.s.doc, false)
		.into_iter()
		.filter(|&(id, _)| id != through)
		.flat_map(|(id, _)| {
			let l = cx.s.doc.objects.get(id).filter(|o| !o.hide_select && o.data.is_some_and(|d| d.kind == DataKind::Armature)).map(|_| crate::editors::bones::spots(cx, s, vp, id)).unwrap_or_default();
			let origin = || {
			let o = cx.s.doc.objects.get(id)?;
			let solid = o.data.is_some_and(|d| !matches!(d.kind, DataKind::Light | DataKind::Camera | DataKind::Armature | DataKind::Lattice));
			if o.hide_select || solid {
				return None;
			}
			let p = s.world.matrix(id).w_axis.truncate();
			Some((id, vp.at(p)?, (p - vp.lens.position()).dot(vp.forward())))
			};
			let o = if l.is_empty() { origin() } else { None };
			l.into_iter().map(move |(p, d)| (id, p, d)).chain(o)
		})
		.collect()
}
pub fn clicked_mark(l: &[(Id<Object>, Pos2, f32)], p: Pos2, r: f32) -> Option<Id<Object>> {
	l.iter().filter(|m| m.1.distance(p) < r).min_by(|a, b| a.1.distance(p).total_cmp(&b.1.distance(p))).map(|m| m.0)
}

pub fn on(b: Option<&r3d_core::Buf<u8>>, i: usize) -> bool {
	b.and_then(|b| b.get(i)).is_some_and(|x| *x != 0)
}
/// Vertices that move with the selection.
pub fn picked(m: &Mesh) -> Vec<u32> {
	let mut hit = vec![false; m.verts()];
	if let Some(b) = m.bools(attr::SEL_VERT) {
		b.iter().enumerate().filter(|x| *x.1 != 0).for_each(|x| hit[x.0] = true);
	}
	if let Some(b) = m.bools(attr::SEL_EDGE) {
		b.iter().zip(m.edges.iter()).filter(|x| *x.0 != 0).for_each(|x| x.1.iter().for_each(|v| hit[*v as usize] = true));
	}
	if let Some(b) = m.bools(attr::SEL_FACE) {
		b.iter().enumerate().filter(|x| *x.1 != 0).for_each(|x| m.face_verts(x.0).iter().for_each(|v| hit[*v as usize] = true));
	}
	hit.iter().enumerate().filter(|x| *x.1).map(|x| x.0 as u32).collect()
}

type Points = fn(&Cx, &EvalScene) -> Option<Vec<(Vec3, Mat3)>>;
static POINTS: parking_lot::RwLock<Vec<(Mode, DataKind, Points)>> = parking_lot::RwLock::new(Vec::new());
/// Tell the tools where the selected bones, curve points and so on are, and how they are turned.
pub fn register_points(m: Mode, k: DataKind, f: Points) {
	POINTS.write().push((m, k, f));
}
/// Places of everything selected, for the centre of tools and for framing.
pub fn points(cx: &Cx, s: &EvalScene) -> Vec<(Vec3, Mat3)> {
	let d = &cx.s.doc;
	let turn = |m: Mat4| r3d_core::decompose(m).1;
	if cx.s.mode != Mode::Object {
		let Some(a) = d.active() else { return Vec::new() };
		let Some(k) = d.objects.get(a).and_then(|o| o.data) else { return Vec::new() };
		if let Some(f) = POINTS.read().iter().find(|p| p.0 == cx.s.mode && p.1 == k.kind).map(|p| p.2) {
			return f(cx, s).unwrap_or_default();
		}
		let Some(m) = k.id::<Mesh>().and_then(|m| d.meshes.get(m)).filter(|_| cx.s.mode == Mode::Edit) else { return Vec::new() };
		let w = s.world.matrix(a);
		let r = turn(w);
		return picked(m).into_iter().map(|v| (w.transform_point3(m.positions[v as usize]), r)).collect();
	}
	d.selected().into_iter().map(|o| { let w = s.world.matrix(o); (w.w_axis.truncate(), turn(w)) }).collect()
}
/// Point that turning and scaling leave in place, by the pivot setting.
pub fn center(cx: &Cx, s: &EvalScene) -> Option<Vec3> {
	let l = points(cx, s);
	let sc = cx.s.doc.active_scene();
	Some(match sc.tools.pivot.as_str() {
		"cursor" => sc.cursor.location,
		"active" if cx.s.mode == Mode::Object => s.world.matrix(cx.active()?).w_axis.truncate(),
		"active" => crate::editors::bones::active_point(cx, s).or_else(|| active_point(cx, s)).unwrap_or(mean(&l)?),
		"bounds" if !l.is_empty() => {
			let (a, b) = l.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(a, b), p| (a.min(p.0), b.max(p.0)));
			(a + b) * 0.5
		}
		_ => mean(&l)?,
	})
}
fn active_point(cx: &Cx, s: &EvalScene) -> Option<Vec3> {
	let a = cx.active()?;
	let m = cx.s.doc.objects.get(a)?.data_id::<Mesh>().and_then(|m| cx.s.doc.meshes.get(m))?;
	let w = s.world.matrix(a);
	let last = |n: &str| m.ints(n).and_then(|b| b.iter().enumerate().filter(|x| *x.1 > 0).max_by_key(|x| *x.1).map(|x| x.0));
	if let Some(v) = last("select_order_vert") {
		return Some(w.transform_point3(m.positions[v]));
	}
	let f = last("select_order_face")?;
	let v = m.face_verts(f);
	Some(w.transform_point3(v.iter().map(|v| m.positions[*v as usize]).sum::<Vec3>() / v.len() as f32))
}
fn mean(l: &[(Vec3, Mat3)]) -> Option<Vec3> {
	(!l.is_empty()).then(|| l.iter().map(|p| p.0).sum::<Vec3>() / l.len() as f32)
}
/// Axes tools work along, by the orientation setting.
pub fn basis(cx: &Cx, s: &EvalScene, vp: &Vp, which: &str) -> Mat3 {
	let own = |o: Option<Id<Object>>| o.map(|o| r3d_core::decompose(s.world.matrix(o)).1);
	if let Some(b) = crate::editors::bones::axes(cx, s, which) {
		return b;
	}
	match which {
		"local" | "gimbal" => if cx.s.mode == Mode::Object { own(cx.active()) } else { points(cx, s).first().map(|p| p.1) }.unwrap_or(Mat3::IDENTITY),
		"view" => Mat3::from_mat4(vp.lens.matrix),
		"cursor" => r3d_core::euler_mat(cx.s.doc.active_scene().cursor.rotation, r3d_core::RotationMode::Xyz),
		"parent" => own(cx.active().and_then(|a| cx.s.doc.objects.get(a)).map(|o| o.parent)).unwrap_or(Mat3::IDENTITY),
		"normal" if cx.s.mode == Mode::Edit => normal(cx, s).unwrap_or(Mat3::IDENTITY),
		"normal" => own(cx.active()).unwrap_or(Mat3::IDENTITY),
		_ => Mat3::IDENTITY,
	}
}
/// Z along the mean normal of the selection.
fn normal(cx: &Cx, s: &EvalScene) -> Option<Mat3> {
	let a = cx.active()?;
	let m = cx.s.doc.objects.get(a)?.data_id::<Mesh>().and_then(|m| cx.s.doc.meshes.get(m))?;
	let sel = picked(m);
	let mut is = vec![false; m.verts()];
	sel.iter().for_each(|v| is[*v as usize] = true);
	let whole = |f: &usize| m.face_verts(*f).iter().all(|v| is[*v as usize]);
	let any = |f: &usize| m.face_verts(*f).iter().any(|v| is[*v as usize]);
	let mut n: Vec3 = (0..m.faces()).filter(whole).map(|f| m.face_normal(f)).sum();
	if n.length() < 1e-6 {
		n = (0..m.faces()).filter(any).map(|f| m.face_normal(f)).sum();
	}
	let w = Mat3::from_mat4(s.world.matrix(a)).inverse().transpose();
	Some(frame_of((w * n).try_normalize()?))
}
/// Axes with Z along `z`.
pub fn frame_of(z: Vec3) -> Mat3 {
	let x = (if z.z.abs() < 0.999 { Vec3::Z.cross(z) } else { Vec3::X - z * z.x }).normalize();
	Mat3::from_cols(x, z.cross(x), z)
}

/// Everything the picture shows, for snapping to it: made once when a tool starts to need it.
pub struct Sight {
	probe: Probe,
	w: i64,
	h: i64,
}
pub struct Hit {
	pub point: Vec3,
	pub normal: Vec3,
}
impl Sight {
	pub fn new(d: &Renderer, v: &View) -> Option<Sight> {
		let (w, h) = v.size();
		Some(Sight { probe: d.probe(v, 0, 0, w, h, 0).ok()?, w: w as i64, h: h as i64 })
	}
	/// Not hidden behind a surface?
	pub fn sees(&self, vp: &Vp, q: Vec3) -> bool {
		let Some((x, y)) = vp.at(q).map(|a| vp.pixel(a)).filter(|p| p.0 >= 0 && p.1 >= 0 && p.0 < self.w && p.1 < self.h) else { return true };
		let own = (q - vp.lens.position()).dot(vp.forward());
		// a pixel of the surface beside an edge may lie a little in front of it
		let slack = vp.unit(q) * 6.0 + own.abs() * 1e-4;
		(-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (x + dx, y + dy))).filter(|p| p.0 >= 0 && p.1 >= 0 && p.0 < self.w && p.1 < self.h).map(|p| (p.1 * self.w + p.0) as usize).any(|i| self.probe.ids[i] == 0 || own <= (self.probe.points[i] - vp.lens.position()).dot(vp.forward()) + slack)
	}
	/// Snap a screen point to a vertex, edge, middle of an edge or face. `skip` are the vertices being moved.
	pub fn snap(&self, cx: &Cx, s: &EvalScene, vp: &Vp, p: Pos2, to: &str, skip: &rustc_hash::FxHashSet<u32>) -> Option<Hit> {
		let (px, py) = vp.pixel(p);
		let at = |x: i64, y: i64| (x >= 0 && y >= 0 && x < self.w && y < self.h).then(|| (y * self.w + x) as usize);
		if to == "face" || to == "volume" {
			let i = at(px, py).filter(|i| self.probe.ids[*i] != 0)?;
			return Some(Hit { point: self.probe.points[i], normal: self.probe.normals[i] });
		}
		// objects seen round the pointer
		let r = (16.0 * vp.ppp) as i64;
		let mut ids: Vec<u32> = Vec::new();
		let mut depth = f32::INFINITY;
		for y in (py - r..=py + r).step_by(3) {
			for x in (px - r..=px + r).step_by(3) {
				if let Some(i) = at(x, y).filter(|i| self.probe.ids[*i] != 0) {
					depth = depth.min((self.probe.points[i] - vp.lens.position()).dot(vp.forward()));
					if !ids.contains(&self.probe.ids[i]) {
						ids.push(self.probe.ids[i]);
					}
				}
			}
		}
		let mut best: Option<(f32, Hit)> = None;
		let mut offer = |q: Vec3, n: Vec3| {
			if let Some(a) = vp.at(q) {
				let d = a.distance(p);
				if d < 16.0 && best.as_ref().is_none_or(|b| d < b.0) {
					// hidden behind a surface?
					let (x, y) = vp.pixel(a);
					let own = (q - vp.lens.position()).dot(vp.forward());
					let front = at(x, y).filter(|i| self.probe.ids[*i] != 0).map(|i| (self.probe.points[i] - vp.lens.position()).dot(vp.forward()));
					if front.is_none_or(|f| own <= f + vp.unit(q) * 6.0 + own.abs() * 1e-4) {
						best = Some((d, Hit { point: q, normal: n }));
					}
				}
			}
		};
		let edit = cx.s.doc.active().filter(|_| cx.s.mode == Mode::Edit);
		for i in s.instances.iter().filter(|i| ids.contains(&(i.root.idx + 1)) || ids.contains(&(i.object.idx + 1))) {
			let base = edit.filter(|e| *e == i.object).and_then(|e| cx.s.doc.objects.get(e)).and_then(|o| o.data_id::<Mesh>()).and_then(|m| cx.s.doc.meshes.get(m));
			match (base, to) {
				(Some(m), "vertex") => m.positions.iter().enumerate().filter(|x| !skip.contains(&(x.0 as u32))).for_each(|x| offer(i.matrix.transform_point3(*x.1), Vec3::Z)),
				(None, "vertex") => i.mesh.positions.iter().for_each(|q| offer(i.matrix.transform_point3(*q), Vec3::Z)),
				(m, _) => {
					let mut edge = |a: Vec3, b: Vec3| {
						let (a, b) = (i.matrix.transform_point3(a), i.matrix.transform_point3(b));
						if to == "edge_midpoint" {
							return offer((a + b) * 0.5, Vec3::Z);
						}
						if let Some([p0, p1]) = vp.line(a, b) {
							let d = p1 - p0;
							let t = ((p - p0).dot(d) / d.length_sq().max(1e-6)).clamp(0.0, 1.0);
							if (p0 + d * t).distance(p) < 16.0 {
								// along the edge in the world, as near as possible to the ray
								let (o, r) = vp.ray(p);
								let e = b - a;
								let n = r.cross(e).cross(r);
								let k = if n.dot(e).abs() > 1e-12 { ((o - a).dot(n) / n.dot(e)).clamp(0.0, 1.0) } else { 0.0 };
								offer(a + e * k, Vec3::Z);
							}
						}
					};
					match m {
						Some(m) => m.edges.iter().filter(|e| !skip.contains(&e[0]) && !skip.contains(&e[1])).for_each(|e| edge(m.positions[e[0] as usize], m.positions[e[1] as usize])),
						None => i.mesh.src.edges.iter().for_each(|e| edge(i.mesh.positions[e[0] as usize], i.mesh.positions[e[1] as usize])),
					}
				}
			}
		}
		best.map(|b| b.1)
	}
}
/// Inside a drawn outline?
pub fn inside(l: &[Pos2], p: Pos2) -> bool {
	let mut c = false;
	let mut j = l.len().wrapping_sub(1);
	for i in 0..l.len() {
		let (a, b) = (l[i], l[j]);
		if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
			c = !c;
		}
		j = i;
	}
	c
}
pub fn v2(p: Pos2, c: Pos2) -> V2 {
	p - c
}
