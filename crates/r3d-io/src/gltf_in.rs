//! glTF 2.0 becomes ordinary objects: meshes with clean edges, node materials, armatures, actions, shape keys.
use crate::common::{Look, Map, Space, bits, image, material, normals_to_edges, same_points};
use crate::glb::Glb;
use anyhow::{Context, Result, ensure};
use glam::{Mat3, Mat4, Quat, Vec2, Vec3, Vec4};
use r3d_core::reflect::seg;
use r3d_core::{Action, Armature, AttrData, Bone, Buf, Camera, CameraKind, ColorSpace, DataRef, Document, Domain, FCurve, HandleType, Id, Image, Interp, Keyframe, Light, LightKind, Material, Mesh, Modifier, NlaStrip, NlaTrack, Object, PoseBone, RotationMode, ShapeKey, Value, attr, decompose};
use rustc_hash::FxHashMap;
use serde_json::Value as Json;
use std::path::Path;

/// Candela to watt of a point light, as other programs do it.
pub const LUMENS_PER_WATT: f32 = 683.0;

pub struct Settings {
	pub merge: bool,
	pub animation: bool,
	pub scale: f32,
}

/// A mesh made by another reader, in the space of its node and the axes of its file.
pub struct Ready {
	pub mesh: Mesh,
	/// a normal per corner
	pub normals: Option<Vec<Vec3>>,
	/// joint of the skin, a weight per vertex
	pub weights: Vec<(usize, Vec<f32>)>,
}
/// A scene of another format, told in the words of glTF: nodes, skins and animations as JSON, the rest ready made.
#[derive(Default)]
pub struct Given {
	pub json: Json,
	pub bin: Vec<u8>,
	pub y_up: bool,
	/// file units to metres
	pub scale: f32,
	pub fps: Option<f64>,
	pub meshes: FxHashMap<usize, Ready>,
	/// lights and cameras by node
	pub data: FxHashMap<usize, DataRef>,
	/// length of bones without children, by node
	pub lengths: FxHashMap<usize, f32>,
	/// nodes that are not to be seen
	pub hidden: rustc_hash::FxHashSet<usize>,
}
impl Given {
	pub fn new() -> Given {
		Given { json: serde_json::json!({ "nodes": [], "skins": [], "animations": [], "accessors": [], "bufferViews": [] }), scale: 1.0, y_up: true, ..Default::default() }
	}
	pub fn floats(&mut self, f: &[f32], comps: usize) -> usize {
		let ty = match comps { 1 => "SCALAR", 3 => "VEC3", 4 => "VEC4", _ => "MAT4" };
		let push = |l: &mut Json, v: Json| {
			let l = l.as_array_mut().unwrap();
			l.push(v);
			l.len() - 1
		};
		let v = push(&mut self.json["bufferViews"], serde_json::json!({ "buffer": 0, "byteOffset": self.bin.len(), "byteLength": f.len() * 4 }));
		self.bin.extend(f.iter().flat_map(|v| v.to_le_bytes()));
		push(&mut self.json["accessors"], serde_json::json!({ "bufferView": v, "componentType": 5126, "count": f.len() / comps, "type": ty }))
	}
}

/// How a bone or a camera sits in the node it came from: ours = `before * node * after`.
#[derive(Clone, Copy)]
struct Fit {
	before: Mat4,
	after: Mat4,
}
enum Place {
	Object(Id<Object>),
	Bone(Id<Object>, String),
}
struct Import<'a> {
	doc: &'a mut Document,
	g: Glb,
	sp: Space,
	set: &'a Settings,
	images: FxHashMap<(usize, bool), Id<Image>>,
	materials: FxHashMap<usize, Id<Material>>,
	parents: Vec<Option<usize>>,
	/// nodes that are bones, and the skin that owns them
	joints: FxHashMap<usize, usize>,
	place: FxHashMap<usize, (Place, Fit)>,
	/// from the space a mesh was bound in to its armature, for every armature
	bound: FxHashMap<usize, Mat4>,
	made: Vec<Id<Object>>,
	/// mesh objects of a node, for morph animation
	meshes: FxHashMap<usize, Id<Mesh>>,
	given: Given,
	/// meshes made from the ready ones
	once: FxHashMap<usize, Id<Mesh>>,
}

fn vec(j: &Json) -> Option<Vec<f32>> {
	j.as_array().map(|a| a.iter().filter_map(|x| x.as_f64()).map(|x| x as f32).collect())
}
fn v3(j: &Json, or: Vec3) -> Vec3 {
	vec(j).filter(|v| v.len() >= 3).map_or(or, |v| Vec3::from_slice(&v))
}
fn num(j: &Json, or: f32) -> f32 {
	j.as_f64().map_or(or, |v| v as f32)
}
fn idx(j: &Json) -> Option<usize> {
	j.as_u64().map(|v| v as usize)
}

pub fn read(doc: &mut Document, path: &Path, set: &Settings) -> Result<Vec<Id<Object>>> {
	let g = Glb::open(path)?;
	let need: Vec<&str> = g.json["extensionsRequired"].as_array().into_iter().flatten().filter_map(|e| e.as_str()).collect();
	for e in ["KHR_draco_mesh_compression", "EXT_meshopt_compression"] {
		ensure!(!need.contains(&e), "the file is packed with {e}; export it without compression");
	}
	Ok(build(doc, g, Given { y_up: true, scale: 1.0, ..Default::default() }, set)?.0)
}
/// The same for a scene that comes from another format.
pub fn read_given(doc: &mut Document, given: Given, set: &Settings) -> Result<Vec<Id<Object>>> {
	Ok(read_placed(doc, given, set)?.0)
}
/// Also tells which object every node became.
pub fn read_placed(doc: &mut Document, mut given: Given, set: &Settings) -> Result<(Vec<Id<Object>>, FxHashMap<usize, Id<Object>>)> {
	let g = Glb { json: std::mem::take(&mut given.json), bin: std::mem::take(&mut given.bin), dir: Default::default() };
	build(doc, g, given, set)
}
fn build(doc: &mut Document, g: Glb, given: Given, set: &Settings) -> Result<(Vec<Id<Object>>, FxHashMap<usize, Id<Object>>)> {
	let scale = set.scale * given.scale / (doc.active_scene().unit_scale as f32).max(1e-9);
	let n = g.json["nodes"].as_array().map_or(0, |n| n.len());
	let mut parents = vec![None; n];
	for (i, x) in g.json["nodes"].as_array().into_iter().flatten().enumerate() {
		for c in x["children"].as_array().into_iter().flatten().filter_map(idx) {
			ensure!(c < n && c != i && parents[c].is_none(), "the node tree of the file is broken");
			parents[c] = Some(i);
		}
	}
	let mut i = Import { doc, g, sp: Space { y_up: given.y_up, scale }, set, given, once: Default::default(), images: Default::default(), materials: Default::default(), parents, joints: Default::default(), place: Default::default(), bound: Default::default(), made: vec![], meshes: Default::default() };
	i.find_joints()?;
	let scene = idx(&i.g.json["scene"]).unwrap_or(0);
	let roots: Vec<usize> = match i.g.json["scenes"][scene]["nodes"].as_array() {
		Some(l) => l.iter().filter_map(idx).collect(),
		None => (0..n).filter(|k| i.parents[*k].is_none()).collect(),
	};
	for r in roots {
		i.node(r, 0)?;
	}
	i.skins()?;
	if set.animation {
		i.animations()?;
	}
	let place = i.place.iter().filter_map(|(n, p)| if let Place::Object(o) = p.0 { Some((*n, o)) } else { None }).collect();
	Ok((i.made, place))
}

