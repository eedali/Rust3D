//! Edit mode: commands that work on the selected elements of the active mesh.
use crate::topo::Topo;
use anyhow::{Result, anyhow, bail};
use glam::{Mat3, Mat4, Vec3};
use r3d_core::commands::set_world;
use r3d_core::{AttrData, Domain, Id, Mesh, Mode, Object, Registry, Session, ToolSettings, attr};
use serde_json::{Value as Json, json};

pub mod attrs;
pub mod bevel;
pub mod clean;
pub mod cut;
pub mod deform;
pub mod extrude;
pub mod fill;
pub mod knife;
pub mod more;
pub mod select;

/// What commands know besides the mesh.
pub struct Ctx {
	/// object to world
	pub world: Mat4,
	/// in object space
	pub cursor: Vec3,
	pub cursor_turn: Mat3,
	pub tools: ToolSettings,
}
impl Ctx {
	/// A direction given in world units and axes, in object space.
	pub fn vec(&self, v: Vec3) -> Vec3 {
		self.world.inverse().transform_vector3(v)
	}
	/// Axes a vector parameter is given in, as columns in object space (scaled so that lengths are world lengths).
	pub fn axes(&self, orientation: &str, t: &Topo) -> Result<Mat3> {
		let inv = Mat3::from_mat4(self.world.inverse());
		let turn = |m: Mat3| inv * m;
		Ok(match orientation {
			"" | "global" | "view" | "parent" => inv,
			"local" | "gimbal" => {
				let w = Mat3::from_mat4(self.world);
				turn(Mat3::from_cols(w.x_axis.normalize_or(Vec3::X), w.y_axis.normalize_or(Vec3::Y), w.z_axis.normalize_or(Vec3::Z)))
			}
			"cursor" => turn(self.cursor_turn),
			"normal" => {
				let (n, x) = selection_frame(t);
				let nm = Mat3::from_mat4(self.world).inverse().transpose();
				let z = (nm * n).normalize_or(Vec3::Z);
				let x = Mat3::from_mat4(self.world) * x;
				let x = (x - z * z.dot(x)).normalize_or(z.any_orthonormal_vector());
				turn(Mat3::from_cols(x, z.cross(x), z))
			}
			o => bail!("unknown orientation '{o}'; use global, local or normal"),
		})
	}
}

/// Mean normal of the selection and a direction along it.
pub fn selection_frame(t: &Topo) -> (Vec3, Vec3) {
	let f = t.sel_faces();
	let (mut n, mut x) = (Vec3::ZERO, Vec3::ZERO);
	if !f.is_empty() {
		for &f in &f {
			n += r3d_core::newell(t.face_verts(f).iter().map(|&v| t.co[v as usize]));
		}
		x = t.dir(t.corners(f[0]).start);
	} else {
		for v in t.sel_verts() {
			n += t.vert_normal(v);
		}
		if let Some(&e) = t.sel_edges().first() {
			let [a, b] = t.ev[e as usize];
			x = t.co[b as usize] - t.co[a as usize];
		}
	}
	let n = n.normalize_or(Vec3::Z);
	(n, (x - n * n.dot(x)).normalize_or(n.any_orthonormal_vector()))
}

