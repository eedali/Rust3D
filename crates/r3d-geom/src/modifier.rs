//! Modifier stack: a list of functions from geometry to geometry. Other crates register theirs here.
use crate::skin::Skin;
use anyhow::{Context, Result, anyhow};
use glam::{Mat3, Mat4, Vec3};
use parking_lot::RwLock;
use r3d_core::defs::{self, Def, DefKind, PropDef};
use r3d_core::{AttrData, Curve, Document, Hair, Id, Mesh, Object, PropMap, Value, Volume, attr};
use rustc_hash::FxHashMap;
use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

/// Something placed many times.
#[derive(Clone, Debug)]
pub struct Placed {
	pub what: Source,
	pub matrix: Mat4,
	pub id: u32,
}
#[derive(Clone, Debug)]
pub enum Source {
	Geometry(Arc<Geometry>),
	Object(Id<Object>),
}

/// What flows through modifiers and geometry nodes.
#[derive(Clone, Debug, Default)]
pub struct Geometry {
	pub mesh: Option<Mesh>,
	pub curves: Option<Curve>,
	pub hair: Option<Hair>,
	pub volume: Option<Volume>,
	/// loose points: a mesh of vertices only, with attributes such as `radius`
	pub points: Option<Mesh>,
	pub instances: Vec<Placed>,
	/// values stored on the instances, in their order: shaders read them as attributes of the instancer
	pub instance_attrs: Arc<BTreeMap<String, AttrData>>,
}
impl From<Mesh> for Geometry {
	fn from(m: Mesh) -> Self {
		Geometry { mesh: Some(m), ..Default::default() }
	}
}

/// What a modifier may look at. Reading other objects goes through here, so that caches know what depends on what.
pub struct ModCtx<'a> {
	/// the document at the present time
	pub doc: &'a Document,
	pub object: Id<Object>,
	pub time: f64,
	pub render: bool,
	pub params: &'a PropMap,
	pub def: Arc<Def>,
	pub world: &'a dyn Fn(Id<Object>) -> Mat4,
	/// evaluated geometry of another object, in its own space
	pub geometry: &'a dyn Fn(Id<Object>) -> Option<Arc<Geometry>>,
}
impl ModCtx<'_> {
	pub fn value(&self, n: &str) -> Value {
		self.def.get(self.params, n)
	}
	pub fn f(&self, n: &str) -> f32 {
		self.value(n).f32()
	}
	pub fn i(&self, n: &str) -> i64 {
		self.value(n).as_i64().unwrap_or(0)
	}
	pub fn b(&self, n: &str) -> bool {
		self.value(n).as_bool().unwrap_or(false)
	}
	pub fn s(&self, n: &str) -> String {
		self.value(n).as_str().unwrap_or_default().to_string()
	}
	pub fn v3(&self, n: &str) -> Vec3 {
		self.value(n).vec3()
	}
	pub fn object_param(&self, n: &str) -> Option<Id<Object>> {
		self.value(n).as_ref()?.id::<Object>().filter(|o| self.doc.objects.get(*o).is_some())
	}
	/// From the space of another object into ours.
	pub fn to_local(&self, other: Id<Object>) -> Mat4 {
		r3d_core::invertible((self.world)(self.object)).inverse() * (self.world)(other)
	}
	/// Weight of a vertex in a group, 1 when no group is named.
	pub fn weights<'m>(&self, m: &'m Mesh, param: &str, invert: &str) -> Box<dyn Fn(usize) -> f32 + 'm + Sync> {
		let name = self.s(param);
		let inv = self.b(invert);
		match m.group(&name).cloned() {
			Some(g) => Box::new(move |i| if inv { 1.0 - g[i] } else { g[i] }),
			None => Box::new(|_| 1.0),
		}
	}
}

pub type ModFn = fn(&ModCtx, Geometry) -> Result<Geometry>;
static FNS: LazyLock<RwLock<FxHashMap<String, ModFn>>> = LazyLock::new(Default::default);
/// How a modifier would move the vertices of a mesh with matrices, when that is all it does. The skin is what it said last
/// time: what stays the same can be used again.
pub type LateFn = fn(&ModCtx, &Mesh, Option<&Skin>) -> Option<Skin>;
static LATE: LazyLock<RwLock<FxHashMap<String, LateFn>>> = LazyLock::new(Default::default);
/// A modifier that can leave its work to a graphics card.
pub fn register_late(kind: &str, f: LateFn) {
	LATE.write().insert(kind.into(), f);
}
pub fn late(kind: &str) -> Option<LateFn> {
	LATE.read().get(kind).copied()
}

