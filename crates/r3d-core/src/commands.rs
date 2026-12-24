//! Commands of the core: files, undo, properties, objects, collections, scenes, datablocks.
use crate::command::{NoParams, Registry};
use crate::*;
use anyhow::{Context, Result, anyhow, bail};
use glam::{Mat4, Vec3};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};
use std::path::PathBuf;

/// Which objects; empty = the selection.
#[derive(Deserialize, Serialize, JsonSchema, Default)]
#[serde(default)]
pub struct Targets {
	/// Object names. Empty: the selected objects.
	pub objects: Vec<String>,
}
#[derive(Deserialize, JsonSchema)]
struct PathArg {
	/// Property path, e.g. `objects/Cube/location`, `materials/Steel/nodes/Metal/inputs/Roughness`, `scene/render/samples`
	path: String,
}
#[derive(Deserialize, JsonSchema)]
struct SetArg {
	/// Property path; see prop.get
	path: String,
	/// New value: number, list, text, true/false, or the name of a datablock for references. null clears a reference.
	value: Json,
}
#[derive(Deserialize, JsonSchema)]
struct FileArg {
	/// File path
	path: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Recover {
	/// An automatic save; empty = the newest one.
	path: String,
	/// Only list what there is.
	list: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct OptFile {
	/// File path; empty = the present file
	path: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct NewFile {
	/// Nothing in it, instead of a cube, a camera and a light
	empty: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct AddEmpty {
	name: String,
	location: [f32; 3],
	/// Euler angles in degrees
	rotation: [f32; 3],
	/// plain_axes, arrows, circle, cube, sphere, cone, single_arrow
	shape: EmptyShape,
	size: Option<f32>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct AddLight {
	name: String,
	/// point, sun, spot, area, card
	kind: LightKind,
	location: [f32; 3],
	/// Euler angles in degrees
	rotation: [f32; 3],
	/// Aim at this point instead of using the rotation
	look_at: Option<[f32; 3]>,
	power: Option<f32>,
	color: Option<[f32; 3]>,
	/// Width and height of area and card, or one number for both
	size: Option<Size>,
}
#[derive(Deserialize, JsonSchema, Clone, Copy)]
#[serde(untagged)]
enum Size {
	Both(f32),
	Two([f32; 2]),
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct AddCamera {
	name: String,
	location: [f32; 3],
	/// Euler angles in degrees
	rotation: [f32; 3],
	look_at: Option<[f32; 3]>,
	/// Focal length in mm
	lens: Option<f32>,
	/// Make it the scene camera
	active: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Select {
	/// Object names or patterns with * and ?
	objects: Vec<String>,
	/// set, add, remove, toggle, invert, all, none
	action: String,
	/// Object types to pick: mesh, curve, light, camera, armature, empty, drawing ...
	kind: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct TransformArg {
	/// Object names. Empty: the selected objects.
	objects: Vec<String>,
	#[serde(flatten)]
	delta: Delta,
	/// median, individual, cursor, active, origin
	pivot: String,
	/// global, or local: every object along and about its own axes
	orientation: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Duplicate {
	objects: Vec<String>,
	/// Share the mesh or other data instead of copying it
	linked: bool,
	translate: [f32; 3],
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct ParentArg {
	/// Children. Empty: the selection without the active object.
	objects: Vec<String>,
	/// New parent; empty = the active object. "-" clears the parent.
	parent: String,
	/// Bone of the parent armature
	bone: String,
	/// Children stay where they are
	keep_transform: Option<bool>,
}
#[derive(Deserialize, JsonSchema)]
struct Rename {
	/// Datablock: `objects/Cube`, `materials/Steel`
	target: String,
	name: String,
}
#[derive(Deserialize, JsonSchema)]
struct Kind {
	/// objects, meshes, materials, images, actions, node_groups, ...
	kind: String,
}
#[derive(Deserialize, JsonSchema)]
struct Target {
	/// Datablock: `materials/Steel`
	target: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Vis {
	objects: Vec<String>,
	/// Hide in the viewport too (default true)
	viewport: Option<bool>,
	render: bool,
	/// Hide everything that is not selected
	unselected: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Apply {
	objects: Vec<String>,
	location: bool,
	rotation: bool,
	scale: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct CollArg {
	name: String,
	/// Parent collection; empty = the scene's
	parent: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct MoveTo {
	objects: Vec<String>,
	collection: String,
	/// Keep them in their other collections as well
	link: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct FrameArg {
	frame: f64,
	/// Add to the present frame instead
	relative: bool,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct AssignMat {
	objects: Vec<String>,
	/// Name of a material; it is created when missing
	material: String,
	slot: u32,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct ConstraintAdd {
	object: String,
	/// Put it on this bone
	bone: String,
	/// See defs.list with kind constraint
	kind: String,
	target: String,
	subtarget: String,
	/// Settings by name
	params: PropMapJson,
}
type PropMapJson = std::collections::BTreeMap<String, Json>;
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct ModifierAdd {
	object: String,
	/// See defs.list with kind modifier
	kind: String,
	name: String,
	/// Settings by name
	params: PropMapJson,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct StackItem {
	object: String,
	bone: String,
	/// Name in the stack
	name: String,
	/// move: new place in the stack
	index: Option<usize>,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct DefsArg {
	/// modifier, constraint, node, fmodifier, effect, strip, strip_modifier, physics, brush, shape
	kind: String,
	/// Only this one, in full detail
	id: String,
	/// Words to look for
	search: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Marker {
	name: String,
	frame: Option<f64>,
	camera: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct SceneNew {
	name: String,
	/// empty, link (same objects), copy (settings only)
	from: String,
}
#[derive(Deserialize, JsonSchema, Default)]
#[serde(default)]
struct Query {
	/// Object names or patterns with * and ?; empty = all
	objects: Vec<String>,
	kind: String,
	/// Only selected objects
	selected: bool,
	/// Add transforms, modifiers, materials and data details
	details: bool,
}

pub fn wild(pat: &str, s: &str) -> bool {
	fn go(p: &[u8], s: &[u8]) -> bool {
		match (p.first(), s.first()) {
			(None, None) => true,
			(Some(b'*'), _) => go(&p[1..], s) || (!s.is_empty() && go(p, &s[1..])),
			(Some(b'?'), Some(_)) => go(&p[1..], &s[1..]),
			(Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => go(&p[1..], &s[1..]),
			_ => false,
		}
	}
	go(pat.as_bytes(), s.as_bytes())
}

/// `mesh`, `light`, ... or `empty`.
pub fn kind_name(o: &Object) -> &'static str {
	match o.data {
		None => "empty",
		Some(r) => match r.kind {
			DataKind::Mesh => "mesh",
			DataKind::Curve => "curve",
			DataKind::Light => "light",
			DataKind::Camera => "camera",
			DataKind::Armature => "armature",
			DataKind::Lattice => "lattice",
			DataKind::Drawing => "drawing",
			DataKind::Volume => "volume",
			DataKind::Hair => "hair",
			DataKind::Image => "image",
			DataKind::Sound => "speaker",
			_ => "other",
		},
	}
}

/// Matrix that stands at `at` and looks down -Z towards `to`, Z up.
pub fn look_at(at: Vec3, to: Vec3) -> Mat4 {
	let z = (at - to).normalize_or(Vec3::Z);
	let x = if z.z.abs() > 0.99999 { Vec3::X } else { Vec3::Z.cross(z).normalize() };
	Mat4::from_cols(x.extend(0.0), z.cross(x).extend(0.0), z.extend(0.0), at.extend(1.0))
}

fn place(o: &mut Object, at: [f32; 3], rot: [f32; 3], look: Option<[f32; 3]>) {
	match look {
		Some(t) => o.set_basis(look_at(at.into(), t.into())),
		None => {
			o.location = at.into();
			o.rotation_euler = Vec3::from(rot) * std::f32::consts::PI / 180.0;
		}
	}
}
fn or<'a>(s: &'a str, d: &'a str) -> &'a str {
	if s.is_empty() { d } else { s }
}
fn def_kind(s: &str) -> Result<DefKind> {
	Ok(match s {
		"modifier" | "" => DefKind::Modifier,
		"constraint" => DefKind::Constraint,
		"node" => DefKind::Node,
		"fmodifier" => DefKind::FModifier,
		"effect" => DefKind::Effect,
		"strip" => DefKind::Strip,
		"strip_modifier" => DefKind::StripModifier,
		"physics" => DefKind::Physics,
		"brush" => DefKind::Brush,
		"shape" => DefKind::Shape,
		"shader" | "geometry" | "compositor" | "texture" => bail!("nodes are listed by node.catalog {{\"tree\": \"{s}\"}}"),
		_ => bail!("unknown definition kind '{s}'; there are modifier, constraint, node, fmodifier, effect, strip, strip_modifier, physics, brush, shape"),
	})
}
fn def_json(d: &Def, full: bool) -> Json {
	if !full {
		return json!({ "id": d.id, "label": d.label, "category": d.category, "desc": d.desc });
	}
	let info = |i: PropInfo, v: &Value| {
		let mut o = json!({ "name": i.name, "type": i.kind.name(), "default": v.to_json() });
		for (k, x) in [("min", i.min), ("max", i.max)] {
			if let Some(x) = x {
				o[k] = json!(x);
			}
		}
		if !i.desc.is_empty() {
			o["desc"] = json!(i.desc);
		}
		if !i.unit.is_empty() {
			o["unit"] = json!(i.unit);
		}
		o
	};
	let sock = |s: &SocketDef| {
		let mut o = info(s.info(), &s.default);
		o["type"] = json!(s.kind.name());
		o
	};
	json!({
		"id": d.id, "label": d.label, "category": d.category, "desc": d.desc, "trees": d.trees.iter().map(|t| t.as_str()).collect::<Vec<_>>(),
		"params": d.props.iter().map(|p| info(p.info(), &p.default)).collect::<Vec<_>>(),
		"inputs": d.inputs.iter().map(sock).collect::<Vec<_>>(), "outputs": d.outputs.iter().map(sock).collect::<Vec<_>>(),
	})
}
fn info_json(i: &PropInfo) -> Json {
	let mut o = json!({ "name": i.name, "type": i.kind.name() });
	if i.label != i.name {
		o["label"] = json!(i.label);
	}
	for (k, v) in [("min", i.min), ("max", i.max)] {
		if let Some(v) = v {
			o[k] = json!(v);
		}
	}
	for (k, v) in [("unit", &i.unit), ("desc", &i.desc)] {
		if !v.is_empty() {
			o[k] = json!(v);
		}
	}
	if i.readonly {
		o["readonly"] = json!(true);
	}
	o
}

/// Settings given as JSON, checked against the definition.
pub fn fill_params(doc: &Document, d: &Def, given: &PropMapJson) -> Result<PropMap> {
	let mut out = d.defaults();
	for (k, j) in given {
		let p = d.prop(k).ok_or_else(|| anyhow!("{} has no setting '{k}'; it has {}", d.id, d.props.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")))?;
		let mut v = Value::from_json(j);
		if let (Some(kind), Value::Str(s)) = (p.reference, &v) {
			let n = s.strip_prefix(&format!("{}/", kind.root())).unwrap_or(s);
			v = if n.is_empty() { Value::None } else { Value::Ref(doc.lookup(kind, n).ok_or_else(|| doc.missing(kind, n))?) };
		} else if !p.options.is_empty() {
			let s = v.as_str().ok_or_else(|| anyhow!("{k} is a choice"))?;
			if !p.options.iter().any(|o| o.0 == s) {
				bail!("{k}: '{s}' is not one of {}", p.options.iter().map(|o| o.0.as_str()).collect::<Vec<_>>().join(", "));
			}
		} else if p.reference.is_none() {
			v = v.cast_like(&p.default).ok_or_else(|| anyhow!("{k}: wrong kind of value"))?;
		}
		out.insert(k.clone(), v);
	}
	Ok(out)
}
fn unique<'a>(want: &str, taken: impl Iterator<Item = &'a str> + Clone) -> String {
	if !taken.clone().any(|t| t == want) {
		return want.into();
	}
	(1..).map(|i| format!("{want}.{i:03}")).find(|n| !taken.clone().any(|t| t == n)).unwrap()
}

fn summary(s: &Session, id: Id<Object>, details: bool) -> Json {
	let d = &s.doc;
	let o = d.objects.get(id).unwrap();
	let mut j = json!({ "name": o.name, "kind": kind_name(o), "location": Value::Vec3(d.world_matrix(id).w_axis.truncate()).to_json() });
	if o.selected {
		j["selected"] = json!(true);
	}
	if o.hide_viewport || o.hide_render {
		j["hidden"] = json!({ "viewport": o.hide_viewport, "render": o.hide_render });
	}
	if let Some(p) = d.objects.get(o.parent) {
		j["parent"] = json!(p.name);
	}
	if details {
		j["rotation_degrees"] = Value::Vec3(o.rotation_euler * 180.0 / std::f32::consts::PI).to_json();
		j["scale"] = Value::Vec3(o.scale).to_json();
		if let Some(r) = o.data {
			j["data"] = json!(d.path_of(r));
		}
		if let Some(m) = o.data_id::<Mesh>().and_then(|m| d.meshes.get(m)) {
			j["mesh"] = json!({ "vertices": m.verts(), "edges": m.edges.len(), "faces": m.faces(), "triangles": m.triangles(), "uv_maps": m.uv_names(), "vertex_groups": m.group_names(), "shape_keys": m.shape_keys.iter().map(|k| &k.name).collect::<Vec<_>>() });
			if let Some((a, b)) = m.bounds() {
				j["size"] = Value::Vec3((b - a) * o.scale.abs()).to_json();
			}
		}
		let mats: Vec<_> = (0..64).map_while(|i| d.material_in(o, i)).filter_map(|m| d.materials.get(m).map(|m| m.name.clone())).collect();
		if !mats.is_empty() {
			j["materials"] = json!(mats);
		}
		if !o.modifiers.is_empty() {
			j["modifiers"] = json!(o.modifiers.iter().map(|m| json!({ "name": m.name, "kind": m.kind })).collect::<Vec<_>>());
		}
		if !o.constraints.is_empty() {
			j["constraints"] = json!(o.constraints.iter().map(|m| json!({ "name": m.name, "kind": m.kind })).collect::<Vec<_>>());
		}
		if o.anim.action != Id::NONE {
			j["action"] = json!(d.actions.get(o.anim.action).map(|a| &a.name));
		}
	}
	j
}

fn pivot_point(s: &Session, list: &[Id<Object>], pivot: &str) -> Vec3 {
	let d = &s.doc;
	match pivot {
		"cursor" => d.active_scene().cursor.location,
		"active" => d.active().map(|a| d.world_matrix(a).w_axis.truncate()).unwrap_or_default(),
		"origin" => Vec3::ZERO,
		_ => list.iter().map(|o| d.world_matrix(*o).w_axis.truncate()).sum::<Vec3>() / list.len().max(1) as f32,
	}
}
/// Give an object a world matrix, whatever its parent is.
pub fn set_world(d: &mut Document, id: Id<Object>, w: Mat4) {
	let Some(o) = d.objects.get(id) else { return };
	let p = if o.parent == Id::NONE { Mat4::IDENTITY } else { d.world_matrix(o.parent) * o.parent_inverse };
	let b = p.inverse() * w;
	d.objects.get_mut(id).unwrap().set_basis(b);
}

fn stack<'a>(s: &'a mut Session, object: &str, bone: &str) -> Result<&'a mut Vec<Constraint>> {
	let o = s.object(object)?;
	let o = s.doc.objects.get_mut(o).unwrap();
	if bone.is_empty() { Ok(&mut o.constraints) } else { Ok(&mut o.pose.entry(bone.into()).or_default().constraints) }
}

#[derive(Deserialize, JsonSchema)]
struct FromData {
	/// Object name; created when it does not exist
	object: String,
	positions: Vec<[f32; 3]>,
	/// Vertex numbers of each face, counter-clockwise from outside
	#[serde(default)]
	faces: Vec<Vec<u32>>,
	/// Edges without a face
	#[serde(default)]
	edges: Vec<[u32; 2]>,
	/// {"UVMap": {"domain": "corner", "data": [[0, 0], ...]}}; domains: vertex, edge, face, corner
	#[serde(default)]
	attributes: std::collections::BTreeMap<String, Json>,
	/// Smooth shading (off: every face flat)
	#[serde(default)]
	smooth: bool,
	/// Place of a new object
	#[serde(default)]
	location: [f32; 3],
}
/// Turn JSON into an attribute.
pub fn attribute(v: &Json) -> Result<Attribute> {
	let domain: Domain = serde_json::from_value(v.get("domain").cloned().unwrap_or("vertex".into())).context("domain: vertex, edge, face or corner")?;
	let l = v["data"].as_array().context("data: a list")?;
	let f = |v: &Json, i: usize| v.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
	let d = match l.first() {
		Some(Json::Bool(_)) => AttrData::Bool(l.iter().map(|x| (x.as_bool() == Some(true)) as u8).collect()),
		Some(Json::Array(e)) if e.len() == 2 => AttrData::Vec2(l.iter().map(|x| glam::Vec2::new(f(x, 0), f(x, 1))).collect()),
		Some(Json::Array(e)) if e.len() == 3 => AttrData::Vec3(l.iter().map(|x| glam::Vec3::new(f(x, 0), f(x, 1), f(x, 2))).collect()),
		Some(Json::Array(_)) => AttrData::Vec4(l.iter().map(|x| glam::Vec4::new(f(x, 0), f(x, 1), f(x, 2), f(x, 3))).collect()),
		Some(Json::Number(_)) if l.iter().all(|x| x.is_i64() || x.is_u64()) && v["type"].as_str() != Some("float") => AttrData::I32(l.iter().map(|x| x.as_i64().unwrap_or(0) as i32).collect()),
		_ => AttrData::F32(l.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect()),
	};
	Ok(Attribute { domain, data: d })
}


/// Give a mesh to an object, a new one when there is none of this name. The old materials stay.
pub fn put_mesh(s: &mut Session, name: &str, mut m: Mesh, smooth: bool, location: Vec3) -> Result<Json> {
	if !smooth && !m.attrs.contains_key(attr::SHARP_FACE) {
		m.set_attr(attr::SHARP_FACE, Domain::Face, AttrData::Bool(vec![1; m.faces()].into()));
	}
	m.check().map_err(|e| anyhow!(e))?;
	let counts = json!({ "vertices": m.verts(), "edges": m.edges.len(), "faces": m.faces() });
	if let Some(o) = s.doc.find::<Object>(name) {
		let old = s.doc.objects.get(o).and_then(|o| o.data_id::<Mesh>()).context("this object holds something other than a mesh")?;
		let old = s.doc.meshes.get_mut(old).context("the mesh of this object is gone")?;
		m.name = old.name.clone();
		m.materials = std::mem::take(&mut old.materials);
		m.props = std::mem::take(&mut old.props);
		*old = m;
	} else {
		let id = s.doc.meshes.add(m);
		let o = s.doc.spawn(Object { location, ..Object::new(name, Some(id.into())) }, None);
		s.doc.select_only(&[o]);
	}
	Ok(json!({ "object": name, "mesh": counts }))
}

/// What a new project begins with: a cube of two metres, a camera that looks at it and a lamp.
pub fn start_scene() -> Document {
	let mut d = Document::new();
	let p = (0..8).map(|i| Vec3::new((i & 1) as f32, (i >> 1 & 1) as f32, (i >> 2) as f32) * 2.0 - 1.0).collect();
	let mut m = Mesh::from_faces("Cube", p, &[[0u32, 1, 5, 4], [1, 3, 7, 5], [2, 6, 7, 3], [0, 4, 6, 2], [4, 5, 7, 6], [0, 2, 3, 1]]);
	// the sides in a row, top and bottom above and below the first
	let near = [[0, 0], [1, 0], [1, 1], [0, 1]];
	let far = [[1, 0], [1, 1], [0, 1], [0, 0]];
	let uv = [(0, 1, near), (1, 1, near), (2, 1, far), (3, 1, far), (0, 2, near), (0, 0, [[0, 1], [0, 0], [1, 0], [1, 1]])];
	let uv: Vec<glam::Vec2> = uv.iter().flat_map(|(x, y, c)| c.map(|c| glam::Vec2::new((x + c[0]) as f32 * 0.25, (y + c[1]) as f32 * 0.25 + 0.125))).collect();
	m.set_attr(attr::UV, Domain::Corner, AttrData::Vec2(uv.into()));
	for (n, k, l) in [(attr::SEL_VERT, Domain::Vertex, 8), (attr::SEL_EDGE, Domain::Edge, 12), (attr::SEL_FACE, Domain::Face, 6)] {
		m.set_attr(n, k, AttrData::Bool(vec![1u8; l].into()));
	}
	m.set_attr(attr::SHARP_FACE, Domain::Face, AttrData::Bool(vec![1u8; 6].into()));
	m.materials = vec![d.add(Material::new("Material"))];
	let cube = d.add(m);
	let mut o = Object::new("Cube", Some(cube.into()));
	o.selected = true;
	let cube = d.spawn(o, None);
	let cam = d.add(Camera { name: "Camera".into(), ..Default::default() });
	let turn = |x: f32, y: f32, z: f32| Vec3::new(x.to_radians(), y.to_radians(), z.to_radians());
	let cam = d.spawn(Object { location: Vec3::new(7.36, -6.93, 4.96), rotation_euler: turn(63.6, 0.0, 46.7), selected: false, ..Object::new("Camera", Some(cam.into())) }, None);
	let lamp = d.add(Light { name: "Light".into(), power: 1000.0, ..Default::default() });
	d.spawn(Object { location: Vec3::new(4.08, 1.01, 5.9), rotation_euler: turn(37.3, 3.2, 106.9), selected: false, ..Object::new("Light", Some(lamp.into())) }, None);
	let s = d.active_scene_mut();
	s.camera = cam;
	s.active = cube;
	d
}

pub fn register(r: &mut Registry) {
	crate::relations::register(r);
	r.add::<FromData, _, _>("mesh.from_data", "Mesh from Data", "Create or replace a mesh from numbers. An existing object keeps its place, modifiers and materials.", |s, a| {
		if let Some(f) = a.faces.iter().find(|f| f.len() < 3) {
			bail!("face {f:?} has fewer than 3 vertices");
		}
		let mut m = Mesh::from_faces(&a.object, a.positions.iter().map(|p| Vec3::from(*p)).collect(), &a.faces);
		if !a.edges.is_empty() {
			m.rebuild_edges(&a.edges);
		}
		for (n, v) in &a.attributes {
			let v = attribute(v).with_context(|| format!("attribute '{n}'"))?;
			m.attrs.insert(n.clone(), v);
		}
		put_mesh(s, &a.object, m, a.smooth, a.location.into())
	});
	// ---- files and undo
	r.add::<NewFile, _, _>("file.new", "New", "Start a new project with a cube, a camera and a light, or an empty one. Unsaved work is lost.", |s, a| {
		s.reset(if a.empty { Document::new() } else { start_scene() }, None);
		Ok(json!({ "objects": s.doc.objects.len() }))
	})
	.no_undo()
	.keys(&["Ctrl+N"])
	.menu("File");
	r.add::<FileArg, _, _>("file.open", "Open", "Open an .r3d project.", |s, a| {
		s.open(&PathBuf::from(&a.path))?;
		Ok(json!({ "objects": s.doc.objects.len() }))
	})
	.no_undo()
	.keys(&["Ctrl+O"])
	.menu("File");
	r.add::<Recover, _, _>("file.recover", "Recover", "Open the newest automatic save, or the one named, as unsaved work on the file it was made from. The window makes one every two minutes while there is unsaved work.", |s, a| {
		let l = s.autosaves();
		if a.list {
			let ago = |t: &std::time::SystemTime| t.elapsed().map_or(0, |d| d.as_secs());
			return Ok(json!({ "saves": l.iter().map(|(p, t)| json!({ "path": p.display().to_string(), "seconds_ago": ago(t) })).collect::<Vec<_>>() }));
		}
		let p = if a.path.is_empty() { l.into_iter().next().context("there is no automatic save")?.0 } else { PathBuf::from(&a.path) };
		s.recover(&p)?;
		Ok(json!({ "from": p.display().to_string(), "file": s.path.as_ref().map(|p| p.display().to_string()), "objects": s.doc.objects.len() }))
	})
	.no_undo()
	.menu("File");
	r.add::<OptFile, _, _>("file.save", "Save", "Save the project. Without a path: over the present file.", |s, a| {
		let p = if a.path.is_empty() { s.path.clone().context("the project has no file yet; give a path")? } else { PathBuf::from(&a.path) };
		s.save(&p)?;
		Ok(json!({ "path": p.display().to_string() }))
	})
	.no_undo()
	.keys(&["Ctrl+S"])
	.menu("File");
	r.add::<FileArg, _, _>("file.save_copy", "Save a Copy", "Write the project elsewhere and keep working on the present file.", |s, a| file::save(&s.doc, &PathBuf::from(&a.path))).no_undo().menu("File");
	r.add::<FileArg, _, _>("file.append", "Append", "Bring everything of another project into this one.", |s, a| {
		let other = file::load(&PathBuf::from(&a.path))?;
		let n = merge(&mut s.doc, &other, false);
		Ok(json!({ "objects": n.iter().map(|o| &s.doc.objects.get(*o).unwrap().name).collect::<Vec<_>>() }))
	})
	.menu("File");
	crate::library::register(r);
	crate::assets::register(r);
	r.add::<FileArg, _, _>("file.export_json", "Export JSON", "Write the whole project as readable JSON.", |s, a| file::write_json(&s.doc, &PathBuf::from(&a.path))).no_undo().menu("File/Export");
	r.add::<FileArg, _, _>("file.import_json", "Import JSON", "Open a project written by file.export_json.", |s, a| {
		let d = file::read_json(&PathBuf::from(&a.path))?;
		s.reset(d, None);
		Ok(())
	})
	.no_undo()
	.menu("File/Import");
	r.add::<NoParams, _, _>("edit.undo", "Undo", "Take back the last step.", |s, _| Ok(json!({ "undone": s.undo().context("nothing to undo")? }))).no_undo().keys(&["Ctrl+Z"]).menu("Edit");
	r.add::<NoParams, _, _>("edit.redo", "Redo", "Do the last undone step again.", |s, _| Ok(json!({ "redone": s.redo().context("nothing to redo")? }))).no_undo().keys(&["Ctrl+Shift+Z"]).menu("Edit");
	r.add::<NoParams, _, _>("edit.history", "Undo History", "Names of the steps that can be undone and redone.", |s, _| {
		let (u, d) = s.history();
		Ok(json!({ "undo": u, "redo": d }))
	})
	.no_undo();
	r.add::<NoParams, _, _>("app.info", "About", "Version, open file, mode and what the project holds.", |s, _| {
		let sc = s.doc.active_scene();
		Ok(json!({
			"app": APP_NAME, "version": VERSION, "file": s.path.as_ref().map(|p| p.display().to_string()), "unsaved": s.dirty(), "mode": s.mode.as_str(),
			"scene": sc.name, "frame": sc.frame, "range": [sc.frame_start, sc.frame_end], "fps": sc.fps, "active": s.doc.active().map(|a| s.doc.objects.get(a).unwrap().name.clone()),
			"data": s.doc.counts().into_iter().filter(|c| c.1 > 0).map(|c| (c.0.to_string(), json!(c.1))).collect::<serde_json::Map<_, _>>(),
		}))
	})
	.no_undo();

	// ---- properties
	r.add::<PathArg, _, _>("prop.get", "Get Property", "Read any property, struct or datablock by path.", |s, a| Ok(s.doc.get_json(&a.path)?)).no_undo();
	r.add::<SetArg, _, _>("prop.set", "Set Property", "Write any property by path. References take names.", |s, a| {
		s.doc.set_json(&a.path, &a.value).with_context(|| a.path.clone())?;
		Ok(s.doc.get_json(&a.path).unwrap_or(Json::Null))
	});
	r.add::<PathArg, _, _>("prop.describe", "Describe Property", "List the fields below a path with types, limits and help. The way to find out what can be set.", |s, a| {
		if a.path.is_empty() {
			return Ok(json!(std::iter::once("scene").chain(DataKind::ALL.iter().map(|k| k.1)).collect::<Vec<_>>()));
		}
		if let Some(k) = DataKind::from_root(a.path.trim_matches('/')) {
			return Ok(json!(s.doc.names(k)));
		}
		Ok(Json::Array(s.doc.describe(&a.path)?.iter().map(info_json).collect()))
	})
	.no_undo();
	r.add::<DefsArg, _, _>("defs.list", "List Definitions", "Modifiers, constraints, nodes and effects that exist, with their settings and sockets.", |_, a| {
		let k = def_kind(&a.kind)?;
		if !a.id.is_empty() {
			return Ok(def_json(&*defs::def(k, &a.id).with_context(|| format!("no {} '{}'", a.kind, a.id))?, true));
		}
		let q = a.search.to_lowercase();
		Ok(Json::Array(defs::list(k).iter().filter(|d| q.split_whitespace().all(|w| format!("{} {} {} {}", d.id, d.label, d.category, d.desc).to_lowercase().contains(w))).map(|d| def_json(d, false)).collect()))
	})
	.no_undo();

	// ---- scene content
	r.add::<Query, _, _>("scene.query", "Query Scene", "Objects of the scene with their types and places; details on request.", |s, a| {
		let list: Vec<Json> = s
			.doc
			.scene_objects(s.doc.scene)
			.into_iter()
			.filter(|o| {
				let o = s.doc.objects.get(*o).unwrap();
				(a.objects.is_empty() || a.objects.iter().any(|p| wild(p, &o.name))) && (a.kind.is_empty() || kind_name(o) == a.kind) && (!a.selected || o.selected)
			})
			.map(|o| summary(s, o, a.details))
			.collect();
		Ok(json!({ "count": list.len(), "objects": list }))
	})
	.no_undo();
	r.add::<AddEmpty, _, _>("object.add_empty", "Empty", "Add an empty: a handle for parenting and aiming.", |s, a| {
		let o = Object { location: a.location.into(), rotation_euler: Vec3::from(a.rotation).map(f32::to_radians), empty_shape: a.shape, empty_size: a.size.unwrap_or(1.0), ..Object::new(or(&a.name, "Empty"), None) };
		add_object(s, o)
	})
	.menu("Add");
	r.add::<AddLight, _, _>("object.add_light", "Light", "Add a light. `card` is a feathered studio soft box.", |s, a| {
		let name = or(&a.name, match a.kind { LightKind::Sun => "Sun", LightKind::Spot => "Spot", LightKind::Area => "Area", LightKind::Card => "Card", _ => "Point" }).to_string();
		let mut l = Light { name: name.clone(), kind: a.kind, ..Default::default() };
		l.power = a.power.unwrap_or(match a.kind { LightKind::Sun => 3.0, LightKind::Card => 1.0, _ => 100.0 });
		if let Some(c) = a.color {
			l.color = c.into();
		}
		if let Some(z) = a.size {
			(l.size_x, l.size_y) = match z { Size::Both(a) => (a, a), Size::Two(z) => (z[0], z[1]) };
		}
		let l = s.doc.add(l);
		let mut o = Object::new(&name, Some(l.into()));
		place(&mut o, a.location, a.rotation, a.look_at);
		add_object(s, o)
	})
	.menu("Add");
	r.add::<AddCamera, _, _>("object.add_camera", "Camera", "Add a camera; the first one becomes the scene camera.", |s, a| {
		let name = or(&a.name, "Camera").to_string();
		let mut c = Camera { name: name.clone(), ..Default::default() };
		if let Some(l) = a.lens {
			c.lens = l;
		}
		let c = s.doc.add(c);
		let mut o = Object::new(&name, Some(c.into()));
		place(&mut o, a.location, a.rotation, a.look_at);
		let r = add_object(s, o)?;
		let id = s.active()?;
		if a.active || s.doc.objects.get(s.doc.active_scene().camera).is_none() {
			s.doc.active_scene_mut().camera = id;
		}
		Ok(r)
	})
	.menu("Add");
	r.add::<Select, _, _>("object.select", "Select", "Choose objects by name, pattern or type.", |s, a| {
		let all = s.doc.scene_objects(s.doc.scene);
		let act = or(&a.action, "set");
		let hit = |o: &Object| (a.objects.is_empty() || a.objects.iter().any(|p| wild(p, &o.name))) && (a.kind.is_empty() || kind_name(o) == a.kind);
		if let Some(p) = a.objects.iter().find(|p| !p.contains(['*', '?']) && s.doc.objects.find(p).is_none()) {
			return Err(s.doc.missing(DataKind::Object, p));
		}
		let mut last = None;
		for id in all {
			let o = s.doc.objects.get(id).unwrap();
			let h = hit(o) && !o.hide_select;
			let want = match act {
				"set" => h,
				"add" => o.selected || h,
				"remove" => o.selected && !h,
				"toggle" => o.selected != h,
				"invert" => !o.selected,
				"all" => !o.hide_viewport && !o.hide_select,
				"none" => false,
				x => bail!("unknown action '{x}'"),
			};
			if want && h {
				last = Some(id);
			}
			if want != o.selected {
				s.doc.objects.get_mut(id).unwrap().selected = want;
			}
		}
		if let Some(l) = last.filter(|_| matches!(act, "set" | "add" | "toggle")) {
			s.doc.active_scene_mut().active = l;
		}
		Ok(json!({ "selected": s.doc.selected().iter().map(|o| &s.doc.objects.get(*o).unwrap().name).collect::<Vec<_>>() }))
	})
	.menu("Select");
	r.add::<Targets, _, _>("object.set_active", "Set Active", "Make one object the active one.", |s, a| {
		let o = s.object(a.objects.first().map(String::as_str).unwrap_or(""))?;
		s.doc.active_scene_mut().active = o;
		s.doc.objects.get_mut(o).unwrap().selected = true;
		Ok(())
	});
	r.add::<Targets, _, _>("object.delete", "Delete", "Delete objects. Children stay where they are.", |s, a| {
		let l = s.targets(&a.objects)?;
		for o in &l {
			s.doc.delete_object(*o);
		}
		Ok(json!({ "deleted": l.len() }))
	})
	.keys(&["object:X", "object:Delete"])
	.menu("Object");
	r.add::<Duplicate, _, _>("object.duplicate", "Duplicate", "Copy objects, with their data unless `linked`.", |s, a| {
		let l = s.targets(&a.objects)?;
		let map = duplicate(&mut s.doc, &l, a.linked);
		let new: Vec<_> = map.iter().map(|x| x.1).collect();
		for o in &new {
			s.doc.objects.get_mut(*o).unwrap().location += Vec3::from(a.translate);
		}
		s.doc.select_only(&new);
		Ok(json!({ "objects": new.iter().map(|o| &s.doc.objects.get(*o).unwrap().name).collect::<Vec<_>>() }))
	})
	.keys(&["object:Shift+D"])
	.drag(crate::command::Drag::Vector("translate"))
	.menu("Object");
	r.add::<TransformArg, _, _>("object.transform", "Transform", "Move, turn and scale objects by an amount. For absolute values set location, rotation_euler and scale.", |s, a| {
		let l = s.targets(&a.objects)?;
		// a child of another moved object goes along by itself
		let top: Vec<_> = l.iter().copied().filter(|o| { let mut p = s.doc.objects.get(*o).unwrap().parent; let mut own = true; while let Some(x) = s.doc.objects.get(p) { if l.contains(&p) { own = false; break; } p = x.parent; } own }).collect();
		let c = pivot_point(s, &top, or(&a.pivot, "median"));
		for o in top {
			let w = s.doc.world_matrix(o);
			let own = w.w_axis.truncate();
			let mut d = a.delta.clone();
			if a.orientation == "local" && d.basis.is_none() {
				let r = decompose(w).1;
				d.basis = Some([r.x_axis.into(), r.y_axis.into(), r.z_axis.into()]);
			}
			let m = d.matrix(if a.pivot == "individual" || a.orientation == "local" { own } else { c });
			set_world(&mut s.doc, o, m * w);
		}
		Ok(())
	})
	.menu("Object");
	r.add::<Apply, _, _>("object.apply_transform", "Apply Transform", "Move location, rotation or scale into the mesh or curve itself. Nothing given = all three.", |s, a| {
		let all = !(a.location || a.rotation || a.scale);
		for id in s.targets(&a.objects)? {
			let o = s.doc.objects.get(id).unwrap();
			let (sc, ro, tr) = decompose(o.basis());
			let (al, ar, asc) = (all || a.location, all || a.rotation, all || a.scale);
			// basis = T R S = keep * bake
			let keep = Mat4::from_translation(if al { Vec3::ZERO } else { tr }) * Mat4::from_mat3(if ar { Default::default() } else { ro }) * Mat4::from_scale(if asc { Vec3::ONE } else { sc });
			let bake = keep.inverse() * o.basis();
			bake_matrix(&mut s.doc, id, bake)?;
			s.doc.objects.get_mut(id).unwrap().set_basis(keep);
		}
		Ok(())
	})
	.keys(&["object:Ctrl+A"])
	.menu("Object");
	r.add::<ParentArg, _, _>("object.parent", "Parent", "Set or clear the parent. Children keep their place unless told otherwise.", |s, a| {
		let clear = a.parent == "-";
		let p = if clear { Id::NONE } else { s.object(&a.parent)? };
		let l: Vec<_> = s.targets(&a.objects)?.into_iter().filter(|o| *o != p).collect();
		for o in l {
			let mut q = p;
			while let Some(x) = s.doc.objects.get(q) {
				if q == o {
					bail!("{} would become its own parent", x.name);
				}
				q = x.parent;
			}
			let w = s.doc.world_matrix(o);
			let inv = if clear { Mat4::IDENTITY } else { s.doc.world_matrix(p).inverse() };
			let c = s.doc.objects.get_mut(o).unwrap();
			c.parent = p;
			c.parent_bone = a.bone.clone();
			c.parent_inverse = Mat4::IDENTITY;
			if a.keep_transform != Some(false) {
				if clear { c.set_basis(w) } else { c.parent_inverse = inv }
			}
			if a.keep_transform != Some(false) && !clear {
				set_world(&mut s.doc, o, w);
			}
		}
		Ok(())
	})
	.keys(&["object:Ctrl+P"])
	.menu("Object/Parent");
	r.add::<Vis, _, _>("object.hide", "Hide", "Hide objects in the viewport and, on request, in renders.", |s, a| {
		let l = if a.unselected { let sel = s.doc.selected(); s.doc.scene_objects(s.doc.scene).into_iter().filter(|o| !sel.contains(o)).collect() } else { s.targets(&a.objects)? };
		for o in l {
			let o = s.doc.objects.get_mut(o).unwrap();
			o.hide_viewport |= a.viewport.unwrap_or(true);
			o.hide_render |= a.render;
			o.selected &= !o.hide_viewport;
		}
		Ok(())
	})
	.keys(&["object:H"])
	.menu("Object/Show");
	r.add::<Vis, _, _>("object.show", "Show Hidden", "Show hidden objects again. Nothing named = all.", |s, a| {
		let l = if a.objects.is_empty() { s.doc.scene_objects(s.doc.scene) } else { s.targets(&a.objects)? };
		for id in l {
			let o = s.doc.objects.get(id).unwrap();
			if o.hide_viewport || (a.render && o.hide_render) {
				let o = s.doc.objects.get_mut(id).unwrap();
				o.hide_viewport = false;
				o.hide_render &= !a.render;
				o.selected = true;
			}
		}
		Ok(())
	})
	.keys(&["object:Alt+H"])
	.menu("Object/Show");
	r.add::<Targets, _, _>("object.copy", "Copy", "Copy objects to the clipboard.", |s, a| {
		let l = s.targets(&a.objects)?;
		let mut d = s.doc.clone();
		for o in d.objects.ids() {
			if !l.contains(&o) {
				d.delete_object(o);
			}
		}
		// named, but from another scene
		let here = d.scene_objects(d.scene);
		let root = d.active_scene().collection;
		if let Some(c) = d.collections.get_mut(root) {
			c.objects.extend(l.iter().filter(|o| !here.contains(o)));
		}
		purge(&mut d);
		s.clipboard = Some(d);
		Ok(())
	})
	.no_undo()
	.keys(&["object:Ctrl+C"])
	.menu("Object");
	r.add::<NoParams, _, _>("object.paste", "Paste", "Paste the copied objects.", |s, _| {
		let c = s.clipboard.clone().context("the clipboard is empty")?;
		let n = merge(&mut s.doc, &c, true);
		s.doc.select_only(&n);
		Ok(json!({ "objects": n.iter().map(|o| &s.doc.objects.get(*o).unwrap().name).collect::<Vec<_>>() }))
	})
	.keys(&["object:Ctrl+V"])
	.menu("Object");
	r.add::<AssignMat, _, _>("material.assign", "Assign Material", "Give objects a material, making it when it does not exist.", |s, a| {
		let l = s.targets(&a.objects)?;
		let name = or(&a.material, "Material");
		let mut given = false;
		let m = s.doc.find::<Material>(name).unwrap_or_else(|| s.doc.add(Material::new(name)));
		for o in l {
			let slot = a.slot as usize;
			let data = s.doc.objects.get(o).unwrap().data;
			let list = match data {
				Some(r) if r.kind == DataKind::Mesh => &mut s.doc.meshes.get_mut(r.id().unwrap()).unwrap().materials,
				Some(r) if r.kind == DataKind::Curve => &mut s.doc.curves.get_mut(r.id().unwrap()).unwrap().materials,
				Some(r) if r.kind == DataKind::Hair => &mut s.doc.hairs.get_mut(r.id().unwrap()).unwrap().materials,
				Some(r) if r.kind == DataKind::Volume => &mut s.doc.volumes.get_mut(r.id().unwrap()).unwrap().materials,
				Some(r) if r.kind == DataKind::Drawing => &mut s.doc.drawings.get_mut(r.id().unwrap()).unwrap().materials,
				_ => continue,
			};
			if list.len() <= slot {
				list.resize(slot + 1, Id::NONE);
			}
			list[slot] = m;
			given = true;
			if s.doc.objects.get(o).unwrap().material_slots.get(slot).is_some_and(|x| *x != Id::NONE) {
				s.doc.objects.get_mut(o).unwrap().material_slots[slot] = Id::NONE;
			}
		}
		if !given {
			bail!("none of these objects has a surface that a material could cover");
		}
		Ok(json!({ "material": s.doc.materials.get(m).unwrap().name }))
	});

	// ---- modifiers and constraints
	r.add::<ModifierAdd, _, _>("modifier.add", "Add Modifier", "Put a modifier on an object. defs.list {kind: modifier} shows what exists.", |s, a| {
		let o = s.object(&a.object)?;
		let d = defs::def(DefKind::Modifier, &a.kind).with_context(|| format!("no modifier '{}'", a.kind))?;
		let params = fill_params(&s.doc, &d, &a.params)?;
		let list = &mut s.doc.objects.get_mut(o).unwrap().modifiers;
		let name = unique(or(&a.name, &d.label), list.iter().map(|m| m.name.as_str()));
		list.push(Modifier { name: name.clone(), kind: d.id.clone(), params, ..Default::default() });
		Ok(json!({ "name": name }))
	})
	.menu("Object/Modifiers");
	r.add::<StackItem, _, _>("modifier.remove", "Remove Modifier", "Take a modifier off.", |s, a| {
		let o = s.object(&a.object)?;
		let l = &mut s.doc.objects.get_mut(o).unwrap().modifiers;
		let i = l.iter().position(|m| m.name == a.name).with_context(|| format!("no modifier '{}'", a.name))?;
		l.remove(i);
		Ok(())
	});
	r.add::<StackItem, _, _>("modifier.move", "Move Modifier", "Change the place of a modifier in the stack.", |s, a| {
		let o = s.object(&a.object)?;
		let l = &mut s.doc.objects.get_mut(o).unwrap().modifiers;
		let i = l.iter().position(|m| m.name == a.name).with_context(|| format!("no modifier '{}'", a.name))?;
		let m = l.remove(i);
		let k = a.index.unwrap_or(0).min(l.len());
		l.insert(k, m);
		Ok(())
	});
	r.add::<ConstraintAdd, _, _>("constraint.add", "Add Constraint", "Put a constraint on an object or a pose bone.", |s, a| {
		let d = defs::def(DefKind::Constraint, &a.kind).with_context(|| format!("no constraint '{}'", a.kind))?;
		let params = fill_params(&s.doc, &d, &a.params)?;
		let target = if a.target.is_empty() { Id::NONE } else { s.object(&a.target)? };
		let l = stack(s, &a.object, &a.bone)?;
		let name = unique(&d.label, l.iter().map(|m| m.name.as_str()));
		l.push(Constraint { name: name.clone(), kind: d.id.clone(), target, subtarget: a.subtarget.clone(), params, ..Default::default() });
		Ok(json!({ "name": name }))
	})
	.menu("Object/Constraints");
	r.add::<StackItem, _, _>("constraint.remove", "Remove Constraint", "Take a constraint off.", |s, a| {
		let l = stack(s, &a.object, &a.bone)?;
		let i = l.iter().position(|m| m.name == a.name).with_context(|| format!("no constraint '{}'", a.name))?;
		l.remove(i);
		Ok(())
	});
	r.add::<StackItem, _, _>("constraint.move", "Move Constraint", "Change the place of a constraint.", |s, a| {
		let l = stack(s, &a.object, &a.bone)?;
		let i = l.iter().position(|m| m.name == a.name).with_context(|| format!("no constraint '{}'", a.name))?;
		let m = l.remove(i);
		let k = a.index.unwrap_or(0).min(l.len());
		l.insert(k, m);
		Ok(())
	});

	// ---- datablocks
	r.add::<Kind, _, _>("data.list", "List Data", "Names of all datablocks of a kind.", |s, a| Ok(s.doc.names(DataKind::from_root(&a.kind).with_context(|| format!("unknown kind '{}'", a.kind))?))).no_undo();
	r.add::<Rename, _, _>("data.rename", "Rename", "Rename a datablock; returns the name it got.", |s, a| {
		let (t, _) = s.doc.resolve(&a.target)?;
		Ok(json!({ "name": s.doc.rename(t, &a.name) }))
	})
	.keys(&["F2"]);
	r.add::<Target, _, _>("data.duplicate", "Duplicate Data", "Copy a material, mesh, action ... under a new name.", |s, a| {
		let (t, _) = s.doc.resolve(&a.target)?;
		let n = s.doc.duplicate(t).context("nothing to copy")?;
		Ok(json!({ "target": s.doc.path_of(n) }))
	});
	r.add::<Target, _, _>("data.delete", "Delete Data", "Delete a datablock. References to it become empty.", |s, a| {
		let (t, _) = s.doc.resolve(&a.target)?;
		match t.id::<Object>() {
			Some(o) => s.doc.delete_object(o),
			None if t == DataRef::from(s.doc.scene) => bail!("this is the open scene"),
			None => {
				s.doc.remove_ref(t);
			}
		}
		Ok(())
	});
	r.add::<NoParams, _, _>("data.purge", "Purge Unused", "Delete datablocks that nothing uses.", |s, _| Ok(json!({ "deleted": purge(&mut s.doc) }))).menu("File/Clean Up");

	// ---- collections, scenes, time
	r.add::<CollArg, _, _>("collection.new", "New Collection", "Add a collection.", |s, a| {
		let p = if a.parent.is_empty() { s.doc.active_scene().collection } else { s.doc.find(&a.parent).with_context(|| format!("no collection '{}'", a.parent))? };
		let c = s.doc.add(Collection { name: or(&a.name, "Collection").into(), ..Default::default() });
		s.doc.collections.get_mut(p).unwrap().children.push(c);
		Ok(json!({ "name": s.doc.collections.get(c).unwrap().name }))
	});
	r.add::<MoveTo, _, _>("collection.move_to", "Move to Collection", "Move or link objects into a collection, making it when missing.", |s, a| {
		let l = s.targets(&a.objects)?;
		let c = match s.doc.find::<Collection>(&a.collection) {
			Some(c) => c,
			None => {
				let c = s.doc.add(Collection { name: or(&a.collection, "Collection").into(), ..Default::default() });
				let root = s.doc.active_scene().collection;
				s.doc.collections.get_mut(root).unwrap().children.push(c);
				c
			}
		};
		if !a.link {
			for k in s.doc.collections.ids() {
				if s.doc.collections.get(k).unwrap().objects.iter().any(|o| l.contains(o)) {
					s.doc.collections.get_mut(k).unwrap().objects.retain(|o| !l.contains(o));
				}
			}
		}
		let k = s.doc.collections.get_mut(c).unwrap();
		k.objects.extend(l.iter().filter(|o| !k.objects.contains(o)).copied().collect::<Vec<_>>());
		Ok(())
	})
	.keys(&["object:M"])
	.menu("Object/Collection");
	r.add::<SceneNew, _, _>("scene.new", "New Scene", "Add a scene and switch to it.", |s, a| {
		let old = s.doc.active_scene().clone();
		let c = if a.from == "link" { old.collection } else { s.doc.add(Collection { name: "Scene Collection".into(), ..Default::default() }) };
		let mut n = if a.from == "link" || a.from == "copy" { old } else { Scene { world: old.world, ..Default::default() } };
		n.name = or(&a.name, "Scene").into();
		n.collection = c;
		s.doc.scene = s.doc.scenes.add(n);
		s.doc.scenes.touch_names();
		Ok(json!({ "name": s.doc.active_scene().name }))
	});
	r.add::<Kindless, _, _>("scene.switch", "Switch Scene", "Work in another scene.", |s, a| {
		s.doc.scene = s.doc.find(&a.name).with_context(|| format!("no scene '{}'", a.name))?;
		Ok(())
	});
	r.add::<FrameArg, _, _>("scene.set_frame", "Go to Frame", "Move the playhead.", |s, a| {
		let f = if a.relative { s.doc.active_scene().frame + a.frame } else { a.frame };
		s.go_to_frame(f);
		s.event("frame");
		Ok(json!({ "frame": f }))
	})
	.no_undo();
	r.add::<Marker, _, _>("scene.add_marker", "Add Marker", "Mark a frame, optionally switching the camera there.", |s, a| {
		let cam = if a.camera.is_empty() { Id::NONE } else { s.object(&a.camera)? };
		let c = s.doc.active_scene_mut();
		let f = a.frame.unwrap_or(c.frame);
		c.markers.push(data::Marker { name: if a.name.is_empty() { format!("F_{f:.0}") } else { a.name.clone() }, frame: f, camera: cam, selected: false });
		Ok(())
	});
	r.add::<ModeArg, _, _>("mode.set", "Set Mode", "object, edit, pose, sculpt, weight_paint, vertex_paint, texture_paint, draw, particle_edit", |s, a| {
		s.active()?;
		s.mode = a.mode;
		Ok(())
	})
	.no_undo();
}
#[derive(Deserialize, JsonSchema)]
struct Kindless {
	name: String,
}
#[derive(Deserialize, JsonSchema)]
struct ModeArg {
	mode: Mode,
}

/// Put an object into the scene, select it and make it active; returns its name.
pub fn add_object(s: &mut Session, o: Object) -> Result<Json> {
	let id = s.doc.spawn(o, None);
	s.doc.select_only(&[id]);
	s.mode = Mode::Object;
	Ok(json!({ "name": s.doc.objects.get(id).unwrap().name }))
}

/// Apply a matrix to the data below an object (shared data is copied first).
pub fn bake_matrix(d: &mut Document, id: Id<Object>, m: Mat4) -> Result<()> {
	let o = d.objects.get(id).unwrap();
	let Some(r) = o.data else { return Ok(()) };
	let users = d.objects.iter().filter(|x| x.1.data == Some(r)).count();
	let r = if users > 1 {
		let n = d.duplicate(r).unwrap();
		d.objects.get_mut(id).unwrap().data = Some(n);
		n
	} else {
		r
	};
	match r.kind {
		DataKind::Mesh => {
			let me = d.meshes.get_mut(r.id().unwrap()).unwrap();
			me.positions.make_mut().iter_mut().for_each(|p| *p = m.transform_point3(*p));
			for k in &mut me.shape_keys {
				k.positions.make_mut().iter_mut().for_each(|p| *p = m.transform_point3(*p));
			}
			if m.determinant() < 0.0 {
				flip_faces(me);
			}
			me.attrs.remove(attr::NORMAL);
		}
		DataKind::Curve => {
			for p in d.curves.get_mut(r.id().unwrap()).unwrap().splines.iter_mut().flat_map(|s| &mut s.points) {
				(p.co, p.left, p.right) = (m.transform_point3(p.co), m.transform_point3(p.left), m.transform_point3(p.right));
			}
		}
		DataKind::Armature => {
			for b in &mut d.armatures.get_mut(r.id().unwrap()).unwrap().bones {
				(b.head, b.tail) = (m.transform_point3(b.head), m.transform_point3(b.tail));
			}
		}
		_ => {}
	}
	// what hangs below follows
	let kids: Vec<_> = d.objects.iter().filter(|x| x.1.parent == id).map(|x| x.0).collect();
	for k in kids {
		let o = d.objects.get_mut(k).unwrap();
		o.parent_inverse = m * o.parent_inverse;
	}
	Ok(())
}

/// Turn every face around.
pub fn flip_faces(m: &mut Mesh) {
	let n = m.corners();
	let mut map: Vec<u32> = (0..n as u32).collect();
	let mut edge = vec![0u32; n];
	for f in 0..m.faces() {
		let r = m.face_range(f);
		let k = r.len();
		for i in 0..k {
			map[r.start + i] = (r.start + (k - i) % k) as u32;
			edge[r.start + i] = m.corner_edges[r.start + (2 * k - i - 1) % k];
		}
	}
	m.corner_verts = map.iter().map(|&i| m.corner_verts[i as usize]).collect();
	m.corner_edges = edge.into();
	for a in m.attrs.values_mut().filter(|a| a.domain == Domain::Corner) {
		a.data = a.data.gather(&map);
	}
}

/// Copy objects; parents inside the group are kept inside the group.
pub fn duplicate(d: &mut Document, list: &[Id<Object>], linked: bool) -> Vec<(Id<Object>, Id<Object>)> {
	let mut map = Vec::new();
	for &id in list {
		let mut o = d.objects.get(id).unwrap().clone();
		if !linked && let Some(r) = o.data {
			o.data = d.duplicate(r);
		}
		if !linked && o.anim.action != Id::NONE && let Some(a) = d.duplicate(o.anim.action.into()) {
			o.anim.action = a.id().unwrap();
		}
		let homes: Vec<_> = d.collections.iter().filter(|c| c.1.objects.contains(&id)).map(|c| c.0).collect();
		let n = d.objects.add(o);
		for h in homes {
			d.collections.get_mut(h).unwrap().objects.push(n);
		}
		map.push((id, n));
	}
	// copies look at each other the way the originals do: parents, constraints (of bones too), modifiers
	let refs = map.iter().map(|m| (m.0.into(), m.1.into())).collect();
	for &(_, n) in &map {
		let o = d.objects.get_mut(n).unwrap();
		if let Some(p) = map.iter().find(|m| m.0 == o.parent) {
			o.parent = p.1;
		}
		remap(&mut o.constraints, &refs);
		remap(&mut o.modifiers, &refs);
		o.pose.values_mut().filter(|p| !p.constraints.is_empty()).for_each(|p| remap(&mut p.constraints, &refs));
	}
	map
}

/// Visit every reference held by a datablock.
fn each_ref(v: &Value, f: &mut impl FnMut(DataRef)) {
	match v {
		Value::Ref(r) => f(*r),
		Value::List(l) => l.iter().for_each(|x| each_ref(x, f)),
		Value::Map(m) => m.values().for_each(|x| each_ref(x, f)),
		_ => {}
	}
}
pub(crate) fn refs_of(d: &Document, r: DataRef) -> Vec<DataRef> {
	let mut out = Vec::new();
	if let Some(b) = d.block(r) {
		each_ref(&b.value(), &mut |x| out.push(x));
	}
	if let Some(a) = d.anim(r) {
		each_ref(&a.value(), &mut |x| out.push(x));
		for v in a.drivers.iter().flat_map(|d| &d.vars) {
			if let Ok((x, _)) = d.resolve(&v.path) {
				out.push(x);
			}
		}
	}
	out
}

/// Delete what no scene reaches. Returns how many datablocks went.
pub fn purge(d: &mut Document) -> usize {
	let mut seen = rustc_hash::FxHashSet::default();
	let mut stack: Vec<DataRef> = d.refs(DataKind::Scene);
	stack.extend(d.refs(DataKind::Text));
	while let Some(r) = stack.pop() {
		if seen.insert(r) {
			stack.extend(refs_of(d, r));
		}
	}
	let mut n = 0;
	for k in DataKind::ALL.iter().map(|k| k.0) {
		for r in d.refs(k) {
			if !seen.contains(&r) && d.remove_ref(r) {
				n += 1;
			}
		}
	}
	n
}

/// Bring every datablock of `o` into `d` and put its objects into the open scene. References are moved along.
/// `same`: `o` was taken from this document, so instanced collections are the ones that are here.
pub fn merge(d: &mut Document, o: &Document, same: bool) -> Vec<Id<Object>> {
	let roots: Vec<DataRef> = DataKind::ALL.iter().filter(|k| !matches!(k.0, DataKind::Scene | DataKind::Collection | DataKind::World)).flat_map(|k| o.refs(k.0)).collect();
	let map = crate::library::bring(d, o, &roots, same);
	let root = d.active_scene().collection;
	let new: Vec<Id<Object>> = o.scene_objects(o.scene).iter().filter_map(|x| map.get(&(*x).into()).and_then(|r| r.id())).collect();
	d.collections.get_mut(root).unwrap().objects.extend(&new);
	// what lies in other scenes over there would be nowhere here
	let placed: rustc_hash::FxHashSet<Id<Object>> = new.iter().copied().collect();
	for x in o.objects.ids().into_iter().filter_map(|x| map[&x.into()].id()).filter(|x| !placed.contains(x)) {
		d.delete_object(x);
	}
	new
}
fn remap(b: &mut dyn Reflect, map: &rustc_hash::FxHashMap<DataRef, DataRef>) {
	for f in b.fields() {
		let Some(c) = b.child_mut(&f.name) else { continue };
		match c.value() {
			Value::Ref(r) => {
				if let Some(n) = map.get(&r) {
					let _ = c.assign(&Value::Ref(*n));
				}
			}
			Value::List(_) | Value::Map(_) => remap(c, map),
			_ => {}
		}
	}
}
