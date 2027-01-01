//! Shapes for things that have no surface: lights, cameras, empties, axes, the 3D cursor.
use super::overlay::{Overlay, rgba};
use glam::{Mat4, Vec3};
use r3d_core::{AreaShape, Camera, CameraKind, DataKind, DisplayType, EmptyShape, Id, InstanceKind, Lens, LightKind, Object};
use r3d_eval::EvalScene;
use rustc_hash::FxHashSet;

pub struct Marks<'a> {
	pub scene: &'a EvalScene,
	/// how the view looks at it
	pub lens: Lens,
	pub hidden: &'a FxHashSet<Id<Object>>,
	/// not shown, because the view looks through it
	pub through: Id<Object>,
	pub select: u32,
	pub active: u32,
	pub origins: bool,
	pub parents: bool,
	pub cursor: bool,
}

type Extra = fn(&Marks, Id<Object>, &Object, Mat4, u32, &mut Overlay);
static EXTRA: parking_lot::RwLock<Vec<(DataKind, Extra)>> = parking_lot::RwLock::new(Vec::new());
/// Let another crate draw its kind of data (bones, lattices, curves).
pub fn register_marks(k: DataKind, f: Extra) {
	EXTRA.write().push((k, f));
}

pub fn draw(k: &Marks, o: &mut Overlay) {
	let doc = &k.scene.doc;
	let active = doc.active();
	for (id, _) in r3d_eval::visible_objects(doc, false) {
		let Some(x) = doc.objects.get(id).filter(|_| !k.hidden.contains(&id) && id != k.through) else { continue };
		let m = k.scene.world.matrix(id);
		let color = if active == Some(id) && x.selected {
			k.active
		} else if x.selected {
			k.select
		} else {
			rgba(150, 162, 174, 225)
		};
		o.front = x.show_in_front;
		match x.data {
			None => empty(x, m, color, o),
			Some(d) if d.kind == DataKind::Light => light(k, x, m, color, o),
			Some(d) if d.kind == DataKind::Camera => camera(k, id, x, m, color, o),
			Some(d) if d.kind == DataKind::Sound => speaker(k, x, m, color, o),
			Some(d) => {
				if let Some(f) = EXTRA.read().iter().rev().find(|e| e.0 == d.kind).map(|e| e.1) {
					f(k, id, x, m, color, o);
				}
			}
		}
		if x.instance_kind == InstanceKind::Collection {
			empty(x, m, color, o);
		}
		if matches!(x.display_type, DisplayType::Bounds)
			&& let Some(i) = k.scene.instances.iter().find(|i| i.object == id)
		{
			let (a, b) = i.mesh.tight();
			o.cube(i.matrix * Mat4::from_translation((a + b) * 0.5) * Mat4::from_scale(((b - a) * 0.5).max(Vec3::splat(1e-6))), color, 1.0);
		}
		if x.show_axis {
			for (a, c) in [(Vec3::X, rgba(220, 62, 76, 255)), (Vec3::Y, rgba(122, 194, 56, 255)), (Vec3::Z, rgba(56, 128, 230, 255))] {
				o.line(m.w_axis.truncate(), m.transform_point3(a), c, 1.5);
			}
		}
		let p = m.w_axis.truncate();
		if k.origins && (x.selected || active == Some(id)) {
			o.front = true;
			o.dot(p, rgba(0, 0, 0, 180), 6.5, 0);
			o.dot(p, color, 4.5, 0);
		}
		if k.parents && x.parent != Id::NONE && doc.objects.get(x.parent).is_some() {
			o.front = false;
			o.line(p, k.scene.world.matrix(x.parent).w_axis.truncate(), rgba(140, 150, 160, 110), 1.0);
		}
	}
	if k.cursor {
		let c = doc.active_scene().cursor.location;
		let r = k.unit(c) * 0.11;
		o.front = true;
		for i in 0..16 {
			let a = |i: i32| (i as f32 / 16.0 * std::f32::consts::TAU).sin_cos();
			let q = |i: i32| k.scene_facing(c, a(i), r);
			o.line(q(i), q(i + 1), if i % 2 == 0 { rgba(230, 60, 60, 255) } else { rgba(250, 250, 250, 255) }, 1.4);
		}
		for a in [Vec3::X, Vec3::Y, Vec3::Z] {
			o.line(c + a * r * 0.6, c + a * r * 1.9, rgba(200, 208, 216, 210), 1.0);
			o.line(c - a * r * 0.6, c - a * r * 1.9, rgba(200, 208, 216, 210), 1.0);
		}
	}
	o.front = false;
}
impl Marks<'_> {
	/// A tenth of the width of the view at the depth of `p`: what is drawn with it looks the same size near and far.
	fn unit(&self, p: Vec3) -> f32 {
		let depth = if self.lens.kind == CameraKind::Orthographic { 1.0 } else { (p - self.lens.position()).dot(self.lens.forward()).max(1e-6) };
		self.lens.tan * depth * 0.2
	}
	fn scene_facing(&self, c: Vec3, (s, k): (f32, f32), r: f32) -> Vec3 {
		c + (self.right() * k + self.up() * s) * r
	}
	fn right(&self) -> Vec3 {
		self.lens.matrix.x_axis.truncate().normalize_or(Vec3::X)
	}
	fn up(&self) -> Vec3 {
		self.lens.matrix.y_axis.truncate().normalize_or(Vec3::Z)
	}
}