pub fn register(d: Def, f: ModFn) {
	FNS.write().insert(d.id.clone(), f);
	defs::register(DefKind::Modifier, d);
}
/// Shorthand for modifiers that only change the mesh.
pub fn on_mesh(g: Geometry, f: impl FnOnce(&mut Mesh) -> Result<()>) -> Result<Geometry> {
	let mut g = g;
	if let Some(m) = &mut g.mesh {
		f(m)?;
	}
	Ok(g)
}
pub fn run(kind: &str, c: &ModCtx, mut g: Geometry) -> Result<Geometry> {
	let f = *FNS.read().get(kind).ok_or_else(|| anyhow!("no modifier '{kind}'"))?;
	if g.mesh.is_none() && c.def.category == "generate" && kind != "nodes" {
		// a curve without thickness is a line of edges to what makes surfaces: a profile to turn on the lathe
		g.mesh = g.curves.as_ref().map(crate::curve::solid::wire).filter(|m| m.verts() > 0);
	}
	f(c, g).with_context(|| c.def.label.clone())
}

pub(crate) fn register_all() {
	crate::mods::register();
	register(crate::coil::def(), |c, g| on_mesh(g, |m| crate::coil::run(c, m)));
	register(
		Def::new("attribute_rotate", "Weighted Rotate", "deform")
			.desc("Turns every vertex about an axis by an angle times a vertex attribute: springs, twisted ropes, petals")
			.props([
				PropDef::new("angle", 0.0).unit("angle"),
				PropDef::choice("axis", &["z", "x", "y"]),
				PropDef::new("attribute", "weight").desc("Vertex attribute with the share of the angle"),
				PropDef::new("invert", false).desc("Use one minus the attribute"),
			]),
		|c, g| {
			on_mesh(g, |m| {
				let (a, inv) = (c.value("angle").as_f64().unwrap_or(0.0), c.b("invert"));
				let axis = c.s("axis");
				let w = m.floats(&c.s("attribute")).cloned().ok_or_else(|| anyhow!("the mesh has no attribute '{}'", c.s("attribute")))?;
				for (p, w) in m.positions.make_mut().iter_mut().zip(w.iter()) {
					let (s, k) = (a * if inv { 1.0 - *w as f64 } else { *w as f64 }).sin_cos();
					let turn = |x: f32, y: f32| ((k * x as f64 - s * y as f64) as f32, (s * x as f64 + k * y as f64) as f32);
					match axis.as_str() {
						"x" => (p.y, p.z) = turn(p.y, p.z),
						"y" => (p.z, p.x) = turn(p.z, p.x),
						_ => (p.x, p.y) = turn(p.x, p.y),
					}
				}
				m.attrs.remove(attr::NORMAL);
				Ok(())
			})
		},
	);
	register(
		Def::new("smooth_by_angle", "Smooth by Angle", "normals").desc("Smooth shading with crisp edges").props([PropDef::new("angle", 30f64.to_radians()).unit("angle").range(0.0, std::f64::consts::PI), PropDef::new("keep_sharp", true)]),
		|c, g| {
			on_mesh(g, |m| {
				crate::normals::smooth_by_angle(m, c.f("angle"), c.b("keep_sharp"));
				Ok(())
			})
		},
	);
}

/// Transform a mesh in place, normals included.
pub fn transform_mesh(m: &mut Mesh, t: Mat4) {
	m.positions.make_mut().iter_mut().for_each(|p| *p = t.transform_point3(*p));
	for k in &mut m.shape_keys {
		k.positions.make_mut().iter_mut().for_each(|p| *p = t.transform_point3(*p));
	}
	if let Some(a) = m.attrs.get_mut(attr::NORMAL)
		&& let r3d_core::AttrData::Vec3(b) = &mut a.data
	{
		let n = Mat3::from_mat4(t).inverse().transpose();
		b.make_mut().iter_mut().for_each(|p| *p = (n * *p).normalize_or_zero());
	}
	if t.determinant() < 0.0 {
		r3d_core::commands::flip_faces(m);
	}
}