impl Import<'_> {
	fn json(&self, i: usize) -> &Json {
		&self.g.json["nodes"][i]
	}
	/// Local place of a node in our axes.
	fn local(&self, i: usize) -> Mat4 {
		let n = self.json(i);
		let (t, q, s) = match vec(&n["matrix"]).filter(|m| m.len() == 16) {
			Some(m) => {
				let (s, r, t) = decompose(Mat4::from_cols_slice(&m));
				(t, Quat::from_mat3(&r), s)
			}
			None => (v3(&n["translation"], Vec3::ZERO), vec(&n["rotation"]).filter(|q| q.len() == 4).map_or(Quat::IDENTITY, |q| Quat::from_slice(&q)), v3(&n["scale"], Vec3::ONE)),
		};
		Mat4::from_scale_rotation_translation(self.sp.size(s), self.sp.quat(q.normalize()), self.sp.to_ours(t))
	}
	fn world(&self, i: usize) -> Mat4 {
		self.parents[i].map_or(Mat4::IDENTITY, |p| self.world(p)) * self.local(i)
	}
	fn name(&self, i: usize) -> String {
		self.json(i)["name"].as_str().filter(|n| !n.is_empty()).map(String::from).unwrap_or_else(|| format!("Node {i}"))
	}

	/// Bones are the joints of a skin and every node between them.
	fn find_joints(&mut self) -> Result<()> {
		let skins = self.g.json["skins"].as_array().cloned().unwrap_or_default();
		for (s, k) in skins.iter().enumerate() {
			let l: Vec<usize> = k["joints"].as_array().into_iter().flatten().filter_map(idx).collect();
			ensure!(l.iter().all(|j| *j < self.parents.len()), "a skin uses a node that is not there");
			// a joint of an earlier skin: the same skeleton
			let owner = l.iter().find_map(|j| self.joints.get(j).copied()).unwrap_or(s);
			for j in &l {
				self.joints.entry(*j).or_insert(owner);
			}
			for j in &l {
				let mut path = Vec::new();
				let mut p = self.parents[*j];
				while let Some(x) = p {
					if self.joints.get(&x) == Some(&owner) {
						for b in path {
							self.joints.insert(b, owner);
						}
						break;
					}
					path.push(x);
					p = self.parents[x];
				}
			}
		}
		Ok(())
	}

	fn node(&mut self, i: usize, depth: usize) -> Result<()> {
		ensure!(depth < 4096, "the node tree of the file is too deep");
		let n = self.json(i).clone();
		let kids: Vec<usize> = n["children"].as_array().into_iter().flatten().filter_map(idx).collect();
		if self.joints.contains_key(&i) {
			// bones are made together with their armature; what hangs on them comes afterwards
			self.armature(self.joints[&i])?;
			for k in kids {
				self.node(k, depth + 1)?;
			}
			return Ok(());
		}
		let camera = idx(&n["camera"]);
		let light = idx(&n["extensions"]["KHR_lights_punctual"]["light"]);
		let mesh = idx(&n["mesh"]);
		// lights and cameras look along another axis here; with anything else on the node they get an object of their own
		let given = self.given.data.get(&i).copied();
		let own = (camera.is_some() || light.is_some() || given.is_some()) && mesh.is_none() && kids.is_empty();
		let turned = self.sp.y_up && !given.is_some_and(|d| d.id::<r3d_core::Curve>().is_some());
		let look = if turned { Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2) } else { Mat4::IDENTITY };
		let data: Option<DataRef> = if own { given.map_or_else(|| self.lens_or_light(camera, light), |g| Ok(Some(g)))? } else if let Some(m) = mesh { Some(self.mesh(i, m, idx(&n["skin"]))?.into()) } else { None };
		let fit = Fit { before: Mat4::IDENTITY, after: if own { look } else { Mat4::IDENTITY } };
		let id = self.spawn(&self.name(i), data, i, fit);
		if let Some(x) = n["extras"].as_object() {
			let o = self.doc.objects.get_mut(id).unwrap();
			for (k, v) in x {
				o.props.insert(k.clone(), Value::from_json(v));
			}
		}
		self.place.insert(i, (Place::Object(id), fit));
		if self.given.hidden.contains(&i) {
			let o = self.doc.objects.get_mut(id).unwrap();
			(o.hide_viewport, o.hide_render) = (true, true);
		}
		if !own && (camera.is_some() || light.is_some() || given.is_some()) {
			let data = if given.is_some() { given } else { self.lens_or_light(camera, light)? };
			let mut o = Object::new(&format!("{} Lens", self.name(i)), data);
			o.parent = id;
			set_matrix(&mut o, look);
			let id = self.doc.spawn(o, None);
			self.made.push(id);
		}
		for k in kids {
			self.node(k, depth + 1)?;
		}
		Ok(())
	}
	fn spawn(&mut self, name: &str, data: Option<DataRef>, node: usize, fit: Fit) -> Id<Object> {
		let mut o = Object::new(name, data);
		o.rotation_mode = RotationMode::Quaternion;
		let l = self.local(node);
		let k = self.json(node);
		if k["matrix"].is_array() || fit.after != Mat4::IDENTITY {
			set_matrix(&mut o, l * fit.after);
		} else {
			// as written, so that nothing is rounded
			(o.scale, o.rotation_quaternion, o.location) = l.to_scale_rotation_translation();
			o.scale = self.sp.size(v3(&k["scale"], Vec3::ONE));
		}
		match self.parents[node].and_then(|p| self.place.get(&p)) {
			Some((Place::Object(p), _)) => o.parent = *p,
			Some((Place::Bone(a, b), f)) => {
				o.parent = *a;
				o.parent_bone = b.clone();
				o.parent_inverse = f.after.inverse();
			}
			None => {}
		}
		let id = self.doc.spawn(o, None);
		self.made.push(id);
		id
	}

	fn lens_or_light(&mut self, camera: Option<usize>, light: Option<usize>) -> Result<Option<DataRef>> {
		if let Some(c) = camera {
			let j = &self.g.json["cameras"][c];
			let mut k = Camera { name: j["name"].as_str().unwrap_or("Camera").into(), ..Default::default() };
			let p = &j[if j["type"] == "orthographic" { "orthographic" } else { "perspective" }];
			if j["type"] == "orthographic" {
				k.kind = CameraKind::Orthographic;
				k.ortho_scale = 2.0 * num(&p["xmag"], 1.0).max(num(&p["ymag"], 1.0)) * self.sp.scale;
			} else {
				let r = &self.doc.active_scene().render;
				let a = num(&p["aspectRatio"], r.width as f32 / r.height.max(1) as f32);
				let t = (num(&p["yfov"], 0.8) * 0.5).tan() * a.max(1.0);
				k.lens = k.sensor_width * 0.5 / t.max(1e-6);
			}
			k.clip_start = (num(&p["znear"], 0.1) * self.sp.scale).max(1e-6);
			k.clip_end = num(&p["zfar"], 1000.0) * self.sp.scale;
			return Ok(Some(self.doc.add(k).into()));
		}
		let Some(l) = light else { return Ok(None) };
		let j = &self.g.json["extensions"]["KHR_lights_punctual"]["lights"][l];
		let mut k = Light { name: j["name"].as_str().unwrap_or("Light").into(), color: v3(&j["color"], Vec3::ONE), radius: 0.0, ..Default::default() };
		let p = num(&j["intensity"], 1.0);
		let area = self.sp.scale * self.sp.scale;
		match j["type"].as_str() {
			Some("directional") => {
				k.kind = LightKind::Sun;
				k.power = p / LUMENS_PER_WATT;
				k.angle = 0.0;
			}
			Some("spot") => {
				k.kind = LightKind::Spot;
				k.power = p * 4.0 * std::f32::consts::PI / LUMENS_PER_WATT * area;
				let outer = num(&j["spot"]["outerConeAngle"], std::f32::consts::FRAC_PI_4);
				k.spot_size = outer * 2.0;
				k.spot_blend = 1.0 - (num(&j["spot"]["innerConeAngle"], 0.0) / outer.max(1e-4)).clamp(0.0, 1.0);
			}
			_ => {
				k.kind = LightKind::Point;
				k.power = p * 4.0 * std::f32::consts::PI / LUMENS_PER_WATT * area;
			}
		}
		Ok(Some(self.doc.add(k).into()))
	}

	// ---- surfaces
	fn image(&mut self, i: usize, color: bool) -> Result<Id<Image>> {
		if let Some(x) = self.images.get(&(i, color)) {
			return Ok(*x);
		}
		let (b, p) = self.g.image(i)?;
		let j = &self.g.json["images"][i];
		let name = j["name"].as_str().map(String::from).filter(|n| !n.is_empty()).unwrap_or_else(|| if p.is_empty() { format!("Image {i}") } else { crate::common::stem(Path::new(&p)) });
		let id = image(self.doc, &name, &b, &p, if color { ColorSpace::Srgb } else { ColorSpace::Data })?;
		self.images.insert((i, color), id);
		Ok(id)
	}
	fn map(&mut self, t: &Json, input: &'static str, channel: &'static str) -> Option<Map> {
		let i = idx(&t["index"])?;
		let x = self.g.json["textures"].get(i)?.clone();
		let s = ["EXT_texture_webp", "KHR_texture_basisu"].iter().find_map(|e| idx(&x["extensions"][*e]["source"])).or_else(|| idx(&x["source"]))?;
		let color = matches!(input, "Base Color" | "Emission Color" | "Sheen Tint");
		let id = match self.image(s, color) {
			Ok(i) => i,
			Err(e) => {
				log::warn!("{e:#}");
				return None;
			}
		};
		let mut m = Map::new(input, id, channel);
		if let Some(k) = idx(&x["sampler"]) {
			let k = &self.g.json["samplers"][k];
			m.closest = k["magFilter"] == 9728;
			m.extension = match k["wrapS"].as_u64() { Some(33071) => "extend", Some(33648) => "mirror", _ => "repeat" };
		}
		let tr = &t["extensions"]["KHR_texture_transform"];
		if tr.is_object() {
			let two = |k: &str, or: Vec2| vec(&tr[k]).filter(|v| v.len() == 2).map_or(or, |v| Vec2::new(v[0], v[1]));
			let (o, s, r) = (two("offset", Vec2::ZERO), two("scale", Vec2::ONE), num(&tr["rotation"], 0.0));
			// their V runs down, ours up
			m.offset = Vec2::new(o.x + r.sin() * s.y, 1.0 - o.y - r.cos() * s.y);
			(m.scale, m.rotation) = (s, r);
		}
		let set = idx(&tr["texCoord"]).or_else(|| idx(&t["texCoord"])).unwrap_or(0);
		if set > 0 {
			m.uv = uv_name(set);
		}
		Some(m)
	}
	fn material(&mut self, i: usize) -> Id<Material> {
		if let Some(m) = self.materials.get(&i) {
			return *m;
		}
		let j = self.g.json["materials"][i].clone();
		let p = &j["pbrMetallicRoughness"];
		let e = |n: &str| j["extensions"][n].clone();
		let base = vec(&p["baseColorFactor"]).filter(|v| v.len() == 4).map_or(Vec4::ONE, |v| Vec4::from_slice(&v));
		let mut l = Look { name: j["name"].as_str().filter(|n| !n.is_empty()).map(String::from).unwrap_or_else(|| format!("Material {i}")), base, metallic: num(&p["metallicFactor"], 1.0), roughness: num(&p["roughnessFactor"], 1.0), emission: v3(&j["emissiveFactor"], Vec3::ZERO), double_sided: j["doubleSided"].as_bool().unwrap_or(false), normal_strength: num(&j["normalTexture"]["scale"], 1.0), ..Default::default() };
		match j["alphaMode"].as_str() {
			Some("MASK") => l.clip = Some(num(&j["alphaCutoff"], 0.5)),
			Some("BLEND") => l.blend = true,
			_ => l.base.w = 1.0,
		}
		l.unlit = e("KHR_materials_unlit").is_object();
		l.emission_strength = num(&e("KHR_materials_emissive_strength")["emissiveStrength"], 1.0);
		l.ior = num(&e("KHR_materials_ior")["ior"], 1.5);
		l.transmission = num(&e("KHR_materials_transmission")["transmissionFactor"], 0.0);
		let c = e("KHR_materials_clearcoat");
		(l.coat, l.coat_roughness) = (num(&c["clearcoatFactor"], 0.0), num(&c["clearcoatRoughnessFactor"], 0.0));
		let s = e("KHR_materials_sheen");
		(l.sheen, l.sheen_roughness) = (v3(&s["sheenColorFactor"], Vec3::ZERO), num(&s["sheenRoughnessFactor"], 0.0));
		l.specular = num(&e("KHR_materials_specular")["specularFactor"], 1.0) * 0.5;
		l.anisotropy = num(&e("KHR_materials_anisotropy")["anisotropyStrength"], 0.0);
		// the older way to write shiny surfaces
		let old = e("KHR_materials_pbrSpecularGlossiness");
		if old.is_object() {
			l.base = vec(&old["diffuseFactor"]).filter(|v| v.len() == 4).map_or(Vec4::ONE, |v| Vec4::from_slice(&v));
			(l.metallic, l.roughness) = (0.0, 1.0 - num(&old["glossinessFactor"], 1.0));
			if let Some(mut m) = self.map(&old["diffuseTexture"], "Base Color", "") {
				m.factor = l.base;
				l.maps.push(m);
			}
		}
		let mut add = |s: &mut Self, t: &Json, input, channel, factor: Vec4| {
			if let Some(mut m) = s.map(t, input, channel) {
				m.factor = factor;
				l.maps.push(m);
			}
		};
		add(self, &p["baseColorTexture"], "Base Color", "", base.truncate().extend(1.0));
		if j["alphaMode"].as_str().is_some_and(|m| m != "OPAQUE") {
			add(self, &p["baseColorTexture"], "Alpha", "a", Vec4::splat(base.w));
		}
		add(self, &p["metallicRoughnessTexture"], "Metallic", "b", Vec4::splat(num(&p["metallicFactor"], 1.0)));
		add(self, &p["metallicRoughnessTexture"], "Roughness", "g", Vec4::splat(num(&p["roughnessFactor"], 1.0)));
		add(self, &j["normalTexture"], "Normal", "", Vec4::ONE);
		let em = v3(&j["emissiveFactor"], Vec3::ZERO);
		if em.max_element() > 0.0 {
			add(self, &j["emissiveTexture"], "Emission Color", "", em.extend(1.0));
		}
		add(self, &e("KHR_materials_transmission")["transmissionTexture"], "Transmission Weight", "r", Vec4::splat(num(&e("KHR_materials_transmission")["transmissionFactor"], 0.0)));
		add(self, &c["clearcoatTexture"], "Coat Weight", "r", Vec4::splat(num(&c["clearcoatFactor"], 0.0)));
		add(self, &c["clearcoatRoughnessTexture"], "Coat Roughness", "g", Vec4::splat(num(&c["clearcoatRoughnessFactor"], 0.0)));
		add(self, &c["clearcoatNormalTexture"], "Coat Normal", "", Vec4::ONE);
		let id = self.doc.add(material(&l));
		self.materials.insert(i, id);
		id
	}

	// ---- shapes
	/// A mesh of another reader, brought into our axes; several nodes may share it.
	fn ready(&mut self, node: usize, i: usize, skin: Option<usize>) -> Result<Id<Mesh>> {
		if let Some(m) = self.once.get(&i) {
			self.meshes.insert(node, *m);
			return Ok(*m);
		}
		let r = self.given.meshes.remove(&i).with_context(|| format!("no mesh {i}"))?;
		let mut m = r.mesh;
		let sp = self.sp;
		if sp.y_up || sp.scale != 1.0 {
			let all = |p: &mut Buf<Vec3>| p.make_mut().iter_mut().for_each(|p| *p = sp.to_ours(*p));
			all(&mut m.positions);
			m.shape_keys.iter_mut().for_each(|k| all(&mut k.positions));
		}
		if let Some(n) = r.normals {
			normals_to_edges(&mut m, n.into_iter().map(|n| sp.turn(n)).collect());
		}
		if let Some(s) = skin {
			let l: Vec<usize> = self.g.json["skins"][s]["joints"].as_array().into_iter().flatten().filter_map(idx).collect();
			for (j, w) in r.weights {
				let Some(b) = l.get(j).map(|j| self.bone_name(*j)) else { continue };
				m.set_attr(&format!("{}{b}", attr::GROUP), Domain::Vertex, AttrData::F32(w.into()));
			}
		}
		m.check().map_err(|e| anyhow::anyhow!("mesh {}: {e}", m.name))?;
		let id = self.doc.add(m);
		self.once.insert(i, id);
		self.meshes.insert(node, id);
		Ok(id)
	}
	fn mesh(&mut self, node: usize, i: usize, skin: Option<usize>) -> Result<Id<Mesh>> {
		if self.once.contains_key(&i) || self.given.meshes.contains_key(&i) {
			return self.ready(node, i, skin);
		}
		let j = self.g.json["meshes"].get(i).with_context(|| format!("no mesh {i}"))?.clone();
		let name = j["name"].as_str().filter(|n| !n.is_empty()).map(String::from).unwrap_or_else(|| self.name(node));
		let (mut pos, mut hash): (Vec<Vec3>, Vec<u64>) = Default::default();
		let mut corners: Vec<u32> = Vec::new();
		let (mut nor, mut uvs, mut col): (Vec<Vec3>, Vec<Vec<Vec2>>, Vec<Vec4>) = Default::default();
		let mut has_normals = true;
		let mut lines: Vec<[u32; 2]> = Vec::new();
		let mut slot: Vec<i32> = Vec::new();
		let mut mats: Vec<Option<usize>> = Vec::new();
		let mut morph: Vec<Vec<Vec3>> = Vec::new();
		let bones: Vec<String> = skin.map(|s| self.g.json["skins"][s]["joints"].as_array().into_iter().flatten().filter_map(idx).map(|j| self.bone_name(j)).collect()).unwrap_or_default();
		let mut weights: Vec<Vec<f32>> = vec![Vec::new(); bones.len()];
		for p in j["primitives"].as_array().into_iter().flatten() {
			let a = &p["attributes"];
			let Some(at) = idx(&a["POSITION"]) else { continue };
			let v = self.g.vec3s(at)?;
			let base = pos.len() as u32;
			let n = v.len();
			pos.extend(v.iter().map(|p| self.sp.to_ours(*p)));
			hash.resize(pos.len(), 0);
			let mix = |h: &mut u64, v: f32| *h = (h.rotate_left(5) ^ (v + 0.0).to_bits() as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
			let ind = match idx(&p["indices"]) {
				Some(i) => self.g.indices(i)?,
				None => (0..n as u32).collect(),
			};
			ensure!(ind.iter().all(|i| (*i as usize) < n), "a triangle points to a vertex that is not there");
			let tris: Vec<u32> = match p["mode"].as_u64().unwrap_or(4) {
				4 => ind[..ind.len() / 3 * 3].to_vec(),
				5 => (2..ind.len()).flat_map(|k| if k % 2 == 0 { [ind[k - 2], ind[k - 1], ind[k]] } else { [ind[k - 1], ind[k - 2], ind[k]] }).collect(),
				6 => (2..ind.len()).flat_map(|k| [ind[0], ind[k - 1], ind[k]]).collect(),
				m @ 1..=3 => {
					let step = if m == 1 { 2 } else { 1 };
					lines.extend(ind.windows(2).step_by(step).map(|w| [w[0] + base, w[1] + base]));
					if m == 2 && ind.len() > 2 {
						lines.push([ind[ind.len() - 1] + base, ind[0] + base]);
					}
					vec![]
				}
				_ => vec![],
			};
			// ---- what belongs to corners
			let first = corners.len();
			corners.extend(tris.iter().map(|i| i + base));
			let normals = match idx(&a["NORMAL"]) {
				Some(i) => Some(self.g.vec3s(i)?),
				None => None,
			};
			has_normals &= normals.as_ref().is_some_and(|n2| n2.len() == n) || tris.is_empty();
			nor.resize(first, Vec3::ZERO);
			if let Some(l) = normals.filter(|l| l.len() == n) {
				nor.extend(tris.iter().map(|i| self.sp.turn(l[*i as usize])));
			}
			nor.resize(corners.len(), Vec3::ZERO);
			for k in 0..8 {
				let Some(i) = idx(&a[format!("TEXCOORD_{k}")]) else { break };
				let l = self.g.vec2s(i)?;
				ensure!(l.len() == n, "a UV map does not fit its mesh");
				if uvs.len() <= k {
					uvs.push(Vec::new());
				}
				uvs[k].resize(first, Vec2::ZERO);
				uvs[k].extend(tris.iter().map(|i| Vec2::new(l[*i as usize].x, 1.0 - l[*i as usize].y)));
			}
			if let Some(i) = idx(&a["COLOR_0"]) {
				let (l, c) = self.g.floats(i)?;
				ensure!(l.len() == n * c && c >= 3, "vertex colours do not fit their mesh");
				col.resize(first, Vec4::ONE);
				col.extend(tris.iter().map(|i| Vec4::new(l[*i as usize * c], l[*i as usize * c + 1], l[*i as usize * c + 2], if c > 3 { l[*i as usize * c + 3] } else { 1.0 })));
			}
			// ---- what belongs to vertices
			weights.iter_mut().for_each(|w| w.resize(pos.len(), 0.0));
			for k in 0..4 {
				let (Some(j), Some(w)) = (idx(&a[format!("JOINTS_{k}")]), idx(&a[format!("WEIGHTS_{k}")])) else { break };
				let (j, w) = (self.g.indices(j)?, self.g.floats(w)?.0);
				ensure!(j.len() == n * 4 && w.len() == n * 4, "the weights do not fit their mesh");
				for (e, (j, w)) in j.iter().zip(&w).enumerate() {
					if *w > 0.0 && (*j as usize) < weights.len() {
						weights[*j as usize][base as usize + e / 4] += w;
						mix(&mut hash[base as usize + e / 4], *j as f32);
						mix(&mut hash[base as usize + e / 4], *w);
					}
				}
			}
			for (k, t) in p["targets"].as_array().into_iter().flatten().enumerate() {
				if morph.len() <= k {
					morph.push(Vec::new());
				}
				morph[k].resize(base as usize, Vec3::ZERO);
				if let Some(i) = idx(&t["POSITION"]) {
					let (d, _) = self.g.floats(i)?;
					ensure!(d.len() == n * 3, "a morph target does not fit its mesh");
					morph[k].extend(d.as_chunks::<3>().0.iter().enumerate().map(|(v, d)| {
						d.iter().for_each(|x| mix(&mut hash[base as usize + v], *x));
						self.sp.to_ours(Vec3::from_slice(d))
					}));
				}
				morph[k].resize(pos.len(), Vec3::ZERO);
			}
			let m = idx(&p["material"]);
			let s = mats.iter().position(|x| *x == m).unwrap_or_else(|| {
				mats.push(m);
				mats.len() - 1
			});
			slot.extend(std::iter::repeat_n(s as i32, tris.len() / 3));
		}
		// ---- files split vertices at every seam; join them again
		let n = pos.len();
		let (map, first) = if self.set.merge { same_points(n, |i| (bits(pos[i]), hash[i])) } else { ((0..n as u32).collect(), (0..n as u32).collect()) };
		let keep: Vec<usize> = (0..slot.len()).filter(|f| {
			let t = [0, 1, 2].map(|k| map[corners[f * 3 + k] as usize]);
			t[0] != t[1] && t[1] != t[2] && t[0] != t[2]
		}).collect();
		let faces: Vec<[u32; 3]> = keep.iter().map(|f| [0, 1, 2].map(|k| map[corners[f * 3 + k] as usize])).collect();
		let mut m = Mesh::from_faces(&name, first.iter().map(|i| pos[*i as usize]).collect(), &faces);
		if !lines.is_empty() {
			let l: Vec<[u32; 2]> = lines.iter().map(|l| l.map(|i| map[i as usize])).filter(|l| l[0] != l[1]).collect();
			m.rebuild_edges(&l);
		}
		let pick = |c: usize| keep.iter().flat_map(move |f| [f * 3, f * 3 + 1, f * 3 + 2]).filter(move |i| *i < c);
		for (k, u) in uvs.iter_mut().enumerate() {
			u.resize(corners.len(), Vec2::ZERO);
			m.set_attr(&uv_name(k), Domain::Corner, AttrData::Vec2(pick(u.len()).map(|c| u[c]).collect::<Vec<_>>().into()));
		}
		if !uvs.is_empty() {
			m.active_uv = attr::UV.into();
		}
		if !col.is_empty() {
			col.resize(corners.len(), Vec4::ONE);
			m.set_attr(attr::COLOR, Domain::Corner, AttrData::Vec4(pick(col.len()).map(|c| col[c]).collect::<Vec<_>>().into()));
			m.active_color = attr::COLOR.into();
		}
		if mats.len() > 1 {
			m.set_attr(attr::MATERIAL, Domain::Face, AttrData::I32(keep.iter().map(|f| slot[*f]).collect::<Vec<_>>().into()));
		}
		for (b, w) in bones.iter().zip(&weights) {
			if w.iter().any(|w| *w > 0.0) {
				m.set_attr(&format!("{}{b}", attr::GROUP), Domain::Vertex, AttrData::F32(first.iter().map(|i| w[*i as usize]).collect::<Vec<_>>().into()));
			}
		}
		if has_normals && !corners.is_empty() {
			normals_to_edges(&mut m, pick(nor.len()).map(|c| nor[c]).collect());
		} else if !faces.is_empty() {
			m.set_attr(attr::SHARP_FACE, Domain::Face, AttrData::Bool(vec![1; m.faces()].into()));
		}
		if !morph.is_empty() {
			let base: Vec<Vec3> = m.positions.to_vec();
			let names: Vec<String> = j["extras"]["targetNames"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(String::from)).collect();
			let start = vec(&self.json(node)["weights"]).or_else(|| vec(&j["weights"])).unwrap_or_default();
			m.shape_keys.push(ShapeKey { name: "Basis".into(), positions: base.clone().into(), slider_max: 1.0, ..Default::default() });
			for (k, d) in morph.iter().enumerate() {
				let p: Vec<Vec3> = first.iter().zip(&base).map(|(i, b)| *b + d[*i as usize]).collect();
				m.shape_keys.push(ShapeKey { name: names.get(k).cloned().unwrap_or_else(|| format!("Key {}", k + 1)), value: start.get(k).copied().unwrap_or(0.0), positions: p.into(), slider_max: 1.0, ..Default::default() });
			}
		}
		m.check().map_err(|e| anyhow::anyhow!("mesh {name}: {e}"))?;
		m.materials = if mats.iter().all(|m| m.is_none()) { vec![] } else {
			mats.iter().map(|x| x.map_or(Id::NONE, |x| self.material(x))).collect()
		};
		// vertex colours tint the surface in this format
		if col_used(&m) {
			for x in mats.iter().flatten() {
				let id = self.material(*x);
				tint(self.doc, id);
			}
		}
		let id = self.doc.add(m);
		self.meshes.insert(node, id);
		Ok(id)
	}

	// ---- skeletons
	fn bone_name(&self, node: usize) -> String {
		// names must be unique inside an armature
		let n = self.name(node);
		let twice = self.joints.keys().filter(|k| **k != node && self.name(**k) == n).any(|k| *k < node);
		if twice { format!("{n}.{node}") } else { n }
	}
	/// From the axes and units of the file to ours.
	fn axes(&self) -> Mat4 {
		Mat4::from_scale(Vec3::splat(self.sp.scale)) * if self.sp.y_up { Mat4::from_mat3(Mat3::from_cols(Vec3::X, Vec3::Z, -Vec3::Y)) } else { Mat4::IDENTITY }
	}
	/// Bind matrix of one joint of a skin.
	fn bind(&self, skin: usize, k: usize) -> Option<Mat4> {
		let c = self.axes();
		let Some(a) = idx(&self.g.json["skins"][skin]["inverseBindMatrices"]) else { return Some(Mat4::IDENTITY) };
		let (f, _) = self.g.floats(a).ok()?;
		Some(c * Mat4::from_cols_slice(f.get(k * 16..k * 16 + 16)?) * c.inverse())
	}
	fn armature(&mut self, skin: usize) -> Result<()> {
		let mut l: Vec<usize> = self.joints.iter().filter(|j| *j.1 == skin).map(|j| *j.0).collect();
		l.sort_unstable();
		if l.iter().any(|j| self.place.contains_key(j)) {
			return Ok(());
		}
		// parents first
		let depth = |s: &Self, i: usize| std::iter::successors(s.parents[i], |p| s.parents[*p]).count();
		l.sort_by_key(|i| depth(self, *i));
		let c = self.axes();
		// from the space of the mesh to every joint, as the mesh was bound
		let mut bind: FxHashMap<usize, Mat4> = FxHashMap::default();
		for s in self.g.json["skins"].as_array().into_iter().flatten() {
			let j: Vec<usize> = s["joints"].as_array().into_iter().flatten().filter_map(idx).collect();
			if let Some(a) = idx(&s["inverseBindMatrices"]) {
				let (f, n) = self.g.floats(a)?;
				ensure!(n == 16 && f.len() >= j.len() * 16, "the bind matrices do not fit the joints");
				for (k, j) in j.iter().enumerate() {
					bind.entry(*j).or_insert(c * Mat4::from_cols_slice(&f[k * 16..k * 16 + 16]) * c.inverse());
				}
			} else {
				j.iter().for_each(|j| { bind.entry(*j).or_insert(Mat4::IDENTITY); });
			}
		}
		let top = l[0];
		// the armature stands where the mesh was when it was bound
		let lead = *l.iter().find(|j| bind.contains_key(j)).unwrap_or(&top);
		let at = self.world(lead) * bind.get(&lead).copied().unwrap_or(Mat4::IDENTITY);
		let (s, r, t) = decompose(at);
		let k = (s.x * s.y * s.z).abs().cbrt();
		let at = Mat4::from_scale_rotation_translation(Vec3::splat(k), Quat::from_mat3(&r), t);
		// a plain node that holds the skeleton is the armature; otherwise there will be an object where the mesh was
		let holder = self.parents[top];
		let over = holder.map_or(Mat4::IDENTITY, |p| self.world(p));
		let even = { let s = decompose(over).0.abs(); s.min_element() > 1e-9 && s.max_element() - s.min_element() < 1e-3 * s.max_element() };
		let host = holder.and_then(|p| self.place.get(&p)).and_then(|p| if let Place::Object(o) = p.0 { Some(o) } else { None }).filter(|o| even && over.determinant() > 0.0 && self.doc.objects.get(*o).is_some_and(|o| o.data.is_none()));
		let home = if host.is_some() { over } else { at };
		let bound = home.inverse() * at;
		self.bound.insert(skin, if bound.abs_diff_eq(Mat4::IDENTITY, 1e-5) { Mat4::IDENTITY } else { bound });
		let mut arm = Armature { name: self.g.json["skins"][skin]["name"].as_str().unwrap_or("Armature").into(), ..Default::default() };
		// rest place of every bone, and how much larger its node is than the bone
		let mut rest: FxHashMap<usize, (Mat4, f32)> = FxHashMap::default();
		for j in &l {
			let m = bind.get(j).map_or_else(|| home.inverse() * self.world(*j), |b| bound * b.inverse());
			let (s, r, t) = decompose(m);
			rest.insert(*j, (Mat4::from_rotation_translation(Quat::from_mat3(&r), t), 1.0 / (s.x * s.y * s.z).abs().cbrt().max(1e-9)));
		}
		let up = self.parents.clone();
		let kids = |j: usize| l.iter().filter(|k| up[**k] == Some(j)).copied().collect::<Vec<_>>();
		let mut length: FxHashMap<usize, f32> = FxHashMap::default();
		for j in &l {
			let h = rest[j].0.w_axis.truncate();
			let d: Vec<f32> = kids(*j).iter().map(|k| rest[k].0.w_axis.truncate().distance(h)).filter(|d| *d > 1e-5).collect();
			let own = self.parents[*j].and_then(|p| length.get(&p).copied());
			let len = if let Some(g) = self.given.lengths.get(j) { g * self.sp.scale } else if d.is_empty() { own.unwrap_or(0.1 * self.sp.scale) * if own.is_some() { 0.6 } else { 1.0 } } else { d.iter().sum::<f32>() / d.len() as f32 };
			length.insert(*j, len.max(1e-4));
		}
		let mut names = FxHashMap::default();
		for j in &l {
			let m = rest[j].0;
			let (h, y) = (m.w_axis.truncate(), m.y_axis.truncate().normalize());
			let name = self.bone_name(*j);
			let mut b = Bone { name: name.clone(), head: h, tail: h + y * length[j], head_radius: length[j] * 0.1, tail_radius: length[j] * 0.05, envelope_distance: length[j] * 0.25, ..Default::default() };
			// what is left after the shortest turn to the bone is its roll
			let left = Quat::from_mat4(&b.rest()).inverse() * Quat::from_mat4(&m);
			b.roll = 2.0 * left.y.atan2(left.w);
			b.parent = self.parents[*j].and_then(|p| names.get(&p).cloned()).unwrap_or_default();
			names.insert(*j, name);
			arm.bones.push(b);
		}
		let data = self.doc.add(arm);
		// ---- the object: under whatever holds the skeleton
		let name = self.g.json["skins"][skin]["name"].as_str().unwrap_or("Armature");
		let mut o = host.map_or_else(|| Object::new(name, None), |h| self.doc.objects.get(h).unwrap().clone());
		o.data = Some(data.into());
		let place = if host.is_some() { Mat4::IDENTITY } else { over.inverse() * at };
		if host.is_none() {
			o.rotation_mode = RotationMode::Quaternion;
			set_matrix(&mut o, place);
			if let Some((Place::Object(p), _)) = holder.and_then(|p| self.place.get(&p)) {
				o.parent = *p;
			}
		}
		// ---- the pose the file is in
		for j in &l {
			let (m, k) = rest[j];
			let up = self.parents[*j].and_then(|p| rest.get(&p).copied());
			// pose = before * node * after
			let before = match up {
				Some((p, pk)) => (p.inverse() * m).inverse() * Mat4::from_scale(Vec3::splat(1.0 / pk)),
				None => {
					// nodes between the holder and this joint do not exist: joints reach up to the holder
					m.inverse() * place.inverse() * if self.parents[*j] == holder { Mat4::IDENTITY } else { over.inverse() * self.parents[*j].map_or(Mat4::IDENTITY, |p| self.world(p)) }
				}
			};
			let fit = Fit { before, after: Mat4::from_scale(Vec3::splat(k)) };
			let (s, r, t) = decompose(before * self.local(*j) * fit.after);
			let q = Quat::from_mat3(&r);
			let clean = |v: Vec3, to: Vec3, e: f32| if v.distance(to) < e { to } else { v };
			let p = PoseBone { rotation_mode: RotationMode::Quaternion, location: clean(t, Vec3::ZERO, 1e-6 * (1.0 + length[j])), rotation_quaternion: if q.w.abs() > 1.0 - 1e-9 { Quat::IDENTITY } else { q }, scale: clean(s, Vec3::ONE, 1e-5), ..Default::default() };
			o.pose.insert(names[j].clone(), p);
			self.place.insert(*j, (Place::Bone(Id::NONE, names[j].clone()), fit));
		}
		let id = match host {
			Some(h) => {
				*self.doc.objects.get_mut(h).unwrap() = o;
				h
			}
			None => {
				let id = self.doc.spawn(o, None);
				self.made.push(id);
				id
			}
		};
		for j in &l {
			if let Some((Place::Bone(a, _), _)) = self.place.get_mut(j) {
				*a = id;
			}
		}
		Ok(())
	}
	/// From the space a mesh was bound in to its armature; `j` is a joint of the skin.
	fn bound_to(&self, j: usize, skin: usize) -> Mat4 {
		let mut b = self.joints.get(&j).and_then(|s| self.bound.get(s)).copied().unwrap_or(Mat4::IDENTITY);
		// the skeleton was placed by the first skin that knows its joints; this mesh may have been bound from elsewhere
		let list = |s: usize| self.g.json["skins"][s]["joints"].as_array().into_iter().flatten().filter_map(idx).collect::<Vec<_>>();
		let mine = list(skin);
		if let Some((other, k, n)) = (0..skin).find_map(|s| list(s).iter().enumerate().find_map(|(k, x)| mine.iter().position(|m| m == x).map(|n| (s, k, n))))
			&& let (Some(p), Some(q)) = (self.bind(other, k), self.bind(skin, n))
		{
			let rel = p.inverse() * q;
			if !rel.abs_diff_eq(Mat4::IDENTITY, 1e-5) {
				b *= rel;
			}
		}
		b
	}
	/// Skinned meshes follow their armature and nothing else.
	fn skins(&mut self) -> Result<()> {
		let l: Vec<(usize, usize)> = (0..self.parents.len()).filter_map(|i| Some((i, idx(&self.json(i)["skin"])?))).collect();
		for (node, skin) in l {
			let Some((Place::Object(o), _)) = self.place.get(&node) else { continue };
			let o = *o;
			let Some(j) = self.g.json["skins"][skin]["joints"].as_array().and_then(|l| l.iter().filter_map(idx).next()) else { continue };
			let Some((Place::Bone(a, _), _)) = self.place.get(&j) else { continue };
			let (a, kids) = (*a, self.doc.objects.iter().any(|x| x.1.parent == o));
			// something hangs on the node itself: the mesh moves to an object of its own
			let target = if kids {
				let (data, name) = { let x = self.doc.objects.get_mut(o).unwrap(); (x.data.take(), format!("{} Skin", x.name)) };
				let id = self.doc.spawn(Object::new(&name, data), None);
				self.made.push(id);
				id
			} else {
				o
			};
			let b = self.bound_to(j, skin);
			let x = self.doc.objects.get_mut(target).unwrap();
			x.parent = a;
			x.parent_bone = String::new();
			x.parent_inverse = Mat4::IDENTITY;
			(x.location, x.rotation_quaternion, x.rotation_euler, x.scale) = (Vec3::ZERO, Quat::IDENTITY, Vec3::ZERO, Vec3::ONE);
			x.modifiers.push(Modifier { name: "Armature".into(), kind: "armature".into(), params: [("object".to_string(), Value::Ref(a.into()))].into(), ..Default::default() });
			if b != Mat4::IDENTITY {
				let data = x.data;
				let alone = self.doc.objects.iter().filter(|o| o.1.data == data).count() == 1;
				match data.and_then(|d| d.id::<Mesh>()).filter(|_| alone).and_then(|m| self.doc.meshes.get_mut(m)) {
					// the mesh moves into the space of the armature, its origin with it
					Some(m) => move_mesh(m, b),
					None => set_matrix(self.doc.objects.get_mut(target).unwrap(), b),
				}
			}
			if !kids {
				self.place.remove(&node);
			}
		}
		Ok(())
	}

	// ---- movement
	/// The file knows seconds only. A scene without movement takes the frame rate that puts the keys on whole frames.
	fn find_rate(&mut self, list: &[Json]) -> Result<()> {
		let mut clocks: Vec<usize> = list.iter().flat_map(|a| a["samplers"].as_array().into_iter().flatten()).filter_map(|s| idx(&s["input"])).collect();
		clocks.sort_unstable();
		clocks.dedup();
		let mut times = Vec::new();
		for c in clocks {
			times.extend(self.g.floats(c)?.0);
		}
		let fits = |fps: f64| times.iter().all(|t| { let f = *t as f64 * fps; (f - f.round()).abs() < 2e-3 + f.abs() * 2e-7 });
		if let Some(f) = self.given.fps {
			self.doc.active_scene_mut().fps = f;
			return Ok(());
		}
		let now = self.doc.active_scene().fps;
		if !times.is_empty() && !fits(now)
			&& let Some(f) = [24.0, 25.0, 30.0, 50.0, 60.0, 48.0, 100.0, 120.0].into_iter().find(|f| fits(*f))
		{
			self.doc.active_scene_mut().fps = f;
		}
		Ok(())
	}
	fn animations(&mut self) -> Result<()> {
		let list = self.g.json["animations"].as_array().cloned().unwrap_or_default();
		if list.is_empty() {
			return Ok(());
		}
		let still = self.doc.actions.is_empty();
		if still {
			self.find_rate(&list)?;
		}
		let (fps, start) = { let s = self.doc.active_scene(); (s.fps, s.frame_start as f64) };
		let mut end = start;
		let mut moved: Vec<DataRef> = Vec::new();
		for (n, a) in list.iter().enumerate() {
			let clip = a["name"].as_str().filter(|n| !n.is_empty()).map(String::from).unwrap_or_else(|| format!("Animation {}", n + 1));
			let mut made: Vec<(DataRef, Vec<FCurve>)> = Vec::new();
			for c in a["channels"].as_array().into_iter().flatten() {
				let Some(node) = idx(&c["target"]["node"]) else { continue };
				let Some(s) = idx(&c["sampler"]).and_then(|i| a["samplers"].get(i)) else { continue };
				let what = c["target"]["path"].as_str().unwrap_or("");
				let (t, _) = self.g.floats(idx(&s["input"]).context("an animation without times")?)?;
				let (v, comps) = self.g.floats(idx(&s["output"]).context("an animation without values")?)?;
				if t.is_empty() {
					continue;
				}
				// seconds in single precision do not quite hit the frames
				let times: Vec<f64> = t.iter().map(|t| start + *t as f64 * fps).map(|f| if (f - f.round()).abs() < 2e-3 + f.abs() * 2e-7 { f.round() } else { f }).collect();
				end = end.max(*times.last().unwrap());
				let mode = s["interpolation"].as_str().unwrap_or("LINEAR");
				let cubic = mode == "CUBICSPLINE";
				let (owner, rows): (DataRef, Vec<(String, usize)>);
				let mut data: Vec<Vec<f32>>;
				if what == "weights" {
					let Some(m) = self.meshes.get(&node) else { continue };
					let k = &self.doc.meshes.get(*m).unwrap().shape_keys;
					let n = k.len().saturating_sub(1);
					let each = t.len() * if cubic { 3 } else { 1 };
					ensure!(n > 0 && v.len() == n * each, "the morph animation does not fit its mesh");
					rows = k[1..].iter().enumerate().map(|(i, k)| (format!("shape_keys/{}/value", seg(&k.name)), i)).collect();
					data = v.chunks_exact(n).map(|c| c.to_vec()).collect();
					owner = (*m).into();
				} else {
					let Some((p, fit)) = self.place.get(&node) else { continue };
					let (head, o) = match p {
						Place::Object(o) => (String::new(), *o),
						Place::Bone(o, b) => (format!("pose/{}/", seg(b)), *o),
					};
					ensure!(v.len() == t.len() * comps * if cubic { 3 } else { 1 }, "an animation channel has the wrong length");
					let (bs, br, _) = fit.before.to_scale_rotation_translation();
					let (after_s, after_r, _) = fit.after.to_scale_rotation_translation();
					let tangent = |i: usize| cubic && i % 3 != 1;
					let mut last = Quat::IDENTITY;
					data = v.chunks_exact(comps).enumerate().map(|(i, c)| match what {
						"translation" => {
							let p = self.sp.to_ours(Vec3::from_slice(c));
							(if tangent(i) { fit.before.transform_vector3(p) } else { fit.before.transform_point3(p) }).to_array().to_vec()
						}
						"rotation" => {
							let mut q = br * self.sp.quat(Quat::from_slice(c)) * after_r;
							if !tangent(i) {
								// the two ways to write one turn: stay on the side of the key before
								if !cubic && q.dot(last) < 0.0 {
									q = -q;
								}
								last = q;
							}
							q.to_array().to_vec()
						}
						_ => (self.sp.size(Vec3::from_slice(c)) * bs * after_s).to_array().to_vec(),
					}).collect();
					let (f, n) = match what { "translation" => ("location", 3), "rotation" => ("rotation_quaternion", 4), "scale" => ("scale", 3), _ => continue };
					rows = (0..n).map(|k| (format!("{head}{f}/{k}"), k)).collect();
					owner = o.into();
				}
				let curves: Vec<FCurve> = rows.into_iter().map(|(path, k)| {
					let n = times.len();
					let keys = (0..n).map(|i| {
						let at = |j: usize| data[if cubic { i * 3 + j } else { i }][k] as f64;
						let mut key = Keyframe::with(times[i], at(1), match mode { "STEP" => Interp::Constant, "CUBICSPLINE" => Interp::Bezier, _ => Interp::Linear });
						if cubic {
							let (l, r) = (if i > 0 { times[i] - times[i - 1] } else { 0.0 }, if i + 1 < n { times[i + 1] - times[i] } else { 0.0 });
							(key.left_type, key.right_type) = (HandleType::Free, HandleType::Free);
							(key.left_x, key.left_y) = (-l / 3.0, -at(0) * l / 3.0 / fps);
							(key.right_x, key.right_y) = (r / 3.0, at(2) * r / 3.0 / fps);
						}
						key
					}).collect();
					let group = path.strip_prefix("pose/").and_then(|p| p.split('/').next()).unwrap_or(if what == "weights" { "Shape Keys" } else { "Object Transforms" }).to_string();
					FCurve { path, group, keys, ..Default::default() }
				}).collect();
				data.clear();
				match made.iter_mut().find(|m| m.0 == owner) {
					Some(m) => m.1.extend(curves),
					None => made.push((owner, curves)),
				}
			}
			let several = made.len() > 1;
			// clips of things no earlier clip moves can play together; other programs write one per object
			let plays = made.iter().all(|m| !moved.contains(&m.0));
			moved.extend(made.iter().map(|m| m.0));
			for (owner, curves) in made {
				let name = if several { format!("{clip}_{}", self.doc.name_of(owner).unwrap_or("")) } else { clip.clone() };
				// second zero of the file is the first frame, whether something moves there or not
				let (a, b) = curves.iter().flat_map(|c| &c.keys).fold((start, start), |(a, b), k| (a.min(k.frame), b.max(k.frame)));
				let id = self.doc.add(Action { name, curves, frame_start: a, frame_end: b, ..Default::default() });
				let Some(d) = self.doc.anim_mut(owner) else { continue };
				if d.action == Id::NONE && plays {
					d.action = id;
				} else {
					// further clips wait in the NLA editor
					d.nla.push(NlaTrack { name: clip.clone(), mute: true, strips: vec![NlaStrip { name: clip.clone(), action: id, start: a, end: b.max(a + 1.0), action_start: a, action_end: b.max(a + 1.0), ..Default::default() }], ..Default::default() });
				}
			}
		}
		let s = self.doc.active_scene_mut();
		if still && end > start {
			s.frame_end = end.ceil() as i32;
		}
		Ok(())
	}
}