fn empty(x: &Object, m: Mat4, c: u32, o: &mut Overlay) {
	let s = x.empty_size;
	let p = |x: f32, y: f32, z: f32| m.transform_point3(Vec3::new(x, y, z) * s);
	let v = |a: Vec3| m.transform_vector3(a * s);
	let at = m.w_axis.truncate();
	let axes = [Vec3::X, Vec3::Y, Vec3::Z];
	match x.empty_shape {
		EmptyShape::PlainAxes | EmptyShape::Image => axes.iter().for_each(|a| o.line(at - v(*a), at + v(*a), c, 1.2)),
		EmptyShape::Arrows => {
			for (i, a) in axes.iter().enumerate() {
				let (t, u) = (at + v(*a), v(axes[(i + 1) % 3]) * 0.06);
				o.line(at, t, c, 1.2);
				o.line(t, at + v(*a) * 0.86 + u, c, 1.2);
				o.line(t, at + v(*a) * 0.86 - u, c, 1.2);
			}
		}
		EmptyShape::SingleArrow => {
			let t = p(0.0, 0.0, 1.0);
			o.line(at, t, c, 1.2);
			for q in [p(0.05, 0.05, 0.82), p(-0.05, 0.05, 0.82), p(-0.05, -0.05, 0.82), p(0.05, -0.05, 0.82)] {
				o.line(t, q, c, 1.2);
			}
		}
		EmptyShape::Circle => o.circle(at, v(Vec3::X), v(Vec3::Z), 40, c, 1.2),
		EmptyShape::Cube => o.cube(m * Mat4::from_scale(Vec3::splat(s)), c, 1.2),
		EmptyShape::Sphere => {
			o.circle(at, v(Vec3::X), v(Vec3::Y), 40, c, 1.2);
			o.circle(at, v(Vec3::Y), v(Vec3::Z), 40, c, 1.2);
			o.circle(at, v(Vec3::X), v(Vec3::Z), 40, c, 1.2);
		}
		EmptyShape::Cone => {
			o.circle(at, v(Vec3::X), v(Vec3::Z), 32, c, 1.2);
			for i in 0..8 {
				let (a, b) = (i as f32 / 8.0 * std::f32::consts::TAU).sin_cos();
				o.line(p(a, 0.0, b), p(0.0, 2.0, 0.0), c, 1.2);
			}
		}
	}
}