pub fn in_edit_mode(s: &Session) -> Result<(), String> {
	if s.mode != Mode::Edit {
		return Err("only in edit mode; run mode.set {\"mode\": \"edit\"} with a mesh as the active object".into());
	}
	s.active_mesh().map(|_| ()).map_err(|e| e.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Elem {
	Vert,
	Edge,
	Face,
}
/// The finest kind of element that is being selected.
pub fn select_mode(t: &ToolSettings) -> Elem {
	if t.select_vert || !(t.select_edge || t.select_face) {
		Elem::Vert
	} else if t.select_edge {
		Elem::Edge
	} else {
		Elem::Face
	}
}

pub fn context(s: &Session, o: Id<Object>) -> Ctx {
	let world = r3d_core::invertible(s.doc.world_matrix(o));
	let c = &s.doc.active_scene().cursor;
	Ctx { world, cursor: world.inverse().transform_point3(c.location), cursor_turn: r3d_core::euler_mat(c.rotation, r3d_core::RotationMode::Xyz), tools: s.doc.active_scene().tools.clone() }
}

fn counts(t: &Mesh, extra: Json) -> Json {
	let n = |a: &str| t.bools(a).map_or(0, |b| b.iter().filter(|x| **x != 0).count());
	let mut j = json!({ "vertices": t.verts(), "edges": t.edges.len(), "faces": t.faces(), "selected": [n(attr::SEL_VERT), n(attr::SEL_EDGE), n(attr::SEL_FACE)] });
	if let Json::Object(o) = extra {
		j.as_object_mut().unwrap().extend(o);
	}
	j
}

/// Change the active mesh through its editing form. Reports the new size with whatever `f` returns.
pub fn edit(s: &mut Session, f: impl FnOnce(&mut Topo, &Ctx) -> Result<Json>) -> Result<Json> {
	let (o, id) = s.active_mesh()?;
	let c = context(s, o);
	let mut t = Topo::new(s.doc.meshes.get(id).unwrap());
	let extra = f(&mut t, &c)?;
	let m = t.finish();
	debug_assert_eq!(m.check(), Ok(()));
	let r = counts(&m, extra);
	*s.doc.meshes.get_mut(id).unwrap() = m;
	Ok(r)
}
/// Change only positions, selection or attributes of the active mesh.
pub fn edit_flat(s: &mut Session, f: impl FnOnce(&mut Mesh, &Ctx) -> Result<Json>) -> Result<Json> {
	let (o, id) = s.active_mesh()?;
	let c = context(s, o);
	let mut m = s.doc.meshes.get(id).unwrap().clone();
	let extra = f(&mut m, &c)?;
	let r = counts(&m, extra);
	*s.doc.meshes.get_mut(id).unwrap() = m;
	Ok(r)
}
/// Change only the selection: other arrays stay shared.
pub fn reselect(s: &mut Session, f: impl FnOnce(&mut Topo, &Ctx) -> Result<Json>) -> Result<Json> {
	let (o, id) = s.active_mesh()?;
	let c = context(s, o);
	let m = s.doc.meshes.get(id).unwrap();
	let mut t = Topo::new(m);
	let extra = f(&mut t, &c)?;
	let m = s.doc.meshes.get_mut(id).unwrap();
	for (n, d, v) in [(attr::SEL_VERT, Domain::Vertex, &t.vsel), (attr::SEL_EDGE, Domain::Edge, &t.esel), (attr::SEL_FACE, Domain::Face, &t.fsel)] {
		if v.iter().any(|x| *x != 0) {
			m.set_attr(n, d, AttrData::Bool(v.clone().into()));
		} else {
			m.attrs.remove(n);
		}
	}
	for (n, d) in [(select::ORDER_VERT, Domain::Vertex), (select::ORDER_EDGE, Domain::Edge), (select::ORDER_FACE, Domain::Face)] {
		match t.attr_ref(n, d) {
			Some(a) => m.set_attr(n, d, a.clone()),
			None => {
				m.attrs.remove(n);
			}
		}
	}
	Ok(counts(m, extra))
}

/// A new object beside the active one, with this mesh. It is not made active.
pub fn sibling(s: &mut Session, of: Id<Object>, m: Mesh) -> Id<Object> {
	let mut o = s.doc.objects.get(of).unwrap().clone();
	let w = s.doc.world_matrix(of);
	o.data = Some(s.doc.add(m).into());
	o.selected = true;
	let homes: Vec<_> = s.doc.collections.iter().filter(|c| c.1.objects.contains(&of)).map(|c| c.0).collect();
	let n = s.doc.objects.add(o);
	for h in homes {
		s.doc.collections.get_mut(h).unwrap().objects.push(n);
	}
	set_world(&mut s.doc, n, w);
	n
}

pub fn some<'a, T>(v: &'a [T], what: &str) -> Result<&'a [T]> {
	if v.is_empty() { Err(anyhow!("select at least one {what}")) } else { Ok(v) }
}
pub fn v3(a: [f32; 3]) -> Vec3 {
	a.into()
}

pub fn register(r: &mut Registry) {
	select::register(r);
	extrude::register(r);
	bevel::register(r);
	cut::register(r);
	knife::register(r);
	fill::register(r);
	clean::register(r);
	deform::register(r);
	attrs::register(r);
	more::register(r);
}