/// Moves the points, shapes and normals of a mesh.
fn move_mesh(m: &mut Mesh, x: Mat4) {
	let all = |p: &mut Buf<Vec3>| p.make_mut().iter_mut().for_each(|p| *p = x.transform_point3(*p));
	all(&mut m.positions);
	m.shape_keys.iter_mut().for_each(|k| all(&mut k.positions));
	let turn = Mat3::from_mat4(x).inverse().transpose();
	if let Some(AttrData::Vec3(n)) = m.attrs.get_mut(attr::NORMAL).map(|a| &mut a.data) {
		n.make_mut().iter_mut().for_each(|n| *n = (turn * *n).normalize_or_zero());
	}
}

pub fn uv_name(k: usize) -> String {
	if k == 0 { attr::UV.into() } else { format!("{}.{k:03}", attr::UV) }
}
fn col_used(m: &Mesh) -> bool {
	m.attrs.get(attr::COLOR).is_some_and(|a| (0..a.data.len()).any(|i| a.data.get4(i).truncate().distance(Vec3::ONE) > 1e-3))
}
/// Multiply the base colour by the vertex colour.
fn tint(doc: &mut Document, id: Id<Material>) {
	let Some(m) = doc.materials.get_mut(id) else { return };
	let t = &mut m.nodes;
	let Some(p) = t.by_kind("bsdf_principled").cloned() else { return };
	if t.by_kind("attribute").is_some() {
		return;
	}
	let add = |t: &mut r3d_core::NodeTree, kind: &str, name: &str, y: f32, params: Vec<(&str, Value)>, inputs: Vec<(&str, Value)>| t.add(r3d_core::Node { kind: kind.into(), name: name.into(), location: Vec2::new(-240.0, y), params: params.into_iter().map(|(k, v)| (k.to_string(), v)).collect(), inputs: inputs.into_iter().map(|(k, v)| (k.to_string(), v)).collect(), ..Default::default() });
	let a = add(t, "attribute", "Color Attribute", 420.0, vec![("name", attr::COLOR.into())], vec![]);
	let b = add(t, "mix", "Vertex Color", 260.0, vec![("blend", "multiply".into())], vec![("Fac", 1.0f32.into()), ("A", p.inputs.get("Base Color").cloned().unwrap_or(Value::Vec3(Vec3::ONE)))]);
	if let Some(l) = t.input_link(p.id, "Base Color").cloned() {
		t.link(l.from, &l.from_socket, b, "A", false);
	}
	t.link(a, "Color", b, "B", false);
	t.link(b, "Result", p.id, "Base Color", false);
}
pub fn set_matrix(o: &mut Object, m: Mat4) {
	let (s, r, t) = decompose(m);
	o.location = t;
	o.scale = s;
	o.rotation_quaternion = Quat::from_mat3(&r);
	o.rotation_euler = r3d_core::mat_euler(r, RotationMode::Xyz);
}