fn speaker(k: &Marks, x: &Object, m: Mat4, c: u32, o: &mut Overlay) {
	let Some(s) = x.data_id().and_then(|l| k.scene.doc.sounds.get(l)) else { return };
	let at = m.w_axis.truncate();
	let r = k.unit(at) * 0.16;
	let q = |x: f32, y: f32| at + (k.right() * x + k.up() * y) * r;
	// a box, a funnel, and waves when it is not silent
	let l = [(-0.9, -0.32), (-0.4, -0.32), (0.1, -0.8), (0.1, 0.8), (-0.4, 0.32), (-0.9, 0.32)];
	for i in 0..l.len() {
		let (a, b) = (l[i], l[(i + 1) % l.len()]);
		o.line(q(a.0, a.1), q(b.0, b.1), c, 1.4);
	}
	if s.mute {
		o.line(q(0.4, -0.3), q(1.0, 0.3), c, 1.4);
		o.line(q(0.4, 0.3), q(1.0, -0.3), c, 1.4);
	} else {
		for r in [0.45, 0.85] {
			let p = |i: i32| { let (s, k) = (i as f32 * 0.25).sin_cos(); q(0.1 + k * r, s * r) };
			(-3..3).for_each(|i| o.line(p(i), p(i + 1), c, 1.2));
		}
	}
	if !x.selected {
		return;
	}
	let len = s.display_size.max(0.01) * 2.0;
	let dir = -m.z_axis.truncate().normalize_or(Vec3::Z);
	let (vx, vy) = (m.x_axis.truncate().normalize_or(Vec3::X), m.y_axis.truncate().normalize_or(Vec3::Y));
	for (w, t) in [(s.cone_inner, 1.0), (s.cone_outer, 0.7)] {
		let half = w * 0.5;
		if half >= std::f32::consts::PI - 1e-3 {
			continue;
		}
		let (sn, cs) = half.sin_cos();
		let e = at + dir * len * cs;
		o.circle(e, vx * len * sn, vy * len * sn, 40, c, t);
		for d in [vx, -vx, vy, -vy] {
			o.line(at, e + d * len * sn, c, t);
		}
	}
	// up to here it is as loud as it gets
	if s.falloff > 0.0 {
		o.circle(at, k.right() * s.distance, k.up() * s.distance, 48, c, 0.7);
	}
}
fn light(k: &Marks, x: &Object, m: Mat4, c: u32, o: &mut Overlay) {
	let Some(l) = x.data_id().and_then(|l| k.scene.doc.lights.get(l)) else { return };
	let at = m.w_axis.truncate();
	let unit = k.unit(at);
	let r = unit * 0.14;
	let (rx, ry) = (k.right() * r, k.up() * r);
	let dir = -m.z_axis.truncate().normalize_or(Vec3::Z);
	o.circle(at, rx * 0.45, ry * 0.45, 14, c, 1.4);
	match l.kind {
		LightKind::Point => o.circle(at, rx, ry, 28, c, 1.0),
		LightKind::Sun => {
			for i in 0..8 {
				let (s, q) = (i as f32 / 8.0 * std::f32::consts::TAU).sin_cos();
				let d = rx * q + ry * s;
				o.line(at + d * 0.75, at + d * 1.25, c, 1.4);
			}
			o.line(at, at + dir * unit * 1.4, c, 1.0);
		}
		LightKind::Spot => {
			let len = l.display_size.max(0.1) * 3.0;
			let rad = (l.spot_size * 0.5).min(1.5).tan() * len;
			let (vx, vy) = (m.x_axis.truncate().normalize_or(Vec3::X) * rad, m.y_axis.truncate().normalize_or(Vec3::Y) * rad);
			let e = at + dir * len;
			o.circle(e, vx, vy, 40, c, 1.0);
			o.circle(e, vx * (1.0 - l.spot_blend), vy * (1.0 - l.spot_blend), 40, c, 0.7);
			for q in [vx, -vx, vy, -vy] {
				o.line(at, e + q, c, 1.0);
			}
		}
		LightKind::Area | LightKind::Card => {
			let (a, b) = (m.transform_vector3(Vec3::X) * l.size_x * 0.5, m.transform_vector3(Vec3::Y) * l.size_y * 0.5);
			if l.shape == AreaShape::Disk {
				o.circle(at, a, b, 40, c, 1.3);
			} else {
				o.path(&[at - a - b, at + a - b, at + a + b, at - a + b], true, c, 1.3);
			}
			o.line(at, at + dir * unit * 0.6, c, 1.0);
		}
	}
}

fn camera(k: &Marks, id: Id<Object>, x: &Object, m: Mat4, c: u32, o: &mut Overlay) {
	let Some(cam) = x.data_id::<Camera>().and_then(|l| k.scene.doc.cameras.get(l)) else { return };
	let r = &k.scene.doc.active_scene().render;
	let aspect = r.width as f32 / r.height.max(1) as f32;
	let l = cam.lens_at(m, aspect, None);
	let m = l.matrix;
	// a rigged camera stands where its rig puts it, at the size of the scene round it
	let size = (if cam.orbit.enabled { l.focus * 0.12 } else { cam.display_size }).max(1e-4);
	let (w, d) = if cam.kind == CameraKind::Orthographic { (l.tan, size * 0.5) } else { (size * 0.5, size * 0.5 / l.tan.max(1e-3)) };
	let h = w / aspect;
	let q = |x: f32, y: f32| m.transform_point3(Vec3::new(x * w + l.shift.x * w * 2.0, y * h + l.shift.y * w * 2.0, -d));
	let f = [q(-1.0, -1.0), q(1.0, -1.0), q(1.0, 1.0), q(-1.0, 1.0)];
	o.path(&f, true, c, 1.4);
	let at = m.w_axis.truncate();
	for (i, p) in f.iter().enumerate() {
		let from = if cam.kind == CameraKind::Orthographic { [m.transform_point3(Vec3::new(-w, -h, 0.0)), m.transform_point3(Vec3::new(w, -h, 0.0)), m.transform_point3(Vec3::new(w, h, 0.0)), m.transform_point3(Vec3::new(-w, h, 0.0))][i] } else { at };
		o.line(from, *p, c, 1.2);
	}
	let top = [q(-0.5, 1.12), q(0.5, 1.12), q(0.0, 1.7)];
	if k.scene.doc.active_scene().camera == id { o.tri(top, c) } else { o.path(&top, true, c, 1.2) }
	if x.selected && cam.dof.enabled {
		let p = at + l.forward() * l.focus;
		let s = size * 0.2;
		o.line(p - m.x_axis.truncate() * s, p + m.x_axis.truncate() * s, c, 1.0);
		o.line(p - m.y_axis.truncate() * s, p + m.y_axis.truncate() * s, c, 1.0);
	}
}
