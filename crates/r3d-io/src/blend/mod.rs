//! Reads .blend files: objects, meshes, curves, armatures, materials, lights, cameras, animation, scene settings.
//! Written from the self description inside the files and from measurements (tools/blend_map.py), not from the code of any other program.
mod comp;
mod data;
mod file;
mod map;
mod motion;
mod nodes;
mod rna;
mod shapes;
mod trees;

use anyhow::{Context, Result};
use file::{At, File};
use glam::{Mat4, Quat, Vec2, Vec3, Vec4};
use r3d_core::defs::{self, Def, DefKind, PropDef};
use r3d_core::reflect::seg;
use r3d_core::{Action, Armature, Camera, Collection, Constraint, Curve, DataRef, Document, Font, Id, Image, InstanceKind, Light, Material, Mesh, Modifier, NodeGroup, Object, PoseBone, PropMap, Reflect, RotationMode, TreeKind, UnitSystem, Value, World};
use rna::Got;
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::Path;

pub struct Settings {
	pub animation: bool,
	/// take frame range, frame rate, camera, world, size of the picture too
	pub scene: bool,
	pub scale: f32,
}
pub struct Report {
	pub objects: Vec<Id<Object>>,
	pub notes: Vec<String>,
}

struct Import<'a> {
	doc: &'a mut Document,
	f: &'a File,
	set: &'a Settings,
	scale: f32,
	objects: FxHashMap<u64, Id<Object>>,
	meshes: FxHashMap<u64, Id<Mesh>>,
	curves: FxHashMap<u64, Id<Curve>>,
	/// lattices, hair, drawings and others
	shapes: FxHashMap<u64, DataRef>,
	armatures: FxHashMap<u64, Id<Armature>>,
	lights: FxHashMap<u64, Id<Light>>,
	volumes: FxHashMap<u64, Id<r3d_core::Volume>>,
	cameras: FxHashMap<u64, Id<Camera>>,
	materials: FxHashMap<u64, Id<Material>>,
	worlds: FxHashMap<u64, Id<World>>,
	images: FxHashMap<u64, Id<Image>>,
	groups: FxHashMap<u64, Id<NodeGroup>>,
	collections: FxHashMap<u64, Id<Collection>>,
	fonts: FxHashMap<u64, Id<Font>>,
	actions: FxHashMap<(u64, i64), Vec<Id<Action>>>,
	/// blocks whose motion is done
	moved: FxHashSet<(u32, usize)>,
	/// shape keys and node trees: whose they are
	owners: FxHashMap<u64, DataRef>,
	/// socket of a file -> name of the input here, for animation paths
	inputs: FxHashMap<(DataRef, String, usize), String>,
	/// setting of a node in a file -> name of the setting here
	settings: FxHashMap<(DataRef, String, String), String>,
	/// sockets of groups: address and side, then how the file calls a socket -> its name here
	faces: FxHashMap<(u64, bool), FxHashMap<String, String>>,
	/// words of the menus among the inputs of groups
	menus: FxHashMap<(u64, String), Vec<(i64, String)>>,
	/// the tree that is being read
	here: Option<At<'a>>,
	lost: trees::Lost,
	notes: Vec<String>,
	noted: FxHashSet<String>,
}

pub fn read(doc: &mut Document, path: &Path, set: &Settings) -> Result<Report> {
	let f = File::open(path)?;
	let scene = f.ids("GLOB").next().and_then(|g| g.ptr("curscene")).or_else(|| f.ids("SC").next()).context("there is no scene in the file")?;
	let scale = set.scale * scene.f("unit.scale_length").max(1e-9) / (doc.active_scene().unit_scale as f32).max(1e-9);
	let scale = if set.scene { set.scale } else { scale };
	let mut i = Import {
		doc, f: &f, set, scale,
		objects: Default::default(), meshes: Default::default(), curves: Default::default(), shapes: Default::default(), armatures: Default::default(), lights: Default::default(), volumes: Default::default(), cameras: Default::default(), materials: Default::default(), worlds: Default::default(),
		images: Default::default(), groups: Default::default(), collections: Default::default(), fonts: Default::default(), actions: Default::default(), moved: Default::default(), owners: Default::default(), inputs: Default::default(), settings: Default::default(), faces: Default::default(), menus: Default::default(), here: None, lost: Default::default(), notes: f.notes.clone(), noted: Default::default(),
	};
	i.all(scene)?;
	let mut objects: Vec<Id<Object>> = i.objects.values().copied().collect();
	objects.sort_unstable_by_key(|o| o.idx);
	let mut notes = i.notes;
	notes.extend(i.lost.notes());
	Ok(Report { objects, notes })
}

/// Value of a plain enum by its name.
fn pick<T: Reflect + Default>(word: &str) -> Option<T> {
	let mut t = T::default();
	t.assign(&Value::Str(word.into())).ok()?;
	Some(t)
}
fn mat4(a: &At, path: &str) -> Mat4 {
	a.floats::<16>(path).map_or(Mat4::IDENTITY, |m| Mat4::from_cols_array(&m))
}
fn v3(a: &At, path: &str) -> Vec3 {
	a.floats::<3>(path).map_or(Vec3::ZERO, Vec3::from_array)
}
fn v4(a: &At, path: &str) -> Vec4 {
	a.floats::<4>(path).map_or(Vec4::ONE, Vec4::from_array)
}
/// The file has w first.
fn quat(a: &At, path: &str) -> Quat {
	a.floats::<4>(path).map_or(Quat::IDENTITY, |q| Quat::from_xyzw(q[1], q[2], q[3], q[0]))
}
pub fn euler(q: Quat) -> Vec3 {
	r3d_core::data::mat_euler(glam::Mat3::from_quat(q), RotationMode::Xyz)
}
fn mode(a: &At) -> RotationMode {
	pick(&rna::word(a, "Object", "rotation_mode")).unwrap_or_default()
}
fn axis_angle(a: &At) -> Vec4 {
	v3(a, "rotAxis").extend(a.f("rotAngle"))
}

