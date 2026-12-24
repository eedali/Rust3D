//! Commands that work on whole objects: adding shapes, converting, joining, shading, origins.
use crate::edit::{self, v3};
use crate::mods::{self, boolean, decimate, meta, remesh};
use crate::voxel::Place;
use crate::{curve, flat, normals, prim};
use anyhow::{Context as _, Result, anyhow, bail};
use glam::{Mat4, Vec3};
use r3d_core::commands::{add_object, bake_matrix, set_world};
use r3d_core::{AttrData, Curve, Domain, Id, Lattice, Mesh, Mode, Modifier, Object, ReflectEnum, Registry, Session, TextSettings, Value, attr};
use serde_json::{Value as Json, json};

#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Shape {
	Plane,
	#[default]
	Cube,
	Circle,
	UvSphere,
	IcoSphere,
	Cylinder,
	Cone,
	Torus,
	Grid,
	RoundedCube,
	Capsule,
	Tube,
	Gear,
	Star,
	Text,
	Point,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Caps {
	None,
	#[default]
	Ngon,
	Fan,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Shade {
	#[default]
	Flat,
	Smooth,
	Auto,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Into {
	#[default]
	Mesh,
	Curve,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Origin {
	GeometryToOrigin,
	#[default]
	OriginToGeometry,
	OriginToCursor,
	OriginToMassSurface,
	OriginToMassVolume,
	OriginToBottom,
	OriginToPoint,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Middle {
	#[default]
	Median,
	Bounds,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Side {
	Min,
	#[default]
	Center,
	Max,
	Origin,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Beside {
	#[default]
	Active,
	Cursor,
	World,
	Selection,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Remesh {
	#[default]
	Voxel,
	Smooth,
	Sharp,
	Blocks,
}
#[derive(ReflectEnum, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Cut {
	#[default]
	Difference,
	Union,
	Intersect,
}
impl Cut {
	pub(crate) fn op(self) -> boolean::Op {
		match self {
			Cut::Difference => boolean::Op::Difference,
			Cut::Union => boolean::Op::Union,
			Cut::Intersect => boolean::Op::Intersect,
		}
	}
}

params! {
	struct AddMesh {
		/// plane, cube, circle, uv_sphere, ico_sphere, cylinder, cone, torus, grid, rounded_cube, capsule, tube, gear, star, text or point
		kind: Shape,
		/// Name of the object
		name: String,
		/// Edge length of plane, grid, cube and rounded_cube, size of text
		size: Option<f32>,
		/// Length along x, y and z the finished shape is stretched to
		dimensions: Option<[f32; 3]>,
		/// Radius of everything round; outer radius of torus rings, tubes, gears and stars
		radius: Option<f32>,
		/// Second radius: top of a cone, thickness of a torus ring, hole of tube and gear, inner corners of a star, rounding of rounded_cube
		radius2: Option<f32>,
		/// Height of cylinder, cone, capsule (between the half spheres), tube, gear, star and text
		depth: Option<f32>,
		/// Steps around, faces along x for a grid, teeth of a gear, points of a star, steps of the rounding of rounded_cube
		segments: Option<u32>,
		/// Rings of uv_sphere and capsule, steps around the ring of a torus, faces along y for a grid
		rings: Option<u32>,
		/// Subdivisions of ico_sphere
		subdivisions: u32 = 2,
		/// Ends of cylinder, cone and circle: none, ngon or fan (triangles round a middle point)
		caps: Option<Caps>,
		/// Height of gear teeth
		tooth: Option<f32>,
		/// Slope of the flanks of gear teeth in degrees
		angle: f32 = 20.0,
		/// Turn from bottom to top of a gear in degrees
		twist: f32,
		/// Words for `text`
		text: String = "Text".into(),
		/// flat, smooth, or auto: smooth but for sharp edges
		shade: Shade,
		/// Default: the 3D cursor
		location: Option<[f32; 3]>,
		/// Euler angles in degrees
		rotation: [f32; 3],
	}
	struct Convert {
		/// Object names. Empty: the selected objects.
		objects: Vec<String>,
		/// mesh, or curve: the edges of a mesh (its borders when it has faces) as lines
		target: Into,
		/// Work on copies
		keep_original: bool,
	}
	struct Apply {
		/// Object; empty = the active one
		object: String,
		/// Name of the modifier; empty = all of them
		name: String,
		/// Keep the shape of the mesh and store the result as a shape key
		as_shape_key: bool,
		/// Keep the modifier in the stack
		keep_modifier: bool,
	}
	struct CopyTo {
		/// Object the modifiers come from; empty = the active one
		object: String,
		/// Name of the modifier; empty = all of them
		name: String,
		/// Objects that get them. Empty: the other selected objects.
		to: Vec<String>,
	}
	struct Which {
		/// Object names. Empty: the selected objects.
		objects: Vec<String>,
	}
	struct AutoSmooth {
		/// Object names. Empty: the selected objects.
		objects: Vec<String>,
		/// Edges steeper than this many degrees stay sharp
		angle: f32 = 30.0,
		/// Leave edges sharp that are marked already
		keep_sharp_edges: bool = true,
	}
	struct SetOrigin {
		/// Object names. Empty: the selected objects.
		objects: Vec<String>,
		/// geometry_to_origin, origin_to_geometry, origin_to_cursor, origin_to_mass_surface, origin_to_mass_volume, origin_to_bottom (middle of the underside) or origin_to_point
		r#type: Origin,
		/// Middle of the geometry: median of the points or middle of the bounds
		center: Middle,
		/// World position for origin_to_point
		point: [f32; 3],
	}
	struct Join {
		/// Object names, joined into the active object. Empty: the selected objects.
		objects: Vec<String>,
		/// Run the modifiers of the others first
		apply_modifiers: bool,
		/// Merge vertices closer than this, 0 = none
		merge: f32,
	}
	struct Boolean {
		/// Objects that cut or are added. Empty: the selected ones but the active one.
		objects: Vec<String>,
		/// The object that is changed; empty = the active one
		target: String,
		/// difference, union or intersect
		operation: Cut,
		/// Slower and safer: exact arithmetic
		exact: bool,
		/// Clean up meshes that cut themselves first
		self_intersection: bool,
		/// Keep the other objects
		keep: bool,
		/// Add a boolean modifier instead of changing the mesh
		modifier: bool,
	}
	struct RemeshArgs {
		/// Object names. Empty: the selected objects.
		objects: Vec<String>,
		/// voxel (even quads), smooth, sharp (keeps edges and corners) or blocks
		mode: Remesh,
		/// Edge length of the new faces; default: 1/64 of the longest side
		voxel_size: Option<f32>,
		/// Larger triangles where the surface is flat, 0 to 1
		adaptivity: f32,
		/// Leave out separate pieces smaller than this share of the largest one
		smallest: f32,
		smooth_shading: bool,
	}
	struct Decimate {
		/// Object names. Empty: the selected objects.
		objects: Vec<String>,
		/// Share of the triangles that stay
		ratio: f32 = 0.5,
		/// How much the borders of UV islands resist
		uv_weight: f32 = 1.0,
		/// Keep open borders in place
		lock_border: bool,
	}
	struct Separate {
		/// Object names. Empty: the selected objects.
		objects: Vec<String>,
		/// loose or material
		by: edit::extrude::SeparateBy = edit::extrude::SeparateBy::Loose,
	}
	struct Align {
		/// Object names. Empty: the selected objects.
		objects: Vec<String>,
		/// Axes to work on: any of x, y and z
		axis: String = "x".into(),
		/// Part of each object that is moved into line: min, center, max or origin
		side: Side,
		/// Line up with the active object, the cursor, the world origin or the bounds of the selection
		relative_to: Beside,
		/// Part of the other thing to meet; default: the same as `side`
		to: Option<Side>,
	}
	struct Distribute {
		/// Object names. Empty: the selected objects.
		objects: Vec<String>,
		/// x, y or z
		axis: String = "x".into(),
		/// Gap between the bounds; empty = spread evenly between the first and the last
		gap: Option<f32>,
	}
	struct AddLattice {
		name: String,
		/// Points along x, y and z
		points: [i32; 3] = [2, 2, 2],
		/// Objects to surround: the lattice gets their size and they get a lattice modifier. Empty: the selected objects, when `fit` is on.
		objects: Vec<String>,
		/// Surround the objects
		fit: bool = true,
		/// linear, cardinal, catmull_rom or bspline
		interpolation: String = "bspline".into(),
		/// Default: the 3D cursor, when nothing is surrounded
		location: Option<[f32; 3]>,
	}
	struct AddMetaball {
		name: String,
		/// ball, capsule (a line along x), plane (a rectangle in x and y), ellipsoid or cube
		kind: String = "ball".into(),
		/// How far it is felt. The surface lies inside: a single ball is about 0.57 of it with the usual stiffness.
		radius: f32 = 2.0,
		/// Strength in the middle
		stiffness: f32 = 2.0,
		/// Take away from the others instead
		negative: bool,
		/// Half length of the capsule, half sides of the plane and the cube, stretch of the ellipsoid
		size: [f32; 3] = [1.0; 3],
		/// Default: the 3D cursor
		location: Option<[f32; 3]>,
		/// Degrees
		rotation: [f32; 3],
		/// Size of the faces in the viewport; half of it in renders
		resolution: f32 = 0.2,
	}
	struct LatticeMove {
		/// Lattice object; empty = the active one
		object: String,
		/// Points as [u, v, w] numbers; empty = all
		points: Vec<[usize; 3]>,
		/// Whole layers: an axis (x, y or z) ...
		axis: String,
		/// ... and their numbers along it
		layers: Vec<usize>,
		/// Move by, in the space of the lattice
		translate: [f32; 3],
		/// Scale about the middle of the points
		scale: [f32; 3] = [1.0; 3],
		/// Turn about the middle of the points, in degrees
		rotate: [f32; 3],
		/// Put all points back first
		reset: bool,
	}
	struct Hook {
		/// Object that pulls; empty = a new empty at the middle of the selection
		object: String,
		/// Name of the modifier
		name: String = "Hook".into(),
		/// Reach, 0 = the selected vertices all alike
		falloff_radius: f32,
	}
	struct Measure {
		/// Object names. Empty: the selected objects.
		objects: Vec<String>,
		/// After the modifiers
		evaluated: bool = true,
	}
}

fn say<'a>(given: &'a str, or: &'a str) -> &'a str {
	if given.is_empty() { or } else { given }
}

fn build(s: &Session, a: &AddMesh) -> Result<Mesh> {
	let pos = |v: Option<f32>, d: f32| v.unwrap_or(d).max(0.0);
	let r = pos(a.radius, 1.0);
	let size = pos(a.size, 2.0);
	let n = |d: u32| a.segments.unwrap_or(d).min(1 << 16);
	let k = |d: u32| a.rings.unwrap_or(d).min(1 << 16);
	let deep = |d: f32| a.depth.unwrap_or(d);
	let caps = a.caps.unwrap_or(if a.kind == Shape::Circle { Caps::None } else { Caps::Ngon });
	let fan = |m: Mesh, c: u32| if caps == Caps::Fan { prim::fan_caps(&m, c.max(3) as usize) } else { m };
	let mut m = match a.kind {
		Shape::Plane => prim::grid(size, 1, 1),
		Shape::Grid => prim::grid(size, n(10), k(a.segments.unwrap_or(10))),
		Shape::Cube => prim::cube(size),
		Shape::RoundedCube => prim::rounded_box(a.dimensions.map_or(Vec3::splat(size), v3), a.radius2.unwrap_or(size * 0.1), n(3).min(256)),
		Shape::Circle => fan(prim::circle(r, n(32), caps != Caps::None), n(32)),
		Shape::UvSphere => prim::uv_sphere(r, n(32), k(16)),
		Shape::IcoSphere => prim::ico_sphere(r, a.subdivisions.min(9)),
		Shape::Cylinder => fan(prim::cone(r, r, deep(2.0), n(32), caps != Caps::None), n(32)),
		Shape::Cone => fan(prim::cone(r, pos(a.radius2, 0.0), deep(2.0), n(32), caps != Caps::None), n(32)),
		Shape::Torus => prim::torus(r, pos(a.radius2, 0.25), n(48), k(12)),
		Shape::Capsule => prim::capsule(r, pos(a.depth, 1.0), n(32), k(16)),
		Shape::Tube => prim::tube(r, pos(a.radius2, r * 0.75).min(r * 0.999), deep(2.0), n(32)),
		Shape::Gear => prim::gear(n(16), r, pos(a.tooth, r * 0.2), pos(a.radius2, r * 0.3).min(r * 0.8), deep(0.4), a.angle.to_radians(), a.twist.to_radians()),
		Shape::Star => prim::star(n(5), r, pos(a.radius2, r * 0.5), deep(0.4)),
		Shape::Point => Mesh { name: "Point".into(), positions: vec![Vec3::ZERO].into(), face_offsets: vec![0].into(), ..Default::default() },
		Shape::Text => {
			let c = Curve { flat: true, fill: r3d_core::FillMode::Both, extrude: deep(0.2) * 0.5, text: TextSettings { enabled: true, body: a.text.clone(), size: pos(a.size, 1.0), ..Default::default() }, ..Default::default() };
			let m = curve::solid::mesh(&s.doc, &curve::ready(&s.doc, &c));
			Mesh { name: "Text".into(), ..flat::weld_near(&m, 1e-6) }
		}
	};
	if let Some(d) = a.dimensions
		&& let Some((lo, hi)) = m.bounds()
	{
		let (d, old) = (v3(d), hi - lo);
		let k = Vec3::from_array([0, 1, 2].map(|i| if old[i] > 1e-9 { d[i] / old[i] } else { 1.0 }));
		m.positions.make_mut().iter_mut().for_each(|p| *p *= k);
	}
	match a.shade {
		Shade::Flat => prim::shade(&mut m, false),
		Shade::Smooth => prim::shade(&mut m, true),
		Shade::Auto => normals::smooth_by_angle(&mut m, 30f32.to_radians(), false),
	}
	if m.faces() == 0 {
		m.attrs.clear();
	}
	Ok(m)
}
fn add_mesh(s: &mut Session, a: AddMesh) -> Result<Json> {
	let m = build(s, &a)?;
	let mut o = Object::new(say(&a.name, &m.name), None);
	o.location = a.location.map_or(s.doc.active_scene().cursor.location, v3);
	o.rotation_euler = v3(a.rotation).map(f32::to_radians);
	if s.mode == Mode::Edit
		&& let Ok((me, id)) = s.active_mesh()
	{
		// into the mesh being edited, and only the new part is selected
		let t = r3d_core::invertible(s.doc.world_matrix(me)).inverse() * o.basis();
		let old = s.doc.meshes.get(id).unwrap();
		let mut stay = old.clone();
		let (nv, ne, nf) = (stay.verts(), stay.edges.len(), stay.faces());
		stay.attrs.retain(|n, _| !n.starts_with(".select"));
		let mut add = m;
		add.materials = stay.materials.clone();
		// the name of the UV map in use decides where the coordinates go
		let to = stay.uv_names().into_iter().find(|n| *n == stay.active_uv).or(stay.uv_names().into_iter().next());
		if let Some(to) = to.filter(|t| t != attr::UV)
			&& let Some(u) = add.attrs.remove(attr::UV)
		{
			add.attrs.insert(to, u);
		}
		let mut m = flat::join(&[(&stay, Mat4::IDENTITY), (&add, t)]);
		for (n, d, from, len) in [(attr::SEL_VERT, Domain::Vertex, nv, m.verts()), (attr::SEL_EDGE, Domain::Edge, ne, m.edges.len()), (attr::SEL_FACE, Domain::Face, nf, m.faces())] {
			m.set_attr(n, d, AttrData::Bool((0..len).map(|i| (i >= from) as u8).collect()));
		}
		let r = json!({ "name": s.doc.objects.get(me).unwrap().name, "vertices": m.verts(), "faces": m.faces(), "added": [m.verts() - nv, m.edges.len() - ne, m.faces() - nf] });
		*s.doc.meshes.get_mut(id).unwrap() = m;
		return Ok(r);
	}
	let (v, f) = (m.verts(), m.faces());
	let mut m = m;
	m.name = o.name.clone();
	o.data = Some(s.doc.add(m).into());
	let mut r = add_object(s, o)?;
	(r["vertices"], r["faces"]) = (json!(v), json!(f));
	Ok(r)
}

/// Give an object this mesh. Others that share the old one keep it.
pub(crate) fn put_mesh(s: &mut Session, o: Id<Object>, mut m: Mesh) {
	let ob = s.doc.objects.get(o).unwrap();
	let old = ob.data;
	let users = s.doc.objects.iter().filter(|x| old.is_some() && x.1.data == old).count();
	if let Some(id) = ob.data_id::<Mesh>()
		&& users == 1
	{
		let to = s.doc.meshes.get_mut(id).unwrap();
		m.name = to.name.clone();
		*to = m;
		return;
	}
	if m.name.is_empty() {
		m.name = ob.name.clone();
	}
	let id = s.doc.add(m);
	s.doc.objects.get_mut(o).unwrap().data = Some(id.into());
	if users == 1
		&& let Some(r) = old
	{
		s.doc.remove_ref(r);
	}
}
pub(crate) fn own_mesh(s: &mut Session, o: Id<Object>) -> Result<Id<Mesh>> {
	let ob = s.doc.objects.get(o).unwrap();
	let id = ob.data_id::<Mesh>().ok_or_else(|| anyhow!("{} is not a mesh; use object.convert first", ob.name))?;
	Ok(id)
}
pub(crate) fn names(s: &Session, l: &[Id<Object>]) -> Vec<String> {
	l.iter().filter_map(|o| s.doc.objects.get(*o)).map(|o| o.name.clone()).collect()
}
/// What an object looks like as a mesh; curves without thickness become edges.
pub(crate) fn as_mesh(s: &Session, o: Id<Object>) -> Result<Mesh> {
	let ob = s.doc.objects.get(o).unwrap();
	if ob.data_id::<Mesh>().is_some() {
		return mods::applied(&s.doc, o, None, usize::MAX);
	}
	let g = mods::evaluate(&s.doc, o, usize::MAX)?;
	let mut m = match (g.mesh, g.curves) {
		(Some(m), _) => m,
		(_, Some(c)) => curve::solid::wire(&c),
		_ => bail!("{} has no shape that could become a mesh", ob.name),
	};
	m.name = ob.name.clone();
	Ok(m)
}
fn convert(s: &mut Session, a: Convert) -> Result<Json> {
	let mut l = s.targets(&a.objects)?;
	if a.keep_original {
		l = r3d_core::commands::duplicate(&mut s.doc, &l, false).into_iter().map(|x| x.1).collect();
	}
	let mut done = Vec::new();
	for &o in &l {
		let ob = s.doc.objects.get(o).unwrap();
		if ob.data_id::<Mesh>().is_none() && ob.data_id::<Curve>().is_none() {
			continue;
		}
		match a.target {
			Into::Mesh => {
				let m = as_mesh(s, o)?;
				put_mesh(s, o, m);
			}
			Into::Curve => {
				let c = if ob.data_id::<Curve>().is_some() {
					let mut c = curve::of_object(&s.doc, o).unwrap();
					c.text = TextSettings::default();
					c
				} else {
					curve::solid::from_mesh(&as_mesh(s, o)?)
				};
				if c.splines.is_empty() {
					bail!("{} has no open edges or lines", s.doc.objects.get(o).unwrap().name);
				}
				let id = s.doc.add(c);
				s.doc.objects.get_mut(o).unwrap().data = Some(id.into());
			}
		}
		s.doc.objects.get_mut(o).unwrap().modifiers.clear();
		done.push(o);
	}
	if done.is_empty() {
		bail!("only meshes, curves and text can be converted");
	}
	s.doc.select_only(&done);
	s.mode = Mode::Object;
	Ok(json!({ "objects": names(s, &done) }))
}

fn apply(s: &mut Session, a: Apply) -> Result<Json> {
	let o = if a.object.is_empty() { s.active()? } else { s.object(&a.object)? };
	let ob = s.doc.objects.get(o).unwrap().clone();
	if ob.modifiers.is_empty() {
		bail!("{} has no modifiers", ob.name);
	}
	own_mesh(s, o)?;
	let only = if a.name.is_empty() { None } else { Some(ob.modifiers.iter().position(|m| m.name == a.name).ok_or_else(|| anyhow!("no modifier '{}'", a.name))?) };
	// what a simulation shows depends on the frames before; only the ocean can be worked out here
	if let Some(m) = ob.modifiers.iter().enumerate().filter(|m| only.is_none_or(|o| o == m.0)).map(|m| m.1).find(|m| m.kind != "ocean" && r3d_core::defs::def(r3d_core::defs::DefKind::Modifier, &m.kind).is_some_and(|d| d.category == "physics")) {
		bail!("{} is a simulation: sim.to_mesh makes a mesh of one frame, sim.apply starts from the present state, sim.to_shape_keys keeps the motion", m.name);
	}
	let m = mods::applied(&s.doc, o, only, usize::MAX)?;
	if a.as_shape_key {
		let id = ob.data_id::<Mesh>().unwrap();
		let to = s.doc.meshes.get_mut(id).unwrap();
		if to.verts() != m.verts() {
			bail!("the modifier changes the number of vertices ({} to {})", to.verts(), m.verts());
		}
		if to.shape_keys.is_empty() {
			to.shape_keys.push(r3d_core::ShapeKey { name: "Basis".into(), positions: to.positions.clone(), ..Default::default() });
		}
		let name = if a.name.is_empty() { "Modifiers" } else { &a.name };
		let name = (0..).map(|i| if i == 0 { name.to_string() } else { format!("{name}.{i:03}") }).find(|n| !to.shape_keys.iter().any(|k| k.name == *n)).unwrap();
		to.shape_keys.push(r3d_core::ShapeKey { name, positions: m.positions, ..Default::default() });
	} else {
		put_mesh(s, o, m);
	}
	let list = &mut s.doc.objects.get_mut(o).unwrap().modifiers;
	let done: Vec<String> = match only {
		Some(i) => vec![if a.keep_modifier { list[i].name.clone() } else { list.remove(i).name }],
		None => {
			let n = list.iter().map(|m| m.name.clone()).collect();
			if !a.keep_modifier {
				list.clear();
			}
			n
		}
	};
	let m = s.doc.meshes.get(s.doc.objects.get(o).unwrap().data_id::<Mesh>().unwrap()).unwrap();
	Ok(json!({ "applied": done, "vertices": m.verts(), "faces": m.faces() }))
}

fn each_mesh(s: &mut Session, names: &[String], mut f: impl FnMut(&mut Mesh)) -> Result<Json> {
	let mut seen = Vec::new();
	for o in s.targets(names)? {
		let ob = s.doc.objects.get(o).unwrap();
		if let Some(id) = ob.data_id::<Mesh>()
			&& !seen.contains(&id)
		{
			seen.push(id);
			f(s.doc.meshes.get_mut(id).unwrap());
		}
	}
	if seen.is_empty() { Err(anyhow!("no mesh is selected")) } else { Ok(json!({ "meshes": seen.len() })) }
}
fn shade(s: &mut Session, names: &[String], smooth: bool) -> Result<Json> {
	let mut n = 0;
	for o in s.targets(names)? {
		if let Some(c) = s.doc.objects.get(o).unwrap().data_id::<Curve>().and_then(|i| s.doc.curves.get_mut(i)) {
			c.splines.iter_mut().for_each(|s| s.smooth = smooth);
			n += 1;
		}
	}
	let r = each_mesh(s, names, |m| {
		m.attrs.remove(attr::NORMAL);
		if smooth {
			m.attrs.remove(attr::SHARP_FACE);
		} else {
			prim::shade(m, false);
		}
	});
	if n > 0 { Ok(json!({ "curves": n })) } else { r }
}

/// Place of the middle in object space.
fn middle(s: &Session, o: Id<Object>, a: &SetOrigin) -> Result<Vec3> {
	let w = s.doc.world_matrix(o);
	let inv = r3d_core::invertible(w).inverse();
	match a.r#type {
		Origin::OriginToCursor => return Ok(inv.transform_point3(s.doc.active_scene().cursor.location)),
		Origin::OriginToPoint => return Ok(inv.transform_point3(v3(a.point))),
		_ => {}
	}
	let ob = s.doc.objects.get(o).unwrap();
	let m = mods::base(&s.doc, ob)?;
	let points: Vec<Vec3> = match (&m.mesh, &m.curves) {
		(Some(m), _) => m.positions.to_vec(),
		(_, Some(c)) => c.splines.iter().flat_map(|s| s.points.iter().map(|p| p.co)).collect(),
		_ => Vec::new(),
	};
	if points.is_empty() {
		bail!("{} is empty", ob.name);
	}
	let (lo, hi) = points.iter().fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(*p), b.max(*p)));
	let tris = m.mesh.as_ref().map(|m| crate::voxel::vert_tris(m).0).unwrap_or_default();
	Ok(match a.r#type {
		Origin::OriginToMassSurface if !tris.is_empty() => {
			let (s, w) = tris.iter().fold((Vec3::ZERO, 0.0), |(s, w), t| {
				let q = t.map(|v| points[v as usize] - lo);
				let a = (q[1] - q[0]).cross(q[2] - q[0]).length();
				(s + (q[0] + q[1] + q[2]) / 3.0 * a, w + a)
			});
			if w > 0.0 { lo + s / w } else { (lo + hi) * 0.5 }
		}
		Origin::OriginToMassVolume if !tris.is_empty() => {
			let (s, w) = tris.iter().fold((glam::DVec3::ZERO, 0.0), |(s, w), t| {
				let q = t.map(|v| (points[v as usize] - lo).as_dvec3());
				let v = q[0].dot(q[1].cross(q[2]));
				(s + (q[0] + q[1] + q[2]) / 4.0 * v, w + v)
			});
			if w.abs() > 1e-12 { lo + (s / w).as_vec3() } else { (lo + hi) * 0.5 }
		}
		Origin::OriginToBottom => Vec3::new((lo.x + hi.x) * 0.5, (lo.y + hi.y) * 0.5, lo.z),
		_ if a.center == Middle::Bounds => (lo + hi) * 0.5,
		_ => points.iter().fold(glam::DVec3::ZERO, |s, p| s + p.as_dvec3()).as_vec3() / points.len() as f32,
	})
}
fn set_origin(s: &mut Session, a: SetOrigin) -> Result<Json> {
	let l = s.targets(&a.objects)?;
	for &o in &l {
		let c = middle(s, o, &a)?;
		let w = s.doc.world_matrix(o);
		if a.r#type == Origin::GeometryToOrigin {
			bake_matrix(&mut s.doc, o, Mat4::from_translation(-c))?;
			continue;
		}
		// everything stays where it is, children too
		let kids: Vec<(Id<Object>, Mat4)> = s.doc.objects.iter().filter(|x| x.1.parent == o).map(|x| x.0).collect::<Vec<_>>().into_iter().map(|k| (k, s.doc.world_matrix(k))).collect();
		bake_matrix(&mut s.doc, o, Mat4::from_translation(-c))?;
		set_world(&mut s.doc, o, w * Mat4::from_translation(c));
		kids.into_iter().for_each(|(k, w)| set_world(&mut s.doc, k, w));
	}
	Ok(json!({ "objects": names(s, &l) }))
}

/// The active object and the others that are named or selected.
fn main_and_rest(s: &Session, names: &[String], main: &str) -> Result<(Id<Object>, Vec<Id<Object>>)> {
	let a = if main.is_empty() { s.active()? } else { s.object(main)? };
	let l: Vec<_> = if names.is_empty() { s.doc.selected() } else { names.iter().map(|n| s.object(n)).collect::<Result<_>>()? };
	Ok((a, l.into_iter().filter(|o| *o != a).collect()))
}
fn join(s: &mut Session, a: Join) -> Result<Json> {
	let (me, rest) = main_and_rest(s, &a.objects, "")?;
	let inv = r3d_core::invertible(s.doc.world_matrix(me)).inverse();
	let ob = s.doc.objects.get(me).unwrap().clone();
	let mut used = Vec::new();
	if let Some(id) = ob.data_id::<Curve>() {
		let mut c = s.doc.curves.get(id).unwrap().clone();
		for &o in &rest {
			let Some(b) = curve::of_object(&s.doc, o) else { continue };
			let t = inv * s.doc.world_matrix(o);
			let k = c.materials.len() as i32;
			c.materials.extend(&b.materials);
			for mut l in b.splines {
				l.points.iter_mut().for_each(|p| (p.co, p.left, p.right) = (t.transform_point3(p.co), t.transform_point3(p.left), t.transform_point3(p.right)));
				l.material += if b.materials.is_empty() { 0 } else { k };
				c.splines.push(l);
			}
			used.push(o);
		}
		if used.is_empty() {
			bail!("select other curves as well");
		}
		*s.doc.curves.get_mut(id).unwrap() = c;
	} else {
		own_mesh(s, me)?;
		let mut list = vec![(s.doc.meshes.get(ob.data_id::<Mesh>().unwrap()).unwrap().clone(), Mat4::IDENTITY)];
		for &o in &rest {
			let b = s.doc.objects.get(o).unwrap();
			let m = match b.data_id::<Mesh>() {
				Some(i) if !a.apply_modifiers => s.doc.meshes.get(i).cloned(),
				Some(_) => Some(as_mesh(s, o)?),
				None => as_mesh(s, o).ok(),
			};
			if let Some(m) = m {
				list.push((m, inv * s.doc.world_matrix(o)));
				used.push(o);
			}
		}
		if used.is_empty() {
			bail!("select other meshes as well; they are joined into the active one");
		}
		// one UV map in every mesh: coordinates belong together even when the names differ
		let to = list[0].0.active_uv.clone();
		let to = if list[0].0.vec2s(&to).is_some() { Some(to) } else { list[0].0.uv_names().into_iter().next() };
		if let Some(to) = to {
			for (m, _) in list.iter_mut().skip(1) {
				if m.vec2s(&to).is_none()
					&& let Some(n) = Some(m.active_uv.clone()).filter(|n| m.vec2s(n).is_some()).or(m.uv_names().into_iter().next())
					&& let Some(u) = m.attrs.remove(&n)
				{
					m.attrs.insert(to.clone(), u);
				}
			}
		}
		let mut m = flat::join(&list.iter().map(|x| (&x.0, x.1)).collect::<Vec<_>>());
		if a.merge > 0.0 {
			m = flat::weld_near(&m, a.merge);
		}
		put_mesh(s, me, m);
	}
	let gone = names(s, &used);
	used.iter().for_each(|o| s.doc.delete_object(*o));
	s.doc.select_only(&[me]);
	Ok(json!({ "name": s.doc.objects.get(me).unwrap().name, "joined": gone }))
}

fn cut(s: &mut Session, a: Boolean) -> Result<Json> {
	let (me, rest) = main_and_rest(s, &a.objects, &a.target)?;
	if rest.is_empty() {
		bail!("name the objects that cut, or select them together with the active object");
	}
	own_mesh(s, me)?;
	let who = names(s, &rest);
	let name = s.doc.objects.get(me).unwrap().name.clone();
	if a.modifier {
		let op = json!(a.operation);
		for o in &who {
			s.run("modifier.add", json!({ "object": name, "kind": "boolean", "name": o, "params": { "object": o, "operation": op, "solver": if a.exact { "exact" } else { "manifold" }, "use_self": a.self_intersection } }))?;
		}
		for &o in &rest {
			let o = s.doc.objects.get_mut(o).unwrap();
			(o.display_type, o.hide_render) = (r3d_core::DisplayType::Wire, true);
		}
		return Ok(json!({ "name": name, "modifiers": who }));
	}
	let m = mods::applied(&s.doc, me, None, usize::MAX)?;
	let inv = r3d_core::invertible(s.doc.world_matrix(me)).inverse();
	let mut others = Vec::new();
	for &o in &rest {
		let mut b = as_mesh(s, o)?;
		b.shape_keys.clear();
		crate::modifier::transform_mesh(&mut b, inv * s.doc.world_matrix(o));
		others.push(b);
	}
	let mut r = boolean::boolean(&m, &others, a.operation.op(), &boolean::Options { exact: a.exact, own: a.self_intersection, ..Default::default() })?;
	r.attrs.remove(boolean::CUT);
	let (v, f) = (r.verts(), r.faces());
	put_mesh(s, me, r);
	s.doc.objects.get_mut(me).unwrap().modifiers.clear();
	if !a.keep {
		rest.iter().for_each(|o| s.doc.delete_object(*o));
	}
	s.doc.select_only(&[me]);
	Ok(json!({ "name": name, "vertices": v, "faces": f }))
}

fn change_each(s: &mut Session, list: &[String], f: impl Fn(&Mesh) -> Result<Mesh>) -> Result<Json> {
	let mut out = Vec::new();
	for o in s.targets(list)? {
		if s.doc.objects.get(o).unwrap().data_id::<Mesh>().is_none() {
			continue;
		}
		let name = s.doc.objects.get(o).unwrap().name.clone();
		let m = mods::applied(&s.doc, o, None, 0)?;
		let was = m.faces();
		let m = f(&m).with_context(|| name.clone())?;
		out.push(json!({ "name": name, "faces": [was, m.faces()], "vertices": m.verts() }));
		put_mesh(s, o, m);
	}
	if out.is_empty() { Err(anyhow!("no mesh is selected")) } else { Ok(json!({ "objects": out })) }
}

/// World bounds after the modifiers.
fn bounds(s: &Session, o: Id<Object>) -> (Vec3, Vec3) {
	let w = s.doc.world_matrix(o);
	let p = w.w_axis.truncate();
	let g = mods::evaluate(&s.doc, o, usize::MAX).ok();
	let l: Vec<Vec3> = match g {
		Some(g) => match (g.mesh, g.curves) {
			(Some(m), _) => m.positions.to_vec(),
			(_, Some(c)) => curve::lines(&c, None).into_iter().flat_map(|l| l.p).collect(),
			_ => Vec::new(),
		},
		None => Vec::new(),
	};
	if l.is_empty() {
		return (p, p);
	}
	l.iter().map(|q| w.transform_point3(*q)).fold((Vec3::MAX, Vec3::MIN), |(a, b), p| (a.min(p), b.max(p)))
}
fn axes(t: &str) -> Result<Vec<usize>> {
	let l: Vec<usize> = t.to_lowercase().chars().filter(|c| !c.is_whitespace() && *c != ',').map(|c| match c { 'x' => Ok(0), 'y' => Ok(1), 'z' => Ok(2), c => Err(anyhow!("'{c}' is no axis; use x, y or z")) }).collect::<Result<_>>()?;
	if l.is_empty() { Err(anyhow!("name an axis: x, y or z")) } else { Ok(l) }
}
fn shift(s: &mut Session, o: Id<Object>, d: Vec3) {
	let w = s.doc.world_matrix(o);
	set_world(&mut s.doc, o, Mat4::from_translation(d) * w);
}
fn align(s: &mut Session, a: Align) -> Result<Json> {
	let l = s.targets(&a.objects)?;
	let ax = axes(&a.axis)?;
	let pick = |b: (Vec3, Vec3), o: Vec3, k: Side| match k {
		Side::Min => b.0,
		Side::Max => b.1,
		Side::Center => (b.0 + b.1) * 0.5,
		Side::Origin => o,
	};
	let place = |s: &Session, o: Id<Object>| s.doc.world_matrix(o).w_axis.truncate();
	let to = a.to.unwrap_or(a.side);
	let active = s.active().ok();
	let goal = match a.relative_to {
		Beside::Cursor => s.doc.active_scene().cursor.location,
		Beside::World => Vec3::ZERO,
		Beside::Active => {
			let o = active.ok_or_else(|| anyhow!("there is no active object to line up with"))?;
			pick(bounds(s, o), place(s, o), to)
		}
		Beside::Selection => {
			let b = l.iter().map(|o| bounds(s, *o)).fold((Vec3::MAX, Vec3::MIN), |a, b| (a.0.min(b.0), a.1.max(b.1)));
			pick(b, (b.0 + b.1) * 0.5, to)
		}
	};
	for &o in &l {
		if a.relative_to == Beside::Active && active == Some(o) {
			continue;
		}
		let d = goal - pick(bounds(s, o), place(s, o), a.side);
		let mut m = Vec3::ZERO;
		ax.iter().for_each(|&i| m[i] = d[i]);
		shift(s, o, m);
	}
	Ok(json!({ "objects": names(s, &l) }))
}
fn distribute(s: &mut Session, a: Distribute) -> Result<Json> {
	let l = s.targets(&a.objects)?;
	let ax = axes(&a.axis)?[0];
	if l.len() < 3 && a.gap.is_none() || l.len() < 2 {
		bail!("select at least {} objects", if a.gap.is_some() { "two" } else { "three" });
	}
	let mut b: Vec<_> = l.iter().map(|&o| (o, bounds(s, o))).collect();
	b.sort_by(|a, b| (a.1.0[ax] + a.1.1[ax]).total_cmp(&(b.1.0[ax] + b.1.1[ax])));
	let sizes: f32 = b.iter().map(|x| x.1.1[ax] - x.1.0[ax]).sum();
	let gap = a.gap.unwrap_or((b[b.len() - 1].1.1[ax] - b[0].1.0[ax] - sizes) / (b.len() - 1) as f32);
	let mut at = b[0].1.0[ax];
	for (o, (lo, hi)) in &b {
		shift(s, *o, Vec3::AXES[ax] * (at - lo[ax]));
		at += hi[ax] - lo[ax] + gap;
	}
	Ok(json!({ "objects": names(s, &b.iter().map(|x| x.0).collect::<Vec<_>>()), "gap": gap }))
}

fn add_lattice(s: &mut Session, a: AddLattice) -> Result<Json> {
	let l: Vec<Id<Object>> = if !a.fit { Vec::new() } else if a.objects.is_empty() { s.doc.selected() } else { s.targets(&a.objects)? };
	let l: Vec<Id<Object>> = l.into_iter().filter(|o| s.doc.objects.get(*o).unwrap().data_id::<Mesh>().is_some() || s.doc.objects.get(*o).unwrap().data_id::<Curve>().is_some()).collect();
	let d = a.points.map(|p| p.clamp(1, 64));
	let name = say(&a.name, "Lattice");
	let id = s.doc.add(Lattice { name: name.into(), points_u: d[0], points_v: d[1], points_w: d[2], interpolation: a.interpolation, ..Default::default() });
	let mut o = Object::new(name, Some(id.into()));
	o.location = a.location.map_or(s.doc.active_scene().cursor.location, v3);
	if !l.is_empty() {
		let b = l.iter().map(|o| bounds(s, *o)).fold((Vec3::MAX, Vec3::MIN), |a, b| (a.0.min(b.0), a.1.max(b.1)));
		o.location = (b.0 + b.1) * 0.5;
		// a little room, so that nothing lies exactly on the border
		o.scale = ((b.1 - b.0) * 1.001).max(Vec3::splat(1e-3));
	}
	let r = add_object(s, o)?;
	let name = r["name"].as_str().unwrap_or_default().to_string();
	for n in names(s, &l) {
		s.run("modifier.add", json!({ "object": n, "kind": "lattice", "params": { "object": name } }))?;
	}
	Ok(r)
}
fn add_metaball(s: &mut Session, a: AddMetaball) -> Result<Json> {
	let form = meta::FORMS.iter().position(|f| *f == a.kind).ok_or_else(|| anyhow!("no metaball of the kind {}; there are {}", a.kind, meta::FORMS.join(", ")))?;
	let mut o = Object::new(say(&a.name, "Metaball"), None);
	o.location = a.location.map_or(s.doc.active_scene().cursor.location, v3);
	o.rotation_euler = v3(a.rotation).map(f32::to_radians);
	let one = |at: Vec3, turn: glam::Quat| {
		let mut m = Mesh { positions: vec![at].into(), face_offsets: vec![0].into(), ..Default::default() };
		for (n, d) in [("radius", AttrData::F32(vec![a.radius].into())), ("stiffness", AttrData::F32(vec![a.stiffness].into())), ("negative", AttrData::Bool(vec![a.negative as u8].into())), ("form", AttrData::I32(vec![form as i32].into())), ("size", AttrData::Vec3(vec![v3(a.size)].into())), ("rotation", AttrData::Vec4(vec![meta::rotation(turn)].into()))] {
			m.set_attr(n, Domain::Vertex, d);
		}
		m
	};
	if s.mode == Mode::Edit
		&& let Ok((me, id)) = s.active_mesh()
		&& s.doc.objects.get(me).unwrap().modifiers.iter().any(|m| m.kind == "metaballs")
	{
		// one more ball in the mesh being edited
		let t = s.doc.world_matrix(me).inverse() * o.basis();
		let old = s.doc.meshes.get(id).unwrap();
		let mut m = flat::join(&[(old, Mat4::IDENTITY), (&one(t.w_axis.truncate(), glam::Quat::from_mat3(&r3d_core::decompose(t).1)), Mat4::IDENTITY)]);
		let n = m.verts();
		m.set_attr(attr::SEL_VERT, Domain::Vertex, AttrData::Bool((0..n).map(|i| (i + 1 == n) as u8).collect()));
		*s.doc.meshes.get_mut(id).unwrap() = m;
		return Ok(json!({ "name": s.doc.objects.get(me).unwrap().name, "balls": n }));
	}
	let mut m = one(Vec3::ZERO, glam::Quat::IDENTITY);
	m.name = o.name.clone();
	o.data = Some(s.doc.add(m).into());
	let r = add_object(s, o)?;
	// what the ball itself says counts, times these
	s.run("modifier.add", json!({ "object": r["name"], "kind": "metaballs", "params": { "resolution": a.resolution, "render_resolution": a.resolution * 0.5, "radius": 1.0 } }))?;
	Ok(r)
}
fn move_lattice(s: &mut Session, a: LatticeMove) -> Result<Json> {
	let o = if a.object.is_empty() { s.active()? } else { s.object(&a.object)? };
	let ob = s.doc.objects.get(o).unwrap();
	let id = ob.data_id::<Lattice>().ok_or_else(|| anyhow!("{} is not a lattice; add one with object.add_lattice", ob.name))?;
	let l = s.doc.lattices.get_mut(id).unwrap();
	let d = l.dims();
	let n = d[0] * d[1] * d[2];
	let rest: Vec<Vec3> = (0..n).map(|i| l.rest_point(i % d[0], i / d[0] % d[1], i / d[0] / d[1])).collect();
	let mut p = if a.reset || l.points.len() != n { rest } else { l.points.to_vec() };
	let mut on = vec![a.points.is_empty() && a.axis.is_empty(); n];
	for q in &a.points {
		if (0..3).any(|i| q[i] >= d[i]) {
			bail!("the lattice has {} x {} x {} points; {q:?} is none of them", d[0], d[1], d[2]);
		}
		on[q[0] + d[0] * (q[1] + d[1] * q[2])] = true;
	}
	if !a.axis.is_empty() {
		let x = axes(&a.axis)?[0];
		(0..n).filter(|i| a.layers.contains(&[i % d[0], i / d[0] % d[1], i / d[0] / d[1]][x])).for_each(|i| on[i] = true);
	}
	let l2: Vec<usize> = (0..n).filter(|&i| on[i]).collect();
	if l2.is_empty() {
		bail!("no points are named");
	}
	let mid = l2.iter().map(|&i| p[i]).sum::<Vec3>() / l2.len() as f32;
	let turn = r3d_core::euler_mat(v3(a.rotate).map(f32::to_radians), r3d_core::RotationMode::Xyz);
	l2.iter().for_each(|&i| p[i] = mid + v3(a.translate) + turn * ((p[i] - mid) * v3(a.scale)));
	l.points = p.into();
	Ok(json!({ "points": l2.len() }))
}

fn hook(s: &mut Session, a: Hook) -> Result<Json> {
	let (me, id) = s.active_mesh()?;
	let m = s.doc.meshes.get(id).unwrap();
	let on: Vec<bool> = m.bools(attr::SEL_VERT).map_or(vec![false; m.verts()], |b| b.iter().map(|x| *x != 0).collect());
	let l: Vec<Vec3> = m.positions.iter().zip(&on).filter(|x| *x.1).map(|x| *x.0).collect();
	if l.is_empty() {
		bail!("select the vertices to hook");
	}
	let mid = l.iter().sum::<Vec3>() / l.len() as f32;
	let w = s.doc.world_matrix(me);
	let o = if a.object.is_empty() {
		let mut e = Object::new(&a.name, None);
		e.location = w.transform_point3(mid);
		let e = s.doc.spawn(e, None);
		s.doc.objects.get_mut(e).unwrap().selected = false;
		e
	} else {
		s.object(&a.object)?
	};
	if o == me {
		bail!("an object cannot hook itself");
	}
	let m = s.doc.meshes.get_mut(id).unwrap();
	let g = (0..).map(|i| if i == 0 { a.name.clone() } else { format!("{}.{i:03}", a.name) }).find(|n| m.group(n).is_none()).unwrap();
	m.set_attr(&format!("{}{g}", attr::GROUP), Domain::Vertex, AttrData::F32(on.iter().map(|x| *x as u32 as f32).collect()));
	let inv = r3d_core::invertible(s.doc.world_matrix(o)).inverse() * w;
	let kind = r3d_core::defs::def(r3d_core::defs::DefKind::Modifier, "hook").ok_or_else(|| anyhow!("no hook modifier"))?;
	let mut p = r3d_core::PropMap::default();
	p.insert("object".into(), Value::Ref(o.into()));
	p.insert("vertex_group".into(), Value::Str(g.clone()));
	p.insert("center".into(), Value::Vec3(mid));
	p.insert("falloff_radius".into(), Value::Float(a.falloff_radius as f64));
	p.insert("matrix_inverse".into(), Value::List(inv.to_cols_array().iter().map(|v| Value::Float(*v as f64)).collect()));
	let list = &mut s.doc.objects.get_mut(me).unwrap().modifiers;
	let name = (0..).map(|i| if i == 0 { a.name.clone() } else { format!("{}.{i:03}", a.name) }).find(|n| !list.iter().any(|m| m.name == *n)).unwrap();
	// hooks come first: they pull on the vertices of the mesh itself
	let at = list.iter().position(|m| m.kind != "hook").unwrap_or(list.len());
	list.insert(at, Modifier { name: name.clone(), kind: kind.id.clone(), params: p, ..Default::default() });
	Ok(json!({ "modifier": name, "object": s.doc.objects.get(o).unwrap().name, "vertex_group": g, "vertices": l.len() }))
}

fn copy_modifiers(s: &mut Session, a: CopyTo) -> Result<Json> {
	let (me, rest) = main_and_rest(s, &a.to, &a.object)?;
	let list: Vec<Modifier> = s.doc.objects.get(me).unwrap().modifiers.iter().filter(|m| a.name.is_empty() || m.name == a.name).cloned().collect();
	if list.is_empty() {
		bail!("there is no such modifier to copy");
	}
	if rest.is_empty() {
		bail!("select the objects that shall get the modifiers, the source last");
	}
	for &o in &rest {
		let to = &mut s.doc.objects.get_mut(o).unwrap().modifiers;
		for m in &list {
			let name = (0..).map(|i| if i == 0 { m.name.clone() } else { format!("{}.{i:03}", m.name) }).find(|n| !to.iter().any(|m| m.name == *n)).unwrap();
			to.push(Modifier { name, ..m.clone() });
		}
	}
	Ok(json!({ "modifiers": list.len(), "objects": names(s, &rest) }))
}

fn measure(s: &mut Session, a: Measure) -> Result<Json> {
	let mut out = Vec::new();
	for o in s.targets(&a.objects)? {
		let m = if a.evaluated { as_mesh(s, o)? } else { mods::applied(&s.doc, o, None, 0)? };
		let mut j = edit::attrs::measure(&m, s.doc.world_matrix(o), false);
		j["name"] = json!(s.doc.objects.get(o).unwrap().name);
		out.push(j);
	}
	Ok(json!({ "objects": out }))
}

pub fn register(r: &mut Registry) {
	r.add::<AddMesh, _, _>("object.add_mesh", "Mesh", "Add a basic shape. In edit mode it goes into the mesh being edited.", add_mesh).menu("Add");
	r.add::<Convert, _, _>("object.convert", "Convert", "Turn curves, text and the result of modifiers into plain meshes, or meshes into curves.", convert).menu("Object");
	r.add::<Apply, _, _>("modifier.apply", "Apply Modifier", "Make the result of a modifier, or of all of them, part of the mesh.", apply).menu("Object/Modifiers");
	r.add::<CopyTo, _, _>("modifier.copy_to", "Copy Modifiers", "Give other objects the same modifiers.", copy_modifiers).menu("Object/Modifiers");
	r.add::<Which, _, _>("object.shade_smooth", "Shade Smooth", "Smooth shading over the whole object.", |s, a| shade(s, &a.objects, true)).menu("Object");
	r.add::<Which, _, _>("object.shade_flat", "Shade Flat", "Show every face flat.", |s, a| shade(s, &a.objects, false)).menu("Object");
	r.add::<AutoSmooth, _, _>("object.shade_auto", "Shade Auto Smooth", "Smooth shading, but sharp where faces meet at a steep angle.", |s, a| each_mesh(s, &a.objects, |m| normals::smooth_by_angle(m, a.angle.to_radians(), a.keep_sharp_edges))).menu("Object");
	r.add::<SetOrigin, _, _>("object.origin_set", "Set Origin", "Move the origin to the geometry, the cursor or elsewhere without moving the geometry, or the geometry to the origin.", set_origin).menu("Object");
	r.add::<Join, _, _>("object.join", "Join", "Put the selected meshes or curves into the active object.", join).keys(&["object:Ctrl+J"]).menu("Object");
	r.add::<Boolean, _, _>("object.boolean", "Boolean", "Cut, unite or intersect the active mesh with other objects.", cut).menu("Object");
	r.add::<RemeshArgs, _, _>("object.remesh", "Remesh", "Build the surface anew with faces of one size. Closes holes and joins what overlaps; UVs are lost.", |s, a| {
		let how = match a.mode {
			Remesh::Voxel => Place::Mean,
			Remesh::Smooth => Place::Mean,
			Remesh::Sharp => Place::Sharp(1.0),
			Remesh::Blocks => Place::Middle,
		};
		change_each(s, &a.objects, |m| {
			let size = m.bounds().map_or(1.0, |(a, b)| (b - a).max_element());
			let step = a.voxel_size.unwrap_or(size / 64.0);
			if step <= 0.0 || !step.is_finite() {
				bail!("the voxel size must be greater than 0");
			}
			let mut r = remesh::remesh(m, step, how, a.smallest)?;
			if a.adaptivity > 0.0 {
				r = remesh::adapt(&r, step, a.adaptivity);
			}
			prim::shade(&mut r, a.smooth_shading || a.mode == Remesh::Smooth);
			Ok(r)
		})
	})
	.menu("Object");
	r.add::<Decimate, _, _>("object.decimate", "Decimate", "Fewer triangles with as little change as possible.", |s, a| {
		change_each(s, &a.objects, |m| {
			if a.lock_border {
				let mut lock = vec![false; m.verts()];
				let mut n = vec![0u32; m.edges.len()];
				m.corner_edges.iter().for_each(|&e| n[e as usize] += 1);
				m.edges.iter().zip(&n).filter(|x| *x.1 == 1).for_each(|(e, _)| e.iter().for_each(|&v| lock[v as usize] = true));
				return Ok(decimate::collapse(m, a.ratio, Some(&lock), false, a.uv_weight));
			}
			Ok(decimate::collapse(m, a.ratio, None, false, a.uv_weight))
		})
	})
	.menu("Object");
	r.add::<Separate, _, _>("object.separate", "Separate", "Split meshes into objects by loose piece or by material.", |s, a| {
		if a.by == edit::extrude::SeparateBy::Selected {
			bail!("use mesh.separate in edit mode for the selected part");
		}
		let mut out = Vec::new();
		for o in s.targets(&a.objects)? {
			let Some(id) = s.doc.objects.get(o).unwrap().data_id::<Mesh>() else { continue };
			let Ok(l) = edit::extrude::separate(&s.doc.meshes.get(id).unwrap().clone(), a.by) else { continue };
			let mut l = l.into_iter();
			let first = l.next().unwrap();
			put_mesh(s, o, first);
			out.push(o);
			for m in l {
				out.push(edit::sibling(s, o, m));
			}
		}
		if out.is_empty() {
			bail!("every selected mesh is one piece already");
		}
		Ok(json!({ "objects": names(s, &out) }))
	})
	.menu("Object");
	r.add::<Align, _, _>("object.align", "Align", "Line objects up by their bounds. `side` min on axis z relative to the world puts them on the floor.", align).menu("Object");
	r.add::<Distribute, _, _>("object.distribute", "Distribute", "Put objects in a row with equal gaps.", distribute).menu("Object");
	r.add::<AddLattice, _, _>("object.add_lattice", "Lattice", "Add a lattice, by default round the selected objects and tied to them.", add_lattice).menu("Add");
	r.add::<AddMetaball, _, _>("object.add_metaball", "Metaball", "Add a metaball: soft shapes that melt together. In edit mode it goes into the metaballs being edited; every vertex is one ball, and its attributes radius, stiffness, negative, form, size and rotation can be changed.", add_metaball).menu("Add");
	r.add::<LatticeMove, _, _>("lattice.transform", "Move Lattice Points", "Move, turn and scale points of a lattice.", move_lattice).menu("Object/Modifiers");
	r.add::<Hook, _, _>("mesh.hook", "Hook", "Tie the selected vertices to an object, a new empty by default.", hook).poll(edit::in_edit_mode).keys(&["edit:Ctrl+H"]).menu("Mesh/Vertex");
	r.add::<Measure, _, _>("object.measure", "Measure", "Area, volume, edge lengths, bounds and counts of objects in world units.", measure).menu("Object").no_undo();
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::testing::*;
	fn empty() -> Session {
		let mut s = session(&prim::cube(2.0));
		s.mode = Mode::Object;
		s
	}
	fn world(s: &Session, name: &str) -> (Vec3, Vec3) {
		bounds(s, s.object(name).unwrap())
	}
	#[test]
	fn metaballs_melt() {
		let mut s = empty();
		let show = |s: &Session| {
			let ob = s.doc.objects.get(s.active().unwrap()).unwrap();
			let m = s.doc.meshes.get(ob.data_id().unwrap()).unwrap().clone();
			let p = ob.modifiers[0].params.iter().map(|(k, v)| (k.clone(), v.to_json())).collect();
			crate::mods::once(&s.doc, s.active().unwrap(), "metaballs", &p, m).unwrap()
		};
		run(&mut s, "object.add_metaball", json!({ "location": [1, 0, 0], "radius": 2 }));
		let r = 2.0 * (1.0 - 0.3f32.cbrt()).sqrt();
		let m = show(&s);
		assert!(m.positions.iter().all(|p| (p.length() - r).abs() < 0.02));
		s.mode = Mode::Edit;
		run(&mut s, "object.add_metaball", json!({ "kind": "cube", "location": [3, 0, 0], "size": [0.5, 0.5, 0.5], "radius": 1, "rotation": [0, 0, 45] }));
		let l = show(&s);
		assert!(closed(&l) && euler(&l) == 2 && volume(&l) > volume(&m) * 1.2);
		assert!(s.run("object.add_metaball", json!({ "kind": "star" })).is_err());
	}
	#[test]
	fn every_shape_can_be_added() {
		let mut s = empty();
		for k in Shape::NAMES.iter().map(|o| o.0) {
			for p in [json!({ "kind": k }), json!({ "kind": k, "segments": 7, "rings": 5, "shade": "auto", "caps": "fan", "dimensions": [1, 2, 3], "location": [1, 2, 3], "rotation": [10, 20, 30] })] {
				let r = run(&mut s, "object.add_mesh", p.clone());
				assert!(r["vertices"].as_u64().unwrap() > 0, "{p}");
				let m = mesh(&s);
				if !matches!(k, "plane" | "circle" | "grid" | "point") {
					assert!(closed(&m), "{p}");
					assert!(volume(&m) > 0.0, "{p}");
				}
			}
		}
		// in edit mode it lands in the mesh
		let mut s = session(&decorate(prim::cube(2.0), 1));
		let r = run(&mut s, "object.add_mesh", json!({ "kind": "torus", "location": [5, 0, 0] }));
		let m = mesh(&s);
		assert!(r["added"][0] == 48 * 12 && m.verts() == 8 + 48 * 12 && s.doc.meshes.iter().count() == 1);
		assert_eq!(m.bools(attr::SEL_VERT).unwrap().iter().filter(|x| **x != 0).count(), 48 * 12);
		assert!(m.bounds().unwrap().1.x > 6.0 && s.mode == Mode::Edit);
	}
	#[test]
	fn converting_and_applying() {
		let mut s = empty();
		s.run("modifier.add", json!({ "object": "Thing", "kind": "array", "params": { "count": 3 } })).unwrap();
		s.run("modifier.add", json!({ "object": "Thing", "kind": "subdivision", "params": { "levels": 1 } })).unwrap();
		let r = run(&mut s, "modifier.apply", json!({ "name": "Array" }));
		assert!(r["faces"] == 18 && s.doc.objects.get(s.active().unwrap()).unwrap().modifiers.len() == 1, "{r}");
		run(&mut s, "object.convert", json!({}));
		assert!(mesh(&s).faces() == 72 && s.doc.objects.get(s.active().unwrap()).unwrap().modifiers.is_empty());
		run(&mut s, "object.add_text", json!({ "text": "Ag", "extrude": 0.1 }));
		run(&mut s, "object.convert", json!({}));
		assert!(volume(&mesh(&s)) > 0.05);
		run(&mut s, "object.add_curve", json!({ "kind": "circle" }));
		run(&mut s, "object.convert", json!({ "keep_original": true }));
		assert!(mesh(&s).faces() == 0 && mesh(&s).edges.len() > 20);
		run(&mut s, "object.convert", json!({ "target": "curve" }));
		assert!(s.doc.objects.get(s.active().unwrap()).unwrap().data_id::<Curve>().is_some());
		// shape keys survive a modifier that keeps the vertices apart from one another
		let mut s = session(&decorate(prim::cube(2.0), 1));
		s.mode = Mode::Object;
		s.run("modifier.add", json!({ "object": "Thing", "kind": "subdivision", "params": {} })).unwrap();
		run(&mut s, "modifier.apply", json!({}));
		let m = mesh(&s);
		assert!(m.shape_keys.len() == 2 && (m.shape_keys[1].positions[0].z - m.shape_keys[0].positions[0].z - 1.0).abs() < 1e-5);
		s.run("modifier.add", json!({ "object": "Thing", "kind": "cast", "params": { "factor": 1.0 } })).unwrap();
		run(&mut s, "modifier.apply", json!({ "as_shape_key": true }));
		assert_eq!(mesh(&s).shape_keys.len(), 3);
	}
	#[test]
	fn origins_joins_and_cuts() {
		let mut s = empty();
		run(&mut s, "object.add_mesh", json!({ "name": "B", "location": [1, 0, 0], "size": 1.0 }));
		run(&mut s, "object.origin_set", json!({ "type": "origin_to_bottom" }));
		assert_eq!(world(&s, "B").0, Vec3::new(0.5, -0.5, -0.5));
		assert_eq!(s.doc.world_matrix(s.object("B").unwrap()).w_axis.truncate(), Vec3::new(1.0, 0.0, -0.5));
		run(&mut s, "object.origin_set", json!({ "type": "origin_to_mass_volume" }));
		assert!(s.doc.world_matrix(s.object("B").unwrap()).w_axis.truncate().distance(Vec3::X) < 1e-5);
		run(&mut s, "object.origin_set", json!({ "type": "origin_to_point", "point": [0, 0, 9] }));
		assert_eq!(world(&s, "B").0, Vec3::new(0.5, -0.5, -0.5));
		run(&mut s, "object.boolean", json!({ "target": "Thing", "objects": ["B"], "keep": true }));
		assert!((volume(&mesh(&s)) - 7.5).abs() < 1e-5 && closed(&mesh(&s)));
		run(&mut s, "object.boolean", json!({ "target": "Thing", "objects": ["B"], "modifier": true, "operation": "union" }));
		let o = s.active().unwrap();
		assert!((volume(&mods::evaluate(&s.doc, o, 9).unwrap().mesh.unwrap()) - 8.5).abs() < 1e-5);
		run(&mut s, "object.join", json!({ "objects": ["B"] }));
		assert!((volume(&mesh(&s)) - 8.5).abs() < 1e-5 && s.object("B").is_err());
		let r = run(&mut s, "object.separate", json!({}));
		assert_eq!(r["objects"].as_array().unwrap().len(), 2);
	}
	#[test]
	fn rows_lattices_and_hooks() {
		let mut s = empty();
		for (n, x) in [("A", 5.0), ("B", 9.0)] {
			run(&mut s, "object.add_mesh", json!({ "name": n, "location": [x, 3, 2], "size": 1.0 }));
		}
		run(&mut s, "object.distribute", json!({ "objects": ["Thing", "A", "B"], "gap": 0.5 }));
		assert!((world(&s, "A").0.x - 1.5).abs() < 1e-5 && (world(&s, "B").1.x - 4.0).abs() < 1e-5);
		run(&mut s, "object.align", json!({ "objects": ["Thing", "A", "B"], "axis": "z", "side": "min", "relative_to": "world" }));
		assert!(["Thing", "A", "B"].iter().all(|n| world(&s, n).0.z.abs() < 1e-6));
		let a = s.object("Thing").unwrap();
		s.doc.select_only(&[a]);
		run(&mut s, "object.add_lattice", json!({ "points": [2, 2, 3], "interpolation": "linear" }));
		run(&mut s, "lattice.transform", json!({ "axis": "z", "layers": [2], "translate": [0, 0, 1], "scale": [2, 1, 1] }));
		let (lo, hi) = world(&s, "Thing");
		assert!((hi.z - 4.0).abs() < 0.01 && (hi.x - 2.0).abs() < 0.01 && lo.z.abs() < 0.01, "{lo} {hi}");
		let mut s = session(&prim::grid(2.0, 2, 2));
		run(&mut s, "mesh.hook", json!({}));
		run(&mut s, "object.transform", json!({ "objects": ["Hook"], "translate": [0, 0, 2] }));
		assert!((world(&s, "Thing").0.z - 2.0).abs() < 1e-6);
		let mut s = empty();
		let r = run(&mut s, "object.remesh", json!({ "voxel_size": 0.1, "mode": "sharp" }));
		assert!((volume(&mesh(&s)) - 8.0).abs() < 0.05, "{r} {}", volume(&mesh(&s)));
		run(&mut s, "object.decimate", json!({ "ratio": 0.1 }));
		assert!((volume(&mesh(&s)) - 8.0).abs() < 0.05 && mesh(&s).faces() < 500);
		let r = run(&mut s, "object.measure", json!({}));
		assert!((r["objects"][0]["volume"].as_f64().unwrap() - 8.0).abs() < 0.05);
	}
}