impl<'a> Import<'a> {
	fn note(&mut self, s: impl Into<String>) {
		let s = s.into();
		if self.noted.insert(s.clone()) {
			self.notes.push(s);
		}
	}
	fn all(&mut self, scene: At<'a>) -> Result<()> {
		// ---- which objects: everything the scene shows, and what these need
		let root = scene.ptr("master_collection");
		let mut order: Vec<(u64, At<'a>)> = Vec::new();
		let mut seen: FxHashSet<u64> = FxHashSet::default();
		let mut todo: Vec<At<'a>> = root.into_iter().collect();
		let mut trees: FxHashSet<u64> = FxHashSet::default();
		while let Some(c) = todo.pop() {
			if !trees.insert(c.address_of()) {
				continue;
			}
			let mut l: Vec<(u64, At<'a>)> = c.list("gobject").iter().filter_map(|o| Some((o.key("ob"), o.ptr("ob")?))).collect();
			todo.extend(c.list("children").iter().filter_map(|c| c.ptr("collection")));
			while let Some((k, o)) = l.pop() {
				if o.name() != "Object" || !seen.insert(k) {
					continue;
				}
				order.push((k, o));
				todo.extend(o.ptr("dup_group"));
				l.extend(o.ptr("parent").map(|p| (o.key("parent"), p)));
				// targets of modifiers and constraints may be outside of the scene
				for m in o.list("modifiers") {
					if let Some(t) = rna::by_struct(m.name()).and_then(|t| rna::table().get(t)) {
						l.extend(t.props.values().filter(|w| w[1] == "p").filter_map(|w| Some((m.key(w[0].as_str()?), m.ptr(w[0].as_str()?)?))));
					}
					if m.name() == "NodesModifierData" {
						// so may what a node group and its inputs name
						let mut named = Vec::new();
						m.ptr("settings.properties").into_iter().for_each(|p| mentioned(&p, &mut named));
						m.ptr("node_group").into_iter().for_each(|t| in_tree(&t, &mut named, &mut trees));
						l.extend(named.iter().filter(|a| a.name() == "Object").map(|a| (a.address_of(), *a)));
						todo.extend(named.into_iter().filter(|a| a.name() == "Collection"));
					}
				}
			}
		}
		order.sort_by_key(|o| o.1.order());
		// scene first: lengths and the frame rate count for the rest
		if self.set.scene {
			self.scene(&scene);
		}
		for (k, o) in &order {
			let id = self.doc.objects.add(Object::new(&o.id(), None));
			self.objects.insert(*k, id);
		}
		for (k, o) in &order {
			self.object(self.objects[k], o)?;
		}
		// what is offered as an asset is there to be used later, even if nothing does so now
		for (code, offered) in [("NT", true), ("MA", true)] {
			for a in self.f.ids(code).filter(|a| offered && a.key("id.asset_data") != 0) {
				if code == "NT" { self.group(&a, TreeKind::Geometry); } else { self.material(&a); }
			}
		}
		// ---- collections
		if let Some(root) = root {
			let into = self.doc.active_scene().collection;
			self.collection(&root, into);
			self.collections.insert(root.address_of(), into);
			let mut out = FxHashSet::default();
			for l in scene.list("view_layers").first().map(|v| v.list("layer_collections")).unwrap_or_default() {
				excluded(&l, &mut out);
			}
			for k in out {
				if let Some(c) = self.collections.get(&k).and_then(|c| self.doc.collections.get_mut(*c)) {
					(c.hide_viewport, c.hide_render) = (true, true);
				}
			}
		}
		for (k, o) in &order {
			if let Some(c) = o.ptr("dup_group") {
				let id = self.collection_of(&c);
				let x = self.doc.objects.get_mut(self.objects[k]).unwrap();
				(x.instance_kind, x.instance_collection) = (InstanceKind::Collection, id);
			}
			// parents outside of every collection still have to be somewhere
			let id = self.objects[k];
			if !self.doc.collections.iter().any(|c| c.1.objects.contains(&id)) {
				let c = self.doc.active_scene().collection;
				self.doc.collections.get_mut(c).unwrap().objects.push(id);
			}
		}
		if self.set.scene {
			let cams: Vec<Id<Object>> = scene.list("markers").iter().map(|m| self.objects.get(&m.key("camera")).copied().unwrap_or(Id::NONE)).collect();
			let (cam, world) = (self.objects.get(&scene.key("camera")).copied(), scene.ptr("world").map(|w| self.world(&w)));
			let s = self.doc.active_scene_mut();
			s.camera = cam.unwrap_or(Id::NONE);
			for (m, k) in s.markers.iter_mut().zip(cams) {
				m.camera = k;
			}
			if let Some(w) = world {
				s.world = w;
			}
		}
		for (k, o) in &order {
			if let Some(d) = o.ptr("data") {
				self.focus(&d, self.objects[k]);
			}
		}
		// ---- what moves
		if self.set.animation {
			for (k, o) in &order {
				if let (Some(r), Some(d)) = (self.doc.objects.get(self.objects[k]).and_then(|x| x.data), o.ptr("data")) {
					self.owned(Some(d), r);
					self.owned(d.ptr("key"), r);
					self.owned(d.ptr("nodetree"), r);
				}
			}
			let l: Vec<(u64, DataRef)> = self.materials.iter().map(|(k, m)| (*k, (*m).into())).chain(self.worlds.iter().map(|(k, m)| (*k, (*m).into()))).collect();
			for (k, r) in l {
				let t = self.f.block(k).and_then(|a| a.ptr("nodetree"));
				self.owners.insert(k, r);
				self.owned(t, r);
			}
			for (k, o) in &order {
				let r: DataRef = self.objects[k].into();
				self.anim(o, r);
				if let (Some(d), Some(data)) = (self.doc.objects.get(self.objects[k]).and_then(|x| x.data), o.ptr("data")) {
					self.anim(&data, d);
					if let Some(key) = data.ptr("key") {
						self.anim(&key, d);
					}
					if let Some(t) = data.ptr("nodetree") {
						self.anim(&t, d);
					}
				}
			}
			let l: Vec<(u64, DataRef)> = self.materials.iter().map(|(k, m)| (*k, (*m).into())).chain(self.worlds.iter().map(|(k, m)| (*k, (*m).into()))).chain(self.groups.iter().map(|(k, m)| (*k, (*m).into()))).collect();
			for (k, r) in l {
				if let Some(a) = self.f.block(k) {
					self.anim(&a, r);
					if let Some(t) = a.ptr("nodetree") {
						self.anim(&t, r);
					}
				}
			}
			if self.set.scene {
				let s = self.doc.scene;
				self.anim(&scene, s.into());
			}
		}
		Ok(())
	}

	// ---- collections
	fn collection_of(&mut self, c: &At<'a>) -> Id<Collection> {
		let k = c.address_of();
		if let Some(id) = self.collections.get(&k) {
			return *id;
		}
		let b = |p: &str| rna::yes(c, "Collection", p);
		let color = match rna::get(c, "Collection", "color_tag") {
			Some(Got::Word(w)) => w.strip_prefix("color_").and_then(|n| n.parse().ok()).unwrap_or(0),
			_ => 0,
		};
		let id = self.doc.collections.add(Collection { name: c.id(), hide_viewport: b("hide_viewport"), hide_render: b("hide_render"), hide_select: b("hide_select"), color_tag: color, ..Default::default() });
		self.collections.insert(k, id);
		self.collection(c, id);
		id
	}
	fn collection(&mut self, c: &At<'a>, into: Id<Collection>) {
		let objects: Vec<Id<Object>> = c.list("gobject").iter().filter_map(|o| self.objects.get(&o.key("ob")).copied()).collect();
		let kids: Vec<Id<Collection>> = c.list("children").iter().filter_map(|k| k.ptr("collection")).map(|k| self.collection_of(&k)).collect();
		let x = self.doc.collections.get_mut(into).unwrap();
		x.objects.extend(objects);
		x.children.extend(kids);
	}

	// ---- objects
	fn object(&mut self, id: Id<Object>, a: &At<'a>) -> Result<()> {
		let s = self.scale;
		let kind = rna::word(a, "Object", "type");
		let data = match a.ptr("data") {
			Some(d) => self.data(&d, a, &kind)?,
			None => None,
		};
		let b = |p: &str| rna::yes(a, "Object", p);
		let mut o = Object::new(&a.id(), data);
		o.location = v3(a, "loc") * s;
		o.rotation_mode = mode(a);
		o.rotation_euler = v3(a, "rot");
		o.rotation_quaternion = quat(a, "quat");
		o.rotation_axis_angle = axis_angle(a);
		o.scale = v3(a, "size");
		o.delta_location = v3(a, "dloc") * s;
		o.delta_rotation = match o.rotation_mode {
			RotationMode::Quaternion => euler(quat(a, "dquat")),
			RotationMode::AxisAngle => euler(Quat::from_axis_angle(v3(a, "drotAxis").try_normalize().unwrap_or(Vec3::Y), a.f("drotAngle"))),
			_ => v3(a, "drot"),
		};
		if a.has("dscale") {
			o.delta_scale = v3(a, "dscale");
		}
		(o.hide_viewport, o.hide_render, o.hide_select) = (b("hide_viewport"), b("hide_render"), b("hide_select"));
		if a.version() >= 300 {
			(o.visible_camera, o.visible_diffuse, o.visible_glossy, o.visible_transmission, o.visible_volume, o.visible_shadow) = (b("visible_camera"), b("visible_diffuse"), b("visible_glossy"), b("visible_transmission"), b("visible_volume_scatter"), b("visible_shadow"));
			(o.holdout, o.shadow_catcher) = (b("is_holdout"), b("is_shadow_catcher"));
		}
		o.color = v4(a, "col");
		o.pass_index = a.i("index") as i32;
		if let Some(g) = a.ptr("lightgroup") {
			o.light_group = g.str("name");
		}
		(o.show_name, o.show_axis, o.show_wire, o.show_in_front) = (b("show_name"), b("show_axis"), b("show_wire"), b("show_in_front"));
		if let Some(d) = pick(&rna::word(a, "Object", "display_type")) {
			o.display_type = d;
		}
		if let Some(d) = pick(&rna::word(a, "Object", "empty_display_type")) {
			o.empty_shape = d;
		}
		o.empty_size = a.f("empty_drawsize") * s;
		match rna::word(a, "Object", "instance_type").as_str() {
			"verts" => o.instance_kind = InstanceKind::Vertices,
			"faces" => o.instance_kind = InstanceKind::Faces,
			_ => {}
		}
		(o.instance_align, o.instance_scaled) = (b("use_instance_vertices_rotation"), b("use_instance_faces_scale"));
		o.instance_scale = a.f("instance_faces_scale");
		(o.show_instancer_viewport, o.show_instancer_render) = (b("show_instancer_for_viewport"), b("show_instancer_for_render"));
		o.props = self.props(a);
		o.active_material = (a.i("actcol") - 1).max(0) as u32;
		// materials of the object itself
		let own = a.raw("matbits");
		let n = a.i("totcol").clamp(0, 32767) as usize;
		if own.iter().take(n).any(|b| *b != 0) {
			let l = a.pointers("mat", n);
			o.material_slots = (0..n).map(|k| if own.get(k).is_some_and(|b| *b != 0) { l.get(k).copied().flatten().map_or(Id::NONE, |m| self.material(&m)) } else { Id::NONE }).collect();
		}
		// ---- parent
		if let Some(p) = self.objects.get(&a.key("parent")) {
			o.parent = *p;
			let mut inv = mat4(a, "parentinv");
			inv.w_axis = (inv.w_axis.truncate() * s).extend(1.0);
			match rna::word(a, "Object", "parent_type").as_str() {
				"bone" => {
					o.parent_bone = a.str("parsubstr");
					// the file hangs children on the tail of a bone, here they hang on its head
					let len = a.ptr("parent").and_then(|p| p.ptr("data")).map_or(0.0, |arm| data::bone_length(&arm, &o.parent_bone)) * s;
					let part = if a.has("parent_bone_head_tail_factor") { a.f("parent_bone_head_tail_factor") } else { 1.0 };
					inv = Mat4::from_translation(Vec3::Y * len * part) * inv;
				}
				"vertex" | "vertex_3" => self.note(format!("{}: parent vertices are not followed, only the object", o.name)),
				_ => {}
			}
			o.parent_inverse = inv;
		}
		// ---- modifiers, constraints, pose
		for m in a.list("modifiers") {
			o.modifiers.extend(self.modifier(&m, &o.name));
		}
		match (a.ptr("data"), kind.as_str()) {
			(Some(d), "meta") => self.melt(&mut o, a, &d),
			(Some(_), "pointcloud") => o.modifiers.insert(0, Modifier { name: "Points".into(), kind: "points".into(), ..Default::default() }),
			_ => {}
		}
		for c in a.list("constraints") {
			o.constraints.extend(self.constraint(&c, &o.name, o.parent == Id::NONE));
		}
		if let Some(p) = a.ptr("pose") {
			for c in p.list("chanbase") {
				let b = self.pose_bone(&c, &o.name);
				o.pose.insert(c.str("name"), b);
			}
			self.unstretch(&mut o);
		}
		let place = self.doc.objects.get_mut(id).unwrap();
		o.name = place.name.clone();
		*place = o;
		Ok(())
	}
	/// The chains of the file may stretch as they are made, but only bones with an amount of their own do. Here a chain that
	/// is told to stretch does.
	fn unstretch(&self, o: &mut Object) {
		let Some(arm) = o.data_id::<r3d_core::Armature>().and_then(|a| self.doc.armatures.get(a)) else { return };
		let parent: FxHashMap<&str, &str> = arm.bones.iter().map(|b| (b.name.as_str(), b.parent.as_str())).collect();
		let some: FxHashSet<String> = o.pose.iter().filter(|p| p.1.ik_stretch > 0.0).map(|p| p.0.clone()).collect();
		for (name, b) in &mut o.pose {
			for c in b.constraints.iter_mut().filter(|c| c.kind == "ik") {
				let n = c.params.get("chain_count").and_then(Value::as_i64).unwrap_or(0);
				let chain = std::iter::successors(Some(name.as_str()), |b| parent.get(b).copied().filter(|p| !p.is_empty()));
				if !chain.take(if n > 0 { n as usize } else { usize::MAX }).any(|b| some.contains(b)) {
					c.params.insert("use_stretch".into(), Value::Bool(false));
				}
			}
		}
	}
	fn pose_bone(&mut self, c: &At<'a>, who: &str) -> PoseBone {
		let b = |p: &str| rna::yes(c, "PoseBone", p);
		let mut p = PoseBone {
			location: v3(c, "loc") * self.scale,
			rotation_mode: mode(c),
			rotation_euler: v3(c, "eul"),
			rotation_quaternion: quat(c, "quat"),
			rotation_axis_angle: axis_angle(c),
			scale: v3(c, "size"),
			lock_ik_x: b("lock_ik_x"),
			lock_ik_y: b("lock_ik_y"),
			lock_ik_z: b("lock_ik_z"),
			ik_stretch: c.f("ikstretch"),
			ik_stiffness: v3(c, "stiffness"),
			ik_limit: b("use_ik_limit_x") || b("use_ik_limit_y") || b("use_ik_limit_z"),
			ik_min: v3(c, "limitmin"),
			ik_max: v3(c, "limitmax"),
			custom_shape: self.objects.get(&c.key("custom")).copied().unwrap_or(Id::NONE),
			bbone_curve_in: Vec2::new(c.f("curveInX"), c.f("curveInY")),
			bbone_curve_out: Vec2::new(c.f("curveOutX"), c.f("curveOutY")),
			bbone_ease_in: c.f("ease1"),
			bbone_ease_out: c.f("ease2"),
			bbone_roll_in: c.f("roll1"),
			bbone_roll_out: c.f("roll2"),
			props: self.props(c),
			..Default::default()
		};
		if p.ik_limit {
			// an axis without a limit turns freely
			for (k, n) in ["use_ik_limit_x", "use_ik_limit_y", "use_ik_limit_z"].iter().enumerate() {
				if !b(n) {
					(p.ik_min[k], p.ik_max[k]) = (-std::f32::consts::PI, std::f32::consts::PI);
				}
			}
		}
		for x in c.list("constraints") {
			p.constraints.extend(self.constraint(&x, &format!("{who}, bone {}", c.str("name")), false));
		}
		p
	}

	// ---- parameters by the names in the file
	fn datablock(&mut self, key: u64) -> Option<DataRef> {
		if let Some(o) = self.objects.get(&key) {
			return Some((*o).into());
		}
		let a = self.f.block(key)?;
		Some(match a.name() {
			"Collection" => self.collection_of(&a).into(),
			"Image" => self.image(&a)?.into(),
			"Material" => self.material(&a).into(),
			"Curve" => (*self.curves.get(&key)?).into(),
			"Mesh" => (*self.meshes.get(&key)?).into(),
			"VFont" => self.font(&a).into(),
			_ => return None,
		})
	}
	/// Values for the parameters of one of our definitions out of a struct of the file.
	fn params(&mut self, a: &At<'a>, ty: &str, def: &Def) -> PropMap {
		let Some(t) = rna::table().get(ty) else { return PropMap::new() };
		let mut out = PropMap::new();
		for p in &def.props {
			let mut part = None;
			let w = t.props.get(&p.name).or_else(|| {
				// use_axis_x is one of three switches
				let (head, end) = p.name.rsplit_once('_')?;
				part = Some(["x", "y", "z"].iter().position(|x| *x == end)?);
				t.props.get(head).filter(|w| w[1] == "B" || w[2].as_u64() == Some(3))
			}).or_else(|| {
				// "dimensions" is called noise_dimensions, voronoi_dimensions ... there
				part = None;
				let (a, b) = (format!("_{}", p.name), format!("{}_", p.name));
				let mut l = t.props.iter().filter(|(k, _)| k.ends_with(&a) || k.starts_with(&b));
				l.next().filter(|_| l.next().is_none()).map(|x| x.1)
			});
			let Some(g) = w.and_then(|w| rna::read(a, w)) else { continue };
			if let Some(v) = self.value(g, p, part) {
				out.insert(p.name.clone(), v);
			}
		}
		out
	}
	fn value(&mut self, g: Got, p: &PropDef, part: Option<usize>) -> Option<Value> {
		let length = if p.unit == "length" { self.scale as f64 } else { 1.0 };
		let num = |v: f64| match p.default {
			Value::Int(_) => Value::Int(v as i64),
			Value::Bool(_) => Value::Bool(v != 0.0),
			_ => Value::Float(v * length),
		};
		Some(match g {
			Got::Bool(b) => Value::Bool(b),
			Got::Bools(l) => match part {
				Some(i) => Value::Bool(*l.get(i)?),
				None => Value::List(l.into_iter().map(Value::Bool).collect()),
			},
			Got::Int(v) => num(v as f64),
			Got::Num(v) => num(v),
			Got::Nums(l) => match (part, l.len()) {
				(Some(i), _) => num(*l.get(i)?),
				(_, 2) => Value::Vec2(Vec2::new(l[0] as f32, l[1] as f32) * length as f32),
				(_, 3) => Value::Vec3(Vec3::new(l[0] as f32, l[1] as f32, l[2] as f32) * length as f32),
				(_, 4) => Value::Vec4(Vec4::new(l[0] as f32, l[1] as f32, l[2] as f32, l[3] as f32)),
				_ => Value::List(l.into_iter().map(Value::Float).collect()),
			},
			Got::Word(w) => {
				if p.options.is_empty() {
					return Some(Value::Str(w));
				}
				let has = |s: &str| p.options.iter().any(|o| o.0 == s);
				// track_negative_x -> -x, limitdist_inside -> inside, volume_xzx -> xz ...
				let short = w.replace("negative_", "-");
				let l = [w.clone(), short.clone(), short.split_once('_').map(|s| s.1.to_string()).unwrap_or_default(), w.trim_start_matches(|c: char| c != '_').trim_start_matches('_').to_string(), if w == "volume_xzx" { "xz".into() } else { String::new() }, if w.starts_with("no_") { "none".into() } else { String::new() }];
				let Some(o) = l.iter().find(|s| has(s)).cloned().or_else(|| p.options.iter().map(|o| &o.0).filter(|o| w.ends_with(o.as_str())).max_by_key(|o| o.len()).cloned()) else {
					self.note(format!("the choice {w} of {} does not exist here", p.name));
					return None;
				};
				Value::Str(o)
			}
			Got::Words(l) => Value::List(l.into_iter().map(Value::Str).collect()),
			Got::Text(s) => Value::Str(s),
			Got::Ref(k) => Value::Ref(self.datablock(k)?),
		})
	}
	fn modifier(&mut self, m: &At<'a>, who: &str) -> Option<Modifier> {
		let ty = rna::by_struct(m.name());
		let kind = match ty.unwrap_or("") {
			"SUBSURF" => "subdivision".into(),
			"PARTICLE_SYSTEM" | "" => {
				self.note(format!("{who}: {} is left out", m.name().trim_end_matches("ModifierData")));
				return None;
			}
			"LAPLACIANSMOOTH" => "laplacian_smooth".into(),
			t => t.to_lowercase(),
		};
		let ty = ty?;
		let name = m.str("modifier.name");
		let Some(d) = defs::def(DefKind::Modifier, &kind) else {
			self.note(format!("{who}: the modifier {name} ({kind}) does not exist here"));
			return None;
		};
		let mut params = self.params(m, ty, &d);
		if kind == "nodes" {
			self.arguments(m, &mut params);
		}
		if kind == "subdivision" {
			// the simple kind of old files is a number of another field
			params.entry("subdivision_type".into()).or_insert(Value::Str("catmull_clark".into()));
		}
		let b = |p: &str| rna::yes(m, ty, p);
		Some(Modifier { name, kind, show_viewport: b("show_viewport"), show_render: b("show_render"), show_edit: b("show_in_editmode"), expanded: true, params })
	}
	/// Inputs of the group a modifier runs. The file keeps them as custom properties by the names of the sockets.
	fn arguments(&mut self, m: &At<'a>, params: &mut PropMap) {
		let Some(t) = m.ptr("node_group") else { return };
		let id = self.group(&t, TreeKind::Geometry);
		params.insert("group".into(), Value::Ref(id.into()));
		let face = self.doc.node_groups.get(id).map(|g| g.nodes.interface.clone()).unwrap_or_default();
		let mut held: FxHashMap<String, At<'a>> = m.ptr("settings.properties").map(|p| p.list("data.group")).unwrap_or_default().into_iter().map(|p| (p.str("name"), p)).collect();
		// newer files: a group of inputs and one of outputs, and in it one group for every socket
		for side in ["inputs", "outputs"] {
			for s in held.get(side).filter(|p| p.i("type") == 6).map(|p| p.list("data.group")).unwrap_or_default() {
				for v in s.list("data.group") {
					let end = match v.str("name").as_str() { "value" => "", "type" => "_type", "attribute_name" => "_attribute_name", _ => continue };
					held.insert(format!("{}{end}", s.str("name")), v);
				}
			}
		}
		for out in [false, true] {
			let names = self.faces.get(&(t.address_of(), out)).cloned().unwrap_or_default();
			for (ident, name) in names {
				let Some(s) = face.iter().find(|s| s.output == out && s.name == name) else { continue };
				let text = |me: &mut Self, end: &str| held.get(&format!("{ident}{end}")).and_then(|p| me.prop(p, 0));
				let attribute = match text(self, "_attribute_name") { Some(Value::Str(s)) => s, _ => String::new() };
				if out {
					if !attribute.is_empty() {
						let v = if s.domain.is_empty() || s.domain == "point" { Value::Str(attribute) } else { Value::Map([("attribute".to_string(), Value::Str(attribute)), ("domain".to_string(), Value::Str(s.domain.clone()))].into()) };
						params.insert(format!("out.{name}"), v);
					}
					continue;
				}
				if text(self, "_use_attribute").and_then(|v| v.as_f64()).is_some_and(|v| v != 0.0) || text(self, "_type") == Some(Value::Int(2)) {
					params.insert(name, Value::Map([("attribute".to_string(), Value::Str(attribute))].into()));
					continue;
				}
				let Some(p) = held.get(&ident) else { continue };
				let v = match (self.prop(p, 0), s.kind.as_str()) {
					(Some(Value::Int(k)), "menu") => self.menu_of(&t, &ident, 0).into_iter().find(|w| w.0 == k).map(|w| Value::Str(w.1)),
					(Some(v), "bool") => v.as_f64().map(|v| Value::Bool(v != 0.0)),
					(Some(v), "float") => v.as_f64().map(Value::Float),
					(Some(v), "int") => v.as_f64().map(|v| Value::Int(v as i64)),
					(Some(Value::List(l)), "vector" | "rotation" | "color") => {
						let l: Vec<f32> = l.iter().filter_map(|v| v.as_f64().map(|v| v as f32)).collect();
						match (s.kind.as_str(), &l[..]) {
							("color", [r, g, b, a]) => Some(Value::Vec4(Vec4::new(*r, *g, *b, *a))),
							(_, [x, y, z, ..]) => Some(Value::Vec3(Vec3::new(*x, *y, *z))),
							(_, [x, y]) => Some(Value::Vec3(Vec3::new(*x, *y, 0.0))),
							_ => None,
						}
					}
					(v, _) => v,
				};
				params.extend(v.map(|v| (name, v)));
			}
		}
	}
	/// `alone`: the owner is an object without a parent.
	fn constraint(&mut self, c: &At<'a>, who: &str, alone: bool) -> Option<Constraint> {
		let name = c.str("name");
		let data = c.ptr("data").map_or("", |d| d.name());
		let ty = rna::by_struct(data);
		let kind = match ty.unwrap_or("").trim_end_matches("_CON") {
			"TRANSFORM" => "transformation".into(),
			t => t.to_lowercase(),
		};
		let (Some(ty), Some(d)) = (ty, defs::def(DefKind::Constraint, &kind)) else {
			self.note(format!("{who}: the constraint {name} ({data}) does not exist here"));
			return None;
		};
		let mut params = self.params(c, ty, &d);
		if kind == "child_of" {
			let mut m = mat4(c, "data>invmat");
			m.w_axis = (m.w_axis.truncate() * self.scale).extend(1.0);
			params.insert("inverse".into(), Value::List(m.transpose().to_cols_array().iter().map(|v| Value::Float(*v as f64)).collect()));
		}
		if kind == "transformation" {
			// three ranges in one parameter each, for the kind of motion that is chosen
			for (side, map) in [("from", "map_from"), ("to", "map_to")] {
				let end = match params.get(map) {
					Some(Value::Str(s)) if s == "rotation" => "_rot",
					Some(Value::Str(s)) if s == "scale" => "_scale",
					_ => "",
				};
				for m in ["min", "max"] {
					let v = Vec3::from_array(["x", "y", "z"].map(|a| match rna::get(c, ty, &format!("{side}_{m}_{a}{end}")) {
						Some(Got::Num(v)) => v as f32,
						_ => 0.0,
					}));
					params.insert(format!("{side}_{m}"), Value::Vec3(v));
				}
			}
		}
		if kind == "armature" {
			for (n, t) in c.ptr("data").map(|d| d.list("targets")).unwrap_or_default().iter().enumerate().skip(1).take(3) {
				if let Some(o) = self.objects.get(&t.key("tar")) {
					params.insert(format!("target_{}", n + 1), Value::Ref((*o).into()));
				}
				params.insert(format!("subtarget_{}", n + 1), Value::Str(t.str("subtarget")));
				params.insert(format!("weight_{}", n + 1), Value::Float(t.f("weight") as f64));
			}
		}
		// without a parent, local space is that of the object's own axes
		let far = c.ptr("data>tar").is_some_and(|t| t.name() == "Object" && t.key("parent") == 0) && c.str("data>subtarget").is_empty();
		for (p, alone) in [("owner_space", alone), ("target_space", far)] {
			if alone && params.get(p) == Some(&Value::Str("local".into())) {
				params.insert(p.into(), Value::Str("own_axes".into()));
			}
		}
		let first = c.ptr("data").and_then(|d| d.list("targets").first().copied()).filter(|_| kind == "armature");
		let (target, subtarget) = match first {
			Some(t) => (t.key("tar"), t.str("subtarget")),
			None => (c.key("data>tar"), c.str("data>subtarget")),
		};
		if let Some(t) = first {
			params.insert("weight".into(), Value::Float(t.f("weight") as f64));
		}
		Some(Constraint { name, mute: rna::yes(c, ty, "mute"), influence: c.f("enforce"), target: self.objects.get(&target).copied().unwrap_or(Id::NONE), subtarget, params, kind })
	}

	// ---- custom properties
	fn props(&mut self, a: &At<'a>) -> PropMap {
		let mut out = PropMap::new();
		for f in ["id.properties", "prop"] {
			if let Some(p) = a.ptr(f)
				&& p.name() == "IDProperty"
			{
				for x in p.list("data.group") {
					if let Some(v) = self.prop(&x, 0) {
						out.insert(x.str("name"), v);
					}
				}
			}
		}
		out
	}
	fn prop(&mut self, p: &At<'a>, depth: usize) -> Option<Value> {
		let int = |p: &At<'a>| p.i("data.val");
		// doubles lie over the two numbers val and val2
		let double = |p: &At<'a>| p.leaf("data.val").and_then(|l| p.data().get(l.offset..l.offset + 8)).map(|b| f64::from_le_bytes(b.try_into().unwrap()));
		Some(match p.i("type") {
			0 => Value::Str(p.str("data.pointer")),
			1 => Value::Int(int(p)),
			2 => Value::Float(f32::from_bits(int(p) as i32 as u32) as f64),
			8 => Value::Float(double(p)?),
			10 => Value::Bool(int(p) != 0),
			5 => {
				let (b, n) = (p.raw("data.pointer"), p.i("len").max(0) as usize);
				let l: Vec<Value> = match p.i("subtype") {
					1 => b.as_chunks().0.iter().take(n).map(|c| Value::Int(i32::from_le_bytes(*c) as i64)).collect(),
					2 => b.as_chunks().0.iter().take(n).map(|c| Value::Float(f32::from_le_bytes(*c) as f64)).collect(),
					8 => b.as_chunks().0.iter().take(n).map(|c| Value::Float(f64::from_le_bytes(*c))).collect(),
					10 => b.iter().take(n).map(|c| Value::Bool(*c != 0)).collect(),
					_ => return None,
				};
				Value::List(l)
			}
			6 if depth < 8 => Value::Map(p.list("data.group").iter().filter_map(|x| Some((x.str("name"), self.prop(x, depth + 1)?))).collect()),
			7 => Value::Ref(self.datablock(p.key("data.pointer"))?),
			_ => return None,
		})
	}

	/// The settings of the path tracer are properties somebody added, as far as the file is concerned.
	fn cycles(&mut self, a: &At<'a>) -> PropMap {
		["id.system_properties", "id.properties"].iter().filter_map(|f| a.ptr(f)).flat_map(|p| p.list("data.group")).find(|p| p.str("name") == "cycles").and_then(|p| match self.prop(&p, 0) {
			Some(Value::Map(m)) => Some(m.into_iter().collect()),
			_ => None,
		}).unwrap_or_default()
	}

	// ---- scene
	fn scene(&mut self, a: &At<'a>) {
		let r = |p: &str| rna::yes(a, "RenderSettings", p);
		let cycles = self.cycles(a);
		let int = |n: &str| cycles.get(n).and_then(Value::as_f64).map(|v| v as i32);
		let engine = a.str("r.engine");
		let view = a.str("view_settings.view_transform");
		let markers: Vec<r3d_core::Marker> = a.list("markers").iter().map(|m| r3d_core::Marker { name: m.str("name"), frame: m.i("frame") as f64, camera: Id::NONE, ..Default::default() }).collect();
		let name = a.id();
		let mut left = Vec::new();
		// (add-ons keep their settings in maps)
		let own = self.props(a);
		let s = self.doc.active_scene_mut();
		s.props.extend(own.into_iter().filter(|(_, v)| !matches!(v, Value::Map(_))));
		s.name = name;
		(s.frame_start, s.frame_end, s.frame) = (a.i("r.sfra") as i32, a.i("r.efra") as i32, a.i("r.cfra") as f64);
		s.frame_step = a.i("r.frame_step").max(1) as i32;
		s.fps = a.i("r.frs_sec") as f64 / a.num("r.frs_sec_base").filter(|b| *b > 0.0).unwrap_or(1.0);
		s.unit_scale = a.num("unit.scale_length").unwrap_or(1.0);
		s.units = match rna::word(a, "UnitSettings", "system").as_str() { "none" => UnitSystem::None, "imperial" => UnitSystem::Imperial, _ => UnitSystem::Metric };
		s.gravity = v3(a, "physics_settings.gravity");
		if a.has("audio.speed_of_sound") {
			(s.speed_of_sound, s.doppler, s.volume) = (a.f("audio.speed_of_sound").max(1.0), a.f("audio.doppler_factor"), a.f("audio.volume"));
		}
		s.markers = markers;
		let x = &mut s.render;
		(x.width, x.height, x.scale) = (a.i("r.xsch") as i32, a.i("r.ysch") as i32, a.i("r.size") as i32);
		(x.use_region, x.crop_to_region) = (r("use_border"), r("use_crop_to_border"));
		x.region = Vec4::new(a.f("r.border.xmin"), 1.0 - a.f("r.border.ymax"), a.f("r.border.xmax"), 1.0 - a.f("r.border.ymin"));
		(x.transparent, x.motion_blur, x.shutter) = (r("film_transparent"), r("use_motion_blur"), a.f("r.blurfac"));
		x.engine = if engine.contains("_EEVEE") { r3d_core::Engine::Realtime } else if engine.ends_with("_WORKBENCH") { r3d_core::Engine::Solid } else { r3d_core::Engine::PathTracer };
		if engine == "CYCLES" {
			// what nobody touched is not in the file: the defaults of that renderer
			(x.max_bounces, x.diffuse_bounces, x.glossy_bounces, x.transmission_bounces, x.volume_bounces) = (12, 4, 4, 12, 0);
			let get = |k: &str, or: f64| cycles.get(k).and_then(Value::as_f64).unwrap_or(or) as f32;
			(x.clamp_direct, x.clamp_indirect) = (get("sample_clamp_direct", 0.0), get("sample_clamp_indirect", 10.0));
			x.filter_glossy = get("blur_glossy", 1.0);
		}
		(x.filter, x.filter_width) = match int("pixel_filter_type") {
			Some(0) => (r3d_core::PixelFilter::Box, 0.5),
			Some(1) => (r3d_core::PixelFilter::Gaussian, x.filter_width),
			_ => (r3d_core::PixelFilter::BlackmanHarris, x.filter_width),
		};
		if let Some(w) = cycles.get("filter_width").and_then(Value::as_f64).filter(|_| x.filter != r3d_core::PixelFilter::Box) {
			x.filter_width = w as f32;
		}
		for (n, to) in [("samples", &mut x.samples), ("preview_samples", &mut x.preview_samples), ("max_bounces", &mut x.max_bounces), ("diffuse_bounces", &mut x.diffuse_bounces), ("glossy_bounces", &mut x.glossy_bounces), ("transmission_bounces", &mut x.transmission_bounces), ("volume_bounces", &mut x.volume_bounces), ("seed", &mut x.seed)] {
			if let Some(v) = int(n) {
				*to = v;
			}
		}
		if let Some(d) = cycles.get("use_denoising").and_then(Value::as_f64) {
			x.denoise = d != 0.0;
		}
		// for HDR screens the name says how bright they get: "AgX - HDR 1000 nits"
		let (view, range) = view.split_once(" - ").unwrap_or((&view, ""));
		if !range.is_empty() {
			s.grade.peak = range.split(' ').find_map(|w| w.parse().ok()).unwrap_or(100.0);
		}
		s.grade.view = match view {
			"AgX" => r3d_core::ViewTransform::Agx,
			"Filmic" => r3d_core::ViewTransform::Filmic,
			"Standard" => r3d_core::ViewTransform::Standard,
			"Raw" => r3d_core::ViewTransform::Raw,
			v if v.contains("Neutral") => r3d_core::ViewTransform::Neutral,
			v if v.starts_with("ACES 2") => r3d_core::ViewTransform::Aces2,
			v if v.starts_with("ACES") => r3d_core::ViewTransform::Aces13,
			"False Color" => r3d_core::ViewTransform::FalseColor,
			v => {
				left.push(format!("the view transform {v} does not exist here; AgX is used"));
				r3d_core::ViewTransform::Agx
			}
		};
		(s.grade.exposure, s.grade.gamma) = (a.f("view_settings.exposure"), a.f("view_settings.gamma"));
		if let Some(e) = cycles.get("film_exposure").and_then(Value::as_f64).filter(|e| *e > 0.0 && engine == "CYCLES") {
			s.grade.exposure += e.log2() as f32;
		}
		let look = a.str("view_settings.look");
		// looks carry the name of their view: "AgX - Punchy"
		s.grade.look = match look.rsplit(" - ").next().unwrap_or_default() {
			"" | "None" | "Base Contrast" | "Medium Contrast" => r3d_core::GradeLook::None,
			"Very Low Contrast" => r3d_core::GradeLook::VeryLowContrast,
			"Low Contrast" => r3d_core::GradeLook::LowContrast,
			"Medium Low Contrast" => r3d_core::GradeLook::MediumLowContrast,
			"Medium High Contrast" => r3d_core::GradeLook::MediumHighContrast,
			"High Contrast" => r3d_core::GradeLook::HighContrast,
			"Very High Contrast" => r3d_core::GradeLook::VeryHighContrast,
			"Punchy" => r3d_core::GradeLook::Punchy,
			"Greyscale" => r3d_core::GradeLook::Greyscale,
			_ => {
				left.push(format!("the look \"{look}\" of the view transform is left out"));
				r3d_core::GradeLook::None
			}
		};
		s.grade.display = match a.str("display_settings.display_device").as_str() {
			"Display P3" => r3d_core::DisplaySpace::DisplayP3,
			"Rec.1886" => r3d_core::DisplaySpace::Rec1886,
			"Rec.2020" => r3d_core::DisplaySpace::Rec2020,
			"Rec.2100-PQ" => r3d_core::DisplaySpace::Rec2100Pq,
			"Rec.2100-HLG" => r3d_core::DisplaySpace::Rec2100Hlg,
			_ => r3d_core::DisplaySpace::Srgb,
		};
		left.into_iter().for_each(|n| self.note(n));
		self.compositor(a);
	}
}
/// Datablocks custom properties point to.
fn mentioned<'a>(p: &At<'a>, out: &mut Vec<At<'a>>) {
	match p.i("type") {
		7 => out.extend(p.ptr("data.pointer")),
		6 => p.list("data.group").iter().for_each(|x| mentioned(x, out)),
		_ => {}
	}
}
/// Objects and collections a node group speaks of, further groups included.
fn in_tree<'a>(t: &At<'a>, out: &mut Vec<At<'a>>, seen: &mut FxHashSet<u64>) {
	if !seen.insert(t.address_of()) {
		return;
	}
	for n in t.list("nodes") {
		if let Some(d) = n.ptr("id") {
			if d.name() == "bNodeTree" { in_tree(&d, out, seen) } else { out.push(d) }
		}
		out.extend(n.list("inputs").iter().filter(|s| matches!(s.str("idname").as_str(), "NodeSocketObject" | "NodeSocketCollection")).filter_map(|s| s.ptr("default_value>value")));
	}
}
/// Collections that are switched off in the view layer.
fn excluded(l: &At, out: &mut FxHashSet<u64>) {
	if rna::yes(l, "LayerCollection", "exclude") {
		out.insert(l.key("collection"));
	}
	l.list("layer_collections").iter().for_each(|c| excluded(c, out));
}
/// Names in animation paths: pose.bones["Arm"] and the like.
fn quoted(s: &str) -> Option<(String, &str)> {
	let r = s.strip_prefix("[\"")?;
	let mut name = String::new();
	let mut it = r.char_indices();
	while let Some((i, c)) = it.next() {
		match c {
			'\\' => name.push(it.next()?.1),
			'"' => return Some((name, r[i + 1..].strip_prefix(']')?)),
			c => name.push(c),
		}
	}
	None
}
fn join(l: &[&str]) -> String {
	l.iter().map(|s| seg(s)).collect::<Vec<_>>().join("/")
}
